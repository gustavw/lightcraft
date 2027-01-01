//! Follows the provider of the open linked library, every frame: hands its threads what was changed here, and applies
//! what they tell.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lightcraft_catalog::AlbumId;
use lightcraft_engine::activity::{Cancel, TaskGuard};
use lightcraft_engine::linked::send::{Changed, Next};
use lightcraft_engine::linked::worker::{Event, Live, Wanted};
use lightcraft_engine::linked::{linked, name_of, provider_of};

use super::commands::Doing;
use super::pictures::{self, Shown};
use super::{is_open, name};
use crate::LightcraftApp;

/// How long changes wait before an activity row says so.
const SHOWN_AFTER: Duration = Duration::from_secs(1);

/// How long a frame may take to apply what came. What is left waits for the next one.
const IN_A_FRAME: Duration = Duration::from_millis(8);

#[derive(Default)]
pub struct State {
    /// Identifier and name of the providers that can be used here, asked once.
    pub(super) usable: OnceCell<Vec<(String, String)>>,
    /// The library ([`lightcraft_engine::Session::library_generation`]) the rest is about, and the name of its
    /// provider when it is a linked library.
    pub(super) library: Option<(u64, Option<String>)>,
    pub(super) live: Option<Live>,
    /// The activity row, until the catalog follows the provider.
    syncing: Option<TaskGuard>,
    /// The job of the thread for originals, its activity row, and what stops it.
    pub(super) originals: Option<(Doing, TaskGuard, Arc<AtomicBool>)>,
    /// Since when changes have waited for the provider, and their activity row once that is long.
    sending: Option<(Instant, Option<TaskGuard>)>,
    /// The albums that only the provider changes, as of the last step of a sync.
    pub(super) read_only: HashSet<AlbumId>,
    pub(super) shown: Shown,
    pub(super) ahead: super::ahead::Ahead,
    pub(super) developing: super::developing::Developing,
    /// A culling command that waits for pictures.
    pub(crate) culling: Option<super::cull::Waiting>,
    /// The rows of [`Question::PutBack`], as they were when it was asked.
    pub(super) earlier: Vec<(u64, String)>,
}

impl State {
    /// Stop following the provider, and a fetch with it.
    fn stop(&mut self) {
        if let Some((_, _, cancel)) = self.originals.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        (self.live, self.syncing, self.sending) = (None, None, None);
    }
}

/// Every frame: start or stop following the provider with the library, and apply what came.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let library = app.session.library_generation();
    if app.linked_library.library.as_ref().is_none_or(|(l, _)| *l != library) {
        let dir = linked(&app.session).map(std::path::Path::to_path_buf);
        let live = &mut app.linked_library;
        live.stop();
        live.shown = Shown::default();
        live.ahead = Default::default();
        live.culling = None;
        live.developing = Default::default();
        live.library = Some((library, dir.as_deref().map(name_of)));
        app.session.stop_linked_changes();
        app.linked_library.read_only = app.session.linked_read_only();
        if let Some(dir) = dir
            && let Err(e) = follow(app, ctx, &dir)
        {
            app.toast_error(ctx, e);
        }
    }
    // photos dropped before a library was open wait for one that takes them: not this one
    if is_open(app)
        && !app.waiting_import.files.is_empty()
        && let Err(e) = super::rules::check(app, "library.import")
    {
        app.waiting_import = Default::default();
        app.toast_error(ctx, e);
    }
    pictures::tick(app);
    super::cull::tick(app, ctx);
    super::ahead::tick(app, ctx);
    super::developing::tick(app, ctx);
    // a large library arrives in many steps, of which a frame takes only what fits in it
    let begin = Instant::now();
    while begin.elapsed() < IN_A_FRAME {
        let Some(event) = app.linked_library.live.as_ref().and_then(Live::poll) else { return send(app, ctx) };
        apply(app, ctx, event);
    }
    ctx.request_repaint();
}

/// Hand the provider the next change made here.
fn send(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(live) = &app.linked_library.live else { return };
    match app.session.next_linked_change() {
        Some(Next::Send(change)) => live.change(change),
        Some(Next::Read(assets)) => live.read(assets),
        None => {}
    }
    if app.session.linked_waiting() == 0 {
        app.linked_library.sending = None;
        return;
    }
    let title = crate::i18n::tr_format!("Updating {name}", name = name(app));
    let (since, row) = app.linked_library.sending.get_or_insert_with(|| (Instant::now(), None));
    if row.is_none() {
        // most are made at once; one that takes long is many photos, or a question the person hasn't answered
        match SHOWN_AFTER.checked_sub(since.elapsed()) {
            Some(left) => ctx.request_repaint_after(left),
            None => *row = Some(app.session.activity.start("linkedChanges", &title, Cancel::No)),
        }
    }
}

/// Say what the provider refused; it is read from there again.
fn refused(app: &mut LightcraftApp, ctx: &egui::Context, done: &Changed) {
    let text = match (&done.refused, done.failed.first()) {
        (Some(why), _) => crate::i18n::tr_format!("Not changed in {name}: {why}", name = name(app), why = why),
        (_, Some((asset, why))) => {
            log::warn!("linked library: not changed: {:?}", done.failed.iter().map(|(_, why)| why).collect::<Vec<_>>());
            let photo = app.session.linked_photo(asset).and_then(|id| app.session.catalog.photo(id));
            let photo = photo.map_or_else(|| crate::i18n::tr("a photo that is no longer shown").into(), |p| p.file_name.clone());
            crate::i18n::tr_format!("Photos not changed: {n}. {name}: {why}", n = done.failed.len(), name = photo, why = why)
        }
        _ => return,
    };
    app.toast_error(ctx, text);
}

fn follow(app: &mut LightcraftApp, ctx: &egui::Context, dir: &std::path::Path) -> Result<(), String> {
    let Some(provider) = provider_of(&app.session, dir) else {
        return Err(crate::i18n::tr_format!("Photos from {name} can't be followed in this program", name = name(app)));
    };
    // photos left open with nothing unsaved needn't keep their originals
    app.session.close_saved_linked().map_err(|e| e.to_string())?;
    app.session.stop_hidden_saves().map_err(|e| e.to_string())?;
    let token = app.session.follow_linked(&provider.info()).map_err(|e| e.to_string())?;
    app.session.leave_out_linked_videos().map_err(|e| e.to_string())?;
    let ctx = ctx.clone();
    let live = Live::start(provider, token, dir, move || ctx.request_repaint_of(egui::ViewportId::ROOT));
    app.linked_library.live = Some(live.map_err(|e| e.to_string())?);
    let row = crate::i18n::tr_format!("Reading {name}", name = name(app));
    app.linked_library.syncing = Some(app.session.activity.start("linkedLibrary", &row, Cancel::No));
    Ok(())
}

/// Whether the photo of a fetched original was hidden or taken away meanwhile. Then nothing of it is kept.
fn gone(app: &mut LightcraftApp, wanted: &Wanted) -> bool {
    if app.session.linked_photo(&wanted.asset).is_some() {
        return false;
    }
    if let Err(e) = std::fs::remove_file(&wanted.file) {
        log::warn!("linked library: the original of a photo that is gone could not be deleted: {e}");
    }
    true
}

fn apply(app: &mut LightcraftApp, ctx: &egui::Context, event: Event) {
    match event {
        Event::Refused(why) => {
            app.linked_library.stop();
            app.session.stop_linked_changes();
            let text = crate::i18n::tr_format!("{name} can't be shown: {why}", name = name(app), why = why);
            app.toast_error(ctx, text);
        }
        Event::Trouble(why) => {
            app.linked_library.syncing = None;
            let text = crate::i18n::tr_format!("{name} can't be reached, and is asked again: {why}", name = name(app), why = why);
            app.toast_error(ctx, text);
        }
        Event::Sync(batch) => {
            let albums = batch.albums.is_some();
            let applied = app.session.apply_linked(*batch);
            if albums {
                app.linked_library.read_only = app.session.linked_read_only();
            }
            if let Err(e) = applied {
                // the token was not kept: the next start finds what is missing
                app.linked_library.stop();
                app.session.stop_linked_changes();
                app.toast_error(ctx, e.to_string());
            }
        }
        Event::Opened(can) => app.session.start_linked_changes(can),
        Event::Changed(done) => {
            refused(app, ctx, &done);
            if let Err(e) = app.session.answered_linked_change(&done) {
                app.toast_error(ctx, e.to_string());
            }
        }
        Event::UpToDate => {
            app.linked_library.syncing = None;
            super::ahead::look(app);
        }
        Event::Kept => app.linked_library.ahead.kept(),
        Event::Fetching { at, total } => {
            if let Some((_, row, _)) = &app.linked_library.originals {
                row.progress((at * 100.0 / total.max(1) as f64) as u64, 100);
            }
        }
        Event::Place { asset, here, ours } => {
            app.linked_library.shown.found(&asset, here);
            // (what could not be saved before it was hidden is as good as an edit there)
            let ours = ours || app.session.keeps_hidden_edit(&asset);
            app.linked_library.developing.found(&asset, ours);
        }
        Event::Original(wanted, _) if gone(app, &wanted) => {}
        Event::Original(Wanted { asset, .. }, info) => {
            app.linked_library.shown.fetched(asset.clone());
            if let Err(e) = app.session.apply_linked_original(&asset, *info) {
                // stop there: a count of what was fetched must not take this message's place
                if let Some((_, _, cancel)) = app.linked_library.originals.take() {
                    cancel.store(true, Ordering::Relaxed);
                }
                app.toast_error(ctx, e.to_string());
            }
        }
        Event::Develop(wanted, ..) if gone(app, &wanted) => app.toast_error(ctx, crate::i18n::tr("The photo is no longer there")),
        Event::Develop(Wanted { asset, .. }, info, edit) => {
            app.linked_library.shown.fetched(asset.clone());
            let back = app.session.keeps_hidden_edit(&asset);
            match app.session.develop_linked(&asset, &info, edit) {
                Ok(_) if back => super::rules::note(app, ctx, crate::i18n::tr("Your edit from before this photo was hidden is back")),
                // (its settings are on the controls, as when it was left)
                Ok(false) if app.linked_library.developing.comes_back(&asset) => {}
                Ok(false) => super::rules::note(app, ctx, crate::i18n::tr("Open for developing. Your changes are saved as you make them")),
                Ok(true) => {
                    let text =
                        crate::i18n::tr_format!("Its edit in {name} was made by another program: you start from the original", name = name(app));
                    super::rules::note(app, ctx, text);
                }
                Err(e) => app.toast_error(ctx, e.to_string()),
            }
        }
        Event::Saved(asset, now) => {
            if let Err(e) = app.session.saved_linked(&asset, &now).and_then(|()| app.session.saved_hidden(&asset, &now)) {
                app.toast_error(ctx, e.to_string());
            }
        }
        Event::Conflict(asset, revision) => {
            if let Err(e) = app.session.conflict_linked(&asset, revision) {
                app.toast_error(ctx, e.to_string());
            }
        }
        Event::Reverted(asset, now) => {
            if let Err(e) = app.session.reverted_hidden(&asset, &now).and_then(|()| app.session.reverted_linked(&asset, now)) {
                app.toast_error(ctx, e.to_string());
            }
        }
        // (made again when they are shown: nothing is noted of those that are there)
        Event::Trimmed => {}
        Event::Fetched(done) => {
            // copies came, or went to make room: looked for again when shown
            app.linked_library.shown.moved();
            super::commands::fetched(app, ctx, &done);
        }
        Event::Small(wanted, picture) => pictures::small(app, ctx, &wanted, picture),
        Event::StandIn(wanted, made) => pictures::made(app, ctx, &wanted, made),
    }
}
