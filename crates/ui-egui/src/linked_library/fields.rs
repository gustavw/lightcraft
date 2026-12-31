//! What the Info panel shows of a photo in a linked library besides its fields, and a field that can't be changed.

use craft::theme::TypeRole;
use craft::ui::runtime::env::Env;
use lightcraft_catalog::Photo;

use super::{KEPT_HERE, fields_note, original_note};
use crate::LightcraftApp;
use crate::theme::Tokens;

/// Where the original is, and what can be changed; nothing in an ordinary library.
pub fn info_notes(app: &LightcraftApp, ui: &mut egui::Ui, photo: &Photo) {
    let Some(text) = original_note(app, photo) else { return };
    let (t, body) = (Tokens::get(ui.ctx()), Tokens::role(ui, TypeRole::Body));
    ui.label(egui::RichText::new(text).font(body.clone()).color(t.text_label));
    ui.label(egui::RichText::new(crate::i18n::tr(KEPT_HERE)).font(body.clone()).color(t.text_dim));
    ui.label(egui::RichText::new(fields_note(app)).font(body).color(t.text_dim));
    ui.add_space(Env::of(ui).tokens.space.gap.stack);
}

/// The value of a field that can't be changed here; it can be selected and copied.
pub fn shown_only(ui: &mut egui::Ui, value: &str) {
    let text = egui::RichText::new(if value.is_empty() { "—" } else { value }).font(Tokens::role(ui, TypeRole::Body));
    ui.add(egui::Label::new(text.color(Tokens::get(ui.ctx()).text)).wrap().selectable(true));
    ui.add_space(Env::of(ui).tokens.space.gap.section);
}
