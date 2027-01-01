//! What programs are told of linked libraries.

use super::linked;
#[cfg(not(target_arch = "wasm32"))]
use super::{cache, edit, fetched_dir, name_of};
use crate::Session;

/// `linkedLibrary.status`.
pub(crate) fn status(s: &mut Session, _: &serde_json::Value) -> crate::Result<serde_json::Value> {
    let providers = s.linked.providers.iter().map(|p| {
        let info = p.info();
        serde_json::json!({"id": info.id, "name": info.name, "reason": p.available().err()})
    });
    let mut out = serde_json::json!({"providers": providers.collect::<Vec<_>>(), "open": linked(s).is_some()});
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(library) = linked(s) {
        let (count, bytes) = cache::usage(&fetched_dir(library));
        let limit = s.linked_originals_limit().unwrap_or(cache::DEFAULT_LIMIT);
        out["provider"] = name_of(library).into();
        out["library"] = library.to_string_lossy().into();
        out["photos"] = s.catalog.photos().filter(|p| !p.deleted).count().into();
        let open = s.catalog.photos().filter(|p| edit::is_open(p));
        out["developing"] = open.map(|p| serde_json::json!({"id": p.id.0, "unsaved": s.unsaved_linked(p.id)})).collect::<Vec<_>>().into();
        out["receipts"] = serde_json::json!(super::receipts::summary(library));
        out["sending"] = s.linked_waiting().into();
        out["fetched"] = serde_json::json!({"originals": count, "bytes": bytes, "limit": limit});
    }
    Ok(out)
}
