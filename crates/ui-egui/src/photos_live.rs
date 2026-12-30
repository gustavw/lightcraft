//! Apple Photos in the window (docs/apple-photos-integration.md): opens the companion library,
//! runs the thread that follows Photos while it is open, and has it make the pictures that are on
//! screen. The work itself is in [`lightcraft_engine::apple_photos_live`].

use serde_json::Value;

use crate::LightcraftApp;

/// The command that opens the companion library.
pub const OPEN: &str = "app.applePhotos";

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
    pub fn tick(_: &mut LightcraftApp, _: &egui::Context) {}
    pub fn waits_for_picture(_: &mut LightcraftApp, _: lightcraft_catalog::PhotoId) -> bool {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use imp::State;
pub use imp::{available, is_open, open, tick, waits_for_picture};

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use lightcraft_catalog::PhotoId;
    use lightcraft_engine::activity::{Cancel, TaskGuard};
    use lightcraft_engine::apple_photos_live::sync::State as Followed;
    use lightcraft_engine::apple_photos_live::worker::{Event, Live, Wanted};
    use lightcraft_engine::apple_photos_live::{asset_of, companion, default_dir, photokit, stand_in_made, stand_in_path};
    use lightcraft_engine::smart;
    use serde_json::json;

    use super::{LightcraftApp, Value};
    use crate::render::Slot;

    /// Starts the thread, from a change token, with the stand-ins' folder and the call that wakes the window.
    pub type Start = Box<dyn Fn(Vec<u8>, PathBuf, Box<dyn Fn() + Send>) -> std::io::Result<Live>>;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Picture {
        Asked,
        Made,
        /// Not to be had now; the grid shows its ordinary mark.
        Failed,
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
        pictures: HashMap<PathBuf, (PhotoId, Picture)>,
    }

    /// Whether this build and account may open Apple Photos (the guard's checks that need no PhotoKit).
    pub fn available(app: &LightcraftApp) -> bool {
        let live = &app.photos_live;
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
        match app.photos_live.library {
            Some((library, companion)) if library == app.session.library_generation() => companion,
            _ => companion(&app.session).is_some(),
        }
    }

    /// `app.applePhotos`: open the companion library, made when it isn't there.
    pub fn open(app: &mut LightcraftApp) -> Result<Value, String> {
        if app.photos_live.start.is_none() {
            preflight()?;
        }
        if is_open(app) {
            app.photos_live.library = None; // follow again, after a refusal
            return Ok(Value::Null);
        }
        let dir = default_dir().ok_or("there is no Pictures folder to keep the library in")?;
        crate::panels::settings::open_library(app, &json!({"path": dir.to_string_lossy()}))
    }

    /// Every frame: start or stop following Photos with the library, and apply what came.
    pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
        let library = app.session.library_generation();
        if app.photos_live.library.is_none_or(|(l, _)| l != library) {
            let dir = companion(&app.session).map(std::path::Path::to_path_buf);
            let live = &mut app.photos_live;
            (live.live, live.syncing) = (None, None);
            live.pictures.clear();
            live.library = Some((library, dir.is_some()));
            if let Some(dir) = dir
                && let Err(e) = follow(app, ctx, &dir)
            {
                app.toast_error(ctx, e);
            }
        }
        // a few events a frame: a large library arrives in many steps
        for _ in 0..8 {
            let Some(event) = app.photos_live.live.as_ref().and_then(Live::poll) else { return };
            apply(app, ctx, event);
        }
        ctx.request_repaint();
    }

    fn follow(app: &mut LightcraftApp, ctx: &egui::Context, dir: &std::path::Path) -> Result<(), String> {
        let (token, stand_ins) = (Followed::load(dir).token, smart::dir(dir));
        let ctx = ctx.clone();
        let wake: Box<dyn Fn() + Send> = Box::new(move || ctx.request_repaint_of(egui::ViewportId::ROOT));
        let started = match &app.photos_live.start {
            Some(start) => start(token, stand_ins, wake),
            #[cfg(target_os = "macos")]
            None => Live::start(photokit::open, token, stand_ins, wake),
            #[cfg(not(target_os = "macos"))]
            None => return preflight(),
        };
        app.photos_live.live = Some(started.map_err(|e| format!("Apple Photos: {e}"))?);
        app.photos_live.syncing = Some(app.session.activity.start("applePhotos", crate::i18n::tr("Reading Apple Photos"), Cancel::No));
        Ok(())
    }

    fn apply(app: &mut LightcraftApp, ctx: &egui::Context, event: Event) {
        match event {
            Event::Refused(why) => {
                (app.photos_live.live, app.photos_live.syncing) = (None, None);
                app.toast_error(ctx, crate::i18n::tr_format!("Apple Photos can't be shown: {why}", why = why.to_string()));
            }
            Event::Sync(batch) => {
                if let Err(e) = app.session.apply_apple_photos(*batch) {
                    // the token was not kept: the next start finds what is missing
                    (app.photos_live.live, app.photos_live.syncing) = (None, None);
                    app.toast_error(ctx, e.to_string());
                }
            }
            Event::UpToDate => app.photos_live.syncing = None,
            Event::StandIn(wanted, made) => {
                let Some((id, picture)) = app.photos_live.pictures.get_mut(&wanted.file) else { return };
                let id = *id;
                match made {
                    Ok(()) => {
                        *picture = Picture::Made;
                        stand_in_made(&app.session, &wanted.file);
                        app.renderer.forget(Slot::Thumb(id));
                        app.renderer.forget(Slot::ThumbQuick(id));
                        if app.session.active() == Some(id) {
                            app.renderer.forget(Slot::Main);
                            app.renderer.forget(Slot::Preview);
                        }
                    }
                    Err(e) => {
                        *picture = Picture::Failed;
                        log::warn!("Apple Photos: a picture could not be made: {e}");
                    }
                }
            }
        }
    }

    /// Whether photo `id` is an Apple Photos one whose picture is still to come: it is asked for,
    /// and there is nothing to render until it has.
    pub fn waits_for_picture(app: &mut LightcraftApp, id: PhotoId) -> bool {
        if app.photos_live.live.is_none() {
            return false;
        }
        let Some(photo) = app.session.catalog.photo(id).filter(|p| !p.is_video()) else { return false };
        let (Some(asset), Some(file)) = (asset_of(photo), stand_in_path(&app.session, photo)) else { return false };
        let live = &mut app.photos_live;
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
