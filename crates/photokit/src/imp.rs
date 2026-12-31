//! The system calls (macOS). Every `unsafe` block says why it is sound.
//!
//! `objc2-photos` marks every PhotoKit method `unsafe` because the signatures have not been
//! audited there. The calls here pass only the argument types the headers declare, keep returned
//! objects retained while they are used, and index fetch results only below their `count`.
//!
//! Ported in part from vmax77/lightcraft `feat/apple-photos-metadata` (`crates/photokit`,
//! MIT OR Apache-2.0): authorization, fetch results, albums, asset metadata and downloads.

mod albums;
mod assets;
mod changes;
mod edit;
mod host;
mod organize;
mod originals;

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use block2::RcBlock;
use lightcraft_provider::{Album, Asset, Change, Changes, EditError, EditState, Edited, FetchError, PhotoLibrary, Settings};
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::NSImage;
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSDictionary, NSError, NSKeyedArchiver, NSString};
use objc2_photos::{
    PHAccessLevel, PHAssetChangeRequest, PHAssetCollection, PHAssetCollectionChangeRequest, PHAssetCollectionSubtype, PHAssetCollectionType,
    PHAssetEditOperation, PHAssetMediaType, PHAuthorizationStatus, PHCollection, PHFetchResult, PHImageContentMode, PHImageErrorKey, PHImageManager,
    PHImageRequestOptions, PHImageRequestOptionsDeliveryMode, PHImageRequestOptionsResizeMode, PHObject, PHPhotoLibrary,
};

use crate::{Access, AskAccess, Clear, PhotosLibrary};

use albums::{SHARED, SMART, assets_in, list_albums, list_apart, shared_albums, smart_albums};
use assets::{all_assets, assets_named, describe};
use changes::{TOKEN, changes};
use edit::{EDIT_FORMAT, editing, named, output, revision};
use organize::{Outcome, album_named, commit, prepare};
use originals::{Enough, download, originals};

pub use host::ThisProcess;

/// How long to wait for the user to answer the permission prompt.
const PROMPT_WAIT: Duration = Duration::from_secs(600);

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

fn reason(e: &NSError) -> String {
    e.localizedDescription().to_string()
}

fn ns_string(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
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
