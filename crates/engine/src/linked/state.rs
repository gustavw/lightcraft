//! What a linked library keeps beside its catalog, in [`STATE_FILE`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::STATE_FILE;
use super::provider::Info;
use crate::{EngineError, Result};

const VERSION: u32 = 1;

/// [`STATE_FILE`]. Losing it costs a full listing, and that photos being developed can be saved only
/// by replacing what is there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    version: u32,
    /// The provider ([`Info::id`]) and what people call it; empty: not noted yet.
    pub provider: String,
    pub name: String,
    /// How far the catalog has followed the provider ([`super::provider::PhotoLibrary::change_token`]);
    /// empty: list everything.
    pub token: Vec<u8>,
    /// The catalog's album for each of the provider's.
    pub(super) albums: BTreeMap<String, u64>,
    /// Those of the catalog's albums that only the provider changes.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) read_only: BTreeSet<u64>,
    /// The most bytes fetched originals may take; `None`: the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub originals_limit: Option<u64>,
    /// Changes made here were not all answered or read back: everything must be listed again ([`super::send`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) waiting: bool,
    /// The time zone the capture times were read in: the provider gives moments, the catalog has what a clock shows.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) zone: String,
    /// By asset, the photos that are open for developing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) open: BTreeMap<String, Open>,
    /// By asset, the edits of hidden photos that are not saved ([`super::hidden`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) hidden: BTreeMap<String, Hidden>,
}

impl State {
    /// The state of the library at `dir`; none, damaged or of another version: a new one.
    pub fn load(dir: &Path) -> State {
        std::fs::read(dir.join(STATE_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .filter(|s: &State| s.version == VERSION)
            .unwrap_or(State { version: VERSION, ..State::default() })
    }

    /// Note whose photos the library at `dir` shows.
    pub fn note(dir: &Path, info: &Info) -> Result<State> {
        let mut state = State { provider: info.id.clone(), name: info.name.clone(), ..Self::load(dir) };
        if std::mem::take(&mut state.waiting) || state.zone != super::zone_name() {
            state.token.clear(); // kept so until the listing is through
        }
        state.save(dir)?;
        Ok(state)
    }

    /// Whether the capture times in the catalog are by the clock of this computer as it is now.
    pub(super) fn times_are_right(&self) -> bool {
        self.zone == super::zone_name()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let part = dir.join(format!("{STATE_FILE}.part"));
        let write = || -> std::io::Result<()> {
            std::fs::write(&part, serde_json::to_vec(self)?)?;
            std::fs::rename(&part, dir.join(STATE_FILE))
        };
        write().map_err(|e| EngineError::Other(format!("{STATE_FILE}: {e}")))
    }
}

/// All that is kept of a hidden photo whose edit is not saved ([`State::hidden`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hidden {
    /// Its settings, as they are kept with an edit.
    pub(super) settings: String,
    /// The provider's revision that they build on.
    pub(super) revision: String,
    /// The original, until the edit has been tried to be saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) original: Option<std::path::PathBuf>,
}

/// What is known of an open photo besides its record ([`State::open`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// The provider's revision that the settings build on.
    pub(super) revision: String,
    /// That revision is an edit by something else, which saving would replace.
    pub(super) elsewhere: bool,
    /// The settings as they were last saved or read; empty: never.
    pub(super) saved: String,
    /// What the record says of the provider's picture while the photo is shown.
    pub(super) content: String,
    pub(super) size: (u32, u32),
    /// What [`Self::content`] was when a save or a revert was asked for: as long as it is the same, the provider has not
    /// said yet what it shows now.
    #[serde(skip)]
    pub(super) before: Option<String>,
    /// The settings when that was asked for.
    #[serde(skip)]
    pub(super) asked_with: Option<String>,
}
