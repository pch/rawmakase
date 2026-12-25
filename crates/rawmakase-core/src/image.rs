//! A decoded image: a photo's pixels, ready to render.
use crate::Recipe;
use rawmakase_model::camera_data::CameraImage;
use rawmakase_model::storage::Identity;
use rayon::prelude::*;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// A photo's decoded pixels, made by [`Photo::decode`](crate::Photo::decode).
///
/// Its buffers are not an app's to reach into: a renderer and an export take the
/// handle, and [`Image::stats`] says what a caller may want to know of the
/// decode. Cheap to clone, the pixels are shared; `Send` and `Sync`.
#[derive(Clone)]
pub struct Image {
    image: Arc<CameraImage>,
    source: Arc<Path>,
    /// The file as the photo that decoded it opened it.
    identity: Option<Identity>,
    highest: Arc<OnceLock<f32>>,
}

/// What a decode measured, as plain numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecodeStats {
    /// The decoded image's width in pixels, before orientation and crop.
    pub width: u32,
    /// Its height in pixels, before orientation and crop.
    pub height: u32,
    /// Whether this is a reduced image rather than a full-resolution decode: either
    /// a RAW's draft decode ([`Decode::Half`](crate::Decode::Half), half size for a
    /// mosaic and for a DNG beyond 100 megapixels, full size for a smaller RAW that
    /// is not a mosaic) or a shrunken copy made by [`Image::preview`]. Always false
    /// for a full decode of a rendered file (a JPEG, a PNG…), which has one decode.
    pub reduced: bool,
    /// What the decoder multiplied the samples by to bring them to scale. Always
    /// 1 with RAWmakase's own decoders; here because the command line prints it.
    pub scale: f32,
    /// How many of the sensor's samples were at their highest level: clipped.
    pub clipped_samples: u32,
    /// The highest value of any channel of the decoded image. The samples are
    /// white balanced, so a clipped channel reads above 1, the sensor's white
    /// level.
    pub highest_level: f32,
}

impl Image {
    pub(crate) fn new(image: Arc<CameraImage>, source: &Path, identity: Option<Identity>) -> Self {
        Self {
            image,
            source: source.into(),
            identity,
            highest: Arc::default(),
        }
    }

    /// Whether this is a decode of the file at `path` as `identity` names
    /// it: the same file, however its path is spelled, and the same photo
    /// when both identities were read, as the catalog judges one only
    /// touched since. An identity alone is not enough: it is the size and
    /// the first 64 KB, which two scans with the same border can share.
    pub(crate) fn is_of(&self, path: &Path, identity: Option<&Identity>) -> bool {
        let same_file = *self.source == *path
            || matches!(
                (std::fs::canonicalize(&self.source), std::fs::canonicalize(path)),
                (Ok(ours), Ok(theirs)) if ours == theirs
            );
        same_file
            && match (&self.identity, identity) {
                (Some(ours), Some(theirs)) => ours.same_photo(theirs),
                _ => true,
            }
    }

    pub(crate) fn camera(&self) -> &Arc<CameraImage> {
        &self.image
    }

    /// A reduced-resolution, highlight-recovered copy of this decoded image whose long
    /// edge fits within `max_edge` pixels, preserving `photo_scale()` for scale-aware
    /// develop stages (Grain, Clarity, Texture, Sharpening, Vignette).
    ///
    /// Returns a clone unchanged when `max_edge == 0` or the image already fits within
    /// `max_edge`. For a RAW image, highlights are recovered at the source resolution
    /// before reduction (reusing any already-recovered buffer on this image) so small
    /// clipped highlights are preserved and are not recovered a second time when
    /// rendered or exported. Tone and local-tone measurements derived during a reduced
    /// export read the reduced preview pixels rather than full-resolution signed shadow
    /// samples; use full-resolution export for exact Lightroom parity.
    pub fn preview(&self, max_edge: u32, cancel: crate::Cancel<'_>) -> crate::Result<Self> {
        crate::photo::cancelled(cancel, "Preview cancelled")?;
        if max_edge == 0 || self.image.width.max(self.image.height) <= max_edge {
            return Ok(self.clone());
        }
        let mut reduced = if self.image.metadata.is_rendered() {
            rawmakase_engine::develop::preview(&self.image, max_edge)
        } else {
            let recovered = rawmakase_engine::develop::quality::recovered(&self.image, cancel)
                .map_err(crate::Error::of)?;
            crate::photo::cancelled(cancel, "Preview cancelled")?;
            rawmakase_engine::develop::preview(&recovered, max_edge)
        };
        crate::photo::cancelled(cancel, "Preview cancelled")?;
        reduced.fast = true;
        // Detach `lateral_ca` when the source decode has not been measured yet so
        // rendering this reduced copy with Auto Lateral CA never writes a reduced-res
        // measurement into the full-resolution decode's shared `OnceLock`.
        if self.image.metadata.lateral_ca.get().is_none() {
            reduced.metadata.lateral_ca = Default::default();
        }
        reduced.recovered = Default::default();
        reduced.pixels.share();
        let _ = reduced.recovered.set(Arc::new(reduced.clone()));
        Ok(Self::new(
            Arc::new(reduced),
            &self.source,
            self.identity.clone(),
        ))
    }

    /// Whether `recipe` can be exported directly from this image without
    /// dropping stages that require full-resolution data: AI Denoise, AI Film
    /// Dust Removal with an active dust map, and Infrared Dust Removal on a
    /// scan with an infrared plane. Always `true` for a full-resolution decode.
    pub fn can_export(&self, recipe: &Recipe) -> bool {
        self.full_size_only_feature(&recipe.0).is_none()
    }

    #[cfg_attr(not(feature = "export"), allow(dead_code))]
    pub(crate) fn full_size_only_feature(
        &self,
        recipe: &rawmakase_model::model::recipe::Recipe,
    ) -> Option<&'static str> {
        if !self.image.fast {
            return None;
        }
        let rendered = recipe.as_rendered();
        if rendered.ai_denoise.renders() {
            Some("AI Denoise")
        } else if rendered.ai_upscale.renders() {
            Some("AI Upscale")
        } else if rendered.film_dust.enabled && rendered.film_dust.asset.is_some() {
            Some("AI Film Dust Removal")
        } else if rendered.infrared_dust.enabled
            && self.image.metadata.has_infrared
            && self.image.infrared.plane().is_none()
        {
            Some("Infrared Dust Removal")
        } else {
            None
        }
    }

    /// The file this image was decoded from.
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// The decode's statistics. The highest level is measured the first time it
    /// is asked for (one pass over the pixels) and kept.
    pub fn stats(&self) -> DecodeStats {
        let image = &self.image;
        let highest = *self.highest.get_or_init(|| {
            let pixels = image.pixels.range(0..image.pixels.len());
            pixels
                .par_iter()
                .map(|p| p[0].max(p[1]).max(p[2]))
                .reduce(|| 0., f32::max)
        });
        DecodeStats {
            width: image.width,
            height: image.height,
            reduced: image.fast,
            scale: image.scale_factor,
            clipped_samples: image.scale_clipped,
            highest_level: highest,
        }
    }

    /// The size in pixels `recipe` renders this image at in full: oriented,
    /// cropped and transformed, as the renderer resolves it. A 100% region
    /// ([`View::Region`](crate::View::Region)) is given in these pixels.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a recipe that
    /// does not validate.
    pub fn output_size(&self, recipe: &Recipe) -> crate::Result<(u32, u32)> {
        self.size_at(recipe, 0)
    }

    /// The size in pixels `recipe` renders this image at in `view`: a Fit's
    /// whole photo, its long edge at most the view's, or a region's own size.
    pub fn size_in(&self, recipe: &Recipe, view: crate::View) -> crate::Result<(u32, u32)> {
        match (view, view.whole_edge()?) {
            (crate::View::Region([_, _, w, h]), _) => Ok((w, h)),
            (_, edge) => self.size_at(recipe, edge.unwrap_or(0)),
        }
    }

    pub(crate) fn size_at(&self, recipe: &Recipe, max_edge: u32) -> crate::Result<(u32, u32)> {
        rawmakase_engine::develop::quality::rendered_size(&self.image, &recipe.0, max_edge)
            .map_err(|e| crate::Error::of(rawmakase_model::error::Invalid::from_error(e).into()))
    }

    /// Computes mask `index` overlay alpha (`0..=255`) warped through the exact lens
    /// correction, crop, straighten, transform, rotation, and flip matching the output image.
    ///
    /// Resolves `recipe` for this image using the same panel policy as rendering: switched-off
    /// Transform and Lens Corrections panels do not shift the overlay, and a switched-off Masks
    /// panel returns `Ok(None)`. A `max_edge` of `0` evaluates at full output resolution,
    /// matching [`Image::preview`].
    ///
    /// For masks with range components (color or luminance range), the pre-mask developed image
    /// is rendered at the overlay dimensions so range weights reflect the actual photo pixels.
    /// Returns `Ok(None)` when mask `index` does not exist or has no components, and
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) if `recipe` does not validate.
    pub fn mask_overlay_weights(
        &self,
        recipe: &Recipe,
        index: usize,
        max_edge: u32,
    ) -> crate::Result<Option<(u32, u32, Vec<u8>)>> {
        let checked = recipe
            .0
            .checked()
            .map_err(|e| crate::Error::of(rawmakase_model::error::Invalid::from_error(e).into()))?;
        rawmakase_engine::develop::masks::overlay_weights_at(&self.image, &checked, index, max_edge)
            .map_err(crate::Error::of)
    }

    fn view_mapping(&self, recipe: &Recipe) -> rawmakase_engine::develop::ViewMapping<'_> {
        let resolved = recipe.0.resolved(&self.image.metadata);
        rawmakase_engine::develop::ViewMapping::new(&self.image, &resolved)
    }

    /// Image-space position (unclamped, `[0, 1]²` over the camera-oriented default crop)
    /// shown at rendered view position `(u, v)`.
    ///
    /// Resolves `recipe` for this image using the same panel policy as rendering.
    pub fn view_to_image(&self, recipe: &Recipe, u: f32, v: f32) -> [f32; 2] {
        self.view_mapping(recipe).to_image(u, v)
    }

    /// Rendered view position (`[0, 1]²`, unclamped) where image-space position `[x, y]` is shown.
    ///
    /// Resolves `recipe` for this image using the same panel policy as rendering.
    pub fn image_to_view(&self, recipe: &Recipe, x: f32, y: f32) -> [f32; 2] {
        self.view_mapping(recipe).to_view([x, y])
    }

    /// View-space radii `[rx, ry]` (as fractions of rendered view width and height) for a
    /// long-edge-normalized `radius` at image-space position `[x, y]`.
    ///
    /// Resolves `recipe` for this image using the same panel policy as rendering.
    pub fn view_radius(&self, recipe: &Recipe, x: f32, y: f32, radius: f32) -> [f32; 2] {
        self.view_mapping(recipe).view_radius([x, y], radius)
    }

    /// Batch version of [`Image::view_to_image`] reusing a single view mapping.
    ///
    /// `points_uv` contains packed `[u0, v0, u1, v1, ...]` coordinate pairs; any trailing
    /// unpaired element in an odd-length slice is ignored.
    pub fn view_points_to_image(&self, recipe: &Recipe, points_uv: &[f32]) -> Vec<f32> {
        let mapping = self.view_mapping(recipe);
        let (pairs, _) = points_uv.as_chunks::<2>();
        let mut out = Vec::with_capacity(pairs.len() * 2);
        for &[u, v] in pairs {
            let p = mapping.to_image(u, v);
            out.push(p[0]);
            out.push(p[1]);
        }
        out
    }

    /// Width over height of the camera-oriented image frame, used for long-edge-normalized units.
    pub fn image_aspect(&self) -> f32 {
        rawmakase_model::model::image_frame::ImageFrame::new(&self.image).aspect()
    }

    #[cfg(test)]
    pub(crate) fn with_lens(&self, lens: Option<rawmakase_model::optics::LensCorrection>) -> Self {
        let mut cloned = self.clone();
        Arc::make_mut(&mut cloned.image).metadata.lens = lens;
        cloned
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("source", &self.source)
            .field("width", &self.image.width)
            .field("height", &self.image.height)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use rawmakase_model::camera_data::{Metadata, Source};

    #[test]
    fn preview_keeps_fast_flag_on_recovered_when_source_was_already_recovered() {
        let (w, h) = (64, 48);
        let mut img = CameraImage {
            width: w,
            height: h,
            pixels: vec![[0.25, 0.35, 0.45]; (w * h) as usize].into(),
            metadata: Metadata {
                width: w,
                height: h,
                source: Source::Rendered,
                ..Default::default()
            },
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.0,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        img.pixels.share();
        let _ = img.recovered.set(Arc::new(img.clone()));
        let full = Image::new(Arc::new(img), std::path::Path::new("a.jpg"), None);
        let preview = full.preview(32, crate::Cancel::NEVER).unwrap();
        let rec = preview
            .image
            .recovered
            .get()
            .expect("preview marks itself recovered");
        assert!(preview.image.fast);
        assert!(
            rec.fast,
            "reduced preview's recovered copy must keep fast = true"
        );
    }
}
