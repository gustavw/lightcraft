//! Changes made here, sent to the provider.

use super::*;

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
            s.answered_linked_change(&crate::linked::send::make(&lib, &change)).unwrap();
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
    let gone = develop::work(&mut s, &live, Job::Delete(ids[..1].to_vec()));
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
fn every_change_and_its_answer_is_noted_and_without_a_note_nothing_is_changed() {
    let dir = Dir::new("receipts");
    let (lib, ids, mut s, live) = changing(&dir);
    let summary = || crate::linked::receipts::summary(&dir.library()).unwrap();
    assert!(summary().can_change && summary().asked.is_empty(), "opened, and nothing asked for");

    let numbers = numbers(&s, &ids[..2]);
    s.execute("photo.rate", &json!({"ids": numbers, "rating": 4})).unwrap();
    settle(&mut s, &live);
    let gone = develop::work(&mut s, &live, Job::Delete(ids[..1].to_vec()));
    assert_eq!(gone.fetched, 1);
    let now = summary();
    assert_eq!((now.asked.get("rating"), now.asked.get("deletePhotos"), now.done, now.refused), (Some(&1), Some(&1), 2, 0));
    let text = std::fs::read_to_string(dir.library().join("linked-receipts.jsonl")).unwrap();
    assert!(text.contains(&ids[0]) && !text.contains(".jpg") && !text.contains(".RW2"), "identifiers, and no names: {text}");

    // the file can't be written to
    let file = dir.library().join("linked-receipts.jsonl");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let before = lib.edit(|l| l.items.iter().map(|i| i.asset.rating).collect::<Vec<_>>());
    s.execute("photo.rate", &json!({"ids": numbers[1..], "rating": 1})).unwrap();
    let refused = settle(&mut s, &live);
    assert!(refused.iter().any(|why| why.contains("could not be noted")), "{refused:?}");
    assert_eq!(lib.edit(|l| l.items.iter().map(|i| i.asset.rating).collect::<Vec<_>>()), before);
}

#[test]
fn what_changes_elsewhere_while_a_photo_waits_for_its_album_is_not_lost() {
    let dir = Dir::new("send-meanwhile");
    let (lib, ids, mut s, live) = changing(&dir);
    let album = s.execute("album.create", &json!({"name": "New"})).unwrap()["id"].as_u64().unwrap();
    assert!(settle(&mut s, &live).is_empty());
    s.execute("album.addPhotos", &json!({"id": album, "ids": numbers(&s, &ids[..1])})).unwrap();
    // told while the change of the album waits, which is no change of the photo
    lib.edit(|l| l.change_elsewhere(&ids[0], |a| (a.caption, a.rating) = ("Harbour".into(), 4)));
    until(&mut s, &live, |e| matches!(e, Event::Sync(b) if !b.assets.is_empty()));
    assert!(settle(&mut s, &live).is_empty());
    let p = photo(&s, &ids[0]);
    assert_eq!((p.meta.caption.as_str(), p.rating), ("Harbour", 4));
}

#[test]
fn a_caption_can_be_undone_after_the_original_was_read() {
    let dir = Dir::new("undo-read");
    let (lib, ids, mut s, live) = changing(&dir);
    let caption = |s: &mut Session, text: &str| s.execute("photo.setMeta", &json!({"ids": numbers(s, &ids[..1]), "caption": text})).unwrap();
    caption(&mut s, "One");
    caption(&mut s, "Two");
    assert!(settle(&mut s, &live).is_empty());
    let mut info = crate::media::ProbeInfo::default();
    info.meta.camera = "Panasonic DC-S1RM2".into();
    s.apply_linked_original(&ids[0], info).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(settle(&mut s, &live).is_empty());
    assert_eq!(lib.edit(|l| l.items[0].asset.caption.clone()), "One");
    assert_eq!(photo(&s, &ids[0]).meta.camera, "Panasonic DC-S1RM2", "what the file says is no change of the person's");
}
