//! The threads that talk to a provider: one follows it ([`super::follow`]), a few make stand-ins ([`super::pictures`])
//! and one has the originals ([`super::cache`]). They tell the session's thread through [`Live::poll`]. Nothing here
//! waits on that thread, and that thread never waits on these.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use super::cache::{Fetched, Job};
use super::follow::{Ask, Follower, Nudge};
use super::pictures::Queue;
use super::provider::{Change, EditState, PhotoLibrary, Provider};
use super::receipts::Noted;
use super::send::{Can, Changed};
use super::sync::Batch;
use crate::media::ProbeInfo;

pub use super::pictures::For;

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
    /// The small picture for a grid came, or why not. Its file is not written: it is where the stand-in would be.
    Small(Wanted, Result<Arc<lightcraft_raster::Rgb32f>, String>),
    /// A thumbnail was made ahead ([`Live::keep`]), or there is no picture of it here.
    Kept,
    /// Whether an asset's original is on this computer, and not only online (`None`: not known), and whether an edit
    /// saved by LightCraft is shown.
    Place { asset: String, here: Option<bool>, ours: bool },
    /// How far a fetch, save or revert is: `at` of `total`, with a fraction for the one under way.
    Fetching { at: f64, total: usize },
    /// An asset's original is in the cache, and what the file says about itself.
    Original(Wanted, Box<ProbeInfo>),
    /// The same, of a photo that is to be developed, and the edit it has ([`crate::Session::develop_linked`]).
    Develop(Wanted, Box<ProbeInfo>, EditState),
    /// An asset's edit was saved, and is there ([`crate::Session::saved_linked`]).
    Saved(String, EditState),
    /// An asset's edit was not saved, as something else has edited it: that edit's revision, when it could be read
    /// ([`crate::Session::conflict_linked`]).
    Conflict(String, Option<String>),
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
    library: PathBuf,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.pictures.close();
        let _ = self.ask.send(Ask::End);
        match super::receipts::summary(&self.library) {
            Some(s) => log::info!(
                "linked library: closed. Changes asked of the provider since {}: {:?}, {} done, {} refused",
                s.since,
                s.asked,
                s.done,
                s.refused
            ),
            None => log::warn!("linked library: closed. There are no receipts"),
        }
    }
}

impl Live {
    /// Start following `provider` for the linked library in the folder `library`, from `token` (empty: from the
    /// beginning). Its stand-ins are kept within their limit. The provider is opened on the new thread:
    /// it may wait for the user to allow access. `wake` is called after each event.
    pub fn start(provider: Arc<dyn Provider>, token: Vec<u8>, library: &Path, wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<Live> {
        let (ask, asked) = channel();
        let nudge = Nudge::new(ask.clone());
        let (originals, jobs) = channel();
        let (tx, events) = channel();
        let tell: Tell = Arc::new(move |e| {
            let sent = tx.send(e).is_ok();
            wake();
            sent
        });
        let pictures = Arc::new(Queue::default());
        let queue = pictures.clone();
        let (dir, stand_ins) = (library.to_path_buf(), crate::smart::dir(library));
        std::thread::Builder::new().name("lc-linked".into()).spawn(move || match provider.open() {
            Ok(library) => {
                let library: Arc<dyn PhotoLibrary> = Arc::new(Noted::new(library, dir));
                tell(Event::Opened(Can::of(&*library)));
                super::pictures::start(library.clone(), queue.clone(), stand_ins, tell.clone(), Default::default());
                // (an edit that is saved here is a change there: it is looked for now, and not when its turn comes)
                let (fetching, told, seen) = (library.clone(), tell.clone(), nudge.clone());
                let told = move |event: Event| {
                    let changed = matches!(event, Event::Saved(..) | Event::Reverted(..) | Event::Fetched(_));
                    let heard = told(event);
                    if changed {
                        seen.look();
                    }
                    heard
                };
                let fetcher = std::thread::Builder::new().name("lc-originals".into());
                if let Err(e) = fetcher.spawn(move || super::cache::serve(&*fetching, &jobs, &told)) {
                    log::error!("linked library: originals can't be fetched: {e}");
                }
                Follower::new(&*library, provider.info().follow_every, token, &asked, nudge, &*tell).run();
                queue.close(); // another library's pictures must not be made for this one
            }
            Err(why) => drop(tell(Event::Refused(why))),
        })?;
        Ok(Live { ask, pictures, originals, events, library: library.to_path_buf() })
    }

    /// Fetch originals, save or revert. False when nothing can do it any more.
    pub fn run(&self, job: Job) -> bool {
        self.originals.send(job).is_ok()
    }

    /// Ask for a picture ([`For`] says which size, and which go first). Of one kind the latest asked for is made first:
    /// it is what is on screen.
    pub fn want(&self, what: For, wanted: Wanted) {
        self.pictures.picture(what, wanted);
    }

    /// Make a thumbnail that nothing shows yet, after everything else and without the network. The library keeps it.
    pub fn keep(&self, asset: String, job: crate::media::RenderJob) {
        self.pictures.keep(asset, job);
    }

    /// The grid no longer shows these: their small pictures are not made, if that has not begun.
    pub fn no_longer(&self, files: &HashSet<PathBuf>) {
        self.pictures.no_longer(files);
    }

    /// Ask where the original of `asset` is, and whose edit it has ([`Event::Place`]).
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
