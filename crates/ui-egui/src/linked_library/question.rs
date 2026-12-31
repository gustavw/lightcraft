//! What a person is asked before something is lost.

use super::name;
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

/// A [`Question`] that is shown.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Asked {
    pub question: Question,
    pub ids: Vec<u64>,
    /// The library it was asked in (`Session::library_generation`).
    pub library: u64,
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
}
