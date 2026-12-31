//! Find Likely Duplicates: photos that look the same, whenever they were taken.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lightcraft_catalog::{Photo, PhotoId};
use serde_json::{Value, json};

use super::{Content, Reads, Signature, SourceLevel, bad, content_key, keep, measure};
use crate::{Result, Session};

/// A search for likely duplicates.
#[derive(Debug)]
pub struct Duplicates {
    shots: Vec<Shot>,
    /// The signatures known when it was planned.
    known: HashMap<String, [f32; 64]>,
    min: f32,
    filter: bool,
}

#[derive(Debug)]
struct Shot {
    id: PhotoId,
    /// The photo it is a virtual copy of, or itself.
    of: PhotoId,
    content: String,
    proportions: f64,
}

/// What [`group`] found.
#[derive(Debug, Default)]
pub struct Groups {
    groups: Vec<Vec<PhotoId>>,
    unread: usize,
}

/// The most photos compared with each other: the time grows with the square of it.
const MOST: usize = 20_000;

/// The likeness that `library.findDuplicates` with `p` asks for among `count` photos, or why it can't run.
pub fn duplicates_wanted(p: &Value, count: usize) -> Result<f32> {
    const C: &str = "library.findDuplicates";
    if count > MOST {
        return Err(bad(C, format!("choose an album, or at most {MOST} photos")));
    }
    match p.get("similarity") {
        None | Some(Value::Null) => Ok(0.985),
        Some(v) => {
            let wanted = v.as_f64().filter(|v| (0.0..=1.0).contains(v));
            Ok(wanted.ok_or_else(|| bad(C, "`similarity` must be a number from 0 to 1"))? as f32)
        }
    }
}

/// What has to be read of `photos`, once for each content not known yet.
fn contents(s: &mut Session, photos: &[Arc<Photo>]) -> Vec<Content> {
    let mut rest: Vec<Content> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for photo in photos {
        let key = content_key(photo);
        if s.signatures.contains_key(&key) {
            continue;
        }
        let source = s.media.source_ref(photo, SourceLevel::Thumb);
        match at.get(&key).and_then(|i| rest.get_mut(*i)) {
            Some(content) => content.sources.push(source),
            None => {
                at.insert(key.clone(), rest.len());
                rest.push(Content { key, sources: vec![source] });
            }
        }
    }
    rest
}

/// [`super::plan`] for `library.findDuplicates`.
pub fn plan_duplicates(s: &mut Session, p: &Value) -> Result<(Duplicates, Reads)> {
    let filter = p.get("filter").and_then(Value::as_bool).unwrap_or(true);
    let asked = if p.get("ids").is_some() || s.selection.ids.len() > 1 { s.targets(p)? } else { s.visible_cloned() };
    let mut seen = HashSet::new();
    let photos = asked.iter().filter_map(|id| s.catalog.photo(*id)).filter(|p| !p.deleted && !p.is_video() && seen.insert(p.id));
    let photos: Vec<_> = photos.cloned().collect();
    let min = duplicates_wanted(p, photos.len())?;
    let rest = contents(s, &photos);
    let shot = |p: &Arc<Photo>| Shot {
        id: p.id,
        of: p.copy_of.unwrap_or(p.id),
        content: content_key(p),
        proportions: f64::from(p.width.max(1)) / f64::from(p.height.max(1)),
    };
    let shots: Vec<Shot> = photos.iter().map(shot).collect();
    let known = shots.iter().filter_map(|p| Some((p.content.clone(), *s.signatures.get(&p.content)?))).collect();
    Ok((Duplicates { shots, known, min, filter }, Reads { me: None, rest }))
}

/// Compare the photos of `search` with each other, with what was known and what [`measure`] `found`. It takes a while
/// for many, so not on the window's thread. Once `cancel` is set it finds nothing more.
pub fn group(search: &Duplicates, found: &[Signature], cancel: &AtomicBool) -> Groups {
    use rayon::prelude::*;
    let found: HashMap<&str, &[f32; 64]> = found.iter().map(|(key, v)| (key.as_str(), v)).collect();
    let look = |p: &Shot| found.get(p.content.as_str()).copied().or_else(|| search.known.get(&p.content)).copied();
    let known: Vec<(&Shot, [f32; 64])> = search.shots.iter().filter_map(|p| Some((p, look(p)?))).collect();
    // (a virtual copy is no duplicate of its photo)
    let alike = |a: &(&Shot, [f32; 64]), b: &(&Shot, [f32; 64])| {
        a.0.of != b.0.of && (a.0.proportions / b.0.proportions - 1.0).abs() < 0.02 && lightcraft_pipeline::cull::similarity(&a.1, &b.1) >= search.min
    };
    // what is like one of a group is in the group
    let mut lead: Vec<usize> = (0..known.len()).collect();
    fn first(lead: &mut [usize], mut i: usize) -> usize {
        while lead[i] != i {
            lead[i] = lead[lead[i]];
            i = lead[i];
        }
        i
    }
    for (i, a) in known.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let like: Vec<usize> = (i + 1..known.len()).into_par_iter().with_min_len(1024).filter(|j| alike(a, &known[*j])).collect();
        for j in like {
            let (a, b) = (first(&mut lead, i), first(&mut lead, j));
            lead[a.max(b)] = a.min(b);
        }
    }
    let mut groups: BTreeMap<usize, Vec<PhotoId>> = Default::default();
    for (i, photo) in known.iter().enumerate() {
        groups.entry(first(&mut lead, i)).or_default().push(photo.0.id);
    }
    groups.retain(|_, g| g.len() > 1);
    Groups { groups: groups.into_values().collect(), unread: search.shots.len().saturating_sub(known.len()) }
}

/// The answer of `library.findDuplicates`, and the view filtered to the photos found.
pub fn show_duplicates(s: &mut Session, search: &Duplicates, found: Groups) -> Result<Value> {
    let Groups { mut groups, unread } = found;
    // (one may have been deleted meanwhile)
    groups.iter_mut().for_each(|g| g.retain(|id| s.catalog.photo(*id).is_some_and(|p| !p.deleted)));
    groups.retain(|g| g.len() > 1);
    if search.filter {
        s.shelved_filter = None;
        s.filter.only = groups.iter().flatten().copied().collect();
        // (an empty `only` would mean "no constraint")
        s.filter.only_none = s.filter.only.is_empty();
    }
    let ids = |g: &Vec<PhotoId>| g.iter().map(|id| id.0).collect::<Vec<_>>();
    Ok(json!({"groups": groups.iter().map(ids).collect::<Vec<_>>(), "unread": unread}))
}

pub fn run_duplicates(s: &mut Session, p: &Value) -> Result<Value> {
    let (search, reads) = plan_duplicates(s, p)?;
    let go_on = AtomicBool::new(false);
    let found = measure(reads, &go_on, &|_| {});
    let groups = group(&search, &found, &go_on);
    keep(s, found);
    show_duplicates(s, &search, groups)
}

#[cfg(test)]
mod tests {
    use lightcraft_catalog::{Op, Source};
    use lightcraft_raster::Rgb32f;

    use super::*;

    /// Photos `/p/<name>.jpg`: odd numbers get brighter to the right, the others downwards, and `e7` can't be read.
    fn session(names: &[&str]) -> Session {
        let mut s = Session::new();
        for (i, name) in names.iter().enumerate() {
            let source = Source::File { path: format!("/p/{name}.jpg") };
            let p = Photo::new(PhotoId(i as u64 + 1), source, &format!("{name}.jpg"), "JPEG", 64, 64, "2026-01-01T00:00:00");
            s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        s.media.file_loader = Some(Arc::new(|path: &str, _, _| {
            if path.contains("e7") {
                return Err("gone".into());
            }
            let across = path.bytes().filter(u8::is_ascii_digit).any(|b| b % 2 == 1);
            let image = Rgb32f::from_fn(64, 64, |x, y| [if across { x } else { y } as f32 / 64.0; 3]);
            Ok((image, Default::default()))
        }));
        s
    }

    #[test]
    fn likely_duplicates_are_grouped_whenever_they_were_taken_and_nothing_is_marked() {
        let mut s = session(&["a1", "b2", "c3", "d5", "e7"]);
        let op = |id, captured: &str| Op::SetCaptured { id: PhotoId(id), captured: Some(captured.into()) };
        s.catalog.apply(op(3, "2020-05-01T12:00:00")).unwrap();
        // the same look in other proportions is another picture
        let narrow = Op::SetContent {
            id: PhotoId(4),
            width: 32,
            height: 64,
            file_size: 0,
            content_hash: None,
            preview_only: None,
            preview_checked: String::new(),
        };
        s.catalog.apply(narrow).unwrap();
        let was = s.catalog.clone();
        let r = s.execute("library.findDuplicates", &json!({})).unwrap();
        assert_eq!(r, json!({"groups": [[3, 1]], "unread": 1}));
        assert_eq!(s.visible().len(), 2);
        assert!(was.photos().eq(s.catalog.photos()));
        // among those named only, and none is an answer too
        let r = s.execute("library.findDuplicates", &json!({"ids": [1, 2]})).unwrap();
        assert_eq!((r["groups"].clone(), s.visible().len()), (json!([]), 0));
        assert!(s.execute("library.findDuplicates", &json!({"similarity": 2})).is_err());
    }
}
