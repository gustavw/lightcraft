//! What every provider must do, tried out on a library: on the stand-in in the tests, and on a real one by a person
//! (`crates/photokit/examples/photos_guard.rs`). The stand-in can't come to behave as no real provider does, as long as
//! both pass. Each step is read back, and all but a deletion is put back.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::{Album, Asset, Change, EditError, Edited, Editor, Organizer, PhotoLibrary, Settings};

/// A trial of an [`Organizer`].
pub struct Trial<'a> {
    lib: &'a dyn PhotoLibrary,
    organizer: &'a dyn Organizer,
    lines: Vec<String>,
    /// Gets all lines after each step.
    told: &'a dyn Fn(&[String]),
    failed: bool,
}

impl<'a> Trial<'a> {
    pub fn new(lib: &'a dyn PhotoLibrary, organizer: &'a dyn Organizer, told: &'a dyn Fn(&[String])) -> Self {
        Self { lib, organizer, lines: Vec::new(), told, failed: false }
    }

    /// What was tried; `Err` when a step failed.
    pub fn end(self) -> Result<String, String> {
        let text = self.lines.join("\n");
        if self.failed { Err(text) } else { Ok(text) }
    }

    /// Say how something went.
    pub fn note(&mut self, went: bool, what: &str) {
        self.failed |= !went;
        self.line(format!("{} - {what}", if went { "OK" } else { "FAILED" }));
    }

    fn line(&mut self, line: String) {
        self.lines.push(line);
        (self.told)(&self.lines);
    }

    /// Make `change`, and see whether `holds` afterwards. A long time means that macOS asked.
    fn step(&mut self, what: &str, change: Change, holds: impl Fn(&dyn PhotoLibrary, Option<&str>) -> Result<bool, String>) -> Option<String> {
        let start = Instant::now();
        let made = self.organizer.change(&change);
        let time = start.elapsed().as_secs_f32();
        let went = match &made {
            Err(why) => Err(why.to_string()),
            Ok(id) => match holds(self.lib, id.as_deref()) {
                Ok(true) => Ok(()),
                Ok(false) => Err("it was accepted, but did not come back".into()),
                Err(why) => Err(why),
            },
        };
        self.failed |= went.is_err();
        self.line(match went {
            Ok(()) => format!("OK - {what} ({time:.1} s)"),
            Err(why) => format!("FAILED - {what}: {why} ({time:.1} s)"),
        });
        made.ok().flatten()
    }

    /// Delete the albums and then the empty folders that a trial left behind when it stopped early.
    pub fn tidy(&mut self) -> Result<(), String> {
        let mut left = self.lib.albums()?;
        left.retain(|a| [FOLDER, ALBUM, RENAMED].contains(&a.title.as_str()));
        left.sort_by_key(|a| a.folder);
        for old in left {
            let gone = |lib: &dyn PhotoLibrary, _: Option<&str>| Ok(lib.albums()?.iter().all(|a| a.id != old.id));
            self.step("left by an earlier trial, deleted", Change::DeleteAlbum { album: old.id.clone() }, gone);
        }
        Ok(())
    }

    /// Make `change` to all of `state`, and see that it did what `edit` does and nothing else.
    /// `state` is then what Photos has, so that one failure doesn't fail the steps after it.
    fn fact(&mut self, state: &mut Vec<Asset>, what: &str, change: Change, edit: &dyn Fn(&mut Asset)) {
        let mut want = state.clone();
        for a in &mut want {
            edit(a);
            a.keywords.sort();
        }
        let lib = self.lib;
        self.step(what, change, |lib, _| Ok(now(lib, &want)? == want));
        match now(lib, state) {
            Ok(read) => *state = read,
            Err(why) => self.line(format!("  could not read the photos: {why}")),
        }
    }

    /// Rating, favourite, caption and keywords, each for all of `samples` at once.
    pub fn facts(&mut self, samples: &[Asset]) -> Result<(), String> {
        let ids: Vec<String> = samples.iter().map(|a| a.id.clone()).collect();
        let mut state = now(self.lib, samples)?;
        // what the photos had before any trial: a caption or keyword of ours was left by an earlier one
        let mut before = state.clone();
        for a in &mut before {
            a.keywords.retain(|w| !WORDS.contains(&w.as_str()));
            if a.caption == CAPTION {
                a.caption.clear();
            }
        }
        for stars in [4, 5, 0] {
            let what = format!("rating {stars} for {} photos at once, and nothing else changed", ids.len());
            self.fact(&mut state, &what, Change::Rating { ids: ids.clone(), stars }, &|a| a.rating = stars);
        }
        for (on, what) in [(true, "favourite"), (false, "no favourite")] {
            self.fact(&mut state, what, Change::Favourite { ids: ids.clone(), on }, &|a| a.favourite = on);
        }
        for (text, what) in [("", "no caption"), (CAPTION, "caption with other letters and two lines"), ("", "no caption again")] {
            self.fact(&mut state, what, Change::Caption { ids: ids.clone(), text: text.into() }, &|a| a.caption = text.into());
        }
        let both = WORDS.map(str::to_owned);
        let keywords = |add: &[String], remove: &[String]| Change::Keywords { ids: ids.clone(), add: add.into(), remove: remove.into() };
        let steps: [(&str, &[String], &[String]); 4] = [
            ("no keyword of ours", &[], &both),
            ("two keywords", &both, &[]),
            ("one keyword less", &[], &both[..1]),
            ("no keyword of ours again", &[], &both),
        ];
        for (what, add, remove) in steps {
            self.fact(&mut state, what, keywords(add, remove), &|a| {
                a.keywords.retain(|w| !remove.contains(w));
                a.keywords.extend_from_slice(add);
            });
        }
        // a day apart, so that each photo must get its own
        let at: Vec<i64> = (0..ids.len() as i64).map(|n| 1_000_000_000 + n * 86_400).collect();
        let created = |a: &mut Asset| a.created = ids.iter().position(|id| *id == a.id).map(|n| at[n] as f64);
        self.fact(&mut state, "a date of its own for each photo", Change::Created { ids: ids.clone(), at: at.clone() }, &created);
        // (the last one is what a photo without a place must get back)
        for (place, what) in
            [(Some((59.25, 18.5)), "a place"), (None, "no place"), (Some((-33.5, -70.25)), "a place south and west"), (None, "no place again")]
        {
            self.fact(&mut state, what, Change::Location { ids: ids.clone(), place }, &|a| a.location = place);
        }
        for was in &before {
            let id = || vec![was.id.clone()];
            let restore = [
                (was.rating != 0).then(|| Change::Rating { ids: id(), stars: was.rating }),
                was.created.map(|at| Change::Created { ids: id(), at: vec![at.floor() as i64] }),
                was.location.map(|place| Change::Location { ids: id(), place: Some(place) }),
                was.favourite.then(|| Change::Favourite { ids: id(), on: true }),
                (!was.caption.is_empty()).then(|| Change::Caption { ids: id(), text: was.caption.clone() }),
            ];
            for change in restore.into_iter().flatten() {
                self.step(&format!("{}: put back", was.file_name), change, |_, _| Ok(true));
            }
        }
        let same = now(self.lib, &before)? == before;
        self.failed |= !same;
        self.line(format!("{} - the photos are as they were before the trial", if same { "OK" } else { "FAILED" }));
        Ok(())
    }

    /// What was changed after a token was taken is told for that token, and not for a later one.
    pub fn followed(&mut self, samples: &[Asset]) -> Result<(), String> {
        let Some(photo) = samples.first() else { return Ok(()) };
        let was = the(self.lib, &photo.id)?.rating;
        let rate = |stars| Change::Rating { ids: vec![photo.id.clone()], stars };
        let before = self.lib.change_token()?;
        let told = |lib: &dyn PhotoLibrary, token: &[u8]| -> Result<bool, String> {
            Ok(lib.changes_since(token)?.ok_or("the token has expired")?.changed.contains(&photo.id))
        };
        self.step("a change is told to who asks what is new", rate(if was == 3 { 2 } else { 3 }), |lib, _| told(lib, &before));
        // (a change made here stands for one made elsewhere: whether that wakes as well has to be seen by a person)
        let (woken, wakes) = std::sync::mpsc::channel();
        let watching = self.lib.watch(Arc::new(move || {
            let _ = woken.send(());
        }));
        self.step("the photo of that change: put back", rate(was), |lib, _| Ok(the(lib, &photo.id)?.rating == was));
        match &watching {
            Some(_) => {
                let start = Instant::now();
                let told = wakes.recv_timeout(Duration::from_secs(10)).is_ok();
                self.note(told, &format!("a change is told of without asking ({:.1} s)", start.elapsed().as_secs_f32()));
            }
            None => self.line("  this provider doesn't tell of changes: it is asked".into()),
        }
        drop(watching);
        let after = self.lib.change_token()?;
        let again = told(self.lib, &after)?;
        self.note(!again, "a change is not told again");
        Ok(())
    }

    pub fn albums(&mut self, samples: &[Asset]) -> Result<(), String> {
        let ids: Vec<String> = samples.iter().map(|a| a.id.clone()).collect();
        let find = |lib: &dyn PhotoLibrary, id: &str| -> Result<Option<Album>, String> { Ok(lib.albums()?.into_iter().find(|a| a.id == id)) };
        let new = |title: &str, folder, parent: Option<&String>| Change::NewAlbum { title: title.into(), folder, parent: parent.cloned() };
        let made = |lib: &dyn PhotoLibrary, id: Option<&str>, parent: Option<&String>| {
            Ok(find(lib, id.ok_or("no identifier")?)?.is_some_and(|a| a.parent.as_ref() == parent))
        };
        let folder = self.step("new folder", new(FOLDER, true, None), |lib, id| made(lib, id, None));
        let album = self.step("new album in the folder", new(ALBUM, false, folder.as_ref()), |lib, id| made(lib, id, folder.as_ref()));
        let Some(album) = album else { return Ok(()) };
        let holds = |lib: &dyn PhotoLibrary, n: usize| Ok(lib.album_assets(&album)?.len() == n);
        let (n, one) = (ids.len(), ids.iter().take(1).cloned().collect::<Vec<_>>());
        self.step("photos into the album", Change::AddToAlbum { album: album.clone(), ids: ids.clone() }, |lib, _| holds(lib, n));
        self.step("the same photos again: still once each", Change::AddToAlbum { album: album.clone(), ids: ids.clone() }, |lib, _| holds(lib, n));
        self.step(
            "one photo out of the album, and still in the library",
            Change::RemoveFromAlbum { album: album.clone(), ids: one.clone() },
            |lib, _| Ok(holds(lib, n.saturating_sub(1))? && one.iter().all(|id| the(lib, id).is_ok())),
        );
        let title = RENAMED;
        self.step("another name for the album", Change::RenameAlbum { album: album.clone(), title: title.into() }, |lib, _| {
            Ok(find(lib, &album)?.is_some_and(|a| a.title == title))
        });
        if let Some(folder) = &folder {
            self.step("another name for the folder", Change::RenameAlbum { album: folder.clone(), title: title.into() }, |lib, _| {
                Ok(find(lib, folder)?.is_some_and(|a| a.title == title))
            });
            let refused = self.organizer.change(&Change::DeleteAlbum { album: folder.clone() }).is_err();
            self.failed |= !refused;
            self.line(format!("{} - a folder that holds an album is not deleted", if refused { "OK" } else { "FAILED" }));
        }
        let count = self.lib.asset_ids()?.len();
        for gone in std::iter::once(&album).chain(&folder) {
            let what = if *gone == album { "album deleted (you said yes), its photos stay" } else { "empty folder deleted (you said yes)" };
            self.step(what, Change::DeleteAlbum { album: gone.clone() }, |lib, _| Ok(find(lib, gone)?.is_none() && lib.asset_ids()?.len() == count));
        }
        Ok(())
    }

    /// Ask to delete photo `id`, to which the person says no.
    pub fn delete_declined(&mut self, id: &str) {
        let said = self.organizer.change(&Change::Delete { ids: vec![id.to_owned()] });
        let there = the(self.lib, id).is_ok();
        let went = said == Err(EditError::Declined) && there;
        self.note(
            went,
            &if went {
                "deleting: you said no, and the photo is still there".into()
            } else {
                format!("deleting, expected your no: {said:?}, still there: {there}")
            },
        );
    }

    /// Delete photo `id`, to which the person says yes. It is not put back.
    pub fn delete(&mut self, id: &str) {
        if the(self.lib, id).is_ok() {
            self.step("deleting: you said yes, and the photo is gone", Change::Delete { ids: vec![id.to_owned()] }, |lib, _| {
                Ok(the(lib, id).is_err())
            });
        }
    }
}

const FOLDER: &str = "LightCraft trial folder";
const ALBUM: &str = "LightCraft trial";
const RENAMED: &str = "LightCraft trial, renamed";

const CAPTION: &str = "LightCraft åäö – 写真\nsecond line";
const WORDS: [&str; 2] = ["LightCraft one", "LightCraft två"];

fn the(lib: &dyn PhotoLibrary, id: &str) -> Result<Asset, String> {
    lib.assets_by_id(&[id.to_owned()])?.into_iter().next().ok_or_else(|| "the photo is gone".into())
}

/// `photos` as they are now, but for what differs by itself: the order of keywords and the time of change.
fn now(lib: &dyn PhotoLibrary, photos: &[Asset]) -> Result<Vec<Asset>, String> {
    let read = |was: &Asset| {
        let mut a = the(lib, &was.id)?;
        a.keywords.sort();
        a.modified = was.modified;
        a.created = a.created.map(f64::floor); // (dates are set in whole seconds)
        Ok(a)
    };
    photos.iter().map(read).collect()
}

/// Save `picture` for `asset` with settings of growing size, and revert. The photo is left unedited. Its original is
/// copied to `dir` before and after, and must be the same.
pub fn edit(lib: &dyn PhotoLibrary, editor: &dyn Editor, asset: &Asset, picture: &Path, dir: &Path, lines: &mut Vec<String>) -> Result<(), String> {
    let go = AtomicBool::new(false);
    let id = &asset.id;
    let original = |name: &str| {
        let to = dir.join(name);
        lib.fetch_original(id, &to, &go, &mut |_| ()).map_err(|e| e.to_string())?;
        std::fs::read(to).map_err(|e| e.to_string())
    };
    let first = original("before")?;
    let start = editor.state(id, &go).map_err(|e| e.to_string())?.revision;
    let mut on = start.clone();
    let mut went = Ok(());
    for size in [1_000, 100_000, 1_000_000].into_iter().filter(|size| *size <= editor.limit()) {
        let settings = Settings { version: "test".into(), data: (0..size).map(|i| (i % 251) as u8).collect() };
        if let Err(why) = editor.save(id, picture, &settings, &on, &go) {
            went = Err(format!("saving with {size} bytes of settings: {why}"));
            break;
        }
        let now = editor.state(id, &go).map_err(|e| e.to_string())?;
        if now.edited != Edited::Here(settings) || now.revision == on {
            went = Err(format!("what was saved with {size} bytes of settings did not come back"));
            break;
        }
        if !editor.is_ours(id) {
            went = Err("what was saved is not known to be ours".into());
            break;
        }
        on = now.revision;
        lines.push(format!("  saved and read back with {size} bytes of settings"));
    }
    let now = editor.state(id, &go).map_err(|e| e.to_string())?;
    if now.revision == start {
        return went; // nothing was saved, so there is nothing to revert
    }
    let stale = editor.revert(id, &start, &go);
    let reverted = editor.revert(id, &now.revision, &go).map_err(|e| format!("reverting: {e} (revert it there)"));
    went?;
    reverted?;
    if stale != Err(EditError::Changed) {
        return Err(format!("a change on an old state was not refused: {stale:?}"));
    }
    if editor.state(id, &go).map_err(|e| e.to_string())?.edited != Edited::No {
        return Err("still edited after reverting".into());
    }
    if editor.is_ours(id) {
        return Err("what was reverted is still said to be ours".into());
    }
    if original("after")? != first { Err("the original has changed".into()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standin::{Cloud, Shared};

    fn library() -> (Shared, Vec<Asset>) {
        let lib = Shared::default();
        lib.edit(|l| ["a.jpg", "b.RW2"].map(|name| l.add(name, name.as_bytes(), Cloud::Here)));
        let ids = lib.asset_ids().unwrap();
        let photos = lib.assets_by_id(&ids).unwrap();
        (lib, photos)
    }

    #[test]
    fn the_stand_in_does_what_a_provider_must() {
        let (lib, photos) = library();
        let mut trial = Trial::new(&lib, &lib, &|_| ());
        trial.tidy().unwrap();
        trial.facts(&photos).unwrap();
        trial.followed(&photos).unwrap();
        trial.albums(&photos).unwrap();
        lib.edit(|l| l.refuses = Some(EditError::Declined));
        trial.delete_declined(&photos[0].id);
        lib.edit(|l| l.refuses = None);
        trial.delete(&photos[0].id);
        trial.end().unwrap();

        let dir = std::env::temp_dir().join(format!("lc-trial-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let picture = dir.join("picture");
        std::fs::write(&picture, b"picture").unwrap();
        let went = edit(&lib, &lib, &photos[1], &picture, &dir, &mut Vec::new());
        let _ = std::fs::remove_dir_all(&dir);
        went.unwrap();
    }

    #[test]
    fn a_change_that_is_not_made_fails_the_trial() {
        let (lib, photos) = library();
        lib.edit(|l| l.locked = vec![photos[0].id.clone()]);
        let mut trial = Trial::new(&lib, &lib, &|_| ());
        trial.facts(&photos).unwrap();
        assert!(trial.end().is_err());
    }
}
