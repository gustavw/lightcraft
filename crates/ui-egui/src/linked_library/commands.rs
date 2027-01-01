//! The commands of a linked library that need the window: they ask a person, or hand work to the provider's threads.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use lightcraft_catalog::{Photo, PhotoId};
use lightcraft_engine::activity::{Cancel, Unit};
use lightcraft_engine::linked::cache::{DEFAULT_LIMIT, Fetch, Fetched, Job};
use lightcraft_engine::linked::edit;
use lightcraft_engine::linked::provider::{Ability, EditError};
use lightcraft_engine::linked::worker::Wanted;
use lightcraft_engine::linked::{asset_of, dir_for, fetched_dir, fetched_path, linked, provider_of};
use serde_json::{Value, json};

use super::rules::keeps_edits;
use super::{Asked, CLEAR, CLOSE, DELETE, DEVELOP, EARLIER, FAVOURITE, FETCH, OPEN, PUT_BACK, Question, REJECTED, REVERT, SAVE, is_open, name};
use crate::LightcraftApp;

/// Run a command of a linked library, or one that is another there than in an ordinary library; `None`: it isn't one. One that
/// makes no sense there is refused.
pub fn run(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if let Err(why) = super::check(app, id) {
        return Some(Err(why));
    }
    if let Some(answer) = super::developing::after_saving(app, id, p) {
        return Some(answer);
    }
    Some(match id {
        OPEN => open(app, p),
        FETCH => fetch(app, p),
        CLEAR => clear(app, p),
        DEVELOP => keeps_edits(app).and_then(|()| develop(app, p)),
        SAVE => keeps_edits(app).and_then(|()| save(app, p)),
        REVERT => keeps_edits(app).and_then(|()| revert(app, p)),
        CLOSE => close(app, p),
        FAVOURITE => favourite(app, p),
        EARLIER => earlier(app),
        REJECTED => review_rejected(app),
        DELETE if is_open(app) => delete(app, p),
        _ if is_open(app) => return super::developing::hold(app, id, p).or_else(|| super::cull::run(app, id, p)),
        crate::find_similar::DUPLICATES => crate::find_similar::duplicates(app, p),
        _ => return None,
    })
}

/// `linkedLibrary.open {provider?}`: open a provider's linked library, made when it isn't there. `provider` may be
/// left out when there is one.
fn open(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let all = &app.session.linked.providers;
    let known = all.iter().map(|p| p.info().id).collect::<Vec<_>>().join(", ");
    let provider = match (p.get("provider").and_then(Value::as_str), &all[..]) {
        (_, []) => return Err("no other photo library can be browsed in this program".into()),
        (Some(id), _) => all.iter().find(|p| p.info().id == id).ok_or_else(|| format!("no provider `{id}` ({known})"))?,
        (None, [only]) => only,
        (None, _) => return Err(format!("`provider` is required ({known})")),
    };
    provider.available()?;
    let info = provider.info();
    if linked(&app.session).and_then(|dir| provider_of(&app.session, dir)).is_some_and(|open| open.info().id == info.id) {
        // (without its thread nothing is under way)
        if app.linked_library.live.is_some() {
            super::developing::may_leave(app)?;
        }
        app.linked_library.library = None; // follow again, after a refusal
        return Ok(Value::Null);
    }
    let dir = dir_for(&info).ok_or("there is no Pictures folder to keep the library in")?;
    crate::panels::settings::open_library(app, &json!({"path": dir.to_string_lossy()}))
}

/// `linkedLibrary.fetchOriginals {ids?}`: copy originals from the provider, over the network where they are only there.
fn fetch(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let ids = app.session.targets(p).map_err(|e| e.to_string())?;
    let count = originals(app, &ids, false)?;
    if count == 0 {
        return Err("select the photos whose originals to fetch".into());
    }
    Ok(json!({"started": count}))
}

/// Fetch the originals of `ids`, to `develop` them or to read them. How many.
pub(super) fn originals(app: &mut LightcraftApp, ids: &[PhotoId], develop: bool) -> Result<usize, String> {
    let library = linked(&app.session).ok_or("no linked library is open")?.to_path_buf();
    let photos = ids.iter().filter_map(|id| app.session.catalog.photo(*id));
    // (a shared one can be fetched, but there is nowhere to save an edit of it)
    let photos = photos.filter(|p| !develop || !(p.local || p.is_video() || p.deleted || edit::is_open(p)));
    let wanted: Vec<Wanted> = photos.filter_map(|p| Some(Wanted { asset: asset_of(p)?, file: fetched_path(&library, p)? })).collect();
    let count = wanted.len();
    if count > 0 {
        let limit = app.session.linked_originals_limit().unwrap_or(DEFAULT_LIMIT);
        ask(app, wanted, limit, develop)?;
    }
    Ok(count)
}

/// `linkedLibrary.develop {ids?}`: fetch originals and open the photos for developing, with the settings of an edit
/// that LightCraft saved. Nothing changes at the provider.
fn develop(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let ids = app.session.targets(p).map_err(|e| e.to_string())?;
    match originals(app, &ids, true)? {
        0 if super::rules::shared_selected(app) => Err(super::rules::fields_note(app)),
        0 => Err(crate::i18n::tr("Select photos that are not open for developing already").into()),
        count => Ok(json!({"started": count})),
    }
}

fn opened(app: &LightcraftApp, p: &Value) -> Result<Vec<PhotoId>, String> {
    let ids = app.session.open_linked(p).map_err(|e| e.to_string())?;
    if ids.is_empty() { Err(crate::i18n::tr("Select photos that are open for developing").into()) } else { Ok(ids) }
}

pub(super) fn question(app: &mut LightcraftApp, question: Question, ids: &[PhotoId]) -> Result<Value, String> {
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    let library = app.session.library_generation();
    app.ui.dialog = Some(crate::state::Dialog::LinkedLibrary(Asked { question, ids: ids.clone(), library }));
    Ok(json!({"asks": question, "ids": ids}))
}

fn flag(p: &Value, key: &str) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// `linkedLibrary.save {ids?, replace?}`: save the edits of open photos to the provider. Asks first when that would
/// replace an edit made by something else, unless `replace`.
fn save(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let ids = opened(app, p)?;
    let theirs = if flag(p, "replace") { Vec::new() } else { app.session.linked_elsewhere(&ids) };
    if !theirs.is_empty() {
        return question(app, Question::Replace, &theirs);
    }
    save_edits(app, &ids, flag(p, "replace"))
}

/// Start saving the edits of open photos `ids`.
fn save_edits(app: &mut LightcraftApp, ids: &[PhotoId], replace: bool) -> Result<Value, String> {
    saving(app, ids, replace, Doing::Save)
}

/// As [`save_edits`], for a save that nobody asked for.
pub(super) fn save_by_itself(app: &mut LightcraftApp, ids: &[PhotoId]) -> Result<Value, String> {
    saving(app, ids, false, Doing::SaveByItself)
}

fn saving(app: &mut LightcraftApp, ids: &[PhotoId], replace: bool, doing: Doing) -> Result<Value, String> {
    idle(app)?;
    let saves = app.session.save_linked(ids, replace).map_err(|e| e.to_string())?;
    let title = crate::i18n::tr_format!("Saving to {name}", name = name(app));
    start(app, &title, doing, |cancel| Job::Save(saves, cancel))?;
    Ok(json!({"started": ids.len()}))
}

/// Save the next edit of a photo that was hidden before that was done. Whether one is being saved.
pub(super) fn save_hidden(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    let Some(save) = app.session.next_hidden_save() else { return false };
    let title = crate::i18n::tr_format!("Saving to {name}", name = name(app));
    let begun = save.and_then(|save| start(app, &title, Doing::SaveHidden, |cancel| Job::Save(vec![save], cancel)));
    match begun {
        Ok(()) => true,
        Err(why) => {
            let failed = vec![(String::new(), why)];
            hidden_saved(app, ctx, &Fetched { failed, ..Fetched::default() });
            false
        }
    }
}

/// What [`save_hidden`] began has ended. The photo is not named: it was hidden.
fn hidden_saved(app: &mut LightcraftApp, ctx: &egui::Context, done: &Fetched) {
    match app.session.end_hidden_save() {
        Ok(true) => {}
        Ok(false) => {
            log::warn!("linked library: the edit of a hidden photo was not saved");
            let why = match done.failed.first() {
                Some((_, why)) => why.clone(),
                None if done.cancelled => EditError::Cancelled.to_string(),
                None => EditError::Changed.to_string(),
            };
            let text = crate::i18n::tr_format!(
                "A photo was hidden before its edit was saved: {why}. The settings are kept, and are back when the photo is shown again and you open it",
                why = why
            );
            app.toast_error(ctx, text);
        }
        Err(e) => app.toast_error(ctx, e.to_string()),
    }
}

/// `linkedLibrary.revert {ids?, confirmed?}`: remove the edits at the provider, so that it shows the originals.
/// Asks first, unless `confirmed`.
fn revert(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let ids = app.session.targets(p).map_err(|e| e.to_string())?;
    let photos = ids.iter().filter_map(|id| app.session.catalog.photo(*id)).filter(|p| !p.is_video() && !p.deleted);
    let photos: Vec<_> = photos.filter_map(|p| Some((p.id, (asset_of(p)?, p.file_name.clone())))).collect();
    if !is_open(app) || photos.is_empty() {
        return Err(crate::i18n::tr("Select the photos to revert").into());
    }
    let (ids, photos): (Vec<_>, Vec<_>) = photos.into_iter().unzip();
    if !flag(p, "confirmed") {
        return question(app, Question::Revert, &ids);
    }
    let title = crate::i18n::tr_format!("Reverting in {name}", name = name(app));
    start(app, &title, Doing::Revert, |cancel| Job::Revert(photos, cancel))?;
    app.session.expect_linked(&ids).map_err(|e| e.to_string())?;
    Ok(json!({"started": ids.len()}))
}

/// `linkedLibrary.close {ids?, discard?}`: show the provider's picture of open photos again. Asks first when settings
/// that are not saved would be lost, unless `discard`.
fn close(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let ids = opened(app, p)?;
    idle(app)?; // (a save under way is for the photos as they are)
    if !flag(p, "discard") && ids.iter().any(|id| app.session.unsaved_linked(*id)) {
        return question(app, Question::Discard, &ids);
    }
    let closed = app.session.close_linked(&ids).map_err(|e| e.to_string())?;
    Ok(json!({"closed": closed}))
}

/// `photo.delete {ids?}` in a linked library: ask whether to delete the photos at the provider. Always asks.
fn delete(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let ids = app.session.targets(p).map_err(|e| e.to_string())?;
    let there = |id: &PhotoId| app.session.catalog.photo(*id).is_some_and(|p| !p.deleted && asset_of(p).is_some());
    let ids: Vec<PhotoId> = ids.into_iter().filter(there).collect();
    if ids.iter().any(|id| app.session.catalog.photo(*id).is_some_and(|p| p.local)) {
        return Err(crate::i18n::tr(lightcraft_engine::linked::policy::SHARED).into());
    }
    if ids.is_empty() {
        return Err(crate::i18n::tr("Select the photos to delete").into());
    }
    if !app.session.linked_can(Ability::Delete) {
        let text = match app.session.linked_lets() {
            Some(_) => crate::i18n::tr_format!("This program doesn't delete photos in {name}. Delete them there", name = name(app)),
            None => crate::i18n::tr_format!("Photos in {name} can't be deleted from here now", name = name(app)),
        };
        return Err(text);
    }
    idle(app)?;
    question(app, Question::Delete, &ids)
}

impl Question {
    /// The dialog's body.
    pub fn body(self, app: &LightcraftApp, ui: &mut egui::Ui, ids: &mut Vec<u64>) {
        ui.label(self.text(app, ids.len()));
        if self == Self::PutBack {
            earlier_rows(app, ui, ids);
        }
    }
    /// Do it, for photos `ids` of the library it was asked in.
    pub fn answer(self, app: &mut LightcraftApp, ids: &[u64], library: u64) -> Result<Value, String> {
        if library != app.session.library_generation() {
            return Ok(Value::Null); // another one opened meanwhile: the question was not about its photos
        }
        match self {
            Self::Replace => app.run(SAVE, json!({"ids": ids, "replace": true})),
            Self::Revert => app.run(REVERT, json!({"ids": ids, "confirmed": true})),
            Self::Discard => app.run(CLOSE, json!({"ids": ids, "discard": true})),
            // (no command does this: a program can only have the question asked)
            Self::Delete => delete_now(app, ids),
            Self::PutBack if ids.is_empty() => Err(crate::i18n::tr("Choose at least one change").into()),
            Self::PutBack => app.run(PUT_BACK, json!({"ids": ids})),
        }
    }
}

/// The person said yes.
fn delete_now(app: &mut LightcraftApp, ids: &[u64]) -> Result<Value, String> {
    let assets: Vec<String> = ids.iter().filter_map(|id| asset_of(app.session.catalog.photo(PhotoId(*id))?)).collect();
    let title = crate::i18n::tr_format!("Deleting in {name}", name = name(app));
    start(app, &title, Doing::Delete, |_| Job::Delete(assets))?;
    Ok(json!({"started": ids.len()}))
}

/// `linkedLibrary.favourite {ids?, on?}`: mark photos as favourites at the provider, or not. Without `on`, off when
/// all of them are. The star rating stays.
fn favourite(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let ids = app.session.targets(p).map_err(|e| e.to_string())?;
    let album = app.session.linked_favourites().filter(|_| app.session.linked_can(Ability::Favourite));
    let album = album.ok_or_else(|| crate::i18n::tr_format!("Favorites in {name} can't be changed now", name = name(app)))?;
    if ids.iter().any(|id| app.session.catalog.photo(*id).is_some_and(|p| p.local)) {
        return Err(crate::i18n::tr(lightcraft_engine::linked::policy::SHARED).into());
    }
    let held = |id| app.session.catalog.album(album).is_some_and(|a| a.photos.contains(id));
    let on = p.get("on").and_then(Value::as_bool).unwrap_or_else(|| !ids.iter().all(held));
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    app.run(if on { "album.addPhotos" } else { "album.removePhotos" }, json!({"id": album.0, "ids": ids}))?;
    Ok(json!({"favourite": on}))
}

/// `linkedLibrary.clearOriginals {limit?}`: delete the copies. With `limit` (bytes) keep the latest used within it,
/// now and from here on. Nothing changes at the provider.
fn clear(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    linked(&app.session).ok_or("no linked library is open")?;
    let limit = match p.get("limit") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or("`limit` is a number of bytes")?),
    };
    ask(app, Vec::new(), limit.unwrap_or(0), false)?;
    if limit.is_some() {
        app.session.set_linked_originals_limit(limit).map_err(|e| e.to_string())?;
    }
    Ok(json!({"started": true}))
}

/// `linkedLibrary.earlierValues`: ask which changes to put back.
fn earlier(app: &mut LightcraftApp) -> Result<Value, String> {
    let answer = app.session.execute("linkedLibrary.changes", &json!({})).map_err(|e| e.to_string())?;
    let row = |c: &Value| {
        let names: Vec<&str> = c["names"].as_array()?.iter().filter_map(Value::as_str).collect();
        let count = c["photos"].as_u64()? + c["albums"].as_u64()?;
        let more = count.saturating_sub(names.len() as u64);
        let more = if more > 0 { format!(" +{more}") } else { String::new() };
        let at = c["at"].as_str()?.replace('T', " ");
        // (what happens to the values tells two changes of one photo apart)
        let values = c["values"].as_str().map(|v| format!(" · {v}")).unwrap_or_default();
        Some((c["id"].as_u64()?, format!("{at} · {} · {}{more}{values}", crate::i18n::tr(c["title"].as_str()?), names.join(", "))))
    };
    let rows: Vec<_> = answer["changes"].as_array().into_iter().flatten().filter_map(row).collect();
    if rows.is_empty() {
        return Err(crate::i18n::tr("There are no earlier values to put back").into());
    }
    let count = rows.len();
    app.linked_library.earlier = rows;
    let library = app.session.library_generation();
    app.ui.dialog = Some(crate::state::Dialog::LinkedLibrary(Asked { question: Question::PutBack, ids: Vec::new(), library }));
    Ok(json!({"changes": count}))
}

fn earlier_rows(app: &LightcraftApp, ui: &mut egui::Ui, chosen: &mut Vec<u64>) {
    use craft::ui::choice::Checkbox;
    use craft::ui::contract::{Bind, Props as _, Show as _};
    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        for (id, text) in &app.linked_library.earlier {
            let mut on = chosen.contains(id);
            let shown = Checkbox::new(Bind::bound(&mut on)).id_salt(("earlier", id)).label(text.clone()).show(ui);
            crate::widgets::register_response(format!("check:earlier:{id}"), shown.response.rect, &shown.response);
            chosen.retain(|c| c != id);
            if on {
                chosen.push(*id);
            }
        }
    });
}

/// `linkedLibrary.reviewRejected`: show the rejected photos and select them. Deleting them is a step of its own, which
/// asks.
fn review_rejected(app: &mut LightcraftApp) -> Result<Value, String> {
    let rejected = |p: &&Arc<Photo>| p.flag == lightcraft_catalog::Flag::Reject && p.in_library();
    let count = app.session.catalog.photos().filter(rejected).count();
    let all_shown = |app: &mut LightcraftApp| app.session.visible().len() >= count;
    if count == 0 {
        return Err(crate::i18n::tr("No photos are rejected").into());
    }
    app.run("library.source", json!({"kind": "all"}))?;
    app.run("library.clearFilter", json!({}))?;
    app.run("library.filter", json!({"flag": "reject"}))?;
    // (a closed stack shows one of those it holds)
    if !all_shown(app) {
        app.run("stack.expandAll", json!({}))?;
    }
    app.run("library.selectAll", json!({}))?;
    app.ui.view = app.ui.grid();
    Ok(json!({"photos": app.session.selection.ids.len()}))
}

const NOT_FOLLOWED: &str = "the photos can't be reached; choose the library again in File > Browse Another Photo Library";

pub(super) fn idle(app: &LightcraftApp) -> Result<(), String> {
    if app.linked_library.originals.is_some() {
        return Err(crate::i18n::tr("Wait until the originals being fetched, saved or cleared are done").into());
    }
    Ok(())
}

/// Fetch originals, or only bring those there are within `limit`.
fn ask(app: &mut LightcraftApp, wanted: Vec<Wanted>, limit: u64, develop: bool) -> Result<(), String> {
    let dir = fetched_dir(linked(&app.session).ok_or("no linked library is open")?);
    let probe = lightcraft_engine::cmd::reload::file_probe(&app.session).ok_or("files can't be read here")?;
    let keep = app.session.linked_in_use();
    let (doing, title) = match (wanted.is_empty(), develop) {
        (true, _) => (Doing::Clear, crate::i18n::tr("Clearing originals")),
        (_, true) => (Doing::Develop, crate::i18n::tr("Fetching originals")),
        _ => (Doing::Fetch, crate::i18n::tr("Fetching originals")),
    };
    start(app, title, doing, |cancel| Job::Fetch(Fetch { wanted, cancel, limit, dir, probe, keep, develop }))
}

/// What the thread for originals is doing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Doing {
    Fetch,
    Develop,
    Save,
    /// It was not asked for, so what is asked for meanwhile waits for it ([`super::developing::after_saving`]).
    SaveByItself,
    /// As that, of a photo that was hidden before its edit was saved.
    SaveHidden,
    Revert,
    Clear,
    Delete,
}

/// Hand the thread for originals its next job, one at a time.
fn start(app: &mut LightcraftApp, title: &str, doing: Doing, job: impl FnOnce(Arc<AtomicBool>) -> Job) -> Result<(), String> {
    idle(app)?;
    let live = app.linked_library.live.as_ref().ok_or(NOT_FOLLOWED)?;
    let cancel = Arc::new(AtomicBool::new(false));
    if !live.run(job(cancel.clone())) {
        return Err(NOT_FOLLOWED.into());
    }
    let row = app.session.activity.start("linkedOriginals", title, Cancel::Flag(cancel.clone()));
    row.set_unit(Unit::Percent);
    app.linked_library.originals = Some((doing, row, cancel));
    Ok(())
}

/// Say how a job for originals went.
pub(super) fn fetched(app: &mut LightcraftApp, ctx: &egui::Context, done: &Fetched) {
    let Some((job, ..)) = app.linked_library.originals.take() else { return };
    if job == Doing::SaveHidden {
        return hidden_saved(app, ctx, done);
    }
    super::developing::saved(app);
    say(app, ctx, job, done);
    if job == Doing::Develop {
        super::developing::opened(app, ctx);
    }
}

fn say(app: &mut LightcraftApp, ctx: &egui::Context, job: Doing, done: &Fetched) {
    // (not one that was hidden meanwhile: that is told of by itself)
    let ids: Vec<PhotoId> = done.conflicts.iter().filter_map(|asset| app.session.linked_photo(asset)).collect();
    if !ids.is_empty() {
        if app.ui.dialog.is_none() {
            let _ = question(app, Question::Replace, &ids);
        } else {
            // (never in the place of what the user is answering)
            app.toast_error(
                ctx,
                crate::i18n::tr_format!(
                    "Not saved, as {name} has other edits: {n}. You are asked when you next leave them",
                    name = name(app),
                    n = ids.len()
                ),
            );
        }
    }
    let (provider, n) = (name(app), done.fetched);
    if let Some((photo, why)) = done.failed.first() {
        log::warn!("linked library: not done: {:?}", done.failed.iter().map(|(_, why)| why).collect::<Vec<_>>());
        let n = done.failed.len();
        let text = match job {
            Doing::Save | Doing::SaveByItself | Doing::SaveHidden => {
                crate::i18n::tr_format!("Not saved: {n}. {name}: {why}", n = n, name = photo, why = why)
            }
            Doing::Delete => crate::i18n::tr_format!("Deleting in {name}: {why}", name = provider, why = why),
            Doing::Revert => crate::i18n::tr_format!("Not reverted: {n}. {name}: {why}", n = n, name = photo, why = why),
            Doing::Fetch | Doing::Develop | Doing::Clear => {
                crate::i18n::tr_format!("Originals not fetched: {n}. {name}: {why}", n = n, name = photo, why = why)
            }
        };
        app.toast_error(ctx, text);
        return;
    }
    let size = crate::panels::notices::size_words(done.cached);
    let text = match job {
        Doing::Save | Doing::SaveByItself if n == 0 && done.cancelled => {
            crate::i18n::tr_format!("Stopped: your edit is not saved to {name}. It is saved with your next change", name = provider)
        }
        // (the question above says why there is none)
        Doing::Save if n == 0 => return,
        // (after each pause: the row that is shown meanwhile says enough)
        Doing::SaveByItself | Doing::SaveHidden => return,
        // what was said of a photo as it was opened stays
        Doing::Develop if !done.cancelled => return,
        Doing::Save => crate::i18n::tr_format!("Saved to {name}: {n}", name = provider, n = n),
        Doing::Revert => crate::i18n::tr_format!("Reverted in {name}: {n}", name = provider, n = n),
        Doing::Delete => {
            crate::i18n::tr_format!("Deleted in {name}: {n}. Undo doesn't bring them back: recover them there", name = provider, n = n)
        }
        Doing::Clear => crate::i18n::tr_format!("Fetched originals now take {size}", size = size),
        Doing::Fetch | Doing::Develop if done.cancelled => crate::i18n::tr_format!("Stopped. Originals fetched: {n}", n = n),
        Doing::Fetch | Doing::Develop => crate::i18n::tr_format!("Originals fetched: {n}. They take {size}", n = n, size = size),
    };
    super::rules::note(app, ctx, text);
}
