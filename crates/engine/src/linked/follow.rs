//! The thread that follows a provider: it lists its photos, then what changes, and hands it the changes made here.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use super::provider::{Change, Changes, PhotoLibrary};
use super::send::make as make_change;
use super::sync::{Batch, Listed, favourites};
use super::worker::Event;

/// Assets in one step of a full listing: the first is on screen before the rest are read.
const PAGE: usize = 500;
/// The longest wait before a provider that could not answer is asked again.
const PATIENCE: Duration = Duration::from_secs(300);
/// How often to look at a provider that tells when something changes: what it told may have been lost.
pub(super) const IN_RESERVE: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 300 });
/// The least time between two looks that the provider brings about: what comes close together is one look.
const TOGETHER: Duration = Duration::from_millis(300);

/// What the thread is asked to do, in order and before anything else.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Ask {
    Change(Change),
    /// Read these assets and the albums again.
    Read(Vec<String>),
    /// Something may have changed at the provider ([`Nudge`]).
    Look,
    /// Nobody listens any more. (A provider that is watched keeps the channel open.)
    End,
}

/// Has the follower look for changes soon. However often it is called, at most one call waits.
#[derive(Clone)]
pub(super) struct Nudge {
    ask: Sender<Ask>,
    waits: Arc<AtomicBool>,
}

impl Nudge {
    pub fn new(ask: Sender<Ask>) -> Nudge {
        Nudge { ask, waits: Arc::default() }
    }
    pub fn look(&self) {
        if !self.waits.swap(true, Ordering::AcqRel) {
            let _ = self.ask.send(Ask::Look); // (a follower that ended needs to know nothing)
        }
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

type Step<T = ()> = Result<T, Stop>;

/// The albums have to be read, which takes a call for each. Until then the token is not told: a start from it would
/// skip what they are owed.
struct Owed {
    token: Vec<u8>,
    since: Instant,
    latest: Instant,
    /// An album itself has changed, and not only photos that one may hold.
    now: bool,
}

pub(super) struct Follower<'a> {
    pub library: &'a dyn PhotoLibrary,
    /// How often to look for changes at a provider that doesn't tell of them.
    pub every: Duration,
    nudge: Nudge,
    /// The provider, or a job for it, has said that something may have changed.
    told_of: bool,
    /// How far this has followed the provider; empty: not at all.
    pub token: Vec<u8>,
    pub asked: &'a Receiver<Ask>,
    pub tell: &'a dyn Fn(Event) -> bool,
    owed: Option<Owed>,
    /// Something that had to be read again could not be: everything is listed once more.
    again: bool,
    /// How long reading the albums took the last time.
    albums_take: Duration,
}

impl<'a> Follower<'a> {
    pub fn new(
        library: &'a dyn PhotoLibrary,
        every: Duration,
        token: Vec<u8>,
        asked: &'a Receiver<Ask>,
        nudge: Nudge,
        tell: &'a dyn Fn(Event) -> bool,
    ) -> Self {
        Self { library, every, nudge, told_of: false, token, asked, tell, owed: None, again: false, albums_take: Duration::ZERO }
    }

    fn told(&self, event: Event) -> Step {
        if (self.tell)(event) { Ok(()) } else { Err(Stop::Unheard) }
    }

    /// Ends when nobody listens any more, or when the library stops being the one that was opened.
    pub fn run(mut self) {
        // Before the first look: what changes between the two is then told of.
        let nudge = self.nudge.clone();
        let watching = self.library.watch(Arc::new(move || nudge.look()));
        let ordinary = if watching.is_some() { IN_RESERVE.max(self.every) } else { self.every };
        // (after a failure, and longer after each in a row)
        let mut failed: Option<Duration> = None;
        let mut looked: Option<Instant> = None;
        let mut behind = true;
        loop {
            match self.answer_waiting() {
                Ok(true) => (looked, behind) = (None, true), // what came of it is there to see now
                Ok(false) => {}
                Err(_) => return,
            }
            let look = self.look_in(looked, failed, ordinary).is_zero();
            if look {
                self.told_of = false; // (what is told of from here on may have come too late for this look)
            }
            if look || self.albums_due().is_some_and(|left| left.is_zero()) {
                if let Err(why) = self.library.check() {
                    (self.tell)(Event::Refused(why));
                    return;
                }
                match if look { self.catch_up() } else { Ok(false) }.and_then(|news| Ok(news | self.read_albums()?)) {
                    Ok(news) => {
                        behind |= news;
                        if behind && self.owed.is_none() {
                            if self.told(Event::UpToDate).is_err() {
                                return;
                            }
                            behind = false;
                        }
                        failed = None;
                    }
                    Err(Stop::Unheard) => return,
                    Err(Stop::Trouble(why)) => {
                        if failed.is_none() && self.told(Event::Trouble(why)).is_err() {
                            return;
                        }
                        let wait = (failed.unwrap_or(self.every) * 2).min(PATIENCE.max(self.every * 2));
                        (failed, behind) = (Some(wait), true);
                        // (the albums as well: not again at once)
                        if let Some(owed) = &mut self.owed {
                            (owed.since, owed.latest, owed.now) = (Instant::now(), Instant::now() + wait, false);
                        }
                    }
                }
                if look {
                    looked = Some(Instant::now());
                }
            }
            let left = self.look_in(looked, failed, ordinary);
            match self.asked.recv_timeout(self.albums_due().map_or(left, |due| due.min(left))) {
                Ok(ask) => match self.answer(ask) {
                    Ok(true) => (looked, behind) = (None, true),
                    Ok(false) => {}
                    Err(_) => return,
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// How long until the next look for changes.
    fn look_in(&self, looked: Option<Instant>, failed: Option<Duration>, ordinary: Duration) -> Duration {
        let wait = match failed {
            Some(wait) => wait, // what the provider tells doesn't cut it short
            None if self.told_of => TOGETHER.min(ordinary),
            None => ordinary,
        };
        looked.map_or(Duration::ZERO, |t| wait.saturating_sub(t.elapsed()))
    }

    /// Whether there was anything that wants a look at once.
    fn answer_waiting(&mut self) -> Step<bool> {
        let mut any = false;
        while let Ok(ask) = self.asked.try_recv() {
            any |= self.answer(ask)?;
        }
        Ok(any)
    }

    /// Whether what came of it is there to see now.
    fn answer(&mut self, ask: Ask) -> Step<bool> {
        match ask {
            Ask::Change(change) => self.told(Event::Changed(make_change(self.library, &change)))?,
            Ask::Read(assets) => match self.read_again(assets) {
                Ok(batch) => self.told(Event::Sync(Box::new(batch)))?,
                // everything then, as soon as it answers
                Err(_) => {
                    self.token.clear();
                    self.again = true;
                }
            },
            Ask::Look => {
                self.nudge.waits.store(false, Ordering::Release);
                self.told_of = true;
                return Ok(false);
            }
            Ask::End => return Err(Stop::Unheard),
        }
        Ok(true)
    }

    fn read_again(&mut self, ids: Vec<String>) -> Result<Batch, String> {
        let (assets, deleted) = self.read(ids)?;
        Ok(Batch { assets, deleted, albums: Some(self.list_albums()?), again: true, ..Batch::default() })
    }

    /// The assets among `ids` that are there, and the others.
    fn read(&self, ids: Vec<String>) -> Result<(Vec<super::provider::Asset>, Vec<String>), String> {
        let assets = self.library.assets_by_id(&ids)?;
        let there: HashSet<&String> = assets.iter().map(|a| &a.id).collect();
        let gone = ids.iter().filter(|id| !there.contains(id)).cloned().collect();
        Ok((assets, gone))
    }

    fn list_albums(&mut self) -> Result<Vec<Listed>, String> {
        let begin = Instant::now();
        let mut listed: Vec<_> = self.library.favourites()?.map(favourites).into_iter().collect();
        for album in self.library.albums()? {
            let members = if album.folder { Vec::new() } else { self.library.album_assets(&album.id)? };
            listed.push((album, members));
        }
        self.albums_take = begin.elapsed();
        Ok(listed)
    }

    /// How long until the albums have to be read; `None`: they need not be. After changes of photos only, which come in
    /// a row, that is once it has been quiet for a while, longer the more it takes to read them.
    fn albums_due(&self) -> Option<Duration> {
        let owed = self.owed.as_ref()?;
        if owed.now {
            return Some(Duration::ZERO);
        }
        let quiet = (self.every / 6).max(self.albums_take * 4);
        let longest = (quiet * 10).saturating_sub(owed.since.elapsed());
        Some((owed.latest + quiet).saturating_duration_since(Instant::now()).min(longest))
    }

    /// Read the albums if it is time. Whether it was.
    fn read_albums(&mut self) -> Step<bool> {
        if self.albums_due().is_none_or(|left| !left.is_zero()) {
            return Ok(false);
        }
        let albums = Some(self.list_albums()?);
        let token = self.owed.take().map(|owed| owed.token);
        self.told(Event::Sync(Box::new(Batch { albums, token, ..Batch::default() })))?;
        Ok(true)
    }

    /// Whether there was anything to tell. After an error the token is as it was, so the next look finds everything
    /// again: a failure never counts as photos that are gone.
    fn catch_up(&mut self) -> Step<bool> {
        // Before anything is read: what changes meanwhile is then found again next time.
        let now = self.library.change_token()?;
        if now.is_empty() {
            // (saved, it would mean that nothing has been followed)
            return Err(Stop::Trouble("it can't say what has changed".into()));
        }
        if self.token == now {
            return Ok(false);
        }
        self.again = false;
        let since = if self.token.is_empty() { None } else { self.library.changes_since(&self.token)? };
        match since {
            Some(changes) => self.tell_changes(changes, now.clone())?,
            None => self.tell_everything(now.clone())?,
        }
        // (also when that was found out while it was listed)
        self.token = if self.again { Vec::new() } else { now };
        Ok(true)
    }

    fn tell_changes(&mut self, changes: Changes, token: Vec<u8>) -> Step {
        let none = changes.is_empty();
        let Changes { changed, deleted, albums } = changes;
        if !(changed.is_empty() && deleted.is_empty()) {
            // What is there now decides: an asset deleted and then recovered is in both lists.
            let (assets, deleted) = self.read(changed.into_iter().chain(deleted).collect())?;
            log::info!("linked library: {} photos changed at the provider, and {} are gone", assets.len(), deleted.len());
            self.told(Event::Sync(Box::new(Batch { assets, deleted, ..Batch::default() })))?;
        }
        // (the albums after every change of a photo: a new favourite is a change of the photo, not of an album)
        let at = Instant::now();
        match &mut self.owed {
            Some(owed) => (owed.token, owed.latest, owed.now) = (token, at, owed.now || albums),
            None if none => {}
            owed => *owed = Some(Owed { token, since: at, latest: at, now: albums }),
        }
        Ok(())
    }

    fn tell_everything(&mut self, token: Vec<u8>) -> Step {
        let begin = Instant::now();
        let all = self.library.asset_ids()?;
        let mut videos = 0;
        for ids in all.chunks(PAGE) {
            let assets = self.library.assets_by_id(ids)?;
            videos += assets.iter().filter(|a| a.video).count();
            self.told(Event::Sync(Box::new(Batch { assets, ..Batch::default() })))?;
            // a long listing doesn't hold up what is changed here
            self.answer_waiting()?;
        }
        let count = all.len();
        let (all, albums) = (Some(all.into_iter().collect()), Some(self.list_albums()?));
        log::info!(
            "linked library: listed {} photos and {} albums in {:.1} s, and left out {videos} videos",
            count.saturating_sub(videos),
            albums.as_ref().map_or(0, Vec::len),
            begin.elapsed().as_secs_f32()
        );
        self.owed = None;
        self.told(Event::Sync(Box::new(Batch { all, albums, token: Some(token), ..Batch::default() })))
    }
}
