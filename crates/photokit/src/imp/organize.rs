//! Changing what Photos keeps about photos, and its albums. Every change goes through [`commit`].

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError, mpsc};

use block2::RcBlock;
use lightcraft_provider::{Change, EditError};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AllocAnyThread, ClassType, msg_send, sel};
use objc2_core_location::CLLocation;
use objc2_foundation::{NSArray, NSDate, NSError, NSObjectProtocol};
use objc2_photos::{
    PHAsset, PHAssetChangeRequest, PHAssetCollection, PHAssetCollectionChangeRequest, PHAssetEditOperation, PHCollection, PHCollectionEditOperation,
    PHCollectionList, PHCollectionListChangeRequest, PHFetchOptions, PHFetchResult, PHObject, PHPhotoLibrary, PHPhotosError,
};

use crate::guard::WritePass;

use super::assets::assets_named;
use super::{PROMPT_WAIT, each, local_id, ns_string, reason};

/// Make the change that `make` requests, and wait for Photos and for the user to allow it. Takes
/// the guard's pass: nothing is changed without one.
pub(super) fn commit(_pass: &WritePass, make: impl Fn() + 'static) -> Result<(), EditError> {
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
pub(super) fn album_named(id: &str) -> Option<Retained<PHAssetCollection>> {
    let (ids, options) = (NSArray::from_retained_slice(&[ns_string(id)]), None::<&PHFetchOptions>);
    // SAFETY: a class method taking an array of NSString identifiers and optional options, and
    // returning a fetch result of asset collections or nil.
    let found: Option<Retained<PHFetchResult<PHAssetCollection>>> =
        unsafe { msg_send![PHAssetCollection::class(), fetchAssetCollectionsWithLocalIdentifiers: &*ids, options: options] };
    each(&*found?, 0, 1).into_iter().next()
}

/// The folder with this identifier; see [`album_named`].
pub(super) fn folder_named(id: &str) -> Option<Retained<PHCollectionList>> {
    let (ids, options) = (NSArray::from_retained_slice(&[ns_string(id)]), None::<&PHFetchOptions>);
    // SAFETY: as in `album_named`, for collection lists.
    let found: Option<Retained<PHFetchResult<PHCollectionList>>> =
        unsafe { msg_send![PHCollectionList::class(), fetchCollectionListsWithLocalIdentifiers: &*ids, options: options] };
    each(&*found?, 0, 1).into_iter().next()
}

/// An album or folder by its identifier.
pub(super) fn collection(id: &str) -> Result<Retained<PHCollection>, EditError> {
    let album = album_named(id).map(Retained::into_super);
    album.or_else(|| folder_named(id).map(Retained::into_super)).ok_or_else(|| EditError::Failed("the album is no longer there".into()))
}

/// Refuse what Photos would raise an exception for.
pub(super) fn allowed(collection: &PHCollection, what: PHCollectionEditOperation) -> Result<(), EditError> {
    // SAFETY: takes an integer enum and returns a bool.
    if unsafe { collection.canPerformEditOperation(what) } {
        Ok(())
    } else {
        Err(EditError::Failed("Photos doesn't let this album be changed".into()))
    }
}

pub(super) fn as_album(collection: Retained<PHCollection>) -> Result<Retained<PHAssetCollection>, EditError> {
    collection.downcast().map_err(|_| EditError::Failed("a folder holds no photos".into()))
}

pub(super) fn as_folder(collection: Retained<PHCollection>) -> Result<Retained<PHCollectionList>, EditError> {
    collection.downcast().map_err(|_| EditError::Failed("an album holds no albums".into()))
}

/// What a change block couldn't ask for, or made: read after [`commit`].
#[derive(Clone, Default)]
pub(super) struct Outcome(Arc<Mutex<(bool, Option<String>)>>);

impl Outcome {
    pub(super) fn unsupported(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).0 = true;
    }
    pub(super) fn made(&self, placeholder: &PHObject) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).1 = Some(local_id(placeholder));
    }
    pub(super) fn read(&self) -> Result<Option<String>, EditError> {
        let (unsupported, made) = self.0.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if unsupported { Err(EditError::Failed("this version of Photos can't change that".into())) } else { Ok(made) }
    }
}

/// Request `change` of the photo that `request` is for. Runs inside a change block.
pub(super) fn request(request: &PHAssetChangeRequest, asset: &PHAsset, change: &Change, outcome: &Outcome) {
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

pub(super) type Make = Box<dyn Fn()>;

/// Look up what `change` is about, check that Photos allows it, and return what to do in the change block.
pub(super) fn prepare(change: &Change, outcome: &Outcome) -> Result<Make, EditError> {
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
