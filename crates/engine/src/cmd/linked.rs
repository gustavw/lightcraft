//! The commands of linked libraries ([`crate::linked`]), and Find Likely Duplicates, which works in every library.

use super::{CommandSpec, always, cmd};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(read "linkedLibrary.status", "Linked Library Status", [], None, "{} → {providers: [{id, name, reason?: why it can't be used here}] (registered in this program), open: whether a linked library is open, provider?: the name of the one it shows, library?: its folder, photos?, developing?: [{id, unsaved: not saved with the provider}], fetched?: {originals, bytes, limit}} — asks nothing of the provider itself; the optional ones only while a linked library is open", always, crate::linked::status),
        cmd!(read "linkedLibrary.changes", "Earlier Changes", [], None, "{limit?: number (100)} → {changes: [{id, at, title: the command, photos, albums: how many can be put back, names: the first three}]} — in a linked library, the changes made here whose earlier values can be put back, latest first; one whose values were changed again since is left out", always, crate::linked::journal::list),
        cmd!(
            "linkedLibrary.putBack",
            "Put Back Earlier Values",
            [],
            None,
            "{ids: from linkedLibrary.changes} → {photos, albums, sending} — give photos and albums the values they had before those changes; what was changed again since stays. One undo step, sent to the provider like any change",
            always,
            crate::linked::journal::put_back
        ),
        cmd!(
            "library.findDuplicates",
            "Find Likely Duplicates",
            [],
            None,
            "{ids?, similarity?: 0..1 (0.985), filter?: bool (true)} — among the selected photos (else all in view), those that look the same and have the same proportions, whenever they were taken; filters the view to them (Clear Filters to go back) → {groups: [[id]], unread: photos that could not be read}. Only a hint: nothing is flagged or deleted. At most 20000 photos. In the app the photos are read on a worker thread, as for library.findSimilar",
            super::similar::no_search_running,
            super::similar::run_duplicates
        ),
    ]
}
