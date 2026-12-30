//! What rendering makes of a recipe's settings: the measured manual Vignetting and
//! color and luminance noise reduction it runs on the camera image. The recipe
//! itself is [`crate::model::recipe`]'s.
use crate::model::recipe::Recipe;
use rawmakase_cancel::Cancel;

/// What rendering makes of a recipe's settings, as it runs them on the camera image.
pub(crate) trait RenderedRecipe {
    /// Manual lens Vignetting as measured in Camera Raw, applied with the lens
    /// profile's to the camera image; `None` at Amount 0.
    fn manual_vignette(&self) -> Option<crate::develop::effects::ManualVignette>;
    /// Color and luminance noise reduction on the camera image; `None` when both
    /// amounts are zero. Without AI Denoise or pre-denoise lateral CA.
    #[cfg(test)]
    fn denoise(&self) -> Option<Denoise> {
        self.denoise_with(None)
    }
    /// AI Denoise's blend with `ai` (the photo's source, when the caller has one and AI
    /// Denoise renders), then Color and luminance noise reduction without pre-denoise
    /// lateral CA; `None` when there is nothing to do.
    #[cfg(test)]
    fn denoise_with(&self, ai: Option<&crate::develop::AiSource>) -> Option<Denoise> {
        self.denoise_inner(None, ai)
    }
    /// AI Denoise's blend with `ai`, then Color noise reduction (with Bayer lateral CA
    /// remapped onto green's grid first when both are active, matching Camera Raw) and
    /// luminance noise reduction; `None` when there is nothing to do.
    fn denoise_for(
        &self,
        im: &crate::camera_data::CameraImage,
        ai: Option<&crate::develop::AiSource>,
    ) -> Option<Denoise>;
    #[doc(hidden)]
    fn denoise_inner(
        &self,
        im: Option<&crate::camera_data::CameraImage>,
        ai: Option<&crate::develop::AiSource>,
    ) -> Option<Denoise>;
}
impl RenderedRecipe for Recipe {
    fn manual_vignette(&self) -> Option<crate::develop::effects::ManualVignette> {
        crate::develop::effects::ManualVignette::new(
            self.effects.lens_vignette,
            self.effects.lens_vignette_midpoint,
        )
    }
    fn denoise_for(
        &self,
        im: &crate::camera_data::CameraImage,
        ai: Option<&crate::develop::AiSource>,
    ) -> Option<Denoise> {
        self.denoise_inner(Some(im), ai)
    }
    fn denoise_inner(
        &self,
        im: Option<&crate::camera_data::CameraImage>,
        ai: Option<&crate::develop::AiSource>,
    ) -> Option<Denoise> {
        let ai = ai
            .filter(|source| source.is_denoise() && self.ai_denoise.renders())
            .map(|source| crate::develop::ai_denoise::AiBlend {
                source: source.clone(),
                amount: self.ai_denoise.amount.min(1.),
            });
        let chroma = crate::develop::color_noise::ChromaDenoise::new(
            self.noise_chroma,
            self.effects.chroma_detail,
            self.effects.chroma_smoothness,
        );
        // Lateral CA as measured on the image Color noise reduction gets.
        let measured = im.map(|im| ai.as_ref().map_or(im, |ai| ai.source.image()));
        let chromatic = chroma.and_then(|_| {
            measured.and_then(|im| crate::develop::color_noise::PreDenoiseCa::for_image(im, self))
        });
        let luminance = crate::develop::luminance_noise::LuminanceDenoise::new(
            self.noise_luma,
            self.effects.luma_detail,
            self.effects.luma_contrast,
        );
        (ai.is_some() || chroma.is_some() || luminance.is_some()).then_some(Denoise {
            ai,
            chroma,
            chromatic,
            luminance,
        })
    }
}

/// All noise settings and their execution, shared by cached previews and exports: AI
/// Denoise's blend (with the source captured when the render started), optional Bayer
/// lateral CA folded into Color noise reduction, and luminance noise reduction.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Denoise {
    pub(crate) ai: Option<crate::develop::ai_denoise::AiBlend>,
    pub(crate) chroma: Option<crate::develop::color_noise::ChromaDenoise>,
    pub(crate) chromatic: Option<crate::develop::color_noise::PreDenoiseCa>,
    pub(crate) luminance: Option<crate::develop::luminance_noise::LuminanceDenoise>,
}
impl Denoise {
    /// Whether this denoise stage already applies lateral CA before Color noise reduction
    /// so downstream lens sampling must skip CA remapping.
    pub(crate) fn applies_ca(&self) -> bool {
        self.chroma.is_some() && self.chromatic.is_some()
    }
    /// `source` (the plain image, highlights recovered) with all of it applied on the CPU.
    #[cfg(test)]
    pub(crate) fn apply(
        &self,
        source: &std::sync::Arc<crate::camera_data::CameraImage>,
        cancel: Cancel<'_>,
    ) -> anyhow::Result<std::sync::Arc<crate::camera_data::CameraImage>> {
        self.apply_with(source, cancel, |_, _, _, _| None)
    }
    /// Applies AI Denoise's blend, then Color (with optional pre-denoise lateral CA) and
    /// luminance noise reduction: tries `try_gpu` for the Laplacian pyramid stages first
    /// when either is active, falling back to the CPU reference unless cancelled.
    pub(crate) fn apply_with(
        &self,
        source: &std::sync::Arc<crate::camera_data::CameraImage>,
        cancel: Cancel<'_>,
        try_gpu: impl FnOnce(
            &crate::camera_data::CameraImage,
            Option<crate::develop::color_noise::ChromaDenoise>,
            Option<&crate::develop::color_noise::PreDenoiseCa>,
            Option<crate::develop::luminance_noise::LuminanceDenoise>,
        ) -> Option<crate::camera_data::CameraImage>,
    ) -> anyhow::Result<std::sync::Arc<crate::camera_data::CameraImage>> {
        use std::sync::Arc;
        let base = match &self.ai {
            Some(ai) => ai.apply(source),
            None => source.clone(),
        };
        cancel.check("Render superseded")?;
        if (self.chroma.is_some() || self.luminance.is_some())
            && let Some(out) = try_gpu(&base, self.chroma, self.chromatic.as_ref(), self.luminance)
        {
            return Ok(Arc::new(out));
        }
        cancel.check("Render superseded")?;
        let chroma = self
            .chroma
            .map(|d| d.apply_with_ca(&base, self.chromatic.as_ref(), cancel))
            .transpose()?;
        if let Some(luminance) = self.luminance {
            Ok(Arc::new(
                luminance.apply(chroma.as_ref().unwrap_or(&base), cancel)?,
            ))
        } else {
            Ok(chroma.map(Arc::new).unwrap_or(base))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{camera_data::CameraImage, develop::retouch::RetouchCache};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn denoise_cache_recovers_after_cancellation_and_source_replacement() {
        let source = Arc::new(CameraImage {
            width: 65,
            height: 67,
            pixels: (0..65 * 67)
                .map(|i| [0.1 + (i % 7) as f32 * 0.002; 3])
                .collect(),
            metadata: Default::default(),
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        let mut r = Recipe {
            noise_luma: 0.5,
            noise_chroma: 0.,
            ..Default::default()
        };
        let mut cache = RetouchCache::default();
        let cancel = AtomicBool::new(false);
        let first = cache
            .denoised(&source, r.denoise(), Cancel::new(&cancel))
            .unwrap();
        assert!(Arc::ptr_eq(
            &first,
            &cache
                .denoised(&source, r.denoise(), Cancel::new(&cancel))
                .unwrap()
        ));
        r.noise_luma = 1.;
        cancel.store(true, Ordering::Relaxed);
        assert!(
            cache
                .denoised(&source, r.denoise(), Cancel::new(&cancel))
                .is_err()
        );
        cancel.store(false, Ordering::Relaxed);
        let retried = cache
            .denoised(&source, r.denoise(), Cancel::new(&cancel))
            .unwrap();
        assert_eq!(
            retried.pixels,
            r.denoise()
                .unwrap()
                .apply(&source, Cancel::new(&cancel))
                .unwrap()
                .pixels
        );
        let mut replacement = (*source).clone();
        replacement.pixels.fill([0.3; 3]);
        let replacement = Arc::new(replacement);
        let replaced = cache
            .denoised(&replacement, r.denoise(), Cancel::new(&cancel))
            .unwrap();
        assert_eq!(
            replaced.pixels,
            r.denoise()
                .unwrap()
                .apply(&replacement, Cancel::new(&cancel))
                .unwrap()
                .pixels
        );
        r.noise_luma = 0.;
        assert!(Arc::ptr_eq(
            &replacement,
            &cache
                .denoised(&replacement, r.denoise(), Cancel::new(&cancel))
                .unwrap()
        ));
    }
}
