//! An in-memory provider with simulated download states. It says how LightCraft behaves, never how
//! a real provider does.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::{
    Ability, Album, Asset, Change, Changes, EditError, EditState, Edited, Editor, FetchError, Info, Organizer, PhotoLibrary, Provider, Settings,
    Wake, Watching,
};

/// Where an original is, and what happens when it is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cloud {
    Here,
    Downloads,
    /// The computer is offline.
    Offline,
    /// The connection drops after this many bytes.
    DropsAfter(usize),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub asset: Asset,
    pub original: Vec<u8>,
    pub cloud: Cloud,
    /// What [`PhotoLibrary::picture`] gives; empty: none.
    pub picture: Vec<u8>,
    pub edited: Edited,
    /// How many edits and reverts there have been.
    pub edits: usize,
    /// What [`Self::picture`] was before the first edit.
    pub unedited: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct StandIn {
    pub items: Vec<Item>,
    pub albums: Vec<Album>,
    /// Asset identifiers by album.
    pub members: Vec<(String, Vec<String>)>,
    /// What happened, one entry per change; a change token is a position in it.
    pub history: Vec<Changes>,
    /// Every question fails with this reason, as when the network is gone.
    pub down: Option<String>,
    /// It is no longer the library that was opened.
    pub swapped: bool,
    /// What every save, revert and change answers instead of being done.
    pub refuses: Option<EditError>,
    /// Assets that can't be changed.
    pub locked: Vec<String>,
    /// The changes that were made, in order.
    pub made: Vec<Change>,
    /// It keeps no changes at all.
    pub view_only: bool,
    /// Neither photos nor albums can be made, changed in number or deleted: only what is said of a photo, and its edit.
    pub marks_only: bool,
    /// Tokens before this position have expired.
    pub expired_before: usize,
    /// It tells when something changes ([`PhotoLibrary::watch`]), to those who listen.
    pub tells: bool,
    /// How many times the token was asked for.
    pub looks: usize,
    /// How many times the photos of an album were asked for.
    pub albums_read: usize,
}

/// How many parts an original arrives in.
const PARTS: usize = 4;

impl StandIn {
    /// A new asset, newer than those before it.
    pub fn add(&mut self, file_name: &str, original: &[u8], cloud: Cloud) -> String {
        let n = self.items.len();
        let id = format!("STANDIN-{n:04}/L0/001");
        let at = Some(1_700_000_000.0 + n as f64);
        let asset = Asset { id: id.clone(), file_name: file_name.to_owned(), width: 60, height: 40, created: at, modified: at, ..Asset::default() };
        self.items.push(Item { asset, original: original.to_vec(), cloud, picture: Vec::new(), edited: Edited::No, edits: 0, unedited: Vec::new() });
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

    /// Another app edits or reverts the picture.
    pub fn edit_elsewhere(&mut self, id: &str, picture: &[u8], edited: Edited) {
        for item in self.items.iter_mut().filter(|i| i.asset.id == id) {
            if item.edited == Edited::No {
                item.unedited = std::mem::take(&mut item.picture);
            }
            item.picture = if edited == Edited::No { item.unedited.clone() } else { picture.to_vec() };
            item.edited = edited.clone();
            item.edits += 1;
        }
        self.change_elsewhere(id, |_| ());
    }

    fn state(&self, id: &str) -> Result<EditState, EditError> {
        self.up().map_err(EditError::Failed)?;
        let item = self.items.iter().find(|i| i.asset.id == id).ok_or(EditError::NotFound)?;
        Ok(EditState { revision: format!("r{}", item.edits), edited: item.edited.clone() })
    }

    fn change(&mut self, id: &str, picture: &[u8], edited: Edited, on: &str) -> Result<(), EditError> {
        if self.state(id)?.revision != on {
            return Err(EditError::Changed);
        }
        if let Some(why) = &self.refuses {
            return Err(why.clone());
        }
        self.edit_elsewhere(id, picture, edited);
        Ok(())
    }

    /// All of `change` or none of it.
    fn organize(&mut self, change: &Change) -> Result<Option<String>, EditError> {
        self.up().map_err(EditError::Failed)?;
        if let Some(why) = &self.refuses {
            return Err(why.clone());
        }
        if !change.ids().iter().all(|id| self.items.iter().any(|i| i.asset.id == *id)) {
            return Err(EditError::NotFound);
        }
        if change.ids().iter().any(|id| self.locked.contains(id)) {
            return Err(EditError::NotEditable);
        }
        if let Some(album) = change.album()
            && !self.albums.iter().any(|a| a.id == album)
        {
            return Err(EditError::Failed("no such album".into()));
        }
        let each = |l: &mut Self, edit: &dyn Fn(&mut Asset)| change.ids().iter().for_each(|id| l.change_elsewhere(id, edit));
        let mut new = None;
        match change {
            Change::Rating { stars, .. } => each(self, &|a| a.rating = *stars),
            Change::Favourite { on, .. } => each(self, &|a| a.favourite = *on),
            Change::Caption { text, .. } => each(self, &|a| a.caption.clone_from(text)),
            Change::Keywords { add, remove, .. } => each(self, &|a| {
                a.keywords.retain(|k| !remove.contains(k) && !add.contains(k));
                a.keywords.extend_from_slice(add);
                a.keywords.sort(); // in an order of its own
            }),
            Change::Created { ids, at } => ids.iter().zip(at).for_each(|(id, at)| self.change_elsewhere(id, |a| a.created = Some(*at as f64))),
            Change::Location { place, .. } => each(self, &|a| a.location = *place),
            Change::Delete { ids } => ids.iter().for_each(|id| self.delete_elsewhere(id)),
            Change::NewAlbum { title, folder, parent } => {
                let id = format!("MADE-{}", self.made.len());
                self.albums.push(Album { id: id.clone(), title: title.clone(), folder: *folder, parent: parent.clone(), read_only: false });
                self.members.push((id.clone(), Vec::new()));
                new = Some(id);
            }
            Change::RenameAlbum { album, title } => {
                self.albums.iter_mut().filter(|a| a.id == *album).for_each(|a| a.title.clone_from(title));
            }
            Change::DeleteAlbum { album } => {
                if self.albums.iter().any(|a| a.parent.as_ref() == Some(album)) {
                    return Err(EditError::Failed("the folder is not empty".into()));
                }
                self.albums.retain(|a| a.id != *album);
                self.members.retain(|(a, _)| a != album);
            }
            Change::AddToAlbum { album, ids } | Change::RemoveFromAlbum { album, ids } => {
                for (_, held) in self.members.iter_mut().filter(|(a, _)| a == album) {
                    held.retain(|a| !ids.contains(a));
                    if matches!(change, Change::AddToAlbum { .. }) {
                        held.extend_from_slice(ids);
                    }
                }
            }
        }
        if change.album().is_some() || new.is_some() {
            self.history.push(Changes { albums: true, ..Changes::default() });
        }
        self.made.push(change.clone());
        Ok(new)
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
}

impl StandIn {
    fn up(&self) -> Result<(), String> {
        self.down.clone().map_or(Ok(()), Err)
    }
}

impl PhotoLibrary for StandIn {
    fn check(&self) -> Result<(), String> {
        if self.swapped { Err("another library is open".into()) } else { Ok(()) }
    }
    fn asset_ids(&self) -> Result<Vec<String>, String> {
        self.up()?;
        Ok(self.items.iter().rev().map(|i| i.asset.id.clone()).collect())
    }
    fn assets_by_id(&self, ids: &[String]) -> Result<Vec<Asset>, String> {
        self.up()?;
        let ids: HashSet<&String> = ids.iter().collect();
        Ok(self.items.iter().rev().filter(|i| ids.contains(&i.asset.id)).map(|i| i.asset.clone()).collect())
    }
    fn favourites(&self) -> Result<Option<Vec<String>>, String> {
        self.up()?;
        Ok(Some(self.items.iter().filter(|i| i.asset.favourite && !i.asset.hidden).map(|i| i.asset.id.clone()).collect()))
    }
    fn albums(&self) -> Result<Vec<Album>, String> {
        self.up()?;
        Ok(self.albums.clone())
    }
    fn album_assets(&self, album: &str) -> Result<Vec<String>, String> {
        self.up()?;
        Ok(self.members.iter().find(|(a, _)| a == album).map(|(_, m)| m.clone()).unwrap_or_default())
    }
    fn change_token(&self) -> Result<Vec<u8>, String> {
        self.up()?;
        Ok(self.history.len().to_string().into_bytes())
    }
    fn changes_since(&self, token: &[u8]) -> Result<Option<Changes>, String> {
        self.up()?;
        let at = std::str::from_utf8(token).ok().and_then(|t| t.parse::<usize>().ok()).filter(|at| *at >= self.expired_before);
        Ok(at.and_then(|at| self.history.get(at..)).map(|new| Changes {
            changed: new.iter().flat_map(|c| c.changed.clone()).collect(),
            deleted: new.iter().flat_map(|c| c.deleted.clone()).collect(),
            albums: new.iter().any(|c| c.albums),
        }))
    }
    fn picture(&self, id: &str, _long_edge: u32) -> Result<Vec<u8>, String> {
        self.up()?;
        let item = self.items.iter().find(|i| i.asset.id == id).ok_or("not found")?;
        match item.cloud {
            Cloud::Offline => Err("offline".into()),
            _ if item.picture.is_empty() => Err("no picture".into()),
            _ => Ok(item.picture.clone()),
        }
    }
    fn picture_here(&self, id: &str, long_edge: u32) -> Result<Option<Vec<u8>>, String> {
        if self.original_here(id) == Some(true) { self.picture(id, long_edge).map(Some) } else { Ok(None) }
    }
    fn original_here(&self, id: &str) -> Option<bool> {
        self.items.iter().find(|i| i.asset.id == id).map(|i| i.cloud == Cloud::Here)
    }
    fn fetch_original(&self, id: &str, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), FetchError> {
        let failed = |e: std::io::Error| FetchError::Write(e.to_string());
        let item = self.items.iter().find(|i| i.asset.id == id).ok_or(FetchError::NotFound)?;
        let drops = match item.cloud {
            Cloud::Here | Cloud::Downloads => usize::MAX,
            Cloud::Offline => return Err(FetchError::Offline),
            Cloud::DropsAfter(n) => n,
        };
        let mut out = std::fs::File::create(to).map_err(failed)?;
        let mut got = 0;
        for part in item.original.chunks(item.original.len().div_ceil(PARTS).max(1)) {
            if cancel.load(Ordering::Relaxed) {
                return Err(FetchError::Cancelled);
            }
            if got >= drops {
                return Err(FetchError::Interrupted);
            }
            out.write_all(part).map_err(failed)?;
            got += part.len();
            progress(got as f64 / item.original.len() as f64);
        }
        Ok(())
    }
}

/// A stand-in library that a test goes on changing, as another app would, while LightCraft has it.
/// It is its own provider.
#[derive(Clone, Default)]
pub struct Shared {
    library: Arc<Mutex<StandIn>>,
    listening: Listening,
}

/// Who is told, each under a number of its own.
type Listening = Arc<Mutex<Vec<(usize, Wake)>>>;

/// Ends the telling when dropped.
struct Listener(usize, Listening);

impl Drop for Listener {
    fn drop(&mut self) {
        self.1.lock().unwrap_or_else(PoisonError::into_inner).retain(|(n, _)| *n != self.0);
    }
}

/// The stand-in provider's name.
pub const NAME: &str = "Photo Shelf";

impl Shared {
    pub fn edit<T>(&self, f: impl FnOnce(&mut StandIn) -> T) -> T {
        let mut library = self.library.lock().unwrap_or_else(PoisonError::into_inner);
        let now = |l: &StandIn| (l.history.len(), l.swapped);
        let before = now(&library);
        let answer = f(&mut library);
        let tells = library.tells && now(&library) != before;
        drop(library);
        if tells {
            self.tell();
        }
        answer
    }

    /// Tell those who listen that something may have changed.
    pub fn tell(&self) {
        let listening: Vec<Wake> = self.listening.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(_, wake)| wake.clone()).collect();
        listening.iter().for_each(|wake| wake());
    }

    /// How many listen.
    pub fn listeners(&self) -> usize {
        self.listening.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

impl Provider for Shared {
    fn info(&self) -> Info {
        Info { id: "photo-shelf".into(), name: NAME.into(), follow_every: Duration::from_millis(500) }
    }
    fn available(&self) -> Result<(), String> {
        Ok(())
    }
    fn open(&self) -> Result<Box<dyn PhotoLibrary>, String> {
        self.edit(|l| l.check())?;
        Ok(Box::new(self.clone()))
    }
}

/// The largest settings the stand-in keeps.
pub const LIMIT: usize = 100_000;

impl Editor for Shared {
    fn limit(&self) -> usize {
        LIMIT
    }
    fn state(&self, id: &str, _: &AtomicBool) -> Result<EditState, EditError> {
        self.edit(|l| l.state(id))
    }
    fn is_ours(&self, id: &str) -> bool {
        self.edit(|l| l.items.iter().any(|i| i.asset.id == id && matches!(i.edited, Edited::Here(_))))
    }
    fn save(&self, id: &str, picture: &Path, settings: &Settings, on: &str, _: &AtomicBool) -> Result<(), EditError> {
        let picture = std::fs::read(picture).map_err(|e| EditError::Failed(e.to_string()))?;
        self.edit(|l| l.change(id, &picture, Edited::Here(settings.clone()), on))
    }
    fn revert(&self, id: &str, on: &str, _: &AtomicBool) -> Result<(), EditError> {
        self.edit(|l| l.change(id, &[], Edited::No, on))
    }
}

impl Organizer for Shared {
    fn abilities(&self) -> &[Ability] {
        use Ability::*;
        if self.edit(|l| l.marks_only) {
            return &[Rating, Favourite, Caption, Keywords, Created, Location];
        }
        &[Rating, Favourite, Caption, Keywords, Albums, Folders, Delete, Created, Location]
    }
    fn change(&self, change: &Change) -> Result<Option<String>, EditError> {
        self.edit(|l| l.organize(change))
    }
}

impl PhotoLibrary for Shared {
    fn editor(&self) -> Option<&dyn Editor> {
        self.edit(|l| !l.view_only).then_some(self as &dyn Editor)
    }
    fn organizer(&self) -> Option<&dyn Organizer> {
        self.edit(|l| !l.view_only).then_some(self as &dyn Organizer)
    }
    fn check(&self) -> Result<(), String> {
        self.edit(|l| l.check())
    }
    fn asset_ids(&self) -> Result<Vec<String>, String> {
        self.edit(|l| l.asset_ids())
    }
    fn assets_by_id(&self, ids: &[String]) -> Result<Vec<Asset>, String> {
        self.edit(|l| l.assets_by_id(ids))
    }
    fn favourites(&self) -> Result<Option<Vec<String>>, String> {
        self.edit(|l| l.favourites())
    }
    fn albums(&self) -> Result<Vec<Album>, String> {
        self.edit(|l| l.albums())
    }
    fn album_assets(&self, album: &str) -> Result<Vec<String>, String> {
        self.edit(|l| {
            l.albums_read += 1;
            l.album_assets(album)
        })
    }
    fn change_token(&self) -> Result<Vec<u8>, String> {
        self.edit(|l| {
            l.looks += 1;
            l.change_token()
        })
    }
    fn watch(&self, wake: Wake) -> Option<Watching> {
        if !self.edit(|l| l.tells) {
            return None;
        }
        let mut listening = self.listening.lock().unwrap_or_else(PoisonError::into_inner);
        let n = listening.last().map_or(0, |(n, _)| n + 1);
        listening.push((n, wake));
        Some(Box::new(Listener(n, self.listening.clone())))
    }
    fn changes_since(&self, token: &[u8]) -> Result<Option<Changes>, String> {
        self.edit(|l| l.changes_since(token))
    }
    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, String> {
        self.edit(|l| l.picture(id, long_edge))
    }
    fn picture_here(&self, id: &str, long_edge: u32) -> Result<Option<Vec<u8>>, String> {
        self.edit(|l| l.picture_here(id, long_edge))
    }
    fn original_here(&self, id: &str) -> Option<bool> {
        self.edit(|l| l.original_here(id))
    }
    fn fetch_original(&self, id: &str, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), FetchError> {
        self.edit(|l| l.fetch_original(id, to, cancel, progress))
    }
}
