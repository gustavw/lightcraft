//! The thread that talks to a provider. It lists its photos, follows its changes and makes stand-ins,
//! and tells the session's thread through [`Live::poll`]. Nothing here waits on that thread, and
//! that thread never waits on this one.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use super::cache::{Fetched, Job, trim};
use super::provider::{Change, Changes, EditState, PhotoLibrary, Provider};
use super::send::{Can, Changed, make as make_change};
use super::sync::{Batch, favourites};
use crate::media::ProbeInfo;

/// Assets in one step of a full listing: the first is on screen before the rest are read.
const PAGE: usize = 500;
/// The longest wait before a provider that could not answer is asked again.
const PATIENCE: Duration = Duration::from_secs(300);
/// Long edge of a stand-in.
const STAND_IN_EDGE: u32 = 1440;
/// The most disk space stand-ins take; the oldest go first, and are made again when shown.
const STAND_INS_MAX: u64 = 2 << 30;

/// How many are made before their disk space is looked at again.
const STAND_INS_BETWEEN: u32 = 500;

/// A stand-in to make: of which asset, in which file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Wanted {
    pub asset: String,
    pub file: PathBuf,
}

/// What the thread is asked, besides originals.
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Picture(Wanted),
    /// Whether this asset's original is on this computer.
    Place(String),
    Change(Change),
    /// Read these assets and the albums again.
    Read(Vec<String>),
}

/// The first change or reading asked for: they are done in order, and before anything else.
fn first_change(waiting: &mut Vec<Ask>) -> Option<Ask> {
    let at = waiting.iter().position(|a| matches!(a, Ask::Change(_) | Ask::Read(_)))?;
    Some(waiting.remove(at))
}

/// The latest asked for, which is what is on screen; pictures before places.
fn next(waiting: &mut Vec<Ask>) -> Option<Ask> {
    let at = waiting.iter().rposition(|a| matches!(a, Ask::Picture(_))).or_else(|| waiting.iter().rposition(|a| matches!(a, Ask::Place(_))))?;
    let ask = waiting.remove(at);
    waiting.retain(|a| *a != ask);
    Some(ask)
}

#[derive(Debug)]
pub enum Event {
    /// The library can't be used; the thread has ended.
    Refused(String),
    /// The library is open, and what its provider lets be changed.
    Opened(Can),
    /// The change asked for last was made or refused ([`crate::Session::answered_linked_change`]).
    Changed(Changed),
    /// The provider could not answer, offline for example. It is asked again; this is told once until it answers.
    Trouble(String),
    /// A step to apply ([`crate::Session::apply_linked`]).
    Sync(Box<Batch>),
    /// The catalog now follows the provider.
    UpToDate,
    /// A stand-in was made, or why not.
    StandIn(Wanted, Result<(), String>),
    /// Whether an asset's original is on this computer, and not only online; `None`: not known.
    Place(String, Option<bool>),
    /// How far a fetch, save or revert is: `at` of `total`, with a fraction for the one under way.
    Fetching { at: f64, total: usize },
    /// An asset's original is in the cache, and what the file says about itself.
    Original(String, Box<ProbeInfo>),
    /// The same, of a photo that is to be developed, and the edit it has ([`crate::Session::develop_linked`]).
    Develop(String, Box<ProbeInfo>, EditState),
    /// An asset's edit was saved, and is there ([`crate::Session::saved_linked`]).
    Saved(String, EditState),
    /// An asset shows its original again ([`crate::Session::reverted_linked`]).
    Reverted(String, EditState),
    /// A fetch, save or revert ended.
    Fetched(Fetched),
    /// Old stand-ins may have been deleted, to make room.
    Trimmed,
}

/// The running thread. Dropping it ends the thread after what it is doing.
pub struct Live {
    ask: Sender<Ask>,
    originals: Sender<Job>,
    events: Receiver<Event>,
}

impl Live {
    /// Start following `provider`, from `token` (empty: from the beginning). `stand_ins` is the
    /// folder their pictures go in, kept within its limit. The provider is opened on the new thread:
    /// it may wait for the user to allow access. `wake` is called after each event.
    pub fn start(provider: Arc<dyn Provider>, token: Vec<u8>, stand_ins: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<Live> {
        let (ask, wanted) = channel();
        let (originals, asked) = channel();
        let (tx, events) = channel();
        let wake = Arc::new(wake);
        let send = move |e| {
            let sent = tx.send(e).is_ok();
            wake();
            sent
        };
        std::thread::Builder::new().name("lc-linked".into()).spawn(move || match provider.open() {
            Ok(library) => {
                send(Event::Opened(Can::of(&*library)));
                trim(&stand_ins, STAND_INS_MAX, &HashSet::new());
                let library: Arc<dyn PhotoLibrary> = Arc::from(library);
                let (fetching, told) = (library.clone(), send.clone());
                let fetcher = std::thread::Builder::new().name("lc-originals".into());
                if let Err(e) = fetcher.spawn(move || super::cache::serve(&*fetching, &asked, &told)) {
                    log::error!("linked library: originals can't be fetched: {e}");
                }
                let _ = follow(&*library, provider.info().follow_every, token, &wanted, &stand_ins, &send);
            }
            Err(why) => drop(send(Event::Refused(why))),
        })?;
        Ok(Live { ask, originals, events })
    }

    /// Fetch originals, save or revert. False when nothing can do it any more.
    pub fn run(&self, job: Job) -> bool {
        self.originals.send(job).is_ok()
    }

    /// Ask for a stand-in. The latest asked for is made first: it is what is on screen.
    pub fn want(&self, wanted: Wanted) {
        // (a thread that ended has said why)
        let _ = self.ask.send(Ask::Picture(wanted));
    }

    /// Ask whether the original of `asset` is on this computer ([`Event::Place`]).
    pub fn locate(&self, asset: String) {
        let _ = self.ask.send(Ask::Place(asset));
    }

    /// Have the provider make a change ([`Event::Changed`]).
    pub fn change(&self, change: Change) {
        let _ = self.ask.send(Ask::Change(change));
    }

    /// Read `assets` and the albums again: what was changed here was refused.
    pub fn read(&self, assets: Vec<String>) {
        let _ = self.ask.send(Ask::Read(assets));
    }

    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

/// Why a look for changes ended early.
enum Stop {
    /// Nobody listens any more.
    Unheard,
    /// The provider could not answer.
    Trouble(String),
}

impl From<String> for Stop {
    fn from(why: String) -> Self {
        Self::Trouble(why)
    }
}

/// Ends when nobody listens any more, or when the library stops being the one that was opened.
fn follow(
    library: &dyn PhotoLibrary,
    every: Duration,
    mut token: Vec<u8>,
    wanted: &Receiver<Ask>,
    stand_ins: &Path,
    send: &dyn Fn(Event) -> bool,
) -> Option<()> {
    let mut made = 0;
    let sent = |e| send(e).then_some(());
    let mut waiting: Vec<Ask> = Vec::new();
    let mut looked: Option<Instant> = None;
    // (longer after each failure in a row)
    let mut wait = every;
    let mut behind = true;
    loop {
        if looked.is_none_or(|t| t.elapsed() >= wait) {
            if let Err(why) = library.check() {
                send(Event::Refused(why));
                return None;
            }
            match catch_up(library, &mut token, wanted, &mut waiting, send) {
                Ok(news) => {
                    if news || behind {
                        sent(Event::UpToDate)?;
                    }
                    (wait, behind) = (every, false);
                }
                Err(Stop::Unheard) => return None,
                Err(Stop::Trouble(why)) => {
                    if wait == every {
                        sent(Event::Trouble(why))?;
                    }
                    (wait, behind) = ((wait * 2).min(PATIENCE.max(every * 2)), true);
                }
            }
            looked = Some(Instant::now());
        }
        // pictures one at a time: between two, newer requests and changes get their turn
        waiting.extend(wanted.try_iter());
        if let Some(ask) = first_change(&mut waiting).or_else(|| next(&mut waiting)) {
            if matches!(ask, Ask::Change(_) | Ask::Read(_)) {
                looked = None; // what came of it is there to see now
            }
            match ask {
                Ask::Change(change) => sent(Event::Changed(make_change(library, &change)))?,
                Ask::Read(assets) => match read_again(library, assets) {
                    Ok(batch) => sent(Event::Sync(Box::new(batch)))?,
                    // everything then, as soon as it answers
                    Err(_) => token.clear(),
                },
                Ask::Picture(wanted) => {
                    sent(make(library, wanted))?;
                    made += 1;
                    if made % STAND_INS_BETWEEN == 0 {
                        trim(stand_ins, STAND_INS_MAX, &HashSet::new());
                        sent(Event::Trimmed)?;
                    }
                }
                Ask::Place(asset) => sent(place(library, asset))?,
            }
            continue;
        }
        match wanted.recv_timeout(wait) {
            Ok(w) => waiting.push(w),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn place(photos: &dyn PhotoLibrary, asset: String) -> Event {
    let here = photos.original_here(&asset);
    Event::Place(asset, here)
}

fn read_again(photos: &dyn PhotoLibrary, ids: Vec<String>) -> Result<Batch, String> {
    let assets = photos.assets_by_id(&ids)?;
    let deleted = ids.into_iter().filter(|id| assets.iter().all(|a| a.id != *id)).collect();
    Ok(Batch { assets, deleted, albums: Some(listed_albums(photos)?), again: true, ..Batch::default() })
}

fn make(photos: &dyn PhotoLibrary, wanted: Wanted) -> Event {
    let made = photos.picture(&wanted.asset, STAND_IN_EDGE).and_then(|p| {
        let bytes = super::stand_in(&p)?;
        write(&wanted.file, &bytes).map_err(|e| e.to_string())
    });
    Event::StandIn(wanted, made)
}

fn write(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = file.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, file)
}

fn listed_albums(photos: &dyn PhotoLibrary) -> Result<Vec<super::sync::Listed>, String> {
    let mut listed: Vec<_> = photos.favourites()?.map(favourites).into_iter().collect();
    for album in photos.albums()? {
        let members = if album.folder { Vec::new() } else { photos.album_assets(&album.id)? };
        listed.push((album, members));
    }
    Ok(listed)
}

/// Whether there was anything to tell. After an error `token` is as it was, so the next look finds
/// everything again: a failure never counts as photos that are gone.
fn catch_up(
    photos: &dyn PhotoLibrary,
    token: &mut Vec<u8>,
    wanted: &Receiver<Ask>,
    waiting: &mut Vec<Ask>,
    send: &dyn Fn(Event) -> bool,
) -> Result<bool, Stop> {
    let sent = |e| if send(e) { Ok(()) } else { Err(Stop::Unheard) };
    // Before anything is read: what changes meanwhile is then found again next time.
    let now = photos.change_token()?;
    if now.is_empty() {
        // (saved, it would mean that nothing has been followed)
        return Err(Stop::Trouble("it can't say what has changed".into()));
    }
    if *token == now {
        return Ok(false);
    }
    let since = if token.is_empty() { None } else { photos.changes_since(token)? };
    match since {
        Some(c) if c.is_empty() => {}
        Some(Changes { changed, deleted, .. }) => {
            // What is there now decides: an asset deleted and then recovered is in both lists.
            let touched: Vec<String> = changed.into_iter().chain(deleted).collect();
            let assets = photos.assets_by_id(&touched)?;
            let there: HashSet<&String> = assets.iter().map(|a| &a.id).collect();
            let deleted = touched.iter().filter(|id| !there.contains(id)).cloned().collect();
            // (with every change: becoming a favourite is a change of the asset, not of an album)
            let albums = Some(listed_albums(photos)?);
            sent(Event::Sync(Box::new(Batch { assets, deleted, albums, token: Some(now.clone()), ..Batch::default() })))?;
        }
        None => {
            let all = photos.asset_ids()?;
            for ids in all.chunks(PAGE) {
                sent(Event::Sync(Box::new(Batch { assets: photos.assets_by_id(ids)?, ..Batch::default() })))?;
                // a long listing doesn't hold up the pictures of what is on screen already
                waiting.extend(wanted.try_iter());
                for ask in std::iter::from_fn(|| next(waiting)).take(8).collect::<Vec<_>>() {
                    match ask {
                        Ask::Picture(wanted) => sent(make(photos, wanted))?,
                        Ask::Place(asset) => sent(place(photos, asset))?,
                        Ask::Change(_) | Ask::Read(_) => {} // (never from `next`)
                    }
                }
            }
            let (all, albums) = (Some(all.into_iter().collect()), Some(listed_albums(photos)?));
            sent(Event::Sync(Box::new(Batch { all, albums, token: Some(now.clone()), ..Batch::default() })))?;
        }
    }
    *token = now;
    Ok(true)
}
