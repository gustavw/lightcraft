//! Developing a linked library's photo, and saving the edit to its provider
//! (docs/photo-provider-design.md, 11).
//!
//! A photo is either *shown*, as the provider's finished picture, or *open for developing*. Then its
//! record points at the fetched original ([`is_open`]) and it is an ordinary photo of LightCraft's.
//! Closing it shows the provider's picture again, without settings: they are on that picture already.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use lightcraft_catalog::{MediaKind, Op, Photo, PhotoId, Source};
use lightcraft_develop::DevelopSettings;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::provider::{EditError, EditState, Edited, Editor, Settings};
use super::sync::State;
use super::{FETCHED, asset_of, fetched_path, linked, name_of, original_path};
use crate::export::{ExportFormat, ExportOptions, MetadataPolicy, PreparedExport};
use crate::media::ProbeInfo;
use crate::{EngineError, Result, Session};

/// The version of the settings that are kept with an edit.
const FORMAT: &str = "1";
/// JPEG quality of a saved edit.
const QUALITY: u8 = 95;

/// What is known of an open photo besides its record ([`State::open`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// The provider's revision that the settings build on.
    revision: String,
    /// That revision is an edit by something else, which saving would replace.
    elsewhere: bool,
    /// The settings as they were last saved or read; empty: never.
    saved: String,
    /// What the record says of the provider's picture while the photo is shown.
    pub(super) content: String,
    pub(super) size: (u32, u32),
}

/// Whether `photo` of a linked library is open for developing.
pub fn is_open(photo: &Photo) -> bool {
    let Source::File { path } = &photo.source else { return false };
    let library = Path::new(path).parent().and_then(Path::parent);
    library.and_then(Path::file_name).is_some_and(|n| n == FETCHED) && asset_of(photo).is_some()
}

/// Settings as they are kept with an edit.
fn kept(develop: &DevelopSettings) -> Result<Vec<u8>> {
    let kept = json!({"app": "LightCraft", "develop": develop});
    serde_json::to_vec(&kept).map_err(|e| EngineError::Other(e.to_string()))
}

fn read(settings: &Settings) -> Option<DevelopSettings> {
    if settings.version != FORMAT {
        return None;
    }
    let mut kept: serde_json::Value = serde_json::from_slice(&settings.data).ok()?;
    serde_json::from_value(kept.get_mut("develop")?.take()).ok()
}

fn mark(data: &[u8]) -> String {
    lightcraft_preview::hash_bytes(data).to_string()
}

/// An edit to save, set up from the session. [`Self::run`] needs no session.
pub struct Save {
    pub asset: String,
    pub file_name: String,
    export: PreparedExport,
    settings: Settings,
    /// The revision it builds on; `None`: whatever is there is replaced.
    on: Option<String>,
}

impl Save {
    /// Render the edit, hand it to the provider and read it back. `Ok` only when it is there.
    pub(super) fn run(self, editor: &dyn Editor, cancel: &AtomicBool) -> std::result::Result<EditState, EditError> {
        let failed = |e: String| EditError::Failed(e);
        if self.settings.data.len() > editor.limit() {
            return Err(EditError::TooLarge);
        }
        // (now as well as when it is saved: rendering takes time)
        let on = editor.state(&self.asset, cancel)?.revision;
        if self.on.is_some_and(|known| known != on) {
            return Err(EditError::Changed);
        }
        let picture = self.export.run().map_err(failed)?;
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(EditError::Cancelled);
        }
        let file = TempFile::new(&picture.bytes).map_err(|e| failed(e.to_string()))?;
        let answer = editor.save(&self.asset, &file.0, &self.settings, &on, cancel);
        if !matches!(answer, Ok(()) | Err(EditError::Unknown)) {
            return answer.map(|()| EditState::default());
        }
        // what is there now decides, not the answer
        match editor.state(&self.asset, &AtomicBool::new(false)) {
            Ok(now) if now.revision != on && now.edited == Edited::Here(self.settings) => Ok(now),
            _ => Err(EditError::Unknown),
        }
    }
}

struct TempFile(std::path::PathBuf);

impl TempFile {
    fn new(bytes: &[u8]) -> std::io::Result<TempFile> {
        use std::io::Write;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("lightcraft-edit-{}-{n}.jpg", std::process::id()));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        let made = TempFile(path);
        file.write_all(bytes)?;
        Ok(made)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Go back to the original, whatever edit is there now. What the provider shows then.
pub(super) fn revert(editor: &dyn Editor, asset: &str, cancel: &AtomicBool) -> std::result::Result<EditState, EditError> {
    let now = editor.state(asset, cancel)?;
    if now.edited == Edited::No {
        return Err(EditError::Failed("it has no edit to revert".into()));
    }
    let answer = editor.revert(asset, &now.revision, cancel);
    if !matches!(answer, Ok(()) | Err(EditError::Unknown)) {
        return answer.map(|()| now);
    }
    match editor.state(asset, &AtomicBool::new(false)) {
        Ok(now) if now.edited == Edited::No => Ok(now),
        _ => Err(EditError::Unknown),
    }
}

impl Session {
    fn linked_state(&self) -> Result<(std::path::PathBuf, State)> {
        let library = linked(self).ok_or_else(|| EngineError::Other("no linked library is open".into()))?.to_path_buf();
        let state = State::load(&library);
        Ok((library, state))
    }

    /// The photos `p` names, or the selection, that are open for developing.
    pub fn open_linked(&self, p: &serde_json::Value) -> Result<Vec<PhotoId>> {
        let ids = self.targets(p)?;
        Ok(ids.into_iter().filter(|id| self.catalog.photo(*id).is_some_and(|p| is_open(p))).collect())
    }

    /// Open the photo of `asset` for developing: its original is here, `info` is what the file says and
    /// `edit` what the provider shows. LightCraft's saved settings come back. Whether another
    /// program's edit is there, which a save would replace.
    pub fn develop_linked(&mut self, asset: &str, info: &ProbeInfo, edit: EditState) -> Result<bool> {
        let (library, mut state) = self.linked_state()?;
        let photo = self.catalog.photos().find(|p| asset_of(p).as_deref() == Some(asset)).cloned();
        let Some(photo) = photo.filter(|p| !p.deleted && !p.is_video()) else {
            return Err(EngineError::Other("the photo is no longer there".into()));
        };
        // (its picture would be made from the preview in the file, and be worse than the provider's)
        if let Some(why) = &info.preview_only {
            return Err(EngineError::Other(format!("{}: this raw file can't be developed yet: {why}", photo.file_name)));
        }
        let elsewhere = edit.edited == Edited::Elsewhere;
        if is_open(&photo) {
            return Ok(elsewhere);
        }
        let saved = match &edit.edited {
            Edited::Here(settings) => Some(
                read(settings)
                    .ok_or_else(|| EngineError::Other("it was saved by another version of LightCraft, whose settings this one can't read".into()))?,
            ),
            _ => None,
        };
        let id = photo.id;
        let file = fetched_path(&library, &photo).ok_or_else(|| EngineError::Other("not a linked photo".into()))?;
        let mut open = Open {
            revision: edit.revision,
            elsewhere,
            saved: String::new(),
            content: photo.content_hash.clone().unwrap_or_default(),
            size: (photo.width, photo.height),
        };
        if let Some(develop) = &saved {
            open.saved = mark(&kept(develop)?);
        }
        // Noted first: a photo that is open without a note can't be saved over what is there.
        state.open.insert(asset.to_owned(), open);
        state.save(&library)?;
        let source = Source::File { path: file.to_string_lossy().into_owned() };
        let (format, kind) = (Some(info.format.clone()), Some(info.kind));
        self.apply_outside_history(vec![Op::Relink { id, file_name: photo.file_name.clone(), source, format, kind }])?;
        let mut ops = Vec::new();
        crate::cmd::convert::reload_ops(&self.catalog, id, info, &mut ops, &mut Vec::new(), [id], |_| true);
        self.apply_outside_history(ops)?;
        self.start_linked(id, saved)?;
        Ok(elsewhere)
    }

    /// Start open photo `id` from the settings that were `saved`, or from those of a new photo.
    fn start_linked(&mut self, id: PhotoId, saved: Option<DevelopSettings>) -> Result<()> {
        let (settings, edited) = match saved {
            Some(develop) => (Arc::new(develop), Some(crate::import::system_clock())),
            None => {
                let mut fresh = self.catalog.photo(id).map(|p| (**p).clone()).ok_or_else(|| EngineError::Other("the photo is gone".into()))?;
                crate::import::apply_import_look(self, &mut fresh);
                (fresh.develop, None)
            }
        };
        self.apply_outside_history(vec![
            Op::SetHistory { id, history: Vec::new() },
            Op::SetHistoryCursor { id, cursor: None },
            Op::SetDevelop { id, settings, label: "Open".into(), edited },
        ])?;
        // a step back would bring settings of before
        self.undo.clear();
        self.redo.clear();
        self.persist_linked()
    }

    /// The edit of `asset` was reverted: the provider shows `now`. An open photo starts over.
    pub fn reverted_linked(&mut self, asset: &str, now: EditState) -> Result<()> {
        let (library, mut state) = self.linked_state()?;
        let Some(open) = state.open.get_mut(asset) else { return Ok(()) };
        (open.revision, open.elsewhere, open.saved) = (now.revision, false, String::new());
        state.save(&library)?;
        let id = self.catalog.photos().find(|p| is_open(p) && asset_of(p).as_deref() == Some(asset)).map(|p| p.id);
        id.map_or(Ok(()), |id| self.start_linked(id, None))
    }

    /// Originals that must stay in the cache: those of the open photos.
    pub fn linked_in_use(&self) -> std::collections::HashSet<std::path::PathBuf> {
        self.catalog.photos().filter(|p| is_open(p)).filter_map(|p| p.library_file().map(Into::into)).collect()
    }

    /// Of open photos `ids`, those whose save would replace an edit made by something else.
    pub fn linked_elsewhere(&self, ids: &[PhotoId]) -> Vec<PhotoId> {
        let Ok((_, state)) = self.linked_state() else { return Vec::new() };
        let replaces = |id: &PhotoId| {
            let asset = self.catalog.photo(*id).filter(|p| is_open(p)).and_then(|p| asset_of(p));
            asset.is_some_and(|a| state.open.get(&a).is_none_or(|o| o.elsewhere))
        };
        ids.iter().copied().filter(replaces).collect()
    }

    /// Whether open photo `id` has settings that are not saved with the provider.
    pub fn unsaved_linked(&self, id: PhotoId) -> bool {
        let Some(photo) = self.catalog.photo(id).filter(|p| is_open(p)) else { return false };
        let known = self.linked_state().ok().and_then(|(_, s)| s.open.get(&asset_of(photo)?).cloned());
        let changed = |open: &Open| kept(&photo.develop).is_ok_and(|now| open.saved != mark(&now));
        // (one that was opened and not touched has nothing to lose)
        known.is_none_or(|open| changed(&open)) && (photo.edited.is_some() || !photo.history.is_empty())
    }

    /// Show the provider's picture of open photos again. Their settings go: save first.
    pub fn close_linked(&mut self, ids: &[PhotoId]) -> Result<usize> {
        let (library, mut state) = self.linked_state()?;
        let mut ops = Vec::new();
        let mut closed = 0;
        for photo in ids.iter().filter_map(|id| self.catalog.photo(*id)).filter(|p| is_open(p)) {
            let Some(asset) = asset_of(photo) else { continue };
            let open = state.open.remove(&asset).unwrap_or_default();
            let shown = shown(photo, &library, &asset, &open);
            let id = photo.id;
            ops.extend([
                Op::SetDevelop { id, settings: shown.develop.clone(), label: "Close".into(), edited: None },
                Op::SetHistory { id, history: Vec::new() },
                Op::SetHistoryCursor { id, cursor: None },
                Op::SetSourceWb { id, wb: None, relative: None },
                Op::Relink { id, file_name: shown.file_name.clone(), source: shown.source.clone(), format: None, kind: Some(shown.kind) },
                Op::SetContent {
                    id,
                    width: shown.width,
                    height: shown.height,
                    file_size: shown.file_size,
                    content_hash: shown.content_hash.clone(),
                    preview_only: None,
                    preview_checked: String::new(),
                },
            ]);
            closed += 1;
        }
        self.apply_outside_history(ops)?;
        if closed > 0 {
            // a step back would put settings on a picture that has them already
            self.undo.clear();
            self.redo.clear();
        }
        self.persist_linked()?;
        state.save(&library)?;
        Ok(closed)
    }

    /// Close the open photos that have nothing unsaved, so that their originals can make room.
    pub fn close_saved_linked(&mut self) -> Result<usize> {
        let open: Vec<PhotoId> = self.catalog.photos().filter(|p| is_open(p)).map(|p| p.id).collect();
        let done: Vec<PhotoId> = open.into_iter().filter(|id| !self.unsaved_linked(*id)).collect();
        if done.is_empty() { Ok(0) } else { self.close_linked(&done) }
    }

    /// Set up saving the edits of open photos `ids`. With `replace`, an edit made by something else goes.
    pub fn save_linked(&mut self, ids: &[PhotoId], replace: bool) -> Result<Vec<Save>> {
        let (library, state) = self.linked_state()?;
        let name = name_of(&library);
        let other = |e: String| EngineError::Other(e);
        let options = ExportOptions {
            format: ExportFormat::Jpeg,
            quality: QUALITY,
            metadata: MetadataPolicy::All,
            color_space: lightcraft_pipeline::OutputSpace::DisplayP3,
            hdr: false,
            ..ExportOptions::default()
        };
        let mut saves = Vec::new();
        for id in ids {
            let Some(photo) = self.catalog.photo(*id).cloned() else { continue };
            let Some(asset) = asset_of(&photo).filter(|_| is_open(&photo)) else {
                return Err(other(format!("{} is not open for developing", photo.file_name)));
            };
            let open = state.open.get(&asset);
            if !replace && open.is_none_or(|o| o.elsewhere) {
                return Err(other(format!("{}: {name} has an edit that LightCraft didn't make. Saving would replace it.", photo.file_name)));
            }
            // without its original, the picture would be made from a small stand-in
            if !fetched_path(&library, &photo).is_some_and(|f| f.exists()) {
                return Err(other(format!("{}: its original has to be fetched again first", photo.file_name)));
            }
            let settings = Settings { version: FORMAT.into(), data: kept(&photo.develop)? };
            let export = crate::export::prepare_export(self, *id, &options, 1).map_err(other)?;
            let on = open.filter(|_| !replace).map(|o| o.revision.clone());
            saves.push(Save { asset, file_name: photo.file_name.clone(), export, settings, on });
        }
        Ok(saves)
    }

    /// The edit of `asset` was saved: the provider now shows `state`.
    pub fn saved_linked(&mut self, asset: &str, now: &EditState) -> Result<()> {
        let (library, mut state) = self.linked_state()?;
        let (Some(open), Edited::Here(settings)) = (state.open.get_mut(asset), &now.edited) else { return Ok(()) };
        (open.revision, open.elsewhere, open.saved) = (now.revision.clone(), false, mark(&settings.data));
        state.save(&library)
    }

    fn persist_linked(&mut self) -> Result<()> {
        self.persist_if_dirty();
        self.flush_log()?;
        self.unsaved().map_or(Ok(()), |(_, why)| Err(EngineError::NotSaved(why.to_owned())))
    }
}

/// The record of open `photo` as it is while the provider's picture is shown.
pub(super) fn shown(photo: &Photo, library: &Path, asset: &str, open: &Open) -> Photo {
    let mut p = photo.clone();
    p.source = Source::File { path: original_path(library, asset, &photo.file_name).to_string_lossy().into_owned() };
    p.kind = MediaKind::Image;
    p.develop = Arc::new(DevelopSettings::default());
    (p.width, p.height) = open.size;
    p.content_hash = Some(open.content.clone());
    p
}
