//! What the window offers and refuses while a linked library is open. The engine checks its own commands
//! ([`lightcraft_engine::linked::policy`]).

use serde_json::Value;

use super::{DELETE, PUT_BACK, Question, is_open, name};
use crate::LightcraftApp;
use crate::menubar::MenuNode;

/// Whether the Info panel only shows the field `key` (its `photo.setMeta` name): the provider does not take it.
pub fn read_only(app: &LightcraftApp, key: &str) -> bool {
    is_open(app) && (!matches!(key, "caption" | "gps" | "captured") || shared_selected(app) || view_only(app))
}

/// Whether the menus offer `id`, a command of this module.
pub fn offers(app: &LightcraftApp, id: &str) -> bool {
    is_open(app) && (matches!(id, super::FETCH | super::CLEAR | super::REJECTED) || !view_only(app))
}

/// Of the menu entries `nodes`, those that do something in the open library. In an ordinary one: all.
pub fn shown_entries(app: &LightcraftApp, nodes: Vec<MenuNode>) -> Vec<MenuNode> {
    if !is_open(app) {
        return nodes;
    }
    let shown = |node| match node {
        // (Restore says where to do it; without the builds there is none to stop)
        MenuNode::Item { ref id, .. } if id != "photo.restore" && (id == "library.cancelPreviews" || check(app, id).is_err()) => None,
        MenuNode::Submenu { id, label, children } => Some(MenuNode::Submenu { id, label, children: shown_entries(app, children) }),
        node => Some(node),
    };
    nodes.into_iter().filter_map(shown).collect()
}

/// Whether the provider of the open linked library lets nothing be changed.
pub fn view_only(app: &LightcraftApp) -> bool {
    is_open(app) && app.session.linked_lets().is_some_and(|can| can.changes.is_empty() && !can.edits)
}

/// Refuse what ends in an edit at the provider when it keeps none: the work could not be saved.
pub(super) fn keeps_edits(app: &LightcraftApp) -> Result<(), String> {
    match app.session.linked_lets() {
        Some(can) if !can.edits => Err(view_only_note(app)),
        _ => Ok(()),
    }
}

fn view_only_note(app: &LightcraftApp) -> String {
    crate::i18n::tr_format!("Photos in {name} can only be looked at in this program", name = name(app))
}

/// Whether a photo that others share is among those selected: it can only be looked at.
pub(super) fn shared_selected(app: &LightcraftApp) -> bool {
    app.session.selected().iter().chain(&app.session.active()).any(|id| app.session.catalog.photo(*id).is_some_and(|p| p.local))
}

/// What is said of an album that only the provider changes.
pub fn album_note(app: &LightcraftApp) -> String {
    crate::i18n::tr_format!("Read-only: {name} decides what is in it", name = name(app))
}

/// What to do with photos that were deleted.
pub fn recover_note(app: &LightcraftApp) -> String {
    crate::i18n::tr_format!(
        "Use Recently Deleted in {name} to recover photos or delete them for good. A recovered photo comes back here too.",
        name = name(app)
    )
}

/// What the Info panel says of the fields of the selected photos.
pub fn fields_note(app: &LightcraftApp) -> String {
    if view_only(app) {
        return view_only_note(app);
    }
    let name = name(app);
    if shared_selected(app) {
        return crate::i18n::tr_format!("Shared in {name}: it can only be looked at here", name = name);
    }
    crate::i18n::tr_format!("Of the fields below, only caption, capture time and GPS can be changed in {name} from here", name = name)
}

/// What to say when command `id` changed photos at the provider and answered `answer`: how many, when there are several.
pub fn changed_text(app: &LightcraftApp, id: &str, answer: &Value) -> Option<String> {
    answer.get("sending")?;
    let n = answer["sendingPhotos"].as_u64().unwrap_or(0);
    if id == PUT_BACK {
        let albums = answer["albums"].as_u64().unwrap_or(0);
        return Some(crate::i18n::tr_format!("Earlier values put back. Photos: {n}, albums: {albums}", n = n, albums = albums));
    }
    (n > 1).then(|| crate::i18n::tr_format!("Changed in {name}. Photos: {n}", name = name(app), n = n))
}

/// What is being sent to the provider, as an activity's name; `None`: nothing. Whoever quits now loses it: at the next start
/// the provider's values win.
pub fn sending(app: &LightcraftApp) -> Option<String> {
    (app.session.linked_waiting() > 0).then(|| crate::i18n::tr_format!("Updating {name}", name = name(app)))
}

/// Refuse a program's answer, or its clicks and keys, while the question is one that only a person may answer.
pub fn for_a_person(app: &LightcraftApp) -> Result<(), String> {
    match app.ui.dialog {
        Some(crate::state::Dialog::LinkedLibrary { question: Question::Delete, .. }) => {
            Err("deleting is for a person to confirm, in the window (ui.dialog.cancel closes the question)".into())
        }
        _ => Ok(()),
    }
}

/// Tools that put keywords on photos, which don't need an original.
const PAINTS_WORDS: &[&str] = &["tool.enablePainting", "tool.keywordPainter"];

/// Window commands that are right while a linked library is open: the view, the panels, the app itself. By prefix, or whole.
const ALLOWED: &[&str] = &[
    "app.about",
    "app.artcraft",
    "app.checkForUpdates",
    "app.clearRecentLibraries",
    "app.discord",
    "app.displayProfile",
    "app.feedback",
    "app.github",
    "app.help",
    "app.language.",
    "app.newLibrary",
    "app.openLibrary",
    "app.openLogFolder",
    "app.openSamModelFolder",
    "app.quit",
    "app.recentLibraries",
    "app.reportBug",
    "app.resetShortcuts",
    "app.setShortcut",
    "app.settings",
    "app.shortcuts",
    "app.systemInfo",
    "app.website",
    "app.whatsNew",
    "brush.",
    "compare.",
    "dialog.allMetadata",
    "dialog.autoStack",
    "dialog.captureTime",
    "dialog.cull",
    "dialog.newAlbum",
    "folder.",
    "library.selectOnlyActive",
    "map.copyCoordinates",
    "map.filterBar",
    "map.find",
    "map.fit",
    "map.hoverCard",
    "map.legend",
    "map.location.select",
    "map.location.show",
    "map.locationFilter",
    "map.navigator",
    "map.navigatorWidth",
    "map.setView",
    "map.settings",
    "map.show",
    "map.state",
    "map.toolbar",
    "map.zoomIn",
    "map.zoomOut",
    "panel.",
    "photo.labelBlue",
    "photo.labelGreen",
    "photo.labelRed",
    "photo.labelYellow",
    "photo.setReference",
    "photo.showInMap",
    "linkedLibrary.",
    "section.",
    "slideshow.",
    "tool.done",
    "ui.",
    "view.",
];

/// Refuse command `id` while a linked library is open and it has no place there. The engine checks its own commands
/// ([`lightcraft_engine::linked::policy`]); the window's never reach it, and an export would write the
/// small picture that stands in for the original.
pub fn check(app: &LightcraftApp, id: &str) -> Result<(), String> {
    let allowed = || ALLOWED.iter().any(|a| if a.ends_with('.') { id.starts_with(a) } else { id == *a });
    use lightcraft_engine::linked::policy;
    if app.session.linked_only {
        // (nor another library, which may be an installed LightCraft's)
        if matches!(id, "app.openLibrary" | "app.newLibrary") || !(is_open(app) || policy::allows(id) || allowed()) {
            return Err(crate::i18n::tr(policy::LINKED_ONLY).into());
        }
    }
    if !is_open(app) || policy::allows(id) || policy::sends(id) || id == DELETE || allowed() {
        return Ok(());
    }
    if policy::develops(id) || id.starts_with("tool.") && !PAINTS_WORDS.contains(&id) {
        return keeps_edits(app); // (its original is opened first)
    }
    if matches!(id, "photo.restore" | "photo.deletePermanently") {
        return Err(recover_note(app));
    }
    Err(crate::i18n::tr_format!("Not available for photos in {name} yet. Nothing was changed.", name = name(app)))
}
