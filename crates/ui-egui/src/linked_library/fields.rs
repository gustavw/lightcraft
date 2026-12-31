//! What the Info panel shows of a photo in a linked library besides its fields, and a field that can't be changed.

use craft::theme::TypeRole;
use craft::ui::runtime::env::Env;
use lightcraft_catalog::Photo;

use super::{KEPT_HERE, fields_note, is_open, name, original_note};
use crate::LightcraftApp;
use crate::theme::Tokens;

/// Where the original is, and what can be changed; nothing in an ordinary library.
pub fn info_notes(app: &mut LightcraftApp, ui: &mut egui::Ui, photo: &Photo) {
    let Some(text) = original_note(app, photo) else { return };
    let (t, body) = (Tokens::get(ui.ctx()), Tokens::role(ui, TypeRole::Body));
    ui.label(egui::RichText::new(text).font(body.clone()).color(t.text_label));
    ui.label(egui::RichText::new(crate::i18n::tr(KEPT_HERE)).font(body.clone()).color(t.text_dim));
    ui.label(egui::RichText::new(fields_note(app)).font(body).color(t.text_dim));
    // (camera and lens are in the original only)
    if photo.meta.camera.is_empty() && !photo.is_video() {
        button(app, ui, "linkedFetch", "Read Camera and Lens", super::FETCH);
    }
    ui.add_space(Env::of(ui).tokens.space.gap.stack);
}

/// The value of a field that can't be changed here; it can be selected and copied.
pub fn shown_only(ui: &mut egui::Ui, value: &str) {
    let text = egui::RichText::new(if value.is_empty() { "—" } else { value }).font(Tokens::role(ui, TypeRole::Body));
    ui.add(egui::Label::new(text.color(Tokens::get(ui.ctx()).text)).wrap().selectable(true));
    ui.add_space(Env::of(ui).tokens.space.gap.section);
}

/// In Settings: the copies of originals, which are kept within a limit without anybody's help.
pub fn originals_setting(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if !is_open(app) {
        return;
    }
    let (t, body) = (Tokens::get(ui.ctx()), Tokens::role(ui, TypeRole::Body));
    let text = crate::i18n::tr_format!("Originals from {name} are kept for a while, so that they needn't be fetched again.", name = name(app));
    ui.label(egui::RichText::new(text).font(body).color(t.text_dim));
    button(app, ui, "linkedClear", "Clear Fetched Originals", super::CLEAR);
}

fn button(app: &mut LightcraftApp, ui: &mut egui::Ui, id: &str, label: &str, command: &str) {
    if crate::widgets::text_button(ui, id, crate::i18n::tr(label), false).clicked()
        && let Err(why) = app.run(command, serde_json::json!({}))
    {
        app.toast_error_now(why);
    }
}

impl crate::text_field::TextField<'_> {
    /// As `show_control_rows`, and greyed unless `can`.
    pub(crate) fn show_control_rows_if(self, can: bool, ui: &mut egui::Ui) -> crate::text_field::TextFieldResponse {
        ui.add_enabled_ui(can, |ui| self.show_control_rows(ui)).inner
    }
}
