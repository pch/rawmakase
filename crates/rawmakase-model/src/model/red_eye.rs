//! Red Eye and Pet Eye corrections as a recipe stores them (Lightroom's Red Eye
//! Correction): an ellipse over a pupil with Pupil Size and Darken, or for Pet Eye
//! an optional catchlight. Positions are in image space; sizes are fractions of the
//! photo's long edge. The ellipse is Lightroom's: semi-axes along the image's x and
//! y and their correlation (`crs:RedEyeInfo`'s `width`, `height` and `alpha`), not a
//! rotation angle. Rendering and pupil detection are `develop::red_eye`'s.
use super::image_frame::LongEdge;
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};

/// Lightroom's Type menu.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub enum EyeKind {
    /// A red pupil, made a dark neutral.
    #[default]
    Red,
    /// An animal's glowing pupil, made black, with Lightroom's Add Catchlight: the
    /// catchlight's offset from the centre in units of the semi-axes along image x and
    /// y (within the unit circle), or `None`.
    Pet { catchlight: Option<[f32; 2]> },
}
/// Whether catchlight offset `c` (in units of the semi-axes) lies within an ellipse
/// with `correlation`.
pub fn catchlight_inside(c: [f32; 2], correlation: f32) -> bool {
    mahalanobis2([1., 1.], correlation, c) <= 1. + 1e-4
}
/// `c` (in units of the semi-axes), pulled in to an ellipse with `correlation` if
/// [`catchlight_inside`] calls it outside.
///
/// Pulling in only what lies beyond that tolerance makes a second fit leave the first
/// one's result alone: rounding can leave the scaled offset a hair outside the exact
/// edge, and the desktop's drawer fits the selected catchlight every frame.
fn within(c: [f32; 2], correlation: f32) -> [f32; 2] {
    if catchlight_inside(c, correlation) {
        c
    } else {
        let length = mahalanobis2([1., 1.], correlation, c).sqrt();
        c.map(|v| v / length)
    }
}
/// Lightroom's default catchlight (`highlightX = 0.591, highlightY = 0.424`), as an
/// offset in units of the semi-axes.
pub const DEFAULT_CATCHLIGHT: [f32; 2] = [0.182, -0.152];
/// Lightroom's Type menu: what a correction corrects, without where a pet eye's
/// catchlight is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EyeType {
    Red,
    Pet,
}
impl EyeType {
    pub fn of(kind: EyeKind) -> Self {
        match kind {
            EyeKind::Red => EyeType::Red,
            EyeKind::Pet { .. } => EyeType::Pet,
        }
    }
    /// A new correction's kind: a pet eye has Lightroom's catchlight
    /// ([`DEFAULT_CATCHLIGHT`]).
    pub fn new_kind(self) -> EyeKind {
        match self {
            EyeType::Red => EyeKind::Red,
            EyeType::Pet => EyeKind::Pet {
                catchlight: Some(DEFAULT_CATCHLIGHT),
            },
        }
    }
}
impl EyeKind {
    /// Lightroom's name for it, as in "Add Red Eye Correction".
    pub fn name(self) -> &'static str {
        match self {
            EyeKind::Red => "Red Eye",
            EyeKind::Pet { .. } => "Pet Eye",
        }
    }
}

/// One corrected eye. Corrections apply in list order.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RedEyeOp {
    #[serde(default)]
    pub kind: EyeKind,
    /// The pupil's centre, in image space.
    pub center: [f32; 2],
    /// Semi-axes along image x and y, as fractions of the long edge.
    pub radius: [f32; 2],
    /// Correlation of x and y over the ellipse (−1 to 1, exclusive): tilts it.
    #[serde(default)]
    pub correlation: f32,
    /// Lightroom's Pupil Size, 0–1: how far beyond the pupil the correction reaches.
    pub pupil_size: f32,
    /// Lightroom's Darken, 0–1: 0 lightens the pupil, 1 makes it nearly black.
    pub darken: f32,
}

/// Lightroom's slider defaults.
pub const DEFAULT_PUPIL_SIZE: f32 = 0.5;
pub const DEFAULT_DARKEN: f32 = 0.5;
/// Most corrections per photo.
pub const MAX_OPS: usize = 200;
/// The largest semi-axis, as a fraction of the long edge.
pub const MAX_RADIUS: f32 = 0.25;
/// The largest correlation kept; Camera Raw refuses ±1.
pub const MAX_CORRELATION: f32 = 0.95;

/// Why a photo takes no more corrections: it holds [`MAX_OPS`] already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CorrectionsFull;

impl CorrectionsFull {
    /// The sentence to show the user.
    pub fn message(self) -> String {
        "Too many red eye corrections on this photo".to_string()
    }
}

impl std::fmt::Display for CorrectionsFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for CorrectionsFull {}

/// Whether `ops` has room for another correction.
pub fn room_for_another(ops: &[RedEyeOp]) -> Result<(), CorrectionsFull> {
    if ops.len() < MAX_OPS {
        Ok(())
    } else {
        Err(CorrectionsFull)
    }
}

impl RedEyeOp {
    /// A new correction of `kind` over a pupil centred at `center`, with
    /// semi-axes `radius` and `correlation` as [`RedEyeOp`] keeps them. It
    /// takes Pupil Size and Darken from `selected`, the correction selected
    /// when it is made, as Lightroom carries them to the next, or else the
    /// defaults; a catchlight past the pupil's edge is pulled in to it
    /// ([`Self::fit_catchlight`]).
    pub fn new(
        kind: EyeKind,
        center: [f32; 2],
        radius: [f32; 2],
        correlation: f32,
        selected: Option<&RedEyeOp>,
    ) -> Self {
        let (pupil_size, darken) = selected.map_or((DEFAULT_PUPIL_SIZE, DEFAULT_DARKEN), |op| {
            (op.pupil_size, op.darken)
        });
        let mut op = RedEyeOp {
            kind,
            center,
            radius,
            correlation,
            pupil_size,
            darken,
        };
        op.fit_catchlight();
        op
    }
    pub fn validate(&self) -> Result<()> {
        let unit = |v: f32| v.is_finite() && (0. ..=1.).contains(&v);
        let position = |v: f32| v.is_finite() && v.abs() <= 2.;
        let radius = |r: f32| r.is_finite() && (1e-4..=MAX_RADIUS).contains(&r);
        ensure!(
            self.center.iter().all(|v| position(*v))
                && self.radius.iter().all(|r| radius(*r))
                && self.correlation.is_finite()
                && self.correlation.abs() <= MAX_CORRELATION
                && unit(self.pupil_size)
                && unit(self.darken)
                && match self.kind {
                    EyeKind::Pet {
                        catchlight: Some(c),
                    } => {
                        c.iter().all(|v| v.is_finite()) && catchlight_inside(c, self.correlation)
                    }
                    _ => true,
                },
            "Invalid red eye correction"
        );
        Ok(())
    }
    /// Points on the ellipse's outline in image space, on a photo of long-edge
    /// units `units` ([`ImageFrame::long_edges`](super::image_frame::ImageFrame::long_edges)).
    pub fn outline(&self, units: LongEdge, points: usize) -> Vec<[f32; 2]> {
        let (sx, sy) = units.radii(1.);
        let [a, b] = self.radius;
        let c = self.correlation;
        (0..points)
            .map(|i| {
                let t = i as f32 / points as f32 * std::f32::consts::TAU;
                // The Cholesky factor of [[a², cab], [cab, b²]] maps the unit circle
                // onto the ellipse.
                let (x, y) = (
                    a * t.cos(),
                    b * (c * t.cos() + (1. - c * c).sqrt() * t.sin()),
                );
                [self.center[0] + x * sx, self.center[1] + y * sy]
            })
            .collect()
    }
    /// Whether image-space position `p` lies inside the ellipse, on a photo of
    /// long-edge units `units`.
    pub fn contains(&self, p: [f32; 2], units: LongEdge) -> bool {
        let (sx, sy) = units.radii(1.);
        let d = [(p[0] - self.center[0]) / sx, (p[1] - self.center[1]) / sy];
        mahalanobis2(self.radius, self.correlation, d) <= 1.
    }
    /// The catchlight's image-space position, on a photo of long-edge units
    /// `units`.
    pub fn catchlight_at(&self, units: LongEdge) -> Option<[f32; 2]> {
        let EyeKind::Pet {
            catchlight: Some(c),
        } = self.kind
        else {
            return None;
        };
        let (sx, sy) = units.radii(1.);
        let half = half(self);
        Some([
            self.center[0] + c[0] * self.radius[0] * half * sx,
            self.center[1] + c[1] * self.radius[1] * half * sy,
        ])
    }
    /// Places the catchlight at image-space position `p`, kept within the pupil,
    /// on a photo of long-edge units `units`.
    pub fn set_catchlight(&mut self, p: [f32; 2], units: LongEdge) {
        let (sx, sy) = units.radii(1.);
        let half = half(self);
        let mut c = [
            (p[0] - self.center[0]) / (self.radius[0] * half * sx),
            (p[1] - self.center[1]) / (self.radius[1] * half * sy),
        ];
        c = within(c, self.correlation);
        if let EyeKind::Pet { catchlight } = &mut self.kind {
            *catchlight = Some(c);
        }
    }
    /// Pulls the catchlight in to the pupil's edge if it lies beyond it, as Lightroom's
    /// default can on a strongly tilted pupil.
    pub fn fit_catchlight(&mut self) {
        let correlation = self.correlation;
        if let EyeKind::Pet {
            catchlight: Some(c),
        } = &mut self.kind
        {
            *c = within(*c, correlation);
        }
    }
    /// Moves the ellipse by `delta` (image space), keeping its centre on the photo.
    pub fn translate(&mut self, delta: [f32; 2]) {
        self.center = [
            (self.center[0] + delta[0]).clamp(0., 1.),
            (self.center[1] + delta[1]).clamp(0., 1.),
        ];
    }
}

pub fn validate(ops: &[RedEyeOp]) -> Result<()> {
    ensure!(ops.len() <= MAX_OPS, "Too many red eye corrections");
    ops.iter().try_for_each(RedEyeOp::validate)
}

/// A photo's red eye corrections, as a list of [`RedEyeOp`]s.
///
/// Corrections this release cannot read (a type a later release adds) are kept aside
/// as they were saved, with their place in the list, and written back there, so they
/// never stop the photo's other local edits from loading and are not lost or reordered
/// when it is edited here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RedEyeList {
    ops: Vec<RedEyeOp>,
    /// Unreadable corrections and their positions in the saved list, in order.
    later: Vec<(usize, serde_json::Value)>,
}
impl RedEyeList {
    /// No corrections at all, readable or not.
    pub fn is_blank(&self) -> bool {
        self.ops.is_empty() && self.later.is_empty()
    }
}
impl From<Vec<RedEyeOp>> for RedEyeList {
    fn from(ops: Vec<RedEyeOp>) -> Self {
        Self {
            ops,
            later: Vec::new(),
        }
    }
}
impl std::ops::Deref for RedEyeList {
    type Target = Vec<RedEyeOp>;
    fn deref(&self) -> &Vec<RedEyeOp> {
        &self.ops
    }
}
impl std::ops::DerefMut for RedEyeList {
    fn deref_mut(&mut self) -> &mut Vec<RedEyeOp> {
        &mut self.ops
    }
}
impl Serialize for RedEyeList {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(self.ops.len() + self.later.len()))?;
        let mut ops = self.ops.iter();
        let mut later = self.later.iter().peekable();
        for at in 0.. {
            if let Some((_, value)) = later.next_if(|(i, _)| *i <= at) {
                seq.serialize_element(value)?;
            } else if let Some(op) = ops.next() {
                seq.serialize_element(op)?;
            } else if let Some((_, value)) = later.next() {
                seq.serialize_element(value)?;
            } else {
                break;
            }
        }
        seq.end()
    }
}
impl<'de> Deserialize<'de> for RedEyeList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut list = Self::default();
        for (i, value) in Vec::<serde_json::Value>::deserialize(d)?
            .into_iter()
            .enumerate()
        {
            match serde_json::from_value(value.clone()) {
                Ok(op) => list.ops.push(op),
                Err(_) => list.later.push((i, value)),
            }
        }
        Ok(list)
    }
}

/// Where the correction is half applied, in units of the ellipse, at Pupil Size 0 and
/// its growth to Pupil Size 1 (measured: 0.59 and 1.56).
const HALF_AT: f32 = 0.585;
const HALF_GROWTH: f32 = 0.975;
/// Pet Eye's half-way distance relative to Red Eye's (measured: 102 against 107 pixels).
const PET_HALF: f32 = 0.953;
/// The half-way distance of `op`'s falloff, in units of its ellipse.
pub fn half(op: &RedEyeOp) -> f32 {
    let half = HALF_AT + HALF_GROWTH * op.pupil_size;
    match op.kind {
        EyeKind::Red => half,
        EyeKind::Pet { .. } => half * PET_HALF,
    }
}
/// `d`'s squared distance from the centre of the ellipse with semi-axes `radius` and
/// `correlation`, in units of the ellipse.
pub fn mahalanobis2(radius: [f32; 2], correlation: f32, d: [f32; 2]) -> f32 {
    let (x, y) = (d[0] / radius[0], d[1] / radius[1]);
    (x * x - 2. * correlation * x * y + y * y) / (1. - correlation * correlation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrections_keep_their_stored_form() {
        let pet = RedEyeOp {
            kind: EyeKind::Pet {
                catchlight: Some(DEFAULT_CATCHLIGHT),
            },
            center: [0.5, 0.25],
            radius: [0.02, 0.03],
            correlation: 0.,
            pupil_size: DEFAULT_PUPIL_SIZE,
            darken: DEFAULT_DARKEN,
        };
        let json = serde_json::to_value(&pet).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": {"Pet": {"catchlight": [0.182_f32, -0.152_f32]}},
                "center": [0.5, 0.25],
                "radius": [0.02_f32, 0.03_f32],
                "correlation": 0.0,
                "pupil_size": 0.5,
                "darken": 0.5,
            })
        );
        // Kind and correlation were added later; older corrections are Red Eye, untilted.
        let old: RedEyeOp = serde_json::from_str(
            r#"{"center":[0.5,0.5],"radius":[0.02,0.02],"pupil_size":0.5,"darken":0.5}"#,
        )
        .unwrap();
        assert_eq!((old.kind, old.correlation), (EyeKind::Red, 0.));
        assert!(validate(&[pet, old]).is_ok());
    }

    #[test]
    fn a_new_correction_takes_the_selected_one_s_settings() {
        let pet = EyeType::Pet.new_kind();
        assert_eq!(
            pet,
            EyeKind::Pet {
                catchlight: Some(DEFAULT_CATCHLIGHT)
            }
        );
        assert_eq!(EyeType::of(pet), EyeType::Pet);
        assert_eq!(EyeType::Red.new_kind(), EyeKind::Red);
        let first = RedEyeOp::new(EyeKind::Red, [0.5, 0.5], [0.01, 0.02], 0., None);
        assert_eq!(
            (first.pupil_size, first.darken),
            (DEFAULT_PUPIL_SIZE, DEFAULT_DARKEN)
        );
        let selected = RedEyeOp {
            pupil_size: 0.8,
            darken: 0.1,
            ..first
        };
        let next = RedEyeOp::new(EyeKind::Red, [0.2, 0.2], [0.01, 0.01], 0., Some(&selected));
        assert_eq!((next.pupil_size, next.darken), (0.8, 0.1));
        // Lightroom's catchlight lies past a strongly tilted pupil's edge.
        let tilted = RedEyeOp::new(pet, [0.5, 0.5], [0.02, 0.02], 0.95, None);
        let EyeKind::Pet {
            catchlight: Some(c),
        } = tilted.kind
        else {
            panic!("{tilted:?}");
        };
        assert!(!catchlight_inside(DEFAULT_CATCHLIGHT, 0.95));
        assert!(catchlight_inside(c, 0.95));
        tilted.validate().unwrap();
    }

    #[test]
    fn a_new_correction_keeps_to_the_limit() {
        let op = RedEyeOp::new(EyeKind::Red, [0.5, 0.5], [0.01, 0.01], 0., None);
        let mut ops = vec![op.clone(); MAX_OPS - 1];
        assert_eq!(room_for_another(&ops), Ok(()));
        ops.push(op);
        assert_eq!(room_for_another(&ops), Err(CorrectionsFull));
        assert_eq!(
            CorrectionsFull.to_string(),
            "Too many red eye corrections on this photo"
        );
    }

    #[test]
    fn validation_keeps_its_limits() {
        let mut op = RedEyeOp {
            kind: EyeKind::Red,
            center: [0.5, 0.5],
            radius: [0.25, 0.01],
            correlation: 0.95,
            pupil_size: 1.,
            darken: 0.,
        };
        assert!(op.validate().is_ok());
        op.correlation = 0.96;
        assert!(op.validate().is_err());
        op.correlation = 0.;
        op.radius[0] = 0.2501;
        assert!(op.validate().is_err());
        op.radius[0] = 0.1;
        assert!(validate(&vec![op.clone(); 200]).is_ok());
        assert!(validate(&vec![op; 201]).is_err());
    }

    /// A pet eye with catchlight `c` on a pupil with `correlation`.
    fn pet(c: [f32; 2], correlation: f32) -> RedEyeOp {
        RedEyeOp {
            kind: EyeKind::Pet {
                catchlight: Some(c),
            },
            center: [0.5, 0.5],
            radius: [0.02, 0.03],
            correlation,
            pupil_size: DEFAULT_PUPIL_SIZE,
            darken: DEFAULT_DARKEN,
        }
    }

    /// The catchlight after one fit, and whether a second fit leaves it there.
    fn fit_twice(c: [f32; 2], correlation: f32) -> ([f32; 2], RedEyeOp, RedEyeOp) {
        let mut once = pet(c, correlation);
        once.fit_catchlight();
        let mut twice = once.clone();
        twice.fit_catchlight();
        let EyeKind::Pet {
            catchlight: Some(fitted),
        } = once.kind
        else {
            unreachable!()
        };
        (fitted, once, twice)
    }

    #[test]
    fn a_fitted_catchlight_stays_where_the_first_fit_put_it() {
        // The desktop's drawer fits the selected catchlight every frame, so a fit that
        // moves its own result records a History step on a frame with no input.
        // Lightroom's default catchlight on a tilted pupil a search found, and
        // catchlights dragged past the rim of an upright and a tilted pupil.
        for (c, correlation) in [
            (DEFAULT_CATCHLIGHT, 0.944_209_3),
            ([-2.99, -2.98], 0.),
            ([-3., -2.34], 0.9),
        ] {
            let (fitted, once, twice) = fit_twice(c, correlation);
            assert_eq!(once, twice, "{c:?} at {correlation} fitted to {fitted:?}");
            once.validate().unwrap();
        }
    }

    #[test]
    fn a_second_fit_never_moves_a_catchlight() {
        // A fixed xorshift sequence: positions up to three semi-axes out, over the
        // correlations a correction can have.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut unit = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u64 << 24) as f32
        };
        for _ in 0..200_000 {
            let correlation = (unit() * 2. - 1.) * MAX_CORRELATION;
            let c = [unit() * 6. - 3., unit() * 6. - 3.];
            let (fitted, once, twice) = fit_twice(c, correlation);
            assert_eq!(once, twice, "{c:?} at {correlation} fitted to {fitted:?}");
            assert!(
                once.validate().is_ok(),
                "{c:?} at {correlation} fitted to {fitted:?}"
            );
        }
    }
}
