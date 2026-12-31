//! The pictures of a linked library's photos, and where their originals are: asked for when a photo is shown.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lightcraft_catalog::{Photo, PhotoId};
use lightcraft_engine::linked::worker::Wanted;
use lightcraft_engine::linked::{asset_of, edit, fetched_path, linked, stand_in_made, stand_in_path};

use super::{IN_CLOUD, is_open, name};
use crate::LightcraftApp;
use crate::render::Slot;

/// When a picture that failed is asked for again: the computer may be online by then.
const RETRY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picture {
    Asked,
    Made,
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
    /// By the file of the stand-in.
    pictures: HashMap<PathBuf, (PhotoId, Picture)>,
    /// By asset.
    places: RefCell<HashMap<String, Place>>,
}

impl Shown {
    /// Old stand-ins may have been deleted: they are made again when they are shown.
    pub fn trimmed(&mut self) {
        self.pictures.retain(|_, (_, picture)| *picture != Picture::Made);
    }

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

/// Forget pictures that failed a while ago; those on screen are then asked for again.
pub(super) fn retry(app: &mut LightcraftApp) {
    let mut again = Vec::new();
    app.linked_library.shown.pictures.retain(|_, (id, picture)| {
        let due = matches!(picture, Picture::Failed(at) if at.elapsed() >= RETRY);
        if due {
            again.push(*id);
        }
        !due
    });
    for id in again {
        app.renderer.forgive_thumb(id);
    }
}

/// The stand-in that was `wanted` was made, or why not.
pub(super) fn made(app: &mut LightcraftApp, ctx: &egui::Context, wanted: &Wanted, made: Result<(), String>) {
    let Some((id, picture)) = app.linked_library.shown.pictures.get_mut(&wanted.file) else { return };
    let id = *id;
    if app.session.catalog.photo(id).is_none() {
        // hidden by its owner meanwhile: nothing of it is kept
        let _ = std::fs::remove_file(&wanted.file);
        app.linked_library.shown.pictures.remove(&wanted.file);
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
            *picture = Picture::Failed(Instant::now());
            ctx.request_repaint_after(RETRY);
            log::warn!("linked library: a picture could not be made: {e}");
        }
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

/// Whether photo `id` is a linked library's whose picture is still to come: it is asked for,
/// and there is nothing to render until it has.
pub fn waits_for_picture(app: &mut LightcraftApp, id: PhotoId) -> bool {
    if app.linked_library.live.is_none() {
        return false;
    }
    let Some(photo) = app.session.catalog.photo(id).filter(|p| !p.is_video() && !edit::is_open(p)) else { return false };
    let (Some(asset), Some(file)) = (asset_of(photo), stand_in_path(&app.session, photo)) else { return false };
    let live = &mut app.linked_library;
    let known = live.shown.pictures.get(&file).map(|(_, p)| *p);
    let picture = known.unwrap_or_else(|| {
        let there = file.exists();
        if !there && let Some(thread) = &live.live {
            thread.want(Wanted { asset, file: file.clone() });
        }
        let picture = if there { Picture::Made } else { Picture::Asked };
        live.shown.pictures.insert(file, (id, picture));
        picture
    });
    picture == Picture::Asked
}
