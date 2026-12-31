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

    /// Forget that photo `id`'s thumbnail failed. What is shown stays until there is a new one.
    pub(crate) fn forgive_thumb(&mut self, id: PhotoId) {
        self.thumb_failed_at.remove(&id);
        for slot in [Slot::Thumb(id), Slot::ThumbQuick(id)] {
            self.failed.remove(&slot);
        }
    }
}
