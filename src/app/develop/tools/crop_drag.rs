//! A drag on the Crop tool's photo. What a press takes and the crop or angle a drag
//! makes are [`crate::edit_session::crop`]'s; how near a handle or a side a press must
//! be is the desktop's, in points (docs/transform.md#crop-and-straighten).
pub(in crate::app) use crate::edit_session::crop::{CropDrag, CropTurn, Grip, Handle};

/// Farthest from a handle, in points, that a press still takes it rather than the crop.
pub(in crate::app) const HANDLE_REACH: f32 = 25.;
/// Farthest from a side, in points, that a press anywhere along it takes that side
/// rather than the crop inside it or the photo's angle outside it.
pub(in crate::app) const EDGE_REACH: f32 = 8.;

/// What a press at `p` takes on `crop`, a crop on screen in points.
pub(in crate::app) fn grip_at(crop: [f32; 4], p: eframe::egui::Pos2) -> Grip {
    Grip::pressed(crop, p.into(), HANDLE_REACH, EDGE_REACH)
}

/// The pointer over `grip`, as Lightroom shows it: a corner's diagonal arrows, a
/// side's level or upright ones, a hand that grabs the crop, closed while `held`, or
/// none where the drag turns the photo, as the viewport draws
/// [`overlay::turn_cursor`] there.
///
/// [`overlay::turn_cursor`]: crate::app::develop::tools::overlay::turn_cursor
pub(in crate::app) fn grip_cursor(grip: Grip, held: bool) -> eframe::egui::CursorIcon {
    use eframe::egui::CursorIcon;
    match grip {
        Grip::Handle(h) => match (h.x(), h.y()) {
            (0, _) => CursorIcon::ResizeVertical,
            (_, 0) => CursorIcon::ResizeHorizontal,
            (x, y) if x == y => CursorIcon::ResizeNwSe,
            _ => CursorIcon::ResizeNeSw,
        },
        Grip::Move if held => CursorIcon::Grabbing,
        Grip::Move => CursorIcon::Grab,
        Grip::Turn => CursorIcon::None,
    }
}
