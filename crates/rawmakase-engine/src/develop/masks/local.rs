//! A mask's adjustment as per-pixel changes to the normal pipeline. Each pixel gets
//! the weighted sum of its masks' slider values (a [`LocalDelta`]), and the pipeline
//! applies it where the matching global control acts:
//!
//! - Temp and Tint scale the camera channels before white balance, by the white
//!   balance change of a ±50 mired / ±50 tint shift at ±100.
//! - Exposure scales linear light with the global Exposure; Color tints it.
//! - Whites and Blacks add to the global sliders in the scene tone stage.
//! - Highlights, Shadows and Dehaze add to the global sliders in the scene tone stage,
//!   Shadows and Highlights through Camera Raw's mask curve ([`mask_tone`]); Contrast
//!   runs the global curve after the profile, at the pixel's slider values.
//! - Texture and Clarity scale the local-contrast detail of the camera image.
//! - Hue and Saturation rotate and scale Oklab chroma after the color mixer.
//! - Sharpness and Noise change the finishing sharpening and noise reduction.
use crate::color::curve::{CurveLut, ToneCurve};
use crate::color::hdr_curve::HdrPointCurve;
use crate::model::masks::{LocalAdjust, LocalCurves};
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
        let master =
            (!curves.master.is_identity()).then(|| scale_curve_lut(&curves.master, amount));
        let channels = curves
            .channels
            .each_ref()
            .map(|c| (!c.is_identity()).then(|| scale_curve_lut(c, amount)));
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
            amount: amount.clamp(0., 2.),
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
/// - `1 < a <= 2`: `f_eff(x) = f(x) + (f(f(x)) - f(x)) * (a - 1)`
pub(crate) fn scale_curve_lut(curve: &ToneCurve, amount: f32) -> CurveLut {
    let base = CurveLut::new(curve);
    let a = amount.clamp(0., 2.);
    if (a - 1.).abs() < 1e-6 {
        return base;
    }
    let samples = base.values();
    if a <= 1. {
        CurveLut::from_fn(|i| {
            let x = i as f32 / 4096.;
            (x + (samples[i] - x) * a).clamp(0., 1.)
        })
    } else {
        let t = a - 1.;
        CurveLut::from_fn(|i| {
            let fx = samples[i];
            let ffx = base.evaluate(fx);
            (fx + (ffx - fx) * t).clamp(0., 1.)
        })
    }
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
}
pub(crate) const LEN: usize = 18;
/// Slider values at one pixel, summed over its masks.
pub(crate) type LocalDelta = [f32; LEN];

/// Temp/Tint at ±1 as a mired and tint shift.
const MIRED: f32 = 50e-6;
const TINT: f32 = 50.;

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
        d[slot::TEMPERATURE] = self.temperature;
        d[slot::TINT] = self.tint;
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
        // Camera Raw takes the Amount before its curve: Shadows +100 at Amount 50 is +50.
        d[slot::HIGHLIGHTS] = mask_tone(self.highlights * amount);
        d[slot::SHADOWS] = mask_tone(self.shadows * amount);
        d
    }
}
/// Adds `weight` times `delta` to `sum`.
pub(crate) fn accumulate(sum: &mut LocalDelta, delta: &LocalDelta, weight: f32) {
    for (s, d) in sum.iter_mut().zip(delta) {
        *s += d * weight;
    }
}
pub(crate) fn uses(d: &LocalDelta, slots: &[usize]) -> bool {
    slots.iter().any(|s| d[*s] != 0.)
}
/// The slots the curve after the profile takes: Contrast.
pub(crate) const TONE_SLOTS: [usize; 1] = [slot::CONTRAST];
/// The slots the scene tone stage's global curve takes.
pub(crate) const SCENE_SLOTS: [usize; 2] = [slot::WHITES, slot::BLACKS];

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
        let warmer = 1. / (1. / t - MIRED).max(1. / crate::model::recipe::TEMPERATURE_MAX);
        let white_balance = match (wb(t, r.tint), wb(warmer, r.tint), wb(t, r.tint + TINT)) {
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
/// A mask's positive Saturation in the HDR master, on linear ProPhoto RGB `p`: Camera
/// Raw 18.7's keeps each color's value (its largest channel) and hue and raises its
/// HSV saturation as a power of itself, s^(1 − 0.74 k^1.4) at Saturation k, at every
/// brightness (fitted on the synthetic patches at +50 and +100; on six photos at +50 it
/// renders within the acceptance rule where SDR's Oklab operator doesn't:
/// docs/records/hdr-stage1-results.md#masks). Other values are left to
/// [`hue_saturation`].
pub(crate) fn saturate_hdr(d: &LocalDelta, p: [f32; 3]) -> [f32; 3] {
    let k = d[slot::SATURATION];
    if k <= 0. {
        return p;
    }
    let max = p.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let min = p.into_iter().fold(f32::INFINITY, f32::min);
    if max <= 0. || min >= max {
        return p;
    }
    let s = 1. - min.max(0.) / max;
    if s <= 1e-6 {
        return p;
    }
    let to = s.powf(1. - SATURATE_SCALE * k.min(1.).powf(SATURATE_POWER));
    let scale = to / s;
    p.map(|v| max - (max - v) * scale)
}
/// A mask's negative Saturation in the HDR master, on linear ProPhoto RGB `p`, not
/// negative: Camera Raw 18.7's blends each channel toward the color's HSL lightness,
/// the mean of its largest and smallest channels, by 1 + Saturation, at every
/// brightness (on the synthetic patches at −50 within 0.001 stop median of Camera
/// Raw's, and on six photos at −25, −50 and −100 within the acceptance rule where
/// SDR's Oklab operator isn't: docs/records/hdr-stage1-results.md#masks). Other values
/// are left to [`saturate_hdr`] and [`hue_saturation`].
pub(crate) fn desaturate_hdr(d: &LocalDelta, p: [f32; 3]) -> [f32; 3] {
    let k = d[slot::SATURATION];
    if k >= 0. {
        return p;
    }
    let max = p.into_iter().fold(0f32, f32::max);
    let min = p.into_iter().fold(f32::INFINITY, f32::min);
    let lightness = (max + min) / 2.;
    let keep = (1. + k).max(0.);
    p.map(|v| lightness + (v - lightness) * keep)
}
/// [`saturate_hdr`]'s exponent's scale and power in the Saturation slider (0 to 1).
const SATURATE_SCALE: f32 = 0.74;
const SATURATE_POWER: f32 = 1.4;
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
    /// The master's mask Saturation keeps a color's value and hue: its largest
    /// channel stays, and the others move away from it in proportion. A gray and
    /// negative Saturation are left alone.
    #[test]
    fn hdr_saturation_keeps_a_colours_value_and_hue() {
        let mut d = [0.; LEN];
        d[slot::SATURATION] = 0.5;
        // Value 3 (above white), saturation 0.5, the middle channel halfway.
        let p = [3., 2.25, 1.5];
        let q = saturate_hdr(&d, p);
        assert_eq!(q[0], 3.);
        let s = 1. - q[2] / q[0];
        let expected = 0.5f32.powf(1. - 0.74 * 0.5f32.powf(1.4));
        assert!((s - expected).abs() < 1e-5, "{s} {expected}");
        assert!(((q[0] - q[1]) / (q[0] - q[2]) - 0.5).abs() < 1e-5);
        assert_eq!(saturate_hdr(&d, [2.; 3]), [2.; 3]);
        d[slot::SATURATION] = -0.5;
        assert_eq!(saturate_hdr(&d, p), p);
    }
    /// The master's negative mask Saturation blends toward the HSL lightness,
    /// (max + min) / 2, by 1 + Saturation, at any brightness: the lightness stays, the
    /// channels' spread halves at −50, and −100 leaves the lightness's gray.
    #[test]
    fn hdr_desaturation_blends_toward_the_hsl_lightness() {
        let mut d = [0.; LEN];
        d[slot::SATURATION] = -0.5;
        let p = [0.6, 0.45, 0.3];
        let q = desaturate_hdr(&d, p);
        let mid = |c: [f32; 3]| {
            (c.into_iter().fold(0f32, f32::max) + c.into_iter().fold(f32::INFINITY, f32::min)) / 2.
        };
        assert!((mid(q) - mid(p)).abs() < 1e-6, "{q:?}");
        assert!(((q[0] - q[2]) / (p[0] - p[2]) - 0.5).abs() < 1e-6, "{q:?}");
        let bright = desaturate_hdr(&d, p.map(|v| v * 8.));
        assert!(
            (0..3).all(|c| (bright[c] - q[c] * 8.).abs() < 1e-4),
            "{bright:?}"
        );
        d[slot::SATURATION] = -1.;
        assert!(
            desaturate_hdr(&d, p)
                .iter()
                .all(|v| (v - mid(p)).abs() < 1e-6)
        );
        d[slot::SATURATION] = 0.5;
        assert_eq!(desaturate_hdr(&d, p), p);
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
        assert!(d[slot::COLOR..].iter().all(|v| *v == 0.));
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
            assert!((one_half.evaluate(x) - want_15).abs() < 2e-4, "{x}");
            assert!((two.evaluate(x) - ffx).abs() < 2e-4, "{x}");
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
