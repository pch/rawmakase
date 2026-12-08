//! Film negative conversion as a recipe stores it: a scan of a colour or black & white
//! negative turned into a positive before white balance. RAWmakase's own setting:
//! Lightroom has none, so XMP neither reads nor writes it. How the stored values
//! render, and how a new film base keeps the rest, is this module's
//! ([`NegativeConversion::levels`], [`NegativeConversion::with_base`]); rendering
//! them per pixel, the film base picker and Auto are `develop::negative`'s.
//!
//! The values are the film's, measured in the decoded camera values of the scan (a
//! RAW's camera RGB, or a rendered file's linear ProPhoto RGB): the same values the
//! renderer converts. The model works in density above the film base,
//! `d = log10(base / v)` per channel, so the base is 0 and denser film (a brighter
//! scene) is larger. A base nobody picked is [`UNPICKED_BASE`], the decode's white, so
//! densities are then of the scan itself.
//!
//! The levels are stored in the fields 0.10.0 stored them in, and keep what they
//! meant there: `dmax` is the density that renders at 1.0 before white balance, and its
//! range to `dmin` sets the contrast. What changed is the black point: the frame's thin
//! end (`dmin`) renders black unless a film base is picked, and then the base does. So
//! an edit renders in either release as it was made, from the midtones up, and only
//! the black point differs. A release that predates the black point reads the same
//! fields, so it opens, renders and saves the edit, only without the black point.
//!
//! A scan SilverFast declares linear ([`Metadata::linear_scan`]) decodes as linear
//! light now, where earlier releases decoded it through sRGB's curve: a conversion
//! says whether its values are known to be of this release's decode ([`ScanDecode`]),
//! saved beside it ([`saved`]). One saved before is carried into the linear decode
//! where it is used ([`NegativeConversion::for_photo`]), and one moved to another photo
//! is resolved on its own first ([`NegativeConversion::transferred`]).
use crate::camera_data::Metadata;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// The kind of film a scan is of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilmType {
    /// A colour negative, orange mask and all: each channel is converted with its own
    /// levels.
    #[default]
    Colour,
    /// A black & white negative: one density, the channels' mean, so the scan's colour
    /// (a toned base, the light source) leaves no cast.
    BlackWhite,
}

/// The largest film base a recipe may hold, in camera values: far above the white of
/// any decode, which a base picked on unclipped film cannot reach.
pub const MAX_BASE: f32 = 100.;
/// The largest density magnitude `dmin` and `dmax` may hold: ten decades, far beyond
/// any film.
pub const MAX_DENSITY: f32 = 10.;
/// The smallest density range (`dmax - dmin`) per channel. The range divides, so a
/// narrower one would stretch the scan's noise into the whole tonal range.
pub const MIN_DENSITY_RANGE: f32 = 0.05;
/// The film base of a conversion nobody has picked a base for: the decode's white (1.0,
/// where a camera's green channel clips), so densities are of the scan itself. No
/// picked base is this: the picker refuses a patch at 98% of the sensor's white.
pub const UNPICKED_BASE: [f32; 3] = [1.; 3];
/// The film's contrast (gamma): density per decade of scene exposure along the
/// characteristic curve's straight line. A frame's scene range is its mean density
/// range divided by it.
///
/// Provisional: about 0.6 is typical of colour negative film, and close for black &
/// white film developed normally. A fixed scene range of two decades was tried first
/// and crushed thin camera-scanned black & white negatives. To be fitted per stock once
/// datasheet curves or a chart shot on film are available.
pub const FILM_GAMMA: f32 = 0.6;
/// Scene middle grey: where Auto places the frame's midtones (before the camera's
/// baseline exposure, [`grey_before`]), and where a picked film base keeps them.
pub const MID_GREY: f32 = 0.18;
/// The fewest decades of scene exposure a channel renders between its black point and
/// its white, so a base picked denser than the frame still renders a positive.
const MIN_WHITE: f32 = 0.01;

/// Whether a conversion's base and levels are known to be in the values this release
/// decodes its photo to. Only a scan SilverFast declares linear
/// ([`Metadata::linear_scan`]) decodes otherwise than in earlier releases (as linear
/// light, not through sRGB's curve), so only there does it matter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScanDecode {
    /// In the values its photo decoded to when it was measured, in this release or
    /// an earlier one: a conversion saved without the mark of [`Self::Current`]
    /// ([`saved`]). On a linear scan these are of the earlier decode, through sRGB's
    /// curve, and are carried into this one ([`NegativeConversion::for_photo`]).
    #[default]
    Earlier,
    /// In the values this release decodes its photo to: measured or carried on a
    /// linear scan, or brought onto one from another photo
    /// ([`NegativeConversion::transferred`]). Carried no further.
    Current,
}

/// A film negative conversion (see the module documentation).
///
/// A field from a later release is refused rather than dropped, as in the recipe's
/// other settings: the conversion would otherwise render differently from how it was
/// made. 0.10.0 refuses one too, and would then not read the photo's edit at all, so
/// the levels stay in the fields it knows; the decode they are in is saved apart
/// ([`saved`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NegativeConversion {
    pub film: FilmType,
    /// The film base (the unexposed film, orange mask and all) in decoded camera
    /// values: density 0, and the black point once picked. [`UNPICKED_BASE`] when
    /// nobody picked one.
    pub base: [f32; 3],
    /// The density above the base of the frame's thin end, per channel, while no base
    /// is picked, which is then the black point. Its range to `dmax` sets each
    /// channel's share of the contrast ([`Levels::slope`]); with a base picked, that is
    /// all it sets ([`NegativeConversion::with_base`]).
    pub dmin: [f32; 3],
    /// The density above the base that renders at 1.0 before white balance, per
    /// channel.
    pub dmax: [f32; 3],
    /// Which decode of a linear scan the base and levels are in. Saved at the
    /// recipe's top level ([`saved`]), not here.
    #[serde(skip)]
    pub decode: ScanDecode,
}

/// How a conversion renders each channel. With `d` the density above the base (black
/// & white film: the channels' mean),
///
/// ```text
/// E(d) = 10^((d − black) · slope) − 1                  scene exposure above the black point
/// out  = max(E(d), 0) / E(white)                       1.0 at `white`
/// ```
///
/// The black point is a subtraction in linear light, as a black point is anywhere
/// else. Film thinner than it renders black: it holds nothing but the base's
/// unevenness and the scan's noise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    /// The density above the base that renders black: 0 (the base) once a base is
    /// picked, `dmin` otherwise.
    pub black: [f32; 3],
    /// Decades of scene exposure per unit of density: the inverse of the film's gamma
    /// ([`FILM_GAMMA`]) on average over the channels, each channel's share of it from
    /// its range `dmax - dmin`, so a grey renders grey whatever the layers' gammas.
    pub slope: [f32; 3],
    /// The density above the base that renders at 1.0: `dmax`.
    pub white: [f32; 3],
}

impl Levels {
    /// The value density `d` (above the base, per channel) renders at, before white
    /// balance.
    pub fn render(&self, d: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|c| {
            // Relative to the white, `(10^(x − white) − 10^−white) / (1 − 10^−white)`,
            // so a white hundreds of decades above the black point stays finite. The
            // white is above the black point in a valid conversion.
            let slope = f64::from(self.slope[c]);
            let white = f64::from(self.white[c] - self.black[c]) * slope;
            let x = f64::from(d[c] - self.black[c]) * slope;
            let floor = 10f64.powf(-white);
            ((10f64.powf(x - white) - floor).max(0.) / (1. - floor)) as f32
        })
    }
}

/// The least light a value carried into a linear scan's decode keeps
/// ([`NegativeConversion::for_photo`]), so its density stays finite: the renderer's
/// own floor.
const LEAST_LIGHT: f32 = 1e-6;

/// The value `v` of a scan SilverFast declares linear, as earlier releases decoded it
/// (linear ProPhoto of its samples through sRGB's curve, in sRGB's primaries), as
/// this release decodes the same samples: linear light in those primaries.
fn linear_decode_of(v: [f32; 3]) -> [f32; 3] {
    use crate::camera_profiles::{PRO_TO_RGB, RGB_TO_PRO};
    use crate::color::{mul, srgb_encode};
    let decoded = mul(PRO_TO_RGB, v);
    mul(RGB_TO_PRO, decoded.map(|v| srgb_encode(v.max(0.))))
}

/// The value a frame's middle grey renders at, before the camera's baseline
/// exposure `camera_exposure` (`Recipe::camera_exposure`) is applied: [`MID_GREY`] once
/// it is. Auto places a frame's middle grey there, and picking a base keeps it there.
pub fn grey_before(camera_exposure: f32) -> f32 {
    MID_GREY * (-camera_exposure).exp2()
}

/// `hi`, or the nearest value above it whose difference from `lo` is at least
/// [`MIN_DENSITY_RANGE`] as `f32`s, which `validate` checks, whatever the sums before
/// were. Set directly, then corrected by the larger value's ulp at most a few times:
/// the subtraction rounds to within that, at any magnitude. `lo` is within
/// [`MAX_DENSITY`] less twice the minimum, so the result is within [`MAX_DENSITY`].
fn at_least_the_minimum_range(lo: f32, hi: f32) -> f32 {
    let mut hi = hi.max(lo + MIN_DENSITY_RANGE);
    for _ in 0..4 {
        if hi - lo >= MIN_DENSITY_RANGE {
            return hi;
        }
        let larger = lo.abs().max(hi.abs()).max(MIN_DENSITY_RANGE);
        hi += larger.next_up() - larger;
    }
    debug_assert!(
        false,
        "{lo} {hi}: the range took more than four corrections"
    );
    lo + 2. * MIN_DENSITY_RANGE
}

/// Decades of scene exposure a frame with density ranges `range` spans: their mean
/// through the film's gamma.
fn decades(range: [f32; 3]) -> f32 {
    range.iter().sum::<f32>() / 3. / FILM_GAMMA
}

/// Decades of scene exposure above a frame's black point at which levels spanning
/// `decades` render `grey`.
fn above_black(decades: f64, grey: f64) -> f64 {
    scaled_exposure(decades, grey)
}

/// `log10(1 + k · (10^x − 1))`: the decades above a black point at which a value `k`
/// times that of `x` decades lies. For `x` past 16 decades the 1s are below a `f64`'s
/// precision against `10^x`, so it is `x + log10(k)`, which stays finite where `10^x`
/// overflows (a narrow channel's slope beside wide ones takes `x` past 308).
fn scaled_exposure(x: f64, k: f64) -> f64 {
    if x > 16. {
        x + k.log10()
    } else {
        (1. + k * (10f64.powf(x) - 1.)).log10()
    }
}

impl NegativeConversion {
    /// A conversion of `film` that nothing has measured yet: no base picked, so
    /// densities are of the scan itself, its black point at the scan's white and
    /// densities up to 1.5 as the frame. A scan's densest highlights are about that
    /// high (the base's own 0.2 to 0.5, plus about 1 for a normal scene), so the frame
    /// shows a recognisable positive, still tinted by the mask, until the film base
    /// picker and Auto measure it.
    pub fn new(film: FilmType) -> Self {
        Self {
            film,
            base: UNPICKED_BASE,
            dmin: [0.; 3],
            dmax: [1.5; 3],
            decode: ScanDecode::default(),
        }
    }

    /// A conversion of `film` with no base picked and levels `dmin` and `dmax`, as
    /// measured, kept valid as a recipe holds them: each channel's range at least
    /// [`MIN_DENSITY_RANGE`] as `f32`s, however `dmax` rounded, and within
    /// [`MAX_DENSITY`].
    pub fn from_levels(film: FilmType, dmin: [f32; 3], dmax: [f32; 3]) -> Self {
        Self::new(film).stored(dmin.map(f64::from), dmax.map(f64::from))
    }

    /// Whether a film base was picked, which is then the black point.
    pub fn base_picked(&self) -> bool {
        self.base != UNPICKED_BASE
    }

    /// Whether the levels were measured (by Auto, or pasted): they aren't
    /// [`Self::new`]'s for this film and base.
    pub fn levels_measured(&self) -> bool {
        *self != Self::unmeasured(self.film, self.decode).shifted(self.base)
    }

    /// [`Self::new`]'s levels of `film`, in `decode`'s values.
    fn unmeasured(film: FilmType, decode: ScanDecode) -> Self {
        Self {
            decode,
            ..Self::new(film)
        }
    }

    /// This conversion in the values the photo `m` describes decodes to in this
    /// release: what renders it, and what anything measured on the photo now (the
    /// film base picker, Auto) is combined with.
    ///
    /// A conversion of a scan SilverFast declares linear saved by an earlier release,
    /// in the values that decoded it through sRGB's curve ([`ScanDecode::Earlier`]),
    /// keeps what its values mean, carried into the linear decode: the picked base is
    /// the same patch of film, and the black point and the white (`dmin` and `dmax`)
    /// the same densities of film, each a value of the old decode taken back to the
    /// file's samples and decoded as linear light. The midtones then render where the
    /// linear decode's density range puts them, as do Auto's levels measured on it.
    /// Levels nothing measured stay unmeasured. Every other conversion is as it is.
    pub fn for_photo(&self, m: &Metadata) -> Self {
        if !m.linear_scan || self.decode == ScanDecode::Current {
            return self.clone();
        }
        let base = match self.base_picked() {
            true => linear_decode_of(self.base),
            false => UNPICKED_BASE,
        };
        let unmeasured = Self::new(self.film).shifted(base);
        let mut n = match self.levels_measured() {
            false => unmeasured,
            true => {
                let level = |d: [f32; 3]| -> [f64; 3] {
                    let v = std::array::from_fn(|c| self.base[c] * 10f32.powf(-d[c]));
                    let v = linear_decode_of(v);
                    let d: [f64; 3] = std::array::from_fn(|c| {
                        (f64::from(base[c]) / f64::from(v[c].max(LEAST_LIGHT))).log10()
                    });
                    match self.film {
                        FilmType::Colour => d,
                        // One density, the channels' mean, as the film renders.
                        FilmType::BlackWhite => [d.iter().sum::<f64>() / 3.; 3],
                    }
                };
                Self {
                    base,
                    ..self.clone()
                }
                .stored(level(self.dmin), level(self.dmax))
            }
        };
        n.decode = ScanDecode::Current;
        n
    }

    /// This conversion moved from the photo `source` describes onto the one `target`
    /// describes (Paste, Sync, Auto Sync): resolved on its own photo first
    /// ([`Self::for_photo`]), so its values are of this release's decode of `source`.
    /// That is how a linear scan `target` takes them: as current, never carried again.
    /// (Measured on an ordinary TIFF, its values are already in this release's decoded
    /// light, which carrying would take for an earlier release's.)
    pub fn transferred(&self, source: &Metadata, target: &Metadata) -> Self {
        match target.linear_scan {
            true => self.resolved(source),
            false => self.for_photo(source),
        }
    }

    /// This conversion in this release's decode of the photo `m` describes
    /// ([`Self::for_photo`]), marked as such ([`ScanDecode::Current`]): what leaves the
    /// photo for another, or for a preset made on it, so a linear scan it reaches
    /// takes it as it is.
    pub fn resolved(&self, m: &Metadata) -> Self {
        Self {
            decode: ScanDecode::Current,
            ..self.for_photo(m)
        }
    }

    /// This conversion's film with `measured`'s levels: Auto's, measured with this
    /// conversion's film and base. `measured` is in the photo's decode in this release
    /// ([`Self::for_photo`]), which may hold this base in other values: the base and
    /// the decode come with the levels.
    pub fn with_levels_of(&self, measured: &Self) -> Self {
        Self {
            film: self.film,
            ..measured.clone()
        }
    }

    /// This conversion for `film` instead. The base is the scan's and is kept. Black &
    /// white film has one density, so levels measured per channel become their mean
    /// (one pair for every channel, which renders without a cast); a colour negative
    /// keeps them. Levels nothing measured stay unmeasured.
    pub fn with_film(&self, film: FilmType) -> Self {
        if !self.levels_measured() {
            return Self::unmeasured(film, self.decode).shifted(self.base);
        }
        // The channels' mean can round a range at the minimum under it.
        let n = self.averaged_for(film);
        Self {
            film,
            ..n.stored(n.dmin.map(f64::from), n.dmax.map(f64::from))
        }
    }

    /// This conversion with its levels as `film` renders them: black & white's are the
    /// channels' mean.
    fn averaged_for(&self, film: FilmType) -> Self {
        let mean = |v: [f32; 3]| [(v[0] + v[1] + v[2]) / 3.; 3];
        match film {
            FilmType::Colour => self.clone(),
            FilmType::BlackWhite => Self {
                dmin: mean(self.dmin),
                dmax: mean(self.dmax),
                ..self.clone()
            },
        }
    }

    /// How this conversion renders ([`Levels`]). `dmax` renders at 1.0 and each
    /// channel's slope comes from its range, as in 0.10.0; the black point is the
    /// picked base, or with none the frame's thin end, `dmin`.
    ///
    /// So a 0.10.0 edit renders as it did there from the midtones up, only with a black
    /// point. Without a base `dmin` and `dmax` are the frame's levels (its thin end and
    /// its white); with one, [`Self::with_base`] sets them so the frame's middle grey
    /// renders where those levels put it.
    pub fn levels(&self) -> Levels {
        let n = self.averaged_for(self.film);
        let range: [f32; 3] = std::array::from_fn(|c| n.dmax[c] - n.dmin[c]);
        let slope = range.map(|r| decades(range) / r);
        if !self.base_picked() {
            return Levels {
                black: n.dmin,
                slope,
                white: n.dmax,
            };
        }
        Levels {
            black: [0.; 3],
            slope,
            white: std::array::from_fn(|c| n.dmax[c].max(MIN_WHITE / slope[c])),
        }
    }

    /// This conversion with film base `base`: one picked from the scan, or
    /// [`UNPICKED_BASE`] to go back to the frame's thin end as the black point. Only
    /// the black point moves: the frame's levels are re-expressed above the new base,
    /// as density above it is, and with a base picked, each channel's white is set
    /// where its slope puts the frame's middle grey at `grey` ([`grey_before`] the
    /// photo's baseline exposure, where Auto places it). So a grey there renders as it
    /// did, in every channel; each channel keeps its contrast; and clearing with the
    /// same `grey` gives back the levels the base was picked on (to a float's
    /// rounding). With another `grey` (the conversion pasted onto a photo with another
    /// baseline exposure) it gives the levels that keep the middle grey at that one, and
    /// from a white at or below the base, the levels whose pick renders as it does
    /// ([`Self::frame`]). Moving the black point down to the base lifts what lies
    /// between them a little, and differently in each channel where the base sits off
    /// the greys' line (the layers' fog): the shadows, not the midtones. Levels nothing
    /// measured stay unmeasured.
    ///
    /// Deterministic, so the same levels with the same base and grey give the same
    /// conversion however they got there: Auto measures the scan's own densities and
    /// moves them onto a picked base through this.
    pub fn with_base(&self, base: [f32; 3], grey: f32) -> Self {
        if base == self.base {
            return self.clone();
        }
        if !self.levels_measured() {
            return Self::unmeasured(self.film, self.decode).shifted(base);
        }
        let frame = self.frame(grey).shifted(base);
        if base == UNPICKED_BASE {
            frame
        } else {
            frame.picked(grey)
        }
    }

    /// The frame's levels this conversion's were set from: its own without a picked
    /// base, else what [`Self::picked`] took them from. Read from the white the levels
    /// render with ([`Self::levels`]), so a conversion [`Self::picked`] can't have
    /// made, its white at or below its base (0.10.0 let a base be picked denser than
    /// the frame), gives the frame whose pick renders as it does. Densities beyond what
    /// a recipe holds are brought within it ([`Self::stored`]).
    fn frame(&self, grey: f32) -> Self {
        if !self.base_picked() {
            return self.averaged_for(self.film);
        }
        let n = self.averaged_for(self.film);
        let range: [f32; 3] = std::array::from_fn(|c| n.dmax[c] - n.dmin[c]);
        let (decades, grey) = (f64::from(decades(range)), f64::from(grey));
        let above = above_black(decades, grey);
        let (mut dmin, mut dmax) = ([0f64; 3], [0f64; 3]);
        for c in 0..3 {
            let slope = decades / f64::from(range[c]);
            let white = (f64::from(n.dmax[c]) * slope).max(f64::from(MIN_WHITE));
            let mid = scaled_exposure(white, grey);
            dmin[c] = (mid - above) / slope;
            dmax[c] = dmin[c] + f64::from(range[c]);
        }
        n.stored(dmin, dmax)
    }

    /// Frame levels above a picked base (`self.base`) as the base renders them: each
    /// channel's slope as the frame's, and its white where that slope puts the density
    /// the frame's levels render at `grey` at `grey`.
    fn picked(&self, grey: f32) -> Self {
        let range: [f32; 3] = std::array::from_fn(|c| self.dmax[c] - self.dmin[c]);
        let (decades, grey) = (f64::from(decades(range)), f64::from(grey));
        let above = above_black(decades, grey);
        let (mut dmin, mut dmax) = ([0f64; 3], [0f64; 3]);
        for c in 0..3 {
            let slope = decades / f64::from(range[c]);
            // The floor is on the white, as the levels' and [`Self::frame`]'s are: on
            // the middle grey's exposure it would move the white of a frame whose grey
            // sits barely above the new black point, and the midtones with it.
            let mid = f64::from(self.dmin[c]) * slope + above;
            let white = match mid > 0. {
                true => scaled_exposure(mid, 1. / grey),
                false => 0.,
            }
            .max(f64::from(MIN_WHITE));
            dmax[c] = white / slope;
            dmin[c] = dmax[c] - f64::from(range[c]);
        }
        self.stored(dmin, dmax)
    }

    /// This conversion's levels above `base` instead of its own base, as they are.
    fn shifted(&self, base: [f32; 3]) -> Self {
        if base == self.base {
            return self.clone();
        }
        let n = self.averaged_for(self.film);
        let log = |v: [f32; 3]| v.map(|v| f64::from(v).log10());
        let (from, to) = (log(self.base), log(base));
        // Density above the new base is density above the old one, plus this: one
        // value for black & white film, whose density is the channels' mean.
        let shift: [f64; 3] = match self.film {
            FilmType::Colour => std::array::from_fn(|c| to[c] - from[c]),
            FilmType::BlackWhite => [(0..3).map(|c| to[c] - from[c]).sum::<f64>() / 3.; 3],
        };
        Self {
            base,
            ..n.stored(
                std::array::from_fn(|c| f64::from(n.dmin[c]) + shift[c]),
                std::array::from_fn(|c| f64::from(n.dmax[c]) + shift[c]),
            )
        }
    }

    /// This conversion with levels `dmin` and `dmax`, kept valid: each channel's
    /// range at least [`MIN_DENSITY_RANGE`] as `f32`s, and within [`MAX_DENSITY`].
    fn stored(&self, dmin: [f64; 3], dmax: [f64; 3]) -> Self {
        let limit = f64::from(MAX_DENSITY - 2. * MIN_DENSITY_RANGE);
        let mut n = self.clone();
        for c in 0..3 {
            n.dmin[c] = dmin[c].clamp(-limit, limit) as f32;
            n.dmax[c] = dmax[c].clamp(-limit, f64::from(MAX_DENSITY)) as f32;
            n.dmax[c] = at_least_the_minimum_range(n.dmin[c], n.dmax[c]);
        }
        n
    }

    /// Refuses values the conversion can't render: a base that isn't a positive
    /// finite camera value, densities that aren't finite, and a channel whose
    /// `dmax - dmin` is below [`MIN_DENSITY_RANGE`].
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.base
                .iter()
                .all(|v| v.is_finite() && *v > 0. && *v <= MAX_BASE),
            "Invalid film base"
        );
        ensure!(
            (0..3).all(|c| {
                let (lo, hi) = (self.dmin[c], self.dmax[c]);
                lo.is_finite()
                    && hi.is_finite()
                    && lo.abs() <= MAX_DENSITY
                    && hi.abs() <= MAX_DENSITY
                    && hi - lo >= MIN_DENSITY_RANGE
            }),
            "Invalid film density range"
        );
        Ok(())
    }
}

/// How a recipe saves its conversion (`Recipe::negative`): in `negative`, the fields
/// 0.10.0 reads, and, for one known to be in this release's decode ([`ScanDecode::Current`]),
/// a copy of it beside it at the recipe's top level, [`saved::MARK`]. 0.10.0 refuses
/// a field it doesn't know inside the conversion, but keeps one at the top level as
/// it keeps any setting from a later release, and writes it back unchanged.
///
/// The copy says which conversion it is the mark of: a conversion an earlier release
/// changed since (its Auto, measured in its own decode) no longer matches it and
/// reads as [`ScanDecode::Earlier`], as do a copy that doesn't read and a conversion
/// without one.
pub mod saved {
    use super::{NegativeConversion, ScanDecode};
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serializer};

    /// The top-level key of the copy of a conversion in this release's decode.
    pub const MARK: &str = "negative_linear_scan";

    pub fn serialize<S: Serializer>(
        n: &Option<NegativeConversion>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        if let Some(n) = n {
            map.serialize_entry("negative", n)?;
            if n.decode == ScanDecode::Current {
                map.serialize_entry(MARK, n)?;
            }
        }
        map.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<NegativeConversion>, D::Error> {
        #[derive(Deserialize)]
        struct Saved {
            #[serde(default)]
            negative: Option<NegativeConversion>,
            #[serde(default, rename = "negative_linear_scan")]
            mark: Option<serde_json::Value>,
        }
        let Saved { negative, mark } = Saved::deserialize(d)?;
        Ok(negative.map(|mut n| {
            let mark = mark.and_then(|v| serde_json::from_value::<NegativeConversion>(v).ok());
            if mark.as_ref() == Some(&n) {
                n.decode = ScanDecode::Current;
            }
            n
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_conversion_is_valid_for_either_film() {
        for film in [FilmType::Colour, FilmType::BlackWhite] {
            let n = NegativeConversion::new(film);
            assert_eq!(n.film, film);
            assert!(!n.base_picked() && !n.levels_measured());
            n.validate().unwrap();
        }
    }

    #[test]
    fn validation_refuses_values_the_conversion_cannot_render() {
        let ok = NegativeConversion::new(FilmType::Colour);
        type Change = (&'static str, fn(&mut NegativeConversion));
        let bad: [Change; 10] = [
            ("zero base", |n| n.base[1] = 0.),
            ("negative base", |n| n.base[0] = -0.5),
            ("NaN base", |n| n.base[2] = f32::NAN),
            ("infinite base", |n| n.base[2] = f32::INFINITY),
            ("huge base", |n| n.base[2] = 1e6),
            ("dmax below dmin", |n| {
                n.dmin[1] = 1.;
                n.dmax[1] = 0.5
            }),
            ("dmax equal to dmin", |n| n.dmax[0] = n.dmin[0]),
            ("range below the minimum", |n| n.dmax[2] = 0.01),
            ("NaN density", |n| n.dmin[2] = f32::NAN),
            ("infinite density", |n| n.dmax[1] = f32::INFINITY),
        ];
        for (name, change) in bad {
            let mut n = ok.clone();
            change(&mut n);
            assert!(n.validate().is_err(), "{name}");
        }
        // Negative densities are fine: a frame may be thinner than the base picked.
        let mut n = ok;
        n.dmin = [-0.1, 0., 0.05];
        n.base = [0.02, 0.8, 3.];
        n.validate().unwrap();
    }

    /// Changing the film keeps the scan's base; black & white gets one pair of levels
    /// for every channel, and stays valid. Levels nothing measured stay so.
    #[test]
    fn changing_the_film_keeps_the_base() {
        let colour = NegativeConversion {
            base: [0.9, 0.55, 0.3],
            dmin: [0.05, 0.1, 0.15],
            dmax: [1.1, 1.3, 1.5],
            ..NegativeConversion::new(FilmType::Colour)
        };
        let bw = colour.with_film(FilmType::BlackWhite);
        assert_eq!(bw.film, FilmType::BlackWhite);
        assert_eq!(bw.base, colour.base);
        assert!(bw.dmin.iter().all(|d| (d - 0.1).abs() < 1e-6), "{bw:?}");
        assert!(bw.dmax.iter().all(|d| (d - 1.3).abs() < 1e-6), "{bw:?}");
        bw.validate().unwrap();
        let back = bw.with_film(FilmType::Colour);
        assert_eq!(
            back,
            NegativeConversion {
                film: FilmType::Colour,
                ..bw
            }
        );
        assert_eq!(colour.with_film(FilmType::Colour), colour);
        let unmeasured = NegativeConversion::new(FilmType::Colour).with_base(colour.base, MID_GREY);
        assert!(unmeasured.base_picked() && !unmeasured.levels_measured());
        let bw = unmeasured.with_film(FilmType::BlackWhite);
        assert_eq!(bw.base, colour.base);
        assert!(!bw.levels_measured(), "{bw:?}");
    }

    /// The stored names: renaming one would make every saved conversion unreadable.
    #[test]
    fn a_conversion_keeps_its_stored_names() {
        let n = NegativeConversion::new(FilmType::BlackWhite);
        let v = serde_json::to_value(&n).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "film": "black_white",
                "base": [1.0, 1.0, 1.0],
                "dmin": [0.0, 0.0, 0.0],
                "dmax": [1.5, 1.5, 1.5],
            })
        );
        assert_eq!(serde_json::from_value::<NegativeConversion>(v).unwrap(), n);
        assert_eq!(
            serde_json::to_value(FilmType::Colour).unwrap(),
            serde_json::json!("colour")
        );
    }

    /// 0.10.0's conversion, as that release reads it: these fields and no others.
    #[derive(Debug, Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Release0_10 {
        film: FilmType,
        base: [f32; 3],
        dmin: [f32; 3],
        dmax: [f32; 3],
    }

    /// 0.10.0 refuses a field it doesn't know inside the conversion, and then reads
    /// none of the photo's edit. A conversion with a picked base and levels writes only
    /// the fields 0.10.0 reads, so that release opens the edit, and what it writes back
    /// reads here as it was.
    #[test]
    fn release_0_10_reads_a_conversion_with_a_black_point() {
        let n = NegativeConversion {
            base: [1.; 3],
            dmin: [0.3, 0.45, 0.6],
            dmax: [1.4, 1.5, 1.7],
            ..NegativeConversion::new(FilmType::Colour)
        }
        .with_base([0.4, 0.3, 0.2], MID_GREY);
        let written = serde_json::to_value(&n).unwrap();
        let old: Release0_10 = serde_json::from_value(written.clone()).unwrap();
        assert_eq!((old.base, old.dmin, old.dmax), (n.base, n.dmin, n.dmax));
        let back: NegativeConversion =
            serde_json::from_value(serde_json::to_value(&old).unwrap()).unwrap();
        assert_eq!(back, n);
        // What it refuses: one field more.
        let mut more = written;
        more["black"] = serde_json::json!([0.0, 0.0, 0.0]);
        assert!(serde_json::from_value::<Release0_10>(more).is_err());
    }

    /// A 0.10.0 conversion keeps its meaning where it can: `dmax` still renders at 1.0,
    /// and the frame's thin end (`dmin`), which rendered dark grey, now renders black.
    #[test]
    fn a_0_10_conversion_renders_black_at_its_thin_end_and_white_at_dmax() {
        let saved: NegativeConversion = serde_json::from_value(serde_json::json!({
            "film": "black_white",
            "base": [1.0, 1.0, 1.0],
            "dmin": [1.2539886, 1.2539886, 1.2539886],
            "dmax": [1.8913952, 1.8913952, 1.8913952],
        }))
        .unwrap();
        let levels = saved.levels();
        assert_eq!(levels.black, saved.dmin);
        assert!(
            levels
                .slope
                .iter()
                .all(|s| (s * FILM_GAMMA - 1.).abs() < 1e-6)
        );
        assert_eq!(levels.render(saved.dmin), [0.; 3]);
        assert!(close(levels.render(saved.dmax), [1.; 3], 1e-5));
    }

    /// 0.10.0's conversion as it rendered it: `10^((d − dmax) · slope)`, with the
    /// slope from the channel's range as here.
    fn release_0_10_render(n: &NegativeConversion, d: [f32; 3]) -> [f32; 3] {
        let n = n.averaged_for(n.film);
        let range: [f32; 3] = std::array::from_fn(|c| n.dmax[c] - n.dmin[c]);
        let decades = range.iter().sum::<f32>() / 3. / FILM_GAMMA;
        std::array::from_fn(|c| {
            10f64.powf(f64::from((d[c] - n.dmax[c]) * decades / range[c])) as f32
        })
    }

    /// A conversion 0.10.0 saved with a picked base renders as it did there, with the
    /// base as its black point added and nothing else: `dmax` at 1.0, and from the
    /// midtones up within the black point's subtraction of 0.10.0's values. The
    /// review's case: a black & white edit, `dmin` 0.3 and `dmax` 0.6 above a base of
    /// 0.5, rendered a stop darker once picks were pinned at middle grey.
    #[test]
    fn a_0_10_conversion_with_a_picked_base_keeps_its_brightness() {
        let cases = [
            NegativeConversion {
                decode: Default::default(),
                film: FilmType::BlackWhite,
                base: [0.5; 3],
                dmin: [0.3; 3],
                dmax: [0.6; 3],
            },
            NegativeConversion {
                decode: Default::default(),
                film: FilmType::Colour,
                base: [0.42, 0.3, 0.17],
                dmin: [0.05, 0.1, 0.15],
                dmax: [1.1, 1.3, 1.5],
            },
        ];
        for n in &cases {
            n.validate().unwrap();
            let levels = n.levels();
            assert_eq!(levels.black, [0.; 3]);
            assert!(close(levels.render(n.dmax), [1.; 3], 1e-6), "{n:?}");
            for i in 0..=20 {
                let d: [f32; 3] =
                    std::array::from_fn(|c| n.dmin[c] + (n.dmax[c] - n.dmin[c]) * i as f32 / 20.);
                let then = release_0_10_render(n, d);
                // The black point subtracts 0.10.0's value at the base, scaled so
                // `dmax` stays at 1.
                let black = release_0_10_render(n, [0.; 3]);
                let want: [f32; 3] =
                    std::array::from_fn(|c| (then[c] - black[c]) / (1. - black[c]));
                assert!(close(levels.render(d), want, 1e-4), "{n:?} at {d:?}");
            }
        }
        // The review's numbers: 0.10.0 rendered 0.45 at 0.562 and 0.6 at 1.
        let bw = cases[0].levels();
        assert!(
            close(bw.render([0.45; 3]), [0.514; 3], 0.002),
            "{:?}",
            bw.render([0.45; 3])
        );
    }

    fn close(a: [f32; 3], b: [f32; 3], tolerance: f32) -> bool {
        (0..3).all(|c| (a[c] - b[c]).abs() <= tolerance * b[c].abs().max(1e-6))
    }

    /// The density each channel of `levels` renders at `value`.
    fn density_at(levels: &Levels, value: f32) -> [f32; 3] {
        std::array::from_fn(|c| {
            let at = |d: f32| levels.render([d; 3])[c];
            let (mut lo, mut hi) = (levels.black[c], levels.black[c] + 20.);
            for _ in 0..200 {
                let mid = (lo + hi) / 2.;
                if at(mid) < value {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            (lo + hi) / 2.
        })
    }

    /// Picking a base makes it the black point in every channel and keeps the frame's
    /// middle grey: a grey that rendered at middle grey renders there still, in every
    /// channel to a fraction of a percent, whatever the base's colour and however far
    /// above it each channel's thin end sits; each channel keeps its contrast; and
    /// clearing the base gives back the levels it was picked on. The review's cases:
    /// short-range colour levels with the thin ends 0.3 and 0.02 to 0.06 apart.
    #[test]
    fn a_picked_base_moves_the_black_point_and_keeps_the_midtones() {
        let cases: [([f32; 3], [f32; 3], [f32; 3]); 4] = [
            ([0.55, 0.62, 0.81], [1.9, 1.85, 2.2], [0.42, 0.3, 0.17]),
            (
                [0.3, 0.6, 0.9],
                [0.6, 0.9, 1.2],
                [-0.3, -0.4, -0.5].map(|v: f32| 10f32.powf(v)),
            ),
            (
                [0.3, 0.6, 0.9],
                [0.6, 0.9, 1.2],
                [-0.28, -0.56, -0.84].map(|v: f32| 10f32.powf(v)),
            ),
            (
                [0.4, 0.5, 0.6],
                [1.6, 1.5, 1.9],
                [-0.3, -0.4, -0.55].map(|v: f32| 10f32.powf(v)),
            ),
        ];
        for film in [FilmType::Colour, FilmType::BlackWhite] {
            for (dmin, dmax, base) in cases {
                for grey in [MID_GREY, grey_before(1.)] {
                    let measured = NegativeConversion {
                        decode: Default::default(),
                        film,
                        base: UNPICKED_BASE,
                        dmin,
                        dmax,
                    }
                    .with_film(film);
                    let picked = measured.with_base(base, grey);
                    picked.validate().unwrap();
                    assert_eq!(picked.base, base);
                    let (before, after) = (measured.levels(), picked.levels());
                    assert_eq!(after.black, [0.; 3]);
                    // The base itself, a density of 0 above it, renders black.
                    assert_eq!(after.render([0.; 3]), [0.; 3]);
                    let shift: [f32; 3] = match film {
                        FilmType::Colour => std::array::from_fn(|c| base[c].log10()),
                        FilmType::BlackWhite => {
                            [base.iter().map(|b| b.log10()).sum::<f32>() / 3.; 3]
                        }
                    };
                    let mid = density_at(&before, grey);
                    let moved: [f32; 3] = std::array::from_fn(|c| mid[c] + shift[c]);
                    assert!(close(before.render(mid), [grey; 3], 1e-4), "{film:?}");
                    assert!(
                        close(after.render(moved), [grey; 3], 0.01),
                        "{film:?} {base:?}: {:?}",
                        after.render(moved)
                    );
                    assert!(close(after.slope, before.slope, 1e-5), "{film:?}");
                    let cleared = picked.with_base(UNPICKED_BASE, grey);
                    cleared.validate().unwrap();
                    let restored = cleared.levels();
                    for c in 0..3 {
                        assert!(
                            (cleared.dmin[c] - measured.dmin[c]).abs() < 1e-6,
                            "{film:?}"
                        );
                        assert!(
                            (cleared.dmax[c] - measured.dmax[c]).abs() < 1e-6,
                            "{film:?}"
                        );
                    }
                    assert!(close(restored.render(mid), [grey; 3], 1e-4), "{film:?}");
                    assert_eq!(picked.with_base(base, grey), picked);
                }
            }
        }
    }

    /// Whatever is picked or cleared, the conversion stays one a recipe may hold: the
    /// narrowest valid range, levels near the bounds, and bases from dust to the
    /// brightest a recipe holds. The review's case: a black & white range of 0.1 on a
    /// base of 0.5, cleared, came out 0.04999999 wide as `f32`s and was refused.
    #[test]
    fn any_picked_or_cleared_base_gives_a_valid_conversion() {
        let mut checked = 0;
        for film in [FilmType::Colour, FilmType::BlackWhite] {
            for (lo, width) in [
                (0.1f32, 0.1f32),
                (0.1, MIN_DENSITY_RANGE),
                (0.55, 1.35),
                (-0.3, MIN_DENSITY_RANGE),
                (9.5, 0.45),
                (-9.9, MIN_DENSITY_RANGE),
            ] {
                for from in [UNPICKED_BASE, [0.5; 3], [0.42, 0.3, 0.17], [1e-5; 3]] {
                    let n = NegativeConversion {
                        decode: Default::default(),
                        film,
                        base: from,
                        dmin: [lo, lo + 0.01, lo + 0.02],
                        dmax: [lo + width, lo + 0.01 + width, lo + 0.02 + width],
                    };
                    if n.validate().is_err() {
                        continue;
                    }
                    for to in [
                        UNPICKED_BASE,
                        [0.42, 0.3, 0.17],
                        [1e-5, 0.3, 0.17],
                        [MAX_BASE; 3],
                        [0.98, 1e-6, 0.5],
                        [0.01; 3],
                        [0.5; 3],
                    ] {
                        for grey in [MID_GREY, grey_before(2.)] {
                            let moved = n.with_base(to, grey);
                            moved
                                .validate()
                                .unwrap_or_else(|e| panic!("{n:?} to {to:?}: {e}"));
                            let back = moved.with_base(from, grey);
                            back.validate()
                                .unwrap_or_else(|e| panic!("{moved:?} back: {e}"));
                            let levels = moved.levels();
                            let out = levels.render(levels.white);
                            assert!(out.iter().all(|v| v.is_finite()), "{moved:?}");
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 100, "{checked}");
        // The review's case exactly.
        let n = NegativeConversion {
            decode: Default::default(),
            film: FilmType::BlackWhite,
            base: [0.5; 3],
            dmin: [0.1; 3],
            dmax: [0.2; 3],
        };
        n.with_base(UNPICKED_BASE, MID_GREY).validate().unwrap();
    }

    /// Clearing or replacing the base of any conversion a recipe may hold gives one it
    /// may hold, whatever release saved it: levels at or below a base 0.10.0 let be
    /// picked denser than the frame, tiny and extreme levels, any base and any
    /// baseline exposure a recipe allows. The review's case: a black & white or colour
    /// conversion with levels -0.8 to -0.4 above a base of 0.1, at a baseline of -3,
    /// cleared to NaN levels.
    #[test]
    fn clearing_or_replacing_any_valid_base_gives_a_valid_conversion() {
        for film in [FilmType::BlackWhite, FilmType::Colour] {
            let n = NegativeConversion {
                decode: Default::default(),
                film,
                base: [0.1; 3],
                dmin: [-0.8; 3],
                dmax: [-0.4; 3],
            };
            n.validate().unwrap();
            let grey = grey_before(-3.);
            for to in [UNPICKED_BASE, [0.5; 3]] {
                let moved = n.with_base(to, grey);
                moved
                    .validate()
                    .unwrap_or_else(|e| panic!("{film:?} to {to:?}: {moved:?}: {e}"));
            }
        }
        // The review's round-4 case: a range a hair under the minimum near 0.
        let near_zero = NegativeConversion {
            decode: Default::default(),
            film: FilmType::BlackWhite,
            base: [0.76070476; 3],
            dmin: [-0.042828094; 3],
            dmax: [0.0071719065; 3],
        };
        for to in [UNPICKED_BASE, [0.5; 3], [MAX_BASE; 3]] {
            for baseline in [-5f32, 0., 5.] {
                near_zero
                    .with_base(to, grey_before(baseline))
                    .validate()
                    .unwrap();
            }
        }
        let mut checked = 0;
        let bases = [
            [1e-6; 3],
            [0.1; 3],
            [0.5, 0.3, 0.17],
            [0.98, 1e-6, 0.5],
            [MAX_BASE; 3],
        ];
        for film in [FilmType::BlackWhite, FilmType::Colour] {
            for lo in [-9.9f32, -0.8, -0.05, 0., 1e-4, 0.3, 9.5] {
                for width in [MIN_DENSITY_RANGE, 0.1, 0.4, 2., 19.8] {
                    for from in bases {
                        let n = NegativeConversion {
                            decode: Default::default(),
                            film,
                            base: from,
                            dmin: [lo, lo + 0.002, lo + 0.004],
                            dmax: [lo + width, lo + 0.002 + width, lo + 0.004 + width],
                        };
                        if n.validate().is_err() {
                            continue;
                        }
                        for baseline in [-5f32, -3., 0., 3., 5.] {
                            let grey = grey_before(baseline);
                            for to in bases.iter().chain([&UNPICKED_BASE]) {
                                let moved = n.with_base(*to, grey);
                                moved.validate().unwrap_or_else(|e| {
                                    panic!("{n:?} to {to:?} at {baseline}: {moved:?}: {e}")
                                });
                                let back = moved.with_base(from, grey);
                                back.validate().unwrap_or_else(|e| {
                                    panic!("{moved:?} back at {baseline}: {back:?}: {e}")
                                });
                                for m in [&moved, &back] {
                                    let levels = m.levels();
                                    let out = levels.render(levels.white);
                                    assert!(out.iter().all(|v| v.is_finite()), "{m:?}");
                                }
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(checked > 1000, "{checked}");
    }

    /// Runs `f` and returns its result, failing the test if it takes over 5 seconds
    /// (a correct run takes microseconds).
    fn within_seconds<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(f()).unwrap());
        result
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("took over 5 seconds")
    }

    /// Clearing a base returns at once, wherever the rounding leaves the range: the
    /// panel clears on the frame it is drawn in. The review's case: a range rounded a
    /// hair under the minimum with `dmax` near 0 was widened one ulp at a time, about
    /// 9 seconds of steps.
    #[test]
    fn clearing_a_base_returns_at_once() {
        let n = NegativeConversion {
            decode: Default::default(),
            film: FilmType::BlackWhite,
            base: [0.76070476; 3],
            dmin: [-0.042828094; 3],
            dmax: [0.0071719065; 3],
        };
        n.validate().unwrap();
        let (cleared, replaced) = within_seconds(move || {
            (
                n.with_base(UNPICKED_BASE, grey_before(-5.)),
                n.with_base([0.5; 3], grey_before(-5.)),
            )
        });
        cleared.validate().unwrap();
        replaced.validate().unwrap();
    }

    /// Levels kept valid as `f32`s: whatever the sums were, each channel's range is at
    /// least the minimum and within the densities a recipe holds, in a few steps
    /// however large or small the values. Ranges a hair under the minimum near 0, near
    /// the largest densities and beside subnormal numbers.
    #[test]
    fn stored_levels_keep_the_minimum_range_at_any_magnitude() {
        let checked = within_seconds(|| {
            let n = NegativeConversion::new(FilmType::Colour);
            let short = |lo: f64| {
                [
                    lo + f64::from(MIN_DENSITY_RANGE) - 1e-12,
                    lo + f64::from(MIN_DENSITY_RANGE) - 1e-9,
                    lo + f64::from(MIN_DENSITY_RANGE) * (1. - f64::from(f32::EPSILON)),
                    lo,
                ]
            };
            let edge = f64::from(MAX_DENSITY - 2. * MIN_DENSITY_RANGE);
            let mut checked = 0;
            for lo in [
                0.,
                -0.,
                1e-45,
                -1e-45,
                1e-40,
                -1e-40,
                f64::from(f32::MIN_POSITIVE),
                -f64::from(MIN_DENSITY_RANGE),
                -f64::from(MIN_DENSITY_RANGE) + 1e-12,
                -0.042828094214200974,
                -0.0499999,
                1.,
                -1.,
                5.,
                edge,
                -edge,
                edge - 1e-7,
                -f64::from(MAX_DENSITY),
                9.95,
                -9.95,
            ] {
                for hi in short(lo) {
                    let lo = [lo, lo.next_up(), lo.next_down()];
                    let stored = n.stored(lo, [hi; 3]);
                    stored
                        .validate()
                        .unwrap_or_else(|e| panic!("{lo:?} {hi}: {stored:?}: {e}"));
                    checked += 1;
                }
            }
            checked
        });
        assert!(checked >= 80, "{checked}");
    }

    /// Picked and cleared, a conversion nothing measured stays unmeasured: the panel
    /// still says "Not measured".
    #[test]
    fn an_unmeasured_conversion_stays_unmeasured_through_a_pick() {
        for film in [FilmType::Colour, FilmType::BlackWhite] {
            let picked = NegativeConversion::new(film).with_base([0.8, 0.4, 0.2], MID_GREY);
            assert!(!picked.levels_measured());
            let cleared = picked.with_base(UNPICKED_BASE, MID_GREY);
            assert_eq!(cleared, NegativeConversion::new(film));
        }
    }

    /// A colour conversion with one narrow channel beside two wide ones, which
    /// `validate` accepts, picks, clears and renders finitely: that channel's
    /// exponents pass 308 decades, where `10^x` overflows a `f64`. The review's cases:
    /// the channel collapsed to `[9.9, 10]`, black, and rendered NaN at its white.
    #[test]
    fn a_narrow_channel_beside_wide_ones_picks_clears_and_renders() {
        let picked = NegativeConversion {
            decode: Default::default(),
            film: FilmType::Colour,
            base: [0.5; 3],
            dmin: [2., -5., -5.],
            dmax: [2.06, 5., 5.],
        };
        picked.validate().unwrap();
        let levels = picked.levels();
        let white = levels.render(levels.white);
        assert!(close(white, [1.; 3], 1e-5), "{white:?}");
        let cleared = picked.with_base(UNPICKED_BASE, MID_GREY);
        cleared.validate().unwrap();
        assert!(cleared.dmax[0] < 9., "{cleared:?}");
        assert!(
            (cleared.dmax[0] - cleared.dmin[0] - 0.06).abs() < 1e-4,
            "{cleared:?}"
        );
        let unpicked = NegativeConversion {
            decode: Default::default(),
            film: FilmType::Colour,
            base: UNPICKED_BASE,
            dmin: [3.5, 0., 0.],
            dmax: [3.56, 5.5, 5.5],
        };
        let picked = unpicked.with_base([0.5; 3], MID_GREY);
        picked.validate().unwrap();
        assert!(picked.dmax[0] < 9., "{picked:?}");
        let back = picked.with_base(UNPICKED_BASE, MID_GREY);
        for c in 0..3 {
            assert!((back.dmin[c] - unpicked.dmin[c]).abs() < 1e-4, "{back:?}");
            assert!((back.dmax[c] - unpicked.dmax[c]).abs() < 1e-4, "{back:?}");
        }
    }

    /// On a frame at nearly the narrowest range, a base picked at the frame's thin end,
    /// or a hair denser, keeps the middle grey as any other pick does, and clearing it
    /// gives back the levels. The review's cases: the floor that keeps a channel's
    /// white above its black point was put on the middle grey's exposure instead, and
    /// darkened the midtones by up to 1.3 stops.
    #[test]
    fn a_base_at_a_thin_frames_thin_end_keeps_its_midtones() {
        for (exposure, dmin, dmax, base) in [
            (1f32, 0.3f32, 0.355f32, 0.3f32),
            (0.5, 0.3, 0.36, 0.306),
            (0., 0.3, 0.36, 0.308),
        ] {
            let grey = grey_before(exposure);
            let measured = NegativeConversion {
                decode: Default::default(),
                film: FilmType::BlackWhite,
                base: UNPICKED_BASE,
                dmin: [dmin; 3],
                dmax: [dmax; 3],
            };
            let picked = measured.with_base([10f32.powf(-base); 3], grey);
            picked.validate().unwrap();
            let mid = density_at(&measured.levels(), grey);
            let moved = mid.map(|d| d - base);
            assert!(
                close(picked.levels().render(moved), [grey; 3], 0.01),
                "{exposure}: {:?} against {grey}",
                picked.levels().render(moved)
            );
            let cleared = picked.with_base(UNPICKED_BASE, grey);
            assert!(close(cleared.dmin, measured.dmin, 1e-4), "{cleared:?}");
            assert!(close(cleared.dmax, measured.dmax, 1e-4), "{cleared:?}");
        }
    }

    /// Levels measured at exactly the narrowest range stay valid as `f32`s, however
    /// their sums round: set directly ([`NegativeConversion::from_levels`]), or averaged
    /// to black & white film. The review's cases: Auto's `thin + scale · range` came
    /// out 0.04999995 wide, and a colour conversion switched to black & white
    /// 0.049999997.
    #[test]
    fn levels_at_the_narrowest_range_stay_valid() {
        let thin = 1.2218487f32;
        let range = 1.2740488f32 - thin;
        let scale = MIN_DENSITY_RANGE / range;
        let n = NegativeConversion::from_levels(
            FilmType::Colour,
            [thin, 0.2, 0.2],
            [thin + scale * range, 2.2, 2.2],
        );
        n.validate().unwrap();
        assert_eq!(n.base, UNPICKED_BASE);
        let colour = NegativeConversion {
            decode: Default::default(),
            film: FilmType::Colour,
            base: UNPICKED_BASE,
            dmin: [0.1, 0.1, 0.4],
            dmax: [0.15, 0.15, 0.45f32.next_up()],
        };
        colour.validate().unwrap();
        colour.with_film(FilmType::BlackWhite).validate().unwrap();
    }

    /// A photo SilverFast declares linear, as this release decodes it.
    fn linear_scan() -> Metadata {
        Metadata {
            linear_scan: true,
            ..Default::default()
        }
    }

    /// The value film of density `d` above `base` decoded to in earlier releases, as
    /// the samples it was decoded from decode now: through sRGB's curve and back.
    fn now(base: [f32; 3], d: [f32; 3]) -> [f32; 3] {
        linear_decode_of(std::array::from_fn(|c| base[c] * 10f32.powf(-d[c])))
    }

    /// A conversion saved before on a linear scan keeps what its values mean: its
    /// thin end renders black and its white at 1, the same film as before, now in the
    /// linear decode; its base, picked or not, is the same patch of film. Its levels
    /// are no longer those of the old decode, whose densities sRGB's curve stretched.
    #[test]
    fn a_conversion_saved_before_keeps_its_film_in_the_linear_decode() {
        for (film, base) in [
            (FilmType::Colour, UNPICKED_BASE),
            (FilmType::Colour, [0.82, 0.41, 0.2]),
            (FilmType::BlackWhite, [0.7, 0.65, 0.6]),
        ] {
            // An Auto's levels in the old decode: far denser than linear light's.
            let saved = NegativeConversion {
                film,
                base,
                dmin: [0.92, 1.3, 1.75],
                dmax: [2.15, 2.35, 2.57],
                decode: ScanDecode::Earlier,
            }
            .with_film(film);
            let carried = saved.for_photo(&linear_scan());
            assert_eq!(carried.decode, ScanDecode::Current);
            assert_eq!(carried.film, film);
            assert_eq!(carried.base_picked(), saved.base_picked(), "{film:?}");
            if saved.base_picked() {
                let want = linear_decode_of(base);
                assert!((0..3).all(|c| (carried.base[c] / want[c] - 1.).abs() < 1e-6));
            }
            carried.validate().unwrap();
            let levels = carried.levels();
            let render = |d: [f32; 3]| {
                let v = now(saved.base, d);
                let d = std::array::from_fn(|c| (carried.base[c] / v[c]).log10());
                let d = match film {
                    FilmType::Colour => d,
                    FilmType::BlackWhite => [(d[0] + d[1] + d[2]) / 3.; 3],
                };
                levels.render(d)
            };
            if !saved.base_picked() {
                let black = render(saved.dmin);
                assert!(black.iter().all(|v| v.abs() < 1e-3), "{film:?}: {black:?}");
            }
            if film == FilmType::Colour {
                let white = render(saved.dmax);
                assert!(
                    white.iter().all(|v| (v - 1.).abs() < 2e-3),
                    "{film:?}: {white:?}"
                );
            }
            assert!(
                (0..3).all(|c| carried.dmax[c] - carried.dmin[c] < saved.dmax[c] - saved.dmin[c]),
                "{film:?}: {carried:?}"
            );
            // Carried once: a conversion in the linear decode is as it is.
            assert_eq!(carried.for_photo(&linear_scan()), carried);
        }
    }

    /// Only a linear scan's conversion is carried: every other photo decodes as it
    /// did, and its conversion's values mean what they did, whatever it says.
    #[test]
    fn other_photos_conversions_are_as_they_are() {
        let saved = NegativeConversion {
            base: [0.82, 0.41, 0.2],
            dmin: [0.1, 0.2, 0.3],
            dmax: [1.1, 1.2, 1.3],
            ..NegativeConversion::new(FilmType::Colour)
        };
        for m in [
            Metadata::default(),
            Metadata {
                source: crate::camera_data::Source::Rendered,
                ..Default::default()
            },
        ] {
            assert_eq!(saved.for_photo(&m), saved);
        }
    }

    /// Levels nothing measured stay unmeasured in the linear decode, on the same base
    /// of film; and picking a base on a conversion carried into it, then changing the
    /// film, keeps it there.
    #[test]
    fn unmeasured_levels_stay_unmeasured_and_stay_in_their_decode() {
        let fresh = NegativeConversion::new(FilmType::Colour);
        let carried = fresh.for_photo(&linear_scan());
        assert!(!carried.levels_measured() && !carried.base_picked());
        assert_eq!(carried.decode, ScanDecode::Current);
        let picked = carried.with_base([0.5, 0.3, 0.2], MID_GREY);
        assert_eq!(picked.base, [0.5, 0.3, 0.2]);
        assert!(!picked.levels_measured());
        assert_eq!(picked.decode, ScanDecode::Current);
        let bw = picked.with_film(FilmType::BlackWhite);
        assert_eq!((bw.base, bw.decode), (picked.base, ScanDecode::Current));
        assert_eq!(bw.for_photo(&linear_scan()), bw);
    }

    /// Auto's levels take their base and decode with them onto a conversion saved
    /// before, keeping its film.
    #[test]
    fn measured_levels_bring_their_base_and_decode() {
        let saved = NegativeConversion {
            base: [0.82, 0.41, 0.2],
            dmin: [0.9, 1.3, 1.7],
            dmax: [2.1, 2.3, 2.6],
            ..NegativeConversion::new(FilmType::Colour)
        };
        let measured = NegativeConversion {
            dmin: [0.1, 0.2, 0.3],
            dmax: [0.9, 1., 1.1],
            ..saved.for_photo(&linear_scan())
        };
        assert_eq!(saved.with_levels_of(&measured), measured);
    }

    fn recipe_with(n: NegativeConversion) -> crate::model::recipe::Recipe {
        crate::model::recipe::Recipe {
            negative: Some(n),
            ..Default::default()
        }
    }

    /// A conversion in the linear decode saves its copy beside it, at the recipe's
    /// top level, and reads back in it; one saved before saves as it did, without.
    #[test]
    fn the_linear_decode_is_saved_beside_the_conversion() {
        let earlier = NegativeConversion {
            base: [0.82, 0.41, 0.2],
            dmin: [0.9, 1.3, 1.7],
            dmax: [2.1, 2.3, 2.6],
            ..NegativeConversion::new(FilmType::Colour)
        };
        let written = serde_json::to_value(recipe_with(earlier.clone())).unwrap();
        assert!(written.get(saved::MARK).is_none(), "{written}");
        let back: crate::model::recipe::Recipe = serde_json::from_value(written).unwrap();
        assert_eq!(back.negative, Some(earlier.clone()));

        let linear = earlier.for_photo(&linear_scan());
        let written = serde_json::to_value(recipe_with(linear.clone())).unwrap();
        assert_eq!(written[saved::MARK], written["negative"]);
        assert!(written["negative"].get("decode").is_none(), "{written}");
        let back: crate::model::recipe::Recipe = serde_json::from_value(written).unwrap();
        assert_eq!(back.negative, Some(linear));
        assert!(back.unknown.is_empty(), "{:?}", back.unknown);
    }

    /// A conversion an earlier release changed after this one saved it, in that
    /// release's own decode, no longer matches its mark: it reads as saved before. So
    /// does one whose mark doesn't read.
    #[test]
    fn a_mark_that_no_longer_matches_is_no_mark() {
        let linear = NegativeConversion {
            dmin: [0.4, 0.6, 0.9],
            dmax: [1.2, 1.4, 1.6],
            decode: ScanDecode::Current,
            ..NegativeConversion::new(FilmType::Colour)
        };
        let mut written = serde_json::to_value(recipe_with(linear)).unwrap();
        written["negative"]["dmax"] = serde_json::json!([2.1, 2.3, 2.6]);
        let back: crate::model::recipe::Recipe = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(back.negative.unwrap().decode, ScanDecode::Earlier);
        written[saved::MARK] = serde_json::json!("damaged");
        let back: crate::model::recipe::Recipe = serde_json::from_value(written).unwrap();
        assert_eq!(back.negative.unwrap().decode, ScanDecode::Earlier);
    }

    /// 0.10.0 and 0.11.0, which refuse a field they don't know inside the conversion,
    /// read a conversion in the linear decode, keep its mark as a setting they don't
    /// know and write it back unchanged.
    #[test]
    fn earlier_releases_read_the_conversion_and_keep_its_mark() {
        /// The conversion as 0.10.0 and 0.11.0 read it.
        #[derive(Deserialize, Serialize, PartialEq, Debug)]
        #[serde(deny_unknown_fields)]
        struct Then {
            film: FilmType,
            base: [f32; 3],
            dmin: [f32; 3],
            dmax: [f32; 3],
        }
        /// Their `Recipe`, as far as it matters here.
        #[derive(Deserialize, Serialize)]
        struct Older {
            negative: Option<Then>,
            #[serde(flatten)]
            unknown: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let linear = NegativeConversion {
            dmin: [0.4, 0.6, 0.9],
            dmax: [1.2, 1.4, 1.6],
            decode: ScanDecode::Current,
            ..NegativeConversion::new(FilmType::Colour)
        };
        let written = serde_json::to_value(recipe_with(linear.clone())).unwrap();
        let older: Older = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(older.negative.as_ref().unwrap().dmax, linear.dmax);
        assert_eq!(older.unknown[saved::MARK], written[saved::MARK]);
        let rewritten = serde_json::to_value(&older).unwrap();
        let back: crate::model::recipe::Recipe = serde_json::from_value(rewritten).unwrap();
        assert_eq!(back.negative, Some(linear));
    }
}
