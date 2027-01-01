//! The guard of APPLE_PHOTOS_SPEC.md 3.3: checks that stand between this code and PhotoKit.
//!
//! 1. the process is the test build, on macOS 27 or later;
//! 2. the account is the test account;
//! 3. the account's setup file holds the user's confirmation that no Apple Account is signed in
//!    and iCloud Photos is off (confirmed by a person: PhotoKit can't tell);
//! 4. the library holds the marker album made at setup;
//! 5. it holds no more assets than setup allowed;
//! 6. before a write, every target is a registered test asset.
//!
//! 1 to 3 run before the PhotoKit side is created: it comes from a function the guard calls only
//! once they pass. Everything that can't be checked refuses.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use lightcraft_provider::{Ability, Album, Asset, Change, Changes, EditError, EditState, Editor, FetchError, Organizer, PhotoLibrary, Settings};

use crate::{Access, PhotosLibrary};

/// The bundle identifier of the test build.
pub const TEST_BUNDLE: &str = "io.github.gustavw.lightcraft-photos-test";
/// The name of the dedicated macOS account.
pub const TEST_ACCOUNT: &str = "lightcrafttest";
/// The most assets a test library may hold.
pub const MAX_ASSETS: usize = 100;
pub const MIN_MACOS: u32 = 27;
const MARKER_PREFIX: &str = "LightCraft Test ";
const SETUP_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub uid: u32,
    pub name: String,
    pub home: PathBuf,
}

/// What the guard asks about the process. Nothing here may touch PhotoKit.
pub trait Host {
    fn macos_major(&self) -> Option<u32>;
    fn bundle_id(&self) -> Option<String>;
    /// Whether the bundle says why it wants Photos; macOS ends a process that asks without it.
    fn has_usage_description(&self) -> bool;
    /// The account the process runs as, from the system's records and not the environment.
    fn account(&self) -> Option<Account>;
    /// Whether it was started with the viewer's own folders for settings and libraries, and not an installed LightCraft's.
    fn has_own_settings(&self) -> bool;
}

/// Why PhotoKit was not, or is no longer, reachable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotTestBuild,
    /// Not the build that looks at a person's own library ([`crate::viewer`]).
    NotViewer,
    SharedSettings,
    OldMacOs,
    NoUsageDescription,
    WrongAccount,
    NotConfirmed,
    /// The setup file is missing, damaged or of another account.
    Setup(String),
    AlreadySetUp,
    Access(Access),
    NoMarker,
    TooManyAssets(usize),
    /// Setup needs an empty library.
    NotEmpty,
    UnknownAsset(String),
    /// Photos refused or failed.
    Photos(String),
}

impl Refusal {
    /// Whether the refusal came before the PhotoKit side was created.
    pub fn before_photokit(&self) -> bool {
        matches!(
            self,
            Self::NotTestBuild
                | Self::NotViewer
                | Self::SharedSettings
                | Self::OldMacOs
                | Self::NoUsageDescription
                | Self::WrongAccount
                | Self::NotConfirmed
                | Self::Setup(_)
                | Self::AlreadySetUp
        )
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotTestBuild => f.write_str("this is not the LightCraft Photos test build"),
            Self::NotViewer => f.write_str("this is not the LightCraft viewer for Apple Photos"),
            Self::SharedSettings => f.write_str("the viewer has no settings folder of its own; start it by opening the application"),
            Self::OldMacOs => write!(f, "macOS {MIN_MACOS} or later is needed"),
            Self::NoUsageDescription => f.write_str("this build has no NSPhotoLibraryUsageDescription"),
            Self::WrongAccount => write!(f, "this is not the test account “{TEST_ACCOUNT}”"),
            Self::NotConfirmed => f.write_str("it was not confirmed that no Apple Account is signed in and iCloud Photos is off"),
            Self::Setup(why) => write!(f, "the test library is not set up: {why}"),
            Self::AlreadySetUp => f.write_str("a test library is already set up in this account"),
            Self::Access(a) => write!(f, "full access to Photos is needed (now: {a:?})"),
            Self::NoMarker => f.write_str("the open library is not the registered test library (marker album not found)"),
            Self::TooManyAssets(n) => write!(f, "the library holds {n} items, more than a test library may"),
            Self::NotEmpty => f.write_str("the library is not empty; setup needs a new one"),
            Self::UnknownAsset(id) => write!(f, "not a registered test photo: {id}"),
            Self::Photos(why) => write!(f, "Photos: {why}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// The user's word that no Apple Account is signed in and iCloud Photos is off.
#[derive(Clone, Copy, Debug)]
pub struct Confirmed(());

impl Confirmed {
    pub fn by_user(answer: bool) -> Result<Self, Refusal> {
        if answer { Ok(Self(())) } else { Err(Refusal::NotConfirmed) }
    }
}

/// The setup file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    version: u32,
    uid: u32,
    /// When the user confirmed, in seconds since 1970.
    confirmed: u64,
    marker_title: String,
    /// `None` between writing the file and making the album.
    marker_id: Option<String>,
    max_assets: usize,
    /// Registered test assets by local identifier.
    assets: BTreeSet<String>,
}

impl Setup {
    pub fn marker_title(&self) -> &str {
        &self.marker_title
    }
    pub fn assets(&self) -> usize {
        self.assets.len()
    }
}

/// Checks 1 and 2.
fn check_process(host: &(impl Host + ?Sized)) -> Result<Account, Refusal> {
    if host.bundle_id().as_deref() != Some(TEST_BUNDLE) {
        return Err(Refusal::NotTestBuild);
    }
    let account = host.account().filter(|a| a.name == TEST_ACCOUNT && a.uid != 0).ok_or(Refusal::WrongAccount)?;
    if host.macos_major().is_none_or(|v| v < MIN_MACOS) {
        return Err(Refusal::OldMacOs);
    }
    if !host.has_usage_description() {
        return Err(Refusal::NoUsageDescription);
    }
    Ok(account)
}

/// Checks 1 to 3 alone: whether opening the library is worth trying. Touches no PhotoKit.
pub fn preflight(host: &impl Host) -> Result<(), Refusal> {
    registered(host).map(drop)
}

fn registered(host: &impl Host) -> Result<(Account, Setup), Refusal> {
    let account = check_process(host)?;
    let setup = read_setup(&account)?.ok_or_else(|| Refusal::Setup("run setup first".into()))?;
    if setup.marker_id.is_none() {
        return Err(Refusal::Setup("setup was not finished".into()));
    }
    Ok((account, setup))
}

fn setup_file(account: &Account) -> PathBuf {
    account.home.join("Library/Application Support").join(TEST_BUNDLE).join("guard.json")
}

/// The setup file, `None` when there is none.
fn read_setup(account: &Account) -> Result<Option<Setup>, Refusal> {
    let bad = |why: String| Refusal::Setup(why);
    let bytes = match std::fs::read(setup_file(account)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(bad(e.to_string())),
    };
    let setup: Setup = serde_json::from_slice(&bytes).map_err(|e| bad(format!("the setup file is damaged ({e})")))?;
    if setup.version != SETUP_VERSION {
        return Err(bad(format!("setup file version {} is not known", setup.version)));
    }
    if setup.uid != account.uid {
        return Err(bad("the setup file belongs to another account".into()));
    }
    if setup.confirmed == 0 || setup.max_assets > MAX_ASSETS || !is_marker(&setup.marker_title) {
        return Err(bad("the setup file is damaged".into()));
    }
    Ok(Some(setup))
}

fn write_setup(account: &Account, setup: &Setup) -> Result<(), Refusal> {
    let write = |path: &Path| -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let part = path.with_extension("part");
        std::fs::write(&part, serde_json::to_vec_pretty(setup)?)?;
        std::fs::rename(&part, path)
    };
    write(&setup_file(account)).map_err(|e| Refusal::Setup(e.to_string()))
}

fn is_marker(title: &str) -> bool {
    title.strip_prefix(MARKER_PREFIX).is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn new_marker() -> Result<String, Refusal> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).map_err(|e| Refusal::Setup(e.to_string()))?;
    Ok(bytes.iter().fold(MARKER_PREFIX.to_owned(), |s, b| s + &format!("{b:02x}")))
}

fn full_access(photos: &mut impl PhotosLibrary) -> Result<(), Refusal> {
    match photos.request_access() {
        Access::Authorized => Ok(()),
        other => Err(Refusal::Access(other)),
    }
}

/// Register the empty library that is open in the test account: checks 1 and 2, the user's
/// confirmation, an empty library, then the marker album. The file is written before the album is
/// made, so a setup that stopped half way is finished by running it again.
pub fn set_up<P: PhotosLibrary>(host: &impl Host, photos: impl FnOnce() -> P, _confirmed: Confirmed) -> Result<Setup, Refusal> {
    let account = check_process(host)?;
    let mut setup = match read_setup(&account)? {
        Some(s) if s.marker_id.is_some() => return Err(Refusal::AlreadySetUp),
        Some(unfinished) => unfinished,
        None => Setup {
            version: SETUP_VERSION,
            uid: account.uid,
            confirmed: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            marker_title: new_marker()?,
            marker_id: None,
            max_assets: MAX_ASSETS,
            assets: BTreeSet::new(),
        },
    };
    let mut photos = photos();
    full_access(&mut photos)?;
    let albums = photos.albums().map_err(Refusal::Photos)?;
    let made = albums.iter().find(|a| a.title == setup.marker_title).map(|a| a.id.clone());
    if photos.asset_count() != 0 || albums.len() != usize::from(made.is_some()) {
        return Err(Refusal::NotEmpty);
    }
    write_setup(&account, &setup)?;
    let id = match made {
        Some(id) => id,
        None => photos.create_album(&setup.marker_title).map_err(Refusal::Photos)?,
    };
    setup.marker_id = Some(id);
    check_library(&photos, &setup)?;
    write_setup(&account, &setup)?;
    Ok(setup)
}

/// Checks 4 and 5.
fn check_library(photos: &impl PhotosLibrary, setup: &Setup) -> Result<(), Refusal> {
    let marker = setup.marker_id.as_deref().ok_or_else(|| Refusal::Setup("setup was not finished".into()))?;
    if !photos.albums().map_err(Refusal::Photos)?.iter().any(|a| a.id == marker && a.title == setup.marker_title) {
        return Err(Refusal::NoMarker);
    }
    match photos.asset_count() {
        n if n > setup.max_assets => Err(Refusal::TooManyAssets(n)),
        _ => Ok(()),
    }
}

/// The registered test library. Holding one means the guard has passed.
pub struct Library<P> {
    photos: P,
    host: Box<dyn Host + Send + Sync>,
    account: Account,
    setup: Setup,
}

/// Proof that check 6 passed for these assets just now: write operations take it.
#[derive(Debug)]
pub struct WritePass<'a> {
    ids: Vec<&'a str>,
}

impl WritePass<'_> {
    pub fn ids(&self) -> &[&str] {
        &self.ids
    }
}

impl<P: PhotosLibrary> Library<P> {
    /// Checks 1 to 5. `photos` is called only after 1 to 3 have passed.
    pub fn open(host: impl Host + Send + Sync + 'static, photos: impl FnOnce() -> P) -> Result<Self, Refusal> {
        let (account, setup) = registered(&host)?;
        let mut photos = photos();
        full_access(&mut photos)?;
        check_library(&photos, &setup)?;
        Ok(Self { photos, host: Box::new(host), account, setup })
    }

    pub fn setup(&self) -> &Setup {
        &self.setup
    }

    /// Checks 3 to 5 again, for a library that stays open.
    pub fn recheck(&self) -> Result<(), Refusal> {
        if read_setup(&self.account)?.as_ref() != Some(&self.setup) {
            return Err(Refusal::Setup("the setup changed while the library was open".into()));
        }
        check_library(&self.photos, &self.setup)
    }

    pub fn photos(&self) -> &impl PhotosLibrary {
        &self.photos
    }

    /// Register every asset now in the library as test assets. All of them must be files of the
    /// test set; one that isn't refuses the whole registration.
    pub fn register(&mut self, test_files: &BTreeSet<String>) -> Result<usize, Refusal> {
        check_library(&self.photos, &self.setup)?;
        let assets = self.photos.assets(0, self.setup.max_assets);
        let mut names = assets.iter().flat_map(|a| std::iter::once(&a.file_name).chain(&a.raw_name));
        if let Some(name) = names.find(|n| !test_files.contains(*n)) {
            return Err(Refusal::UnknownAsset(name.clone()));
        }
        let setup = Setup { assets: assets.into_iter().map(|a| a.id).collect(), ..self.setup.clone() };
        write_setup(&self.account, &setup)?;
        self.setup = setup;
        Ok(self.setup.assets.len())
    }

    /// Checks 2 to 6 again, right before writing to `ids`.
    pub fn clear_write<'a>(&self, host: &(impl Host + ?Sized), ids: &[&'a str]) -> Result<WritePass<'a>, Refusal> {
        if check_process(host)? != self.account {
            return Err(Refusal::WrongAccount);
        }
        self.recheck()?;
        match ids.iter().find(|id| !self.setup.assets.contains(**id)) {
            Some(id) => Err(Refusal::UnknownAsset((*id).to_owned())),
            None => Ok(WritePass { ids: ids.to_vec() }),
        }
    }

    fn change(&self, id: &str, edit: Option<(&Path, &Settings)>, on: &str, cancel: &AtomicBool) -> Result<(), EditError> {
        let clear = || self.clear_write(&*self.host, &[id]).map_err(|e| EditError::Failed(e.to_string()));
        // (now as well: nothing is prepared for a photo that may not be written to)
        clear()?;
        self.photos.change_content(id, edit, on, &clear, cancel)
    }
}

/// The largest settings handed to Photos. Apple documents no limit.
const MAX_SETTINGS: usize = 1 << 20;

/// Every write passes checks 2 to 6.
impl<P: PhotosLibrary> Editor for Library<P> {
    fn limit(&self) -> usize {
        MAX_SETTINGS
    }
    fn state(&self, id: &str, cancel: &AtomicBool) -> Result<EditState, EditError> {
        self.photos.edit_state(id, cancel)
    }
    fn save(&self, id: &str, picture: &Path, settings: &Settings, on: &str, cancel: &AtomicBool) -> Result<(), EditError> {
        if settings.data.len() > MAX_SETTINGS {
            return Err(EditError::TooLarge);
        }
        self.change(id, Some((picture, settings)), on, cancel)
    }
    fn revert(&self, id: &str, on: &str, cancel: &AtomicBool) -> Result<(), EditError> {
        self.change(id, None, on, cancel)
    }
}

/// Every change passes checks 2 to 6, and none is made to the marker album.
impl<P: PhotosLibrary> Organizer for Library<P> {
    fn abilities(&self) -> &[Ability] {
        use Ability::*;
        &[Rating, Favourite, Caption, Keywords, Albums, Folders, Delete, Created, Location]
    }
    fn change(&self, change: &Change) -> Result<Option<String>, EditError> {
        let ids: Vec<&str> = change.ids().iter().map(String::as_str).collect();
        let clear = || {
            if change.album().is_some_and(|a| self.setup.marker_id.as_deref() == Some(a)) {
                return Err(EditError::Failed("the album that marks the test library is not changed".into()));
            }
            self.clear_write(&*self.host, &ids).map_err(|e| EditError::Failed(e.to_string()))
        };
        clear()?;
        self.photos.organize(change, &clear)
    }
}

/// The library as the rest of LightCraft gets it: [`Library::recheck`] is its check.
impl<P: PhotosLibrary> PhotoLibrary for Library<P> {
    fn editor(&self) -> Option<&dyn Editor> {
        Some(self)
    }
    fn organizer(&self) -> Option<&dyn Organizer> {
        Some(self)
    }
    fn check(&self) -> Result<(), String> {
        self.recheck().map_err(|e| e.to_string())
    }
    fn asset_ids(&self) -> Result<Vec<String>, String> {
        self.photos.asset_ids()
    }
    fn assets_by_id(&self, ids: &[String]) -> Result<Vec<Asset>, String> {
        self.photos.assets_by_id(ids)
    }
    fn favourites(&self) -> Result<Option<Vec<String>>, String> {
        self.photos.favourites()
    }
    fn albums(&self) -> Result<Vec<Album>, String> {
        self.photos.albums()
    }
    fn album_assets(&self, album: &str) -> Result<Vec<String>, String> {
        self.photos.album_assets(album)
    }
    fn change_token(&self) -> Result<Vec<u8>, String> {
        self.photos.change_token()
    }
    fn changes_since(&self, token: &[u8]) -> Result<Option<Changes>, String> {
        self.photos.changes_since(token)
    }
    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, String> {
        self.photos.picture(id, long_edge)
    }
    fn picture_here(&self, id: &str, long_edge: u32) -> Result<Option<Vec<u8>>, String> {
        self.photos.picture_here(id, long_edge)
    }
    fn original_here(&self, id: &str) -> Option<bool> {
        self.photos.original_here(id)
    }
    fn fetch_original(&self, id: &str, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), FetchError> {
        self.photos.fetch_original(id, to, cancel, progress)
    }
}

#[cfg(test)]
mod tests;
