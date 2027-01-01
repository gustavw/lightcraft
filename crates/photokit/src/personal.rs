//! The builds that open a person's own library: [`crate::viewer`], which can't change it, and [`crate::guard::live`],
//! which may change a few photos. Each has its own bundle identifier, and its own folder for settings and libraries.

use std::path::{Path, PathBuf};

use crate::guard::{Account, Host, MIN_MACOS, Refusal};

/// The bundle identifier of the build that looks at a person's own library.
pub const VIEWER_BUNDLE: &str = "io.github.gustavw.lightcraft-photos-viewer";
/// The bundle identifier of the build that may change the photos of one album in it.
pub const LIVE_BUNDLE: &str = "io.github.gustavw.lightcraft-photos-live";

/// The album whose photos that build may change.
pub const ALBUM: &str = "LightCraft Live";
/// The most photos it may hold. With more, none of them is changed.
pub const MOST: usize = 20;

/// Where the build `bundle` of the person whose home is `home` keeps its settings and its libraries. The build script
/// starts it with these (`tools/photos-test-app.sh`). `None` for any other build.
pub fn own_folders(home: &Path, bundle: &str) -> Option<(PathBuf, PathBuf)> {
    let name = match bundle {
        VIEWER_BUNDLE => "LightCraft Photos Viewer",
        LIVE_BUNDLE => "LightCraft Photos Live",
        _ => return None,
    };
    let own = home.join("Library/Application Support").join(name);
    Some((own.join("Settings"), own.join("LightCraft Library")))
}

/// Whether the process is one of these builds.
pub fn is_personal(host: &(impl Host + ?Sized)) -> bool {
    host.bundle_id().is_some_and(|b| b == VIEWER_BUNDLE || b == LIVE_BUNDLE)
}

/// Whether this process may go on at all: asked before it opens settings, a log or a library. Started in another way
/// than from its bundle, or told to open something, it would use an installed LightCraft's. Any other build may.
pub fn may_start(host: &impl Host, arguments: usize) -> Result<(), Refusal> {
    if !is_personal(host) || (host.has_own_settings() && arguments == 0) { Ok(()) } else { Err(Refusal::SharedSettings) }
}

/// What needs no PhotoKit: the process is the build `bundle`, with settings and libraries of its own.
pub(crate) fn check(host: &(impl Host + ?Sized), bundle: &str) -> Result<Account, Refusal> {
    if host.bundle_id().as_deref() != Some(bundle) {
        return Err(if bundle == LIVE_BUNDLE { Refusal::NotLive } else { Refusal::NotViewer });
    }
    let account = host.account().filter(|a| a.uid != 0).ok_or(Refusal::WrongAccount)?;
    if host.macos_major().is_none_or(|v| v < MIN_MACOS) {
        return Err(Refusal::OldMacOs);
    }
    if !host.has_usage_description() {
        return Err(Refusal::NoUsageDescription);
    }
    if !host.has_own_settings() {
        return Err(Refusal::SharedSettings);
    }
    Ok(account)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::guard::TEST_BUNDLE;

    #[derive(Clone)]
    pub(crate) struct Process {
        pub bundle: &'static str,
        pub uid: u32,
        pub macos: u32,
        pub usage: bool,
        pub own_settings: bool,
    }

    impl Process {
        pub fn of(bundle: &'static str) -> Self {
            Self { bundle, uid: 501, macos: MIN_MACOS, usage: true, own_settings: true }
        }
    }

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
    fn neither_build_stands_in_for_another() {
        let of = Process::of;
        for (bundle, other) in [(VIEWER_BUNDLE, LIVE_BUNDLE), (LIVE_BUNDLE, VIEWER_BUNDLE)] {
            assert!(check(&of(bundle), bundle).is_ok());
            for not in [other, TEST_BUNDLE, "ai.storyteller.lightcraft"] {
                assert!(check(&of(not), bundle).is_err(), "{not} as {bundle}");
            }
            assert_eq!(check(&Process { uid: 0, ..of(bundle) }, bundle), Err(Refusal::WrongAccount));
            assert_eq!(check(&Process { macos: MIN_MACOS - 1, ..of(bundle) }, bundle), Err(Refusal::OldMacOs));
            assert_eq!(check(&Process { usage: false, ..of(bundle) }, bundle), Err(Refusal::NoUsageDescription));
            assert_eq!(check(&Process { own_settings: false, ..of(bundle) }, bundle), Err(Refusal::SharedSettings));
        }
        let home = Path::new("/home");
        assert_ne!(own_folders(home, VIEWER_BUNDLE), own_folders(home, LIVE_BUNDLE));
        assert_eq!(own_folders(home, TEST_BUNDLE), None);
    }

    #[test]
    fn they_start_only_with_their_own_settings_and_nothing_to_open() {
        for bundle in [VIEWER_BUNDLE, LIVE_BUNDLE] {
            let shared = Process { own_settings: false, ..Process::of(bundle) };
            assert_eq!(may_start(&Process::of(bundle), 0), Ok(()));
            assert!(may_start(&Process::of(bundle), 1).is_err());
            assert!(may_start(&shared, 0).is_err());
            assert_eq!(may_start(&Process { bundle: "ai.storyteller.lightcraft", ..shared }, 1), Ok(()));
        }
    }
}
