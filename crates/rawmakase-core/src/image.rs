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
    /// Whether this is a RAW's reduced decode ([`Decode::Half`](crate::Decode::Half)),
    /// a draft that a full decode follows: half size for a mosaic and for a DNG
    /// beyond 100 megapixels, full size for a smaller RAW that is not a mosaic
    /// (the size is [`DecodeStats::width`] and [`DecodeStats::height`]). Always
    /// false for a rendered file (a JPEG, a PNG…), which has one decode.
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
    pub fn preview(
        &self,
        max_edge: u32,
        cancel: rawmakase_cancel::Cancel<'_>,
    ) -> crate::Result<Self> {
        if max_edge == 0 || self.image.width.max(self.image.height) <= max_edge {
            return Ok(self.clone());
        }
        let reduced = rawmakase_engine::develop::preview(&self.image, max_edge);
        let recovered = rawmakase_engine::develop::quality::with_recovered(reduced, cancel)
            .map_err(crate::Error::of)?;
        Ok(Self::new(
            Arc::new(recovered),
            &self.source,
            self.identity.clone(),
        ))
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
