//! Finding photos and videos, and saying what they are.

use lightcraft_provider::Asset;
use objc2::rc::Retained;
use objc2::{msg_send, sel};
use objc2_foundation::{NSArray, NSDate, NSObject, NSObjectProtocol, NSSortDescriptor, NSString, ns_string};
use objc2_photos::{PHAsset, PHAssetMediaType, PHAssetSourceType, PHFetchOptions, PHFetchResult};

use super::originals::{originals, resource_name};
use super::{each, local_id};

/// Every asset, hidden ones too, newest first.
pub(super) fn all_assets() -> Retained<PHFetchResult<PHAsset>> {
    // SAFETY: a class method taking optional options and returning a lazy result.
    unsafe { PHAsset::fetchAssetsWithOptions(Some(&asset_options())) }
}

pub(super) fn asset_options() -> Retained<PHFetchOptions> {
    // SAFETY: `new` makes an empty PHFetchOptions; the setters take a bool and an array of sort
    // descriptors (`creationDate` is a key PhotoKit documents as sortable).
    let options = unsafe {
        let options = PHFetchOptions::new();
        options.setIncludeHiddenAssets(true);
        let newest = NSSortDescriptor::sortDescriptorWithKey_ascending(Some(ns_string!("creationDate")), false);
        options.setSortDescriptors(Some(&NSArray::from_retained_slice(&[newest])));
        options
    };
    if options.respondsToSelector(sel!(setPrefetchAssetExtendedMetadata:)) {
        // SAFETY: a BOOL property of PHFetchOptions from macOS 27, sent only when it answers.
        let _: () = unsafe { msg_send![&*options, setPrefetchAssetExtendedMetadata: true] };
    }
    options
}

pub(super) fn assets_named(ids: &[String]) -> Vec<Retained<PHAsset>> {
    let ids: Vec<_> = ids.iter().map(|id| NSString::from_str(id)).collect();
    let options = asset_options();
    // SAFETY: a setter taking an option set.
    unsafe { options.setIncludeAssetSourceTypes(PHAssetSourceType::TypeUserLibrary | PHAssetSourceType::TypeCloudShared) };
    // SAFETY: a class method taking an array of NSString identifiers and optional options.
    let found = unsafe { PHAsset::fetchAssetsWithLocalIdentifiers_options(&NSArray::from_retained_slice(&ids), Some(&options)) };
    each(&found, 0, usize::MAX)
}

/// Rating, caption and keywords (macOS 27+; the guard has checked the version, and each selector
/// is still sent only to an object that answers it).
pub(super) fn classification(asset: &PHAsset, out: &mut Asset) {
    if asset.respondsToSelector(sel!(rating)) {
        // SAFETY: `rating` is an NSInteger enum property of PHAsset (PHAssetRating, 0 to 5).
        let rating: isize = unsafe { msg_send![asset, rating] };
        out.rating = u8::try_from(rating.clamp(0, 5)).unwrap_or(0);
    }
    if !asset.respondsToSelector(sel!(extendedMetadata)) {
        return;
    }
    // SAFETY: a PHAsset property returning a PHAssetExtendedMetadata, whose `caption` is a nullable
    // NSString and `keywords` an NSArray of NSString (PHAssetExtendedMetadata.h).
    unsafe {
        let meta: Option<Retained<NSObject>> = msg_send![asset, extendedMetadata];
        let Some(meta) = meta else { return };
        if meta.respondsToSelector(sel!(caption)) {
            let caption: Option<Retained<NSString>> = msg_send![&*meta, caption];
            out.caption = caption.map(|c| c.to_string()).unwrap_or_default();
        }
        if meta.respondsToSelector(sel!(keywords)) {
            let words: Option<Retained<NSArray<NSString>>> = msg_send![&*meta, keywords];
            out.keywords = words.map(|w| w.iter().map(|k| k.to_string()).collect()).unwrap_or_default();
        }
    }
}

pub(super) fn describe(asset: &PHAsset) -> Asset {
    let (main, raw) = originals(asset);
    let (file_name, raw_name) = (main.as_ref().map(resource_name).unwrap_or_default(), raw.as_ref().map(resource_name));
    let seconds = |d: Option<Retained<NSDate>>| d.map(|d| d.timeIntervalSince1970()).filter(|s| s.is_finite());
    // SAFETY: getters without arguments returning the types the header declares; the bindings
    // check the optional ones for nil.
    let mut out = unsafe {
        let video = asset.mediaType() == PHAssetMediaType::Video;
        Asset {
            id: local_id(asset),
            file_name,
            raw_name,
            video,
            duration: video.then(|| asset.duration()).filter(|d| d.is_finite()),
            width: u32::try_from(asset.pixelWidth()).unwrap_or(0),
            height: u32::try_from(asset.pixelHeight()).unwrap_or(0),
            created: seconds(asset.creationDate()),
            modified: seconds(asset.modificationDate()),
            location: asset.location().map(|l| l.coordinate()).map(|c| (c.latitude, c.longitude)),
            favourite: asset.isFavorite(),
            hidden: asset.isHidden(),
            read_only: asset.sourceType().contains(PHAssetSourceType::TypeCloudShared),
            ..Asset::default()
        }
    };
    out.location = out.location.filter(|(la, lo)| la.is_finite() && lo.is_finite());
    classification(asset, &mut out);
    out
}
