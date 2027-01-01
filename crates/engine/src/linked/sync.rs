//! From what a provider says to the linked library's catalog.
//!
//! None of it is an edit of the user's: it goes past the undo history, and is saved like any
//! change. Applying the same thing twice changes nothing, so a sync that stopped half way is
//! finished by running it again.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use lightcraft_catalog::{Album, AlbumId, Catalog, MediaKind, Meta, Op, Photo, PhotoId, Source};

use super::provider::{Album as TheirAlbum, Asset};
use super::{FAVOURITES, State, asset_of, depth, linked, original_path, same_place};
use crate::{EngineError, Result, Session};

/// An album with its assets in album order.
pub type Listed = (TheirAlbum, Vec<String>);

/// One step of a sync. Several may be needed for a large library.
#[derive(Clone, Debug, Default)]
pub struct Batch {
    /// Assets that are new or may have changed.
    pub assets: Vec<Asset>,
    /// Assets that are no longer there.
    pub deleted: Vec<String>,
    /// On the last step of a full listing: every asset there is. Records of others go.
    pub all: Option<HashSet<String>>,
    /// Every album, when any changed. After the assets they hold.
    pub albums: Option<Vec<Listed>>,
    /// On the last step: how far this follows the provider.
    pub token: Option<Vec<u8>>,
    /// This is what was read again after a change was refused.
    pub again: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

/// What identifies the picture of `asset` as it is now: another app's edit gives a new one.
fn content(asset: &Asset) -> String {
    format!("linked:{}:{}", asset.id, asset.modified.map_or(0, |m| (m * 1000.0) as i64))
}

/// Capture time as the clock of this Mac's time zone shows it: a provider gives the moment, and
/// not the camera's zone.
fn captured(asset: &Asset) -> Option<String> {
    Some(crate::import::local_civil(asset.created? as i64))
}

/// The record's facts that the provider decides, on top of what the record holds already.
fn meta(asset: &Asset, old: &Meta) -> Meta {
    // (in the order they have here: a provider may keep its own, and that is no change)
    let set = |words: &[String]| words.iter().cloned().collect::<HashSet<_>>();
    let keywords = if set(&old.keywords) == set(&asset.keywords) { &old.keywords } else { &asset.keywords };
    // (nor is a place that came back rounded)
    let gps = if same_place(old.gps, asset.location) { old.gps } else { asset.location };
    Meta { gps, caption: asset.caption.clone(), keywords: keywords.clone(), ..old.clone() }
}

fn record(id: PhotoId, library: &Path, asset: &Asset, now: &str) -> Photo {
    // of a RAW+JPEG pair, the raw is what will be developed
    let name = asset.raw_name.as_ref().unwrap_or(&asset.file_name);
    let path = original_path(library, &asset.id, name);
    let format = Path::new(name).extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default();
    let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, name, &format, asset.width, asset.height, now);
    // An image until its original is here, a raw too: what is shown is the provider's finished picture,
    // which must not be developed as sensor data.
    p.kind = MediaKind::Image;
    p.captured = captured(asset);
    p.content_hash = Some(content(asset));
    p.rating = asset.rating.min(5);
    p.meta = meta(asset, &p.meta);
    // seen, but not one of the person's own: only its albums show it, and no album of theirs can hold it
    p.local = asset.read_only;
    p
}

/// What makes the record `p` say what `asset` says.
fn updates(p: &Photo, asset: &Asset) -> Vec<Op> {
    let mut ops = Vec::new();
    let id = p.id;
    if p.deleted {
        ops.push(Op::SetDeleted { id, deleted: false }); // back from Recently Deleted
    }
    if p.local != asset.read_only {
        ops.push(Op::SetLocal { id, local: asset.read_only });
    }
    // (one being developed is not the provider's picture)
    if !super::edit::is_open(p) && p.content_hash.as_deref() != Some(&content(asset)) {
        ops.push(Op::SetContent {
            id,
            width: asset.width,
            height: asset.height,
            file_size: p.file_size,
            content_hash: Some(content(asset)),
            preview_only: p.preview_only.clone(),
            preview_checked: p.preview_checked.clone(),
        });
    }
    if p.rating != asset.rating.min(5) {
        ops.push(Op::SetRating { id, rating: asset.rating.min(5) });
    }
    let wanted = meta(asset, &p.meta);
    if p.meta != wanted {
        ops.push(Op::SetMeta { id, meta: Box::new(wanted) });
    }
    if p.captured != captured(asset) {
        ops.push(Op::SetCaptured { id, captured: captured(asset) });
    }
    ops
}

/// Make the catalog's albums those in `listed`.
fn album_ops(cat: &mut Catalog, state: &mut State, listed: &[Listed], records: &HashMap<String, PhotoId>) -> Vec<Op> {
    let known = std::mem::take(&mut state.albums);
    state.read_only.clear();
    // Everything that moves first goes to the top, so that no order of moves makes a loop and no
    // folder that goes away still holds something.
    let (mut lifts, mut makes, mut moves) = (Vec::new(), Vec::new(), Vec::new());
    for (album, assets) in listed {
        let parent = album.parent.as_ref().and_then(|p| state.albums.get(p)).map(|id| AlbumId(*id));
        let photos: Vec<PhotoId> = assets.iter().filter_map(|a| records.get(a)).copied().collect();
        let old = known.get(&album.id).and_then(|id| cat.album(AlbumId(*id))).filter(|a| a.folder == album.folder);
        let id = match old {
            Some(old) => {
                let id = old.id;
                if old.name != album.title {
                    makes.push(Op::RenameAlbum { id, name: album.title.clone() });
                }
                if old.parent != parent {
                    lifts.push(Op::MoveAlbum { id, parent: None });
                    moves.push(Op::MoveAlbum { id, parent });
                }
                if old.photos != photos {
                    makes.push(Op::SetAlbumPhotos { id, photos });
                }
                id
            }
            None => {
                // (one whose deletion was refused is what it was)
                let before = known.get(&album.id).map(|id| AlbumId(*id)).filter(|id| cat.album(*id).is_none());
                let id = before.unwrap_or_else(|| cat.alloc_album_id());
                let mut new = Album::new(id, album.title.clone());
                (new.parent, new.folder, new.photos) = (parent, album.folder, photos);
                makes.push(Op::AddAlbum { album: new });
                id
            }
        };
        state.albums.insert(album.id.clone(), id.0);
        if album.read_only {
            state.read_only.insert(id.0);
        }
    }
    // The rest are gone there, or were left by a sync that stopped before it was noted.
    let kept: HashSet<u64> = state.albums.values().copied().collect();
    let mut gone: Vec<&Album> = cat.albums().filter(|a| !kept.contains(&a.id.0)).collect();
    gone.sort_by_key(|a| std::cmp::Reverse(depth(cat, a)));
    lifts.into_iter().chain(gone.into_iter().map(|a| Op::RemoveAlbum { id: a.id })).chain(makes).chain(moves).collect()
}

/// The album that stands for the provider's favourites.
pub fn favourites(assets: Vec<String>) -> Listed {
    (TheirAlbum { id: FAVOURITES.into(), title: "Favourites".into(), ..TheirAlbum::default() }, assets)
}

impl Session {
    /// Apply one step of a sync to the open linked library.
    pub fn apply_linked(&mut self, batch: Batch) -> Result<Applied> {
        let library = linked(self).ok_or_else(|| EngineError::Other("the open library is not a linked library".into()))?.to_path_buf();
        let mut records = self.take_linked_records();
        let mut done = Applied::default();
        let mut ops = Vec::new();
        let now = crate::import::system_clock();
        // Hidden by their owner, and there perhaps behind a password: nothing of them is kept here. Videos can't be played.
        let (hidden, shown): (Vec<_>, Vec<_>) = batch.assets.into_iter().partition(|a| a.hidden || a.video);
        let mut state = self.linked_state().into_owned();
        let zone = super::zone_name();
        let waiting = self.linked.outbox.assets();
        let (later, now_due): (Vec<_>, Vec<_>) = shown.iter().partition(|a| waiting.contains(a.id.as_str()));
        let later: Vec<String> = later.into_iter().map(|a| a.id.clone()).collect();
        for asset in now_due {
            if let Some(open) = state.open.get_mut(&asset.id) {
                (open.content, open.size) = (content(asset), (asset.width, asset.height));
            }
            match records.get(&asset.id).and_then(|id| self.catalog.photo(*id)) {
                Some(p) => {
                    let changes = updates(p, asset);
                    done.updated += usize::from(!changes.is_empty());
                    ops.extend(changes);
                }
                None => {
                    let id = self.catalog.alloc_photo_id();
                    ops.push(Op::AddPhoto { photo: Box::new(record(id, &library, asset, &now)) });
                    records.insert(asset.id.clone(), id);
                    done.added += 1;
                }
            }
        }
        // What was not taken in is read again after the changes that wait: none of them need be a change of the photo that
        // the provider tells of.
        self.linked.outbox.read_later(later);
        // Set aside, not dropped: an asset recovered there comes back under the same
        // identifier, and with it LightCraft's own marks.
        let mut gone: HashSet<String> = batch.deleted.into_iter().collect();
        if let Some(all) = &batch.all {
            gone.extend(records.keys().chain(state.hidden.keys()).filter(|id| !all.contains(*id)).cloned());
        }
        let mut dropped: Vec<PhotoId> = hidden.iter().filter_map(|a| records.remove(&a.id)).collect();
        for id in gone.iter().filter_map(|a| records.get(a)).copied() {
            match self.catalog.photo(id) {
                // no longer shared with the person: not theirs to find in Recently Deleted
                Some(p) if p.local => dropped.push(id),
                Some(p) if !p.deleted => {
                    ops.push(Op::SetDeleted { id, deleted: true });
                    done.removed += 1;
                }
                _ => {}
            }
        }
        self.forget_hidden(&gone, &mut state);
        // (an edit that is not saved yet is, though its photo goes)
        self.part_with(&dropped, &mut state)?;
        records.retain(|_, id| !dropped.contains(id));
        if !dropped.is_empty() {
            let gone = dropped.iter().filter_map(|id| asset_of(self.catalog.photo(*id)?)).collect();
            super::journal::forget(&library, &gone).map_err(|e| EngineError::NotSaved(e.to_string()))?;
        }
        let mut files = Vec::new();
        for p in dropped.iter().filter_map(|id| self.catalog.photo(*id)) {
            // (one being developed has a stand-in too, under the name it had while shown)
            let was = asset_of(p).and_then(|a| Some(super::edit::shown(p, &library, &a, &state.open.remove(&a)?)));
            files.extend(was.and_then(|p| super::stand_in_path(self, &p)));
            files.extend(super::stand_in_path(self, p));
            let original = super::fetched_path(&library, p);
            files.extend(original.filter(|f| state.hidden.values().all(|h| h.original.as_ref() != Some(f))));
            ops.push(Op::RemovePhoto { id: p.id });
            done.removed += 1;
        }
        self.forget_older(&ops);
        self.apply_outside_history(ops)?;
        for file in files {
            if let Err(e) = std::fs::remove_file(&file)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("linked library: a hidden photo's picture could not be deleted: {e}");
            }
        }
        // (with a change of an album under way, what was listed before it is out of date; it is listed again after)
        if batch.albums.is_some() && self.linked.outbox.albums() {
            self.linked.outbox.read_later([]);
        } else if let Some(listed) = &batch.albums {
            let ops = album_ops(&mut self.catalog, &mut state, listed, &records);
            self.forget_older(&ops);
            self.apply_outside_history(ops)?;
        }
        if let Some(token) = batch.token {
            state.token = token;
            if batch.all.is_some() {
                state.zone = zone;
            }
        }
        if (batch.again || batch.all.is_some()) && self.linked.outbox.is_done() {
            state.waiting = false;
        }
        // The catalog first: a state that is ahead of it would skip what was lost.
        self.persist_if_dirty();
        self.flush_log()?;
        if let Some((_, why)) = self.unsaved() {
            return Err(EngineError::NotSaved(why.to_owned()));
        }
        self.change_linked_state(|known| *known = state)?;
        self.keep_linked_records(records);
        Ok(done)
    }

    /// Take out the videos that an earlier version took in. They stay with the provider.
    pub fn leave_out_linked_videos(&mut self) -> Result<()> {
        let videos = self.catalog.photos().filter(|p| p.is_video()).filter_map(|p| asset_of(p));
        let assets: Vec<_> = videos.map(|id| Asset { id, video: true, ..Asset::default() }).collect();
        if !assets.is_empty() {
            self.apply_linked(Batch { assets, ..Batch::default() })?;
        }
        Ok(())
    }

    /// Take over what the original of `asset` says about itself, camera and exposure for example.
    /// What the provider stores stays as it has it.
    pub fn apply_linked_original(&mut self, asset: &str, info: crate::media::ProbeInfo) -> Result<()> {
        let Some(p) = self.linked_photo(asset).and_then(|id| self.catalog.photo(id)) else { return Ok(()) };
        let (id, old) = (p.id, &p.meta);
        let meta = Meta { gps: old.gps, caption: old.caption.clone(), keywords: old.keywords.clone(), ..info.meta };
        let mut ops = Vec::new();
        if meta != *old {
            ops.push(Op::SetMeta { id: p.id, meta: Box::new(meta) });
        }
        if p.file_size != info.file_size {
            ops.push(Op::SetContent {
                id: p.id,
                width: p.width,
                height: p.height,
                file_size: info.file_size,
                content_hash: p.content_hash.clone(),
                preview_only: p.preview_only.clone(),
                preview_checked: p.preview_checked.clone(),
            });
        }
        self.apply_outside_history(ops)?;
        self.keep_read_facts(id);
        Ok(())
    }

    /// Forget the undo steps when one would bring back what `ops`, from the provider, replace: undoing it would also
    /// take back what someone else changed, and no note of that is kept ([`super::journal`]).
    fn forget_older(&mut self, ops: &[Op]) {
        let same = |id: &AlbumId, photos: &[PhotoId]| {
            let set = |p: &[PhotoId]| p.iter().copied().collect::<HashSet<_>>();
            self.catalog.album(*id).is_some_and(|a| set(&a.photos) == set(photos))
        };
        let mut new = super::send::Elsewhere::default();
        for op in ops {
            match op {
                Op::SetMeta { id, .. } => drop(new.words.insert(*id)),
                Op::SetRating { id, .. } => drop(new.ratings.insert(*id)),
                Op::SetCaptured { id, .. } => drop(new.times.insert(*id)),
                Op::SetAlbumPhotos { id, photos } if same(id, photos) => {} // only in another order
                Op::SetAlbumPhotos { id, .. } | Op::RemoveAlbum { id } | Op::RenameAlbum { id, .. } => drop(new.albums.insert(*id)),
                _ => {}
            }
        }
        if self.undo.iter().chain(&self.redo).any(|e| super::send::brings_back(&e.op, &new)) {
            self.undo.clear();
            self.redo.clear();
        }
    }
}
