//! Window-free Library place snapshot (for Undo) and photo lookup helpers.
use super::filter::Filters;
use super::folder_selection::FolderSelection;
use super::selection_state::Selection;
use crate::catalog::{CollectionId, Photo, PhotoId};

/// A collection or set as the control protocol lists it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(in crate::app) struct ListedCollection {
    pub id: CollectionId,
    pub name: String,
    /// `set`, `collection` or `smart`.
    pub kind: &'static str,
    /// The set it is in; `None` at the top.
    pub parent_id: Option<CollectionId>,
    /// How many photos it shows: a set every photo of the collections in
    /// it, each once. `None` for a smart collection whose photos aren't
    /// known yet, or can't be.
    pub photos: Option<usize>,
    /// Whether photos can be added to it and taken out of it.
    pub takes_photos: bool,
    /// For a smart collection: `ready`, `pending` while its photos are
    /// worked out, or `unsupported` when its rules can't be evaluated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smart: Option<&'static str>,
}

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
