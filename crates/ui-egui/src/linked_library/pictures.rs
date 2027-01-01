//! The pictures of a linked library's photos, and where their originals are: asked for when a photo is shown. A grid
//! asks for a small one and keeps the thumbnail that is made of it; a photo that is opened has a stand-in made.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lightcraft_catalog::{Photo, PhotoId};
use lightcraft_engine::linked::worker::{For, Wanted};
use lightcraft_engine::linked::{asset_of, edit, fetched_path, linked, stand_in_made, stand_in_path};

use super::{IN_CLOUD, is_open, name};
use crate::LightcraftApp;
use crate::render::Slot;

/// When a picture that failed is asked for again: the computer may be online by then.
const RETRY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

/// How many frames a grid may leave a photo out before its picture is no longer waited for.
const FRAMES: u64 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picture {
    /// And the last frame that waited for it.
    Asked(u64),
    /// Not to be had now; the grid shows its ordinary mark, and it is asked for again after [`RETRY`].
    Failed(Instant),
}

/// Where a photo's original is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Asked, or not known.
    Unknown,
    Here,
    Cloud,
    /// A copy is in the cache.
    Fetched,
}

/// What is known of the photos shown so far.
#[derive(Default)]
pub(super) struct Shown {
    /// Counts frames.
    frame: u64,
    /// Those that are not there, by the file of the stand-in and whether it is the small one.
    pictures: HashMap<(PathBuf, bool), (PhotoId, Picture)>,
    /// By asset.
    places: RefCell<HashMap<String, Place>>,
}

impl Shown {
    /// Whether the original of `asset` is on this computer; `None`: not known.
    pub fn found(&self, asset: &str, here: Option<bool>) {
        let place = here.map_or(Place::Unknown, |here| if here { Place::Here } else { Place::Cloud });
        // (an answer that comes after the original did is out of date)
        if let Some(known) = self.places.borrow_mut().get_mut(asset).filter(|p| **p == Place::Unknown) {
            *known = place;
        }
    }

    /// The original of `asset` has been fetched.
    pub fn fetched(&self, asset: String) {
        self.places.borrow_mut().insert(asset, Place::Fetched);
    }

    /// Originals came, or went to make room: look for them again.
    pub fn moved(&self) {
        self.places.borrow_mut().clear();
    }
}

/// Every frame: ask again for what failed a while ago, take back what a grid has scrolled past, and ask for the
/// stand-ins of the photos that are open.
pub(super) fn tick(app: &mut LightcraftApp) {
    let shown = &mut app.linked_library.shown;
    shown.frame += 1;
    let (now, mut again, mut passed) = (shown.frame, Vec::new(), HashSet::new());
    shown.pictures.retain(|(file, small), (id, picture)| match picture {
        Picture::Failed(at) if at.elapsed() >= RETRY => {
            again.push(*id);
            false
        }
        Picture::Asked(last) if *small && now.saturating_sub(*last) > FRAMES => {
            passed.insert(file.clone());
            false
        }
        _ => true,
    });
    for id in again {
        app.renderer.forgive_thumb(id);
    }
    if !passed.is_empty()
        && let Some(live) = &app.linked_library.live
    {
        live.no_longer(&passed);
    }
    for id in app.renderer.failed_views().into_iter().chain(app.session.active()) {
        waits(app, id, For::View);
    }
}

/// The small picture that was `wanted` came, or why not.
pub(super) fn small(app: &mut LightcraftApp, ctx: &egui::Context, wanted: &Wanted, picture: Result<Arc<lightcraft_raster::Rgb32f>, String>) {
    let key = (wanted.file.clone(), true);
    // (not one that was scrolled past, nor one of the photo as it was before)
    let Some((id, _)) = app.linked_library.shown.pictures.remove(&key) else { return };
    match picture {
        Ok(picture) => {
            app.session.use_linked_small(id, picture);
            app.renderer.forgive_thumb(id);
        }
        Err(e) => failed(app, ctx, key, id, &e),
    }
}

fn failed(app: &mut LightcraftApp, ctx: &egui::Context, key: (PathBuf, bool), id: PhotoId, why: &str) {
    app.linked_library.shown.pictures.insert(key, (id, Picture::Failed(Instant::now())));
    ctx.request_repaint_after(RETRY);
    log::warn!("linked library: a picture could not be made: {why}");
}

/// The stand-in that was `wanted` was made, or why not.
pub(super) fn made(app: &mut LightcraftApp, ctx: &egui::Context, wanted: &Wanted, made: Result<(), String>) {
    let key = (wanted.file.clone(), false);
    let Some((id, _)) = app.linked_library.shown.pictures.remove(&key) else { return };
    if app.session.catalog.photo(id).is_none() {
        // hidden by its owner meanwhile: nothing of it is kept
        let _ = std::fs::remove_file(&wanted.file);
        return;
    }
    match made {
        Ok(()) => {
            stand_in_made(&app.session, &wanted.file);
            app.renderer.forgive_thumb(id);
            app.renderer.forgive_views(id);
            if app.session.active() == Some(id) {
                app.renderer.forget(Slot::Main);
                app.renderer.forget(Slot::Preview);
            }
        }
        Err(e) => failed(app, ctx, key, id, &e),
    }
}

/// Where the original of `photo` is; asked the first time. `None`: not a photo of a linked library.
fn place(app: &LightcraftApp, photo: &Photo) -> Option<Place> {
    if !is_open(app) {
        return None;
    }
    let asset = asset_of(photo)?;
    let mut places = app.linked_library.shown.places.borrow_mut();
    if let Some(place) = places.get(&asset) {
        return Some(*place);
    }
    let place = if fetched_path(linked(&app.session)?, photo)?.exists() {
        Place::Fetched
    } else {
        // (without the thread it is asked again once there is one)
        app.linked_library.live.as_ref()?.locate(asset.clone());
        Place::Unknown
    };
    places.insert(asset, place);
    Some(place)
}

/// Whether the original of `photo` is only online, and not fetched either.
pub fn only_in_cloud(app: &LightcraftApp, photo: &Photo) -> bool {
    place(app, photo) == Some(Place::Cloud)
}

/// What the Info panel says of the original; `None`: not a photo of a linked library.
pub fn original_note(app: &LightcraftApp, photo: &Photo) -> Option<String> {
    asset_of(photo).filter(|_| is_open(app))?;
    if edit::is_open(photo) {
        return Some(crate::i18n::tr_format!("Open for developing. {name} shows it as last saved", name = name(app)));
    }
    Some(match place(app, photo) {
        Some(Place::Cloud) => crate::i18n::tr(IN_CLOUD).into(),
        Some(Place::Fetched) => crate::i18n::tr_format!("Original fetched from {name}", name = name(app)),
        _ => crate::i18n::tr_format!("Original in {name}", name = name(app)),
    })
}

/// Whether the stand-in of photo `id` of a linked library is still to come: it is asked for, and there is nothing to
/// measure until it has.
pub fn waits_for_picture(app: &mut LightcraftApp, id: PhotoId) -> bool {
    waits(app, id, For::Measuring)
}

/// Whether there is nothing yet to make the thumbnail of photo `id`, `size` pixels, from: its picture is asked for.
pub fn waits_for_thumb(app: &mut LightcraftApp, id: PhotoId, size: usize) -> bool {
    wait(app, id, For::Grid, |app, _| app.session.linked_thumb_ready(id, size))
}

fn waits(app: &mut LightcraftApp, id: PhotoId, what: For) -> bool {
    wait(app, id, what, |_, stand_in| stand_in.exists())
}

/// Ask for the picture of `id` unless it is asked for, or `there`. That is looked at once, and not each frame it is
/// waited for.
fn wait(app: &mut LightcraftApp, id: PhotoId, what: For, there: impl FnOnce(&mut LightcraftApp, &std::path::Path) -> bool) -> bool {
    if app.linked_library.live.is_none() {
        return false;
    }
    let Some(photo) = app.session.catalog.photo(id).filter(|p| !p.is_video() && !edit::is_open(p)) else { return false };
    let (Some(asset), Some(file)) = (asset_of(photo), stand_in_path(&app.session, photo)) else { return false };
    let key = (file, what == For::Grid);
    let shown = &mut app.linked_library.shown;
    match shown.pictures.get_mut(&key) {
        Some((_, Picture::Asked(last))) => {
            *last = shown.frame;
            return true;
        }
        Some((_, Picture::Failed(_))) => return false,
        None => {}
    }
    if there(app, &key.0) {
        return false;
    }
    let state = &mut app.linked_library;
    let Some(live) = &state.live else { return false };
    live.want(what, Wanted { asset, file: key.0.clone() });
    state.shown.pictures.insert(key, (id, Picture::Asked(state.shown.frame)));
    true
}
