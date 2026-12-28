//! Results of the stages before the per-pixel color pipeline, kept between preview
//! renders: geometry/lens-warp samples, the measured Texture, the photo's measurement
//! copy the Shadows/Highlights map is built from, and the scene tone stage's measures
//! of that copy (with the haze positive Dehaze removes).
//! Each key holds only the recipe fields its stage reads, so exposure, curve, HSL
//! and grading edits reuse them and rerun only the per-pixel stage.
//!
//! [`stage_recipes`] places every recipe field: a new field does not compile until it
//! is added to the stages that read it, or to those that only later stages read.
use super::{
    Geometry,
    pipeline::{Samples, Toned},
};
use crate::model::recipe::Recipe;
use crate::{camera_data::CameraImage, model::effects::Effects};
use anyhow::Result;
use std::sync::Arc;

/// Most recent entries kept per stage: Fit, the quick Fit shown when leaving 100%, and
/// the 100% view's reduced preview and full region, so switching views reuses them.
const ENTRIES: usize = 4;
/// Byte budget per stage. Larger results are computed but not kept.
const BUDGET: usize = 512 << 20;

#[derive(Default)]
pub(crate) struct StageCache {
    pub(crate) samples: Lru<SampleKey, Samples>,
    /// A photo's measurement copy (`Toned::measured`), per full-resolution image.
    pub(crate) measured: Lru<MeasuredKey, CameraImage>,
    /// A photo's signed `MAX_EDGE` measurement copy (`Toned::signed_measured`), per
    /// highlight-recovered image before noise reduction and retouching.
    pub(crate) signed_measured: Lru<MeasuredKey, CameraImage>,
    /// The measured Texture's detail of a camera image, and the image with an amount.
    pub(crate) texture_detail: Lru<TextureKey, super::texture::TextureDetail>,
    pub(crate) textured: Lru<TextureKey, CameraImage>,
    /// Mask weights of a region.
    pub(crate) masks: Lru<MaskKey, super::masks::MaskWeights>,
    /// Brush masks rasterised in image space.
    pub(crate) rasters: super::masks::RasterCache,
    /// The scene tone stage's measures of a measurement copy, shared with the renders
    /// that read them (`Toned::measures`).
    pub(crate) measures: Arc<MeasuresCache>,
}
impl StageCache {
    /// Lets go of every entry made from an image that is gone: a photo the document
    /// has left, a pyramid level of one, an image an edit replaced. Such an entry can
    /// never be asked for again (its key names an image by identity), yet it stayed
    /// until newer entries of its stage pushed it out, which a photo that doesn't use
    /// the stage never makes: a 61-megapixel photo's Texture detail (526 MB) outlived
    /// it for as long as the photos opened next had no Texture.
    ///
    /// An entry's value can be the image another entry is keyed by (the textured
    /// image its samples are made from), so this goes round until nothing more goes.
    pub(crate) fn forget_gone(&mut self) {
        loop {
            let mut gone = self.measured.forget_gone()
                + self.signed_measured.forget_gone()
                + self.texture_detail.forget_gone()
                + self.textured.forget_gone()
                + self.samples.forget_gone()
                + self.masks.forget_gone();
            if let Ok(mut measures) = self.measures.lock() {
                gone += measures.forget_gone();
            }
            if gone == 0 {
                break;
            }
        }
    }
}
/// A cache key that names the image its entry was made from.
pub(crate) trait Keyed {
    /// Whether that image is gone, so the entry can never be asked for again.
    fn gone(&self) -> bool;
}
/// The scene tone stage's measures (`pipeline::tone::photo_measures`) and, once a render
/// needs it, the photo's haze (`pipeline::tone::photo_haze`), per measurement copy and
/// the settings they read: both read the same scene values.
pub(crate) type MeasuresCache =
    std::sync::Mutex<Lru<MeasuresKey, crate::develop::scene_tone::Measured>>;

pub(crate) struct Lru<K, V> {
    /// Most recently used first.
    entries: Vec<(K, Arc<V>, usize)>,
}
impl<K, V> Default for Lru<K, V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}
impl<K: PartialEq, V> Lru<K, V> {
    pub(crate) fn get_or_try(
        &mut self,
        key: K,
        bytes: impl Fn(&V) -> usize,
        make: impl FnOnce() -> Result<V>,
    ) -> Result<Arc<V>> {
        if let Some(i) = self.entries.iter().position(|(k, ..)| *k == key) {
            let entry = self.entries.remove(i);
            let value = entry.1.clone();
            self.entries.insert(0, entry);
            return Ok(value);
        }
        let value = Arc::new(make()?);
        let size = bytes(&value);
        if size <= BUDGET {
            self.entries.insert(0, (key, value.clone(), size));
            self.entries.truncate(ENTRIES);
            while self.entries.iter().map(|e| e.2).sum::<usize>() > BUDGET {
                self.entries.pop();
            }
        }
        Ok(value)
    }
    /// The value for `key`, made most recently used.
    pub(crate) fn get(&mut self, key: &K) -> Option<Arc<V>> {
        let i = self.entries.iter().position(|(k, ..)| k == key)?;
        let entry = self.entries.remove(i);
        let value = entry.1.clone();
        self.entries.insert(0, entry);
        Some(value)
    }
    /// The most recently used value whose key satisfies `pred`, without changing LRU order.
    pub(crate) fn find_value(&self, pred: impl Fn(&K) -> bool) -> Option<Arc<V>> {
        self.entries
            .iter()
            .find(|(k, ..)| pred(k))
            .map(|(_, v, _)| v.clone())
    }
    pub(crate) fn insert(&mut self, key: K, value: Arc<V>, size: usize) {
        if size <= BUDGET {
            self.entries.retain(|(k, ..)| *k != key);
            self.entries.insert(0, (key, value, size));
            self.entries.truncate(ENTRIES);
            while self.entries.iter().map(|e| e.2).sum::<usize>() > BUDGET {
                self.entries.pop();
            }
        }
    }
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
    /// Removes the entries whose image is gone; how many went.
    fn forget_gone(&mut self) -> usize
    where
        K: Keyed,
    {
        let before = self.entries.len();
        self.entries.retain(|(key, ..)| !key.gone());
        before - self.entries.len()
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
    /// The kept values, most recently used first.
    #[cfg(test)]
    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|e| e.1.as_ref())
    }
}

/// Identity of a shared value. Keys hold it weakly: its address stays unique while the
/// key exists (the allocation outlives the last strong reference), but its pixels are
/// freed once nothing else uses it, so an entry never keeps an image of an earlier edit
/// alive (an AI Denoise blend per Amount, a retouched image per spot).
pub(crate) struct Same<T>(std::sync::Weak<T>);
impl<T> Same<T> {
    pub(crate) fn of(value: &Arc<T>) -> Self {
        Self(Arc::downgrade(value))
    }
    pub(crate) fn is(&self, value: &Arc<T>) -> bool {
        std::ptr::eq(self.0.as_ptr(), Arc::as_ptr(value))
    }
    pub(crate) fn as_ptr(&self) -> *const T {
        self.0.as_ptr()
    }
}
impl<T> Keyed for Same<T> {
    fn gone(&self) -> bool {
        self.0.strong_count() == 0
    }
}
impl<T> Clone for Same<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> PartialEq for Same<T> {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Weak::ptr_eq(&self.0, &other.0)
    }
}

/// Identity of an image kept solely on the GPU (no full-resolution CPU `CameraImage`),
/// held weakly by cache keys so dropping the GPU buffer marks every stage keyed by it
/// as gone.
pub(crate) struct GpuImageTag;

/// Weak identity of a camera image on either the CPU (`CameraImage`) or the GPU only
/// (`GpuImageTag`). Keys never keep pixel buffers alive.
#[derive(Clone, PartialEq)]
pub(crate) enum ImageKey {
    Cpu(Same<CameraImage>),
    Gpu(Same<GpuImageTag>),
}
impl ImageKey {
    pub(crate) fn cpu(image: &Arc<CameraImage>) -> Self {
        Self::Cpu(Same::of(image))
    }
    pub(crate) fn gpu(tag: &Arc<GpuImageTag>) -> Self {
        Self::Gpu(Same::of(tag))
    }
    pub(crate) fn is_cpu(&self, image: &Arc<CameraImage>) -> bool {
        matches!(self, Self::Cpu(s) if s.is(image))
    }
    pub(crate) fn cpu_ptr(&self) -> Option<*const CameraImage> {
        match self {
            Self::Cpu(s) => Some(s.as_ptr()),
            Self::Gpu(_) => None,
        }
    }
}
impl Keyed for ImageKey {
    fn gone(&self) -> bool {
        match self {
            Self::Cpu(s) => s.gone(),
            Self::Gpu(s) => s.gone(),
        }
    }
}

/// A measurement copy's key: the full-resolution image it is reduced from, and
/// whether it carries the file's own lens shading
/// ([`Recipe::file_lens_correction_left_out`], see `pipeline::measurement_source`).
#[derive(Clone, PartialEq)]
pub(crate) struct MeasuredKey {
    pub(crate) image: ImageKey,
    pub(crate) file_correction: bool,
}
impl Keyed for MeasuredKey {
    fn gone(&self) -> bool {
        self.image.gone()
    }
}

/// The recipe as the cached stages read it: the samples, camera color, and the photo's
/// measures.
struct StageRecipes {
    samples: Recipe,
    color: Recipe,
    measures: Recipe,
}
/// The recipe as the camera color (S1: a negative's conversion, white balance, the
/// profile's matrix and HueSatMap, Camera Calibration) reads it.
pub(crate) fn color_recipe(r: &Recipe) -> Recipe {
    stage_recipes(r).color
}
/// Splits `r` into what each cached stage reads. `Recipe` and `Effects` are taken
/// apart without `..`, so adding a field to either is a compile error here until it is
/// placed: a stage that reads a field it does not key on would reuse stale results.
fn stage_recipes(r: &Recipe) -> StageRecipes {
    let Recipe {
        lens_builtin,
        lens_file_correction,
        lens_profile,
        lens_profile_choice,
        lens_distortion,
        lens_vignetting,
        lens_manual_distortion,
        lens_ca,
        // The film negative conversion renders first in the per-pixel stage, and the
        // photo's measures read the positive it makes. The samples are of the camera
        // image before it, and don't.
        negative,
        crop,
        rotation,
        straighten,
        // Whether the angle is Auto's: rendering reads only the angle.
        straighten_auto: _,
        constrain_crop,
        flip_x,
        flip_y,
        transform,
        upright,
        noise_luma,
        noise_chroma,
        ai_denoise,
        // AI Upscale swaps the base `CameraImage` before stage caching, so the
        // resulting 2× image is keyed directly via `ImageKey`.
        ai_upscale: _,
        effects,
        // White balance, the profile and the camera's exposure render in the per-pixel
        // stage, and the photo's measures read them (Temperature and Tint set the
        // white balance; the look's strength changes the profile once
        // `Recipe::resolved` has applied it; kept anyway, so they can only
        // over-invalidate).
        wb,
        temperature,
        tint,
        incremental_temperature,
        incremental_tint,
        auto_white_balance,
        profile,
        profile_amount,
        camera_exposure,
        // The measures are taken with Exposure at 0. Shadows and Highlights render per
        // pixel, from a map built per render; spot removal changes the source image,
        // which every key holds.
        exposure: _,
        shadows: _,
        highlights: _,
        retouch: _,
        red_eye: _,
        // Infrared Dust Removal and AI Film Dust Removal change the source image too.
        infrared_dust: _,
        film_dust: _,
        contrast: _,
        whites: _,
        blacks: _,
        black_point: _,
        white_point: _,
        midtone: _,
        curve: _,
        curve_saturation: _,
        saturation: _,
        vibrance: _,
        hsl: _,
        point_colors: _,
        grading: _,
        sharpening: _,
        sharpening_radius: _,
        sharpening_detail: _,
        sharpening_masking: _,
        masks: _,
        // Not read by the cached stages: every render through them is SDR (an HDR
        // edit renders its SDR rendition, `Recipe::resolved`), and the HDR master
        // (`quality::render_hdr`) runs without the stage cache. HDR reads begin after
        // the scene tone stage's measures, in the per-pixel stage.
        hdr: _,
        // Not read by the cached stages: extension filters run after the per-pixel
        // stage (display) and after sharpening/vignette/grain (finish).
        filters: _,
        // Not read when rendering: switched-off panels are bypassed before the stages
        // (see `Recipe::as_rendered`).
        panels: _,
        preset_name: _,
        unknown: _,
    } = r;
    let Effects {
        luma_detail,
        luma_contrast,
        chroma_detail,
        chroma_smoothness,
        // Clarity is in the map, built per render, and Texture makes its own image,
        // keyed by `TextureKey`.
        clarity: _,
        texture: _,
        // Camera Calibration renders in the per-pixel stage, and the photo's measures
        // read it.
        calibration,
        shadow_tint,
        // Read only by the per-pixel stage and the finishing stages after these.
        channels: _,
        parametric: _,
        splits: _,
        monochrome: _,
        gray_mix: _,
        balance: _,
        blending: _,
        global_grade: _,
        dehaze: _,
        grain: _,
        grain_size: _,
        grain_roughness: _,
        grain_seed: _,
        vignette: _,
        vignette_midpoint: _,
        vignette_roundness: _,
        vignette_feather: _,
        vignette_highlights: _,
        vignette_style: _,
        // Manual Vignetting scales the camera image.
        lens_vignette,
        lens_vignette_midpoint,
        defringe: _,
        defringe_ranges: _,
    } = effects;
    let color = Recipe {
        negative: negative.clone(),
        wb: *wb,
        temperature: *temperature,
        tint: *tint,
        incremental_temperature: *incremental_temperature,
        incremental_tint: *incremental_tint,
        auto_white_balance: *auto_white_balance,
        profile: profile.clone(),
        profile_amount: *profile_amount,
        camera_exposure: *camera_exposure,
        effects: Effects {
            calibration: *calibration,
            shadow_tint: *shadow_tint,
            ..Default::default()
        },
        ..Default::default()
    };
    // For a converted negative, measurements exclude pixels outside the crop so a
    // cropped-out film holder does not bias tone, haze or contrast statistics.
    let mut measures = color.clone();
    if negative.is_some() {
        measures.crop = *crop;
        measures.rotation = *rotation;
        measures.straighten = *straighten;
        measures.constrain_crop = *constrain_crop;
        measures.flip_x = *flip_x;
        measures.flip_y = *flip_y;
        measures.transform = *transform;
        measures.upright = upright.clone();
        measures.lens_builtin = *lens_builtin;
        measures.lens_file_correction = *lens_file_correction;
        measures.lens_profile = *lens_profile;
        measures.lens_profile_choice = lens_profile_choice.clone();
        measures.lens_distortion = *lens_distortion;
        measures.lens_manual_distortion = *lens_manual_distortion;
        measures.lens_ca = *lens_ca;
    }
    StageRecipes {
        // Geometry, lens correction and noise reduction.
        samples: Recipe {
            crop: *crop,
            rotation: *rotation,
            straighten: *straighten,
            constrain_crop: *constrain_crop,
            flip_x: *flip_x,
            flip_y: *flip_y,
            transform: *transform,
            upright: upright.clone(),
            lens_builtin: *lens_builtin,
            lens_file_correction: *lens_file_correction,
            lens_profile: *lens_profile,
            lens_profile_choice: lens_profile_choice.clone(),
            lens_distortion: *lens_distortion,
            lens_vignetting: *lens_vignetting,
            lens_manual_distortion: *lens_manual_distortion,
            lens_ca: *lens_ca,
            noise_luma: *noise_luma,
            noise_chroma: *noise_chroma,
            ai_denoise: *ai_denoise,
            effects: Effects {
                luma_detail: *luma_detail,
                luma_contrast: *luma_contrast,
                chroma_detail: *chroma_detail,
                chroma_smoothness: *chroma_smoothness,
                lens_vignette: *lens_vignette,
                lens_vignette_midpoint: *lens_vignette_midpoint,
                ..Default::default()
            },
            ..Default::default()
        },
        // The negative conversion, white balance, the profile's color and calibration,
        // at the camera's exposure.
        color,
        measures,
    }
}

/// The photo's measures: the measurement copy they are taken on (whose metadata they
/// read), the camera stage and the recipe fields they read.
#[derive(PartialEq)]
pub(crate) struct MeasuresKey {
    copy: Same<CameraImage>,
    /// The copy without retouching, which the darkest level is measured on.
    unretouched: Option<Same<CameraImage>>,
    /// The signed `MAX_EDGE` copy, which a raw photo's Contrast pivot is measured on.
    signed: Option<Same<CameraImage>>,
    matrix: [[u32; 3]; 3],
    clip: [u32; 3],
    file_correction: bool,
    hdr_lens_correction: bool,
    recipe: Recipe,
}
impl Keyed for MeasuresKey {
    fn gone(&self) -> bool {
        self.copy.gone()
    }
}
impl MeasuresKey {
    pub(crate) fn new(
        copy: &Arc<CameraImage>,
        unretouched: Option<&Arc<CameraImage>>,
        signed: Option<&Arc<CameraImage>>,
        r: &Recipe,
        camera: crate::develop::Camera,
    ) -> Self {
        let file_correction = !r.file_lens_correction_left_out(&copy.metadata);
        Self {
            copy: Same::of(copy),
            unretouched: unretouched.map(Same::of),
            signed: signed.map(Same::of),
            matrix: camera.matrix.map(|row| row.map(f32::to_bits)),
            clip: camera.clip.map(f32::to_bits),
            file_correction,
            hdr_lens_correction: file_correction
                && r.file_lens_correction(&copy.metadata).is_some(),
            recipe: stage_recipes(r).measures,
        }
    }
    /// Whether `other` shares the same copy and every non-white-balance setting read by
    /// `as_shot_stage` (valid when the profile supplies an as-shot white balance).
    pub(crate) fn as_shot_same(&self, other: &Self) -> bool {
        if self.copy != other.copy
            || self.file_correction != other.file_correction
            || self.hdr_lens_correction != other.hdr_lens_correction
        {
            return false;
        }
        let strip_wb = |r: &Recipe| Recipe {
            wb: [1.; 3],
            temperature: 0.,
            tint: 0.,
            incremental_temperature: 0.,
            incremental_tint: 0.,
            ..r.clone()
        };
        strip_wb(&self.recipe) == strip_wb(&other.recipe)
    }
}

/// The measured Texture's detail and image: the source image, its scale and (for the
/// image) the amount.
#[derive(Clone, PartialEq)]
pub(crate) struct TextureKey {
    image: Same<CameraImage>,
    scale: u32,
    amount: u32,
}
impl Keyed for TextureKey {
    fn gone(&self) -> bool {
        self.image.gone()
    }
}
impl TextureKey {
    pub(crate) fn new(image: &Arc<CameraImage>, scale: f32, amount: f32) -> Self {
        Self {
            image: Same::of(image),
            scale: scale.to_bits(),
            amount: amount.to_bits(),
        }
    }
}
/// Samples of an output region: geometry, lens correction and noise reduction.
#[derive(PartialEq)]
pub(crate) struct SampleKey {
    image: ImageKey,
    size: [u32; 2],
    crop: [u32; 4],
    region: [u32; 4],
    spread: u32,
    recipe: Recipe,
}
impl Keyed for SampleKey {
    fn gone(&self) -> bool {
        self.image.gone()
    }
}
impl SampleKey {
    pub(crate) fn new(
        toned: &Toned,
        r: &Recipe,
        g: &Geometry,
        region: [u32; 4],
        spread: f32,
    ) -> Self {
        Self::for_image(ImageKey::cpu(&toned.image), r, g, region, spread)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn for_image(
        image: ImageKey,
        r: &Recipe,
        g: &Geometry,
        region: [u32; 4],
        spread: f32,
    ) -> Self {
        Self {
            image,
            size: [g.width, g.height],
            crop: g.crop().map(f32::to_bits),
            region,
            spread: spread.to_bits(),
            recipe: stage_recipes(r).samples,
        }
    }
}

/// Mask weights of a region: where its samples come from, and the shapes of the
/// masks that render (not their sliders, which apply later). Range components read
/// the developed colors, so then the rest of the recipe counts too.
#[derive(PartialEq)]
pub(crate) struct MaskKey {
    samples: SampleKey,
    masks: Vec<(Vec<crate::model::masks::MaskComponent>, bool)>,
    recipe: Option<Recipe>,
    /// Range masks read developed colors, which depend on `measure_crop` for negatives.
    measure_crop: Option<crate::develop::MeasureCrop>,
}
impl Keyed for MaskKey {
    fn gone(&self) -> bool {
        self.samples.gone()
    }
}
impl MaskKey {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn for_image(
        image: ImageKey,
        toned: &Toned,
        r: &Recipe,
        filters: &super::filters::ResolvedFilters,
        g: &Geometry,
        region: [u32; 4],
        spread: f32,
        ranges: bool,
    ) -> Self {
        Self {
            samples: SampleKey::for_image(image, r, g, region, spread),
            masks: super::masks::active_masks(&r.masks, filters)
                .map(|(_, m)| (m.components.clone(), m.invert))
                .collect(),
            recipe: ranges.then(|| {
                let mut key_r = Recipe {
                    masks: Vec::new(),
                    filters: Vec::new(),
                    ..r.clone()
                };
                // Range masks evaluate pre-vignette and pre-grain colors, so changing
                // post-crop vignette or grain never invalidates cached mask weights.
                key_r.effects.reset_post_crop();
                key_r
            }),
            measure_crop: (ranges && r.negative.is_some())
                .then_some(toned.measure_crop)
                .flatten(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Which edits each cached stage recomputes for: the stages before the per-pixel
    /// one must change with their own settings and must not with later ones.
    #[test]
    fn stage_keys_follow_the_settings_each_stage_reads() {
        let base = Recipe::default();
        let edit = |f: &dyn Fn(&mut Recipe)| {
            let mut r = base.clone();
            f(&mut r);
            r
        };
        let changes = |r: &Recipe| stage_recipes(&base).samples != stage_recipes(r).samples;
        // (edit, changes the samples)
        let negative = Some(crate::model::negative::NegativeConversion::new(
            crate::model::negative::FilmType::Colour,
        ));
        let cases: [(&str, Recipe, bool); 17] = [
            ("temperature", edit(&|r| r.temperature = 3000.), false),
            (
                "negative conversion",
                edit(&|r| r.negative = negative.clone()),
                false,
            ),
            (
                "file's lens correction",
                edit(&|r| r.lens_file_correction = false),
                true,
            ),
            ("lens vignetting", edit(&|r| r.lens_vignetting = 0.5), true),
            (
                "manual vignetting",
                edit(&|r| r.effects.lens_vignette = -0.5),
                true,
            ),
            ("lens CA", edit(&|r| r.lens_ca = true), true),
            ("distortion", edit(&|r| r.lens_distortion = 0.5), true),
            (
                "manual distortion",
                edit(&|r| r.lens_manual_distortion = -0.3),
                true,
            ),
            ("crop", edit(&|r| r.crop = [0.1, 0.1, 0.9, 0.9]), true),
            ("straighten", edit(&|r| r.straighten = 2.), true),
            ("constrain crop", edit(&|r| r.constrain_crop = true), true),
            ("noise", edit(&|r| r.noise_luma = 0.3), true),
            (
                "chroma detail",
                edit(&|r| r.effects.chroma_detail = 0.1),
                true,
            ),
            ("exposure", edit(&|r| r.exposure = 1.), false),
            ("curve", edit(&|r| r.contrast = 0.4), false),
            ("defringe", edit(&|r| r.effects.defringe = [0.5, 0.]), false),
            ("sharpening", edit(&|r| r.sharpening = 0.9), false),
        ];
        for (name, r, samples) in cases {
            assert_eq!(changes(&r), samples, "{name}");
        }
        // (edit, changes the photo's measures)
        let measures = |r: &Recipe| stage_recipes(&base).measures != stage_recipes(r).measures;
        let cases: [(&str, Recipe, bool); 16] = [
            (
                "negative conversion",
                edit(&|r| r.negative = negative.clone()),
                true,
            ),
            (
                "film base",
                edit(&|r| {
                    r.negative =
                        negative
                            .clone()
                            .map(|n| crate::model::negative::NegativeConversion {
                                base: [0.9, 0.55, 0.3],
                                ..n
                            })
                }),
                true,
            ),
            ("white balance", edit(&|r| r.wb = [1.2, 1., 0.8]), true),
            ("temperature", edit(&|r| r.temperature = 3000.), true),
            ("tint", edit(&|r| r.tint = 10.), true),
            // A rendered file's white balance.
            (
                "relative temperature",
                edit(&|r| r.incremental_temperature = 30.),
                true,
            ),
            ("relative tint", edit(&|r| r.incremental_tint = -20.), true),
            ("profile amount", edit(&|r| r.profile_amount = 0.5), true),
            ("camera exposure", edit(&|r| r.camera_exposure = 0.3), true),
            (
                "calibration",
                edit(&|r| r.effects.calibration[1] = [0.2, 0.]),
                true,
            ),
            ("shadow tint", edit(&|r| r.effects.shadow_tint = 0.2), true),
            ("exposure", edit(&|r| r.exposure = 1.), false),
            ("whites", edit(&|r| r.whites = 0.5), false),
            ("shadows", edit(&|r| r.shadows = 0.5), false),
            ("dehaze", edit(&|r| r.effects.dehaze = 0.5), false),
            ("crop", edit(&|r| r.crop = [0.1, 0.1, 0.9, 0.9]), false),
        ];
        for (name, r, changed) in cases {
            assert_eq!(measures(&r), changed, "{name}");
        }
        // With a negative conversion active, crop and geometry changes invalidate the
        // photo's measures (so cropped-out film holders are excluded) without changing
        // the per-pixel camera color recipe.
        let mut neg_base = base.clone();
        neg_base.negative = negative;
        let neg_edit = |f: &dyn Fn(&mut Recipe)| {
            let mut r = neg_base.clone();
            f(&mut r);
            r
        };
        for (name, r) in [
            (
                "negative crop",
                neg_edit(&|r| r.crop = [0.1, 0.1, 0.9, 0.9]),
            ),
            ("negative straighten", neg_edit(&|r| r.straighten = 2.)),
            ("negative rotation", neg_edit(&|r| r.rotation = 1)),
            ("negative flip", neg_edit(&|r| r.flip_x = true)),
            (
                "negative transform",
                neg_edit(&|r| r.transform.vertical = 0.2),
            ),
            (
                "negative lens distortion",
                neg_edit(&|r| r.lens_manual_distortion = -0.2),
            ),
        ] {
            assert_ne!(
                stage_recipes(&neg_base).measures,
                stage_recipes(&r).measures,
                "{name} changes measures"
            );
            assert_eq!(
                color_recipe(&neg_base),
                color_recipe(&r),
                "{name} keeps camera color"
            );
        }
    }
    #[test]
    fn lru_keeps_recent_entries_within_budget() -> Result<()> {
        let mut lru: Lru<u32, Vec<u8>> = Lru::default();
        let mut made = 0;
        let mut get = |lru: &mut Lru<u32, Vec<u8>>, key: u32, size: usize| {
            lru.get_or_try(key, Vec::len, || {
                made += 1;
                Ok(vec![0; size])
            })
            .map(|_| made)
        };
        let n = ENTRIES as u32;
        for key in 1..=n {
            assert_eq!(get(&mut lru, key, 10)?, key);
        }
        // Hits make nothing; key 1 becomes the most recently used.
        assert_eq!(get(&mut lru, 1, 10)?, n);
        // A new key evicts the least recently used one, key 2.
        assert_eq!(get(&mut lru, n + 1, 10)?, n + 1);
        assert_eq!(get(&mut lru, 1, 10)?, n + 1);
        assert_eq!(get(&mut lru, 2, 10)?, n + 2);
        // Oversized results are returned but not kept.
        assert_eq!(get(&mut lru, n + 2, BUDGET + 1)?, n + 3);
        assert_eq!(lru.len(), ENTRIES);
        assert!(
            lru.get_or_try(0, Vec::len, || anyhow::bail!("cancelled"))
                .is_err()
        );
        assert_eq!(lru.len(), ENTRIES);
        Ok(())
    }
    #[test]
    fn mask_key_tracks_measure_crop_for_negative_range_masks() {
        let im = Arc::new(CameraImage {
            width: 32,
            height: 24,
            pixels: vec![[0.5; 3]; 32 * 24].into(),
            metadata: Default::default(),
            recovered: Default::default(),
            hdr: Default::default(),
            infrared: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
        });
        let toned = |measure_crop| Toned {
            image: im.clone(),
            scale: 1.,
            untextured: None,
            measured: None,
            unretouched: None,
            signed_measured: None,
            measures: None,
            measure_crop,
            ca_applied: false,
        };
        let mut r = Recipe {
            negative: Some(crate::model::negative::NegativeConversion::new(
                crate::model::negative::FilmType::Colour,
            )),
            ..Default::default()
        };
        let g = Geometry::new(&im, &r, 0);
        let region = [0, 0, g.width, g.height];
        let a = Some(crate::develop::MeasureCrop {
            crop: [0.1, 0.1, 0.9, 0.9],
            constrain_crop: false,
        });
        let b = Some(crate::develop::MeasureCrop {
            crop: [0.2, 0.2, 0.8, 0.8],
            constrain_crop: false,
        });
        let key = ImageKey::cpu(&im);
        let empty = crate::develop::filters::ResolvedFilters::none();
        assert!(
            MaskKey::for_image(key.clone(), &toned(a), &r, &empty, &g, region, 0., true)
                != MaskKey::for_image(key.clone(), &toned(b), &r, &empty, &g, region, 0., true),
            "range mask on a negative must invalidate when measure_crop changes"
        );
        assert!(
            MaskKey::for_image(key.clone(), &toned(a), &r, &empty, &g, region, 0., false)
                == MaskKey::for_image(key.clone(), &toned(b), &r, &empty, &g, region, 0., false),
            "non-range mask does not depend on measure_crop"
        );
        r.negative = None;
        assert!(
            MaskKey::for_image(key.clone(), &toned(a), &r, &empty, &g, region, 0., true)
                == MaskKey::for_image(key, &toned(b), &r, &empty, &g, region, 0., true),
            "positive photo range mask does not depend on measure_crop"
        );
    }
}
