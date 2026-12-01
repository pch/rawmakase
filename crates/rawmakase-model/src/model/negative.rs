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
//! meant there where they can: `dmin` is the frame's thin end and `dmax` the density
//! that renders at 1.0 before white balance. What changed is the black point: the thin
//! end renders black unless a film base is picked, and then the base does, the levels
//! pinned at the frame's middle grey rather than at `dmax`. A release that
//! predates the black point reads the same fields, so it opens, renders and saves the
//! edit, only without the black point.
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
/// its pivot, so a base picked denser than the frame still renders a positive.
const MIN_WHITE: f32 = 0.01;

/// A film negative conversion (see the module documentation).
///
/// A field from a later release is refused rather than dropped, as in the recipe's
/// other settings: the conversion would otherwise render differently from how it was
/// made. 0.10.0 refuses one too, and would then not read the photo's edit at all, so
/// the levels stay in the fields it knows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NegativeConversion {
    pub film: FilmType,
    /// The film base (the unexposed film, orange mask and all) in decoded camera
    /// values: density 0, and the black point once picked. [`UNPICKED_BASE`] when
    /// nobody picked one.
    pub base: [f32; 3],
    /// The density above the base of the frame's thin end, per channel: the black
    /// point while no base is picked. Its range to `dmax` sets each channel's share of
    /// the contrast ([`Levels::slope`]).
    pub dmin: [f32; 3],
    /// The density above the base that renders at 1.0 before white balance while no
    /// base is picked, per channel; with one, the frame's levels' white, where the
    /// pick keeps their middle grey ([`NegativeConversion::levels`]).
    pub dmax: [f32; 3],
}

/// How a conversion renders each channel. With `d` the density above the base (black
/// & white film: the channels' mean),
///
/// ```text
/// E(d) = 10^((d − black) · slope) − 1                  scene exposure above the black point
/// out  = value · max(E(d), 0) / E(pivot)               `value` at `pivot`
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
    /// The density above the base each channel is pinned at: `dmax` with no base
    /// picked; with one, the density that rendered at `value` before it was picked.
    pub pivot: [f32; 3],
    /// What `pivot` renders at: 1 with no base picked, the frame's middle grey with one.
    pub value: f32,
}

impl Levels {
    /// The value density `d` (above the base, per channel) renders at, before white
    /// balance.
    pub fn render(&self, d: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|c| {
            let at = |d: f32| 10f64.powf(f64::from((d - self.black[c]) * self.slope[c])) - 1.;
            (f64::from(self.value) * at(d[c]).max(0.) / at(self.pivot[c])) as f32
        })
    }
}

/// The value a frame's middle grey renders at, before the camera's baseline
/// exposure `camera_exposure` (`Recipe::camera_exposure`) is applied: [`MID_GREY`] once
/// it is. Auto places a frame's middle grey there, and a picked base keeps it there.
pub fn grey_before(camera_exposure: f32) -> f32 {
    MID_GREY * (-camera_exposure).exp2()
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
        }
    }

    /// Whether a film base was picked, which is then the black point.
    pub fn base_picked(&self) -> bool {
        self.base != UNPICKED_BASE
    }

    /// Whether the levels were measured (by Auto, or pasted): they aren't
    /// [`Self::new`]'s for this film and base.
    pub fn levels_measured(&self) -> bool {
        *self != Self::new(self.film).shifted(self.base)
    }

    /// This conversion for `film` instead. The base is the scan's and is kept. Black &
    /// white film has one density, so levels measured per channel become their mean
    /// (one pair for every channel, which renders without a cast); a colour negative
    /// keeps them. Levels nothing measured stay unmeasured.
    pub fn with_film(&self, film: FilmType) -> Self {
        if !self.levels_measured() {
            return Self::new(film).shifted(self.base);
        }
        Self {
            film,
            ..self.averaged_for(film)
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

    /// How this conversion renders ([`Levels`]), its middle grey at `grey`
    /// ([`grey_before`] the photo's baseline exposure).
    ///
    /// `dmin` and `dmax` are the frame's levels whether or not a base is picked: its thin
    /// end and the density at 1. With no base picked the thin end is the black point,
    /// `dmax` renders at 1, and each channel's slope comes from its range. A picked base
    /// is the black point instead, the slopes stay, and each channel is pinned at the
    /// density the frame's levels render at `grey`: a grey there renders at `grey` in
    /// every channel, as it did. Moving the black point down to the base lifts what
    /// lies between them a little, and differently in each channel where the base sits
    /// off the greys' line (the layers' fog): the shadows, not the midtones.
    pub fn levels(&self, grey: f32) -> Levels {
        let n = self.averaged_for(self.film);
        let range: [f32; 3] = std::array::from_fn(|c| n.dmax[c] - n.dmin[c]);
        let decades = range.iter().sum::<f32>() / 3. / FILM_GAMMA;
        let slope = range.map(|r| decades / r);
        if !self.base_picked() {
            return Levels {
                black: n.dmin,
                slope,
                pivot: n.dmax,
                value: 1.,
            };
        }
        // The density the frame's own levels render at `grey`, in each channel.
        let above = (1. + f64::from(grey) * (10f64.powf(decades.into()) - 1.)).log10() as f32;
        Levels {
            black: [0.; 3],
            slope,
            pivot: std::array::from_fn(|c| {
                (n.dmin[c] + above / slope[c]).max(MIN_WHITE / slope[c])
            }),
            value: grey,
        }
    }

    /// This conversion with film base `base`: one picked from the scan, or
    /// [`UNPICKED_BASE`] to go back to the frame's thin end as the black point. The
    /// levels are the frame's and stay: they are re-expressed above the new base, as
    /// density above it is, and only the black point moves ([`Self::levels`]). So
    /// picking a base, or clearing it, keeps the midtones where they were, in every
    /// channel, and clearing gives back the levels the base was picked on (to a float's
    /// rounding). Levels nothing measured stay unmeasured.
    ///
    /// Deterministic, so the same levels with the same base give the same conversion
    /// however they got there: Auto measures the scan's own densities and moves them
    /// onto a picked base through this.
    pub fn with_base(&self, base: [f32; 3]) -> Self {
        if !self.levels_measured() {
            return Self::new(self.film).shifted(base);
        }
        self.shifted(base)
    }

    /// This conversion's levels above `base` instead of its own base, kept valid: each
    /// channel's range stays at least [`MIN_DENSITY_RANGE`] as `f32`s and within
    /// [`MAX_DENSITY`].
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
        let mut dmin = [0f32; 3];
        let mut dmax = [0f32; 3];
        for c in 0..3 {
            let limit = f64::from(MAX_DENSITY - 2. * MIN_DENSITY_RANGE);
            dmin[c] = (f64::from(n.dmin[c]) + shift[c]).clamp(-limit, limit) as f32;
            dmax[c] =
                (f64::from(n.dmax[c]) + shift[c]).clamp(-limit, f64::from(MAX_DENSITY)) as f32;
            // The range as `f32`s, which `validate` checks, not as the sums were.
            while dmax[c] - dmin[c] < MIN_DENSITY_RANGE {
                dmax[c] = dmax[c].next_up();
            }
        }
        Self {
            film: self.film,
            base,
            dmin,
            dmax,
        }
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
        let unmeasured = NegativeConversion::new(FilmType::Colour).with_base(colour.base);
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
        .with_base([0.4, 0.3, 0.2]);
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
    /// Picked, the base renders black, and the frame's middle grey stays.
    #[test]
    fn a_0_10_conversion_renders_black_at_its_thin_end_and_white_at_dmax() {
        let saved: NegativeConversion = serde_json::from_value(serde_json::json!({
            "film": "black_white",
            "base": [1.0, 1.0, 1.0],
            "dmin": [1.2539886, 1.2539886, 1.2539886],
            "dmax": [1.8913952, 1.8913952, 1.8913952],
        }))
        .unwrap();
        let levels = saved.levels(MID_GREY);
        assert_eq!(levels.black, saved.dmin);
        assert!(
            levels
                .slope
                .iter()
                .all(|s| (s * FILM_GAMMA - 1.).abs() < 1e-6)
        );
        assert_eq!(levels.render(saved.dmin), [0.; 3]);
        assert!(close(levels.render(saved.dmax), [1.; 3], 1e-5));
        // Picked, as 0.10.0 saved a base picked after Auto: the same levels, now above
        // the base. The density they put at middle grey stays there.
        let mid = density_at(&levels, MID_GREY);
        let picked = NegativeConversion {
            base: [0.0557; 3],
            ..saved
        };
        let after = picked.levels(MID_GREY);
        assert_eq!(after.black, [0.; 3]);
        assert_eq!(after.render([0.; 3]), [0.; 3]);
        assert!(close(after.render(mid), [MID_GREY; 3], 1e-4));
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
                        film,
                        base: UNPICKED_BASE,
                        dmin,
                        dmax,
                    }
                    .with_film(film);
                    let picked = measured.with_base(base);
                    picked.validate().unwrap();
                    assert_eq!(picked.base, base);
                    let (before, after) = (measured.levels(grey), picked.levels(grey));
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
                    let cleared = picked.with_base(UNPICKED_BASE);
                    cleared.validate().unwrap();
                    let restored = cleared.levels(grey);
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
                    assert_eq!(picked.with_base(base), picked);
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
                        let moved = n.with_base(to);
                        moved
                            .validate()
                            .unwrap_or_else(|e| panic!("{n:?} to {to:?}: {e}"));
                        let back = moved.with_base(from);
                        back.validate()
                            .unwrap_or_else(|e| panic!("{moved:?} back: {e}"));
                        for grey in [MID_GREY, grey_before(2.)] {
                            let levels = moved.levels(grey);
                            let out = levels.render(levels.pivot);
                            assert!(out.iter().all(|v| v.is_finite()), "{moved:?}");
                        }
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 100, "{checked}");
        // The review's case exactly.
        let n = NegativeConversion {
            film: FilmType::BlackWhite,
            base: [0.5; 3],
            dmin: [0.1; 3],
            dmax: [0.2; 3],
        };
        n.with_base(UNPICKED_BASE).validate().unwrap();
    }

    /// Picked and cleared, a conversion nothing measured stays unmeasured: the panel
    /// still says "Not measured".
    #[test]
    fn an_unmeasured_conversion_stays_unmeasured_through_a_pick() {
        for film in [FilmType::Colour, FilmType::BlackWhite] {
            let picked = NegativeConversion::new(film).with_base([0.8, 0.4, 0.2]);
            assert!(!picked.levels_measured());
            let cleared = picked.with_base(UNPICKED_BASE);
            assert_eq!(cleared, NegativeConversion::new(film));
        }
    }
}
