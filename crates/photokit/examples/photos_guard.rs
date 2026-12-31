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
    use lightcraft_provider::trial::{self, Trial};
    use lightcraft_provider::{Asset, Edited, Editor, PhotoLibrary};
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
        // (written down as it goes, in case the program doesn't reach its end)
        let told = |lines: &[String]| {
            if !report.is_empty()
                && let Err(e) = std::fs::write(report, lines.join("\n") + "\n")
            {
                eprintln!("{report}: {e}");
            }
        };
        let mut trial = Trial::new(lib, organizer, &told);
        trial.note(samples.len() == 4, &format!("{} of 4 kinds of photo found", samples.len()));
        trial.tidy()?;
        trial.facts(&samples)?;
        trial.followed(&samples)?;
        trial.albums(&samples)?;
        match all.iter().find(|a| a.file_name == TO_DELETE && !a.hidden) {
            Some(photo) => {
                trial.delete_declined(&photo.id);
                trial.delete(&photo.id);
            }
            None => trial.note(false, &format!("{TO_DELETE} is not there: recover it in Photos > Recently Deleted")),
        }
        trial.end()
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
            let picture = lib.photos().picture(&asset.id, asset.width.max(asset.height)).and_then(|p| turned(&p, &dir.0));
            let went = picture.and_then(|picture| trial::edit(lib, editor, asset, &picture, &dir.0, &mut lines));
            failed |= went.is_err();
            let how = went.map_or_else(|why| format!("FAILED: {why}"), |()| "OK".into());
            lines.push(format!("{how} - {kind} {} ({:.1} s)", asset.raw_name.as_ref().unwrap_or(&asset.file_name), start.elapsed().as_secs_f32()));
        }
        let after = lib.photos().asset_count();
        failed |= before != after;
        lines.push(format!("{} of 3 kinds tried. Items before and after: {before}, {after}.", samples.len()));
        if failed { Err(lines.join("\n")) } else { Ok(lines.join("\n")) }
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
