//! A drag on the Crop tool's photo. Which handle a press takes and the crop a drag
//! makes are [`crate::edit_session::crop`]'s; how near a handle a press must be is
//! the desktop's, in points (docs/transform.md#crop-and-straighten).
pub(in crate::app) use crate::edit_session::crop::{CropDrag, Handle};

/// Farthest from a handle, in points, that a press still takes it rather than the crop.
pub(in crate::app) const HANDLE_REACH: f32 = 25.;

/// The pointer over the handle `handle` (`None`: the crop as a whole), as Lightroom
/// shows it: a corner's diagonal arrows, a side's level or upright ones, else a hand
/// that grabs the crop, closed while `held`.
pub(in crate::app) fn handle_cursor(
    handle: Option<Handle>,
    held: bool,
) -> eframe::egui::CursorIcon {
    use eframe::egui::CursorIcon;
    match handle.map(|h| (h.x(), h.y())) {
        Some((0, _)) => CursorIcon::ResizeVertical,
        Some((_, 0)) => CursorIcon::ResizeHorizontal,
        Some((x, y)) if x == y => CursorIcon::ResizeNwSe,
        Some(_) => CursorIcon::ResizeNeSw,
        None if held => CursorIcon::Grabbing,
        None => CursorIcon::Grab,
    }
}
