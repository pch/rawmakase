//! A mask's adjustment as per-pixel changes to the normal pipeline. Each pixel gets
//! the weighted sum of its masks' slider values (a [`LocalDelta`]), and the pipeline
//! applies it where the matching global control acts:
//!
//! - Temp and Tint scale the camera channels before white balance, by the white
//!   balance change of a ±50 mired / ±50 tint shift at ±100.
//! - Exposure scales linear light with the global Exposure; Color tints it.
//! - Whites runs its separate curve in the scene tone stage; Blacks runs its per-channel
//!   ProPhoto affine curve later in the color stage (`blacks_sdr` / `blacks_hdr`), after
//!   the profile tone curve, global curves, Color Mixer, B&W gray conversion and local
//!   Hue/Saturation, and before global Color Grading and per-mask Point Curves / Color Grading.
//! - Highlights, Shadows and Dehaze add to the global sliders in the scene tone stage,
//!   Shadows and Highlights through Camera Raw's mask curve ([`mask_tone`]); Contrast
//!   runs the global curve after the profile, at the pixel's slider values.
//! - Texture and Clarity scale the local-contrast detail of the camera image.
//! - Hue and Saturation rotate and scale Oklab chroma after the color mixer.
//! - Point Color swatches run after the photo's own, mask by mask
//!   ([`MaskWeights::apply_point_colors`](super::eval::MaskWeights::apply_point_colors)).
//! - Sharpness and Noise change the finishing sharpening and noise reduction, and Grain
//!   the Amount of the photo's grain.
use crate::color::curve::{CurveLut, ToneCurve};
use crate::color::hdr_curve::HdrPointCurve;
use crate::model::masks::{LOCAL_TINT_UNITS, LocalAdjust, LocalCurves, warmest_local_reciprocal};
use crate::{camera_data::Metadata, model::recipe::Recipe};

/// Precomputed 4097-sample 1D LUTs for a mask's point curves scaled by its
/// `CorrectionAmount`, plus its HDR point-curve extensions and clamped Refine
/// Saturation (`0..=1`).
#[derive(Clone, Debug)]
pub(crate) struct LocalCurveLut {
    pub(crate) master: Option<CurveLut>,
    pub(crate) channels: [Option<CurveLut>; 3],
    pub(crate) hdr_master: Option<HdrPointCurve>,
    pub(crate) hdr_channels: [Option<HdrPointCurve>; 3],
    pub(crate) amount: f32,
    pub(crate) refine: f32,
}

impl LocalCurveLut {
    /// Builds scaled curve LUTs for `curves` at mask `amount` (`0..=2`), or
    /// `None` when all four curves are identity or `amount <= 0`.
    pub(crate) fn from_curves(curves: &LocalCurves, amount: f32) -> Option<Self> {
        if amount <= 0. || curves.is_identity() {
            return None;
        }
        let a = amount.clamp(0., 2.);
        if a > 1. + 1e-6 {
            // Above Amount 100%, Camera Raw resamples g(f(x)) onto a 16-knot [0, 255]
            // natural spline (or 2-point line when anchored at black) and drives both
            // SDR and HDR above-white extension from that refitted curve.
            let scale_hdr = |c: &ToneCurve| -> Option<HdrPointCurve> {
                if crate::color::hdr_curve::renders_identity(c) {
                    return None;
                }
                let scaled = c.scale_for_mask(a);
                (!crate::color::hdr_curve::renders_identity(&scaled))
                    .then(|| HdrPointCurve::new(&scaled))
            };
            let master = (!curves.master.is_identity()).then(|| scale_curve_lut(&curves.master, a));
            let channels = curves
                .channels
                .each_ref()
                .map(|c| (!c.is_identity()).then(|| scale_curve_lut(c, a)));
            let hdr_master = scale_hdr(&curves.master);
            let hdr_channels = curves.channels.each_ref().map(scale_hdr);
            return Some(Self {
                master,
                channels,
                hdr_master,
                hdr_channels,
                amount: 1.,
                refine: curves.refine_saturation.clamp(0., 1.),
            });
        }
        let master = (!curves.master.is_identity()).then(|| scale_curve_lut(&curves.master, a));
        let channels = curves
            .channels
            .each_ref()
            .map(|c| (!c.is_identity()).then(|| scale_curve_lut(c, a)));
        let hdr_master = (!crate::color::hdr_curve::renders_identity(&curves.master))
            .then(|| HdrPointCurve::new(&curves.master));
        let hdr_channels = curves.channels.each_ref().map(|c| {
            (!crate::color::hdr_curve::renders_identity(c)).then(|| HdrPointCurve::new(c))
        });
        Some(Self {
            master,
            channels,
            hdr_master,
            hdr_channels,
            amount: a,
            refine: curves.refine_saturation.clamp(0., 1.),
        })
    }

    /// Heap bytes held by the active 4097-sample LUTs.
    pub(crate) fn bytes(&self) -> usize {
        let count = usize::from(self.master.is_some())
            + self.channels.iter().filter(|c| c.is_some()).count()
            + usize::from(self.hdr_master.is_some())
            + self.hdr_channels.iter().filter(|c| c.is_some()).count();
        count * 4097 * std::mem::size_of::<f32>()
    }
}

/// Scales a 1D curve by mask `CorrectionAmount` (`0..=2`) into a 4097-sample
/// [`CurveLut`], matching Camera Raw 19.0.1:
/// - `0 <= a <= 1`: `f_eff(x) = x + (f(x) - x) * a`
/// - `1 < a <= 2`: evaluates [`ToneCurve::scale_for_mask`] (Camera Raw's 16-knot
///   `[0, 255]` refitted natural spline of `g(f(x))`, or 2-point line when anchored
///   at black).
pub(crate) fn scale_curve_lut(curve: &ToneCurve, amount: f32) -> CurveLut {
    let a = amount.clamp(0., 2.);
    if a > 1. + 1e-6 {
        return CurveLut::new(&curve.scale_for_mask(a));
    }
    let base = CurveLut::new(curve);
    if (a - 1.).abs() < 1e-6 {
        return base;
    }
    let samples = base.values();
    CurveLut::from_fn(|i| {
        let x = i as f32 / 4096.;
        (x + (samples[i] - x) * a).clamp(0., 1.)
    })
}

/// Temp and Tint as log2 channel gains per slider unit (±1 = ±100) where the profile
/// has no white balance model: a plain warm/cool and green/magenta shift of similar
/// size.
const PLAIN_WHITE_BALANCE: [[f32; 3]; 2] = [[0.25, 0., -0.3], [0.12, -0.2, 0.12]];

/// Slots of a [`LocalDelta`].
pub(crate) mod slot {
    pub(crate) const TEMPERATURE: usize = 0;
    pub(crate) const TINT: usize = 1;
    pub(crate) const EXPOSURE: usize = 2;
    pub(crate) const CONTRAST: usize = 3;
    pub(crate) const HIGHLIGHTS: usize = 4;
    pub(crate) const SHADOWS: usize = 5;
    pub(crate) const WHITES: usize = 6;
    pub(crate) const BLACKS: usize = 7;
    pub(crate) const TEXTURE: usize = 8;
    pub(crate) const CLARITY: usize = 9;
    pub(crate) const DEHAZE: usize = 10;
    pub(crate) const HUE: usize = 11;
    pub(crate) const SATURATION: usize = 12;
    pub(crate) const SHARPNESS: usize = 13;
    pub(crate) const NOISE: usize = 14;
    /// Three log2 channel gains of linear light.
    pub(crate) const COLOR: usize = 15;
    /// Per-mask `|hue|` magnitude cap so `accumulate` / GPU `load_delta` can cap
    /// `coverage * amount` at `1.0` (`(hue * amount * w).clamp(-|hue|, |hue|)`)
    /// rather than capping `amount` before coverage.
    pub(crate) const HUE_MAX: usize = 18;
    pub(crate) const GRAIN: usize = 19;
}
pub(crate) const LEN: usize = 20;
/// The slots applied after the per-pixel stage, which only the CPU's finish reads.
pub(crate) const FINISH_SLOTS: [usize; 3] = [slot::SHARPNESS, slot::NOISE, slot::GRAIN];
/// Slider values at one pixel, summed over its masks.
pub(crate) type LocalDelta = [f32; LEN];

/// A mask's Shadows or Highlights, times its Amount, as the global slider value it
/// applies. Camera Raw maps a mask's tone sliders through a curve of its own, after the
/// mask's Amount and before its weight: ±25, ±50 and ±75 apply about 0.32, 0.59 and 0.81
/// of ±100, Shadows and Highlights alike, the same on every photo measured, in HDR and SDR
/// (docs/records/hdr-stage1-results.md#mask-highlights). Past ±100 (an Amount above 100)
/// it continues along the identity.
pub(crate) fn mask_tone(v: f32) -> f32 {
    v * (1. + MASK_TONE_BOW * (1. - v.abs()).max(0.))
}
/// How far [`mask_tone`] bows above the identity: ±50 applies 1 + 0.35 / 2 times itself,
/// 0.59 of ±100.
const MASK_TONE_BOW: f32 = 0.35;

/// A mask's adjustment as the slider changes the renderer applies.
pub(crate) trait LocalDeltas {
    /// The adjustment as slider values, times `amount`.
    fn delta(&self, amount: f32) -> LocalDelta;
}
impl LocalDeltas for LocalAdjust {
    fn delta(&self, amount: f32) -> LocalDelta {
        let mut d = [0.; LEN];
        // A mask with a light of its own renders in that (`masks::light`).
        if self.white_balance.is_none() {
            d[slot::TEMPERATURE] = self.temperature;
            d[slot::TINT] = self.tint;
        }
        d[slot::EXPOSURE] = self.exposure;
        d[slot::CONTRAST] = self.contrast;
        d[slot::WHITES] = self.whites;
        d[slot::BLACKS] = self.blacks;
        d[slot::TEXTURE] = self.texture;
        d[slot::CLARITY] = self.clarity;
        d[slot::DEHAZE] = self.dehaze;
        d[slot::HUE] = self.hue;
        d[slot::SATURATION] = self.saturation;
        d[slot::SHARPNESS] = self.sharpness;
        d[slot::NOISE] = self.noise;
        d[slot::GRAIN] = self.grain;
        let [hue, saturation] = self.color;
        if saturation > 0. {
            // A hue at unit luminance, blended in by the swatch's saturation.
            let t = crate::develop::color::hue_rgb(hue);
            let luma = 0.2627 * t[0] + 0.678 * t[1] + 0.0593 * t[2];
            for c in 0..3 {
                let gain = 1. + saturation * (t[c] / luma - 1.);
                d[slot::COLOR + c] = gain.max(0.05).log2();
            }
        }
        let mut d = d.map(|v| v * amount);
        // Camera Raw caps per-mask `coverage * amount` at 1.0 for LocalHue in both SDR
        // and HDR: keep uncapped `self.hue * amount` in `slot::HUE` and store `|hue|`
        // in `slot::HUE_MAX` so `accumulate` and GPU `load_delta` clamp after multiplying
        // by spatial coverage (`hue * min(w * amount, 1.0)`).
        d[slot::HUE_MAX] = self.hue.abs();
        // Camera Raw takes the Amount before its curve: Shadows +100 at Amount 50 is +50.
        d[slot::HIGHLIGHTS] = mask_tone(self.highlights * amount);
        d[slot::SHADOWS] = mask_tone(self.shadows * amount);
        d
    }
}
/// Per-mask HDR Hue descriptor stored in [`MaskWeights`](super::eval::MaskWeights):
/// `[cos θ - 1, sin θ, 2 |sin(θ / 2)|, amount]`.
///
/// At each pixel, [`accumulate_hdr_hue`] caps each mask's effective weight
/// `w_eff = (weight * amount).min(1.0)` and accumulates chord-weighted sums into an
/// [`HdrHueDelta`] (`[sum(w_eff*n*(cos θ - 1)), sum(w_eff*n*sin θ), sum(w_eff*n), sum(w_eff*n²)]`).
pub(crate) type HdrHueMask = [f32; 4];

/// Accumulated per-pixel HDR Mask Hue rotation across active masks:
/// `[sum(w_eff*n*(cos θ - 1)), sum(w_eff*n*sin θ), sum(w_eff*n), sum(w_eff*n²)]`.
pub(crate) type HdrHueDelta = [f32; 4];

/// Builds a per-mask [`HdrHueMask`] descriptor for `hue_deg` (degrees) and `amount`
/// (`CorrectionAmount`).
pub(crate) fn hdr_hue_delta(hue_deg: f32, amount: f32) -> HdrHueMask {
    if hue_deg == 0. || amount <= 0. {
        return [0.; 4];
    }
    let rad = hue_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let dx = c - 1.;
    let dy = s;
    let n = dx.hypot(dy);
    if n <= 1e-9 {
        return [0.; 4];
    }
    [dx, dy, n, amount]
}

/// Adds one mask's contribution at spatial `weight` (`0..=1`) to `sum`, capping
/// `weight * amount` at `1.0` per mask so `Amount > 100%` never over-weights a mask
/// in an overlap.
pub(crate) fn accumulate_hdr_hue(sum: &mut HdrHueDelta, mask: &HdrHueMask, weight: f32) {
    let [dx, dy, n, amount] = *mask;
    if n <= 1e-9 || amount <= 0. || weight <= 0. {
        return;
    }
    let wn = (weight * amount).min(1.) * n;
    sum[0] += wn * dx;
    sum[1] += wn * dy;
    sum[2] += wn;
    sum[3] += wn * n;
}

/// Adds `weight` times `delta` to `sum`, capping each mask's `slot::HUE` contribution
/// at `±delta[slot::HUE_MAX]` when `slot::HUE_MAX > 0` so SDR Hue caps `weight * amount`
/// at `1.0` after combining coverage and Amount.
pub(crate) fn accumulate(sum: &mut LocalDelta, delta: &LocalDelta, weight: f32) {
    for k in 0..LEN {
        if k == slot::HUE {
            let h = delta[slot::HUE] * weight;
            let cap = delta[slot::HUE_MAX];
            sum[slot::HUE] += if cap > 0. { h.clamp(-cap, cap) } else { h };
        } else if k != slot::HUE_MAX {
            sum[k] += delta[k] * weight;
        }
    }
}
pub(crate) fn uses(d: &LocalDelta, slots: &[usize]) -> bool {
    slots.iter().any(|s| d[*s] != 0.)
}
/// The slots the curve after the profile takes: Contrast.
pub(crate) const TONE_SLOTS: [usize; 1] = [slot::CONTRAST];
/// The slots the scene tone stage's global curve takes: Whites (Blacks runs in the color
/// stage after the profile curve, global curves, Color Mixer and B&W, before Color Grading).
pub(crate) const SCENE_SLOTS: [usize; 1] = [slot::WHITES];

/// Per-render constants of the local adjustments.
#[derive(Clone, Debug, Default)]
pub(crate) struct LocalMath {
    /// log2 camera channel gains of Temp +1 and Tint +1.
    pub(crate) white_balance: [[f32; 3]; 2],
}
impl LocalMath {
    pub(crate) fn new(m: &Metadata, r: &Recipe) -> Self {
        // A monochrome photo has no white balance, locally either.
        if m.monochrome {
            return Self::default();
        }
        let wb = |temperature: f32, tint: f32| {
            r.color_profile(m)
                .and_then(|p| p.white_balance(temperature, tint, m))
        };
        let t = r.temperature;
        let warmer = 1. / warmest_local_reciprocal(t);
        let white_balance = match (
            wb(t, r.tint),
            wb(warmer, r.tint),
            wb(t, r.tint + LOCAL_TINT_UNITS),
        ) {
            (Some(base), Some(temp), Some(tint)) => {
                let gain = |w: [f32; 3]| std::array::from_fn(|c| (w[c] / base[c]).log2());
                [gain(temp), gain(tint)]
            }
            // Without a profile's white balance model: a plain warm/cool and
            // green/magenta shift of similar size, per slider unit (±1 = ±100).
            _ => PLAIN_WHITE_BALANCE,
        };
        Self { white_balance }
    }
    /// Temp and Tint as camera channel gains.
    pub(crate) fn white_balance_gain(&self, d: &LocalDelta) -> [f32; 3] {
        std::array::from_fn(|c| {
            (d[slot::TEMPERATURE] * self.white_balance[0][c]
                + d[slot::TINT] * self.white_balance[1][c])
                .exp2()
        })
    }
}
/// Local Contrast: the measured global curve at the pixel's slider value, applied to
/// ProPhoto-encoded values with PV2012's C1-smooth hue-preserving secant, matching
/// global Contrast.
pub(crate) fn tone(
    d: &LocalDelta,
    p: [f32; 3],
    photo: &crate::develop::basic_tone::PhotoTone,
) -> [f32; 3] {
    let curve =
        |x| crate::develop::basic_tone::contrast_at(d[slot::CONTRAST], photo.contrast_pivot, x);
    crate::color::curve::apply_master(p.map(|v| v.clamp(0., 1.)), curve, 1.)
}
/// Local Contrast in an HDR master, on linear ProPhoto RGB (1 = graphics white, not
/// negative): [`tone`]'s curve on sRGB-encoded values up to white, and the identity
/// above it, applied as DNG RGBTone does. Camera Raw 18.7's HDR render of a mask's
/// Contrast is its SDR render's below white and changes nothing above it
/// (docs/records/hdr-stage1-results.md#masks).
pub(crate) fn tone_hdr(
    d: &LocalDelta,
    p: [f32; 3],
    photo: &crate::develop::basic_tone::PhotoTone,
) -> [f32; 3] {
    use crate::color::{srgb_decode, srgb_encode};
    let curve = |x: f32| {
        if x < 1. {
            crate::develop::basic_tone::contrast_at(d[slot::CONTRAST], photo.contrast_pivot, x)
        } else {
            x
        }
    };
    let p = p.map(|v| srgb_encode(v.max(0.)));
    let lo = p.into_iter().fold(f32::INFINITY, f32::min);
    let hi = p.into_iter().fold(0f32, f32::max);
    let (a, b) = (curve(lo), curve(hi));
    let p = if hi - lo > 1e-8 {
        p.map(|v| a + (b - a) * (v - lo) / (hi - lo))
    } else {
        [b; 3]
    };
    p.map(|v| srgb_decode(v.max(0.)))
}
/// Affine slope `k(s)` for Camera Raw 19.0.1's Mask Blacks at summed slider value `s`
/// (`-1..=1` per mask, scaled by `CorrectionAmount` and summed across overlapping masks).
///
/// Positive `s` compresses encoded values toward white (`k < 1`), lifting shadows; negative
/// `s` expands away from white (`k(-s) = 1 / k(+s) > 1`), crushing shadows and (in HDR)
/// brightening values above white. Fitted to Camera Raw 19.0.1 across `s = -2.0..=+2.0`
/// (maximum slope residual `< 1e-5`).
pub(crate) fn blacks_slope(s: f32) -> f32 {
    let a = s.abs();
    if a == 0. {
        return 1.;
    }
    let b = if a <= 1. {
        0.368_414 * a - 0.093_429 * a * a
    } else {
        let t = (a - 1.).min(1.);
        let base = 0.274_985 + 0.184_296 * t - 0.046_794 * t * t;
        if a <= 2. {
            base
        } else {
            // Smooth C1 continuation past 2 (`b'(2) ≈ 0.0907`), bounded below 1 so `k`
            // remains positive even under many overlapping masks.
            let extra = a - 2.;
            let room = 0.85 - base;
            base + room * (1. - (-0.0907 * extra / room).exp())
        }
    };
    let kp = 1. - b;
    if s > 0. { kp } else { 1. / kp }
}

/// Camera Raw 19.0.1's SDR Mask Blacks on linear display (sRGB-primaries) RGB `rgb`:
/// converts to linear ProPhoto RGB, applies `e_out = max(0, 1 + k(s) * (srgb_encode(x) - 1))`
/// per channel, and converts back. Runs in the color stage after the profile curve, Contrast,
/// tone curves, Color Mixer and B&W gray conversion, and before global Color Grading and
/// mask Point Curves / Color Grading.
pub(crate) fn blacks_sdr(s: f32, rgb: [f32; 3]) -> [f32; 3] {
    use crate::color::{mul, srgb_decode, srgb_encode};
    if s == 0. {
        return rgb;
    }
    let k = blacks_slope(s);
    let pro = mul(crate::camera_profiles::RGB_TO_PRO, rgb);
    let out = pro.map(|v| {
        let e = srgb_encode(v.max(0.));
        srgb_decode((1. + k * (e - 1.)).max(0.))
    });
    mul(crate::camera_profiles::PRO_TO_RGB, out)
}

/// Offset `c = 1/256` of Camera Raw 19.0.1's HDR Mask Blacks square-root transfer function
/// `f(x) = (sqrt(x + c) - sqrt(c)) / (sqrt(1 + c) - sqrt(c))`.
const BLACKS_HDR_OFFSET: f32 = 1. / 256.;
/// `sqrt(1/256) = 1/16`.
const BLACKS_HDR_SQRT_C: f32 = 0.0625;
/// `sqrt(257 / 256) - 1/16`.
const BLACKS_HDR_DENOM: f32 = 0.939_451_2;

/// Camera Raw 19.0.1's HDR Mask Blacks on unclipped linear ProPhoto RGB (`1` = graphics
/// white, non-negative): applies `e_out = max(0, 1 + k(s) * (f(x) - 1))` per channel using
/// `f(x) = (sqrt(x + 1/256) - 1/16) / (sqrt(257/256) - 1/16)`, keeping white (`x = 1`)
/// fixed, crushing shadows and brightening above white for `s < 0`, and lifting shadows and
/// pulling down above white for `s > 0`.
pub(crate) fn blacks_hdr(s: f32, pro: [f32; 3]) -> [f32; 3] {
    if s == 0. {
        return pro;
    }
    let k = blacks_slope(s);
    pro.map(|v| {
        let x = v.max(0.);
        let e = ((x + BLACKS_HDR_OFFSET).sqrt() - BLACKS_HDR_SQRT_C) / BLACKS_HDR_DENOM;
        let e_out = (1. + k * (e - 1.)).max(0.);
        let root = e_out * BLACKS_HDR_DENOM + BLACKS_HDR_SQRT_C;
        (root * root - BLACKS_HDR_OFFSET).max(0.)
    })
}

/// How much of a mask's Color tints a pixel of an HDR master whose exposed scene color
/// is `rgb` (linear, 1 = graphics white): all of it up to a quarter of white, fading out
/// by white on its brightest channel. Camera Raw 18.7's HDR render of a mask's Color
/// tints less from about half of white and not at all above white, where its SDR
/// render's tint fades only as it clips (docs/records/hdr-stage1-results.md#masks).
pub(crate) fn color_hdr_strength(rgb: [f32; 3]) -> f32 {
    let v = rgb.into_iter().fold(0f32, f32::max);
    let t = ((v - COLOR_FADE[0]) / (COLOR_FADE[1] - COLOR_FADE[0])).clamp(0., 1.);
    1. - t * t * (3. - 2. * t)
}
/// Where a mask's Color starts and ends fading out in an HDR master.
const COLOR_FADE: [f32; 2] = [0.25, 1.];
/// A mask's positive Saturation in the HDR master, on linear ProPhoto RGB `p` (after
/// `ProfileLookTable` and before `ProfileToneCurve`): Camera Raw 19.0.1's PV2012
/// C¹-smooth HSV operator keeps `v_sm = l_sm + c_sm / 2` and expands chroma by
/// `1 / (1 - u_eff * (1 - s_sm))`, with red/skin-tone hue protection on `[-60°, 45°]`.
/// When `k * w` exceeds `5/6` (e.g. `CorrectionAmount > 1` or overlapping masks), a
/// smooth exponential cap keeps the denominator positive.
pub(crate) fn saturate_hdr(d: &LocalDelta, p: [f32; 3]) -> [f32; 3] {
    let k = d[slot::SATURATION];
    if k <= 0. {
        return p;
    }
    let [r, g, b] = p.map(|v| v.max(0.));
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let diff = mx - mn;
    if mx <= 0. || !mx.is_finite() || diff <= 1e-12 {
        return p;
    }
    let md = r + g + b - mx - mn;
    let t = ((md - mn) / diff).clamp(0., 1.);
    let t1 = t * (1. - t);
    let l_sm = 0.5 * (mx + mn) + 0.25 * diff * t1 * (1. - 2. * t);
    let c_sm = diff * (1. - 0.5 * t1);
    let v_sm = l_sm + 0.5 * c_sm;
    if v_sm <= 1e-12 {
        return p;
    }
    let s_sm = (c_sm / v_sm).clamp(0., 1.);
    // Standard ProPhoto HSV hue in [-180°, 180°).
    let mut h = if mx == r {
        60. * ((g - b) / diff)
    } else if mx == g {
        60. * (2. + (b - r) / diff)
    } else {
        60. * (4. + (r - g) / diff)
    };
    if h >= 180. {
        h -= 360.;
    } else if h < -180. {
        h += 360.;
    }
    let skin = if (-60. ..0.).contains(&h) {
        (h + 60.) / 60.
    } else if (0. ..=30.).contains(&h) {
        1.
    } else if h > 30. && h < 45. {
        (45. - h) / 15.
    } else {
        0.
    };
    let tv = (v_sm * 16.).min(1.);
    let shadow = tv * (2. - tv);
    let w = (5. / 6.) * shadow * (1. - 0.5 * skin * (1. - s_sm * s_sm));
    let u = k * w;
    let u_eff = if u <= 5. / 6. {
        u
    } else {
        // Fitted on Camera Raw 19.0.1 through k = 4.0 (skin-tone and non-skin patches):
        // 1 - (1/6) * 8^(-(u - 5/6)) = 1 - (1/6) * exp(-3 ln(2) * (u - 5/6)).
        1. - (1. / 6.) * (-(3. * std::f32::consts::LN_2) * (u - 5. / 6.)).exp()
    };
    let a = 1. / (1. - u_eff * (1. - s_sm)).max(1e-4);
    [r, g, b].map(|v| (v_sm + a * (v - v_sm)).max(0.))
}
/// A mask's negative Saturation in the HDR master, on linear ProPhoto RGB `p` (after
/// `ProfileLookTable` and before `ProfileToneCurve`): blends each channel toward
/// PV2012's C¹-smooth HSL lightness `l_sm` by `(1 + k).max(0)`.
pub(crate) fn desaturate_hdr(d: &LocalDelta, p: [f32; 3]) -> [f32; 3] {
    let k = d[slot::SATURATION];
    if k >= 0. {
        return p;
    }
    let [r, g, b] = p.map(|v| v.max(0.));
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    if !mx.is_finite() {
        return p;
    }
    let diff = mx - mn;
    let l_sm = if diff > 1e-12 {
        let md = r + g + b - mx - mn;
        let t = ((md - mn) / diff).clamp(0., 1.);
        0.5 * (mx + mn) + 0.25 * diff * t * (1. - t) * (1. - 2. * t)
    } else {
        0.5 * (mx + mn)
    };
    let keep = (1. + k).max(0.);
    [r, g, b].map(|v| l_sm + (v - l_sm) * keep)
}
/// Applies a `(c, s)` chroma transform in `sqrt(max(rgb_rec2020, 0))` around the neutral
/// axis `(1, 1, 1)/√3`, squaring back and preserving `R + G + B` in linear Rec. 2020
/// when any component clamps at zero.
fn hue_hdr_cs(c: f32, s: f32, p: [f32; 3]) -> [f32; 3] {
    let x = crate::color::rec2020::prophoto_to_rec2020(p);
    let x_pos = x.map(|v| v.max(0.));
    let sum_in = x_pos[0] + x_pos[1] + x_pos[2];
    if sum_in <= 1e-12 {
        return p;
    }
    let z = x_pos.map(f32::sqrt);
    let mean = (z[0] + z[1] + z[2]) / 3.;
    let k = s * (1. / 3f32.sqrt());
    // R(c, s) * z = mean + c * (z - mean) + k * [z2 - z1, z0 - z2, z1 - z0]
    let zr = [
        mean + c * (z[0] - mean) + k * (z[2] - z[1]),
        mean + c * (z[1] - mean) + k * (z[0] - z[2]),
        mean + c * (z[2] - mean) + k * (z[1] - z[0]),
    ];
    let clamped = zr[0] < 0. || zr[1] < 0. || zr[2] < 0.;
    let mut y = zr.map(|v| {
        let v = v.max(0.);
        v * v
    });
    if clamped {
        let sum_out = y[0] + y[1] + y[2];
        if sum_out > 1e-12 {
            // Preserve ||zr||² rather than `sum_in`: identical to `sum_in` for unit
            // rotations (c² + s² == 1) and C¹-continuous across min(zr) = 0 for
            // feathered edges and overlapping masks where c² + s² < 1.
            let sum_zr2 = zr[0] * zr[0] + zr[1] * zr[1] + zr[2] * zr[2];
            let scale = sum_zr2 / sum_out;
            y = y.map(|v| v * scale);
        }
    }
    crate::color::rec2020::rec2020_to_prophoto(y).map(|v| v.max(0.))
}
/// A mask's Hue in the HDR master, on linear ProPhoto RGB `p` (after `ProfileLookTable`
/// and Mask Saturation, before `ProfileToneCurve`), evaluated from the accumulated
/// [`HdrHueDelta`] across all active masks covering the pixel.
pub(crate) fn hue_hdr_accum(h: &HdrHueDelta, p: [f32; 3]) -> [f32; 3] {
    let [dx, dy, n, n2] = *h;
    if n <= 1e-9 || n2 <= 1e-9 {
        return p;
    }
    let t = (n * n / n2).min(1.);
    let c = 1. + t * (dx / n);
    let s = t * (dy / n);
    hue_hdr_cs(c, s, p)
}
/// A mask's Hue in the HDR master, on linear ProPhoto RGB `p` (after `ProfileLookTable`
/// and Mask Saturation, before `ProfileToneCurve`): Camera Raw 19.0.1 rotates
/// `sqrt(max(rgb_rec2020, 0))` around the neutral axis `(1, 1, 1)/√3` by `d[slot::HUE]`
/// degrees and squares back, preserving `R + G + B` in linear Rec. 2020.
pub(crate) fn hue_hdr(d: &LocalDelta, p: [f32; 3]) -> [f32; 3] {
    let deg = d[slot::HUE];
    if deg == 0. {
        return p;
    }
    let (s, c) = deg.to_radians().sin_cos();
    hue_hdr_cs(c, s, p)
}
/// A mask's Saturation then Hue in the HDR master, on linear ProPhoto RGB `p` (after
/// `ProfileLookTable` and before `ProfileToneCurve`). When `hue` is `Some`, uses the
/// multi-mask / capped [`HdrHueDelta`] accumulator; otherwise falls back to `d[slot::HUE]`.
pub(crate) fn hue_saturation_hdr_with(
    d: &LocalDelta,
    hue: Option<&HdrHueDelta>,
    p: [f32; 3],
) -> [f32; 3] {
    let p = if d[slot::SATURATION] > 0. {
        saturate_hdr(d, p)
    } else if d[slot::SATURATION] < 0. {
        desaturate_hdr(d, p)
    } else {
        p
    };
    match hue {
        Some(h) => hue_hdr_accum(h, p),
        None => hue_hdr(d, p),
    }
}
/// A mask's Saturation then Hue in the HDR master, on linear ProPhoto RGB `p` (after
/// `ProfileLookTable` and before `ProfileToneCurve`).
#[cfg(test)]
pub(crate) fn hue_saturation_hdr(d: &LocalDelta, p: [f32; 3]) -> [f32; 3] {
    hue_saturation_hdr_with(d, None, p)
}
/// Local Hue (degrees) and Saturation on Oklab.
pub(crate) fn hue_saturation(d: &LocalDelta, mut lab: [f32; 3]) -> [f32; 3] {
    let (hue, saturation) = (d[slot::HUE], d[slot::SATURATION]);
    if hue == 0. && saturation == 0. {
        return lab;
    }
    let (s, c) = hue.to_radians().sin_cos();
    let k = (1. + saturation).max(0.);
    let (a, b) = (lab[1], lab[2]);
    lab[1] = (a * c - b * s) * k;
    lab[2] = (a * s + b * c) * k;
    lab
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Positive HDR mask Saturation follows Camera Raw 19.0.1's PV2012 C¹-smooth HSV
    /// law: preserves `v_sm`, applies skin-tone protection on `[-60°, 45°]`, rolls off
    /// smoothly below `v_sm = 1/16`, is scale-invariant above `1/16`, and leaves grays
    /// and negative Saturation untouched.
    #[test]
    fn hdr_saturation_keeps_a_colours_value_and_hue() {
        let mut d = [0.; LEN];
        d[slot::SATURATION] = 0.5;
        // Pure green primary (t = 0 -> v_sm = max, s_sm = 0.3, h = 120° outside skin band).
        let p = [2.1, 3.0, 2.1];
        let q = saturate_hdr(&d, p);
        assert!((q[1] - 3.0).abs() < 1e-5, "{q:?}");
        let expected_a = 1. / (1. - 0.5 * (5. / 6.) * (1. - 0.3));
        let expected_rb = 3.0 + expected_a * (2.1 - 3.0);
        assert!(
            (q[0] - expected_rb).abs() < 1e-4 && (q[2] - expected_rb).abs() < 1e-4,
            "{q:?}"
        );
        // Scale-invariant above 1/16 across HDR stops.
        let bright = saturate_hdr(&d, p.map(|v| v * 4.));
        assert!(
            (0..3).all(|c| (bright[c] - q[c] * 4.).abs() < 1e-3),
            "{bright:?}"
        );
        // Skin-tone protection at h = 0° (pure red) reduces boost relative to green.
        let red = [3.0, 2.1, 2.1];
        let q_red = saturate_hdr(&d, red);
        assert!(
            q_red[1] > q[0],
            "red skin-tone should boost less: {q_red:?} vs {q:?}"
        );
        // Shadow rolloff below 1/16: at v_sm = 1/32 (t = 0.5), shadow = 0.75.
        let dark = [0.7 / 32., 1. / 32., 0.7 / 32.];
        let q_dark = saturate_hdr(&d, dark);
        let a_dark = 1. / (1. - 0.5 * (5. / 6.) * 0.75 * (1. - 0.3));
        assert!(
            (q_dark[0] - (1. / 32. + a_dark * (-0.3 / 32.))).abs() < 1e-5,
            "{q_dark:?}"
        );
        // Gray and negative Saturation are left alone; near-neutral ULPs and +Inf stay safe.
        assert_eq!(saturate_hdr(&d, [2.; 3]), [2.; 3]);
        let near_gray = [16.0, 16.0, f32::from_bits(16.0f32.to_bits() + 1)];
        let q_near = saturate_hdr(&d, near_gray);
        assert!(
            q_near
                .iter()
                .all(|v| v.is_finite() && (v - 16.0).abs() < 1e-4),
            "{q_near:?}"
        );
        assert!(
            !saturate_hdr(&d, [f32::INFINITY, 1.0, 0.5])
                .iter()
                .any(|v| v.is_nan())
        );
        d[slot::SATURATION] = -0.5;
        assert_eq!(saturate_hdr(&d, p), p);
        assert!(
            !desaturate_hdr(&d, [f32::INFINITY, 1.0, 0.5])
                .iter()
                .any(|v| v.is_nan())
        );
    }
    /// Negative HDR mask Saturation blends toward PV2012's C¹-smooth HSL lightness `l_sm`
    /// by `(1 + k).max(0)` at any brightness (no shadow rolloff).
    #[test]
    fn hdr_desaturation_blends_toward_the_hsl_lightness() {
        let mut d = [0.; LEN];
        d[slot::SATURATION] = -0.5;
        // t = 0.5 -> l_sm == (max + min) / 2.
        let p = [0.6, 0.45, 0.3];
        let q = desaturate_hdr(&d, p);
        let mid = 0.45f32;
        assert!(((q[0] + q[2]) / 2. - mid).abs() < 1e-6, "{q:?}");
        assert!(((q[0] - q[2]) / (p[0] - p[2]) - 0.5).abs() < 1e-6, "{q:?}");
        let bright = desaturate_hdr(&d, p.map(|v| v * 8.));
        assert!(
            (0..3).all(|c| (bright[c] - q[c] * 8.).abs() < 1e-4),
            "{bright:?}"
        );
        d[slot::SATURATION] = -1.;
        assert!(desaturate_hdr(&d, p).iter().all(|v| (v - mid).abs() < 1e-6));
        d[slot::SATURATION] = 0.5;
        assert_eq!(desaturate_hdr(&d, p), p);
    }
    /// HDR mask Hue rotates `sqrt(max(rgb_rec2020, 0))` around `(1, 1, 1)/√3`, preserving
    /// Rec. 2020 channel sum, level invariance across HDR stops, neutral grays, and
    /// composition (`R(θ) R(-θ) == I` on unclipped colors).
    #[test]
    fn hdr_hue_rotates_sqrt_rec2020_and_is_level_invariant() {
        let mut d = [0.; LEN];
        let p = [0.8, 0.4, 0.25];
        // 0° and ±360° are the identity; grays stay unchanged at any angle.
        assert_eq!(hue_hdr(&d, p), p);
        d[slot::HUE] = 360.;
        let round = hue_hdr(&d, p);
        assert!((0..3).all(|c| (round[c] - p[c]).abs() < 1e-5), "{round:?}");
        d[slot::HUE] = 60.;
        let gray = hue_hdr(&d, [2.5; 3]);
        assert!((0..3).all(|c| (gray[c] - 2.5).abs() < 1e-3), "{gray:?}");
        // Level invariance across 4 stops above white.
        let q = hue_hdr(&d, p);
        let q_hdr = hue_hdr(&d, p.map(|v| v * 8.));
        assert!(
            (0..3).all(|c| (q_hdr[c] - q[c] * 8.).abs() < 1e-4),
            "{q:?} {q_hdr:?}"
        );
        // Rec. 2020 R + G + B conservation and +60° then -60° round-trip.
        let r20_in = crate::color::rec2020::prophoto_to_rec2020(p);
        let r20_out = crate::color::rec2020::prophoto_to_rec2020(q);
        let sum = |v: [f32; 3]| v[0] + v[1] + v[2];
        assert!(
            (sum(r20_out) - sum(r20_in)).abs() < 1e-4,
            "{r20_in:?} {r20_out:?}"
        );
        d[slot::HUE] = -60.;
        let back = hue_hdr(&d, q);
        assert!(
            (0..3).all(|c| (back[c] - p[c]).abs() < 1e-4),
            "{back:?} vs {p:?}"
        );
        // Combined operator runs Saturation before Hue.
        d[slot::SATURATION] = 0.75;
        d[slot::HUE] = 30.;
        let combined = hue_saturation_hdr(&d, p);
        let sat_then_hue = hue_hdr(&d, saturate_hdr(&d, p));
        assert_eq!(combined, sat_then_hue);
    }

    /// HDR Mask Hue caps `mask_weight * amount` at 1.0, blends partial weights linearly
    /// in `sqrt(Rec. 2020)` space, and combines overlapping masks symmetrically by chord
    /// length (SDR `accumulate` and GPU `load_delta` likewise cap `coverage * amount` at
    /// `1.0` per mask via `slot::HUE_MAX`).
    #[test]
    fn hdr_hue_accumulator_caps_amount_and_combines_overlapping_masks() {
        let p = [0.8, 0.35, 0.2];
        // Single mask at Amount 1.0, 1.5, and 2.0 renders identically.
        let mut s1 = [0.; 4];
        let mut s15 = [0.; 4];
        let mut s2 = [0.; 4];
        accumulate_hdr_hue(&mut s1, &hdr_hue_delta(30., 1.0), 1.0);
        accumulate_hdr_hue(&mut s15, &hdr_hue_delta(30., 1.5), 1.0);
        accumulate_hdr_hue(&mut s2, &hdr_hue_delta(30., 2.0), 1.0);
        let q1 = hue_hdr_accum(&s1, p);
        let q15 = hue_hdr_accum(&s15, p);
        let q2 = hue_hdr_accum(&s2, p);
        for c in 0..3 {
            assert!((q15[c] - q1[c]).abs() < 1e-6, "{q15:?} vs {q1:?}");
            assert!((q2[c] - q1[c]).abs() < 1e-6, "{q2:?} vs {q1:?}");
        }
        // Half spatial weight at Amount 2.0 equals full weight at Amount 1.0.
        let mut half_a2 = [0.; 4];
        accumulate_hdr_hue(&mut half_a2, &hdr_hue_delta(30., 2.0), 0.5);
        let q_half_a2 = hue_hdr_accum(&half_a2, p);
        for c in 0..3 {
            assert!(
                (q_half_a2[c] - q1[c]).abs() < 1e-6,
                "{q_half_a2:?} vs {q1:?}"
            );
        }
        // Partial weight blends linearly in sqrt(Rec. 2020) space.
        let mut half_a1 = [0.; 4];
        accumulate_hdr_hue(&mut half_a1, &hdr_hue_delta(60., 1.0), 0.5);
        let mut full_60 = [0.; 4];
        accumulate_hdr_hue(&mut full_60, &hdr_hue_delta(60., 1.0), 1.0);
        let q_half = hue_hdr_accum(&half_a1, p);
        let q_60 = hue_hdr_accum(&full_60, p);
        let to_s = |rgb: [f32; 3]| {
            crate::color::rec2020::prophoto_to_rec2020(rgb).map(|v| v.max(0.).sqrt())
        };
        let (sp, sq, sh) = (to_s(p), to_s(q_60), to_s(q_half));
        for c in 0..3 {
            let mid = 0.5 * (sp[c] + sq[c]);
            assert!((sh[c] - mid).abs() < 1e-5, "{sh:?} vs {mid}");
        }
        // Overlapping +30° and +60° masks are order-independent and sit between +30° and +60°;
        // raising one full-weight mask's Amount above 100% keeps its effective weight capped at 1.0.
        let mut ab = [0.; 4];
        accumulate_hdr_hue(&mut ab, &hdr_hue_delta(30., 1.0), 1.0);
        accumulate_hdr_hue(&mut ab, &hdr_hue_delta(60., 1.0), 1.0);
        let mut ba = [0.; 4];
        accumulate_hdr_hue(&mut ba, &hdr_hue_delta(60., 1.0), 1.0);
        accumulate_hdr_hue(&mut ba, &hdr_hue_delta(30., 1.0), 1.0);
        assert_eq!(hue_hdr_accum(&ab, p), hue_hdr_accum(&ba, p));
        let mut a200_b100 = [0.; 4];
        accumulate_hdr_hue(&mut a200_b100, &hdr_hue_delta(30., 2.0), 1.0);
        accumulate_hdr_hue(&mut a200_b100, &hdr_hue_delta(60., 1.0), 1.0);
        assert_eq!(hue_hdr_accum(&a200_b100, p), hue_hdr_accum(&ab, p));
        // Feathered mask edges across all 256 byte steps stay continuous when zr crosses 0
        // (no step discontinuity at the clamped boundary when c² + s² < 1).
        for deg in [30., 60., 90., 180.] {
            let mask = hdr_hue_delta(deg, 1.0);
            for r20 in [[1.0, 0.0, 0.0], [1.0, 0.01, 0.01], [1.0, 0.02, 0.02]] {
                let pro = crate::color::rec2020::rec2020_to_prophoto(r20);
                let mut prev_sum: Option<f32> = None;
                for byte in 0..=255u8 {
                    let mut acc = [0.; 4];
                    accumulate_hdr_hue(&mut acc, &mask, byte as f32 / 255.);
                    let out = hue_hdr_accum(&acc, pro);
                    let out_r20 = crate::color::rec2020::prophoto_to_rec2020(out);
                    let sum = out_r20[0] + out_r20[1] + out_r20[2];
                    if let Some(ps) = prev_sum {
                        assert!(
                            (sum - ps).abs() < 0.02,
                            "luminance jump on deg={deg} r20={r20:?} byte={byte}: {ps} -> {sum}"
                        );
                    }
                    prev_sum = Some(sum);
                }
            }
        }
        // SDR caps `coverage * amount` at 1.0 per mask during accumulation (not `amount`
        // before coverage): Hue 30° at Amount 2.0 and coverage 102/255 (0.4) produces
        // 30 * min(2 * 0.4, 1) = 24°, while 0.5 and 1.0 both cap at 30°.
        let adj = LocalAdjust {
            hue: 30.,
            ..Default::default()
        };
        let d_half = adj.delta(0.5);
        let d_one = adj.delta(1.0);
        let d_two = adj.delta(2.0);
        let accum_hue = |d: &LocalDelta, w: f32| {
            let mut sum = [0.; LEN];
            accumulate(&mut sum, d, w);
            sum[slot::HUE]
        };
        assert!((accum_hue(&d_half, 1.0) - 15.).abs() < 1e-5);
        assert!((accum_hue(&d_one, 1.0) - 30.).abs() < 1e-5);
        assert!((accum_hue(&d_two, 102. / 255.) - 24.).abs() < 1e-5);
        assert!((accum_hue(&d_two, 0.5) - 30.).abs() < 1e-5);
        assert!((accum_hue(&d_two, 1.0) - 30.).abs() < 1e-5);
        // Same cap applies to negative Hue and through MaskWeights::delta.
        let neg = LocalAdjust {
            hue: -30.,
            ..Default::default()
        }
        .delta(2.0);
        assert!((accum_hue(&neg, 102. / 255.) + 24.).abs() < 1e-5);
        assert!((accum_hue(&neg, 1.0) + 30.).abs() < 1e-5);
        let weights = crate::develop::masks::MaskWeights::new(
            vec![d_two],
            std::sync::Arc::new(vec![102, 128, 255]),
        );
        assert!((weights.delta(0).unwrap()[slot::HUE] - 24.).abs() < 1e-5);
        assert!((weights.delta(1).unwrap()[slot::HUE] - 30.).abs() < 1e-5);
        assert!((weights.delta(2).unwrap()[slot::HUE] - 30.).abs() < 1e-5);
    }

    /// Positive HDR Mask Saturation above +100 (`k > 1.0`, from Amount > 100% or
    /// overlapping masks) stays finite, monotonic, and smoothly capped below the gamut
    /// boundary with the `-3 ln 2` exponent above `u = 5/6`.
    #[test]
    fn hdr_saturation_smooth_cap_above_100() {
        // On a low-chroma red/orange color (inside the red/skin-tone window where
        // w < 1, so u = k * w traverses the 5/6 smooth-cap knee across k = 1.5..4.0),
        // chroma grows strictly monotonically while staying finite and non-negative.
        let p = [1.8, 1.55, 1.5];
        let mut prev_spread = 0f32;
        for k in [0.5f32, 1.0, 1.5, 2.0, 4.0] {
            let mut d = [0.; LEN];
            d[slot::SATURATION] = k;
            let q = saturate_hdr(&d, p);
            assert!(q.iter().all(|v| v.is_finite() && *v >= 0.), "k={k}: {q:?}");
            let spread = q[0] - q[2];
            assert!(spread > prev_spread, "k={k}: {spread} <= {prev_spread}");
            assert!(q[2] > 0., "k={k} must stay strictly positive: {q:?}");
            prev_spread = spread;
        }
        // On a heavily saturated color, extreme k stays finite and non-negative.
        let mut d = [0.; LEN];
        d[slot::SATURATION] = 4.0;
        let q = saturate_hdr(&d, [1.8, 0.9, 0.6]);
        assert!(q.iter().all(|v| v.is_finite() && *v >= 0.), "{q:?}");
    }
    #[test]
    // 0.318 is a measured ratio, not 1/π.
    #[allow(clippy::approx_constant)]
    fn a_masks_tone_follows_camera_raws_curve() {
        // Camera Raw's mask Highlights and Shadows over their ±100, measured below white
        // (Shadows 0.311–0.328, 0.578–0.597, 0.806–0.818).
        for (v, want) in [(0.25f32, 0.318f32), (0.5, 0.586), (0.75, 0.811), (1., 1.)] {
            assert!((mask_tone(v) - want).abs() < 0.005, "{v}: {}", mask_tone(v));
            assert_eq!(mask_tone(-v), -mask_tone(v));
        }
        assert_eq!(mask_tone(0.), 0.);
        // Rising throughout, and along the identity past ±100 (an Amount above 100).
        let mut last = -3f32;
        for i in -200..=200 {
            let v = mask_tone(i as f32 / 100.);
            assert!(v > last, "{i}");
            last = v;
        }
        assert_eq!(mask_tone(1.5), 1.5);
        // Both tone sliders, and nothing else, go through it.
        let d = LocalAdjust {
            highlights: 0.5,
            shadows: -0.5,
            exposure: 0.5,
            ..Default::default()
        }
        .delta(1.);
        assert_eq!(d[slot::HIGHLIGHTS], mask_tone(0.5));
        assert_eq!(d[slot::SHADOWS], mask_tone(-0.5));
        assert_eq!(d[slot::EXPOSURE], 0.5);
        // The Amount comes first, as in Camera Raw: +100 at Amount 50 is a mask's +50.
        let d = LocalAdjust {
            shadows: 1.,
            highlights: -1.,
            ..Default::default()
        }
        .delta(0.5);
        assert_eq!(d[slot::SHADOWS], mask_tone(0.5));
        assert_eq!(d[slot::HIGHLIGHTS], mask_tone(-0.5));
    }

    #[test]
    fn deltas_scale_with_amount_and_neutral_color_adds_nothing() {
        let a = LocalAdjust {
            exposure: 1.,
            contrast: 0.5,
            ..Default::default()
        };
        let d = a.delta(0.5);
        assert_eq!(d[slot::EXPOSURE], 0.5);
        assert_eq!(d[slot::CONTRAST], 0.25);
        assert!(d[slot::COLOR..slot::COLOR + 3].iter().all(|v| *v == 0.));
        let tinted = LocalAdjust {
            color: [0.6, 0.5],
            ..Default::default()
        }
        .delta(1.);
        // A blue tint raises blue and keeps luminance near unchanged.
        let g = std::array::from_fn::<f32, 3, _>(|c| tinted[slot::COLOR + c].exp2());
        assert!(g[2] > 1. && g[0] < 1.);
        let luma = 0.2627 * g[0] + 0.678 * g[1] + 0.0593 * g[2];
        assert!((luma - 1.).abs() < 1e-4);
    }
    /// A mask's Temp and Tint leave a monochrome photo's grey, which has no
    /// white balance; a color photo's they change.
    #[test]
    fn local_white_balance_leaves_monochrome_photos_grey() {
        let mut d = [0.; LEN];
        d[slot::TEMPERATURE] = 0.5;
        d[slot::TINT] = -0.3;
        let mut m = Metadata::default();
        let r = Recipe::default();
        assert_ne!(LocalMath::new(&m, &r).white_balance_gain(&d), [1.; 3]);
        m.monochrome = true;
        assert_eq!(LocalMath::new(&m, &r).white_balance_gain(&d), [1.; 3]);
    }
    #[test]
    fn local_tone_is_the_global_curve_and_hue_rotates() {
        use crate::develop::basic_tone::{PhotoTone, TYPICAL_PIVOT, contrast_curve};
        let mut d = [0.; LEN];
        let typical = PhotoTone {
            contrast_pivot: TYPICAL_PIVOT,
        };
        assert_eq!(tone(&d, [0.2, 0.4, 0.6], &typical), [0.2, 0.4, 0.6]);
        d[slot::CONTRAST] = 0.5;
        let adaptive = PhotoTone {
            contrast_pivot: 0.45,
        };
        for photo in [typical, adaptive] {
            let global = contrast_curve(0.5, &photo).unwrap();
            for p in [[0.2; 3], [0.1, 0.5, 0.9]] {
                let (a, b) = (tone(&d, p, &photo), global.apply_smooth(p));
                assert!(
                    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 2e-3),
                    "{photo:?}: {a:?} {b:?}"
                );
            }
        }
        d[slot::HUE] = 90.;
        let lab = hue_saturation(&d, [0.5, 0.1, 0.]);
        assert!(lab[1].abs() < 1e-6 && (lab[2] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn scale_curve_lut_interpolates_below_one_and_composes_above_one() {
        let curve = ToneCurve {
            points: vec![[0., 0.], [0.5, 0.7], [1., 1.]],
            ..Default::default()
        };
        let base = CurveLut::new(&curve);

        let zero = scale_curve_lut(&curve, 0.);
        assert!(zero.is_identity());

        let half = scale_curve_lut(&curve, 0.5);
        for x in [0.1, 0.25, 0.5, 0.75, 0.9] {
            let want = x + (base.evaluate(x) - x) * 0.5;
            assert!((half.evaluate(x) - want).abs() < 1e-5, "{x}");
        }

        let one = scale_curve_lut(&curve, 1.);
        assert_eq!(one, base);

        let one_half = scale_curve_lut(&curve, 1.5);
        let two = scale_curve_lut(&curve, 2.);
        for x in [0.1, 0.25, 0.5, 0.75, 0.9] {
            let fx = base.evaluate(x);
            let ffx = base.evaluate(fx);
            let want_15 = fx + (ffx - fx) * 0.5;
            // 16-knot [0, 255] natural-spline refit matches smooth composition within ~0.005.
            assert!((one_half.evaluate(x) - want_15).abs() < 6e-3, "{x}");
            assert!((two.evaluate(x) - ffx).abs() < 6e-3, "{x}");
        }

        let mut lc = LocalCurves::default();
        assert!(LocalCurveLut::from_curves(&lc, 1.).is_none());
        lc.master = curve;
        lc.refine_saturation = 1.5;
        let built = LocalCurveLut::from_curves(&lc, 1.).unwrap();
        assert_eq!(built.refine, 1.0);
        assert_eq!(built.bytes(), 2 * 4097 * std::mem::size_of::<f32>());
        assert!(LocalCurveLut::from_curves(&lc, 0.).is_none());
    }
}
