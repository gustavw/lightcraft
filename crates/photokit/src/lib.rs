//! The System Photo Library through Apple's PhotoKit (docs/apple-photos-integration.md).
//!
//! **Every way to PhotoKit goes through a check of the process.** There are two:
//!
//! * [`guard`] (APPLE_PHOTOS_SPEC.md 3.3): the test build, which can change photos, only ever reaches a
//!   registered, disposable test library in the dedicated test account.
//! * [`viewer`] (3.4): the viewer build shows a person's own library and can't change it.
//!
//! Neither [`Library`] nor [`Viewer`] can be made without passing, and the PhotoKit side is not even
//! created before the checks that need no PhotoKit have passed. In any other build or account every
//! entry point answers a [`Refusal`].
//!
//! The Objective-C calls are in `imp`, the only module here that allows `unsafe`.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod guard;
#[cfg(test)]
mod standin;
pub mod viewer;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod imp;

pub use guard::{Library, Refusal};
use lightcraft_provider::{Asset, Change, EditError, EditState, Info, PhotoLibrary, Provider, Settings};
use std::path::Path;
use std::sync::atomic::AtomicBool;
pub use viewer::Viewer;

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

/// The person's leave to use Photos.
pub trait AskAccess {
    /// Asks the user when they haven't answered yet.
    fn request_access(&mut self) -> Access;
    /// What they allow now. Asks nothing.
    fn access(&self) -> Access;
}

/// What the guard needs besides the provider interface. PhotoKit is one implementation, the
/// stand-in library of the tests the other.
pub trait PhotosLibrary: PhotoLibrary + AskAccess {
    /// Every asset, hidden ones too.
    fn asset_count(&self) -> usize;
    /// Up to `limit` assets from `start`, newest first, hidden ones too.
    fn assets(&self, start: usize, limit: usize) -> Vec<Asset>;
    /// Makes an empty album and returns its identifier.
    fn create_album(&mut self, title: &str) -> Result<String, String>;
    fn edit_state(&self, id: &str, cancel: &AtomicBool) -> Result<EditState, EditError>;
    /// Saves an edit, or reverts when there is none. `clear` is asked right before the change is
    /// made, after everything that takes time: without its pass nothing is written.
    fn change_content(&self, id: &str, edit: Option<(&Path, &Settings)>, on: &str, clear: Clear<'_>, cancel: &AtomicBool) -> Result<(), EditError>;
    /// Makes `change`, with `clear` asked right before as above. The identifier of an album it made.
    fn organize(&self, change: &Change, clear: Clear<'_>) -> Result<Option<String>, EditError>;
}

/// The guard's answer to whether an asset may be written to now ([`Library::clear_write`]).
pub type Clear<'a> = &'a dyn Fn() -> Result<guard::WritePass<'a>, EditError>;

/// Apple Photos as a provider for linked libraries.
pub struct ApplePhotos;

impl Provider for ApplePhotos {
    fn info(&self) -> Info {
        Info { id: "apple-photos".into(), name: "Apple Photos".into(), follow_every: std::time::Duration::from_secs(3) }
    }
    fn available(&self) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        return preflight().map_err(|e| e.to_string());
        #[cfg(not(target_os = "macos"))]
        Err("Apple Photos is only available on macOS".into())
    }
    fn open(&self) -> Result<Box<dyn PhotoLibrary>, String> {
        #[cfg(target_os = "macos")]
        return match open_viewer() {
            Err(Refusal::NotViewer) => Ok(Box::new(open().map_err(|e| e.to_string())?)),
            viewer => Ok(Box::new(viewer.map_err(|e| e.to_string())?)),
        };
        #[cfg(not(target_os = "macos"))]
        self.available().and(Err("Apple Photos is only available on macOS".into()))
    }
}

/// Open the registered test library in this process, or say why not.
#[cfg(target_os = "macos")]
pub fn open() -> Result<Library<impl PhotosLibrary + 'static>, Refusal> {
    Library::open(imp::ThisProcess, imp::PhotoKit::new)
}

/// Open the library that is open in Photos, only to look at, or say why not.
#[cfg(target_os = "macos")]
pub fn open_viewer() -> Result<Viewer<impl PhotoLibrary + AskAccess + 'static>, Refusal> {
    Viewer::open(&imp::ThisProcess, imp::PhotoKit::new)
}

/// [`viewer::may_start`] for this process.
#[cfg(target_os = "macos")]
pub fn may_start() -> Result<(), String> {
    viewer::may_start(&imp::ThisProcess, std::env::args_os().len().saturating_sub(1)).map_err(|why| why.to_string())
}

/// Whether this process is the viewer, which has no business with photos of any other library.
#[cfg(target_os = "macos")]
pub fn is_viewer() -> bool {
    use guard::Host;
    imp::ThisProcess.bundle_id().as_deref() == Some(viewer::VIEWER_BUNDLE)
}

/// Whether this process is a test build or the viewer. Nothing else in it may reach Photos then: LightCraft can also
/// add exported files to Photos by a script, which no check here would see.
#[cfg(target_os = "macos")]
pub fn is_guarded_build() -> bool {
    use guard::Host;
    imp::ThisProcess.bundle_id().is_some_and(|b| b == guard::TEST_BUNDLE || b == viewer::VIEWER_BUNDLE)
}

/// Whether [`open`] or [`open_viewer`] is worth trying in this process: the checks that need no PhotoKit.
#[cfg(target_os = "macos")]
pub fn preflight() -> Result<(), Refusal> {
    match viewer::preflight(&imp::ThisProcess) {
        Err(Refusal::NotViewer) => guard::preflight(&imp::ThisProcess),
        viewer => viewer,
    }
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
