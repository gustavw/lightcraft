//! Which photo is which asset, made from the catalog once instead of for each question.

use std::collections::HashMap;

use lightcraft_catalog::{Catalog, PhotoId};

use super::asset_of;

/// The photo of each asset.
pub(super) struct Records {
    pub(super) by_asset: HashMap<String, PhotoId>,
    /// How many photos the catalog had. With another number than now, it was changed by something that doesn't know of
    /// this, and this is made again.
    pub(super) photos: usize,
}

impl Records {
    pub(super) fn of(cat: &Catalog) -> Records {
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
