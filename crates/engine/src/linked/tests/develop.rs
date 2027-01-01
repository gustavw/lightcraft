//! Originals, and edits saved with the provider.

use super::*;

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

/// A library with one photo per name, followed, and the thread that serves it.
fn followed(dir: &Dir, lib: &Shared) -> (Session, Live) {
    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    let live = start(dir, lib, State::load(&dir.library()).token);
    until(&mut s, &live, up_to_date);
    (s, live)
}

/// Run a job, applying what comes of it as the window does.
pub(super) fn work(s: &mut Session, live: &Live, job: Job) -> super::cache::Fetched {
    assert!(live.run(job));
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(Instant::now() < end, "the job didn't end");
        match live.poll() {
            Some(Event::Develop(wanted, info, edit)) => drop(s.develop_linked(&wanted.asset, &info, edit).unwrap()),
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
fn an_edit_is_not_saved_from_the_small_picture_when_its_original_is_gone() {
    let dir = Dir::new("save-gone");
    let lib = Shared::default();
    let asset = lib.edit(|l| {
        let id = l.add("P.png", &png(60, 40), Cloud::Here);
        l.items[0].picture = png(30, 20);
        id
    });
    let (mut s, live) = followed(&dir, &lib);
    develop(&mut s, &live, &asset);
    expose(&mut s, &asset, 1.0);
    let open = photo(&s, &asset);
    let (id, file) = (open.id, open.library_file().unwrap().to_owned());
    std::fs::remove_file(file).unwrap();
    let why = s.save_linked(&[id], true).err().unwrap().to_string();
    assert!(why.contains("fetched again"), "it says what to do: {why}");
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

#[test]
fn opening_several_photos_leaves_each_its_original_whatever_the_limit() {
    let dir = Dir::new("open-several");
    let lib = Shared::default();
    let assets = lib.edit(|l| ["P.png", "Q.png"].map(|n| l.add(n, &png(60, 40), Cloud::Here)));
    let (mut s, live) = followed(&dir, &lib);
    let file = |s: &Session, a: &String| fetched_path(&dir.library(), photo(s, a)).unwrap();
    let wanted = assets.iter().map(|a| Wanted { asset: a.clone(), file: file(&s, a) }).collect();
    let probe = crate::cmd::reload::file_probe(&s).unwrap();
    let dir_of = fetched_dir(&dir.library());
    let fetch = Fetch { wanted, cancel: Default::default(), limit: 1, dir: dir_of, probe, keep: Default::default(), develop: true };
    assert_eq!(work(&mut s, &live, Job::Fetch(fetch)).fetched, 2);
    for a in &assets {
        assert!(super::edit::is_open(photo(&s, a)) && Path::new(photo(&s, a).library_file().unwrap()).exists());
    }
}
