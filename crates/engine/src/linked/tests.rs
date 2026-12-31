//! Linked libraries on a stand-in provider. What several of the parts use is here.

mod browse;
mod develop;
mod follow;
mod journal;
mod measure;
mod send;

use super::cache::{Fetch, Job};
use super::provider::Album;
use super::provider::standin::{Cloud, NAME, Shared};
use super::provider::{Change, EditError, Edited, Settings};
use super::send::Next;
use super::sync::{Applied, State};
use super::worker::{Event, Live, Wanted};
use super::*;
use crate::Result;
use lightcraft_catalog::Flag;
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, Instant};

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

fn changes(s: &mut Session) -> Vec<serde_json::Value> {
    s.execute("linkedLibrary.changes", &json!({})).unwrap()["changes"].as_array().unwrap().clone()
}

fn put_back(s: &mut Session, change: &serde_json::Value) -> Result<serde_json::Value> {
    s.execute("linkedLibrary.putBack", &json!({"ids": [change["id"]]}))
}

/// The library opened again: nothing is left to undo.
fn restarted(dir: &Dir, lib: &Shared) -> (Session, Live) {
    let mut s = Session::new().with_fs();
    s.open_library(dir.library(), false).unwrap();
    assert!(s.undo.is_empty());
    let live = start(dir, lib, State::load(&dir.library()).token);
    settle(&mut s, &live);
    (s, live)
}
