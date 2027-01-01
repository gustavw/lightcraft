//! Linked libraries: photos that another program or service keeps, browsed in place
//! (docs/photo-provider-design.md).
//!
//! A [`provider`] gives the photos; Apple Photos is one. Each has a LightCraft library of its own,
//! the *linked library*. It holds records only: each asset is an ordinary photo whose path is where
//! a cache would put its original, so LightCraft treats it as a photo on an unplugged drive and
//! shows its smart preview. That preview is a *stand-in*, the picture the provider gives, made when
//! a photo is first shown.
//!
//! * An asset's identifier is part of its record's path ([`asset_of`]): the catalog alone says
//!   which photo is which asset, and no second list can disagree with it.
//! * [`state`] and [`records`] are what every part builds on: the file beside the catalog, and which photo is which asset.
//! * [`known`] has what is known of the open library, so that nothing is read or looked for twice. [`session`] holds it
//!   for the session, with what waits to be sent.
//! * [`sync`] turns what the provider says into catalog changes. The provider wins for what it
//!   stores; picks, rejects and colour labels are LightCraft's own.
//! * [`worker`] talks to the provider on threads of its own, never the window's.
//! * [`edit`] opens a photo for developing, saves the edit to the provider and reverts it.
//! * [`send`] sends ratings, words and albums that were changed here.
//! * [`journal`] keeps the values those replaced, to put them back.
//! * [`receipts`] notes every change that is asked of a provider, and its answer.
//! * [`policy`] lets only commands through that make sense here.

#[cfg(not(target_arch = "wasm32"))]
pub mod cache;
#[cfg(not(target_arch = "wasm32"))]
pub mod cull;
pub mod edit;
#[cfg(not(target_arch = "wasm32"))]
mod follow;
mod hidden;
pub mod journal;
mod known;
#[cfg(not(target_arch = "wasm32"))]
mod pictures;
pub mod policy;
#[cfg(not(target_arch = "wasm32"))]
pub mod receipts;
mod records;
pub mod send;
mod session;
mod state;
mod status;
pub mod sync;
#[cfg(not(target_arch = "wasm32"))]
pub mod worker;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lightcraft_catalog::{Album, Catalog, Photo, Source};

pub use lightcraft_provider as provider;
use provider::{Info, Provider};
use records::Records;
pub use session::Linked;
pub use state::State;
pub(crate) use status::status;

use crate::{EngineError, Session};

/// The name of the time zone in which [`crate::import::local_civil`] gives dates; empty when it has none.
fn zone_name() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    let name = jiff::tz::TimeZone::system().iana_name().unwrap_or_default().to_owned();
    #[cfg(target_arch = "wasm32")]
    let name = String::new();
    name
}

/// How a linked library's folder name starts; the provider's name follows. A library is linked by
/// this or by its [`STATE_FILE`], so that losing either doesn't turn it into an ordinary library.
const PREFIX: &str = "Linked Library - ";
/// What a linked library keeps beside the catalog ([`State`]).
pub const STATE_FILE: &str = "linked.json";
/// Where originals would be, in the library's folder.
const ORIGINALS: &str = "Linked Originals";
/// Where fetched originals are, in the library's folder. A record points here only while its photo
/// is developed ([`edit`]): otherwise it is shown as the provider shows it.
const FETCHED: &str = "Fetched Originals";

/// The album that shows the provider's favourites, which are a mark there and no album.
const FAVOURITES: &str = "favourites";

/// Where the linked library of a provider goes: beside the default library.
pub fn dir_for(info: &Info) -> Option<PathBuf> {
    Some(crate::library::default_dir()?.parent()?.join(folder_name(info)))
}

/// The name of a provider's linked library's folder.
pub fn folder_name(info: &Info) -> String {
    format!("{PREFIX}{}", plain_name(&info.name))
}

/// Whether the library at `dir` is a linked library.
pub fn is_linked_dir(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with(PREFIX)) || dir.join(STATE_FILE).exists()
}

/// The open linked library's folder; `None` when another library, or none, is open.
pub fn linked(s: &Session) -> Option<&Path> {
    s.library.as_ref().filter(|l| l.on_disk && is_linked_dir(&l.dir)).map(|l| l.dir.as_path())
}

/// The provider of the linked library at `dir`, when it is registered in this program.
pub fn provider_of(s: &Session, dir: &Path) -> Option<Arc<dyn Provider>> {
    let noted = State::load(dir).provider;
    let is = |p: &&Arc<dyn Provider>| {
        let info = p.info();
        if noted.is_empty() { dir.file_name().is_some_and(|n| *n == *folder_name(&info)) } else { info.id == noted }
    };
    s.linked.providers.iter().find(is).cloned()
}

/// What to call the provider of the linked library at `dir`, registered or not.
pub fn name_of(dir: &Path) -> String {
    let named = Some(State::load(dir).name).filter(|n| !n.is_empty());
    let folder = || dir.file_name()?.to_string_lossy().strip_prefix(PREFIX).map(str::to_owned);
    named.or_else(folder).unwrap_or_else(|| "the other program".into())
}

fn none_open() -> EngineError {
    EngineError::Other("no linked library is open".into())
}

/// Whether two positions are the same but for rounding.
fn same_place(a: Option<(f64, f64)>, b: Option<(f64, f64)>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6,
        (a, b) => a == b,
    }
}

/// How many folders `album` is in.
fn depth(cat: &Catalog, album: &Album) -> usize {
    // (bounded: a loop in a damaged catalog must not hang this)
    std::iter::successors(album.parent, |id| cat.album(*id)?.parent).take(1_000).count()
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

/// `name`, which comes from a provider, as one plain file name.
fn plain_name(name: &str) -> String {
    let plain: String = name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c }).collect();
    if plain.trim_matches('.').is_empty() { "original".to_owned() } else { plain }
}

/// The folder of the fetched originals.
pub fn fetched_dir(library: &Path) -> PathBuf {
    library.join(FETCHED)
}

/// Where the fetched original of `photo` is, or goes.
pub fn fetched_path(library: &Path, photo: &Photo) -> Option<PathBuf> {
    Some(fetched_dir(library).join(encode(&asset_of(photo)?)).join(plain_name(&photo.file_name)))
}

/// The file to read `photo`'s own data from: its fetched original, when there is one.
pub(crate) fn readable(s: &Session, photo: &Photo) -> Option<String> {
    let file = fetched_path(linked(s)?, photo)?;
    file.exists().then(|| file.to_string_lossy().into_owned())
}

/// The path of the record of asset `id`, whose original is `file_name`.
fn original_path(library: &Path, id: &str, file_name: &str) -> PathBuf {
    let plain = plain_name(file_name);
    let id = encode(id);
    let shard = id.get(..2).unwrap_or("00").to_owned();
    library.join(ORIGINALS).join(shard).join(id).join(plain)
}

/// The asset a linked library's photo stands for.
pub fn asset_of(photo: &Photo) -> Option<String> {
    let Source::File { path } = &photo.source else { return None };
    let folder = Path::new(path).parent()?;
    // <library>/ORIGINALS/<shard>/<id>/<name>, or <library>/FETCHED/<id>/<name> while it is developed
    let above = folder.parent()?;
    let ours = above.file_name()? == FETCHED || above.parent()?.file_name()? == ORIGINALS;
    ours.then(|| decode(folder.file_name()?.to_str()?)).flatten()
}

/// What to say instead of a file error when the original of a linked library's photo is not here.
pub(crate) fn unread_note(s: &Session, photo: &Photo) -> Option<String> {
    let name = name_of(linked(s).filter(|_| asset_of(photo).is_some())?);
    Some(format!("The original is in {name} and has not been fetched. Use Photo > Metadata > Fetch Originals to read it."))
}

/// The stand-in file of `photo`, in the open linked library.
pub fn stand_in_path(s: &Session, photo: &Photo) -> Option<PathBuf> {
    asset_of(photo)?;
    Some(crate::smart::sharded_file_path(s.media.smart_dir.as_deref()?, photo))
}

/// A stand-in made from the encoded picture a provider gave.
pub fn stand_in(picture: &[u8]) -> Result<Vec<u8>, String> {
    let picture = lightcraft_codecs::decode(picture, Default::default()).map_err(|e| e.to_string())?;
    crate::smart::encode(&picture.into_working(), None)
}

/// A small picture a provider gave, as a grid's thumbnails are made from.
#[cfg(not(target_arch = "wasm32"))]
fn small(picture: &[u8]) -> Result<Arc<lightcraft_raster::Rgb32f>, String> {
    use lightcraft_raster::resample::{Filter, fit};
    let picture = lightcraft_codecs::decode(picture, Default::default()).map_err(|e| e.to_string())?.into_working();
    let edge = crate::media::SourceLevel::Thumb.max_edge();
    // (a provider may give a larger one than it was asked for)
    let fits = picture.width.max(picture.height) <= edge;
    Ok(Arc::new(if fits { picture } else { fit(&picture, edge, edge, Filter::Lanczos3) }))
}

/// A stand-in was just written to `file`: what was known about it no longer holds.
#[cfg(not(target_arch = "wasm32"))]
pub fn stand_in_made(s: &Session, file: &Path) {
    s.media.smart_availability.invalidate(&[file.to_path_buf()]);
}

#[cfg(not(target_arch = "wasm32"))]
impl Session {
    /// The size to make the thumbnail of `id` in, for a view that wants `size` pixels: a larger one that is kept does as
    /// well. `None`: there is nothing to make it from before its provider has given a picture.
    pub fn linked_thumb_size(&mut self, id: lightcraft_catalog::PhotoId, size: usize) -> Option<usize> {
        let size = crate::media::thumb_bucket(size);
        if let Some(kept) = crate::media::THUMB_SIZES.into_iter().find(|s| *s >= size && self.keeps_linked_thumb(id, *s)) {
            return Some(kept);
        }
        let there = self.media.has_source(id, crate::media::SourceLevel::Thumb)
            || self.catalog.photo(id).and_then(|p| stand_in_path(self, p)).is_none_or(|file| file.exists());
        there.then_some(size)
    }

    fn keeps_linked_thumb(&mut self, id: lightcraft_catalog::PhotoId, size: usize) -> bool {
        self.queued_thumb_job(id, size).is_some_and(|job| job.cache_reads().any(|(cache, key)| cache.dims(key).is_some()))
    }

    /// What makes the thumbnail of `id`, `size` pixels, before anything shows it ([`worker::Live::keep`]); `None` when
    /// there is one of any size.
    pub fn linked_thumb_ahead(&mut self, id: lightcraft_catalog::PhotoId, size: usize) -> Option<crate::media::RenderJob> {
        let kept = crate::media::THUMB_SIZES.into_iter().any(|s| self.keeps_linked_thumb(id, s));
        if kept { None } else { self.queued_thumb_job(id, size) }
    }

    /// Have the thumbnails of `id` made from `picture`, which its provider gave.
    pub fn use_linked_small(&mut self, id: lightcraft_catalog::PhotoId, picture: Arc<lightcraft_raster::Rgb32f>) {
        self.media.insert(id, crate::media::SourceLevel::Thumb, picture);
    }
}

#[cfg(test)]
mod tests;
