//! A HEIC's pixels decoded by ImageIO, on macOS and Apple's other systems,
//! whose HEVC decoder is the system's, so RAWmakase ships none there.
//!
//! ImageIO decodes the file's primary image, grid and all. It is drawn into a
//! bitmap of the color space the header says (its ICC profile, one built
//! from its CICP, or sRGB) at the depth the header says, so the pixels are
//! what [`HeicFile`]'s color type and profile promise whatever color ImageIO
//! itself makes of the file: CoreGraphics converts them when the two differ.
//! An HDR file whose light decodes ([`HeicFile::hdr_decodes`]) is drawn into the
//! space ImageIO decoded it into, CoreGraphics' own of its CICP (`ITUR_2100_PQ` and
//! the others) or one of its profile, so CoreGraphics leaves the signal as coded:
//! measured to within a 10-bit code value at every patch of `hdr-pq.heic`,
//! `hdr-hlg.heic`, `hdr-pq-p3.heic` and `hdr-pq-dci.heic`, the light Develop decodes.
//! Drawn into CoreGraphics' BT.2020 PQ space instead, DCI-P3's patches move by up to
//! 332 codes. A profile is used
//! only when moxcms, which reads it for the rest of RAWmakase, finds it an RGB
//! one, and CoreGraphics reads it as RGB too; otherwise the pixels are drawn
//! as sRGB. That is how RAWmakase takes a profile moxcms can't read; one only
//! CoreGraphics can't read (none is known) would leave the colors off, as
//! RAWmakase still converts from it. An image with alpha comes out
//! composited over black, as CoreGraphics premultiplies it; photos rarely
//! have any.
//!
//! A gain map ([`super::Map`]) is decoded with the image, from the same source:
//! ImageIO's auxiliary data of its kind (`kCGImageAuxiliaryDataTypeISOGainMap` or
//! `HDRGainMap`), a bitmap of 8-bit grey or RGB samples in the image's stored frame,
//! which is turned as the image is.
//!
//! The image ImageIO makes is not turned (RAWmakase turns it by the header's
//! `irot` and `imir`); whether it is cropped by the `clap` or not, the caller
//! crops what it was not. It all runs in an autorelease pool, so nothing the
//! frameworks autorelease outlives the call on a long-lived worker thread.
//!
//! The image is decoded when it is made, and checked to have drawn
//! ([`drawn`]), as a decode that fails draws nothing.
//!
//! A thumbnail ([`thumbnail`]) is ImageIO's, made at the size asked for and
//! drawn the same way: for an SDR image without alpha or a crop
//! ([`HeicFile::reaching`]), the photos a phone takes. Made from the image,
//! ImageIO still decodes every tile, but nothing is drawn, converted or turned
//! at the full size; made from the file's own thumbnail, where that reaches
//! the size, no tile is decoded.
use super::super::imageio::{SYSTEM, draw, drawn};
use super::super::{Unsupported, gain_map, heif};
use super::{HeicFile, Map, MapKind, Pixels};
use anyhow::{Result, anyhow, ensure};
use moxcms::{ColorProfile, DataColorSpace};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType, kCFBooleanTrue,
};
use objc2_core_graphics::{
    CGColorSpace, CGColorSpaceModel, CGImage, kCGColorSpaceDisplayP3_HLG,
    kCGColorSpaceDisplayP3_PQ, kCGColorSpaceITUR_709_HLG, kCGColorSpaceITUR_709_PQ,
    kCGColorSpaceITUR_2100_HLG, kCGColorSpaceITUR_2100_PQ, kCGColorSpaceSRGB,
};
use objc2_image_io::{
    CGImageSource, CGImageSourceStatus, kCGImageAuxiliaryDataInfoData,
    kCGImageAuxiliaryDataInfoDataDescription, kCGImageAuxiliaryDataTypeHDRGainMap,
    kCGImageAuxiliaryDataTypeISOGainMap, kCGImagePropertyBytesPerRow, kCGImagePropertyHeight,
    kCGImagePropertyPixelFormat, kCGImagePropertyWidth,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailFromImageIfAbsent,
    kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceShouldCacheImmediately,
    kCGImageSourceThumbnailMaxPixelSize,
};

pub(super) fn pixels(mut file: HeicFile) -> Result<Pixels> {
    // Read through the file the header was read from, not opened again by
    // its path, so ImageIO decodes what the header's checks passed.
    let bytes = file.bytes()?;
    autoreleasepool(|_| decode(&file, &bytes))
}

/// The image `size` pixels large, from ImageIO's thumbnail of it made that
/// size: from the file's own thumbnail where the header found one that reaches
/// it ([`HeicFile::reaching`]) and ImageIO's does too, else from the image
/// itself; not turned, as [`pixels`]' image isn't. Drawn as [`pixels`] draws,
/// into the color space and depth the header says. Only for an SDR image.
pub(super) fn thumbnail(mut file: HeicFile, size: (u32, u32)) -> Result<Pixels> {
    let bytes = file.bytes()?;
    autoreleasepool(|_| decode_thumbnail(&file, &bytes, size))
}

/// The color space the header says: CoreGraphics' own for an HDR CICP in
/// BT.2020, else the header's profile, and sRGB for none, or one that moxcms
/// or CoreGraphics can't read as RGB.
fn space(file: &HeicFile) -> Option<CFRetained<CGColorSpace>> {
    let named = |name: &CFString| CGColorSpace::with_name(Some(name));
    // SAFETY: constants CoreGraphics defines.
    let (srgb, hdr) = unsafe {
        (
            kCGColorSpaceSRGB,
            [
                ((1, 16), kCGColorSpaceITUR_709_PQ),
                ((1, 18), kCGColorSpaceITUR_709_HLG),
                ((9, 16), kCGColorSpaceITUR_2100_PQ),
                ((9, 18), kCGColorSpaceITUR_2100_HLG),
                ((12, 16), kCGColorSpaceDisplayP3_PQ),
                ((12, 18), kCGColorSpaceDisplayP3_HLG),
            ],
        )
    };
    let named_hdr = file.nclx.and_then(|n| {
        hdr.iter()
            .find(|(cicp, _)| *cicp == (n.primaries, n.transfer))
            .map(|(_, name)| *name)
    });
    let space = match (&file.icc, named_hdr) {
        (None, Some(name)) => named(name),
        _ => heif::profile(file.icc.as_ref(), file.nclx)
            .filter(|icc| {
                ColorProfile::new_from_slice(icc)
                    .is_ok_and(|profile| profile.color_space == DataColorSpace::Rgb)
            })
            .and_then(|icc| {
                // SAFETY: the data is a CFData, as the function takes.
                unsafe { CGColorSpace::with_icc_data(Some(&CFData::from_bytes(&icc))) }
            }),
    };
    space
        .filter(|space| CGColorSpace::model(Some(space)) == CGColorSpaceModel::RGB)
        .or_else(|| named(srgb))
}

fn decode(file: &HeicFile, bytes: &[u8]) -> Result<Pixels> {
    let failed = || anyhow!("{SYSTEM} could not decode the HEIF image");
    // SAFETY: no options are passed.
    let source =
        unsafe { CGImageSource::with_data(&CFData::from_bytes(bytes), None) }.ok_or_else(failed)?;
    // SAFETY: the source is a live CGImageSource.
    let index = unsafe { source.primary_image_index() };
    // SAFETY: the index is the source's own.
    let status = unsafe { source.status_at_index(index) };
    ensure!(
        status == CGImageSourceStatus::StatusComplete,
        "{SYSTEM} could not read the HEIF image"
    );
    // Decoded now, so a decode that fails can fail here.
    // SAFETY: a constant ImageIO defines, and CoreFoundation's true.
    let (key, yes) = unsafe { (kCGImageSourceShouldCacheImmediately, kCFBooleanTrue) };
    let yes: &CFBoolean = yes.ok_or_else(failed)?;
    let options = CFDictionary::<CFString, CFBoolean>::from_slices(&[key], &[yes]);
    // SAFETY: the index is the source's own; the options are a dictionary of
    // an ImageIO key to a CFBoolean, as it takes.
    let image =
        unsafe { source.image_at_index(index, Some(options.as_ref())) }.ok_or_else(failed)?;
    ensure!(drawn(&image)?, "{SYSTEM} could not decode the HEIF image");
    if let Ok(Some(map)) = &file.map {
        let _ = map
            .decoded
            .set(gain_map(&source, index, map, file.orientation));
    }
    let (width, height) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    ensure!(
        file.expects(u32::try_from(width)?, u32::try_from(height)?),
        "The HEIF image is not the size it says"
    );
    let space = if file.hdr_decodes() {
        CGImage::color_space(Some(&image))
            .filter(|space| CGColorSpace::model(Some(space)) == CGColorSpaceModel::RGB)
            .ok_or_else(|| {
                anyhow!("{SYSTEM} decoded the HDR HEIF image without an RGB color space")
            })?
    } else {
        space(file).ok_or_else(|| anyhow!("{SYSTEM} can't make an sRGB color space"))?
    };
    Ok(Pixels {
        width: u32::try_from(width)?,
        height: u32::try_from(height)?,
        rgb: draw(&image, &space, (width, height), file.deep, 0)?,
    })
}

/// How many thumbnails were made from the file's own, for tests.
#[cfg(test)]
pub(in crate::raster) static OWN_THUMBNAILS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn decode_thumbnail(file: &HeicFile, bytes: &[u8], size: (u32, u32)) -> Result<Pixels> {
    let failed = || anyhow!("{SYSTEM} could not decode the HEIF image");
    // SAFETY: no options are passed.
    let source =
        unsafe { CGImageSource::with_data(&CFData::from_bytes(bytes), None) }.ok_or_else(failed)?;
    // SAFETY: the source is a live CGImageSource.
    let index = unsafe { source.primary_image_index() };
    // SAFETY: the index is the source's own.
    let status = unsafe { source.status_at_index(index) };
    ensure!(
        status == CGImageSourceStatus::StatusComplete,
        "{SYSTEM} could not read the HEIF image"
    );
    // SAFETY: constants ImageIO and CoreFoundation define.
    let (always, if_absent, transform, cache, max, yes, no) = unsafe {
        (
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailFromImageIfAbsent,
            kCGImageSourceCreateThumbnailWithTransform,
            kCGImageSourceShouldCacheImmediately,
            kCGImageSourceThumbnailMaxPixelSize,
            kCFBooleanTrue.ok_or_else(failed)?,
            objc2_core_foundation::kCFBooleanFalse.ok_or_else(failed)?,
        )
    };
    let edge = CFNumber::new_i64(i64::from(size.0.max(size.1)));
    // ImageIO's thumbnail made from the image (`always`) or, `if_absent`, from
    // the file's own where it has one, which ImageIO only shrinks: a smaller one
    // comes back smaller than asked.
    let make = |from: &CFString| -> Result<CFRetained<CGImage>> {
        let options = CFDictionary::<CFString, CFType>::from_slices(
            &[from, transform, cache, max],
            &[yes.as_ref(), no.as_ref(), yes.as_ref(), edge.as_ref()],
        );
        // SAFETY: the index is the source's own; the options are a dictionary
        // of ImageIO keys to the CFBoolean or CFNumber each takes.
        let image = unsafe { source.thumbnail_at_index(index, Some(options.as_ref())) }
            .ok_or_else(failed)?;
        ensure!(drawn(&image)?, "{SYSTEM} could not decode the HEIF image");
        Ok(image)
    };
    // Of the image's shape to within a pixel of the thumbnail, so it is drawn
    // at `size` neither stretched nor turned.
    let shaped = |image: &CGImage| {
        let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
        let (sw, sh) = (size.0 as usize, size.1 as usize);
        (w * sh).abs_diff(h * sw) <= w.max(h).max(sw.max(sh))
    };
    let reaches = |image: &CGImage| {
        let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
        w.max(h) >= (size.0.max(size.1) as usize) && shaped(image)
    };
    let own = match file.own_thumbnail {
        Some(_) => make(if_absent).ok().filter(|image| reaches(image)),
        None => None,
    };
    #[cfg(test)]
    if own.is_some() {
        OWN_THUMBNAILS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let image = match own {
        Some(image) => image,
        None => make(always)?,
    };
    ensure!(
        shaped(&image),
        "{SYSTEM} made a HEIF thumbnail of another shape"
    );
    let space = space(file).ok_or_else(|| anyhow!("{SYSTEM} can't make an sRGB color space"))?;
    let (width, height) = (size.0 as usize, size.1 as usize);
    Ok(Pixels {
        width: size.0,
        height: size.1,
        rgb: draw(&image, &space, (width, height), file.deep, 0)?,
    })
}

/// The gain map `map` of image `index` of `source`, from ImageIO's auxiliary data of
/// its kind: a bitmap of `Width` × `Height` samples, `BytesPerRow` apart, in 8-bit grey
/// (`L008`) or RGB (`24RG`, `RGBA`, `BGRA`), its header's size, then turned by the
/// image's `orientation`. Anything else is [`gain_map::damaged`].
fn gain_map(
    source: &CGImageSource,
    index: usize,
    map: &Map,
    orientation: image::metadata::Orientation,
) -> std::result::Result<gain_map::Samples, Unsupported> {
    let damaged = gain_map::damaged;
    // SAFETY: constants ImageIO defines.
    let kind = unsafe {
        match map.kind {
            MapKind::Iso(_) => kCGImageAuxiliaryDataTypeISOGainMap,
            MapKind::Apple { .. } => kCGImageAuxiliaryDataTypeHDRGainMap,
        }
    };
    // SAFETY: the index is the source's own, the type an ImageIO constant.
    let info = unsafe { source.auxiliary_data_info_at_index(index, kind) }.ok_or_else(damaged)?;
    // SAFETY: ImageIO's auxiliary data info is a dictionary keyed by strings.
    let info: &CFDictionary<CFString, CFType> = unsafe { info.cast_unchecked() };
    // SAFETY: constants ImageIO defines.
    let (data_key, description_key) = unsafe {
        (
            kCGImageAuxiliaryDataInfoData,
            kCGImageAuxiliaryDataInfoDataDescription,
        )
    };
    let data = info
        .get(data_key)
        .and_then(|d| d.downcast::<CFData>().ok())
        .ok_or_else(damaged)?
        .to_vec();
    let description = info
        .get(description_key)
        .and_then(|d| d.downcast::<CFDictionary>().ok())
        .ok_or_else(damaged)?;
    // SAFETY: a description is a dictionary keyed by strings.
    let description: &CFDictionary<CFString, CFType> = unsafe { description.cast_unchecked() };
    let number = |key: &CFString| -> std::result::Result<usize, Unsupported> {
        description
            .get(key)
            .and_then(|n| n.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_i64())
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(damaged)
    };
    // SAFETY: constants ImageIO defines.
    let (width, height, row, format) = unsafe {
        (
            number(kCGImagePropertyWidth)?,
            number(kCGImagePropertyHeight)?,
            number(kCGImagePropertyBytesPerRow)?,
            number(kCGImagePropertyPixelFormat)?,
        )
    };
    if (u32::try_from(width).ok(), u32::try_from(height).ok())
        != (Some(map.size.0), Some(map.size.1))
    {
        return Err(damaged());
    }
    // A pixel's bytes, and where its red, green and blue are.
    let (bytes, rgb): (usize, Option<[usize; 3]>) = match &(format as u32).to_be_bytes() {
        b"L008" => (1, None),
        [0, 0, 0, 0x18] => (3, Some([0, 1, 2])),
        b"RGBA" => (4, Some([0, 1, 2])),
        b"BGRA" => (4, Some([2, 1, 0])),
        _ => return Err(damaged()),
    };
    let used = width.checked_mul(bytes).ok_or_else(damaged)?;
    let needed = row
        .checked_mul(height - 1)
        .and_then(|n| n.checked_add(used));
    if row < used || needed.is_none_or(|n| n > data.len()) {
        return Err(damaged());
    }
    let rows = (0..height).flat_map(|y| &data[y * row..y * row + used]);
    let (w, h) = (map.size.0, map.size.1);
    let mut image = match rgb {
        None => image::DynamicImage::ImageLuma8(
            image::GrayImage::from_raw(w, h, rows.copied().collect()).ok_or_else(damaged)?,
        ),
        Some(at) => {
            let pixels: Vec<u8> = rows
                .copied()
                .collect::<Vec<u8>>()
                .chunks_exact(bytes)
                .flat_map(|p| at.map(|i| p[i]))
                .collect();
            image::DynamicImage::ImageRgb8(
                image::RgbImage::from_raw(w, h, pixels).ok_or_else(damaged)?,
            )
        }
    };
    image.apply_orientation(orientation);
    Ok(gain_map::Samples::from_image(image))
}
