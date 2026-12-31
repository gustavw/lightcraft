//! The System Photo Library through Apple's PhotoKit (docs/apple-photos-integration.md).
//!
//! **Every way to PhotoKit goes through a check of the process.** There are two:
//!
//! * [`guard`] (APPLE_PHOTOS_SPEC.md 3.3): the test build, which can change photos, only ever reaches a
//!   registered, disposable test library in the dedicated test account.
//! * [`viewer`] (3.6): the viewer build shows a person's own library and can't change it.
//!
//! Neither [`Library`] nor [`Viewer`] can be made without passing, and the PhotoKit side is not even
//! created before the checks that need no PhotoKit have passed. In any other build or account every
//! entry point answers a [`Refusal`].
//!
//! The Objective-C calls are in `imp`, the only module here that allows `unsafe`.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod contract;
pub mod guard;
#[cfg(test)]
mod standin;
pub mod viewer;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod imp;

pub use contract::{Access, AskAccess, Clear, PhotosLibrary};
pub use guard::{Library, Refusal};
use lightcraft_provider::{Info, PhotoLibrary, Provider};
pub use viewer::Viewer;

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
