//! What a linked library shows, and what runs in it.

use super::*;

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
    let (raw, pair, third, video, hidden) = lib.edit(|l| {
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
        let third = l.add("P3.JPG", b"", Cloud::Here);
        let video = l.add("V.MOV", b"", Cloud::Here);
        l.change_elsewhere(&video, |a| a.video = true);
        let hidden = l.add("H.JPG", b"", Cloud::Here);
        l.change_elsewhere(&hidden, |a| a.hidden = true);
        (raw, pair, third, video, hidden)
    });
    let mut s = dir.session();
    assert_eq!(sync(&dir, &mut s, &lib).added, 3);

    let p = photo(&s, &pair);
    assert_eq!((p.file_name.as_str(), p.rating, p.meta.caption.as_str()), ("P2.RW2", 4, "Harbour"), "a pair shows as its raw");
    assert_eq!((p.meta.gps, &p.meta.keywords), (Some((59.3, 18.1)), &vec!["sea".to_owned()]));
    assert!(s.linked_photo(&video).is_none(), "videos are left out");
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
        l.delete_elsewhere(&third);
        l.change_elsewhere(&pair, |a| a.favourite = false);
        l.history.len()
    });
    let mut s = dir.session();
    let done = sync(&dir, &mut s, &lib);
    assert_eq!((done.added, done.removed), (0, 1));
    assert_eq!((photo(&s, &raw).rating, photo(&s, &raw).flag), (5, Flag::Pick), "Photos' rating, and our own mark kept");
    assert!(photo(&s, &third).deleted && album_names(&s, &pair).is_empty());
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
    live.want(For::View, first.clone());
    live.want(For::View, second.clone());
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
    // what writes, moves or makes files, or takes a photo's record away
    for id in [
        "folder.move",
        "folder.rename",
        "folder.saveMetadata",
        "library.emptyRecentlyDeleted",
        "library.removeFolder",
        "merge.hdr",
        "metadata.applyPreset",
        "photo.convertToDng",
        "photo.deletePermanently",
        "photo.duplicate",
        "photo.editExternal",
        "photo.moveToFolder",
        "photo.rename",
        "photo.saveMetadataToFile",
        "photo.virtualCopy",
    ] {
        assert!(crate::cmd::find_command(id).is_some(), "{id} exists");
        assert!(!policy::allows(id) && !policy::sends(id) && !policy::develops(id), "{id}");
    }

    let mut own = Session::with_demo();
    own.execute("library.select", &json!({"ids": [1]})).unwrap();
    own.execute("photo.rate", &json!({"rating": 3})).unwrap();
    assert!(own.apply_linked(Default::default()).is_err(), "never into the user's own library");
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
    s.linked.providers.push(Arc::new(Shared::default()));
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

#[test]
fn videos_that_an_earlier_version_took_in_are_left_out() {
    let dir = Dir::new("videos");
    let lib = Shared::default();
    let [still, video] = lib.edit(|l| ["a.jpg", "v.MOV"].map(|n| l.add(n, b"", Cloud::Here)));
    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    // as one was kept then
    let mut old = lightcraft_catalog::Photo::clone(photo(&s, &video));
    old.kind = lightcraft_catalog::MediaKind::Video;
    let id = old.id;
    s.apply_outside_history(vec![lightcraft_catalog::Op::RemovePhoto { id }, lightcraft_catalog::Op::AddPhoto { photo: Box::new(old) }]).unwrap();
    s.close_library().unwrap();
    drop(s);

    let mut s = dir.session();
    s.follow_linked(&lib.info()).unwrap();
    s.leave_out_linked_videos().unwrap();
    assert!(s.linked_photo(&video).is_none(), "not in Recently Deleted either");
    assert!(!photo(&s, &still).deleted);
    assert!(lib.edit(|l| l.items.iter().any(|i| i.asset.id == video)), "the provider keeps it");
}

#[test]
fn a_thumbnail_made_ahead_serves_smaller_views_and_downloads_nothing() {
    let dir = Dir::new("ahead");
    let lib = Shared::default();
    let ids = lib.edit(|l| {
        let ids = [Cloud::Here, Cloud::Downloads].map(|cloud| l.add("a.jpg", b"", cloud));
        l.items.iter_mut().for_each(|i| i.picture = png(600, 400));
        ids
    });
    let mut s = dir.session();
    sync(&dir, &mut s, &lib);
    let live = Live::start(Arc::new(lib.clone()), Vec::new(), &dir.library(), || ()).unwrap();
    let [here, online] = ids.each_ref().map(|id| photo(&s, id).id);
    for (asset, id) in ids.iter().zip([here, online]) {
        assert_eq!(s.linked_thumb_size(id, 256), None);
        live.keep(asset.clone(), s.linked_thumb_ahead(id, 384).unwrap());
    }
    let (mut kept, end) = (0, Instant::now() + Duration::from_secs(20));
    while kept < 2 {
        assert!(Instant::now() < end);
        match live.poll() {
            Some(Event::Kept) => kept += 1,
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
    assert_eq!((s.linked_thumb_size(here, 256), s.linked_thumb_size(here, 512)), (Some(384), None));
    assert!(s.linked_thumb_ahead(here, 384).is_none(), "once is enough");
    assert_eq!(s.linked_thumb_size(online, 256), None, "it is only online");
}
