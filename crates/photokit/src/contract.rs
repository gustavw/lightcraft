//! What the guard and the viewer need of Photos, besides the provider interface.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use lightcraft_provider::{Asset, Change, EditError, EditState, PhotoLibrary, Settings};

use crate::guard::WritePass;

/// What the user allowed (`PHAuthorizationStatus` for read-write access).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    NotDetermined,
    /// A policy (parental controls, device management) forbids access.
    Restricted,
    Denied,
    Authorized,
    /// Only photos the user picked.
    Limited,
    /// A value this crate does not know.
    Other(isize),
}

/// The person's leave to use Photos.
pub trait AskAccess {
    /// Asks the user when they haven't answered yet.
    fn request_access(&mut self) -> Access;
    /// What they allow now. Asks nothing.
    fn access(&self) -> Access;
}

/// What the guard needs besides the provider interface. PhotoKit is one implementation, the
/// stand-in library of the tests the other.
pub trait PhotosLibrary: PhotoLibrary + AskAccess {
    /// Every asset, hidden ones too.
    fn asset_count(&self) -> usize;
    /// Up to `limit` assets from `start`, newest first, hidden ones too.
    fn assets(&self, start: usize, limit: usize) -> Vec<Asset>;
    /// Makes an empty album and returns its identifier.
    fn create_album(&mut self, title: &str) -> Result<String, String>;
    fn edit_state(&self, id: &str, cancel: &AtomicBool) -> Result<EditState, EditError>;
    /// Saves an edit, or reverts when there is none. `clear` is asked right before the change is
    /// made, after everything that takes time: without its pass nothing is written.
    fn change_content(&self, id: &str, edit: Option<(&Path, &Settings)>, on: &str, clear: Clear<'_>, cancel: &AtomicBool) -> Result<(), EditError>;
    /// Makes `change`, with `clear` asked right before as above. The identifier of an album it made.
    fn organize(&self, change: &Change, clear: Clear<'_>) -> Result<Option<String>, EditError>;
}

/// The guard's answer to whether an asset may be written to now ([`crate::guard::Library::clear_write`]).
pub type Clear<'a> = &'a dyn Fn() -> Result<WritePass<'a>, EditError>;
