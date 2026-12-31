//! Earlier values, put back.

use super::*;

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
fn a_time_in_the_hour_that_the_clock_shows_twice_is_not_replaced() {
    use crate::import::local_civil;
    // (where this runs may have no summer time)
    let twice = (0..2 * 366 * 48).map(|n| 1_700_000_000 / 1_800 * 1_800 + n * 1_800).find(|at| local_civil(*at) == local_civil(at + 3_600));
    let Some(twice) = twice else { return lightcraft_testkit::skip!(System, "a time zone with summer time") };
    let dir = Dir::new("journal-twice");
    let (lib, ids, mut s, live) = changing(&dir);
    lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.created = Some(twice as f64)));
    settle(&mut s, &live);
    let shift =
        |s: &mut Session, id: &String| s.execute("photo.setCaptureTime", &json!({"ids": numbers(s, std::slice::from_ref(id)), "shift": 86_400}));
    let why = shift(&mut s, &ids[0]).unwrap_err().to_string();
    assert!(why.contains("twice"), "{why}");
    assert_eq!((s.linked_waiting(), photo(&s, &ids[0]).captured.clone()), (0, Some(local_civil(twice))));
    shift(&mut s, &ids[1]).unwrap();
}
