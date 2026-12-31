//! What a [`Session`](crate::Session) holds for the open linked library: one field for each part that has something to keep.

use super::known::Known;
use super::send::Outbox;

#[derive(Default)]
pub struct Linked {
    /// The library's state, and which photo is which asset.
    pub(super) known: Option<Known>,
    /// What was changed here and waits for the provider.
    pub(super) outbox: Outbox,
    /// Pictures measured for Assisted Culling before the command runs, by the key of their content.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) scores: std::collections::HashMap<String, super::cull::Score>,
}
