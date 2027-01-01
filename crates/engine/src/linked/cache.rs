//! Originals fetched from a provider, on a thread of their own: a slow download holds up neither
//! pictures nor changes. The folder can be deleted at any time; only copies are in it.
//!
//! An entry is kept by asset, not by when the asset last changed: an original never changes, and a new rating must not cost the download again.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use super::edit::{Save, revert};
use super::provider::{Change, EditError, EditState, FetchError, PhotoLibrary};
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
    /// Files that must stay.
    pub keep: HashSet<PathBuf>,
    /// The photos are to be developed: ask what edit they have too.
    pub develop: bool,
}

/// A job for the thread that has the originals. Each ends with [`Event::Fetched`].
pub enum Job {
    Fetch(Fetch),
    Save(Vec<Save>, Arc<AtomicBool>),
    /// Asset and file name of the photos to go back to the original.
    Revert(Vec<(String, String)>, Arc<AtomicBool>),
    /// Assets to delete at the provider, all in one: a person may be asked, once.
    Delete(Vec<String>),
}

/// How a job went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    /// How many photos it was done for.
    pub fetched: usize,
    /// File name and reason of each that failed.
    pub failed: Vec<(String, String)>,
    /// Assets not saved because something else edited them meanwhile.
    pub conflicts: Vec<String>,
    pub cancelled: bool,
    /// Bytes in the cache now, after a fetch.
    pub cached: u64,
}

pub(super) fn serve(library: &dyn PhotoLibrary, asked: &Receiver<Job>, send: &dyn Fn(Event) -> bool) -> Option<()> {
    let sent = |e| send(e).then_some(());
    while let Ok(mut job) = asked.recv() {
        // (the record of a photo that is opened names its original)
        if let Job::Fetch(fetch) = &mut job
            && fetch.develop
        {
            fetch.keep.extend(fetch.wanted.iter().map(|w| w.file.clone()));
        }
        let mut done = Fetched::default();
        let (total, cancel) = match &job {
            Job::Fetch(f) => (f.wanted.len(), f.cancel.clone()),
            Job::Save(all, cancel) => (all.len(), cancel.clone()),
            Job::Revert(all, cancel) => (all.len(), cancel.clone()),
            Job::Delete(all) => (all.len(), Arc::default()),
        };
        let at = |n: usize, fraction: f64| {
            let _ = send(Event::Fetching { at: n as f64 + fraction, total });
        };
        // the library may have been switched since the last look
        let editor = || {
            library.check()?;
            library.editor().ok_or_else(|| "edits can't be saved there".to_owned())
        };
        match job {
            Job::Fetch(fetch) => {
                for (n, wanted) in fetch.wanted.iter().enumerate() {
                    match one(library, &fetch, wanted, &|f| at(n, f)) {
                        Ok((info, None)) => sent(Event::Original(wanted.clone(), Box::new(info)))?,
                        Ok((info, Some(edit))) => sent(Event::Develop(wanted.clone(), Box::new(info), edit))?,
                        Err(FetchError::Cancelled) => done.cancelled = true,
                        Err(why) => {
                            let name = wanted.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            done.failed.push((name, why.to_string()));
                            continue;
                        }
                    }
                    if done.cancelled {
                        break;
                    }
                    done.fetched += 1;
                }
                done.cached = trim(&fetch.dir, fetch.limit, &fetch.keep);
            }
            Job::Save(saves, _) => {
                for (n, save) in saves.into_iter().enumerate() {
                    if done.stops(&cancel) {
                        break;
                    }
                    at(n, 0.0);
                    let (asset, name) = (save.asset.clone(), save.file_name.clone());
                    match editor().map(|e| save.run(e, &cancel)) {
                        Ok(Ok(state)) => {
                            done.fetched += 1;
                            sent(Event::Saved(asset, state))?;
                        }
                        Ok(Err(EditError::Changed)) => {
                            let now = editor().ok().and_then(|e| e.state(&asset, &AtomicBool::new(false)).ok());
                            sent(Event::Conflict(asset.clone(), now.map(|now| now.revision)))?;
                            done.conflicts.push(asset);
                        }
                        Ok(Err(EditError::Cancelled)) => done.cancelled = true,
                        Ok(Err(why)) => done.failed.push((name, why.to_string())),
                        Err(why) => done.failed.push((name, why)),
                    }
                }
            }
            Job::Delete(ids) => {
                let count = ids.len();
                match super::send::make(library, &Change::Delete { ids }).refused {
                    None => done.fetched = count,
                    Some(why) => done.failed.push((String::new(), why)),
                }
            }
            Job::Revert(photos, _) => {
                for (n, (asset, name)) in photos.into_iter().enumerate() {
                    if done.stops(&cancel) {
                        break;
                    }
                    at(n, 0.0);
                    match editor().and_then(|e| revert(e, &asset, &cancel).map_err(|e| e.to_string())) {
                        Ok(state) => {
                            done.fetched += 1;
                            sent(Event::Reverted(asset, state))?;
                        }
                        Err(why) => done.failed.push((name, why)),
                    }
                }
            }
        }
        sent(Event::Fetched(done))?;
    }
    None
}

impl Fetched {
    fn stops(&mut self, cancel: &AtomicBool) -> bool {
        self.cancelled |= cancel.load(Ordering::Relaxed);
        self.cancelled
    }
}

fn one(library: &dyn PhotoLibrary, fetch: &Fetch, wanted: &Wanted, tell: &dyn Fn(f64)) -> Result<(ProbeInfo, Option<EditState>), FetchError> {
    let failed = |e: std::io::Error| FetchError::Write(e.to_string());
    if fetch.cancel.load(Ordering::Relaxed) {
        return Err(FetchError::Cancelled);
    }
    tell(0.0);
    if !wanted.file.exists() {
        // the library may have been switched since the last look
        library.check().map_err(FetchError::Failed)?;
        let part = part_of(&wanted.file);
        std::fs::create_dir_all(wanted.file.parent().unwrap_or(&fetch.dir)).map_err(failed)?;
        let got = library.fetch_original(&wanted.asset, &part, &fetch.cancel, &mut |f| tell(f)).and_then(|()| {
            let bytes = part.metadata().map_err(failed)?.len();
            if bytes == 0 { Err(FetchError::Failed("the original is empty".into())) } else { Ok(()) }
        });
        if let Err(e) = got.and_then(|()| std::fs::rename(&part, &wanted.file).map_err(failed)) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        // (room is made at once: a large selection may be more than the cache holds)
        let keep = fetch.keep.iter().chain([&wanted.file]).cloned().collect();
        trim(&fetch.dir, fetch.limit, &keep);
    }
    used(&wanted.file);
    let info = (fetch.probe)(&wanted.file.to_string_lossy()).map_err(FetchError::Unreadable)?;
    // (a provider that keeps no edits has none to ask about)
    let edit = |e: &dyn super::provider::Editor| e.state(&wanted.asset, &fetch.cancel).map_err(|e| FetchError::Failed(e.to_string()));
    let edit = fetch.develop.then(|| library.editor().map_or(Ok(EditState::default()), edit)).transpose()?;
    Ok((info, edit))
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
