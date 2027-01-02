//! AI Denoise in rendering: the photo's AI source, resolved and immutable, blended with
//! the plain image by Amount before Color and luminance noise reduction
//! (docs/rendering-quality.md#ai-denoise). The engine never computes or fetches
//! the source: the Develop session or the export hands it over.
use crate::camera_data::CameraImage;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;
use std::sync::Arc;

/// A photo's AI source: either AI Denoise (same dimensions as `plain`, highlights
/// recovered on its own) or AI Upscale (2× dimensions, already highlight-recovered).
/// Mutual exclusion is enforced by the enum itself. Each published result is a new
/// source (`Arc::ptr_eq`), so caches keyed by it see the change.
#[derive(Clone)]
pub struct AiSource(Kind);

#[derive(Clone)]
enum Kind {
    Denoise(Arc<CameraImage>),
    Upscale(Arc<CameraImage>),
}

/// How Remove Chromatic Aberration renders with AI Denoise's result, for the identity of
/// previews that show both: changed whenever that changes, so they are made again.
///
/// 1: measured on AI Denoise's result.
pub fn ca_rendered_with_ai() -> &'static str {
    "ca1"
}

impl AiSource {
    /// Recovers the highlights of `image`, the assembled AI Denoise source
    /// (`rawmakase_decode::ai::denoise::assemble`), in its own buffer; its
    /// unrecovered pixels are let go.
    ///
    /// Remove Chromatic Aberration's measurement is made on `image` itself, and renders
    /// with this source use it in place of the plain image's: at high ISO noise hides
    /// the color fringes from a measurement of the plain image, and denoising then
    /// shows them. It is made here, before highlights are recovered and before any
    /// reduced copy exists, as [`crate::lens::auto_ca::prime`] asks (0.1 s at 24 MP).
    pub fn recover(mut image: CameraImage, cancel: Cancel<'_>) -> Result<Self> {
        image.metadata.lateral_ca = Default::default();
        crate::lens::auto_ca::prime(&image);
        cancel.check("Render superseded")?;
        let image = super::quality::with_recovered(image, cancel)?;
        Ok(Self(Kind::Denoise(super::quality::recovered(
            &image, cancel,
        )?)))
    }
    /// Wraps an assembled 2× AI Upscale base image (`rawmakase_decode::ai::upscale::assemble`).
    pub fn upscale(image: Arc<CameraImage>) -> Self {
        Self(Kind::Upscale(image))
    }
    /// Whether this source carries an AI Denoise result.
    pub fn is_denoise(&self) -> bool {
        matches!(self.0, Kind::Denoise(_))
    }
    /// Whether this source carries a 2× AI Upscale result.
    pub fn is_upscale(&self) -> bool {
        matches!(self.0, Kind::Upscale(_))
    }
    /// The underlying image (1× recovered for Denoise, 2× base for Upscale).
    pub fn image(&self) -> &Arc<CameraImage> {
        match &self.0 {
            Kind::Denoise(img) | Kind::Upscale(img) => img,
        }
    }
    /// This source reduced as [`crate::develop::preview`] reduces its photo to
    /// `max`, so it fits the reduced photo. Box reduction and the blend match apart
    /// from below-black clipping before reduction and the highlight recovery the
    /// reduced photo makes on its own.
    pub fn reduced(&self, max: u32) -> Self {
        let inner = self.image();
        let reduced = super::pipeline::preview_source((&**inner).into(), max);
        if (reduced.width, reduced.height) == (inner.width, inner.height) {
            return self.clone();
        }
        let img = Arc::new(reduced);
        match self.0 {
            Kind::Denoise(_) => Self(Kind::Denoise(img)),
            Kind::Upscale(_) => Self(Kind::Upscale(img)),
        }
    }
    /// This source with AI-detected film dust healed as `recipe` asks of `photo`,
    /// the photo it belongs to: what a render blends in place of it. Only applies to
    /// AI Denoise sources; AI Upscale swaps the base image before dust healing.
    pub fn healed(
        &self,
        photo: &CameraImage,
        recipe: &crate::model::recipe::Recipe,
        cancel: Cancel<'_>,
    ) -> Result<Self> {
        use super::retouch::{film_dust, infrared};
        let Kind::Denoise(inner) = &self.0 else {
            return Ok(self.clone());
        };
        if !self.fits(photo) || film_dust::applies(photo, &recipe.film_dust).is_none() {
            return Ok(self.clone());
        }
        let ir_key = infrared::applies(photo, &recipe.infrared_dust);
        film_dust::cleaned(inner, inner, &recipe.film_dust, ir_key, cancel)
            .map(|img| Self(Kind::Denoise(img)))
    }
    /// [`Self::healed`] as a render or a heal has already made it, without waiting,
    /// for the interface's thread: `None` until one has.
    pub fn healed_now(
        &self,
        photo: &CameraImage,
        recipe: &crate::model::recipe::Recipe,
    ) -> Option<Self> {
        use super::retouch::{film_dust, infrared};
        let Kind::Denoise(inner) = &self.0 else {
            return Some(self.clone());
        };
        let key = match film_dust::applies(photo, &recipe.film_dust) {
            Some(key) if self.fits(photo) => key,
            _ => return Some(self.clone()),
        };
        let ir_key = infrared::applies(photo, &recipe.infrared_dust);
        film_dust::kept(inner, inner, &key, ir_key).map(|img| Self(Kind::Denoise(img)))
    }
    /// Whether this source belongs to `plain`'s frame: 1:1 for Denoise, 2:1 for
    /// Upscale; a result for another photo, or for a draft, is never rendered.
    pub fn fits(&self, plain: &CameraImage) -> bool {
        if plain.fast {
            return false;
        }
        match &self.0 {
            Kind::Denoise(img) => img.width == plain.width && img.height == plain.height,
            Kind::Upscale(img) => {
                img.width == plain.width.saturating_mul(2)
                    && img.height == plain.height.saturating_mul(2)
            }
        }
    }
    /// Whether this source is an AI Denoise result matching `plain`.
    pub fn fits_denoise(&self, plain: &CameraImage) -> bool {
        self.is_denoise() && self.fits(plain)
    }
    /// Whether this source is a 2× AI Upscale result matching `plain`.
    pub fn fits_upscale(&self, plain: &CameraImage) -> bool {
        self.is_upscale() && self.fits(plain)
    }
}
impl PartialEq for AiSource {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Kind::Denoise(a), Kind::Denoise(b)) | (Kind::Upscale(a), Kind::Upscale(b)) => {
                Arc::ptr_eq(a, b)
            }
            _ => false,
        }
    }
}
impl std::fmt::Debug for AiSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Kind::Denoise(img) => write!(f, "AiSource::Denoise({:p})", Arc::as_ptr(img)),
            Kind::Upscale(img) => write!(f, "AiSource::Upscale({:p})", Arc::as_ptr(img)),
        }
    }
}

/// Resolves the effective base image and downstream AI Denoise source at the top of
/// every engine entry point (before `Geometry::new` and `quality::resolve`).
///
/// When `r` renders AI Upscale (with `Panel::Detail` on) and `ai` carries a matching
/// 2× [`AiSource::upscale`] image, this primes 1× auto lateral CA on `plain` (shared
/// into the 2× image via `Arc<OnceLock>`) if `lens_ca` is active, then swaps to the
/// 2× image and clears `ai` to `None` so downstream AI Denoise stages see nothing.
pub fn effective_base<'a>(
    plain: &'a CameraImage,
    r: &crate::model::recipe::Recipe,
    ai: Option<&'a AiSource>,
) -> (&'a CameraImage, Option<&'a AiSource>) {
    let rendered = r.as_rendered();
    if let Some(source) = ai
        && source.fits_upscale(plain)
        && rendered.ai_upscale.renders()
    {
        if rendered.lens_ca {
            crate::lens::auto_ca::prime(plain);
        }
        return (source.image().as_ref(), None);
    }
    // Never forward an Upscale source to downstream AI Denoise stages.
    let denoise_ai = ai.filter(|a| a.is_denoise());
    (plain, denoise_ai)
}

/// The AI source and how much of it the photo renders.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AiBlend {
    pub source: AiSource,
    /// 0–1, above 0.
    pub amount: f32,
}
/// How much of the AI source's luminance change an Amount keeps: Camera Raw 18.7's
/// Denoise records the blend it applies (`BlendParams`) as 0.4375 at 25, 0.70 at 50 and
/// 1 at 100 (docs/rendering-quality.md#ai-denoise), read here as luminance's, linearly
/// between them and from 0. Its color is the AI source's at every Amount: Camera Raw's
/// renders at 50 keep almost no color noise, about as little as at 100 (#802).
const LUMA_WEIGHTS: [(f32, f32); 4] = [(0., 0.), (0.25, 0.4375), (0.5, 0.7), (1., 1.)];
/// AI source values (of white) below which a pixel's color is too uncertain to scale:
/// there a neutral luminance delta is added instead of scaling channels.
const DARKEST: f32 = 1e-4;

/// The weight at Amount `a` of the piecewise linear `curve`.
fn weight(curve: &[(f32, f32); 4], a: f32) -> f32 {
    let a = a.clamp(0., 1.);
    curve.windows(2).find(|w| a <= w[1].0).map_or(1., |w| {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        y0 + (a - x0) / (x1 - x0) * (y1 - y0)
    })
}

impl AiBlend {
    /// The AI source with its luminance moved toward the plain recovered image's by
    /// Amount: each pixel keeps the AI source's color (its channels are scaled
    /// together) and takes the blended luminance `(R + 2G + B) / 4` of the already
    /// white-balanced camera pixels. Mixing channels directly would bring the plain
    /// image's color noise back; weighting green twice matches the sensor's density
    /// and avoids amplifying noisier red/blue channels. In deep shadows where the AI
    /// luminance is too small to scale safely, neutral luminance is blended instead
    /// of raw channels so deep-shadow color noise does not return. At Amount 1 the
    /// AI source itself. Lateral chromatic aberration is the AI source's measurement
    /// at every Amount ([`AiSource::recover`]).
    pub(crate) fn apply(&self, plain: &Arc<CameraImage>) -> Arc<CameraImage> {
        let ai = self.source.image();
        if self.amount >= 1. {
            return ai.clone();
        }
        let wl = weight(&LUMA_WEIGHTS, self.amount);
        // `CameraImage::pixels` are already white-balanced (`raw[c] * metadata.wb[c]`).
        let luma = |v: &[f32; 3]| (v[0] + 2. * v[1] + v[2]) * 0.25;
        let pixels = plain
            .pixels
            .par_iter()
            .zip(ai.pixels.par_iter())
            .map(|(p, q)| {
                let (lp, lq) = (luma(p), luma(q));
                // Project any mixed-sign below-black channels of `q` (from un-denoised
                // highlight rings or partial tiles) into `[0, ∞)` at constant luminance
                // `lq_pos = lq.max(0.)` so `luma(q_nn) == lq_pos` and `0 <= q_nn[c] <= 4 * lq_pos`
                // hold in every branch. Fast path (`lowest >= 0.`) is unchanged.
                let (q_nn, lq_pos, lq_target) =
                    if !(lq.is_finite() && q.iter().all(|v| v.is_finite())) {
                        ([0.; 3], 0., 0.)
                    } else {
                        let lowest = q[0].min(q[1]).min(q[2]);
                        if lowest >= 0. {
                            (*q, lq, lq)
                        } else if lq <= 0. {
                            ([0.; 3], 0., lq)
                        } else {
                            let keep = lq / (lq - lowest);
                            (q.map(|v| (lq + (v - lq) * keep).max(0.)), lq, lq)
                        }
                    };
                let target = (wl * lq_target + (1. - wl) * lp).max(0.);
                if target <= lq_pos {
                    // Darkening (or unchanged): multiplicative attenuation `k` is in
                    // `[0, 1]`, so scaling is bounded down to `lq_pos == 0` and preserves
                    // both AI hue and exact target luminance even on colored shadows.
                    if lq_pos > 0. {
                        let k = target / lq_pos;
                        q_nn.map(|v| (v * k).max(0.))
                    } else {
                        [0.; 3]
                    }
                } else if lq_pos >= DARKEST {
                    let k = target / lq_pos;
                    if k.is_finite() {
                        q_nn.map(|v| (v * k).max(0.))
                    } else {
                        q_nn.map(|v| if v > 0. { f32::INFINITY } else { 0. })
                    }
                } else {
                    // Brightening below `DARKEST`: smoothly blend multiplicative gain
                    // (`alpha = lq_pos / DARKEST`) with neutral luminance addition
                    // (`1 - alpha`). `lq_pos` cancels in `alpha * (q_nn / lq_pos) =
                    // q_nn / DARKEST`, and `neutral_w > 0` avoids `0.0 * Inf = NaN`
                    // while keeping the transition across `DARKEST` continuous, bounded,
                    // free of raw channel color noise, and exact in luminance.
                    let dl = (target - lq_pos).max(0.);
                    let neutral_w = 1. - lq_pos / DARKEST;
                    q_nn.map(|v| (v + dl * (v / DARKEST + neutral_w)).max(0.))
                }
            })
            .collect();
        Arc::new(CameraImage {
            recovered: Default::default(),
            width: plain.width,
            height: plain.height,
            pixels,
            metadata: crate::camera_data::Metadata {
                lateral_ca: ai.metadata.lateral_ca.clone(),
                ..plain.metadata.clone()
            },
            fast: plain.fast,
            scale_factor: plain.scale_factor,
            scale_clipped: plain.scale_clipped,
            hdr: Default::default(),
            infrared: Default::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::Metadata;
    use crate::develop::recipe::RenderedRecipe;
    use crate::develop::retouch::RetouchCache;
    use crate::model::{ai_denoise::AiDenoise, recipe::Recipe};
    use std::sync::atomic::AtomicBool;

    fn image(pixel: [f32; 3]) -> CameraImage {
        CameraImage {
            recovered: Default::default(),
            width: 24,
            height: 16,
            pixels: (0..24 * 16)
                .map(|i| pixel.map(|v| v * (0.9 + (i % 5) as f32 * 0.05)))
                .collect(),
            metadata: Metadata {
                width: 24,
                height: 16,
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    }

    /// The AI source is recovered on its own: an unclipped pixel with unequal channels
    /// above a quarter of white gets its own recovery, not the plain image's.
    #[test]
    fn the_ai_source_is_recovered_on_its_own() {
        let plain = image([0.8, 0.5, 0.3]);
        let ai = image([0.78, 0.48, 0.32]);
        let expected = crate::develop::quality::recover_highlights(&ai, Cancel::NEVER).unwrap();
        let source = AiSource::recover(ai, Cancel::NEVER).unwrap();
        assert_eq!(source.image().pixels, expected.pixels);
        let plain_recovered =
            crate::develop::quality::recover_highlights(&plain, Cancel::NEVER).unwrap();
        assert_ne!(source.image().pixels, plain_recovered.pixels);
    }

    /// Remove Chromatic Aberration is measured on the AI source, where noise doesn't hide
    /// the fringes, and renders with it use that measurement at every Amount, also in
    /// Color noise reduction. The plain image keeps its own.
    #[test]
    fn lateral_ca_is_measured_on_the_ai_source() {
        // Soft dots whose red is magnified about the centre by 0.08% and blue shrunk by
        // 0.05%, clean in the AI source and under strong noise in the plain image.
        let (w, h) = (1500u32, 1000u32);
        let value = |x: f32, y: f32| {
            let (gx, gy) = ((x / 37.).fract() - 0.5, (y / 37.).fract() - 0.5);
            let d = (gx * gx + gy * gy).sqrt() * 37.;
            0.1 + 0.3 * (1. / (1. + ((d - 11.) / 1.2).exp()))
        };
        let photo = |noise: f32| {
            let mut state = 1u32;
            let mut random = move || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5
            };
            let mut im = image([0.2; 3]);
            (im.width, im.height) = (w, h);
            (im.metadata.width, im.metadata.height) = (w, h);
            im.pixels = (0..w * h)
                .map(|i| {
                    let (dx, dy) = ((i % w) as f32 + 0.5 - 750., (i / w) as f32 + 0.5 - 500.);
                    [1.0008f32, 1., 0.9995]
                        .map(|k| value(dx / k + 1000., dy / k + 1000.) + noise * random())
                })
                .collect();
            im
        };
        let plain = Arc::new(photo(1.5));
        let mut clean = photo(0.);
        // As `assemble` leaves it: sharing the plain image's measurement.
        clean.metadata.lateral_ca = plain.metadata.lateral_ca.clone();
        let source = AiSource::recover(clean, Cancel::NEVER).unwrap();
        assert!(plain.metadata.lateral_ca.get().is_none());
        crate::lens::auto_ca::prime(&plain);

        // The scale of red and blue at a radius most tiles measure.
        let scales = |im: &CameraImage| {
            crate::lens::auto_ca::measured(im).map(|ca| ca.each_ref().map(|c| c.eval(0.5)))
        };
        let right = |s: [f32; 2]| (s[0] - 1.0008).abs() < 1e-4 && (s[1] - 0.9995).abs() < 1e-4;
        let [red, blue] = scales(source.image()).expect("the AI source shows the fringes");
        assert!(right([red, blue]), "{red} {blue}");
        assert!(
            !scales(&plain).is_some_and(right),
            "noise hides them in the plain image"
        );

        let mut r = Recipe {
            lens_ca: true,
            noise_chroma: 0.25,
            ..Default::default()
        };
        for amount in [0.5, 1.] {
            r.ai_denoise = AiDenoise {
                enabled: true,
                amount,
            };
            let denoise = r.denoise_for(&plain, Some(&source)).unwrap();
            let before_color_noise = denoise.chromatic.as_ref().unwrap();
            assert_eq!(before_color_noise.chromatic[0].eval(0.5), red, "{amount}");
            let rendered = denoise.apply(&plain, Cancel::NEVER).unwrap();
            assert_eq!(scales(&rendered), Some([red, blue]), "{amount}");
        }
    }

    /// Off, or at Amount 0, nothing changes; at 100 the AI source is the base; a new
    /// source (a final result after a partial one) is a new base for every cache.
    #[test]
    fn amount_zero_is_off_and_a_new_source_replaces_the_cached_base() {
        let plain = Arc::new(image([0.2, 0.3, 0.4]));
        let ai = AiSource::recover(image([0.25, 0.3, 0.35]), Cancel::NEVER).unwrap();
        let mut r = Recipe::default();
        assert!(r.denoise_with(Some(&ai)).is_none());
        r.ai_denoise = AiDenoise {
            enabled: true,
            amount: 0.,
        };
        assert!(r.denoise_with(Some(&ai)).is_none());
        r.ai_denoise.amount = 1.;
        let cancel = AtomicBool::new(false);
        let mut cache = RetouchCache::default();
        let full = cache
            .denoised(&plain, r.denoise_with(Some(&ai)), Cancel::new(&cancel))
            .unwrap();
        assert!(Arc::ptr_eq(&full, ai.image()));
        r.ai_denoise.amount = 0.5;
        let half = cache
            .denoised(&plain, r.denoise_with(Some(&ai)), Cancel::new(&cancel))
            .unwrap();
        for ((h, p), a) in half
            .pixels
            .iter()
            .zip(&plain.pixels)
            .zip(&ai.image().pixels)
        {
            // Camera Raw's luminance weight at 50 (0.70), with the AI source's color.
            let luma = |v: &[f32; 3]| (v[0] + 2. * v[1] + v[2]) * 0.25;
            let k = (0.7 * luma(a) + 0.3 * luma(p)) / luma(a);
            for c in 0..3 {
                assert!((h[c] - a[c] * k).abs() < 1e-6);
            }
        }
        // The same Amount with a new source (equal pixels, another result): rebuilt.
        let next = AiSource::recover(image([0.25, 0.3, 0.35]), Cancel::NEVER).unwrap();
        assert!(next != ai);
        let rebuilt = cache
            .denoised(&plain, r.denoise_with(Some(&next)), Cancel::new(&cancel))
            .unwrap();
        assert!(!Arc::ptr_eq(&rebuilt, &half));
        // Reused while nothing changes.
        let again = cache
            .denoised(&plain, r.denoise_with(Some(&next)), Cancel::new(&cancel))
            .unwrap();
        assert!(Arc::ptr_eq(&rebuilt, &again));
    }

    /// AI Denoise off renders exactly as without the feature; on without a source (no
    /// result yet), the preview is the plain render.
    #[test]
    fn off_or_without_a_source_renders_as_today() {
        let plain = image([0.2, 0.3, 0.4]);
        let ai = AiSource::recover(image([0.25, 0.3, 0.35]), Cancel::NEVER).unwrap();
        let mut r = Recipe::default();
        let cancel = AtomicBool::new(false);
        let today =
            crate::develop::render(&plain, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let off = crate::develop::render_with_ai(
            &plain,
            &r.checked().unwrap(),
            Some(&ai),
            0,
            Cancel::new(&cancel),
        )
        .unwrap();
        assert_eq!(off.pixels, today.pixels);
        r.ai_denoise.enabled = true;
        let waiting = crate::develop::render_with_ai(
            &plain,
            &r.checked().unwrap(),
            None,
            0,
            Cancel::new(&cancel),
        )
        .unwrap();
        assert_eq!(waiting.pixels, today.pixels);
        let on = crate::develop::render_with_ai(
            &plain,
            &r.checked().unwrap(),
            Some(&ai),
            0,
            Cancel::new(&cancel),
        )
        .unwrap();
        assert_ne!(on.pixels, today.pixels);
    }

    /// Below Amount 100 the plain image's color noise does not come back (#802): each
    /// pixel keeps the AI source's color and takes the blended luminance of the
    /// already white-balanced camera pixels, without multiplying by `wb` a second time.
    #[test]
    fn amount_below_100_keeps_the_ai_colour_and_blends_luminance() {
        let wb = [2., 1., 1.5];
        let mut plain = image([0.1, 0.2, 0.1]);
        let mut ai = image([0.1, 0.2, 0.1]);
        plain.metadata.wb = wb;
        ai.metadata.wb = wb;
        // `CameraImage::pixels` are already white-balanced, so neutral grey has equal
        // R, G, B. The plain pixels carry color noise around the AI's neutral grey.
        for (i, (p, a)) in plain.pixels.iter_mut().zip(&mut ai.pixels).enumerate() {
            let g = 0.1 + (i % 7) as f32 * 0.01;
            *a = [g; 3];
            let n = [
                (i % 3) as f32 - 1.,
                (i % 5) as f32 * 0.5 - 1.,
                (i % 2) as f32 - 0.5,
            ];
            *p = std::array::from_fn(|c| g + 0.03 * n[c]);
        }
        let plain = Arc::new(plain);
        let source = AiSource::recover(ai, Cancel::NEVER).unwrap();
        let blended = AiBlend {
            source: source.clone(),
            amount: 0.5,
        }
        .apply(&plain);
        let luma = |v: &[f32; 3]| (v[0] + 2. * v[1] + v[2]) * 0.25;
        for ((b, p), a) in blended
            .pixels
            .iter()
            .zip(&plain.pixels)
            .zip(&source.image().pixels)
        {
            // The AI's neutral color is preserved.
            assert!((b[0] - b[1]).abs() < 1e-6, "{b:?}");
            assert!((b[2] - b[1]).abs() < 1e-6, "{b:?}");
            // Camera Raw's luminance weight at 50 on `(R + 2G + B) / 4`.
            let expected = 0.7 * luma(a) + 0.3 * luma(p);
            assert!((luma(b) - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn amount_weights_follow_camera_raws_blend() {
        for (a, l) in [(0., 0.), (0.25, 0.4375), (0.5, 0.7), (0.75, 0.85), (1., 1.)] {
            assert!((weight(&LUMA_WEIGHTS, a) - l).abs() < 1e-6, "{a}");
        }
    }

    #[test]
    fn effective_base_swaps_to_2x_upscale_before_geometry_and_primes_auto_ca() {
        let mut plain = image([0.2, 0.3, 0.4]);
        plain.metadata.width = 24;
        plain.metadata.height = 16;
        plain.metadata.raw_width = 24;
        plain.metadata.raw_height = 16;
        plain.metadata.crop_width = 24;
        plain.metadata.crop_height = 16;

        let mut img_2x = CameraImage {
            width: 48,
            height: 32,
            recovered: Default::default(),
            pixels: vec![[0.2, 0.3, 0.4]; 48 * 32].into(),
            metadata: plain.metadata.scaled_2x(),
            fast: false,
            scale_factor: 1.0,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        img_2x.pixels.share();
        let twin = img_2x.clone();
        let _ = img_2x.recovered.set(Arc::new(twin));
        let upscale = AiSource::upscale(Arc::new(img_2x));

        assert!(upscale.is_upscale() && !upscale.is_denoise());
        assert!(upscale.fits(&plain) && upscale.fits_upscale(&plain));
        assert!(!upscale.fits_denoise(&plain));

        let mut r = Recipe::default();
        r.ai_upscale.enabled = true;
        r.lens_ca = true;

        // With Detail on, effective_base swaps to 2×, clears downstream AI, and primes 1× CA.
        let (base, downstream) = effective_base(&plain, &r, Some(&upscale));
        assert_eq!((base.width, base.height), (48, 32));
        assert!(downstream.is_none());
        assert!(plain.metadata.lateral_ca.get().is_some());
        assert!(Arc::ptr_eq(
            &plain.metadata.lateral_ca,
            &base.metadata.lateral_ca
        ));

        // Full render outputs exact 2× dimensions.
        let rendered = crate::develop::render_with_ai(
            &plain,
            &r.checked().unwrap(),
            Some(&upscale),
            0,
            Cancel::NEVER,
        )
        .unwrap();
        assert_eq!((rendered.width, rendered.height), (48, 32));
        assert_eq!(
            crate::develop::quality::rendered_size_with_ai(&plain, &r, Some(&upscale), 0).unwrap(),
            (48, 32)
        );

        // Turning Panel::Detail off bypasses AI Upscale back to 1×.
        let mut detail_off = r.clone();
        detail_off.panels.set(
            crate::model::panels::Panel::Detail,
            crate::model::panels::PanelState::Off,
        );
        let (base_off, downstream_off) = effective_base(&plain, &detail_off, Some(&upscale));
        assert_eq!((base_off.width, base_off.height), (24, 16));
        assert!(downstream_off.is_none());
    }

    #[test]
    fn preview_preserves_recovered_marker_for_already_recovered_2x_upscale_base() {
        // Unequal bright channels above RAW clip level: if highlight recovery ran
        // a second time on a reduced preview of an already-recovered 2× RAW base,
        // the unequal bright channels would shift color compared to full-res.
        let (w, h) = (32, 32);
        let mut up = CameraImage {
            width: w,
            height: h,
            pixels: vec![[1.6, 0.95, 0.4]; (w * h) as usize].into(),
            metadata: crate::camera_data::Metadata {
                width: w,
                height: h,
                wb: [1.8, 1.0, 1.5],
                daylight_wb: [1.8, 1.0, 1.5],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        up.pixels.share();
        let _ = up.recovered.set(Arc::new(up.clone()));

        let reduced = crate::develop::preview(&up, 16);
        assert!(
            reduced.recovered.get().is_some(),
            "reducing an already-recovered 2× AI Upscale base must keep its recovered marker"
        );
        let rec_reduced = reduced.recovered.get().unwrap();
        assert!(reduced.pixels.shares_identical_buffer(&rec_reduced.pixels));
        // Pixels must remain identical (no second highlight recovery pass).
        assert_eq!(reduced.pixels[0], [1.6, 0.95, 0.4]);

        // Contrast: an ordinary unrecovered RAW whose `recovered` is a separate
        // patched buffer still leaves `reduced.recovered` unset so its first
        // highlight recovery pass runs normally.
        let mut raw = CameraImage {
            width: w,
            height: h,
            pixels: vec![[1.6, 0.95, 0.4]; (w * h) as usize].into(),
            metadata: up.metadata.clone(),
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let (patched, rec_buf) = crate::camera_data::Pixels::pair(
            vec![[1.2, 0.95, 0.4]; (w * h) as usize],
            [(0, [1.6, 0.95, 0.4])],
        )
        .unwrap();
        raw.pixels = patched;
        let mut raw_rec = raw.clone();
        raw_rec.pixels = rec_buf;
        let _ = raw.recovered.set(Arc::new(raw_rec));
        let reduced_raw = crate::develop::preview(&raw, 16);
        assert!(
            reduced_raw.recovered.get().is_none(),
            "ordinary unrecovered RAW preview must stay eligible for its first recovery"
        );
    }

    #[test]
    fn ai_blend_does_not_double_apply_wb_or_reintroduce_deep_shadow_color_noise() {
        let wb = [2.5, 1.0, 2.0];
        let mut plain = image([0.2, 0.2, 0.2]);
        let mut ai = image([0.2, 0.2, 0.2]);
        plain.metadata.wb = wb;
        ai.metadata.wb = wb;
        // Pixel 0: midtone where green is clean and red has a +0.04 noise spike.
        // Because `CameraImage::pixels` is already white-balanced, red must have weight
        // 0.25 (not `wb[0] / 3 = 0.833`).
        ai.pixels[0] = [0.2, 0.2, 0.2];
        plain.pixels[0] = [0.24, 0.2, 0.2];
        // Pixel 1: deep shadow below DARKEST where plain has strong raw color noise.
        ai.pixels[1] = [5e-5, 5e-5, 5e-5];
        plain.pixels[1] = [3e-4, 1e-5, 0.0];

        let plain = Arc::new(plain);
        let source = AiSource::recover(ai, Cancel::NEVER).unwrap();
        let blended = AiBlend {
            source,
            amount: 0.5,
        }
        .apply(&plain);

        // At amount 0.5, wl = 0.7 -> plain contributes 0.3 * (0.04 * 0.25) = 0.003.
        let p0 = blended.pixels[0];
        assert!((p0[0] - 0.203).abs() < 1e-5, "double-WB regression: {p0:?}");
        assert!((p0[1] - 0.203).abs() < 1e-5 && (p0[2] - 0.203).abs() < 1e-5);

        // Deep-shadow pixel stays neutral (no raw channel color noise leak).
        let p1 = blended.pixels[1];
        assert!(
            (p1[0] - p1[1]).abs() < 1e-7 && (p1[2] - p1[1]).abs() < 1e-7,
            "deep-shadow color noise leaked: {p1:?}"
        );
    }

    #[test]
    fn ai_blend_is_continuous_across_darkest_and_preserves_colored_shadow_darkening() {
        let luma = |v: [f32; 3]| (v[0] + 2. * v[1] + v[2]) * 0.25;

        // 1. Brightening ramp crossing `DARKEST`: no channel jump at `t = DARKEST`,
        //    and every sample preserves the exact blended luminance.
        let steps = [0.99e-4f32, 0.999e-4, 1.0e-4, 1.001e-4, 1.01e-4];
        let mut plain = image([0.; 3]);
        let mut ai = image([0.; 3]);
        for (i, &t) in steps.iter().enumerate() {
            let q = [0., t, 2. * t];
            ai.pixels[i] = q;
            plain.pixels[i] = q.map(|v| 4. * v);
        }
        let plain = Arc::new(plain);
        let source = AiSource::recover(ai, Cancel::NEVER).unwrap();
        let blended = AiBlend {
            source,
            amount: 0.5,
        }
        .apply(&plain);
        let wl = weight(&LUMA_WEIGHTS, 0.5);
        for (i, &t) in steps.iter().enumerate() {
            let out = blended.pixels[i];
            let want_l = wl * t + (1. - wl) * (4. * t);
            assert!(
                (luma(out) - want_l).abs() < 1e-7,
                "ramp[{i}] luma mismatch: got {}, want {want_l}",
                luma(out)
            );
        }
        // Adjacent samples across `DARKEST` (`0.999e-4` -> `1.001e-4`) move smoothly.
        let below = blended.pixels[1];
        let above = blended.pixels[3];
        for c in 0..3 {
            assert!(
                (above[c] - below[c]).abs() < 2e-6,
                "discontinuity at DARKEST in channel {c}: below={below:?}, above={above:?}"
            );
        }

        // 2. Darkening colored shadow below `DARKEST`: preserves exact target luminance
        //    instead of clipping R/B and retaining excess green brightness.
        let plain_dark = Arc::new(image([0., 0., 0.]));
        let mut ai_dark = image([0., 1e-4, 0.]);
        ai_dark.pixels[0] = [0., 1e-4, 0.];
        let source_dark = AiSource::recover(ai_dark, Cancel::NEVER).unwrap();
        let dark_out = AiBlend {
            source: source_dark,
            amount: 0.005,
        }
        .apply(&plain_dark);
        let wl_low = weight(&LUMA_WEIGHTS, 0.005);
        let want_dark_l = wl_low * 0.5e-4;
        let got = dark_out.pixels[0];
        assert!(
            (luma(got) - want_dark_l).abs() < 1e-9,
            "colored shadow darkening retained excess luminance: got={got:?} (luma {}), want {want_dark_l}",
            luma(got)
        );
        assert_eq!(got[0], 0.);
        assert_eq!(got[2], 0.);

        // 3. Mixed-sign below-black channels in `ai` (from un-denoised highlight rings
        //    or partial tiles): preserve exact target luminance, stay continuous across
        //    `lq == 0`, and never emit `NaN` when `plain` carries `+Inf`.
        let mut plain_neg = image([0.; 3]);
        let mut ai_neg = image([0.; 3]);
        // Pixel 0: `lq < 0`, `target == 0` -> exact `[0, 0, 0]`.
        ai_neg.pixels[0] = [-0.016, 0.005, 0.003];
        plain_neg.pixels[0] = [-0.016, 0.005, 0.003];
        // Pixel 1: `lq < 0`, brightened by positive `plain` -> exact `target`, neutral.
        ai_neg.pixels[1] = [-0.01, 0.004, 0.001];
        plain_neg.pixels[1] = [0.02, 0.02, 0.02];
        // Pixel 2: `0 < lq < DARKEST` with negative red channel -> exact `target`.
        ai_neg.pixels[2] = [-0.0098, 0.005, 0.0];
        plain_neg.pixels[2] = [-0.0392, 0.02, 0.0];
        // Pixel 3: `lq == DARKEST` with negative red channel -> exact `target`.
        ai_neg.pixels[3] = [-0.01, 0.005, 0.0004];
        plain_neg.pixels[3] = [-0.04, 0.02, 0.0016];
        // Pixel 4: `+Inf` in `plain` with black `ai` -> no `NaN`.
        ai_neg.pixels[4] = [0., 0., 0.];
        plain_neg.pixels[4] = [f32::INFINITY, 0., 0.];

        let source_neg = AiSource::recover(ai_neg.clone(), Cancel::NEVER).unwrap();
        let neg_out = AiBlend {
            source: source_neg,
            amount: 0.5,
        }
        .apply(&Arc::new(plain_neg.clone()));
        assert_eq!(neg_out.pixels[0], [0., 0., 0.]);
        for i in 1..=3 {
            let want =
                (wl * luma(ai_neg.pixels[i]) + (1. - wl) * luma(plain_neg.pixels[i])).max(0.);
            let got = neg_out.pixels[i];
            assert!(
                (luma(got) - want).abs() < 1e-6,
                "mixed-sign pixel {i} luma mismatch: got={got:?} (luma {}), want {want}",
                luma(got)
            );
            assert!(got.iter().all(|&v| v >= 0. && v.is_finite()));
        }
        assert!(
            neg_out.pixels[4].iter().all(|v| !v.is_nan()),
            "+Inf plain produced NaN: {:?}",
            neg_out.pixels[4]
        );
    }
}
