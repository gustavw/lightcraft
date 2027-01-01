//! What the guard, the viewer and the live build need of Photos, besides the provider interface.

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
    /// Whether an edit of LightCraft's is there, without reading it or using the network.
    fn is_ours(&self, id: &str) -> bool;
    /// Saves an edit, or reverts when there is none. `clear` is asked right before the change is
    /// made, after everything that takes time: without its pass nothing is written.
    fn change_content(&self, id: &str, edit: Option<(&Path, &Settings)>, on: &str, clear: Clear<'_>, cancel: &AtomicBool) -> Result<(), EditError>;
    /// Makes `change`, with `clear` asked right before as above. The identifier of an album it made.
    fn organize(&self, change: &Change, clear: Clear<'_>) -> Result<Option<String>, EditError>;
}

/// The guard's answer to whether an asset may be written to now ([`crate::guard::Library::clear_write`]).
pub type Clear<'a> = &'a dyn Fn() -> Result<WritePass<'a>, EditError>;

/// The calls of [`PhotoLibrary`] that only read, handed on to the field `photos`.
macro_rules! reads_through {
    ($photos:ident) => {
        fn asset_ids(&self) -> Result<Vec<String>, String> {
            self.$photos.asset_ids()
        }
        fn assets_by_id(&self, ids: &[String]) -> Result<Vec<lightcraft_provider::Asset>, String> {
            self.$photos.assets_by_id(ids)
        }
        fn favourites(&self) -> Result<Option<Vec<String>>, String> {
            self.$photos.favourites()
        }
        fn albums(&self) -> Result<Vec<lightcraft_provider::Album>, String> {
            self.$photos.albums()
        }
        fn album_assets(&self, album: &str) -> Result<Vec<String>, String> {
            self.$photos.album_assets(album)
        }
        fn change_token(&self) -> Result<Vec<u8>, String> {
            self.$photos.change_token()
        }
        fn watch(&self, wake: lightcraft_provider::Wake) -> Option<lightcraft_provider::Watching> {
            self.$photos.watch(wake)
        }
        fn changes_since(&self, token: &[u8]) -> Result<Option<lightcraft_provider::Changes>, String> {
            self.$photos.changes_since(token)
        }
        fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, String> {
            self.$photos.picture(id, long_edge)
        }
        fn picture_here(&self, id: &str, long_edge: u32) -> Result<Option<Vec<u8>>, String> {
            self.$photos.picture_here(id, long_edge)
        }
        fn original_here(&self, id: &str) -> Option<bool> {
            self.$photos.original_here(id)
        }
        fn fetch_original(
            &self,
            id: &str,
            to: &std::path::Path,
            cancel: &std::sync::atomic::AtomicBool,
            progress: &mut dyn FnMut(f64),
        ) -> Result<(), lightcraft_provider::FetchError> {
            self.$photos.fetch_original(id, to, cancel, progress)
        }
    };
}
pub(crate) use reads_through;
