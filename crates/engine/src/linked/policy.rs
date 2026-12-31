//! Which commands run in a linked library. Everything not named here is refused, so a command
//! added later (by us or upstream) does nothing to a linked library's records until someone has looked
//! at it.
//!
//! Picks, rejects, colour labels, bursts and stacks are LightCraft's own. What the provider keeps is changed by the commands in
//! [`SENDS`], and sent to it ([`super::send`]).

use crate::cmd::find_command;
use crate::{EngineError, Result, Session};

/// Commands that change something and are still right here: the view, the selection, and LightCraft's
/// own marks: picks, rejects, colour labels, bursts and stacks.
const ALLOWED: &[&str] = &[
    "activity.cancel",
    "activity.list",
    "app.gpu",
    "app.hotPixelLimit",
    "app.memoryBudget",
    "edit.redo",
    "edit.undo",
    "filter.applyPreset",
    "filter.deletePreset",
    "filter.savePreset",
    "label.applySet",
    "library.cancelPreviews",
    "library.clearFilter",
    "library.dateHistogram",
    "library.down",
    "library.filter",
    "library.findDuplicates",
    "library.findSimilar",
    "library.folders",
    "library.groups",
    "library.holdView",
    "library.info",
    "library.next",
    "library.previous",
    "library.select",
    "library.selectAll",
    "library.selectBy",
    "library.selectNone",
    "library.shuffle",
    "library.sort",
    "library.source",
    "library.toggleFilters",
    "library.up",
    // (the window asks every few seconds, and says so when it is refused; saving what it finds stays refused)
    "metadata.pumpLocations",
    "photo.analyze",
    "photo.clearLabel",
    "photo.cycleFlag",
    "photo.decreaseFlag",
    "photo.flag",
    "photo.increaseFlag",
    "photo.label",
    "photo.moveToBurst",
    "photo.pick",
    "photo.reject",
    "photo.unflag",
    "stack.auto",
    "stack.collapseAll",
    "stack.expandAll",
    "stack.group",
    "stack.moveDown",
    "stack.moveUp",
    "stack.remove",
    "stack.setTop",
    "stack.split",
    "stack.toggle",
    "stack.ungroup",
];

/// Commands that change what the provider keeps. [`super::send`] refuses what it can't.
const SENDS: &[&str] = &[
    "album.addPhotos",
    "album.create",
    "album.delete",
    "album.removePhotos",
    "album.rename",
    "keyword.toggleFromSet",
    "keyword.toggleShortcut",
    super::journal::PUT_BACK,
    "photo.decreaseRating",
    "photo.increaseRating",
    "photo.rate",
    "photo.removeGps",
    "photo.setCaptureTime",
    "photo.setGps",
    "photo.setMeta",
];

/// Whether what command `id` changes is sent to the provider.
pub fn sends(id: &str) -> bool {
    SENDS.contains(&id)
}

/// Read-only commands that still go wrong here: they need originals on disk.
const REFUSED_READS: &[&str] = &["library.missing", "photo.fujiRecipe"];

/// Commands that develop: right for photos that are open for it ([`super::edit`]). By prefix, or whole.
const DEVELOPS: &[&str] = &[
    "beforeAfter.",
    "crop.",
    "curve.",
    "develop.",
    "geometry.",
    "history.",
    "lensBlur.",
    "mask.",
    "photo.chooseLensProfile",
    "photo.flipHorizontal",
    "photo.flipVertical",
    "photo.rotateLeft",
    "photo.rotateRight",
    "pointColor.",
    "preset.apply",
    "redeye.",
    "spot.",
];
/// Of those, what makes new photos.
const MAKES_PHOTOS: &[&str] = &["develop.merge"];

/// Whether command `id` develops: it may run when every photo it is for is open for developing.
pub fn develops(id: &str) -> bool {
    let named = |a: &&str| if a.ends_with('.') { id.starts_with(*a) } else { id == *a };
    DEVELOPS.iter().any(named) && !MAKES_PHOTOS.contains(&id)
}

/// Whether command `id` may run in a linked library.
pub fn allows(id: &str) -> bool {
    ALLOWED.contains(&id) || find_command(id).is_some_and(|c| c.read_only && !REFUSED_READS.contains(&id))
}

/// Why nothing is done with photos on disk where [`Session::linked_only`] is set.
pub const LINKED_ONLY: &str = "this program only shows photos that another program keeps";

/// Why a photo that someone else shares can't be changed.
pub const SHARED: &str = "a photo that others share can only be looked at";

/// Why a photo that is only shown can't be developed.
pub const CLOSED: &str = "its original has to be opened first (linkedLibrary.develop): what is shown is a finished picture";

/// Refuse command `id` when a linked library is open and it has no place there. Called for the
/// outermost command only: what an allowed command runs is part of it.
pub(crate) fn check(s: &Session, id: &str, params: Option<&serde_json::Value>) -> Result<()> {
    if allows(id) {
        return Ok(());
    }
    let Some(library) = super::linked(s) else {
        return if s.linked_only { Err(EngineError::Disabled(id.to_owned(), LINKED_ONLY.into())) } else { Ok(()) };
    };
    let of_photos = id.starts_with("photo.") || id.starts_with("keyword.") || matches!(id, "album.addPhotos" | "album.removePhotos");
    if sends(id) && !of_photos {
        return Ok(());
    }
    if sends(id) || develops(id) {
        let photos = s.targets(params.unwrap_or(&serde_json::Value::Null))?;
        if photos.iter().any(|id| s.catalog.photo(*id).is_some_and(|p| p.local)) {
            return Err(EngineError::Disabled(id.to_owned(), SHARED.into()));
        }
        if sends(id) {
            return Ok(());
        }
        let open = |id: &lightcraft_catalog::PhotoId| s.catalog.photo(*id).is_some_and(|p| super::edit::is_open(p));
        // (the active photo as well: some of these act on it whatever is selected)
        if photos.iter().chain(&s.active()).all(open) {
            return Ok(());
        }
        return Err(EngineError::Disabled(id.to_owned(), CLOSED.into()));
    }
    Err(EngineError::Disabled(id.to_owned(), format!("not available for photos in {} yet (nothing was changed)", super::name_of(library))))
}
