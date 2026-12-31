//! Culling in a linked library. Assisted Culling and the searches for photos that look alike read a stand-in of each
//! photo. The window has the missing ones made, measures them here on threads of their own, and then runs the ordinary
//! command, which finds the photos measured already.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use lightcraft_catalog::PhotoId;

use crate::Session;
use crate::media::{SourceLevel, SourceRef, content_key};

/// What culling measures of a picture (`lightcraft_pipeline::cull`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Score {
    pub sharpness: f32,
    pub clipped: f32,
    pub signature: [f32; 64],
}

impl Score {
    pub fn of(image: &lightcraft_raster::Rgb32f) -> Score {
        use lightcraft_pipeline::cull;
        Score { sharpness: cull::sharpness(image), clipped: cull::clipped(image), signature: cull::signature(image) }
    }
}

/// Pictures to measure, by the key of their content.
pub struct Reads(Vec<(String, SourceRef)>);

impl Reads {
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Session {
    /// The pictures of `ids` that are not measured yet. Reads no file.
    pub fn linked_unmeasured(&mut self, ids: &[PhotoId]) -> Reads {
        let mut reads = Vec::new();
        for id in ids {
            let Some(photo) = self.catalog.photo(*id).filter(|p| !p.is_video()) else { continue };
            let key = content_key(photo);
            if !self.linked.scores.contains_key(&key) {
                reads.push((key, self.media.source_ref(photo, SourceLevel::Thumb)));
            }
        }
        Reads(reads)
    }

    /// Whether `id` is measured already.
    pub fn linked_measured(&self, id: PhotoId) -> bool {
        self.catalog.photo(id).is_some_and(|p| self.linked.scores.contains_key(&content_key(p)))
    }

    /// Note that the stand-in of `id` is about to be read, so that it isn't among the oldest, which go first.
    pub fn use_stand_in(&self, id: PhotoId) {
        let file = self.catalog.photo(id).and_then(|p| super::stand_in_path(self, p));
        let touch = |f: std::path::PathBuf| std::fs::File::options().append(true).open(f)?.set_modified(std::time::SystemTime::now());
        // (it may be missing: then it can't be measured either, and that is said)
        let _ = file.map(touch);
    }

    /// Keep what [`measure`] found, for the commands.
    pub fn keep_linked_scores(&mut self, found: Vec<(String, Score)>) {
        self.signatures.extend(found.iter().map(|(key, score)| (key.clone(), score.signature)));
        self.linked.scores.extend(found);
    }
}

/// Measure `reads`, several at once. `progress(done)` is called from the threads that do it. One that can't be read is
/// left out: the command says so. Once `cancel` is set no further one is begun.
pub fn measure(reads: Reads, cancel: &AtomicBool, progress: &(dyn Fn(usize) + Sync)) -> Vec<(String, Score)> {
    let lanes = crate::export::export_parallelism(reads.len()).max(1);
    let (found, done) = (Mutex::new(Vec::with_capacity(reads.len())), AtomicUsize::new(0));
    let queue = Mutex::new(reads.0.into_iter());
    let work = || {
        while !cancel.load(Ordering::Relaxed) {
            let next = queue.lock().unwrap_or_else(PoisonError::into_inner).next();
            let Some((key, source)) = next else { break };
            let read = || crate::memory::in_background(|| source.load_source()).ok().map(|s| Score::of(&s.image));
            if let Some(score) = crate::guard::catch("Assisted Culling", read).ok().flatten() {
                found.lock().unwrap_or_else(PoisonError::into_inner).push((key, score));
            }
            progress(done.fetch_add(1, Ordering::Relaxed).saturating_add(1));
        }
    };
    std::thread::scope(|scope| {
        for n in 1..lanes {
            // (one that can't start leaves its photos to the others)
            if std::thread::Builder::new().name(format!("cull-{n}")).spawn_scoped(scope, work).is_err() {
                break;
            }
        }
        work();
    });
    found.into_inner().unwrap_or_else(PoisonError::into_inner)
}
