//! Lightroom's folder stacks in the Library.
use super::core::LibraryCore;
use crate::app::formatting::plural;
use crate::catalog::{Photo, PhotoId, StackChange, StackId, StackState, StacksChanged};
use anyhow::Result;

/// A stack command from a thumbnail's menu or a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum StackAction {
    Group,
    Unstack,
    Remove,
    MoveToTop,
    MoveUp,
    MoveDown,
    /// Collapses or expands the stacks of the photos.
    Toggle,
    CollapseAll,
    ExpandAll,
    /// Opens Auto-Stack by Capture Time.
    AutoStack,
}

pub(crate) use super::undo_commands::StackCommand;

impl LibraryCore {
    /// Whether the source shown shows stacks: All Photographs and folders.
    /// For the macOS menu bar's Photo › Stacking.
    #[cfg(any(target_os = "macos", test))]
    pub(in crate::app) fn shows_stacks(&self) -> bool {
        self.filters.shows_stacks()
    }
    /// Whether Auto-Stack by Capture Time's window is open.
    pub(in crate::app) fn take_stack_done(&mut self) -> Vec<StackCommand> {
        self.changes.take_stack()
    }
    /// The photos of the stack `photo` is in as the session has them, top
    /// first; empty when it is in none.
    pub(super) fn stack_members(&self, photo: &Photo) -> Vec<PhotoId> {
        let Some(place) = photo.stack else {
            return Vec::new();
        };
        let mut members: Vec<&Photo> = self
            .session
            .photos()
            .iter()
            .filter(|p| p.folder == photo.folder && p.stack.is_some_and(|s| s.id == place.id))
            .collect();
        members.sort_by_key(|p| p.stack.map(|s| s.index));
        members.iter().map(|p| p.id).collect()
    }
    /// Whether `photo` stands for its whole stack in the grid: shown, in a
    /// collapsed stack, where the source shows stacks.
    pub(super) fn stands_for_stack(&self, photo: &Photo) -> bool {
        self.filters.shows_stacks() && photo.stack.is_some_and(|s| s.collapsed)
    }
    /// `ids` as Group into Stack and Unstack take them: a photo standing for
    /// a collapsed stack is all of its photos. In blocks, by photo, in the
    /// order of `ids`.
    fn stack_blocks(&self, ids: &[PhotoId]) -> Vec<Vec<PhotoId>> {
        let mut seen = std::collections::HashSet::new();
        let mut blocks = Vec::new();
        for id in ids {
            let Some(photo) = self.photo(*id) else {
                continue;
            };
            let block = if self.stands_for_stack(photo) {
                self.stack_members(photo)
            } else {
                vec![*id]
            };
            let block: Vec<PhotoId> = block.into_iter().filter(|p| seen.insert(*p)).collect();
            if !block.is_empty() {
                blocks.push(block);
            }
        }
        blocks
    }
    /// A stack key in the grid or the Loupe, for `ids` where the source
    /// shows stacks.
    pub(super) fn stack_key(&mut self, action: StackAction, ids: Vec<PhotoId>) {
        if self.filters.shows_stacks() {
            self.stack_action(action, ids);
        } else {
            self.messages
                .warn("Stacks show in folders and All Photographs, not here.");
        }
    }
    /// Carries out a stack command on `ids`, the photos it was chosen for
    /// in display order; a failure is said on the top bar.
    pub(in crate::app) fn stack_action(&mut self, action: StackAction, ids: Vec<PhotoId>) {
        if let Err(e) = self.try_stack_action(action, ids) {
            self.messages.fail(format!("Stacks not changed: {e:#}"));
        }
    }
    fn try_stack_action(&mut self, action: StackAction, ids: Vec<PhotoId>) -> Result<()> {
        let active = self.selection.active.filter(|a| ids.contains(a));
        let active = active.or_else(|| ids.first().copied());
        match action {
            StackAction::Group => {
                let mut blocks = self.stack_blocks(&ids);
                // The active photo's block first: it is the top.
                if let Some(at) = active.and_then(|a| blocks.iter().position(|b| b.contains(&a))) {
                    // The active photo itself first, even when it stands
                    // for a collapsed stack whose top the filters hide.
                    let mut block = blocks.remove(at);
                    if let Some(a) = active
                        && let Some(i) = block.iter().position(|p| *p == a)
                    {
                        block.remove(i);
                        block.insert(0, a);
                    }
                    blocks.insert(0, block);
                }
                let photos: Vec<PhotoId> = blocks.concat();
                anyhow::ensure!(photos.len() >= 2, "select two photos or more to stack");
                let summary = format!(
                    "Grouped into Stack · {}",
                    plural(photos.len(), "photo", "photos")
                );
                let top = photos[0];
                self.record_stacks(summary, StackChange::Group(photos))?;
                self.select(Some(top));
            }
            StackAction::Unstack => {
                let photos: Vec<PhotoId> = self.stack_blocks(&ids).concat();
                anyhow::ensure!(
                    photos
                        .iter()
                        .any(|p| self.photo(*p).is_some_and(|p| p.stack.is_some())),
                    "no photo chosen is in a stack"
                );
                self.record_stacks("Unstacked".into(), StackChange::Unstack(photos))?;
            }
            StackAction::Remove => {
                let photos: Vec<PhotoId> = ids
                    .iter()
                    .copied()
                    .filter(|p| self.photo(*p).is_some_and(|p| p.stack.is_some()))
                    .collect();
                anyhow::ensure!(!photos.is_empty(), "no photo chosen is in a stack");
                let summary = format!(
                    "Removed from Stack · {}",
                    plural(photos.len(), "photo", "photos")
                );
                self.record_stacks(summary, StackChange::Remove(photos))?;
            }
            StackAction::MoveToTop | StackAction::MoveUp | StackAction::MoveDown => {
                let Some(photo) =
                    active.filter(|a| self.photo(*a).is_some_and(|p| p.stack.is_some()))
                else {
                    anyhow::bail!("the photo is in no stack");
                };
                let (summary, delta) = match action {
                    StackAction::MoveToTop => ("Moved to Top of Stack", 0),
                    StackAction::MoveUp => ("Moved Up in Stack", -1),
                    _ => ("Moved Down in Stack", 1),
                };
                let change = if delta == 0 {
                    StackChange::MoveToTop(photo)
                } else {
                    StackChange::Move(photo, delta)
                };
                self.record_stacks(summary.into(), change)?;
            }
            StackAction::Toggle => {
                let stacks: Vec<(StackId, bool)> = ids
                    .iter()
                    .filter_map(|id| self.photo(*id)?.stack)
                    .map(|s| (s.id, s.collapsed))
                    .collect();
                let Some(&(_, collapsed)) = stacks.first() else {
                    anyhow::bail!("no photo chosen is in a stack");
                };
                let ids: Vec<StackId> = stacks.iter().map(|(id, _)| *id).collect();
                self.set_stacks_collapsed(&ids, !collapsed)?;
            }
            StackAction::CollapseAll | StackAction::ExpandAll => {
                let mut ids: Vec<StackId> = self
                    .session
                    .photos()
                    .iter()
                    .filter_map(|p| p.stack.map(|s| s.id))
                    .collect();
                ids.sort();
                ids.dedup();
                self.set_stacks_collapsed(&ids, action == StackAction::CollapseAll)?;
            }
            StackAction::AutoStack => {
                self.ui_signals.open_auto_stack = true;
                self.auto_stack_modal_open = true;
            }
        }
        Ok(())
    }
    /// Makes `change` and hands it to the undo log once it is saved, with
    /// the stacks it touched before and after, read in its transaction.
    fn record_stacks(&mut self, summary: String, change: StackChange) -> Result<()> {
        let place_before = self.place();
        let committed = self.session.change_stacks(&change)?;
        if self.stacks_changed(committed.listed) {
            self.messages.note(summary.clone());
        }
        let StacksChanged { before, after } = committed.value;
        self.changes.stack.push(StackCommand {
            sequence: crate::app::shell::undo_log::sequence(),
            before,
            after,
            place_before,
            place_after: self.place(),
            summary,
        });
        Ok(())
    }
    /// Stacks `photo`, made from `sources` (Merge to HDR's DNG, Edit In's
    /// TIFF), on top of those of its `sources` still in its folder, as one
    /// command Undo takes back (`StackChange::Join`) and History names
    /// `summary`; false, changing nothing, when none is.
    pub(in crate::app) fn stack_merge(
        &mut self,
        photo: PhotoId,
        sources: Vec<PhotoId>,
        summary: &str,
    ) -> Result<bool> {
        let Some(folder) = self.photo(photo).map(|p| p.folder) else {
            anyhow::bail!("it isn't in the catalog");
        };
        let with: Vec<PhotoId> = sources
            .into_iter()
            .filter(|id| *id != photo && self.photo(*id).is_some_and(|p| p.folder == folder))
            .collect();
        if with.is_empty() {
            return Ok(false);
        }
        self.record_stacks(summary.into(), StackChange::Join { photo, with })?;
        Ok(true)
    }
    /// Puts stacks back as `state` has them, for Undo and Redo.
    pub(in crate::app) fn restore_stacks(&mut self, state: &StackState) -> Result<()> {
        let committed = self
            .session
            .change_stacks(&StackChange::Restore(state.clone()))?;
        self.stacks_changed(committed.listed);
        Ok(())
    }
    /// Collapses or expands stacks `ids`.
    fn set_stacks_collapsed(&mut self, ids: &[StackId], collapsed: bool) -> Result<()> {
        let committed = self.session.set_stacks_collapsed(ids, collapsed)?;
        self.stacks_changed(committed.listed);
        Ok(())
    }
    /// Expands the stack hiding photo `id`, so it can be shown.
    pub(super) fn expand_stack_of(&mut self, id: PhotoId) {
        let Some(place) = self.photo(id).and_then(|p| p.stack) else {
            return;
        };
        if place.collapsed
            && let Err(e) = self.set_stacks_collapsed(&[place.id], false)
        {
            self.messages
                .fail(format!("The stack could not be expanded: {e:#}"));
        }
    }
    /// Shows stacks as they are now. A photo of a stack that was active
    /// and is hidden now hands over to the photo its stack shows. False,
    /// with the top bar saying so, when the stacks saved could not be
    /// read again.
    pub(super) fn stacks_changed(&mut self, listed: Result<()>) -> bool {
        let read = listed.is_ok();
        if let Err(e) = listed {
            self.messages.fail(format!(
                "Stacks were saved but could not be read again: {e:#}"
            ));
        }
        let active = self.selection.active.and_then(|id| {
            let photo = self.photo(id)?;
            Some((photo.stack?.id, photo.folder))
        });
        self.filter();
        if self.selection.active.is_none()
            && let Some((stack, folder)) = active
        {
            let shown = self
                .visible
                .iter()
                .map(|i| &self.session.photos()[*i])
                .find(|p| p.folder == folder && p.stack.is_some_and(|s| s.id == stack))
                .map(|p| p.id);
            if let Some(id) = shown {
                self.select(Some(id));
            }
        }
        read
    }
    /// Auto-Stack by Capture Time's candidates: the photos of the source
    /// shown in no stack yet, filters aside.
    pub(super) fn auto_stack_photos(&self) -> Vec<&Photo> {
        let available = |path: &std::path::Path| self.is_available(path);
        self.session
            .photos()
            .iter()
            .filter(|p| p.stack.is_none() && self.filters.source_holds(p, available))
            .collect()
    }
    /// The stacks Auto-Stack would make at `seconds`.
    pub(super) fn auto_stacks(&self, seconds: f64) -> Vec<Vec<PhotoId>> {
        let photos: Vec<_> = self
            .auto_stack_photos()
            .into_iter()
            .map(|p| (p.id, p.folder, p.captured.as_str()))
            .collect();
        crate::catalog::auto_stacks(&photos, seconds)
    }
    /// Auto-Stack's Stack: the stacks the window showed, as one command.
    pub(super) fn auto_stack_now(&mut self, stacks: Vec<Vec<PhotoId>>) -> Result<()> {
        let summary = format!("Auto-Stacked · {}", plural(stacks.len(), "stack", "stacks"));
        self.record_stacks(summary, StackChange::Groups(stacks))
    }
}
