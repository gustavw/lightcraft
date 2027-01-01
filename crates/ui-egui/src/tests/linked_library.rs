//! A linked library in the window, on a stand-in provider.

use std::path::PathBuf;
use std::time::Duration;

use lightcraft_engine::Session;
use lightcraft_engine::linked::folder_name;
use lightcraft_provider::standin::{Cloud, NAME, Shared};
use lightcraft_provider::{Ability, Edited, Provider};
use serde_json::json;

use crate::headless::Headless;
use crate::linked_library::{CLOSE, DEVELOP, FAVOURITE, Question, REVERT, SAVE};
use crate::render::Slot;
use crate::state::Dialog;
use crate::{LightcraftApp, Services};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn picture() -> Vec<u8> {
    let image = lightcraft_raster::Rgba8 { width: 60, height: 40, data: vec![[200, 90, 30, 255]; 60 * 40] };
    lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&image), &Default::default()).unwrap()
}

/// The app on a new linked library, whose provider holds three photos: the last has no picture.
fn app(name: &str) -> (Dir, Shared, Headless) {
    let dir = std::env::temp_dir().join(format!("lc-ui-linked-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let photos = Shared::default();
    photos.edit(|l| {
        for name in ["a.jpg", "b.RW2", "c.RW2"] {
            l.add(name, b"", Cloud::Here);
        }
        l.items[0].picture = picture();
        l.items[1].picture = picture();
    });
    let mut session = Session::new().with_fs();
    session.open_library(dir.join("own"), false).unwrap();
    let mut app = LightcraftApp::new(session, Services::default());
    app.session.linked.providers.push(std::sync::Arc::new(photos.clone()));
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    h.app.run("app.openLibrary", json!({"path": dir.join(folder_name(&photos.info())).to_string_lossy()})).unwrap();
    (Dir(dir), photos, h)
}

fn pictures(h: &Headless) -> usize {
    h.app.session.catalog.photos().filter(|p| h.app.renderer.textures.contains_key(&Slot::Thumb(p.id))).count()
}

#[test]
fn the_grid_shows_the_pictures_the_provider_gives() {
    let (_dir, photos, mut h) = app("grid");
    assert!(h.step_until(Duration::from_secs(20), |h| pictures(h) == 2), "{} pictures", pictures(&h));
    assert_eq!(h.app.session.catalog.photos().count(), 3);
    assert!(h.app.session.activity.list().is_empty(), "the row goes when Photos has been read");
    let warned = h.app.session.catalog.photos().filter(|p| crate::thumb::offline_original(&h.app, p).is_some()).count();
    assert_eq!(warned, 0, "an original that stays in Photos is not offline");

    // taken in while the window is open
    photos.edit(|l| {
        l.add("d.jpg", b"", Cloud::Here);
        l.items[3].picture = picture();
    });
    assert!(h.step_until(Duration::from_secs(20), |h| pictures(h) == 3), "{} pictures", pictures(&h));

    assert!(h.app.ui.toast.is_none(), "nothing the window does by itself is refused aloud: {:?}", h.app.ui.toast);

    // back in the user's own library, nothing of this goes on
    let own = _dir.0.join("own");
    h.app.run("app.openLibrary", json!({"path": own.to_string_lossy()})).unwrap();
    h.step();
    assert!(!crate::linked_library::is_open(&h.app) && h.app.session.catalog.is_empty());
}

#[test]
fn a_refusal_is_said_and_shows_nothing() {
    let (dir, photos, mut h) = app("refusal");
    photos.edit(|l| l.swapped = true);
    assert!(h.step_until(Duration::from_secs(20), |h| h.app.ui.toast.is_some()));
    let text = h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
    assert!(text.contains(NAME), "{text}");
    assert_eq!(h.app.session.catalog.photos().count(), 0);
    drop(dir);
}

#[test]
fn fetched_originals_give_their_metadata_and_can_be_cleared() {
    let (dir, photos, mut h) = app("fetch");
    photos.edit(|l| {
        l.items[0].original = picture();
        l.items[1].original = picture();
        l.items[1].cloud = Cloud::Offline;
    });
    let wait = Duration::from_secs(20);
    assert!(h.step_until(wait, |h| h.app.session.catalog.photos().count() == 3));
    let id = |h: &Headless, name: &str| h.app.session.catalog.photos().find(|p| p.file_name == name).unwrap().id.0;
    let (good, offline) = (id(&h, "a.jpg"), id(&h, "b.RW2"));
    let toast = |h: &Headless| h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
    let note = |h: &mut Headless| h.app.session.execute("photo.allMetadata", &json!({"id": good})).unwrap()["note"].clone();
    assert!(note(&mut h).is_string());

    h.app.run(crate::linked_library::FETCH, json!({"ids": [good, offline]})).unwrap();
    assert!(h.app.run(crate::linked_library::CLEAR, json!({})).is_err(), "one job at a time");
    assert!(h.step_until(wait, |h| h.app.ui.toast.is_some()));
    assert!(toast(&h).contains("b.RW2") && toast(&h).contains("offline"), "{}", toast(&h));
    assert!(note(&mut h).is_null(), "read from the fetched file");

    h.app.ui.toast = None;
    h.app.run(crate::linked_library::CLEAR, json!({})).unwrap();
    assert!(h.step_until(wait, |h| h.app.ui.toast.is_some()));
    assert!(note(&mut h).is_string(), "gone again");

    let own = dir.0.join("own");
    h.app.run("app.openLibrary", json!({"path": own.to_string_lossy()})).unwrap();
    h.step();
    assert!(h.app.run(crate::linked_library::FETCH, json!({})).is_err(), "only for a linked library");
}

#[test]
fn the_info_panel_follows_a_fetch() {
    let (_dir, photos, mut h) = app("info");
    photos.edit(|l| l.items[1].original = picture());
    let wait = Duration::from_secs(20);
    assert!(h.step_until(wait, |h| h.app.session.catalog.photos().count() == 3));
    let probe = h.app.session.media.file_probe.clone().unwrap();
    h.app.session.media.file_probe = Some(std::sync::Arc::new(move |path: &str| {
        let mut info = probe(path)?;
        info.meta.camera = "Panasonic DC-S9".into();
        info.file_size = 26 << 20;
        Ok(info)
    }));
    let id = h.app.session.catalog.photos().find(|p| p.file_name == "b.RW2").unwrap().id.0;
    h.app.run("library.select", json!({"ids": [id]})).unwrap();
    h.app.ui.right = crate::state::RightPanel::Info;
    h.step();
    let says = |h: &Headless, what: &str| h.painted_text().iter().any(|t| t.contains(what));
    assert!(says(&h, "Dimensions") && !says(&h, "DC-S9"));

    h.app.run(crate::linked_library::FETCH, json!({})).unwrap();
    assert!(h.step_until(wait, |h| says(h, "DC-S9")), "the camera shows without choosing the photo again");
    assert!(says(&h, "26") && !says(&h, "0 B"), "{:?}", h.painted_text());
}

#[test]
fn an_original_only_online_is_marked_until_it_is_fetched() {
    let (_dir, photos, mut h) = app("cloud");
    photos.edit(|l| {
        l.items[1].original = picture();
        l.items[1].cloud = Cloud::Downloads;
    });
    let wait = Duration::from_secs(20);
    assert!(h.step_until(wait, |h| h.app.session.catalog.photos().count() == 3));
    let id = h.app.session.catalog.photos().find(|p| p.file_name == "b.RW2").unwrap().id.0;
    h.app.run("library.select", json!({"ids": [id]})).unwrap();
    h.app.ui.right = crate::state::RightPanel::Info;
    let marked = |h: &Headless| h.app.widgets.iter().filter(|(w, _)| w.contains("offline")).map(|(w, _)| w.clone()).collect::<Vec<_>>();
    let says = |h: &Headless, what: &str| h.painted_text().iter().any(|t| t == what);
    assert!(h.step_until(wait, |h| says(h, crate::linked_library::IN_CLOUD)), "{:?}", h.painted_text());
    h.step();
    assert!(!marked(&h).is_empty() && marked(&h).iter().all(|w| w.ends_with(&format!(":{id}"))), "that photo only: {:?}", marked(&h));

    h.app.run(crate::linked_library::FETCH, json!({})).unwrap();
    assert!(h.step_until(wait, |h| says(h, &format!("Original fetched from {NAME}")) && marked(h).is_empty()), "{:?}", marked(&h));
    assert!(h.step_until(wait, |h| h.app.ui.toast.is_some()), "the fetch has ended");
    h.app.run(crate::linked_library::CLEAR, json!({})).unwrap();
    assert!(h.step_until(wait, |h| !marked(h).is_empty()), "the copy is gone, so it is marked again");
}

#[test]
fn what_would_use_the_stand_in_or_add_files_is_refused() {
    let (dir, _photos, mut h) = app("refused");
    assert!(h.step_until(Duration::from_secs(20), |h| h.app.session.catalog.photos().count() == 3));
    h.app.run("library.selectAll", json!({})).unwrap();
    let out = dir.0.join("out.jpg");
    for (id, p) in [
        ("app.export", json!({"path": out.to_string_lossy()})),
        ("app.exportPrevious", json!({})),
        ("app.copyPhoto", json!({})),
        ("app.print", json!({})),
        ("app.contactSheet", json!({})),
        ("app.slideshowExport", json!({})),
        ("dialog.export", json!({})),
        ("file.addPhotos", json!({})),
        ("photo.locate", json!({})),
        ("photo.addedNextYear", json!({})),
    ] {
        let why = h.app.run(id, p).expect_err(id);
        assert!(why.contains(NAME), "{id}: {why}");
    }
    assert!(!out.exists() && h.app.ui.dialog.is_none());
    let dropped = dir.0.join("dropped.png");
    std::fs::write(&dropped, picture()).unwrap();
    assert!(crate::import::start_paths(&mut h.app, vec![dropped.to_string_lossy().into()]).is_err());
    assert!(h.app.import.is_none());
    // dropped before a library was open
    h.app.waiting_import.files = vec![dropped.to_string_lossy().into()];
    assert!(h.step_until(Duration::from_secs(5), |h| h.app.waiting_import.files.is_empty()));
    assert!(h.app.import.is_none());
    h.app.run("view.photoGrid", json!({})).unwrap();

    // the user's own library is as before
    let own = dir.0.join("own");
    h.app.run("app.openLibrary", json!({"path": own.to_string_lossy()})).unwrap();
    h.step();
    assert!(crate::import::start_paths(&mut h.app, vec![dropped.to_string_lossy().into()]).is_ok());
}

#[test]
fn a_picture_that_failed_is_asked_for_again() {
    let (_dir, photos, mut h) = app("retry");
    let wait = Duration::from_secs(20);
    assert!(h.step_until(wait, |h| pictures(h) == 2));
    photos.edit(|l| l.items[2].picture = picture()); // the Mac is online again
    assert!(h.step_until(wait, |h| pictures(h) == 3));
}

#[test]
fn a_fetched_original_that_cannot_be_read_is_not_said_to_be_online() {
    let (_dir, photos, mut h) = app("unreadable");
    photos.edit(|l| (l.items[1].original, l.items[1].cloud) = (b"not a photo".to_vec(), Cloud::Downloads));
    let wait = Duration::from_secs(20);
    assert!(h.step_until(wait, |h| h.app.session.catalog.photos().count() == 3));
    let photo = h.app.session.catalog.photos().find(|p| p.file_name == "b.RW2").unwrap().clone();
    assert!(h.step_until(wait, |h| crate::linked_library::only_in_cloud(&h.app, &photo)));
    h.app.run(crate::linked_library::FETCH, json!({"ids": [photo.id.0]})).unwrap();
    assert!(h.step_until(wait, |h| h.app.ui.toast.is_some()));
    assert!(h.app.ui.toast.as_ref().unwrap().0.contains("b.RW2"));
    assert_eq!(crate::linked_library::original_note(&h.app, &photo), Some(format!("Original fetched from {NAME}")));
}

#[test]
fn the_file_menu_lists_the_providers_there_are() {
    use crate::menubar::{MenuNode, menu_bar};
    let listed = |app: &LightcraftApp| {
        menu_bar(app).into_iter().flat_map(|(_, nodes)| nodes).find_map(|n| match n {
            MenuNode::Submenu { label, children, .. } if label == "Browse Another Photo Library" => Some(children.len()),
            _ => None,
        })
    };
    let (_dir, _photos, h) = app("menu");
    assert_eq!(listed(&h.app), Some(1));
    assert_eq!(listed(&LightcraftApp::new(Session::new(), Services::default())), None, "nothing to browse");
}

#[test]
fn a_command_right_after_the_library_opens_is_refused_too() {
    let (_dir, _photos, mut h) = app("at-once");
    assert!(h.app.run("app.export", json!({})).is_err_and(|e| e.contains(NAME)));
}

#[test]
fn a_provider_that_cannot_be_reached_is_said_and_its_photos_stay() {
    let (_dir, photos, mut h) = app("trouble");
    let wait = Duration::from_secs(20);
    assert!(h.step_until(wait, |h| h.app.session.catalog.photos().count() == 3));
    photos.edit(|l| l.down = Some("no network".into()));
    assert!(h.step_until(wait, |h| h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains("no network") && t.0.contains(NAME))));
    assert_eq!(h.app.session.catalog.photos().filter(|p| !p.deleted).count(), 3);
    photos.edit(|l| {
        l.down = None;
        l.add("d.jpg", b"", Cloud::Here);
    });
    assert!(h.step_until(wait, |h| h.app.session.catalog.photos().count() == 4), "followed again by itself");
}

#[test]
fn a_picture_on_screen_stays_when_a_newer_one_cannot_be_had() {
    let (_dir, photos, mut h) = app("deleted");
    let wait = Duration::from_secs(20);
    assert!(h.step_until(wait, |h| pictures(h) == 2));
    let find = |h: &Headless| h.app.session.catalog.photos().find(|p| p.file_name == "a.jpg").unwrap().clone();
    let id = find(&h).id;
    // the provider notes a change as it deletes the photo
    photos.edit(|l| {
        let asset = l.items[0].asset.id.clone();
        l.items[0].picture = Vec::new();
        l.change_elsewhere(&asset, |_| ());
    });
    let before = find(&h).content_hash.clone();
    assert!(h.step_until(wait, |h| find(h).content_hash != before));
    photos.edit(|l| {
        let asset = l.items[0].asset.id.clone();
        l.delete_elsewhere(&asset);
    });
    assert!(h.step_until(wait, |h| find(h).deleted));
    h.app.session.source = lightcraft_engine::LibrarySource::RecentlyDeleted;
    // (long enough for it to be asked for again)
    let lost = h.step_until(Duration::from_secs(4), |h| !h.app.renderer.textures.contains_key(&Slot::Thumb(id)));
    assert!(!lost, "the picture that was shown is gone");
}

/// The app with its first photo open for developing, and the photo's id.
fn developing(name: &str) -> (Dir, Shared, Headless, u64) {
    let (dir, photos, mut h) = app(name);
    photos.edit(|l| l.items[0].original = picture());
    assert!(h.step_until(WAIT, |h| pictures(h) == 2));
    let id = h.app.session.catalog.photos().find(|p| p.file_name == "a.jpg").unwrap().id.0;
    h.app.run("library.select", json!({"ids": [id]})).unwrap();
    h.app.run(DEVELOP, json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| unsaved(h).is_some() && idle(h)), "{:?}", h.app.ui.toast);
    h.app.run("develop.set", json!({"control": "light.exposure", "value": 1.0})).unwrap();
    assert_eq!(unsaved(&h), Some(true));
    (dir, photos, h, id)
}

const WAIT: Duration = Duration::from_secs(20);

/// Whether the photo that is open for developing has unsaved settings; `None`: none is open.
fn unsaved(h: &Headless) -> Option<bool> {
    let session = &h.app.session;
    let photo = session.catalog.photos().find(|p| lightcraft_engine::linked::edit::is_open(p))?;
    Some(session.unsaved_linked(photo.id))
}

fn idle(h: &Headless) -> bool {
    h.app.session.activity.list().is_empty()
}

/// Which question is asked, if any.
fn asked(h: &Headless) -> Option<Question> {
    match &h.app.ui.dialog {
        Some(Dialog::LinkedLibrary(asked)) => Some(asked.question),
        _ => None,
    }
}

fn answer_yes(h: &mut Headless) {
    let mut dialog = h.app.ui.dialog.take().unwrap();
    crate::dialogs::confirm_open_dialog(&mut h.app, &mut dialog).unwrap();
}

#[test]
fn an_edit_is_saved_closed_and_reverted_from_the_window() {
    let (_dir, photos, mut h, id) = developing("edit");
    let status = h.app.session.execute("linkedLibrary.status", &json!({})).unwrap();
    assert_eq!(status["developing"], json!([{"id": id, "unsaved": true}]));
    let edited = |photos: &Shared| photos.edit(|l| l.items[0].edited.clone());
    let made = picture();
    h.app.run(SAVE, json!({})).unwrap();
    assert!(h.app.run(CLOSE, json!({})).is_err(), "not while it is saved");
    assert!(h.step_until(WAIT, |h| unsaved(h) == Some(false) && idle(h)), "{:?}", h.app.ui.toast);
    assert!(matches!(edited(&photos), Edited::Here(_)) && photos.edit(|l| l.items[0].picture != made));

    h.app.run(CLOSE, json!({})).unwrap();
    assert!(asked(&h).is_none() && unsaved(&h).is_none(), "nothing would be lost");
    // the provider's new picture is shown, not the one from before
    let now = photos.edit(|l| (l.items[0].asset.modified.unwrap() * 1000.0) as i64).to_string();
    let hash = |h: &Headless| h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().content_hash.clone().unwrap();
    assert!(h.step_until(WAIT, |h| hash(h).ends_with(&now) && pictures(h) == 2), "{}", hash(&h));

    h.app.run(REVERT, json!({})).unwrap();
    assert_eq!(asked(&h), Some(Question::Revert));
    h.step();
    assert!(matches!(edited(&photos), Edited::Here(_)), "asked first");
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |_| edited(&photos) == Edited::No));
}

#[test]
fn another_edit_is_replaced_only_after_a_yes() {
    let (_dir, photos, mut h, _) = developing("conflict");
    photos.edit(|l| {
        let id = l.items[0].asset.id.clone();
        l.edit_elsewhere(&id, &picture(), Edited::Elsewhere);
    });
    h.app.run(SAVE, json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| asked(h).is_some()), "{:?}", h.app.ui.toast);
    assert_eq!(asked(&h), Some(Question::Replace));
    assert!(photos.edit(|l| l.items[0].edited == Edited::Elsewhere));
    assert_eq!(unsaved(&h), Some(true));
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |h| unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
    assert!(photos.edit(|l| matches!(l.items[0].edited, Edited::Here(_))));
}

#[test]
fn settings_that_are_not_saved_are_not_lost_in_silence() {
    let (_dir, _photos, mut h, id) = developing("unsaved");
    h.app.run(crate::linked_library::CLEAR, json!({})).unwrap();
    assert!(h.step_until(WAIT, idle));
    let file = h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().library_file().unwrap().to_owned();
    assert!(std::path::Path::new(&file).exists(), "an original in use stays");
    h.app.run(CLOSE, json!({})).unwrap();
    assert_eq!(asked(&h), Some(Question::Discard));
    assert_eq!(unsaved(&h), Some(true));
    answer_yes(&mut h);
    assert!(unsaved(&h).is_none());
}

fn select(h: &mut Headless, names: &[&str]) -> Vec<u64> {
    let photos = h.app.session.catalog.photos().filter(|p| names.contains(&p.file_name.as_str()));
    let ids: Vec<u64> = photos.map(|p| p.id.0).collect();
    h.app.run("library.select", json!({"ids": ids})).unwrap();
    ids
}

/// The app once its photos are there and changes can be sent.
fn ready(name: &str) -> (Dir, Shared, Headless) {
    let (dir, photos, mut h) = app(name);
    assert!(h.step_until(WAIT, |h| pictures(h) == 2 && h.app.session.linked_favourites().is_some()));
    (dir, photos, h)
}

#[test]
fn a_rating_and_a_favourite_reach_the_provider_from_the_window() {
    let (_dir, photos, mut h) = ready("rate");
    select(&mut h, &["a.jpg", "b.RW2"]);
    h.app.run("photo.rate", json!({"rating": 3})).unwrap();
    let theirs = |photos: &Shared| photos.edit(|l| l.items.iter().map(|i| (i.asset.rating, i.asset.favourite)).collect::<Vec<_>>());
    assert!(h.step_until(WAIT, |_| theirs(&photos) == [(3, false), (3, false), (0, false)]));
    h.app.run(FAVOURITE, json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| theirs(&photos) == [(3, true), (3, true), (0, false)] && h.app.session.linked_waiting() == 0));
    assert_eq!(h.app.run(FAVOURITE, json!({})).unwrap()["favourite"], false, "off when all of them are");
    assert!(h.step_until(WAIT, |_| theirs(&photos) == [(3, false), (3, false), (0, false)]));

    // what is refused is said, and shown as it is there
    photos.edit(|l| l.locked = vec![l.items[0].asset.id.clone()]);
    h.app.run("photo.rate", json!({"rating": 5})).unwrap();
    assert!(h.step_until(WAIT, |_| theirs(&photos)[1].0 == 5));
    let said = |h: &Headless| h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains("a.jpg"));
    assert!(h.step_until(WAIT, said), "{:?}", h.app.ui.toast);
    let shown = |h: &Headless| h.app.session.catalog.photos().find(|p| p.file_name == "a.jpg").unwrap().rating;
    assert!(h.step_until(WAIT, |h| shown(h) == 3));
}

#[test]
fn photos_are_deleted_only_when_a_person_says_yes() {
    let (_dir, photos, mut h) = ready("delete");
    let left = |photos: &Shared| photos.edit(|l| l.items.len());
    let ids = select(&mut h, &["a.jpg", "b.RW2"]);
    // whichever way it is asked for, and also when the setting is not to ask
    for way in 0..3 {
        h.app.ui.settings.confirm_delete = way == 1;
        match way {
            0 => drop(h.app.run("photo.delete", json!({"ids": ids, "confirmed": true})).unwrap()),
            1 => drop(crate::menubar::run_item(&mut h.app, "photo.delete", json!({})).unwrap()),
            _ => drop(h.request("engine.execute", json!({"command": "photo.delete"}), WAIT)),
        }
        assert_eq!(asked(&h), Some(Question::Delete), "{way}");
        for (method, p) in [("ui.dialog.confirm", json!({})), ("ui.key", json!({"key": "Enter"}))] {
            assert_eq!(h.request(method, p, WAIT)["ok"], false, "{method}");
        }
        assert_eq!(asked(&h), Some(Question::Delete), "still the person's to answer");
        assert_eq!(h.request("ui.dialog.cancel", json!({}), WAIT)["ok"], true);
        assert!(asked(&h).is_none());
    }
    // taking photos out of an album is another thing
    h.app.run("dialog.newAlbum", json!({})).unwrap();
    let Some(Dialog::NewAlbum { name, .. }) = &mut h.app.ui.dialog else { panic!("{:?}", h.app.ui.dialog) };
    *name = "Some".into();
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |h| photos.edit(|l| l.members.len()) == 1 && h.app.session.linked_waiting() == 0));
    let album = h.app.session.catalog.albums().find(|a| a.name == "Some").unwrap().id.0;
    h.app.run("album.removePhotos", json!({"id": album})).unwrap();
    assert!(h.step_until(WAIT, |_| photos.edit(|l| l.members[0].1.is_empty())));
    assert_eq!((left(&photos), asked(&h)), (3, None));

    // the provider asks too, and hears no
    photos.edit(|l| l.refuses = Some(lightcraft_provider::EditError::Declined));
    h.app.run("photo.delete", json!({})).unwrap();
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |h| h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains("not allowed"))), "{:?}", h.app.ui.toast);
    assert_eq!(left(&photos), 3);

    photos.edit(|l| l.refuses = None);
    h.app.run("photo.delete", json!({})).unwrap();
    answer_yes(&mut h);
    let here = |h: &Headless| h.app.session.catalog.photos().filter(|p| !p.deleted).count();
    assert!(h.step_until(WAIT, |h| here(h) == 1), "{:?}", h.app.ui.toast);
    assert_eq!(left(&photos), 1);
}

#[test]
fn what_the_provider_does_not_take_is_shown_and_not_editable() {
    let (_dir, _photos, mut h) = ready("fields");
    select(&mut h, &["a.jpg"]);
    h.app.ui.right = crate::state::RightPanel::Info;
    h.step();
    h.step();
    let field = |h: &Headless, key: &str| h.app.widgets.iter().any(|(w, _)| *w == format!("field:{key}"));
    assert!(field(&h, "caption"));
    assert!(field(&h, "gps"));
    for key in ["title", "altText", "creator", "copyright", "copyrightStatus", "city", "filmStock"] {
        assert!(!field(&h, key), "{key}");
    }
    assert!(h.painted_text().iter().any(|t| t == "Title"), "still shown");
}

#[test]
fn restoring_a_deleted_photo_says_where_to_do_it() {
    let (_dir, photos, mut h) = ready("restore");
    let ids = select(&mut h, &["a.jpg"]);
    h.app.run("photo.delete", json!({})).unwrap();
    answer_yes(&mut h);
    let gone = |h: &Headless| h.app.session.catalog.photos().any(|p| p.deleted);
    assert!(h.step_until(WAIT, gone));
    let refused = h.app.run("photo.restore", json!({"ids": ids})).unwrap_err();
    assert!(refused.contains("Recently Deleted") && refused.contains(NAME), "{refused}");
    assert!(gone(&h) && photos.edit(|l| l.items.len()) == 2);
}

#[test]
fn a_shared_album_is_marked_and_its_photos_can_only_be_looked_at() {
    let (_dir, photos, mut h) = ready("shared");
    photos.edit(|l| {
        let id = l.add("theirs.jpg", b"", Cloud::Here);
        l.change_elsewhere(&id, |a| a.read_only = true);
        let family = lightcraft_provider::Album { id: "family".into(), title: "Family".into(), read_only: true, ..Default::default() };
        l.set_albums(vec![(family, vec![id])]);
    });
    let album = |h: &Headless| h.app.session.catalog.albums().find(|a| a.name == "Family").map(|a| a.id);
    assert!(h.step_until(WAIT, |h| album(h).is_some()));
    let family = album(&h).unwrap();
    assert!(crate::linked_library::read_only_album(&h.app, family));
    assert!(!crate::linked_library::read_only_album(&h.app, h.app.session.linked_favourites().unwrap()));
    h.app.run("library.source", json!({"kind": "album", "id": family.0})).unwrap();
    select(&mut h, &["theirs.jpg"]);
    h.app.ui.right = crate::state::RightPanel::Info;
    h.step();
    h.step();
    let texts = h.painted_text();
    assert!(texts.iter().any(|t| t.contains("Shared in")), "{texts:?}");
    assert!(!h.app.widgets.iter().any(|(w, _)| w == "field:caption"));
    for id in ["photo.rate", "photo.delete", DEVELOP, FAVOURITE] {
        assert!(h.app.run(id, json!({"rating": 5})).is_err(), "{id}");
        assert!(asked(&h).is_none(), "{id} asks nothing");
    }
    assert!(photos.edit(|l| l.made.is_empty()));
}

/// A provider that keeps what is said of photos and their edits, but deletes nothing and leaves albums alone.
fn marks_only(name: &str) -> (Dir, Shared, Headless) {
    let (dir, photos, mut h) = app(name);
    photos.edit(|l| l.marks_only = true);
    assert!(h.step_until(WAIT, |h| pictures(h) == 2 && h.app.session.linked_lets().is_some_and(|can| !can.changes.contains(&Ability::Delete))));
    photos.edit(|l| {
        let ids = l.items.iter().map(|i| i.asset.id.clone()).collect();
        l.set_albums(vec![(lightcraft_provider::Album { id: "trip".into(), title: "Trip".into(), ..Default::default() }, ids)]);
    });
    assert!(h.step_until(WAIT, |h| h.app.session.catalog.albums().any(|a| a.name == "Trip")));
    (dir, photos, h)
}

/// What is said for long enough to be read, and then taken away.
fn refusal(h: &mut Headless) -> String {
    let (text, until, _) = h.app.ui.toast.take().unwrap_or_default();
    assert!(text.is_empty() || until - h.app.tick_now() > 4.0, "{text}");
    text
}

#[test]
fn whatever_way_a_photo_is_deleted_a_refusal_is_shown() {
    let (_dir, photos, mut h) = marks_only("delete-refused");
    select(&mut h, &["a.jpg"]);
    let key = |h: &mut Headless| {
        h.request("ui.key", json!({"key": "Backspace"}), WAIT);
        h.step();
    };
    h.app.ui.toast = None;
    key(&mut h);
    assert!(refusal(&mut h).contains("doesn't delete"), "the key");
    crate::menubar::run_native_command(&mut h.app, "photo.delete", json!({}));
    assert!(refusal(&mut h).contains("doesn't delete"), "the menu");
    let _ = crate::menubar::run_item(&mut h.app, "photo.delete", json!({}));
    assert!(refusal(&mut h).contains("doesn't delete"), "the context menu");

    // in an album the key takes a photo out of it
    let trip = h.app.session.catalog.albums().find(|a| a.name == "Trip").unwrap().id.0;
    h.app.run("library.source", json!({"kind": "album", "id": trip})).unwrap();
    select(&mut h, &["a.jpg"]);
    h.app.ui.toast = None;
    key(&mut h);
    let said = refusal(&mut h);
    assert!(said.starts_with("Albums and folders can't be changed"), "{said}");
    assert!(asked(&h).is_none() && photos.edit(|l| l.made.is_empty() && l.items.len() == 3));
}

#[test]
fn every_refused_change_is_said() {
    let (_dir, photos, mut h) = marks_only("says-no");
    let id = select(&mut h, &["a.jpg"])[0];
    let trip = h.app.session.catalog.albums().find(|a| a.name == "Trip").unwrap().id.0;
    let refused = |h: &mut Headless, id: &str, p: serde_json::Value| {
        h.app.ui.toast = None;
        let _ = h.app.run(id, p);
        let said = refusal(h);
        assert!(!said.is_empty() && !said.contains("command `"), "{id}: {said:?}");
    };
    for (command, p) in [
        ("photo.delete", json!({})),
        ("album.create", json!({"name": "New"})),
        ("album.rename", json!({"id": trip, "name": "New"})),
        ("album.delete", json!({"id": trip})),
        ("album.removePhotos", json!({"id": trip, "ids": [id]})),
        ("album.move", json!({"id": trip})),
        ("photo.setMeta", json!({"title": "x"})),
        ("photo.restore", json!({"ids": [id]})),
        ("photo.virtualCopy", json!({})),
        ("version.create", json!({"name": "x"})),
        ("develop.merge", json!({})),
        ("library.import", json!({})),
        ("app.export", json!({})),
        ("dialog.export", json!({})),
        ("dialog.rename", json!({})),
        ("photo.editInExternal", json!({})),
        (SAVE, json!({})),
        (CLOSE, json!({})),
    ] {
        refused(&mut h, command, p);
    }
    // where nothing can be changed, nor can what ends in an edit
    photos.edit(|l| l.view_only = true);
    h.app.run(crate::linked_library::OPEN, json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| crate::linked_library::view_only(&h.app)));
    select(&mut h, &["a.jpg"]);
    for (command, p) in [
        ("photo.rate", json!({"rating": 3})),
        ("develop.set", json!({"control": "light.exposure", "value": 1.0})),
        ("photo.rotateRight", json!({})),
        ("tool.brush", json!({})),
        (REVERT, json!({})),
        (FAVOURITE, json!({})),
    ] {
        refused(&mut h, command, p);
    }
}

#[test]
fn nothing_is_refused_aloud_that_nobody_asked_for() {
    let (_dir, _photos, mut h) = marks_only("quiet");
    select(&mut h, &["a.jpg"]);
    let quiet = |h: &mut Headless, command: &str, p: serde_json::Value| {
        h.app.ui.toast = None;
        // (what is refused was asked for; what is shown must not ask for more)
        if h.app.run(command, p.clone()).is_err() {
            return;
        }
        (0..4).for_each(|_| h.step());
        // (a panel that is turned off says so, briefly)
        let refused = h.app.ui.toast.as_ref().is_some_and(|t| t.1 - h.app.tick_now() > 4.0);
        assert!(!refused, "{command} {p}: {:?}", h.app.ui.toast);
        h.app.ui.dialog = None;
    };
    for command in ["view.photoGrid", "view.squareGrid", "view.detail", "view.compare", "view.survey", "view.map", "view.people"] {
        quiet(&mut h, command, json!({}));
    }
    h.app.run("view.detail", json!({})).unwrap();
    for (command, ..) in crate::menus::ui_commands().filter(|c| c.0.starts_with("panel.") || c.0.starts_with("dialog.")) {
        quiet(&mut h, command, json!({}));
    }
    for (tab, _) in crate::panels::settings::TABS {
        quiet(&mut h, "app.settings", json!({"tab": tab}));
    }
}

#[test]
fn a_new_capture_time_reaches_the_provider_from_its_dialog() {
    let (_dir, photos, mut h) = ready("time");
    select(&mut h, &["a.jpg", "b.RW2"]);
    let times = |photos: &Shared| photos.edit(|l| l.items.iter().map(|i| i.asset.created.unwrap()).collect::<Vec<_>>());
    let was = times(&photos);
    h.app.run("dialog.captureTime", json!({"mode": "shift"})).unwrap();
    let Some(Dialog::CaptureTime { hours, .. }) = &mut h.app.ui.dialog else { panic!("{:?}", h.app.ui.dialog) };
    *hours = -3;
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |_| times(&photos) == [was[0] - 10_800.0, was[1] - 10_800.0, was[2]]), "{:?}", h.app.ui.toast);
}

#[test]
fn a_library_to_look_at_refuses_every_change_and_says_so() {
    let (_dir, photos, mut h) = app("view");
    photos.edit(|l| l.view_only = true);
    assert!(h.step_until(WAIT, |h| crate::linked_library::view_only(&h.app) && h.app.session.catalog.photos().count() == 3));
    select(&mut h, &["a.jpg"]);
    h.app.ui.right = crate::state::RightPanel::Info;
    h.step();
    h.step();
    let texts = h.painted_text();
    assert!(texts.iter().any(|t| t.contains("can only be looked at")), "{texts:?}");
    assert!(!h.app.widgets.iter().any(|(w, _)| w == "field:caption"));
    let was = h.app.session.catalog.clone();
    let commands = [
        ("photo.rate", json!({"rating": 5})),
        ("photo.setMeta", json!({"caption": "x"})),
        ("photo.setCaptureTime", json!({"shift": 60})),
        ("album.create", json!({"name": "New"})),
        ("photo.delete", json!({})),
        (FAVOURITE, json!({})),
        (DEVELOP, json!({})),
        (SAVE, json!({})),
        (REVERT, json!({})),
    ];
    for (id, p) in commands {
        assert!(h.app.run(id, p).is_err(), "{id}");
        assert!(asked(&h).is_none(), "{id} asks nothing");
    }
    assert!(was.photos().eq(h.app.session.catalog.photos()) && was.albums().eq(h.app.session.catalog.albums()));
    h.app.run("photo.pick", json!({})).unwrap();
    h.step();
    assert!(photos.edit(|l| l.made.is_empty()));
}

/// The provider's photo `n` shows bars, across or down, `soft` ones without sharp edges.
fn bars(down: bool, soft: bool) -> Vec<u8> {
    let at = |x: usize, y: usize| if down { y } else { x };
    let value = |v: usize| if soft { 128 + (v % 12) as u8 } else { 255 * u8::from(v % 24 < 12) };
    let data =
        (0..240 * 360).map(|i| at(i % 360, i / 360)).map(|v| if v < 180 { [20, 20, 20, 255] } else { [value(v), value(v), value(v), 255] }).collect();
    let image = lightcraft_raster::Rgba8 { width: 360, height: 240, data };
    lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&image), &Default::default()).unwrap()
}

#[test]
fn culling_has_the_missing_pictures_made_and_scores_every_photo() {
    let (_dir, photos, mut h) = ready("cull");
    photos.edit(|l| {
        for (n, name) in ["s1.jpg", "s2.jpg", "s3.jpg"].into_iter().enumerate() {
            l.add(name, b"", Cloud::Here);
            l.items[3 + n].picture = bars(false, n == 0);
        }
        l.items[5].picture = bars(true, false);
    });
    let id = |h: &Headless, name: &str| h.app.session.catalog.photos().find(|p| p.file_name == name).map(|p| p.id.0);
    assert!(h.step_until(WAIT, |h| id(h, "s3.jpg").is_some()));
    // none of these is on screen, so nothing but culling asks for their pictures
    h.app.run("library.filter", json!({"text": "nothing"})).unwrap();
    let ids: Vec<u64> = ["s1.jpg", "s2.jpg", "s3.jpg", "c.RW2"].iter().map(|n| id(&h, n).unwrap()).collect();
    let r = h.app.run("photo.analyze", json!({"ids": ids, "pickBest": true, "similarity": 0.8})).unwrap();
    assert_eq!(r, json!({"background": true, "count": 4}));
    assert!(h.app.run("library.findDuplicates", json!({"ids": ids})).is_err(), "one at a time");
    assert!(h.step_until(WAIT, |h| h.app.tasks.is_empty() && h.app.linked_library.culling.is_none()));
    let score = |h: &Headless, n: usize| h.app.session.catalog.photo(lightcraft_catalog::PhotoId(ids[n])).unwrap().clone();
    let (soft, sharp, other) = (score(&h, 0), score(&h, 1), score(&h, 2));
    let (a, b) = (soft.analysis.unwrap(), sharp.analysis.unwrap());
    assert!(b.sharpness > a.sharpness, "{a:?} {b:?}");
    assert_eq!((a.group.is_some(), a.group, b.best), (true, b.group, true));
    assert_eq!((sharp.flag, other.analysis.unwrap().group), (lightcraft_catalog::Flag::Pick, None));
    assert!(score(&h, 3).analysis.is_none());
    let said = h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
    assert!(said.contains("Left out") && said.contains('1'), "{said}");
    assert!(photos.edit(|l| l.made.is_empty()), "marks are kept here only");

    h.app.run("library.clearFilter", json!({})).unwrap();
    h.app.run("library.findDuplicates", json!({"ids": ids[..3], "similarity": 0.8})).unwrap();
    assert!(h.step_until(WAIT, |h| h.app.session.filter.only.len() == 2), "{:?}", h.app.ui.toast);

    // among those named, and the rest of the library is not read for it
    h.app.run("library.clearFilter", json!({})).unwrap();
    h.app.run("library.findSimilar", json!({"id": ids[0], "ids": ids[1..3], "similarity": 0.8})).unwrap();
    assert!(h.step_until(WAIT, |h| h.app.session.filter.only.len() == 2), "{:?}", h.app.ui.toast);

    // stopped, it changes nothing
    h.app.run("library.clearFilter", json!({})).unwrap();
    h.app.run("library.findSimilar", json!({"id": ids[0]})).unwrap();
    let row = h.app.session.activity.list().into_iter().find(|r| r.cancellable).unwrap();
    h.app.run("activity.cancel", json!({"id": row.id})).unwrap();
    assert!(h.step_until(WAIT, |h| h.app.tasks.is_empty() && h.app.linked_library.culling.is_none()));
    assert!(h.app.session.visible().len() > 2);
}

#[test]
fn rejected_photos_are_looked_through_before_they_are_deleted() {
    let (_dir, photos, mut h) = ready("rejects");
    assert!(h.app.run(crate::linked_library::REJECTED, json!({})).is_err());
    let ids = select(&mut h, &["a.jpg", "c.RW2"]);
    h.app.run("photo.reject", json!({"ids": ids})).unwrap();
    // one behind the other: both are to be seen before both go
    h.app.run("stack.group", json!({"ids": ids})).unwrap();
    h.app.run("stack.collapseAll", json!({})).unwrap();
    h.app.run(crate::linked_library::REJECTED, json!({})).unwrap();
    let mut shown: Vec<u64> = h.app.session.visible().iter().map(|id| id.0).collect();
    shown.sort_unstable();
    assert_eq!(shown, ids);
    assert_eq!(photos.edit(|l| l.items.len()), 3, "nothing is deleted by looking");
    h.app.run("photo.delete", json!({})).unwrap();
    assert!(asked(&h).is_some());
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |_| photos.edit(|l| l.items.len()) == 1));
}

#[test]
fn earlier_values_are_chosen_from_a_list() {
    let (_dir, photos, mut h) = ready("earlier");
    let rating = |photos: &Shared| photos.edit(|l| l.items[0].asset.rating);
    assert!(h.app.run(crate::linked_library::EARLIER, json!({})).is_err(), "nothing to put back");
    select(&mut h, &["a.jpg"]);
    h.app.run("photo.rate", json!({"rating": 4})).unwrap();
    assert!(h.step_until(WAIT, |h| rating(&photos) == 4 && h.app.session.linked_waiting() == 0));
    h.app.run(crate::linked_library::EARLIER, json!({})).unwrap();
    h.step();
    h.step();
    let texts = h.painted_text();
    assert!(texts.iter().any(|t| t.contains("a.jpg") && t.contains(" · ")), "{texts:?}");
    let row = h.app.widgets.iter().find(|(w, _)| w.starts_with("check:earlier:")).expect("a row").1;
    h.request("ui.click", json!({"x": row.left() + 8.0, "y": row.center().y}), WAIT);
    h.step();
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |_| rating(&photos) == 0), "{:?}", h.app.ui.toast);
}

#[test]
fn a_program_for_linked_libraries_only_touches_no_other() {
    let (dir, _photos, mut h) = ready("only");
    let mut other = Headless::new(LightcraftApp::new(Session::with_demo(), Services::default()), [1000.0, 700.0], 1.0);
    other.app.session.linked.only = true;
    for app in [&mut h.app, &mut other.app] {
        app.session.linked.only = true;
        let path = dir.0.join("another").to_string_lossy().into_owned();
        assert!(app.run("app.openLibrary", json!({"path": path})).is_err());
        assert!(!std::path::Path::new(&path).exists());
        for id in ["library.import", "app.newLibrary", "photo.deletePermanently"] {
            assert!(app.run(id, json!({"paths": [path], "ids": [1]})).is_err(), "{id}");
        }
    }
    let rating = other.app.session.catalog.photo(lightcraft_catalog::PhotoId(1)).unwrap().rating;
    assert!(other.app.run("photo.rate", json!({"ids": [1], "rating": 5 - rating})).is_err());
    assert!(other.app.session.execute("photo.rate", &json!({"ids": [1], "rating": 5 - rating})).is_err());
    other.app.run("view.photoGrid", json!({})).unwrap();
    select(&mut h, &["a.jpg"]);
    h.app.run("photo.rate", json!({"rating": 4})).expect("in a linked library, as ever");
}

/// Not a measurement of any provider: how long the window takes with a large library. Run by hand, `--release --ignored`.
#[test]
#[ignore = "a measurement"]
fn a_large_library_in_the_window() {
    use std::time::Instant;
    let count: usize = std::env::var("PHOTOS").ok().and_then(|n| n.parse().ok()).unwrap_or(100_000);
    let big = lightcraft_raster::Rgba8 {
        width: 1440,
        height: 960,
        data: (0..1440 * 960).map(|n| [(n % 251) as u8, (n / 1440 % 256) as u8, (n / 97 % 256) as u8, 255]).collect(),
    };
    let big = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&big), &Default::default()).unwrap();
    let (_dir, photos, mut h) = app("large");
    photos.edit(|l| {
        (3..count).for_each(|n| drop(l.add(&format!("P{n}.HEIC"), b"", Cloud::Here)));
        let shown = |n: usize| n < 200 || n + 200 >= count;
        l.items.iter_mut().enumerate().filter(|(n, _)| shown(*n)).for_each(|(_, i)| i.picture = big.clone());
        let ids: Vec<String> = l.items.iter().map(|i| i.asset.id.clone()).collect();
        let album = |n: usize| lightcraft_provider::Album { id: format!("A{n}"), title: format!("Album {n}"), ..Default::default() };
        l.set_albums(ids.chunks(200).enumerate().map(|(n, ids)| (album(n), ids.to_vec())).collect());
        l.history.clear();
    });
    let ms = |d: Duration| format!("{:.0} ms", d.as_secs_f64() * 1e3);
    let begin = Instant::now();
    let mut frames = Vec::new();
    let (mut first, mut listed) = (None, None);
    while begin.elapsed() < Duration::from_secs(60) && (first.is_none() || listed.is_none()) {
        let at = Instant::now();
        h.step();
        frames.push(at.elapsed());
        if first.is_none() && pictures(&h) > 0 {
            first = Some(begin.elapsed());
        }
        if listed.is_none() && h.app.session.catalog.photos().count() >= count && h.app.session.activity.list().is_empty() {
            listed = Some(begin.elapsed());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    frames.sort();
    let of = |frames: &[Duration], part: usize| ms(frames[(frames.len() - 1) * part / 100]);
    println!("{count} photos: first picture after {}, all listed after {}", ms(first.unwrap()), ms(listed.unwrap()));
    println!("frames while listing: {}, half under {}, 95 % under {}, longest {}", frames.len(), of(&frames, 50), of(&frames, 95), of(&frames, 100));

    let still: Vec<Duration> = (0..50).map(|_| (Instant::now(), h.step()).0.elapsed()).collect();
    println!("a frame when all is done: {}", ms(still.iter().sum::<Duration>() / 50));

    // somewhere else in the grid, as after a long scroll: until everything around it has its picture
    let small =
        lightcraft_raster::Rgba8 { width: 512, height: 384, data: (0..512 * 384).map(|n| [(n % 251) as u8, (n / 512) as u8, 90, 255]).collect() };
    let small = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&small), &Default::default()).unwrap();
    photos.edit(|l| l.items.iter_mut().filter(|i| i.picture.is_empty()).take(6000).for_each(|i| i.picture = small.clone()));
    let order = h.app.session.visible().to_vec();
    let has = |h: &Headless, id: &lightcraft_catalog::PhotoId| h.app.renderer.thumb(*id).is_some();
    for jump in 1..=8 {
        let at = order.len() - 300 - jump * 400;
        let around: Vec<_> = order[at - 8..at + 8].to_vec();
        let before = order.iter().filter(|id| has(&h, id)).count();
        let begin = Instant::now();
        h.app.run("library.select", json!({"ids": [order[at].0]})).unwrap();
        let (mut frames, mut first) = (Vec::new(), None);
        while !around.iter().all(|id| has(&h, id)) && begin.elapsed() < Duration::from_secs(10) {
            let at = Instant::now();
            h.step();
            frames.push(at.elapsed());
            first = first.or_else(|| around.iter().any(|id| has(&h, id)).then(|| begin.elapsed()));
            std::thread::sleep(Duration::from_millis(1));
        }
        let all = begin.elapsed();
        h.step_until(Duration::from_secs(10), |h| !h.busy());
        let more = order.iter().filter(|id| has(&h, id)).count().saturating_sub(before);
        frames.sort();
        println!(
            "jump {jump}: first picture {}, the 16 nearest {} in {} frames (longest {}), {more} pictures in {}",
            first.map_or("none".into(), ms),
            ms(all),
            frames.len(),
            of(&frames, 100),
            ms(begin.elapsed())
        );
    }

    // one photo to the next, as when culling: its picture is here already
    let first = h.app.session.visible()[0];
    h.app.run("library.select", json!({"ids": [first.0]})).unwrap();
    h.app.run("view.detail", json!({})).unwrap();
    let shown = |h: &Headless| h.app.session.active().is_some_and(|id| h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == id));
    assert!(h.step_until(Duration::from_secs(30), shown));
    h.step_until(Duration::from_secs(10), |h| !h.busy());
    let mut next = Vec::new();
    for _ in 0..20 {
        let at = Instant::now();
        h.app.run("library.next", json!({})).unwrap();
        assert!(h.step_until(Duration::from_secs(30), shown));
        next.push(at.elapsed());
        h.step_until(Duration::from_secs(10), |h| !h.busy());
    }
    next.sort();
    println!("the next photo: half within {}, longest {}", of(&next, 50), of(&next, 100));
    let at = Instant::now();
    h.app.run("photo.rate", json!({"rating": 4})).unwrap();
    h.step();
    println!("a rating, with the frame that shows it: {}", ms(at.elapsed()));
}

#[test]
fn quitting_or_leaving_asks_while_changes_wait_for_the_provider() {
    let (dir, photos, mut h) = ready("quit");
    let id = h.app.session.catalog.photos().next().unwrap().id.0;
    let own = json!({"path": dir.0.join("own").to_string_lossy()});
    h.app.run("photo.rate", json!({"ids": [id], "rating": 4})).unwrap();
    assert!(!crate::panels::notices::may_close(&mut h.app));
    let asked = h.app.quit_prompt.take().unwrap();
    assert!(asked.text().contains(NAME), "{}", asked.text());
    assert!(h.app.run("app.openLibrary", own.clone()).is_err());

    assert!(h.step_until(Duration::from_secs(20), |_| photos.edit(|l| l.items.iter().any(|i| i.asset.rating == 4))));
    assert!(h.step_until(Duration::from_secs(20), |h| h.app.session.linked_waiting() == 0));
    assert!(crate::panels::notices::may_close(&mut h.app), "nothing is left to lose");
    h.app.run("app.openLibrary", own).unwrap();
}

fn expose(h: &mut Headless, value: f64) -> serde_json::Value {
    h.app.run("develop.set", json!({"control": "light.exposure", "value": value})).unwrap()
}

fn exposure(h: &Headless, id: u64) -> f64 {
    let photo = h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap();
    photo.develop.light.exposure
}

/// The app in Detail with its first photo chosen, and the ids of its two photos that can be developed.
fn in_detail(name: &str) -> (Dir, Shared, Headless, [u64; 2]) {
    let (dir, photos, mut h) = ready(name);
    photos.edit(|l| l.items.iter_mut().for_each(|i| i.original = picture()));
    let other = select(&mut h, &["b.RW2"])[0];
    let first = select(&mut h, &["a.jpg"])[0];
    h.app.run("view.detail", json!({})).unwrap();
    h.step();
    (dir, photos, h, [first, other])
}

fn edit_of(photos: &Shared, n: usize) -> Edited {
    photos.edit(|l| l.items[n].edited.clone())
}

#[test]
fn a_change_opens_the_photo_and_is_saved_after_a_pause() {
    let (_dir, photos, mut h, [id, other]) = in_detail("by-itself");
    h.app.run("photo.rate", json!({"ids": [other], "rating": 2})).unwrap();
    // a slider that is dragged while the original comes: where it ends counts
    h.app.run("develop.beginInteraction", json!({"label": "Exposure"})).unwrap();
    assert!(unsaved(&h).is_none() && idle(&h), "a press is no change");
    assert_eq!(expose(&mut h, 0.5), json!({"opening": [id]}));
    expose(&mut h, 1.5);
    assert_eq!(exposure(&h, id), 0.0);
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.5), "{:?}", h.app.ui.toast);
    // not while a slider is held, however long that is
    h.app.run("develop.beginInteraction", json!({"label": "Exposure"})).unwrap();
    assert!(!h.step_until(Duration::from_secs(3), |_| edit_of(&photos, 0) != Edited::No));
    h.app.run("develop.endInteraction", json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h) == Some(false) && idle(h)), "{:?}", h.app.ui.toast);
    // and nothing more is saved as long as nothing more is done
    let edits = photos.edit(|l| l.items[0].edits);
    assert!(!h.step_until(Duration::from_secs(3), |_| photos.edit(|l| l.items[0].edits) != edits));
    assert!(h.app.session.undo.iter().any(|e| e.label.contains("Rat")), "what was done to others can be undone");

    select(&mut h, &["b.RW2"]);
    assert!(h.step_until(WAIT, |h| unsaved(h).is_none()), "{:?}", h.app.ui.toast);

    // its settings come back with the next change, which was made without seeing them
    select(&mut h, &["a.jpg"]);
    expose(&mut h, 0.2);
    assert!(h.step_until(WAIT, |h| unsaved(h).is_some() && idle(h)));
    assert_eq!(exposure(&h, id), 1.5);
    // looked at only: nothing is saved
    let saves = photos.edit(|l| l.items[0].asset.modified);
    select(&mut h, &["b.RW2"]);
    assert!(h.step_until(WAIT, |h| unsaved(h).is_none()));
    assert_eq!(photos.edit(|l| l.items[0].asset.modified), saves);
}

/// Step until an edit is being saved that nobody asked to save.
fn saves_by_itself(h: &mut Headless) {
    let saving = |h: &Headless| {
        h.app.linked_library.originals.as_ref().is_some_and(|(doing, ..)| *doing == crate::linked_library::commands::Doing::SaveByItself)
    };
    assert!(h.step_until(WAIT, saving), "{:?}", h.app.ui.toast);
}

#[test]
fn what_is_done_while_an_edit_is_saved_is_not_lost() {
    let (_dir, photos, mut h, [id, other]) = in_detail("meanwhile");
    expose(&mut h, 1.0);
    saves_by_itself(&mut h);
    expose(&mut h, 2.0);
    assert!(h.step_until(WAIT, |h| photos.edit(|l| l.items[0].edits) == 2 && unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
    assert_eq!(exposure(&h, id), 2.0);

    // a command that can't run beside the save waits for it, for the photo that was chosen then
    expose(&mut h, 3.0);
    saves_by_itself(&mut h);
    assert_eq!(h.app.run(REVERT, json!({"confirmed": true})).unwrap(), json!({"waiting": true}));
    select(&mut h, &["b.RW2"]);
    assert!(h.step_until(WAIT, |h| edit_of(&photos, 0) == Edited::No && idle(h)), "{:?}", h.app.ui.toast);
    assert_eq!(edit_of(&photos, 1), Edited::No);
    assert!(!h.step_until(Duration::from_secs(3), |_| edit_of(&photos, 0) != Edited::No), "it is not saved again");
    assert_eq!((exposure(&h, id), exposure(&h, other)), (0.0, 0.0));
}

#[test]
fn undo_is_saved_like_any_change() {
    let (_dir, photos, mut h, [id, _]) = in_detail("undo-edit");
    expose(&mut h, 1.0);
    assert!(h.step_until(WAIT, |h| photos.edit(|l| l.items[0].edits) == 1 && unsaved(h) == Some(false) && idle(h)));
    let first = edit_of(&photos, 0);
    expose(&mut h, 2.0);
    assert!(h.step_until(WAIT, |h| photos.edit(|l| l.items[0].edits) == 2 && unsaved(h) == Some(false) && idle(h)));
    h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(exposure(&h, id), 1.0);
    assert!(h.step_until(WAIT, |h| edit_of(&photos, 0) == first && unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
}

#[test]
fn replacing_another_edit_is_asked_about_once_however_much_is_changed() {
    let (_dir, photos, mut h, [id, _]) = in_detail("asks-in-use");
    photos.edit(|l| {
        let asset = l.items[0].asset.id.clone();
        l.edit_elsewhere(&asset, &picture(), Edited::Elsewhere);
    });
    h.app.run(DEVELOP, json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| unsaved(h).is_some() && idle(h)), "{:?}", h.app.ui.toast);
    expose(&mut h, 1.0);
    assert!(h.step_until(WAIT, |h| asked(h) == Some(Question::Replace)));
    h.app.ui.dialog = None; // no
    for value in [1.5, 2.0] {
        expose(&mut h, value);
        assert!(!h.step_until(Duration::from_secs(2), |h| asked(h).is_some()), "asked again");
    }
    assert!(edit_of(&photos, 0) == Edited::Elsewhere && exposure(&h, id) == 2.0, "neither is lost");
}

#[test]
fn a_refused_save_is_said_once_and_tried_again_after_the_next_change() {
    let (_dir, photos, mut h, _) = in_detail("refused-edit");
    photos.edit(|l| l.refuses = Some(lightcraft_provider::EditError::Declined));
    expose(&mut h, 1.0);
    let said = |h: &Headless| h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains("Not saved"));
    assert!(h.step_until(WAIT, said), "{:?}", h.app.ui.toast);
    h.app.ui.toast = None;
    assert!(!h.step_until(Duration::from_secs(3), said), "said again");
    photos.edit(|l| l.refuses = None);
    expose(&mut h, 1.5);
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
}

#[test]
fn what_is_changed_while_an_edit_is_reverted_stays() {
    let (_dir, photos, mut h, [id, _]) = in_detail("revert-meanwhile");
    expose(&mut h, 1.0);
    assert!(h.step_until(WAIT, |h| photos.edit(|l| l.items[0].edits) == 1 && unsaved(h) == Some(false) && idle(h)));
    h.app.run(REVERT, json!({"confirmed": true})).unwrap();
    expose(&mut h, 2.0);
    assert!(h.step_until(WAIT, |h| photos.edit(|l| l.items[0].edits) == 2 && idle(h)), "{:?}", h.app.ui.toast);
    assert_eq!(exposure(&h, id), 2.0);
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
}

#[test]
fn another_library_is_not_opened_while_something_would_be_dropped() {
    let (dir, photos, mut h, [id, _]) = in_detail("leave");
    let own = json!({"path": dir.0.join("own").to_string_lossy()});
    h.app.run("photo.rate", json!({"ids": [id], "rating": 4})).unwrap();
    assert!(h.app.run(crate::linked_library::OPEN, json!({})).is_err(), "nor the same one from the start");
    assert!(h.step_until(WAIT, |h| h.app.session.linked_waiting() == 0 && photos.edit(|l| l.items[0].asset.rating) == 4));
    expose(&mut h, 1.0);
    assert!(h.app.run("app.openLibrary", own.clone()).is_err(), "the change waits for its original");
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.0 && idle(h)));
    h.step();
    assert!(h.app.run("app.openLibrary", own.clone()).is_err(), "the edit is saved first");
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h) == Some(false) && idle(h)), "{:?}", h.app.ui.toast);
    h.app.run("app.openLibrary", own).unwrap();
}

#[test]
fn nothing_stays_of_a_photo_that_is_hidden_while_its_original_comes() {
    let (_dir, photos, mut h, [id, _]) = in_detail("hidden-meanwhile");
    let library = lightcraft_engine::linked::linked(&h.app.session).unwrap().to_path_buf();
    let photo = h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().clone();
    let file = lightcraft_engine::linked::fetched_path(&library, &photo).unwrap();
    // (the thread has read it, and only tells of it)
    let read = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (probe, done) = (h.app.session.media.file_probe.clone().unwrap(), read.clone());
    h.app.session.media.file_probe = Some(std::sync::Arc::new(move |path: &str| {
        let info = probe(path);
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        info
    }));
    h.app.run(DEVELOP, json!({})).unwrap();
    let end = std::time::Instant::now() + WAIT;
    while !read.load(std::sync::atomic::Ordering::Relaxed) {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }
    // (the window has not heard of the original when it hears that the photo is hidden)
    let asset = photos.edit(|l| l.items[0].asset.clone());
    let hidden = lightcraft_provider::Asset { hidden: true, ..asset };
    std::fs::rename(&file, file.with_extension("later")).unwrap();
    h.app.session.apply_linked(lightcraft_engine::linked::sync::Batch { assets: vec![hidden], ..Default::default() }).unwrap();
    std::fs::rename(file.with_extension("later"), &file).unwrap();
    assert!(h.step_until(WAIT, idle));
    assert!(!file.exists());
}

/// Hide the first photo at the provider, and have the window hear of it now.
fn hide(h: &mut Headless, photos: &Shared) {
    let asset = photos.edit(|l| {
        let id = l.items[0].asset.id.clone();
        l.change_elsewhere(&id, |a| a.hidden = true);
        l.items[0].asset.clone()
    });
    h.app.session.apply_linked(lightcraft_engine::linked::sync::Batch { assets: vec![asset], ..Default::default() }).unwrap();
}

/// The first photo open and changed to `value`, and not saved as its crop is not done. Its original.
fn not_saved(h: &mut Headless, id: u64, value: f64) -> PathBuf {
    h.app.ui.right = crate::state::RightPanel::Crop;
    expose(h, value);
    assert!(h.step_until(WAIT, |h| unsaved(h) == Some(true) && exposure(h, id) == value && idle(h)), "{:?}", h.app.ui.toast);
    h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().library_file().unwrap().into()
}

/// What the library keeps beside its catalog.
fn notes(h: &Headless) -> String {
    let library = lightcraft_engine::linked::linked(&h.app.session).unwrap();
    std::fs::read_to_string(library.join(lightcraft_engine::linked::STATE_FILE)).unwrap()
}

/// Show the first photo again and choose it next to the controls. Its identifier now.
fn show_again(h: &mut Headless, photos: &Shared) -> u64 {
    // (from the thread that follows, which may have told of older things last)
    photos.edit(|l| {
        let id = l.items[0].asset.id.clone();
        l.change_elsewhere(&id, |a| a.hidden = false);
    });
    assert!(h.step_until(WAIT, |h| h.app.session.catalog.photos().any(|p| p.file_name == "a.jpg")));
    h.app.ui.right = crate::state::RightPanel::Edit;
    h.app.ui.toast = None;
    select(h, &["a.jpg"])[0]
}

fn said(h: &Headless, what: &str) -> bool {
    h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains(what))
}

#[test]
fn an_edit_of_a_photo_that_is_hidden_is_saved_and_nothing_of_it_stays() {
    let (_dir, photos, mut h, [id, other]) = in_detail("hidden-unsaved");
    let asset = photos.edit(|l| l.items[0].asset.id.clone());
    // one without a change leaves at once
    let untouched = h.app.session.catalog.photo(lightcraft_catalog::PhotoId(other)).unwrap().clone();
    let original = not_saved(&mut h, id, 1.5);
    hide(&mut h, &photos);
    assert!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).is_none(), "not shown while it is saved");
    assert!(h.app.run("app.openLibrary", json!({"path": _dir.0.join("own").to_string_lossy()})).is_err(), "it is saved first");
    assert!(!crate::panels::notices::may_close(&mut h.app), "it is saved first");
    h.app.quit_prompt = None;
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && idle(h)), "{:?}", h.app.ui.toast);
    assert!(!original.exists() && !notes(&h).contains(&asset), "{}", notes(&h));
    assert!(photos.edit(|l| l.items[0].asset.hidden), "it is hidden still");
    assert!(!said(&h, "hidden"), "{:?}", h.app.ui.toast);
    assert!(crate::panels::notices::may_close(&mut h.app));
    assert_eq!(**h.app.session.catalog.photo(lightcraft_catalog::PhotoId(other)).unwrap(), *untouched);

    let id = show_again(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.5 && unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
}

#[test]
fn an_edit_of_a_hidden_photo_that_cannot_be_saved_is_back_when_it_is_shown_again() {
    let (_dir, photos, mut h, [id, _]) = in_detail("hidden-refused");
    let original = not_saved(&mut h, id, 1.5);
    photos.edit(|l| l.refuses = Some(lightcraft_provider::EditError::Declined));
    hide(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| said(h, "hidden") && idle(h)), "{:?}", h.app.ui.toast);
    assert!(!said(&h, "a.jpg") && !original.exists() && edit_of(&photos, 0) == Edited::No);
    assert!(crate::panels::notices::may_close(&mut h.app), "nothing more can be done for it");

    photos.edit(|l| l.refuses = None);
    let id = show_again(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| said(h, "is back")), "{:?}", h.app.ui.toast);
    assert_eq!(exposure(&h, id), 1.5);
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
}

#[test]
fn what_is_kept_of_a_hidden_photo_goes_when_it_is_deleted() {
    let (_dir, photos, mut h, [id, _]) = in_detail("hidden-deleted");
    let asset = photos.edit(|l| l.items[0].asset.id.clone());
    not_saved(&mut h, id, 1.5);
    photos.edit(|l| l.refuses = Some(lightcraft_provider::EditError::Declined));
    hide(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| said(h, "hidden") && idle(h)), "{:?}", h.app.ui.toast);
    assert!(notes(&h).contains(&asset));
    photos.edit(|l| l.delete_elsewhere(&asset));
    assert!(h.step_until(WAIT, |h| !notes(h).contains(&asset)), "{}", notes(&h));

    // and a listing of everything finds one that nobody told of
    let asset = photos.edit(|l| l.items[0].asset.id.clone());
    select(&mut h, &["b.RW2"]);
    let id = h.app.session.active().unwrap().0;
    not_saved(&mut h, id, 1.0);
    h.app.ui.toast = None;
    hide(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| said(h, "hidden") && idle(h)), "{:?}", h.app.ui.toast);
    assert!(notes(&h).contains(&asset));
    h.app.session.apply_linked(lightcraft_engine::linked::sync::Batch { all: Some(Default::default()), ..Default::default() }).unwrap();
    assert!(!notes(&h).contains(&asset), "{}", notes(&h));
}

#[test]
fn a_photo_hidden_while_its_edit_is_saved_or_reverted_ends_as_it_was_last_wanted() {
    let (_dir, photos, mut h, _) = in_detail("hidden-saving");
    expose(&mut h, 1.0);
    saves_by_itself(&mut h);
    expose(&mut h, 2.0);
    hide(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| !h.app.session.hidden_edits_wait() && idle(h)), "{:?}", h.app.ui.toast);
    let id = show_again(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| unsaved(h) == Some(false) && idle(h)), "{:?}", h.app.ui.toast);
    assert_eq!(exposure(&h, id), 2.0);

    h.app.ui.right = crate::state::RightPanel::Crop;
    expose(&mut h, 3.0);
    h.app.run(REVERT, json!({"confirmed": true})).unwrap();
    hide(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| !h.app.session.hidden_edits_wait() && idle(h)), "{:?}", h.app.ui.toast);
    assert_eq!(edit_of(&photos, 0), Edited::No, "the revert was the last thing that was asked for");
}

#[test]
fn another_programs_edit_of_a_hidden_photo_is_not_replaced() {
    let (_dir, photos, mut h, [id, _]) = in_detail("hidden-elsewhere");
    not_saved(&mut h, id, 1.5);
    photos.edit(|l| {
        let asset = l.items[0].asset.id.clone();
        l.edit_elsewhere(&asset, &picture(), Edited::Elsewhere);
    });
    hide(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| said(h, "hidden") && idle(h)), "{:?}", h.app.ui.toast);
    assert!(asked(&h).is_none() && edit_of(&photos, 0) == Edited::Elsewhere);
    let id = show_again(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| asked(h) == Some(Question::Replace)), "{:?}", h.app.ui.toast);
    assert!(exposure(&h, id) == 1.5 && edit_of(&photos, 0) == Edited::Elsewhere);
}

#[test]
fn a_rating_given_right_before_a_photo_is_hidden_reaches_the_provider() {
    let (_dir, photos, mut h, [id, _]) = in_detail("hidden-rated");
    h.app.run("photo.rate", json!({"ids": [id], "rating": 4})).unwrap();
    hide(&mut h, &photos);
    assert!(h.step_until(WAIT, |h| photos.edit(|l| l.items[0].asset.rating) == 4 && h.app.session.linked_waiting() == 0));
}

#[test]
fn a_yes_is_only_for_the_edit_that_was_asked_about() {
    let (_dir, photos, mut h, _) = developing("replace-newer");
    let another = |photos: &Shared| {
        photos.edit(|l| {
            let id = l.items[0].asset.id.clone();
            l.edit_elsewhere(&id, &picture(), Edited::Elsewhere);
        });
    };
    another(&photos);
    h.app.run(SAVE, json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| asked(h) == Some(Question::Replace) && idle(h)), "{:?}", h.app.ui.toast);
    another(&photos);
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |h| asked(h) == Some(Question::Replace) && idle(h)), "{:?}", h.app.ui.toast);
    assert_eq!(edit_of(&photos, 0), Edited::Elsewhere);
    answer_yes(&mut h);
    assert!(h.step_until(WAIT, |h| unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
    assert!(matches!(edit_of(&photos, 0), Edited::Here(_)));
}

#[test]
fn stopping_a_save_that_nobody_asked_for_says_that_the_edit_is_not_saved() {
    let (_dir, photos, mut h, _) = in_detail("stopped");
    photos.edit(|l| l.refuses = Some(lightcraft_provider::EditError::Cancelled));
    expose(&mut h, 1.0);
    assert!(h.step_until(WAIT, |h| said(h, "not saved")), "{:?}", h.app.ui.toast);
    assert!(unsaved(&h) == Some(true) && edit_of(&photos, 0) == Edited::No);
}

/// The content of photo `id` as the catalog has it, which is what its picture is shown by.
fn content(h: &Headless, id: u64) -> String {
    h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().content_hash.clone().unwrap()
}

#[test]
fn the_picture_from_before_an_edit_is_not_shown_after_it() {
    let (_dir, photos, mut h, [id, _]) = in_detail("old-picture");
    let before = content(&h, id);
    expose(&mut h, 1.5);
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.5), "{:?}", h.app.ui.toast);
    select(&mut h, &["b.RW2"]);
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h).is_none()), "{:?}", h.app.ui.toast);
    assert_ne!(content(&h, id), before, "what is shown now is the picture from before the edit");
    let photo = h.app.session.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap();
    assert!(lightcraft_engine::linked::stand_in_path(&h.app.session, photo).unwrap().exists(), "and the new one is here");
}

#[test]
fn a_photo_shown_next_to_the_controls_has_its_saved_settings() {
    let (_dir, photos, mut h, [id, other]) = in_detail("comes-back");
    assert_eq!(h.app.ui.right, crate::state::RightPanel::Edit);
    expose(&mut h, 1.5);
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.5), "{:?}", h.app.ui.toast);
    select(&mut h, &["b.RW2"]);
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h).is_none()), "{:?}", h.app.ui.toast);

    let saved = photos.edit(|l| l.items[0].asset.modified);
    select(&mut h, &["a.jpg"]);
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.5 && idle(h)), "{:?}", h.app.ui.toast);
    assert_eq!(unsaved(&h), Some(false));
    // the next change is made to them, and not lost
    expose(&mut h, 0.5);
    assert_eq!(exposure(&h, id), 0.5);
    select(&mut h, &["b.RW2"]);
    assert!(h.step_until(WAIT, |h| photos.edit(|l| l.items[0].asset.modified) != saved && unsaved(h).is_none()));
    select(&mut h, &["a.jpg"]);
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 0.5 && idle(h)));
    // closed on purpose, it stays closed
    h.app.run(CLOSE, json!({})).unwrap();
    assert!(!h.step_until(Duration::from_secs(1), |h| unsaved(h).is_some()));

    // nor does one come back that is closed as soon as its edit is saved
    expose(&mut h, 2.0); // (made without seeing them, it only brings them back)
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 0.5 && idle(h)), "{:?}", h.app.ui.toast);
    expose(&mut h, 2.0);
    h.app.run(SAVE, json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| unsaved(h) == Some(false) && idle(h)));
    h.app.run(CLOSE, json!({})).unwrap();
    assert!(!h.step_until(Duration::from_secs(1), |h| unsaved(h).is_some()));

    // another program's edit has no settings to show, and is left alone
    photos.edit(|l| {
        let asset = l.items[1].asset.id.clone();
        l.edit_elsewhere(&asset, &picture(), Edited::Elsewhere);
    });
    select(&mut h, &["b.RW2"]);
    assert!(!h.step_until(Duration::from_secs(1), |h| unsaved(h).is_some()));
    assert_eq!(exposure(&h, other), 0.0);
}

#[test]
fn the_controls_beside_the_grid_keep_and_bring_back_the_settings_too() {
    let (_dir, photos, mut h, [id, _]) = in_detail("grid-controls");
    h.app.run("view.photoGrid", json!({})).unwrap();
    expose(&mut h, 1.5);
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h) == Some(false)), "{:?}", h.app.ui.toast);
    // however long the person looks at it there, or at the provider's own program
    assert!(!h.step_until(Duration::from_secs(7), |h| exposure(h, id) != 1.5), "the controls say that nothing is set");

    select(&mut h, &["b.RW2"]);
    assert!(h.step_until(WAIT, |h| unsaved(h).is_none()), "left like in Detail");
    select(&mut h, &["a.jpg"]);
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.5 && idle(h)), "{:?}", h.app.ui.toast);

    // with no controls to see it is closed, and is back with them
    h.app.run("panel.info", json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| unsaved(h).is_none()));
    h.app.run("panel.edit", json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.5), "{:?}", h.app.ui.toast);
}

#[test]
fn looking_at_a_photo_opens_nothing_and_a_tool_does() {
    let (_dir, _photos, mut h, _) = in_detail("looking");
    for panel in ["panel.edit", "panel.presets", "panel.crop", "panel.masking", "panel.remove", "panel.info", "panel.edit"] {
        h.app.run(panel, json!({})).unwrap();
        (0..5).for_each(|_| h.step());
        assert!(unsaved(&h).is_none() && h.app.linked_library.originals.is_none(), "{panel}");
    }
    h.app.run("tool.brush", json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| h.app.ui.tool == "brush"), "{:?}", h.app.ui.toast);
    assert_eq!(unsaved(&h), Some(false));
}

#[test]
fn a_change_is_not_made_to_a_photo_that_was_chosen_later() {
    let (_dir, _photos, mut h, [id, other]) = in_detail("moved-on");
    expose(&mut h, 1.0);
    select(&mut h, &["b.RW2"]);
    let said = |h: &Headless| h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains("other photos"));
    assert!(h.step_until(WAIT, said));
    assert!(h.step_until(WAIT, |h| unsaved(h).is_none() && idle(h)));
    assert_eq!((exposure(&h, id), exposure(&h, other)), (0.0, 0.0));
}

#[test]
fn leaving_a_photo_that_another_program_edited_asks_once() {
    let (_dir, photos, mut h, [id, _]) = in_detail("asks-once");
    expose(&mut h, 1.0);
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.0));
    photos.edit(|l| {
        let id = l.items[0].asset.id.clone();
        l.edit_elsewhere(&id, &picture(), Edited::Elsewhere);
    });
    select(&mut h, &["b.RW2"]);
    assert!(h.step_until(WAIT, |h| asked(h).is_some()), "{:?}", h.app.ui.toast);
    assert_eq!(asked(&h), Some(Question::Replace));
    h.app.ui.dialog = None; // no
    assert!(!h.step_until(Duration::from_secs(1), |h| asked(h).is_some()));
    assert!(edit_of(&photos, 0) == Edited::Elsewhere && unsaved(&h) == Some(true), "neither edit is lost");
}

#[test]
fn an_edit_is_saved_before_the_program_ends_or_leaves_the_library() {
    let (dir, photos, mut h, [id, _]) = in_detail("quit-edit");
    expose(&mut h, 1.0);
    assert!(!crate::panels::notices::may_close(&mut h.app), "the change waits for its original");
    h.app.quit_prompt = None;
    assert!(h.step_until(WAIT, |h| exposure(h, id) == 1.0 && idle(h)));
    assert!(!crate::panels::notices::may_close(&mut h.app));
    h.app.quit_prompt = None;
    assert!(h.app.run("app.openLibrary", json!({"path": dir.0.join("own").to_string_lossy()})).is_err());
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && idle(h)), "{:?}", h.app.ui.toast);
    assert!(crate::panels::notices::may_close(&mut h.app), "nothing is left to lose");
}

#[test]
fn a_photo_turned_in_the_grid_is_saved_once_nothing_more_is_done() {
    let (_dir, photos, mut h) = ready("turned");
    photos.edit(|l| l.items[0].original = picture());
    select(&mut h, &["a.jpg"]);
    h.app.run("view.photoGrid", json!({})).unwrap();
    h.app.run("panel.info", json!({})).unwrap(); // (with the controls it would stay open)
    h.app.run("photo.rotateRight", json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| matches!(edit_of(&photos, 0), Edited::Here(_)) && unsaved(h).is_none()), "{:?}", h.app.ui.toast);
}

/// Per menu and submenu that is drawn, the labels in its order. A submenu's name ends with an arrow.
type Menus = Vec<(String, Vec<String>)>;

/// The menus on page `n` of the drawing, whose names begin with `prefix`.
fn drawn(n: usize, prefix: &str) -> Menus {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/linked-library/user_interface.mdg");
    let text = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
    let page = text.split("\npage: ").nth(n).unwrap();
    let mut menus = Menus::new();
    for line in page.lines().filter_map(|l| l.strip_prefix(&format!("general.Rectangle({prefix}_m"))) {
        let (id, label) = line.split_once(", \"").unwrap();
        let label = label.trim_end_matches("\")");
        if id.ends_with("_name") {
            menus.push((label.replace("<b>", "").replace("</b>", ""), Vec::new()));
        } else if !label.is_empty() {
            menus.last_mut().unwrap().1.push(label.to_owned());
        }
    }
    menus
}

/// The same menus as the program shows them now.
fn shown(h: &Headless, which: &Menus) -> Menus {
    use crate::menubar::MenuNode;
    let labels = |nodes: &[MenuNode]| {
        let label = |n: &MenuNode| match n {
            MenuNode::Item { label, .. } => Some(label.clone()),
            MenuNode::Submenu { label, .. } => Some(format!("{label} ▸")),
            MenuNode::Separator => None,
        };
        nodes.iter().filter_map(label).collect::<Vec<_>>()
    };
    let bar = crate::menubar::menu_bar(&h.app);
    let of = |name: &String| {
        let (menu, inside) = name.split_once(" ▸ ").map_or((name.as_str(), None), |(m, s)| (m, Some(s)));
        let nodes = &bar.iter().find(|(title, _)| title == menu).unwrap().1;
        let sub = |n: &MenuNode| match n {
            MenuNode::Submenu { label, children, .. } if Some(label.as_str()) == inside => Some(labels(children)),
            _ => None,
        };
        (name.clone(), if inside.is_some() { nodes.iter().find_map(sub).unwrap_or_default() } else { labels(nodes) })
    };
    which.iter().map(|(name, _)| of(name)).collect()
}

/// docs/linked-library/user_interface.mdg: page 1 has the menus of a linked library, and page 2 what an ordinary
/// library has besides.
#[test]
fn the_menus_are_those_of_the_drawing() {
    let (dir, _photos, mut h) = ready("drawn");
    h.app.services.pick_folder = Some(Box::new(|| None));
    select(&mut h, &["a.jpg"]);
    let menus = drawn(1, "now");
    assert_eq!(menus.len(), 4);
    let linked = shown(&h, &menus);
    assert_eq!(linked, menus, "correct the drawing: docs/linked-library/README.md, Changing something");

    h.step_until(WAIT, |h| h.app.session.linked_waiting() == 0);
    h.app.run("app.openLibrary", json!({"path": dir.0.join("own").to_string_lossy()})).unwrap();
    let left_out = drawn(2, "not");
    let ordinary = shown(&h, &left_out);
    for (((name, drawn), (_, all)), (_, here)) in left_out.iter().zip(&ordinary).zip(&linked) {
        let missing: Vec<&String> = all.iter().filter(|l| !here.contains(l)).collect();
        assert_eq!(missing, drawn.iter().collect::<Vec<_>>(), "{name}");
    }
}

/// How many stand-ins are on disk.
fn stand_ins(h: &Headless) -> usize {
    let there = |p: &lightcraft_catalog::Photo| lightcraft_engine::linked::stand_in_path(&h.app.session, p).is_some_and(|f| f.exists());
    h.app.session.catalog.photos().filter(|p| there(p)).count()
}

#[test]
fn a_grid_keeps_its_thumbnails_and_only_an_opened_photo_has_a_large_picture_made() {
    let (dir, photos, mut h) = app("small");
    h.app.run("view.photoGrid", json!({})).unwrap();
    h.app.run("library.selectNone", json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| pictures(h) == 2 && h.app.session.linked_favourites().is_some()));
    let active = usize::from(h.app.session.active().is_some());
    assert!(stand_ins(&h) <= active, "the grid needs none");

    select(&mut h, &["b.RW2"]);
    h.app.run("view.detail", json!({})).unwrap();
    assert!(h.step_until(WAIT, |h| h.app.renderer.textures.contains_key(&Slot::Main)), "{:?}", h.app.ui.toast);
    assert!(h.step_until(WAIT, |h| stand_ins(h) > active), "the large one comes too");

    // opened again, with no provider to ask: the thumbnails are the library's own by now
    let library = dir.0.join(folder_name(&photos.info()));
    h.app.run("view.photoGrid", json!({})).unwrap();
    h.step_until(Duration::from_secs(2), |_| false); // (they are written in the background)
    h.app.run("app.openLibrary", json!({"path": dir.0.join("own").to_string_lossy()})).unwrap();
    h.step();
    std::fs::remove_dir_all(library.join("Smart Previews")).unwrap();
    photos.edit(|l| l.items.iter_mut().for_each(|i| i.picture = Vec::new()));
    h.app.run("app.openLibrary", json!({"path": library.to_string_lossy()})).unwrap();
    assert!(h.step_until(WAIT, |h| pictures(h) == 2), "{} pictures", pictures(&h));
}

#[test]
fn thumbnails_are_made_before_they_are_scrolled_to() {
    let (_dir, photos, mut h) = app("ahead");
    photos.edit(|l| {
        (0..300).for_each(|n| drop(l.add(&format!("P{n}.jpg"), b"", Cloud::Here)));
        let picture = l.items[0].picture.clone();
        l.items.iter_mut().for_each(|i| i.picture = picture.clone());
    });
    h.app.run("view.photoGrid", json!({})).unwrap();
    let all = |h: &Headless| h.app.session.catalog.photos().map(|p| p.id).collect::<Vec<_>>();
    assert!(h.step_until(WAIT, |h| all(h).len() > 300));
    let end = std::time::Instant::now() + WAIT;
    loop {
        h.step();
        let ids = all(&h);
        if ids.into_iter().all(|id| h.app.session.linked_thumb_ahead(id, 384).is_none()) {
            break;
        }
        assert!(std::time::Instant::now() < end, "some are still to be made");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(pictures(&h) < 300, "and only some were on screen");
}
