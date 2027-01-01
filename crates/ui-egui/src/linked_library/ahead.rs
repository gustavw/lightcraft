//! Makes the thumbnails of a linked library before they are scrolled to, from the pictures that its provider has on this
//! computer. What is on screen goes first. The library keeps them, so this is done once.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lightcraft_catalog::PhotoId;
use lightcraft_engine::activity::{Cancel, TaskGuard};
use lightcraft_engine::linked::{asset_of, edit, stand_in_path};

use super::name;
use crate::LightcraftApp;

/// Large enough for a grid at its ordinary sizes, which also shows it smaller.
const SIZE: usize = 384;
/// How many are handed over at once.
const AT_ONCE: usize = 24;
/// How long a frame may take to find the next ones.
const IN_A_FRAME: Duration = Duration::from_millis(2);
/// With fewer than this to look at, no activity row says so.
const MANY: usize = 200;

#[derive(Default)]
pub struct Ahead {
    /// Those not looked at yet, the newest last.
    rest: Vec<PhotoId>,
    /// Those that were, by the file of the stand-in: a photo that changes gets another.
    seen: HashSet<PathBuf>,
    making: usize,
    count: usize,
    row: Option<(TaskGuard, Arc<AtomicBool>)>,
    /// The person stopped it. It goes on the next time the library is opened.
    stopped: bool,
}

impl Ahead {
    /// One that was handed over is done.
    pub fn kept(&mut self) {
        self.making = self.making.saturating_sub(1);
    }
}

/// The catalog has what the provider has: look through all of it.
pub(super) fn look(app: &mut LightcraftApp) {
    if app.linked_library.ahead.stopped {
        return;
    }
    let mut photos: Vec<_> = app.session.catalog.photos().filter(|p| !p.deleted).collect();
    photos.sort_by(|a, b| a.captured.cmp(&b.captured));
    let rest: Vec<_> = photos.into_iter().map(|p| p.id).collect();
    let ahead = &mut app.linked_library.ahead;
    (ahead.count, ahead.rest) = (rest.len(), rest);
}

/// Every frame: hand over the next ones.
pub(super) fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let ahead = &mut app.linked_library.ahead;
    if ahead.row.as_ref().is_some_and(|(_, cancel)| cancel.load(Ordering::Relaxed)) {
        (ahead.stopped, ahead.rest) = (true, Vec::new());
    }
    if ahead.rest.is_empty() {
        if ahead.making == 0 {
            ahead.row = None;
        }
        return;
    }
    // (what the person waits for needs the processor more)
    if app.linked_library.culling.is_some() || app.session.interaction.is_some() {
        return;
    }
    let begin = Instant::now();
    while app.linked_library.ahead.making < AT_ONCE && begin.elapsed() < IN_A_FRAME {
        let Some(id) = app.linked_library.ahead.rest.pop() else { break };
        let Some(photo) = app.session.catalog.photo(id).filter(|p| !p.deleted && !edit::is_open(p)) else { continue };
        let (Some(asset), Some(file)) = (asset_of(photo), stand_in_path(&app.session, photo)) else { continue };
        if !app.linked_library.ahead.seen.insert(file) {
            continue;
        }
        let Some(job) = app.session.linked_thumb_ahead(id, SIZE) else { continue };
        let Some(live) = &app.linked_library.live else { return };
        live.keep(asset, job);
        app.linked_library.ahead.making += 1;
    }
    if app.linked_library.ahead.making > 0 && app.linked_library.ahead.row.is_none() && app.linked_library.ahead.rest.len() >= MANY {
        let title = crate::i18n::tr_format!("Preparing thumbnails from {name}", name = name(app));
        let cancel = Arc::new(AtomicBool::new(false));
        app.linked_library.ahead.row = Some((app.session.activity.start("linkedThumbnails", &title, Cancel::Flag(cancel.clone())), cancel));
    }
    let ahead = &app.linked_library.ahead;
    if let Some((row, _)) = &ahead.row {
        row.progress((ahead.count - ahead.rest.len()) as u64, ahead.count as u64);
    }
    if ahead.making < AT_ONCE {
        ctx.request_repaint();
    }
}
