//! The Phase 1 test application (docs/apple-photos-integration.md, 10): passes the guard, or says
//! why not, and reads nothing but counts. Packaged by `tools/photos-test-app.sh`.
//!
//! `photos_guard REPORT check | setup [--icloud-off-confirmed] | register MANIFEST`

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Photos may answer on the main thread's run loop, so the work runs beside it.
    let work = std::thread::spawn(move || {
        let (path, command) = args.split_first().map_or(("", &[][..]), |(p, c)| (p.as_str(), c));
        let (passed, text) = match mac::run(command) {
            Ok(text) => (true, format!("PASSED\n{text}\n")),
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
    use lightcraft_photokit::guard::Confirmed;
    use lightcraft_photokit::{Library, PhotosLibrary, Refusal};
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

    pub fn run(args: &[String]) -> Result<String, String> {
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
            _ => Err("usage: photos_guard REPORT check | setup [--icloud-off-confirmed] | register MANIFEST".into()),
        }
    }

    fn test_files(manifest: &str) -> Result<std::collections::BTreeSet<String>, String> {
        let bytes = std::fs::read(manifest).map_err(|e| e.to_string())?;
        let list: Vec<serde_json::Value> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        list.iter().map(|e| e["file"].as_str().map(str::to_owned).ok_or_else(|| "not a test set manifest".to_owned())).collect()
    }
}
