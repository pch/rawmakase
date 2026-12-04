//! Film negative conversion as rendered (`model::negative` holds the settings): a
//! scan of a negative turned into a scene-linear positive, first in the per-pixel
//! stage (`pipeline::scene_color`), before white balance. Everything after it (white
//! balance, the profile, the scene tone stage, curves, the mixer, grading, masks) sees
//! a positive and renders as for any photo.
//!
//! Per pixel, on the decoded camera values `v` (a rendered file's, its linear values:
//! see [`Inversion::apply`]):
//!
//! ```text
//! d   = log10(base / max(v, EPS))            density above the film base
//! d   = mean(d) in every channel             black & white film only
//! E   = 10 ^ ((d - black) · slope) - 1       scene exposure above the black point
//! out = max(E, 0) / E(white)
//! ```
//!
//! with each channel's black point, slope and white from the recipe's levels
//! ([`NegativeConversion::levels`]): the black point (the picked base, or the frame's
//! thin end) renders black, `dmax` at 1.0, and denser film above it, up to 16 stops
//! above `dmax` in scene exposure ([`Inversion::apply`]). The slope reads density back
//! through the film's contrast, so a thin (underexposed or flat) negative gives a short
//! scene range rather than being stretched to a fixed one.
//! With a picked base, a gain on `v` before the conversion (the light, the scan's
//! exposure) cancels, as `base` is measured in the same values and scales alike.
//!
//! Wherever the camera image is reduced before the per-pixel stage (the measurement
//! copy, pyramid levels, resampling) it is averaged before the conversion: that
//! averages transmitted light, as a scan at a lower resolution would record it.
use crate::camera_data::{CameraImage, Metadata};
use crate::model::negative::{
    FILM_GAMMA, FilmType, MIN_DENSITY_RANGE, NegativeConversion, UNPICKED_BASE, grey_before,
};
use crate::model::recipe::Recipe;
use anyhow::{Result, bail, ensure};
use rawmakase_cancel::Cancel;

/// Names how a saved conversion renders, bumped when the same saved conversion renders
/// differently, so previews kept of it (the Library's) are made again rather than
/// shown beside Develop's new rendering. An edit without one keeps its previews.
///
/// 2: the black point at the frame's thin end or the picked base, highlights rolling
/// off into the white point, and a converted rendered scan's Highlights as a RAW's.
/// 3: a print ([`renders_as_print`]): without the profile's tone curve or the scene
/// tone stage's default white point and black, with a shoulder above white.
/// 4: the print curve ([`crate::develop::scene_tone::print::PrintCurve`]) adds a toe to
/// a paper black and lifts a dim frame's upper tones.
pub fn negatives_rendered() -> &'static str {
    "rawmakase-negative 4"
}

/// The smallest camera value the conversion reads, so the logarithm stays finite: a
/// scan that recorded no light is the densest film there is.
const EPS: f32 = 1e-6;
/// Bounds on the base-2 exponent in [`Inversion::apply`], matching `develop.wgsl`:
/// scene exposure counted from no light is at most `2^16` times the white's, which
/// keeps the output finite on valid recipes with a narrow channel density range
/// against an unlit sample without clipping normal film densities or HDR highlights;
/// the lower bound keeps `2^-x` finite.
const MIN_EXPONENT: f32 = -30.;
const MAX_EXPONENT: f32 = 16.;
/// The value a conversion's `dmax` renders at, in every channel, before white balance:
/// the least white point the scene tone stage takes for a converted negative, in
/// place of the sensor's clip (which is the film base's end).
pub(crate) const WHITE: f32 = 1.;
/// The share of the sensor's white (a camera value over the as-shot white balance,
/// `Metadata::wb`; a rendered file's linear value) from which a channel counts as
/// clipped: it records the light, not the film.
const CLIPPED: f32 = 0.98;

/// Whether `r` renders as a print: a converted negative does. The conversion makes a
/// print-like positive, its `dmax` at 1 and its midtones where Auto metered them, so
/// it skips the rendition a photo gets automatically for display: the camera profile's
/// tone curve (without a profile, the default shoulder), and the scene tone stage's
/// default white point with its shoulder and its default black
/// ([`crate::develop::scene_tone::print`]). On a chart's scan the tone curve lifted
/// middle grey from L* 53 to 73, and the default white point pressed the white patch
/// from L* 97.8 to 85.7 before it. The profile's colour (its matrices and tables) and
/// the look it carries stay, and every control the user sets works as on a photo. The
/// per-render state each stage prepares reads this alone (`CurveSet`, `SceneTone`), so
/// the GPU port and everything measured on the render follow it.
pub(crate) fn renders_as_print(r: &Recipe) -> bool {
    r.negative.is_some()
}

/// A conversion prepared for rendering: the per-render constants of a
/// [`NegativeConversion`]'s [`Levels`](crate::model::negative::Levels), so each pixel
/// costs a logarithm, a few multiplies and an exponential per channel. Base-2
/// logarithms throughout, with the decimal constants folded in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Inversion {
    /// Black & white film: one density, the channels' mean.
    black_white: bool,
    /// The photo is a rendered file, whose decoded values are its pseudo-scene
    /// (`develop::rendered`): its own linear values are converted, not those.
    rendered: bool,
    /// log2 of the film base.
    log_base: [f32; 3],
    /// The black point's density above the base, in base-2 units (`black · log2 10`).
    black: [f32; 3],
    /// The levels' slope: base-2 logs of scene exposure per base-2 unit of density.
    stretch: [f32; 3],
    /// The levels' white, as base-2 log of scene exposure above the black point:
    /// `(white − black) · slope · log2 10`.
    white: [f32; 3],
    /// `1 / (1 − 2^−white)`: the output at the white is 1.
    scale: [f32; 3],
}

impl Inversion {
    /// The recipe's conversion for a photo with `metadata`, prepared; `None` when it
    /// has none.
    pub(crate) fn of(r: &Recipe, metadata: &Metadata) -> Option<Self> {
        r.negative.as_ref().map(|n| Self::for_photo(n, metadata))
    }

    /// `n` prepared for the photo `metadata` describes, in the values that photo
    /// decodes to ([`NegativeConversion::for_photo`]): how every render and measure of
    /// a recipe's conversion reads it.
    pub(crate) fn for_photo(n: &NegativeConversion, metadata: &Metadata) -> Self {
        Self::new(&n.for_photo(metadata), metadata.is_rendered())
    }

    /// `n`, already in the decoded values of the photo it converts, prepared.
    pub(crate) fn new(n: &NegativeConversion, rendered: bool) -> Self {
        let levels = n.levels();
        Self {
            black_white: n.film == FilmType::BlackWhite,
            rendered,
            log_base: n.base.map(f32::log2),
            black: levels.black.map(|d| d * std::f32::consts::LOG2_10),
            stretch: levels.slope,
            white: std::array::from_fn(|c| {
                (levels.white[c] - levels.black[c]) * levels.slope[c] * std::f32::consts::LOG2_10
            }),
            scale: std::array::from_fn(|c| {
                let white = f64::from((levels.white[c] - levels.black[c]) * levels.slope[c]);
                (1. / (1. - 10f64.powf(-white))) as f32
            }),
        }
    }

    /// The positive of camera sample `v`: scene-linear values, 0 at the black point and
    /// below it, 1 at the film's `dmax`, and denser film above it, up to 16 stops above
    /// `dmax` in scene exposure counted from no light, so valid narrow-range recipes
    /// stay finite: `(2^16 − 2^−white) · scale` at most, far above `2^16` only where the
    /// white sits barely above the black point. Computed relative to the white,
    /// `(2^(x − white) − 2^−white) · scale`, so the bound follows the levels.
    #[inline]
    pub(crate) fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        let d = self.density_log2(v);
        std::array::from_fn(|c| {
            let x = ((d[c] - self.black[c]) * self.stretch[c])
                .clamp(MIN_EXPONENT, self.white[c] + MAX_EXPONENT);
            ((x - self.white[c]).exp2() - (-self.white[c]).exp2()).max(0.) * self.scale[c]
        })
    }

    /// Density above the film base of camera sample `v`, in the recipe's decimal
    /// units: what `dmin` and `dmax` are in (black & white film: the mean, in every
    /// channel).
    pub(crate) fn density(&self, v: [f32; 3]) -> [f32; 3] {
        self.density_log2(v).map(|d| d / std::f32::consts::LOG2_10)
    }

    /// The values the film base is measured in: a camera sample as it is, or a
    /// rendered file's linear value.
    pub(crate) fn transmitted(&self, v: [f32; 3]) -> [f32; 3] {
        transmitted(v, self.rendered)
    }

    /// The constants the GPU port reads (`slot::NEGATIVE`): on, black & white, the base's
    /// log2, the black point in base-2 units, the stretch, the white and the scale.
    pub(crate) fn gpu(&self) -> [f32; 17] {
        let mut out = [0.; 17];
        out[0] = 1.;
        out[1] = self.black_white as u8 as f32;
        out[2..5].copy_from_slice(&self.log_base);
        out[5..8].copy_from_slice(&self.black);
        out[8..11].copy_from_slice(&self.stretch);
        out[11..14].copy_from_slice(&self.white);
        out[14..17].copy_from_slice(&self.scale);
        out
    }

    /// Whether the GPU port renders this conversion: a RAW's, not a rendered file's,
    /// whose linear values the port doesn't reconstruct.
    pub(crate) fn on_gpu(&self) -> bool {
        !self.rendered
    }

    #[inline]
    fn density_log2(&self, v: [f32; 3]) -> [f32; 3] {
        let v = self.transmitted(v);
        // `max` takes EPS for NaN too.
        let d: [f32; 3] = std::array::from_fn(|c| self.log_base[c] - v[c].max(EPS).log2());
        if self.black_white {
            [(d[0] + d[1] + d[2]) / 3.; 3]
        } else {
            d
        }
    }
}

/// The light the film let through at camera sample `v`: a RAW's camera values as they
/// are, a rendered file's linear values (Camera Raw's default rendering of its
/// pseudo-scene, which the decode inverted).
fn transmitted(v: [f32; 3], rendered: bool) -> [f32; 3] {
    match rendered {
        true => crate::develop::rendered::rendered_from_scene(v),
        false => v,
    }
}

/// Whether camera sample `v` of a photo with `m` has a channel at the sensor's clip
/// (or isn't a number), so it records the light rather than the film.
pub(super) fn clipped(v: [f32; 3], m: &Metadata) -> bool {
    let v = of_white(v, m);
    // Written so NaN counts as clipped.
    !(0..3).all(|c| v[c] < CLIPPED)
}

/// Camera sample `v` of a photo with `m` as each channel's share of the sensor's
/// white: a camera value over the as-shot white balance (`Metadata::wb`), a rendered
/// file's linear value as it is.
fn of_white(v: [f32; 3], m: &Metadata) -> [f32; 3] {
    let v = transmitted(v, m.is_rendered());
    let white = if m.is_rendered() {
        [1.; 3]
    } else {
        m.wb.map(|w| w.max(1e-3))
    };
    std::array::from_fn(|c| v[c] / white[c])
}

/// Why the film base picker read no base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilmBaseRefusal {
    /// A channel of the patch is at the sensor's clip: the light around the film, or a
    /// scan exposed too brightly to measure its base.
    Clipped,
    /// The patch recorded no light in a channel.
    Dark,
    /// The patch is denser than a tenth of the frame ([`BASE_SHARE`]): film the scene
    /// exposed, not the base, which as the black point would render most of the frame
    /// black.
    Dense,
}

/// Half the side of the film base picker's patch, in decoded pixels: 9 × 9 of them.
const PICK_REACH: i64 = 4;
/// The share of the frame the film base may be denser than, at most. The base is the
/// thinnest film there is: only dust holes, scratches and noise let more light through,
/// a few blocks of the block-median grid at most. A shadow or a black object is often
/// near the base, and as dense as a few percent of the frame; the wall behind a chart
/// or a sky is denser than most of it. A tenth leaves the first alone and refuses the
/// second.
const BASE_SHARE: f32 = 0.1;
/// How much denser than [`BASE_SHARE`] of the frame a patch may read before it is
/// refused, in density: a frame's base reads alike everywhere to within the scan's
/// noise and the patch's averaging, far below this; film the scene exposed is denser by
/// tenths.
const BASE_TOLERANCE: f32 = 0.01;
/// Long edge of the grid of samples the picker checks the frame on, read from the
/// decoded image at whole pixels as they are: 128 by about 85 samples, cheap enough
/// for the click's own frame.
const BASE_CHECK_EDGE: u32 = 128;

/// The film base at (`u`, `v`) of the photo as rendered, mapped to the decoded image
/// as rendering maps it, through the geometry and any lens distortion correction
/// ([`crate::develop::ViewMapping`]): the scan's own values there, averaged over a 9 × 9 patch of whole pixels, before any
/// conversion (a rendered file's linear values). A patch with a clipped pixel, or a
/// channel without light, holds no film base and is refused, and so is one denser
/// than a tenth of the frame inside the crop ([`BASE_SHARE`]): the base is the thinnest
/// film there is.
pub fn film_base_pick(
    im: &CameraImage,
    r: &Recipe,
    u: f32,
    v: f32,
) -> std::result::Result<[f32; 3], FilmBaseRefusal> {
    let view = super::ViewMapping::new(im, r);
    let [x, y] = view
        .frame()
        .to_source(view.to_image(u, v))
        .map(|p| p.round() as i64);
    let rendered = im.metadata.is_rendered();
    let at = |x: i64, y: i64| {
        let x = x.clamp(0, im.width as i64 - 1) as usize;
        let y = y.clamp(0, im.height as i64 - 1) as usize;
        im.pixels[y * im.width as usize + x]
    };
    let mut sum = [0f64; 3];
    let mut taps = 0.;
    // Whole pixels, so a clipped one is seen as it is rather than blended away.
    for dy in -PICK_REACH..=PICK_REACH {
        for dx in -PICK_REACH..=PICK_REACH {
            let p = at(x + dx, y + dy);
            if clipped(p, &im.metadata) {
                return Err(FilmBaseRefusal::Clipped);
            }
            let p = transmitted(p, rendered);
            for c in 0..3 {
                sum[c] += p[c] as f64;
            }
            taps += 1.;
        }
    }
    let base = sum.map(|s| (s / taps) as f32);
    if !base.iter().all(|b| *b > EPS) {
        return Err(FilmBaseRefusal::Dark);
    }
    match denser_than_the_frame(im, r, base) {
        true => Err(FilmBaseRefusal::Dense),
        false => Ok(base),
    }
}

/// Whether `base` (in the values the base is measured in) is denser, as the mean of
/// its channels' densities, than [`BASE_SHARE`] of the frame inside `r`'s crop and
/// Auto's inset, on a grid of block medians as Auto measures, so dust and specks don't
/// count. A frame with too little unclipped film to tell refuses nothing.
fn denser_than_the_frame(im: &CameraImage, r: &Recipe, base: [f32; 3]) -> bool {
    let scan = Inversion::new(
        &NegativeConversion::new(FilmType::BlackWhite),
        im.metadata.is_rendered(),
    );
    let grid = super::auto::crop_grid_at(im, r, BASE_CHECK_EDGE, AUTO_INSET);
    let samples: Vec<Density> = grid
        .samples
        .into_iter()
        .filter(|(_, p)| !clipped(*p, &im.metadata))
        .map(|(cell, p)| Density {
            cell,
            d: scan.density(p),
            light: 0.,
        })
        .collect();
    let medians: Vec<[f32; 3]> = Blocks::of(&samples, [grid.columns, grid.rows])
        .medians
        .into_iter()
        .flatten()
        .collect();
    if medians.len() < 4 {
        return false;
    }
    // The patch's density as the frame's samples' is taken, its values already the
    // light the film let through.
    let as_scan = Inversion::new(&NegativeConversion::new(FilmType::BlackWhite), false);
    as_scan.density(base)[0] > percentiles(&medians, BASE_SHARE)[0] + BASE_TOLERANCE
}

/// The share of the crop's width and height Auto leaves out at each side: a scan
/// framed loosely shows the holder (no light) and the clear rebate (the bare base) at
/// its edges, which are no part of the photo.
const AUTO_INSET: f32 = 0.05;
/// The side, in cells of the grid over the crop, of the square blocks Auto measures:
/// each block's median density, so dust, specks and isolated specular points, a cell
/// or two across, don't count.
const BLOCK: usize = 4;
/// The share of blocks Auto takes as the thin end (0.5%), and as the dense end: the
/// frame's white, for its brightness and a colour negative's balance.
const AUTO_PERCENTILE: f32 = 0.005;
/// Where middle grey sits in the frame's range of log exposure, from the black point
/// (0) to the dense end (1). A scene from a hundredth of its white to its white, on the
/// synthetic film with its toe and the black point at that hundredth, puts middle grey
/// (0.18) at 0.574 of the way; a ColorChecker's 19% patch, from its 3% black to its
/// 90% white, at 0.54.
const MID_ANCHOR: f32 = 0.57;
/// The share of the way from [`MID_ANCHOR`] to where the frame's texture is metered
/// that the meter moves middle grey…
const METER_PULL: f32 = 0.2;
/// …and the furthest it moves it, as a share of the frame's range: a tenth, under a
/// stop on a normal frame. Texture is often mostly dark edges (a chart's frame, a
/// carousel's shadows), which pulled all the way would overexpose the rest.
const METER_REACH: f32 = 0.1;
/// The fewest samples Auto measures a frame from.
const MIN_SAMPLES: usize = 64;
/// How far a block's density differs from at least half of the eight around it, at
/// the least, for it to count as texture, which Auto meters: a twentieth of a
/// density, a third of a stop of the scene at the film's gamma. Flat sky, the rebate,
/// a holder and plain backgrounds differ less; a block along one straight edge between
/// them and the rest differs from three of its neighbours at most, so the edge alone
/// doesn't make it texture.
const TEXTURE: f32 = 0.05;
/// The share of blocks that must count as texture for Auto to meter them alone; on a
/// frame with fewer it meters every block.
const MIN_TEXTURED: f32 = 0.1;
/// The share of the metered blocks left out at each end before averaging them: the
/// meter is the mean of the 5th to 95th percentiles.
const METER_TRIM: f32 = 0.05;
/// The least scene exposure above the black point a metered block counts as, in the
/// levels' units (10^x − 1 at x decades of the greys' line above the black point, so
/// 1 where the film's density is its toe's): two and a half decades or so below a
/// frame's midtones, so the meter's logarithm stays finite and a few blocks of deep
/// shadow can't outweigh the rest.
const SHADOW_FLOOR: f64 = 0.1;

/// The share of an edge of the crop an unlit strip runs along, unbroken, at the least,
/// for Auto to say the crop holds part of the film holder.
const HOLDER_RUN: f32 = 0.4;
/// The most light a sample lets through to count as unlit, as its brightest channel's
/// share of the sensor's white: 2^-8, eight stops below white. Camera scans of film in
/// a holder were measured to record 0.0005 to 0.002 of the white there (the lens's
/// flare and the black level's noise); film lets more through, unless it is very dense
/// over a dark base. It decides whether Auto says the crop may hold part of the holder
/// (a needless note at worst), and which blocks Auto's ends leave out: film that dense
/// then renders above 1, for the white point to take.
const NO_LIGHT_FLOOR: f32 = 1. / 256.;
/// For a colour negative, the share of the frame, by mean density, in which Auto looks
/// for the dense end's near-neutral tones…
const DENSE_BAND: f32 = 0.02;
/// …the share of those, least coloured first, whose colour is the dense end's…
const NEUTRAL_SHARE: f32 = 0.25;
/// …and the largest spread between a sample's channels, in units of the channels'
/// ranges, for it to count as near neutral.
const MAX_NEUTRAL_SPREAD: f32 = 0.2;

/// A sample Auto measures: its cell in the grid over the crop, and its density in each
/// channel, of the scan itself (no base picked).
#[derive(Clone, Copy, Debug)]
struct Density {
    cell: [u32; 2],
    d: [f32; 3],
    /// Its brightest channel's share of the sensor's white.
    light: f32,
}

/// What the Negative panel's Auto measured: the conversion with its levels, and
/// whether the crop seems to hold part of the film holder, which recorded no light and
/// reads as the densest film there is. Auto's ends leave it out and its meter passes
/// over it, being flat, but it still raises the white the highlights roll off to and
/// sits in the crop: Auto says so.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoLevels {
    pub conversion: NegativeConversion,
    pub holder_in_crop: bool,
}

/// `base`'s film negative conversion with its levels (`dmin`, `dmax`) measured from
/// the frame: Auto in the Negative panel. The film type and base are kept.
///
/// - The scan is sampled inside the crop as Auto white balance samples it, on a reduced
///   copy of the decoded values, leaving out [`AUTO_INSET`] at each side and any
///   clipped sample, which records the light rather than the film. The samples are
///   then gathered into blocks of [`BLOCK`] × [`BLOCK`] cells, each its median density.
/// - The thin end (`dmin`) is the [`AUTO_PERCENTILE`] of the blocks' densities in each
///   channel: the black point, unless a film base is picked.
/// - A colour negative's balance runs from the thin end to its densest near-neutral
///   tones, where it has them (else the dense percentile), so a grey renders grey and a
///   coloured highlight (denser in one layer than any white) doesn't count as a cast.
///   Black & white film has one density, and the film's gamma alone.
/// - The dense end is the 99.5th percentile of the blocks' densities (a colour
///   negative's, through its near-neutral tones), so specks and small speculars don't
///   set it. Both ends leave out blocks that let no light through
///   ([`NO_LIGHT_FLOOR`]), so a holder's sliver doesn't become the white, unless
///   fewer than a tenth of the blocks let light through: a dark scan is measured
///   whole.
/// - Middle grey sits at a fixed place, [`MID_ANCHOR`], in the frame's range of log
///   exposure from the black point to the dense end. The frame's texture
///   ([`TEXTURE`]), metered as the scene it renders ([`METER_TRIM`]), moves it only a
///   little ([`METER_PULL`], at most [`METER_REACH`]): flat sky, the rebate and a
///   holder don't count, and texture that is mostly dark edges can't overexpose the
///   rest. Middle grey renders at middle grey once the camera's baseline exposure
///   (`Recipe::camera_exposure`, which applies after the conversion) is applied.
///   Highlights may land above 1, where the scene tone stage's white point and
///   Highlights take them.
/// - An unlit strip along the crop's edge ([`holder_in_crop`]) is reported. Only the
///   ends leave unlit blocks out; nothing else does, as a scene's own dense areas
///   can't be told from a holder reliably.
///
/// The levels are measured in the scan's own densities, then moved onto the picked
/// base, if any, by [`NegativeConversion::with_base`], as the picker moves them: so
/// picking the base before Auto or after it gives the same conversion.
///
/// Errors on a photo without a conversion, a frame with too little unclipped film
/// inside the crop, and a blank or flat frame, whose levels would stretch its noise.
/// Stops with an error once `cancel` is set.
pub fn auto_negative(im: &CameraImage, base: &Recipe, cancel: Cancel<'_>) -> Result<AutoLevels> {
    use super::auto::{WHITE_BALANCE_EDGE, analysis_edge, check_cancel, crop_grid};
    let Some(n) = &base.negative else {
        bail!("Choose the film type before Auto")
    };
    // Measured in the photo's decode now: a base picked in an earlier release's
    // decode is carried into it first.
    let n = &n.for_photo(&im.metadata);
    check_cancel(cancel)?;
    // The decoded values, not highlight-recovered ones: averaging them is what a
    // smaller scan records.
    let small = super::preview(im, analysis_edge(im, base, WHITE_BALANCE_EDGE));
    check_cancel(cancel)?;
    let scan = NegativeConversion {
        base: UNPICKED_BASE,
        ..n.clone()
    };
    let inversion = Inversion::new(&scan, small.metadata.is_rendered());
    let grid = crop_grid(&small, base, AUTO_INSET);
    let samples: Vec<Density> = grid
        .samples
        .into_iter()
        .filter(|(_, p)| !clipped(*p, &small.metadata))
        .map(|(cell, p)| Density {
            cell,
            d: inversion.density(p),
            light: of_white(p, &small.metadata).into_iter().fold(0., f32::max),
        })
        .collect();
    let blocks = Blocks::of(&samples, [grid.columns, grid.rows]);
    let medians: Vec<[f32; 3]> = blocks.medians.iter().flatten().copied().collect();
    ensure!(
        samples.len() >= MIN_SAMPLES && !medians.is_empty(),
        "Too little of the frame inside the crop is unclipped film to measure"
    );
    // The ends are measured on the blocks that let light through, so a holder's sliver
    // inside the crop (no light, the densest film there is) doesn't become the frame's
    // white. A scene's own unlit film (a sky on a dark base) is left out of them too:
    // it then renders above 1, for the white point to take.
    let lit: Vec<[f32; 3]> = (blocks.medians.iter().zip(&blocks.lit))
        .filter_map(|(m, lit)| m.filter(|_| *lit))
        .collect();
    // A frame that is mostly unlit (a dark scan below the floor) is measured whole: a
    // pinhole or a few thin specks letting more light through aren't the frame.
    let ends = if lit.len() * 10 < medians.len() {
        &medians
    } else {
        &lit
    };
    let (thin, dense) = match n.film {
        // Every channel holds the same density already.
        FilmType::BlackWhite => (
            percentiles(ends, AUTO_PERCENTILE),
            percentiles(ends, 1. - AUTO_PERCENTILE),
        ),
        FilmType::Colour => colour_ends(ends),
    };
    ensure!(
        (0..3).all(|c| dense[c] - thin[c] >= MIN_DENSITY_RANGE),
        "The frame is too flat to level: crop to the photo"
    );
    let metered = blocks.meter((thin[0] + thin[1] + thin[2]) / 3.);
    // The camera's baseline exposure applies after the conversion, as to any photo
    // from it, but it is the sensor's, for a positive's metered grey, and means nothing
    // to film on a light: middle grey is placed so that it renders at middle grey once
    // the baseline is applied, as a positive's does.
    let grey = grey_before(base.camera_exposure);
    let conversion = NegativeConversion {
        decode: n.decode,
        ..levels(n.film, thin, dense, metered, grey)
    }
    .with_base(n.base, grey);
    conversion.validate()?;
    Ok(AutoLevels {
        conversion,
        holder_in_crop: holder_in_crop(&samples, [grid.columns, grid.rows]),
    })
}

/// The conversion of `film`, in the scan's own densities (no base picked), with its
/// black point at `thin`, each channel's contrast from its range to `dense` (the
/// film's gamma on average), and the density [`MID_ANCHOR`] of the way from the black
/// point to `dense`, moved a little ([`METER_PULL`], [`METER_REACH`]) toward `metered`,
/// the mean density of the frame's texture, rendering at `grey`.
fn levels(
    film: FilmType,
    thin: [f32; 3],
    dense: [f32; 3],
    metered: f32,
    grey: f32,
) -> NegativeConversion {
    let mean = |v: [f32; 3]| (v[0] + v[1] + v[2]) / 3.;
    let range: [f32; 3] = std::array::from_fn(|c| dense[c] - thin[c]);
    // Decades of scene exposure from the thin end to the dense one.
    let decades = mean(range) / FILM_GAMMA;
    // Middle grey's place on the greys' line from the thin end to the dense one, a
    // share of their range of log exposure (which density is linear in).
    let texture = (metered - mean(thin)) / mean(range);
    let pull = (METER_PULL * (texture - MID_ANCHOR)).clamp(-METER_REACH, METER_REACH);
    let along = MID_ANCHOR + pull;
    let above = f64::from(along * decades);
    let white = (1. + (10f64.powf(above) - 1.) / f64::from(grey)).log10() as f32;
    let narrowest = range.iter().copied().fold(f32::INFINITY, f32::min);
    let scale = (white / decades).max(MIN_DENSITY_RANGE / narrowest);
    // Through the model, which widens a range `scale` rounded under the minimum.
    NegativeConversion::from_levels(
        film,
        thin,
        std::array::from_fn(|c| thin[c] + scale * range[c]),
    )
}

/// The samples Auto measures gathered into [`BLOCK`] × [`BLOCK`] blocks of the grid
/// over the crop, row by row.
struct Blocks {
    /// Each block's median density per channel; `None` where less than half the block
    /// is unclipped film.
    medians: Vec<Option<[f32; 3]>>,
    /// Whether each block let light through: every sample's brightest channel above
    /// [`NO_LIGHT_FLOOR`].
    lit: Vec<bool>,
    /// Blocks across and down.
    size: [usize; 2],
}

impl Blocks {
    fn of(samples: &[Density], grid: [u32; 2]) -> Self {
        let size = grid.map(|v| (v as usize).div_ceil(BLOCK));
        let mut cells: Vec<Vec<[f32; 3]>> = vec![Vec::new(); size[0] * size[1]];
        let mut light: Vec<Vec<[f32; 3]>> = vec![Vec::new(); size[0] * size[1]];
        for s in samples {
            let [x, y] = s.cell.map(|v| v as usize / BLOCK);
            cells[y * size[0] + x].push(s.d);
            light[y * size[0] + x].push([s.light; 3]);
        }
        let medians = cells
            .iter()
            .map(|block| (block.len() * 2 >= BLOCK * BLOCK).then(|| median(block)))
            .collect();
        // Every sample, not the median: a block along a holder's blurred edge holds a
        // few unlit samples and film behind more of them, denser than any.
        let lit = light
            .iter()
            .map(|block| !block.is_empty() && block.iter().all(|l| l[0] > NO_LIGHT_FLOOR))
            .collect();
        Self { medians, lit, size }
    }

    /// The mean density of the frame's texture, as the scene it renders: the blocks
    /// that differ from at least half of their neighbours by more than [`TEXTURE`],
    /// or every block when fewer than [`MIN_TEXTURED`] of them do, each
    /// as the log of its scene exposure above a black point at `thin` (the mean
    /// density of the thin end), less [`METER_TRIM`] at each end, averaged, and turned
    /// back into a mean density. Averaged as density instead, the film's toe, which
    /// crowds the shadows together, would read the midtones a fifth of a stop or so too
    /// bright.
    fn meter(&self, thin: f32) -> f32 {
        let [w, h] = self.size;
        let level: Vec<Option<f32>> = self
            .medians
            .iter()
            .map(|m| m.map(|d| (d[0] + d[1] + d[2]) / 3.))
            .collect();
        let (mut textured, mut every) = (Vec::new(), Vec::new());
        for y in 0..h {
            for x in 0..w {
                let Some(at) = level[y * w + x] else { continue };
                every.push(at);
                let (mut neighbours, mut apart) = (0, 0);
                for ny in y.saturating_sub(1)..(y + 2).min(h) {
                    for nx in x.saturating_sub(1)..(x + 2).min(w) {
                        if let Some(l) = level[ny * w + nx]
                            && (nx, ny) != (x, y)
                        {
                            neighbours += 1;
                            apart += usize::from((l - at).abs() > TEXTURE);
                        }
                    }
                }
                if neighbours > 0 && apart * 2 >= neighbours {
                    textured.push(at);
                }
            }
        }
        let metered = match textured.len() as f32 >= MIN_TEXTURED * every.len() as f32 {
            true => textured,
            false => every,
        };
        // The log of scene exposure above the black point, in the units the levels
        // render in ([`crate::model::negative::Levels`]); film at the black point or
        // thinner counts as a little above it.
        let mut scene: Vec<f64> = metered
            .iter()
            .map(|d| {
                let e = 10f64.powf(f64::from((d - thin) / FILM_GAMMA)) - 1.;
                e.max(SHADOW_FLOOR).log10()
            })
            .collect();
        scene.sort_unstable_by(f64::total_cmp);
        let trim = (scene.len() as f32 * METER_TRIM) as usize;
        let kept = &scene[trim..scene.len() - trim];
        let mean = kept.iter().sum::<f64>() / kept.len().max(1) as f64;
        thin + FILM_GAMMA * (1. + 10f64.powf(mean)).log10() as f32
    }
}

/// Whether `samples` (in a `size` grid of columns and rows) hold an unlit strip along
/// the crop's edge, as a film holder inside the crop shows: samples that let through no
/// more light than [`NO_LIGHT_FLOOR`] running unbroken along one of the grid's
/// outermost rows or columns for [`HOLDER_RUN`] of its length or more.
fn holder_in_crop(samples: &[Density], size: [u32; 2]) -> bool {
    let [columns, rows] = size.map(|v| v as usize);
    let mut unlit = vec![false; columns * rows];
    for s in samples.iter().filter(|s| s.light <= NO_LIGHT_FLOOR) {
        unlit[s.cell[1] as usize * columns + s.cell[0] as usize] = true;
    }
    let along = |line: &mut dyn Iterator<Item = usize>, length: usize| {
        let (mut best, mut run) = (0usize, 0usize);
        for at in line {
            run = if unlit[at] { run + 1 } else { 0 };
            best = best.max(run);
        }
        best as f32 >= HOLDER_RUN * length as f32
    };
    along(&mut (0..columns), columns)
        || along(&mut ((rows - 1) * columns..rows * columns), columns)
        || along(&mut (0..rows).map(|r| r * columns), rows)
        || along(&mut (0..rows).map(|r| r * columns + columns - 1), rows)
}

/// The thin and dense ends of a colour negative's densities (see [`auto_negative`]).
fn colour_ends(densities: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let lo = percentiles(densities, AUTO_PERCENTILE);
    let hi = percentiles(densities, 1. - AUTO_PERCENTILE);
    let range: [f32; 3] = std::array::from_fn(|c| (hi[c] - lo[c]).max(MIN_DENSITY_RANGE));
    // Each sample's level in each channel, 0 at the thin end and 1 at the dense one.
    let level = |d: &[f32; 3]| -> [f32; 3] { std::array::from_fn(|c| (d[c] - lo[c]) / range[c]) };
    let mean = |t: [f32; 3]| (t[0] + t[1] + t[2]) / 3.;
    let spread = |t: [f32; 3]| {
        t.iter().copied().fold(f32::MIN, f32::max) - t.iter().copied().fold(f32::MAX, f32::min)
    };
    let mut band: Vec<&[f32; 3]> = densities.iter().collect();
    band.sort_unstable_by(|a, b| mean(level(b)).total_cmp(&mean(level(a))));
    band.truncate(((densities.len() as f32 * DENSE_BAND).ceil() as usize).max(1));
    band.sort_unstable_by(|a, b| spread(level(a)).total_cmp(&spread(level(b))));
    band.truncate(((band.len() as f32 * NEUTRAL_SHARE).ceil() as usize).max(1));
    band.retain(|d| spread(level(d)) <= MAX_NEUTRAL_SPREAD);
    if band.is_empty() {
        return (lo, hi);
    }
    let neutral: [f32; 3] =
        std::array::from_fn(|c| band.iter().map(|d| d[c]).sum::<f32>() / band.len() as f32);
    let at = mean(level(&neutral));
    // A neutral this thin is no dense end: a frame of colours only.
    if at < 0.5 {
        return (lo, hi);
    }
    // The neutral itself is the dense end: a grey's densities lie on a straight line
    // from the thin end through it, so greys render grey, and it is the frame's white,
    // where the percentiles would be as dense as its most saturated colour. One denser
    // than the percentiles (a neutral specular, a few blocks of the band) is brought
    // back along that line to their level, so it sets the colour, not the white.
    let dense: [f32; 3] = std::array::from_fn(|c| lo[c] + (neutral[c] - lo[c]) / at.max(1.));
    // A neutral barely above the thin end, on a thin frame whose colours are denser,
    // would narrow a channel below the narrowest range Auto levels.
    if (0..3).any(|c| dense[c] - lo[c] < MIN_DENSITY_RANGE) {
        return (lo, hi);
    }
    (lo, dense)
}

/// Each channel's median of `samples`: with an even count, the mean of the two middle
/// ones, so a block split evenly between two tones reads as between them rather than
/// as the denser.
fn median(samples: &[[f32; 3]]) -> [f32; 3] {
    std::array::from_fn(|c| {
        let mut v: Vec<f32> = samples.iter().map(|s| s[c]).collect();
        let n = v.len();
        let (below, middle, _) = v.select_nth_unstable_by(n / 2, f32::total_cmp);
        let middle = *middle;
        match n % 2 {
            1 => middle,
            _ => (middle + below.iter().copied().fold(f32::MIN, f32::max)) / 2.,
        }
    })
}

/// Each channel's `p` quantile (0–1) of `samples`, nearest rank.
fn percentiles(samples: &[[f32; 3]], p: f32) -> [f32; 3] {
    std::array::from_fn(|c| {
        let mut v: Vec<f32> = samples.iter().map(|s| s[c]).collect();
        if v.is_empty() {
            return 0.;
        }
        let k = ((v.len() - 1) as f32 * p).round() as usize;
        *v.select_nth_unstable_by(k, f32::total_cmp).1
    })
}

/// Synthetic negatives for tests: a forward film model from a scene to a camera scan.
#[cfg(test)]
pub(crate) mod synthetic {
    use super::*;

    use crate::model::negative::{FILM_GAMMA, UNPICKED_BASE};

    /// Decades of the synthetic scene: from 10^-SCENE_DECADES to 1.
    pub(crate) const SCENE_DECADES: f32 = 2.;
    /// A film: its base (an orange mask for colour film), each dye layer's gamma and
    /// fog, as densities above the base.
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Film {
        pub(crate) base: [f32; 3],
        pub(crate) gamma: [f32; 3],
        pub(crate) fog: [f32; 3],
    }
    /// A colour negative: an orange base, a different gamma per layer (their mean
    /// [`FILM_GAMMA`], so a grey ramp converts back to the scene) and a little fog.
    pub(crate) const COLOUR: Film = Film {
        base: [0.9, 0.55, 0.3],
        gamma: [0.64, 0.56, 0.6],
        fog: [0.08, 0.12, 0.15],
    };
    /// A black & white negative, on a slightly warm base.
    pub(crate) const BLACK_WHITE: Film = Film {
        base: [0.82, 0.78, 0.7],
        gamma: [FILM_GAMMA; 3],
        fog: [0.1; 3],
    };
    impl Film {
        /// The layers' densities above the base for scene exposure `e`: base and fog
        /// where no light fell, rising through a toe at the scene's darkest tone
        /// (10^-SCENE_DECADES) into the characteristic curve's straight line.
        pub(crate) fn density(&self, e: [f32; 3]) -> [f32; 3] {
            let toe = 10f32.powf(-SCENE_DECADES);
            std::array::from_fn(|c| self.fog[c] + self.gamma[c] * (1. + e[c].max(0.) / toe).log10())
        }
        /// The scan of the negative exposed to `e`, in camera values.
        pub(crate) fn scan(&self, e: [f32; 3]) -> [f32; 3] {
            let d = self.density(e);
            std::array::from_fn(|c| self.base[c] * 10f32.powf(-d[c]))
        }
        /// The conversion of `film` that gives back the scene: no base picked, the
        /// black point at the fog (no light) and `dmax` at the scene's 1.0, densities
        /// of the scan itself.
        pub(crate) fn conversion(&self, film: FilmType) -> NegativeConversion {
            let scan = |d: [f32; 3]| std::array::from_fn(|c| d[c] - self.base[c].log10());
            NegativeConversion {
                decode: Default::default(),
                film,
                base: UNPICKED_BASE,
                dmin: scan(self.fog),
                dmax: scan(self.density([1.; 3])),
            }
            .with_film(film)
        }
        /// [`Self::conversion`] with this film's base picked: the black point at the
        /// base, midtones where they were.
        pub(crate) fn picked(&self, film: FilmType) -> NegativeConversion {
            self.conversion(film)
                .with_base(self.base, crate::model::negative::MID_GREY)
        }
        /// The scan of this film's negative of `positive`, whose values are scene
        /// exposures within the film's range.
        pub(crate) fn scanned(&self, positive: &CameraImage) -> CameraImage {
            let mut out = positive.clone();
            out.recovered = Default::default();
            out.pixels = positive.pixels.iter().map(|e| self.scan(*e)).collect();
            out
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
