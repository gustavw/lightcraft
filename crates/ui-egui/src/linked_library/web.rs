//! In the browser there are no linked libraries.

use lightcraft_catalog::{AlbumId, Photo, PhotoId};
use serde_json::Value;

use super::Question;
use crate::LightcraftApp;

const NONE: &str = "linked libraries are not available in the browser";

#[derive(Default)]
pub struct State;

pub fn run(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if id == crate::find_similar::DUPLICATES {
        return Some(crate::find_similar::duplicates(app, p));
    }
    id.starts_with("linkedLibrary.").then(|| Err(NONE.into()))
}
pub fn tick(_: &mut LightcraftApp, _: &egui::Context) {}
pub fn providers(_: &LightcraftApp) -> &[(String, String)] {
    &[]
}
pub fn name(_: &LightcraftApp) -> String {
    String::new()
}
pub fn before_quitting(_: &mut LightcraftApp) -> Option<String> {
    None
}
pub fn may_leave(_: &LightcraftApp) -> Result<(), String> {
    Ok(())
}
pub fn is_open(_: &LightcraftApp) -> bool {
    false
}
pub fn read_only_album(_: &LightcraftApp, _: AlbumId) -> bool {
    false
}
pub fn only_in_cloud(_: &LightcraftApp, _: &Photo) -> bool {
    false
}
pub fn original_note(_: &LightcraftApp, _: &Photo) -> Option<String> {
    None
}
pub fn thumb_size(_: &mut LightcraftApp, _: PhotoId, size: usize, _: u32) -> Option<usize> {
    Some(size)
}
impl Question {
    pub fn body(self, app: &LightcraftApp, ui: &mut egui::Ui, ids: &mut Vec<u64>) {
        ui.label(self.text(app, ids.len()));
    }
    pub fn answer(self, _: &mut LightcraftApp, _: &[u64], _: u64) -> Result<Value, String> {
        Err(NONE.into())
    }
}
