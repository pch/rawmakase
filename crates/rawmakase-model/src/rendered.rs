//! Developed pixels as values: an output image, its histogram and clipping, as
//! the renderer, export and watermarks pass them; nothing here renders.
/// A value from 0 to 1 as a byte, rounded; out-of-range values are clamped.
pub fn unit_to_u8(v: f32) -> u8 {
    (v.clamp(0., 1.) * 255. + 0.5) as u8
}
/// A value from 0 to 1 as a 16-bit sample, rounded; out-of-range values are clamped.
pub(crate) fn unit_to_u16(v: f32) -> u16 {
    (v.clamp(0., 1.) * 65535. + 0.5) as u16
}
/// A channel at or above this clips in the highlights, and at or below
/// [`SHADOW_CLIP`] in the shadows. Develop's histogram and clipping overlay
/// judge Melissa RGB values (0–1, [`crate::color::melissa`]) of the photo's
/// ProPhoto render, as Lightroom does, before any monitor profile, so the
/// display never changes what counts as clipped. The GPU's `present.wgsl` uses
/// the same values. [`measure_rendered`] applies these thresholds in whichever
/// [`MeasureSpace`] was requested.
pub const HIGHLIGHT_CLIP: f32 = 0.999;
/// See [`HIGHLIGHT_CLIP`].
pub const SHADOW_CLIP: f32 = 0.001;

/// One end of the tonal range: the shadows, where channels clip at
/// [`SHADOW_CLIP`], or the highlights, at [`HIGHLIGHT_CLIP`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipSide {
    Shadows,
    Highlights,
}
impl ClipSide {
    pub const BOTH: [Self; 2] = [Self::Shadows, Self::Highlights];
    /// Whether a channel clips at this end: at or above [`HIGHLIGHT_CLIP`], or at or
    /// below [`SHADOW_CLIP`]. Lightroom judges a channel of Melissa RGB
    /// ([`crate::color::melissa`]), whose curve is sRGB's, against the same values.
    pub fn clips(self, channel: f32) -> bool {
        match self {
            Self::Highlights => channel >= HIGHLIGHT_CLIP,
            Self::Shadows => channel <= SHADOW_CLIP,
        }
    }
    /// The cutoff of a Melissa RGB channel at this end, expressed in ROMM-encoded
    /// ProPhoto: the warnings' value in the sRGB curve, encoded again. Both curves
    /// rise, so judging a ROMM channel against it ([`Self::clips_romm`]) takes one
    /// comparison instead of a conversion per channel, and agrees with
    /// [`Self::clips`] of the channel's Melissa value but within the conversion's
    /// rounding, a float or so at the cutoff.
    pub fn romm_cutoff(self) -> f32 {
        use crate::color::{OutputSpace, srgb_decode};
        let melissa = match self {
            Self::Highlights => HIGHLIGHT_CLIP,
            Self::Shadows => SHADOW_CLIP,
        };
        OutputSpace::ProPhoto.encode(srgb_decode(melissa))
    }
    /// Whether a ROMM-encoded channel clips at this end, given its
    /// [`Self::romm_cutoff`].
    pub fn clips_romm(self, romm: f32, cutoff: f32) -> bool {
        match self {
            Self::Highlights => romm >= cutoff,
            Self::Shadows => romm <= cutoff,
        }
    }
}

/// Per channel, how many pixels clip: at or above [`HIGHLIGHT_CLIP`], at or
/// below [`SHADOW_CLIP`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clipped {
    pub shadows: [u32; 3],
    pub highlights: [u32; 3],
}
/// 256 bins per channel of the rendered output, and its clipped pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Histogram {
    pub bins: [[u32; 256]; 3],
    pub clipped: Clipped,
}
impl Histogram {
    pub const EMPTY: Self = Self {
        bins: [[0; 256]; 3],
        clipped: Clipped {
            shadows: [0; 3],
            highlights: [0; 3],
        },
    };
    /// The number of pixels counted.
    pub fn total(&self) -> u32 {
        self.bins[1].iter().sum()
    }
    /// Counts one pixel.
    pub fn add(&mut self, pixel: [f32; 3]) {
        for (c, v) in pixel.into_iter().enumerate() {
            self.bins[c][(v.clamp(0., 1.) * 255.) as usize] += 1;
            self.clipped.highlights[c] += ClipSide::Highlights.clips(v) as u32;
            self.clipped.shadows[c] += ClipSide::Shadows.clips(v) as u32;
        }
    }
}
impl Default for Histogram {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Which clipping warnings are painted over the shown photo: clipped
/// highlights red where any channel clips, clipped shadows blue where all
/// three do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipOverlay {
    pub shadows: bool,
    pub highlights: bool,
}
impl ClipOverlay {
    pub const NONE: Self = Self {
        shadows: false,
        highlights: false,
    };
    pub const HIGHLIGHT_COLOR: [u8; 3] = [255, 40, 40];
    pub const SHADOW_COLOR: [u8; 3] = [40, 80, 255];
    pub fn any(self) -> bool {
        self.shadows || self.highlights
    }
    /// Paints the warnings into `rgb`, the display bytes of the photo `judged` judged.
    pub fn paint(self, rgb: &mut [u8], judged: &Judged) {
        if !self.any() {
            return;
        }
        for (p, &clips) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(&judged.clips) {
            if self.highlights && clips & Judged::HIGHLIGHTS != 0 {
                *p = Self::HIGHLIGHT_COLOR;
            } else if self.shadows && clips & Judged::SHADOWS != 0 {
                *p = Self::SHADOW_COLOR;
            }
        }
    }
    /// As `present.wgsl` reads it: 1 highlights, 2 shadows.
    pub fn shader_flags(self) -> u32 {
        self.highlights as u32 | (self.shadows as u32) << 1
    }
}

/// A channel of an HDR master above graphics white, by whether the display shows
/// it, as Lightroom's HDR readout and clipping warning mark it: yellow where the
/// display's headroom reaches it, red beyond the headroom or flattened at the HDR
/// limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrLight {
    Within,
    Beyond,
}
impl HdrLight {
    /// The color light within the display's headroom is marked with, encoded sRGB:
    /// Lightroom Classic 15.6's clipping warning (J), measured on screen on DSCF2959
    /// and converted from the display's profile to sRGB.
    pub const WITHIN_COLOR: [u8; 3] = [254, 188, 0];
    /// The color light beyond the headroom or at the limit is marked with, measured
    /// as [`Self::WITHIN_COLOR`].
    pub const BEYOND_COLOR: [u8; 3] = [255, 1, 2];
    /// How `v`, a master's channel (linear, 1 = graphics white) after the HDR limit's
    /// `peak`, shows on a display with `headroom` (linear, 1 = none); `None` at or
    /// below white.
    pub fn of(v: f32, headroom: f32, peak: f32) -> Option<Self> {
        let beyond = v > headroom || v >= HIGHLIGHT_CLIP * peak;
        (v > 1.).then_some(if beyond { Self::Beyond } else { Self::Within })
    }
    pub fn color(self) -> [u8; 3] {
        match self {
            Self::Within => Self::WITHIN_COLOR,
            Self::Beyond => Self::BEYOND_COLOR,
        }
    }
}

/// Visualize HDR's colors for light 0–1, 1–2, 2–3 and 3 or more stops above SDR
/// white, encoded sRGB: green, blue-violet, yellow and light blue, Lightroom Classic
/// 15.6's overlay colors (its values aren't published), measured on screen on
/// DSCF2959 and converted from the display's profile to sRGB; flat and opaque there.
pub const HDR_STOP_COLORS: [[u8; 3]; 4] = [
    [131, 165, 107],
    [121, 135, 238],
    [248, 236, 120],
    [188, 238, 252],
];
/// The [`HDR_STOP_COLORS`] index for light `stops` above SDR white, `None` at or
/// below it. White itself reaches a few millionths above 1 through a primaries'
/// matrix, so the first thousandth of a stop counts as white.
pub fn hdr_stop_color(stops: f32) -> Option<usize> {
    (stops > 1e-3).then(|| (stops.ceil() as usize).clamp(1, 4) - 1)
}

/// The color Lightroom marks a pixel of an HDR master with above graphics white, in
/// a slider's threshold view, the clipping warning (J) and Visualize HDR: by its
/// brightest channel of `master` (linear ProPhoto, 1 = graphics white, after the HDR
/// limit's `peak`), in [`HdrLight::color`] for a display with `headroom`, or with
/// `visualize` its stop's color. `None` at or below white. ProPhoto's channels need no
/// primaries' tolerance at white, so light just above it takes the first stop.
pub fn hdr_highlight(
    master: [f32; 3],
    headroom: f32,
    peak: f32,
    visualize: bool,
) -> Option<[u8; 3]> {
    let top = master
        .into_iter()
        .filter(|v| v.is_finite())
        .fold(0f32, f32::max);
    match visualize {
        true => (top > 1.).then(|| HDR_STOP_COLORS[hdr_stop_color(top.log2()).unwrap_or(0)]),
        false => HdrLight::of(top, headroom, peak).map(HdrLight::color),
    }
}

/// The color the clipping warning (J) or Visualize HDR's overlay marks a pixel of an
/// HDR master with (linear ProPhoto, 1 = graphics white, after the limit's `peak`), as
/// Lightroom draws them while its SDR preview is off: light above white as
/// [`hdr_highlight`] colors it when `highlights` or `visualize`, otherwise the
/// shadows' warning color where all three channels are crushed when `shadows`, judged
/// in Melissa RGB as in SDR. `None` leaves the pixel clear, as it does one outside the
/// photo, which the master marks NaN.
pub fn hdr_clipping_mark(
    master: [f32; 3],
    highlights: bool,
    shadows: bool,
    visualize: bool,
    headroom: f32,
    peak: f32,
) -> Option<[u8; 3]> {
    let crushed = master
        .iter()
        .all(|v| !v.is_nan() && ClipSide::Shadows.clips(crate::color::srgb_encode(v.max(0.))));
    (highlights || visualize)
        .then(|| hdr_highlight(master, headroom, peak, visualize))
        .flatten()
        .or((shadows && crushed).then_some(ClipOverlay::SHADOW_COLOR))
}

#[derive(Clone)]
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 3]>,
}
impl Rendered {
    pub fn rgb8(&self) -> Vec<u8> {
        self.pixels
            .iter()
            .flatten()
            .map(|v| unit_to_u8(*v))
            .collect()
    }
    pub fn rgb16(&self) -> Vec<u16> {
        self.pixels
            .iter()
            .flatten()
            .map(|v| unit_to_u16(*v))
            .collect()
    }
    /// Its values counted as they are encoded.
    pub fn histogram(&self) -> Histogram {
        self.histogram_to(1.)
    }
    /// [`Self::histogram`] over 0 to `top`, which a tone curve's input reaches in HDR.
    pub fn histogram_to(&self, top: f32) -> Histogram {
        let mut h = Histogram::EMPTY;
        for p in &self.pixels {
            h.add(p.map(|v| v / top));
        }
        h
    }
}

/// The photo judged in Melissa RGB, from its render in ProPhoto, as the threshold
/// view judges it (docs/color-pipeline.md#display): its histogram, and per pixel
/// which clipping warnings ([`ClipOverlay`]) it gets. A color beyond sRGB is
/// clipped only by the conversion to sRGB, so neither counts nor paints it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Judged {
    pub histogram: Box<Histogram>,
    /// Per pixel, [`Self::HIGHLIGHTS`] and [`Self::SHADOWS`].
    clips: Vec<u8>,
}
impl Judged {
    /// A channel clips in the highlights.
    const HIGHLIGHTS: u8 = 1;
    /// All three channels clip in the shadows.
    const SHADOWS: u8 = 2;
    /// `romm`, a render encoded in ProPhoto (ROMM RGB), judged. A pixel outside the
    /// photo (NaN) is neither counted nor painted.
    pub fn of(romm: &[[f32; 3]]) -> Self {
        use crate::color::{OutputSpace, srgb_decode};
        // ROMM's curve and Melissa's both rise, so a channel's Melissa bin and
        // clipping follow from where its ROMM value falls among the bins' edges and
        // the thresholds, re-encoded as ROMM once, rather than from converting every
        // channel ([`crate::color::melissa`]), which took most of the time.
        let to_romm = |melissa: f32| OutputSpace::ProPhoto.encode(srgb_decode(melissa));
        let (high, low) = (
            ClipSide::Highlights.romm_cutoff(),
            ClipSide::Shadows.romm_cutoff(),
        );
        let clipped = |side: ClipSide, v: f32| match side {
            ClipSide::Highlights => side.clips_romm(v, high),
            ClipSide::Shadows => side.clips_romm(v, low),
        };
        // A channel's bin by its ROMM value rounded to 16 bits: a value within
        // 1/65535 of a bin's edge may land in the bin beside it, which no histogram
        // shows; the clipping thresholds compare the value itself.
        static BINS: std::sync::OnceLock<Box<[u8; 65536]>> = std::sync::OnceLock::new();
        let bins = BINS.get_or_init(|| {
            let edges: [f32; 255] = std::array::from_fn(|k| to_romm((k + 1) as f32 / 255.));
            let mut bins = Box::new([0; 65536]);
            for (i, b) in bins.iter_mut().enumerate() {
                *b = edges.partition_point(|e| *e <= i as f32 / 65535.) as u8;
            }
            bins
        });
        let mut histogram = Box::new(Histogram::EMPTY);
        let clips = romm
            .iter()
            .map(|p| {
                // No photo there, as Lightroom leaves out a transformed photo's corners.
                if p.iter().any(|v| v.is_nan()) {
                    return 0;
                }
                for (c, &v) in p.iter().enumerate() {
                    histogram.bins[c][bins[unit_to_u16(v) as usize] as usize] += 1;
                    histogram.clipped.highlights[c] += clipped(ClipSide::Highlights, v) as u32;
                    histogram.clipped.shadows[c] += clipped(ClipSide::Shadows, v) as u32;
                }
                (p.iter().any(|v| clipped(ClipSide::Highlights, *v)) as u8 * Self::HIGHLIGHTS)
                    | (p.iter().all(|v| clipped(ClipSide::Shadows, *v)) as u8 * Self::SHADOWS)
            })
            .collect();
        Self { histogram, clips }
    }
}

/// How many cells a [`Vectorscope`] has across each axis.
pub const VECTORSCOPE_CELLS: usize = 256;

/// How many hue sectors a [`Vectorscope`] counts clipped colors in, each
/// 360° / this wide, the first starting at +Cb and going counterclockwise.
pub const CLIP_SECTORS: usize = 72;
/// A clipped pixel counts as a clipped color when it is at least this far from
/// neutral, in Cb and Cr: nearer, it is a clipped white or black, the
/// histogram's to warn of, not a color's.
pub const CLIP_CHROMA: f32 = 0.04;

/// Rec. 709 luma weights of encoded R′G′B′, as a video vectorscope reads them.
const REC709_LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The chroma of an encoded sRGB color (0–1 per channel; beyond is clamped, NaN is
/// 0), as a Rec. 709 vectorscope plots it: `[Cb, Cr]`, each from -0.5 to 0.5.
/// sRGB has Rec. 709's primaries and white, and video scopes read the encoded
/// signal, so a color sits where a broadcast scope puts it: pure red at
/// 103°, yellow at 175°, blue at 355°, and every neutral at the centre.
pub fn chroma(rgb: [f32; 3]) -> [f32; 2] {
    let [r, _, b] = scope_signal(rgb);
    let y = luma(rgb);
    // The divisors scale B′−Y′ and R′−Y′ to ±0.5: 2(1 − Kb) and 2(1 − Kr).
    [
        (b - y) / (2. * (1. - REC709_LUMA[2])),
        (r - y) / (2. * (1. - REC709_LUMA[0])),
    ]
}

/// The luma Y′ of an encoded sRGB color (0–1 per channel; beyond is clamped,
/// NaN is 0), as a Rec. 709 vectorscope weighs it beside [`chroma`]: 0 for
/// black, 1 for white.
pub fn luma(rgb: [f32; 3]) -> f32 {
    let [r, g, b] = scope_signal(rgb);
    REC709_LUMA[0] * r + REC709_LUMA[1] * g + REC709_LUMA[2] * b
}

/// The encoded signal a scope reads: each channel clamped to 0–1, NaN as 0.
fn scope_signal(rgb: [f32; 3]) -> [f32; 3] {
    rgb.map(|v| if v.is_nan() { 0. } else { v.clamp(0., 1.) })
}

/// The rendered output's colors by chroma alone, as a Rec. 709 vectorscope shows
/// them: a [`VECTORSCOPE_CELLS`]-square grid over Cb (left to right, -0.5 to 0.5)
/// and Cr (top to bottom, 0.5 to -0.5), each pixel's [`chroma`] shared between
/// the four cells around it by how near it is to each, so the counts don't jump
/// with the grid. Each pixel counts by its weight: 1 for the whole photo
/// ([`Vectorscope::of`]), or how much a mask selects it
/// ([`Vectorscope::weighted`]). The sum of the cells is the sum of the weights.
///
/// It also counts, by hue, the colors that clip: a channel at or beyond the
/// clipping thresholds ([`HIGHLIGHT_CLIP`], [`SHADOW_CLIP`], so out of sRGB's
/// gamut too) while the color is no near-neutral ([`CLIP_CHROMA`]). Their
/// variation is lost in the output: a red petal's texture, a blue sky's
/// gradient.
#[derive(Clone, PartialEq)]
pub struct Vectorscope {
    cells: Box<[f32]>,
    weight: f32,
    clipped: [f32; CLIP_SECTORS],
}
impl std::fmt::Debug for Vectorscope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vectorscope")
            .field("weight", &self.weight)
            .finish_non_exhaustive()
    }
}
impl Vectorscope {
    /// The vectorscope of `pixels`, encoded sRGB.
    pub fn of(pixels: &[[f32; 3]]) -> Self {
        Self::weighted(pixels, std::iter::repeat(1.))
    }
    /// The vectorscope of `pixels`, encoded sRGB, each counted by its weight in
    /// `weights`, in the same order: 0 leaves it out, 1 counts it whole. A weight
    /// beyond 0–1 is clamped and NaN is 0; a pixel without a weight is left out.
    pub fn weighted(pixels: &[[f32; 3]], weights: impl IntoIterator<Item = f32>) -> Self {
        let n = VECTORSCOPE_CELLS;
        let mut cells = vec![0f32; n * n].into_boxed_slice();
        let last = (n - 1) as f32;
        let mut clipped = [0.; CLIP_SECTORS];
        let mut weight = 0.;
        for (p, w) in pixels.iter().zip(weights) {
            let w = if w.is_nan() { 0. } else { w.clamp(0., 1.) };
            if w == 0. {
                continue;
            }
            weight += w;
            let c = chroma(*p);
            if c[0].hypot(c[1]) >= CLIP_CHROMA
                && p.iter().any(|v| *v >= HIGHLIGHT_CLIP || *v <= SHADOW_CLIP)
            {
                let turn =
                    c[1].atan2(c[0]).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
                clipped[((turn * CLIP_SECTORS as f32) as usize).min(CLIP_SECTORS - 1)] += w;
            }
            let (col, row) = Self::position(c);
            // The four cells around it, by their centres; at the edge, its share
            // beyond stays in the edge's cell.
            let (x, y) = ((col - 0.5).clamp(0., last), (row - 0.5).clamp(0., last));
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = (x - x0, y - y0);
            let (x0, y0) = (x0 as usize, y0 as usize);
            let (x1, y1) = ((x0 + 1).min(n - 1), (y0 + 1).min(n - 1));
            cells[y0 * n + x0] += w * (1. - fx) * (1. - fy);
            cells[y0 * n + x1] += w * fx * (1. - fy);
            cells[y1 * n + x0] += w * (1. - fx) * fy;
            cells[y1 * n + x1] += w * fx * fy;
        }
        Self {
            cells,
            weight,
            clipped,
        }
    }
    /// The weight of the clipped colors each hue sector holds
    /// ([`CLIP_SECTORS`]): for the whole photo, how many pixels.
    pub fn clipped(&self) -> &[f32; CLIP_SECTORS] {
        &self.clipped
    }
    /// Where `[Cb, Cr]` falls on the grid, in cells from its top left corner.
    pub fn position([cb, cr]: [f32; 2]) -> (f32, f32) {
        let n = VECTORSCOPE_CELLS as f32;
        ((cb + 0.5) * n, (0.5 - cr) * n)
    }
    /// The cells, row by row from the top, each its share of the weight.
    pub fn cells(&self) -> &[f32] {
        &self.cells
    }
    /// The weight counted: for the whole photo, the number of pixels.
    pub fn weight(&self) -> f32 {
        self.weight
    }
}
impl Rendered {
    /// The vectorscope of these pixels ([`Vectorscope::of`]).
    pub fn vectorscope(&self) -> Vectorscope {
        Vectorscope::of(&self.pixels)
    }
}

/// An HDR master: linear ProPhoto RGB (D50), 1 = graphics white, nothing clipped
/// above white and no channel above [`HdrImage::peak`]. Conversion to absolute
/// luminance (nits) and to a transfer function belongs to the output that writes it.
#[derive(Clone, Debug)]
pub struct HdrImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 3]>,
    /// 2^HDR limit: the brightest any channel may be.
    pub peak: f32,
}

/// Bins per stop in an [`HdrHistogram`]'s section above graphics white.
pub const HDR_BINS_PER_STOP: usize = 32;
/// How many stops above graphics white an [`HdrHistogram`] holds: the largest HDR
/// limit ([`crate::model::hdr::LIMIT_RANGE`]).
pub const HDR_HISTOGRAM_STOPS: usize = 8;
/// How many stops above graphics white an HDR histogram shows, whatever the HDR
/// limit, as Lightroom Classic 15.6's does: light past them piles at its right end
/// and lights its highlight triangle.
pub const HDR_SHOWN_STOPS: f32 = 4.;
const HDR_BINS: usize = HDR_BINS_PER_STOP * HDR_HISTOGRAM_STOPS;
/// The most a channel of graphics white reaches through a primaries conversion's
/// rounding: values up to it count as white, not as light above it.
pub const WHITE_ROUNDING: f32 = 1.001;

/// An HDR master's histogram, as Lightroom divides it: channels at or below graphics
/// white by their sRGB-encoded value, as [`Histogram`] bins the SDR rendition, and
/// channels above it by stops above white. Channels are the master's in linear sRGB
/// primaries, as the HDR preview shows them; negative values count as 0. Nothing in
/// it depends on a display: headroom is applied by whoever draws it
/// ([`HdrHistogram::brightest`]).
#[derive(Clone, Debug, PartialEq)]
pub struct HdrHistogram {
    /// 256 bins per channel from 0 to graphics white, by sRGB-encoded value.
    pub sdr: [[u32; 256]; 3],
    /// [`HDR_BINS_PER_STOP`] bins per stop above graphics white, up to
    /// [`HDR_HISTOGRAM_STOPS`]: bin `i` holds values from 2^(i/32) up to 2^((i+1)/32).
    pub hdr: [[u32; HDR_BINS]; 3],
    /// Per channel, the pixels whose encoded value is at or below [`SHADOW_CLIP`], as
    /// [`Clipped::shadows`].
    pub shadows: [u32; 3],
    /// The master's HDR limit, in stops above graphics white.
    pub limit: f32,
    /// Per channel, the pixels past [`HDR_SHOWN_STOPS`] above white, beyond the
    /// rounding a primaries conversion adds to light at it.
    pub past_shown: [u32; 3],
    /// The brightest channel counted above [`WHITE_ROUNDING`] (linear, 1 = graphics
    /// white); 0 when none is.
    pub brightest: f32,
}
impl HdrHistogram {
    /// The number of pixels counted.
    pub fn total(&self) -> u32 {
        self.sdr[1].iter().sum::<u32>() + self.hdr[1].iter().sum::<u32>()
    }
}

impl HdrImage {
    /// The photo's brightest channel (linear, 1 = graphics white), at most
    /// [`HdrImage::peak`]; 0 of no pixels.
    pub fn brightest(&self) -> f32 {
        use rayon::prelude::*;
        self.pixels
            .par_iter()
            .map(|p| p.iter().fold(0., |a: f32, v| a.max(*v)))
            .reduce(|| 0., f32::max)
    }
    /// The master's histogram ([`HdrHistogram`]).
    pub fn histogram(&self) -> HdrHistogram {
        let to_srgb = crate::color::hdr_output::HdrGamut::Rec709.prophoto_to_rgb();
        let mut h = HdrHistogram {
            sdr: [[0; 256]; 3],
            hdr: [[0; HDR_BINS]; 3],
            shadows: [0; 3],
            limit: self.peak.log2(),
            past_shown: [0; 3],
            brightest: 0.,
        };
        let past_shown = HDR_SHOWN_STOPS.exp2() * WHITE_ROUNDING;
        for p in &self.pixels {
            for (c, v) in crate::color::mul(to_srgb, *p).into_iter().enumerate() {
                let v = if v.is_finite() { v.max(0.) } else { 0. };
                // Graphics white converts to sRGB primaries a rounding above 1; it
                // stays white.
                if v <= WHITE_ROUNDING {
                    let encoded = crate::color::srgb_encode(v.min(1.));
                    h.sdr[c][(encoded * 255.) as usize] += 1;
                    h.shadows[c] += (encoded <= SHADOW_CLIP) as u32;
                } else {
                    let bin = (v.log2() * HDR_BINS_PER_STOP as f32) as usize;
                    h.hdr[c][bin.min(HDR_BINS - 1)] += 1;
                    h.past_shown[c] += (v > past_shown) as u32;
                    h.brightest = h.brightest.max(v);
                }
            }
        }
        h
    }
}

/// The color space a [`Measurement`] evaluates rendered pixels in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeasureSpace {
    /// Encoded sRGB (D65, sRGB transfer curve).
    #[default]
    Srgb,
    /// Melissa RGB: ProPhoto primaries (D50) with the sRGB transfer curve, as
    /// Lightroom's Develop histogram and RGB readout judge the photo.
    Melissa,
    /// Encoded Adobe RGB (1998).
    AdobeRgb,
    /// Encoded ProPhoto RGB (ROMM RGB).
    Prophoto,
}
impl MeasureSpace {
    /// The [`crate::color::OutputSpace`] the renderer produces pixels in before
    /// any final conversion for this measurement space.
    pub fn render_space(self) -> crate::color::OutputSpace {
        match self {
            Self::Srgb => crate::color::OutputSpace::Srgb,
            Self::AdobeRgb => crate::color::OutputSpace::AdobeRgb,
            Self::Prophoto | Self::Melissa => crate::color::OutputSpace::ProPhoto,
        }
    }
    /// Converts one finite pixel encoded in [`Self::render_space`] into this
    /// measurement space.
    fn convert(self, pixel: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Melissa => crate::color::melissa(pixel),
            Self::Srgb | Self::AdobeRgb | Self::Prophoto => pixel,
        }
    }
    /// Relative luminance weights of this space's primaries applied to encoded
    /// channel values (0–1).
    pub fn luma(self, pixel: [f32; 3]) -> f32 {
        let clamped = pixel.map(|v| v.clamp(0., 1.));
        self.render_space().luminance(clamped).clamp(0., 1.)
    }
}

/// Whether a [`Measurement`] was computed at full cropped resolution or from a
/// reduced preview render.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasureSource {
    /// Downscaled to fit within a preview edge, or rendered from an offline
    /// reduced editable preview.
    Preview,
    /// Rendered at the full cropped resolution of the decoded photo.
    Full,
}

/// A normalized rectangle on the cropped photo (`[0, 1]` across and down).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeasureRect {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Parameters controlling an in-memory tone and color measurement.
#[derive(Clone, Debug, PartialEq)]
pub struct MeasureOptions {
    pub max_edge: u32,
    pub full: bool,
    pub space: MeasureSpace,
    pub histogram: bool,
    pub regions: Vec<MeasureRect>,
}

/// Whole-photo or region clipping percentages (0–100) evaluated in the
/// requested [`MeasureSpace`] at [`SHADOW_CLIP`] (`0.001`) and
/// [`HIGHLIGHT_CLIP`] (`0.999`). Use [`MeasureSpace::Melissa`] to match
/// Develop's SDR histogram and clipping overlay (which judge ProPhoto primaries
/// in Melissa RGB rather than sRGB gamut clipping).
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClippingStats {
    /// Share of valid pixels where all three channels are at or below
    /// [`SHADOW_CLIP`].
    pub shadows_percent: f64,
    /// Share of valid pixels where any channel is at or above
    /// [`HIGHLIGHT_CLIP`].
    pub highlights_percent: f64,
    /// Per-channel `[R, G, B]` shadow clipping percentages (0–100).
    pub shadows_channels_percent: [f64; 3],
    /// Per-channel `[R, G, B]` highlight clipping percentages (0–100).
    pub highlights_channels_percent: [f64; 3],
}

/// 256-bin luminance and per-channel histograms of the whole cropped photo.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MeasureHistogram {
    pub luminance: Vec<u32>,
    pub red: Vec<u32>,
    pub green: Vec<u32>,
    pub blue: Vec<u32>,
}

/// Measured tone and color statistics for one normalized rectangle.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RegionMeasurement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Number of valid (finite) rendered pixels sampled in this rectangle.
    pub pixels: u64,
    /// Mean `[R, G, B]` in 0–1 of the stated color space; `None` when no valid
    /// pixels fell inside the rectangle.
    pub mean: Option<[f64; 3]>,
    /// Median `[R, G, B]` in 0–1 of the stated color space; `None` when no
    /// valid pixels fell inside the rectangle.
    pub median: Option<[f64; 3]>,
    /// Mean `[R, G, B]` scaled to 0–255; `None` when no valid pixels fell
    /// inside.
    pub mean_255: Option<[f64; 3]>,
    /// Median `[R, G, B]` scaled to 0–255; `None` when no valid pixels fell
    /// inside.
    pub median_255: Option<[f64; 3]>,
    /// Mean luminance in 0–1; `None` when no valid pixels fell inside.
    pub luma_mean: Option<f64>,
    /// Median luminance in 0–1; `None` when no valid pixels fell inside.
    pub luma_median: Option<f64>,
    pub clipping: ClippingStats,
}

/// Tone and color measurements of a rendered edit.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Measurement {
    pub color_space: MeasureSpace,
    pub source: MeasureSource,
    pub width: u32,
    pub height: u32,
    pub full_width: u32,
    pub full_height: u32,
    pub valid_pixels: u64,
    pub clipping: ClippingStats,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub histogram: Option<MeasureHistogram>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<RegionMeasurement>,
}

/// Accumulates clipping counts for a sequence of finite pixels in a
/// [`MeasureSpace`].
#[derive(Default)]
struct ClipCounts {
    valid: u64,
    shadows_all: u64,
    highlights_any: u64,
    shadows_ch: [u64; 3],
    highlights_ch: [u64; 3],
}
impl ClipCounts {
    fn add(&mut self, pixel: [f32; 3]) {
        self.valid += 1;
        let mut all_shadow = true;
        let mut any_highlight = false;
        for (c, v) in pixel.into_iter().enumerate() {
            let shadow = ClipSide::Shadows.clips(v);
            let highlight = ClipSide::Highlights.clips(v);
            self.shadows_ch[c] += u64::from(shadow);
            self.highlights_ch[c] += u64::from(highlight);
            all_shadow &= shadow;
            any_highlight |= highlight;
        }
        self.shadows_all += u64::from(all_shadow);
        self.highlights_any += u64::from(any_highlight);
    }
    fn finish(self) -> ClippingStats {
        if self.valid == 0 {
            return ClippingStats::default();
        }
        let pct = |n: u64| n as f64 * 100. / self.valid as f64;
        ClippingStats {
            shadows_percent: pct(self.shadows_all),
            highlights_percent: pct(self.highlights_any),
            shadows_channels_percent: self.shadows_ch.map(pct),
            highlights_channels_percent: self.highlights_ch.map(pct),
        }
    }
}

/// Exact median of a non-empty slice of finite values in linear time.
fn exact_median(values: &mut [f32]) -> f64 {
    let n = values.len();
    let mid = n / 2;
    let (_, &mut hi, _) = values.select_nth_unstable_by(mid, f32::total_cmp);
    if n % 2 == 1 {
        f64::from(hi)
    } else {
        let (_, &mut lo, _) = values[..mid].select_nth_unstable_by(mid - 1, f32::total_cmp);
        (f64::from(lo) + f64::from(hi)) * 0.5
    }
}

/// Median of `total` samples binned across 65,536 uniform `u16` bins in `[0, 1]`,
/// used for large regions so memory stays bounded regardless of image size.
fn histogram16_median(bins: &[u32], total: u64) -> f64 {
    let nth = |target: u64| -> f64 {
        let mut seen = 0u64;
        for (i, &count) in bins.iter().enumerate() {
            seen += u64::from(count);
            if seen > target {
                return i as f64 / 65535.;
            }
        }
        1.
    };
    let mid = total / 2;
    if total % 2 == 1 {
        nth(mid)
    } else {
        (nth(mid - 1) + nth(mid)) * 0.5
    }
}

/// Measures tone and color statistics over `pixels` (`width` × `height`,
/// encoded in `space.render_space()`). Clipping, histograms and regions are all
/// evaluated in `space` (use [`MeasureSpace::Melissa`] to match Develop's SDR
/// histogram and clipping overlay). Non-finite pixels (such as corners outside
/// a rotated photo) are excluded from counts, histograms and regions.
#[allow(clippy::too_many_arguments)]
pub fn measure_rendered(
    width: u32,
    height: u32,
    pixels: &[[f32; 3]],
    full_size: (u32, u32),
    source: MeasureSource,
    space: MeasureSpace,
    include_histogram: bool,
    regions: &[MeasureRect],
) -> Measurement {
    let expected = (width as usize).saturating_mul(height as usize);
    let pixels = &pixels[..pixels.len().min(expected)];
    let mut whole_clips = ClipCounts::default();
    let mut luma_bins = include_histogram.then(|| vec![0u32; 256]);
    let mut rgb_bins =
        include_histogram.then(|| [vec![0u32; 256], vec![0u32; 256], vec![0u32; 256]]);

    for &raw in pixels {
        if !raw.iter().all(|v| v.is_finite()) {
            continue;
        }
        let p = space.convert(raw);
        whole_clips.add(p);
        if let (Some(l_bins), Some(c_bins)) = (luma_bins.as_mut(), rgb_bins.as_mut()) {
            let bin = |v: f32| ((v.clamp(0., 1.) * 255.) as usize).min(255);
            l_bins[bin(space.luma(p))] += 1;
            for c in 0..3 {
                c_bins[c][bin(p[c])] += 1;
            }
        }
    }

    let valid_pixels = whole_clips.valid;
    let clipping = whole_clips.finish();
    let histogram = match (luma_bins, rgb_bins) {
        (Some(luminance), Some([red, green, blue])) => Some(MeasureHistogram {
            luminance,
            red,
            green,
            blue,
        }),
        _ => None,
    };

    // Above this pixel count, compute region medians from fixed-size 16-bit
    // histograms (~1 MiB constant memory) rather than copying all samples.
    const EXACT_MEDIAN_LIMIT: u64 = 65_536;
    let measured_regions = regions
        .iter()
        .map(|rect| {
            if width == 0 || height == 0 || pixels.len() < expected {
                return RegionMeasurement {
                    label: rect.label.clone(),
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    pixels: 0,
                    mean: None,
                    median: None,
                    mean_255: None,
                    median_255: None,
                    luma_mean: None,
                    luma_median: None,
                    clipping: ClippingStats::default(),
                };
            }
            let x0 = ((rect.x * f64::from(width) + 1e-9).floor().max(0.) as u32).min(width - 1);
            let x1 = (((rect.x + rect.width) * f64::from(width) - 1e-9).ceil() as u32)
                .clamp(x0 + 1, width);
            let y0 = ((rect.y * f64::from(height) + 1e-9).floor().max(0.) as u32).min(height - 1);
            let y1 = (((rect.y + rect.height) * f64::from(height) - 1e-9).ceil() as u32)
                .clamp(y0 + 1, height);

            let area = u64::from(x1 - x0) * u64::from(y1 - y0);
            let use_exact = area <= EXACT_MEDIAN_LIMIT;
            let mut sum = [0f64; 3];
            let mut luma_sum = 0f64;
            let mut clips = ClipCounts::default();

            let (mut exact_ch, mut exact_luma) = if use_exact {
                let cap = area as usize;
                (
                    Some([
                        Vec::with_capacity(cap),
                        Vec::with_capacity(cap),
                        Vec::with_capacity(cap),
                    ]),
                    Some(Vec::with_capacity(cap)),
                )
            } else {
                (None, None)
            };
            let (mut hist_ch, mut hist_luma) = if !use_exact {
                (
                    Some([vec![0u32; 65536], vec![0u32; 65536], vec![0u32; 65536]]),
                    Some(vec![0u32; 65536]),
                )
            } else {
                (None, None)
            };

            let w = width as usize;
            for row in y0 as usize..y1 as usize {
                let row_start = row * w;
                for col in x0 as usize..x1 as usize {
                    let raw = pixels[row_start + col];
                    if !raw.iter().all(|v| v.is_finite()) {
                        continue;
                    }
                    let p = space.convert(raw);
                    clips.add(p);
                    let clamped = p.map(|v| v.clamp(0., 1.));
                    let l = space.luma(clamped);
                    for c in 0..3 {
                        sum[c] += f64::from(clamped[c]);
                    }
                    luma_sum += f64::from(l);
                    if let (Some(ch), Some(lu)) = (exact_ch.as_mut(), exact_luma.as_mut()) {
                        for c in 0..3 {
                            ch[c].push(clamped[c]);
                        }
                        lu.push(l);
                    } else if let (Some(ch), Some(lu)) = (hist_ch.as_mut(), hist_luma.as_mut()) {
                        for c in 0..3 {
                            ch[c][unit_to_u16(clamped[c]) as usize] += 1;
                        }
                        lu[unit_to_u16(l) as usize] += 1;
                    }
                }
            }

            let count = clips.valid;
            let region_clipping = clips.finish();
            if count == 0 {
                return RegionMeasurement {
                    label: rect.label.clone(),
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    pixels: 0,
                    mean: None,
                    median: None,
                    mean_255: None,
                    median_255: None,
                    luma_mean: None,
                    luma_median: None,
                    clipping: region_clipping,
                };
            }
            let mean = sum.map(|s| s / count as f64);
            let luma_mean = luma_sum / count as f64;
            let (median, luma_median) = if let (Some(mut ch), Some(mut lu)) = (exact_ch, exact_luma)
            {
                (
                    [
                        exact_median(&mut ch[0]),
                        exact_median(&mut ch[1]),
                        exact_median(&mut ch[2]),
                    ],
                    exact_median(&mut lu),
                )
            } else {
                let ch = hist_ch.expect("histogram allocated for large region");
                let lu = hist_luma.expect("luma histogram allocated for large region");
                (
                    [
                        histogram16_median(&ch[0], count),
                        histogram16_median(&ch[1], count),
                        histogram16_median(&ch[2], count),
                    ],
                    histogram16_median(&lu, count),
                )
            };
            RegionMeasurement {
                label: rect.label.clone(),
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                pixels: count,
                mean: Some(mean),
                median: Some(median),
                mean_255: Some(mean.map(|v| v * 255.)),
                median_255: Some(median.map(|v| v * 255.)),
                luma_mean: Some(luma_mean),
                luma_median: Some(luma_median),
                clipping: region_clipping,
            }
        })
        .collect();

    Measurement {
        color_space: space,
        source,
        width,
        height,
        full_width: full_size.0,
        full_height: full_size.1,
        valid_pixels,
        clipping,
        histogram,
        regions: measured_regions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clipping warning's colors for light above white are Lightroom Classic
    /// 15.6's, measured on screen and converted to sRGB: yellow where the display's
    /// headroom shows it, red beyond.
    #[test]
    fn hdr_light_colors_are_lightrooms() {
        assert_eq!(HdrLight::WITHIN_COLOR, [254, 188, 0]);
        assert_eq!(HdrLight::BEYOND_COLOR, [255, 1, 2]);
    }

    /// Visualize HDR's colors are Lightroom Classic 15.6's overlay colors, measured on
    /// screen and converted to sRGB: green up to one stop above white, blue-violet up to
    /// two, yellow up to three, light blue beyond.
    #[test]
    fn hdr_stop_colors_are_lightrooms() {
        assert_eq!(
            HDR_STOP_COLORS,
            [
                [131, 165, 107],
                [121, 135, 238],
                [248, 236, 120],
                [188, 238, 252],
            ]
        );
    }

    /// Melissa RGB is ProPhoto's primaries with the sRGB curve: ROMM's black, mid
    /// grey and white land on sRGB's, and a channel clips at the warnings' values.
    #[test]
    fn a_melissa_channel_clips_at_the_warnings_values() {
        use crate::color::{OutputSpace, melissa, srgb_decode};
        let romm = |v: f32| OutputSpace::ProPhoto.encode(srgb_decode(v));
        let m = melissa([romm(0.), romm(0.5), romm(1.)]);
        for (got, want) in m.iter().zip([0., 0.5, 1.]) {
            assert!((got - want).abs() < 1e-5, "{m:?}");
        }
        assert!(ClipSide::Highlights.clips(HIGHLIGHT_CLIP));
        assert!(!ClipSide::Highlights.clips(0.995));
        assert!(ClipSide::Shadows.clips(SHADOW_CLIP));
        assert!(!ClipSide::Shadows.clips(0.004));
    }

    /// A ROMM channel clips at the cutoff and not one float short of it, and on
    /// either side of it agrees with its Melissa value judged by [`ClipSide::clips`].
    #[test]
    fn a_romm_channel_clips_at_its_cutoff() {
        use crate::color::melissa;
        for side in ClipSide::BOTH {
            let cutoff = side.romm_cutoff();
            // One float toward unclipped: down from a highlight, up from a shadow.
            let short = match side {
                ClipSide::Highlights => f32::from_bits(cutoff.to_bits() - 1),
                ClipSide::Shadows => f32::from_bits(cutoff.to_bits() + 1),
            };
            assert!(side.clips_romm(cutoff, cutoff), "{side:?}");
            assert!(!side.clips_romm(short, cutoff), "{side:?}");
            let away = |step: f32| match side {
                ClipSide::Highlights => cutoff * (1. + step),
                ClipSide::Shadows => cutoff * (1. - step),
            };
            for v in [away(1e-4), away(-1e-4)] {
                assert_eq!(
                    side.clips_romm(v, cutoff),
                    side.clips(melissa([v; 3])[0]),
                    "{side:?} {v}"
                );
            }
        }
    }

    /// The photo is judged in Melissa RGB, from its ProPhoto render, as the threshold
    /// view judges it: a saturated green beyond sRGB, which sRGB crushes in red, clips
    /// nowhere, while a red blown past ProPhoto's red clips there. A pixel outside
    /// the photo (NaN) is neither counted nor painted.
    #[test]
    fn the_photo_is_judged_in_melissa_rgb() {
        use crate::color::OutputSpace;
        let romm = |linear_srgb| OutputSpace::ProPhoto.from_srgb_linear(linear_srgb);
        let judged = Judged::of(&[
            romm([-0.05, 0.4, 0.05]),
            romm([2., 0.1, 0.05]),
            romm([0.; 3]),
            [f32::NAN; 3],
        ]);
        let h = *judged.histogram;
        assert_eq!(h.total(), 3, "the pixel outside the photo is left out");
        assert_eq!(h.clipped.highlights, [1, 0, 0]);
        assert_eq!(h.clipped.shadows, [1, 1, 1], "black alone");
        assert_eq!(h.bins[0][0], 1, "the green's red is binned in Melissa");
        let mut rgb = vec![128; 12];
        ClipOverlay {
            shadows: true,
            highlights: true,
        }
        .paint(&mut rgb, &judged);
        assert_eq!(rgb[..3], [128; 3], "the green");
        assert_eq!(rgb[3..6], ClipOverlay::HIGHLIGHT_COLOR);
        assert_eq!(rgb[6..9], ClipOverlay::SHADOW_COLOR);
        assert_eq!(rgb[9..], [128; 3], "outside the photo");
    }

    /// Judging the ROMM values against thresholds and bin edges re-encoded as ROMM
    /// counts as converting every channel to Melissa RGB does: the clipped counts
    /// exactly, the bins but for the few values within 1/65535 of an edge.
    #[test]
    fn judging_romm_values_counts_as_their_melissa_values() {
        let romm: Vec<[f32; 3]> = (0..=4000)
            .map(|i| {
                let v = i as f32 / 4000.;
                [v, v * v, 1. - v]
            })
            .collect();
        let mut melissa = Histogram::EMPTY;
        for p in &romm {
            melissa.add(crate::color::melissa(*p));
        }
        let judged = *Judged::of(&romm).histogram;
        assert_eq!(judged.clipped, melissa.clipped);
        for (a, b) in judged.bins.iter().zip(&melissa.bins) {
            let moved: u32 = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).sum();
            // Each value in another bin counts twice: out of one, into the other.
            assert!(moved <= 10, "{moved} counts in another bin");
        }
    }

    fn rendered(pixels: &[[f32; 3]]) -> Rendered {
        Rendered {
            width: pixels.len() as u32,
            height: 1,
            pixels: pixels.to_vec(),
        }
    }

    #[test]
    fn clipping_is_counted_per_channel_at_the_rendered_thresholds() {
        let h = rendered(&[
            // Red clips; 0.998 lands in the top bins but does not clip.
            [1.0, 0.998, 0.5],
            // Beyond the range still clips, at both ends.
            [1.3, -0.2, 0.0],
            // Just above the shadow threshold and below the highlight one.
            [0.0015, 0.9985, 0.0005],
        ])
        .histogram();
        assert_eq!(h.clipped.highlights, [2, 0, 0]);
        assert_eq!(h.clipped.shadows, [0, 1, 2]);
        assert_eq!(h.total(), 3);
        assert_eq!(h.bins[1][254], 2);
    }

    #[test]
    fn each_clipping_overlay_paints_only_its_own_end() {
        use crate::color::{OutputSpace, srgb_decode};
        // Melissa values, as the ProPhoto render encodes them.
        let pixels = [[1.0, 0.2, 0.2], [0.0, 0.0, 0.0], [0.0, 0.5, 0.0]];
        let out = rendered(&pixels);
        let judged =
            Judged::of(&pixels.map(|p| p.map(|v| OutputSpace::ProPhoto.encode(srgb_decode(v)))));
        let painted = |overlay: ClipOverlay| {
            let mut rgb = out.rgb8();
            overlay.paint(&mut rgb, &judged);
            rgb
        };
        let plain = out.rgb8();
        assert_eq!(painted(ClipOverlay::NONE), plain);
        let highlights = painted(ClipOverlay {
            highlights: true,
            ..ClipOverlay::NONE
        });
        assert_eq!(highlights[..3], ClipOverlay::HIGHLIGHT_COLOR);
        assert_eq!(highlights[3..], plain[3..]);
        let shadows = painted(ClipOverlay {
            shadows: true,
            ..ClipOverlay::NONE
        });
        assert_eq!(shadows[..3], plain[..3]);
        // Only where all three channels are black.
        assert_eq!(shadows[3..6], ClipOverlay::SHADOW_COLOR);
        assert_eq!(shadows[6..], plain[6..]);
        assert_eq!(
            ClipOverlay {
                shadows: true,
                highlights: true
            }
            .shader_flags(),
            3
        );
    }

    /// Below white the master is binned as the SDR histogram bins its rendition; above
    /// it by stops, so a display's headroom picks out what it can't show.
    #[test]
    fn an_hdr_histogram_bins_light_above_white_in_stops() {
        let master = HdrImage {
            width: 5,
            height: 1,
            // White, 1 and 2.5 stops above it, the limit's top, and black.
            pixels: vec![[1.; 3], [2.; 3], [2f32.powf(2.5); 3], [15.99; 3], [0.; 3]],
            peak: 16.,
        };
        let h = master.histogram();
        assert_eq!(h.total(), 5);
        assert!((h.limit - 4.).abs() < 1e-6);
        // Neutrals stay neutral in sRGB primaries, to rounding.
        for c in 0..3 {
            assert_eq!(h.sdr[c][255] + h.sdr[c][254], 1, "white, channel {c}");
            assert_eq!(h.sdr[c][0], 1);
            assert_eq!(h.shadows[c], 1);
            assert_eq!(h.hdr[c].iter().sum::<u32>(), 3);
        }
        // Nothing past the four stops shown, the top at the limit included; the
        // brightest channel is the one at the limit.
        assert_eq!(h.past_shown, [0; 3]);
        assert!((h.brightest - 15.99).abs() < 0.05, "{}", h.brightest);
        let past = HdrImage {
            width: 2,
            height: 1,
            pixels: vec![[16.; 3], [16.5, 0.5, 0.5]],
            peak: 256.,
        }
        .histogram();
        // A neutral channel at four stops is no further, through the rounding.
        assert_eq!(past.past_shown, [1, 0, 0]);
        let dim = HdrImage {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
            peak: 16.,
        }
        .histogram();
        assert_eq!(dim.brightest, 0., "none above white");
        // Light beyond the bins' 8 stops lands in the last; a pixel that isn't a
        // number counts as black.
        let bright = HdrImage {
            width: 2,
            height: 1,
            pixels: vec![[1e6; 3], [f32::NAN, 0., -2.]],
            peak: 256.,
        }
        .histogram();
        assert_eq!(bright.total(), 2);
        assert_eq!(bright.hdr.map(|c| c[HDR_BINS - 1]), [1; 3]);
        assert_eq!(bright.sdr.map(|c| c[0]), [1; 3]);
    }

    /// Neutrals sit at the centre, the primaries and secondaries where a Rec. 709
    /// vectorscope puts them, each pixel's weight spread over the cells around it.
    #[test]
    fn a_vectorscope_plots_rec709_chroma() {
        let angle = |rgb: [f32; 3]| {
            let [cb, cr] = chroma(rgb);
            cr.atan2(cb).to_degrees().rem_euclid(360.)
        };
        for gray in [0., 0.18, 0.5, 1.] {
            let [cb, cr] = chroma([gray; 3]);
            assert!(cb.abs() < 1e-6 && cr.abs() < 1e-6, "{gray}");
        }
        for (rgb, degrees) in [
            ([1., 0., 0.], 102.9),
            ([1., 1., 0.], 174.8),
            ([0., 1., 0.], 229.7),
            ([0., 1., 1.], 282.9),
            ([0., 0., 1.], 354.8),
            ([1., 0., 1.], 49.7),
        ] {
            assert!(
                (angle(rgb) - degrees).abs() < 0.1,
                "{rgb:?}: {}",
                angle(rgb)
            );
        }
        // Full blue and red reach the edges of the scale.
        assert!((chroma([0., 0., 1.])[0] - 0.5).abs() < 1e-6);
        assert!((chroma([1., 0., 0.])[1] - 0.5).abs() < 1e-6);
        // Beyond the range clamps; NaN reads as black.
        assert_eq!(chroma([1.4, -0.2, 0.]), chroma([1., 0., 0.]));
        assert_eq!(chroma([f32::NAN, 0., 0.]), [0., 0.]);

        let scope = rendered(&[[0.5; 3], [0.5; 3], [1., 0., 0.], [0., 0., 1.]]).vectorscope();
        assert_eq!(scope.weight(), 4.);
        let sum: f32 = scope.cells().iter().sum();
        assert!((sum - 4.).abs() < 1e-4, "{sum}");
        // The neutrals' weight sits on the four cells around the centre.
        let n = VECTORSCOPE_CELLS;
        let centre: f32 = [
            (n / 2 - 1, n / 2 - 1),
            (n / 2 - 1, n / 2),
            (n / 2, n / 2 - 1),
            (n / 2, n / 2),
        ]
        .iter()
        .map(|(r, c)| scope.cells()[r * n + c])
        .sum();
        assert!((centre - 2.).abs() < 1e-4, "{centre}");
        // Blue lands at the right edge, a little below the middle.
        let (col, row) = Vectorscope::position(chroma([0., 0., 1.]));
        assert!(col >= n as f32 - 1e-3 && row > n as f32 / 2.);
        let right: f32 = (0..n).map(|r| scope.cells()[r * n + n - 1]).sum();
        assert!((right - 1.).abs() < 1e-4, "{right}");
    }

    /// Clipped colors are counted by hue; clipped whites and blacks, colors short
    /// of the thresholds, and NaN are not.
    #[test]
    fn a_vectorscope_counts_clipped_colors_by_hue() {
        let scope = rendered(&[
            // Full red, and a red beyond sRGB's gamut: both in red's sector, 103°.
            [1., 0., 0.],
            [1.2, -0.1, 0.05],
            // A saturated blue short of the thresholds.
            [0.1, 0.2, 0.9],
            // Clipped white and black, and a near-white clipping in one channel.
            [1.; 3],
            [0.; 3],
            [1., 0.99, 0.99],
            [f32::NAN, 0.5, 0.5],
        ])
        .vectorscope();
        let red = (102.9 / 360. * CLIP_SECTORS as f32) as usize;
        assert_eq!(scope.clipped()[red], 2.);
        assert_eq!(scope.clipped().iter().sum::<f32>(), 2.);
    }

    /// A weighted scope, a mask's, counts each pixel by its weight: in its cells,
    /// its total and its clipped colors. A pixel the mask leaves out counts for
    /// nothing, a weight beyond 0–1 is clamped and NaN is 0; with every weight 1
    /// it is the whole photo's.
    #[test]
    fn a_weighted_vectorscope_counts_each_pixel_by_its_weight() {
        let pixels = [[1., 0., 0.], [0., 0., 1.], [0.5; 3], [0.2, 0.6, 0.2]];
        let scope = Vectorscope::weighted(&pixels, [1., 0., 0.25, f32::NAN]);
        assert!((scope.weight() - 1.25).abs() < 1e-6, "{}", scope.weight());
        let sum: f32 = scope.cells().iter().sum();
        assert!((sum - 1.25).abs() < 1e-4, "{sum}");
        // Blue, at the right edge, is left out; red clips, blue would have.
        let n = VECTORSCOPE_CELLS;
        let right: f32 = (0..n).map(|r| scope.cells()[r * n + n - 1]).sum();
        assert_eq!(right, 0.);
        assert_eq!(scope.clipped().iter().sum::<f32>(), 1.);
        let clamped = Vectorscope::weighted(&pixels, [2., -1., 0.25, 0.]);
        assert_eq!(clamped, scope);
        assert_eq!(
            Vectorscope::weighted(&pixels, [1.; 4]),
            Vectorscope::of(&pixels)
        );
    }

    #[test]
    fn measure_rendered_reports_clipping_histogram_and_region_stats() {
        // 4 × 2 image:
        // top row: black (all-ch shadow), red-clip, mid-gray, NaN corner
        // bottom row: pure white (all-ch highlight), 3 shirt pixels with a slight blue cast
        let pixels = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.2, 0.2],
            [0.5, 0.5, 0.5],
            [f32::NAN; 3],
            [1.0, 1.0, 1.0],
            [0.80, 0.82, 0.86],
            [0.82, 0.84, 0.88],
            [0.88, 0.90, 0.94],
        ];
        let regions = vec![
            MeasureRect {
                label: Some("shirt".into()),
                x: 0.25,
                y: 0.5,
                width: 0.75,
                height: 0.5,
            },
            MeasureRect {
                label: Some("nan_corner".into()),
                x: 0.75,
                y: 0.0,
                width: 0.25,
                height: 0.5,
            },
        ];
        let m = measure_rendered(
            4,
            2,
            &pixels,
            (8, 4),
            MeasureSource::Preview,
            MeasureSpace::Srgb,
            true,
            &regions,
        );
        assert_eq!(m.valid_pixels, 7);
        assert_eq!(m.source, MeasureSource::Preview);
        assert_eq!(
            (m.width, m.height, m.full_width, m.full_height),
            (4, 2, 8, 4)
        );
        // 1/7 all-channel shadows, 2/7 any-channel highlights.
        assert!((m.clipping.shadows_percent - 100. / 7.).abs() < 1e-6);
        assert!((m.clipping.highlights_percent - 200. / 7.).abs() < 1e-6);
        assert!((m.clipping.highlights_channels_percent[0] - 200. / 7.).abs() < 1e-6);
        assert!((m.clipping.highlights_channels_percent[1] - 100. / 7.).abs() < 1e-6);

        let hist = m.histogram.as_ref().expect("histogram requested");
        assert_eq!(hist.luminance.len(), 256);
        assert_eq!(hist.luminance.iter().sum::<u32>(), 7);
        assert_eq!(hist.red.iter().sum::<u32>(), 7);
        assert_eq!(hist.green.iter().sum::<u32>(), 7);
        assert_eq!(hist.blue.iter().sum::<u32>(), 7);

        let shirt = &m.regions[0];
        assert_eq!(shirt.label.as_deref(), Some("shirt"));
        assert_eq!(shirt.pixels, 3);
        let mean = shirt.mean.unwrap();
        let median = shirt.median.unwrap();
        assert!((mean[0] - (0.80 + 0.82 + 0.88) / 3.).abs() < 1e-5);
        assert!((median[0] - 0.82).abs() < 1e-5);
        assert!((median[2] - 0.88).abs() < 1e-5);
        assert!((shirt.median_255.unwrap()[2] - 0.88 * 255.).abs() < 1e-3);

        let corner = &m.regions[1];
        assert_eq!(corner.pixels, 0);
        assert_eq!(corner.mean, None);
        assert_eq!(corner.median, None);
    }

    #[test]
    fn measure_rendered_converts_melissa_and_handles_large_regions_via_16bit_histogram() {
        use crate::color::{OutputSpace, srgb_decode};
        // Encode a known Melissa neutral (0.5) as ROMM ProPhoto.
        let romm_mid = OutputSpace::ProPhoto.encode(srgb_decode(0.5));
        let pixels = vec![[romm_mid; 3]; 300 * 300]; // 90,000 > EXACT_MEDIAN_LIMIT
        let rect = MeasureRect {
            label: None,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        let m = measure_rendered(
            300,
            300,
            &pixels,
            (300, 300),
            MeasureSource::Full,
            MeasureSpace::Melissa,
            false,
            &[rect],
        );
        assert_eq!(m.source, MeasureSource::Full);
        assert!(m.histogram.is_none());
        let r = &m.regions[0];
        assert_eq!(r.pixels, 90_000);
        for c in 0..3 {
            assert!((r.mean.unwrap()[c] - 0.5).abs() < 1e-4);
            assert!((r.median.unwrap()[c] - 0.5).abs() < 1e-4);
        }
    }
}
