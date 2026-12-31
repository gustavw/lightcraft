//! What a person is asked before something is lost.

use serde_json::{Value, json};

use super::{CLOSE, PUT_BACK, REVERT, SAVE, name};
use crate::LightcraftApp;

/// A choice that is the user's to make before something is lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Question {
    /// Saving would replace an edit made by something else.
    Replace,
    /// Reverting removes the edit at the provider.
    Revert,
    /// Closing loses settings that are not saved.
    Discard,
    /// The photos go from their provider. Only a person can say yes.
    Delete,
    /// Which earlier values go back. `ids` are the changes chosen.
    PutBack,
}

impl Question {
    pub fn title(self) -> &'static str {
        match self {
            Self::Replace => "Replace the Other Edit?",
            Self::Revert => "Revert to Original?",
            Self::Discard => "Close Without Saving?",
            Self::Delete => "Delete Photos?",
            Self::PutBack => "Put Back Earlier Values",
        }
    }
    pub fn yes(self) -> &'static str {
        match self {
            Self::Replace => "Replace",
            Self::Revert => "Revert",
            Self::Discard => "Close Without Saving",
            Self::Delete => "Delete",
            Self::PutBack => "Put Back",
        }
    }
    pub fn text(self, app: &LightcraftApp, photos: usize) -> String {
        let name = name(app);
        match self {
            Self::Replace => {
                crate::i18n::tr_format!("{name} has edits that LightCraft didn't make. Saving replaces them. Photos: {n}", name = name, n = photos)
            }
            Self::Revert => {
                crate::i18n::tr_format!("The edits are removed in {name} and here, and the originals are shown. Photos: {n}", name = name, n = photos)
            }
            Self::PutBack => crate::i18n::tr_format!(
                "Choose the changes to take back in {name}, also from before a restart. What has been changed again since stays as it is.",
                name = name
            ),
            Self::Discard => crate::i18n::tr_format!("Edits not saved to {name} are lost. Photos: {n}", name = name, n = photos),
            Self::Delete => crate::i18n::tr_format!(
                "They are deleted in {name}, and leave every album. To only take them out of an album, use Remove from Album. Photos: {n}",
                name = name,
                n = photos
            ),
        }
    }
    /// The dialog's body.
    pub fn body(self, app: &LightcraftApp, ui: &mut egui::Ui, ids: &mut Vec<u64>) {
        ui.label(self.text(app, ids.len()));
        #[cfg(not(target_arch = "wasm32"))]
        if self == Self::PutBack {
            super::commands::earlier_rows(app, ui, ids);
        }
    }
    /// Do it, for photos `ids` of the library it was asked in.
    pub fn answer(self, app: &mut LightcraftApp, ids: &[u64], library: u64) -> Result<Value, String> {
        if library != app.session.library_generation() {
            return Ok(Value::Null); // another one opened meanwhile: the question was not about its photos
        }
        match self {
            Self::Replace => app.run(SAVE, json!({"ids": ids, "replace": true})),
            Self::Revert => app.run(REVERT, json!({"ids": ids, "confirmed": true})),
            Self::Discard => app.run(CLOSE, json!({"ids": ids, "discard": true})),
            // (no command does this: a program can only have the question asked)
            Self::Delete => super::commands::delete_now(app, ids),
            Self::PutBack if ids.is_empty() => Err(crate::i18n::tr("Choose at least one change").into()),
            Self::PutBack => app.run(PUT_BACK, json!({"ids": ids})),
        }
    }
}
