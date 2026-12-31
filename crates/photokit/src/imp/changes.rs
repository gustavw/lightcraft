//! What changed since a change token.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use lightcraft_provider::Changes;
use objc2::ClassType;
use objc2::runtime::Bool;
use objc2_foundation::{NSData, NSKeyedUnarchiver};
use objc2_photos::{PHObjectType, PHPersistentChange, PHPersistentChangeToken, PHPhotoLibrary};

use super::reason;

/// Before every change token. Another number when more is listed than before, so that everything is listed once more.
pub(super) const TOKEN: &[u8] = b"2:";

pub(super) fn changes(token: &[u8]) -> Result<Changes, String> {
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
