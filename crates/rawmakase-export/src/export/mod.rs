//! Atomic JPEG, 16-bit TIFF, PNG and JPEG XL export with the ICC profile of the pixels'
//! color space (sRGB, Adobe RGB (1998) or ProPhoto RGB; HDR edits export as HDR TIFF,
//! JPEG XL or a gain-map JPEG), the camera's EXIF and the edit as Camera Raw XMP, as
//! Lightroom embeds them; and editable previews, the linear DNGs Develop edits an
//! offline photo from ([`editable_preview`]).
pub mod assemble;
pub mod batch;
pub mod editable_preview;
mod encode;
pub mod exif;
mod extended_xmp;
pub mod gain_map;
pub mod job;
mod jxl;
mod metadata;
pub mod queue;
mod size_limit;
pub use crate::storage::Replace;
use crate::{
    camera_data::Metadata,
    develop::ExportImage,
    export_settings::{ExportOptions, Format},
    rendered::Rendered,
    storage::is_raw,
};
use anyhow::{Result, ensure};
pub use size_limit::OverLimit;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};
use tempfile::NamedTempFile;

/// An export's pixels: an SDR render in its color space, or an HDR master encoded
/// for its HDR output.
#[derive(Clone)]
pub enum Pixels {
    Sdr(ExportImage),
    Hdr(HdrPixels),
    /// The SDR rendition (sRGB) with a gain map to the HDR master.
    GainMap(GainMapPixels),
}
impl Pixels {
    /// The image's size in pixels: a gain map's is its base's.
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Sdr(image) => (image.width(), image.height()),
            Self::Hdr(hdr) => (hdr.width, hdr.height),
            Self::GainMap(pair) => (pair.base.width(), pair.base.height()),
        }
    }
}
/// A gain-map export's renditions: its sRGB base and the map over it.
#[derive(Clone)]
pub struct GainMapPixels {
    pub base: ExportImage,
    /// One 8-bit sample a pixel, the base's size.
    pub map: Vec<u8>,
    pub metadata: gain_map::Metadata,
}
impl GainMapPixels {
    /// The gain map from `base`, the SDR rendition in sRGB, to `master`, of the same
    /// size.
    pub fn new(base: ExportImage, master: &crate::rendered::HdrImage) -> Result<Self> {
        use crate::color::hdr_output::HdrGamut;
        use rayon::prelude::*;
        ensure!(
            base.space() == crate::color::OutputSpace::Srgb
                && (base.width(), base.height()) == (master.width, master.height),
            "A gain map's base is the master's size, in sRGB"
        );
        let to_rgb = HdrGamut::Rec709.prophoto_to_rgb();
        let hdr: Vec<[f32; 3]> = master
            .pixels
            .par_iter()
            .map(|p| crate::color::mul(to_rgb, *p))
            .collect();
        let sdr: Vec<[f32; 3]> = base
            .pixels()
            .par_iter()
            .map(|p| p.map(|v| crate::color::srgb_decode(v.clamp(0., 1.))))
            .collect();
        let (map, metadata) = gain_map::compute(&sdr, &hdr)?;
        Ok(Self {
            base,
            map,
            metadata,
        })
    }
}
/// An HDR master encoded by [`HdrOutput::encode`]: PQ and HLG signal values (0–1) or
/// linear light (1 = graphics white), in its gamut, row by row.
///
/// [`HdrOutput::encode`]: crate::color::hdr_output::HdrOutput::encode
#[derive(Clone)]
pub struct HdrPixels {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 3]>,
    pub output: crate::color::hdr_output::HdrOutput,
}
impl HdrPixels {
    /// `master` encoded for `output`.
    pub fn encode(
        master: &crate::rendered::HdrImage,
        output: crate::color::hdr_output::HdrOutput,
    ) -> Self {
        use rayon::prelude::*;
        Self {
            width: master.width,
            height: master.height,
            pixels: master
                .pixels
                .par_iter()
                .map(|p| output.encode(*p, master.peak))
                .collect(),
            output,
        }
    }
    /// The brightest channel of the light the file holds, 1 = graphics white: in its gamut,
    /// where a saturated color's can be above the master's, and as far as its transfer
    /// reaches.
    pub fn brightest(&self) -> f32 {
        use rayon::prelude::*;
        self.pixels
            .par_iter()
            .map(|p| self.output.light(*p).into_iter().fold(0., f32::max))
            .reduce(|| 0., f32::max)
    }
}
impl Pixels {
    pub fn width(&self) -> u32 {
        match self {
            Self::Sdr(image) => image.width(),
            Self::Hdr(image) => image.width,
            Self::GainMap(image) => image.base.width(),
        }
    }
    pub fn height(&self) -> u32 {
        match self {
            Self::Sdr(image) => image.height(),
            Self::Hdr(image) => image.height,
            Self::GainMap(image) => image.base.height(),
        }
    }
}

/// What an export embeds besides pixels.
#[derive(Clone, Debug)]
pub struct Embed {
    /// The camera's EXIF, read from the RAW; the decoder's capture settings stand in
    /// when it could not be read.
    pub camera: Option<crate::exif::CameraExif>,
    /// Make, model and lens model from the decoder's metadata where the camera's EXIF
    /// has none: the camera's information is included.
    pub camera_fallback: bool,
    /// An XMP packet, e.g. the edit as Camera Raw settings.
    pub xmp: Option<String>,
    /// Pixels per inch recorded in the file.
    pub ppi: u32,
}
impl Default for Embed {
    fn default() -> Self {
        Self {
            camera: None,
            camera_fallback: true,
            xmp: None,
            ppi: 240,
        }
    }
}

pub fn export(
    path: &Path,
    source: &Path,
    image: &Rendered,
    m: &Metadata,
    options: &ExportOptions,
    replace: Replace,
) -> Result<Option<String>> {
    export_with(path, source, image, m, options, &Embed::default(), replace)
}

/// Exports `image`, encoded sRGB, to `path`.
pub fn export_with(
    path: &Path,
    source: &Path,
    image: &Rendered,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
    replace: Replace,
) -> Result<Option<String>> {
    let image = ExportImage::srgb(image.clone());
    write(path, source, &image, m, options, embed, replace, None).map(|n| n.map(|n| n.to_string()))
}

/// Exports `image` to `path` with the profile of its color space.
pub fn export_image(
    path: &Path,
    source: &Path,
    image: &ExportImage,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
    replace: Replace,
) -> Result<Option<String>> {
    write(path, source, image, m, options, embed, replace, None).map(|n| n.map(|n| n.to_string()))
}

/// Exports `pixels` to `path`: [`export_image`] of an SDR render, [`stage_pixels`] of
/// an HDR master or a gain map. Returns what the export has to say about the file
/// ([`Staged::note`]).
#[allow(clippy::too_many_arguments)]
pub fn export_pixels(
    path: &Path,
    source: &Path,
    pixels: &Pixels,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
    replace: Replace,
    in_flight: Option<&InFlight>,
) -> Result<Option<OverLimit>> {
    match pixels {
        Pixels::Sdr(image) => write(path, source, image, m, options, embed, replace, in_flight),
        Pixels::Hdr(_) | Pixels::GainMap(_) => {
            check_destination(path, source, replace)?;
            let staged = stage_pixels(path, pixels, m, options, embed, in_flight)?;
            crate::storage::persist(staged.file, path, replace)?;
            Ok(staged.note)
        }
    }
}

/// Refuses what an export of `source` may not write at `path`: a RAW file, and
/// `source` itself, as invalid, and a file that is there unless `replace` is
/// [`Replace::Overwrite`] (`Exists`). Checked as the file is written, and by
/// a caller that wants it refused before anything is decoded.
pub fn check_destination(path: &Path, source: &Path, replace: Replace) -> Result<()> {
    if is_raw(path) {
        return Err(
            rawmakase_model::error::Invalid::new("An export cannot overwrite a RAW file").into(),
        );
    }
    if path.exists() {
        if fs::canonicalize(path)? == fs::canonicalize(source)? {
            return Err(rawmakase_model::error::Invalid::new("Cannot overwrite source").into());
        }
        if replace != Replace::Overwrite {
            return Err(rawmakase_model::error::Exists::new("Destination already exists").into());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write(
    path: &Path,
    source: &Path,
    image: &ExportImage,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
    replace: Replace,
    in_flight: Option<&InFlight>,
) -> Result<Option<OverLimit>> {
    check_destination(path, source, replace)?;
    options.validate()?;
    let staged = stage_image(path, image, m, options, embed, in_flight)?;
    crate::storage::persist(staged.file, path, replace)?;
    Ok(staged.note)
}

/// An export encoded into a temporary file beside its destination. Should the
/// process end before it is put in place, the [`InFlight`] it was staged
/// with deletes it.
pub struct Staged {
    /// [`crate::storage::persist`] puts it in place; dropping it leaves nothing
    /// behind.
    pub file: NamedTempFile,
    /// What the export has to say about the file: a JPEG that couldn't be made as
    /// small as its size limit.
    pub note: Option<OverLimit>,
    /// Known to the [`InFlight`] it was staged with until the export is done
    /// with, either way.
    _unfinished: Option<Unfinished>,
}

/// The temporary files of the exports a program is writing, which a thread
/// cut off as it ends would leave behind: dropping a [`NamedTempFile`]
/// removes it, ending the process does not. The program that starts the
/// exports owns this (the desktop app keeps one for the exports it queues)
/// and deletes what is left as it ends ([`InFlight::remove_unfinished`]), so
/// one program's cleanup never deletes another's exports. Clones share the
/// list.
#[derive(Clone, Debug, Default)]
pub struct InFlight(Arc<Mutex<Vec<PathBuf>>>);
impl InFlight {
    fn paths(&self) -> std::sync::MutexGuard<'_, Vec<PathBuf>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn track(&self, path: &Path) -> Unfinished {
        self.paths().push(path.to_owned());
        Unfinished(self.clone(), path.to_owned())
    }
    /// Deletes the temporary files of the exports still being written, as
    /// the program ends without waiting for them. One put in place meanwhile
    /// is gone from its temporary path already.
    pub fn remove_unfinished(&self) {
        for path in self.paths().drain(..) {
            let _ = fs::remove_file(path);
        }
    }
}

/// A temporary file being written, for as long as this lives.
struct Unfinished(InFlight, PathBuf);
impl Drop for Unfinished {
    fn drop(&mut self) {
        let mut paths = self.0.paths();
        if let Some(at) = paths.iter().position(|p| *p == self.1) {
            paths.swap_remove(at);
        }
    }
}

/// The export of `image`, encoded sRGB, for `path`, encoded into a synced temporary
/// file in `path`'s folder.
pub fn stage(
    path: &Path,
    image: &Rendered,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
) -> Result<Staged> {
    stage_image(
        path,
        &ExportImage::srgb(image.clone()),
        m,
        options,
        embed,
        None,
    )
}

/// [`stage_image`], or for an HDR master [`stage_hdr`] and for a gain map
/// [`stage_gain_map`].
pub fn stage_pixels(
    path: &Path,
    pixels: &Pixels,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
    in_flight: Option<&InFlight>,
) -> Result<Staged> {
    match pixels {
        Pixels::Sdr(image) => stage_image(path, image, m, options, embed, in_flight),
        Pixels::Hdr(image) => stage_hdr(path, image, m, options, embed, in_flight),
        Pixels::GainMap(image) => stage_gain_map(path, image, m, options, embed, in_flight),
    }
}

/// A gain-map JPEG: the sRGB base as an SDR JPEG export is, with its ICC profile, EXIF
/// and XMP, the gain map's grayscale JPEG after it, and their ISO 21496-1 metadata and
/// MPF index. Any other format is refused before anything is written.
pub fn stage_gain_map(
    path: &Path,
    image: &GainMapPixels,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
    in_flight: Option<&InFlight>,
) -> Result<Staged> {
    ensure!(!is_raw(path), "An export cannot overwrite a RAW file");
    options.validate()?;
    let format = Format::from_path(path)
        .filter(|f| matches!(f, Format::Jpeg | Format::Jxl))
        .ok_or_else(|| {
            rawmakase_model::error::Invalid::new(
                "A gain-map export is a JPEG or JPEG XL: name it .jpg, .jpeg, .jpe or .jxl",
            )
        })?;
    let parent = crate::storage::parent_dir(path);
    let mut temp = crate::storage::staging_file(parent)?;
    let unfinished = in_flight.map(|f| f.track(temp.path()));
    let base = &image.base;
    let directories = metadata::directories(m, embed, base.width(), base.height(), base.space());
    if format == Format::Jxl {
        encode::jxl_gain_map(&mut temp, image, options, directories, embed)?;
        crate::storage::sync_file(temp.as_file())?;
        return Ok(Staged {
            file: temp,
            note: None,
            _unfinished: unfinished,
        });
    }
    let profile = crate::color_management::output_profile(base.space()).to_vec();
    // The base's XMP, which lists the map, is set for each quality once the map's
    // size is known.
    let mut primary = encode::Jpeg::new(base, profile, directories, None);
    let mut file = |quality: u8| -> Result<Vec<u8>> {
        let mut map = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut map, quality).encode(
            &image.map,
            base.width(),
            base.height(),
            image::ExtendedColorType::L8,
        )?;
        let map = gain_map::map_jpeg(&map, &image.metadata)?;
        primary.set_xmp(Some(gain_map::primary_xmp(
            embed.xmp.as_deref(),
            map.len(),
        )?));
        gain_map::assemble(&primary.encode(quality)?, &map)
    };
    // A size limit counts the whole file, the map included.
    let (bytes, note) = match options.max_bytes {
        Some(limit) => {
            let fitted = size_limit::fit(limit, file)?;
            (fitted.bytes, fitted.note)
        }
        None => (file(options.quality)?, None),
    };
    std::io::Write::write_all(&mut temp, &bytes)?;
    crate::storage::sync_file(temp.as_file())?;
    Ok(Staged {
        file: temp,
        note,
        _unfinished: unfinished,
    })
}

/// An HDR master as a TIFF, with its encoding's ICC profile (CICP and colorants):
/// 16-bit PQ or HLG signal, or 32-bit float linear light; or as a 16-bit JPEG XL
/// naming its encoding in its header, lossless or lossy as `options` say. Any other
/// format is refused before anything is written.
pub fn stage_hdr(
    path: &Path,
    image: &HdrPixels,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
    in_flight: Option<&InFlight>,
) -> Result<Staged> {
    ensure!(!is_raw(path), "An export cannot overwrite a RAW file");
    let format = Format::from_path(path)
        .filter(|f| matches!(f, Format::Tiff | Format::Jxl))
        .ok_or_else(|| {
            rawmakase_model::error::Invalid::new(
                "An HDR export is a TIFF or JPEG XL: name it .tif, .tiff or .jxl",
            )
        })?;
    ensure!(
        image.pixels.len() == image.width as usize * image.height as usize,
        "HDR export has the wrong size"
    );
    let parent = crate::storage::parent_dir(path);
    let mut temp = crate::storage::staging_file(parent)?;
    let unfinished = in_flight.map(|f| f.track(temp.path()));
    let directories = metadata::directories_uncalibrated(m, embed, image.width, image.height);
    match format {
        Format::Jxl => encode::jxl_hdr(&mut temp, image, options, directories, embed)?,
        _ => {
            let profile = crate::color_management::hdr_profile(image.output)?;
            encode::tiff_hdr(&mut temp, image, profile, &directories, embed)?
        }
    }
    crate::storage::sync_file(temp.as_file())?;
    Ok(Staged {
        file: temp,
        note: None,
        _unfinished: unfinished,
    })
}

/// [`stage`] of `image` with its color space's profile and EXIF color space; a
/// format that can't hold the space is refused before anything is written.
pub fn stage_image(
    path: &Path,
    image: &ExportImage,
    m: &Metadata,
    options: &ExportOptions,
    embed: &Embed,
    in_flight: Option<&InFlight>,
) -> Result<Staged> {
    let space = image.space();
    ensure!(!is_raw(path), "An export cannot overwrite a RAW file");
    options.validate()?;
    let format = Format::from_path(path).ok_or_else(|| {
        rawmakase_model::error::Invalid::new(format!(
            "Export extension must be {}",
            Format::extensions_listed()
        ))
    })?;
    format.supports(space)?;
    let parent = crate::storage::parent_dir(path);
    let mut temp = crate::storage::staging_file(parent)?;
    let unfinished = in_flight.map(|f| f.track(temp.path()));
    let profile = crate::color_management::output_profile(space).to_vec();
    let directories = metadata::directories(m, embed, image.width(), image.height(), space);
    let mut note = None;
    match format {
        Format::Jpeg => {
            note = encode::jpeg(&mut temp, image, options, profile, directories, embed)?;
        }
        Format::Tiff => encode::tiff(&mut temp, image, profile, &directories, embed)?,
        Format::Png => encode::png(&mut temp, image, profile, directories, embed)?,
        Format::Jxl => encode::jxl(&mut temp, image, options, directories, embed)?,
    }
    crate::storage::sync_file(temp.as_file())?;
    Ok(Staged {
        file: temp,
        note,
        _unfinished: unfinished,
    })
}

#[cfg(test)]
mod gain_map_input_tests;
#[cfg(test)]
mod hdr_tests;
#[cfg(test)]
mod hdr_watermark_tests;
#[cfg(test)]
mod jxl_interop;
#[cfg(test)]
mod srgb_fixtures;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wide_gamut_tests;
