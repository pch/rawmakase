//! AI Denoise in rendering: the photo's AI source, resolved and immutable, blended with
//! the plain image by Amount before Color and luminance noise reduction
//! (docs/rendering-quality.md#ai-denoise). The engine never computes or fetches
//! the source: the Develop session or the export hands it over.
use crate::camera_data::CameraImage;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;
use std::sync::Arc;

/// A photo's AI Denoise source, highlights recovered on its own (never with the plain
/// image's recovery: recovery depends on each pixel's own values). Each result the
/// session publishes, partial or final, is a new source, so caches keyed by it see the
/// change. Equal only to itself.
#[derive(Clone)]
pub struct AiSource(Arc<CameraImage>);
impl AiSource {
    /// Recovers the highlights of `image`, the assembled AI source
    /// (`rawmakase_decode::ai::denoise::assemble`), in its own buffer; its
    /// unrecovered pixels are let go.
    pub fn recover(image: CameraImage, cancel: Cancel<'_>) -> Result<Self> {
        let image = super::quality::with_recovered(image, cancel)?;
        Ok(Self(super::quality::recovered(&image, cancel)?))
    }
    /// The recovered image.
    pub fn image(&self) -> &Arc<CameraImage> {
        &self.0
    }
    /// This source reduced as [`crate::develop::preview`] reduces its photo to
    /// `max`, so it fits the reduced photo. Box reduction and the blend match apart
    /// from below-black clipping before reduction and the highlight recovery the
    /// reduced photo makes on its own.
    pub fn reduced(&self, max: u32) -> Self {
        let reduced = super::pipeline::preview_source((&*self.0).into(), max);
        match (reduced.width, reduced.height) == (self.0.width, self.0.height) {
            true => self.clone(),
            false => Self(Arc::new(reduced)),
        }
    }
    /// This source with AI-detected film dust healed as `recipe` asks of `photo`,
    /// the photo it belongs to: what a render blends in place of it. The blend
    /// takes its pixels from the source (all of them at Amount 100), so a speck
    /// healed on the plain image alone would come back with it. The dust map
    /// names the same pixels in both, and the source is healed from its own
    /// surroundings, as the plain image is from its own.
    ///
    /// The healed source is kept with this one for the last setting asked, as the
    /// plain image's is, so asking again returns the same source and what is
    /// cached by it stays. This source itself when `recipe` heals nothing, the
    /// map doesn't fit, or it isn't `photo`'s. Stops with an error once `cancel`
    /// is set.
    pub fn healed(
        &self,
        photo: &CameraImage,
        recipe: &crate::model::recipe::Recipe,
        cancel: Cancel<'_>,
    ) -> Result<Self> {
        use super::retouch::{film_dust, infrared};
        if !self.fits(photo) || film_dust::applies(photo, &recipe.film_dust).is_none() {
            return Ok(self.clone());
        }
        let ir_key = infrared::applies(photo, &recipe.infrared_dust);
        film_dust::cleaned(&self.0, &self.0, &recipe.film_dust, ir_key, cancel).map(Self)
    }
    /// [`Self::healed`] as a render or a heal has already made it, without waiting,
    /// for the interface's thread: `None` until one has.
    pub fn healed_now(
        &self,
        photo: &CameraImage,
        recipe: &crate::model::recipe::Recipe,
    ) -> Option<Self> {
        use super::retouch::{film_dust, infrared};
        let key = match film_dust::applies(photo, &recipe.film_dust) {
            Some(key) if self.fits(photo) => key,
            _ => return Some(self.clone()),
        };
        let ir_key = infrared::applies(photo, &recipe.infrared_dust);
        film_dust::kept(&self.0, &self.0, &key, ir_key).map(Self)
    }
    /// Whether this source belongs to `plain`'s frame: a result for another photo, or
    /// for a draft, is never rendered.
    pub fn fits(&self, plain: &CameraImage) -> bool {
        self.0.width == plain.width && self.0.height == plain.height && !plain.fast
    }
}
impl PartialEq for AiSource {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl std::fmt::Debug for AiSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AiSource({:p})", Arc::as_ptr(&self.0))
    }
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
/// there it is blended channel by channel instead.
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
    /// together) and takes the blended luminance, the mean of the white-balanced
    /// channels. Mixing camera values channel by channel would bring the plain image's
    /// color noise back, since an equal change of unbalanced camera values is not
    /// neutral. At Amount 1 the AI source itself.
    pub(crate) fn apply(&self, plain: &Arc<CameraImage>) -> Arc<CameraImage> {
        let ai = self.source.image();
        if self.amount >= 1. {
            return ai.clone();
        }
        let wl = weight(&LUMA_WEIGHTS, self.amount);
        let wb = plain.metadata.wb;
        let luma = move |v: &[f32; 3]| (v[0] * wb[0] + v[1] * wb[1] + v[2] * wb[2]) / 3.;
        let pixels = plain
            .pixels
            .par_iter()
            .zip(ai.pixels.par_iter())
            .map(|(p, q)| {
                let (lp, lq) = (luma(p), luma(q));
                if lq > DARKEST {
                    let k = (wl * lq + (1. - wl) * lp).max(0.) / lq;
                    q.map(|v| v * k)
                } else {
                    std::array::from_fn(|c| p[c] + wl * (q[c] - p[c]))
                }
            })
            .collect();
        Arc::new(CameraImage {
            recovered: Default::default(),
            width: plain.width,
            height: plain.height,
            pixels,
            metadata: plain.metadata.clone(),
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
            let luma = |v: &[f32; 3]| (v[0] + v[1] + v[2]) / 3.;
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
    /// pixel keeps the AI source's color and takes the blended luminance, measured on
    /// white-balanced values.
    #[test]
    fn amount_below_100_keeps_the_ai_colour_and_blends_luminance() {
        let wb = [2., 1., 1.5];
        let mut plain = image([0.1, 0.2, 0.1]);
        let mut ai = image([0.1, 0.2, 0.1]);
        plain.metadata.wb = wb;
        ai.metadata.wb = wb;
        // The plain pixels carry color noise around the AI's neutral grey.
        for (i, (p, a)) in plain.pixels.iter_mut().zip(&mut ai.pixels).enumerate() {
            let g = 0.1 + (i % 7) as f32 * 0.01;
            *a = [g / wb[0], g / wb[1], g / wb[2]];
            let n = [
                (i % 3) as f32 - 1.,
                (i % 5) as f32 * 0.5 - 1.,
                (i % 2) as f32 - 0.5,
            ];
            *p = std::array::from_fn(|c| (g + 0.03 * n[c]) / wb[c]);
        }
        let plain = Arc::new(plain);
        let source = AiSource::recover(ai, Cancel::NEVER).unwrap();
        let blended = AiBlend {
            source: source.clone(),
            amount: 0.5,
        }
        .apply(&plain);
        let luma = |v: &[f32; 3]| (v[0] * wb[0] + v[1] * wb[1] + v[2] * wb[2]) / 3.;
        for ((b, p), a) in blended
            .pixels
            .iter()
            .zip(&plain.pixels)
            .zip(&source.image().pixels)
        {
            // The AI's color: the same balanced value in every channel.
            let balanced: [f32; 3] = std::array::from_fn(|c| b[c] * wb[c]);
            assert!((balanced[0] - balanced[1]).abs() < 1e-6, "{balanced:?}");
            assert!((balanced[2] - balanced[1]).abs() < 1e-6, "{balanced:?}");
            // Camera Raw's luminance weight at 50.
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
}
