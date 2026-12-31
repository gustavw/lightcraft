//! Culling in a linked library. The ordinary commands read a picture of every photo, and here a picture has to come from
//! the provider first. So the pictures that are missing are asked for, a few at a time, then measured on a worker
//! thread, and then the command runs on what is known. One activity row at a time shows how far it is, and stops it.
//! What was measured before a stop is kept, so the next time goes on from there.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lightcraft_catalog::PhotoId;
use lightcraft_engine::activity::{Cancel, TaskGuard};
use lightcraft_engine::cmd::similar;
use lightcraft_engine::linked::cull;
use serde_json::{Value, json};

use crate::LightcraftApp;

/// The ordinary commands that read a picture of each photo.
const COMMANDS: [&str; 3] = ["photo.analyze", "library.findSimilar", "library.findDuplicates"];
/// How many photos are measured before the pictures of more are made: these may take more disk space than there is for them.
const PART: usize = if cfg!(test) { 2 } else { 1_000 };
/// How many pictures are asked for at once: those on screen are asked for later, and so come first.
const AT_ONCE: usize = 16;

/// A command that waits for pictures.
pub struct Waiting {
    command: &'static str,
    params: Value,
    library: u64,
    count: usize,
    /// Those not looked at yet, the latest first, and the part of them that has its turn: those not asked for, those
    /// that are, and all of them.
    later: Vec<PhotoId>,
    part: Vec<PhotoId>,
    rest: Vec<PhotoId>,
    asked: Vec<PhotoId>,
    cancel: Arc<AtomicBool>,
    row: TaskGuard,
}

fn title(command: &str) -> &'static str {
    lightcraft_engine::find_command(command).map_or("Assisted Culling", |c| c.label)
}

/// Run `id` if it is one of [`COMMANDS`] and a linked library is open → `{background: true, count}`.
pub fn run(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let command = COMMANDS.into_iter().find(|c| *c == id)?;
    crate::linked_library::is_open(app).then(|| start(app, command, p))
}

fn start(app: &mut LightcraftApp, command: &'static str, p: &Value) -> Result<Value, String> {
    if app.linked_library.culling.is_some() {
        return Err(crate::i18n::tr("Wait until the photos being compared are done, or stop it in the activity list").into());
    }
    similar::no_search_running(&app.session)?;
    let named = p.get("ids").is_some_and(|ids| !ids.is_null());
    let several = command != "library.findSimilar" && app.session.selection.ids.len() > 1;
    let mut ids =
        if named || several { app.session.targets(&json!({"ids": p.get("ids")})).map_err(|e| e.to_string())? } else { app.session.visible_cloned() };
    let mut params = if p.is_object() { p.clone() } else { json!({}) };
    if command == "library.findSimilar" {
        let one = match p.get("id") {
            Some(_) => app.session.targets(&json!({"id": p["id"]})).map_err(|e| e.to_string())?.first().copied(),
            None => app.session.active(),
        };
        let one = one.filter(|id| app.session.catalog.photo(*id).is_some()).ok_or("library.findSimilar: no photo")?;
        params["id"] = json!(one.0);
        ids.push(one);
    }
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id) && app.session.catalog.photo(*id).is_some_and(|p| !p.is_video() && !p.deleted));
    if ids.is_empty() {
        return Err(crate::i18n::tr("There are no photos to compare here").into());
    }
    if command == "library.findDuplicates" {
        similar::duplicates_wanted(&params, ids.len()).map_err(|e| e.to_string())?; // before pictures are made for nothing
    }
    params["ids"] = ids.iter().map(|id| id.0).collect();
    let (count, cancel) = (ids.len(), Arc::new(AtomicBool::new(false)));
    let row = app.session.activity.start(similar::KIND, crate::i18n::tr(title(command)), Cancel::Flag(cancel.clone()));
    row.progress(0, count as u64);
    ids.reverse();
    let library = app.session.library_generation();
    app.linked_library.culling =
        Some(Waiting { command, params, library, count, later: ids, part: Vec::new(), rest: Vec::new(), asked: Vec::new(), cancel, row });
    Ok(json!({"background": true, "count": count}))
}

/// Every frame: ask for the next pictures, and measure once all have come or can't.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(mut waiting) = app.linked_library.culling.take() else { return };
    if waiting.cancel.load(Ordering::Relaxed) || waiting.library != app.session.library_generation() {
        return; // its row goes with it
    }
    if waiting.part.is_empty() {
        let from = waiting.later.len().saturating_sub(PART);
        waiting.part = waiting.later.split_off(from);
        // (what was measured before needs no picture)
        waiting.rest = waiting.part.iter().filter(|id| !app.session.linked_measured(**id)).copied().collect();
    }
    waiting.asked.retain(|id| crate::linked_library::waits_for_picture(app, *id));
    let begin = std::time::Instant::now();
    // (most may be there already: as many as fit in a frame)
    while waiting.asked.len() < AT_ONCE && begin.elapsed().as_millis() < 5 {
        let Some(id) = waiting.rest.pop() else { break };
        if crate::linked_library::waits_for_picture(app, id) {
            waiting.asked.push(id);
        } else {
            app.session.use_stand_in(id);
        }
    }
    if waiting.rest.is_empty() && waiting.asked.is_empty() {
        if let Err(e) = measure(app, waiting) {
            app.toast_error(ctx, e);
        }
        ctx.request_repaint();
        return;
    }
    let left = waiting.later.len() + waiting.rest.len() + waiting.asked.len();
    waiting.row.progress(waiting.count.saturating_sub(left) as u64, waiting.count as u64);
    if waiting.rest.is_empty() || waiting.asked.len() >= AT_ONCE {
        // (each picture that comes wakes the window, and this sees it a frame later)
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    } else {
        ctx.request_repaint();
    }
    app.linked_library.culling = Some(waiting);
}

fn measure(app: &mut LightcraftApp, waiting: Waiting) -> Result<(), String> {
    let Waiting { command, params, library, count, later, part, cancel, row, .. } = waiting;
    drop(row);
    let reads = app.session.linked_unmeasured(&part);
    let total = reads.len() as u64;
    let (flag, stopped) = (cancel.clone(), cancel.clone());
    let work = move |task: lightcraft_engine::activity::TaskHandle| {
        task.progress(0, total);
        cull::measure(reads, &flag, &|done| task.progress(done as u64, total))
    };
    let done = move |app: &mut LightcraftApp, ctx: &egui::Context, found| {
        if app.session.library_generation() != library {
            return;
        }
        app.session.keep_linked_scores(found);
        if stopped.load(Ordering::Relaxed) {
            return;
        }
        if !later.is_empty() {
            let row = app.session.activity.start(similar::KIND, crate::i18n::tr(title(command)), Cancel::Flag(stopped.clone()));
            let (part, rest, asked) = Default::default();
            app.linked_library.culling = Some(Waiting { command, params, library, count, later, part, rest, asked, cancel: stopped, row });
            ctx.request_repaint();
            return;
        }
        if command == "library.findDuplicates" {
            // all is known now, but comparing takes a while too
            if let Err(e) = crate::find_similar::duplicates(app, &params) {
                app.toast_error(ctx, e);
            }
            return;
        }
        // (the session's own: the window's would begin again)
        let ran = match command {
            "library.findSimilar" => app.session.execute_fn(command, |s| s.similar_linked(&params)),
            _ => app.session.execute(command, &params),
        };
        match ran {
            Ok(answer) => told(app, ctx, command, &answer),
            Err(e) => app.toast_error(ctx, e.to_string()),
        }
    };
    crate::tasks::spawn_tracked(app, crate::i18n::tr(title(command)), similar::KIND, cancel, work, done)
}

fn told(app: &mut LightcraftApp, ctx: &egui::Context, command: &str, answer: &Value) {
    let count = |key: &str| answer[key].as_array().map_or(0, Vec::len);
    let (text, unread) = match command {
        "photo.analyze" => {
            let (n, groups) = (count("photos"), answer["groups"].as_u64().unwrap_or(0));
            (crate::i18n::tr_format!("Photos scored: {n}. Bursts found: {groups} · Window → Bursts", n = n, groups = groups), count("failed"))
        }
        _ => {
            app.ui.view = app.ui.grid();
            let n = count("photos");
            (crate::i18n::tr_format!("{n} similar photo{} · View → Clear Filters to see all", if n == 1 { "" } else { "s" }, n = n), 0)
        }
    };
    if unread > 0 {
        app.toast_error(ctx, crate::find_similar::left_out(text, unread as u64));
    } else {
        app.toast(ctx, text);
    }
}
