use std::path::PathBuf;
use std::time::{Duration, Instant};

use lightcraft_catalog::Flag;
use serde_json::json;

use super::cache::{Fetch, Job};
use super::provider::Album;
use super::provider::standin::{Cloud, NAME, Shared};
use super::provider::{Change, EditError, Edited, Settings};
use super::send::Next;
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
        self.0.join(folder_name(&Shared::default().info()))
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

fn start(dir: &Dir, photos: &Shared, token: Vec<u8>) -> Live {
    Live::start(Arc::new(photos.clone()), token, crate::smart::dir(&dir.library()), || ()).unwrap()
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
                let a = s.apply_linked(*batch).unwrap();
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

/// Follow the provider from where the library was left.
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
    let lib = Path::new("/x").join("lib");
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
fn the_library_shows_what_the_provider_holds_and_follows_it() {
    let dir = Dir::new("follow");
    let lib = Shared::default();
    let (raw, pair, video, hidden) = lib.edit(|l| {
        let raw = l.add("P1.RW2", b"", Cloud::Here);
        let pair = l.add("P2.JPG", b"", Cloud::Here);
        l.change_elsewhere(&pair, |a| {
            a.raw_name = Some("P2.RW2".into());
            a.rating = 4;
            a.caption = "Harbour".into();
            a.keywords = vec!["sea".into()];
            a.location = Some((59.3, 18.1));
            a.favourite = true;
        });
        let video = l.add("V.MOV", b"", Cloud::Here);
        l.change_elsewhere(&video, |a| (a.video, a.duration) = (true, Some(2.0)));
        let hidden = l.add("H.JPG", b"", Cloud::Here);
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
    assert!(linked(&s).is_some());
}

#[test]
fn albums_and_folders_follow_the_provider() {
    let dir = Dir::new("albums");
    let lib = Shared::default();
    let [a, b] = lib.edit(|l| ["a.jpg", "b.jpg"].map(|n| l.add(n, b"", Cloud::Here)));
    let album = |id: &str, folder, parent: Option<&str>| Album {
        id: id.into(),
        title: id.to_uppercase(),
        folder,
        parent: parent.map(Into::into),
        ..Album::default()
    };
    let set = |v: Vec<(Album, Vec<String>)>| lib.edit(|l| l.set_albums(v));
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
    let lib = Shared::default();
    let (good, offline) = lib.edit(|l| {
        let good = l.add("P1.RW2", b"", Cloud::Here);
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
fn the_thread_stops_when_another_library_is_open() {
    let dir = Dir::new("swapped");
    let lib = Shared::default();
    let mut s = dir.session();
    let live = start(&dir, &lib, Vec::new());
    until(&mut s, &live, up_to_date);
    lib.edit(|l| {
        l.swapped = true;
        l.add("private.jpg", b"", Cloud::Here);
    });
    let mut why = None;
    until(&mut s, &live, |e| {
        if let Event::Refused(r) = e {
            why = Some(r.clone());
        }
        why.is_some()
    });
    assert_eq!(s.catalog.photos().count(), 0, "nothing of the other library was taken in");
}

#[test]
fn only_known_commands_run_in_a_linked_library() {
    let dir = Dir::new("policy");
    let lib = Shared::default();
    lib.edit(|l| l.add("a.jpg", b"", Cloud::Here));
    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    s.execute("library.selectAll", &json!({})).unwrap();
    let all = s.execute("photo.allMetadata", &json!({})).unwrap();
    let note = all["note"].as_str().unwrap();
    assert!(note.contains(NAME) && !note.contains(ORIGINALS), "says where the original is, not a path: {note}");
    let before = s.catalog.revision;
    for id in ["album.move", "photo.delete", "photo.trashFiles", "photo.relink", "album.createSmart", "develop.set", "library.import", "photo.reload"]
    {
        assert!(crate::cmd::find_command(id).is_some(), "{id} exists");
        assert!(matches!(s.execute(id, &json!({})), Err(crate::EngineError::Disabled(..))), "{id}");
        assert!(s.execute_fn(id, |_| Ok(json!(null))).is_err(), "{id} by the app's own path");
    }
    assert_eq!(s.catalog.revision, before);
    // nobody sends changes: what the provider keeps is not changed here alone
    for (id, p) in [("photo.rate", json!({"rating": 3})), ("album.create", json!({"name": "New"}))] {
        assert!(matches!(s.execute(id, &p), Err(crate::EngineError::Disabled(..))), "{id}");
    }
    assert!(s.catalog.albums().all(|a| a.name != "New") && s.catalog.photos().all(|p| p.rating == 0));
    assert!(s.execute("edit.redo", &json!({})).is_err(), "nor by the way back");
    s.execute("photo.reject", &json!({})).unwrap();
    assert!(!policy::allows("photo.addedNextYear"));

    let mut own = Session::with_demo();
    own.execute("library.select", &json!({"ids": [1]})).unwrap();
    own.execute("photo.rate", &json!({"rating": 3})).unwrap();
    assert!(own.apply_linked(Default::default()).is_err(), "never into the user's own library");
}

#[test]
fn the_oldest_stand_ins_make_room_for_new_ones() {
    let dir = Dir::new("trim");
    let shard = dir.0.join("ab");
    std::fs::create_dir_all(&shard).unwrap();
    for (age, name) in [(30, "old.lcsp"), (20, "mid.lcsp"), (10, "new.lcsp"), (5, "half.part")] {
        std::fs::write(shard.join(name), [0; 100]).unwrap();
        let at = std::time::SystemTime::now() - Duration::from_secs(age);
        std::fs::File::options().write(true).open(shard.join(name)).unwrap().set_modified(at).unwrap();
    }
    let kept = [shard.join("mid.lcsp")].into();
    assert_eq!(super::cache::trim(&dir.0, 250, &kept), 200, "bytes left");
    let left = |n: &str| shard.join(n).exists();
    assert_eq!([left("old.lcsp"), left("mid.lcsp"), left("new.lcsp"), left("half.part")], [false, true, true, false]);
    super::cache::trim(&dir.0, 0, &kept);
    assert_eq!([left("mid.lcsp"), left("new.lcsp")], [true, false], "one in use stays, whatever the limit");
}

fn fetch(s: &mut Session, live: &Live, assets: &[&str], limit: u64, cancel: bool) -> super::cache::Fetched {
    let library = linked(s).unwrap().to_path_buf();
    let wanted = assets.iter().map(|a| Wanted { asset: (*a).into(), file: fetched_path(&library, photo(s, a)).unwrap() }).collect();
    let probe = crate::cmd::reload::file_probe(s).unwrap();
    let cancel = std::sync::Arc::new(cancel.into());
    assert!(live.run(Job::Fetch(Fetch { wanted, cancel, limit, dir: fetched_dir(&library), probe, keep: Default::default(), develop: false })));
    let mut answer = None;
    until(s, live, |e| {
        if let Event::Fetched(f) = e {
            answer = Some(f.clone());
        }
        answer.is_some()
    });
    answer.unwrap()
}

#[test]
fn an_original_is_fetched_whole_or_not_at_all() {
    let dir = Dir::new("fetch");
    let lib = Shared::default();
    let photo_file = png(60, 40);
    let size = photo_file.len() as u64;
    let [good, drops, offline, other] = lib.edit(|l| {
        let clouds = [Cloud::Downloads, Cloud::DropsAfter(9), Cloud::Offline, Cloud::Here];
        let ids = clouds.map(|c| l.add("P.png", &photo_file, c));
        l.change_elsewhere(&ids[0], |a| a.caption = "Harbour".into());
        ids
    });
    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    let live = start(&dir, &lib, Vec::new());
    until(&mut s, &live, up_to_date);
    let file = |s: &Session, a: &str| fetched_path(&dir.library(), photo(s, a)).unwrap();

    let done = fetch(&mut s, &live, &[&good, &drops, &offline], 10 * size, false);
    assert_eq!((done.fetched, done.failed.len(), done.cancelled, done.cached), (1, 2, false, size), "{done:?}");
    assert_eq!(std::fs::read(file(&s, &good)).unwrap(), photo_file);
    assert!([&drops, &offline].iter().all(|a| !file(&s, a).exists() && !file(&s, a).with_extension("part").exists()));
    assert!(!Path::new(photo(&s, &good).library_file().unwrap()).exists(), "the record is still shown as Photos shows it");
    assert_eq!(photo(&s, &good).meta.caption, "Harbour", "the caption stays Photos' own");
    assert!(readable(&s, photo(&s, &good)).is_some() && readable(&s, photo(&s, &drops)).is_none());

    assert!(fetch(&mut s, &live, &[&other], 10 * size, true).cancelled);
    assert!(!file(&s, &other).exists());
    // no room for both: the one used longest ago goes
    let done = fetch(&mut s, &live, &[&other], size, false);
    assert_eq!((done.fetched, done.cached, file(&s, &good).exists(), file(&s, &other).exists()), (1, size, false, true));
    // cleared
    assert_eq!(fetch(&mut s, &live, &[], 0, false).cached, 0);

    // another library behind the open handle: nothing is read from it
    lib.edit(|l| l.swapped = true);
    let probe = crate::cmd::reload::file_probe(&s).unwrap();
    let wanted = vec![Wanted { asset: good.clone(), file: file(&s, &good) }];
    live.run(Job::Fetch(Fetch {
        wanted,
        cancel: Default::default(),
        limit: size,
        dir: fetched_dir(&dir.library()),
        probe,
        keep: Default::default(),
        develop: false,
    }));
    let mut failed = 0;
    while failed == 0 {
        match live.poll() {
            Some(Event::Fetched(f)) => failed = f.failed.len(),
            _ => std::thread::sleep(Duration::from_millis(2)),
        }
    }
    assert!(!file(&s, &good).exists());
}

#[test]
fn what_the_original_says_joins_what_the_provider_says() {
    let dir = Dir::new("camera");
    let lib = Shared::default();
    let id = lib.edit(|l| {
        let id = l.add("P.RW2", b"", Cloud::Here);
        l.change_elsewhere(&id, |a| (a.caption, a.location) = ("Harbour".into(), Some((59.3, 18.1))));
        id
    });
    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    let mut info = crate::files::probe_bytes("P.png", &png(6, 4)).unwrap();
    info.file_size = 1234;
    info.meta.camera = "Panasonic DC-S1RM2".into();
    info.meta.caption = "from the file".into();
    s.apply_linked_original(&id, info).unwrap();
    lib.edit(|l| l.change_elsewhere(&id, |a| a.rating = 3));
    sync(&dir, &mut s, &lib);
    let p = photo(&s, &id);
    assert_eq!((p.meta.camera.as_str(), p.meta.caption.as_str(), p.rating), ("Panasonic DC-S1RM2", "Harbour", 3));
    assert_eq!((p.meta.gps, p.file_size), (Some((59.3, 18.1)), 1234));
    assert!(s.undo.is_empty());
}

#[test]
fn the_status_says_what_is_open_and_what_was_fetched() {
    let dir = Dir::new("status");
    let lib = Shared::default();
    let gone = lib.edit(|l| [l.add("a.jpg", b"", Cloud::Here), l.add("b.jpg", b"", Cloud::Here)])[0].clone();
    let mut own = Session::with_demo();
    let status = own.execute("linkedLibrary.status", &json!({})).unwrap();
    assert_eq!((&status["providers"], &status["open"]), (&json!([]), &json!(false)));
    assert!(status["photos"].is_null());

    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    let file = fetched_path(linked(&s).unwrap(), photo(&s, &gone)).unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, [0; 10]).unwrap();
    std::fs::write(file.with_extension("part"), [0; 99]).unwrap();
    lib.edit(|l| l.delete_elsewhere(&gone));
    sync(&dir, &mut s, &lib);
    let status = s.execute("linkedLibrary.status", &json!({})).unwrap();
    assert_eq!((&status["open"], &status["photos"], &status["provider"]), (&json!(true), &json!(1), &json!(NAME)));
    assert_eq!((&status["fetched"]["originals"], &status["fetched"]["bytes"]), (&json!(1), &json!(10)));
}

#[test]
fn an_asset_deleted_and_recovered_between_two_looks_is_kept() {
    let dir = Dir::new("recovered");
    let lib = Shared::default();
    let id = lib.edit(|l| l.add("a.jpg", b"", Cloud::Here));
    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    lib.edit(|l| {
        let item = l.items[0].clone();
        l.delete_elsewhere(&id);
        l.items.push(item);
        l.change_elsewhere(&id, |_| ());
    });
    sync(&dir, &mut s, &lib);
    assert!(!photo(&s, &id).deleted);
}

#[test]
fn nothing_is_kept_of_a_photo_its_owner_hides() {
    let dir = Dir::new("hidden");
    let lib = Shared::default();
    let id = lib.edit(|l| l.add("a.jpg", b"", Cloud::Here));
    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    let files = [stand_in_path(&s, photo(&s, &id)).unwrap(), fetched_path(&dir.library(), photo(&s, &id)).unwrap()];
    for file in &files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"picture").unwrap();
    }
    lib.edit(|l| l.change_elsewhere(&id, |a| a.hidden = true));
    sync(&dir, &mut s, &lib);
    assert_eq!(s.catalog.photos().count(), 0, "not in Recently Deleted either");
    assert!(files.iter().all(|f| !f.exists()));
    lib.edit(|l| l.change_elsewhere(&id, |a| a.hidden = false));
    assert_eq!(sync(&dir, &mut s, &lib).added, 1, "shown again");
}

#[test]
fn a_provider_that_cannot_answer_loses_nothing_and_is_asked_again() {
    let dir = Dir::new("down");
    let lib = Shared::default();
    let id = lib.edit(|l| l.add("a.jpg", b"", Cloud::Here));
    let mut s = dir.session();
    let live = start(&dir, &lib, Vec::new());
    until(&mut s, &live, up_to_date);
    let token = State::load(&dir.library()).token;

    lib.edit(|l| {
        l.add("b.jpg", b"", Cloud::Here);
        l.down = Some("no network".into());
    });
    until(&mut s, &live, |e| matches!(e, Event::Trouble(why) if why == "no network"));
    assert!(s.catalog.photos().count() == 1 && !photo(&s, &id).deleted);
    assert_eq!(State::load(&dir.library()).token, token);

    lib.edit(|l| l.down = None);
    let mut told_again = false;
    until(&mut s, &live, |e| {
        told_again |= matches!(e, Event::Trouble(_));
        up_to_date(e)
    });
    assert!(!told_again, "once until it answers");
    assert_eq!(s.catalog.photos().filter(|p| !p.deleted).count(), 2);
}

#[test]
fn a_linked_library_knows_its_provider_by_its_file_or_its_folder() {
    let dir = Dir::new("whose");
    let mut s = dir.session();
    s.providers.push(Arc::new(Shared::default()));
    let library = dir.library();
    assert!(linked(&s).is_some() && provider_of(&s, &library).is_some(), "by its folder");
    let elsewhere = dir.0.join("Moved");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(!is_linked_dir(&elsewhere));
    State::note(&elsewhere, &Shared::default().info()).unwrap();
    assert!(is_linked_dir(&elsewhere) && provider_of(&s, &elsewhere).is_some(), "by its file");
    State::note(&elsewhere, &Info { id: "other".into(), ..Shared::default().info() }).unwrap();
    assert!(provider_of(&s, &elsewhere).is_none(), "never another provider's photos");
}

/// A library with one photo per name, followed, and the thread that serves it.
fn followed(dir: &Dir, lib: &Shared) -> (Session, Live) {
    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    let live = start(dir, lib, State::load(&dir.library()).token);
    until(&mut s, &live, up_to_date);
    (s, live)
}

/// Run a job, applying what comes of it as the window does.
fn work(s: &mut Session, live: &Live, job: Job) -> super::cache::Fetched {
    assert!(live.run(job));
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(Instant::now() < end, "the job didn't end");
        match live.poll() {
            Some(Event::Develop(asset, info, edit)) => drop(s.develop_linked(&asset, &info, edit).unwrap()),
            Some(Event::Saved(asset, now)) => s.saved_linked(&asset, &now).unwrap(),
            Some(Event::Reverted(asset, now)) => s.reverted_linked(&asset, now).unwrap(),
            Some(Event::Sync(batch)) => drop(s.apply_linked(*batch).unwrap()),
            Some(Event::Fetched(done)) => return done,
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

fn develop(s: &mut Session, live: &Live, asset: &str) -> super::cache::Fetched {
    let library = linked(s).unwrap().to_path_buf();
    let wanted = vec![Wanted { asset: asset.into(), file: fetched_path(&library, photo(s, asset)).unwrap() }];
    let probe = crate::cmd::reload::file_probe(s).unwrap();
    let dir = fetched_dir(&library);
    work(s, live, Job::Fetch(Fetch { wanted, cancel: Default::default(), limit: u64::MAX, dir, probe, keep: Default::default(), develop: true }))
}

fn save(s: &mut Session, live: &Live, asset: &str, replace: bool) -> super::cache::Fetched {
    let id = photo(s, asset).id;
    let saves = s.save_linked(&[id], replace).unwrap();
    work(s, live, Job::Save(saves, Default::default()))
}

fn expose(s: &mut Session, asset: &str, ev: f64) {
    let id = photo(s, asset).id;
    s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
    s.execute("develop.set", &json!({"control": "light.exposure", "value": ev})).unwrap();
}

#[test]
fn an_edit_is_saved_with_the_provider_and_opens_again_in_another_library() {
    let (dir, dir2) = (Dir::new("save"), Dir::new("save-again"));
    let lib = Shared::default();
    let original = png(60, 40);
    let asset = lib.edit(|l| l.add("P.png", &original, Cloud::Downloads));
    let (mut s, live) = followed(&dir, &lib);
    let before = photo(&s, &asset).clone();
    s.execute("library.select", &json!({"ids": [before.id.0]})).unwrap();
    let set = json!({"control": "light.exposure", "value": 1.0});
    assert!(s.execute("develop.set", &set).is_err(), "what is only shown is a finished picture");

    assert_eq!(develop(&mut s, &live, &asset).fetched, 1);
    let open = photo(&s, &asset);
    assert!(super::edit::is_open(open) && Path::new(open.library_file().unwrap()).exists());
    assert_eq!(open.id, before.id);
    assert!(!s.unsaved_linked(before.id), "nothing was done to it");
    expose(&mut s, &asset, 1.5);
    assert!(s.unsaved_linked(before.id));
    assert_eq!(s.close_saved_linked().unwrap(), 0, "unsaved settings stay");

    let done = save(&mut s, &live, &asset, false);
    assert_eq!((done.fetched, done.failed.len()), (1, 0), "{done:?}");
    assert!(!s.unsaved_linked(before.id));
    lib.edit(|l| {
        let item = &l.items[0];
        assert_eq!(item.original, original, "the original is never written");
        assert!(item.picture != original && matches!(item.edited, Edited::Here(_)));
    });

    // the provider's news of our own edit doesn't touch the photo while it is open
    sync(&dir, &mut s, &lib);
    let open = photo(&s, &asset);
    assert!(super::edit::is_open(open) && open.develop.light.exposure == 1.5);
    assert_eq!(s.close_saved_linked().unwrap(), 1);
    let shown = photo(&s, &asset);
    assert!(!super::edit::is_open(shown) && *shown.develop == Default::default(), "the settings are on the picture already");
    assert_eq!(shown.source, before.source);
    assert_ne!(shown.content_hash, before.content_hash, "a new picture is shown");

    let (mut other, live) = followed(&dir2, &lib);
    develop(&mut other, &live, &asset);
    assert_eq!(photo(&other, &asset).develop.light.exposure, 1.5);
    assert!(!other.unsaved_linked(photo(&other, &asset).id));
}

#[test]
fn an_edit_made_elsewhere_is_replaced_only_when_asked() {
    let dir = Dir::new("conflict");
    let lib = Shared::default();
    let asset = lib.edit(|l| l.add("P.png", &png(60, 40), Cloud::Here));
    let (mut s, live) = followed(&dir, &lib);
    develop(&mut s, &live, &asset);
    expose(&mut s, &asset, 1.0);
    let theirs = png(30, 20);
    lib.edit(|l| l.edit_elsewhere(&asset, &theirs, Edited::Elsewhere));

    let done = save(&mut s, &live, &asset, false);
    assert_eq!((done.fetched, &done.conflicts[..]), (0, &[asset.clone()][..]));
    assert!(lib.edit(|l| l.items[0].picture == theirs), "their edit is still there");
    let id = photo(&s, &asset).id;
    assert!(s.unsaved_linked(id), "and so are the settings here");
    assert_eq!(save(&mut s, &live, &asset, true).fetched, 1);
    assert!(lib.edit(|l| matches!(l.items[0].edited, Edited::Here(_))));

    // known when the photo is opened: refused before anything is rendered
    lib.edit(|l| l.edit_elsewhere(&asset, &theirs, Edited::Elsewhere));
    s.close_linked(&[id]).unwrap();
    develop(&mut s, &live, &asset);
    expose(&mut s, &asset, 0.5);
    assert!(s.save_linked(&[id], false).is_err());
    assert!(s.save_linked(&[id], true).is_ok());
}

#[test]
fn a_save_that_is_not_there_afterwards_is_not_called_saved() {
    let dir = Dir::new("refused");
    let lib = Shared::default();
    let asset = lib.edit(|l| l.add("P.png", &png(60, 40), Cloud::Here));
    let (mut s, live) = followed(&dir, &lib);
    develop(&mut s, &live, &asset);
    expose(&mut s, &asset, 1.0);
    for refusal in [EditError::Declined, EditError::Unknown] {
        lib.edit(|l| l.refuses = Some(refusal));
        let done = save(&mut s, &live, &asset, false);
        assert_eq!((done.fetched, done.failed.len()), (0, 1), "{done:?}");
        assert!(s.unsaved_linked(photo(&s, &asset).id));
    }
}

#[test]
fn an_edit_is_reverted_and_the_photo_shows_its_original() {
    let dir = Dir::new("revert");
    let lib = Shared::default();
    let original = png(60, 40);
    let asset = lib.edit(|l| l.add("P.png", &original, Cloud::Here));
    let (mut s, live) = followed(&dir, &lib);
    let ask = || Job::Revert(vec![(asset.clone(), "P.png".into())], Default::default());
    assert_eq!(work(&mut s, &live, ask()).failed.len(), 1, "it has no edit");
    develop(&mut s, &live, &asset);
    expose(&mut s, &asset, 1.0);
    assert_eq!(save(&mut s, &live, &asset, false).fetched, 1);
    assert_eq!(work(&mut s, &live, ask()).fetched, 1);
    assert!(lib.edit(|l| l.items[0].edited == Edited::No && l.items[0].picture.is_empty() && l.items[0].original == original));
    let open = photo(&s, &asset);
    assert!(super::edit::is_open(open) && open.develop.light.exposure == 0.0, "it starts over here as well");
    expose(&mut s, &asset, 2.0);
    assert_eq!(save(&mut s, &live, &asset, false).fetched, 1, "and can be saved again");
}

#[test]
fn settings_of_a_newer_version_are_left_alone() {
    let dir = Dir::new("newer");
    let lib = Shared::default();
    let asset = lib.edit(|l| l.add("P.png", &png(60, 40), Cloud::Here));
    let newer = Edited::Here(Settings { version: "999".into(), data: b"{}".to_vec() });
    lib.edit(|l| l.edit_elsewhere(&asset, &png(30, 20), newer.clone()));
    let (mut s, live) = followed(&dir, &lib);
    let edit = lib.edit(|l| super::provider::EditState { revision: "1".into(), edited: l.items[0].edited.clone() });
    let probe = crate::cmd::reload::file_probe(&s).unwrap();
    fetch(&mut s, &live, &[&asset], u64::MAX, false);
    let info = probe(&fetched_path(&dir.library(), photo(&s, &asset)).unwrap().to_string_lossy()).unwrap();
    assert!(s.develop_linked(&asset, &info, edit).is_err());
    assert!(!super::edit::is_open(photo(&s, &asset)));
    assert!(lib.edit(|l| l.items[0].edited == newer));
}

/// A followed library of photos `a` to `d`, whose changes are sent.
fn changing(dir: &Dir) -> (Shared, Vec<String>, Session, Live) {
    let lib = Shared::default();
    let ids = lib.edit(|l| ["a.jpg", "b.RW2", "c.jpg", "d.jpg"].map(|n| l.add(n, b"", Cloud::Here)).to_vec());
    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    let live = start(dir, &lib, Vec::new());
    settle(&mut s, &live);
    (lib, ids, s, live)
}

/// Send what waits and apply what comes, as the window does, until the catalog has followed it. What was refused.
fn settle(s: &mut Session, live: &Live) -> Vec<String> {
    let mut refused = Vec::new();
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(Instant::now() < end, "it did not settle");
        match s.next_linked_change() {
            Some(Next::Send(change)) => live.change(change),
            Some(Next::Read(assets)) => live.read(assets),
            None => {}
        }
        match live.poll() {
            Some(Event::Opened(can)) => s.start_linked_changes(can),
            Some(Event::Changed(done)) => {
                refused.extend(done.refused.iter().cloned().chain(done.failed.iter().map(|(a, why)| format!("{a}: {why}"))));
                s.answered_linked_change(&done).unwrap();
            }
            Some(Event::Sync(batch)) => {
                let again = batch.again;
                s.apply_linked(*batch).unwrap();
                if again && s.linked_waiting() == 0 {
                    return refused;
                }
            }
            Some(Event::UpToDate) if s.linked_waiting() == 0 && refused.is_empty() => return refused,
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

fn numbers(s: &Session, assets: &[String]) -> Vec<u64> {
    assets.iter().map(|a| photo(s, a).id.0).collect()
}

#[test]
fn ratings_and_words_reach_the_provider_and_undo_takes_them_back() {
    let dir = Dir::new("send-facts");
    let (lib, ids, mut s, live) = changing(&dir);
    lib.edit(|l| l.change_elsewhere(&ids[1], |a| a.keywords = vec!["z".into(), "own".into()]));
    settle(&mut s, &live);
    let two = json!(numbers(&s, &ids[..2]));
    let theirs = |lib: &Shared, n: usize| lib.edit(|l| l.items[n].asset.clone());

    let answer = s.execute("photo.rate", &json!({"ids": two, "rating": 4})).unwrap();
    assert_eq!(answer["sending"], 1, "one change for all of them: {answer}");
    assert_eq!(photo(&s, &ids[0]).rating, 4, "shown at once");
    assert!(settle(&mut s, &live).is_empty());
    s.execute("photo.setMeta", &json!({"ids": two, "caption": "Text", "addKeywords": ["sea"]})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    for n in 0..2 {
        let a = theirs(&lib, n);
        assert_eq!((a.rating, a.caption.as_str(), a.favourite), (4, "Text", false));
        assert!(a.keywords.contains(&"sea".into()) && a.keywords.len() == n * 2 + 1, "what others wrote stays: {:?}", a.keywords);
    }
    assert_eq!(photo(&s, &ids[1]).meta.keywords, ["z", "own", "sea"], "the provider's own order is no change");
    // LightCraft's own marks are not sent
    s.execute("photo.reject", &json!({"ids": two})).unwrap();
    assert_eq!(s.linked_waiting(), 0);

    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert!(settle(&mut s, &live).is_empty());
    let a = theirs(&lib, 1);
    assert_eq!((a.rating, a.caption.as_str(), a.keywords.len()), (0, "", 2));
    s.execute("edit.redo", &json!({})).unwrap();
    settle(&mut s, &live);
    assert_eq!(theirs(&lib, 1).rating, 4);
}

#[test]
fn undo_never_takes_back_what_was_written_elsewhere() {
    let dir = Dir::new("send-undo");
    let (lib, ids, mut s, live) = changing(&dir);
    s.execute("photo.setMeta", &json!({"ids": numbers(&s, &ids[..1]), "addKeywords": ["ours"]})).unwrap();
    settle(&mut s, &live);
    lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.keywords.push("theirs".into())));
    settle(&mut s, &live);
    let _ = s.execute("edit.undo", &json!({}));
    settle_if_any(&mut s, &live);
    assert!(lib.edit(|l| l.items[0].asset.keywords.contains(&"theirs".into())));
}

fn settle_if_any(s: &mut Session, live: &Live) {
    if s.linked_waiting() > 0 {
        settle(s, live);
    }
}

#[test]
fn albums_and_folders_are_made_filled_and_deleted_with_the_provider() {
    let dir = Dir::new("send-albums");
    let (lib, ids, mut s, live) = changing(&dir);
    // all of it before the provider has answered once
    let folder = s.execute("album.create", &json!({"name": "Trips", "folder": true})).unwrap()["id"].as_u64().unwrap();
    let album = s.execute("album.create", &json!({"name": "Rome", "parent": folder, "ids": numbers(&s, &ids[..2])})).unwrap()["id"].as_u64().unwrap();
    s.execute("library.source", &json!({"source": "album", "id": album})).unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": numbers(&s, &ids[1..])})).unwrap();
    s.execute("album.removePhotos", &json!({"id": album, "ids": numbers(&s, &ids[..1])})).unwrap();
    s.execute("album.rename", &json!({"id": album, "name": "Roma"})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    let theirs = lib.edit(|l| l.albums.clone());
    assert_eq!(theirs.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["Trips", "Roma"]);
    assert_eq!(theirs[1].parent.as_ref(), Some(&theirs[0].id));
    assert_eq!(lib.edit(|l| l.members[1].1.clone()), ids[1..]);
    let shown = s.catalog.album(lightcraft_catalog::AlbumId(album)).expect("still the same album, which may be on screen");
    assert_eq!(numbers(&s, &ids[1..]), shown.photos.iter().map(|p| p.0).collect::<Vec<_>>());
    assert_eq!(s.catalog.albums().filter(|a| a.name == "Roma").count(), 1);

    // the folder with what it holds; no photo goes
    s.execute("album.delete", &json!({"id": folder})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(lib.edit(|l| (l.albums.len(), l.items.len())), (0, 4));
    // Undo makes them again
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(lib.edit(|l| (l.albums.len(), l.members[1].1.clone())), (2, ids[1..].to_vec()));

    // what no provider keeps is refused whole, and not left here
    let before = s.catalog.albums().cloned().collect::<Vec<_>>();
    let meta = photo(&s, &ids[0]).meta.clone();
    assert!(s.execute("photo.setMeta", &json!({"ids": numbers(&s, &ids[..1]), "title": "T", "caption": "C"})).is_err());
    assert_eq!((photo(&s, &ids[0]).meta.clone(), s.linked_waiting()), (meta, 0));
    let favourites = s.linked_favourites().unwrap().0;
    assert!(s.execute("album.delete", &json!({"id": favourites})).is_err());
    assert_eq!(s.catalog.albums().cloned().collect::<Vec<_>>(), before);
}

#[test]
fn the_favourites_album_is_a_mark_at_the_provider() {
    let dir = Dir::new("send-favourites");
    let (lib, ids, mut s, live) = changing(&dir);
    let album = s.linked_favourites().unwrap().0;
    let favourites = |lib: &Shared| lib.edit(|l| l.items.iter().filter(|i| i.asset.favourite).map(|i| i.asset.id.clone()).collect::<Vec<_>>());
    s.execute("album.addPhotos", &json!({"id": album, "ids": numbers(&s, &ids[2..])})).unwrap();
    settle(&mut s, &live);
    assert_eq!((favourites(&lib), lib.edit(|l| l.items[2].asset.rating)), (ids[2..].to_vec(), 0));
    s.execute("library.select", &json!({"ids": numbers(&s, &ids[2..3])})).unwrap();
    s.execute("album.removePhotos", &json!({"id": album})).unwrap();
    settle(&mut s, &live);
    assert_eq!(favourites(&lib), ids[3..]);
}

#[test]
fn a_photo_that_cannot_be_changed_does_not_hold_up_the_others() {
    let dir = Dir::new("send-refused");
    let (lib, ids, mut s, live) = changing(&dir);
    lib.edit(|l| l.locked = vec![ids[1].clone()]);
    s.execute("photo.rate", &json!({"ids": numbers(&s, &ids), "rating": 5})).unwrap();
    let refused = settle(&mut s, &live);
    assert!(refused.len() == 1 && refused[0].starts_with(&ids[1]), "{refused:?}");
    assert_eq!(lib.edit(|l| l.items.iter().map(|i| i.asset.rating).collect::<Vec<_>>()), [5, 0, 5, 5]);
    assert_eq!(ids.iter().map(|a| photo(&s, a).rating).collect::<Vec<_>>(), [5, 0, 5, 5], "the provider decides");

    // declined by the person: what vanished here comes back, and an album that was never made goes with its photos
    lib.edit(|l| {
        let album = Album { id: "Z".into(), title: "Kept".into(), ..Album::default() };
        l.set_albums(vec![(album, ids[..1].to_vec())]);
    });
    // (the first time it may only have caught up with what was before)
    while s.catalog.albums().all(|a| a.name != "Kept") {
        settle(&mut s, &live);
    }
    lib.edit(|l| l.refuses = Some(EditError::Declined));
    let kept = s.catalog.albums().find(|a| a.name == "Kept").unwrap().id.0;
    s.execute("album.delete", &json!({"id": kept})).unwrap();
    s.execute("album.create", &json!({"name": "Never", "ids": numbers(&s, &ids[..1])})).unwrap();
    assert!(!settle(&mut s, &live).is_empty());
    assert_eq!(album_names(&s, &ids[0]), ["Kept"]);
    assert!(s.catalog.albums().all(|a| a.name != "Never"));
}

#[test]
fn a_change_that_was_never_sent_does_not_stay_as_a_difference() {
    let dir = Dir::new("send-crash");
    let (lib, ids, mut s, live) = changing(&dir);
    s.execute("photo.rate", &json!({"ids": numbers(&s, &ids[..1]), "rating": 5})).unwrap();
    drop((live, s));
    let mut s = dir.session();
    assert_eq!(photo(&s, &ids[0]).rating, 5, "kept here, and not told");
    State::note(&dir.library(), &lib.info()).unwrap();
    sync(&dir, &mut s, &lib);
    assert_eq!(photo(&s, &ids[0]).rating, 0);
    assert!(!State::load(&dir.library()).token.is_empty());
    assert!(!State::note(&dir.library(), &lib.info()).unwrap().token.is_empty(), "listed once, not at every start");
}

#[test]
fn what_was_read_before_a_change_does_not_undo_it() {
    let dir = Dir::new("send-late");
    let (lib, ids, mut s, live) = changing(&dir);
    let old = lib.edit(|l| l.items[0].asset.clone());
    s.execute("photo.rate", &json!({"ids": numbers(&s, &ids[..1]), "rating": 5})).unwrap();
    s.execute("album.create", &json!({"name": "New"})).unwrap();
    s.apply_linked(super::sync::Batch { assets: vec![old], albums: Some(Vec::new()), ..Default::default() }).unwrap();
    assert_eq!(photo(&s, &ids[0]).rating, 5);
    assert!(s.catalog.albums().any(|a| a.name == "New"));
    settle(&mut s, &live);
    assert_eq!(lib.edit(|l| (l.items[0].asset.rating, l.made.len())), (5, 2));
    assert!(matches!(lib.edit(|l| l.made[0].clone()), Change::Rating { stars: 5, .. }));
}

/// A folder `Trips` with the album `Rome` of the first two photos, there and here.
fn trips(dir: &Dir) -> (Shared, Vec<String>, Session, Live, u64) {
    let (lib, ids, mut s, live) = changing(dir);
    let folder = s.execute("album.create", &json!({"name": "Trips", "folder": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.create", &json!({"name": "Rome", "parent": folder, "ids": numbers(&s, &ids[..2])})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    (lib, ids, s, live, folder)
}

/// Both sides have one `Trips` with one `Rome` in it, which holds the first two photos.
fn once(lib: &Shared, s: &Session, ids: &[String]) {
    let mut theirs = lib.edit(|l| l.albums.iter().map(|a| a.title.clone()).collect::<Vec<_>>());
    let favourites = s.linked_favourites();
    let mut ours: Vec<String> = s.catalog.albums().filter(|a| Some(a.id) != favourites).map(|a| a.name.clone()).collect();
    theirs.sort();
    ours.sort();
    assert_eq!((theirs, ours), (vec!["Rome".into(), "Trips".into()], vec!["Rome".to_owned(), "Trips".into()]));
    let held = lib.edit(|l| l.members.iter().map(|(_, m)| m.clone()).filter(|m| !m.is_empty()).collect::<Vec<_>>());
    assert_eq!(held, [ids[..2].to_vec()]);
    assert_eq!(album_names(s, &ids[0]), ["Rome"]);
}

#[test]
fn undo_after_a_declined_deletion_makes_no_second_album_or_folder() {
    let dir = Dir::new("undo-declined");
    let (lib, ids, mut s, live, folder) = trips(&dir);
    lib.edit(|l| l.refuses = Some(EditError::Declined));
    s.execute("album.delete", &json!({"id": folder})).unwrap();
    assert!(!settle(&mut s, &live).is_empty());
    lib.edit(|l| l.refuses = None);
    once(&lib, &s, &ids);
    let _ = s.execute("edit.undo", &json!({}));
    settle_if_any(&mut s, &live);
    once(&lib, &s, &ids);
}

#[test]
fn undo_while_a_deletion_is_asked_about_makes_no_second_album_or_folder() {
    // how many of the two questions (the album's, then the folder's) are answered yes
    for yes in 0..3 {
        let dir = Dir::new(&format!("undo-asked-{yes}"));
        let (lib, ids, mut s, live, folder) = trips(&dir);
        s.execute("album.delete", &json!({"id": folder})).unwrap();
        for answered in 0..2 {
            let Some(Next::Send(change)) = s.next_linked_change() else { panic!("{yes}: a deletion") };
            assert!(matches!(change, Change::DeleteAlbum { .. }));
            if answered == yes.min(1) {
                s.execute("edit.undo", &json!({})).unwrap(); // the question is still open
            }
            lib.edit(|l| l.refuses = (answered >= yes).then_some(EditError::Declined));
            s.answered_linked_change(&super::send::make(&lib, &change)).unwrap();
            if answered == yes.min(1) {
                break;
            }
        }
        lib.edit(|l| l.refuses = None);
        settle(&mut s, &live);
        once(&lib, &s, &ids);
    }
}

#[test]
fn what_was_undone_before_it_was_sent_is_not_sent() {
    let dir = Dir::new("undo-unsent");
    let (lib, ids, mut s, _live, folder) = trips(&dir);
    let made = lib.edit(|l| l.made.len());
    s.execute("album.delete", &json!({"id": folder})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("album.create", &json!({"name": "Oops", "ids": numbers(&s, &ids)})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.linked_waiting() == 0 && s.next_linked_change().is_none());
    assert_eq!(lib.edit(|l| l.made.len()), made);
    once(&lib, &s, &ids);
    assert!(!State::note(&dir.library(), &lib.info()).unwrap().token.is_empty(), "nothing is left to list again");
}

#[test]
fn a_photo_deleted_and_recovered_is_there_once_whatever_is_undone() {
    let dir = Dir::new("undo-photo");
    let (lib, ids, mut s, live, _) = trips(&dir);
    s.execute("photo.rate", &json!({"ids": numbers(&s, &ids[..1]), "rating": 4})).unwrap();
    settle(&mut s, &live);
    let item = lib.edit(|l| l.items[0].clone());
    let gone = work(&mut s, &live, Job::Delete(ids[..1].to_vec()));
    assert_eq!((gone.fetched, gone.failed.len()), (1, 0));
    settle(&mut s, &live);
    assert!(photo(&s, &ids[0]).deleted);
    // Undo is about what was done before the deletion; it neither brings the photo back nor asks for it
    while s.execute("edit.undo", &json!({})).is_ok() {
        settle_if_any(&mut s, &live);
    }
    assert_eq!(lib.edit(|l| l.items.len()), 3);
    // recovered there: the same photo again
    lib.edit(|l| {
        l.items.insert(0, item);
        l.change_elsewhere(&ids[0], |_| ());
    });
    settle(&mut s, &live);
    let records = s.catalog.photos().filter(|p| asset_of(p).as_ref() == Some(&ids[0])).map(|p| p.deleted).collect::<Vec<_>>();
    assert_eq!((records, s.catalog.photos().count()), (vec![false], 4));
}

#[test]
fn dates_and_places_reach_the_provider_and_undo_takes_them_back() {
    let dir = Dir::new("send-dates");
    let (lib, ids, mut s, live) = changing(&dir);
    let two = json!(numbers(&s, &ids[..2]));
    let theirs = |lib: &Shared| lib.edit(|l| l.items.iter().map(|i| (i.asset.created.unwrap(), i.asset.location)).collect::<Vec<_>>());
    let was = theirs(&lib);
    s.execute("photo.setCaptureTime", &json!({"ids": two, "hours": 2})).unwrap();
    s.execute("photo.setGps", &json!({"ids": two, "lat": 59.25, "lon": 18.5})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    let now = theirs(&lib);
    for n in 0..2 {
        assert_eq!(now[n], (was[n].0 + 7200.0, Some((59.25, 18.5))), "each by the same amount from its own time");
    }
    assert_eq!(now[2..], was[2..], "the others are as they were");
    // a place that comes back rounded is the same place
    let at = photo(&s, &ids[0]).meta.gps;
    lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.location = Some((59.250_000_000_3, 18.499_999_999_8))));
    settle(&mut s, &live);
    assert_eq!(photo(&s, &ids[0]).meta.gps, at);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(theirs(&lib), was);

    // one that can't be changed doesn't get the time of another
    lib.edit(|l| l.locked = vec![ids[0].clone()]);
    s.execute("photo.setCaptureTime", &json!({"ids": two, "hours": 1})).unwrap();
    assert_eq!(settle(&mut s, &live).len(), 1);
    assert_eq!((theirs(&lib)[0].0, theirs(&lib)[1].0), (was[0].0, was[1].0 + 3600.0));
    assert_eq!(photo(&s, &ids[0]).captured, Some(crate::import::local_civil(was[0].0 as i64)), "shown as it is there");
}

/// A shared album with one photo, and a smart album with one of the person's own, in folders that are there already.
fn with_shared(lib: &Shared, own: &str) -> String {
    let theirs = lib.edit(|l| {
        let id = l.add("theirs.jpg", b"", Cloud::Here);
        l.change_elsewhere(&id, |a| a.read_only = true);
        id
    });
    let album = |id: &str, folder, parent: Option<&str>| Album {
        id: id.into(),
        title: id.into(),
        folder,
        parent: parent.map(str::to_owned),
        read_only: true,
    };
    lib.edit(|l| {
        l.set_albums(vec![
            (album("Shared", true, None), vec![]),
            (album("Family", false, Some("Shared")), vec![theirs.clone()]),
            (album("Raw", false, None), vec![own.to_owned()]),
        ])
    });
    theirs
}

#[test]
fn shared_photos_are_seen_in_their_album_only() {
    let dir = Dir::new("shared-seen");
    let (lib, ids, mut s, live) = changing(&dir);
    let theirs = with_shared(&lib, &ids[0]);
    settle(&mut s, &live);
    let shown = |s: &mut Session, source: serde_json::Value| {
        s.execute("library.source", &source).unwrap();
        let ids = s.visible().to_vec();
        ids.iter().map(|id| s.catalog.photo(*id).unwrap().file_name.clone()).collect::<Vec<_>>()
    };
    let album = |s: &Session, name: &str| s.catalog.albums().find(|a| a.name == name).unwrap().id;
    let (family, raw) = (album(&s, "Family"), album(&s, "Raw"));
    assert!(!shown(&mut s, json!({"kind": "all"})).contains(&"theirs.jpg".into()));
    assert_eq!(shown(&mut s, json!({"kind": "album", "id": family.0})), ["theirs.jpg"]);
    assert_eq!(shown(&mut s, json!({"kind": "album", "id": raw.0})), ["a.jpg"]);
    assert!(s.linked_read_only().is_superset(&[family, raw].into()));
    // no longer shared: gone, and not to be found among the person's own deleted photos
    lib.edit(|l| l.delete_elsewhere(&theirs));
    settle(&mut s, &live);
    assert!(s.catalog.photos().all(|p| p.file_name != "theirs.jpg" && !p.deleted));
}

#[test]
fn nothing_shared_or_chosen_by_the_provider_can_be_changed() {
    let dir = Dir::new("shared-fixed");
    let (lib, ids, mut s, live) = changing(&dir);
    let theirs = with_shared(&lib, &ids[0]);
    settle(&mut s, &live);
    let own = s.execute("album.create", &json!({"name": "Mine"})).unwrap()["id"].as_u64().unwrap();
    settle(&mut s, &live);
    let album = |name: &str| s.catalog.albums().find(|a| a.name == name).unwrap().id.0;
    let (family, raw, folder) = (album("Family"), album("Raw"), album("Shared"));
    let (shared, mixed) = (numbers(&s, std::slice::from_ref(&theirs)), numbers(&s, &[ids[1].clone(), theirs.clone()]));
    let before = (s.catalog.clone(), lib.edit(|l| l.made.len()));
    s.execute("library.source", &json!({"kind": "album", "id": raw})).unwrap();
    s.execute("library.select", &json!({"ids": numbers(&s, &ids[..1])})).unwrap();
    let tries = [
        ("photo.rate", json!({"ids": shared, "rating": 5})),
        ("photo.rate", json!({"ids": mixed, "rating": 5})),
        ("photo.setMeta", json!({"ids": shared, "caption": "x"})),
        ("photo.setMeta", json!({"ids": shared, "addKeywords": ["x"]})),
        ("photo.setCaptureTime", json!({"ids": shared, "hours": 1})),
        ("photo.setGps", json!({"ids": shared, "lat": 1.0, "lon": 1.0})),
        ("album.addPhotos", json!({"id": own, "ids": shared})),
        ("album.addPhotos", json!({"id": family, "ids": numbers(&s, &ids[1..2])})),
        ("album.removePhotos", json!({"id": raw})),
        ("album.rename", json!({"id": raw, "name": "x"})),
        ("album.delete", json!({"id": family})),
        ("album.delete", json!({"id": folder})),
        ("album.create", json!({"name": "x", "parent": folder})),
    ];
    for (id, p) in tries {
        assert!(s.execute(id, &p).is_err(), "{id} {p}");
        assert!(s.catalog.photos().zip(before.0.photos()).all(|(a, b)| a == b) && s.catalog.albums().eq(before.0.albums()), "{id} {p}");
    }
    assert_eq!((s.linked_waiting(), lib.edit(|l| l.made.len())), (0, before.1));
    // a mark of LightCraft's own is no change there
    s.execute("photo.pick", &json!({"ids": shared})).unwrap();
    assert_eq!((photo(&s, &theirs).flag, s.linked_waiting()), (Flag::Pick, 0));
}

/// Not a measurement of any provider: how long this side takes with a large library. Run by hand, `--release --ignored`.
#[test]
#[ignore = "a measurement"]
fn a_large_library() {
    let count = std::env::var("PHOTOS").ok().and_then(|n| n.parse().ok()).unwrap_or(100_000);
    let dir = Dir::new("large");
    let lib = Shared::default();
    lib.edit(|l| {
        let ids: Vec<String> = (0..count).map(|n| l.add(&format!("P{n}.HEIC"), b"", Cloud::Here)).collect();
        let albums = ids.chunks(200).enumerate();
        l.set_albums(albums.map(|(n, ids)| (Album { id: format!("A{n}"), title: format!("Album {n}"), ..Album::default() }, ids.to_vec())).collect());
        l.history.clear();
    });
    let ids: Vec<String> = lib.edit(|l| l.items.iter().take(1_000).map(|i| i.asset.id.clone()).collect());
    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    let begin = Instant::now();
    let live = start(&dir, &lib, Vec::new());
    let (mut longest, mut first, mut steps, mut here) = (Duration::ZERO, None, 0, Duration::ZERO);
    let told = |what: &str, at: Instant| println!("{what}: {:.1} ms", at.elapsed().as_secs_f64() * 1e3);
    loop {
        match live.poll() {
            Some(Event::Opened(can)) => s.start_linked_changes(can),
            Some(Event::Sync(batch)) => {
                let at = Instant::now();
                s.apply_linked(*batch).unwrap();
                let took = at.elapsed();
                (longest, steps, here) = (longest.max(took), steps + 1, here + took);
                first.get_or_insert_with(|| begin.elapsed());
            }
            Some(Event::UpToDate) => break,
            _ => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    println!("{count} photos listed in {:?}, first after {:?}; {steps} steps, {here:?} in all, longest {longest:?}", begin.elapsed(), first.unwrap());
    let albums_read = |lib: &Shared| lib.edit(|l| std::mem::take(&mut l.albums_read));
    albums_read(&lib);
    for (what, some) in [("one photo", &ids[..1]), ("1,000 photos", &ids[..])] {
        let some = numbers(&s, some);
        let at = Instant::now();
        s.execute("photo.rate", &json!({"ids": some, "rating": 4})).unwrap();
        told(&format!("rate {what}"), at);
        let at = Instant::now();
        assert!(settle(&mut s, &live).is_empty());
        told(&format!("  sent and followed, {} albums read", albums_read(&lib)), at);
    }
    let info = |s: &Session| crate::media::ProbeInfo { meta: photo(s, &ids[0]).meta.clone(), ..crate::media::ProbeInfo::default() };
    let info = info(&s);
    let at = Instant::now();
    for id in &ids[..100] {
        s.apply_linked_original(id, info.clone()).unwrap();
    }
    told("take over what 100 originals say", at);
    for n in 0..100 {
        s.execute("photo.setMeta", &json!({"ids": numbers(&s, &ids[n..=n]), "caption": format!("{n}")})).unwrap();
    }
    let at = Instant::now();
    assert!(settle(&mut s, &live).is_empty());
    told(&format!("100 captions sent and followed, {} albums read", albums_read(&lib)), at);
    let at = Instant::now();
    let noted = changes(&mut s);
    told("list what can be put back", at);
    let at = Instant::now();
    let all: Vec<_> = noted.iter().map(|c| c["id"].clone()).collect();
    s.execute("linkedLibrary.putBack", &json!({"ids": all})).unwrap();
    let at = Instant::now();
    s.execute("photo.pick", &json!({"ids": numbers(&s, &ids[..1])})).unwrap();
    told("a flag, which is not sent", at);
    told(&format!("put back {} changes", all.len()), at);
    settle(&mut s, &live);
    s.close_library().unwrap();
    drop((s, live));
    let at = Instant::now();
    let (_s, _live) = restarted(&dir, &lib);
    told("open again and follow", at);
}

fn changes(s: &mut Session) -> Vec<serde_json::Value> {
    s.execute("linkedLibrary.changes", &json!({})).unwrap()["changes"].as_array().unwrap().clone()
}

fn put_back(s: &mut Session, change: &serde_json::Value) -> Result<serde_json::Value> {
    s.execute("linkedLibrary.putBack", &json!({"ids": [change["id"]]}))
}

use crate::Result;

/// The library opened again: nothing is left to undo.
fn restarted(dir: &Dir, lib: &Shared) -> (Session, Live) {
    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    assert!(s.undo.is_empty());
    let live = start(dir, lib, State::load(&dir.library()).token);
    settle(&mut s, &live);
    (s, live)
}

#[test]
fn replaced_values_can_be_put_back_after_a_restart() {
    let dir = Dir::new("journal");
    let (lib, ids, mut s, live) = changing(&dir);
    lib.edit(|l| {
        l.change_elsewhere(&ids[0], |a| {
            (a.rating, a.caption, a.location) = (2, "Theirs".into(), Some((59.3, 18.1)));
            a.keywords = vec!["sea".into(), "own".into()];
        })
    });
    settle(&mut s, &live);
    let facts = |lib: &Shared| {
        lib.edit(|l| l.items.iter().map(|i| i.asset.clone()).map(|a| super::provider::Asset { modified: None, ..a }).collect::<Vec<_>>())
    };
    let was = facts(&lib);
    let two = json!(numbers(&s, &ids[..2]));
    for (id, mut p) in [
        ("photo.rate", json!({"rating": 5})),
        ("photo.setMeta", json!({"caption": "Mine", "addKeywords": ["new"], "removeKeywords": ["sea"]})),
        ("photo.setCaptureTime", json!({"shift": 3600})),
        ("photo.removeGps", json!({})),
    ] {
        p["ids"] = two.clone();
        s.execute(id, &p).unwrap();
        assert!(settle(&mut s, &live).is_empty());
    }
    assert_ne!(facts(&lib), was);
    drop((s, live));

    let (mut s, live) = restarted(&dir, &lib);
    let noted = changes(&mut s);
    assert_eq!(noted.len(), 4, "{noted:?}");
    for change in &noted {
        put_back(&mut s, change).unwrap();
        assert!(settle(&mut s, &live).is_empty());
        assert!(put_back(&mut s, change).is_err(), "only once");
    }
    let sorted = |mut all: Vec<super::provider::Asset>| (all.iter_mut().for_each(|a| a.keywords.sort()), all).1;
    assert_eq!(sorted(facts(&lib)), sorted(was));
    assert!(changes(&mut s).is_empty(), "nor does putting back count as a change");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(changes(&mut s).len(), 1, "taken back, it can be put back again");
}

#[test]
fn putting_back_leaves_what_was_changed_since() {
    let dir = Dir::new("journal-since");
    let (lib, ids, mut s, live) = changing(&dir);
    s.execute("photo.rate", &json!({"ids": numbers(&s, &ids[..2]), "rating": 5})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.rating = 1));
    settle(&mut s, &live);
    let noted = changes(&mut s);
    assert_eq!((noted.len(), &noted[0]["photos"]), (1, &json!(1)));
    put_back(&mut s, &noted[0]).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(lib.edit(|l| (l.items[0].asset.rating, l.items[1].asset.rating)), (1, 0));
}

#[test]
fn a_deleted_album_comes_back_once() {
    let dir = Dir::new("journal-album");
    let (lib, ids, mut s, live) = changing(&dir);
    let folder = s.execute("album.create", &json!({"name": "Trips", "folder": true})).unwrap()["id"].clone();
    let album = s.execute("album.create", &json!({"name": "Harbour", "parent": folder})).unwrap()["id"].clone();
    s.execute("album.addPhotos", &json!({"id": album, "ids": numbers(&s, &ids[..2])})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    let there = |lib: &Shared| {
        lib.edit(|l| {
            (l.albums.iter().map(|a| (a.title.clone(), a.parent.is_some())).collect::<Vec<_>>(), l.members.iter().map(|m| m.1.len()).sum::<usize>())
        })
    };
    let was = there(&lib);

    // refused there: it is there still, and must not be made again
    lib.edit(|l| l.refuses = Some(EditError::Declined));
    s.execute("album.delete", &json!({"id": folder})).unwrap();
    assert!(!settle(&mut s, &live).is_empty());
    lib.edit(|l| l.refuses = None);
    assert!(changes(&mut s).iter().all(|c| c["title"] != "Delete Album"), "{:?}", changes(&mut s));

    let folder = s.catalog.albums().find(|a| a.name == "Trips").unwrap().id.0;
    s.execute("album.delete", &json!({"id": folder})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert!(there(&lib).0.is_empty());
    drop((s, live));

    let (mut s, live) = restarted(&dir, &lib);
    let noted = changes(&mut s);
    put_back(&mut s, &noted[0]).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(there(&lib), was);
    assert!(put_back(&mut s, &noted[0]).is_err());
}

#[test]
fn nothing_is_sent_whose_earlier_value_cant_be_noted_and_hidden_photos_leave_the_notes() {
    let dir = Dir::new("journal-notes");
    let (lib, ids, mut s, live) = changing(&dir);
    let file = dir.library().join("linked-changes.jsonl");
    std::fs::create_dir(&file).unwrap();
    let rate = |s: &mut Session| s.execute("photo.rate", &json!({"ids": numbers(s, &ids[..2]), "rating": 5}));
    assert!(rate(&mut s).is_err());
    assert_eq!((photo(&s, &ids[0]).rating, s.linked_waiting()), (0, 0));
    std::fs::remove_dir(&file).unwrap();

    // a line cut short by a crash costs only itself
    std::fs::write(&file, "{\"id\": 1, \"at").unwrap();
    rate(&mut s).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(changes(&mut s)[0]["photos"], 2);

    lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.hidden = true));
    settle(&mut s, &live);
    assert_eq!(changes(&mut s)[0]["photos"], 1);
    assert!(!std::fs::read_to_string(&file).unwrap().contains("a.jpg"));
}

#[test]
fn a_folder_comes_back_into_what_replaced_it_and_an_album_beside_another_of_its_name() {
    let dir = Dir::new("journal-same-name");
    let (lib, ids, mut s, live) = changing(&dir);
    let create = |s: &mut Session, p: serde_json::Value| s.execute("album.create", &p).unwrap()["id"].clone();
    let folder = create(&mut s, json!({"name": "Trips", "folder": true}));
    let album = create(&mut s, json!({"name": "Harbour", "parent": folder}));
    s.execute("album.addPhotos", &json!({"id": album, "ids": numbers(&s, &ids[..1])})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    s.execute("album.delete", &json!({"id": folder})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    // the same made again by hand, the album with another photo in it
    let folder = create(&mut s, json!({"name": "Trips", "folder": true}));
    let album = create(&mut s, json!({"name": "Harbour", "parent": folder}));
    s.execute("album.addPhotos", &json!({"id": album, "ids": numbers(&s, &ids[1..2])})).unwrap();
    assert!(settle(&mut s, &live).is_empty());

    let noted = changes(&mut s);
    let deleted = noted.iter().find(|c| c["title"] == "Delete Album").unwrap();
    put_back(&mut s, deleted).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    let held = |name: &str| s.catalog.albums().filter(|a| a.name == name).map(|a| (a.parent, a.photos.clone())).collect::<Vec<_>>();
    assert_eq!(held("Trips").len(), 1);
    let harbours = held("Harbour");
    assert!(harbours.len() == 2 && harbours[0].0 == harbours[1].0 && harbours[0].0.is_some(), "{harbours:?}");
    assert_ne!(harbours[0].1, harbours[1].1);
    assert_eq!(lib.edit(|l| l.albums.len()), 3);
    assert!(put_back(&mut s, deleted).is_err(), "only once");
}

#[test]
fn undo_never_takes_back_a_rating_or_time_given_elsewhere() {
    let dir = Dir::new("undo-elsewhere");
    let (lib, ids, mut s, live) = changing(&dir);
    let one = numbers(&s, &ids[..1]);
    s.execute("photo.rate", &json!({"ids": one, "rating": 5})).unwrap();
    s.execute("photo.setCaptureTime", &json!({"ids": one, "shift": 3600})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    let time = lib.edit(|l| {
        l.change_elsewhere(&ids[0], |a| (a.rating, a.created) = (3, a.created.map(|t| t + 7200.0)));
        l.items[0].asset.created
    });
    settle(&mut s, &live);
    let _ = s.execute("edit.undo", &json!({}));
    assert_eq!((s.undo.len(), s.redo.len(), s.linked_waiting()), (0, 0, 0));
    assert_eq!(lib.edit(|l| (l.items[0].asset.rating, l.items[0].asset.created)), (3, time));
}

#[test]
fn times_read_in_another_time_zone_are_read_again_before_any_is_changed() {
    let dir = Dir::new("zone");
    let (lib, ids, mut s, live) = changing(&dir);
    assert!(!s.follow_linked(&lib.info()).unwrap().is_empty(), "the same zone");
    s.close_library().unwrap();
    drop((s, live));
    let file = dir.library().join(STATE_FILE);
    let mut state: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    state["zone"] = json!("Elsewhere/Else");
    std::fs::write(&file, state.to_string()).unwrap();

    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    let token = s.follow_linked(&lib.info()).unwrap();
    assert!(token.is_empty(), "everything is listed again");
    s.start_linked_changes(super::send::Can::of(&lib));
    let shift = |s: &mut Session| s.execute("photo.setCaptureTime", &json!({"ids": numbers(s, &ids[..1]), "shift": 3600}));
    let was = lib.edit(|l| l.items[0].asset.created);
    let why = shift(&mut s).unwrap_err().to_string();
    assert!(why.contains("time zone"), "{why}");
    assert_eq!((s.linked_waiting(), lib.edit(|l| l.items[0].asset.created)), (0, was));

    let live = start(&dir, &lib, token);
    settle(&mut s, &live);
    shift(&mut s).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_ne!(lib.edit(|l| l.items[0].asset.created), was);
}

#[test]
fn notes_of_a_later_version_are_kept_when_a_photo_leaves() {
    let dir = Dir::new("journal-later");
    let (lib, ids, mut s, live) = changing(&dir);
    s.execute("photo.rate", &json!({"ids": numbers(&s, &ids[..2]), "rating": 5})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    let file = dir.library().join("linked-changes.jsonl");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("{\"new\": \"kind of note\"}\n");
    text.push_str(&format!("{{\"new\": \"{}\"}}\n", ids[0]));
    std::fs::write(&file, text).unwrap();
    lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.hidden = true));
    settle(&mut s, &live);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("kind of note") && !text.contains(&ids[0]), "{text}");
    assert_eq!(changes(&mut s)[0]["photos"], 1);
}

#[test]
fn values_that_went_back_and_forth_are_put_back_one_step_at_a_time() {
    let dir = Dir::new("journal-back-and-forth");
    let (lib, ids, mut s, live) = changing(&dir);
    let one = numbers(&s, &ids[..1]);
    let facts = |lib: &Shared| lib.edit(|l| (l.items[0].asset.rating, l.items[0].asset.keywords.clone()));
    let mut were = Vec::new();
    for (rating, words) in [(5, "addKeywords"), (0, "removeKeywords"), (5, "addKeywords"), (3, "removeKeywords")] {
        for (id, p) in [("photo.rate", json!({"ids": one, "rating": rating})), ("photo.setMeta", json!({"ids": one, words: ["w"]}))] {
            were.push(facts(&lib));
            s.execute(id, &p).unwrap();
            assert!(settle(&mut s, &live).is_empty());
        }
    }
    drop((s, live));
    let (mut s, mut live) = restarted(&dir, &lib);
    while let Some(was) = were.pop() {
        let noted = changes(&mut s);
        // (the rating and the word are independent of each other)
        assert!(noted.len() <= 2, "one for each value: {noted:?}");
        // what is refused, or undone, is offered again
        lib.edit(|l| l.refuses = Some(EditError::Declined));
        put_back(&mut s, &noted[0]).unwrap();
        assert!(!settle(&mut s, &live).is_empty());
        lib.edit(|l| l.refuses = None);
        assert_eq!(changes(&mut s), noted);
        put_back(&mut s, &noted[0]).unwrap();
        assert!(settle(&mut s, &live).is_empty());
        assert_eq!(facts(&lib), was);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(settle(&mut s, &live).is_empty());
        assert_eq!(changes(&mut s)[0]["values"], noted[0]["values"]);
        let again = changes(&mut s);
        put_back(&mut s, &again[0]).unwrap();
        assert!(settle(&mut s, &live).is_empty());
        drop((s, live));
        (s, live) = restarted(&dir, &lib);
    }
    assert!(changes(&mut s).is_empty(), "{:?}", changes(&mut s));
}

#[test]
fn an_album_brought_back_is_not_offered_to_be_emptied() {
    let dir = Dir::new("journal-returned");
    let (lib, ids, mut s, live) = changing(&dir);
    let album = s.execute("album.create", &json!({"name": "Restart test"})).unwrap()["id"].clone();
    s.execute("album.addPhotos", &json!({"id": album, "ids": numbers(&s, &ids[..2])})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(changes(&mut s)[0]["values"], "−2");
    s.execute("album.delete", &json!({"id": album})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    drop((s, live));
    let (mut s, live) = restarted(&dir, &lib);
    let noted = changes(&mut s);
    assert_eq!(noted.len(), 1);
    put_back(&mut s, &noted[0]).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    drop((s, live));
    let (mut s, live) = restarted(&dir, &lib);
    assert!(changes(&mut s).is_empty(), "{:?}", changes(&mut s));
    // what comes to it from now on can be taken back
    let id = s.catalog.albums().find(|a| a.name == "Restart test").unwrap().id.0;
    s.execute("album.addPhotos", &json!({"id": id, "ids": numbers(&s, &ids[2..3])})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(changes(&mut s)[0]["values"], "−1");
}

#[test]
fn a_row_of_changes_reads_the_albums_once() {
    let dir = Dir::new("albums-once");
    let (lib, ids, mut s, live) = changing(&dir);
    lib.edit(|l| {
        let album = |n: usize| (Album { id: format!("A{n}"), title: format!("Album {n}"), ..Album::default() }, ids.clone());
        l.set_albums((0..10).map(album).collect());
    });
    settle(&mut s, &live);
    lib.edit(|l| l.albums_read = 0);
    for rating in [1, 2, 3, 4, 5, 1, 2, 3, 4, 5] {
        s.execute("photo.rate", &json!({"ids": numbers(&s, &ids[..1]), "rating": rating})).unwrap();
    }
    assert!(settle(&mut s, &live).is_empty());
    let read = lib.edit(|l| l.albums_read);
    assert!(read < 5 * 10, "the ten albums were read {read} times for ten ratings");
    // what the albums hold is not told late for good: a new favourite is no change of an album
    lib.edit(|l| l.change_elsewhere(&ids[1], |a| a.favourite = true));
    settle(&mut s, &live);
    let favourites = s.linked_favourites().unwrap();
    assert_eq!(s.catalog.album(favourites).unwrap().photos, [photo(&s, &ids[1]).id]);
}

#[test]
fn a_start_before_the_albums_were_read_finds_what_they_are_owed() {
    let dir = Dir::new("albums-owed");
    let (lib, ids, mut s, live) = changing(&dir);
    lib.edit(|l| l.change_elsewhere(&ids[1], |a| (a.favourite, a.rating) = (true, 5)));
    // the photo has come, and its album not yet
    until(&mut s, &live, |e| matches!(e, Event::Sync(b) if !b.assets.is_empty()));
    assert_eq!(photo(&s, &ids[1]).rating, 5);
    s.close_library().unwrap();
    drop((s, live));
    let (s, _live) = restarted(&dir, &lib);
    assert_eq!(s.catalog.album(s.linked_favourites().unwrap()).unwrap().photos.len(), 1);
}

#[test]
fn a_picture_that_is_slow_to_come_does_not_hold_up_the_others() {
    let dir = Dir::new("slow-picture");
    let (lib, ids, _s, _) = changing(&dir);
    let (release, slow) = std::sync::mpsc::channel::<()>();
    let live = Live::start(Arc::new(Slow { lib, id: ids[0].clone(), wait: Arc::new(slow.into()) }), Vec::new(), dir.0.join("made"), || ()).unwrap();
    for id in ids.iter().rev() {
        live.want(Wanted { asset: id.clone(), file: dir.0.join("made/00").join(encode(id)) });
    }
    let mut come = Vec::new();
    let end = Instant::now() + Duration::from_secs(20);
    while come.len() < ids.len() {
        assert!(Instant::now() < end, "only {come:?}");
        match live.poll() {
            Some(Event::StandIn(wanted, _)) => come.push(wanted.asset),
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(2)),
        }
        if come.len() + 1 == ids.len() {
            let _ = release.send(());
        }
    }
    assert_eq!(come.last(), Some(&ids[0]));
}

/// A provider one of whose pictures doesn't come until it is told to.
#[derive(Clone)]
struct Slow {
    lib: Shared,
    id: String,
    wait: Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>,
}

impl Provider for Slow {
    fn info(&self) -> Info {
        self.lib.info()
    }
    fn available(&self) -> std::result::Result<(), String> {
        Ok(())
    }
    fn open(&self) -> std::result::Result<Box<dyn super::provider::PhotoLibrary>, String> {
        Ok(Box::new(self.clone()))
    }
}

impl super::provider::PhotoLibrary for Slow {
    fn asset_ids(&self) -> std::result::Result<Vec<String>, String> {
        self.lib.asset_ids()
    }
    fn assets_by_id(&self, ids: &[String]) -> std::result::Result<Vec<super::provider::Asset>, String> {
        self.lib.assets_by_id(ids)
    }
    fn favourites(&self) -> std::result::Result<Option<Vec<String>>, String> {
        self.lib.favourites()
    }
    fn albums(&self) -> std::result::Result<Vec<Album>, String> {
        super::provider::PhotoLibrary::albums(&self.lib)
    }
    fn album_assets(&self, album: &str) -> std::result::Result<Vec<String>, String> {
        self.lib.album_assets(album)
    }
    fn change_token(&self) -> std::result::Result<Vec<u8>, String> {
        self.lib.change_token()
    }
    fn changes_since(&self, token: &[u8]) -> std::result::Result<Option<super::provider::Changes>, String> {
        self.lib.changes_since(token)
    }
    fn picture(&self, id: &str, long_edge: u32) -> std::result::Result<Vec<u8>, String> {
        if id == self.id {
            let _ = self.wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
        }
        self.lib.picture(id, long_edge)
    }
    fn original_here(&self, id: &str) -> Option<bool> {
        self.lib.original_here(id)
    }
    fn fetch_original(
        &self,
        id: &str,
        to: &Path,
        cancel: &std::sync::atomic::AtomicBool,
        progress: &mut dyn FnMut(f64),
    ) -> std::result::Result<(), super::provider::FetchError> {
        self.lib.fetch_original(id, to, cancel, progress)
    }
}
