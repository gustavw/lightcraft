//! A person's own library, where the photos of one album may be changed (APPLE_PHOTOS_SPEC.md 3.7).
//!
//! A build of its own opens it. Everything can be looked at, as in [`crate::viewer`]. Right before every change, and
//! after everything that takes time, [`Live`] checks again that:
//!
//! 1. the process is this build, with full access to Photos;
//! 2. there is exactly one album named [`ALBUM`], which the person makes in Photos;
//! 3. it holds no more than [`MOST`] photos;
//! 4. every photo of the change is in it.
//!
//! Only the kinds of change in [`may_ask`] pass. Nothing is deleted, and no album is made, changed or filled: this build
//! could otherwise put a photo in the album itself, and then change it.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use lightcraft_provider::{Ability, Change, EditError, EditState, Editor, Organizer, PhotoLibrary, Settings};

use super::{Host, MAX_SETTINGS, Refusal, WritePass};
use crate::personal::{ALBUM, LIVE_BUNDLE, MOST, check};
use crate::{Access, PhotosLibrary};

/// The library that is open in Photos, where the photos of [`ALBUM`] may be changed.
pub struct Live<P> {
    photos: P,
    host: Box<dyn Host + Send + Sync>,
}

/// Lists what is allowed, so that a new kind of change is refused until someone adds it here.
fn may_ask(change: &Change) -> bool {
    matches!(
        change,
        Change::Rating { .. }
            | Change::Favourite { .. }
            | Change::Caption { .. }
            | Change::Keywords { .. }
            | Change::Created { .. }
            | Change::Location { .. }
    )
}

impl<P: PhotosLibrary> Live<P> {
    /// `photos` is called only after the checks that need no PhotoKit.
    pub fn open(host: impl Host + Send + Sync + 'static, photos: impl FnOnce() -> P) -> Result<Self, Refusal> {
        check(&host, LIVE_BUNDLE)?;
        let mut photos = photos();
        match photos.request_access() {
            Access::Authorized => Ok(Self { photos, host: Box::new(host) }),
            other => Err(Refusal::Access(other)),
        }
    }

    fn accessible(&self) -> Result<(), Refusal> {
        match self.photos.access() {
            Access::Authorized => Ok(()),
            other => Err(Refusal::Access(other)),
        }
    }

    /// Checks 1 to 4, right before writing to `ids`.
    fn clear_write<'a>(&self, ids: &[&'a str]) -> Result<WritePass<'a>, Refusal> {
        check(&*self.host, LIVE_BUNDLE)?;
        self.accessible()?;
        let albums = self.photos.albums().map_err(Refusal::Photos)?;
        let mut named = albums.iter().filter(|a| a.title == ALBUM && !a.folder && !a.read_only);
        let (Some(album), None) = (named.next(), named.next()) else { return Err(Refusal::NoLiveAlbum) };
        let may = self.photos.album_assets(&album.id).map_err(Refusal::Photos)?;
        if may.len() > MOST {
            return Err(Refusal::LiveAlbumTooLarge(may.len()));
        }
        if ids.is_empty() || !ids.iter().all(|id| may.iter().any(|m| m == id)) {
            return Err(Refusal::NotInLiveAlbum);
        }
        Ok(WritePass { ids: ids.to_vec() })
    }

    fn change_content(&self, id: &str, edit: Option<(&Path, &Settings)>, on: &str, cancel: &AtomicBool) -> Result<(), EditError> {
        let clear = || self.clear_write(&[id]).map_err(|e| EditError::Failed(e.to_string()));
        // (now as well: nothing is prepared for a photo that may not be written to)
        clear()?;
        self.photos.change_content(id, edit, on, &clear, cancel)
    }
}

impl<P: PhotosLibrary> Editor for Live<P> {
    fn limit(&self) -> usize {
        MAX_SETTINGS
    }
    fn state(&self, id: &str, cancel: &AtomicBool) -> Result<EditState, EditError> {
        self.photos.edit_state(id, cancel)
    }
    fn is_ours(&self, id: &str) -> bool {
        self.photos.is_ours(id)
    }
    fn save(&self, id: &str, picture: &Path, settings: &Settings, on: &str, cancel: &AtomicBool) -> Result<(), EditError> {
        if settings.data.len() > MAX_SETTINGS {
            return Err(EditError::TooLarge);
        }
        self.change_content(id, Some((picture, settings)), on, cancel)
    }
    fn revert(&self, id: &str, on: &str, cancel: &AtomicBool) -> Result<(), EditError> {
        self.change_content(id, None, on, cancel)
    }
}

impl<P: PhotosLibrary> Organizer for Live<P> {
    fn abilities(&self) -> &[Ability] {
        use Ability::*;
        &[Rating, Favourite, Caption, Keywords, Created, Location]
    }
    fn change(&self, change: &Change) -> Result<Option<String>, EditError> {
        if !may_ask(change) {
            return Err(EditError::Failed("this build of LightCraft deletes nothing, and changes no albums".into()));
        }
        if change.ids().len() > MOST {
            // (some of them can't be in the album. Any other answer has the caller try them one at a time, all the library perhaps)
            return Err(EditError::Declined);
        }
        let ids: Vec<&str> = change.ids().iter().map(String::as_str).collect();
        let clear = || self.clear_write(&ids).map_err(|e| EditError::Failed(e.to_string()));
        clear()?;
        self.photos.organize(change, &clear)
    }
}

impl<P: PhotosLibrary> PhotoLibrary for Live<P> {
    fn editor(&self) -> Option<&dyn Editor> {
        Some(self)
    }
    fn organizer(&self) -> Option<&dyn Organizer> {
        Some(self)
    }
    /// Without access PhotoKit answers with an empty library, which would look as if every photo had been deleted.
    fn check(&self) -> Result<(), String> {
        self.accessible().map_err(|e| e.to_string())
    }
    crate::contract::reads_through!(photos);
}

#[cfg(test)]
mod tests {
    use lightcraft_provider::Album;

    use super::*;
    use crate::guard::TEST_BUNDLE;
    use crate::personal::VIEWER_BUNDLE;
    use crate::personal::tests::Process;
    use crate::standin::{Cloud, StandIn};

    fn album(id: &str, title: &str) -> Album {
        Album { id: id.into(), title: title.into(), ..Album::default() }
    }

    /// A library with `inside` photos in the album, and one, `other`, that is not.
    fn library(inside: usize) -> StandIn {
        let mut photos = StandIn::default();
        let ids: Vec<String> = (0..inside).map(|n| photos.lib.add(&format!("in-{n}.jpg"), b"", Cloud::Here)).collect();
        photos.lib.add("other.jpg", b"", Cloud::Here);
        photos.lib.albums = vec![album("holiday", "Holiday"), album("live", ALBUM)];
        photos.lib.members.push(("live".into(), ids));
        photos
    }

    fn open(photos: StandIn) -> Live<StandIn> {
        Live::open(Process::of(LIVE_BUNDLE), || photos).unwrap()
    }

    fn id(live: &Live<StandIn>, name: &str) -> String {
        live.photos.lib.items.iter().find(|i| i.asset.file_name == name).unwrap().asset.id.clone()
    }

    /// Rate, edit and revert `id`: all of it is done, or none is and nothing was written.
    fn can_change(live: &Live<StandIn>, id: &str) -> bool {
        live.photos.written.lock().unwrap().clear();
        let (cancel, settings) = (AtomicBool::new(false), Settings { version: "1".into(), data: vec![1] });
        let answers = [
            live.change(&Change::Rating { ids: vec![id.into()], stars: 5 }).is_ok(),
            live.save(id, Path::new("x.jpg"), &settings, "", &cancel).is_ok(),
            live.revert(id, "", &cancel).is_ok(),
        ];
        let written = live.photos.written.lock().unwrap().len();
        assert_eq!(answers, [answers[0]; 3]);
        assert_eq!(written, if answers[0] { 3 } else { 0 });
        answers[0]
    }

    #[test]
    fn only_the_photos_in_the_album_can_be_changed() {
        let live = open(library(2));
        let (inside, other) = (id(&live, "in-0.jpg"), id(&live, "other.jpg"));
        assert!(can_change(&live, &inside));
        assert!(!can_change(&live, &other));
        assert!(live.change(&Change::Rating { ids: vec![inside, other], stars: 1 }).is_err(), "one that is not refuses the change");
        assert!(live.change(&Change::Rating { ids: vec![], stars: 1 }).is_err());
        let many = vec![id(&live, "in-0.jpg"); MOST + 1];
        assert_eq!(live.change(&Change::Rating { ids: many, stars: 1 }), Err(EditError::Declined), "not tried one at a time");
    }

    #[test]
    fn an_album_that_is_missing_doubled_or_too_large_lets_nothing_be_changed() {
        let try_with = |photos: StandIn| {
            let live = open(photos);
            let inside = id(&live, "in-0.jpg");
            can_change(&live, &inside)
        };
        assert!(try_with(library(MOST)));
        assert!(!try_with(library(MOST + 1)));
        let altered = |alter: fn(&mut Vec<Album>)| {
            let mut photos = library(1);
            alter(&mut photos.lib.albums);
            try_with(photos)
        };
        assert!(!altered(|a| a.truncate(1)), "no album");
        assert!(!altered(|a| a.push(album("second", ALBUM))), "two of them");
        assert!(!altered(|a| a[1].read_only = true), "a shared one");
        assert!(!altered(|a| a[1].folder = true), "a folder");
    }

    #[test]
    fn a_photo_that_leaves_the_album_can_no_longer_be_changed() {
        let mut live = open(library(1));
        let inside = id(&live, "in-0.jpg");
        assert!(can_change(&live, &inside));
        live.photos.lib.members.clear();
        assert!(!can_change(&live, &inside));
    }

    #[test]
    fn nothing_is_deleted_and_no_album_is_touched() {
        let live = open(library(1));
        let (album, ids) = ("live".to_owned(), vec![id(&live, "in-0.jpg")]);
        let refused = [
            Change::Delete { ids: ids.clone() },
            Change::AddToAlbum { album: album.clone(), ids: vec![id(&live, "other.jpg")] },
            Change::RemoveFromAlbum { album: album.clone(), ids },
            Change::NewAlbum { title: ALBUM.into(), folder: false, parent: None },
            Change::RenameAlbum { album: "holiday".into(), title: ALBUM.into() },
            Change::DeleteAlbum { album },
        ];
        for change in refused {
            assert!(live.change(&change).is_err(), "{change:?}");
        }
        assert!(live.photos.written.lock().unwrap().is_empty());
        for not in [Ability::Delete, Ability::Albums, Ability::Folders] {
            assert!(!live.abilities().contains(&not), "{not:?}");
        }
    }

    #[test]
    fn only_its_own_build_opens_it_and_only_with_access() {
        for bundle in [VIEWER_BUNDLE, TEST_BUNDLE, "ai.storyteller.lightcraft"] {
            let refused = Live::open(Process::of(bundle), || -> StandIn { panic!("PhotoKit was reached") }).err();
            assert_eq!(refused, Some(Refusal::NotLive));
        }
        let mut live = open(library(1));
        let inside = id(&live, "in-0.jpg");
        live.photos.access = Access::Limited;
        assert!(live.check().is_err());
        assert!(!can_change(&live, &inside));
    }
}
