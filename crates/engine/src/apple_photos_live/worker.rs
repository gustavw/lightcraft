//! The thread that owns the photo library. It lists it, follows its changes and makes stand-ins,
//! and tells the session's thread through [`Live::poll`]. Nothing here waits on that thread, and
//! that thread never waits on this one.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use super::photokit::{Changes, Library, PhotosLibrary, Refusal};
use super::sync::{Batch, favourites};

/// Assets in one step of a full listing: the first is on screen before the rest are read.
const PAGE: usize = 500;
/// How often Photos is asked whether something changed.
pub const FOLLOW: Duration = Duration::from_secs(3);
/// Long edge of a stand-in.
const STAND_IN_EDGE: u32 = 1440;
/// The most disk space stand-ins take; the oldest go first, and are made again when shown.
const STAND_INS_MAX: u64 = 2 << 30;

/// A stand-in to make: of which asset, in which file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Wanted {
    pub asset: String,
    pub file: PathBuf,
}

#[derive(Debug)]
pub enum Event {
    /// The library can't be used; the thread has ended.
    Refused(Refusal),
    /// A step to apply ([`crate::Session::apply_apple_photos`]).
    Sync(Box<Batch>),
    /// The catalog now follows Photos.
    UpToDate,
    /// A stand-in was made, or why not.
    StandIn(Wanted, Result<(), String>),
}

/// The running thread. Dropping it ends the thread after what it is doing.
pub struct Live {
    ask: Sender<Wanted>,
    events: Receiver<Event>,
}

impl Live {
    /// Start following the library that `open` gives, from `token` (empty: from the beginning).
    /// `stand_ins` is the folder their pictures go in, kept within its limit.
    /// `open` runs on the new thread: it may wait for the user to allow access. `wake` is called
    /// after each event.
    pub fn start<P: PhotosLibrary + 'static>(
        open: impl FnOnce() -> Result<Library<P>, Refusal> + Send + 'static,
        token: Vec<u8>,
        stand_ins: PathBuf,
        wake: impl Fn() + Send + 'static,
    ) -> std::io::Result<Live> {
        let (ask, wanted) = channel();
        let (tx, events) = channel();
        std::thread::Builder::new().name("lc-apple-photos".into()).spawn(move || {
            let send = |e| {
                let sent = tx.send(e).is_ok();
                wake();
                sent
            };
            match open() {
                Ok(library) => {
                    trim(&stand_ins, STAND_INS_MAX);
                    let _ = follow(&library, token, &wanted, &send);
                }
                Err(why) => drop(send(Event::Refused(why))),
            }
        })?;
        Ok(Live { ask, events })
    }

    /// Ask for a stand-in. The latest asked for is made first: it is what is on screen.
    pub fn want(&self, wanted: Wanted) {
        // (a thread that ended has said why)
        let _ = self.ask.send(wanted);
    }

    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

/// Ends (`None`) when nobody listens any more, or when the library stops being the one the guard let through.
fn follow<P: PhotosLibrary>(library: &Library<P>, mut token: Vec<u8>, wanted: &Receiver<Wanted>, send: &dyn Fn(Event) -> bool) -> Option<()> {
    let sent = |e| send(e).then_some(());
    let mut waiting: Vec<Wanted> = Vec::new();
    let mut looked: Option<Instant> = None;
    loop {
        if looked.is_none_or(|t| t.elapsed() >= FOLLOW) {
            if let Err(why) = library.recheck() {
                send(Event::Refused(why));
                return None;
            }
            if catch_up(library.photos(), &mut token, wanted, &mut waiting, send)? || looked.is_none() {
                sent(Event::UpToDate)?;
            }
            looked = Some(Instant::now());
        }
        // pictures one at a time: between two, newer requests and changes get their turn
        waiting.extend(wanted.try_iter());
        if let Some(next) = waiting.pop() {
            waiting.retain(|w| *w != next);
            sent(make(library.photos(), next))?;
            continue;
        }
        match wanted.recv_timeout(FOLLOW) {
            Ok(w) => waiting.push(w),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn make(photos: &impl PhotosLibrary, wanted: Wanted) -> Event {
    let made = photos.picture(&wanted.asset, STAND_IN_EDGE).map_err(|e| e.to_string()).and_then(|p| {
        let bytes = super::stand_in(&p)?;
        write(&wanted.file, &bytes).map_err(|e| e.to_string())
    });
    Event::StandIn(wanted, made)
}

/// Bring `dir`'s stand-ins within `max` bytes, and drop what an interrupted write left.
pub(super) fn trim(dir: &Path, max: u64) {
    let entries = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let mut files = Vec::new();
    for file in entries(dir).iter().filter(|d| d.is_dir()).flat_map(|d| entries(d)) {
        if file.extension().is_some_and(|e| e == "part") {
            let _ = std::fs::remove_file(&file);
        } else if let Ok(m) = file.metadata() {
            files.push((m.modified().ok(), m.len(), file));
        }
    }
    files.sort_by_key(|f| f.0);
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, size, file) in files {
        if total <= max {
            break;
        }
        // (one that can't be removed now is tried again at the next start)
        if std::fs::remove_file(file).is_ok() {
            total -= size;
        }
    }
}

fn write(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = file.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, file)
}

fn listed_albums(photos: &impl PhotosLibrary) -> Vec<super::sync::Listed> {
    let albums = photos.albums().into_iter().map(|a| {
        let members = if a.folder { Vec::new() } else { photos.album_assets(&a.id) };
        (a, members)
    });
    std::iter::once(favourites(photos.favourites())).chain(albums).collect()
}

/// Whether there was anything to tell; `None` as for [`follow`].
fn catch_up<P: PhotosLibrary>(
    photos: &P,
    token: &mut Vec<u8>,
    wanted: &Receiver<Wanted>,
    waiting: &mut Vec<Wanted>,
    send: &dyn Fn(Event) -> bool,
) -> Option<bool> {
    let sent = |e| send(e).then_some(());
    // Before anything is read: what changes meanwhile is then found again next time.
    let now = photos.change_token().unwrap_or_default();
    if !token.is_empty() && *token == now {
        return Some(false);
    }
    let since = Some(&*token).filter(|t| !t.is_empty()).and_then(|t| photos.changes_since(t));
    match since {
        Some(c) if c.is_empty() => {}
        Some(Changes { changed, deleted, .. }) => {
            let assets = photos.assets_by_id(&changed);
            let there: HashSet<&String> = assets.iter().map(|a| &a.id).collect();
            let deleted = deleted.into_iter().chain(changed.iter().filter(|id| !there.contains(id)).cloned()).collect();
            // (with every change: becoming a favourite is a change of the asset, not of an album)
            let albums = Some(listed_albums(photos));
            sent(Event::Sync(Box::new(Batch { assets, deleted, all: None, albums, token: Some(now.clone()) })))?;
        }
        None => {
            let all = photos.asset_ids();
            for ids in all.chunks(PAGE) {
                sent(Event::Sync(Box::new(Batch { assets: photos.assets_by_id(ids), ..Batch::default() })))?;
                // a long listing doesn't hold up the pictures of what is on screen already
                waiting.extend(wanted.try_iter());
                for w in std::iter::from_fn(|| waiting.pop()).take(8).collect::<Vec<_>>() {
                    sent(make(photos, w))?;
                }
            }
            let (all, albums) = (Some(all.into_iter().collect()), Some(listed_albums(photos)));
            sent(Event::Sync(Box::new(Batch { all, albums, token: Some(now.clone()), ..Batch::default() })))?;
        }
    }
    *token = now;
    Some(true)
}
