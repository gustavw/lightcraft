//! The system calls (macOS). Every `unsafe` block says why it is sound.
//!
//! `objc2-photos` marks every PhotoKit method `unsafe` because the signatures have not been
//! audited there. The calls here pass only the argument types the headers declare, keep returned
//! objects retained while they are used, and index fetch results only below their `count`.
//!
//! Ported in part from vmax77/lightcraft `feat/apple-photos-metadata` (`crates/photokit`,
//! MIT OR Apache-2.0): authorization and fetch results.

use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::{NSBundle, NSString, ns_string};
use objc2_photos::{
    PHAccessLevel, PHAsset, PHAssetCollectionChangeRequest, PHAssetResource, PHAssetResourceType, PHAuthorizationStatus, PHCollection,
    PHFetchOptions, PHFetchResult, PHObject, PHPhotoLibrary,
};

use crate::guard::{Account, Host};
use crate::{Access, Album, Asset, PhotosLibrary};

/// How long to wait for the user to answer the permission prompt.
const PROMPT_WAIT: Duration = Duration::from_secs(600);
/// Most albums and folders listed.
const MAX_ALBUMS: usize = 100_000;

/// The running process, as the system sees it.
pub struct ThisProcess;

impl Host for ThisProcess {
    fn macos_major(&self) -> Option<u32> {
        objc2::available!(macos = 27).then_some(27)
    }

    fn bundle_id(&self) -> Option<String> {
        NSBundle::mainBundle().bundleIdentifier().map(|s| s.to_string())
    }

    fn has_usage_description(&self) -> bool {
        NSBundle::mainBundle().objectForInfoDictionaryKey(ns_string!("NSPhotoLibraryUsageDescription")).is_some()
    }

    fn account(&self) -> Option<Account> {
        // SAFETY: both take no arguments, always succeed and touch no memory of ours.
        let (uid, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
        if uid != effective {
            return None;
        }
        // SAFETY: `passwd` is plain data for which all zero bytes (null pointers) are valid.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found = std::ptr::null_mut();
        let mut text = vec![0; 16 * 1024];
        // SAFETY: `entry`, `text` and `found` are live and writable for the call, and `text` is as
        // long as stated. On success the entry's strings point into `text`.
        let status = unsafe { libc::getpwuid_r(uid, &mut entry, text.as_mut_ptr(), text.len(), &mut found) };
        if status != 0 || found.is_null() || entry.pw_name.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        // SAFETY: the call succeeded and both are non-null, so they are nul-terminated strings in
        // `text`, which outlives these borrows and is not changed again.
        let (name, home) = unsafe { (CStr::from_ptr(entry.pw_name), CStr::from_ptr(entry.pw_dir)) };
        Some(Account { uid, name: name.to_str().ok()?.to_owned(), home: OsStr::from_bytes(home.to_bytes()).into() })
    }
}

/// The System Photo Library. Only the guard makes one.
pub struct PhotoKit(());

impl PhotoKit {
    pub fn new() -> Self {
        Self(())
    }
}

fn access(status: PHAuthorizationStatus) -> Access {
    match status.0 {
        0 => Access::NotDetermined,
        1 => Access::Restricted,
        2 => Access::Denied,
        3 => Access::Authorized,
        4 => Access::Limited,
        n => Access::Other(n),
    }
}

fn each<T: objc2::Message>(result: &PHFetchResult<T>, start: usize, max: usize) -> Vec<Retained<T>> {
    // SAFETY: `count` takes no arguments and returns an integer.
    let count = unsafe { result.count() };
    let end = start.saturating_add(max).min(count);
    // SAFETY: every index is below `count`, so `objectAtIndex:` raises no range exception.
    (start..end).map(|i| unsafe { result.objectAtIndex(i) }).collect()
}

fn local_id(object: &PHObject) -> String {
    // SAFETY: `localIdentifier` takes no arguments and returns a non-null NSString.
    unsafe { object.localIdentifier() }.to_string()
}

/// Every asset, hidden ones too: the guard must not miss any.
fn all_assets() -> Retained<PHFetchResult<PHAsset>> {
    // SAFETY: `new` makes an empty PHFetchOptions, the setter takes a bool, and the class method
    // takes optional options and returns a lazy result.
    unsafe {
        let options = PHFetchOptions::new();
        options.setIncludeHiddenAssets(true);
        PHAsset::fetchAssetsWithOptions(Some(&options))
    }
}

/// The file name of the asset's original photo or video, empty when Photos names none.
fn original_name(asset: &PHAsset) -> String {
    // SAFETY: a class method taking an asset and returning an array of resources.
    let resources = unsafe { PHAssetResource::assetResourcesForAsset(asset) };
    let name = resources.iter().find_map(|r| {
        // SAFETY: getters without arguments, an integer enum and a non-null NSString.
        let (kind, name) = unsafe { (r.r#type(), r.originalFilename()) };
        (kind == PHAssetResourceType::Photo || kind == PHAssetResourceType::Video).then(|| name.to_string())
    });
    name.unwrap_or_default()
}

impl PhotosLibrary for PhotoKit {
    fn request_access(&mut self) -> Access {
        // SAFETY: a class method taking an access level and returning an integer status. The guard
        // has checked that the usage description is there.
        let now = access(unsafe { PHPhotoLibrary::authorizationStatusForAccessLevel(PHAccessLevel::ReadWrite) });
        if now != Access::NotDetermined {
            return now;
        }
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |status: PHAuthorizationStatus| {
            // nobody listens any more after a timeout
            let _ = tx.send(access(status));
        });
        // SAFETY: the block has the declared signature, PhotoKit copies it before returning, and it
        // only sends a plain value on a channel.
        unsafe { PHPhotoLibrary::requestAuthorizationForAccessLevel_handler(PHAccessLevel::ReadWrite, &handler) };
        rx.recv_timeout(PROMPT_WAIT).unwrap_or(Access::NotDetermined)
    }

    fn asset_count(&self) -> usize {
        // SAFETY: `count` takes no arguments and returns an integer.
        unsafe { all_assets().count() }
    }

    fn assets(&self, start: usize, limit: usize) -> Vec<Asset> {
        each(&all_assets(), start, limit).iter().map(|a| Asset { id: local_id(a), file_name: original_name(a) }).collect()
    }

    fn albums(&self) -> Vec<Album> {
        // SAFETY: a class method taking optional fetch options.
        let top = unsafe { PHCollection::fetchTopLevelUserCollectionsWithOptions(None) };
        let album = |c: &Retained<PHCollection>| {
            // SAFETY: `localizedTitle` takes no arguments and returns an optional NSString.
            let title = unsafe { c.localizedTitle() }.map(|t| t.to_string()).unwrap_or_default();
            Album { id: local_id(c), title }
        };
        each(&top, 0, MAX_ALBUMS).iter().map(album).collect()
    }

    fn create_album(&mut self, title: &str) -> Result<String, String> {
        let made = Arc::new(Mutex::new(None));
        let (slot, title) = (made.clone(), NSString::from_str(title));
        let change = RcBlock::new(move || {
            // SAFETY: called inside a change block, as PhotoKit requires; it takes an NSString, and
            // the placeholder it returns is non-null.
            let id = unsafe {
                let request = PHAssetCollectionChangeRequest::creationRequestForAssetCollectionWithTitle(&title);
                local_id(&request.placeholderForCreatedAssetCollection())
            };
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
        });
        // SAFETY: the block takes and returns nothing, as declared. The call returns after the block
        // has run, and everything the block uses is owned by it.
        unsafe { PHPhotoLibrary::sharedPhotoLibrary().performChangesAndWait_error(RcBlock::as_ptr(&change)) }
            .map_err(|e| e.localizedDescription().to_string())?;
        made.lock().unwrap_or_else(PoisonError::into_inner).take().ok_or_else(|| "no album was made".to_owned())
    }
}
