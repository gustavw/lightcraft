//! The threads that make pictures and look where originals are. There are a few, so that one picture that has to come
//! from the network doesn't hold up those that are here.
//!
//! A grid gets a small picture. What is made of it is an ordinary thumbnail, which the library keeps: so a whole
//! library can be looked through without the disk space, or the download, of a large picture of each photo. The large
//! one, the stand-in, is made for a photo that is opened or measured.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use super::cache::trim;
use super::provider::PhotoLibrary;
use super::worker::{Event, Tell, Wanted};

/// How many are made at once.
const LANES: usize = 6;
/// Long edge of a stand-in.
const EDGE: u32 = 1440;
/// Long edge of a picture for a grid: no thumbnail is larger.
const SMALL_EDGE: u32 = crate::media::THUMB_SIZES[crate::media::THUMB_SIZES.len() - 1] as u32;
/// How often the log says how it goes, while there is something to make.
const SAID_EVERY: Duration = Duration::from_secs(30);

/// What a picture is for. The first go first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum For {
    /// A view of one photo, or of a few: a stand-in.
    View,
    /// A grid: a small one, told with [`Event::Small`].
    Grid,
    /// Measuring: a stand-in.
    Measuring,
}

/// The disk space stand-ins may take. The oldest go first, and are made again when shown.
#[derive(Clone, Copy)]
pub(super) struct Room {
    pub bytes: u64,
    /// How many are made before their disk space is looked at again.
    pub between: u32,
}

impl Default for Room {
    fn default() -> Self {
        Self { bytes: 2 << 30, between: 500 }
    }
}

#[derive(Default)]
struct Asked {
    /// By [`For`].
    pictures: [Vec<Wanted>; 3],
    /// Assets of which to say whether the original is on this computer.
    places: Vec<String>,
    closed: bool,
}

/// What the threads are asked for.
#[derive(Default)]
pub(super) struct Queue {
    asked: Mutex<Asked>,
    more: Condvar,
}

enum Ask {
    /// And how many more wait.
    Picture(For, Wanted, usize),
    Place(String),
}

impl Queue {
    fn change(&self, change: impl FnOnce(&mut Asked)) {
        change(&mut self.asked.lock().unwrap_or_else(PoisonError::into_inner));
        self.more.notify_all();
    }

    pub fn picture(&self, what: For, wanted: Wanted) {
        self.change(|asked| asked.pictures[what as usize].push(wanted));
    }

    /// Small pictures that nobody shows any more, by file.
    pub fn no_longer(&self, files: &HashSet<PathBuf>) {
        self.change(|asked| asked.pictures[For::Grid as usize].retain(|w| !files.contains(&w.file)));
    }

    pub fn place(&self, asset: String) {
        self.change(|asked| asked.places.push(asset));
    }

    /// Nothing more is made: each thread ends after what it is doing.
    pub fn close(&self) {
        self.change(|asked| asked.closed = true);
    }

    /// The latest asked for, which is what is on screen; pictures before places. Waits for one; `None`: closed.
    fn next(&self) -> Option<Ask> {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if asked.closed {
                return None;
            }
            for what in [For::View, For::Grid, For::Measuring] {
                if let Some(wanted) = asked.pictures[what as usize].pop() {
                    return Some(Ask::Picture(what, wanted, asked.pictures.iter().map(Vec::len).sum()));
                }
            }
            if let Some(asset) = asked.places.pop() {
                asked.places.retain(|a| *a != asset);
                return Some(Ask::Place(asset));
            }
            asked = self.more.wait(asked).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

struct Maker {
    library: Arc<dyn PhotoLibrary>,
    queue: Arc<Queue>,
    tell: Tell,
    /// The folder of the stand-ins.
    dir: PathBuf,
    /// Written to while stand-ins are deleted: that also takes the files of writes that seem to have been cut short.
    files: RwLock<()>,
    made: AtomicU32,
    room: Room,
    tally: Mutex<Tally>,
}

/// What was made since the log last said so.
struct Tally {
    since: Instant,
    small: usize,
    large: usize,
    failed: usize,
    /// Time that the provider took, of all threads together.
    took: Duration,
}

impl Tally {
    fn new() -> Tally {
        Tally { since: Instant::now(), small: 0, large: 0, failed: 0, took: Duration::ZERO }
    }
}

/// Start the threads. They end once `queue` is closed.
pub(super) fn start(library: Arc<dyn PhotoLibrary>, queue: Arc<Queue>, dir: PathBuf, tell: Tell, room: Room) {
    let maker =
        Arc::new(Maker { library, queue, tell, dir, files: RwLock::default(), made: AtomicU32::new(0), room, tally: Mutex::new(Tally::new()) });
    trim(&maker.dir, room.bytes, &HashSet::new());
    for n in 0..LANES {
        let maker = maker.clone();
        // (one that can't start leaves its work to the others)
        if let Err(e) = std::thread::Builder::new().name(format!("lc-pictures-{n}")).spawn(move || maker.run()) {
            log::error!("linked library: a thread for pictures can't start: {e}");
        }
    }
}

impl Maker {
    fn run(&self) {
        while let Some(ask) = self.queue.next() {
            let heard = match ask {
                Ask::Picture(For::Grid, wanted, waiting) => {
                    let begin = Instant::now();
                    let picture = self.library.picture(&wanted.asset, SMALL_EDGE);
                    let took = begin.elapsed();
                    let small = picture.and_then(|p| super::small(&p));
                    self.count(true, small.is_ok(), took, waiting);
                    (self.tell)(Event::Small(wanted, small))
                }
                Ask::Picture(_, wanted, waiting) => {
                    let begin = Instant::now();
                    let made = self.make(&wanted);
                    self.count(false, made.is_ok(), begin.elapsed(), waiting);
                    (self.tell)(Event::StandIn(wanted, made)) && self.make_room()
                }
                Ask::Place(asset) => {
                    let here = self.library.original_here(&asset);
                    (self.tell)(Event::Place(asset, here))
                }
            };
            if !heard {
                return;
            }
        }
    }

    /// Say in the log how it goes, now and then and when there is nothing left to make.
    fn count(&self, small: bool, made: bool, took: Duration, waiting: usize) {
        let mut tally = self.tally.lock().unwrap_or_else(PoisonError::into_inner);
        let what = &mut *tally;
        if what.small + what.large + what.failed == 0 {
            what.since = Instant::now(); // (not the quiet before it)
        }
        *(if !made {
            &mut what.failed
        } else if small {
            &mut what.small
        } else {
            &mut what.large
        }) += 1;
        what.took += took;
        let count = what.small + what.large + what.failed;
        if what.since.elapsed() >= SAID_EVERY || waiting == 0 && count >= 100 {
            log::info!(
                "linked library: {} small and {} large pictures in {:.1} s, {} ms each on average, {} failed, {waiting} wait",
                what.small,
                what.large,
                what.since.elapsed().as_secs_f32(),
                what.took.as_millis() / count as u128,
                what.failed,
            );
            *what = Tally::new();
        }
    }

    fn make(&self, wanted: &Wanted) -> Result<(), String> {
        let bytes = super::stand_in(&self.library.picture(&wanted.asset, EDGE)?)?;
        let _writing = self.files.read().unwrap_or_else(PoisonError::into_inner);
        write(&wanted.file, &bytes).map_err(|e| e.to_string())
    }

    /// Now and then, delete the oldest when they take too much. False when nobody listens any more.
    fn make_room(&self) -> bool {
        if !self.made.fetch_add(1, Ordering::Relaxed).wrapping_add(1).is_multiple_of(self.room.between) {
            return true;
        }
        let deleting = self.files.write().unwrap_or_else(PoisonError::into_inner);
        trim(&self.dir, self.room.bytes, &HashSet::new());
        drop(deleting);
        (self.tell)(Event::Trimmed)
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
