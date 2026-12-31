//! Find Likely Duplicates in the app: as Find Similar Photos ([`super`]), but the photos are also compared on the worker
//! thread, since each is compared with all the others.

use super::{Arc, AtomicBool, End, LightcraftApp, Ordering, Outcome, Sender, Value, control, json, similar};

pub const DUPLICATES: &str = "library.findDuplicates";

fn start(app: &mut LightcraftApp, p: &Value, end: impl FnOnce(&mut LightcraftApp, &egui::Context, End) + Send + 'static) -> Result<usize, String> {
    similar::no_search_running(&app.session).map_err(|why| format!("{DUPLICATES}: {why}"))?;
    let label = crate::i18n::tr("Find Likely Duplicates");
    let (search, reads) = similar::plan_duplicates(&mut app.session, p).map_err(|e| e.to_string())?;
    let count = reads.len();
    let library = app.session.library_generation();
    let cancel = Arc::new(AtomicBool::new(false));
    let (flag, stopped) = (cancel.clone(), cancel.clone());
    let work = move |task: lightcraft_engine::activity::TaskHandle| {
        let total = count as u64;
        task.progress(0, total);
        lightcraft_engine::guard::catch(label, || {
            let found = similar::measure(reads, &flag, &|done| task.progress(done as u64, total));
            let groups = similar::group(&search, &found, &flag);
            (search, found, groups)
        })
    };
    let done = move |app: &mut LightcraftApp,
                     ctx: &egui::Context,
                     found: Result<(similar::Duplicates, Vec<similar::Signature>, similar::Groups), String>| {
        let ended = match found {
            _ if app.session.library_generation() != library => End::Dropped("another library was opened before the search ended"),
            Err(e) => End::Failed(e),
            Ok((search, found, groups)) => {
                similar::keep(&mut app.session, found);
                if stopped.load(Ordering::Relaxed) {
                    End::Dropped("the search was stopped")
                } else {
                    match app.session.execute_fn(DUPLICATES, |s| similar::show_duplicates(s, &search, groups)) {
                        Ok(answer) => End::Found(answer),
                        Err(e) => End::Failed(e.to_string()),
                    }
                }
            }
        };
        end(app, ctx, ended);
    };
    crate::tasks::spawn_tracked(app, label, similar::KIND, cancel, work, done)?;
    Ok(count)
}

/// `library.findDuplicates` from a menu, as [`command`].
pub fn duplicates(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let count = start(app, p, |app, ctx, end| match end {
        End::Found(answer) => {
            app.ui.view = app.ui.grid();
            app.toast(ctx, text(&answer));
        }
        End::Dropped(_) => {}
        End::Failed(e) => app.toast(ctx, e),
    })?;
    Ok(json!({"background": true, "count": count}))
}

/// For the control channel: `Some` when command `id` is a search that is ours to run, or to leave to [`crate::linked_library`].
pub fn on_worker(app: &mut LightcraftApp, ctx: &egui::Context, id: &str, p: &Value, req: &control::ControlRequest) -> Option<Option<Outcome>> {
    if crate::linked_library::is_open(app) && matches!(id, "library.findSimilar" | DUPLICATES) {
        return Some(None); // (its pictures come from the provider first)
    }
    (id == DUPLICATES).then(|| {
        ctx.request_repaint();
        Some(ask_duplicates(app, p, req.reply.clone()))
    })
}

/// `library.findDuplicates` from the control channel, as [`ask`].
fn ask_duplicates(app: &mut LightcraftApp, p: &Value, reply: Sender<Value>) -> Outcome {
    let started = start(app, p, move |_, _, end| {
        let answer = match end {
            End::Found(answer) => control::success(answer),
            End::Dropped(why) => control::failure(format!("{DUPLICATES}: {why}")),
            End::Failed(e) => control::failure(e),
        };
        let _ = reply.send(answer);
    });
    match started {
        Ok(_) => Outcome::Later,
        Err(e) => Outcome::Done(control::failure(e)),
    }
}

fn text(answer: &Value) -> String {
    let groups = answer["groups"].as_array().map(Vec::as_slice).unwrap_or_default();
    let n: usize = groups.iter().filter_map(Value::as_array).map(Vec::len).sum();
    let text = crate::i18n::tr_format!(
        "Photos that look the same: {n}, in groups: {groups} · View → Clear Filters to see all",
        n = n,
        groups = groups.len()
    );
    left_out(text, answer["unread"].as_u64().unwrap_or(0))
}

/// `text`, and how many photos it is not about: never as if all of them had been looked at.
pub fn left_out(text: String, unread: u64) -> String {
    if unread == 0 {
        return text;
    }
    let more = crate::i18n::tr_format!("Left out, as their pictures could not be read: {n}", n = unread);
    format!("{text}. {more}")
}
