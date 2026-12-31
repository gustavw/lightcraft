//! Reading and preparing edits.

use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use block2::RcBlock;
use lightcraft_provider::{EditError, Settings};
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::{AllocAnyThread, msg_send};
use objc2_foundation::{NSData, NSDate, NSDictionary, NSError};
use objc2_photos::{
    PHAdjustmentData, PHAsset, PHContentEditingInput, PHContentEditingInputErrorKey, PHContentEditingInputRequestOptions, PHContentEditingOutput,
};

use super::assets::assets_named;
use super::originals::FETCH_IDLE;
use super::{ns_string, reason};

/// Names LightCraft's settings among edits in Photos (`PHAdjustmentData.formatIdentifier`). Never changes.
pub(super) const EDIT_FORMAT: &str = "io.github.gustavw.lightcraft.develop";

pub(super) fn named(id: &str) -> Result<Retained<PHAsset>, EditError> {
    assets_named(&[id.to_owned()]).into_iter().next().ok_or(EditError::NotFound)
}

/// The adjustment's time and format tell one edit or revert from the next. Read from `asset` as
/// it was fetched, so fetch it anew to see what holds now.
pub(super) fn revision(asset: &PHAsset) -> (String, bool) {
    // SAFETY: PHAsset getters without arguments (macOS 15; the guard has checked for a later one): an
    // NSInteger enum, a nullable NSDate and a nullable NSString (PHAsset.h).
    let (state, at, format): (isize, Option<Retained<NSDate>>, _) =
        unsafe { (msg_send![asset, adjustmentsState], msg_send![asset, adjustmentTimestamp], asset.adjustmentFormatIdentifier()) };
    let at = at.map(|d| d.timeIntervalSince1970().to_bits()).unwrap_or_default();
    // 0 is no adjustment and 3 the camera's own. Any other counts as an edit, one this code doesn't know too.
    (format!("{state}:{at:x}:{}", format.map(|f| f.to_string()).unwrap_or_default()), !matches!(state, 0 | 3))
}

/// What Photos made of an editing request, handed from its handler to the waiting thread.
pub(super) struct Handed<T>(T);

// SAFETY: made in the completion handler and from then on used by the waiting thread only. Apple
// documents filling an editing output on a background queue.
unsafe impl<T> Send for Handed<T> {}

pub(super) enum Step<T> {
    Progress,
    Done(Result<Handed<T>, String>),
}

/// Ask for the editing input of `asset`, from iCloud when needed. `take` runs in the handler.
pub(super) fn editing<T: 'static>(
    asset: &PHAsset,
    cancel: &AtomicBool,
    take: impl Fn(&PHContentEditingInput) -> T + 'static,
) -> Result<T, EditError> {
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
pub(super) fn output(
    asset: &PHAsset,
    picture: &Path,
    settings: &Settings,
    cancel: &AtomicBool,
) -> Result<Retained<PHContentEditingOutput>, EditError> {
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
