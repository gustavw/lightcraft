//! The values that changes made here replaced at the provider, kept so that they can be put back after a restart
//! (docs/photo-provider-design.md, 13).
//!
//! An entry is written before its change is sent: without it, nothing is sent. Whether an entry can be put back is
//! seen from the catalog and not noted: a value goes back only while the one that replaced it is still there, and an
//! album only while there is none of its name and place that holds its photos. So what was changed again since, there or here, is never overwritten, and
//! nothing is put back twice. Undo, Redo and putting back write no entry: what they replace is in one already.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use lightcraft_catalog::{Album, AlbumId, Catalog, Op, Photo, PhotoId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{asset_of, linked};
use crate::import::{local_civil, local_instant};
use crate::{EngineError, Result, Session};

/// The command that puts values back.
pub const PUT_BACK: &str = "linkedLibrary.putBack";
/// In a linked library's folder, an [`Entry`] a line.
const FILE: &str = "linked-changes.jsonl";
/// When the file is longer, the oldest entries go until it is half as long.
const MOST_BYTES: usize = 32 << 20;

/// What one command replaced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    id: u64,
    /// By this computer's clock.
    at: String,
    command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    photos: Vec<PhotoWas>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    albums: Vec<AlbumWas>,
}

/// The value before and the one that replaced it.
type Replaced<T> = Option<(T, T)>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct PhotoWas {
    asset: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    rating: Replaced<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    caption: Replaced<String>,
    /// Keywords that went and that came.
    #[serde(skip_serializing_if = "Option::is_none")]
    keywords: Option<(Vec<String>, Vec<String>)>,
    /// Seconds since 1970.
    #[serde(skip_serializing_if = "Option::is_none")]
    captured: Replaced<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gps: Replaced<Option<(f64, f64)>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct AlbumWas {
    /// The catalog's number for it.
    id: u64,
    name: String,
    #[serde(flatten)]
    was: Was,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "was", rename_all = "camelCase")]
enum Was {
    Deleted {
        folder: bool,
        parent: Option<u64>,
        photos: Vec<String>,
    },
    Renamed {
        from: String,
    },
    /// Photos that went and that came.
    Holding {
        went: Vec<String>,
        came: Vec<String>,
    },
}

fn missing<T: Clone + PartialEq>(from: &[T], of: &[T]) -> Vec<T> {
    from.iter().filter(|x| !of.contains(x)).cloned().collect()
}

fn assets(cat: &Catalog, photos: &[PhotoId], but: &[PhotoId]) -> Vec<String> {
    let but: HashSet<&PhotoId> = but.iter().collect();
    photos.iter().filter(|p| !but.contains(p)).filter_map(|p| asset_of(cat.photo(*p)?)).collect()
}

fn instant(photo: &Photo) -> Option<i64> {
    photo.captured.as_deref().and_then(local_instant)
}

/// Whether the clock shows this time twice, when summer time ends: which of the two it was is not in the catalog.
fn shown_twice(captured: &str) -> bool {
    local_instant(captured).is_some_and(|at| [1_800, 3_600].iter().any(|later| local_civil(at + later) == captured))
}

fn photo_was(old: &Photo, now: &Photo) -> Option<PhotoWas> {
    let (a, b) = (&old.meta, &now.meta);
    let words = (missing(&a.keywords, &b.keywords), missing(&b.keywords, &a.keywords));
    let was = PhotoWas {
        rating: (old.rating != now.rating).then_some((old.rating, now.rating)),
        caption: (a.caption != b.caption).then(|| (a.caption.clone(), b.caption.clone())),
        keywords: (words != Default::default()).then_some(words),
        // (one without a time can't be made so again)
        captured: instant(old).zip(instant(now)).filter(|(a, b)| a != b),
        gps: (a.gps != b.gps).then_some((a.gps, b.gps)),
        ..PhotoWas::default()
    };
    if was == PhotoWas::default() {
        return None;
    }
    Some(PhotoWas { asset: asset_of(now)?, name: now.file_name.clone(), ..was })
}

fn albums_were(was: &Catalog, now: &Catalog) -> Vec<AlbumWas> {
    let mut out = Vec::new();
    for old in was.albums() {
        let mut add = |was| out.push(AlbumWas { id: old.id.0, name: old.name.clone(), was });
        let Some(album) = now.album(old.id) else {
            add(Was::Deleted { folder: old.folder, parent: old.parent.map(|p| p.0), photos: assets(was, &old.photos, &[]) });
            continue;
        };
        if album.name != old.name {
            out.push(AlbumWas { id: old.id.0, name: album.name.clone(), was: Was::Renamed { from: old.name.clone() } });
        } else if album.photos != old.photos {
            let (went, came) = (assets(was, &old.photos, &album.photos), assets(now, &album.photos, &old.photos));
            if !(went.is_empty() && came.is_empty()) {
                add(Was::Holding { went, came });
            }
        }
    }
    out
}

/// Note what command `id`, which made `now` of `was`, replaced. Before any of it is sent.
pub(super) fn note(library: &Path, id: &str, was: &Catalog, now: &Catalog) -> std::io::Result<()> {
    if matches!(id, "edit.undo" | "edit.redo" | PUT_BACK) {
        return Ok(());
    }
    let changed = |p: &std::sync::Arc<Photo>| was.photo(p.id).filter(|old| !std::sync::Arc::ptr_eq(old, p)).and_then(|old| photo_was(old, p));
    let (photos, albums) = (now.photos().filter_map(changed).collect::<Vec<_>>(), albums_were(was, now));
    if photos.is_empty() && albums.is_empty() {
        return Ok(()); // only something new
    }
    let twice = |p: &PhotoWas| p.captured.is_some_and(|(was, _)| shown_twice(&local_civil(was)));
    if let Some(p) = photos.iter().find(|p| twice(p)) {
        let why = "it was taken in the hour that the clock shows twice, and its time could not be put back exactly";
        return Err(std::io::Error::other(format!("{}: {why}", p.name)));
    }
    // (the time names it: no two commands run in the same microsecond)
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let entry =
        Entry { id: u64::try_from(since.as_micros()).unwrap_or(0), at: crate::import::system_clock(), command: id.to_owned(), photos, albums };
    // on a line of its own, also after one that a crash cut short
    let line = [b"\n", &serde_json::to_vec(&entry)?[..], b"\n"].concat();
    let file = library.join(FILE);
    if std::fs::metadata(&file).is_ok_and(|m| m.len() as usize > MOST_BYTES) {
        shorten(library, read(library)?)?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(file)?;
    file.write_all(&line)?;
    file.sync_data()
}

/// Every line, oldest first. One may hold no [`Entry`]: cut short by a crash, or of a later version. It is kept.
fn read(library: &Path) -> std::io::Result<Vec<Vec<u8>>> {
    match std::fs::read(library.join(FILE)) {
        Ok(bytes) => Ok(bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()).map(<[u8]>::to_vec).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn write(library: &Path, lines: &[Vec<u8>]) -> std::io::Result<()> {
    let part = library.join(format!("{FILE}.part"));
    let mut file = std::fs::File::create(&part)?;
    file.write_all(&lines.join(&b'\n'))?;
    file.write_all(b"\n")?;
    // (it takes the place of every note there is)
    file.sync_all()?;
    std::fs::rename(part, library.join(FILE))
}

/// Drop the oldest, but never the latest.
fn shorten(library: &Path, mut lines: Vec<Vec<u8>>) -> std::io::Result<()> {
    let mut size: usize = lines.iter().map(Vec::len).sum();
    let mut gone = 0;
    while let Some(line) = lines.get(gone).filter(|_| size > MOST_BYTES / 2 && gone + 1 < lines.len()) {
        size = size.saturating_sub(line.len());
        gone += 1;
    }
    write(library, &lines.split_off(gone))
}

/// Keep nothing of the photos `gone`: their owner has hidden them, or no longer shares them.
pub(super) fn forget(library: &Path, gone: &HashSet<String>) -> std::io::Result<()> {
    let mut lines = read(library)?;
    let before = lines.clone();
    lines.retain_mut(|line| {
        let Ok(mut entry) = serde_json::from_slice::<Entry>(line) else {
            let text = String::from_utf8_lossy(line);
            return !gone.iter().any(|asset| text.contains(asset.as_str()));
        };
        let was = entry.clone();
        entry.photos.retain(|p| !gone.contains(&p.asset));
        for album in &mut entry.albums {
            match &mut album.was {
                Was::Deleted { photos, .. } => photos.retain(|a| !gone.contains(a)),
                Was::Holding { went, came } => (went.retain(|a| !gone.contains(a)), came.retain(|a| !gone.contains(a))).0,
                Was::Renamed { .. } => {}
            }
        }
        if entry != was {
            match serde_json::to_vec(&entry) {
                Ok(new) => *line = new,
                Err(_) => return false,
            }
        }
        true
    });
    if lines == before { Ok(()) } else { write(library, &lines) }
}

/// What makes `cat` hold the values of `entry` again, and how many photos and albums that is.
fn back(cat: &Catalog, entry: &Entry, records: &std::collections::HashMap<String, PhotoId>) -> (Vec<Op>, usize, usize) {
    let (mut ops, mut photos, mut albums) = (Vec::new(), 0, 0);
    let there = |asset: &String| records.get(asset).and_then(|id| cat.photo(*id)).filter(|p| !p.deleted && !p.local);
    for was in &entry.photos {
        let Some(p) = there(&was.asset) else { continue };
        let (id, had) = (p.id, ops.len());
        if let Some((old, new)) = was.rating
            && p.rating == new
        {
            ops.push(Op::SetRating { id, rating: old.min(5) });
        }
        if let Some((old, new)) = was.captured
            && instant(p) == Some(new)
        {
            ops.push(Op::SetCaptured { id, captured: Some(local_civil(old)) });
        }
        let mut meta = p.meta.clone();
        if let Some((old, new)) = &was.caption
            && meta.caption == *new
        {
            meta.caption.clone_from(old);
        }
        if let Some((went, came)) = &was.keywords {
            meta.keywords.retain(|k| !came.contains(k));
            meta.keywords.extend(missing(went, &meta.keywords));
        }
        if let Some((old, new)) = was.gps
            && super::sync::same_place(meta.gps, new)
        {
            meta.gps = old;
        }
        if meta != p.meta {
            ops.push(Op::SetMeta { id, meta: Box::new(meta) });
        }
        photos += usize::from(ops.len() > had);
    }
    let ids = |assets: &[String]| assets.iter().filter_map(|a| Some(there(a)?.id)).collect::<Vec<_>>();
    // what each of them is now: itself again, or one like it
    let mut is_now = std::collections::HashMap::new();
    // a folder before what it held
    let mut deleted: Vec<_> = entry.albums.iter().filter(|a| matches!(a.was, Was::Deleted { .. })).collect();
    deleted.sort_by_key(|a| depth(entry, a));
    for was in deleted {
        let Was::Deleted { folder, parent, photos } = &was.was else { continue };
        let id = AlbumId(was.id);
        // in the folder it was in, or at the top when that is gone
        let folder_there = |p: u64| cat.album(AlbumId(p)).filter(|a| a.folder).map(|a| a.id);
        let parent = parent.and_then(|p| is_now.get(&p).copied().or_else(|| folder_there(p)));
        let photos = ids(photos);
        // (made again by hand, or by a change whose answer was lost: nothing would come back with a second one)
        let holds = |a: &Album| {
            let held: HashSet<&PhotoId> = a.photos.iter().collect();
            photos.iter().all(|p| held.contains(p))
        };
        let same = |a: &&Album| a.id == id || (a.name == was.name && a.folder == *folder && a.parent == parent && holds(a));
        if let Some(there) = cat.albums().find(same) {
            is_now.insert(was.id, there.id);
            continue;
        }
        let mut album = Album::new(id, was.name.clone());
        (album.folder, album.parent, album.photos) = (*folder, parent, photos);
        ops.push(Op::AddAlbum { album });
        is_now.insert(was.id, id);
        albums += 1;
    }
    for was in &entry.albums {
        let Some(album) = cat.album(AlbumId(was.id)) else { continue };
        let op = match &was.was {
            Was::Renamed { from } if album.name == was.name => Op::RenameAlbum { id: album.id, name: from.clone() },
            Was::Holding { went, came } => {
                let (went, came) = (ids(went), ids(came));
                let mut photos: Vec<PhotoId> = album.photos.iter().filter(|p| !came.contains(p)).copied().collect();
                photos.extend(missing(&went, &photos));
                if photos == album.photos {
                    continue;
                }
                Op::SetAlbumPhotos { id: album.id, photos }
            }
            _ => continue,
        };
        ops.push(op);
        albums += 1;
    }
    (ops, photos, albums)
}

/// How many of the folders that went with `album` it was in.
fn depth(entry: &Entry, album: &AlbumWas) -> usize {
    let parent = |a: &AlbumWas| if let Was::Deleted { parent, .. } = &a.was { *parent } else { None };
    let up = |a: &&AlbumWas| parent(a).and_then(|p| entry.albums.iter().find(|a| a.id == p));
    std::iter::successors(Some(album), up).take(1_000).count()
}

fn open(s: &Session) -> Result<(Vec<Entry>, std::collections::HashMap<String, PhotoId>)> {
    let library = linked(s).ok_or_else(|| EngineError::Other("no linked library is open".into()))?;
    let lines = read(library).map_err(|e| EngineError::Other(format!("{FILE}: {e}")))?;
    let entries = lines.iter().filter_map(|line| serde_json::from_slice(line).ok()).collect();
    Ok((entries, super::sync::records(&s.catalog)))
}

/// `linkedLibrary.changes`: what can be put back, latest first.
pub(crate) fn list(s: &mut Session, p: &Value) -> Result<Value> {
    let limit = p.get("limit").and_then(Value::as_u64).map_or(100, |n| usize::try_from(n).unwrap_or(usize::MAX));
    let (entries, records) = open(s)?;
    let row = |e: &Entry| {
        let (_, photos, albums) = back(&s.catalog, e, &records);
        let names: Vec<&String> = e.photos.iter().map(|p| &p.name).chain(e.albums.iter().map(|a| &a.name)).take(3).collect();
        let title = crate::cmd::find_command(&e.command).map_or(e.command.as_str(), |c| c.label);
        (photos + albums > 0).then(|| json!({"id": e.id, "at": e.at, "title": title, "photos": photos, "albums": albums, "names": names}))
    };
    Ok(json!({"changes": entries.iter().rev().filter_map(row).take(limit).collect::<Vec<_>>()}))
}

/// `linkedLibrary.putBack {ids}`: one undo step, sent to the provider like any change.
pub(crate) fn put_back(s: &mut Session, p: &Value) -> Result<Value> {
    let bad = |msg: &str| EngineError::BadParams { cmd: PUT_BACK.into(), msg: msg.into() };
    let ids = p.get("ids").and_then(Value::as_array).ok_or_else(|| bad("`ids` must be numbers from linkedLibrary.changes"))?;
    let ids: Vec<u64> = ids.iter().map(|v| v.as_u64().ok_or_else(|| bad("`ids` must be whole numbers"))).collect::<Result<_>>()?;
    let (entries, records) = open(s)?;
    if let Some(id) = ids.iter().find(|id| entries.iter().all(|e| e.id != **id)) {
        return Err(bad(&format!("no change {id}")));
    }
    // each on top of the later ones, as they were made on top of it
    let mut now = s.catalog.clone();
    let (mut all, mut photos, mut albums) = (Vec::new(), 0, 0);
    for entry in entries.iter().rev().filter(|e| ids.contains(&e.id)) {
        let (ops, p, a) = back(&now, entry, &records);
        for op in &ops {
            now.apply(op.clone())?;
        }
        all.extend(ops);
        (photos, albums) = (photos + p, albums + a);
    }
    if all.is_empty() {
        return Err(EngineError::Disabled(PUT_BACK.into(), "all of it has been changed again since, or put back already".into()));
    }
    s.commit("Put Back Earlier Values", Op::Batch { ops: all })?;
    Ok(json!({"photos": photos, "albums": albums}))
}
