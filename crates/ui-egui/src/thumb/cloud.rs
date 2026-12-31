//! The mark of a photo whose original is only online: where the offline mark of an ordinary library's photo is.

use super::{Icon, LightcraftApp, Mark, Rect, Sense, Thumb, Tokens, clipped, offline_mark_rect, paint, register};

pub(super) fn mark(app: &LightcraftApp, ui: &mut egui::Ui, th: &Thumb, t: &Tokens, copy: Option<Rect>, stack: Option<Rect>) -> Option<Rect> {
    if !crate::linked_library::only_in_cloud(app, th.photo) {
        return None;
    }
    let m = th.surface.metrics();
    let at = offline_mark_rect(th.rect, &m, copy, stack)?;
    let p = clipped(ui, th);
    p.rect_filled(at, m.badge / 2.0, t.shade(165));
    paint(&p, Rect::from_center_size(at.center(), egui::Vec2::splat(m.badge * 0.62)), Icon::Cloud, t.photo_text);
    let id = th.photo.id;
    register(ui, th.surface.widget(Mark::Offline, id), at);
    let tip = crate::i18n::tr(crate::linked_library::IN_CLOUD);
    ui.interact(at, egui::Id::unique((th.surface, "offline-mark", id.0)), Sense::hover())
        .on_hover_text(tip)
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tip));
    Some(at)
}
