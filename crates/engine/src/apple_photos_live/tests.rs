use std::path::PathBuf;
use std::time::{Duration, Instant};

use lightcraft_catalog::Flag;
use serde_json::json;

use super::photokit::guard::{Account, Confirmed, Host, Library, MIN_MACOS, TEST_ACCOUNT, TEST_BUNDLE, set_up};
use super::photokit::standin::{Cloud, StandIn};
use super::photokit::{Access, Album, Asset, Changes, PhotosLibrary, PictureError, Refusal};
use super::sync::{Applied, State};
use super::worker::{Event, Live, Wanted};
use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lightcraft-photos-live-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn library(&self) -> PathBuf {
        self.0.join(LIBRARY_NAME)
    }
    fn session(&self) -> Session {
        let mut s = Session::new();
        s.open_library(self.library(), false).unwrap();
        s
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Host for Dir {
    fn macos_major(&self) -> Option<u32> {
        Some(MIN_MACOS)
    }
    fn bundle_id(&self) -> Option<String> {
        Some(TEST_BUNDLE.into())
    }
    fn has_usage_description(&self) -> bool {
        true
    }
    fn account(&self) -> Option<Account> {
        Some(Account { uid: 777, name: TEST_ACCOUNT.into(), home: self.0.clone() })
    }
}

/// The stand-in library shared with the test, which plays the other app.
#[derive(Clone)]
struct Shared(std::sync::Arc<std::sync::Mutex<StandIn>>);

impl Shared {
    fn edit<T>(&self, f: impl FnOnce(&mut StandIn) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }
}

impl PhotosLibrary for Shared {
    fn request_access(&mut self) -> Access {
        self.edit(|l| l.request_access())
    }
    fn asset_count(&self) -> usize {
        self.edit(|l| l.asset_count())
    }
    fn assets(&self, start: usize, limit: usize) -> Vec<Asset> {
        self.edit(|l| l.assets(start, limit))
    }
    fn asset_ids(&self) -> Vec<String> {
        self.edit(|l| l.asset_ids())
    }
    fn favourites(&self) -> Vec<String> {
        self.edit(|l| l.favourites())
    }
    fn assets_by_id(&self, ids: &[String]) -> Vec<Asset> {
        self.edit(|l| l.assets_by_id(ids))
    }
    fn albums(&self) -> Vec<Album> {
        self.edit(|l| l.albums())
    }
    fn album_assets(&self, album: &str) -> Vec<String> {
        self.edit(|l| l.album_assets(album))
    }
    fn change_token(&self) -> Result<Vec<u8>, String> {
        self.edit(|l| l.change_token())
    }
    fn changes_since(&self, token: &[u8]) -> Option<Changes> {
        self.edit(|l| l.changes_since(token))
    }
    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, PictureError> {
        self.edit(|l| l.picture(id, long_edge))
    }
    fn create_album(&mut self, title: &str) -> Result<String, String> {
        self.edit(|l| l.create_album(title))
    }
}

/// A registered stand-in library.
fn photos(dir: &Dir) -> Shared {
    let shared = Shared(Default::default());
    let library = shared.clone();
    set_up(dir, move || library, Confirmed::by_user(true).unwrap()).unwrap();
    shared
}

fn start(dir: &Dir, photos: &Shared, token: Vec<u8>) -> Live {
    let photos = photos.clone();
    let host = Dir(dir.0.clone());
    Live::start(
        move || {
            let host = std::mem::ManuallyDrop::new(host); // the test's own `Dir` removes the folder
            Library::open(&*host, || photos)
        },
        token,
        || (),
    )
    .unwrap()
}

/// Apply what the thread says until `done`.
fn until(s: &mut Session, live: &Live, mut done: impl FnMut(&Event) -> bool) -> Applied {
    let mut sum = Applied::default();
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(Instant::now() < end, "the thread said nothing");
        let Some(e) = live.poll() else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        let last = done(&e);
        match e {
            Event::Sync(batch) => {
                let a = s.apply_apple_photos(*batch).unwrap();
                sum = Applied { added: sum.added + a.added, updated: sum.updated + a.updated, removed: sum.removed + a.removed };
            }
            Event::Refused(why) if !last => panic!("refused: {why}"),
            _ => {}
        }
        if last {
            return sum;
        }
    }
}

fn up_to_date(e: &Event) -> bool {
    matches!(e, Event::UpToDate)
}

/// Follow Photos from where the library was left.
fn sync(dir: &Dir, s: &mut Session, photos: &Shared) -> Applied {
    let live = start(dir, photos, State::load(&dir.library()).token);
    until(s, &live, up_to_date)
}

fn photo<'a>(s: &'a Session, asset: &str) -> &'a Photo {
    s.catalog.photos().find(|p| asset_of(p).as_deref() == Some(asset)).expect("a record of the asset")
}

fn album_names(s: &Session, asset: &str) -> Vec<String> {
    let id = photo(s, asset).id;
    s.catalog.albums().filter(|a| a.photos.contains(&id)).map(|a| a.name.clone()).collect()
}

fn png(w: usize, h: usize) -> Vec<u8> {
    let image = lightcraft_raster::Rgba8 { width: w, height: h, data: vec![[200, 90, 30, 255]; w * h] };
    lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&image), &Default::default()).unwrap()
}

#[test]
fn an_asset_identifier_survives_being_part_of_a_path() {
    let lib = Path::new("/x").join(LIBRARY_NAME);
    for (id, name) in [("AB12-F/L0/001", "P1.RW2"), ("a_%/../é", "../../etc/passwd"), ("//", "..")] {
        let path = original_path(&lib, id, name);
        assert!(path.starts_with(lib.join(ORIGINALS)) && !path.components().any(|c| c.as_os_str() == ".."), "{path:?}");
        let p = Photo::new(lightcraft_catalog::PhotoId(1), Source::File { path: path.to_string_lossy().into() }, name, "", 1, 1, "");
        assert_eq!(asset_of(&p).as_deref(), Some(id));
    }
    let own = Photo::new(lightcraft_catalog::PhotoId(1), Source::File { path: "/Users/a/b/c/d.jpg".into() }, "d.jpg", "", 1, 1, "");
    assert_eq!(asset_of(&own), None);
}

#[test]
fn the_library_shows_what_photos_holds_and_follows_it() {
    let dir = Dir::new("follow");
    let lib = photos(&dir);
    let (raw, pair, video, hidden) = lib.edit(|l| {
        let raw = l.add("P1.RW2", b"", Cloud::OnThisMac);
        let pair = l.add("P2.JPG", b"", Cloud::OnThisMac);
        l.change_elsewhere(&pair, |a| {
            a.raw_name = Some("P2.RW2".into());
            a.rating = 4;
            a.caption = "Harbour".into();
            a.keywords = vec!["sea".into()];
            a.location = Some((59.3, 18.1));
            a.favourite = true;
        });
        let video = l.add("V.MOV", b"", Cloud::OnThisMac);
        l.change_elsewhere(&video, |a| (a.video, a.duration) = (true, Some(2.0)));
        let hidden = l.add("H.JPG", b"", Cloud::OnThisMac);
        l.change_elsewhere(&hidden, |a| a.hidden = true);
        (raw, pair, video, hidden)
    });
    let mut s = dir.session();
    assert_eq!(sync(&dir, &mut s, &lib).added, 3);

    let p = photo(&s, &pair);
    assert_eq!((p.file_name.as_str(), p.rating, p.meta.caption.as_str()), ("P2.RW2", 4, "Harbour"), "a pair shows as its raw");
    assert_eq!((p.meta.gps, &p.meta.keywords), (Some((59.3, 18.1)), &vec!["sea".to_owned()]));
    assert!(photo(&s, &video).is_video());
    assert!(s.catalog.photos().all(|p| asset_of(p).as_deref() != Some(&*hidden)), "hidden photos stay hidden");
    assert_eq!(album_names(&s, &pair), ["Favourites"]);
    assert!(s.undo.is_empty(), "following Photos is nothing to undo");

    // the user's own mark, then changes in another app, seen by the next session
    s.execute("library.select", &json!({"ids": [photo(&s, &raw).id.0]})).unwrap();
    s.execute("photo.pick", &json!({})).unwrap();
    s.close_library().unwrap();
    drop(s);
    let before = lib.edit(|l| {
        l.change_elsewhere(&raw, |a| a.rating = 5);
        l.delete_elsewhere(&video);
        l.change_elsewhere(&pair, |a| a.favourite = false);
        l.history.len()
    });
    let mut s = dir.session();
    let done = sync(&dir, &mut s, &lib);
    assert_eq!((done.added, done.removed), (0, 1));
    assert_eq!((photo(&s, &raw).rating, photo(&s, &raw).flag), (5, Flag::Pick), "Photos' rating, and our own mark kept");
    assert!(photo(&s, &video).deleted && album_names(&s, &pair).is_empty());
    assert_eq!(sync(&dir, &mut s, &lib), Applied::default(), "nothing new");

    // the token expired: everything is compared, nothing is made twice
    lib.edit(|l| {
        l.change_elsewhere(&raw, |a| a.hidden = true);
        l.expired_before = before + 1;
    });
    assert_eq!(sync(&dir, &mut s, &lib), Applied { added: 0, updated: 0, removed: 1 });
    // the state file is lost: the same
    std::fs::remove_file(dir.library().join(STATE_FILE)).unwrap();
    assert_eq!(sync(&dir, &mut s, &lib), Applied::default());
    assert!(companion(&s).is_some());
}

#[test]
fn albums_and_folders_follow_photos() {
    let dir = Dir::new("albums");
    let lib = photos(&dir);
    let marker = lib.edit(|l| l.albums[0].clone());
    let [a, b] = lib.edit(|l| ["a.jpg", "b.jpg"].map(|n| l.add(n, b"", Cloud::OnThisMac)));
    let album = |id: &str, folder, parent: Option<&str>| Album { id: id.into(), title: id.to_uppercase(), folder, parent: parent.map(Into::into) };
    let set = |v: Vec<(Album, Vec<String>)>| lib.edit(|l| l.set_albums(std::iter::once((marker.clone(), vec![])).chain(v).collect()));
    set(vec![
        (album("outer", true, None), vec![]),
        (album("inner", true, Some("outer")), vec![]),
        (album("trip", false, Some("inner")), vec![b.clone(), a.clone()]),
    ]);
    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    let tree = |s: &Session| {
        let name = |id| s.catalog.album(id).map(|a| a.name.clone());
        let mut v: Vec<_> = s.catalog.albums().map(|a| (a.name.clone(), a.parent.and_then(name))).collect();
        v.retain(|(n, _)| !n.starts_with("LightCraft") && n != "Favourites");
        v.sort();
        v
    };
    let named = |n: &str, p: Option<&str>| (n.to_owned(), p.map(str::to_owned));
    assert_eq!(tree(&s), [named("INNER", Some("OUTER")), named("OUTER", None), named("TRIP", Some("INNER"))]);
    let trip = s.catalog.albums().find(|x| x.name == "TRIP").unwrap();
    assert_eq!(trip.photos, [photo(&s, &b).id, photo(&s, &a).id], "in album order");

    // turned inside out, then a folder removed from around an album that stays
    set(vec![
        (album("inner", true, None), vec![]),
        (album("outer", true, Some("inner")), vec![]),
        (album("trip", false, Some("outer")), vec![a.clone()]),
    ]);
    sync(&dir, &mut s, &lib);
    assert_eq!(tree(&s), [named("INNER", None), named("OUTER", Some("INNER")), named("TRIP", Some("OUTER"))]);
    set(vec![(album("trip", false, None), vec![a.clone()])]);
    sync(&dir, &mut s, &lib);
    assert_eq!(tree(&s), [named("TRIP", None)]);
}

#[test]
fn a_photo_without_its_original_shows_the_picture_from_photos() {
    let dir = Dir::new("stand-in");
    let lib = photos(&dir);
    let (good, offline) = lib.edit(|l| {
        let good = l.add("P1.RW2", b"", Cloud::OnThisMac);
        l.items[0].picture = png(60, 40);
        (good, l.add("P2.RW2", b"", Cloud::Offline))
    });
    let mut s = dir.session();
    let live = start(&dir, &lib, Vec::new());
    until(&mut s, &live, up_to_date);
    let want = |s: &Session, asset: &str| Wanted { asset: asset.into(), file: stand_in_path(s, photo(s, asset)).unwrap() };
    let (first, second) = (want(&s, &good), want(&s, &offline));
    live.want(first.clone());
    live.want(second.clone());
    let mut answers = Vec::new();
    until(&mut s, &live, |e| {
        if let Event::StandIn(w, r) = e {
            answers.push((w.clone(), r.is_ok()));
        }
        answers.len() == 2
    });
    assert!(answers.contains(&(first.clone(), true)) && answers.contains(&(second.clone(), false)), "{answers:?}");
    assert!(!second.file.exists());
    let id = photo(&s, &good).id;
    let thumb = s.thumb_job(id, 256).unwrap().run().rendered.unwrap();
    assert!(thumb.image.width > thumb.image.height, "the picture's shape");

    // edited in another app: another picture
    lib.edit(|l| l.change_elsewhere(&good, |_| ()));
    until(&mut s, &live, up_to_date);
    assert_ne!(want(&s, &good).file, first.file);
}

#[test]
fn the_thread_stops_when_the_library_is_no_longer_the_test_library() {
    let dir = Dir::new("swapped");
    let lib = photos(&dir);
    let mut s = dir.session();
    let live = start(&dir, &lib, Vec::new());
    until(&mut s, &live, up_to_date);
    lib.edit(|l| {
        l.albums.clear();
        l.add("private.jpg", b"", Cloud::OnThisMac);
    });
    let mut why = None;
    until(&mut s, &live, |e| {
        if let Event::Refused(r) = e {
            why = Some(r.clone());
        }
        why.is_some()
    });
    assert_eq!(why, Some(Refusal::NoMarker));
    assert_eq!(s.catalog.photos().count(), 0, "nothing of the other library was taken in");
}

#[test]
fn only_known_commands_run_on_apple_photos() {
    let dir = Dir::new("policy");
    let lib = photos(&dir);
    lib.edit(|l| l.add("a.jpg", b"", Cloud::OnThisMac));
    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    s.execute("library.selectAll", &json!({})).unwrap();
    let before = s.catalog.revision;
    for id in ["photo.rate", "photo.delete", "photo.trashFiles", "photo.relink", "album.create", "develop.set", "library.import", "photo.reload"] {
        assert!(crate::cmd::find_command(id).is_some(), "{id} exists");
        assert!(matches!(s.execute(id, &json!({})), Err(crate::EngineError::Disabled(..))), "{id}");
        assert!(s.execute_fn(id, |_| Ok(json!(null))).is_err(), "{id} by the app's own path");
    }
    assert_eq!(s.catalog.revision, before);
    s.execute("photo.reject", &json!({})).unwrap();
    assert!(!policy::allows("photo.addedNextYear"));

    let mut own = Session::with_demo();
    own.execute("library.select", &json!({"ids": [1]})).unwrap();
    own.execute("photo.rate", &json!({"rating": 3})).unwrap();
    assert!(own.apply_apple_photos(Default::default()).is_err(), "never into the user's own library");
}
