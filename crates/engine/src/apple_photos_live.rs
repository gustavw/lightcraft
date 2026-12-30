//! Apple Photos browsed in place (docs/apple-photos-integration.md).
//!
//! Apple Photos gets a LightCraft library of its own, the *companion library*. It holds records
//! only: each asset is an ordinary photo whose path is where a cache would put its original, so
//! LightCraft treats it as a photo on an unplugged drive and shows its smart preview. That
//! preview is a *stand-in*, the picture PhotoKit gives, made when a photo is first shown.
//!
//! * An asset's identifier is part of its record's path ([`asset_of`]): the catalog alone says
//!   which photo is which asset, and no second list can disagree with it.
//! * [`sync`] turns what Photos says into catalog changes. Photos wins for what it stores; picks,
//!   rejects and colour labels are LightCraft's own.
//! * [`worker`] owns the photo library on a thread of its own: no PhotoKit call runs on the UI's.
//! * [`policy`] lets only commands through that make sense here.

pub mod policy;
pub mod sync;
#[cfg(not(target_arch = "wasm32"))]
pub mod worker;

use std::path::{Path, PathBuf};

use lightcraft_catalog::{Photo, Source};

pub use lightcraft_photokit as photokit;

use crate::Session;

/// The companion library's folder name. A library is one by this name or by its [`STATE_FILE`],
/// so that losing either doesn't turn it into an ordinary library.
pub const LIBRARY_NAME: &str = "LightCraft Apple Photos";
/// What the companion library keeps beside the catalog ([`sync::State`]).
pub const STATE_FILE: &str = "applephotos.json";
/// Where originals would be, in the library's folder.
const ORIGINALS: &str = "Apple Photos Originals";

/// Where the companion library goes: beside the default library.
pub fn default_dir() -> Option<PathBuf> {
    Some(crate::library::default_dir()?.parent()?.join(LIBRARY_NAME))
}

/// Whether the library at `dir` is a companion library.
pub fn is_companion_dir(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n == LIBRARY_NAME) || dir.join(STATE_FILE).exists()
}

/// The open companion library's folder; `None` when another library, or none, is open.
pub fn companion(s: &Session) -> Option<&Path> {
    s.library.as_ref().filter(|l| l.on_disk && is_companion_dir(&l.dir)).map(|l| l.dir.as_path())
}

/// `id` as a folder name that [`decode`] turns back.
fn encode(id: &str) -> String {
    id.bytes().fold(String::with_capacity(id.len() + 8), |mut out, b| {
        if b.is_ascii_alphanumeric() || b == b'-' {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
        out
    })
}

fn decode(name: &str) -> Option<String> {
    let mut bytes = name.bytes();
    let mut out = Vec::with_capacity(name.len());
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let hex = [bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
            }
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

/// Where the cache would put the original `file_name` of asset `id`.
fn original_path(library: &Path, id: &str, file_name: &str) -> PathBuf {
    // the name comes from Photos: it must stay one plain file name
    let plain: String = file_name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c }).collect();
    let plain = if plain.trim_matches('.').is_empty() { "original".to_owned() } else { plain };
    let id = encode(id);
    let shard = id.get(..2).unwrap_or("00").to_owned();
    library.join(ORIGINALS).join(shard).join(id).join(plain)
}

/// The asset a companion library's photo stands for.
pub fn asset_of(photo: &Photo) -> Option<String> {
    let Source::File { path } = &photo.source else { return None };
    let folder = Path::new(path).parent()?;
    // <library>/ORIGINALS/<shard>/<id>/<name>
    (folder.parent()?.parent()?.file_name()? == ORIGINALS).then(|| decode(folder.file_name()?.to_str()?)).flatten()
}

/// What to say instead of a file error when an Apple Photos photo's original is not here.
pub(crate) fn unread_note(photo: &Photo) -> Option<String> {
    asset_of(photo).map(|_| "The original is in Apple Photos and has not been fetched, so only what Photos says about it is shown.".into())
}

/// The stand-in file of `photo`, in the open companion library.
pub fn stand_in_path(s: &Session, photo: &Photo) -> Option<PathBuf> {
    asset_of(photo)?;
    Some(crate::smart::sharded_file_path(s.media.smart_dir.as_deref()?, photo))
}

/// A stand-in made from the encoded picture PhotoKit gave.
pub fn stand_in(picture: &[u8]) -> Result<Vec<u8>, String> {
    let picture = lightcraft_codecs::decode(picture, Default::default()).map_err(|e| e.to_string())?;
    crate::smart::encode(&picture.into_working(), None)
}

/// A stand-in was just written to `file`: what was known about it no longer holds.
#[cfg(not(target_arch = "wasm32"))]
pub fn stand_in_made(s: &Session, file: &Path) {
    s.media.smart_availability.invalidate(&[file.to_path_buf()]);
}

#[cfg(test)]
mod tests;
