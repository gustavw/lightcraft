//! The threads that make stand-ins and look where originals are. There are a few, so that one picture that has to come
//! from the network doesn't hold up those that are here.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};

use super::cache::trim;
use super::provider::PhotoLibrary;
use super::worker::{Event, Tell, Wanted};

/// How many are made at once.
const LANES: usize = 3;
/// Long edge of a stand-in.
const EDGE: u32 = 1440;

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
    pictures: Vec<Wanted>,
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
    Picture(Wanted),
    Place(String),
}

impl Queue {
    fn change(&self, change: impl FnOnce(&mut Asked)) {
        change(&mut self.asked.lock().unwrap_or_else(PoisonError::into_inner));
        self.more.notify_all();
    }

    pub fn picture(&self, wanted: Wanted) {
        self.change(|asked| asked.pictures.push(wanted));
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
            if let Some(wanted) = asked.pictures.pop() {
                asked.pictures.retain(|w| *w != wanted);
                return Some(Ask::Picture(wanted));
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
}

/// Start the threads. They end once `queue` is closed.
pub(super) fn start(library: Arc<dyn PhotoLibrary>, queue: Arc<Queue>, dir: PathBuf, tell: Tell, room: Room) {
    let maker = Arc::new(Maker { library, queue, tell, dir, files: RwLock::default(), made: AtomicU32::new(0), room });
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
                Ask::Picture(wanted) => {
                    let made = self.make(&wanted);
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
