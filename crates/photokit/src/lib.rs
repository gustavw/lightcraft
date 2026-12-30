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

/// An asset: its PhotoKit `localIdentifier` and the file name of its original.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub id: String,
    pub file_name: String,
}

/// A user album or folder at the top level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Album {
    pub id: String,
    pub title: String,
}

/// The operations the rest of LightCraft uses. PhotoKit is one implementation, the stand-in
/// library (`standin`) the other.
pub trait PhotosLibrary {
    /// Asks the user when they haven't answered yet.
    fn request_access(&mut self) -> Access;
    fn asset_count(&self) -> usize;
    /// Up to `limit` assets from `start`, in a stable order.
    fn assets(&self, start: usize, limit: usize) -> Vec<Asset>;
    /// Albums and folders at the top level.
    fn albums(&self) -> Vec<Album>;
    /// Makes an empty album and returns its identifier.
    fn create_album(&mut self, title: &str) -> Result<String, String>;
}

/// Open the registered test library in this process, or say why not.
#[cfg(target_os = "macos")]
pub fn open() -> Result<Library<impl PhotosLibrary>, Refusal> {
    Library::open(&imp::ThisProcess, imp::PhotoKit::new)
}

/// Register the empty library of the test account ([`guard::set_up`]).
#[cfg(target_os = "macos")]
pub fn set_up(confirmed: guard::Confirmed) -> Result<guard::Setup, Refusal> {
    guard::set_up(&imp::ThisProcess, imp::PhotoKit::new, confirmed)
}
