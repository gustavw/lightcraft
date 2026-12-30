//! An in-memory photo library with simulated iCloud states (APPLE_PHOTOS_SPEC.md 3.5). It says how
//! LightCraft behaves, never how iCloud does.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::guard::{self, Account, Host};
use crate::{Access, Album, Asset, Changes, PhotosLibrary, PictureError};

/// Where an original is, and what happens when it is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cloud {
    OnThisMac,
    Downloads,
    /// The Mac is offline.
    Offline,
    /// The connection drops after this many bytes.
    DropsAfter(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    NotFound,
    Offline,
    Interrupted,
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub asset: Asset,
    pub original: Vec<u8>,
    pub cloud: Cloud,
    /// What [`PhotosLibrary::picture`] gives; empty: none.
    pub picture: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct StandIn {
    pub access: Access,
    pub items: Vec<Item>,
    pub albums: Vec<Album>,
    /// Makes album creation fail with this reason.
    pub refuse_changes: Option<String>,
    /// Asset identifiers by album.
    pub members: Vec<(String, Vec<String>)>,
    /// What happened, one entry per change; a change token is a position in it.
    pub history: Vec<Changes>,
    /// Tokens before this position have expired.
    pub expired_before: usize,
}

impl Default for StandIn {
    fn default() -> Self {
        Self {
            access: Access::Authorized,
            items: Vec::new(),
            albums: Vec::new(),
            refuse_changes: None,
            members: Vec::new(),
            history: Vec::new(),
            expired_before: 0,
        }
    }
}

/// Bytes handed over at a time.
const PART: usize = 4;

impl StandIn {
    /// A new asset, newer than those before it.
    pub fn add(&mut self, file_name: &str, original: &[u8], cloud: Cloud) -> String {
        let n = self.items.len();
        let id = format!("STANDIN-{n:04}/L0/001");
        let at = Some(1_700_000_000.0 + n as f64);
        let asset = Asset { id: id.clone(), file_name: file_name.to_owned(), width: 60, height: 40, created: at, modified: at, ..Asset::default() };
        self.items.push(Item { asset, original: original.to_vec(), cloud, picture: Vec::new() });
        self.history.push(Changes { changed: vec![id.clone()], ..Changes::default() });
        id
    }

    /// Another app or device changes the asset, or gives it new metadata with `edit`.
    pub fn change_elsewhere(&mut self, id: &str, edit: impl Fn(&mut Asset)) {
        for item in self.items.iter_mut().filter(|i| i.asset.id == id) {
            item.asset.modified = item.asset.modified.map(|m| m + 1.0);
            edit(&mut item.asset);
        }
        self.history.push(Changes { changed: vec![id.to_owned()], ..Changes::default() });
    }

    /// Another app or device deletes the asset.
    pub fn delete_elsewhere(&mut self, id: &str) {
        self.items.retain(|i| i.asset.id != id);
        self.members.iter_mut().for_each(|(_, m)| m.retain(|a| a != id));
        self.history.push(Changes { deleted: vec![id.to_owned()], ..Changes::default() });
    }

    /// Another app replaces every album and folder.
    pub fn set_albums(&mut self, albums: Vec<(Album, Vec<String>)>) {
        self.members = albums.iter().map(|(a, m)| (a.id.clone(), m.clone())).collect();
        self.albums = albums.into_iter().map(|(a, _)| a).collect();
        self.history.push(Changes { albums: true, ..Changes::default() });
    }

    /// The original's bytes, `progress` told the fraction so far. Nothing partial is returned.
    pub fn fetch_original(&self, id: &str, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<Vec<u8>, FetchError> {
        let item = self.items.iter().find(|i| i.asset.id == id).ok_or(FetchError::NotFound)?;
        let drops = match item.cloud {
            Cloud::OnThisMac => return Ok(item.original.clone()),
            Cloud::Offline => return Err(FetchError::Offline),
            Cloud::Downloads => None,
            Cloud::DropsAfter(n) => Some(n),
        };
        let mut got = Vec::with_capacity(item.original.len());
        for part in item.original.chunks(PART) {
            if cancel.load(Ordering::Relaxed) {
                return Err(FetchError::Cancelled);
            }
            if drops.is_some_and(|n| got.len() >= n) {
                return Err(FetchError::Interrupted);
            }
            got.extend_from_slice(part);
            progress(got.len() as f64 / item.original.len() as f64);
        }
        Ok(got)
    }
}

impl PhotosLibrary for StandIn {
    fn request_access(&mut self) -> Access {
        self.access
    }
    fn asset_count(&self) -> usize {
        self.items.len()
    }
    fn assets(&self, start: usize, limit: usize) -> Vec<Asset> {
        self.items.iter().rev().skip(start).take(limit).map(|i| i.asset.clone()).collect()
    }
    fn asset_ids(&self) -> Vec<String> {
        self.items.iter().rev().map(|i| i.asset.id.clone()).collect()
    }
    fn favourites(&self) -> Vec<String> {
        self.items.iter().filter(|i| i.asset.favourite && !i.asset.hidden).map(|i| i.asset.id.clone()).collect()
    }
    fn assets_by_id(&self, ids: &[String]) -> Vec<Asset> {
        self.items.iter().rev().filter(|i| ids.contains(&i.asset.id)).map(|i| i.asset.clone()).collect()
    }
    fn album_assets(&self, album: &str) -> Vec<String> {
        self.members.iter().find(|(a, _)| a == album).map(|(_, m)| m.clone()).unwrap_or_default()
    }
    fn change_token(&self) -> Result<Vec<u8>, String> {
        Ok(self.history.len().to_string().into_bytes())
    }
    fn changes_since(&self, token: &[u8]) -> Option<Changes> {
        let at: usize = std::str::from_utf8(token).ok()?.parse().ok()?;
        let new = self.history.get(at..).filter(|_| at >= self.expired_before)?;
        let deleted: Vec<String> = new.iter().flat_map(|c| c.deleted.clone()).collect();
        let changed = new.iter().flat_map(|c| c.changed.clone()).filter(|id| !deleted.contains(id)).collect();
        Some(Changes { changed, deleted, albums: new.iter().any(|c| c.albums) })
    }
    fn picture(&self, id: &str, _long_edge: u32) -> Result<Vec<u8>, PictureError> {
        let item = self.items.iter().find(|i| i.asset.id == id).ok_or(PictureError::NotFound)?;
        match item.cloud {
            Cloud::Offline => Err(PictureError::Failed("offline".into())),
            _ if item.picture.is_empty() => Err(PictureError::Failed("no picture".into())),
            _ => Ok(item.picture.clone()),
        }
    }
    fn albums(&self) -> Vec<Album> {
        self.albums.clone()
    }
    fn create_album(&mut self, title: &str) -> Result<String, String> {
        if let Some(why) = &self.refuse_changes {
            return Err(why.clone());
        }
        let id = format!("STANDIN-ALBUM-{:04}/L0/040", self.albums.len());
        self.albums.push(Album { id: id.clone(), title: title.to_owned(), ..Album::default() });
        Ok(id)
    }
}

/// A test account whose home is this folder.
#[derive(Clone, Debug)]
pub struct TestAccount(pub PathBuf);

impl Host for TestAccount {
    fn macos_major(&self) -> Option<u32> {
        Some(guard::MIN_MACOS)
    }
    fn bundle_id(&self) -> Option<String> {
        Some(guard::TEST_BUNDLE.into())
    }
    fn has_usage_description(&self) -> bool {
        true
    }
    fn account(&self) -> Option<Account> {
        Some(Account { uid: 777, name: guard::TEST_ACCOUNT.into(), home: self.0.clone() })
    }
}

/// A stand-in library that a test goes on changing, as another app would, while LightCraft has it.
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<StandIn>>);

impl Shared {
    /// A library that passes the guard on `host`: empty, set up and registered.
    pub fn registered(host: &TestAccount) -> Shared {
        let shared = Shared::default();
        let library = shared.clone();
        let done = guard::Confirmed::by_user(true).and_then(|yes| guard::set_up(host, move || library, yes));
        debug_assert!(done.is_ok(), "{done:?}");
        shared
    }

    pub fn edit<T>(&self, f: impl FnOnce(&mut StandIn) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl PhotosLibrary for Shared {
    fn request_access(&mut self) -> Access {
        self.edit(|l| l.request_access())
    }
    fn asset_count(&self) -> usize {
        self.edit(|l| l.asset_count())
    }
    fn assets(&self, start: usize, limit: usize) -> Vec<Asset> {
        self.edit(|l| l.assets(start, limit))
    }
    fn asset_ids(&self) -> Vec<String> {
        self.edit(|l| l.asset_ids())
    }
    fn favourites(&self) -> Vec<String> {
        self.edit(|l| l.favourites())
    }
    fn assets_by_id(&self, ids: &[String]) -> Vec<Asset> {
        self.edit(|l| l.assets_by_id(ids))
    }
    fn albums(&self) -> Vec<Album> {
        self.edit(|l| l.albums())
    }
    fn album_assets(&self, album: &str) -> Vec<String> {
        self.edit(|l| l.album_assets(album))
    }
    fn change_token(&self) -> Result<Vec<u8>, String> {
        self.edit(|l| l.change_token())
    }
    fn changes_since(&self, token: &[u8]) -> Option<Changes> {
        self.edit(|l| l.changes_since(token))
    }
    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, PictureError> {
        self.edit(|l| l.picture(id, long_edge))
    }
    fn create_album(&mut self, title: &str) -> Result<String, String> {
        self.edit(|l| l.create_album(title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_or_stopped_download_returns_no_bytes() {
        let mut lib = StandIn::default();
        let ok = lib.add("a.RW2", b"0123456789", Cloud::Downloads);
        let drops = lib.add("b.RW2", b"0123456789", Cloud::DropsAfter(4));
        let offline = lib.add("c.RW2", b"0123456789", Cloud::Offline);
        let go = AtomicBool::new(false);
        let mut seen = Vec::new();
        assert_eq!(lib.fetch_original(&ok, &go, &mut |p| seen.push(p)).as_deref(), Ok(&b"0123456789"[..]));
        assert!(seen.is_sorted() && seen.last() == Some(&1.0), "{seen:?}");
        assert_eq!(lib.fetch_original(&drops, &go, &mut |_| ()), Err(FetchError::Interrupted));
        assert_eq!(lib.fetch_original(&offline, &go, &mut |_| ()), Err(FetchError::Offline));
        let stop = AtomicBool::new(false);
        let stopped = lib.fetch_original(&ok, &stop, &mut |_| stop.store(true, Ordering::Relaxed));
        assert_eq!(stopped, Err(FetchError::Cancelled));
        lib.delete_elsewhere(&ok);
        assert_eq!(lib.fetch_original(&ok, &go, &mut |_| ()), Err(FetchError::NotFound));
    }
}
