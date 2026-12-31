//! The photo menu in a linked library.

use super::{LightcraftApp, PhotoId, Row, context_menu_delete, context_menu_stack_and_edits, divider, json};

/// What comes after the albums. The files are not ours: there is nothing to rename, move, reload or export.
pub(super) fn rest_of_context_menu(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    context_menu_stack_and_edits(app, ui, id);
    if Row::new(crate::i18n::tr("Show in Map")).show(ui) {
        let _ = app.run("photo.showInMap", json!({"id": id.0}));
    }
    divider(ui);
    if crate::menubar::selection_deleted(app) {
        Row::new(&crate::linked_library::recover_note(app)).enabled(false).show(ui);
    } else {
        context_menu_delete(app, ui);
    }
}
