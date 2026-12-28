//! The scene tone stage (S3): the Basic panel's tone controls on scene-linear ProPhoto
//! RGB, after Exposure and before the camera profile's look and tone curve, where
//! Camera Raw applies them (docs/scene-tone-stage.md).
mod global;
mod haze;
pub(crate) mod hdr_whites;
mod measures;
pub(crate) mod print;
pub(crate) use global::{
    GlobalTone, MASK_VALUES, SLIDER_STEP, SLIDERS, T_FIRST, T_SAMPLES, T_STEP, U_FIRST, U_SAMPLES,
    U_STEP, Y_FIRST, Y_SAMPLES, Y_STEP, gpu_mask_table, rgb_tone,
};
pub(crate) use haze::{Dehazing, Haze};
pub(crate) use measures::{AsShotMeasures, MAX_EDGE, Measured, PhotoMeasures};

use crate::develop::masks::{
    LocalDelta,
    local::{SCENE_SLOTS, slot, uses},
};
use crate::model::recipe::Recipe;

/// Luminance of linear ProPhoto RGB.
pub(crate) fn luminance(p: [f32; 3]) -> f32 {
    0.2880402 * p[0] + 0.7118741 * p[1] + 0.0000857 * p[2]
}

/// A render's scene tone stage, prepared from its recipe and the photo's measures.
pub(crate) struct SceneTone {
    pub(crate) global: GlobalTone,
    /// Global Dehaze slider amount (−1 to 1).
    pub(crate) dehaze: f32,
    /// Dehaze's haze model, when the recipe or a mask has non-zero Dehaze
    /// ([`needs_haze`]); without it Dehaze leaves the pixel alone.
    pub(crate) haze: Option<Dehazing>,
    /// Whether this is an HDR master's stage, whose masks' Dehaze is
    /// [`hdr_mask_dehaze`]'s.
    pub(crate) hdr: bool,
}
/// How much stronger a mask's Dehaze is in an HDR master at +100 than the global
/// slider at the same value, growing from none at [`HDR_MASK_DEHAZE_FROM`]. Camera Raw
/// 18.7's mask Dehaze is stronger than its global Dehaze; at +80 and +100 on six photos
/// the master is nearest it at 1.05 and 1.1 times, and up to +60 at the global
/// slider's strength (docs/records/hdr-stage1-results.md#masks).
const HDR_MASK_DEHAZE_GAIN: f32 = 0.1;
const HDR_MASK_DEHAZE_FROM: f32 = 0.6;
/// A pixel's masks' Dehaze `d` (their sum, −1 to 1) as an HDR master renders it.
pub(crate) fn hdr_mask_dehaze(d: f32) -> f32 {
    let t = (d - HDR_MASK_DEHAZE_FROM) / (1. - HDR_MASK_DEHAZE_FROM);
    d * (1. + HDR_MASK_DEHAZE_GAIN * t.clamp(0., 1.))
}
/// Whether a render of `r` applies Dehaze somewhere: non-zero Dehaze, globally or in
/// an active mask (a mask's Dehaze adds to the recipe's).
pub(crate) fn needs_haze(r: &Recipe) -> bool {
    r.effects.dehaze != 0.
        || r.masks
            .iter()
            .any(|m| m.is_active() && m.adjust.dehaze != 0.)
}
impl SceneTone {
    /// Inert placeholder carrying only `haze` until [`Self::new`] builds the real tables
    /// once with the final measures.
    pub(crate) fn placeholder(haze: Option<Dehazing>) -> Self {
        Self {
            global: GlobalTone::placeholder(),
            dehaze: 0.,
            haze,
            hdr: false,
        }
    }
    /// A converted negative's stage ([`crate::develop::negative::renders_as_print`])
    /// leaves out the default white point and black, and renders through the print
    /// curve prepared from the frame's measures ([`mod@print`]); its controls work as on
    /// any photo.
    pub(crate) fn new(r: &Recipe, measures: &PhotoMeasures, haze: Option<Dehazing>) -> Self {
        let print = crate::develop::negative::renders_as_print(r);
        let black_point = !print
            && r.profile
                .as_ref()
                .is_none_or(|p| p.black_render() != crate::camera_profiles::BlackRender::None);
        if r.hdr.is_active() {
            return Self {
                global: GlobalTone::hdr(
                    r.whites,
                    measures.hdr_whites_level(r.exposure),
                    r.blacks,
                    measures.black_key(r.exposure),
                    measures.dark_key(r.exposure),
                    black_point,
                ),
                dehaze: r.effects.dehaze,
                haze,
                hdr: true,
            };
        }
        // A print renders in SDR only: an HDR master refuses a conversion
        // (`model::hdr::check_recipe`, and `check_hdr_file` for an HDR file), so the
        // HDR stage above never prepares one.
        let printed;
        let (measures, curve) = if print {
            let curve = print::PrintCurve::new(measures.max, r.exposure);
            printed = print::measures(measures, r.exposure, curve);
            (&printed, Some(curve))
        } else {
            (measures, None)
        };
        Self {
            global: GlobalTone::new(
                [
                    measures.sensor_white + r.exposure,
                    measures.max + r.exposure,
                    measures.whites_top(r.exposure),
                    measures.white_point(r.exposure),
                ],
                r.whites,
                r.blacks,
                measures.black_key(r.exposure),
                measures.dark_key(r.exposure),
                black_point,
                measures.rendered,
            )
            .with_print(curve),
            dehaze: r.effects.dehaze,
            haze,
            hdr: false,
        }
    }
    /// S3's Dehaze alone on one pixel of linear ProPhoto RGB at camera-image sample
    /// position `pos`. `tone_gain` has already been applied to `pro` and scales the
    /// airlight alongside a mask's Exposure from S2.
    pub(crate) fn apply_dehaze(
        &self,
        pro: [f32; 3],
        pos: [f32; 2],
        tone_gain: f32,
        local: Option<&LocalDelta>,
    ) -> [f32; 3] {
        let rendered = self.haze.as_ref().is_some_and(|h| h.haze.rendered);
        let mask = local.map_or(0., |d| d[slot::DEHAZE]);
        let dehaze = (self.dehaze
            + if mask < 0. && !rendered {
                1.25 * mask
            } else if mask > 0. && self.hdr {
                hdr_mask_dehaze(mask)
            } else {
                mask
            })
        .max(-1.);
        if dehaze > 0. {
            // The photo's haze, removed in proportion to the amount.
            self.haze.as_ref().map_or(pro, |haze| {
                debug_assert!(
                    !(self.hdr && haze.haze.rendered),
                    "rendered haze is SDR-only"
                );
                let omega = if self.hdr {
                    haze::omega_hdr(dehaze)
                } else if haze.haze.rendered {
                    haze::omega_rendered(dehaze)
                } else {
                    haze::omega(dehaze)
                };
                haze.apply(
                    pro,
                    omega,
                    pos,
                    tone_gain * local.map_or(1., |d| d[slot::EXPOSURE].exp2()),
                )
            })
        } else if dehaze < 0. {
            self.haze.as_ref().map_or(pro, |haze| {
                debug_assert!(
                    !(self.hdr && haze.haze.rendered),
                    "rendered haze is SDR-only"
                );
                let strength = if haze.haze.rendered {
                    haze::neg_strength_rendered((-dehaze).min(1.))
                } else {
                    -dehaze
                };
                haze.apply_negative(
                    pro,
                    strength,
                    pos,
                    tone_gain * local.map_or(1., |d| d[slot::EXPOSURE].exp2()),
                )
            })
        } else {
            pro
        }
    }
    /// S3's global white/black curves (plus a mask's Whites and Shadows black shift)
    /// after local tone and Dehaze.
    pub(crate) fn apply_global(&self, pro: [f32; 3], local: Option<&LocalDelta>) -> [f32; 3] {
        match local.filter(|d| uses(d, &SCENE_SLOTS) || d[slot::SHADOWS] != 0.) {
            Some(d) => self.global.apply_at(pro, d[slot::WHITES], d[slot::SHADOWS]),
            None => self.global.apply(pro),
        }
    }
    /// S3's Dehaze and global curves on one pixel of linear ProPhoto RGB at camera-image
    /// sample position `pos`, with a mask's Dehaze added to the recipe's and its Whites
    /// as its own curve after the global ones, as Camera Raw renders them (a mask's
    /// Blacks runs later, in the color stage).
    /// `tone_gain` has already been applied to `pro`; positive Dehaze applies it to
    /// its airlight too, along with a mask's Exposure from S2.
    pub(crate) fn apply(
        &self,
        pro: [f32; 3],
        pos: [f32; 2],
        tone_gain: f32,
        local: Option<&LocalDelta>,
    ) -> [f32; 3] {
        let pro = self.apply_dehaze(pro, pos, tone_gain, local);
        self.apply_global(pro, local)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An HDR master's mask Dehaze is the global slider's up to +60 and grows to 1.1
    /// times by +100, past where the global slider's haze fraction ends; SDR renders
    /// keep the global slider's (docs/records/hdr-stage1-results.md#masks).
    #[test]
    fn hdr_mask_dehaze_is_stronger_above_60() {
        for d in [-0.3, 0., 0.3, 0.6] {
            assert_eq!(hdr_mask_dehaze(d), d);
        }
        assert!((hdr_mask_dehaze(0.8) - 0.84).abs() < 1e-6);
        assert!((hdr_mask_dehaze(1.) - 1.1).abs() < 1e-6);
        for s in [0., 0.2, 0.5, 1.] {
            assert_eq!(haze::omega_hdr(s), haze::omega(s));
        }
        assert!((haze::omega_hdr(1.1) - 0.964).abs() < 1e-5);
        assert_eq!(haze::omega(1.1), haze::omega(1.));
    }
    /// A mask's Dehaze adds to the recipe's: positive sums remove the photo's haze as
    /// the global slider at the sum does, negative ones add haze with the same model, and
    /// a mask cancelling the slider leaves the pixel alone.
    #[test]
    fn mask_dehaze_sums_with_the_global_slider() {
        let (w, h) = (40usize, 30usize);
        let scene: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let v = 0.05 + 0.3 * (i % w) as f32 / w as f32;
                [v + 0.3, v + 0.32, v + 0.38]
            })
            .collect();
        let haze = std::sync::Arc::new(Haze::of(&scene, &scene, w, h));
        let measures = PhotoMeasures::default();
        let tone = |dehaze: f32| {
            let mut r = Recipe::default();
            r.effects.dehaze = dehaze;
            SceneTone::new(
                &r,
                &measures,
                Some(Dehazing::new(haze.clone(), [w as u32, h as u32], 0.)),
            )
        };
        let mask = |dehaze: f32| {
            let mut d = [0.; crate::develop::masks::local::LEN];
            d[slot::DEHAZE] = dehaze;
            d
        };
        let (p, pos) = (scene[12 * w + 7], [7., 12.]);
        for (global, local, want) in [
            (0.3, 0.3, 0.6),
            (0., 0.6, 0.6),
            (0.4, -0.6, -0.35),
            (-0.2, -0.3, -0.575),
            (-0.5, -0.5, -1.0),
        ] {
            let masked = tone(global).apply(p, pos, 1., Some(&mask(local)));
            assert_eq!(
                masked,
                tone(want).apply(p, pos, 1., None),
                "{global} {local} -> {want}"
            );
        }
        let removed = tone(0.6).apply(p, pos, 1., None);
        assert!(removed[1] < tone(0.).apply(p, pos, 1., None)[1] - 0.01);
        // Camera Raw scales negative mask Dehaze by 1.25x, so +50 and mask -40 cancel.
        assert_eq!(
            tone(0.5).apply(p, pos, 1., Some(&mask(-0.4))),
            tone(0.).apply(p, pos, 1., None)
        );
    }

    /// A small specular highlight at the sensor's white leaves Whites' stretch as it is
    /// without it: Camera Raw stretches toward the bulk of the photo's highlights.
    #[test]
    fn a_specular_highlight_does_not_hold_whites_back() {
        let gray = |max: f32| {
            let measures = PhotoMeasures {
                sensor_white: 1.,
                max,
                min: -12.,
                dark: -12.,
                p99: -3.,
                whites_p99: -3.,
                whites_p01: -12.,
                rendered: false,
                ..Default::default()
            };
            let r = Recipe {
                whites: 1.,
                ..Default::default()
            };
            SceneTone::new(&r, &measures, None).apply([0.05; 3], [0.; 2], 1., None)[1]
        };
        let (specular, bulk) = (gray(1.), gray(-2.));
        assert!((specular / bulk - 1.).abs() < 0.01, "{specular} {bulk}");
    }

    /// In HDR, positive Whites stretches a photo whose non-flat 99th percentile is darker
    /// much further, and the level moves with Exposure (Camera Raw 19.0.1). Negative
    /// Whites follows no photo level.
    #[test]
    fn hdr_whites_follows_the_photo_level() {
        let render = |whites: f32, p99: f32, exposure: f32, x: f32| {
            let measures = PhotoMeasures {
                p99,
                whites_p99: p99,
                hdr_whites_p99: p99,
                ..Default::default()
            };
            let mut r = Recipe {
                whites,
                exposure,
                ..Default::default()
            };
            r.hdr.enabled = true;
            SceneTone::new(&r, &measures, None).apply([x; 3], [0.; 2], 1., None)[1]
        };
        // Levels 0 and 4 (p99 −1 and 3): +100 at scene 0.3 (log2 gains ~2.16 and ~0.76).
        let dark = render(1., -1., 0., 0.3) / render(0., -1., 0., 0.3);
        let bright = render(1., 3., 0., 0.3) / render(0., 3., 0., 0.3);
        assert!((dark.log2() - 2.16).abs() < 0.03, "{dark}");
        assert!((bright.log2() - 0.76).abs() < 0.03, "{bright}");
        // Exposure +1 moves the level as a 99th percentile a stop brighter does.
        let exposed = render(0.5, -2., 1., 0.3);
        assert!((exposed / render(0.5, -1., 0., 0.3) - 1.).abs() < 1e-4);
        assert_eq!(render(-1., -1., 0., 0.3), render(-1., 3., 0., 0.3));
    }

    /// Positive Whites in HDR gains a color by `L255 = 0.25 R + 0.50 G + 0.25 B` before
    /// the default black toe, so a bright saturated color keeps its exact channel ratios
    /// and matches the gray gain at `L255(colour)`.
    #[test]
    fn hdr_positive_whites_keeps_a_colours_saturation() {
        let measures = PhotoMeasures {
            p99: 0.,
            whites_p99: 0.,
            hdr_whites_p99: 0.,
            ..Default::default()
        };
        let mut r = Recipe {
            whites: 0.5,
            ..Default::default()
        };
        r.hdr.enabled = true;
        let tone = SceneTone::new(&r, &measures, None);
        let colour = [2.4, 1.2, 1.6];
        let out = tone.apply(colour, [0.; 2], 1., None);
        for i in 1..3 {
            let (a, b) = (out[i] / out[0], colour[i] / colour[0]);
            // All channels are above 1.0, where the default black toe is the identity,
            // so channel ratios are preserved exactly.
            assert!((a / b - 1.).abs() < 1e-4, "{out:?}");
        }
        assert!(out[0] > colour[0] * 1.05, "{out:?}");
        let l255 = 0.25 * colour[0] + 0.50 * colour[1] + 0.25 * colour[2];
        let gray = tone.apply([l255; 3], [0.; 2], 1., None)[0];
        assert!(
            (out[0] / colour[0] - gray / l255).abs() < 1e-4,
            "{out:?} {gray}"
        );
    }

    /// Rendered-file negative mask Dehaze keeps 1.0× scaling (so mask `-0.5` matches global
    /// `-0.5` and cancels global `+0.5`), whereas RAW negative mask Dehaze applies Camera
    /// Raw's 1.25× mask factor.
    #[test]
    fn negative_mask_dehaze_scales_only_on_raw_and_hdr() {
        use std::sync::Arc;
        let (w, h) = (32, 32);
        let scene: Vec<[f32; 3]> = (0..w * h)
            .map(|i| if i % w < 16 { [0.08; 3] } else { [0.85; 3] })
            .collect();
        let p = [0.12, 0.10, 0.08];
        let pos = [4., 16.];

        let rendered_haze = Arc::new(haze::Haze::of_rendered(&scene, &scene, w, h));
        let raw_haze = Arc::new(haze::Haze::of(&scene, &scene, w, h));
        let make = |dehaze: f32, haze: Arc<haze::Haze>, rendered: bool| {
            let mut r = Recipe::default();
            r.effects.dehaze = dehaze;
            let measures = PhotoMeasures {
                rendered,
                ..Default::default()
            };
            SceneTone::new(
                &r,
                &measures,
                Some(haze::Dehazing::new(haze, [w as u32, h as u32], 0.)),
            )
        };
        let mut mask_neg = LocalDelta::default();
        mask_neg[slot::DEHAZE] = -0.5;

        // Rendered: mask -0.5 equals global -0.5, and global +0.5 + mask -0.5 cancels to identity.
        let r_global = make(-0.5, rendered_haze.clone(), true).apply_dehaze(p, pos, 1., None);
        let r_mask =
            make(0., rendered_haze.clone(), true).apply_dehaze(p, pos, 1., Some(&mask_neg));
        let r_cancel = make(0.5, rendered_haze, true).apply_dehaze(p, pos, 1., Some(&mask_neg));
        assert_eq!(r_mask, r_global);
        assert_eq!(r_cancel, p);

        // RAW: mask -0.5 equals global -0.625 (1.25×).
        let raw_global = make(-0.625, raw_haze.clone(), false).apply_dehaze(p, pos, 1., None);
        let raw_mask = make(0., raw_haze, false).apply_dehaze(p, pos, 1., Some(&mask_neg));
        assert_eq!(raw_mask, raw_global);
    }
}
