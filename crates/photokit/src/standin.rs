//! A photo library for the guard's tests: the stand-in provider with what only PhotoKit has.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub use lightcraft_provider::standin::Cloud;
use lightcraft_provider::standin::StandIn as Items;
use lightcraft_provider::{Album, Asset, Change, Changes, EditError, EditState, FetchError, PhotoLibrary, Settings};

use crate::{Access, AskAccess, Clear, PhotosLibrary};

#[derive(Clone, Debug)]
pub struct StandIn {
    pub access: Access,
    pub lib: Items,
    /// Makes album creation fail with this reason.
    pub refuse_changes: Option<String>,
    /// The assets whose content was changed.
    pub written: Arc<Mutex<Vec<String>>>,
}

impl Default for StandIn {
    fn default() -> Self {
        Self { access: Access::Authorized, lib: Items::default(), refuse_changes: None, written: Arc::default() }
    }
}

impl AskAccess for StandIn {
    fn request_access(&mut self) -> Access {
        self.access
    }
    fn access(&self) -> Access {
        self.access
    }
}

impl PhotosLibrary for StandIn {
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
    fn edit_state(&self, _: &str, _: &AtomicBool) -> Result<EditState, EditError> {
        Ok(EditState::default())
    }
    fn is_ours(&self, _: &str) -> bool {
        false
    }
    fn change_content(&self, _: &str, _: Option<(&Path, &Settings)>, _: &str, clear: Clear<'_>, _: &AtomicBool) -> Result<(), EditError> {
        let pass = clear()?;
        self.written.lock().unwrap().extend(pass.ids().iter().map(|id| id.to_string()));
        Ok(())
    }
    fn organize(&self, change: &Change, clear: Clear<'_>) -> Result<Option<String>, EditError> {
        clear()?;
        self.written.lock().unwrap().push(format!("{change:?}"));
        Ok(None)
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
    fn picture_here(&self, id: &str, long_edge: u32) -> Result<Option<Vec<u8>>, String> {
        self.lib.picture_here(id, long_edge)
    }
    fn original_here(&self, id: &str) -> Option<bool> {
        self.lib.original_here(id)
    }
    fn fetch_original(&self, id: &str, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), FetchError> {
        self.lib.fetch_original(id, to, cancel, progress)
    }
}
