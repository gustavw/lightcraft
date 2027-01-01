//! A person's own library, only to look at (APPLE_PHOTOS_SPEC.md 3.6).
//!
//! A build of its own opens it, never the test build and never an ordinary one. That nothing is changed doesn't rest
//! on a check that could be forgotten: [`Viewer`] offers neither an editor nor an organizer, it knows its library by
//! traits that only read, and every write in `imp` wants a pass that only [`crate::guard`] hands out.
//!
//! PhotoKit has no access for reading alone, so macOS asks for full access here too.

use lightcraft_provider::PhotoLibrary;

use crate::guard::{Host, Refusal};
use crate::personal::{VIEWER_BUNDLE, check};
use crate::{Access, AskAccess};

/// The library that is open in Photos, to look at.
pub struct Viewer<P> {
    photos: P,
}

impl<P: PhotoLibrary + AskAccess> Viewer<P> {
    /// `photos` is called only after the checks that need no PhotoKit.
    pub fn open(host: &impl Host, photos: impl FnOnce() -> P) -> Result<Self, Refusal> {
        check(host, VIEWER_BUNDLE)?;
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
    crate::contract::reads_through!(photos);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::personal::tests::Process;
    use crate::standin::StandIn;

    const VIEWER: fn() -> Process = || Process::of(VIEWER_BUNDLE);

    #[test]
    fn only_the_viewer_reaches_a_persons_library() {
        let refused = |host: Process| Viewer::open(&host, || -> StandIn { panic!("PhotoKit was reached") }).err();
        assert_eq!(refused(Process::of("ai.storyteller.lightcraft")), Some(Refusal::NotViewer));
        assert_eq!(refused(Process { own_settings: false, ..VIEWER() }), Some(Refusal::SharedSettings));
    }

    #[test]
    fn it_offers_no_way_to_change_anything() {
        let viewer = Viewer::open(&VIEWER(), StandIn::default).unwrap();
        assert!(viewer.editor().is_none() && viewer.organizer().is_none());
    }

    #[test]
    fn access_taken_away_is_not_an_empty_library() {
        for access in [Access::Denied, Access::Limited, Access::NotDetermined] {
            let photos = || StandIn { access, ..StandIn::default() };
            assert_eq!(Viewer::open(&VIEWER(), photos).err(), Some(Refusal::Access(access)));
            let mut viewer = Viewer::open(&VIEWER(), StandIn::default).unwrap();
            assert!(viewer.check().is_ok());
            viewer.photos.access = access;
            assert!(viewer.check().is_err());
        }
    }
}
