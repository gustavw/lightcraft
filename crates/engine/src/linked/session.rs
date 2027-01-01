//! What a [`Session`](crate::Session) holds for the open linked library: one field for each part that has something to keep.

use std::sync::Arc;

use super::hidden::Partings;
use super::known::Known;
use super::provider::Provider;
use super::send::Outbox;

#[derive(Default)]
pub struct Linked {
    /// Programs and services whose photos a linked library can show; the application registers them.
    pub providers: Vec<Arc<dyn Provider>>,
    /// This program only shows linked libraries: in any other it refuses what [`super::policy`] refuses in those, so
    /// that it can't touch files on disk.
    pub only: bool,
    /// The library's state, and which photo is which asset.
    pub(super) known: Option<Known>,
    /// What was changed here and waits for the provider.
    pub(super) outbox: Outbox,
    /// Edits of photos that were hidden before they were saved.
    pub(super) partings: Partings,
    /// Pictures measured for Assisted Culling before the command runs, by the key of their content.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) scores: std::collections::HashMap<String, super::cull::Score>,
}
