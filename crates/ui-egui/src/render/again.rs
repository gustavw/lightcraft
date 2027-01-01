//! Thumbnails that are asked for again though the catalog has not changed.

use super::{PhotoId, Renderer, Slot};

impl Renderer {
    /// Forget photo `id`'s thumbnail, and that it failed: it is asked for again though the catalog has not changed.
    pub(crate) fn retry_thumb(&mut self, id: PhotoId) {
        self.forgive_thumb(id);
        for slot in [Slot::Thumb(id), Slot::ThumbQuick(id)] {
            self.forget(slot);
        }
    }

    /// The photos that a view, and not a thumbnail, failed to show.
    pub(crate) fn failed_views(&self) -> Vec<PhotoId> {
        let views = self.failed.iter().filter(|(slot, _)| !matches!(slot, Slot::Thumb(_) | Slot::ThumbQuick(_)));
        views.map(|(_, failure)| failure.3).collect()
    }

    /// Forget that views failed to show photo `id`: there is a picture of it now.
    pub(crate) fn forgive_views(&mut self, id: PhotoId) {
        self.failed.retain(|slot, failure| failure.3 != id || matches!(slot, Slot::Thumb(_) | Slot::ThumbQuick(_)));
        self.prefetched.retain(|_, (_, photo)| *photo != id);
    }

    /// Forget that photo `id`'s thumbnail failed. What is shown stays until there is a new one.
    pub(crate) fn forgive_thumb(&mut self, id: PhotoId) {
        self.thumb_failed_at.remove(&id);
        for slot in [Slot::Thumb(id), Slot::ThumbQuick(id)] {
            self.failed.remove(&slot);
        }
    }
}
