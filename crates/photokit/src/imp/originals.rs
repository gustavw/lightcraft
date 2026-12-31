//! The files of an asset, and their download.

use std::io::Write;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use block2::RcBlock;
use lightcraft_provider::FetchError;
use objc2::rc::Retained;
use objc2_foundation::{NSData, NSError};
use objc2_photos::{PHAsset, PHAssetResource, PHAssetResourceManager, PHAssetResourceRequestOptions, PHAssetResourceType, PHPhotosError};

use super::reason;

/// How long a download may be silent.
pub(super) const FETCH_IDLE: Duration = Duration::from_secs(120);
/// The same when only this Mac is asked.
pub(super) const LOOK_IDLE: Duration = Duration::from_secs(10);

pub(super) type Resource = Retained<PHAssetResource>;

pub(super) fn resource_name(r: &Resource) -> String {
    // SAFETY: a getter without arguments returning a non-null NSString.
    unsafe { r.originalFilename() }.to_string()
}

/// The asset's originals: the main one, and the raw one of a RAW+JPEG pair, which Photos keeps as
/// an alternate resource.
pub(super) fn originals(asset: &PHAsset) -> (Option<Resource>, Option<Resource>) {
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
pub(super) enum Part {
    Data(Vec<u8>),
    Progress(f64),
    /// The request ended: `None` when it succeeded.
    Done(Option<FetchError>),
}

/// Why a download failed.
pub(super) fn fetch_error(error: &NSError) -> FetchError {
    let cloud = error.domain().to_string() == "PHPhotosErrorDomain" && error.code() == PHPhotosError::NetworkAccessRequired.0;
    if cloud { FetchError::NotHere } else { FetchError::Failed(reason(error)) }
}

/// Takes nothing: the first bytes to arrive end the download.
pub(super) struct Enough;

impl Write for Enough {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("enough"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `network`: whether iCloud may be used.
pub(super) fn download(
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

/// Which of an asset's originals is the main one and which the raw, for a RAW+JPEG pair: the file
/// that is not a finished picture is the raw, whichever way round Photos lists them.
fn pair<T>(main: T, alternate: T, name: impl Fn(&T) -> String) -> (T, T) {
    let finished = |t: &T| {
        let name = name(t).to_lowercase();
        [".jpg", ".jpeg", ".heic", ".heif"].iter().any(|e| name.ends_with(e))
    };
    if finished(&alternate) && !finished(&main) { (alternate, main) } else { (main, alternate) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_raw_of_a_pair_is_found_whichever_is_listed_first() {
        let raw = |a: &'static str, b| super::pair(a, b, |n| n.to_string()).1;
        assert_eq!([raw("P1.JPG", "P1.RW2"), raw("P1.RW2", "P1.JPG"), raw("I.HEIC", "I.DNG")], ["P1.RW2", "P1.RW2", "I.DNG"]);
    }
}
