//! The commands of linked libraries, and where the menus have them.

use lightcraft_engine::cmd::always;
use serde_json::{Value, json};

use super::rules::{check, view_only};
use super::{CLEAR, CLOSE, DEVELOP, EARLIER, FAVOURITE, FETCH, OPEN, REJECTED, REVERT, SAVE, is_open, name, providers};
use crate::LightcraftApp;
use crate::find_similar::DUPLICATES;
use crate::menubar::MenuNode;
use crate::menus::UiCommand;

/// The commands. Their menu is empty here, since [`menu`] places those that have one.
pub const COMMANDS: &[UiCommand] = &[
    // {provider?}: open the linked library of a provider; File ▸ Browse Another Photo Library lists them
    (OPEN, "Browse Another Photo Library", None, ""),
    // {ids?}: copy the selected photos' originals from the linked library's provider, to read their metadata
    (FETCH, "Fetch Originals", None, ""),
    // {ids?}: fetch originals and open the photos for developing; LightCraft's saved settings come back
    (DEVELOP, "Develop Original", None, ""),
    // {ids?, replace?}: save the edits of open photos to the provider; asks before replacing another program's edit
    (SAVE, "Save Edit to Photo Library", None, ""),
    // {ids?, confirmed?}: remove the edits at the provider; asks first unless `confirmed`
    (REVERT, "Revert to Original…", None, ""),
    // {ids?, discard?}: show the provider's picture again; asks before losing unsaved settings
    (CLOSE, "Close Original", None, ""),
    // {ids?, on?}: mark photos as favourites at the provider; without `on`, off when all of them are
    (FAVOURITE, "Favorite", None, ""),
    // {limit?}: delete the copies; with `limit`, only bring them within that many bytes, now and from here on
    (CLEAR, "Clear Fetched Originals", None, ""),
    // {}: choose changes whose earlier values to put back at the provider
    (EARLIER, "Put Back Earlier Values…", None, ""),
    // {}: show the rejected photos of the linked library and select them, to look through before they are deleted
    (REJECTED, "Review Rejected Photos", None, ""),
];

/// The File submenu that lists the providers.
const PROVIDERS: &str = "Browse Another Photo Library";

/// Menu `title` of the menu bar: `items`, with what is ours, and in a linked library without what does nothing there.
pub fn menu(app: &LightcraftApp, title: &str, mut items: Vec<MenuNode>) -> Vec<MenuNode> {
    match title {
        "File" => {
            place(&mut items, "library.compact", vec![entry(DUPLICATES, "Find Likely Duplicates", always(&app.session).is_ok())]);
            let mut ours = browse(app);
            ours.extend(own(app, EARLIER));
            place(&mut items, "@Open Recent Library", ours);
        }
        "Photo" => {
            let mut ours = own(app, REVERT);
            ours.extend(own(app, FAVOURITE));
            place(&mut items, "@Edit In", ours);
            place(&mut items, "photo.rotateLeft", own(app, REJECTED).into_iter().chain([MenuNode::Separator]).collect());
        }
        _ => {}
    }
    if is_open(app) { shown(app, items) } else { items }
}

fn entry(id: &str, label: &str, enabled: bool) -> MenuNode {
    MenuNode::Item { id: id.into(), params: Value::Null, label: label.into(), shortcut: None, enabled, checked: None }
}

/// The entry of our command `id`, where the open library has it.
fn own(app: &LightcraftApp, id: &str) -> Vec<MenuNode> {
    let offered = is_open(app) && (id == REJECTED || !view_only(app));
    COMMANDS.iter().filter(|c| offered && c.0 == id).map(|c| entry(c.0, c.1, crate::menus::ui_enabled(app, id))).collect()
}

/// The submenu of the providers, when this program has any.
fn browse(app: &LightcraftApp) -> Vec<MenuNode> {
    let enabled = crate::panels::settings::can_switch_library(app).is_ok();
    let open = is_open(app).then(|| name(app));
    let provider = |(id, name): &(String, String)| MenuNode::Item {
        id: OPEN.into(),
        params: json!({"provider": id}),
        label: name.clone(),
        shortcut: None,
        enabled,
        checked: Some(open.as_ref() == Some(name)),
    };
    let children: Vec<_> = providers(app).iter().map(provider).collect();
    if children.is_empty() { Vec::new() } else { vec![MenuNode::Submenu { id: None, label: PROVIDERS.into(), children }] }
}

/// Put `ours` before the entry `at` (`@`: a submenu of that name), or last when it isn't there.
fn place(items: &mut Vec<MenuNode>, at: &str, ours: Vec<MenuNode>) {
    let is = |n: &MenuNode| match n {
        MenuNode::Item { id, .. } => id == at,
        MenuNode::Submenu { label, .. } => at.strip_prefix('@') == Some(label),
        MenuNode::Separator => false,
    };
    let at = items.iter().position(is).unwrap_or(items.len());
    items.splice(at..at, ours);
}

/// Of `nodes`, those that do something in the open linked library.
fn shown(app: &LightcraftApp, nodes: Vec<MenuNode>) -> Vec<MenuNode> {
    let shown = |node| match node {
        // (Restore says where to do it; without the builds there is none to stop)
        MenuNode::Item { ref id, .. } if id != "photo.restore" && (id == "library.cancelPreviews" || check(app, id).is_err()) => None,
        MenuNode::Submenu { id, label, children } => Some(MenuNode::Submenu { id, label, children: shown(app, children) }),
        node => Some(node),
    };
    nodes.into_iter().filter_map(shown).collect()
}
