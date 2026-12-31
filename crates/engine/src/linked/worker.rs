//! The threads that talk to a provider: one follows it ([`super::follow`]), a few make stand-ins ([`super::pictures`])
//! and one has the originals ([`super::cache`]). They tell the session's thread through [`Live::poll`]. Nothing here
//! waits on that thread, and that thread never waits on these.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use super::cache::{Fetched, Job};
use super::follow::{Ask, Follower};
use super::pictures::Queue;
use super::provider::{Change, EditState, PhotoLibrary, Provider};
use super::send::{Can, Changed};
use super::sync::Batch;
use crate::media::ProbeInfo;

/// Tells the session's thread something. False when it doesn't listen any more.
pub(super) type Tell = Arc<dyn Fn(Event) -> bool + Send + Sync>;

/// A stand-in to make: of which asset, in which file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Wanted {
    pub asset: String,
    pub file: PathBuf,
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

/// The running threads. Dropping it ends each after what it is doing.
pub struct Live {
    ask: Sender<Ask>,
    pictures: Arc<Queue>,
    originals: Sender<Job>,
    events: Receiver<Event>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.pictures.close();
    }
}

impl Live {
    /// Start following `provider`, from `token` (empty: from the beginning). `stand_ins` is the
    /// folder their pictures go in, kept within its limit. The provider is opened on the new thread:
    /// it may wait for the user to allow access. `wake` is called after each event.
    pub fn start(provider: Arc<dyn Provider>, token: Vec<u8>, stand_ins: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<Live> {
        let (ask, asked) = channel();
        let (originals, jobs) = channel();
        let (tx, events) = channel();
        let tell: Tell = Arc::new(move |e| {
            let sent = tx.send(e).is_ok();
            wake();
            sent
        });
        let pictures = Arc::new(Queue::default());
        let queue = pictures.clone();
        std::thread::Builder::new().name("lc-linked".into()).spawn(move || match provider.open() {
            Ok(library) => {
                tell(Event::Opened(Can::of(&*library)));
                let library: Arc<dyn PhotoLibrary> = Arc::from(library);
                super::pictures::start(library.clone(), queue.clone(), stand_ins, tell.clone(), Default::default());
                let (fetching, told) = (library.clone(), tell.clone());
                let fetcher = std::thread::Builder::new().name("lc-originals".into());
                if let Err(e) = fetcher.spawn(move || super::cache::serve(&*fetching, &jobs, &*told)) {
                    log::error!("linked library: originals can't be fetched: {e}");
                }
                Follower::new(&*library, provider.info().follow_every, token, &asked, &*tell).run();
                queue.close(); // another library's pictures must not be made for this one
            }
            Err(why) => drop(tell(Event::Refused(why))),
        })?;
        Ok(Live { ask, pictures, originals, events })
    }

    /// Fetch originals, save or revert. False when nothing can do it any more.
    pub fn run(&self, job: Job) -> bool {
        self.originals.send(job).is_ok()
    }

    /// Ask for a stand-in. The latest asked for is made first: it is what is on screen.
    pub fn want(&self, wanted: Wanted) {
        self.pictures.picture(wanted);
    }

    /// Ask whether the original of `asset` is on this computer ([`Event::Place`]).
    pub fn locate(&self, asset: String) {
        self.pictures.place(asset);
    }

    /// Have the provider make a change ([`Event::Changed`]).
    pub fn change(&self, change: Change) {
        // (a thread that ended has said why)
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
