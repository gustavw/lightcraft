//! The threads that follow a provider and make its pictures.

use super::*;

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
    s.start_linked_changes(crate::linked::send::Can::of(&lib));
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
    let live = Live::start(Arc::new(Slow { lib, id: ids[0].clone(), wait: Arc::new(slow.into()) }), Vec::new(), &dir.library(), || ()).unwrap();
    for id in ids.iter().rev() {
        live.want(For::View, Wanted { asset: id.clone(), file: dir.0.join("made/00").join(encode(id)) });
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
    fn open(&self) -> std::result::Result<Box<dyn crate::linked::provider::PhotoLibrary>, String> {
        Ok(Box::new(self.clone()))
    }
}

impl crate::linked::provider::PhotoLibrary for Slow {
    fn asset_ids(&self) -> std::result::Result<Vec<String>, String> {
        self.lib.asset_ids()
    }
    fn assets_by_id(&self, ids: &[String]) -> std::result::Result<Vec<crate::linked::provider::Asset>, String> {
        self.lib.assets_by_id(ids)
    }
    fn favourites(&self) -> std::result::Result<Option<Vec<String>>, String> {
        self.lib.favourites()
    }
    fn albums(&self) -> std::result::Result<Vec<Album>, String> {
        crate::linked::provider::PhotoLibrary::albums(&self.lib)
    }
    fn album_assets(&self, album: &str) -> std::result::Result<Vec<String>, String> {
        self.lib.album_assets(album)
    }
    fn change_token(&self) -> std::result::Result<Vec<u8>, String> {
        self.lib.change_token()
    }
    fn changes_since(&self, token: &[u8]) -> std::result::Result<Option<crate::linked::provider::Changes>, String> {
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
    ) -> std::result::Result<(), crate::linked::provider::FetchError> {
        self.lib.fetch_original(id, to, cancel, progress)
    }
}

#[test]
fn stand_ins_make_room_while_more_are_made() {
    let dir = Dir::new("room");
    let lib = Shared::default();
    let ids: Vec<String> = (0..12).map(|n| lib.edit(|l| l.add(&format!("{n}.jpg"), b"", Cloud::Here))).collect();
    lib.edit(|l| l.items.iter_mut().for_each(|i| i.picture = png(60, 40)));
    let one = crate::linked::stand_in(&png(60, 40)).unwrap().len() as u64;
    let made = dir.0.join("made");
    let (tx, events) = std::sync::mpsc::channel();
    let queue = Arc::new(crate::linked::pictures::Queue::default());
    let room = crate::linked::pictures::Room { bytes: one * 4, between: 3 };
    crate::linked::pictures::start(Arc::new(lib), queue.clone(), made.clone(), Arc::new(move |e| tx.send(e).is_ok()), room);
    for id in &ids {
        queue.picture(For::View, Wanted { asset: id.clone(), file: made.join("00").join(encode(id)) });
    }
    let (mut come, mut trimmed) = (0, 0);
    while come < ids.len() || trimmed < ids.len() / 3 {
        match events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::StandIn(wanted, made) => {
                assert_eq!(made, Ok(()), "making room takes nothing that is being written: {wanted:?}");
                come += 1;
            }
            Event::Trimmed => trimmed += 1,
            _ => {}
        }
    }
    queue.close();
    let left = std::fs::read_dir(made.join("00")).unwrap().count();
    assert!((1..=4).contains(&left), "{left} of {} are left", ids.len());
}

#[test]
fn an_opened_photo_goes_first_and_what_was_scrolled_past_is_not_asked_for() {
    let dir = Dir::new("order");
    let lib = Shared::default();
    let ids: Vec<String> = (0..40).map(|n| lib.edit(|l| l.add(&format!("{n}.jpg"), b"", Cloud::Here))).collect();
    lib.edit(|l| l.items.iter_mut().for_each(|i| i.picture = png(600, 400)));
    let wanted = |id: &String| Wanted { asset: id.clone(), file: dir.0.join("made/00").join(encode(id)) };
    let (tx, events) = std::sync::mpsc::channel();
    let queue = Arc::new(crate::linked::pictures::Queue::default());
    ids[..39].iter().for_each(|id| queue.picture(For::Grid, wanted(id)));
    queue.picture(For::View, wanted(&ids[39]));
    queue.no_longer(&ids[..30].iter().map(|id| wanted(id).file).collect());
    let tell: crate::linked::worker::Tell = Arc::new(move |e| tx.send(e).is_ok());
    crate::linked::pictures::start(Arc::new(lib), queue.clone(), dir.0.join("made"), tell, Default::default());
    let (mut small, mut large) = (Vec::new(), Vec::new());
    while small.len() < 9 || large.is_empty() {
        match events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::Small(wanted, picture) => {
                let picture = picture.unwrap();
                assert!(picture.width <= 512 && picture.width > picture.height, "no larger than a thumbnail");
                small.push(wanted.asset);
            }
            Event::StandIn(wanted, made) => large.push((wanted.asset, made)),
            _ => {}
        }
    }
    queue.close();
    assert_eq!(large, [(ids[39].clone(), Ok(()))]);
    assert!(small.iter().all(|id| ids[30..39].contains(id)), "{small:?}");
    assert!(events.recv_timeout(Duration::from_millis(200)).is_err(), "nothing else is made");
    assert_eq!(std::fs::read_dir(dir.0.join("made/00")).unwrap().count(), 1, "a small picture takes no place there");
}

/// A library whose provider tells when something changes, followed and up to date.
fn told(dir: &Dir) -> (Shared, Vec<String>, Session, Live) {
    let lib = Shared::default();
    let ids = lib.edit(|l| {
        l.tells = true;
        ["a.jpg", "b.RW2"].map(|n| l.add(n, b"", Cloud::Here)).to_vec()
    });
    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    let live = start(dir, &lib, Vec::new());
    settle(&mut s, &live);
    (lib, ids, s, live)
}

/// How many looks it takes until photo `id` has `stars`, and the time.
fn until_rated(s: &mut Session, lib: &Shared, live: &Live, id: &str, stars: u8) -> (usize, Duration) {
    let (begin, before) = (Instant::now(), lib.edit(|l| l.looks));
    while photo(s, id).rating != stars {
        until(s, live, |e| matches!(e, Event::Sync(_)));
    }
    (lib.edit(|l| l.looks) - before, begin.elapsed())
}

#[test]
fn a_change_that_is_told_of_comes_without_waiting_for_the_clock() {
    let dir = Dir::new("told");
    let (lib, ids, mut s, live) = told(&dir);
    for stars in 1..=3 {
        // (right after a look, where it must wait for its turn and no longer)
        lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.rating = stars));
        let (_, took) = until_rated(&mut s, &lib, &live, &ids[0], stars);
        assert!(took < super::super::follow::IN_RESERVE / 2, "{took:?}");
    }
}

#[test]
fn many_changes_in_a_row_are_few_looks_and_the_last_is_seen() {
    let dir = Dir::new("told-often");
    let (lib, ids, mut s, live) = told(&dir);
    let before = lib.edit(|l| l.looks);
    for n in 0..200 {
        lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.rating = 1 + (n % 4)));
        std::thread::sleep(Duration::from_millis(2));
    }
    lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.rating = 5));
    until_rated(&mut s, &lib, &live, &ids[0], 5);
    let looks = lib.edit(|l| l.looks) - before;
    assert!(looks < 20, "{looks} looks for 201 changes");
}

#[test]
fn a_change_that_was_not_told_of_is_found_by_the_clock() {
    let dir = Dir::new("told-not");
    let (lib, ids, mut s, live) = told(&dir);
    lib.edit(|l| l.tells = false);
    lib.edit(|l| l.change_elsewhere(&ids[0], |a| a.rating = 4));
    until_rated(&mut s, &lib, &live, &ids[0], 4);
}

#[test]
fn a_failure_is_not_asked_about_more_often_because_changes_are_told_of() {
    let dir = Dir::new("told-down");
    let (lib, ids, mut s, live) = told(&dir);
    lib.edit(|l| {
        l.down = Some("no network".into());
        l.change_elsewhere(&ids[0], |a| a.rating = 2);
    });
    until(&mut s, &live, |e| matches!(e, Event::Trouble(_)));
    let before = lib.edit(|l| l.looks);
    for _ in 0..50 {
        lib.tell();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(lib.edit(|l| l.looks) - before <= 1);
    lib.edit(|l| l.down = None);
    until_rated(&mut s, &lib, &live, &ids[0], 2);
}

#[test]
fn another_library_is_noticed_when_it_is_told_of_and_closing_ends_the_telling() {
    let dir = Dir::new("told-end");
    let (lib, _, mut s, live) = told(&dir);
    assert_eq!(lib.listeners(), 1);
    let begin = Instant::now();
    lib.edit(|l| l.swapped = true);
    until(&mut s, &live, |e| matches!(e, Event::Refused(_)));
    assert!(begin.elapsed() < super::super::follow::IN_RESERVE / 2);
    drop(live);
    let dir = Dir::new("told-closed");
    let (lib, _, s, live) = told(&dir);
    drop((live, s));
    let end = Instant::now() + Duration::from_secs(5);
    while lib.listeners() > 0 {
        assert!(Instant::now() < end, "it still listens");
        std::thread::sleep(Duration::from_millis(5));
    }
}
