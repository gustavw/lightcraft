//! The two searches that read on a worker thread, and what is said of what they found.

use std::sync::atomic::AtomicBool;

use lightcraft_engine::cmd::similar;
use serde_json::Value;

pub(super) const DUPLICATES: &str = "library.findDuplicates";

/// What is searched for.
pub(super) enum Search {
    Similar(similar::Search),
    Duplicates(similar::Duplicates),
}

impl Search {
    /// What takes long, on the worker thread.
    pub(super) fn compare(&self, found: &[similar::Signature], cancel: &AtomicBool) -> similar::Groups {
        match self {
            Self::Similar(_) => similar::Groups::default(),
            Self::Duplicates(search) => similar::group(search, found, cancel),
        }
    }
    pub(super) fn apply(&self, s: &mut lightcraft_engine::Session, groups: similar::Groups) -> lightcraft_engine::Result<Value> {
        match self {
            Self::Similar(search) => similar::apply(s, search),
            Self::Duplicates(search) => similar::show_duplicates(s, search, groups),
        }
    }
}

pub fn similar_text(n: usize) -> String {
    crate::i18n::tr_format!("{n} similar photo{} · View → Clear Filters to see all", if n == 1 { "" } else { "s" }, n = n)
}

pub fn duplicates_text(answer: &Value) -> String {
    let groups = answer["groups"].as_array().map(Vec::as_slice).unwrap_or_default();
    let n: usize = groups.iter().filter_map(Value::as_array).map(Vec::len).sum();
    let text = crate::i18n::tr_format!(
        "Photos that look the same: {n}, in groups: {groups} · View → Clear Filters to see all",
        n = n,
        groups = groups.len()
    );
    left_out(text, answer["unread"].as_u64().unwrap_or(0))
}

/// `text`, and how many photos it is not about: never as if all of them had been looked at.
pub fn left_out(text: String, unread: u64) -> String {
    if unread == 0 {
        return text;
    }
    let more = crate::i18n::tr_format!("Left out, as their pictures could not be read: {n}", n = unread);
    format!("{text}. {more}")
}

/// Whether `id` is a search that reads on a worker thread.
pub fn is_one(id: &str) -> bool {
    matches!(id, "library.findSimilar" | DUPLICATES)
}
