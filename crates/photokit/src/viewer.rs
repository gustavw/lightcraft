//! A person's own library, only to look at (APPLE_PHOTOS_SPEC.md 3.6).
//!
//! A build of its own opens it, never the test build and never an ordinary one. That nothing is changed doesn't rest
//! on a check that could be forgotten: [`Viewer`] offers neither an editor nor an organizer, it knows its library by
//! traits that only read, and every write in `imp` wants a pass that only the test library's guard hands out.
//!
//! PhotoKit has no access for reading alone, so macOS asks for full access here too.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use lightcraft_provider::{Album, Asset, Changes, FetchError, PhotoLibrary};

use crate::guard::{Host, MIN_MACOS, Refusal};
use crate::{Access, AskAccess};

/// The bundle identifier of the build that looks at a person's own library.
pub const VIEWER_BUNDLE: &str = "io.github.gustavw.lightcraft-photos-viewer";

/// Where the viewer of the person whose home is `home` keeps its settings and its libraries. The build script starts it
/// with these (`tools/photos-test-app.sh`).
pub fn own_folders(home: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let own = home.join("Library/Application Support/LightCraft Photos Viewer");
    (own.join("Settings"), own.join("LightCraft Library"))
}

/// Whether this process may go on at all: asked before it opens settings, a log or a library. Started in another way
/// than from its bundle, or told to open something, the viewer would use an installed LightCraft's. Any other build may.
pub fn may_start(host: &impl Host, arguments: usize) -> Result<(), Refusal> {
    if host.bundle_id().as_deref() != Some(VIEWER_BUNDLE) || (host.has_own_settings() && arguments == 0) {
        Ok(())
    } else {
        Err(Refusal::SharedSettings)
    }
}

/// What needs no PhotoKit: the process is the viewer, with settings and libraries of its own.
pub fn preflight(host: &impl Host) -> Result<(), Refusal> {
    if host.bundle_id().as_deref() != Some(VIEWER_BUNDLE) {
        return Err(Refusal::NotViewer);
    }
    if host.account().is_none_or(|a| a.uid == 0) {
        return Err(Refusal::WrongAccount);
    }
    if host.macos_major().is_none_or(|v| v < MIN_MACOS) {
        return Err(Refusal::OldMacOs);
    }
    if !host.has_usage_description() {
        return Err(Refusal::NoUsageDescription);
    }
    if !host.has_own_settings() {
        return Err(Refusal::SharedSettings);
    }
    Ok(())
}

/// The library that is open in Photos, to look at.
pub struct Viewer<P> {
    photos: P,
}

impl<P: PhotoLibrary + AskAccess> Viewer<P> {
    /// `photos` is called only after [`preflight`].
    pub fn open(host: &impl Host, photos: impl FnOnce() -> P) -> Result<Self, Refusal> {
        preflight(host)?;
        let mut photos = photos();
        match photos.request_access() {
            Access::Authorized => Ok(Self { photos }),
            other => Err(Refusal::Access(other)),
        }
    }
}

impl<P: PhotoLibrary + AskAccess> PhotoLibrary for Viewer<P> {
    /// Without access PhotoKit answers with an empty library, which would look as if every photo had been deleted.
    fn check(&self) -> Result<(), String> {
        match self.photos.access() {
            Access::Authorized => Ok(()),
            other => Err(Refusal::Access(other).to_string()),
        }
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
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::guard::{Account, TEST_BUNDLE};
    use crate::standin::StandIn;

    #[derive(Clone)]
    struct Process {
        bundle: &'static str,
        uid: u32,
        macos: u32,
        usage: bool,
        own_settings: bool,
    }

    const VIEWER: Process = Process { bundle: VIEWER_BUNDLE, uid: 501, macos: MIN_MACOS, usage: true, own_settings: true };

    impl Host for Process {
        fn macos_major(&self) -> Option<u32> {
            Some(self.macos)
        }
        fn bundle_id(&self) -> Option<String> {
            Some(self.bundle.into())
        }
        fn has_usage_description(&self) -> bool {
            self.usage
        }
        fn account(&self) -> Option<Account> {
            Some(Account { uid: self.uid, name: "someone".into(), home: PathBuf::new() })
        }
        fn has_own_settings(&self) -> bool {
            self.own_settings
        }
    }

    #[test]
    fn only_the_viewer_reaches_a_persons_library() {
        let refused = |host: Process| Viewer::open(&host, || -> StandIn { panic!("PhotoKit was reached") }).err();
        assert_eq!(refused(Process { bundle: TEST_BUNDLE, ..VIEWER }), Some(Refusal::NotViewer));
        assert_eq!(refused(Process { bundle: "ai.storyteller.lightcraft", ..VIEWER }), Some(Refusal::NotViewer));
        assert_eq!(refused(Process { uid: 0, ..VIEWER }), Some(Refusal::WrongAccount));
        assert_eq!(refused(Process { macos: MIN_MACOS - 1, ..VIEWER }), Some(Refusal::OldMacOs));
        assert_eq!(refused(Process { usage: false, ..VIEWER }), Some(Refusal::NoUsageDescription));
        assert_eq!(refused(Process { own_settings: false, ..VIEWER }), Some(Refusal::SharedSettings));
    }

    #[test]
    fn it_starts_only_with_its_own_settings_and_nothing_to_open() {
        assert_eq!(may_start(&VIEWER, 0), Ok(()));
        assert!(may_start(&VIEWER, 1).is_err());
        let shared = Process { own_settings: false, ..VIEWER };
        assert!(may_start(&shared, 0).is_err());
        assert_eq!(may_start(&Process { bundle: "ai.storyteller.lightcraft", ..shared }, 1), Ok(()));
    }

    #[test]
    fn it_offers_no_way_to_change_anything() {
        let viewer = Viewer::open(&VIEWER, StandIn::default).unwrap();
        assert!(viewer.editor().is_none() && viewer.organizer().is_none());
    }

    #[test]
    fn access_taken_away_is_not_an_empty_library() {
        for access in [Access::Denied, Access::Limited, Access::NotDetermined] {
            let photos = || StandIn { access, ..StandIn::default() };
            assert_eq!(Viewer::open(&VIEWER, photos).err(), Some(Refusal::Access(access)));
            let mut viewer = Viewer::open(&VIEWER, StandIn::default).unwrap();
            assert!(viewer.check().is_ok());
            viewer.photos.access = access;
            assert!(viewer.check().is_err());
        }
    }
}
