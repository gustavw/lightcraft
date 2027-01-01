//! Edits of photos that were hidden at the provider before they were saved (docs/photo-provider-design.md, 11).
//!
//! Nothing of a hidden photo is kept here, but what a person has done to it is not dropped either. It is saved without the
//! photo: [`Save`] is set up while the record is still there, and the original goes once it has run. An edit that can't
//! be saved leaves only its settings, in the library's state. They come back when the photo is shown again and opened,
//! and go when it is deleted.

use std::collections::{HashSet, VecDeque};
use std::path::Path;

use lightcraft_catalog::PhotoId;

use super::edit::{Save, kept, mark};
use super::provider::{EditError, EditState, Edited};
use super::state::Hidden;
use super::{State, asset_of, linked};
use crate::{Result, Session};

/// The edits that are to be saved, in order.
#[derive(Default)]
pub struct Partings {
    /// The library ([`Session::library_generation`]) they are of.
    library: u64,
    waiting: VecDeque<Parting>,
}

struct Parting {
    asset: String,
    /// Or why it can't be saved. `None`: it is being saved.
    save: Option<std::result::Result<Save, String>>,
    /// The settings when a save or a revert was last asked for.
    asked_with: Option<String>,
}

fn remove(file: Option<&Path>) {
    if let Some(Err(e)) = file.map(std::fs::remove_file)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("linked library: a hidden photo's original could not be deleted: {e}");
    }
}

impl Session {
    /// The photos `ids` are about to be taken out, since they are hidden now: note the unsaved edits among them, and set up
    /// saving those.
    pub(super) fn part_with(&mut self, ids: &[PhotoId], state: &mut State) -> Result<()> {
        let mut partings = Vec::new();
        for id in ids {
            let Some(photo) = self.catalog.photo(*id).filter(|_| self.unsaved_linked(*id)).cloned() else { continue };
            let Some(asset) = asset_of(&photo) else { continue };
            let open = state.open.get(&asset).cloned();
            let elsewhere = open.as_ref().is_none_or(|o| o.elsewhere);
            let revision = open.as_ref().map(|o| o.revision.clone()).unwrap_or_default();
            let save = if elsewhere {
                Err(EditError::Changed.to_string()) // what is there may only go when the person says so
            } else {
                self.set_up_save(*id, Some(revision.clone())).map_err(|e| e.to_string())
            };
            let settings = String::from_utf8_lossy(&kept(&photo.develop)?).into_owned();
            let original = save.as_ref().ok().and_then(|_| photo.library_file()).map(Into::into);
            state.hidden.insert(asset.clone(), Hidden { settings, revision, original });
            partings.push(Parting { asset, save: Some(save), asked_with: open.and_then(|o| o.asked_with) });
        }
        if partings.is_empty() {
            return Ok(());
        }
        // Before the record goes: a crash between the two must not lose the edit.
        let hidden = state.hidden.clone();
        self.change_linked_state(|known| known.hidden = hidden)?;
        let library = self.library_generation();
        let all = &mut self.linked.partings;
        if all.library != library {
            *all = Partings { library, waiting: VecDeque::new() };
        }
        all.waiting.extend(partings);
        Ok(())
    }

    /// The assets `gone` are deleted at the provider: what was kept of a hidden one goes too.
    pub(super) fn forget_hidden(&mut self, gone: &HashSet<String>, state: &mut State) {
        let listed: Vec<String> = state.hidden.keys().filter(|a| gone.contains(*a)).cloned().collect();
        for asset in listed {
            remove(state.hidden.remove(&asset).and_then(|h| h.original).as_deref());
            self.linked.partings.waiting.retain(|p| p.asset != asset);
        }
    }

    /// Whether the edit of a hidden photo waits to be saved.
    pub fn hidden_edits_wait(&self) -> bool {
        self.linked.partings.library == self.library_generation() && !self.linked.partings.waiting.is_empty()
    }

    /// The next edit of a hidden photo to save, or why it can't be. [`Self::end_hidden_save`] has to follow.
    pub fn next_hidden_save(&mut self) -> Option<std::result::Result<Save, String>> {
        while self.hidden_edits_wait() {
            let first = self.linked.partings.waiting.front()?;
            if self.linked_state().hidden.contains_key(&first.asset) {
                return self.linked.partings.waiting.front_mut()?.save.take();
            }
            // the photo was shown again and opened, and has its settings
            self.linked.partings.waiting.pop_front();
        }
        None
    }

    /// What [`Self::next_hidden_save`] gave has ended. Whether there is nothing left to save of it.
    pub fn end_hidden_save(&mut self) -> Result<bool> {
        let Some(ended) = self.linked.partings.waiting.pop_front_if(|p| p.save.is_none()) else { return Ok(true) };
        let original = self.change_linked_state(|state| state.hidden.get_mut(&ended.asset).and_then(|h| h.original.take()))?;
        remove(original.as_deref());
        Ok(false)
    }

    /// Nothing saves the edits of hidden photos any more: keep their settings only.
    pub fn stop_hidden_saves(&mut self) -> Result<()> {
        self.linked.partings = Partings::default();
        if linked(self).is_none() {
            return Ok(());
        }
        let originals: Vec<_> = self.change_linked_state(|state| state.hidden.values_mut().filter_map(|h| h.original.take()).collect())?;
        originals.iter().for_each(|file| remove(Some(file)));
        Ok(())
    }

    /// Whether the settings of `asset` from before it was hidden are kept, and not saved.
    pub fn keeps_hidden_edit(&self, asset: &str) -> bool {
        self.linked_state().hidden.contains_key(asset)
    }

    /// An edit of `asset` was saved: it may have been hidden meanwhile, or this was the edit of a hidden one.
    pub fn saved_hidden(&mut self, asset: &str, now: &EditState) -> Result<()> {
        let Edited::Here(settings) = &now.edited else { return Ok(()) };
        let all = self.linked_state().hidden.get(asset).map(|h| h.settings.as_bytes() == settings.data);
        self.settle_hidden(asset, all, now)
    }

    /// The edit of `asset` was reverted, which may have been hidden meanwhile. What was changed after that was asked for is
    /// still to be saved.
    pub fn reverted_hidden(&mut self, asset: &str, now: &EditState) -> Result<()> {
        let asked_with = self.linked.partings.waiting.iter().find(|p| p.asset == asset).map(|p| p.asked_with.clone());
        let all = self.linked_state().hidden.get(asset).map(|h| asked_with == Some(Some(mark(h.settings.as_bytes()))));
        self.settle_hidden(asset, all, now)
    }

    /// The provider shows `now` for `asset`. `all`: that is all that was wanted of it; `None`: it isn't a hidden one.
    fn settle_hidden(&mut self, asset: &str, all: Option<bool>, now: &EditState) -> Result<()> {
        match all {
            Some(true) => {
                let known = self.change_linked_state(|state| state.hidden.remove(asset))?;
                remove(known.and_then(|h| h.original).as_deref());
                self.linked.partings.waiting.retain(|p| p.asset != asset);
            }
            Some(false) => {
                self.change_linked_state(|state| state.hidden.get_mut(asset).map(|h| h.revision = now.revision.clone()))?;
                for p in self.linked.partings.waiting.iter_mut().filter(|p| p.asset == asset) {
                    if let Some(Ok(save)) = &mut p.save {
                        save.builds_on(now.revision.clone());
                    }
                }
            }
            None => {}
        }
        Ok(())
    }
}
