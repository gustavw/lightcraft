//! What was asked of a provider and what it answered, a line each: whether something was changed there can then be
//! told afterwards, and by what.
//!
//! Every change goes through [`Noted`], whichever part asks for it. The line before a change is written before the
//! provider hears of it: when it can't be, nothing is asked. It names assets and albums by the provider's identifiers
//! only. The values that were replaced are in [`super::journal`].

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::provider::{
    Ability, Album, Asset, Change, Changes, EditError, EditState, Editor, FetchError, Organizer, PhotoLibrary, Settings, Wake, Watching,
};

/// In a linked library's folder, a [`Line`] a line.
const FILE: &str = "linked-receipts.jsonl";
/// When the file is longer as a library opens, it is set aside, in place of the one that was before.
const MOST_BYTES: u64 = 8 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum What {
    /// The library was opened, and whether the provider lets anything be changed through it.
    Opened {
        can_change: bool,
    },
    Asked {
        /// Tells the answer that belongs to it.
        number: u64,
        change: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        album: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        photos: Vec<String>,
    },
    Done {
        number: u64,
    },
    /// Not done, or not known to be.
    Refused {
        number: u64,
        why: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Line {
    /// By this computer's clock.
    at: String,
    #[serde(flatten)]
    what: What,
}

fn write(library: &Path, what: What) -> std::io::Result<()> {
    let line = serde_json::to_vec(&Line { at: crate::import::system_clock(), what })?;
    // on a line of its own, also after one that a crash cut short
    let mut file = OpenOptions::new().create(true).append(true).open(library.join(FILE))?;
    file.write_all(&[b"\n", line.as_slice(), b"\n"].concat())?;
    file.sync_data()
}

/// What the receipts say since the library was last opened.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub since: String,
    pub can_change: bool,
    /// How many changes of each kind were asked for.
    pub asked: BTreeMap<String, usize>,
    pub done: usize,
    pub refused: usize,
}

/// `None`: nothing is known, which is not the same as no change.
pub fn summary(library: &Path) -> Option<Summary> {
    let file = std::fs::File::open(library.join(FILE)).ok()?;
    let mut out = None;
    for line in std::io::BufReader::new(file).split(b'\n') {
        let Ok(Line { at, what }) = serde_json::from_slice(&line.ok()?) else { continue };
        match (what, &mut out) {
            (What::Opened { can_change }, _) => out = Some(Summary { since: at, can_change, ..Summary::default() }),
            (What::Asked { change, .. }, Some(s)) => *s.asked.entry(change).or_default() += 1,
            (What::Done { .. }, Some(s)) => s.done += 1,
            (What::Refused { .. }, Some(s)) => s.refused += 1,
            (_, None) => {}
        }
    }
    out
}

/// A provider's library whose changes are noted.
pub(super) struct Noted {
    library: Box<dyn PhotoLibrary>,
    /// The linked library's folder.
    dir: PathBuf,
    next: AtomicU64,
}

impl Noted {
    pub fn new(library: Box<dyn PhotoLibrary>, dir: PathBuf) -> Noted {
        let file = dir.join(FILE);
        if file.metadata().is_ok_and(|m| m.len() > MOST_BYTES)
            && let Err(e) = std::fs::rename(&file, dir.join(format!("{FILE}.old")))
        {
            log::warn!("linked library: the receipts could not be set aside: {e}");
        }
        let can_change = library.editor().is_some() || library.organizer().is_some();
        if let Err(e) = write(&dir, What::Opened { can_change }) {
            log::warn!("linked library: there are no receipts: {e}"); // (and then no changes)
        }
        Noted { library, dir, next: AtomicU64::new(1) }
    }

    fn noted<T>(&self, change: &str, album: Option<&str>, photos: &[String], make: impl FnOnce() -> Result<T, EditError>) -> Result<T, EditError> {
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let asked = What::Asked { number, change: change.to_owned(), album: album.map(str::to_owned), photos: photos.to_vec() };
        write(&self.dir, asked).map_err(|e| EditError::Failed(format!("nothing was changed, because it could not be noted: {e}")))?;
        let answer = make();
        let what = match &answer {
            Ok(_) => What::Done { number },
            Err(why) => What::Refused { number, why: why.to_string() },
        };
        if let Err(e) = write(&self.dir, what) {
            log::error!("linked library: the answer to change {number} could not be noted: {e}");
        }
        answer
    }
}

fn kind(change: &Change) -> &'static str {
    match change {
        Change::Rating { .. } => "rating",
        Change::Favourite { .. } => "favourite",
        Change::Caption { .. } => "caption",
        Change::Keywords { .. } => "keywords",
        Change::Created { .. } => "created",
        Change::Location { .. } => "location",
        Change::NewAlbum { folder: false, .. } => "newAlbum",
        Change::NewAlbum { folder: true, .. } => "newFolder",
        Change::RenameAlbum { .. } => "renameAlbum",
        Change::DeleteAlbum { .. } => "deleteAlbum",
        Change::AddToAlbum { .. } => "addToAlbum",
        Change::RemoveFromAlbum { .. } => "removeFromAlbum",
        Change::Delete { .. } => "deletePhotos",
    }
}

fn gone() -> EditError {
    EditError::Failed("it can't be changed there".into())
}

impl Organizer for Noted {
    fn abilities(&self) -> &[Ability] {
        self.library.organizer().map_or(&[], |o| o.abilities())
    }
    fn change(&self, change: &Change) -> Result<Option<String>, EditError> {
        let organizer = self.library.organizer().ok_or_else(gone)?;
        self.noted(kind(change), change.album(), change.ids(), || organizer.change(change))
    }
}

impl Editor for Noted {
    fn limit(&self) -> usize {
        self.library.editor().map_or(0, |e| e.limit())
    }
    fn state(&self, id: &str, cancel: &AtomicBool) -> Result<EditState, EditError> {
        self.library.editor().ok_or_else(gone)?.state(id, cancel)
    }
    fn is_ours(&self, id: &str) -> bool {
        self.library.editor().is_some_and(|e| e.is_ours(id))
    }
    fn save(&self, id: &str, picture: &Path, settings: &Settings, on: &str, cancel: &AtomicBool) -> Result<(), EditError> {
        let editor = self.library.editor().ok_or_else(gone)?;
        self.noted("saveEdit", None, &[id.to_owned()], || editor.save(id, picture, settings, on, cancel))
    }
    fn revert(&self, id: &str, on: &str, cancel: &AtomicBool) -> Result<(), EditError> {
        let editor = self.library.editor().ok_or_else(gone)?;
        self.noted("revertEdit", None, &[id.to_owned()], || editor.revert(id, on, cancel))
    }
}

/// Everything that only reads goes straight through.
impl PhotoLibrary for Noted {
    fn editor(&self) -> Option<&dyn Editor> {
        self.library.editor().map(|_| self as &dyn Editor)
    }
    fn organizer(&self) -> Option<&dyn Organizer> {
        self.library.organizer().map(|_| self as &dyn Organizer)
    }
    fn check(&self) -> Result<(), String> {
        self.library.check()
    }
    fn asset_ids(&self) -> Result<Vec<String>, String> {
        self.library.asset_ids()
    }
    fn assets_by_id(&self, ids: &[String]) -> Result<Vec<Asset>, String> {
        self.library.assets_by_id(ids)
    }
    fn favourites(&self) -> Result<Option<Vec<String>>, String> {
        self.library.favourites()
    }
    fn albums(&self) -> Result<Vec<Album>, String> {
        self.library.albums()
    }
    fn album_assets(&self, album: &str) -> Result<Vec<String>, String> {
        self.library.album_assets(album)
    }
    fn change_token(&self) -> Result<Vec<u8>, String> {
        self.library.change_token()
    }
    fn watch(&self, wake: Wake) -> Option<Watching> {
        self.library.watch(wake)
    }
    fn changes_since(&self, token: &[u8]) -> Result<Option<Changes>, String> {
        self.library.changes_since(token)
    }
    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, String> {
        self.library.picture(id, long_edge)
    }
    fn picture_here(&self, id: &str, long_edge: u32) -> Result<Option<Vec<u8>>, String> {
        self.library.picture_here(id, long_edge)
    }
    fn original_here(&self, id: &str) -> Option<bool> {
        self.library.original_here(id)
    }
    fn fetch_original(&self, id: &str, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), FetchError> {
        self.library.fetch_original(id, to, cancel, progress)
    }
}
