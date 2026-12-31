//! From what a provider says to the linked library's catalog.
//!
//! None of it is an edit of the user's: it goes past the undo history, and is saved like any
//! change. Applying the same thing twice changes nothing, so a sync that stopped half way is
//! finished by running it again.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use lightcraft_catalog::{Album, AlbumId, Catalog, MediaKind, Meta, Op, Photo, PhotoId, Source};
use serde::{Deserialize, Serialize};

use super::provider::{Album as TheirAlbum, Asset, Info};
use super::{STATE_FILE, asset_of, linked, original_path};
use crate::{EngineError, Result, Session};

const VERSION: u32 = 1;
/// The album that shows the provider's favourites, which are a mark there and no album.
pub(super) const FAVOURITES: &str = "favourites";

/// [`STATE_FILE`]. Losing it costs a full listing, and that photos being developed can be saved only
/// by replacing what is there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    version: u32,
    /// The provider ([`Info::id`]) and what people call it; empty: not noted yet.
    pub provider: String,
    pub name: String,
    /// How far the catalog has followed the provider ([`super::provider::PhotoLibrary::change_token`]);
    /// empty: list everything.
    pub token: Vec<u8>,
    /// The catalog's album for each of the provider's.
    pub(super) albums: BTreeMap<String, u64>,
    /// Those of the catalog's albums that only the provider changes.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) read_only: BTreeSet<u64>,
    /// The most bytes fetched originals may take; `None`: the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub originals_limit: Option<u64>,
    /// Changes made here were not all answered or read back: everything must be listed again ([`super::send`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) waiting: bool,
    /// The time zone the capture times were read in: the provider gives moments, the catalog has what a clock shows.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    zone: String,
    /// By asset, the photos that are open for developing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) open: BTreeMap<String, super::edit::Open>,
}

impl State {
    /// The state of the library at `dir`; none, damaged or of another version: a new one.
    pub fn load(dir: &Path) -> State {
        std::fs::read(dir.join(STATE_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .filter(|s: &State| s.version == VERSION)
            .unwrap_or(State { version: VERSION, ..State::default() })
    }

    /// Note whose photos the library at `dir` shows.
    pub fn note(dir: &Path, info: &Info) -> Result<State> {
        let mut state = State { provider: info.id.clone(), name: info.name.clone(), ..Self::load(dir) };
        if std::mem::take(&mut state.waiting) || state.zone != crate::import::zone_name() {
            state.token.clear(); // kept so until the listing is through
        }
        state.save(dir)?;
        Ok(state)
    }

    /// Whether the capture times in the catalog are by the clock of this computer as it is now.
    pub(super) fn times_are_right(&self) -> bool {
        self.zone == crate::import::zone_name()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let part = dir.join(format!("{STATE_FILE}.part"));
        let write = || -> std::io::Result<()> {
            std::fs::write(&part, serde_json::to_vec(self)?)?;
            std::fs::rename(&part, dir.join(STATE_FILE))
        };
        write().map_err(|e| EngineError::Other(format!("{STATE_FILE}: {e}")))
    }
}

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

/// The photo of each asset in the catalog.
pub(super) fn records(cat: &Catalog) -> HashMap<String, PhotoId> {
    cat.photos().filter(|p| p.copy_of.is_none()).filter_map(|p| Some((asset_of(p)?, p.id))).collect()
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

/// Whether two positions are the same but for rounding.
pub(super) fn same_place(a: Option<(f64, f64)>, b: Option<(f64, f64)>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6,
        (a, b) => a == b,
    }
}

fn record(id: PhotoId, library: &Path, asset: &Asset, now: &str) -> Photo {
    // of a RAW+JPEG pair, the raw is what will be developed
    let name = asset.raw_name.as_ref().unwrap_or(&asset.file_name);
    let path = original_path(library, &asset.id, name);
    let format = Path::new(name).extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default();
    let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, name, &format, asset.width, asset.height, now);
    // An image until its original is here, a raw too: what is shown is the provider's finished picture,
    // which must not be developed as sensor data.
    p.kind = if asset.video { MediaKind::Video } else { MediaKind::Image };
    p.duration = asset.duration;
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

pub(super) fn depth(cat: &Catalog, album: &Album) -> usize {
    // (bounded: a loop in a damaged catalog must not hang this)
    std::iter::successors(album.parent, |id| cat.album(*id)?.parent).take(1_000).count()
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
        let mut records = records(&self.catalog);
        let mut done = Applied::default();
        let mut ops = Vec::new();
        let now = crate::import::system_clock();
        // Hidden by their owner, and there perhaps behind a password: nothing of them is kept here.
        let (hidden, shown): (Vec<_>, Vec<_>) = batch.assets.into_iter().partition(|a| a.hidden);
        let mut state = State::load(&library);
        let zone = crate::import::zone_name();
        let waiting = self.linked_outbox.assets();
        for asset in shown.iter().filter(|a| !waiting.contains(a.id.as_str())) {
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
        // Set aside, not dropped: an asset recovered there comes back under the same
        // identifier, and with it LightCraft's own marks.
        let mut gone: HashSet<String> = batch.deleted.into_iter().collect();
        if let Some(all) = &batch.all {
            gone.extend(records.keys().filter(|id| !all.contains(*id)).cloned());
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
            files.extend(super::stand_in_path(self, p).into_iter().chain(super::fetched_path(&library, p)));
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
        if let Some(listed) = batch.albums.as_ref().filter(|_| !self.linked_outbox.albums()) {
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
        if (batch.again || batch.all.is_some()) && self.linked_outbox.is_done() {
            state.waiting = false;
        }
        // The catalog first: a state that is ahead of it would skip what was lost.
        self.persist_if_dirty();
        self.flush_log()?;
        if let Some((_, why)) = self.unsaved() {
            return Err(EngineError::NotSaved(why.to_owned()));
        }
        state.save(&library)?;
        Ok(done)
    }

    /// Take over what the original of `asset` says about itself, camera and exposure for example.
    /// What the provider stores stays as it has it.
    pub fn apply_linked_original(&mut self, asset: &str, info: crate::media::ProbeInfo) -> Result<()> {
        let Some(p) = self.catalog.photos().find(|p| asset_of(p).as_deref() == Some(asset)) else { return Ok(()) };
        let old = &p.meta;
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
        self.apply_outside_history(ops)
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

    /// Apply `ops` without an undo step, logged for saving like any change.
    pub(super) fn apply_outside_history(&mut self, ops: Vec<Op>) -> Result<()> {
        if ops.is_empty() {
            return Ok(());
        }
        let op = Op::Batch { ops };
        self.apply_through(op.clone(), Catalog::apply, true, None)?;
        self.pending_log.push(op);
        self.commits = self.commits.wrapping_add(1);
        Ok(())
    }
}
