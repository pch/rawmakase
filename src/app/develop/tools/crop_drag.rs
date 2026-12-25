//! A drag on the Crop tool's photo. What a press takes and the crop or angle a drag
//! makes are [`crate::edit_session::crop`]'s; how near a handle or a side a press must
//! be is the desktop's, in points (docs/transform.md#crop-and-straighten).
pub(in crate::app) use crate::edit_session::crop::{CropDrag, CropTurn, Grip, Handle};
use eframe::egui::Pos2;

/// Farthest from a handle, in points, that a press on or inside the crop still takes
/// it rather than moving the crop.
pub(in crate::app) const HANDLE_REACH: f32 = 10.;
/// Farthest from a handle, in points, that a press outside the crop still takes it
/// rather than turning the photo: just past the hovered handle's visual edge, as in
/// Lightroom, so turning starts immediately outside the frame.
pub(in crate::app) const OUTSIDE_HANDLE_REACH: f32 = 5.;
/// Farthest from a side, in points, that a press inside the crop along it takes that
/// side rather than moving the crop.
pub(in crate::app) const EDGE_REACH: f32 = 6.;
/// Farthest from a side, in points, that a press outside the crop along it takes that
/// side rather than turning the photo.
pub(in crate::app) const OUTSIDE_EDGE_REACH: f32 = 3.;

/// What a press at `p` takes on `crop`, a crop on screen in points.
pub(in crate::app) fn grip_at(crop: [f32; 4], p: eframe::egui::Pos2) -> Grip {
    let inside = (crop[0]..=crop[2]).contains(&p.x) && (crop[1]..=crop[3]).contains(&p.y);
    let (handle, edge) = if inside {
        (HANDLE_REACH, EDGE_REACH)
    } else {
        (OUTSIDE_HANDLE_REACH, OUTSIDE_EDGE_REACH)
    };
    Grip::pressed(crop, p.into(), handle, edge)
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

/// The clicks on the Crop tool's photo, followed a frame at a time to find the
/// double-click inside the crop that applies it, as in Lightroom. They are counted
/// here rather than by egui, which counts a click after another button's as a
/// double-click, and gives one click a frame whichever of its releases made it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) struct CropClicks {
    /// The last click inside the crop, away from its handles and sides, that the next
    /// can double: where it was let go, in points, and when, in egui's seconds.
    last: Option<(Pos2, f64)>,
}

/// How egui tells a double-click: the longest, in seconds, from one click to the next,
/// and the farthest, in points, between them.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct ClickLimits {
    pub(in crate::app) delay: f64,
    pub(in crate::app) distance: f32,
}

impl ClickLimits {
    pub(in crate::app) fn of(ctx: &eframe::egui::Context) -> Self {
        ctx.options(|o| Self {
            delay: o.input_options.max_double_click_delay,
            distance: o.input_options.max_click_dist,
        })
    }
}

impl CropClicks {
    /// Follows a frame that let go of a button. `click` is where and when the frame
    /// clicked inside the crop, away from its handles and sides, if it did; any other
    /// release parts two clicks. Returns whether the click made the double-click that
    /// applies the crop.
    pub(in crate::app) fn follow(
        &mut self,
        click: Option<(Pos2, f64)>,
        limits: ClickLimits,
    ) -> bool {
        let doubled = click
            .zip(self.last)
            .is_some_and(|((pos, at), (last, then))| {
                at - then < limits.delay && last.distance(pos) < limits.distance
            });
        self.last = if doubled { None } else { click };
        doubled
    }
}
