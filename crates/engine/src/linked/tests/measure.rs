//! How long it takes.

use super::*;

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
    let at = Instant::now();
    s.execute("photo.pick", &json!({"ids": numbers(&s, &ids[..1])})).unwrap();
    told("a flag, which is not sent", at);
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
    told(&format!("put back {} changes", all.len()), at);
    settle(&mut s, &live);
    s.close_library().unwrap();
    drop((s, live));
    let at = Instant::now();
    let (_s, _live) = restarted(&dir, &lib);
    told("open again and follow", at);
}
