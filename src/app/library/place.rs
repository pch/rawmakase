//! Window-free Library place snapshot (for Undo) and photo lookup helpers.
use super::filter::Filters;
use super::folder_selection::FolderSelection;
use super::selection_state::Selection;
use crate::catalog::{Photo, PhotoId};

/// Where the Library was: its source, filter bar and selection, for undo to
/// return to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub(super) filters: Filters,
    pub(super) folders: FolderSelection,
    pub(super) selection: Selection,
}

impl Place {
    /// Leaves a photo now removed out of the selection to return to.
    pub(in crate::app) fn forget_photo(&mut self, id: PhotoId) {
        self.selection.forget_photo(id);
    }
}

/// Window-free photo lookup over a catalog photo slice and its visible index order.
pub(in crate::app) fn find_photo(photos: &[Photo], id: PhotoId) -> Option<&Photo> {
    photos.iter().find(|p| p.id == id)
}

/// Position of `id` in `visible`, where each entry indexes `photos`.
pub(in crate::app) fn visible_position(
    photos: &[Photo],
    visible: &[usize],
    id: PhotoId,
) -> Option<usize> {
    visible.iter().position(|i| photos[*i].id == id)
}

/// Moves `delta` steps from `id` within `visible`, clamped to its ends.
pub(in crate::app) fn navigate_visible(
    photos: &[Photo],
    visible: &[usize],
    id: PhotoId,
    delta: i32,
) -> Option<PhotoId> {
    let at = visible_position(photos, visible, id)?;
    let n = (at as i32 + delta).clamp(0, visible.len().saturating_sub(1) as i32) as usize;
    visible.get(n).map(|i| photos[*i].id)
}
