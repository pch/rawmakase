//! Window-free Grid selection state: active photo, selected set and Shift-range anchor.
use crate::catalog::PhotoId;
use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Selection {
    /// The photo the panels show and the keys move from; always selected.
    pub active: Option<PhotoId>,
    pub selected: HashSet<PhotoId>,
    pub anchor: Option<PhotoId>,
}

impl Selection {
    /// Without photo `id`, which is gone. A selection left with other photos keeps
    /// one of them active (and the anchor), as it is always selected.
    pub(super) fn forget_photo(&mut self, id: PhotoId) {
        self.selected.remove(&id);
        let survivor = self.selected.iter().min().copied();
        if self.active == Some(id) {
            self.active = survivor;
        }
        if self.anchor == Some(id) {
            self.anchor = self.active.or(survivor);
        }
    }
}

/// How a grid cell is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mark {
    None,
    Selected,
    /// The active photo, drawn lighter than the rest of the selection.
    Active,
}

/// A grid key: where it moves the active photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    By(isize),
    /// Page Up and Page Down: whole rows in the same column, stopping at the
    /// first or last photo.
    Rows(isize),
    Home,
    End,
}
