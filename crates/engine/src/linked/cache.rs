//! Originals fetched from Apple Photos, on a thread of their own: a slow download holds up neither
//! pictures nor changes. The folder can be deleted at any time; only copies are in it.
//!
//! An entry is kept by asset, not by when the asset last changed: Photos never changes an original,
//! and a new rating must not cost the download again.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use super::photokit::{FetchError, Library, PhotosLibrary};
use super::worker::{Event, Wanted};
use crate::media::{FileProbe, ProbeInfo};

/// The most disk space originals take unless the user says otherwise.
pub const DEFAULT_LIMIT: u64 = 10 << 30;

/// Originals to fetch. None: only bring the cache within `limit`.
pub struct Fetch {
    pub wanted: Vec<Wanted>,
    pub cancel: Arc<AtomicBool>,
    pub limit: u64,
    /// The folder of the cache.
    pub dir: PathBuf,
    /// Reads what a file says about itself.
    pub probe: FileProbe,
}

/// How a fetch went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    pub fetched: usize,
    /// File name and reason of each that failed.
    pub failed: Vec<(String, String)>,
    pub cancelled: bool,
    /// Bytes in the cache now.
    pub cached: u64,
}

pub(super) fn serve<P: PhotosLibrary>(library: &Library<P>, asked: &Receiver<Fetch>, send: &dyn Fn(Event) -> bool) -> Option<()> {
    let sent = |e| send(e).then_some(());
    while let Ok(fetch) = asked.recv() {
        let total = fetch.wanted.len();
        let mut done = Fetched::default();
        for (n, wanted) in fetch.wanted.iter().enumerate() {
            let tell = |fraction: f64| {
                let _ = send(Event::Fetching { at: n as f64 + fraction, total });
            };
            match one(library, &fetch, wanted, &tell) {
                Ok(info) => {
                    done.fetched += 1;
                    sent(Event::Original(wanted.asset.clone(), Box::new(info)))?;
                }
                Err(FetchError::Cancelled) => {
                    done.cancelled = true;
                    break;
                }
                Err(why) => {
                    let name = wanted.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    done.failed.push((name, why.to_string()));
                }
            }
        }
        done.cached = trim(&fetch.dir, fetch.limit, &HashSet::new());
        sent(Event::Fetched(done))?;
    }
    None
}

fn one<P: PhotosLibrary>(library: &Library<P>, fetch: &Fetch, wanted: &Wanted, tell: &dyn Fn(f64)) -> Result<ProbeInfo, FetchError> {
    let failed = |e: std::io::Error| FetchError::Write(e.to_string());
    if fetch.cancel.load(Ordering::Relaxed) {
        return Err(FetchError::Cancelled);
    }
    tell(0.0);
    if !wanted.file.exists() {
        // the library may have been switched since the last look
        library.recheck().map_err(|e| FetchError::Failed(e.to_string()))?;
        let part = part_of(&wanted.file);
        std::fs::create_dir_all(wanted.file.parent().unwrap_or(&fetch.dir)).map_err(failed)?;
        let got = std::fs::File::create(&part).map_err(failed).and_then(|file| {
            let mut out = std::io::BufWriter::new(file);
            let n = library.photos().fetch_original(&wanted.asset, &mut out, &fetch.cancel, &mut |f| tell(f))?;
            out.flush().map_err(failed)?;
            if n == 0 { Err(FetchError::Failed("the original is empty".into())) } else { Ok(()) }
        });
        if let Err(e) = got.and_then(|()| std::fs::rename(&part, &wanted.file).map_err(failed)) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        // (room is made at once: a large selection may be more than the cache holds)
        trim(&fetch.dir, fetch.limit, &HashSet::from([wanted.file.clone()]));
    }
    used(&wanted.file);
    (fetch.probe)(&wanted.file.to_string_lossy()).map_err(FetchError::Unreadable)
}

/// How many originals are in `dir`, and their bytes.
pub(super) fn usage(dir: &Path) -> (usize, u64) {
    let entries = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().collect::<Vec<_>>();
    let files = entries(dir).into_iter().flat_map(|d| entries(&d.path())).filter(|f| f.path().extension().is_none_or(|e| e != "part"));
    files.filter_map(|f| f.metadata().ok()).filter(|m| m.is_file()).fold((0, 0), |(n, bytes), m| (n + 1, bytes + m.len()))
}

fn part_of(file: &Path) -> PathBuf {
    file.with_extension("part")
}

/// Note that `file` was used now: the least recently used go first.
fn used(file: &Path) {
    // (a time that can't be set only makes the file go sooner)
    let _ = std::fs::File::options().append(true).open(file).and_then(|f| f.set_modified(std::time::SystemTime::now()));
}

/// Bring the files in `dir`'s folders within `max` bytes, oldest first and sparing `keep`, and drop
/// what interrupted writes left. Returns the bytes that remain.
pub(super) fn trim(dir: &Path, max: u64, keep: &HashSet<PathBuf>) -> u64 {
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
    for (_, size, file) in files.iter().filter(|f| !keep.contains(&f.2)) {
        if total <= max {
            break;
        }
        // (one that can't be removed now is tried again the next time)
        if std::fs::remove_file(file).is_ok() {
            total -= size;
            // the folder too, when that was all it held
            let _ = file.parent().map(std::fs::remove_dir);
        }
    }
    total
}
