//! The System Photo Library through Apple's PhotoKit (docs/apple-photos-integration.md).
//!
//! **Every way to PhotoKit goes through a check of the process.** There are three:
//!
//! * [`guard`] (APPLE_PHOTOS_SPEC.md 3.3): the test build, which can change photos, only ever reaches a
//!   registered, disposable test library in the dedicated test account.
//! * [`viewer`] (3.6): the viewer build shows a person's own library and can't change it.
//! * [`guard::live`] (3.7): the live build may change the few photos that the person puts in one album of it.
//!
//! None of [`Library`], [`Viewer`] and [`Live`] can be made without passing, and the PhotoKit side is not even
//! created before the checks that need no PhotoKit have passed. In any other build or account every
//! entry point answers a [`Refusal`].
//!
//! The Objective-C calls are in `imp`, the only module here that allows `unsafe`.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod contract;
pub mod guard;
pub mod personal;
#[cfg(test)]
mod standin;
pub mod viewer;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod imp;

pub use contract::{Access, AskAccess, Clear, PhotosLibrary};
#[cfg(target_os = "macos")]
use guard::Host;
pub use guard::live::Live;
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
        return match imp::ThisProcess.bundle_id().as_deref() {
            Some(personal::VIEWER_BUNDLE) => Ok(Box::new(open_viewer().map_err(|e| e.to_string())?)),
            Some(personal::LIVE_BUNDLE) => Ok(Box::new(open_live().map_err(|e| e.to_string())?)),
            _ => Ok(Box::new(open().map_err(|e| e.to_string())?)),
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
    viewer::Viewer::open(&imp::ThisProcess, imp::PhotoKit::new)
}

/// Open the library that is open in Photos, to change photos in one album of it, or say why not.
#[cfg(target_os = "macos")]
pub fn open_live() -> Result<Live<impl PhotosLibrary + 'static>, Refusal> {
    guard::live::Live::open(imp::ThisProcess, imp::PhotoKit::new)
}

/// [`personal::may_start`] for this process.
#[cfg(target_os = "macos")]
pub fn may_start() -> Result<(), String> {
    personal::may_start(&imp::ThisProcess, std::env::args_os().len().saturating_sub(1)).map_err(|why| why.to_string())
}

/// Whether this process is a build for a person's own library, which has no business with photos of any other.
#[cfg(target_os = "macos")]
pub fn is_personal_build() -> bool {
    personal::is_personal(&imp::ThisProcess)
}

/// Whether this process is a test build or one for a person's own library. Nothing else in it may reach Photos then:
/// LightCraft can also add exported files to Photos by a script, which no check here would see.
#[cfg(target_os = "macos")]
pub fn is_guarded_build() -> bool {
    is_personal_build() || imp::ThisProcess.bundle_id().as_deref() == Some(guard::TEST_BUNDLE)
}

/// Whether opening Photos is worth trying in this process: the checks that need no PhotoKit.
#[cfg(target_os = "macos")]
pub fn preflight() -> Result<(), Refusal> {
    match imp::ThisProcess.bundle_id().as_deref() {
        Some(own @ (personal::VIEWER_BUNDLE | personal::LIVE_BUNDLE)) => personal::check(&imp::ThisProcess, own).map(drop),
        _ => guard::preflight(&imp::ThisProcess),
    }
}

/// Register the empty library of the test account ([`guard::set_up`]).
#[cfg(target_os = "macos")]
pub fn set_up(confirmed: guard::Confirmed) -> Result<guard::Setup, Refusal> {
    guard::set_up(&imp::ThisProcess, imp::PhotoKit::new, confirmed)
}
