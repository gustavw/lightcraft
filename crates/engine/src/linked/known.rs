//! What the session knows of the open linked library: its state file ([`State`]) and which photo is which asset.
//!
//! The rest of [`super`] asks here instead of reading the file or going through the catalog, so that what one asset
//! costs doesn't grow with the library. Only [`Session::change_linked_state`] writes the file of an open library.

use std::borrow::Cow;
use std::collections::HashMap;

use lightcraft_catalog::{Catalog, PhotoId};

use super::provider::Info;
use super::send::Outbox;
use super::sync::State;
use super::{asset_of, linked};
use crate::{EngineError, Result, Session};

/// What a [`Session`] keeps for the open linked library.
#[derive(Default)]
pub struct Linked {
    known: Option<Known>,
    /// What was changed here and waits for the provider.
    pub(super) outbox: Outbox,
    /// Pictures measured for Assisted Culling before the command runs, by the key of their content.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) scores: HashMap<String, super::cull::Score>,
}

struct Known {
    /// The library ([`Session::library_generation`]) it is about.
    library: u64,
    state: State,
    records: Option<Records>,
}

/// The photo of each asset.
pub(super) struct Records {
    by_asset: HashMap<String, PhotoId>,
    /// How many photos the catalog had. With another number than now, it was changed by something that doesn't know of
    /// this, and this is made again.
    photos: usize,
}

impl Records {
    fn of(cat: &Catalog) -> Records {
        let by_asset = cat.photos().filter(|p| p.copy_of.is_none()).filter_map(|p| Some((asset_of(p)?, p.id))).collect();
        Records { by_asset, photos: cat.len() }
    }
}

impl std::ops::Deref for Records {
    type Target = HashMap<String, PhotoId>;
    fn deref(&self) -> &Self::Target {
        &self.by_asset
    }
}

impl std::ops::DerefMut for Records {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.by_asset
    }
}

impl Session {
    /// Begin to follow the open linked library, which shows the photos of the provider `info`. How far the catalog has
    /// followed it ([`State::token`]).
    pub fn follow_linked(&mut self, info: &Info) -> Result<Vec<u8>> {
        let state = State::note(linked(self).ok_or_else(none_open)?, info)?;
        let token = state.token.clone();
        self.linked.known = Some(Known { library: self.library_generation(), state, records: None });
        Ok(token)
    }

    fn known(&self) -> Option<&Known> {
        self.linked.known.as_ref().filter(|k| k.library == self.library_generation())
    }

    /// The state of the open linked library; an empty one when none is open.
    pub(super) fn linked_state(&self) -> Cow<'_, State> {
        match self.known() {
            Some(known) => Cow::Borrowed(&known.state),
            None => Cow::Owned(linked(self).map(State::load).unwrap_or_default()),
        }
    }

    /// Change the state of the open linked library, and save it when that made a difference. After an error it is as it was.
    pub(super) fn change_linked_state<T>(&mut self, change: impl FnOnce(&mut State) -> T) -> Result<T> {
        let library = linked(self).ok_or_else(none_open)?;
        let old = self.linked_state();
        let mut state = old.clone().into_owned();
        let answer = change(&mut state);
        if state != *old {
            state.save(library)?;
            let generation = self.library_generation();
            match &mut self.linked.known {
                Some(known) if known.library == generation => known.state = state,
                known => *known = Some(Known { library: generation, state, records: None }),
            }
        }
        Ok(answer)
    }

    /// The most bytes fetched originals may take. `None`: the default.
    pub fn linked_originals_limit(&self) -> Option<u64> {
        self.linked_state().originals_limit
    }

    pub fn set_linked_originals_limit(&mut self, limit: Option<u64>) -> Result<()> {
        self.change_linked_state(|state| state.originals_limit = limit)
    }

    /// The photo of each asset, to change along with the catalog: hand it back with [`Self::keep_linked_records`].
    /// One that isn't handed back, after an error, is made again.
    pub(super) fn take_linked_records(&mut self) -> Records {
        let generation = self.library_generation();
        let known = self.linked.known.as_mut().filter(|k| k.library == generation);
        let records = known.and_then(|k| k.records.take()).filter(|r| r.photos == self.catalog.len());
        records.unwrap_or_else(|| Records::of(&self.catalog))
    }

    pub(super) fn keep_linked_records(&mut self, mut records: Records) {
        records.photos = self.catalog.len();
        if self.known().is_none() {
            let state = self.linked_state().into_owned();
            self.linked.known = Some(Known { library: self.library_generation(), state, records: None });
        }
        if let Some(known) = &mut self.linked.known {
            known.records = Some(records);
        }
    }

    /// The photo of `asset`.
    pub fn linked_photo(&mut self, asset: &str) -> Option<PhotoId> {
        let records = self.take_linked_records();
        let found = records.get(asset).copied();
        self.keep_linked_records(records);
        found
    }
}

pub(super) fn none_open() -> EngineError {
    EngineError::Other("no linked library is open".into())
}
