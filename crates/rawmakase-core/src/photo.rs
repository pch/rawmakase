//! A photo: a file opened for developing, what the library knows of it
//! before its pixels are decoded, and its decode.
use crate::{Context, Error, Image, Recipe, Result};
use rawmakase_cancel::Cancel;
use rawmakase_decode::decode::FullSize;
use rawmakase_decode::photo::Opened;
use rawmakase_engine::develop::quality;
use rawmakase_interop::edits;
use rawmakase_model::camera_data::{self, CameraImage, Demosaic, Metadata};
use rawmakase_model::camera_profiles::CameraProfile;
use rawmakase_model::storage::Identity;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// How much of a photo a decode makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decode {
    /// A half-size draft, each pixel a 2 × 2 block of the sensor's mosaic: a
    /// first image to show while the full one decodes. A photo that is not a
    /// mosaic (a JPEG, a small RAW, a linear or monochrome DNG) decodes at full
    /// size either way, unless it is a linear or monochrome DNG larger than 100
    /// megapixels (a merged panorama), whose draft is half size too.
    Half,
    /// Every pixel, with highlights recovered, from the context's cache when
    /// it holds this file as it is now.
    Full,
}

/// A photo opened for developing: its file's metadata and the camera
/// profiles that fit it. Made by [`Context::open`]. `Send` and `Sync`.
///
/// It keeps no RAW file's bytes: a [`Photo::decode`] reads the file again,
/// and refuses it as [`ErrorKind::Changed`](crate::ErrorKind::Changed) when it
/// is no longer the file that was opened.
pub struct Photo {
    ctx: Context,
    path: PathBuf,
    /// The decoder's facts, which edits are made with.
    metadata: Metadata,
    info: crate::Metadata,
    profiles: Vec<Arc<CameraProfile>>,
    shown: Vec<crate::Profile>,
    profile_errors: Vec<String>,
    /// The file as it was opened; `None` when its identity could not be read,
    /// and then every decode is of whatever is there.
    identity: Option<Identity>,
    /// A rendered file (JPEG, PNG, TIFF…), which opening decodes.
    rendered: Option<Arc<CameraImage>>,
    /// A RAW's last full decode by [`Photo::decode`], while an [`Image`] of
    /// it is held: the next full decode, and an export's, is that one.
    full: Mutex<Weak<CameraImage>>,
}

impl Context {
    /// Opens the photo at `path`: a RAW by its extension, unless its content
    /// is a JPEG or a PNG, and anything else as a rendered file (JPEG, PNG,
    /// TIFF, WebP, AVIF, HEIF, JPEG XL). A TIFF under a name listed neither
    /// way (an Olympus ORI, a Sinarback STI) opens as the RAW it is when the
    /// RAW decoders read it. So does a RAW saved as a TIFF that has a mark of
    /// its container (an EOS-1D's, a Kodak DCS's, a Phase One or Leaf back's,
    /// a DNG named `.tif`) and a Raspberry Pi's JPEG with its raw block; a
    /// TIFF without such a mark opens rendered. Telling these apart costs a
    /// TIFF a few small reads and a JPEG one read of the file whole before it
    /// is decoded.
    ///
    /// A RAW's header and metadata are read, and its pixels are left for
    /// [`Photo::decode`]. A rendered file is decoded here, which is why opening
    /// takes a `cancel`. A photo without color data is fitted its Camera Look
    /// here, from the context's cache when it has one, as the desktop does.
    ///
    /// Errors: [`ErrorKind::Missing`](crate::ErrorKind::Missing) when there is
    /// no file, [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) for a
    /// file RAWmakase doesn't develop (a CMYK JPEG, a RAW its decoders don't
    /// read), and [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn open(&self, path: impl AsRef<Path>, cancel: Cancel<'_>) -> Result<Photo> {
        let path = path.as_ref();
        cancelled(cancel, "Opening cancelled")?;
        let identity = Identity::read(path).ok();
        let opened = rawmakase_decode::photo::open_by_content(path, self.lenses(), cancel)
            .map_err(Error::of)?;
        let metadata = opened.metadata().clone();
        let listed = self.profiles().listed(&metadata);
        let profiles = rawmakase_decode::camera_look::with_default(
            path,
            self.lenses(),
            &self.fits(),
            &metadata,
            listed.profiles,
            cancel,
        );
        // A Camera Look fit stopped short leaves the photo without it, which
        // would change where it starts: the open is cancelled, not made.
        cancelled(cancel, "Opening cancelled")?;
        let photo = Photo {
            ctx: self.clone(),
            path: path.to_path_buf(),
            info: crate::Metadata::of(&metadata),
            metadata,
            shown: profiles.iter().cloned().map(crate::Profile).collect(),
            profiles,
            profile_errors: listed.errors,
            identity,
            rendered: match opened {
                // Dropped: a decode reads the file again.
                Opened::Raw(_) => None,
                Opened::Rendered(image) => Some(Arc::new(image)),
            },
            full: Mutex::new(Weak::new()),
        };
        // The file read is the one whose identity was taken.
        photo.still_the_file_opened()?;
        Ok(photo)
    }
}

pub(crate) fn cancelled(cancel: Cancel<'_>, message: &'static str) -> Result<()> {
    cancel.check(message).map_err(|c| Error::of(c.into()))
}

impl Photo {
    /// The file this photo was opened from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the file says of itself: camera, lens, exposure and size.
    pub fn metadata(&self) -> &crate::Metadata {
        &self.info
    }

    /// The camera profiles that fit this photo, sorted by name.
    pub fn profiles(&self) -> &[crate::Profile] {
        &self.shown
    }

    /// The decoder's facts, which edits are made with.
    pub(crate) fn facts(&self) -> &Metadata {
        &self.metadata
    }

    pub(crate) fn camera_profiles(&self) -> &[Arc<CameraProfile>] {
        &self.profiles
    }

    /// The installed profile files that could not be read, one message each.
    pub fn profile_errors(&self) -> &[String] {
        &self.profile_errors
    }

    pub(crate) fn context(&self) -> &Context {
        &self.ctx
    }

    #[cfg_attr(not(feature = "export"), allow(dead_code))]
    pub(crate) fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    /// The settings this photo starts from when it has no edit: `defaults`,
    /// with the profiles that fit, as the desktop opens a new photo, and why
    /// the defaults chosen for it could not be used, when they could not (a
    /// preset that is gone, a profile this camera lacks). A rendered file (a
    /// JPEG, say) starts from its own look whatever they say.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) when they don't make a
    /// valid recipe.
    pub fn starting_recipe(&self, defaults: &crate::Defaults) -> Result<Started> {
        let resolved = edits::Start::Defaults(defaults.0.clone(), None)
            .resolve(&self.metadata, &self.profiles)
            .map_err(Error::of)?;
        let recipe = Recipe(resolved.recipe);
        recipe.validate()?;
        Ok(Started {
            recipe,
            note: resolved.warnings.into_iter().next(),
        })
    }

    /// Adobe Default for this photo — the baseline Lightroom and Camera Raw
    /// sidecars are stored relative to: Adobe Default for a RAW, and rendered
    /// defaults with HDR off for a rendered file (JPEG, PNG, TIFF), ignoring
    /// any configured raw defaults.
    ///
    /// Use this rather than [`Photo::starting_recipe`] as the base for
    /// [`Photo::apply_settings`] when reading a photo's own sidecar
    /// ([`Context::load_photo_settings`](crate::Context::load_photo_settings)):
    /// `starting_recipe` turns HDR on for a new HDR rendered photo, whereas a
    /// Lightroom sidecar keeps HDR off unless it sets `HDREditMode`.
    ///
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) when the resolved
    /// recipe does not validate.
    pub fn adobe_default(&self) -> Result<Recipe> {
        let resolved = edits::Start::AdobeDefault
            .resolve(&self.metadata, &self.profiles)
            .map_err(Error::of)?;
        let recipe = Recipe(resolved.recipe);
        recipe.validate()?;
        Ok(recipe)
    }

    /// Decodes the photo's pixels. A long operation: seconds for a large RAW
    /// that is not in the cache.
    ///
    /// A full decode is kept in the context's cache, when it has one and
    /// keeps decodes ([`ContextBuilder::keep_decodes`](crate::ContextBuilder::keep_decodes)), and comes
    /// from there next time. While an [`Image`] of the last full decode is
    /// held, a full decode, and an export, use it
    /// and read nothing; otherwise each decode reads the file again. Each
    /// checks that the file is still the one opened.
    ///
    /// Errors: [`ErrorKind::Changed`](crate::ErrorKind::Changed) when the file
    /// is no longer the one opened, [`ErrorKind::Missing`](crate::ErrorKind::Missing)
    /// when it is gone, and [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn decode(&self, decode: Decode, cancel: Cancel<'_>) -> Result<Image> {
        self.decode_in(decode, false, cancel)
    }

    /// [`Photo::decode`], or an export's decode (`for_export`), which reads
    /// the context's cache and leaves it as it was, as the desktop's does, and
    /// isn't held for the next decode. An app's own full decode is kept in the
    /// cache unless the context keeps none
    /// ([`ContextBuilder::keep_decodes`](crate::ContextBuilder::keep_decodes)),
    /// and is held either way.
    pub(crate) fn decode_in(
        &self,
        decode: Decode,
        for_export: bool,
        cancel: Cancel<'_>,
    ) -> Result<Image> {
        let keep = !for_export && self.ctx.keeps_decodes();
        cancelled(cancel, "Decoding cancelled")?;
        self.still_the_file_opened()?;
        let held = || {
            let full = self.full.lock().unwrap_or_else(PoisonError::into_inner);
            full.upgrade()
        };
        let image = match (&self.rendered, decode) {
            (Some(image), _) => image.clone(),
            (None, Decode::Full) if let Some(image) = held() => image,
            (None, _) => {
                let image = Arc::new(self.decode_raw(decode, keep, cancel)?);
                // An app's decode, which the next decode and an export use
                // while the app holds it; an export's own is let go of.
                if decode == Decode::Full && !for_export {
                    *self.full.lock().unwrap_or_else(PoisonError::into_inner) =
                        Arc::downgrade(&image);
                }
                image
            }
        };
        Ok(Image::new(image, &self.path, self.identity.clone()))
    }

    fn decode_raw(&self, decode: Decode, keep: bool, cancel: Cancel<'_>) -> Result<CameraImage> {
        let ctx = &self.ctx;
        let demosaic = Demosaic::default();
        // Keyed by the file as opened, not as it is now.
        let full = ctx
            .decoded()
            .map(|cache| FullSize::of_version(self.identity.as_ref(), demosaic, cache.clone()));
        // The cache's copy is looked for before the file is read, which it
        // spares. Its metadata is the photo's as opened, with the context's
        // lens profiles.
        if decode == Decode::Full
            && let Some(image) = full.as_ref().and_then(|full| full.cached(&self.metadata))
        {
            cancelled(cancel, "Decoding cancelled")?;
            return Ok(image);
        }
        let raw = rawmakase_decode::photo::open(&self.path, ctx.lenses()).map_err(Error::of)?;
        // The file read is still the one opened: one replaced before it was
        // read is neither decoded as this photo nor kept under its key.
        self.still_the_file_opened()?;
        let image = match (decode, full) {
            (Decode::Half, _) => raw.develop(camera_data::Decode::Half, cancel),
            (Decode::Full, Some(full)) => full.recovered(raw, keep, cancel),
            (Decode::Full, None) => raw
                .develop(camera_data::Decode::Full(demosaic), cancel)
                .and_then(|image| quality::with_recovered(image, cancel)),
        }
        .map_err(Error::of)?;
        // A cache's copy is read without a check of its own.
        cancelled(cancel, "Decoding cancelled")?;
        Ok(image)
    }

    /// Refuses an image that is not a decode of this photo's file, as
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid): what is measured
    /// on it would be another photo's.
    pub(crate) fn decoded_here(&self, image: &Image) -> Result<()> {
        if image.is_of(&self.path, self.identity.as_ref()) {
            return Ok(());
        }
        Err(Error::of(
            rawmakase_model::error::Invalid::new(format!(
                "{} is not a decode of {}",
                image.source().display(),
                self.path.display()
            ))
            .into(),
        ))
    }

    /// Refuses a file that is no longer the one opened: one replaced or
    /// changed since would be decoded in place of the photo shown.
    pub(crate) fn still_the_file_opened(&self) -> Result<()> {
        let Some(opened) = &self.identity else {
            return Ok(());
        };
        match Identity::read(&self.path) {
            // The same photo even when only its time changed (`touch`, a
            // cloud mount's rounding), as the catalog judges it.
            Ok(now) if now.same_photo(opened) => Ok(()),
            Ok(_) => Err(Error::of(
                rawmakase_model::error::Changed::new(format!(
                    "{} changed since it was opened",
                    self.path.display()
                ))
                .into(),
            )),
            Err(e) => Err(Error::of(e)),
        }
    }
}

/// Where a photo starts, from [`Photo::starting_recipe`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Started {
    /// The settings.
    pub recipe: Recipe,
    /// Why the raw defaults chosen for this photo could not be used, and
    /// what it started from instead, as the desktop says it.
    pub note: Option<String>,
}

impl std::fmt::Debug for Photo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Photo")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}
