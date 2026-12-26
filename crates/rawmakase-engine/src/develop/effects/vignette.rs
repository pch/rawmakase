//! Lightroom's post-crop vignette, measured against Camera Raw 18.7 and 19.0.1.
//!
//! The mask rises across an ellipse that fills the cropped output frame: Camera Raw's
//! strength is a logistic step in the squared distance `q` from the centre, which Midpoint
//! moves and Feather widens (Feather 100 makes it linear, Feather 0 a hard edge).
//! Roundness bends the ellipse towards a circle or a rounded rectangle.
//!
//! In SDR, Camera Raw places each style at a different pipeline stage:
//! - Highlight Priority (`Style = 1`) runs in S3 on scene-linear ProPhoto RGB after
//!   Exposure and Dehaze, before Shadows/Highlights, Clarity, Whites/Blacks, Contrast,
//!   tone curves and look tables/curves.
//! - Color Priority (`Style = 2`) runs in S4 on linear ProPhoto RGB after S3 and the
//!   profile's look tables / RAW Vibrance, right before the profile tone curve, Contrast,
//!   tone curves and color stage.
//! - Paint Overlay (`Style = 3`) runs at the very end (`spatial_finish_scaled`,
//!   `present.wgsl`, `export_finish.wgsl`), blending linear output towards black or white.
//!
//! Highlight Priority and Color Priority share the same linear-light operator:
//! - Darkening blends Paint Overlay's gain `g_po` with a soft radial gain
//!   `1 / (1 + (2^(5|a|) - 1) * q^(1 + 4 * midpoint))` by `srgb_decode(feather)`, with
//!   Highlights protection keyed on `max(R, G, B) / white` (where `white` is
//!   `2^(exposure + camera_exposure)` for Highlight Priority and `1.0` for Color Priority
//!   and converted negative prints).
//! - Lightening blends linearly towards `white` (where `white` is
//!   `2^(sensor_white + exposure)` for Highlight Priority and `1.0` for Color Priority
//!   and converted negative prints) with opacity `srgb_decode(a) * srgb_decode(mask)`.
use super::{Effects, VignetteStyle};
use crate::color::{OutputSpace, srgb_decode};
use crate::develop::effects::EffectsRendering;

/// Output-frame coordinates of a rendered buffer for evaluating the post-crop vignette
/// inside the per-pixel pipeline (`develop` / `develop.wgsl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VignetteFrame {
    /// Width of the rendered pixel buffer (`samples.width` or `region[2]`).
    pub(crate) buf_width: u32,
    /// Origin `[x0, y0]` of buffer pixel `(0, 0)` within the cropped output frame.
    pub(crate) origin: [u32; 2],
    /// Full cropped output dimensions `[full_w, full_h]`.
    pub(crate) full: [u32; 2],
}
impl VignetteFrame {
    /// Framing for a whole-frame output buffer covering `[0, 0, width, height]`.
    #[cfg_attr(not(feature = "webgpu"), allow(dead_code))]
    pub(crate) fn whole(width: u32, height: u32) -> Self {
        Self {
            buf_width: width,
            origin: [0, 0],
            full: [width, height],
        }
    }
    /// Normalized cropped-frame position `[nx, ny]` in `[-1, 1]^2` for buffer pixel `index`.
    pub(crate) fn normalized(&self, index: usize) -> [f32; 2] {
        let w = self.buf_width.max(1);
        let x = self.origin[0] + index as u32 % w;
        let y = self.origin[1] + index as u32 / w;
        self.normalized_xy(x, y)
    }
    /// Normalized cropped-frame position `[nx, ny]` in `[-1, 1]^2` for output pixel `(x, y)`.
    pub(crate) fn normalized_xy(&self, x: u32, y: u32) -> [f32; 2] {
        [
            ((x as f32 + 0.5) / self.full[0].max(1) as f32 - 0.5) * 2.,
            ((y as f32 + 0.5) / self.full[1].max(1) as f32 - 0.5) * 2.,
        ]
    }
}

/// The scene value, in an HDR master's linear light through a linear profile, that
/// Highlight Priority lightens an HDR master towards: fitted on Camera Raw 18.7's HDR
/// renders of gray tiles from 0.03 to 8 times white at Amount +50, where it is 14.4
/// (13.5–15.2) up to twice white and 14.9–15.2 at 4 and 8 times.
const HDR_SCENE_WHITE: f32 = 14.4;

/// A photo's HDR response to a neutral and its inverse, in log2 on both axes: what
/// Highlight Priority exposes through in an HDR master.
pub(crate) struct HdrResponse {
    outputs: Vec<f32>,
}
const RESPONSE_FIRST: f32 = -20.;
const RESPONSE_STEP: f32 = 1. / 16.;
const RESPONSE_SAMPLES: usize = 30 * 16 + 1;
impl HdrResponse {
    /// From `render`, what the master renders a neutral of scene value `x` as
    /// (`pipeline::hdr_neutral_response`); made non-decreasing so that it inverts.
    pub(crate) fn new(render: impl Fn(f32) -> f32) -> Self {
        let mut previous = f32::NEG_INFINITY;
        let outputs = (0..RESPONSE_SAMPLES)
            .map(|k| {
                let x = (RESPONSE_FIRST + k as f32 * RESPONSE_STEP).exp2();
                previous = previous.max(render(x).max(f32::MIN_POSITIVE).log2());
                previous
            })
            .collect();
        Self { outputs }
    }
    /// The identity, as a linear profile's curve renders in HDR.
    #[cfg(test)]
    pub(crate) fn identity() -> Self {
        Self::new(|x| x)
    }
    /// The output for scene value `x`; along the end samples' slope beyond them.
    pub(crate) fn render(&self, x: f32) -> f32 {
        if x.is_nan() || x <= 0. {
            return 0.;
        }
        let f = (x.log2() - RESPONSE_FIRST) / RESPONSE_STEP;
        let last = self.outputs.len() - 1;
        let i = (f.floor().max(0.) as usize).min(last - 1);
        let t = f - i as f32;
        (self.outputs[i] + (self.outputs[i + 1] - self.outputs[i]) * t).exp2()
    }
    /// The smallest scene value [`Self::render`] takes to `y`.
    pub(crate) fn scene(&self, y: f32) -> f32 {
        if y.is_nan() || y <= 0. {
            return 0.;
        }
        let ly = y.log2();
        let o = &self.outputs;
        let last = o.len() - 1;
        let i = o.partition_point(|&v| v < ly).clamp(1, last);
        let (a, b) = (o[i - 1], o[i]);
        let t = if b > a { (ly - a) / (b - a) } else { 0. };
        (RESPONSE_FIRST + ((i - 1) as f32 + t) * RESPONSE_STEP).exp2()
    }
}

/// The share of a full black overlay that an amount (0 to 1) of darkening applies.
fn darkening(amount: f32) -> f32 {
    1. - srgb_decode(1. - amount)
}

/// A post-crop vignette prepared for one output size: the mask's shape and the style's
/// operator. The GPU develop and finish passes receive the same fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PostCropVignette {
    /// −1 (darken) to 1 (lighten).
    pub(crate) amount: f32,
    pub(crate) style: VignetteStyle,
    /// Highlights' protection of bright pixels, already zero where Lightroom ignores it.
    pub(crate) highlights: f32,
    /// Horizontal and vertical scale of the normalized position; Roundness above zero
    /// turns the frame's ellipse towards a circle.
    pub(crate) scale: [f32; 2],
    /// Exponent of the distance: 2 for an ellipse, higher towards a rectangle.
    pub(crate) power: f32,
    /// Logit of the squared distance where the mask is one half.
    pub(crate) midpoint: f32,
    /// Width of the step, in logits of the squared distance.
    pub(crate) feather: f32,
    /// Exponent of `q` in the soft-feather darkening term (`1 + 4 * raw_midpoint`).
    pub(crate) soft_power: f32,
    /// Blend weight from Paint Overlay gain to soft radial gain (`srgb_decode(raw_feather)`).
    pub(crate) feather_blend: f32,
}
impl PostCropVignette {
    /// Whether `e` has an active Highlight Priority or Color Priority vignette that runs
    /// inside the SDR per-pixel pipeline (`S3` / `S4`).
    pub(crate) fn is_pipeline_active(e: &Effects) -> bool {
        e.vignette != 0. && e.vignette_style != VignetteStyle::PaintOverlay
    }
    /// Whether `e` has an active Highlight Priority or Color Priority darkening vignette
    /// that runs inside the HDR per-pixel pipeline (`S3` / `S4`). HDR lightening and
    /// Paint Overlay run in [`super::hdr_spatial_finish`].
    pub(crate) fn is_hdr_pipeline_active(e: &Effects) -> bool {
        e.vignette < 0. && e.vignette_style != VignetteStyle::PaintOverlay
    }
    /// Whether `e` has an active vignette that runs in [`super::hdr_spatial_finish`]:
    /// Paint Overlay (either sign) or Highlight/Color Priority lightening.
    pub(crate) fn is_hdr_spatial_active(e: &Effects) -> bool {
        e.vignette != 0. && !Self::is_hdr_pipeline_active(e)
    }
    /// Whether `e` has an active Paint Overlay vignette that runs in the spatial finish
    /// pass at the end of the SDR pipeline.
    pub(crate) fn is_paint_overlay_active(e: &Effects) -> bool {
        e.vignette != 0. && e.vignette_style == VignetteStyle::PaintOverlay
    }
    /// The vignette of `e` on an output of `size` pixels, or `None` when inactive.
    pub(crate) fn new(e: &Effects, size: [u32; 2]) -> Option<Self> {
        if e.vignette == 0. {
            return None;
        }
        let roundness = e.vignette_roundness;
        let (scale, power) = if roundness >= 0. {
            // The aspect ratio of the ellipse, from the frame's (Roundness 0) to a circle
            // (100), keeping the corners at the mask's full strength.
            let aspect = (size[0] as f32 / size[1].max(1) as f32).powf(0.92 * roundness);
            let x = (2. * aspect * aspect / (1. + aspect * aspect)).sqrt();
            ([x, x / aspect], 2.)
        } else {
            ([1., 1.], 2. / (1. + 0.95 * roundness))
        };
        let half = 0.5 * (1.27 * (e.vignette_midpoint - 0.5)).exp();
        Some(Self {
            amount: e.vignette,
            style: e.vignette_style,
            highlights: e.vignette_highlight_protection(),
            scale,
            power,
            midpoint: (half / (1. - half)).ln(),
            feather: e.vignette_feather.max(0.005),
            soft_power: 1. + 4. * e.vignette_midpoint,
            feather_blend: srgb_decode(e.vignette_feather.clamp(0., 1.)),
        })
    }
    /// The Paint Overlay vignette of `e` on an output of `size` pixels, or `None` when
    /// inactive or handled earlier in the pipeline.
    pub(crate) fn paint_overlay(e: &Effects, size: [u32; 2]) -> Option<Self> {
        Self::is_paint_overlay_active(e)
            .then(|| Self::new(e, size))
            .flatten()
    }
    /// Squared superellipse distance `q` in `[1e-6, 1 - 1e-6]` and logistic mask in `[0, 1]`
    /// at a position normalized to `-1..1` across the cropped output frame.
    pub(crate) fn radial(&self, nx: f32, ny: f32) -> (f32, f32) {
        let q = (((nx * self.scale[0]).abs().powf(self.power)
            + (ny * self.scale[1]).abs().powf(self.power))
            / 2.)
            .clamp(1e-6, 1. - 1e-6);
        let z = (((q / (1. - q)).ln() - self.midpoint) / self.feather).clamp(-40., 40.);
        (q, 1. / (1. + (-z).exp()))
    }
    /// The mask, 0 to 1, at a position normalized to −1..1 across the output.
    pub(crate) fn mask(&self, nx: f32, ny: f32) -> f32 {
        self.radial(nx, ny).1
    }
    /// Linear darkening gain of Highlight Priority and Color Priority before Highlights
    /// protection, matching Camera Raw 19.0.1 across Midpoint, Feather and Amount.
    pub(crate) fn darkening_gain(&self, q: f32, mask: f32) -> f32 {
        let x = self.amount.abs();
        let g_po = 1. - darkening(x) * (1. - srgb_decode(1. - mask));
        let g_soft = 1. / (1. + ((5. * x).exp2() - 1.) * q.powf(self.soft_power));
        g_po * (1. - self.feather_blend) + g_soft * self.feather_blend
    }
    /// Uniform scalar darkening gain of Highlight Priority / Color Priority on `p`,
    /// including Highlights protection keyed on `max(R, G, B) / white`.
    pub(crate) fn darkening_gain_for(&self, p: [f32; 3], q: f32, mask: f32, white: f32) -> f32 {
        let mut gain = self.darkening_gain(q, mask);
        if self.highlights > 0. {
            let peak = p[0].max(p[1]).max(p[2]);
            let y_rel = peak / white.max(1e-4);
            let recover = self.highlights * ((y_rel - 0.18) / 0.82).clamp(0., 1.);
            gain += (1. - gain) * recover;
        }
        gain
    }
    /// Linear lightening blend opacity `srgb_decode(amount) * srgb_decode(mask)`.
    pub(crate) fn lightening_opacity(&self, mask: f32) -> f32 {
        srgb_decode(self.amount) * srgb_decode(mask)
    }
    /// Highlight Priority or Color Priority operator on linear ProPhoto RGB (`p`), where
    /// `white` is `2^(sensor_white + exposure)` (lightening) or
    /// `2^(exposure + camera_exposure)` (darkening Highlights protection) for Highlight
    /// Priority, and `1.0` for Color Priority and converted negative prints.
    pub(crate) fn apply_linear(&self, p: [f32; 3], q: f32, mask: f32, white: f32) -> [f32; 3] {
        if self.amount > 0. {
            let opacity = self.lightening_opacity(mask);
            p.map(|v| v + (white - v) * opacity)
        } else {
            let gain = self.darkening_gain_for(p, q, mask, white);
            p.map(|v| v * gain)
        }
    }
    /// Paint Overlay on a pixel encoded in `space` at `mask`. Decodes and encodes with
    /// `space`'s curve; the slider and mask mappings stay in sRGB as measured on Camera Raw.
    pub(crate) fn apply_paint_overlay(
        &self,
        encoded: [f32; 3],
        mask: f32,
        space: OutputSpace,
    ) -> [f32; 3] {
        let b = encoded.map(|v| space.decode(v.clamp(0., 1.)));
        let x = self.amount.abs();
        let linear = if self.amount > 0. {
            let opacity = srgb_decode(x) * srgb_decode(mask);
            b.map(|v| v + (1. - v) * opacity)
        } else {
            self.paint_darken(b, x, mask)
        };
        linear.map(|v| space.encode(v.clamp(0., 1.)))
    }
    /// An HDR master's linear pixel (1 = graphics white, not negative, unclipped) with
    /// the post-sharpening spatial vignette applied at `mask`, as Camera Raw renders it
    /// (docs/hdr.md#vignette-and-grain).
    ///
    /// Highlight Priority and Color Priority darkening (with `Highlights` protection)
    /// run earlier in the HDR pipeline (`CurveSet::set_vignette` in S3 and
    /// `CameraProfile::finish_hdr_with` in S4; see [`Self::is_hdr_pipeline_active`]).
    /// `hdr_spatial_finish` calls this method only when [`Self::is_hdr_spatial_active`]:
    /// - darkening by Paint Overlay is a linear gain of the output;
    /// - lightening by Paint Overlay and Color Priority blends towards graphics white,
    ///   which darkens light above it, and by Highlight Priority blends the scene
    ///   towards [`HDR_SCENE_WHITE`] through `tone`, the photo's HDR response.
    ///
    /// The Highlight/Color Priority darkening arm below is retained only for direct
    /// unit-test comparisons; production HDR renders dispatch those through S3/S4.
    pub(crate) fn apply_hdr(&self, p: [f32; 3], mask: f32, tone: &HdrResponse) -> [f32; 3] {
        let x = self.amount.abs();
        let out = match (self.style, self.amount > 0.) {
            (VignetteStyle::PaintOverlay, false) => self.paint_darken(p, x, mask),
            (_, false) => {
                let shape = 1.7625 + 0.6875 * x * x;
                let gain = 1. - 0.97 * darkening(x) * (1. - (1. - mask).powf(shape));
                if self.style == VignetteStyle::HighlightPriority {
                    // As the gain the response gives the pixel's scene, so that a value
                    // the response doesn't reach (above a flat shoulder of the curve,
                    // raised by Contrast) keeps its light as the gain nears 1.
                    p.map(|v| {
                        let scene = tone.scene(v);
                        let at = tone.render(scene);
                        if at > 0. {
                            v * tone.render(scene * gain) / at
                        } else {
                            v * gain
                        }
                    })
                } else {
                    p.map(|v| v * gain)
                }
            }
            (VignetteStyle::HighlightPriority, true) => {
                let opacity = 1.1 * srgb_decode(x) * srgb_decode(mask);
                // As the light the response adds to the pixel's scene, for the same
                // reason.
                p.map(|v| {
                    let scene = tone.scene(v);
                    v + tone.render(scene + (HDR_SCENE_WHITE - scene) * opacity)
                        - tone.render(scene)
                })
            }
            (_, true) => {
                let opacity = srgb_decode(x) * srgb_decode(mask);
                p.map(|v| v + (1. - v) * opacity)
            }
        };
        out.map(|v| v.max(0.))
    }
    fn paint_darken(&self, b: [f32; 3], amount: f32, mask: f32) -> [f32; 3] {
        let gain = 1. - darkening(amount) * (1. - srgb_decode(1. - mask));
        b.map(|v| v * gain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn vignette(
        style: VignetteStyle,
        amount: f32,
        edit: impl Fn(&mut Effects),
    ) -> PostCropVignette {
        let mut e = Effects {
            vignette: amount,
            vignette_style: style,
            ..Default::default()
        };
        edit(&mut e);
        PostCropVignette::new(&e, [970, 742]).unwrap()
    }
    /// An HDR master's vignette as Camera Raw 18.7 renders gray tiles through a linear
    /// profile (docs/hdr.md#vignette-and-grain): darkening is the same gain at every
    /// level from a tenth of white to eight times it, in every style; Paint Overlay and
    /// Color Priority lighten towards graphics white, darkening light above it (Amount
    /// +50 at a mask where 0.025 becomes 0.139: 8 becomes 7.2); Highlight Priority
    /// lightens towards 14.4.
    #[test]
    fn an_hdr_vignette_renders_light_above_white_as_camera_raw_does() {
        use VignetteStyle::*;
        let tone = HdrResponse::identity();
        for style in [PaintOverlay, HighlightPriority, ColorPriority] {
            let v = vignette(style, -0.5, |_| ());
            let mask = v.mask(0.85, 0.85);
            let gain = |x: f32| v.apply_hdr([x; 3], mask, &tone)[1] / x;
            let g = gain(0.1);
            assert!(g < 0.8, "{style:?} {g}");
            for x in [0.5, 1., 2., 8.] {
                assert!(
                    (gain(x) / g - 1.).abs() < 1e-3,
                    "{style:?} {x}: {}",
                    gain(x)
                );
            }
        }
        // HDR Highlight/Color Priority darkening preserves the Camera Raw 18.7 HDR gain
        // operator (corner limit approaches 0.03 at Amount -1, default Midpoint/Feather).
        for style in [HighlightPriority, ColorPriority] {
            let v = vignette(style, -1., |_| ());
            let corner_mask = v.mask(1., 1.);
            let corner_gain = v.apply_hdr([1.; 3], corner_mask, &tone)[1];
            assert!(
                (corner_gain - 0.03).abs() < 1e-3,
                "{style:?} corner gain={corner_gain}"
            );
            let edge_mask = v.mask(1., 0.);
            let expected_edge = 1. - 0.97 * (1. - (1. - edge_mask).powf(2.45));
            let edge_gain = v.apply_hdr([1.; 3], edge_mask, &tone)[1];
            assert!(
                (edge_gain - expected_edge).abs() < 1e-5,
                "{style:?} edge gain={edge_gain} expected={expected_edge}"
            );
        }
        for style in [PaintOverlay, ColorPriority] {
            let v = vignette(style, 0.5, |_| ());
            // The mask whose opacity takes 0.025 to 0.139.
            let mask = (0.1..1.).step_by_mask(|m| v.apply_hdr([0.025; 3], m, &tone)[1], 0.139);
            let at = |x: f32| v.apply_hdr([x; 3], mask, &tone)[1];
            assert!((at(1.) - 1.).abs() < 1e-5);
            assert!((at(8.) - 7.18).abs() < 0.05, "{}", at(8.));
            assert!(at(0.5) > 0.55);
        }
        let v = vignette(HighlightPriority, 0.5, |_| ());
        let opacity = 1.1 * srgb_decode(0.5) * srgb_decode(0.6);
        for x in [0.1, 1., 4.] {
            let out = v.apply_hdr([x; 3], 0.6, &tone)[1];
            let white = (out - x) / opacity + x;
            assert!((white - 14.4).abs() < 0.05, "{x}: {white}");
        }
        // Through a curve, Highlight Priority exposes the scene: a gain of the scene,
        // not of the output.
        let curved = HdrResponse::new(|x| x.sqrt());
        let v = vignette(HighlightPriority, -0.5, |_| ());
        let mask = v.mask(0.85, 0.85);
        let out = v.apply_hdr([1.; 3], mask, &curved)[1];
        let flat = v.apply_hdr([1.; 3], mask, &tone)[1];
        assert!((out - flat.sqrt()).abs() < 1e-3, "{out} {flat}");
        // A response with a flat shoulder: a value above it, which it doesn't reach,
        // keeps its light under a vignette that changes nothing there.
        let shoulder = HdrResponse::new(|x| x.min(16.));
        for amount in [-0.5, 0.5] {
            let v = vignette(HighlightPriority, amount, |_| ());
            let out = v.apply_hdr([22.; 3], 1e-12, &shoulder)[1];
            assert!((out - 22.).abs() < 1e-3, "{amount}: {out}");
        }
        // The response inverts.
        for x in [1e-4, 0.03, 0.5, 1., 7., 300.] {
            assert!(
                (curved.scene(curved.render(x)) / x - 1.).abs() < 1e-3,
                "{x}"
            );
        }
    }
    /// The mask in `self` at which `f` reaches `target`, `f` rising with the mask.
    trait StepByMask {
        fn step_by_mask(self, f: impl Fn(f32) -> f32, target: f32) -> f32;
    }
    impl StepByMask for std::ops::Range<f64> {
        fn step_by_mask(self, f: impl Fn(f32) -> f32, target: f32) -> f32 {
            let (mut lo, mut hi) = (self.start as f32, self.end as f32);
            for _ in 0..40 {
                let mid = 0.5 * (lo + hi);
                if f(mid) < target { lo = mid } else { hi = mid }
            }
            0.5 * (lo + hi)
        }
    }
    #[test]
    fn mask_has_camera_raw_shape() {
        use VignetteStyle::PaintOverlay;
        let v = vignette(PaintOverlay, -0.6, |_| ());
        // Camera Raw 18.7 on the synthetic chart: nothing in the middle, half strength at
        // the edges' midpoints, full strength in the corners, 0.09 at 70% of the way out.
        for ((x, y), expected) in [
            ((0., 0.), 0.),
            ((1., 0.), 0.5),
            ((0., 1.), 0.5),
            ((0.7, 0.), 0.092),
            ((0.99, 0.99), 1.),
        ] {
            let mask = v.mask(x, y);
            assert!((mask - expected).abs() < 0.01, "({x}, {y}): {mask}");
        }
        // Feather 100 is linear in the squared distance; Feather 0 a hard edge.
        let soft = vignette(PaintOverlay, -0.6, |e| e.vignette_feather = 1.);
        assert!((soft.mask(0.5, 0.) - 0.125).abs() < 0.005);
        let hard = vignette(PaintOverlay, -0.6, |e| e.vignette_feather = 0.);
        assert!(hard.mask(0.97, 0.) < 0.01 && hard.mask(1., 0.2) > 0.99);
        // Midpoint 0 moves half strength in to 73% of the way out; Roundness 100 makes
        // a circle, reaching the short sides' middle sooner than the long sides'.
        let wide = vignette(PaintOverlay, -0.6, |e| e.vignette_midpoint = 0.);
        assert!((wide.mask(0.73, 0.) - 0.5).abs() < 0.03);
        let round = vignette(PaintOverlay, -0.6, |e| e.vignette_roundness = 1.);
        assert!(round.mask(0.9, 0.) > 0.5 && round.mask(0., 1.) < 0.3);
    }
    #[test]
    fn linear_and_paint_overlay_operators_match_camera_raw() {
        use VignetteStyle::*;
        // Paint Overlay at edge midpoint (mask = 0.5) on gray (0.38) and white (0.94):
        let po_dark = vignette(PaintOverlay, -0.6, |_| ());
        let mask = po_dark.mask(1., 0.);
        let g = srgb_decode(po_dark.apply_paint_overlay([0.38; 3], mask, OutputSpace::Srgb)[1])
            / srgb_decode(0.38);
        let w = srgb_decode(po_dark.apply_paint_overlay([0.94; 3], mask, OutputSpace::Srgb)[1])
            / srgb_decode(0.94);
        assert!(
            (g / 0.32 - 1.).abs() < 0.02 && (w / 0.32 - 1.).abs() < 0.02,
            "{g} {w}"
        );

        let po_light = vignette(PaintOverlay, 0.6, |_| ());
        let g = srgb_decode(po_light.apply_paint_overlay([0.38; 3], mask, OutputSpace::Srgb)[1])
            / srgb_decode(0.38);
        let w = srgb_decode(po_light.apply_paint_overlay([0.94; 3], mask, OutputSpace::Srgb)[1])
            / srgb_decode(0.94);
        assert!(
            (g / 1.485 - 1.).abs() < 0.02 && (w / 1.010 - 1.).abs() < 0.02,
            "{g} {w}"
        );

        // Highlight / Color Priority linear darkening at corner and edge midpoint (-60, default m50 f50):
        // Camera Raw 19.0.1 measured: corner = 0.1315 (-2.927 EV), edge_x = 0.3681 (-1.442 EV).
        let hp = vignette(HighlightPriority, -0.6, |_| ());
        let (qc, mc) = hp.radial(1., 1.);
        let (qe, me) = hp.radial(1., 0.);
        assert!((hp.darkening_gain(qc, mc) - 0.1315).abs() < 0.002);
        assert!((hp.darkening_gain(qe, me) - 0.3681).abs() < 0.005);

        // Highlights 80 protects bright pixels (max RGB = 0.90) without changing 0.18 mid-gray.
        let hp_hl = vignette(HighlightPriority, -0.6, |e| e.vignette_highlights = 0.8);
        let mid_plain = hp.apply_linear([0.18; 3], qe, me, 1.0)[1] / 0.18;
        let mid_prot = hp_hl.apply_linear([0.18; 3], qe, me, 1.0)[1] / 0.18;
        let hi_prot = hp_hl.apply_linear([0.90, 0.30, 0.05], qc, mc, 1.0);
        assert!((mid_prot - mid_plain).abs() < 1e-6);
        assert!(hi_prot[0] / 0.90 > 0.7 && (hi_prot[1] / 0.30 - hi_prot[0] / 0.90).abs() < 1e-5);
    }
}
