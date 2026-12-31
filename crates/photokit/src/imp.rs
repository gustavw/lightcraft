//! The system calls (macOS). Every `unsafe` block says why it is sound.
//!
//! `objc2-photos` marks every PhotoKit method `unsafe` because the signatures have not been
//! audited there. The calls here pass only the argument types the headers declare, keep returned
//! objects retained while they are used, and index fetch results only below their `count`.
//!
//! Ported in part from vmax77/lightcraft `feat/apple-photos-metadata` (`crates/photokit`,
//! MIT OR Apache-2.0): authorization, fetch results, albums, asset metadata and downloads.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::{CStr, OsStr};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use block2::RcBlock;
use lightcraft_provider::{Album, Asset, Change, Changes, EditError, EditState, Edited, FetchError, PhotoLibrary, Settings};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AllocAnyThread, ClassType, msg_send, sel};
use objc2_app_kit::NSImage;
use objc2_core_foundation::CGSize;
use objc2_core_location::CLLocation;
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSDate, NSDictionary, NSError, NSKeyedArchiver, NSKeyedUnarchiver, NSObject, NSObjectProtocol, NSSortDescriptor,
    NSString, ns_string,
};
use objc2_photos::{
    PHAccessLevel, PHAdjustmentData, PHAsset, PHAssetChangeRequest, PHAssetCollection, PHAssetCollectionChangeRequest, PHAssetCollectionSubtype,
    PHAssetCollectionType, PHAssetEditOperation, PHAssetMediaType, PHAssetResource, PHAssetResourceManager, PHAssetResourceRequestOptions,
    PHAssetResourceType, PHAssetSourceType, PHAuthorizationStatus, PHCollection, PHCollectionEditOperation, PHCollectionList,
    PHCollectionListChangeRequest, PHContentEditingInput, PHContentEditingInputErrorKey, PHContentEditingInputRequestOptions, PHContentEditingOutput,
    PHFetchOptions, PHFetchResult, PHImageContentMode, PHImageErrorKey, PHImageManager, PHImageRequestOptions, PHImageRequestOptionsDeliveryMode,
    PHImageRequestOptionsResizeMode, PHObject, PHObjectType, PHPersistentChange, PHPersistentChangeToken, PHPhotoLibrary, PHPhotosError,
};

use crate::guard::{Account, Host, WritePass};
use crate::{Access, AskAccess, Clear, PhotosLibrary, pair};

/// How long to wait for the user to answer the permission prompt.
const PROMPT_WAIT: Duration = Duration::from_secs(600);
/// How long a download may be silent.
const FETCH_IDLE: Duration = Duration::from_secs(120);
/// The same when only this Mac is asked.
const LOOK_IDLE: Duration = Duration::from_secs(10);
/// Names LightCraft's settings among edits in Photos (`PHAdjustmentData.formatIdentifier`). Never changes.
const EDIT_FORMAT: &str = "io.github.gustavw.lightcraft.develop";
/// Most albums and folders listed.
const MAX_ALBUMS: usize = 100_000;
/// Deepest folder nesting followed.
const MAX_FOLDER_DEPTH: usize = 64;

/// The running process, as the system sees it.
pub struct ThisProcess;

impl Host for ThisProcess {
    fn has_own_settings(&self) -> bool {
        let Some(account) = self.account() else { return false };
        let (settings, library) = crate::viewer::own_folders(&account.home);
        let is = |name, own: &Path| std::env::var_os(name).is_some_and(|d| Path::new(&d) == own);
        is("LIGHTCRAFT_CONFIG_DIR", &settings) && is("LIGHTCRAFT_LIBRARY", &library)
    }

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

/// The System Photo Library. Only [`crate::guard`] and [`crate::viewer`] are handed one.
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

/// Every asset, hidden ones too, newest first.
fn all_assets() -> Retained<PHFetchResult<PHAsset>> {
    // SAFETY: a class method taking optional options and returning a lazy result.
    unsafe { PHAsset::fetchAssetsWithOptions(Some(&asset_options())) }
}

fn asset_options() -> Retained<PHFetchOptions> {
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

fn assets_named(ids: &[String]) -> Vec<Retained<PHAsset>> {
    let ids: Vec<_> = ids.iter().map(|id| NSString::from_str(id)).collect();
    let options = asset_options();
    // SAFETY: a setter taking an option set.
    unsafe { options.setIncludeAssetSourceTypes(PHAssetSourceType::TypeUserLibrary | PHAssetSourceType::TypeCloudShared) };
    // SAFETY: a class method taking an array of NSString identifiers and optional options.
    let found = unsafe { PHAsset::fetchAssetsWithLocalIdentifiers_options(&NSArray::from_retained_slice(&ids), Some(&options)) };
    each(&found, 0, usize::MAX)
}

type Resource = Retained<PHAssetResource>;

fn resource_name(r: &Resource) -> String {
    // SAFETY: a getter without arguments returning a non-null NSString.
    unsafe { r.originalFilename() }.to_string()
}

/// The asset's originals: the main one, and the raw one of a RAW+JPEG pair, which Photos keeps as
/// an alternate resource.
fn originals(asset: &PHAsset) -> (Option<Resource>, Option<Resource>) {
    // SAFETY: a class method taking an asset and returning an array of resources.
    let resources = unsafe { PHAssetResource::assetResourcesForAsset(asset) };
    let (mut main, mut alternate) = (None, None);
    for r in resources.iter() {
        // SAFETY: a getter without arguments returning an integer enum.
        let kind = unsafe { r.r#type() };
        if kind == PHAssetResourceType::Photo || kind == PHAssetResourceType::Video {
            main.get_or_insert(r);
        } else if kind == PHAssetResourceType::AlternatePhoto {
            alternate = Some(r);
        }
    }
    match (main, alternate) {
        (Some(main), Some(alternate)) => {
            let (main, raw) = pair(main, alternate, resource_name);
            (Some(main), Some(raw))
        }
        (main, alternate) => (main.or(alternate), None),
    }
}

/// What the handlers of a download pass to the waiting thread.
enum Part {
    Data(Vec<u8>),
    Progress(f64),
    /// The request ended: `None` when it succeeded.
    Done(Option<FetchError>),
}

/// Why a download failed.
fn fetch_error(error: &NSError) -> FetchError {
    let cloud = error.domain().to_string() == "PHPhotosErrorDomain" && error.code() == PHPhotosError::NetworkAccessRequired.0;
    if cloud { FetchError::NotHere } else { FetchError::Failed(reason(error)) }
}

/// Takes nothing: the first bytes to arrive end the download.
struct Enough;

impl Write for Enough {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("enough"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `network`: whether iCloud may be used.
fn download(
    resource: &PHAssetResource,
    network: bool,
    out: &mut dyn Write,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f64),
) -> Result<u64, FetchError> {
    let (tx, rx) = mpsc::channel();
    let (on_data, on_progress, on_done) = (tx.clone(), tx.clone(), tx);
    let data = RcBlock::new(move |chunk: NonNull<NSData>| {
        // SAFETY: PhotoKit passes a valid NSData that lives for the call; it is copied at once.
        let _ = on_data.send(Part::Data(unsafe { chunk.as_ref() }.to_vec()));
    });
    let done = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: nil on success, else a valid NSError that lives for the call.
        let _ = on_done.send(Part::Done(unsafe { error.as_ref() }.map(fetch_error)));
    });
    let progressed = RcBlock::new(move |fraction: f64| {
        let _ = on_progress.send(Part::Progress(fraction));
    });
    // SAFETY: `new` makes default options; the setters take a bool and a block of the declared
    // type, which the options copy. The shared manager copies the handlers, which have the declared
    // signatures and only send owned values on a channel.
    let (manager, request) = unsafe {
        let options = PHAssetResourceRequestOptions::new();
        options.setNetworkAccessAllowed(network);
        options.setProgressHandler(RcBlock::as_ptr(&progressed));
        let manager = PHAssetResourceManager::defaultManager();
        let request = manager.requestDataForAssetResource_options_dataReceivedHandler_completionHandler(resource, Some(&options), &data, &done);
        (manager, request)
    };
    // SAFETY: cancels the request made above, by the id PhotoKit gave it.
    let stop = |why| unsafe {
        manager.cancelDataRequest(request);
        Err(why)
    };
    let idle = if network { FETCH_IDLE } else { LOOK_IDLE };
    let mut written = 0;
    let mut heard = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return stop(FetchError::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Part::Data(bytes)) => {
                if let Err(e) = out.write_all(&bytes) {
                    return stop(FetchError::Write(e.to_string()));
                }
                written += bytes.len() as u64;
            }
            Ok(Part::Progress(fraction)) => progress(fraction.clamp(0.0, 1.0)),
            Ok(Part::Done(None)) => return Ok(written),
            Ok(Part::Done(Some(why))) => return Err(why),
            Err(RecvTimeoutError::Timeout) if heard.elapsed() < idle => continue,
            Err(_) => return stop(FetchError::Interrupted),
        }
        heard = Instant::now();
    }
}

/// Rating, caption and keywords (macOS 27+; the guard has checked the version, and each selector
/// is still sent only to an object that answers it).
fn classification(asset: &PHAsset, out: &mut Asset) {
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

fn describe(asset: &PHAsset) -> Asset {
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

fn list_albums(result: &PHFetchResult<PHCollection>, parent: Option<&str>, depth: usize, out: &mut Vec<Album>) {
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
const SHARED: (&str, &str) = ("lightcraft-shared-albums", "Shared Albums");
const SMART: (&str, &str) = ("lightcraft-smart-albums", "Smart Albums");

fn shared_albums() -> Vec<Retained<PHAssetCollection>> {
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
fn smart_albums() -> Vec<Retained<PHAssetCollection>> {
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
fn assets_in(album: &PHAssetCollection) -> Vec<String> {
    // SAFETY: a class method taking a collection and optional options.
    let assets = unsafe { PHAsset::fetchAssetsInAssetCollection_options(album, None) };
    each(&assets, 0, usize::MAX).iter().map(|a| local_id(a)).collect()
}

/// Append a read-only folder with the `albums` that hold something and are not in `out` already.
fn list_apart((id, title): (&str, &str), albums: Vec<Retained<PHAssetCollection>>, out: &mut Vec<Album>) {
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

fn reason(e: &NSError) -> String {
    e.localizedDescription().to_string()
}

/// Before every change token. Another number when more is listed than before, so that everything is listed once more.
const TOKEN: &[u8] = b"2:";

fn changes(token: &[u8]) -> Result<Changes, String> {
    let token = token.strip_prefix(TOKEN).ok_or("a token of an earlier version")?;
    // SAFETY: the class conforms to NSSecureCoding (PHPersistentChangeToken.h), and data that is
    // not such a token gives an error.
    let token = unsafe {
        NSKeyedUnarchiver::unarchivedObjectOfClass_fromData_error(PHPersistentChangeToken::class(), &NSData::with_bytes(token))
            .map_err(|e| reason(&e))?
            .downcast::<PHPersistentChangeToken>()
            .map_err(|_| "not a change token".to_owned())?
    };
    // SAFETY: an instance method taking a token; an expired one gives an error.
    let found = unsafe { PHPhotoLibrary::sharedPhotoLibrary().fetchPersistentChangesSinceToken_error(&token) }.map_err(|e| reason(&e))?;
    let seen = Rc::new(RefCell::new((BTreeSet::new(), BTreeSet::new(), false, None)));
    let into = seen.clone();
    let block = RcBlock::new(move |change: NonNull<PHPersistentChange>, _stop: NonNull<Bool>| {
        let mut seen = into.borrow_mut();
        // SAFETY: PhotoKit passes a valid change that lives for the call. The getters take an object
        // type or nothing, and return sets of NSString identifiers.
        unsafe {
            let change = change.as_ref();
            match change.changeDetailsForObjectType_error(PHObjectType::Asset) {
                Ok(d) => {
                    for id in d.insertedLocalIdentifiers().iter().chain(d.updatedLocalIdentifiers().iter()) {
                        seen.0.insert(id.to_string());
                    }
                    seen.1.extend(d.deletedLocalIdentifiers().iter().map(|id| id.to_string()));
                }
                Err(e) => seen.3 = Some(reason(&e)),
            }
            for kind in [PHObjectType::AssetCollection, PHObjectType::CollectionList] {
                match change.changeDetailsForObjectType_error(kind) {
                    Ok(d) => {
                        let sets = [d.insertedLocalIdentifiers(), d.updatedLocalIdentifiers(), d.deletedLocalIdentifiers()];
                        seen.2 |= sets.iter().any(|s| s.count() > 0);
                    }
                    Err(e) => seen.3 = Some(reason(&e)),
                }
            }
        }
    });
    // SAFETY: the block has the declared signature and runs during this call, on this thread.
    unsafe { found.enumerateChangesWithBlock(&block) };
    let (changed, deleted, albums, failed) = seen.take();
    match failed {
        Some(why) => Err(why),
        None => Ok(Changes { changed: changed.into_iter().collect(), deleted: deleted.into_iter().collect(), albums }),
    }
}

fn named(id: &str) -> Result<Retained<PHAsset>, EditError> {
    assets_named(&[id.to_owned()]).into_iter().next().ok_or(EditError::NotFound)
}

/// The adjustment's time and format tell one edit or revert from the next. Read from `asset` as
/// it was fetched, so fetch it anew to see what holds now.
fn revision(asset: &PHAsset) -> (String, bool) {
    // SAFETY: PHAsset getters without arguments (macOS 15; the guard has checked for a later one): an
    // NSInteger enum, a nullable NSDate and a nullable NSString (PHAsset.h).
    let (state, at, format): (isize, Option<Retained<NSDate>>, _) =
        unsafe { (msg_send![asset, adjustmentsState], msg_send![asset, adjustmentTimestamp], asset.adjustmentFormatIdentifier()) };
    let at = at.map(|d| d.timeIntervalSince1970().to_bits()).unwrap_or_default();
    // 0 is no adjustment and 3 the camera's own. Any other counts as an edit, one this code doesn't know too.
    (format!("{state}:{at:x}:{}", format.map(|f| f.to_string()).unwrap_or_default()), !matches!(state, 0 | 3))
}

/// What Photos made of an editing request, handed from its handler to the waiting thread.
struct Handed<T>(T);

// SAFETY: made in the completion handler and from then on used by the waiting thread only. Apple
// documents filling an editing output on a background queue.
unsafe impl<T> Send for Handed<T> {}

enum Step<T> {
    Progress,
    Done(Result<Handed<T>, String>),
}

/// Ask for the editing input of `asset`, from iCloud when needed. `take` runs in the handler.
fn editing<T: 'static>(asset: &PHAsset, cancel: &AtomicBool, take: impl Fn(&PHContentEditingInput) -> T + 'static) -> Result<T, EditError> {
    let (tx, rx) = mpsc::channel();
    let heard = tx.clone();
    let progressed = RcBlock::new(move |_: f64, _: NonNull<Bool>| {
        let _ = heard.send(Step::Progress);
    });
    let handler = RcBlock::new(move |input: *mut PHContentEditingInput, info: NonNull<NSDictionary>| {
        // SAFETY: PhotoKit passes nil or a valid input, and a valid dictionary, that live for the
        // call. The info's error key is documented to hold an NSError.
        let answer = unsafe {
            match input.as_ref() {
                Some(input) => Ok(Handed(take(input))),
                None => Err(info
                    .as_ref()
                    .objectForKey(PHContentEditingInputErrorKey)
                    .and_then(|e| e.downcast::<NSError>().ok())
                    .map_or_else(|| "the photo could not be prepared".to_owned(), |e| reason(&e))),
            }
        };
        let _ = tx.send(Step::Done(answer));
    });
    let ours = RcBlock::new(|data: NonNull<PHAdjustmentData>| {
        // SAFETY: PhotoKit passes a valid object that lives for the call; the getter returns an NSString.
        Bool::new(unsafe { data.as_ref().formatIdentifier() }.to_string() == EDIT_FORMAT)
    });
    // SAFETY: `new` makes default options; the setters take a bool and blocks of the declared types,
    // which the options copy. PhotoKit copies the handler, which has the declared signature.
    let request = unsafe {
        let options = PHContentEditingInputRequestOptions::new();
        options.setNetworkAccessAllowed(true);
        options.setProgressHandler(Some(&progressed));
        options.setCanHandleAdjustmentData(&ours);
        asset.requestContentEditingInputWithOptions_completionHandler(Some(&options), &handler)
    };
    // SAFETY: cancels the request made above, by the id PhotoKit gave it.
    let stop = |why| unsafe {
        asset.cancelContentEditingInputRequest(request);
        Err(why)
    };
    let mut heard = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return stop(EditError::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Step::Progress) => heard = Instant::now(),
            Ok(Step::Done(answer)) => return answer.map(|h| h.0).map_err(EditError::Failed),
            Err(RecvTimeoutError::Timeout) if heard.elapsed() < FETCH_IDLE => {}
            Err(_) => return stop(EditError::Failed("Photos did not prepare the photo".into())),
        }
    }
}

/// The picture and settings of an edit, ready to be committed.
fn output(asset: &PHAsset, picture: &Path, settings: &Settings, cancel: &AtomicBool) -> Result<Retained<PHContentEditingOutput>, EditError> {
    let failed = |e: std::io::Error| EditError::Failed(e.to_string());
    // SAFETY: an initializer taking the valid input PhotoKit passed.
    let output =
        editing(asset, cancel, |input| unsafe { PHContentEditingOutput::initWithContentEditingInput(PHContentEditingOutput::alloc(), input) })?;
    // SAFETY: a getter without arguments returning a non-null file URL.
    let to = unsafe { output.renderedContentURL() }.path().ok_or_else(|| EditError::Failed("Photos gave no file to write to".into()))?;
    if std::fs::copy(picture, Path::new(&to.to_string())).map_err(failed)? == 0 {
        return Err(EditError::Failed("the edited picture is empty".into()));
    }
    // SAFETY: an initializer taking two NSStrings and NSData, and a setter that retains the result.
    unsafe {
        let (format, version, data) = (ns_string(EDIT_FORMAT), ns_string(&settings.version), NSData::with_bytes(&settings.data));
        let kept = PHAdjustmentData::initWithFormatIdentifier_formatVersion_data(PHAdjustmentData::alloc(), &format, &version, &data);
        output.setAdjustmentData(Some(&kept));
    }
    Ok(output)
}

fn ns_string(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}

/// Make the change that `make` requests, and wait for Photos and for the user to allow it. Takes
/// the guard's pass: nothing is changed without one.
fn commit(_pass: &WritePass, make: impl Fn() + 'static) -> Result<(), EditError> {
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |ok: Bool, error: *mut NSError| {
        // SAFETY: nil or a valid NSError that lives for the call.
        let answer = match unsafe { error.as_ref() } {
            _ if ok.as_bool() => Ok(()),
            Some(e) if e.code() == PHPhotosError::UserCancelled.0 => Err(EditError::Declined),
            Some(e) => Err(EditError::Failed(reason(e))),
            None => Err(EditError::Failed("Photos did not make the change".into())),
        };
        let _ = tx.send(answer);
    });
    let change = RcBlock::new(make);
    // SAFETY: both blocks have the declared signatures and own what they use; PhotoKit copies them.
    unsafe { PHPhotoLibrary::sharedPhotoLibrary().performChanges_completionHandler(RcBlock::as_ptr(&change), Some(&done)) };
    rx.recv_timeout(PROMPT_WAIT).unwrap_or(Err(EditError::Unknown))
}

/// The album with this identifier. The answer may be nil, which the bindings don't expect: so it
/// seems for a folder's identifier.
fn album_named(id: &str) -> Option<Retained<PHAssetCollection>> {
    let (ids, options) = (NSArray::from_retained_slice(&[ns_string(id)]), None::<&PHFetchOptions>);
    // SAFETY: a class method taking an array of NSString identifiers and optional options, and
    // returning a fetch result of asset collections or nil.
    let found: Option<Retained<PHFetchResult<PHAssetCollection>>> =
        unsafe { msg_send![PHAssetCollection::class(), fetchAssetCollectionsWithLocalIdentifiers: &*ids, options: options] };
    each(&*found?, 0, 1).into_iter().next()
}

/// The folder with this identifier; see [`album_named`].
fn folder_named(id: &str) -> Option<Retained<PHCollectionList>> {
    let (ids, options) = (NSArray::from_retained_slice(&[ns_string(id)]), None::<&PHFetchOptions>);
    // SAFETY: as in `album_named`, for collection lists.
    let found: Option<Retained<PHFetchResult<PHCollectionList>>> =
        unsafe { msg_send![PHCollectionList::class(), fetchCollectionListsWithLocalIdentifiers: &*ids, options: options] };
    each(&*found?, 0, 1).into_iter().next()
}

/// An album or folder by its identifier.
fn collection(id: &str) -> Result<Retained<PHCollection>, EditError> {
    let album = album_named(id).map(Retained::into_super);
    album.or_else(|| folder_named(id).map(Retained::into_super)).ok_or_else(|| EditError::Failed("the album is no longer there".into()))
}

/// Refuse what Photos would raise an exception for.
fn allowed(collection: &PHCollection, what: PHCollectionEditOperation) -> Result<(), EditError> {
    // SAFETY: takes an integer enum and returns a bool.
    if unsafe { collection.canPerformEditOperation(what) } {
        Ok(())
    } else {
        Err(EditError::Failed("Photos doesn't let this album be changed".into()))
    }
}

fn as_album(collection: Retained<PHCollection>) -> Result<Retained<PHAssetCollection>, EditError> {
    collection.downcast().map_err(|_| EditError::Failed("a folder holds no photos".into()))
}

fn as_folder(collection: Retained<PHCollection>) -> Result<Retained<PHCollectionList>, EditError> {
    collection.downcast().map_err(|_| EditError::Failed("an album holds no albums".into()))
}

/// What a change block couldn't ask for, or made: read after [`commit`].
#[derive(Clone, Default)]
struct Outcome(Arc<Mutex<(bool, Option<String>)>>);

impl Outcome {
    fn unsupported(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).0 = true;
    }
    fn made(&self, placeholder: &PHObject) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).1 = Some(local_id(placeholder));
    }
    fn read(&self) -> Result<Option<String>, EditError> {
        let (unsupported, made) = self.0.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if unsupported { Err(EditError::Failed("this version of Photos can't change that".into())) } else { Ok(made) }
    }
}

/// Request `change` of the photo that `request` is for. Runs inside a change block.
fn request(request: &PHAssetChangeRequest, asset: &PHAsset, change: &Change, outcome: &Outcome) {
    let answers = |selector| request.respondsToSelector(selector);
    // SAFETY: called inside a change block. The macOS 27 members are sent only when the request
    // answers them, with the types of PHAssetChangeRequest.h: an NSInteger enum from 0 to 5 and
    // NSStrings.
    unsafe {
        match change {
            Change::Rating { stars, .. } if answers(sel!(setRating:)) => {
                let _: () = msg_send![request, setRating: isize::from((*stars).min(5))];
            }
            Change::Caption { text, .. } if answers(sel!(setCaption:)) => {
                // (empty to clear it: with nil, the caption was still there afterwards on macOS 27.2)
                let _: () = msg_send![request, setCaption: &*ns_string(text)];
            }
            Change::Keywords { add, remove, .. } if answers(sel!(addKeyword:)) && answers(sel!(removeKeyword:)) => {
                for word in remove {
                    let _: () = msg_send![request, removeKeyword: &*ns_string(word)];
                }
                for word in add {
                    let _: () = msg_send![request, addKeyword: &*ns_string(word)];
                }
            }
            Change::Favourite { on, .. } => request.setFavorite(*on),
            Change::Created { ids, at } => {
                let id = local_id(asset);
                match ids.iter().position(|i| *i == id).and_then(|n| at.get(n)) {
                    Some(at) => request.setCreationDate(Some(&NSDate::dateWithTimeIntervalSince1970(*at as f64))),
                    None => outcome.unsupported(),
                }
            }
            Change::Location { place, .. } => {
                let place = place.map(|(lat, lon)| CLLocation::initWithLatitude_longitude(CLLocation::alloc(), lat, lon));
                request.setLocation(place.as_deref());
            }
            _ => outcome.unsupported(),
        }
    }
}

type Make = Box<dyn Fn()>;

/// Look up what `change` is about, check that Photos allows it, and return what to do in the change block.
fn prepare(change: &Change, outcome: &Outcome) -> Result<Make, EditError> {
    let ids = change.ids();
    let assets = assets_named(ids);
    if assets.len() != ids.iter().collect::<BTreeSet<_>>().len() {
        return Err(EditError::NotFound);
    }
    let what = if matches!(change, Change::Delete { .. }) { PHAssetEditOperation::Delete } else { PHAssetEditOperation::Properties };
    let in_album = matches!(change, Change::AddToAlbum { .. } | Change::RemoveFromAlbum { .. });
    // SAFETY: takes an integer enum and returns a bool.
    if !in_album && !assets.iter().all(|a| unsafe { a.canPerformEditOperation(what) }) {
        return Err(EditError::NotEditable);
    }
    let list = NSArray::from_retained_slice(&assets);
    let outcome = outcome.clone();
    // SAFETY (every block below): it is called inside a change block, as PhotoKit requires, retains what it
    // uses, and passes arrays of the kind of object that the header names.
    Ok(match change {
        Change::Rating { .. }
        | Change::Favourite { .. }
        | Change::Caption { .. }
        | Change::Keywords { .. }
        | Change::Created { .. }
        | Change::Location { .. } => {
            let change = change.clone();
            Box::new(move || {
                for asset in &assets {
                    // SAFETY: as above.
                    let of_asset = unsafe { PHAssetChangeRequest::changeRequestForAsset(asset) };
                    request(&of_asset, asset, &change, &outcome);
                }
            })
        }
        // SAFETY: as above.
        Change::Delete { .. } => Box::new(move || unsafe { PHAssetChangeRequest::deleteAssets(ProtocolObject::from_ref(&*list)) }),
        Change::AddToAlbum { album, .. } | Change::RemoveFromAlbum { album, .. } => {
            let add = matches!(change, Change::AddToAlbum { .. });
            let album = collection(album)?;
            allowed(&album, if add { PHCollectionEditOperation::AddContent } else { PHCollectionEditOperation::RemoveContent })?;
            let album = as_album(album)?;
            Box::new(move || {
                // SAFETY: as above.
                unsafe {
                    match PHAssetCollectionChangeRequest::changeRequestForAssetCollection(&album) {
                        Some(request) if add => request.addAssets(ProtocolObject::from_ref(&*list)),
                        Some(request) => request.removeAssets(ProtocolObject::from_ref(&*list)),
                        None => outcome.unsupported(),
                    }
                }
            })
        }
        Change::RenameAlbum { album, title } => {
            let (found, title) = (collection(album)?, ns_string(title));
            allowed(&found, PHCollectionEditOperation::Rename)?;
            Box::new(move || {
                let object: &AnyObject = &found;
                // SAFETY: as above.
                unsafe {
                    let album = object.downcast_ref().and_then(|a| PHAssetCollectionChangeRequest::changeRequestForAssetCollection(a));
                    let folder = object.downcast_ref().and_then(|f| PHCollectionListChangeRequest::changeRequestForCollectionList(f));
                    match (album, folder) {
                        (Some(album), _) => album.setTitle(&title),
                        (_, Some(folder)) => folder.setTitle(&title),
                        _ => outcome.unsupported(),
                    }
                }
            })
        }
        Change::DeleteAlbum { album } => {
            let found = collection(album)?;
            allowed(&found, PHCollectionEditOperation::Delete)?;
            match found.downcast::<PHAssetCollection>() {
                Ok(album) => {
                    let list = NSArray::from_retained_slice(&[album]);
                    // SAFETY: as above.
                    Box::new(move || unsafe { PHAssetCollectionChangeRequest::deleteAssetCollections(ProtocolObject::from_ref(&*list)) })
                }
                Err(other) => {
                    let folder = as_folder(other)?;
                    // SAFETY: a class method taking a collection list and optional options, and a count.
                    if unsafe { PHCollection::fetchCollectionsInCollectionList_options(&folder, None).count() } > 0 {
                        // (Photos would delete all of it, at any depth)
                        return Err(EditError::Failed("the folder is not empty".into()));
                    }
                    let list = NSArray::from_retained_slice(&[folder]);
                    // SAFETY: as above.
                    Box::new(move || unsafe { PHCollectionListChangeRequest::deleteCollectionLists(ProtocolObject::from_ref(&*list)) })
                }
            }
        }
        Change::NewAlbum { title, folder, parent } => {
            let (title, folder) = (ns_string(title), *folder);
            let parent = parent.as_deref().map(|p| as_folder(collection(p)?)).transpose()?;
            if let Some(parent) = &parent {
                allowed(parent, PHCollectionEditOperation::AddContent)?;
            }
            Box::new(move || {
                // SAFETY: as above. The placeholders are non-null, and may be added to a folder in the
                // same block (PHCollectionListChangeRequest.h).
                unsafe {
                    let made = if folder {
                        PHCollectionListChangeRequest::creationRequestForCollectionListWithTitle(&title).placeholderForCreatedCollectionList()
                    } else {
                        PHAssetCollectionChangeRequest::creationRequestForAssetCollectionWithTitle(&title).placeholderForCreatedAssetCollection()
                    };
                    outcome.made(&made);
                    if let Some(parent) = &parent {
                        match PHCollectionListChangeRequest::changeRequestForCollectionList(parent) {
                            Some(request) => request.addChildCollections(ProtocolObject::from_ref(&*NSArray::from_retained_slice(&[made]))),
                            None => outcome.unsupported(),
                        }
                    }
                }
            })
        }
    })
}

impl AskAccess for PhotoKit {
    fn request_access(&mut self) -> Access {
        let now = self.access();
        if now != Access::NotDetermined {
            return now;
        }
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |status: PHAuthorizationStatus| {
            // nobody listens any more after a timeout
            let _ = tx.send(access(status));
        });
        // SAFETY: the block has the declared signature, PhotoKit copies it before returning, and it
        // only sends a plain value on a channel. Whoever made this value has checked that the usage
        // description is there.
        unsafe { PHPhotoLibrary::requestAuthorizationForAccessLevel_handler(PHAccessLevel::ReadWrite, &handler) };
        rx.recv_timeout(PROMPT_WAIT).unwrap_or(Access::NotDetermined)
    }

    fn access(&self) -> Access {
        // SAFETY: a class method taking an access level and returning an integer status.
        access(unsafe { PHPhotoLibrary::authorizationStatusForAccessLevel(PHAccessLevel::ReadWrite) })
    }
}

impl PhotosLibrary for PhotoKit {
    fn organize(&self, change: &Change, clear: Clear<'_>) -> Result<Option<String>, EditError> {
        autoreleasepool(|_| {
            let outcome = Outcome::default();
            let make = prepare(change, &outcome)?;
            let pass = clear()?;
            if pass.ids() != change.ids() {
                return Err(EditError::Failed("the guard cleared other photos".into()));
            }
            commit(&pass, make)?;
            outcome.read()
        })
    }

    fn edit_state(&self, id: &str, cancel: &AtomicBool) -> Result<EditState, EditError> {
        autoreleasepool(|_| {
            let asset = named(id)?;
            let (revision, edited) = revision(&asset);
            if !edited {
                return Ok(EditState { revision, edited: Edited::No });
            }
            // SAFETY: getters without arguments returning an optional object, NSStrings and NSData,
            // copied at once.
            let kept = editing(&asset, cancel, |input| unsafe {
                input.adjustmentData().map(|d| (d.formatIdentifier().to_string(), d.formatVersion().to_string(), d.data().to_vec()))
            })?;
            let edited = match kept {
                Some((format, version, data)) if format == EDIT_FORMAT => Edited::Here(Settings { version, data }),
                _ => Edited::Elsewhere,
            };
            Ok(EditState { revision, edited })
        })
    }

    fn change_content(&self, id: &str, edit: Option<(&Path, &Settings)>, on: &str, clear: Clear<'_>, cancel: &AtomicBool) -> Result<(), EditError> {
        autoreleasepool(|_| {
            let asset = named(id)?;
            // SAFETY: getters taking nothing or an integer enum, and returning an enum and a bool.
            if unsafe { asset.mediaType() != PHAssetMediaType::Image || !asset.canPerformEditOperation(PHAssetEditOperation::Content) } {
                return Err(EditError::NotEditable);
            }
            let output = match edit {
                Some((picture, settings)) => Some(output(&asset, picture, settings, cancel)?),
                None => {
                    // Photos reverts only what is on this Mac (PHAssetChangeRequest.h)
                    let (main, raw) = originals(&asset);
                    for resource in main.iter().chain(&raw) {
                        download(resource, true, &mut std::io::sink(), cancel, &mut |_| ()).map_err(|e| match e {
                            FetchError::Cancelled => EditError::Cancelled,
                            e => EditError::Failed(e.to_string()),
                        })?;
                    }
                    None
                }
            };
            // What took time is done. From here on: still the same edit, still allowed, then the change.
            let asset = named(id)?;
            if revision(&asset).0 != on {
                return Err(EditError::Changed);
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(EditError::Cancelled);
            }
            let pass = clear()?;
            if pass.ids() != [id] {
                return Err(EditError::Failed("the guard cleared another photo".into()));
            }
            commit(&pass, move || {
                // SAFETY: called inside a change block, as PhotoKit requires, on an asset and an
                // output that the block retains.
                unsafe {
                    let request = PHAssetChangeRequest::changeRequestForAsset(&asset);
                    match &output {
                        Some(output) => request.setContentEditingOutput(Some(output)),
                        None => request.revertAssetContentToOriginal(),
                    }
                }
            })
        })
    }

    fn asset_count(&self) -> usize {
        // SAFETY: `count` takes no arguments and returns an integer.
        autoreleasepool(|_| unsafe { all_assets().count() })
    }

    fn assets(&self, start: usize, limit: usize) -> Vec<Asset> {
        autoreleasepool(|_| each(&all_assets(), start, limit).iter().map(|a| describe(a)).collect())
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

impl PhotoLibrary for PhotoKit {
    fn asset_ids(&self) -> Result<Vec<String>, String> {
        Ok(autoreleasepool(|_| {
            let mut all: Vec<String> = each(&all_assets(), 0, usize::MAX).iter().map(|a| local_id(a)).collect();
            // (what others share is not among all assets)
            let own: BTreeSet<String> = all.iter().cloned().collect();
            let shared: BTreeSet<String> = shared_albums().iter().flat_map(|a| assets_in(a)).filter(|id| !own.contains(id)).collect();
            all.extend(shared);
            all
        }))
    }

    fn assets_by_id(&self, ids: &[String]) -> Result<Vec<Asset>, String> {
        Ok(autoreleasepool(|_| assets_named(ids).iter().map(|a| describe(a)).collect()))
    }

    fn favourites(&self) -> Result<Option<Vec<String>>, String> {
        Ok(Some(autoreleasepool(|_| {
            // SAFETY: class methods taking declared enum values or a collection, and optional options.
            let found = unsafe {
                PHAssetCollection::fetchAssetCollectionsWithType_subtype_options(
                    PHAssetCollectionType::SmartAlbum,
                    PHAssetCollectionSubtype::SmartAlbumFavorites,
                    None,
                )
            };
            let Some(album) = each(&found, 0, 1).into_iter().next() else { return Vec::new() };
            assets_in(&album)
        })))
    }

    fn albums(&self) -> Result<Vec<Album>, String> {
        Ok(autoreleasepool(|_| {
            let mut out = Vec::new();
            // SAFETY: a class method taking optional fetch options.
            let top = unsafe { PHCollection::fetchTopLevelUserCollectionsWithOptions(None) };
            list_albums(&top, None, 0, &mut out);
            list_apart(SHARED, shared_albums(), &mut out);
            list_apart(SMART, smart_albums(), &mut out);
            out
        }))
    }

    fn album_assets(&self, album: &str) -> Result<Vec<String>, String> {
        Ok(autoreleasepool(|_| {
            let Some(album) = album_named(album) else { return Vec::new() };
            assets_in(&album)
        }))
    }

    fn change_token(&self) -> Result<Vec<u8>, String> {
        autoreleasepool(|_| {
            // SAFETY: a getter without arguments; the token conforms to NSSecureCoding, which the
            // archiver is told to require.
            unsafe {
                let token = PHPhotoLibrary::sharedPhotoLibrary().currentChangeToken();
                NSKeyedArchiver::archivedDataWithRootObject_requiringSecureCoding_error(&token, true)
            }
            .map(|d| [TOKEN, &d.to_vec()].concat())
            .map_err(|e| reason(&e))
        })
    }

    fn changes_since(&self, token: &[u8]) -> Result<Option<Changes>, String> {
        // every failure means the same to the caller: list everything again
        Ok(autoreleasepool(|_| changes(token).ok()))
    }

    fn picture(&self, id: &str, long_edge: u32) -> Result<Vec<u8>, String> {
        autoreleasepool(|_| {
            let asset = assets_named(&[id.to_owned()]).into_iter().next().ok_or("the photo is no longer there")?;
            // SAFETY: `new` makes default options and the setters take bools and declared enum values.
            // Synchronous: the handler is called once, before the request returns.
            let options = unsafe {
                let o = PHImageRequestOptions::new();
                o.setSynchronous(true);
                o.setNetworkAccessAllowed(true);
                o.setDeliveryMode(PHImageRequestOptionsDeliveryMode::HighQualityFormat);
                o.setResizeMode(PHImageRequestOptionsResizeMode::Fast);
                o
            };
            let (tx, rx) = mpsc::channel();
            let handler = RcBlock::new(move |image: *mut NSImage, info: *mut NSDictionary| {
                // SAFETY: each is nil or a valid object that lives for the call. The info's error
                // key is documented to hold an NSError.
                let answer = unsafe {
                    match image.as_ref().and_then(|i| i.TIFFRepresentation()) {
                        Some(data) => Ok(data.to_vec()),
                        None => Err(info
                            .as_ref()
                            .and_then(|i| i.objectForKey(PHImageErrorKey))
                            .and_then(|e| e.downcast::<NSError>().ok())
                            .map_or_else(|| "no picture".to_owned(), |e| reason(&e))),
                    }
                };
                let _ = tx.send(answer);
            });
            let edge = f64::from(long_edge);
            // SAFETY: the shared manager, a live asset, plain values, and a block of the declared
            // signature that only sends owned bytes on a channel.
            unsafe {
                PHImageManager::defaultManager().requestImageForAsset_targetSize_contentMode_options_resultHandler(
                    &asset,
                    CGSize { width: edge, height: edge },
                    PHImageContentMode::AspectFit,
                    Some(&options),
                    &handler,
                );
            }
            rx.try_recv().unwrap_or_else(|_| Err("no answer".to_owned()))
        })
    }

    fn original_here(&self, id: &str) -> Option<bool> {
        autoreleasepool(|_| {
            let asset = assets_named(&[id.to_owned()]).into_iter().next()?;
            let (main, raw) = originals(&asset);
            match download(&*raw.or(main)?, false, &mut Enough, &AtomicBool::new(false), &mut |_| ()) {
                Ok(_) | Err(FetchError::Write(_)) => Some(true),
                Err(FetchError::NotHere) => Some(false),
                Err(_) => None,
            }
        })
    }

    fn fetch_original(&self, id: &str, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<(), FetchError> {
        autoreleasepool(|_| {
            let failed = |e: std::io::Error| FetchError::Write(e.to_string());
            let asset = assets_named(&[id.to_owned()]).into_iter().next().ok_or(FetchError::NotFound)?;
            let (main, raw) = originals(&asset);
            let resource = raw.or(main).ok_or_else(|| FetchError::Failed("it has none".into()))?;
            let mut out = std::io::BufWriter::new(std::fs::File::create(to).map_err(failed)?);
            download(&resource, true, &mut out, cancel, progress)?;
            out.flush().map_err(failed)
        })
    }
}
