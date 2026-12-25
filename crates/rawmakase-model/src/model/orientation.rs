//! Rotate, Flip and Reset as the Crop panel applies them: on the photo as shown, keeping the
//! crop and straightening on the same part of the photo (docs/transform.md#crop-and-straighten).
//!
//! [`turned_crop`] goes forward, clockwise, as the photo is shown turned; it is
//! the opposite way to [`image_frame::turn`](super::image_frame::turn), which takes
//! a shown point back to the photo. Which way a turn goes under a mirror is checked
//! against the engine's geometry by the tests in `rawmakase-engine`'s
//! `develop/orientation.rs`, so a change here runs those too.
use crate::model::recipe::Recipe;

/// A clockwise turn followed by an optional horizontal reflection. EXIF and
/// Lightroom both describe the final orientation, not a turn relative to the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Orientation {
    pub turns: u8,
    pub mirrored: bool,
}

impl Orientation {
    pub fn from_exif(exif: u8) -> Self {
        let turns = match exif {
            5 | 6 => 1,
            3 | 4 => 2,
            7 | 8 => 3,
            _ => 0,
        };
        Self {
            turns,
            mirrored: matches!(exif, 2 | 4 | 5 | 7),
        }
    }

    pub fn exif(self) -> u8 {
        [[1, 2], [6, 5], [3, 4], [8, 7]][(self.turns % 4) as usize][self.mirrored as usize]
    }

    /// The RAW decoder's flip code is not the EXIF number.
    pub fn from_flip(flip: i32) -> Self {
        Self::from_exif(match flip {
            1 => 2,
            2 => 4,
            3 => 3,
            4 => 5,
            5 => 8,
            6 => 6,
            7 => 7,
            _ => 1,
        })
    }

    pub fn source(m: &crate::camera_data::Metadata) -> Self {
        if m.is_rendered() {
            Self::from_exif(m.rendered_orientation)
        } else {
            Self::from_flip(m.flip)
        }
    }

    /// The operation on the already upright photo that gives this orientation.
    /// Moving the source reflection past the relative turn reverses that turn.
    pub fn relative_to(self, source: Self) -> Self {
        let turns = (self.turns + 4 - source.turns) % 4;
        Self {
            turns: if source.mirrored {
                (4 - turns) % 4
            } else {
                turns
            },
            mirrored: self.mirrored != source.mirrored,
        }
    }

    /// The photo's final displayed orientation, combining the file's own
    /// orientation `self` with `r`'s rotation and horizontal/vertical flips.
    pub fn with_recipe(self, r: &Recipe) -> Self {
        let rotation = if self.mirrored {
            (4 - r.rotation % 4) % 4
        } else {
            r.rotation % 4
        };
        let turns = (self.turns + rotation) % 4;
        let flip_x = self.mirrored != r.flip_x;
        Self {
            turns: (turns + if r.flip_y { 2 } else { 0 }) % 4,
            mirrored: flip_x != r.flip_y,
        }
    }

    /// As with the Crop panel, the crop follows the photo. Local edits stay in
    /// image space and Upright stays in the recorded frame.
    pub fn apply(self, r: &mut Recipe) {
        match self.turns {
            1 => turn(r, QuarterTurn::Right),
            2 => {
                turn(r, QuarterTurn::Right);
                turn(r, QuarterTurn::Right);
            }
            3 => turn(r, QuarterTurn::Left),
            _ => {}
        }
        if self.mirrored {
            mirror(r, Mirror::Horizontal);
        }
    }
}

/// A quarter turn of the photo as shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarterTurn {
    Left,
    Right,
}

/// A mirror of the photo as shown, across its vertical or horizontal centre line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mirror {
    Horizontal,
    Vertical,
}

/// Turns the photo as shown a quarter turn. The crop turns with it, so it frames the
/// same part of the photo, and the straighten angle is unchanged.
pub fn turn(r: &mut Recipe, turn: QuarterTurn) {
    // The flips apply after the turns, as the photo is shown: under a single mirror a
    // turn of the recorded photo shows the other way round.
    let mirrored = r.flip_x != r.flip_y;
    let clockwise = (turn == QuarterTurn::Right) != mirrored;
    r.rotation = if clockwise {
        (r.rotation + 1) % 4
    } else {
        (r.rotation + 3) % 4
    };
    r.crop = match turn {
        QuarterTurn::Right => turned_crop(r.crop, 1),
        QuarterTurn::Left => {
            let [left, top, right, bottom] = r.crop;
            [top, 1. - right, bottom, 1. - left]
        }
    };
}

/// A crop (`[left, top, right, bottom]`, 0-1) as [`turn`] turns it, after
/// `turns` quarter turns clockwise.
pub fn turned_crop(mut crop: [f32; 4], turns: u8) -> [f32; 4] {
    for _ in 0..turns % 4 {
        let [left, top, right, bottom] = crop;
        crop = [1. - bottom, left, 1. - top, right];
    }
    crop
}

/// Mirrors the photo as shown. The crop mirrors with it and the straighten angle turns
/// the other way, so the same part of the photo stays framed.
pub fn mirror(r: &mut Recipe, mirror: Mirror) {
    let [left, top, right, bottom] = r.crop;
    match mirror {
        Mirror::Horizontal => {
            r.flip_x = !r.flip_x;
            r.crop = [1. - right, top, 1. - left, bottom];
        }
        Mirror::Vertical => {
            r.flip_y = !r.flip_y;
            r.crop = [left, 1. - bottom, right, 1. - top];
        }
    }
    r.straighten = -r.straighten;
    // The mirrored photo measures as the mirrored angle; Auto stays Auto.
    r.straighten_auto = r.straighten_auto.map(|auto| auto.mirrored());
}

/// Removes the crop, the straightening, the quarter turns and the flips, as the Crop
/// panel's Reset does.
pub fn reset_crop(r: &mut Recipe) {
    r.crop = [0., 0., 1., 1.];
    // An angle Reset sets is not Auto's, even when Auto's was 0.
    r.straighten = 0.;
    r.straighten_auto = None;
    r.rotation = 0;
    r.flip_x = false;
    r.flip_y = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turned_crop_turns_as_turn_does() {
        let crop = [0.1, 0.2, 0.7, 0.9];
        let mut r = Recipe {
            crop,
            ..Default::default()
        };
        turn(&mut r, QuarterTurn::Right);
        assert_eq!(turned_crop(crop, 1), r.crop);
        turn(&mut r, QuarterTurn::Right);
        assert_eq!(turned_crop(crop, 2), r.crop);
        assert_eq!(turned_crop(crop, 4), crop);
    }

    /// Reset clears every part of the crop and orientation, Auto Straighten's marker
    /// too, and leaves the rest of the edit.
    #[test]
    fn reset_crop_clears_the_crop_angle_turns_and_flips() {
        use crate::model::transform::AutoStraighten;
        let mut r = Recipe {
            crop: [0.1, 0.2, 0.7, 0.9],
            straighten: 2.,
            straighten_auto: Some(AutoStraighten::Measured(2.)),
            rotation: 3,
            flip_x: true,
            flip_y: true,
            exposure: 0.5,
            ..Default::default()
        };
        reset_crop(&mut r);
        assert_eq!(r.crop, [0., 0., 1., 1.]);
        assert_eq!(r.straighten, 0.);
        assert_eq!(r.straighten_auto, None);
        assert_eq!(r.rotation, 0);
        assert!(!r.flip_x && !r.flip_y);
        assert_eq!(r.exposure, 0.5);
    }

    fn cropped() -> Vec<Recipe> {
        let mut out = Vec::new();
        for rotation in 0..4 {
            for (flip_x, flip_y) in [(false, false), (true, false), (false, true), (true, true)] {
                out.push(Recipe {
                    crop: [0.1, 0.2, 0.55, 0.9],
                    straighten: 7.,
                    rotation,
                    flip_x,
                    flip_y,
                    ..Default::default()
                });
            }
        }
        out
    }

    /// A flip turns the angle the other way, and Auto's angle with it: a Straighten
    /// waiting to be measured still waits.
    #[test]
    fn mirroring_keeps_an_auto_straighten_auto() {
        use crate::model::transform::AutoStraighten;
        for m in [Mirror::Horizontal, Mirror::Vertical] {
            let mut r = Recipe {
                straighten: 1.,
                straighten_auto: Some(AutoStraighten::Pending(1.)),
                ..Default::default()
            };
            mirror(&mut r, m);
            assert_eq!(r.straighten, -1.);
            assert!(r.straighten_pending(), "{m:?}");
            r.set_auto_straighten(Some(2.));
            mirror(&mut r, m);
            assert_eq!(r.auto_straighten(), Some(AutoStraighten::Measured(-2.)));
        }
    }

    #[test]
    fn four_turns_and_two_mirrors_give_back_the_same_numbers() {
        for r in cropped() {
            let mut a = r.clone();
            for _ in 0..4 {
                turn(&mut a, QuarterTurn::Right);
            }
            turn(&mut a, QuarterTurn::Left);
            turn(&mut a, QuarterTurn::Right);
            mirror(&mut a, Mirror::Horizontal);
            mirror(&mut a, Mirror::Vertical);
            mirror(&mut a, Mirror::Vertical);
            mirror(&mut a, Mirror::Horizontal);
            for (x, y) in a.crop.iter().zip(r.crop) {
                assert!((x - y).abs() < 1e-6, "{:?} {:?}", a.crop, r.crop);
            }
            a.crop = r.crop;
            assert_eq!(a, r);
        }
    }
}
