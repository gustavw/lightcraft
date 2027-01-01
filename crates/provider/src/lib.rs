//! Photos that another program or service keeps, as a linked library sees them
//! (docs/photo-provider-design.md). LightCraft knows only these traits; a provider is registered
//! by the application (`lightcraft_engine::Session::providers`).
//!
//! The interface fits a program on this computer as well as a service on the network:
//!
//! * **Every call that asks can fail, and a failure is never an empty answer.** An empty list
//!   means that there are no photos, and the records of photos that are gone are set aside.
//! * What a provider lists may be all it has, or the part a person chose to share.
//! * Calls are made on threads of their own, never the window's, so they may take their time.
//! * What crosses the interface is plain data, and files by their path, so that a provider can
//!   also be a program of its own.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[cfg(any(test, feature = "standin"))]
pub mod standin;
#[cfg(any(test, feature = "trial"))]
pub mod trial;

/// What a provider is, without contacting it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// Names the provider in saved files and commands: lower-case letters, digits and hyphens.
    /// Never changes.
    pub id: String,
    /// The name people know it by. Also names the linked library's folder.
    pub name: String,
    /// How often to ask whether something changed, when the provider doesn't tell ([`PhotoLibrary::watch`]), and after
    /// a failure. A service on the network wants longer than a program on this computer.
    pub follow_every: Duration,
}

/// A photo, as the provider describes it. Videos may be listed with them, and are left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asset {
    /// Names the asset to its provider, now and the next time the library is opened.
    pub id: String,
    /// File name of the original. For a RAW+JPEG pair this is the compressed file.
    pub file_name: String,
    /// File name of the raw original of a RAW+JPEG pair.
    pub raw_name: Option<String>,
    /// Not shown: LightCraft can't play one.
    pub video: bool,
    pub width: u32,
    pub height: u32,
    /// Seconds since 1970.
    pub created: Option<f64>,
    /// When the asset last changed, seconds since 1970. A new time means a new [`PhotoLibrary::picture`].
    pub modified: Option<f64>,
    /// Latitude and longitude.
    pub location: Option<(f64, f64)>,
    pub favourite: bool,
    /// Kept out of sight by its owner: nothing of it is shown or kept.
    pub hidden: bool,
    /// Shared by someone else, for example: it can only be looked at. It is listed apart from the person's own photos.
    pub read_only: bool,
    /// 0 (unrated) to 5.
    pub rating: u8,
    pub caption: String,
    pub keywords: Vec<String>,
}

/// An album or folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Album {
    pub id: String,
    pub title: String,
    /// Folders hold albums and folders, not photos.
    pub folder: bool,
    /// The folder it is in; `None` at the top level.
    pub parent: Option<String>,
    /// The provider decides what is in it: a smart or a shared album, or the folder that holds them.
    pub read_only: bool,
}

/// What changed since a [`PhotoLibrary::change_token`].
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

/// Why an original did not come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    NotFound,
    /// It is only online, and the network was not to be used.
    NotHere,
    /// It is online and this computer is not.
    Offline,
    /// The connection broke or stalled.
    Interrupted,
    Cancelled,
    /// The provider's reason.
    Failed(String),
    /// What arrived could not be written.
    Write(String),
    /// It arrived, but LightCraft can't read it.
    Unreadable(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("the photo is no longer there"),
            Self::NotHere => f.write_str("the original is only online"),
            Self::Offline => f.write_str("the original is online and this computer is offline"),
            Self::Interrupted => f.write_str("the download stopped before it was complete"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Failed(why) => write!(f, "the original was not given: {why}"),
            Self::Unreadable(why) => write!(f, "the original was fetched but can't be read: {why}"),
            Self::Write(why) => write!(f, "the original could not be saved: {why}"),
        }
    }
}

impl std::error::Error for FetchError {}

/// LightCraft's settings for an edit, kept with the photo by its provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Of the format of `data`: another version is left alone.
    pub version: String,
    pub data: Vec<u8>,
}

/// What a provider shows for a photo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Edited {
    /// The original.
    #[default]
    No,
    /// An edit saved by LightCraft, with its settings.
    Here(Settings),
    /// An edit made by anything else.
    Elsewhere,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditState {
    /// Another value after every edit and revert, whoever made it. Opaque.
    pub revision: String,
    pub edited: Edited,
}

/// Why an edit was not saved, read or reverted, or another [`Change`] not made. After all but [`Self::Unknown`], the photo is as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    NotFound,
    /// The provider doesn't let this photo be edited.
    NotEditable,
    /// The photo is no longer in the state that the change builds on.
    Changed,
    /// The settings are larger than [`Editor::limit`].
    TooLarge,
    Cancelled,
    /// The person said no when the provider asked them.
    Declined,
    /// No answer came in time: it may have been done.
    Unknown,
    /// The provider's reason.
    Failed(String),
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("the photo is no longer there"),
            Self::NotEditable => f.write_str("this photo can't be edited there"),
            Self::Changed => f.write_str("the photo has been edited or reverted there meanwhile"),
            Self::TooLarge => f.write_str("the settings are too large to be kept with the photo"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Declined => f.write_str("the change was not allowed"),
            Self::Unknown => f.write_str("no answer came, so it is not known whether it was done"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for EditError {}

/// A provider's ability to keep edits: it shows the edited picture for the photo, and keeps the
/// original. Calls may wait for the network and for the person to allow the change.
pub trait Editor {
    /// The largest [`Settings::data`] it keeps.
    fn limit(&self) -> usize;
    fn state(&self, id: &str, cancel: &AtomicBool) -> Result<EditState, EditError>;
    /// Whether it shows an edit saved by LightCraft, as far as is known at once: without the network, and without the
    /// settings. [`Self::state`] decides.
    fn is_ours(&self, id: &str) -> bool;
    /// Shows the image file `picture`, upright and in full size, for the photo. Refused with
    /// [`EditError::Changed`] when its revision is not `on` right before the change. The caller
    /// reads the state back.
    fn save(&self, id: &str, picture: &Path, settings: &Settings, on: &str, cancel: &AtomicBool) -> Result<(), EditError>;
    /// Shows the original again, on the same condition.
    fn revert(&self, id: &str, on: &str, cancel: &AtomicBool) -> Result<(), EditError>;
}

/// A kind of [`Change`] a provider may offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ability {
    Rating,
    Favourite,
    Caption,
    Keywords,
    Albums,
    Folders,
    Delete,
    /// When a photo was taken.
    Created,
    Location,
}

/// A change to what a provider keeps about its photos, or to its albums.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// 0 (unrated) to 5.
    Rating {
        ids: Vec<String>,
        stars: u8,
    },
    Favourite {
        ids: Vec<String>,
        on: bool,
    },
    /// Empty: none.
    Caption {
        ids: Vec<String>,
        text: String,
    },
    Keywords {
        ids: Vec<String>,
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// When each photo was taken, seconds since 1970, in the order of `ids`.
    Created {
        ids: Vec<String>,
        at: Vec<i64>,
    },
    /// Latitude and longitude; `None`: none.
    Location {
        ids: Vec<String>,
        place: Option<(f64, f64)>,
    },
    NewAlbum {
        title: String,
        folder: bool,
        /// The folder to make it in; `None`: the top level.
        parent: Option<String>,
    },
    /// An album or a folder, here and below.
    RenameAlbum {
        album: String,
        title: String,
    },
    /// Its photos stay. Refused for a folder that holds something.
    DeleteAlbum {
        album: String,
    },
    AddToAlbum {
        album: String,
        ids: Vec<String>,
    },
    RemoveFromAlbum {
        album: String,
        ids: Vec<String>,
    },
    /// The photos themselves, to where the provider keeps what was deleted lately.
    Delete {
        ids: Vec<String>,
    },
}

impl Change {
    /// The photos it is for.
    pub fn ids(&self) -> &[String] {
        match self {
            Self::Rating { ids, .. }
            | Self::Favourite { ids, .. }
            | Self::Caption { ids, .. }
            | Self::Keywords { ids, .. }
            | Self::Created { ids, .. }
            | Self::Location { ids, .. }
            | Self::AddToAlbum { ids, .. }
            | Self::RemoveFromAlbum { ids, .. }
            | Self::Delete { ids } => ids,
            Self::NewAlbum { .. } | Self::RenameAlbum { .. } | Self::DeleteAlbum { .. } => &[],
        }
    }

    /// The same change for photos `ids`, which are some of its own.
    pub fn with_ids(&self, ids: Vec<String>) -> Self {
        let mut change = self.clone();
        match &mut change {
            Self::Created { ids: old, at } => {
                *at = ids.iter().filter_map(|id| old.iter().position(|o| o == id).and_then(|n| at.get(n)).copied()).collect();
                *old = ids;
            }
            Self::Rating { ids: old, .. }
            | Self::Favourite { ids: old, .. }
            | Self::Caption { ids: old, .. }
            | Self::Keywords { ids: old, .. }
            | Self::Location { ids: old, .. }
            | Self::AddToAlbum { ids: old, .. }
            | Self::RemoveFromAlbum { ids: old, .. }
            | Self::Delete { ids: old } => *old = ids,
            Self::NewAlbum { .. } | Self::RenameAlbum { .. } | Self::DeleteAlbum { .. } => {}
        }
        change
    }

    /// The album or folder it changes.
    pub fn album(&self) -> Option<&str> {
        match self {
            Self::RenameAlbum { album, .. } | Self::DeleteAlbum { album } => Some(album),
            Self::AddToAlbum { album, .. } | Self::RemoveFromAlbum { album, .. } => Some(album),
            Self::NewAlbum { parent, .. } => parent.as_deref(),
            _ => None,
        }
    }
}

/// A provider's ability to change what it keeps about photos, and its albums. Calls may wait for the
/// network and for the person to allow the change.
pub trait Organizer {
    fn abilities(&self) -> &[Ability];
    /// Makes the whole change or none of it. The identifier of an album it made. The caller sees the
    /// result as it sees any change ([`PhotoLibrary::changes_since`]).
    fn change(&self, change: &Change) -> Result<Option<String>, EditError>;
}

/// A program or service that keeps photos.
pub trait Provider: Send + Sync {
    fn info(&self) -> Info;
    /// Why it can't be used in this program, as far as that is known without contacting it.
    fn available(&self) -> Result<(), String>;
    /// May wait for the person to allow access or to sign in.
    fn open(&self) -> Result<Box<dyn PhotoLibrary>, String>;
}

/// Called when something may have changed at a provider. Returns at once, from any thread.
pub type Wake = Arc<dyn Fn() + Send + Sync>;
/// Watching goes on until this is dropped.
pub type Watching = Box<dyn std::any::Any>;

/// A provider's photos. Reasons in errors are shown to the user.
pub trait PhotoLibrary: Send + Sync {
    /// Whether this is still the library that was opened. Called before each look for changes and
    /// each fetch; an error ends the use of it, unlike a failure of the other calls.
    fn check(&self) -> Result<(), String> {
        Ok(())
    }
    /// Every asset's identifier at one moment, in the order to read them in, hidden ones too.
    fn asset_ids(&self) -> Result<Vec<String>, String>;
    /// The assets among `ids` that are still there. One that is left out counts as deleted.
    fn assets_by_id(&self, ids: &[String]) -> Result<Vec<Asset>, String>;
    /// The favourites that aren't hidden; `None` when the provider has no such thing.
    fn favourites(&self) -> Result<Option<Vec<String>>, String>;
    /// Albums and folders; a folder comes before what it holds.
    fn albums(&self) -> Result<Vec<Album>, String>;
    /// An album's assets in album order.
    fn album_assets(&self, album: &str) -> Result<Vec<String>, String>;
    /// Where the library's history is now: not empty, opaque, and saved. While it stays the same,
    /// nothing has changed. A provider without a history makes one from what it can compare, a
    /// count and the latest time for example.
    fn change_token(&self) -> Result<Vec<u8>, String>;
    /// Call `wake` from now on whenever something changes, whoever changes it, and when [`Self::check`] may have
    /// another answer. That is a hint and no more: what changed is asked with [`Self::changes_since`], and a call too
    /// many, or one that is lost, does no harm. `None`: the provider can't, and is asked every [`Info::follow_every`].
    fn watch(&self, _wake: Wake) -> Option<Watching> {
        None
    }
    /// What happened since `token`; `None` when that is not known, so that everything must be
    /// listed again.
    fn changes_since(&self, token: &[u8]) -> Result<Option<Changes>, String>;
    /// The asset as its provider shows it now, edits included, about `long_edge` pixels: an
    /// encoded image file. May wait for the network.
    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, String>;
    /// [`Self::picture`] from what is on this computer, possibly smaller: nothing is downloaded. `None`: it is only
    /// online, or the provider can't tell.
    fn picture_here(&self, _id: &str, _long_edge: u32) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
    /// Whether the original [`Self::fetch_original`] gives is on this computer, and not only
    /// online; `None` when that is not known. Downloads nothing.
    fn original_here(&self, id: &str) -> Option<bool>;
    /// Writes the asset's original to the new file `to`, the raw of a RAW+JPEG pair, from the
    /// network when it isn't here. `progress` is told the fraction so far. After an error, what
    /// is in `to` is incomplete.
    fn fetch_original(&self, id: &str, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), FetchError>;
    /// Keeping edits, when the provider can.
    fn editor(&self) -> Option<&dyn Editor> {
        None
    }
    /// Changing ratings, albums and the like, when the provider can.
    fn organizer(&self) -> Option<&dyn Organizer> {
        None
    }
}
