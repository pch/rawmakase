//! How a camera profile's tone curve renders in HDR, as Camera Raw renders it
//! (docs/records/hdr-stage1-results.md#hdr-rendering, "Ordinary profile curves").
//!
//! An HDR profile (DNG 1.7 `ProfileDynamicRange` 1) is the DNG SDK's rule: its curve
//! maps [`super::overrange`]-encoded values, extended above the encoded 1 along its
//! slope there ([`HdrTone::Overrange`]).
//!
//! An ordinary profile's curve is defined on 0–1 only, and Camera Raw extends it in
//! HDR in [`super::hdr_look::encode`] space:
//!
//! - A curve that never rises above the identity (a linear curve, gammas above 1)
//!   renders as the identity: the scene value itself.
//! - Any brightening ordinary curve follows itself up to the tangent point where the
//!   line through `(1.0, ANCHOR)` (`2.6425`× graphics white at scene white) meets the
//!   curve's concave shoulder in `hdr_look::encode` space, and continues straight along
//!   that tangent line above it (`hdr_look::decode` turns C¹-linear above ~16.29×
//!   white).
//!
//! Verified in Camera Raw 19.0.1 on the ACR3 default curve (`0.00016` stop median),
//! Fujifilm FinePix HS20EXR/HS30EXR Adobe Standard (`0.00036` stop), Sony DSC-HX99
//! Camera Vivid (`0.00084` stop), Canon EOS 1000D Camera Neutral (`0.00047` stop),
//! and synthetic gamma (`x^0.8`, `0.0022` stop) and steep filmic (`0.00014` stop)
//! curves across the full HDR range up to the 10,000-nit PQ ceiling.
use super::hdr_look::{decode, encode};
use anyhow::{Result, ensure};

/// Where an ordinary curve's HDR rendering takes each channel through the curve in
/// place of DNG RGBTone: from half white to white of RGBTone's largest channel (log2),
/// smoothly ([`channels_above_white`]).
pub const CHANNELS: [f32; 2] = [-1., 0.];

/// Encoded output at scene white (`x = 1.0`, `encode(1.0) = 1.0`) shared by Camera
/// Raw's HDR extension of every brightening ordinary profile tone curve (`2.6425`×
/// graphics white in linear light).
pub const ANCHOR: f32 = 1.372_55;

/// An ordinary curve's HDR rendering of `p` (linear ProPhoto, the curve's input) whose
/// RGBTone rendering is `q`: RGBTone below half white, each channel through `curve` at
/// white and above. The extension rises faster than the scene above white, and RGBTone
/// keeps the middle channel's place between the others along it, which moved warm light
/// toward yellow the brighter it was (red toward orange, orange toward yellow), up to
/// 7.5° of ICtCp hue at two to four times white; Camera Raw 19.0.1 keeps those pixels'
/// hue at every brightness (docs/records/hdr-stage1-results.md#hue-above-white).
pub fn channels_above_white(p: [f32; 3], q: [f32; 3], curve: impl Fn(f32) -> f32) -> [f32; 3] {
    let top = q.into_iter().fold(0f32, f32::max);
    let t = smoothstep(CHANNELS[0], CHANNELS[1], top.max(1e-12).log2());
    if t <= 0. {
        return q;
    }
    std::array::from_fn(|c| q[c] + t * (curve(p[c].max(0.)) - q[c]))
}

/// Hermite smoothstep from 0 at `a` to 1 at `b`.
pub(super) fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// A profile tone curve's HDR rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HdrTone {
    /// The DNG SDK's overrange rule, for HDR profiles.
    Overrange,
    /// A curve that never brightens: the scene value.
    Identity,
    /// A brightening ordinary curve: itself up to `start` in [`encode`] space, then
    /// straight along `slope` through `(1.0, ANCHOR)`.
    Extended { start: f32, value: f32, slope: f32 },
}

impl HdrTone {
    /// The HDR rendering of an ordinary profile's `tone` points. Fails for curves
    /// that end below white or lack an interior tangent to `(1.0, ANCHOR)`.
    pub fn ordinary(tone: &[[f32; 2]]) -> Result<Self> {
        ensure!(
            tone.len() >= 2,
            "The profile's tone curve has fewer than two points"
        );
        let curve = |x: f32| super::evaluate_tone(tone, x);
        if (1..=512).all(|i| {
            let x = i as f32 / 512.;
            curve(x) <= x * (1. + 1e-4)
        }) {
            return Ok(Self::Identity);
        }
        ensure!(
            curve(1.) >= 0.999,
            "This profile's tone curve ends below white, which is not supported in HDR yet"
        );
        // Sample `f(e) = encode(curve(decode(e)))` over `[0, 1]` and find the tangent
        // from `(1.0, ANCHOR)` on the concave shoulder above the curve's steepest
        // midtone slope (`infl`).
        const N: usize = 2048;
        const W: usize = 20;
        let f: Vec<f32> = (0..=N)
            .map(|i| {
                let e = i as f32 / N as f32;
                encode(curve(decode(e)).clamp(0., 1.))
            })
            .collect();
        let mut infl = W;
        let mut max_slope = f32::NEG_INFINITY;
        for i in W..=(N - W).min((N * 19) / 20) {
            let df = f[i + W] - f[i - W];
            if df > max_slope {
                max_slope = df;
                infl = i;
            }
        }
        let mut best_i = infl;
        let mut min_sec = f32::INFINITY;
        for (i, &fi) in f.iter().enumerate().take(N - 2).skip(infl) {
            let e = i as f32 / N as f32;
            let sec = (ANCHOR - fi) / (1. - e);
            if sec < min_sec {
                min_sec = sec;
                best_i = i;
            }
        }
        ensure!(
            best_i > infl && best_i < N - 3,
            "This profile's tone curve has no HDR shoulder tangent and is not supported in HDR yet"
        );
        let start = best_i as f32 / N as f32;
        let value = f[best_i];
        let slope = min_sec.max(0.);
        Ok(Self::Extended {
            start,
            value,
            slope,
        })
    }

    /// The rendered value of scene value `x` (linear, 1 = graphics white) through the
    /// curve `tone`, unbounded above.
    pub fn evaluate(&self, tone: &[[f32; 2]], x: f32) -> f32 {
        if x.is_nan() || x <= 0. {
            return 0.;
        }
        match self {
            Self::Overrange => {
                let e = super::overrange::encode(x);
                let y = if e <= 1. {
                    super::evaluate_tone(tone, e)
                } else {
                    // The SDK's slope extension, measured over the last 0.001.
                    let top = super::evaluate_tone(tone, 1.);
                    top + (e - 1.) * (top - super::evaluate_tone(tone, 0.999)) / 0.001
                };
                super::overrange::decode(y)
            }
            Self::Identity => x,
            Self::Extended {
                start,
                value,
                slope,
            } => {
                let e = encode(x);
                if e <= *start {
                    super::evaluate_tone(tone, x)
                } else {
                    decode(*value + *slope * (e - *start))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(f: impl Fn(f32) -> f32) -> Vec<[f32; 2]> {
        (0..=256)
            .map(|i| {
                let x = i as f32 / 256.;
                [x, f(x)]
            })
            .collect()
    }

    #[test]
    fn the_default_curve_renders_as_measured() {
        let tone_points = super::super::default_tone();
        let tone = HdrTone::ordinary(&tone_points).unwrap();
        assert!(matches!(tone, HdrTone::Extended { .. }));
        // Camera Raw's gray ramp through the ACR3 curve at HDR limit 8.
        for (x, expected) in [
            (0.0539, 0.086),
            (0.4789, 1.004),
            (1.2006, 3.571),
            (4.064, 21.277),
        ] {
            let got = tone.evaluate(&tone_points, x);
            assert!(
                (got / expected).log2().abs() < 0.03,
                "{x}: {got} {expected}"
            );
        }
        // Below the tangent point it is the SDR curve.
        let low = tone.evaluate(&tone_points, 0.02);
        assert!(
            (low / super::super::default_tone_at(0.02) - 1.).abs() < 1e-5,
            "{low}"
        );
    }

    /// Below half white an ordinary curve renders RGBTone's way, from white up each
    /// channel through the curve: on the extension's rising slope that keeps a warm
    /// color's green under RGBTone's, which moved it toward yellow.
    #[test]
    fn ordinary_curves_take_each_channel_through_the_curve_above_white() {
        let points = super::super::default_tone();
        let tone = HdrTone::ordinary(&points).unwrap();
        let curve = |x: f32| tone.evaluate(&points, x);
        let dim = [0.1, 0.05, 0.02];
        let q = super::super::rgb_tone(dim, curve);
        assert_eq!(channels_above_white(dim, q, curve), q);
        let warm = [1.2, 0.6, 0.2];
        let q = super::super::rgb_tone(warm, curve);
        let got = channels_above_white(warm, q, curve);
        assert_eq!(got, warm.map(curve));
        assert!(got[1] / got[0] < q[1] / q[0], "{got:?} {q:?}");
        // Between half white and white the two blend.
        let mid = [0.35, 0.2, 0.1];
        let q = super::super::rgb_tone(mid, curve);
        let top = q.into_iter().fold(0f32, f32::max);
        assert!((0.5..1.).contains(&top), "{top}");
        let got = channels_above_white(mid, q, curve);
        let own = curve(mid[1]);
        assert!(
            got[1] > q[1].min(own) && got[1] < q[1].max(own),
            "{got:?} {q:?} {own}"
        );
    }

    #[test]
    fn curves_that_never_brighten_render_the_scene() {
        for tone in [points(|x| x), points(|x| x.powf(1.25)), points(|x| x * x)] {
            let hdr = HdrTone::ordinary(&tone).unwrap();
            assert_eq!(hdr, HdrTone::Identity);
            assert_eq!(hdr.evaluate(&tone, 3.5), 3.5);
        }
    }

    /// Synthetic gamma and steep filmic curves — previously outside the fitted family —
    /// follow the same tangent-through-ANCHOR rule as Camera Raw 19.0.1 renders them.
    #[test]
    fn non_standard_ordinary_curves_follow_camera_raws_tangent_rule() {
        let points64 = |f: fn(f32) -> f32| -> Vec<[f32; 2]> {
            (0..=64)
                .map(|i| {
                    let x = i as f32 / 64.;
                    [x, f(x)]
                })
                .collect()
        };
        let gamma = points64(|x| x.powf(0.8));
        let g_tone = HdrTone::ordinary(&gamma).unwrap();
        for (x, want) in [
            (1.0_f32, 2.6425_f32),
            (4.848, 25.574),
            (8.219, 37.451),
            (10.704, 43.293),
        ] {
            let got = g_tone.evaluate(&gamma, x);
            assert!(
                (got / want).log2().abs() < 0.01,
                "gamma08 at {x}: {got} vs {want}"
            );
        }
        let steep = points64(|x| (1. - (-6. * x.powf(0.8)).exp()) / (1. - (-6f32).exp()));
        let s_tone = HdrTone::ordinary(&steep).unwrap();
        for (x, want) in [
            (1.0_f32, 2.6425_f32),
            (6.312, 15.2954),
            (10.704, 22.8536),
            (13.950, 26.6162),
        ] {
            let got = s_tone.evaluate(&steep, x);
            assert!(
                (got / want).log2().abs() < 0.01,
                "steep_filmic at {x}: {got} vs {want}"
            );
        }
        // Pathological custom curves without a concave shoulder to white are refused
        // rather than emitting a pinned slope kink.
        assert!(HdrTone::ordinary(&[[0., 0.]]).is_err());
        assert!(HdrTone::ordinary(&[[0., 0.05], [1., 1.]]).is_err());
        assert!(HdrTone::ordinary(&[[0., 0.05], [0.5, 0.6], [1., 0.85]]).is_err());
        assert!(HdrTone::ordinary(&points64(|x| x.powf(0.999))).is_err());
        assert!(
            HdrTone::ordinary(&points64(|x| (x - 0.10
                * (std::f32::consts::TAU * x).sin())
            .clamp(0., 1.)))
            .is_err()
        );
    }

    #[test]
    fn rendering_is_finite_monotonic_and_unbounded() {
        let tone_points = super::super::default_tone();
        let tone = HdrTone::ordinary(&tone_points).unwrap();
        let mut last = 0.;
        for i in -200..=80 {
            let x = (i as f32 / 10.).exp2();
            let y = tone.evaluate(&tone_points, x);
            assert!(y.is_finite() && y >= last, "{x}: {y} after {last}");
            last = y;
        }
        assert!(last > 100.);
        assert_eq!(tone.evaluate(&tone_points, f32::NAN), 0.);
        assert_eq!(tone.evaluate(&tone_points, -1.), 0.);
    }

    #[test]
    fn hdr_profiles_follow_the_sdk_overrange_rule() {
        let linear = vec![[0., 0.], [1., 1.]];
        let tone = HdrTone::Overrange;
        for x in [0.01, 0.5, 1., 4., 16.] {
            assert!((tone.evaluate(&linear, x) / x - 1.).abs() < 1e-3, "{x}");
        }
        // Above 16 (encoded 1) the slope extension continues the identity.
        assert!((tone.evaluate(&linear, 40.) / 40. - 1.).abs() < 0.01);
    }
}
