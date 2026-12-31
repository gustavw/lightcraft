//! Which linked library is open, and whose photos it shows. The rest of [`super`] builds on this.

use lightcraft_catalog::AlbumId;
use lightcraft_engine::linked::{linked, name_of};

use crate::LightcraftApp;

/// Identifier and name of each provider that can be used in this program.
pub fn providers(app: &LightcraftApp) -> &[(String, String)] {
    let usable = || app.session.linked.providers.iter().filter(|p| p.available().is_ok()).map(|p| p.info()).map(|i| (i.id, i.name)).collect();
    app.linked_library.usable.get_or_init(usable)
}

/// What is known of the open library, once [`tick`] has seen it.
fn seen(app: &LightcraftApp) -> Option<&Option<String>> {
    app.linked_library.library.as_ref().filter(|(library, _)| *library == app.session.library_generation()).map(|(_, name)| name)
}

/// Whether a linked library is open.
pub fn is_open(app: &LightcraftApp) -> bool {
    // (asked every frame: the answer is kept until another library opens)
    seen(app).map_or_else(|| linked(&app.session).is_some(), Option::is_some)
}

/// Whether only the provider changes the album or folder.
pub fn read_only_album(app: &LightcraftApp, id: AlbumId) -> bool {
    is_open(app) && app.linked_library.read_only.contains(&id)
}

/// What to call the provider of the open linked library.
pub fn name(app: &LightcraftApp) -> String {
    seen(app).cloned().flatten().or_else(|| linked(&app.session).map(name_of)).unwrap_or_default()
}
