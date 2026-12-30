//! An in-memory photo library with simulated iCloud states (APPLE_PHOTOS_SPEC.md 3.5). It says how
//! LightCraft behaves, never how iCloud does.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Access, Album, Asset, PhotosLibrary};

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
    /// Goes up when another app changes the asset.
    pub modified: u64,
}

#[derive(Clone, Debug)]
pub struct StandIn {
    pub access: Access,
    pub items: Vec<Item>,
    pub albums: Vec<Album>,
    /// Makes album creation fail with this reason.
    pub refuse_changes: Option<String>,
}

impl Default for StandIn {
    fn default() -> Self {
        Self { access: Access::Authorized, items: Vec::new(), albums: Vec::new(), refuse_changes: None }
    }
}

/// Bytes handed over at a time.
const PART: usize = 4;

impl StandIn {
    pub fn add(&mut self, file_name: &str, original: &[u8], cloud: Cloud) -> String {
        let id = format!("STANDIN-{:04}/L0/001", self.items.len());
        let asset = Asset { id: id.clone(), file_name: file_name.to_owned() };
        self.items.push(Item { asset, original: original.to_vec(), cloud, modified: 1 });
        id
    }

    /// Another app or device changes the asset.
    pub fn change_elsewhere(&mut self, id: &str) {
        for item in self.items.iter_mut().filter(|i| i.asset.id == id) {
            item.modified += 1;
        }
    }

    /// Another app or device deletes the asset.
    pub fn delete_elsewhere(&mut self, id: &str) {
        self.items.retain(|i| i.asset.id != id);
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
        self.items.iter().skip(start).take(limit).map(|i| i.asset.clone()).collect()
    }
    fn albums(&self) -> Vec<Album> {
        self.albums.clone()
    }
    fn create_album(&mut self, title: &str) -> Result<String, String> {
        if let Some(why) = &self.refuse_changes {
            return Err(why.clone());
        }
        let id = format!("STANDIN-ALBUM-{:04}/L0/040", self.albums.len());
        self.albums.push(Album { id: id.clone(), title: title.to_owned() });
        Ok(id)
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
