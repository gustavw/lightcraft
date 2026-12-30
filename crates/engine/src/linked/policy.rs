//! Which commands run in a linked library. Everything not named here is refused, so a command
//! added later (by us or upstream) does nothing to a linked library's records until someone has looked
//! at it.
//!
//! This is the read-only stage: looking, finding, choosing, and the marks only LightCraft keeps.

use crate::cmd::find_command;
use crate::{EngineError, Result, Session};

/// Commands that change something and are still right here: the view, the selection, and picks,
/// rejects and colour labels.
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
    "photo.clearLabel",
    "photo.cycleFlag",
    "photo.decreaseFlag",
    "photo.flag",
    "photo.increaseFlag",
    "photo.label",
    "photo.pick",
    "photo.reject",
    "photo.unflag",
];

/// Read-only commands that still go wrong here: they need originals on disk.
const REFUSED_READS: &[&str] = &["library.missing", "photo.fujiRecipe"];

/// Whether command `id` may run in a linked library.
pub fn allows(id: &str) -> bool {
    ALLOWED.contains(&id) || find_command(id).is_some_and(|c| c.read_only && !REFUSED_READS.contains(&id))
}

/// Refuse command `id` when a linked library is open and it has no place there. Called for the
/// outermost command only: what an allowed command runs is part of it.
pub(crate) fn check(s: &Session, id: &str) -> Result<()> {
    if allows(id) {
        return Ok(());
    }
    let Some(library) = super::linked(s) else { return Ok(()) };
    Err(EngineError::Disabled(id.to_owned(), format!("not available for photos in {} yet (nothing was changed)", super::name_of(library))))
}
