//! Apple Photos in the app: the only place that names a photo provider.

/// End here when this copy of LightCraft must not run in this account. What it would open may be an installed LightCraft's.
pub fn may_start() {
    #[cfg(target_os = "macos")]
    if let Err(why) = lightcraft_photokit::may_start() {
        eprintln!("{why}");
        std::process::exit(2);
    }
}

/// Let `app` browse Apple Photos.
#[cfg(target_os = "macos")]
pub fn register(app: &mut lightcraft_ui_egui::LightcraftApp) {
    app.session.linked.providers.push(std::sync::Arc::new(lightcraft_photokit::ApplePhotos));
    if lightcraft_photokit::is_guarded_build() {
        app.session.apple_photos = None;
        app.session.linked.only = lightcraft_photokit::is_personal_build();
    }
}
