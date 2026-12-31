//! Albums and folders, the shared and the smart ones too.

use lightcraft_provider::Album;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_photos::{
    PHAsset, PHAssetCollection, PHAssetCollectionSubtype, PHAssetCollectionType, PHCollection, PHCollectionEditOperation, PHCollectionList,
    PHFetchResult,
};

use super::{each, local_id};

/// Most albums and folders listed.
pub(super) const MAX_ALBUMS: usize = 100_000;
/// Deepest folder nesting followed.
pub(super) const MAX_FOLDER_DEPTH: usize = 64;

pub(super) fn list_albums(result: &PHFetchResult<PHCollection>, parent: Option<&str>, depth: usize, out: &mut Vec<Album>) {
    for item in each(result, 0, MAX_ALBUMS) {
        if out.len() >= MAX_ALBUMS || depth > MAX_FOLDER_DEPTH {
            return;
        }
        // SAFETY: `localizedTitle` takes no arguments and returns an optional NSString.
        let title = unsafe { item.localizedTitle() }.map(|t| t.to_string()).unwrap_or_default();
        let id = local_id(&item);
        let object: &AnyObject = &item;
        let folder = object.downcast_ref::<PHCollectionList>();
        let may = [PHCollectionEditOperation::AddContent, PHCollectionEditOperation::Rename];
        // SAFETY: takes an integer enum and returns a bool.
        let read_only = !may.iter().any(|what| unsafe { item.canPerformEditOperation(*what) });
        out.push(Album { id: id.clone(), title, folder: folder.is_some(), parent: parent.map(str::to_owned), read_only });
        if let Some(folder) = folder {
            // SAFETY: a class method taking a collection list and optional options.
            let children = unsafe { PHCollection::fetchCollectionsInCollectionList_options(folder, None) };
            list_albums(&children, Some(&id), depth + 1, out);
        }
    }
}

/// The folders that hold the albums below; they are not in Photos under these identifiers.
pub(super) const SHARED: (&str, &str) = ("lightcraft-shared-albums", "Shared Albums");
pub(super) const SMART: (&str, &str) = ("lightcraft-smart-albums", "Smart Albums");

pub(super) fn shared_albums() -> Vec<Retained<PHAssetCollection>> {
    // SAFETY: a class method taking declared enum values and optional options.
    let found = unsafe {
        PHAssetCollection::fetchAssetCollectionsWithType_subtype_options(
            PHAssetCollectionType::Album,
            PHAssetCollectionSubtype::AlbumCloudShared,
            None,
        )
    };
    each(&found, 0, MAX_ALBUMS)
}

/// The smart albums of the kinds that PhotoKit documents, but not all photos in another order (user library, recently
/// added), the favourites, which have an album already, those that could not be uploaded, nor the hidden ones. A kind
/// not known here may hold deleted or hidden photos, and is left out.
pub(super) fn smart_albums() -> Vec<Retained<PHAssetCollection>> {
    use PHAssetCollectionSubtype as Kind;
    let not = [
        Kind::SmartAlbumFavorites,
        Kind::SmartAlbumAllHidden,
        Kind::SmartAlbumRecentlyAdded,
        Kind::SmartAlbumUserLibrary,
        Kind::SmartAlbumUnableToUpload,
    ];
    // SAFETY: a class method taking declared enum values and optional options.
    let found = unsafe { PHAssetCollection::fetchAssetCollectionsWithType_subtype_options(PHAssetCollectionType::SmartAlbum, Kind::Any, None) };
    let mut found = each(&found, 0, MAX_ALBUMS);
    found.retain(|album| {
        // SAFETY: a getter without arguments returning an integer enum.
        let kind = unsafe { album.assetCollectionSubtype() };
        (Kind::SmartAlbumGeneric.0..=Kind::SmartAlbumScreenRecordings.0).contains(&kind.0) && !not.contains(&kind)
    });
    found
}

/// Without options, hidden assets are left out.
pub(super) fn assets_in(album: &PHAssetCollection) -> Vec<String> {
    // SAFETY: a class method taking a collection and optional options.
    let assets = unsafe { PHAsset::fetchAssetsInAssetCollection_options(album, None) };
    each(&assets, 0, usize::MAX).iter().map(|a| local_id(a)).collect()
}

/// Append a read-only folder with the `albums` that hold something and are not in `out` already.
pub(super) fn list_apart((id, title): (&str, &str), albums: Vec<Retained<PHAssetCollection>>, out: &mut Vec<Album>) {
    let mut listed = Vec::new();
    for album in albums {
        let name = local_id(&album);
        // SAFETY: class methods taking a collection and optional options, a count, and a getter of an optional NSString.
        let (count, title) = unsafe { (PHAsset::fetchAssetsInAssetCollection_options(&album, None).count(), album.localizedTitle()) };
        if count > 0 && out.iter().all(|a| a.id != name) {
            let title = title.map(|t| t.to_string()).unwrap_or_default();
            listed.push(Album { id: name, title, folder: false, parent: Some(id.to_owned()), read_only: true });
        }
    }
    if !listed.is_empty() {
        out.push(Album { id: id.to_owned(), title: title.to_owned(), folder: true, parent: None, read_only: true });
        out.append(&mut listed);
    }
}
