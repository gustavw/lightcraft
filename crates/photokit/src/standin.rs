//! A photo library for the guard's tests: the stand-in provider with what only PhotoKit has.

use std::path::Path;
use std::sync::atomic::AtomicBool;

pub use lightcraft_provider::standin::Cloud;
use lightcraft_provider::standin::StandIn as Items;
use lightcraft_provider::{Album, Asset, Changes, FetchError, PhotoLibrary};

use crate::{Access, PhotosLibrary};

#[derive(Clone, Debug)]
pub struct StandIn {
    pub access: Access,
    pub lib: Items,
    /// Makes album creation fail with this reason.
    pub refuse_changes: Option<String>,
}

impl Default for StandIn {
    fn default() -> Self {
        Self { access: Access::Authorized, lib: Items::default(), refuse_changes: None }
    }
}

impl PhotosLibrary for StandIn {
    fn request_access(&mut self) -> Access {
        self.access
    }
    fn asset_count(&self) -> usize {
        self.lib.items.len()
    }
    fn assets(&self, start: usize, limit: usize) -> Vec<Asset> {
        self.lib.items.iter().rev().skip(start).take(limit).map(|i| i.asset.clone()).collect()
    }
    fn create_album(&mut self, title: &str) -> Result<String, String> {
        if let Some(why) = &self.refuse_changes {
            return Err(why.clone());
        }
        let id = format!("STANDIN-ALBUM-{:04}/L0/040", self.lib.albums.len());
        self.lib.albums.push(Album { id: id.clone(), title: title.to_owned(), ..Album::default() });
        Ok(id)
    }
}

impl PhotoLibrary for StandIn {
    fn asset_ids(&self) -> Result<Vec<String>, String> {
        self.lib.asset_ids()
    }
    fn assets_by_id(&self, ids: &[String]) -> Result<Vec<Asset>, String> {
        self.lib.assets_by_id(ids)
    }
    fn favourites(&self) -> Result<Option<Vec<String>>, String> {
        self.lib.favourites()
    }
    fn albums(&self) -> Result<Vec<Album>, String> {
        self.lib.albums()
    }
    fn album_assets(&self, album: &str) -> Result<Vec<String>, String> {
        self.lib.album_assets(album)
    }
    fn change_token(&self) -> Result<Vec<u8>, String> {
        self.lib.change_token()
    }
    fn changes_since(&self, token: &[u8]) -> Result<Option<Changes>, String> {
        self.lib.changes_since(token)
    }
    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, String> {
        self.lib.picture(id, long_edge)
    }
    fn original_here(&self, id: &str) -> Option<bool> {
        self.lib.original_here(id)
    }
    fn fetch_original(&self, id: &str, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), FetchError> {
        self.lib.fetch_original(id, to, cancel, progress)
    }
}
