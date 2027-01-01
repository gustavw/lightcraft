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
use serde_json::json;

use super::provider::{EditError, EditState, Edited, Editor, Settings};
use super::state::Open;
use super::{FETCHED, asset_of, fetched_path, linked, name_of, none_open, original_path};
use crate::export::{ExportFormat, ExportOptions, MetadataPolicy, PreparedExport};
use crate::media::ProbeInfo;
use crate::{EngineError, Result, Session};

/// The version of the settings that are kept with an edit.
const FORMAT: &str = "1";
/// JPEG quality of a saved edit.
const QUALITY: u8 = 95;

/// Whether `photo` of a linked library is open for developing.
pub fn is_open(photo: &Photo) -> bool {
    let Source::File { path } = &photo.source else { return false };
    let library = Path::new(path).parent().and_then(Path::parent);
    library.and_then(Path::file_name).is_some_and(|n| n == FETCHED) && asset_of(photo).is_some()
}

/// Settings as they are kept with an edit.
pub(super) fn kept(develop: &DevelopSettings) -> Result<Vec<u8>> {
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

pub(super) fn mark(data: &[u8]) -> String {
    lightcraft_preview::hash_bytes(data).to_string()
}

/// What closing an open photo would show now.
pub enum Closing {
    /// The provider's picture as it was when the photo was opened.
    Same,
    /// Still the picture of before a save or a revert: the provider has not said what it shows now.
    Outdated,
    /// What the provider shows since. The record as it will be.
    New(Box<Photo>),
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
    /// What it builds on is `revision` now: another edit of ours was saved first.
    pub(super) fn builds_on(&mut self, revision: String) {
        self.on = Some(revision);
    }

    /// Render the edit, hand it to the provider and read it back. `Ok` only when it is there.
    pub(super) fn run(self, editor: &dyn Editor, cancel: &AtomicBool) -> std::result::Result<EditState, EditError> {
        let failed = |e: String| EditError::Failed(e);
        if self.settings.data.len() > editor.limit() {
            return Err(EditError::TooLarge);
        }
        // (now as well as when it is saved: rendering takes time)
        let now = editor.state(&self.asset, cancel)?;
        if now.edited == Edited::Here(self.settings.clone()) {
            return Ok(now); // an earlier save did it, though its answer didn't say so
        }
        let on = now.revision;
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
    fn linked_library(&self) -> Result<std::path::PathBuf> {
        linked(self).map(Path::to_path_buf).ok_or_else(none_open)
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
        let library = self.linked_library()?;
        let photo = self.linked_photo(asset).and_then(|id| self.catalog.photo(id)).cloned();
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
            before: None,
            asked_with: None,
        };
        if let Some(develop) = &saved {
            open.saved = mark(&kept(develop)?);
        }
        // What was done before the photo was hidden, and could not be saved then.
        let hidden = self.linked_state().hidden.get(asset).cloned();
        let back = hidden.as_ref().and_then(|h| read(&Settings { version: FORMAT.into(), data: h.settings.clone().into_bytes() }));
        if hidden.as_ref().is_some_and(|h| back.is_some() && h.revision != open.revision) {
            open.elsewhere = true; // another edit came since: the person is asked before it is replaced
        }
        let unsaved = back.is_some().then(|| open.saved.clone());
        // Noted first: a photo that is open without a note can't be saved over what is there.
        self.change_linked_state(|state| state.open.insert(asset.to_owned(), open))?;
        let source = Source::File { path: file.to_string_lossy().into_owned() };
        let (format, kind) = (Some(info.format.clone()), Some(info.kind));
        self.apply_outside_history(vec![Op::Relink { id, file_name: photo.file_name.clone(), source, format, kind }])?;
        let mut ops = Vec::new();
        crate::cmd::convert::reload_ops(&self.catalog, id, info, &mut ops, &mut Vec::new(), [id], |_| true);
        self.apply_outside_history(ops)?;
        self.keep_read_facts(id);
        self.start_linked(id, back.or(saved))?;
        if hidden.is_some() {
            self.change_linked_state(|state| {
                state.hidden.remove(asset);
                if let (Some(open), Some(saved)) = (state.open.get_mut(asset), unsaved) {
                    open.saved = saved;
                }
            })?;
        }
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
        self.forget_develop_steps(id);
        // (what it starts from needn't be saved)
        if let Some((asset, start)) = self.catalog.photo(id).and_then(|p| Some((asset_of(p)?, mark(&kept(&p.develop).ok()?)))) {
            self.change_linked_state(|state| state.open.get_mut(&asset).map(|open| open.saved = start))?;
        }
        self.persist_linked()
    }

    /// Forget the undo steps that change the settings of photo `id`; those of others stay.
    fn forget_develop_steps(&mut self, id: PhotoId) {
        self.undo.retain(|e| !crate::sets_develop(&e.op, id));
        self.redo.retain(|e| !crate::sets_develop(&e.op, id));
    }

    /// The photos that are open for developing.
    pub fn developing_linked(&mut self) -> Vec<PhotoId> {
        let assets: Vec<String> = self.linked_state().open.keys().cloned().collect();
        assets.iter().filter_map(|asset| self.linked_photo(asset)).collect()
    }

    /// The edit of `asset` was reverted: the provider shows `now`. An open photo starts over, unless
    /// it was changed meanwhile: then that is what the person wants now.
    pub fn reverted_linked(&mut self, asset: &str, now: EditState) -> Result<()> {
        let known = self.change_linked_state(|state| {
            let open = state.open.get_mut(asset)?;
            (open.revision, open.elsewhere, open.saved) = (now.revision, false, String::new());
            Some(open.asked_with.take())
        })?;
        let id = known.as_ref().and_then(|_| self.linked_photo(asset));
        let settings = id.and_then(|id| self.catalog.photo(id)).and_then(|p| Some(mark(&kept(&p.develop).ok()?)));
        if known.flatten().is_some_and(|asked| Some(asked) != settings) {
            return Ok(());
        }
        match id.filter(|id| self.catalog.photo(*id).is_some_and(|p| is_open(p))) {
            Some(id) => self.start_linked(id, None),
            None => Ok(()),
        }
    }

    /// The edits of `ids` are about to be saved or reverted: what the provider shows will be another picture.
    pub fn expect_linked(&mut self, ids: &[PhotoId]) -> Result<()> {
        let marked = |id: &PhotoId| {
            let photo = self.catalog.photo(*id)?;
            Some((asset_of(photo)?, mark(&kept(&photo.develop).ok()?)))
        };
        let assets: Vec<(String, String)> = ids.iter().filter_map(marked).collect();
        self.change_linked_state(|state| {
            for (asset, settings) in &assets {
                if let Some(open) = state.open.get_mut(asset) {
                    open.before = Some(open.content.clone());
                    open.asked_with = Some(settings.clone());
                }
            }
        })
    }

    /// What closing open photo `id` would show now.
    pub fn closing_linked(&self, id: PhotoId) -> Closing {
        let Some((library, photo)) = linked(self).zip(self.catalog.photo(id)) else { return Closing::Same };
        let state = self.linked_state();
        let Some((asset, open)) = asset_of(photo).and_then(|a| state.open.get(&a).map(|o| (a, o))) else { return Closing::Same };
        match &open.before {
            None => Closing::Same,
            Some(before) if *before == open.content => Closing::Outdated,
            Some(_) => Closing::New(Box::new(shown(photo, library, &asset, open))),
        }
    }

    /// A save of `asset` found that something else has edited it: from now on a save would replace that. `revision`: that
    /// edit, which is the one the person is asked about.
    pub fn conflict_linked(&mut self, asset: &str, revision: Option<String>) -> Result<()> {
        self.change_linked_state(|state| {
            if let Some(open) = state.open.get_mut(asset) {
                open.elsewhere = true;
                open.revision = revision.unwrap_or_else(|| open.revision.clone());
            }
        })
    }

    /// Originals that must stay in the cache: those of the open photos, and of hidden ones until their edit is saved.
    pub fn linked_in_use(&self) -> std::collections::HashSet<std::path::PathBuf> {
        let open = self.catalog.photos().filter(|p| is_open(p)).filter_map(|p| p.library_file().map(Into::into));
        open.chain(self.linked_state().hidden.values().filter_map(|h| h.original.clone())).collect()
    }

    /// Of open photos `ids`, those whose save would replace an edit made by something else.
    pub fn linked_elsewhere(&self, ids: &[PhotoId]) -> Vec<PhotoId> {
        let state = self.linked_state();
        let replaces = |id: &PhotoId| {
            let asset = self.catalog.photo(*id).filter(|p| is_open(p)).and_then(|p| asset_of(p));
            asset.is_some_and(|a| state.open.get(&a).is_none_or(|o| o.elsewhere))
        };
        ids.iter().copied().filter(replaces).collect()
    }

    /// Whether open photo `id` has settings that are not saved with the provider.
    pub fn unsaved_linked(&self, id: PhotoId) -> bool {
        let Some(photo) = self.catalog.photo(id).filter(|p| is_open(p)) else { return false };
        let state = self.linked_state();
        let known = asset_of(photo).and_then(|asset| state.open.get(&asset));
        let changed = |open: &Open| kept(&photo.develop).is_ok_and(|now| open.saved != mark(&now));
        // (one that was opened and not touched has nothing to lose)
        known.is_none_or(changed) && (photo.edited.is_some() || !photo.history.is_empty())
    }

    /// Show the provider's picture of open photos again. Their settings go: save first.
    pub fn close_linked(&mut self, ids: &[PhotoId]) -> Result<usize> {
        let library = self.linked_library()?;
        let mut open = self.linked_state().open.clone();
        let mut ops = Vec::new();
        let mut closed = 0;
        for photo in ids.iter().filter_map(|id| self.catalog.photo(*id)) {
            let Some(asset) = asset_of(photo) else { continue };
            // (a note is there before the photo is open, and would stay after a crash between the two)
            let known = open.remove(&asset).unwrap_or_default();
            if !is_open(photo) {
                continue;
            }
            let shown = shown(photo, &library, &asset, &known);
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
        // a step back would put settings on a picture that has them already
        for id in ids {
            self.forget_develop_steps(*id);
        }
        self.persist_linked()?;
        self.change_linked_state(|state| state.open = open)?;
        Ok(closed)
    }

    /// Close the open photos that have nothing unsaved, so that their originals can make room.
    pub fn close_saved_linked(&mut self) -> Result<usize> {
        let open: Vec<PhotoId> = self.catalog.photos().filter(|p| is_open(p)).map(|p| p.id).collect();
        let done: Vec<PhotoId> = open.into_iter().filter(|id| !self.unsaved_linked(*id)).collect();
        if done.is_empty() { Ok(0) } else { self.close_linked(&done) }
    }

    /// Set up saving the edits of open photos `ids`. With `replace`, an edit made by something else goes, but not one that
    /// came after the one that is known: nobody has agreed to that.
    pub fn save_linked(&mut self, ids: &[PhotoId], replace: bool) -> Result<Vec<Save>> {
        let library = self.linked_library()?;
        let open_photos = self.linked_state().open.clone();
        let name = name_of(&library);
        let other = |e: String| EngineError::Other(e);
        let mut saves = Vec::new();
        for id in ids {
            let Some(photo) = self.catalog.photo(*id).cloned() else { continue };
            let Some(asset) = asset_of(&photo).filter(|_| is_open(&photo)) else {
                return Err(other(format!("{} is not open for developing", photo.file_name)));
            };
            let open = open_photos.get(&asset);
            if !replace && open.is_none_or(|o| o.elsewhere) {
                return Err(other(format!("{}: {name} has an edit that LightCraft didn't make. Saving would replace it.", photo.file_name)));
            }
            let on = open.filter(|o| !replace || o.elsewhere).map(|o| o.revision.clone());
            saves.push(self.set_up_save(*id, on)?);
        }
        self.expect_linked(ids)?;
        Ok(saves)
    }

    /// Set up saving the edit of open photo `id` over revision `on`.
    pub(super) fn set_up_save(&mut self, id: PhotoId, on: Option<String>) -> Result<Save> {
        let library = self.linked_library()?;
        let other = |e: String| EngineError::Other(e);
        let photo = self.catalog.photo(id).cloned().ok_or_else(|| other("the photo is gone".into()))?;
        let asset = asset_of(&photo).ok_or_else(|| other("not a linked photo".into()))?;
        // without its original, the picture would be made from a small stand-in
        if !fetched_path(&library, &photo).is_some_and(|f| f.exists()) {
            return Err(other(format!("{}: its original has to be fetched again first", photo.file_name)));
        }
        let options = ExportOptions {
            format: ExportFormat::Jpeg,
            quality: QUALITY,
            metadata: MetadataPolicy::All,
            color_space: lightcraft_pipeline::OutputSpace::DisplayP3,
            hdr: false,
            ..ExportOptions::default()
        };
        let settings = Settings { version: FORMAT.into(), data: kept(&photo.develop)? };
        let export = crate::export::prepare_export(self, id, &options, 1).map_err(other)?;
        Ok(Save { asset, file_name: photo.file_name.clone(), export, settings, on })
    }

    /// The edit of `asset` was saved: the provider now shows `state`.
    pub fn saved_linked(&mut self, asset: &str, now: &EditState) -> Result<()> {
        let Edited::Here(settings) = &now.edited else { return Ok(()) };
        self.change_linked_state(|state| {
            if let Some(open) = state.open.get_mut(asset) {
                if open.revision == now.revision {
                    open.before = None; // it was there already
                }
                (open.revision, open.elsewhere, open.saved) = (now.revision.clone(), false, mark(&settings.data));
            }
        })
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
