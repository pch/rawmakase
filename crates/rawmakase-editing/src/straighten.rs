//! The Crop tool's Straighten ruler, apart from whatever draws it, as in
//! Lightroom's Crop & Straighten (docs/transform.md#crop-and-straighten): a line
//! drawn along a horizon or a vertical on the photo as shown sets the angle that
//! makes it level or plumb, as one History step.
//!
//! The ruler's ends are `[x, y]` points, y down, in the front end's own units
//! (points as drawn), as is the shortest ruler that counts. The angle is
//! Straighten's, in degrees, within [`STRAIGHTEN_LIMIT`].
use crate::history::Step;
use rawmakase_model::model::params::STRAIGHTEN_LIMIT;

/// The Straighten angle that makes the ruler drawn from `from` to `to` on the photo as
/// shown level or, when it is nearer upright, plumb; `current` is the angle the photo is
/// shown at. None for a ruler shorter than `shortest`, in the points' units: a click or
/// a slip of the pointer is not a line. The points must be finite: a ruler from or to
/// a point that is not a number gives an angle that is not one either.
pub fn ruler_angle(from: [f32; 2], to: [f32; 2], current: f32, shortest: f32) -> Option<f32> {
    let d = [to[0] - from[0], to[1] - from[1]];
    if d[0].hypot(d[1]) < shortest {
        return None;
    }
    // The ruler's angle, clockwise from level, folded to within a quarter turn of it.
    let angle = d[1].atan2(d[0]).to_degrees();
    let off = (angle + 45.).rem_euclid(90.) - 45.;
    // Straighten turns the photo clockwise, so turning it back by `off` levels the line.
    Some((current - off).clamp(-STRAIGHTEN_LIMIT, STRAIGHTEN_LIMIT))
}

/// History's step for the angle a Straighten ruler sets: "Straighten +1.25".
pub fn ruler_step(angle: f32) -> Step {
    Step::new("Straighten", format!("{angle:+.2}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The desktop's shortest ruler, in points.
    const SHORTEST: f32 = 10.;

    #[test]
    fn ruler_sets_the_angle_that_levels_or_plumbs_the_line() {
        let at = |x: f32, y: f32| [x, y];
        let ruler_angle = |from, to, current| ruler_angle(from, to, current, SHORTEST);
        let near = |a: Option<f32>, b: f32| a.is_some_and(|a| (a - b).abs() < 1e-3);
        // A horizon falling 5° to the right (clockwise) is levelled by turning back 5°,
        // drawn either way.
        let fall = 5f32.to_radians().tan() * 300.;
        assert!(near(ruler_angle(at(0., 0.), at(300., fall), 0.), -5.));
        assert!(near(ruler_angle(at(300., fall), at(0., 0.), 0.), -5.));
        // Rising to the right: turned the other way.
        assert!(near(ruler_angle(at(0., fall), at(300., 0.), 0.), 5.));
        // On top of the angle the photo is shown at.
        assert!(near(ruler_angle(at(0., 0.), at(300., fall), 2.), -3.));
        // Nearly upright lines become plumb, drawn up or down.
        let lean = 4f32.to_radians().tan() * 300.;
        assert!(near(ruler_angle(at(0., 0.), at(lean, 300.), 0.), 4.));
        assert!(near(ruler_angle(at(lean, 300.), at(0., 0.), 0.), 4.));
        assert!(near(ruler_angle(at(lean, 0.), at(0., 300.), 0.), -4.));
        // Level and plumb lines change nothing.
        assert!(near(ruler_angle(at(0., 0.), at(300., 0.), 1.5), 1.5));
        assert!(near(ruler_angle(at(0., 0.), at(0., 300.), 1.5), 1.5));
        // Clicks and slips of the pointer are ignored.
        assert_eq!(ruler_angle(at(5., 5.), at(5., 5.), 0.), None);
        assert_eq!(ruler_angle(at(5., 5.), at(9., 8.), 0.), None);
        // Never beyond Straighten's range.
        assert!(near(ruler_angle(at(0., 290.), at(300., 0.), 40.), 45.));
    }

    #[test]
    fn the_ruler_names_its_step_by_the_angle() {
        assert_eq!(ruler_step(1.254), Step::new("Straighten", "+1.25"));
        assert_eq!(ruler_step(-0.5).value, "-0.50");
    }
}
