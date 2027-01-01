//! Developing without a Save: the first change to a photo fetches its original and is made then, and the edit is saved
//! after each pause. The photo is closed once it is left and the provider's picture of that edit is here. A photo with such an edit is opened as it is shown next to the controls, so that they have its
//! settings. The commands that do each step by itself are in [`super::commands`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lightcraft_catalog::PhotoId;
use lightcraft_develop::DevelopSettings;
use lightcraft_engine::linked::edit::Closing;
use lightcraft_engine::linked::{asset_of, edit, policy};
use serde_json::{Value, json};

use super::commands::{Doing, idle, originals, question, save_by_itself, save_hidden};
use super::rules::keeps_edits;
use super::{CLEAR, CLOSE, DELETE, DEVELOP, FETCH, Question, REVERT, SAVE, is_open, name};
use crate::LightcraftApp;
use crate::docking::Panel;
use crate::state::{RightPanel, ViewMode};

/// An edit is saved once it has not changed for this long, or for as long as the last save took if that is more: each is a
/// whole new picture, and making them one after the other would slow down what the person does.
const PAUSE: Duration = Duration::from_millis(1500);

/// The longest pause that is waited for.
const LONGEST: Duration = Duration::from_secs(10);

/// How long a photo that was left is kept open for the provider's picture of its edit. Closed before that, it would show
/// the picture from before for a moment.
const FOR_PICTURE: Duration = Duration::from_secs(10);

/// In the grid without the controls, where a photo is turned for example, it may be long until another one is chosen: there
/// it is closed once nothing has changed for this long.
const SETTLED: Duration = Duration::from_secs(5);

/// The most photos that a change opens. More would be a long download that nobody asked for by name.
const MOST: usize = 20;

/// How long a photo is shown before its settings are fetched: those that are only passed are left alone.
const LOOKED_AT: Duration = Duration::from_millis(300);

/// The commands that are run again once the original is here: they say all there is to do. A brush stroke or a crop was
/// drawn on another picture.
const AGAIN: &[&str] = &[
    SET,
    "develop.auto",
    "develop.autoFix",
    "develop.autoSync",
    "develop.copy",
    "develop.paste",
    "develop.pastePrevious",
    "develop.profile",
    "develop.reset",
    "develop.treatment",
    "develop.wb",
    "photo.flipHorizontal",
    "photo.flipVertical",
    "photo.rotateLeft",
    "photo.rotateRight",
    "preset.apply",
];
/// Sets a control to a value.
const SET: &str = "develop.set";

/// Changes that wait for the originals of `ids`.
struct Held {
    ids: Vec<PhotoId>,
    steps: Vec<(String, Value)>,
    /// Something was done that can't be done again for the person.
    lost: bool,
    fetching: bool,
}

/// The photo that is shown next to the controls.
struct Looked {
    id: PhotoId,
    asset: String,
    since: Instant,
    /// The provider has been asked whose edit it has.
    asked: bool,
    /// It has one of LightCraft's.
    ours: bool,
    /// It is, or was, open. One that is closed again or can't be opened is left so until it is chosen anew.
    done: bool,
}

/// The settings of an open photo in use, since when they are as they are, and whether that has been dealt with.
struct Settled {
    settings: Arc<DevelopSettings>,
    since: Instant,
    done: bool,
}

#[derive(Default)]
pub struct Developing {
    looked: Option<Looked>,
    held: VecDeque<Held>,
    /// The settings that a save has been tried for since the photo was chosen.
    tried: HashMap<PhotoId, Arc<DevelopSettings>>,
    settled: HashMap<PhotoId, Settled>,
    /// The open photos that were in use the last time.
    used: HashSet<PhotoId>,
    /// Those that were left, since when they could be closed.
    closing: HashMap<PhotoId, Instant>,
    /// When the save that runs by itself was begun, and how long the last one took.
    saving: Option<Instant>,
    took: Duration,
    /// Commands that were given meanwhile.
    after: VecDeque<(String, Value)>,
    /// The open photos, as of a count of commits, and when that count was new.
    open: Option<(u64, Instant, Vec<PhotoId>)>,
}

impl Developing {
    /// The provider's answer: whether what it shows for `asset` is LightCraft's edit.
    pub(super) fn found(&mut self, asset: &str, ours: bool) {
        if let Some(looked) = self.looked.as_mut().filter(|l| l.asked && l.asset == asset) {
            looked.ours = ours;
        }
    }
    /// Whether `asset` is opened because it is shown, and nothing was asked for.
    pub(super) fn comes_back(&self, asset: &str) -> bool {
        self.looked.as_ref().is_some_and(|l| l.ours && l.asset == asset)
    }
}

/// Whether command `id` is for an original, so that a finished picture won't do.
fn needs_original(id: &str) -> bool {
    match id {
        "tool.done" | "tool.none" | "tool.wbOptions" | "tool.enablePainting" | "tool.keywordPainter" => false,
        _ => id.starts_with("tool.") || policy::develops(id) && !policy::allows(id),
    }
}

/// Keep command `id` until the originals it needs are here, and see to it that they come. `None`: it can run now, or is
/// the engine's to refuse.
pub(super) fn hold(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if !needs_original(id) {
        return None;
    }
    let ids = wanted(app, id, p);
    let photos: Vec<_> = ids.iter().filter_map(|id| app.session.catalog.photo(*id)).collect();
    if photos.iter().all(|p| edit::is_open(p)) || photos.iter().any(|p| p.local) {
        return None;
    }
    // (a press on a slider is no change yet, and there is none to end or take back)
    if id.ends_with("Interaction") {
        return Some(Ok(Value::Null));
    }
    if photos.iter().any(|p| p.is_video() || p.deleted) {
        return Some(Err(crate::i18n::tr("Only photos can be developed, and not deleted ones").into()));
    }
    if ids.len() > MOST {
        return Some(Err(crate::i18n::tr_format!("Choose at most {n} photos at a time: their originals are fetched first", n = MOST)));
    }
    if let Err(why) = keeps_edits(app) {
        return Some(Err(why));
    }
    let queue = &mut app.linked_library.developing.held;
    let at = queue.iter().position(|h| h.ids == ids).unwrap_or(queue.len());
    if at == queue.len() {
        queue.push_back(Held { ids: ids.clone(), steps: Vec::new(), lost: false, fetching: false });
    }
    if let Some(held) = queue.get_mut(at) {
        held.add(id, p);
    }
    Some(Ok(json!({"opening": ids.iter().map(|id| id.0).collect::<Vec<_>>()})))
}

/// The photos that command `id` is for. A tool is for the one that is shown.
fn wanted(app: &LightcraftApp, id: &str, p: &Value) -> Vec<PhotoId> {
    let named = if id.starts_with("tool.") { Vec::new() } else { app.session.targets(p).unwrap_or_default() };
    let mut ids: Vec<PhotoId> = named.into_iter().chain(app.session.active()).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

impl Held {
    fn add(&mut self, id: &str, p: &Value) {
        if !id.starts_with("tool.") && !AGAIN.contains(&id) {
            self.lost = true;
            return;
        }
        let mut p = p.clone();
        if let Some(p) = p.as_object_mut() {
            p.remove("interaction"); // (it will be over)
        }
        // of a slider that is dragged, only where it ends
        let same = |(other, q): &&mut (String, Value)| id == SET && other == SET && controls(q) == controls(&p);
        match self.steps.iter_mut().find(same) {
            Some(step) => step.1 = p,
            None => self.steps.push((id.to_owned(), p)),
        }
    }
}

/// Which controls a [`SET`] sets, and for which photos.
fn controls(p: &Value) -> (&Value, &Value, Vec<&String>) {
    (&p["control"], &p["ids"], p["values"].as_object().into_iter().flatten().map(|(k, _)| k).collect())
}

/// Every frame: fetch what changes wait for, then save and close what has been left. One thing at a time.
pub(super) fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    if !is_open(app) {
        return;
    }
    note_looked(app);
    if app.session.interaction_serial().is_some() || idle(app).is_err() {
        return;
    }
    if save_hidden(app, ctx) {
        return;
    }
    if let Some(held) = app.linked_library.developing.held.front_mut() {
        held.fetching = true;
        let ids = held.ids.clone();
        match originals(app, &ids, true) {
            Ok(0) => opened(app, ctx), // open by now
            Ok(_) => {}
            Err(why) => {
                app.linked_library.developing.held.pop_front();
                app.toast_error(ctx, why);
            }
        }
        return;
    }
    if app.ui.dialog.is_some() {
        return;
    }
    if let Some((id, p)) = app.linked_library.developing.after.pop_front() {
        if let Err(why) = app.run(&id, p) {
            app.toast_error(ctx, why);
        }
        return;
    }
    leave(app, ctx);
    look(app, ctx);
}

/// Keep a command that needs the thread for originals while that saves an edit by itself: the person didn't start that, and
/// should not be told to wait for it. `None`: it can run now.
pub(super) fn after_saving(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let saves = app.linked_library.originals.as_ref().is_some_and(|(doing, ..)| matches!(doing, Doing::SaveByItself | Doing::SaveHidden));
    // (a revert asks first, which needs no waiting)
    let asks = id == REVERT && p.get("confirmed").and_then(Value::as_bool) != Some(true);
    if !saves || asks || ![CLEAR, CLOSE, DELETE, DEVELOP, FETCH, REVERT, SAVE].contains(&id) {
        return None;
    }
    let mut p = if p.is_object() { p.clone() } else { json!({}) };
    if id != CLEAR {
        // those that are chosen now, and not later
        match app.session.targets(&p) {
            Ok(ids) => p["ids"] = ids.iter().map(|id| id.0).collect(),
            Err(why) => return Some(Err(why.to_string())),
        }
    }
    app.linked_library.developing.after.push_back((id.to_owned(), p));
    Some(Ok(json!({"waiting": true})))
}

/// A job of the thread for originals has ended.
pub(super) fn saved(app: &mut LightcraftApp) {
    let developing = &mut app.linked_library.developing;
    if let Some(begun) = developing.saving.take() {
        developing.took = begun.elapsed();
    }
}

/// Whether the panel that has the controls is on screen. It is beside the grid too, and not only in Detail.
fn tools_drawn(app: &LightcraftApp) -> bool {
    crate::docking::drawn_exposed(app, Panel::Tools)
}

/// Whether the chosen photo's settings can be seen: closed then, it would seem to have none.
fn settings_drawn(app: &LightcraftApp) -> bool {
    use RightPanel::{Crop, Edit, Masking, Negative, Profiles, RedEye, Remove};
    tools_drawn(app) && matches!(app.ui.right, Edit | Profiles | Crop | Remove | Masking | RedEye | Negative)
}

/// Note which photo is shown next to the controls, and whether it has been open. Every frame, also while something is
/// saved: one that is closed right after must not come back.
fn note_looked(app: &mut LightcraftApp) {
    let controls = tools_drawn(app) && matches!(app.ui.right, RightPanel::Edit | RightPanel::Profiles);
    let photo = app.session.active().filter(|_| controls).and_then(|id| app.session.catalog.photo(id));
    let photo = photo.filter(|p| !(p.local || p.deleted || p.is_video())).and_then(|p| Some((p.id, asset_of(p)?, edit::is_open(p))));
    let looked = &mut app.linked_library.developing.looked;
    let Some((id, asset, open)) = photo else {
        *looked = None;
        return;
    };
    match looked {
        Some(looked) if looked.id == id => looked.done |= open,
        _ => *looked = Some(Looked { id, asset, since: Instant::now(), asked: false, ours: false, done: open }),
    }
}

/// Open the photo that is shown next to the controls when it has an edit of LightCraft's: they would otherwise say that
/// nothing is set.
fn look(app: &mut LightcraftApp, ctx: &egui::Context) {
    let busy = app.linked_library.originals.is_some();
    let Some(looked) = app.linked_library.developing.looked.as_mut().filter(|l| !l.done && !busy) else { return };
    if let Some(left) = LOOKED_AT.checked_sub(looked.since.elapsed()) {
        return ctx.request_repaint_after(left);
    }
    if !looked.asked {
        // (without the thread it is asked once there is one)
        if let Some(live) = &app.linked_library.live {
            live.locate(looked.asset.clone());
            looked.asked = true;
        }
    } else if looked.ours {
        looked.done = true;
        let id = looked.id;
        if let Err(why) = originals(app, &[id], true) {
            app.toast_error(ctx, why);
        }
    }
}

/// The fetch for the first of what waits has ended: do what was asked for.
pub(super) fn opened(app: &mut LightcraftApp, ctx: &egui::Context) {
    if !app.linked_library.developing.held.front().is_some_and(|h| h.fetching) {
        return; // it was asked for by itself
    }
    let Some(held) = app.linked_library.developing.held.pop_front() else { return };
    let photos: Vec<_> = held.ids.iter().filter_map(|id| app.session.catalog.photo(*id)).cloned().collect();
    if photos.len() < held.ids.len() || !photos.iter().all(|p| edit::is_open(p)) {
        return; // why has been said
    }
    let edited = photos.iter().any(|p| p.edited.is_some());
    // what was seen when the change was made was another program's picture, and is not what it would be made to
    let elsewhere = !app.session.linked_elsewhere(&held.ids).is_empty();
    let mut lost = held.lost;
    for (id, p) in held.steps {
        if wanted(app, &id, &p) != held.ids {
            let text = crate::i18n::tr("Not changed, since other photos were chosen before the original was here");
            return app.toast_error(ctx, text);
        }
        // (a control showed no value while the picture was finished, so what it was set to says nothing)
        if !id.starts_with("tool.") && (elsewhere || edited && id == SET) {
            lost = true;
        } else if let Err(why) = app.run(&id, p) {
            return app.toast_error(ctx, why);
        }
    }
    if elsewhere && !edited {
        let text = crate::i18n::tr_format!("Its edit in {name} was made by another program: you start from the original", name = name(app));
        super::rules::note(app, ctx, text);
    } else if edited && lost {
        super::rules::note(app, ctx, crate::i18n::tr("Your settings are back. Change them from here"));
    } else if lost {
        super::rules::note(app, ctx, crate::i18n::tr("The original is here. Make the change again"));
    }
}

/// Save the edits of open photos after a pause, and close those that are no longer in use.
fn leave(app: &mut LightcraftApp, ctx: &egui::Context) {
    let (commits, settings) = (app.session.commits(), settings_drawn(app));
    let developing = &mut app.linked_library.developing;
    if developing.open.as_ref().is_none_or(|o| o.0 != commits) {
        developing.open = Some((commits, Instant::now(), app.session.developing_linked()));
    }
    let Some((_, since, open)) = &developing.open else { return };
    if open.is_empty() {
        developing.forget();
        return;
    }
    let left = SETTLED.checked_sub(since.elapsed());
    let grid = !settings && matches!(app.ui.view, ViewMode::PhotoGrid | ViewMode::SquareGrid | ViewMode::People | ViewMode::Map);
    let in_use = |id: &PhotoId| (!grid || left.is_some()) && (app.session.selection.ids.contains(id) || app.session.active() == Some(*id));
    let (used, done): (Vec<PhotoId>, Vec<PhotoId>) = open.iter().copied().partition(in_use);
    if let (true, Some(left)) = (grid, left) {
        ctx.request_repaint_after(left);
    }
    // (one that is chosen anew may be tried again)
    developing.tried.retain(|id, _| developing.used.contains(id) || !used.contains(id));
    developing.used = used.iter().copied().collect();
    developing.settled.retain(|id, _| used.contains(id));
    developing.closing.retain(|id, _| done.contains(id));
    let (unsaved, saved): (Vec<_>, Vec<_>) = done.into_iter().partition(|id| app.session.unsaved_linked(*id));
    let close: Vec<PhotoId> = saved.into_iter().filter(|id| may_close(app, ctx, *id)).collect();
    if !close.is_empty()
        && let Err(e) = app.session.close_linked(&close)
    {
        return app.toast_error(ctx, e.to_string());
    }
    let next = unsaved.into_iter().find(|id| untried(app, *id));
    if let Some(id) = next.or_else(|| used.into_iter().find(|id| paused(app, ctx, *id))) {
        try_save(app, ctx, id);
    }
}

impl Developing {
    /// No photo is open.
    fn forget(&mut self) {
        self.tried.clear();
        self.settled.clear();
        self.used.clear();
        self.closing.clear();
    }
}

/// Whether the provider's picture of photo `id`, that was left, is here, or has been waited for long enough.
fn may_close(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId) -> bool {
    let since = *app.linked_library.developing.closing.entry(id).or_insert_with(Instant::now);
    let Some(left) = FOR_PICTURE.checked_sub(since.elapsed()).filter(|_| app.linked_library.live.is_some()) else { return true };
    let waits = match app.session.closing_linked(id) {
        Closing::Same => false,
        Closing::Outdated => true,
        Closing::New(photo) => super::pictures::waits_to_close(app, &photo),
    };
    if waits {
        ctx.request_repaint_after(left);
    }
    !waits
}

/// Whether the settings of photo `id`, which is in use, are to be saved now. Says so once for the same settings.
fn paused(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId) -> bool {
    let Some(settings) = app.session.catalog.photo(id).map(|p| p.develop.clone()) else { return false };
    let developing = &mut app.linked_library.developing;
    let pause = PAUSE.max(developing.took.min(LONGEST));
    let new = || Settled { settings: settings.clone(), since: Instant::now(), done: false };
    let settled = developing.settled.entry(id).or_insert_with(new);
    if settled.settings != settings {
        *settled = new();
    }
    // (a crop is not done as long as its frame is shown)
    if settled.done || app.ui.right == RightPanel::Crop {
        return false;
    }
    if let Some(left) = pause.checked_sub(settled.since.elapsed()) {
        ctx.request_repaint_after(left);
        return false;
    }
    settled.done = true;
    // whether to replace another program's edit is asked once, and not after each change
    let declined = developing.tried.contains_key(&id) && !app.session.linked_elsewhere(&[id]).is_empty();
    !declined && untried(app, id) && app.session.unsaved_linked(id)
}

/// Whether the settings of `id` have not been tried to be saved since it was chosen.
fn untried(app: &LightcraftApp, id: PhotoId) -> bool {
    let now = app.session.catalog.photo(id).map(|p| &p.develop);
    app.linked_library.developing.tried.get(&id) != now
}

fn try_save(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId) {
    let Some(settings) = app.session.catalog.photo(id).map(|p| p.develop.clone()) else { return };
    app.linked_library.developing.tried.insert(id, settings);
    let asked = if app.session.linked_elsewhere(&[id]).is_empty() { begin(app, &[id]) } else { question(app, Question::Replace, &[id]) };
    if let Err(why) = asked {
        app.toast_error(ctx, why);
    }
}

fn begin(app: &mut LightcraftApp, ids: &[PhotoId]) -> Result<Value, String> {
    let begun = save_by_itself(app, ids)?;
    app.linked_library.developing.saving = Some(Instant::now());
    Ok(begun)
}

/// Before the program ends: start saving an edit that is not saved, or say that something is not done. Those that can't be
/// saved have been told of, and stay in LightCraft.
pub fn before_quitting(app: &mut LightcraftApp) -> Option<String> {
    let idle = idle(app).is_ok(); // (else the list of activities has it)
    if idle && !app.linked_library.developing.held.is_empty() {
        return Some(crate::i18n::tr("Fetching originals").into());
    }
    if app.linked_library.live.is_some() && app.session.hidden_edits_wait() {
        return Some(crate::i18n::tr_format!("Saving to {name}", name = name(app)));
    }
    if idle && is_open(app) {
        let unsaved = app.session.developing_linked().into_iter().filter(|id| app.session.unsaved_linked(*id));
        let ids: Vec<PhotoId> = unsaved.filter(|id| untried(app, *id) && app.session.linked_elsewhere(&[*id]).is_empty()).collect();
        if !ids.is_empty() && begin(app, &ids).is_ok() {
            for id in ids {
                if let Some(photo) = app.session.catalog.photo(id) {
                    app.linked_library.developing.tried.insert(id, photo.develop.clone());
                }
            }
            return Some(crate::i18n::tr_format!("Saving to {name}", name = name(app)));
        }
    }
    super::sending(app)
}

/// Refuse to open another library while changes wait for the provider of this one, or for an original, or an edit is about
/// to be saved. One that can't be saved, or whose crop is not done, stays in LightCraft.
pub fn may_leave(app: &LightcraftApp) -> Result<(), String> {
    use Doing::{Delete, Revert, Save, SaveByItself, SaveHidden};
    let waits = "wait until your edit has been saved before switching libraries";
    match app.linked_library.originals.as_ref().map(|(doing, ..)| *doing) {
        Some(Save | SaveByItself | SaveHidden) => return Err(waits.into()),
        Some(Revert | Delete) => return Err("wait until your changes have been made before switching libraries".into()),
        // (without the threads nothing saves it, and its settings are noted)
        _ if app.linked_library.live.is_some() && app.session.hidden_edits_wait() => return Err(waits.into()),
        _ => {}
    }
    if !app.linked_library.developing.held.is_empty() {
        return Err("wait until the original of the photo you changed is here before switching libraries".into());
    }
    if super::sending(app).is_some() {
        return Err("wait until your changes have been sent before switching libraries".into());
    }
    let open = app.linked_library.developing.open.as_ref().filter(|_| app.linked_library.live.is_some() && app.ui.right != RightPanel::Crop);
    let soon = |id: &&PhotoId| untried(app, **id) && app.session.unsaved_linked(**id) && app.session.linked_elsewhere(&[**id]).is_empty();
    if open.is_some_and(|(_, _, ids)| ids.iter().any(|id| soon(&id))) { Err(waits.into()) } else { Ok(()) }
}
