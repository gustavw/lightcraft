//! The test application (docs/apple-photos-integration.md, 10): passes the guard, or says why not.
//! `edits` also saves an edit to a few registered test photos, checks it and reverts it (section
//! 12), and `changes` changes ratings, albums and the like, puts them back, and deletes one photo
//! (section 13). The other commands read nothing but counts. Packaged by `tools/photos-test-app.sh`.
//!
//! `photos_guard REPORT check | setup [--icloud-off-confirmed] | register MANIFEST | edits | changes`

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Photos may answer on the main thread's run loop, so the work runs beside it.
    let work = std::thread::spawn(move || {
        let (path, command) = args.split_first().map_or(("", &[][..]), |(p, c)| (p.as_str(), c));
        // A panic is reported as well, after the steps that `changes` wrote down before it.
        let ran = std::panic::catch_unwind(|| mac::run(path, command)).unwrap_or_else(|why| {
            let why = why.downcast_ref::<String>().cloned().or_else(|| why.downcast_ref::<&str>().map(|s| s.to_string()));
            let steps = std::fs::read_to_string(path).unwrap_or_default();
            Err(format!("{steps}FAILED - the program stopped here: {}", why.unwrap_or_default()))
        });
        let (passed, text) = match ran {
            Ok(text) => (true, format!("PASSED\n{text}\n")),
            Err(text) if command == ["edits"] || command == ["changes"] => (false, format!("FAILED\n{text}\n")),
            Err(text) => (false, format!("REFUSED\n{text}\n")),
        };
        print!("{text}");
        if !path.is_empty()
            && let Err(e) = std::fs::write(path, text)
        {
            eprintln!("{path}: {e}");
        }
        passed
    });
    while !work.is_finished() {
        mac::turn_run_loop();
    }
    std::process::exit(i32::from(!work.join().unwrap_or(false)));
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Apple Photos is only available on macOS");
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use lightcraft_photokit::guard::Confirmed;
    use lightcraft_photokit::{Library, PhotosLibrary, Refusal};
    use lightcraft_provider::{Album, Asset, Change, EditError, Edited, Editor, Organizer, PhotoLibrary, Settings};
    use objc2_foundation::{NSDate, NSRunLoop};

    pub fn turn_run_loop() {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
        std::thread::sleep(std::time::Duration::from_millis(20)); // it returns at once with nothing to wait for
    }

    fn say(r: Refusal) -> String {
        let when = if r.before_photokit() { "Apple Photos was not contacted." } else { "Refused after asking Apple Photos." };
        format!("{r}\n{when}")
    }

    fn describe(lib: &Library<impl PhotosLibrary>) -> String {
        format!("Test library found: {} items, {} registered as test photos.", lib.photos().asset_count(), lib.setup().assets())
    }

    pub fn run(report: &str, args: &[String]) -> Result<String, String> {
        match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["check"] => lightcraft_photokit::open().map(|lib| describe(&lib)).map_err(say),
            ["setup"] => Err(say(Refusal::NotConfirmed)),
            ["setup", "--icloud-off-confirmed"] => {
                let setup = Confirmed::by_user(true).and_then(lightcraft_photokit::set_up).map_err(say)?;
                Ok(format!("The empty library is registered. Marker album: {}", setup.marker_title()))
            }
            ["register", manifest] => {
                let files = test_files(manifest).map_err(|e| format!("{manifest}: {e}"))?;
                let mut lib = lightcraft_photokit::open().map_err(say)?;
                lib.register(&files).map_err(say)?;
                Ok(describe(&lib))
            }
            ["edits"] => edits(&lightcraft_photokit::open().map_err(say)?),
            ["changes"] => changes(&lightcraft_photokit::open().map_err(say)?, report),
            _ => Err("usage: photos_guard REPORT check | setup [--icloud-off-confirmed] | register MANIFEST | edits | changes".into()),
        }
    }

    /// The photo that is deleted: a copy of another one, that the user recovers in Photos afterwards.
    const TO_DELETE: &str = "mountains-duplicate.heic";

    /// The trial of [`Organizer`]: each step is read back, and all but the deletion is put back.
    struct Trial<'a> {
        lib: &'a dyn PhotoLibrary,
        organizer: &'a dyn Organizer,
        lines: Vec<String>,
        /// Holds `lines` so far, in case the program doesn't reach its end. Empty: none.
        report: &'a str,
        failed: bool,
    }

    impl Trial<'_> {
        fn line(&mut self, line: String) {
            self.lines.push(line);
            if !self.report.is_empty()
                && let Err(e) = std::fs::write(self.report, self.lines.join("\n") + "\n")
            {
                eprintln!("{}: {e}", self.report);
            }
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
                    Ok(false) => Err("Photos accepted it, but it did not come back".into()),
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
    }

    fn the(lib: &dyn PhotoLibrary, id: &str) -> Result<Asset, String> {
        lib.assets_by_id(&[id.to_owned()])?.into_iter().next().ok_or_else(|| "the photo is gone".into())
    }

    fn changes(lib: &Library<impl PhotosLibrary>, report: &str) -> Result<String, String> {
        let organizer = lib.organizer().ok_or("no way to change anything")?;
        let ends = |a: &Asset, with: &str| a.file_name.to_lowercase().ends_with(with);
        let all = lib.photos().assets(0, 100);
        let free: Vec<&Asset> = all.iter().filter(|a| !a.hidden && a.file_name != TO_DELETE).collect();
        let kinds = [
            free.iter().find(|a| a.raw_name.is_none() && ends(a, ".jpg")),
            free.iter().find(|a| a.raw_name.is_none() && ends(a, ".rw2")),
            free.iter().find(|a| a.raw_name.is_some()),
            free.iter().find(|a| ends(a, ".heic")),
        ];
        let samples: Vec<Asset> = kinds.into_iter().flatten().map(|a| (*a).clone()).collect();
        let mut trial = Trial { lib, organizer, lines: Vec::new(), report, failed: samples.len() < 4 };
        trial.line(format!("{} of 4 kinds of photo found", samples.len()));
        tidy(&mut trial)?;
        facts(&mut trial, &samples)?;
        albums(&mut trial, &samples)?;
        delete(&mut trial, &all);
        let text = trial.lines.join("\n");
        if trial.failed { Err(text) } else { Ok(text) }
    }

    const FOLDER: &str = "LightCraft trial folder";
    const ALBUM: &str = "LightCraft trial";
    const RENAMED: &str = "LightCraft trial, renamed";

    /// Delete the albums and then the empty folders that a trial left behind when it stopped early.
    fn tidy(trial: &mut Trial) -> Result<(), String> {
        let mut left = trial.lib.albums()?;
        left.retain(|a| [FOLDER, ALBUM, RENAMED].contains(&a.title.as_str()));
        left.sort_by_key(|a| a.folder);
        for old in left {
            let gone = |lib: &dyn PhotoLibrary, _: Option<&str>| Ok(lib.albums()?.iter().all(|a| a.id != old.id));
            trial.step("left by an earlier trial, deleted", Change::DeleteAlbum { album: old.id.clone() }, gone);
        }
        Ok(())
    }

    const CAPTION: &str = "LightCraft åäö – 写真\nsecond line";
    const WORDS: [&str; 2] = ["LightCraft one", "LightCraft två"];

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

    /// Make `change` to all of `state`, and see that it did what `edit` does and nothing else.
    /// `state` is then what Photos has, so that one failure doesn't fail the steps after it.
    fn fact(trial: &mut Trial, state: &mut Vec<Asset>, what: &str, change: Change, edit: &dyn Fn(&mut Asset)) {
        let mut want = state.clone();
        for a in &mut want {
            edit(a);
            a.keywords.sort();
        }
        let lib = trial.lib;
        trial.step(what, change, |lib, _| Ok(now(lib, &want)? == want));
        match now(lib, state) {
            Ok(read) => *state = read,
            Err(why) => trial.line(format!("  could not read the photos: {why}")),
        }
    }

    /// Rating, favourite, caption and keywords, each for all of `samples` at once.
    fn facts(trial: &mut Trial, samples: &[Asset]) -> Result<(), String> {
        let ids: Vec<String> = samples.iter().map(|a| a.id.clone()).collect();
        let mut state = now(trial.lib, samples)?;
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
            fact(trial, &mut state, &what, Change::Rating { ids: ids.clone(), stars }, &|a| a.rating = stars);
        }
        for (on, what) in [(true, "favourite"), (false, "no favourite")] {
            fact(trial, &mut state, what, Change::Favourite { ids: ids.clone(), on }, &|a| a.favourite = on);
        }
        for (text, what) in [("", "no caption"), (CAPTION, "caption with other letters and two lines"), ("", "no caption again")] {
            fact(trial, &mut state, what, Change::Caption { ids: ids.clone(), text: text.into() }, &|a| a.caption = text.into());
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
            fact(trial, &mut state, what, keywords(add, remove), &|a| {
                a.keywords.retain(|w| !remove.contains(w));
                a.keywords.extend_from_slice(add);
            });
        }
        // a day apart, so that each photo must get its own
        let at: Vec<i64> = (0..ids.len() as i64).map(|n| 1_000_000_000 + n * 86_400).collect();
        let created = |a: &mut Asset| a.created = ids.iter().position(|id| *id == a.id).map(|n| at[n] as f64);
        fact(trial, &mut state, "a date of its own for each photo", Change::Created { ids: ids.clone(), at: at.clone() }, &created);
        // (the last one is what a photo without a place must get back)
        for (place, what) in
            [(Some((59.25, 18.5)), "a place"), (None, "no place"), (Some((-33.5, -70.25)), "a place south and west"), (None, "no place again")]
        {
            fact(trial, &mut state, what, Change::Location { ids: ids.clone(), place }, &|a| a.location = place);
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
                trial.step(&format!("{}: put back", was.file_name), change, |_, _| Ok(true));
            }
        }
        let same = now(trial.lib, &before)? == before;
        trial.failed |= !same;
        trial.line(format!("{} - the photos are as they were before the trial", if same { "OK" } else { "FAILED" }));
        Ok(())
    }

    fn albums(trial: &mut Trial, samples: &[Asset]) -> Result<(), String> {
        let ids: Vec<String> = samples.iter().map(|a| a.id.clone()).collect();
        let find = |lib: &dyn PhotoLibrary, id: &str| -> Result<Option<Album>, String> { Ok(lib.albums()?.into_iter().find(|a| a.id == id)) };
        let new = |title: &str, folder, parent: Option<&String>| Change::NewAlbum { title: title.into(), folder, parent: parent.cloned() };
        let made = |lib: &dyn PhotoLibrary, id: Option<&str>, parent: Option<&String>| {
            Ok(find(lib, id.ok_or("no identifier")?)?.is_some_and(|a| a.parent.as_ref() == parent))
        };
        let folder = trial.step("new folder", new(FOLDER, true, None), |lib, id| made(lib, id, None));
        let album = trial.step("new album in the folder", new(ALBUM, false, folder.as_ref()), |lib, id| made(lib, id, folder.as_ref()));
        let Some(album) = album else { return Ok(()) };
        let holds = |lib: &dyn PhotoLibrary, n: usize| Ok(lib.album_assets(&album)?.len() == n);
        let (n, one) = (ids.len(), ids.iter().take(1).cloned().collect::<Vec<_>>());
        trial.step("photos into the album", Change::AddToAlbum { album: album.clone(), ids: ids.clone() }, |lib, _| holds(lib, n));
        trial.step("the same photos again: still once each", Change::AddToAlbum { album: album.clone(), ids: ids.clone() }, |lib, _| holds(lib, n));
        trial.step(
            "one photo out of the album, and still in the library",
            Change::RemoveFromAlbum { album: album.clone(), ids: one.clone() },
            |lib, _| Ok(holds(lib, n.saturating_sub(1))? && one.iter().all(|id| the(lib, id).is_ok())),
        );
        let title = RENAMED;
        trial.step("another name for the album", Change::RenameAlbum { album: album.clone(), title: title.into() }, |lib, _| {
            Ok(find(lib, &album)?.is_some_and(|a| a.title == title))
        });
        if let Some(folder) = &folder {
            trial.step("another name for the folder", Change::RenameAlbum { album: folder.clone(), title: title.into() }, |lib, _| {
                Ok(find(lib, folder)?.is_some_and(|a| a.title == title))
            });
            let refused = trial.organizer.change(&Change::DeleteAlbum { album: folder.clone() }).is_err();
            trial.failed |= !refused;
            trial.line(format!("{} - a folder that holds an album is not deleted", if refused { "OK" } else { "FAILED" }));
        }
        let count = trial.lib.asset_ids()?.len();
        for gone in std::iter::once(&album).chain(&folder) {
            let what = if *gone == album { "album deleted (you said yes), its photos stay" } else { "empty folder deleted (you said yes)" };
            trial.step(what, Change::DeleteAlbum { album: gone.clone() }, |lib, _| Ok(find(lib, gone)?.is_none() && lib.asset_ids()?.len() == count));
        }
        Ok(())
    }

    /// Delete one photo, twice: the user says no the first time, and yes the second.
    fn delete(trial: &mut Trial, all: &[Asset]) {
        let Some(photo) = all.iter().find(|a| a.file_name == TO_DELETE && !a.hidden) else {
            trial.failed = true;
            return trial.line(format!("FAILED - {TO_DELETE} is not there: recover it in Photos > Recently Deleted"));
        };
        let change = Change::Delete { ids: vec![photo.id.clone()] };
        let start = Instant::now();
        let said = trial.organizer.change(&change);
        let there = the(trial.lib, &photo.id).is_ok();
        let time = start.elapsed().as_secs_f32();
        if said == Err(EditError::Declined) && there {
            trial.line(format!("OK - deleting: you said no, and the photo is still there ({time:.1} s)"));
        } else {
            trial.failed = true;
            trial.line(format!("FAILED - deleting, expected your no: {said:?}, still there: {there} ({time:.1} s)"));
        }
        if there {
            trial.step("deleting: you said yes, and the photo is gone", change, |lib, _| Ok(the(lib, &photo.id).is_err()));
        }
    }

    /// A folder that goes away with its files.
    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An unedited photo of each kind: a plain one, a raw and a RAW+JPEG pair.
    fn samples(lib: &Library<impl PhotosLibrary>, editor: &dyn Editor) -> Vec<(&'static str, Asset)> {
        let ends = |name: &str, with: &str| name.to_lowercase().ends_with(with);
        let kinds: [(&str, &dyn Fn(&Asset) -> bool); 3] = [
            ("JPEG", &|a| a.raw_name.is_none() && ends(&a.file_name, ".jpg")),
            ("raw", &|a| a.raw_name.is_none() && ends(&a.file_name, ".rw2")),
            ("RAW+JPEG", &|a| a.raw_name.is_some()),
        ];
        let assets = lib.photos().assets(0, 100);
        let free = |a: &&Asset| !a.hidden && editor.state(&a.id, &AtomicBool::new(false)).is_ok_and(|s| s.edited == Edited::No);
        kinds.iter().filter_map(|(kind, is)| Some((*kind, assets.iter().filter(|a| is(a)).find(free)?.clone()))).collect()
    }

    fn edits(lib: &Library<impl PhotosLibrary>) -> Result<String, String> {
        let editor = lib.editor().ok_or("no way to edit")?;
        let dir = Temp(std::env::temp_dir().join(format!("photos-guard-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).map_err(|e| e.to_string())?;
        let before = lib.photos().asset_count();
        let samples = samples(lib, editor);
        let mut lines = Vec::new();
        let mut failed = samples.len() < 3;
        for (kind, asset) in &samples {
            let start = Instant::now();
            let went = one(lib, editor, asset, &dir.0, &mut lines);
            failed |= went.is_err();
            let how = went.map_or_else(|why| format!("FAILED: {why}"), |()| "OK".into());
            lines.push(format!("{how} - {kind} {} ({:.1} s)", asset.raw_name.as_ref().unwrap_or(&asset.file_name), start.elapsed().as_secs_f32()));
        }
        let after = lib.photos().asset_count();
        failed |= before != after;
        lines.push(format!("{} of 3 kinds tried. Items before and after: {before}, {after}.", samples.len()));
        if failed { Err(lines.join("\n")) } else { Ok(lines.join("\n")) }
    }

    /// Save an upside-down picture with settings of growing size, and revert. The photo is left unedited.
    fn one(lib: &impl PhotoLibrary, editor: &dyn Editor, asset: &Asset, dir: &Path, lines: &mut Vec<String>) -> Result<(), String> {
        let go = AtomicBool::new(false);
        let id = &asset.id;
        let original = |name: &str| {
            let to = dir.join(name);
            lib.fetch_original(id, &to, &go, &mut |_| ()).map_err(|e| e.to_string())?;
            std::fs::read(to).map_err(|e| e.to_string())
        };
        let first = original("before")?;
        let picture = turned(&lib.picture(id, asset.width.max(asset.height))?, dir)?;
        let start = editor.state(id, &go).map_err(|e| e.to_string())?.revision;
        let mut on = start.clone();
        let mut went = Ok(());
        for size in [1_000, 100_000, 1_000_000] {
            let settings = Settings { version: "test".into(), data: (0..size).map(|i| (i % 251) as u8).collect() };
            if let Err(why) = editor.save(id, &picture, &settings, &on, &go) {
                went = Err(format!("saving with {size} bytes of settings: {why}"));
                break;
            }
            let now = editor.state(id, &go).map_err(|e| e.to_string())?;
            if now.edited != Edited::Here(settings) || now.revision == on {
                went = Err(format!("what was saved with {size} bytes of settings did not come back"));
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
        let reverted = editor.revert(id, &now.revision, &go).map_err(|e| format!("reverting: {e} (revert it in Photos)"));
        went?;
        reverted?;
        if stale != Err(EditError::Changed) {
            return Err(format!("a change on an old state was not refused: {stale:?}"));
        }
        if editor.state(id, &go).map_err(|e| e.to_string())?.edited != Edited::No {
            return Err("still edited after reverting".into());
        }
        if original("after")? != first { Err("the original has changed".into()) } else { Ok(()) }
    }

    /// `picture` upside down, as a JPEG file.
    fn turned(picture: &[u8], dir: &Path) -> Result<PathBuf, String> {
        let (from, to) = (dir.join("picture.tiff"), dir.join("picture.jpg"));
        std::fs::write(&from, picture).map_err(|e| e.to_string())?;
        let sips = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "jpeg", "-r", "180"]).arg(&from).arg("--out").arg(&to).output();
        match sips {
            Ok(done) if done.status.success() && to.exists() => Ok(to),
            Ok(done) => Err(format!("sips: {}", String::from_utf8_lossy(&done.stderr))),
            Err(e) => Err(format!("sips: {e}")),
        }
    }

    fn test_files(manifest: &str) -> Result<std::collections::BTreeSet<String>, String> {
        let bytes = std::fs::read(manifest).map_err(|e| e.to_string())?;
        let list: Vec<serde_json::Value> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        list.iter().map(|e| e["file"].as_str().map(str::to_owned).ok_or_else(|| "not a test set manifest".to_owned())).collect()
    }
}
