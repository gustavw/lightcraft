//! Apple Photos in the window (docs/apple-photos-integration.md): opens the companion library,
//! runs the thread that follows Photos while it is open, and has it make the pictures that are on
//! screen. The work itself is in [`lightcraft_engine::linked`].

use serde_json::Value;

use crate::LightcraftApp;

/// The command that opens the companion library.
pub const OPEN: &str = "photosLibrary.open";
/// The command that copies originals out of Apple Photos.
pub const FETCH: &str = "photosLibrary.fetchOriginals";
/// The command that deletes those copies.
pub const CLEAR: &str = "photosLibrary.clearOriginals";

/// Window commands that are right while Apple Photos is open: the view, the panels, the app itself. By prefix, or whole.
const ALLOWED: &[&str] = &[
    "app.about",
    "app.artcraft",
    "app.checkForUpdates",
    "app.clearRecentLibraries",
    "app.discord",
    "app.displayProfile",
    "app.feedback",
    "app.github",
    "app.help",
    "app.language.",
    "app.newLibrary",
    "app.openLibrary",
    "app.openLogFolder",
    "app.openSamModelFolder",
    "app.quit",
    "app.recentLibraries",
    "app.reportBug",
    "app.resetShortcuts",
    "app.setShortcut",
    "app.settings",
    "app.shortcuts",
    "app.systemInfo",
    "app.website",
    "app.whatsNew",
    "compare.",
    "dialog.allMetadata",
    "folder.",
    "library.selectOnlyActive",
    "map.copyCoordinates",
    "map.filterBar",
    "map.find",
    "map.fit",
    "map.hoverCard",
    "map.legend",
    "map.location.select",
    "map.location.show",
    "map.locationFilter",
    "map.navigator",
    "map.navigatorWidth",
    "map.setView",
    "map.settings",
    "map.show",
    "map.state",
    "map.toolbar",
    "map.zoomIn",
    "map.zoomOut",
    "panel.",
    "photo.labelBlue",
    "photo.labelGreen",
    "photo.labelRed",
    "photo.labelYellow",
    "photo.setReference",
    "photo.showInMap",
    "photosLibrary.",
    "section.",
    "slideshow.",
    "tool.done",
    "ui.",
    "view.",
];

/// Refuse command `id` while Apple Photos is open and it has no place there. The engine checks its own commands
/// ([`lightcraft_engine::linked::policy`]); the window's never reach it, and an export would write the
/// small picture that stands in for the original.
pub fn check(app: &LightcraftApp, id: &str) -> Result<(), String> {
    let allowed = || ALLOWED.iter().any(|a| if a.ends_with('.') { id.starts_with(a) } else { id == *a });
    if !is_open(app) || lightcraft_engine::linked::policy::allows(id) || allowed() {
        return Ok(());
    }
    Err(crate::i18n::tr("Not available for photos in Apple Photos yet. Nothing was changed.").into())
}

/// Said of a photo whose original is not on this Mac.
pub const IN_CLOUD: &str = "Original only in iCloud";

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub struct State;

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::{LightcraftApp, Value};

    pub fn available(_: &LightcraftApp) -> bool {
        false
    }
    pub fn is_open(_: &LightcraftApp) -> bool {
        false
    }
    pub fn open(_: &mut LightcraftApp) -> Result<Value, String> {
        Err("Apple Photos is only available on macOS".into())
    }
    pub fn fetch(app: &mut LightcraftApp, _: &Value) -> Result<Value, String> {
        open(app)
    }
    pub fn clear(app: &mut LightcraftApp, _: &Value) -> Result<Value, String> {
        open(app)
    }
    pub fn tick(_: &mut LightcraftApp, _: &egui::Context) {}
    pub fn only_in_cloud(_: &LightcraftApp, _: &lightcraft_catalog::Photo) -> bool {
        false
    }
    pub fn original_note(_: &LightcraftApp, _: &lightcraft_catalog::Photo) -> Option<&'static str> {
        None
    }
    pub fn waits_for_picture(_: &mut LightcraftApp, _: lightcraft_catalog::PhotoId) -> bool {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use imp::State;
pub use imp::{available, clear, fetch, is_open, only_in_cloud, open, original_note, tick, waits_for_picture};

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use lightcraft_catalog::{Photo, PhotoId};
    use lightcraft_engine::activity::{Cancel, TaskGuard, Unit};
    use lightcraft_engine::linked::cache::{DEFAULT_LIMIT, Fetch, Fetched};
    use lightcraft_engine::linked::sync::State as Followed;
    use lightcraft_engine::linked::worker::{Event, Live, Wanted};
    use lightcraft_engine::linked::{asset_of, companion, default_dir, fetched_dir, fetched_path, photokit, stand_in_made, stand_in_path};
    use lightcraft_engine::smart;
    use serde_json::json;

    use super::{LightcraftApp, Value};
    use crate::render::Slot;

    /// Starts the thread, from a change token, with the stand-ins' folder and the call that wakes the window.
    pub type Start = Box<dyn Fn(Vec<u8>, PathBuf, Box<dyn Fn() + Send + Sync>) -> std::io::Result<Live>>;

    /// When a picture that failed is asked for again: the Mac may be online by then.
    const RETRY: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 1 } else { 30 });

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Picture {
        Asked,
        Made,
        /// Not to be had now; the grid shows its ordinary mark, and it is asked for again after [`RETRY`].
        Failed(std::time::Instant),
    }

    /// Where a photo's original is.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Place {
        /// Asked, or Photos doesn't say.
        Unknown,
        OnThisMac,
        Cloud,
        /// A copy is in the cache.
        Fetched,
    }

    enum Job {
        Fetch(TaskGuard),
        Clear,
    }

    #[derive(Default)]
    pub struct State {
        /// Used instead of PhotoKit (tests).
        pub start: Option<Start>,
        /// Whether this process may open Apple Photos, asked once.
        allowed: std::cell::OnceCell<bool>,
        /// The library ([`lightcraft_engine::Session::library_generation`]) the rest is about, and whether it is the
        /// companion library.
        library: Option<(u64, bool)>,
        live: Option<Live>,
        /// The activity row, until the catalog follows Photos.
        syncing: Option<TaskGuard>,
        /// What the thread for originals is doing, and what stops it.
        originals: Option<(Job, Arc<AtomicBool>)>,
        pictures: HashMap<PathBuf, (PhotoId, Picture)>,
        /// By asset, of the photos shown so far.
        places: std::cell::RefCell<HashMap<String, Place>>,
    }

    impl State {
        /// Stop following Photos, and a fetch with it.
        fn stop(&mut self) {
            if let Some((_, cancel)) = self.originals.take() {
                cancel.store(true, Ordering::Relaxed);
            }
            (self.live, self.syncing) = (None, None);
        }
    }

    /// Whether this build and account may open Apple Photos (the guard's checks that need no PhotoKit).
    pub fn available(app: &LightcraftApp) -> bool {
        let live = &app.linked_library;
        live.start.is_some() || *live.allowed.get_or_init(|| preflight().is_ok())
    }

    #[cfg(target_os = "macos")]
    fn preflight() -> Result<(), String> {
        photokit::preflight().map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    fn preflight() -> Result<(), String> {
        Err("Apple Photos is only available on macOS".into())
    }

    /// Whether the companion library is open.
    pub fn is_open(app: &LightcraftApp) -> bool {
        // (asked every frame: the answer is kept until another library opens)
        match app.linked_library.library {
            Some((library, companion)) if library == app.session.library_generation() => companion,
            _ => companion(&app.session).is_some(),
        }
    }

    /// `photosLibrary.open`: open the companion library, made when it isn't there.
    pub fn open(app: &mut LightcraftApp) -> Result<Value, String> {
        if app.linked_library.start.is_none() {
            preflight()?;
        }
        if is_open(app) {
            app.linked_library.library = None; // follow again, after a refusal
            return Ok(Value::Null);
        }
        let dir = default_dir().ok_or("there is no Pictures folder to keep the library in")?;
        crate::panels::settings::open_library(app, &json!({"path": dir.to_string_lossy()}))
    }

    /// `photosLibrary.fetchOriginals {ids?}`: copy originals out of Photos, from iCloud where they are only there.
    pub fn fetch(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let library = companion(&app.session).ok_or("open Apple Photos first")?.to_path_buf();
        let ids = app.session.targets(p).map_err(|e| e.to_string())?;
        let photos = ids.iter().filter_map(|id| app.session.catalog.photo(*id));
        let wanted: Vec<Wanted> = photos.filter_map(|p| Some(Wanted { asset: asset_of(p)?, file: fetched_path(&library, p)? })).collect();
        if wanted.is_empty() {
            return Err("select the photos whose originals to fetch".into());
        }
        let count = wanted.len();
        let limit = Followed::load(&library).originals_limit.unwrap_or(DEFAULT_LIMIT);
        ask(app, wanted, limit)?;
        Ok(json!({"started": count}))
    }

    /// `photosLibrary.clearOriginals {limit?}`: delete the copies. With `limit` (bytes) keep the latest used within it,
    /// now and from here on. Nothing in Photos changes.
    pub fn clear(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let library = companion(&app.session).ok_or("open Apple Photos first")?.to_path_buf();
        let limit = match p.get("limit") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_u64().ok_or("`limit` is a number of bytes")?),
        };
        ask(app, Vec::new(), limit.unwrap_or(0))?;
        if limit.is_some() {
            let mut state = Followed::load(&library);
            state.originals_limit = limit;
            state.save(&library).map_err(|e| e.to_string())?;
        }
        Ok(json!({"started": true}))
    }

    /// Hand the thread for originals its next job, one at a time.
    fn ask(app: &mut LightcraftApp, wanted: Vec<Wanted>, limit: u64) -> Result<(), String> {
        if app.linked_library.originals.is_some() {
            return Err("originals are already being fetched or cleared".into());
        }
        let library = companion(&app.session).ok_or("open Apple Photos first")?;
        let dir = fetched_dir(library);
        let probe = lightcraft_engine::cmd::reload::file_probe(&app.session).ok_or("files can't be read here")?;
        let live = app.linked_library.live.as_ref().ok_or("Apple Photos is not being followed; choose Browse Apple Photos")?;
        let cancel = Arc::new(AtomicBool::new(false));
        let fetches = !wanted.is_empty();
        if !live.fetch(Fetch { wanted, cancel: cancel.clone(), limit, dir, probe }) {
            return Err("Apple Photos can't be reached; choose Browse Apple Photos to try again".into());
        }
        let job = if fetches {
            let row = app.session.activity.start("appleOriginals", crate::i18n::tr("Fetching originals"), Cancel::Flag(cancel.clone()));
            row.set_unit(Unit::Percent);
            Job::Fetch(row)
        } else {
            Job::Clear
        };
        app.linked_library.originals = Some((job, cancel));
        Ok(())
    }

    /// Say how a job for originals went.
    fn fetched(app: &mut LightcraftApp, ctx: &egui::Context, done: &Fetched) {
        let Some((job, _)) = app.linked_library.originals.take() else { return };
        let size = crate::panels::notices::size_words(done.cached);
        if let Some((name, why)) = done.failed.first() {
            log::warn!("Apple Photos: originals not fetched: {:?}", done.failed);
            let n = done.failed.len();
            let text = crate::i18n::tr_format!("Originals not fetched: {n}. {name}: {why}", n = n, name = name, why = why);
            app.toast_error(ctx, text);
        } else if matches!(job, Job::Clear) {
            app.toast(ctx, crate::i18n::tr_format!("Fetched originals now take {size}", size = size));
        } else if done.cancelled {
            app.toast(ctx, crate::i18n::tr_format!("Stopped. Originals fetched: {n}", n = done.fetched));
        } else {
            app.toast(ctx, crate::i18n::tr_format!("Originals fetched: {n}. They take {size}", n = done.fetched, size = size));
        }
    }

    /// Every frame: start or stop following Photos with the library, and apply what came.
    pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
        let library = app.session.library_generation();
        if app.linked_library.library.is_none_or(|(l, _)| l != library) {
            let dir = companion(&app.session).map(std::path::Path::to_path_buf);
            let live = &mut app.linked_library;
            live.stop();
            live.pictures.clear();
            live.places.borrow_mut().clear();
            live.library = Some((library, dir.is_some()));
            if let Some(dir) = dir
                && let Err(e) = follow(app, ctx, &dir)
            {
                app.toast_error(ctx, e);
            }
        }
        // photos dropped before a library was open wait for one that takes them: not this one
        if is_open(app)
            && !app.waiting_import.files.is_empty()
            && let Err(e) = super::check(app, "library.import")
        {
            app.waiting_import = Default::default();
            app.toast_error(ctx, e);
        }
        retry(app);
        // a few events a frame: a large library arrives in many steps
        for _ in 0..8 {
            let Some(event) = app.linked_library.live.as_ref().and_then(Live::poll) else { return };
            apply(app, ctx, event);
        }
        ctx.request_repaint();
    }

    /// Forget pictures that failed a while ago; those on screen are then asked for again.
    fn retry(app: &mut LightcraftApp) {
        let mut again = Vec::new();
        app.linked_library.pictures.retain(|_, (id, picture)| {
            let due = matches!(picture, Picture::Failed(at) if at.elapsed() >= RETRY);
            if due {
                again.push(*id);
            }
            !due
        });
        for id in again {
            app.renderer.retry_thumb(id);
        }
    }

    fn follow(app: &mut LightcraftApp, ctx: &egui::Context, dir: &std::path::Path) -> Result<(), String> {
        let (token, stand_ins) = (Followed::load(dir).token, smart::dir(dir));
        let ctx = ctx.clone();
        let wake: Box<dyn Fn() + Send + Sync> = Box::new(move || ctx.request_repaint_of(egui::ViewportId::ROOT));
        let started = match &app.linked_library.start {
            Some(start) => start(token, stand_ins, wake),
            #[cfg(target_os = "macos")]
            None => Live::start(photokit::open, token, stand_ins, wake),
            #[cfg(not(target_os = "macos"))]
            None => return preflight(),
        };
        app.linked_library.live = Some(started.map_err(|e| format!("Apple Photos: {e}"))?);
        app.linked_library.syncing = Some(app.session.activity.start("photosLibrary", crate::i18n::tr("Reading Apple Photos"), Cancel::No));
        Ok(())
    }

    fn apply(app: &mut LightcraftApp, ctx: &egui::Context, event: Event) {
        match event {
            Event::Refused(why) => {
                app.linked_library.stop();
                app.toast_error(ctx, crate::i18n::tr_format!("Apple Photos can't be shown: {why}", why = why.to_string()));
            }
            Event::Sync(batch) => {
                if let Err(e) = app.session.apply_apple_photos(*batch) {
                    // the token was not kept: the next start finds what is missing
                    app.linked_library.stop();
                    app.toast_error(ctx, e.to_string());
                }
            }
            Event::UpToDate => app.linked_library.syncing = None,
            Event::Fetching { at, total } => {
                if let Some((Job::Fetch(row), _)) = &app.linked_library.originals {
                    row.progress((at * 100.0 / total.max(1) as f64) as u64, 100);
                }
            }
            Event::Place(asset, here) => {
                let place = here.map_or(Place::Unknown, |here| if here { Place::OnThisMac } else { Place::Cloud });
                // (an answer that comes after the original did is out of date)
                if let Some(known) = app.linked_library.places.borrow_mut().get_mut(&asset).filter(|p| **p == Place::Unknown) {
                    *known = place;
                }
            }
            Event::Original(asset, info) => {
                app.linked_library.places.borrow_mut().insert(asset.clone(), Place::Fetched);
                if let Err(e) = app.session.apply_apple_original(&asset, *info) {
                    // stop there: a count of what was fetched must not take this message's place
                    if let Some((_, cancel)) = app.linked_library.originals.take() {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    app.toast_error(ctx, e.to_string());
                }
            }
            Event::Fetched(done) => {
                // copies came, or went to make room: looked for again when shown
                app.linked_library.places.borrow_mut().clear();
                fetched(app, ctx, &done);
            }
            Event::StandIn(wanted, made) => {
                let Some((id, picture)) = app.linked_library.pictures.get_mut(&wanted.file) else { return };
                let id = *id;
                if app.session.catalog.photo(id).is_none() {
                    // hidden in Photos meanwhile: nothing of it is kept
                    let _ = std::fs::remove_file(&wanted.file);
                    app.linked_library.pictures.remove(&wanted.file);
                    return;
                }
                match made {
                    Ok(()) => {
                        *picture = Picture::Made;
                        stand_in_made(&app.session, &wanted.file);
                        app.renderer.retry_thumb(id);
                        if app.session.active() == Some(id) {
                            app.renderer.forget(Slot::Main);
                            app.renderer.forget(Slot::Preview);
                        }
                    }
                    Err(e) => {
                        *picture = Picture::Failed(std::time::Instant::now());
                        ctx.request_repaint_after(RETRY);
                        log::warn!("Apple Photos: a picture could not be made: {e}");
                    }
                }
            }
        }
    }

    /// Where the original of `photo` is; asked the first time. `None`: not a photo of Apple Photos.
    fn place(app: &LightcraftApp, photo: &Photo) -> Option<Place> {
        if !is_open(app) {
            return None;
        }
        let asset = asset_of(photo)?;
        let mut places = app.linked_library.places.borrow_mut();
        if let Some(place) = places.get(&asset) {
            return Some(*place);
        }
        let place = if fetched_path(companion(&app.session)?, photo)?.exists() {
            Place::Fetched
        } else {
            // (without the thread it is asked again once there is one)
            app.linked_library.live.as_ref()?.locate(asset.clone());
            Place::Unknown
        };
        places.insert(asset, place);
        Some(place)
    }

    /// Whether the original of `photo` is in iCloud and neither in Photos on this Mac nor fetched.
    pub fn only_in_cloud(app: &LightcraftApp, photo: &Photo) -> bool {
        place(app, photo) == Some(Place::Cloud)
    }

    /// What the Info panel says of the original; `None`: not a photo of Apple Photos.
    pub fn original_note(app: &LightcraftApp, photo: &Photo) -> Option<&'static str> {
        asset_of(photo).filter(|_| is_open(app))?;
        Some(match place(app, photo) {
            Some(Place::Cloud) => super::IN_CLOUD,
            Some(Place::Fetched) => "Original fetched from Apple Photos",
            _ => "Original in Apple Photos",
        })
    }

    /// Whether photo `id` is an Apple Photos one whose picture is still to come: it is asked for,
    /// and there is nothing to render until it has.
    pub fn waits_for_picture(app: &mut LightcraftApp, id: PhotoId) -> bool {
        if app.linked_library.live.is_none() {
            return false;
        }
        let Some(photo) = app.session.catalog.photo(id).filter(|p| !p.is_video()) else { return false };
        let (Some(asset), Some(file)) = (asset_of(photo), stand_in_path(&app.session, photo)) else { return false };
        let live = &mut app.linked_library;
        let known = live.pictures.get(&file).map(|(_, p)| *p);
        let picture = known.unwrap_or_else(|| {
            let there = file.exists();
            if !there && let Some(thread) = &live.live {
                thread.want(Wanted { asset, file: file.clone() });
            }
            let picture = if there { Picture::Made } else { Picture::Asked };
            live.pictures.insert(file, (id, picture));
            picture
        });
        picture == Picture::Asked
    }
}

#[cfg(test)]
#[path = "tests/linked_library.rs"]
mod tests;
