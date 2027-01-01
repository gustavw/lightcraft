//! Linked libraries in the window (docs/photo-provider-design.md): opens one, runs the thread that
//! follows its provider while it is open, and has it make the pictures that are on screen. The work
//! itself is in [`lightcraft_engine::linked`]. Nothing here knows which providers there are.
//!
//! * [`open`] says which library is open; the rest builds on it.
//! * [`follow`] runs with every frame, and has the state.
//! * [`developing`] opens a photo when it is changed, and saves it when it is left.
//! * [`commands`] has the commands that need the window, and [`question`] what they ask first.
//! * [`pictures`] has the pictures made, and knows where originals are.
//! * [`cull`] has them made and compared for Assisted Culling and the searches.
//! * [`menu`] has the commands' names and their places in the menus.
//! * [`rules`] says what is offered and what is refused.

#[cfg(not(target_arch = "wasm32"))]
mod ahead;
#[cfg(not(target_arch = "wasm32"))]
mod commands;
#[cfg(not(target_arch = "wasm32"))]
mod cull;
#[cfg(not(target_arch = "wasm32"))]
mod developing;
mod fields;
#[cfg(not(target_arch = "wasm32"))]
mod follow;
mod menu;
#[cfg(not(target_arch = "wasm32"))]
mod open;
#[cfg(not(target_arch = "wasm32"))]
mod pictures;
mod question;
mod rules;
#[cfg(target_arch = "wasm32")]
mod web;

use lightcraft_engine::linked::journal::PUT_BACK;

#[cfg(not(target_arch = "wasm32"))]
pub use commands::run;
#[cfg(not(target_arch = "wasm32"))]
pub use developing::{before_quitting, may_leave};
pub use fields::{info_notes, originals_setting, shown_only};
#[cfg(not(target_arch = "wasm32"))]
pub use follow::{State, tick};
pub use menu::{COMMANDS, menu};
#[cfg(not(target_arch = "wasm32"))]
pub use open::{is_open, name, providers, read_only_album};
#[cfg(not(target_arch = "wasm32"))]
pub use pictures::{only_in_cloud, original_note, thumb_size, waits_for_picture};
pub use question::{Asked, Question};
pub use rules::{album_note, changed_text, check, fields_note, for_a_person, read_only, recover_note, refusal_text, sending, view_only};
#[cfg(target_arch = "wasm32")]
pub use web::{State, before_quitting, is_open, may_leave, name, only_in_cloud, original_note, providers, read_only_album, run, thumb_size, tick};

/// The command that opens a provider's linked library.
pub const OPEN: &str = "linkedLibrary.open";
/// The command that copies originals from the provider.
pub const FETCH: &str = "linkedLibrary.fetchOriginals";
/// The command that deletes those copies.
pub const CLEAR: &str = "linkedLibrary.clearOriginals";
pub const DEVELOP: &str = "linkedLibrary.develop";
pub const SAVE: &str = "linkedLibrary.save";
pub const REVERT: &str = "linkedLibrary.revert";
pub const CLOSE: &str = "linkedLibrary.close";
pub const FAVOURITE: &str = "linkedLibrary.favourite";
/// Opens the list of changes whose earlier values can be put back.
pub const EARLIER: &str = "linkedLibrary.earlierValues";
/// Shows and selects the rejected photos.
pub const REJECTED: &str = "linkedLibrary.reviewRejected";
/// The ordinary command: in a linked library the photos go from their provider, and it always asks.
const DELETE: &str = "photo.delete";
/// Said beside the marks of a photo.
pub const KEPT_HERE: &str = "Flags and color labels are kept in LightCraft only";
/// Said of a photo whose original is not on this computer.
pub const IN_CLOUD: &str = "Original only online";

#[cfg(test)]
#[path = "tests/linked_library.rs"]
mod tests;
