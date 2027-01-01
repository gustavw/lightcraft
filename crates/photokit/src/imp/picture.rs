//! The picture that Photos shows of a photo.

use std::sync::mpsc;

use block2::RcBlock;
use objc2_app_kit::NSImage;
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSDictionary, NSError};
use objc2_photos::{
    PHAsset, PHImageContentMode, PHImageErrorKey, PHImageManager, PHImageRequestOptions, PHImageRequestOptionsDeliveryMode,
    PHImageRequestOptionsResizeMode,
};

use super::reason;

/// A picture no larger than this is a thumbnail: what Photos has on this Mac will do for it, if it isn't much smaller.
const THUMBNAIL: u32 = 512;

/// The picture of `asset`, edits included, about `long_edge` pixels: an encoded image file.
///
/// iCloud is asked last for a thumbnail. Photos keeps a small picture of every photo on the Mac, and to scroll through
/// a library must not download it.
pub(super) fn picture(asset: &PHAsset, long_edge: u32) -> Result<Vec<u8>, String> {
    let here = if long_edge <= THUMBNAIL { picture_here(asset, long_edge) } else { None };
    here.map_or_else(|| ask(asset, long_edge, PHImageRequestOptionsDeliveryMode::HighQualityFormat, true).map(|(data, _)| data), Ok)
}

/// The same from what is on this Mac, somewhat smaller perhaps. `None`: iCloud would have to be asked.
pub(super) fn picture_here(asset: &PHAsset, long_edge: u32) -> Option<Vec<u8>> {
    use PHImageRequestOptionsDeliveryMode as Mode;
    if let Ok((data, _)) = ask(asset, long_edge, Mode::HighQualityFormat, false) {
        return Some(data);
    }
    // SAFETY: getters without arguments returning integers.
    let whole = unsafe { asset.pixelWidth().max(asset.pixelHeight()) } as f64;
    let (data, edge) = ask(asset, long_edge, Mode::FastFormat, false).ok()?;
    (edge >= f64::from(long_edge).min(whole) * 0.6).then_some(data)
}

/// Ask Photos once: an encoded image, and its long edge.
fn ask(asset: &PHAsset, long_edge: u32, mode: PHImageRequestOptionsDeliveryMode, network: bool) -> Result<(Vec<u8>, f64), String> {
    // SAFETY: `new` makes default options and the setters take bools and declared enum values.
    // Synchronous: the handler is called once, before the request returns.
    let options = unsafe {
        let o = PHImageRequestOptions::new();
        o.setSynchronous(true);
        o.setNetworkAccessAllowed(network);
        o.setDeliveryMode(mode);
        o.setResizeMode(PHImageRequestOptionsResizeMode::Fast);
        o
    };
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |image: *mut NSImage, info: *mut NSDictionary| {
        // SAFETY: each is nil or a valid object that lives for the call. The info's error
        // key is documented to hold an NSError.
        let answer = unsafe {
            match image.as_ref().and_then(|i| Some((i.TIFFRepresentation()?, i.size()))) {
                Some((data, size)) => Ok((data.to_vec(), size.width.max(size.height))),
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
            asset,
            CGSize { width: edge, height: edge },
            PHImageContentMode::AspectFit,
            Some(&options),
            &handler,
        );
    }
    rx.try_recv().unwrap_or_else(|_| Err("no answer".to_owned()))
}
