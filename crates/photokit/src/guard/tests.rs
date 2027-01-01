use std::cell::Cell;
use std::path::Path;

use lightcraft_provider::Album;

use super::*;
use crate::standin::{Cloud, StandIn};

#[derive(Clone)]
struct FakeHost {
    macos: u32,
    bundle: &'static str,
    usage: bool,
    account: Account,
}

impl Host for FakeHost {
    fn macos_major(&self) -> Option<u32> {
        Some(self.macos)
    }
    fn bundle_id(&self) -> Option<String> {
        Some(self.bundle.to_owned())
    }
    fn has_usage_description(&self) -> bool {
        self.usage
    }
    fn account(&self) -> Option<Account> {
        Some(self.account.clone())
    }
    fn has_own_settings(&self) -> bool {
        true
    }
}

/// A home folder that goes away with the test.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lightcraft-photokit-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn host(&self) -> FakeHost {
        let account = Account { uid: 777, name: TEST_ACCOUNT.into(), home: self.0.clone() };
        FakeHost { macos: MIN_MACOS, bundle: TEST_BUNDLE, usage: true, account }
    }
    fn file(&self) -> PathBuf {
        setup_file(&self.host().account)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn yes() -> Confirmed {
    Confirmed::by_user(true).unwrap()
}

/// The library after setup, as the next launch finds it.
fn registered(home: &Home) -> StandIn {
    let mut lib = StandIn::default();
    let setup = set_up(&home.host(), || std::mem::take(&mut lib), yes()).unwrap();
    lib.lib.albums.push(Album { id: setup.marker_id.clone().unwrap(), title: setup.marker_title, ..Default::default() });
    lib
}

/// `open` and `set_up` both refuse, and neither creates the PhotoKit side.
fn refused_before_photokit(host: &FakeHost) -> Refusal {
    let created = Cell::new(0);
    let photos = || {
        created.set(created.get() + 1);
        StandIn::default()
    };
    let opened = Library::open(host.clone(), photos).err().expect("open must refuse");
    let set = set_up(host, photos, yes()).expect_err("setup must refuse");
    assert_eq!(created.get(), 0, "PhotoKit was reached");
    assert_eq!(opened, set);
    assert!(opened.before_photokit());
    opened
}

#[test]
fn a_wrong_process_or_account_never_reaches_photokit() {
    let home = Home::new("process");
    registered(&home); // even with a valid setup file in place
    let account = |uid, name: &str| Account { uid, name: name.into(), home: home.0.clone() };
    let base = || home.host();
    assert_eq!(refused_before_photokit(&FakeHost { bundle: "ai.storyteller.lightcraft", ..base() }), Refusal::NotTestBuild);
    assert_eq!(refused_before_photokit(&FakeHost { account: account(777, "someone"), ..base() }), Refusal::WrongAccount);
    assert_eq!(refused_before_photokit(&FakeHost { account: account(0, TEST_ACCOUNT), ..base() }), Refusal::WrongAccount);
    assert_eq!(refused_before_photokit(&FakeHost { macos: MIN_MACOS - 1, ..base() }), Refusal::OldMacOs);
    assert_eq!(refused_before_photokit(&FakeHost { usage: false, ..base() }), Refusal::NoUsageDescription);
    // the setup file names another uid: an account made again under the same name
    let moved = refused_before_photokit(&FakeHost { account: account(778, TEST_ACCOUNT), ..base() });
    assert!(matches!(moved, Refusal::Setup(_)));
}

/// This test process is not the test build, so the real entry points refuse here as well.
#[cfg(target_os = "macos")]
#[test]
fn this_process_is_refused() {
    assert_eq!(crate::open().err(), Some(Refusal::NotTestBuild));
    assert_eq!(crate::open_viewer().err(), Some(Refusal::NotViewer));
    assert_eq!(crate::open_live().err(), Some(Refusal::NotLive));
    assert_eq!(crate::set_up(yes()).err(), Some(Refusal::NotTestBuild));
    // the way LightCraft takes
    use lightcraft_provider::Provider;
    let refused = Err(Refusal::NotTestBuild.to_string());
    assert_eq!((crate::ApplePhotos.available(), crate::ApplePhotos.open().map(drop)), (refused.clone(), refused));
}

#[test]
fn a_missing_damaged_or_altered_setup_file_never_reaches_photokit() {
    let home = Home::new("file");
    let open = |created: &Cell<bool>| {
        let r = Library::open(home.host(), || {
            created.set(true);
            StandIn::default()
        });
        r.err().expect("must refuse")
    };
    let created = Cell::new(false);
    assert!(matches!(open(&created), Refusal::Setup(_)), "no file");
    registered(&home);
    let good = std::fs::read_to_string(home.file()).unwrap();
    let edits: [(&str, &str); 4] =
        [("\"version\": 1", "\"version\": 2"), ("\"max_assets\": 100", "\"max_assets\": 100000"), ("LightCraft Test ", "Holiday "), ("{", "[")];
    for (from, to) in edits {
        assert!(good.contains(from), "{from} is in {good}");
        std::fs::write(home.file(), good.replacen(from, to, 1)).unwrap();
        assert!(matches!(open(&created), Refusal::Setup(_)), "{from} -> {to}");
    }
    assert!(!created.get(), "PhotoKit was reached");
}

#[test]
fn only_the_registered_library_opens() {
    let home = Home::new("library");
    let lib = registered(&home);
    assert!(Library::open(home.host(), || lib.clone()).is_ok());
    assert_eq!(Library::open(home.host(), StandIn::default).err(), Some(Refusal::NoMarker), "another library");
    let mut renamed = lib.clone();
    renamed.lib.albums[0].title.push('x');
    assert_eq!(Library::open(home.host(), || renamed).err(), Some(Refusal::NoMarker));
    let mut full = lib.clone();
    (0..=MAX_ASSETS).for_each(|i| drop(full.lib.add(&format!("{i}.jpg"), b"", Cloud::Here)));
    assert_eq!(Library::open(home.host(), || full).err(), Some(Refusal::TooManyAssets(MAX_ASSETS + 1)));
    for access in [Access::Limited, Access::Denied, Access::Restricted, Access::NotDetermined] {
        let partial = StandIn { access, ..lib.clone() };
        assert_eq!(Library::open(home.host(), || partial).err(), Some(Refusal::Access(access)), "a partial view can't be checked");
    }
}

#[test]
fn setup_takes_only_an_empty_library_and_only_once() {
    let home = Home::new("setup");
    assert_eq!(Confirmed::by_user(false).err(), Some(Refusal::NotConfirmed));
    let mut used = StandIn::default();
    used.lib.add("holiday.jpg", b"", Cloud::Here);
    assert_eq!(set_up(&home.host(), || used, yes()), Err(Refusal::NotEmpty));
    let mut album = StandIn::default();
    album.lib.albums = vec![Album { id: "a".into(), title: "Holiday".into(), ..Default::default() }];
    assert_eq!(set_up(&home.host(), || album, yes()), Err(Refusal::NotEmpty));
    assert!(!home.file().exists(), "a refused setup leaves no file");
    registered(&home);
    assert_eq!(set_up(&home.host(), StandIn::default, yes()), Err(Refusal::AlreadySetUp));
}

#[test]
fn a_setup_that_stopped_half_way_is_finished_by_the_next() {
    let home = Home::new("half");
    let refuses = StandIn { refuse_changes: Some("no".into()), ..StandIn::default() };
    assert_eq!(set_up(&home.host(), || refuses, yes()), Err(Refusal::Photos("no".into())));
    assert!(matches!(Library::open(home.host(), StandIn::default).err(), Some(Refusal::Setup(_))), "not usable yet");
    // the album was made, but the program ended before it was noted
    let title = read_setup(&home.host().account).unwrap().unwrap().marker_title;
    let mut made = StandIn::default();
    made.lib.albums = vec![Album { id: "made".into(), title, ..Default::default() }];
    let setup = set_up(&home.host(), || made.clone(), yes()).unwrap();
    assert_eq!(setup.marker_id.as_deref(), Some("made"), "the album is used, not made twice");
    assert!(Library::open(home.host(), || made).is_ok());
}

#[test]
fn only_registered_test_photos_can_be_written() {
    let home = Home::new("write");
    let mut lib = registered(&home);
    let known = lib.lib.add("DC-S1RM2_4x3.RW2", b"", Cloud::Here);
    let files: BTreeSet<String> = ["DC-S1RM2_4x3.RW2".to_owned()].into();
    let mut open = Library::open(home.host(), || lib.clone()).unwrap();
    assert!(open.clear_write(&home.host(), &[&known]).is_err(), "not registered yet");
    assert_eq!(open.register(&files), Ok(1));
    assert_eq!(open.clear_write(&home.host(), &[&known]).unwrap().ids(), [known.as_str()]);
    assert_eq!(open.clear_write(&home.host(), &[&known, "other"]).err(), Some(Refusal::UnknownAsset("other".into())));
    let elsewhere = FakeHost { account: Account { name: "someone".into(), ..home.host().account }, ..home.host() };
    assert_eq!(open.clear_write(&elsewhere, &[&known]).err(), Some(Refusal::WrongAccount));
    // the library behind an open handle becomes another one: what LightCraft uses says so too
    assert_eq!(PhotoLibrary::check(&open), Ok(()));
    open.photos.lib.albums.clear();
    assert_eq!(PhotoLibrary::check(&open), Err(Refusal::NoMarker.to_string()));
    assert_eq!(open.clear_write(&home.host(), &[&known]).err(), Some(Refusal::NoMarker));

    lib.lib.add("my-own-photo.jpg", b"", Cloud::Here);
    let mut open = Library::open(home.host(), || lib).unwrap();
    assert_eq!(open.register(&files), Err(Refusal::UnknownAsset("my-own-photo.jpg".into())));
    std::fs::remove_file(home.file()).unwrap();
    assert!(matches!(open.clear_write(&home.host(), &[&known]).err(), Some(Refusal::Setup(_))), "the setup was withdrawn");
    assert!(!Path::new(&home.file()).exists());
}

#[test]
fn edits_and_reverts_pass_the_guard() {
    let home = Home::new("edits");
    let mut lib = registered(&home);
    let known = lib.lib.add("a.jpg", b"", Cloud::Here);
    let written = lib.written.clone();
    let mut open = Library::open(home.host(), || lib).unwrap();
    open.register(&["a.jpg".to_owned()].into()).unwrap();
    let settings = Settings { version: "1".into(), data: vec![1] };
    let both = |open: &Library<StandIn>, id: &str| {
        let (editor, go) = (open.editor().unwrap(), AtomicBool::new(false));
        [editor.save(id, Path::new("a.jpg"), &settings, "", &go).is_ok(), editor.revert(id, "", &go).is_ok()]
    };
    assert_eq!(both(&open, "other"), [false; 2], "not a test photo");
    assert_eq!(both(&open, &known), [true; 2]);
    assert_eq!(*written.lock().unwrap(), [known.clone(), known.clone()]);
    open.photos.lib.albums.clear();
    assert_eq!(both(&open, &known), [false; 2], "another library");
    assert_eq!(written.lock().unwrap().len(), 2, "nothing more was written");
}

#[test]
fn changes_reach_only_test_photos_and_never_the_marker_album() {
    let home = Home::new("changes");
    let mut lib = registered(&home);
    let known = lib.lib.add("a.jpg", b"", Cloud::Here);
    let marker = lib.lib.albums[0].id.clone();
    let written = lib.written.clone();
    let mut open = Library::open(home.host(), || lib).unwrap();
    open.register(&["a.jpg".to_owned()].into()).unwrap();
    let ok = |open: &Library<StandIn>, change: Change| open.organizer().unwrap().change(&change).is_ok();
    let delete = |ids: &[&str]| Change::Delete { ids: ids.iter().map(|id| id.to_string()).collect() };
    assert!(!ok(&open, delete(&[&known, "other"])), "one is not a test photo");
    assert!(!ok(&open, Change::DeleteAlbum { album: marker.clone() }));
    assert!(!ok(&open, Change::AddToAlbum { album: marker, ids: vec![known.clone()] }));
    assert!(written.lock().unwrap().is_empty());
    assert!(ok(&open, delete(&[&known])) && ok(&open, Change::DeleteAlbum { album: "mine".into() }));
    open.photos.lib.albums.clear();
    assert!(!ok(&open, Change::NewAlbum { title: "A".into(), folder: false, parent: None }), "another library");
    assert_eq!(written.lock().unwrap().len(), 2);
}
