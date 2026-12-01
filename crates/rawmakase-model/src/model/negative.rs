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
//! meant there where they can: `dmax` renders at 1.0 before white balance, and `dmin`
//! is the frame's thin end. What changed is the black point: the thin end renders
//! black unless a film base is picked, and then the base does. A release that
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
/// Scene middle grey: where Auto places the frame's midtones, and where a newly picked
/// film base keeps them.
pub const MID_GREY: f32 = 0.18;
/// The fewest decades of scene exposure a channel renders between its black point and
/// `dmax`, so a base picked denser than the frame's white still renders a positive.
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
    /// The density above the base that renders at 1.0 before white balance, per
    /// channel.
    pub dmax: [f32; 3],
}

/// How a conversion renders each channel. With `d` the density above the base (black
/// & white film: the channels' mean),
///
/// ```text
/// E(d) = 10^((d − black) · slope) − 1        scene exposure above the black point
/// out  = max(E(d), 0) / (10^white − 1)       0 at the black point, 1.0 at `dmax`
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
    /// Decades of scene exposure from the black point to `dmax`.
    pub white: [f32; 3],
}

impl Levels {
    /// The value density `d` (above the base, per channel) renders at, before white
    /// balance.
    pub fn render(&self, d: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|c| {
            let e = 10f32.powf((d[c] - self.black[c]) * self.slope[c]) - 1.;
            e.max(0.) / (10f32.powf(self.white[c]) - 1.)
        })
    }

    /// The density each channel renders at [`MID_GREY`] with.
    pub fn mid(&self) -> [f32; 3] {
        std::array::from_fn(|c| {
            let white = 10f64.powf(self.white[c].into()) - 1.;
            let above = (1. + f64::from(MID_GREY) * white).log10() as f32;
            self.black[c] + above / self.slope[c]
        })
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
        }
    }

    /// Whether a film base was picked, which is then the black point.
    pub fn base_picked(&self) -> bool {
        self.base != UNPICKED_BASE
    }

    /// Whether the levels were measured (by Auto, or pasted): they aren't
    /// [`Self::new`]'s for this film and base.
    pub fn levels_measured(&self) -> bool {
        *self != Self::new(self.film).with_base(self.base)
    }

    /// This conversion for `film` instead. The base is the scan's and is kept. Black &
    /// white film has one density, so levels measured per channel become their mean
    /// (one pair for every channel, which renders without a cast); a colour negative
    /// keeps them. Levels nothing measured stay unmeasured.
    pub fn with_film(&self, film: FilmType) -> Self {
        if !self.levels_measured() {
            return Self::new(film).with_base(self.base);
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

    /// How this conversion renders ([`Levels`]).
    pub fn levels(&self) -> Levels {
        let n = self.averaged_for(self.film);
        let range: [f32; 3] = std::array::from_fn(|c| n.dmax[c] - n.dmin[c]);
        let decades = range.iter().sum::<f32>() / 3. / FILM_GAMMA;
        let slope = range.map(|r| decades / r);
        let black = match self.base_picked() {
            true => [0.; 3],
            false => n.dmin,
        };
        Levels {
            black,
            slope,
            white: std::array::from_fn(|c| ((n.dmax[c] - black[c]) * slope[c]).max(MIN_WHITE)),
        }
    }

    /// This conversion with film base `base`: one picked from the scan, or
    /// [`UNPICKED_BASE`] to go back to the frame's thin end as the black point. Only
    /// the black point changes: the levels are re-expressed above the new base, each
    /// channel keeps its contrast, and the density that rendered at [`MID_GREY`] still
    /// does. In black & white that holds exactly; a colour negative's channels share
    /// one adjustment, so that each keeps its contrast, and each channel's mid stays
    /// within a few percent of middle grey.
    ///
    /// Deterministic, so the same levels with the same base give the same conversion
    /// however they got there: Auto measures the scan's own densities and moves them
    /// onto a picked base through this.
    pub fn with_base(&self, base: [f32; 3]) -> Self {
        if base == self.base {
            return self.clone();
        }
        let n = self.averaged_for(self.film);
        let levels = self.levels();
        let log = |v: [f32; 3]| v.map(|v| f64::from(v).log10());
        let (from, to) = (log(self.base), log(base));
        // Density above the new base is density above the old one, plus this: one
        // value for black & white film, whose density is the channels' mean.
        let shift: [f64; 3] = match self.film {
            FilmType::Colour => std::array::from_fn(|c| to[c] - from[c]),
            FilmType::BlackWhite => [(0..3).map(|c| to[c] - from[c]).sum::<f64>() / 3.; 3],
        };
        let mid = levels.mid();
        let picked = base != UNPICKED_BASE;
        let dmin: [f64; 3] = std::array::from_fn(|c| f64::from(n.dmin[c]) + shift[c]);
        let range: [f64; 3] = std::array::from_fn(|c| f64::from(n.dmax[c] - n.dmin[c]));
        // Each channel's `dmax` that keeps its mid at middle grey with the new black
        // point, as a share of its range. The channels take their mean, so each keeps
        // its contrast.
        let scale = (0..3)
            .map(|c| {
                let slope = f64::from(levels.slope[c]);
                let black = if picked { 0. } else { dmin[c] };
                let mid = f64::from(mid[c]) + shift[c];
                let above = ((mid - black) * slope).max(1e-3);
                let white = (1. + (10f64.powf(above) - 1.) / f64::from(MID_GREY)).log10();
                (white / slope + black - dmin[c]) / range[c]
            })
            .sum::<f64>()
            / 3.;
        // Bounded so the result stays valid whatever was picked.
        let narrowest = range.iter().copied().fold(f64::INFINITY, f64::min);
        let scale = scale.max(f64::from(MIN_DENSITY_RANGE) / narrowest);
        let bound = f64::from(MAX_DENSITY - MIN_DENSITY_RANGE);
        let dmin = dmin.map(|d| d.clamp(-bound, bound));
        Self {
            film: self.film,
            base,
            dmin: dmin.map(|d| d as f32),
            dmax: std::array::from_fn(|c| {
                let lo = dmin[c] + f64::from(MIN_DENSITY_RANGE);
                (dmin[c] + scale * range[c]).clamp(lo, f64::from(MAX_DENSITY)) as f32
            }),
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
    /// Picked, the base renders black.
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
        let picked = NegativeConversion {
            base: [0.0557; 3],
            ..saved
        };
        let levels = picked.levels();
        assert_eq!(levels.black, [0.; 3]);
        assert_eq!(levels.render([0.; 3]), [0.; 3]);
        assert!(close(levels.render(picked.dmax), [1.; 3], 1e-5));
    }

    fn close(a: [f32; 3], b: [f32; 3], tolerance: f32) -> bool {
        (0..3).all(|c| (a[c] - b[c]).abs() <= tolerance * b[c].abs().max(1.))
    }

    /// Picking a base makes it the black point in every channel and changes nothing
    /// else: the midtones render where they did, in black & white exactly, in colour
    /// within a few percent per channel; each channel keeps its contrast. Clearing the
    /// base gives back the levels it started from.
    #[test]
    fn a_picked_base_moves_the_black_point_and_keeps_the_midtones() {
        let base = [0.42, 0.3, 0.17];
        for film in [FilmType::Colour, FilmType::BlackWhite] {
            let measured = NegativeConversion {
                film,
                base: UNPICKED_BASE,
                dmin: [0.55, 0.62, 0.81],
                dmax: [1.9, 1.85, 2.2],
            }
            .with_film(film);
            let picked = measured.with_base(base);
            picked.validate().unwrap();
            assert_eq!(picked.base, base);
            let (before, after) = (measured.levels(), picked.levels());
            assert_eq!(after.black, [0.; 3]);
            // The base itself, a density of 0 above it, renders black.
            assert_eq!(after.render([0.; 3]), [0.; 3]);
            // The mid, as density of the scan, renders at middle grey still.
            let shift: [f32; 3] = match film {
                FilmType::Colour => std::array::from_fn(|c| base[c].log10()),
                FilmType::BlackWhite => [base.iter().map(|b| b.log10()).sum::<f32>() / 3.; 3],
            };
            let mid = before.mid();
            let moved: [f32; 3] = std::array::from_fn(|c| mid[c] + shift[c]);
            let tolerance = match film {
                FilmType::BlackWhite => 1e-4,
                FilmType::Colour => 0.03,
            };
            assert!(close(before.render(mid), [MID_GREY; 3], 1e-4), "{film:?}");
            assert!(
                close(after.render(moved), [MID_GREY; 3], tolerance),
                "{film:?}: {:?}",
                after.render(moved)
            );
            for c in 0..3 {
                assert!(
                    (after.slope[c] / before.slope[c] - 1.).abs() < 1e-4,
                    "{film:?}"
                );
            }
            let cleared = picked.with_base(UNPICKED_BASE);
            for c in 0..3 {
                assert!(
                    (cleared.dmin[c] - measured.dmin[c]).abs() < 1e-4,
                    "{film:?}"
                );
                assert!(
                    (cleared.dmax[c] - measured.dmax[c]).abs() < 1e-3,
                    "{film:?}"
                );
            }
            assert_eq!(picked.with_base(base), picked);
        }
    }

    /// Whatever is picked, inside the frame or a speck of dust, the conversion stays one
    /// a recipe may hold.
    #[test]
    fn any_picked_base_gives_a_valid_conversion() {
        let measured = NegativeConversion {
            dmin: [0.55, 0.62, 0.81],
            dmax: [1.9, 1.85, 2.2],
            ..NegativeConversion::new(FilmType::Colour)
        };
        for base in [
            [0.42, 0.3, 0.17],
            [1e-5, 0.3, 0.17],
            [MAX_BASE; 3],
            [0.98, 1e-6, 0.5],
            [0.01; 3],
        ] {
            let picked = measured.with_base(base);
            picked.validate().unwrap();
            assert!(
                picked
                    .levels()
                    .white
                    .iter()
                    .all(|w| w.is_finite() && *w > 0.)
            );
            picked.with_base(UNPICKED_BASE).validate().unwrap();
        }
    }
}
