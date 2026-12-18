//! Lightroom's Grid selection state operations.
use super::core::LibraryCore;
pub use super::selection_state::{Mark, Selection, Step};
use crate::catalog::PhotoId;
use std::collections::HashSet;

impl LibraryCore {
    /// The active photo.
    pub fn selected(&self) -> Option<PhotoId> {
        self.selection.active
    }
    /// Selects only `id`, or nothing.
    pub fn select(&mut self, id: Option<PhotoId>) {
        self.selection = Selection {
            active: id,
            selected: id.into_iter().collect(),
            anchor: id,
        };
    }
    /// Makes `id` active and in view: kept in the selection when it is shown,
    /// else selected alone with the filters that hide it cleared.
    pub fn reveal(&mut self, id: PhotoId) {
        if self
            .visible
            .iter()
            .any(|i| self.session.photos()[*i].id == id)
        {
            self.make_active(id);
        } else {
            self.show(id);
        }
    }
    /// Puts `edit`, made from `original` (Edit In's copy, stacked on top of
    /// it), in its place in the selection: selected if it was, active if it
    /// was, shown when filters hide it.
    pub fn select_edit(&mut self, original: PhotoId, edit: PhotoId) {
        if !self.selection.selected.remove(&original) {
            return;
        }
        self.selection.selected.insert(edit);
        if self.selection.active == Some(original) {
            self.selection.active = Some(edit);
        }
        if self.selection.anchor == Some(original) {
            self.selection.anchor = Some(edit);
        }
        let shown = self
            .visible
            .iter()
            .any(|i| self.session.photos()[*i].id == edit);
        if !shown && self.selection.active == Some(edit) {
            // Shown as the active photo, the selection kept: the photos a
            // later copy takes the place of must still be in it.
            let kept = self.selection.clone();
            self.show(edit);
            self.selection = kept;
        }
    }
    /// Makes `id` active, keeping the selection when it is part of it.
    pub fn make_active(&mut self, id: PhotoId) {
        if self.selection.selected.contains(&id) {
            self.selection.active = Some(id);
            self.selection.anchor = Some(id);
        } else {
            self.select(Some(id));
        }
    }
    /// The selected photos in display order; the active one alone if somehow
    /// nothing else is selected.
    pub fn selected_ids(&self) -> Vec<PhotoId> {
        let ids: Vec<PhotoId> = self
            .visible
            .iter()
            .map(|i| self.session.photos()[*i].id)
            .filter(|id| self.selection.selected.contains(id))
            .collect();
        if ids.is_empty() {
            self.selection.active.into_iter().collect()
        } else {
            ids
        }
    }
    pub fn mark(&self, id: PhotoId) -> Mark {
        if self.selection.active == Some(id) {
            Mark::Active
        } else if self.selection.selected.contains(&id) {
            Mark::Selected
        } else {
            Mark::None
        }
    }
    pub fn position(&self, id: PhotoId) -> Option<usize> {
        self.visible
            .iter()
            .position(|i| self.session.photos()[*i].id == id)
    }
    /// The shown photos from `a` to `b`, either way round.
    fn range(&self, a: PhotoId, b: PhotoId) -> Vec<PhotoId> {
        let (Some(a), Some(b)) = (self.position(a), self.position(b)) else {
            return vec![b];
        };
        self.visible[a.min(b)..=a.max(b)]
            .iter()
            .map(|i| self.session.photos()[*i].id)
            .collect()
    }
    /// Plain-boolean equivalent of `click` (on the frontend `LibraryHost`), independent of `egui`.
    pub fn click_mods(&mut self, id: PhotoId, shift: bool, command: bool) {
        let anchor = self.selection.anchor.or(self.selection.active);
        if shift && let Some(anchor) = anchor {
            let range = self.range(anchor, id);
            if !command {
                self.selection.selected.clear();
            }
            self.selection.selected.extend(range);
            self.selection.active = Some(id);
        } else if command {
            if self.selection.selected.remove(&id) {
                if self.selection.active == Some(id) {
                    self.selection.active = self.nearest_selected(id);
                }
            } else {
                self.selection.selected.insert(id);
                self.selection.active = Some(id);
            }
            self.selection.anchor = self.selection.active;
        } else if self.selection.selected.contains(&id) && self.selection.selected.len() > 1 {
            self.selection.active = Some(id);
            self.selection.anchor = Some(id);
        } else {
            self.select(Some(id));
        }
    }
    /// The selected photo shown nearest after `id`, else before it.
    fn nearest_selected(&self, id: PhotoId) -> Option<PhotoId> {
        let at = self.position(id)?;
        let selected = |i: &usize| {
            self.selection
                .selected
                .contains(&self.session.photos()[*i].id)
        };
        self.visible[at + 1..]
            .iter()
            .find(|i| selected(i))
            .or_else(|| self.visible[..at].iter().rev().find(|i| selected(i)))
            .map(|i| self.session.photos()[*i].id)
    }
    pub fn select_all(&mut self) {
        // Not the photos a smart collection had before a change, which its
        // rules may no longer match.
        if !self.source_settled() {
            self.messages
                .note("This smart collection is still updating; try again in a moment");
            return;
        }
        self.selection.selected = self
            .visible
            .iter()
            .map(|i| self.session.photos()[*i].id)
            .collect();
        if self.selection.active.is_none() {
            self.selection.active = self.visible.first().map(|i| self.session.photos()[*i].id);
        }
        self.selection.anchor = self.selection.active;
    }
    /// Lightroom's Select Flagged Photos: the shown photos flagged as picks,
    /// and only those; the active photo stays if it is one, else the first.
    pub fn select_flagged(&mut self) {
        if !self.source_settled() {
            self.messages
                .note("This smart collection is still updating; try again in a moment");
            return;
        }
        let photos = self.session.photos();
        let picks: Vec<_> = self
            .visible
            .iter()
            .map(|i| &photos[*i])
            .filter(|p| p.flag == 1)
            .map(|p| p.id)
            .collect();
        let active = self
            .selection
            .active
            .filter(|id| picks.contains(id))
            .or(picks.first().copied());
        self.selection.selected = picks.into_iter().collect();
        self.selection.active = active;
        self.selection.anchor = active;
    }
    /// Lightroom's `/`: deselects the active photo; the next selected one
    /// becomes active.
    pub fn deselect_active(&mut self) {
        if let Some(id) = self.selection.active {
            let next = self.nearest_selected(id);
            self.selection.selected.remove(&id);
            self.selection.active = next;
            self.selection.anchor = next;
        }
    }
    /// Selects the shown photos from `anchor` to `id`, `id` active, where the
    /// next Shift range starts from `anchor` again.
    pub fn select_range(&mut self, anchor: PhotoId, id: PhotoId) {
        self.selection.selected = self.range(anchor, id).into_iter().collect();
        self.selection.anchor = Some(anchor);
        self.selection.active = Some(id);
    }
    /// Moves the active photo; with `extend` (Shift) the selection grows from
    /// the anchor, otherwise the new photo is selected alone.
    pub fn step(&mut self, step: Step, extend: bool) {
        let last = self.visible.len().saturating_sub(1);
        let to = match (step, self.selection.active.and_then(|id| self.position(id))) {
            (_, _) if self.visible.is_empty() => return,
            (Step::Home, _) => 0,
            (Step::End, _) => last,
            (Step::By(_) | Step::Rows(_), None) => 0,
            // Up and Down stay put at the first or last row rather than
            // jumping sideways; Left and Right stop at the ends.
            (Step::By(delta), Some(at)) => match at.checked_add_signed(delta) {
                Some(to) if to <= last => to,
                _ if delta.abs() > 1 => at,
                Some(_) => last,
                None => 0,
            },
            (Step::Rows(rows), Some(at)) => {
                let columns = self.grid_columns.max(1) as isize;
                at.checked_add_signed(rows * columns)
                    .map_or(0, |to| to.min(last))
            }
        };
        let id = self.session.photos()[self.visible[to]].id;
        if let Step::By(delta) | Step::Rows(delta) = step {
            self.loupe_direction = if delta < 0 { -1 } else { 1 };
        }
        if extend && let Some(anchor) = self.selection.anchor.or(self.selection.active) {
            self.select_range(anchor, id);
        } else {
            self.select(Some(id));
        }
        self.scroll_to_active = true;
    }
    /// The photo the open Loupe moves to when its photo is among `removed`:
    /// the next one shown that stays, else the one before it, with the way
    /// the Loupe moved. Other selected photos don't stand in for it.
    pub fn loupe_successor(&self, removed: &[PhotoId]) -> Option<(PhotoId, i32)> {
        let active = self.selection.active.filter(|id| removed.contains(id))?;
        if !self.loupe_open() {
            return None;
        }
        let at = self.position(active)?;
        let stays = |i: &&usize| !removed.contains(&self.session.photos()[**i].id);
        let id = |i: &usize| self.session.photos()[*i].id;
        self.visible[at + 1..]
            .iter()
            .find(stays)
            .map(|i| (id(i), 1))
            .or_else(|| {
                self.visible[..at]
                    .iter()
                    .rev()
                    .find(stays)
                    .map(|i| (id(i), -1))
            })
    }
    /// After filtering: drops photos no longer shown from the selection.
    pub fn keep_shown_selected(&mut self) {
        let shown: HashSet<PhotoId> = self
            .visible
            .iter()
            .map(|i| self.session.photos()[*i].id)
            .collect();
        self.selection.selected.retain(|id| shown.contains(id));
        // The first photo still selected takes over from a hidden active one.
        if self.selection.active.is_some_and(|id| !shown.contains(&id)) {
            self.selection.active = self
                .visible
                .iter()
                .map(|i| self.session.photos()[*i].id)
                .find(|id| self.selection.selected.contains(id));
        }
        if self.selection.anchor.is_some_and(|id| !shown.contains(&id)) {
            self.selection.anchor = self.selection.active;
        }
    }
}
