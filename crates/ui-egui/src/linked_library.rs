//! Linked libraries in the window (docs/photo-provider-design.md): opens one, runs the thread that
//! follows its provider while it is open, and has it make the pictures that are on screen. The work
//! itself is in [`lightcraft_engine::linked`]. Nothing here knows which providers there are.

use lightcraft_engine::linked::journal::PUT_BACK;
use serde_json::Value;

use crate::LightcraftApp;

/// The command that opens a provider's linked library.
pub const OPEN: &str = "linkedLibrary.open";
/// The command that copies originals from the provider.
pub const FETCH: &str = "linkedLibrary.fetchOriginals";
/// The command that deletes those copies.
pub const CLEAR: &str = "linkedLibrary.clearOriginals";
pub const DEVELOP: &str = "linkedLibrary.develop";
pub const SAVE: &str = "linkedLibrary.save";
pub const REVERT: &str = "linkedLibrary.revert";
pub const CLOSE: &str = "linkedLibrary.close";
pub const FAVOURITE: &str = "linkedLibrary.favourite";
/// Opens the list of changes whose earlier values can be put back.
pub const EARLIER: &str = "linkedLibrary.earlierValues";
/// Shows and selects the rejected photos.
pub const REJECTED: &str = "linkedLibrary.reviewRejected";
/// The ordinary command: in a linked library the photos go from their provider, and it always asks.
const DELETE: &str = "photo.delete";
/// Said beside the marks of a photo.
pub const KEPT_HERE: &str = "Flags and color labels are kept in LightCraft only";

/// Whether the Info panel only shows the field `key` (its `photo.setMeta` name): the provider does not take it.
pub fn read_only(app: &LightcraftApp, key: &str) -> bool {
    is_open(app) && (!matches!(key, "caption" | "gps" | "captured") || shared_selected(app) || view_only(app))
}

/// Whether the menus offer `id`, a command of this module.
pub fn offers(app: &LightcraftApp, id: &str) -> bool {
    is_open(app) && (matches!(id, FETCH | CLEAR | REJECTED) || !view_only(app))
}

/// Whether the provider of the open linked library lets nothing be changed.
pub fn view_only(app: &LightcraftApp) -> bool {
    is_open(app) && app.session.linked_lets().is_some_and(|can| can.changes.is_empty() && !can.edits)
}

/// Refuse what ends in an edit at the provider when it keeps none: the work could not be saved.
fn keeps_edits(app: &LightcraftApp) -> Result<(), String> {
    match app.session.linked_lets() {
        Some(can) if !can.edits => Err(view_only_note(app)),
        _ => Ok(()),
    }
}

fn view_only_note(app: &LightcraftApp) -> String {
    crate::i18n::tr_format!("Photos in {name} can only be looked at in this program", name = name(app))
}

/// A choice that is the user's to make before something is lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Question {
    /// Saving would replace an edit made by something else.
    Replace,
    /// Reverting removes the edit at the provider.
    Revert,
    /// Closing loses settings that are not saved.
    Discard,
    /// The photos go from their provider. Only a person can say yes.
    Delete,
    /// Which earlier values go back. `ids` are the changes chosen.
    PutBack,
}

impl Question {
    pub fn title(self) -> &'static str {
        match self {
            Self::Replace => "Replace the Other Edit?",
            Self::Revert => "Revert to Original?",
            Self::Discard => "Close Without Saving?",
            Self::Delete => "Delete Photos?",
            Self::PutBack => "Put Back Earlier Values",
        }
    }
    pub fn yes(self) -> &'static str {
        match self {
            Self::Replace => "Replace",
            Self::Revert => "Revert",
            Self::Discard => "Close Without Saving",
            Self::Delete => "Delete",
            Self::PutBack => "Put Back",
        }
    }
    pub fn text(self, app: &LightcraftApp, photos: usize) -> String {
        let name = name(app);
        match self {
            Self::Replace => {
                crate::i18n::tr_format!("{name} has edits that LightCraft didn't make. Saving replaces them. Photos: {n}", name = name, n = photos)
            }
            Self::Revert => {
                crate::i18n::tr_format!("The edits are removed in {name} and here, and the originals are shown. Photos: {n}", name = name, n = photos)
            }
            Self::PutBack => crate::i18n::tr_format!(
                "Choose the changes to take back in {name}, also from before a restart. What has been changed again since stays as it is.",
                name = name
            ),
            Self::Discard => crate::i18n::tr_format!("Edits not saved to {name} are lost. Photos: {n}", name = name, n = photos),
            Self::Delete => crate::i18n::tr_format!(
                "They are deleted in {name}, and leave every album. To only take them out of an album, use Remove from Album. Photos: {n}",
                name = name,
                n = photos
            ),
        }
    }
    /// The dialog's body.
    pub fn body(self, app: &LightcraftApp, ui: &mut egui::Ui, ids: &mut Vec<u64>) {
        ui.label(self.text(app, ids.len()));
        #[cfg(not(target_arch = "wasm32"))]
        if self == Self::PutBack {
            imp::earlier_rows(app, ui, ids);
        }
    }
    /// Do it, for photos `ids` of the library it was asked in.
    pub fn answer(self, app: &mut LightcraftApp, ids: &[u64], library: u64) -> Result<Value, String> {
        if library != app.session.library_generation() {
            return Ok(Value::Null); // another one opened meanwhile: the question was not about its photos
        }
        match self {
            Self::Replace => app.run(SAVE, serde_json::json!({"ids": ids, "replace": true})),
            Self::Revert => app.run(REVERT, serde_json::json!({"ids": ids, "confirmed": true})),
            Self::Discard => app.run(CLOSE, serde_json::json!({"ids": ids, "discard": true})),
            // (no command does this: a program can only have the question asked)
            Self::Delete => delete_now(app, ids),
            Self::PutBack if ids.is_empty() => Err(crate::i18n::tr("Choose at least one change").into()),
            Self::PutBack => app.run(PUT_BACK, serde_json::json!({"ids": ids})),
        }
    }
}

/// Refuse a program's answer, or its clicks and keys, while the question is one that only a person may answer.
pub fn for_a_person(app: &LightcraftApp) -> Result<(), String> {
    match app.ui.dialog {
        Some(crate::state::Dialog::LinkedLibrary { question: Question::Delete, .. }) => {
            Err("deleting is for a person to confirm, in the window (ui.dialog.cancel closes the question)".into())
        }
        _ => Ok(()),
    }
}

/// Whether a photo that others share is among those selected: it can only be looked at.
fn shared_selected(app: &LightcraftApp) -> bool {
    app.session.selected().iter().chain(&app.session.active()).any(|id| app.session.catalog.photo(*id).is_some_and(|p| p.local))
}

/// What the Info panel says of the fields of the selected photos.
pub fn fields_note(app: &LightcraftApp) -> String {
    if view_only(app) {
        return view_only_note(app);
    }
    let name = name(app);
    if shared_selected(app) {
        return crate::i18n::tr_format!("Shared in {name}: it can only be looked at here", name = name);
    }
    crate::i18n::tr_format!("Of the fields below, only caption, capture time and GPS can be changed in {name} from here", name = name)
}

/// What to say when command `id` changed photos at the provider and answered `answer`: how many, when there are several.
pub fn changed_text(app: &LightcraftApp, id: &str, answer: &Value) -> Option<String> {
    answer.get("sending")?;
    let n = answer["sendingPhotos"].as_u64().unwrap_or(0);
    if id == PUT_BACK {
        let albums = answer["albums"].as_u64().unwrap_or(0);
        return Some(crate::i18n::tr_format!("Earlier values put back. Photos: {n}, albums: {albums}", n = n, albums = albums));
    }
    (n > 1).then(|| crate::i18n::tr_format!("Changed in {name}. Photos: {n}", name = name(app), n = n))
}

/// Run one of this module's commands; `None`: it isn't one.
pub fn run(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match id {
        OPEN => open(app, p),
        FETCH => fetch(app, p),
        CLEAR => clear(app, p),
        DEVELOP => keeps_edits(app).and_then(|()| develop(app, p)),
        SAVE => keeps_edits(app).and_then(|()| save(app, p)),
        REVERT => keeps_edits(app).and_then(|()| revert(app, p)),
        CLOSE => close(app, p),
        FAVOURITE => favourite(app, p),
        EARLIER => earlier(app),
        REJECTED => review_rejected(app),
        DELETE if is_open(app) => delete(app, p),
        _ => return None,
    })
}
/// The File submenu that lists the providers.
pub const MENU: &str = "Browse Another Photo Library";

/// Window commands that are right while a linked library is open: the view, the panels, the app itself. By prefix, or whole.
const ALLOWED: &[&str] = &[
    "app.about",
    "app.artcraft",
    "app.checkForUpdates",
    "app.clearRecentLibraries",
    "app.discord",
    "app.displayProfile",
    "app.feedback",
    "app.github",
    "app.help",
    "app.language.",
    "app.newLibrary",
    "app.openLibrary",
    "app.openLogFolder",
    "app.openSamModelFolder",
    "app.quit",
    "app.recentLibraries",
    "app.reportBug",
    "app.resetShortcuts",
    "app.setShortcut",
    "app.settings",
    "app.shortcuts",
    "app.systemInfo",
    "app.website",
    "app.whatsNew",
    "compare.",
    "dialog.allMetadata",
    "dialog.autoStack",
    "dialog.captureTime",
    "dialog.cull",
    "dialog.newAlbum",
    "folder.",
    "library.selectOnlyActive",
    "map.copyCoordinates",
    "map.filterBar",
    "map.find",
    "map.fit",
    "map.hoverCard",
    "map.legend",
    "map.location.select",
    "map.location.show",
    "map.locationFilter",
    "map.navigator",
    "map.navigatorWidth",
    "map.setView",
    "map.settings",
    "map.show",
    "map.state",
    "map.toolbar",
    "map.zoomIn",
    "map.zoomOut",
    "panel.",
    "photo.labelBlue",
    "photo.labelGreen",
    "photo.labelRed",
    "photo.labelYellow",
    "photo.setReference",
    "photo.showInMap",
    "linkedLibrary.",
    "section.",
    "slideshow.",
    "tool.done",
    "ui.",
    "view.",
];

/// Refuse command `id` while a linked library is open and it has no place there. The engine checks its own commands
/// ([`lightcraft_engine::linked::policy`]); the window's never reach it, and an export would write the
/// small picture that stands in for the original.
pub fn check(app: &LightcraftApp, id: &str) -> Result<(), String> {
    let allowed = || ALLOWED.iter().any(|a| if a.ends_with('.') { id.starts_with(a) } else { id == *a });
    use lightcraft_engine::linked::{edit, policy};
    if app.session.linked_only {
        // (nor another library, which may be an installed LightCraft's)
        if matches!(id, "app.openLibrary" | "app.newLibrary") || !(is_open(app) || policy::allows(id) || allowed()) {
            return Err(crate::i18n::tr(policy::LINKED_ONLY).into());
        }
    }
    if !is_open(app) || policy::allows(id) || policy::sends(id) || id == DELETE || allowed() {
        return Ok(());
    }
    if policy::develops(id) || id.starts_with("tool.") {
        // (the engine looks at the photos its own commands are for)
        let open = || app.session.active().and_then(|id| app.session.catalog.photo(id)).is_some_and(|p| edit::is_open(p));
        if lightcraft_engine::find_command(id).is_some() || open() {
            return Ok(());
        }
        return Err(crate::i18n::tr("Choose Photo > Develop Original first: what is shown is a finished picture").into());
    }
    if matches!(id, "photo.restore" | "photo.deletePermanently") {
        return Err(crate::i18n::tr_format!(
            "Use Recently Deleted in {name} to recover photos or delete them for good. A recovered photo comes back here too.",
            name = name(app)
        ));
    }
    Err(crate::i18n::tr_format!("Not available for photos in {name} yet. Nothing was changed.", name = name(app)))
}

/// Said of a photo whose original is not on this computer.
pub const IN_CLOUD: &str = "Original only online";

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub struct State;

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::{LightcraftApp, Value};

    pub fn providers(_: &LightcraftApp) -> &[(String, String)] {
        &[]
    }
    pub fn name(_: &LightcraftApp) -> String {
        String::new()
    }
    pub fn is_open(_: &LightcraftApp) -> bool {
        false
    }
    pub fn open(_: &mut LightcraftApp, _: &Value) -> Result<Value, String> {
        Err("linked libraries are not available in the browser".into())
    }
    pub fn fetch(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        open(app, p)
    }
    pub fn clear(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        open(app, p)
    }
    pub fn develop(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        open(app, p)
    }
    pub fn save(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        open(app, p)
    }
    pub fn revert(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        open(app, p)
    }
    pub fn close(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        open(app, p)
    }
    pub fn favourite(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        open(app, p)
    }
    pub fn delete(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        open(app, p)
    }
    pub fn earlier(app: &mut LightcraftApp) -> Result<Value, String> {
        open(app, &Value::Null)
    }
    pub fn review_rejected(app: &mut LightcraftApp) -> Result<Value, String> {
        open(app, &Value::Null)
    }
    pub fn delete_now(app: &mut LightcraftApp, _: &[u64]) -> Result<Value, String> {
        open(app, &Value::Null)
    }
    pub fn tick(_: &mut LightcraftApp, _: &egui::Context) {}
    pub fn read_only_album(_: &LightcraftApp, _: lightcraft_catalog::AlbumId) -> bool {
        false
    }
    pub fn only_in_cloud(_: &LightcraftApp, _: &lightcraft_catalog::Photo) -> bool {
        false
    }
    pub fn original_note(_: &LightcraftApp, _: &lightcraft_catalog::Photo) -> Option<String> {
        None
    }
    pub fn waits_for_picture(_: &mut LightcraftApp, _: lightcraft_catalog::PhotoId) -> bool {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use imp::State;
use imp::delete_now;
pub use imp::{
    clear, close, delete, develop, earlier, favourite, fetch, is_open, name, only_in_cloud, open, original_note, providers, read_only_album, revert,
    review_rejected, save, tick, waits_for_picture,
};

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use lightcraft_catalog::{AlbumId, Photo, PhotoId};
    use lightcraft_engine::activity::{Cancel, TaskGuard, Unit};
    use lightcraft_engine::linked::cache::{DEFAULT_LIMIT, Fetch, Fetched, Job};
    use lightcraft_engine::linked::edit;
    use lightcraft_engine::linked::provider::Ability;
    use lightcraft_engine::linked::send::{Changed, Next};
    use lightcraft_engine::linked::sync::State as Followed;
    use lightcraft_engine::linked::worker::{Event, Live, Wanted};
    use lightcraft_engine::linked::{asset_of, dir_for, fetched_dir, fetched_path, linked, name_of, provider_of, stand_in_made, stand_in_path};
    use lightcraft_engine::smart;
    use serde_json::json;

    use super::{LightcraftApp, Question, Value};
    use crate::render::Slot;

    /// When a picture that failed is asked for again: the computer may be online by then.
    const RETRY: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 1 } else { 30 });

    /// How long changes wait before an activity row says so.
    const SHOWN_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Picture {
        Asked,
        Made,
        /// Not to be had now; the grid shows its ordinary mark, and it is asked for again after [`RETRY`].
        Failed(std::time::Instant),
    }

    /// Where a photo's original is.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Place {
        /// Asked, or not known.
        Unknown,
        Here,
        Cloud,
        /// A copy is in the cache.
        Fetched,
    }

    /// What the thread for originals is doing.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Doing {
        Fetch,
        Develop,
        Save,
        Revert,
        Clear,
        Delete,
    }

    #[derive(Default)]
    pub struct State {
        /// Identifier and name of the providers that can be used here, asked once.
        usable: std::cell::OnceCell<Vec<(String, String)>>,
        /// The library ([`lightcraft_engine::Session::library_generation`]) the rest is about, and the name of its
        /// provider when it is a linked library.
        library: Option<(u64, Option<String>)>,
        live: Option<Live>,
        /// The activity row, until the catalog follows the provider.
        syncing: Option<TaskGuard>,
        /// The job of the thread for originals, its activity row, and what stops it.
        originals: Option<(Doing, TaskGuard, Arc<AtomicBool>)>,
        /// Since when changes have waited for the provider, and their activity row once that is long.
        sending: Option<(std::time::Instant, Option<TaskGuard>)>,
        /// The albums that only the provider changes, as of the last step of a sync.
        read_only: std::collections::HashSet<AlbumId>,
        pictures: HashMap<PathBuf, (PhotoId, Picture)>,
        /// A culling command that waits for pictures.
        pub(crate) culling: Option<crate::linked_cull::Waiting>,
        /// The rows of [`Question::PutBack`], as they were when it was asked.
        earlier: Vec<(u64, String)>,
        /// By asset, of the photos shown so far.
        places: std::cell::RefCell<HashMap<String, Place>>,
    }

    impl State {
        /// Stop following the provider, and a fetch with it.
        fn stop(&mut self) {
            if let Some((_, _, cancel)) = self.originals.take() {
                cancel.store(true, Ordering::Relaxed);
            }
            (self.live, self.syncing, self.sending) = (None, None, None);
        }
    }

    /// Identifier and name of each provider that can be used in this program.
    pub fn providers(app: &LightcraftApp) -> &[(String, String)] {
        let usable = || app.session.providers.iter().filter(|p| p.available().is_ok()).map(|p| p.info()).map(|i| (i.id, i.name)).collect();
        app.linked_library.usable.get_or_init(usable)
    }

    /// What is known of the open library, once [`tick`] has seen it.
    fn seen(app: &LightcraftApp) -> Option<&Option<String>> {
        app.linked_library.library.as_ref().filter(|(library, _)| *library == app.session.library_generation()).map(|(_, name)| name)
    }

    /// Whether a linked library is open.
    pub fn is_open(app: &LightcraftApp) -> bool {
        // (asked every frame: the answer is kept until another library opens)
        seen(app).map_or_else(|| linked(&app.session).is_some(), Option::is_some)
    }

    /// Whether only the provider changes the album or folder.
    pub fn read_only_album(app: &LightcraftApp, id: AlbumId) -> bool {
        is_open(app) && app.linked_library.read_only.contains(&id)
    }

    /// What to call the provider of the open linked library.
    pub fn name(app: &LightcraftApp) -> String {
        seen(app).cloned().flatten().or_else(|| linked(&app.session).map(name_of)).unwrap_or_default()
    }

    /// `linkedLibrary.open {provider?}`: open a provider's linked library, made when it isn't there. `provider` may be
    /// left out when there is one.
    pub fn open(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let all = &app.session.providers;
        let known = all.iter().map(|p| p.info().id).collect::<Vec<_>>().join(", ");
        let provider = match (p.get("provider").and_then(Value::as_str), &all[..]) {
            (_, []) => return Err("no other photo library can be browsed in this program".into()),
            (Some(id), _) => all.iter().find(|p| p.info().id == id).ok_or_else(|| format!("no provider `{id}` ({known})"))?,
            (None, [only]) => only,
            (None, _) => return Err(format!("`provider` is required ({known})")),
        };
        provider.available()?;
        let info = provider.info();
        if linked(&app.session).and_then(|dir| provider_of(&app.session, dir)).is_some_and(|open| open.info().id == info.id) {
            app.linked_library.library = None; // follow again, after a refusal
            return Ok(Value::Null);
        }
        let dir = dir_for(&info).ok_or("there is no Pictures folder to keep the library in")?;
        crate::panels::settings::open_library(app, &json!({"path": dir.to_string_lossy()}))
    }

    /// `linkedLibrary.fetchOriginals {ids?}`: copy originals from the provider, over the network where they are only there.
    pub fn fetch(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let ids = app.session.targets(p).map_err(|e| e.to_string())?;
        let count = originals(app, &ids, false)?;
        if count == 0 {
            return Err("select the photos whose originals to fetch".into());
        }
        Ok(json!({"started": count}))
    }

    /// Fetch the originals of `ids`, to `develop` them or to read them. How many.
    fn originals(app: &mut LightcraftApp, ids: &[PhotoId], develop: bool) -> Result<usize, String> {
        let library = linked(&app.session).ok_or("no linked library is open")?.to_path_buf();
        let photos = ids.iter().filter_map(|id| app.session.catalog.photo(*id));
        // (a shared one can be fetched, but there is nowhere to save an edit of it)
        let photos = photos.filter(|p| !develop || !(p.local || p.is_video() || p.deleted || edit::is_open(p)));
        let wanted: Vec<Wanted> = photos.filter_map(|p| Some(Wanted { asset: asset_of(p)?, file: fetched_path(&library, p)? })).collect();
        let count = wanted.len();
        if count > 0 {
            let limit = Followed::load(&library).originals_limit.unwrap_or(DEFAULT_LIMIT);
            ask(app, wanted, limit, develop)?;
        }
        Ok(count)
    }

    /// `linkedLibrary.develop {ids?}`: fetch originals and open the photos for developing, with the settings of an edit
    /// that LightCraft saved. Nothing changes at the provider.
    pub fn develop(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let ids = app.session.targets(p).map_err(|e| e.to_string())?;
        match originals(app, &ids, true)? {
            0 if super::shared_selected(app) => Err(super::fields_note(app)),
            0 => Err(crate::i18n::tr("Select photos that are not open for developing already").into()),
            count => Ok(json!({"started": count})),
        }
    }

    fn opened(app: &LightcraftApp, p: &Value) -> Result<Vec<PhotoId>, String> {
        let ids = app.session.open_linked(p).map_err(|e| e.to_string())?;
        if ids.is_empty() { Err(crate::i18n::tr("Select photos that are open for developing").into()) } else { Ok(ids) }
    }

    fn question(app: &mut LightcraftApp, question: Question, ids: &[PhotoId]) -> Result<Value, String> {
        let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
        let library = app.session.library_generation();
        app.ui.dialog = Some(crate::state::Dialog::LinkedLibrary { question, ids: ids.clone(), library });
        Ok(json!({"asks": question, "ids": ids}))
    }

    fn flag(p: &Value, key: &str) -> bool {
        p.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    /// `linkedLibrary.save {ids?, replace?}`: save the edits of open photos to the provider. Asks first when that would
    /// replace an edit made by something else, unless `replace`.
    pub fn save(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let ids = opened(app, p)?;
        let theirs = if flag(p, "replace") { Vec::new() } else { app.session.linked_elsewhere(&ids) };
        if !theirs.is_empty() {
            return question(app, Question::Replace, &theirs);
        }
        idle(app)?;
        let saves = app.session.save_linked(&ids, flag(p, "replace")).map_err(|e| e.to_string())?;
        let title = crate::i18n::tr_format!("Saving to {name}", name = name(app));
        start(app, &title, Doing::Save, |cancel| Job::Save(saves, cancel))?;
        Ok(json!({"started": ids.len()}))
    }

    /// `linkedLibrary.revert {ids?, confirmed?}`: remove the edits at the provider, so that it shows the originals.
    /// Asks first, unless `confirmed`.
    pub fn revert(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let ids = app.session.targets(p).map_err(|e| e.to_string())?;
        let photos = ids.iter().filter_map(|id| app.session.catalog.photo(*id)).filter(|p| !p.is_video() && !p.deleted);
        let photos: Vec<_> = photos.filter_map(|p| Some((p.id, (asset_of(p)?, p.file_name.clone())))).collect();
        if !is_open(app) || photos.is_empty() {
            return Err(crate::i18n::tr("Select the photos to revert").into());
        }
        let (ids, photos): (Vec<_>, Vec<_>) = photos.into_iter().unzip();
        if !flag(p, "confirmed") {
            return question(app, Question::Revert, &ids);
        }
        let title = crate::i18n::tr_format!("Reverting in {name}", name = name(app));
        start(app, &title, Doing::Revert, |cancel| Job::Revert(photos, cancel))?;
        Ok(json!({"started": ids.len()}))
    }

    /// `linkedLibrary.close {ids?, discard?}`: show the provider's picture of open photos again. Asks first when settings
    /// that are not saved would be lost, unless `discard`.
    pub fn close(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let ids = opened(app, p)?;
        idle(app)?; // (a save under way is for the photos as they are)
        if !flag(p, "discard") && ids.iter().any(|id| app.session.unsaved_linked(*id)) {
            return question(app, Question::Discard, &ids);
        }
        let closed = app.session.close_linked(&ids).map_err(|e| e.to_string())?;
        Ok(json!({"closed": closed}))
    }

    /// `photo.delete {ids?}` in a linked library: ask whether to delete the photos at the provider. Always asks.
    pub fn delete(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let ids = app.session.targets(p).map_err(|e| e.to_string())?;
        let there = |id: &PhotoId| app.session.catalog.photo(*id).is_some_and(|p| !p.deleted && asset_of(p).is_some());
        let ids: Vec<PhotoId> = ids.into_iter().filter(there).collect();
        if ids.iter().any(|id| app.session.catalog.photo(*id).is_some_and(|p| p.local)) {
            return Err(crate::i18n::tr(lightcraft_engine::linked::policy::SHARED).into());
        }
        if ids.is_empty() {
            return Err(crate::i18n::tr("Select the photos to delete").into());
        }
        if !app.session.linked_can(Ability::Delete) {
            return Err(crate::i18n::tr_format!("Photos in {name} can't be deleted from here now", name = name(app)));
        }
        idle(app)?;
        question(app, Question::Delete, &ids)
    }

    /// The person said yes.
    pub(super) fn delete_now(app: &mut LightcraftApp, ids: &[u64]) -> Result<Value, String> {
        let assets: Vec<String> = ids.iter().filter_map(|id| asset_of(app.session.catalog.photo(PhotoId(*id))?)).collect();
        let title = crate::i18n::tr_format!("Deleting in {name}", name = name(app));
        start(app, &title, Doing::Delete, |_| Job::Delete(assets))?;
        Ok(json!({"started": ids.len()}))
    }

    /// `linkedLibrary.favourite {ids?, on?}`: mark photos as favourites at the provider, or not. Without `on`, off when
    /// all of them are. The star rating stays.
    pub fn favourite(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let ids = app.session.targets(p).map_err(|e| e.to_string())?;
        let album = app.session.linked_favourites().filter(|_| app.session.linked_can(Ability::Favourite));
        let album = album.ok_or_else(|| crate::i18n::tr_format!("Favorites in {name} can't be changed now", name = name(app)))?;
        if ids.iter().any(|id| app.session.catalog.photo(*id).is_some_and(|p| p.local)) {
            return Err(crate::i18n::tr(lightcraft_engine::linked::policy::SHARED).into());
        }
        let held = |id| app.session.catalog.album(album).is_some_and(|a| a.photos.contains(id));
        let on = p.get("on").and_then(Value::as_bool).unwrap_or_else(|| !ids.iter().all(held));
        let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
        app.run(if on { "album.addPhotos" } else { "album.removePhotos" }, json!({"id": album.0, "ids": ids}))?;
        Ok(json!({"favourite": on}))
    }

    /// `linkedLibrary.clearOriginals {limit?}`: delete the copies. With `limit` (bytes) keep the latest used within it,
    /// now and from here on. Nothing changes at the provider.
    pub fn clear(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
        let library = linked(&app.session).ok_or("no linked library is open")?.to_path_buf();
        let limit = match p.get("limit") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_u64().ok_or("`limit` is a number of bytes")?),
        };
        ask(app, Vec::new(), limit.unwrap_or(0), false)?;
        if limit.is_some() {
            let mut state = Followed::load(&library);
            state.originals_limit = limit;
            state.save(&library).map_err(|e| e.to_string())?;
        }
        Ok(json!({"started": true}))
    }

    /// `linkedLibrary.earlierValues`: ask which changes to put back.
    pub fn earlier(app: &mut LightcraftApp) -> Result<Value, String> {
        let answer = app.session.execute("linkedLibrary.changes", &json!({})).map_err(|e| e.to_string())?;
        let row = |c: &Value| {
            let names: Vec<&str> = c["names"].as_array()?.iter().filter_map(Value::as_str).collect();
            let count = c["photos"].as_u64()? + c["albums"].as_u64()?;
            let more = count.saturating_sub(names.len() as u64);
            let more = if more > 0 { format!(" +{more}") } else { String::new() };
            let at = c["at"].as_str()?.replace('T', " ");
            // (what happens to the values tells two changes of one photo apart)
            let values = c["values"].as_str().map(|v| format!(" · {v}")).unwrap_or_default();
            Some((c["id"].as_u64()?, format!("{at} · {} · {}{more}{values}", crate::i18n::tr(c["title"].as_str()?), names.join(", "))))
        };
        let rows: Vec<_> = answer["changes"].as_array().into_iter().flatten().filter_map(row).collect();
        if rows.is_empty() {
            return Err(crate::i18n::tr("There are no earlier values to put back").into());
        }
        let count = rows.len();
        app.linked_library.earlier = rows;
        let library = app.session.library_generation();
        app.ui.dialog = Some(crate::state::Dialog::LinkedLibrary { question: Question::PutBack, ids: Vec::new(), library });
        Ok(json!({"changes": count}))
    }

    pub(super) fn earlier_rows(app: &LightcraftApp, ui: &mut egui::Ui, chosen: &mut Vec<u64>) {
        use craft::ui::choice::Checkbox;
        use craft::ui::contract::{Bind, Props as _, Show as _};
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for (id, text) in &app.linked_library.earlier {
                let mut on = chosen.contains(id);
                let shown = Checkbox::new(Bind::bound(&mut on)).id_salt(("earlier", id)).label(text.clone()).show(ui);
                crate::widgets::register_response(format!("check:earlier:{id}"), shown.response.rect, &shown.response);
                chosen.retain(|c| c != id);
                if on {
                    chosen.push(*id);
                }
            }
        });
    }

    /// `linkedLibrary.reviewRejected`: show the rejected photos and select them. Deleting them is a step of its own, which
    /// asks.
    pub fn review_rejected(app: &mut LightcraftApp) -> Result<Value, String> {
        let rejected = |p: &&Arc<Photo>| p.flag == lightcraft_catalog::Flag::Reject && p.in_library();
        let count = app.session.catalog.photos().filter(rejected).count();
        let all_shown = |app: &mut LightcraftApp| app.session.visible().len() >= count;
        if count == 0 {
            return Err(crate::i18n::tr("No photos are rejected").into());
        }
        app.run("library.source", json!({"kind": "all"}))?;
        app.run("library.clearFilter", json!({}))?;
        app.run("library.filter", json!({"flag": "reject"}))?;
        // (a closed stack shows one of those it holds)
        if !all_shown(app) {
            app.run("stack.expandAll", json!({}))?;
        }
        app.run("library.selectAll", json!({}))?;
        app.ui.view = app.ui.grid();
        Ok(json!({"photos": app.session.selection.ids.len()}))
    }

    const NOT_FOLLOWED: &str = "the photos can't be reached; choose the library again in File > Browse Another Photo Library";

    fn idle(app: &LightcraftApp) -> Result<(), String> {
        if app.linked_library.originals.is_some() {
            return Err(crate::i18n::tr("Wait until the originals being fetched, saved or cleared are done").into());
        }
        Ok(())
    }

    /// Fetch originals, or only bring those there are within `limit`.
    fn ask(app: &mut LightcraftApp, wanted: Vec<Wanted>, limit: u64, develop: bool) -> Result<(), String> {
        let dir = fetched_dir(linked(&app.session).ok_or("no linked library is open")?);
        let probe = lightcraft_engine::cmd::reload::file_probe(&app.session).ok_or("files can't be read here")?;
        let keep = app.session.linked_in_use();
        let (doing, title) = match (wanted.is_empty(), develop) {
            (true, _) => (Doing::Clear, crate::i18n::tr("Clearing originals")),
            (_, true) => (Doing::Develop, crate::i18n::tr("Fetching originals")),
            _ => (Doing::Fetch, crate::i18n::tr("Fetching originals")),
        };
        start(app, title, doing, |cancel| Job::Fetch(Fetch { wanted, cancel, limit, dir, probe, keep, develop }))
    }

    /// Hand the thread for originals its next job, one at a time.
    fn start(app: &mut LightcraftApp, title: &str, doing: Doing, job: impl FnOnce(Arc<AtomicBool>) -> Job) -> Result<(), String> {
        idle(app)?;
        let live = app.linked_library.live.as_ref().ok_or(NOT_FOLLOWED)?;
        let cancel = Arc::new(AtomicBool::new(false));
        if !live.run(job(cancel.clone())) {
            return Err(NOT_FOLLOWED.into());
        }
        let row = app.session.activity.start("linkedOriginals", title, Cancel::Flag(cancel.clone()));
        row.set_unit(Unit::Percent);
        app.linked_library.originals = Some((doing, row, cancel));
        Ok(())
    }

    /// Say how a job for originals went.
    fn fetched(app: &mut LightcraftApp, ctx: &egui::Context, done: &Fetched) {
        let Some((job, ..)) = app.linked_library.originals.take() else { return };
        if !done.conflicts.is_empty() {
            let conflict = |p: &&Arc<Photo>| asset_of(p).is_some_and(|a| done.conflicts.contains(&a));
            let ids: Vec<PhotoId> = app.session.catalog.photos().filter(conflict).map(|p| p.id).collect();
            if app.ui.dialog.is_none() {
                let _ = question(app, Question::Replace, &ids);
            } else {
                // (never in the place of what the user is answering)
                app.toast_error(
                    ctx,
                    crate::i18n::tr_format!("Not saved, as {name} has other edits: {n}. Save again to choose", name = name(app), n = ids.len()),
                );
            }
        }
        let size = crate::panels::notices::size_words(done.cached);
        if let Some((name, why)) = done.failed.first() {
            log::warn!("linked library: not done: {:?}", done.failed);
            let n = done.failed.len();
            let text = match job {
                Doing::Save => crate::i18n::tr_format!("Not saved: {n}. {name}: {why}", n = n, name = name, why = why),
                Doing::Delete => crate::i18n::tr_format!("Deleting in {name}: {why}", name = super::name(app), why = why),
                Doing::Revert => crate::i18n::tr_format!("Not reverted: {n}. {name}: {why}", n = n, name = name, why = why),
                _ => crate::i18n::tr_format!("Originals not fetched: {n}. {name}: {why}", n = n, name = name, why = why),
            };
            app.toast_error(ctx, text);
        } else if job == Doing::Save {
            if done.fetched > 0 || done.cancelled {
                app.toast(ctx, crate::i18n::tr_format!("Saved to {name}: {n}", name = name(app), n = done.fetched));
            }
        } else if job == Doing::Revert {
            app.toast(ctx, crate::i18n::tr_format!("Reverted in {name}: {n}", name = name(app), n = done.fetched));
        } else if job == Doing::Delete {
            app.toast(
                ctx,
                crate::i18n::tr_format!(
                    "Deleted in {name}: {n}. Undo doesn't bring them back: recover them there",
                    name = name(app),
                    n = done.fetched
                ),
            );
        } else if job == Doing::Develop && !done.cancelled {
            // (what was said of a photo as it was opened stays)
        } else if job == Doing::Clear {
            app.toast(ctx, crate::i18n::tr_format!("Fetched originals now take {size}", size = size));
        } else if done.cancelled {
            app.toast(ctx, crate::i18n::tr_format!("Stopped. Originals fetched: {n}", n = done.fetched));
        } else {
            app.toast(ctx, crate::i18n::tr_format!("Originals fetched: {n}. They take {size}", n = done.fetched, size = size));
        }
    }

    /// Every frame: start or stop following the provider with the library, and apply what came.
    pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
        let library = app.session.library_generation();
        if app.linked_library.library.as_ref().is_none_or(|(l, _)| *l != library) {
            let dir = linked(&app.session).map(std::path::Path::to_path_buf);
            let live = &mut app.linked_library;
            live.stop();
            live.pictures.clear();
            live.culling = None;
            live.places.borrow_mut().clear();
            live.library = Some((library, dir.as_deref().map(name_of)));
            app.session.stop_linked_changes();
            app.linked_library.read_only = app.session.linked_read_only();
            if let Some(dir) = dir
                && let Err(e) = follow(app, ctx, &dir)
            {
                app.toast_error(ctx, e);
            }
        }
        // photos dropped before a library was open wait for one that takes them: not this one
        if is_open(app)
            && !app.waiting_import.files.is_empty()
            && let Err(e) = super::check(app, "library.import")
        {
            app.waiting_import = Default::default();
            app.toast_error(ctx, e);
        }
        retry(app);
        crate::linked_cull::tick(app, ctx);
        // a few events a frame: a large library arrives in many steps
        for _ in 0..8 {
            let Some(event) = app.linked_library.live.as_ref().and_then(Live::poll) else { return send(app, ctx) };
            apply(app, ctx, event);
        }
        ctx.request_repaint();
    }

    /// Hand the provider the next change made here.
    fn send(app: &mut LightcraftApp, ctx: &egui::Context) {
        let Some(live) = &app.linked_library.live else { return };
        match app.session.next_linked_change() {
            Some(Next::Send(change)) => live.change(change),
            Some(Next::Read(assets)) => live.read(assets),
            None => {}
        }
        if app.session.linked_waiting() == 0 {
            app.linked_library.sending = None;
            return;
        }
        let title = crate::i18n::tr_format!("Updating {name}", name = name(app));
        let (since, row) = app.linked_library.sending.get_or_insert_with(|| (std::time::Instant::now(), None));
        if row.is_none() {
            // most are made at once; one that takes long is many photos, or a question the person hasn't answered
            match SHOWN_AFTER.checked_sub(since.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                None => *row = Some(app.session.activity.start("linkedChanges", &title, Cancel::No)),
            }
        }
    }

    /// Say what the provider refused; it is read from there again.
    fn refused(app: &mut LightcraftApp, ctx: &egui::Context, done: &Changed) {
        let text = match (&done.refused, done.failed.first()) {
            (Some(why), _) => crate::i18n::tr_format!("Not changed in {name}: {why}", name = name(app), why = why),
            (_, Some((asset, why))) => {
                log::warn!("linked library: not changed: {:?}", done.failed);
                let photo = app.session.catalog.photos().find(|p| asset_of(p).as_ref() == Some(asset));
                let photo = photo.map(|p| p.file_name.clone()).unwrap_or_default();
                crate::i18n::tr_format!("Photos not changed: {n}. {name}: {why}", n = done.failed.len(), name = photo, why = why)
            }
            _ => return,
        };
        app.toast_error(ctx, text);
    }

    /// Forget pictures that failed a while ago; those on screen are then asked for again.
    fn retry(app: &mut LightcraftApp) {
        let mut again = Vec::new();
        app.linked_library.pictures.retain(|_, (id, picture)| {
            let due = matches!(picture, Picture::Failed(at) if at.elapsed() >= RETRY);
            if due {
                again.push(*id);
            }
            !due
        });
        for id in again {
            app.renderer.forgive_thumb(id);
        }
    }

    fn follow(app: &mut LightcraftApp, ctx: &egui::Context, dir: &std::path::Path) -> Result<(), String> {
        let Some(provider) = provider_of(&app.session, dir) else {
            return Err(crate::i18n::tr_format!("Photos from {name} can't be followed in this program", name = name(app)));
        };
        // photos left open with nothing unsaved needn't keep their originals
        app.session.close_saved_linked().map_err(|e| e.to_string())?;
        let state = Followed::note(dir, &provider.info()).map_err(|e| e.to_string())?;
        let ctx = ctx.clone();
        let live = Live::start(provider, state.token, smart::dir(dir), move || ctx.request_repaint_of(egui::ViewportId::ROOT));
        app.linked_library.live = Some(live.map_err(|e| e.to_string())?);
        let row = crate::i18n::tr_format!("Reading {name}", name = name(app));
        app.linked_library.syncing = Some(app.session.activity.start("linkedLibrary", &row, Cancel::No));
        Ok(())
    }

    fn apply(app: &mut LightcraftApp, ctx: &egui::Context, event: Event) {
        match event {
            Event::Refused(why) => {
                app.linked_library.stop();
                app.session.stop_linked_changes();
                let text = crate::i18n::tr_format!("{name} can't be shown: {why}", name = name(app), why = why);
                app.toast_error(ctx, text);
            }
            Event::Trouble(why) => {
                app.linked_library.syncing = None;
                let text = crate::i18n::tr_format!("{name} can't be reached, and is asked again: {why}", name = name(app), why = why);
                app.toast_error(ctx, text);
            }
            Event::Sync(batch) => {
                let albums = batch.albums.is_some();
                let applied = app.session.apply_linked(*batch);
                if albums {
                    app.linked_library.read_only = app.session.linked_read_only();
                }
                if let Err(e) = applied {
                    // the token was not kept: the next start finds what is missing
                    app.linked_library.stop();
                    app.session.stop_linked_changes();
                    app.toast_error(ctx, e.to_string());
                }
            }
            Event::Opened(can) => app.session.start_linked_changes(can),
            Event::Changed(done) => {
                refused(app, ctx, &done);
                if let Err(e) = app.session.answered_linked_change(&done) {
                    app.toast_error(ctx, e.to_string());
                }
            }
            Event::UpToDate => app.linked_library.syncing = None,
            Event::Fetching { at, total } => {
                if let Some((_, row, _)) = &app.linked_library.originals {
                    row.progress((at * 100.0 / total.max(1) as f64) as u64, 100);
                }
            }
            Event::Place(asset, here) => {
                let place = here.map_or(Place::Unknown, |here| if here { Place::Here } else { Place::Cloud });
                // (an answer that comes after the original did is out of date)
                if let Some(known) = app.linked_library.places.borrow_mut().get_mut(&asset).filter(|p| **p == Place::Unknown) {
                    *known = place;
                }
            }
            Event::Original(asset, info) => {
                app.linked_library.places.borrow_mut().insert(asset.clone(), Place::Fetched);
                if let Err(e) = app.session.apply_linked_original(&asset, *info) {
                    // stop there: a count of what was fetched must not take this message's place
                    if let Some((_, _, cancel)) = app.linked_library.originals.take() {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    app.toast_error(ctx, e.to_string());
                }
            }
            Event::Develop(asset, info, edit) => {
                app.linked_library.places.borrow_mut().insert(asset.clone(), Place::Fetched);
                match app.session.develop_linked(&asset, &info, edit) {
                    Ok(false) => app.toast(ctx, crate::i18n::tr("Open for developing. Save from the Photo menu")),
                    Ok(true) => {
                        let text =
                            crate::i18n::tr_format!("Its edit in {name} was made by another program: you start from the original", name = name(app));
                        app.toast(ctx, text);
                    }
                    Err(e) => app.toast_error(ctx, e.to_string()),
                }
            }
            Event::Saved(asset, now) => {
                if let Err(e) = app.session.saved_linked(&asset, &now) {
                    app.toast_error(ctx, e.to_string());
                }
            }
            Event::Reverted(asset, now) => {
                if let Err(e) = app.session.reverted_linked(&asset, now) {
                    app.toast_error(ctx, e.to_string());
                }
            }
            // made again when they are shown
            Event::Trimmed => app.linked_library.pictures.retain(|_, (_, picture)| *picture != Picture::Made),
            Event::Fetched(done) => {
                // copies came, or went to make room: looked for again when shown
                app.linked_library.places.borrow_mut().clear();
                fetched(app, ctx, &done);
            }
            Event::StandIn(wanted, made) => {
                let Some((id, picture)) = app.linked_library.pictures.get_mut(&wanted.file) else { return };
                let id = *id;
                if app.session.catalog.photo(id).is_none() {
                    // hidden by its owner meanwhile: nothing of it is kept
                    let _ = std::fs::remove_file(&wanted.file);
                    app.linked_library.pictures.remove(&wanted.file);
                    return;
                }
                match made {
                    Ok(()) => {
                        *picture = Picture::Made;
                        stand_in_made(&app.session, &wanted.file);
                        app.renderer.retry_thumb(id);
                        if app.session.active() == Some(id) {
                            app.renderer.forget(Slot::Main);
                            app.renderer.forget(Slot::Preview);
                        }
                    }
                    Err(e) => {
                        *picture = Picture::Failed(std::time::Instant::now());
                        ctx.request_repaint_after(RETRY);
                        log::warn!("linked library: a picture could not be made: {e}");
                    }
                }
            }
        }
    }

    /// Where the original of `photo` is; asked the first time. `None`: not a photo of a linked library.
    fn place(app: &LightcraftApp, photo: &Photo) -> Option<Place> {
        if !is_open(app) {
            return None;
        }
        let asset = asset_of(photo)?;
        let mut places = app.linked_library.places.borrow_mut();
        if let Some(place) = places.get(&asset) {
            return Some(*place);
        }
        let place = if fetched_path(linked(&app.session)?, photo)?.exists() {
            Place::Fetched
        } else {
            // (without the thread it is asked again once there is one)
            app.linked_library.live.as_ref()?.locate(asset.clone());
            Place::Unknown
        };
        places.insert(asset, place);
        Some(place)
    }

    /// Whether the original of `photo` is only online, and not fetched either.
    pub fn only_in_cloud(app: &LightcraftApp, photo: &Photo) -> bool {
        place(app, photo) == Some(Place::Cloud)
    }

    /// What the Info panel says of the original; `None`: not a photo of a linked library.
    pub fn original_note(app: &LightcraftApp, photo: &Photo) -> Option<String> {
        asset_of(photo).filter(|_| is_open(app))?;
        if edit::is_open(photo) {
            return Some(crate::i18n::tr_format!("Open for developing. {name} shows it as last saved", name = name(app)));
        }
        Some(match place(app, photo) {
            Some(Place::Cloud) => crate::i18n::tr(super::IN_CLOUD).into(),
            Some(Place::Fetched) => crate::i18n::tr_format!("Original fetched from {name}", name = name(app)),
            _ => crate::i18n::tr_format!("Original in {name}", name = name(app)),
        })
    }

    /// Whether photo `id` is a linked library's whose picture is still to come: it is asked for,
    /// and there is nothing to render until it has.
    pub fn waits_for_picture(app: &mut LightcraftApp, id: PhotoId) -> bool {
        if app.linked_library.live.is_none() {
            return false;
        }
        let Some(photo) = app.session.catalog.photo(id).filter(|p| !p.is_video() && !edit::is_open(p)) else { return false };
        let (Some(asset), Some(file)) = (asset_of(photo), stand_in_path(&app.session, photo)) else { return false };
        let live = &mut app.linked_library;
        let known = live.pictures.get(&file).map(|(_, p)| *p);
        let picture = known.unwrap_or_else(|| {
            let there = file.exists();
            if !there && let Some(thread) = &live.live {
                thread.want(Wanted { asset, file: file.clone() });
            }
            let picture = if there { Picture::Made } else { Picture::Asked };
            live.pictures.insert(file, (id, picture));
            picture
        });
        picture == Picture::Asked
    }
}

#[cfg(test)]
#[path = "tests/linked_library.rs"]
mod tests;
