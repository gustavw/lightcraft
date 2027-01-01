//! Ratings, captions, keywords, favourites and albums of a linked library, sent to its provider
//! (docs/photo-provider-design.md, 12).
//!
//! The ordinary commands run on the catalog as in any library, Undo and Redo too. What they changed of what the
//! provider keeps is found by comparing the catalog before and after ([`Before::note`]), and waits in the [`Outbox`]
//! for the window to send, one change at a time. The provider still decides: what it refuses is read from it
//! again. What waits is noted in the library's state, so that a crash costs a full listing and not a difference.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use lightcraft_catalog::{Album, AlbumId, Catalog, Op, Photo, PhotoId};
use serde_json::{Value, json};

use super::provider::{Ability, Change, EditError, PhotoLibrary};
use super::{FAVOURITES, asset_of, depth, linked, name_of};
use crate::{EngineError, Result, Session};

/// The most photos in one change, so that a large selection shows progress and other changes get their turn.
const PART: usize = 200;

/// What the open library's provider lets be changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Can {
    pub changes: Vec<Ability>,
    /// It keeps edits.
    pub edits: bool,
}

impl Can {
    pub fn of(library: &dyn PhotoLibrary) -> Can {
        Can { changes: library.organizer().map(|o| o.abilities().to_vec()).unwrap_or_default(), edits: library.editor().is_some() }
    }
}

/// Changes that wait for the provider, in order.
#[derive(Default)]
pub struct Outbox {
    /// The library they are for, and what its provider can change. `None`: nobody sends.
    open: Option<(u64, Can)>,
    /// An album is named by the catalog's number until it is sent: a new one has no other name yet.
    queue: VecDeque<Queued>,
    /// The first is with the provider.
    sent: bool,
    /// Assets to read again when the rest is done; `Some` with none: the albums only.
    again: Option<BTreeSet<String>>,
}

struct Queued {
    change: Change,
    /// The album it makes there.
    makes: Option<AlbumId>,
}

impl Queued {
    fn deletes(&self, ours: AlbumId) -> bool {
        matches!(&self.change, Change::DeleteAlbum { album } if *album == name(ours))
    }
}

/// How a change went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// The album it made.
    pub made: Option<String>,
    /// Asset and reason of each photo it was not made for.
    pub failed: Vec<(String, String)>,
    /// Why nothing of it was made, when that is not about single photos.
    pub refused: Option<String>,
}

/// What the window does next.
pub enum Next {
    Send(Change),
    /// Something was refused: read these assets and the albums again.
    Read(Vec<String>),
}

/// The catalog before a command that may change what the provider keeps.
pub(crate) struct Before {
    catalog: Catalog,
    commits: u64,
}

impl Before {
    pub(crate) fn of(s: &Session, id: &str) -> Option<Before> {
        let concerns = super::policy::sends(id) || matches!(id, "edit.undo" | "edit.redo");
        (concerns && linked(s).is_some()).then(|| Before { catalog: s.catalog.clone(), commits: s.commits })
    }

    /// Queue what command `id` changed of the provider's. When the provider can't keep it, the command is taken back.
    pub(crate) fn note(self, s: &mut Session, id: &str, answer: &mut Value) -> Result<()> {
        let (library, can) = (s.library_generation(), s.linked.outbox.open.clone());
        let changes = match (differences(&self.catalog, &s.catalog, &Theirs::load(s)), can) {
            (Ok(changes), _) if changes.is_empty() => return Ok(()),
            (Ok(changes), Some((of, can))) if of == library => match changes.iter().find(|c| !can.changes.contains(&ability(&self.catalog, c))) {
                None => Ok(changes),
                Some(c) if matches!(ability(&self.catalog, c), Ability::Albums | Ability::Folders) => {
                    Err("albums and folders can't be changed from this program")
                }
                Some(_) => Err("this can't be changed from this program"),
            },
            (Ok(_), _) => Err("the photos can't be reached now"),
            (Err(why), _) => Err(why),
        };
        let noted = changes.map_err(|e| e.to_owned()).and_then(|changes| {
            if let Some(library) = linked(s) {
                super::journal::note(library, id, &self.catalog, &s.catalog).map_err(|e| format!("the earlier values can't be noted: {e}"))?;
            }
            note_waiting(s, true).map_err(|e| e.to_string())?;
            Ok(changes)
        });
        match noted {
            Ok(changes) => {
                if answer.is_null() {
                    *answer = json!({});
                }
                if let Some(o) = answer.as_object_mut() {
                    // not made there yet: a refusal comes later, and is shown
                    o.insert("sending".into(), changes.len().into());
                    let photos: HashSet<&String> = changes.iter().flat_map(|c| c.change.ids()).collect();
                    o.insert("sendingPhotos".into(), photos.len().into());
                }
                s.linked.outbox.add(changes);
                if s.linked.outbox.is_done() { note_waiting(s, false) } else { Ok(()) }
            }
            Err(why) => {
                match id {
                    "edit.undo" => drop(s.redo_step()?),
                    "edit.redo" => drop(s.undo_step()?),
                    _ => {
                        for _ in 0..s.commits.wrapping_sub(self.commits) {
                            s.undo_step()?;
                            s.redo.pop();
                        }
                    }
                }
                let name = linked(s).map(name_of).unwrap_or_default();
                Err(EngineError::Disabled(id.to_owned(), format!("{why} ({name}); nothing was changed")))
            }
        }
    }
}

/// Before command `id` runs: refuse what a linked library can't have, and keep what a change is compared with.
pub(crate) fn before(s: &Session, id: &str, journal: Option<&Value>) -> Result<Option<Before>> {
    if s.depth > 0 {
        return Ok(None); // (another command runs it, and is looked at itself)
    }
    super::policy::check(s, id, journal)?;
    Ok(Before::of(s, id))
}

/// Command `id` has run: have what it changed sent, or fail it.
pub(crate) fn after(s: &mut Session, before: Option<Before>, id: &str, answer: &mut Result<Value>) {
    if let (Some(before), Ok(given)) = (before, &mut *answer)
        && let Err(e) = before.note(s, id, given)
    {
        *answer = Err(e);
    }
}

/// The catalog's albums that are something else at the provider.
#[derive(Default)]
struct Theirs {
    favourites: Option<AlbumId>,
    read_only: BTreeSet<u64>,
    /// The capture times are by another clock than this computer's now.
    other_clock: bool,
}

impl Theirs {
    fn load(s: &Session) -> Self {
        if linked(s).is_none() {
            return Self::default();
        }
        let state = s.linked_state();
        let favourites = state.albums.get(FAVOURITES).copied().map(AlbumId);
        Self { favourites, other_clock: !state.times_are_right(), read_only: state.read_only.clone() }
    }
}

fn note_waiting(s: &mut Session, waiting: bool) -> Result<()> {
    if linked(s).is_none() { Ok(()) } else { s.change_linked_state(|state| state.waiting = waiting) }
}

fn name(album: AlbumId) -> String {
    album.0.to_string()
}

fn ability(before: &Catalog, queued: &Queued) -> Ability {
    let folder = |a: &str| a.parse().ok().and_then(|id| before.album(AlbumId(id))).is_some_and(|a| a.folder);
    match &queued.change {
        Change::Rating { .. } => Ability::Rating,
        Change::Favourite { .. } => Ability::Favourite,
        Change::Caption { .. } => Ability::Caption,
        Change::Keywords { .. } => Ability::Keywords,
        Change::Created { .. } => Ability::Created,
        Change::Location { .. } => Ability::Location,
        Change::NewAlbum { folder: true, .. } => Ability::Folders,
        Change::RenameAlbum { album, .. } | Change::DeleteAlbum { album } if folder(album) => Ability::Folders,
        Change::Delete { .. } => Ability::Delete,
        _ => Ability::Albums,
    }
}

/// The assets of `photos`; those that are not the provider's, or no longer there, are left out.
fn assets(cat: &Catalog, photos: impl IntoIterator<Item = PhotoId>) -> Vec<String> {
    photos.into_iter().filter_map(|id| asset_of(cat.photo(id).filter(|p| !p.deleted)?)).collect()
}

/// What makes the provider's side of `was` that of `now`. An error says what no provider keeps.
fn differences(was: &Catalog, now: &Catalog, theirs: &Theirs) -> std::result::Result<Vec<Queued>, &'static str> {
    let (mut ratings, mut captions) = (BTreeMap::<u8, Vec<String>>::new(), BTreeMap::<&str, Vec<String>>::new());
    let mut keywords = BTreeMap::<(Vec<String>, Vec<String>), Vec<String>>::new();
    let (mut created, mut places) = (Vec::new(), Vec::<(Option<(f64, f64)>, Vec<String>)>::new());
    for photo in now.photos() {
        let Some(old) = was.photo(photo.id).filter(|old| !std::sync::Arc::ptr_eq(old, photo)) else { continue };
        let Some(asset) = asset_of(photo).filter(|_| !photo.deleted) else { continue };
        if photo.local && (photo.rating, &photo.captured, &photo.meta) != (old.rating, &old.captured, &old.meta) {
            return Err(super::policy::SHARED);
        }
        if photo.captured != old.captured {
            if theirs.other_clock {
                return Err("the capture times are not read in this computer's time zone yet; wait, or open the library again");
            }
            // (the clock of this Mac's time zone, as the catalog has it from the provider)
            let at = photo.captured.as_deref().and_then(crate::import::local_instant);
            created.push((asset.clone(), at.ok_or("that date and time does not exist here")?));
        }
        if photo.meta.gps != old.meta.gps {
            match places.iter_mut().find(|(place, _)| *place == photo.meta.gps) {
                Some((_, ids)) => ids.push(asset.clone()),
                None => places.push((photo.meta.gps, vec![asset.clone()])),
            }
        }
        if photo.rating != old.rating {
            ratings.entry(photo.rating).or_default().push(asset.clone());
        }
        if !same_but_for_words(photo, old) {
            return Err("of these fields only caption, keywords and GPS position can be kept there");
        }
        if photo.meta.caption != old.meta.caption {
            captions.entry(&photo.meta.caption).or_default().push(asset.clone());
        }
        let missing =
            |from: &Photo, of: &Photo| -> Vec<String> { from.meta.keywords.iter().filter(|k| !of.meta.keywords.contains(k)).cloned().collect() };
        let change = (missing(photo, old), missing(old, photo));
        if change != Default::default() {
            keywords.entry(change).or_default().push(asset);
        }
    }
    let mut out = Vec::new();
    let mut parts = |ids: &[String], make: &dyn Fn(Vec<String>) -> Change| {
        out.extend(ids.chunks(PART).map(|ids| Queued { change: make(ids.to_vec()), makes: None }));
    };
    for (stars, ids) in &ratings {
        parts(ids, &|ids| Change::Rating { ids, stars: *stars });
    }
    for (text, ids) in &captions {
        parts(ids, &|ids| Change::Caption { ids, text: text.to_string() });
    }
    for ((add, remove), ids) in &keywords {
        parts(ids, &|ids| Change::Keywords { ids, add: add.clone(), remove: remove.clone() });
    }
    for (place, ids) in &places {
        parts(ids, &|ids| Change::Location { ids, place: *place });
    }
    for part in created.chunks(PART) {
        let (ids, at) = part.iter().cloned().unzip();
        out.push(Queued { change: Change::Created { ids, at }, makes: None });
    }
    out.extend(album_differences(was, now, theirs)?);
    Ok(out)
}

fn same_but_for_words(a: &Photo, b: &Photo) -> bool {
    let words = lightcraft_catalog::Meta { gps: b.meta.gps, caption: b.meta.caption.clone(), keywords: b.meta.keywords.clone(), ..a.meta.clone() };
    words == b.meta
}

fn album_differences(was: &Catalog, now: &Catalog, theirs: &Theirs) -> std::result::Result<Vec<Queued>, &'static str> {
    const READ_ONLY: &str = "what is in this album or folder is decided there";
    let fixed = |id: AlbumId| theirs.read_only.contains(&id.0);
    let mut out = Vec::new();
    let mut push = |change, makes| out.push(Queued { change, makes });
    let mut gone: Vec<&Album> = was.albums().filter(|a| now.album(a.id).is_none()).collect();
    // what a folder holds before the folder
    gone.sort_by_key(|a| std::cmp::Reverse(depth(was, a)));
    for album in gone {
        if theirs.favourites == Some(album.id) {
            return Err("the favourites are not an album there");
        }
        if fixed(album.id) {
            return Err(READ_ONLY);
        }
        push(Change::DeleteAlbum { album: name(album.id) }, None);
    }
    let mut there: Vec<&Album> = now.albums().collect();
    there.sort_by_key(|a| depth(now, a));
    for album in there {
        let old = was.album(album.id);
        if old == Some(album) {
            continue;
        }
        if fixed(album.id) || old.is_none() && album.parent.is_some_and(fixed) {
            return Err(READ_ONLY);
        }
        let id = name(album.id);
        match old {
            None if album.is_smart() || album.quick => return Err("only ordinary albums and folders can be kept there"),
            None => {
                let parent = album.parent.map(name);
                push(Change::NewAlbum { title: album.name.clone(), folder: album.folder, parent }, Some(album.id));
            }
            Some(old) if old.parent != album.parent => return Err("albums can't be moved there"),
            Some(old) if old.name != album.name => {
                if theirs.favourites == Some(album.id) {
                    return Err("the favourites are not an album there");
                }
                push(Change::RenameAlbum { album: id.clone(), title: album.name.clone() }, None);
            }
            Some(_) => {}
        }
        let empty = Vec::new();
        let before = old.map_or(&empty, |a| &a.photos);
        let missing = |from: &[PhotoId], of: &[PhotoId]| {
            let of: HashSet<&PhotoId> = of.iter().collect();
            from.iter().filter(|p| !of.contains(p)).copied().collect::<Vec<_>>()
        };
        for ids in assets(now, missing(before, &album.photos)).chunks(PART) {
            push(Change::RemoveFromAlbum { album: id.clone(), ids: ids.to_vec() }, None);
        }
        for ids in assets(now, missing(&album.photos, before)).chunks(PART) {
            push(Change::AddToAlbum { album: id.clone(), ids: ids.to_vec() }, None);
        }
    }
    Ok(out)
}

/// `change` with the provider's names of albums; `None`: the album was not made there.
fn named(change: &Change, albums: &BTreeMap<String, u64>) -> Option<Change> {
    let theirs = |ours: &String| {
        let ours: u64 = ours.parse().ok()?;
        albums.iter().find(|(_, id)| **id == ours).map(|(theirs, _)| theirs.clone())
    };
    let mut change = change.clone();
    match &mut change {
        Change::AddToAlbum { album, ids } | Change::RemoveFromAlbum { album, ids } if theirs(album)? == FAVOURITES => {
            let ids = std::mem::take(ids);
            let on = matches!(change, Change::AddToAlbum { .. });
            return Some(Change::Favourite { ids, on });
        }
        Change::RenameAlbum { album, .. }
        | Change::DeleteAlbum { album }
        | Change::AddToAlbum { album, .. }
        | Change::RemoveFromAlbum { album, .. } => *album = theirs(album)?,
        Change::NewAlbum { parent: Some(parent), .. } => *parent = theirs(parent)?,
        _ => {}
    }
    Some(change)
}

impl Session {
    /// The open linked library is followed, and what its provider lets be changed.
    pub fn start_linked_changes(&mut self, can: Can) {
        self.linked.outbox = Outbox { open: Some((self.library_generation(), can)), ..Outbox::default() };
    }

    /// Nobody sends changes any more. What waited is noted: the next start lists everything.
    pub fn stop_linked_changes(&mut self) {
        self.linked.outbox = Outbox::default();
    }

    /// Whether the open library's provider can make changes of the kind `ability` now.
    pub fn linked_can(&self, ability: Ability) -> bool {
        self.linked_lets().is_some_and(|can| can.changes.contains(&ability))
    }

    /// What the open library's provider lets be changed; `None` until it has said.
    pub fn linked_lets(&self) -> Option<&Can> {
        self.linked.outbox.open.as_ref().filter(|(of, _)| *of == self.library_generation()).map(|(_, can)| can)
    }

    /// How many changes wait for the provider.
    pub fn linked_waiting(&self) -> usize {
        self.linked.outbox.queue.len()
    }

    /// The album that shows the provider's favourites, when it has any such thing.
    pub fn linked_favourites(&self) -> Option<AlbumId> {
        Theirs::load(self).favourites.filter(|id| self.catalog.album(*id).is_some())
    }

    /// The albums and folders that only the provider changes.
    pub fn linked_read_only(&self) -> HashSet<AlbumId> {
        Theirs::load(self).read_only.into_iter().map(AlbumId).collect()
    }

    /// What to send now; `None` while an answer is awaited, and when all is done.
    pub fn next_linked_change(&mut self) -> Option<Next> {
        if self.linked.outbox.sent {
            return None;
        }
        while let Some(first) = self.linked.outbox.queue.front() {
            if let Some(change) = named(&first.change, &self.linked_state().albums) {
                self.linked.outbox.sent = true;
                return Some(Next::Send(change));
            }
            // its album was refused, which has been said
            self.linked.outbox.queue.pop_front();
            self.linked.outbox.again.get_or_insert_default();
        }
        self.linked.outbox.again.take().map(|assets| Next::Read(assets.into_iter().collect()))
    }

    /// The change that was sent has been answered.
    pub fn answered_linked_change(&mut self, done: &Changed) -> Result<()> {
        self.linked.outbox.sent = false;
        let Some(first) = self.linked.outbox.queue.pop_front() else { return Ok(()) };
        if done.refused.is_some() {
            self.linked.outbox.again.get_or_insert_default().extend(first.change.ids().iter().cloned());
        }
        if !done.failed.is_empty() {
            self.linked.outbox.again.get_or_insert_default().extend(done.failed.iter().map(|(asset, _)| asset.clone()));
        }
        if (done.refused.is_some() || !done.failed.is_empty()) && (first.makes.is_some() || first.change.album().is_some()) {
            // An album that was not deleted is still there. Undo, before or after the answer, must not make another.
            self.linked.outbox.queue.retain(|q| !q.makes.is_some_and(|album| first.deletes(album)));
            self.undo.clear();
            self.redo.clear();
        }
        if let (Some(ours), Some(theirs), true) = (first.makes, &done.made, linked(self).is_some()) {
            self.change_linked_state(|state| {
                state.albums.retain(|_, id| *id != ours.0);
                state.albums.insert(theirs.clone(), ours.0);
            })?;
        }
        // (after a refusal once what is there has been read: `apply_linked`)
        if self.linked.outbox.queue.is_empty() && self.linked.outbox.again.is_none() { note_waiting(self, false) } else { Ok(()) }
    }
}

impl Outbox {
    /// Queue `changes`. An album that was deleted and brought back, or made and taken back, before the provider heard of
    /// it is no change: asked for one after the other, it would be there twice or be asked about for nothing.
    fn add(&mut self, changes: Vec<Queued>) {
        let mut kept = HashSet::new();
        for new in changes {
            if new.change.album().is_some_and(|a| kept.contains(a)) && new.makes.is_none() {
                continue; // its photos are in it still
            }
            let first = usize::from(self.sent);
            let deleted = |q: &Queued| new.makes.is_some_and(|made| q.deletes(made));
            if let Some(at) = self.queue.iter().skip(first).position(deleted) {
                self.queue.remove(first + at);
                kept.extend(new.makes.map(name));
                continue;
            }
            let made = self.queue.iter().skip(first).find_map(|q| q.makes.filter(|made| new.deletes(*made)));
            if let Some(album) = made.map(name) {
                let mut at = 0;
                self.queue.retain(|q| {
                    at += 1;
                    at <= first || q.makes.map(name).as_ref() != Some(&album) && q.change.album() != Some(&album)
                });
                continue;
            }
            self.queue.push_back(new);
        }
    }

    /// The assets that a change waits for: what the provider said of them before is out of date.
    pub(super) fn assets(&self) -> HashSet<&str> {
        self.queue.iter().flat_map(|q| q.change.ids()).map(String::as_str).collect()
    }

    /// Read `assets` and the albums once nothing waits any more, if anything does.
    pub(super) fn read_later(&mut self, assets: impl IntoIterator<Item = String>) {
        if self.queue.is_empty() {
            return;
        }
        self.again.get_or_insert_default().extend(assets);
    }

    /// Whether a change of an album waits.
    pub(super) fn albums(&self) -> bool {
        self.queue.iter().any(|q| q.makes.is_some() || q.change.album().is_some())
    }

    pub(super) fn is_done(&self) -> bool {
        self.queue.is_empty() && self.again.is_none()
    }
}

/// What the provider says is something else than before: of which photos the words, rating and time, and which albums.
#[derive(Default)]
pub(super) struct Elsewhere {
    pub words: HashSet<PhotoId>,
    pub ratings: HashSet<PhotoId>,
    pub times: HashSet<PhotoId>,
    pub albums: HashSet<AlbumId>,
}

/// Whether undoing or redoing `op` would bring back an older value of what is `new`.
pub(super) fn brings_back(op: &Op, new: &Elsewhere) -> bool {
    match op {
        Op::Batch { ops } => ops.iter().any(|op| brings_back(op, new)),
        Op::SetMeta { id, .. } => new.words.contains(id),
        Op::SetRating { id, .. } => new.ratings.contains(id),
        Op::SetCaptured { id, .. } => new.times.contains(id),
        Op::SetAlbumPhotos { id, .. } | Op::RemoveAlbum { id } | Op::RenameAlbum { id, .. } => new.albums.contains(id),
        _ => false,
    }
}

/// Have the provider make `change`. When it can't for all of the photos, each gets its own try, so that one doesn't
/// hold up the others.
pub fn make(library: &dyn PhotoLibrary, change: &Change) -> Changed {
    let refused = |why: String| Changed { refused: Some(why), ..Changed::default() };
    // the library may have been switched since the last look
    if let Err(why) = library.check() {
        return refused(why);
    }
    let Some(organizer) = library.organizer() else { return refused("it can't be changed there".into()) };
    match organizer.change(change) {
        Ok(made) => Changed { made, ..Changed::default() },
        // (never a second question about what was declined, nor a second try at what may have been done)
        Err(EditError::NotFound | EditError::NotEditable | EditError::Failed(_))
            if change.ids().len() > 1 && !matches!(change, Change::Delete { .. }) =>
        {
            let one = |id: &String| Some((id.clone(), organizer.change(&change.with_ids(vec![id.clone()])).err()?.to_string()));
            Changed { failed: change.ids().iter().filter_map(one).collect(), ..Changed::default() }
        }
        Err(why) => refused(why.to_string()),
    }
}
