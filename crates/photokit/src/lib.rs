//! The System Photo Library through Apple's PhotoKit (docs/apple-photos-integration.md).
//!
//! **Every way to PhotoKit goes through the guard** ([`guard`], APPLE_PHOTOS_SPEC.md 3.3): this
//! code may only ever reach a registered, disposable test library in the dedicated test account.
//! [`Library`] can't be made without passing it, and the PhotoKit side is not even created before
//! the checks that need no PhotoKit have passed. In any other build or account every entry point
//! answers a [`Refusal`].
//!
//! The Objective-C calls are in `imp`, the only module here that allows `unsafe`.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod guard;
#[cfg(any(test, feature = "standin"))]
pub mod standin;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod imp;

pub use guard::{Library, Refusal};

/// What the user allowed (`PHAuthorizationStatus` for read-write access).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    NotDetermined,
    /// A policy (parental controls, device management) forbids access.
    Restricted,
    Denied,
    Authorized,
    /// Only photos the user picked.
    Limited,
    /// A value this crate does not know.
    Other(isize),
}

/// A photo or video, as Photos describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asset {
    /// PhotoKit's `localIdentifier`: valid on this Mac only.
    pub id: String,
    /// File name of the original. For a RAW+JPEG pair this is the compressed file.
    pub file_name: String,
    /// File name of the raw original of a RAW+JPEG pair.
    pub raw_name: Option<String>,
    pub video: bool,
    /// Seconds, for a video.
    pub duration: Option<f64>,
    pub width: u32,
    pub height: u32,
    /// Seconds since 1970.
    pub created: Option<f64>,
    /// When the asset last changed, seconds since 1970.
    pub modified: Option<f64>,
    /// Latitude and longitude.
    pub location: Option<(f64, f64)>,
    pub favourite: bool,
    /// In Photos' Hidden album. Counted by the guard, never shown.
    pub hidden: bool,
    /// 0 (unrated) to 5.
    pub rating: u8,
    pub caption: String,
    pub keywords: Vec<String>,
}

/// A user album or folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Album {
    pub id: String,
    pub title: String,
    /// Folders hold albums and folders, not photos.
    pub folder: bool,
    /// The folder it is in; `None` at the top level.
    pub parent: Option<String>,
}

/// What changed since a [`PhotosLibrary::change_token`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Assets that came in or changed, by identifier.
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
    /// Whether any album or folder changed.
    pub albums: bool,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.deleted.is_empty() && !self.albums
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PictureError {
    NotFound,
    /// PhotoKit's reason (offline, iCloud error, …).
    Failed(String),
}

impl std::fmt::Display for PictureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("the photo is no longer in Apple Photos"),
            Self::Failed(why) => write!(f, "Apple Photos has no picture of it: {why}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    NotFound,
    /// The original is only in iCloud, and iCloud was not to be used.
    NotHere,
    /// The original is in iCloud and the Mac is offline (known in the stand-in library only).
    Offline,
    /// The connection broke or stalled.
    Interrupted,
    Cancelled,
    /// PhotoKit's reason.
    Failed(String),
    /// What arrived could not be written.
    Write(String),
    /// It arrived, but LightCraft can't read it.
    Unreadable(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("the photo is no longer in Apple Photos"),
            Self::NotHere => f.write_str("the original is only in iCloud"),
            Self::Offline => f.write_str("the original is in iCloud and this Mac is offline"),
            Self::Interrupted => f.write_str("the download stopped before it was complete"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Failed(why) => write!(f, "Apple Photos could not give the original: {why}"),
            Self::Unreadable(why) => write!(f, "the original was fetched but can't be read: {why}"),
            Self::Write(why) => write!(f, "the original could not be saved: {why}"),
        }
    }
}

/// Which of an asset's originals is the main one and which the raw, for a RAW+JPEG pair: the file
/// that is not a finished picture is the raw, whichever way round Photos lists them.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn pair<T>(main: T, alternate: T, name: impl Fn(&T) -> String) -> (T, T) {
    let finished = |t: &T| {
        let name = name(t).to_lowercase();
        [".jpg", ".jpeg", ".heic", ".heif"].iter().any(|e| name.ends_with(e))
    };
    if finished(&alternate) && !finished(&main) { (alternate, main) } else { (main, alternate) }
}

/// The operations the rest of LightCraft uses. PhotoKit is one implementation, the stand-in
/// library (`standin`) the other.
pub trait PhotosLibrary {
    /// Asks the user when they haven't answered yet.
    fn request_access(&mut self) -> Access;
    /// Every asset, hidden ones too.
    fn asset_count(&self) -> usize;
    /// Up to `limit` assets from `start`, newest first, hidden ones too.
    fn assets(&self, start: usize, limit: usize) -> Vec<Asset>;
    /// Every asset's identifier at one moment, newest first, hidden ones too.
    fn asset_ids(&self) -> Vec<String>;
    /// The favourites that aren't hidden.
    fn favourites(&self) -> Vec<String>;
    /// The assets among `ids` that are still there.
    fn assets_by_id(&self, ids: &[String]) -> Vec<Asset>;
    /// User albums and folders; a folder comes before what it holds.
    fn albums(&self) -> Vec<Album>;
    /// An album's assets in album order.
    fn album_assets(&self, album: &str) -> Vec<String>;
    /// Where the library's history is now. Opaque; may be stored.
    fn change_token(&self) -> Result<Vec<u8>, String>;
    /// What happened since `token`; `None` when Photos can't say (the token expired), so that
    /// everything must be listed again.
    fn changes_since(&self, token: &[u8]) -> Option<Changes>;
    /// The asset as Photos shows it now, edits included, about `long_edge` pixels: an encoded
    /// image file. May wait for iCloud.
    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, PictureError>;
    /// Whether the original [`Self::fetch_original`] gives is on this Mac, and not only in iCloud;
    /// `None` when Photos doesn't say. Downloads nothing.
    fn original_here(&self, id: &str) -> Option<bool>;
    /// Writes the asset's original to `out`, the raw of a RAW+JPEG pair, from iCloud when it isn't
    /// on this Mac. `progress` is told the fraction so far. After an error, what was written is
    /// incomplete. Returns the number of bytes.
    fn fetch_original(
        &self,
        id: &str,
        out: &mut dyn std::io::Write,
        cancel: &std::sync::atomic::AtomicBool,
        progress: &mut dyn FnMut(f64),
    ) -> Result<u64, FetchError>;
    /// Makes an empty album and returns its identifier.
    fn create_album(&mut self, title: &str) -> Result<String, String>;
}

/// Open the registered test library in this process, or say why not.
#[cfg(target_os = "macos")]
pub fn open() -> Result<Library<impl PhotosLibrary>, Refusal> {
    Library::open(&imp::ThisProcess, imp::PhotoKit::new)
}

/// Whether [`open`] is worth trying in this process: the checks that need no PhotoKit.
#[cfg(target_os = "macos")]
pub fn preflight() -> Result<(), Refusal> {
    guard::preflight(&imp::ThisProcess)
}

/// Register the empty library of the test account ([`guard::set_up`]).
#[cfg(target_os = "macos")]
pub fn set_up(confirmed: guard::Confirmed) -> Result<guard::Setup, Refusal> {
    guard::set_up(&imp::ThisProcess, imp::PhotoKit::new, confirmed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_raw_of_a_pair_is_found_whichever_is_listed_first() {
        let raw = |a: &'static str, b| super::pair(a, b, |n| n.to_string()).1;
        assert_eq!([raw("P1.JPG", "P1.RW2"), raw("P1.RW2", "P1.JPG"), raw("I.HEIC", "I.DNG")], ["P1.RW2", "P1.RW2", "I.DNG"]);
    }
}
