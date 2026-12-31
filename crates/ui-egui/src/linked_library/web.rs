//! In the browser there are no linked libraries.

use lightcraft_catalog::{AlbumId, Photo, PhotoId};
use serde_json::Value;

use crate::LightcraftApp;

#[derive(Default)]
pub struct State;

pub fn run(_: &mut LightcraftApp, id: &str, _: &Value) -> Option<Result<Value, String>> {
    id.starts_with("linkedLibrary.").then(|| Err("linked libraries are not available in the browser".into()))
}
pub fn tick(_: &mut LightcraftApp, _: &egui::Context) {}
pub fn providers(_: &LightcraftApp) -> &[(String, String)] {
    &[]
}
pub fn name(_: &LightcraftApp) -> String {
    String::new()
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
pub fn waits_for_picture(_: &mut LightcraftApp, _: PhotoId) -> bool {
    false
}
pub(super) fn delete_now(_: &mut LightcraftApp, _: &[u64]) -> Result<Value, String> {
    Ok(Value::Null)
}
pub(super) fn earlier_rows(_: &LightcraftApp, _: &mut egui::Ui, _: &mut Vec<u64>) {}
