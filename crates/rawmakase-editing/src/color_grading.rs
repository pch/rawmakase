//! Color Grading's wheels, apart from whatever draws them: which settings each
//! wheel edits, where a hue and saturation sit on a wheel, what a click, a press
//! and a drag do to them (Shift keeps a drag to hue or to saturation, Cmd moves
//! it finely), what a point on a wheel's Luminance rail sets, and the names
//! History gives their steps. The numbers beside a wheel, in degrees and
//! percent, and their limits are the model's
//! ([`model::color_grading`](rawmakase_model::model::color_grading)).
//!
//! A position on a wheel is a `[f32; 2]`, `[x, y]` with y down as on screen, in
//! wheel radii from its centre. Whatever draws the wheel converts at its own
//! edge, and keeps its sizes in its own units.
//!
//! The wheels edit the values the sliders before them did (hue 0–1, saturation
//! 0–1, luminance −1 to 1), so a grade renders the same however it was set.
use crate::history::Step;
use std::f32::consts::TAU;

pub use rawmakase_model::model::color_grading::Region;
use rawmakase_model::model::color_grading::{hue_degrees, whole_percent};

/// The word Lightroom's History starts `region`'s steps with: "Shadow Hue".
pub fn step(region: Region) -> &'static str {
    match region {
        Region::Shadows => "Shadow",
        Region::Midtones => "Midtone",
        Region::Highlights => "Highlight",
        Region::Global => "Global",
    }
}

/// How far a [`Precision::Fine`] drag moves the puck for the pointer's movement.
const FINE: f32 = 0.1;
/// How far (in wheel radii) a constrained drag goes before it picks hue or saturation.
const LOCK_DISTANCE: f32 = 0.03;

/// A wheel's color: hue 0–1 (red at the right, turning counter-clockwise as on
/// Lightroom's wheels) and saturation 0–1 (the centre to the rim).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HueSat {
    pub hue: f32,
    pub saturation: f32,
}

impl HueSat {
    pub const NEUTRAL: HueSat = HueSat {
        hue: 0.,
        saturation: 0.,
    };
    /// The hue and saturation of a wheel's [hue, saturation, luminance].
    pub fn of(grade: &[f32; 3]) -> Self {
        Self {
            hue: grade[0],
            saturation: grade[1],
        }
    }
    /// Sets a wheel's hue and saturation, leaving its luminance.
    pub fn store(self, grade: &mut [f32; 3]) {
        grade[0] = self.hue;
        grade[1] = self.saturation;
    }
    /// The direction of this hue, a wheel radius long, y down as on screen.
    pub fn direction(hue: f32) -> [f32; 2] {
        let angle = hue * TAU;
        [angle.cos(), -angle.sin()]
    }
    /// Where the puck sits, in wheel radii from the centre.
    pub fn offset(self) -> [f32; 2] {
        scale(Self::direction(self.hue), self.saturation)
    }
    /// The color at `offset` (in radii, clamped to the rim), in whole degrees and
    /// percent as Lightroom keeps them. At the centre, where every hue looks the
    /// same, `hue` stays. `offset` must be finite: a wheel with no size yet gives
    /// NaN, which [`Recipe::validate`](rawmakase_model::model::recipe::Recipe::validate)
    /// rejects.
    pub fn at(offset: [f32; 2], hue: f32) -> Self {
        let hue = if length(offset) < 1e-4 {
            hue
        } else {
            round_hue((-offset[1]).atan2(offset[0]) / TAU)
        };
        Self {
            hue,
            saturation: round_saturation(length(offset)),
        }
    }
}

/// A hue in whole degrees, 0 to 359, never −0.
fn round_hue(hue: f32) -> f32 {
    // atan2(−0, x) is −0, which rem_euclid keeps; adding zero turns it into 0.
    ((hue.rem_euclid(1.) * 360.).round() % 360. + 0.) / 360.
}
/// A saturation in whole percent, 0 to 100.
fn round_saturation(saturation: f32) -> f32 {
    (saturation.clamp(0., 1.) * 100.).round() / 100.
}

/// How a drag moves the puck: with the pointer, or a tenth as far (Cmd/Ctrl).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precision {
    Normal,
    Fine,
}
impl Precision {
    /// Fine while the command key (Cmd on macOS, Ctrl elsewhere) is held.
    pub fn with_command(command: bool) -> Self {
        if command {
            Precision::Fine
        } else {
            Precision::Normal
        }
    }
}

/// Whether a drag may change both hue and saturation, or only one (Shift).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Constraint {
    Free,
    HueOrSaturation,
}
impl Constraint {
    /// Hue or saturation alone while Shift is held.
    pub fn with_shift(shift: bool) -> Self {
        if shift {
            Constraint::HueOrSaturation
        } else {
            Constraint::Free
        }
    }
}

/// What a constrained drag changes, picked by the way it first moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lock {
    Hue,
    Saturation,
}

/// What a press, or the click it becomes, does with a wheel's puck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pickup {
    /// The puck jumps under the pointer, as in Lightroom.
    Jump,
    /// The puck keeps its color, to drag from.
    Keep,
}
impl Pickup {
    /// How a press at `press` (in radii from the centre) takes the puck of a
    /// wheel of color `start` and `radius`. A press within `reach` of the puck
    /// (in `radius`'s units) keeps it, as does one with a key held that the
    /// front end gives that meaning to (`keep_key_held`); any other jumps.
    pub fn of(
        start: HueSat,
        press: [f32; 2],
        radius: f32,
        reach: f32,
        keep_key_held: bool,
    ) -> Self {
        if keep_key_held || length(sub(press, start.offset())) * radius <= reach {
            Pickup::Keep
        } else {
            Pickup::Jump
        }
    }
}

/// The color a click at `at` (in radii) sets on a wheel of color `start`, if
/// any: where it is when the puck jumps there, none when it keeps.
pub fn click(start: HueSat, at: [f32; 2], pickup: Pickup) -> Option<HueSat> {
    (pickup == Pickup::Jump).then(|| HueSat::at(at, start.hue))
}

/// A wheel drag in progress, which a front end keeps between pointer events.
#[derive(Clone, Copy, Debug)]
pub struct WheelDrag {
    /// The wheel's color when the drag began; History names what changed from it.
    start: HueSat,
    /// The puck as dragged, in radii from the centre, before any constraint.
    puck: [f32; 2],
    /// `puck` less the pointer, followed while the drag is not fine.
    grab: [f32; 2],
    lock: Option<Lock>,
}

impl WheelDrag {
    /// A drag from `pointer` (in radii from the centre): the puck jumps under the
    /// pointer, or is picked up where it is when `grab` says how far away it is.
    fn new(start: HueSat, pointer: [f32; 2], grab: [f32; 2]) -> Self {
        Self {
            start,
            puck: add(pointer, grab),
            grab,
            lock: None,
        }
    }
    /// A drag from a press at `press` (in radii) on a wheel of color `start`,
    /// taking the puck as [`Pickup::of`] said: under the pointer, or from its
    /// color.
    pub fn pressed(start: HueSat, press: [f32; 2], pickup: Pickup) -> Self {
        let grab = match pickup {
            Pickup::Keep => sub(start.offset(), press),
            Pickup::Jump => [0., 0.],
        };
        Self::new(start, press, grab)
    }
    /// The wheel's color when the drag began.
    pub fn start(&self) -> HueSat {
        self.start
    }
    /// The color for the pointer now at `pointer`, having moved `delta` since the
    /// last update (both in radii).
    pub fn update(
        &mut self,
        pointer: [f32; 2],
        delta: [f32; 2],
        precision: Precision,
        constraint: Constraint,
    ) -> HueSat {
        match precision {
            Precision::Fine => {
                self.puck = add(self.puck, scale(delta, FINE));
                self.grab = sub(self.puck, pointer);
            }
            Precision::Normal => self.puck = add(pointer, self.grab),
        }
        if constraint == Constraint::Free {
            self.lock = None;
            return HueSat::at(self.puck, self.start.hue);
        }
        let direction = HueSat::direction(self.start.hue);
        let moved = sub(self.puck, self.start.offset());
        if self.lock.is_none() && length(moved) > LOCK_DISTANCE {
            let along = dot(moved, direction).abs();
            let across = dot(moved, rot90(direction)).abs();
            self.lock = Some(if along >= across {
                Lock::Saturation
            } else {
                Lock::Hue
            });
        }
        match self.lock {
            None => self.start,
            Some(Lock::Saturation) => HueSat {
                hue: self.start.hue,
                saturation: round_saturation(dot(self.puck, direction)),
            },
            Some(Lock::Hue) => HueSat {
                hue: HueSat::at(self.puck, self.start.hue).hue,
                saturation: self.start.saturation,
            },
        }
    }
}

/// History's step for a wheel edit from `start` to `end`: "Shadow Hue", "Shadow
/// Saturation", or both when the puck moved both ways. Every step shows its
/// numbers as the fields beside the wheel do
/// ([`hue_degrees`], [`whole_percent`]).
pub fn wheel_step(region: Region, start: HueSat, end: HueSat) -> Step {
    let hue = format!("{:.0}", hue_degrees(end.hue));
    let saturation = format!("{:.0}", whole_percent(end.saturation));
    let word = step(region);
    match (start.hue != end.hue, start.saturation != end.saturation) {
        (true, false) => Step::new(format!("{word} Hue"), hue),
        (false, true) => Step::new(format!("{word} Saturation"), saturation),
        _ => Step::new(
            format!("{word} Hue & Saturation"),
            format!("{hue} / {saturation}"),
        ),
    }
}

/// History's step for a wheel's hue set to `hue` (0–1) alone, shown in whole
/// degrees.
pub fn hue_step(region: Region, hue: f32) -> Step {
    Step::new(
        format!("{} Hue", step(region)),
        format!("{:.0}", hue_degrees(hue)),
    )
}

/// History's step for a wheel's saturation set to `saturation` (0–1) alone,
/// shown in whole percent.
pub fn saturation_step(region: Region, saturation: f32) -> Step {
    Step::new(
        format!("{} Saturation", step(region)),
        format!("{:.0}", whole_percent(saturation)),
    )
}

/// History's step for a wheel's Luminance set to `value` (−1 to 1).
pub fn luminance_step(region: Region, value: f32) -> Step {
    Step::new(
        format!("{} Luminance", step(region)),
        format!("{:.0}", whole_percent(value)),
    )
}

/// The Luminance a click or drag `fraction` of the way along a wheel's rail
/// (0 at its dark end, 1 at its light end, clamped to them) sets: −1 to 1 in
/// whole percent. `fraction` must be finite: a rail not yet laid out gives
/// 0 / 0, NaN, which [`Recipe::validate`](rawmakase_model::model::recipe::Recipe::validate)
/// rejects. Just left of the centre it is zero, not −0.
pub fn luminance_at(fraction: f32) -> f32 {
    // Adding zero turns the −0 a small negative rounds to into 0.
    (((fraction.clamp(0., 1.) * 2. - 1.) * 100.).round() + 0.) / 100.
}
/// How far along a wheel's rail Luminance `value` sits, as [`luminance_at`]
/// counts.
pub fn luminance_fraction(value: f32) -> f32 {
    (value + 1.) / 2.
}

// Vector arithmetic on `[x, y]`, in the order egui's `Vec2` does it, so a
// front end built on egui gets the same f32 results it did before.
fn add(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}
fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}
fn scale(v: [f32; 2], factor: f32) -> [f32; 2] {
    [v[0] * factor, v[1] * factor]
}
fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
/// `v` turned a quarter, as `Vec2::rot90` does: clockwise on screen, y down.
fn rot90(v: [f32; 2]) -> [f32; 2] {
    [v[1], -v[0]]
}
fn length(v: [f32; 2]) -> f32 {
    v[0].hypot(v[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_puck_puts_red_at_the_right_and_turns_counter_clockwise() {
        let red = HueSat {
            hue: 0.,
            saturation: 1.,
        };
        assert!(length(sub(red.offset(), [1., 0.])) < 1e-6);
        // 90° (yellow-green) is straight up: y points down on screen.
        let up = HueSat::at([0., -0.5], 0.);
        assert_eq!(
            up,
            HueSat {
                hue: 0.25,
                saturation: 0.5
            }
        );
        // Whole degrees and percent, as Lightroom stores them, and the rim at most.
        let blue = HueSat::at(scale(HueSat::direction(210.4 / 360.), 1.7), 0.);
        assert_eq!(
            blue,
            HueSat {
                hue: 210. / 360.,
                saturation: 1.
            }
        );
        // At the centre the hue stays.
        assert_eq!(HueSat::at([0., 0.], 0.6).hue, 0.6);
    }

    #[test]
    fn shift_keeps_a_drag_to_saturation_or_hue_and_cmd_moves_it_finely() {
        let start = HueSat {
            hue: 0.,
            saturation: 0.5,
        };
        // Outwards along red: saturation only, however the pointer wanders after.
        let mut drag = WheelDrag::new(start, start.offset(), [0., 0.]);
        let pointer = [0.8, 0.];
        let end = drag.update(
            pointer,
            [0.3, 0.],
            Precision::Normal,
            Constraint::HueOrSaturation,
        );
        assert_eq!(
            end,
            HueSat {
                hue: 0.,
                saturation: 0.8
            }
        );
        let end = drag.update(
            [0.8, -0.3],
            [0., -0.3],
            Precision::Normal,
            Constraint::HueOrSaturation,
        );
        assert_eq!((end.hue, end.saturation), (0., 0.8));
        // Across the radius: hue only.
        let mut drag = WheelDrag::new(start, start.offset(), [0., 0.]);
        let end = drag.update(
            [0.5, -0.2],
            [0., -0.2],
            Precision::Normal,
            Constraint::HueOrSaturation,
        );
        assert_eq!(end.saturation, 0.5);
        assert!(end.hue > 0.05 && end.hue < 0.07, "{end:?}");
        // Fine: a tenth of the pointer's movement.
        let mut drag = WheelDrag::new(start, start.offset(), [0., 0.]);
        let end = drag.update([0.8, 0.], [0.3, 0.], Precision::Fine, Constraint::Free);
        assert_eq!(
            end,
            HueSat {
                hue: 0.,
                saturation: 0.53
            }
        );
    }

    #[test]
    fn a_plain_press_away_from_the_puck_moves_it_and_any_other_keeps_it() {
        let start = HueSat {
            hue: 0.,
            saturation: 0.5,
        };
        // 8 points from the puck on a 100-point wheel is on it; 9 is not.
        assert_eq!(Pickup::of(start, [0.58, 0.], 100., 8., false), Pickup::Keep);
        assert_eq!(Pickup::of(start, [0.59, 0.], 100., 8., false), Pickup::Jump);
        let left = [-0.3, 0.];
        assert_eq!(Pickup::of(start, left, 100., 8., true), Pickup::Keep);
        assert_eq!(
            click(start, left, Pickup::Jump),
            Some(HueSat {
                hue: 0.5,
                saturation: 0.3
            })
        );
        assert_eq!(click(start, left, Pickup::Keep), None);
        // A press away from the puck starts the drag from under the pointer.
        let mut drag = WheelDrag::pressed(start, left, Pickup::Jump);
        assert_eq!(
            drag.update(left, [0., 0.], Precision::Normal, Constraint::Free),
            HueSat {
                hue: 0.5,
                saturation: 0.3
            }
        );
        // A press that keeps the puck starts the drag from its color.
        let mut drag = WheelDrag::pressed(start, left, Pickup::Keep);
        assert_eq!(
            drag.update(left, [0., 0.], Precision::Normal, Constraint::Free),
            start
        );
        assert_eq!(drag.start(), start);
    }

    #[test]
    fn steps_name_what_changed_in_lightrooms_words() {
        let start = HueSat {
            hue: 0.,
            saturation: 0.4,
        };
        let hue = HueSat {
            hue: 210. / 360.,
            ..start
        };
        let both = HueSat {
            saturation: 0.25,
            ..hue
        };
        let step = |s: Step| (s.name, s.value);
        assert_eq!(
            step(wheel_step(Region::Shadows, start, hue)),
            ("Shadow Hue".into(), "210".into())
        );
        assert_eq!(
            step(wheel_step(Region::Global, hue, both)),
            ("Global Saturation".into(), "25".into())
        );
        assert_eq!(
            step(wheel_step(Region::Midtones, start, both)),
            ("Midtone Hue & Saturation".into(), "210 / 25".into())
        );
        assert_eq!(
            step(luminance_step(Region::Highlights, -0.42)),
            ("Highlight Luminance".into(), "-42".into())
        );
        assert_eq!(
            step(hue_step(Region::Shadows, 12. / 360.)),
            ("Shadow Hue".into(), "12".into())
        );
        assert_eq!(
            step(saturation_step(Region::Shadows, 0.07)),
            ("Shadow Saturation".into(), "7".into())
        );
    }

    #[test]
    fn the_rail_sets_luminance_in_whole_percent_between_its_ends() {
        assert_eq!(luminance_at(0.), -1.);
        assert_eq!(luminance_at(0.5), 0.);
        assert_eq!(luminance_at(0.791), 0.58);
        assert_eq!(luminance_at(1.5), 1.);
        assert_eq!(luminance_fraction(-1.), 0.);
        assert_eq!(luminance_fraction(1.), 1.);
    }

    #[test]
    fn the_puck_straight_right_of_centre_is_hue_0_not_minus_0() {
        // atan2(−0, x) is −0.
        let hue = HueSat::at([0.5, 0.], 0.3).hue;
        assert!(hue == 0. && hue.is_sign_positive(), "{hue}");
        assert_eq!(hue_step(Region::Shadows, hue).value, "0");
    }

    #[test]
    fn just_left_of_centre_the_rail_sets_and_names_zero_not_minus_zero() {
        let at = luminance_at(0.499);
        assert!(at == 0. && at.is_sign_positive(), "{at}");
        assert_eq!(luminance_step(Region::Shadows, at).value, "0");
        // A value that rounds to zero from below names zero too.
        assert_eq!(luminance_step(Region::Shadows, -0.004).value, "0");
        assert_eq!(luminance_step(Region::Shadows, -0.).value, "0");
    }

    #[test]
    fn steps_show_the_numbers_the_fields_show() {
        use rawmakase_model::model::color_grading::{
            hue_from_degrees, luminance_from_percent, saturation_from_percent,
        };
        let value = |s: Step| s.value;
        // Whole numbers read as they did when steps formatted the value itself.
        for d in 0..=359 {
            let hue = hue_from_degrees(d as f32).unwrap();
            let before = format!("{:.0}", hue * 360.);
            assert_eq!(value(hue_step(Region::Shadows, hue)), before);
            let end = HueSat {
                hue,
                saturation: 0.,
            };
            assert_eq!(
                value(wheel_step(Region::Shadows, HueSat { hue: 2., ..end }, end)),
                before
            );
        }
        for p in 0..=100 {
            let saturation = saturation_from_percent(p as f32).unwrap();
            let before = format!("{:.0}", saturation * 100.);
            assert_eq!(value(saturation_step(Region::Shadows, saturation)), before);
            let end = HueSat {
                hue: 0.,
                saturation,
            };
            assert_eq!(
                value(wheel_step(
                    Region::Shadows,
                    HueSat {
                        saturation: 2.,
                        ..end
                    },
                    end
                )),
                before
            );
        }
        for p in -100..=100 {
            let luminance = luminance_from_percent(p as f32).unwrap();
            let before = format!("{:.0}", luminance * 100.);
            assert_eq!(value(luminance_step(Region::Shadows, luminance)), before);
        }
        // A typed half shows the field's number, rounded away from zero.
        assert_eq!(value(hue_step(Region::Shadows, 12.5 / 360.)), "13");
        assert_eq!(hue_degrees(12.5 / 360.), 13.);
        assert_eq!(value(saturation_step(Region::Shadows, 0.125)), "13");
        assert_eq!(value(luminance_step(Region::Shadows, -0.125)), "-13");
    }
}
