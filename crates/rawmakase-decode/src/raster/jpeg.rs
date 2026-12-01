//! A JPEG decoded small for a thumbnail. On Apple's systems ImageIO decodes
//! it at 1/2 or 1/4 of its size (`kCGImageSourceSubsampleFactor`), by its
//! scaled inverse DCT as libjpeg's `scale_denom` does: a 45-megapixel photo's
//! 640-pixel thumbnail then transforms each 8×8 block to 2×2 samples rather
//! than to 64 that are shrunk afterwards. Not 1/8, which ImageIO also offers:
//! it measured slower than 1/4 (a 45-megapixel JPEG, 75 ms against 42, on an
//! M4 Pro), and the whole thumbnail with it 82 ms against 64.
//!
//! Elsewhere it is decoded whole. The `image` crate's decoder (zune-jpeg)
//! decodes only at full size, and `jpeg-decoder`'s scaled decode measured
//! slower even at 1/8 than zune-jpeg's whole one.
//!
//! Only the pixels come from ImageIO. The orientation, the ICC profile and the
//! color type stay the `image` decoder's, read as for the whole image, and the
//! pixels are drawn into the color space ImageIO decoded them in, so
//! CoreGraphics converts nothing: they are converted from the file's profile
//! afterwards exactly as a whole decode's are. A file whose pixels the two
//! might read differently is decoded whole: one that isn't 8-bit RGB to
//! `image` (grey), that ImageIO doesn't read as an RGB JPEG of the same size
//! (CMYK, which `image` converts to RGB itself), whose profile the rest of
//! RAWmakase can't read as RGB, which it then ignores, or that ImageIO fails
//! to decode.
use anyhow::Result;
use image::ImageDecoder;
use std::path::Path;

/// `whole`, the `image` crate's decoder of the JPEG at `path`, or one that
/// decodes it at the smallest scale ([`factor`]) whose long side
/// reaches `edge` where ImageIO decodes it so: `whole` itself when no scale
/// is smaller than the image or the file isn't one decoded small (above).
pub(super) fn reaching(
    path: &Path,
    whole: Box<dyn ImageDecoder>,
    edge: u32,
) -> Result<Box<dyn ImageDecoder>> {
    #[cfg(target_vendor = "apple")]
    return scaled::Scaled::reaching(path, whole, edge);
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (path, edge);
        Ok(whole)
    }
}

/// The larger of 4 and 2 that divides a `width` × `height` image to a long
/// side of at least `edge`, and the size it decodes to; `None` when neither
/// does. Each side is rounded down, as ImageIO rounds a baseline or
/// progressive JPEG's (1001 × 999 decodes to 500 × 499 at 1/2), so the long
/// side reaches `edge` however the decoder rounds.
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
fn factor(width: u32, height: u32, edge: u32) -> Option<(u32, (u32, u32))> {
    [4, 2]
        .into_iter()
        .map(|f| (f, (width / f, height / f)))
        .find(|(_, (w, h))| *w.max(h) >= edge.max(1))
}

/// Whether `decoded` is a `width` × `height` image's size at 1/`factor`:
/// each side rounded down or up, as decoders round it (ImageIO rounds an
/// arithmetic-coded JPEG's sides up).
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
fn scaled_size(width: u32, height: u32, factor: u32, decoded: (u32, u32)) -> bool {
    let side = |s: u32, d: u32| d == s / factor || d == s.div_ceil(factor);
    side(width, decoded.0) && side(height, decoded.1)
}

/// The decoder of a JPEG whose pixels the system decoded small.
#[cfg(target_vendor = "apple")]
mod scaled {
    use anyhow::Result;
    use image::metadata::Orientation;
    use image::{ColorType, ImageDecoder, ImageResult};
    use std::path::Path;

    /// A JPEG's decoder whose pixels ImageIO decoded at a scaled size.
    pub(super) struct Scaled {
        /// The `image` crate's decoder of the same file, for all but its pixels.
        whole: Box<dyn ImageDecoder>,
        /// The pixels, `size` large, 8-bit RGB.
        rgb: Vec<u8>,
        size: (u32, u32),
    }

    impl Scaled {
        pub(super) fn reaching(
            path: &Path,
            mut whole: Box<dyn ImageDecoder>,
            edge: u32,
        ) -> Result<Box<dyn ImageDecoder>> {
            let (width, height) = whole.dimensions();
            // Above the limit `prepare` holds images to, the whole decoder is
            // returned for it to refuse.
            let small = u64::from(width) * u64::from(height) <= 150_000_000;
            let Some((factor, _)) = super::factor(width, height, edge).filter(|_| small) else {
                return Ok(whole);
            };
            if whole.color_type() != ColorType::Rgb8 || !profile_read(whole.as_mut()) {
                return Ok(whole);
            }
            let Ok(bytes) = std::fs::read(path) else {
                return Ok(whole);
            };
            // Decoded here, while the whole decoder can still be returned: a JPEG
            // ImageIO fails to decode (one zune-jpeg reads, damaged a little, say)
            // is decoded whole, as it was before, rather than shown as an error.
            let decoded = super::imageio::decoded(&bytes, (width, height), factor);
            Ok(match decoded {
                Some((rgb, size)) => Box::new(Self { whole, rgb, size }),
                None => whole,
            })
        }
    }

    /// Whether the rest of RAWmakase reads `decoder`'s profile as what it is:
    /// an RGB one moxcms reads, or none (sRGB).
    fn profile_read(decoder: &mut dyn ImageDecoder) -> bool {
        match decoder.icc_profile() {
            Ok(None) => true,
            Ok(Some(icc)) => moxcms::ColorProfile::new_from_slice(&icc)
                .is_ok_and(|p| p.color_space == moxcms::DataColorSpace::Rgb),
            Err(_) => false,
        }
    }

    impl ImageDecoder for Scaled {
        fn dimensions(&self) -> (u32, u32) {
            self.size
        }
        fn color_type(&self) -> ColorType {
            ColorType::Rgb8
        }
        fn icc_profile(&mut self) -> ImageResult<Option<Vec<u8>>> {
            self.whole.icc_profile()
        }
        fn exif_metadata(&mut self) -> ImageResult<Option<Vec<u8>>> {
            self.whole.exif_metadata()
        }
        fn orientation(&mut self) -> ImageResult<Orientation> {
            self.whole.orientation()
        }
        fn read_image(self, buf: &mut [u8]) -> ImageResult<()> {
            if self.rgb.len() != buf.len() {
                return Err(image::ImageError::Decoding(
                    image::error::DecodingError::new(
                        image::error::ImageFormatHint::Exact(image::ImageFormat::Jpeg),
                        "The JPEG image is not the size it says",
                    ),
                ));
            }
            buf.copy_from_slice(&self.rgb);
            Ok(())
        }
        fn read_image_boxed(self: Box<Self>, buf: &mut [u8]) -> ImageResult<()> {
            (*self).read_image(buf)
        }
    }
}

#[cfg(target_vendor = "apple")]
mod imageio {
    use super::super::imageio::{SYSTEM, draw};
    use anyhow::{Result, anyhow, ensure};
    use objc2::rc::autoreleasepool;
    use objc2_core_foundation::{
        CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType, kCFBooleanTrue,
    };
    use objc2_core_graphics::{CGColorSpace, CGColorSpaceModel, CGImage};
    use objc2_image_io::{
        CGImageSource, CGImageSourceStatus, kCGImagePropertyColorModel,
        kCGImagePropertyColorModelRGB, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
        kCGImageSourceShouldCacheImmediately, kCGImageSourceSubsampleFactor,
    };

    /// The JPEG `bytes`, `whole` large, decoded by ImageIO at 1/`factor`, and
    /// the size it decoded to; `None` when ImageIO reads it as another size or
    /// color model, or fails to decode it.
    pub(super) fn decoded(
        bytes: &[u8],
        whole: (u32, u32),
        factor: u32,
    ) -> Option<(Vec<u8>, (u32, u32))> {
        autoreleasepool(|_| {
            let (source, index) = source(bytes, whole)?;
            decode(&source, index, factor, whole).ok()
        })
    }

    /// ImageIO's source of the JPEG `bytes` and its photo's index, when ImageIO
    /// reads that as an RGB image of `size`.
    fn source(bytes: &[u8], size: (u32, u32)) -> Option<(CFRetained<CGImageSource>, usize)> {
        // SAFETY: no options are passed.
        let source = unsafe { CGImageSource::with_data(&CFData::from_bytes(bytes), None) }?;
        // SAFETY: the source is a live CGImageSource.
        let index = unsafe { source.primary_image_index() };
        // SAFETY: the index is the source's own.
        if unsafe { source.status_at_index(index) } != CGImageSourceStatus::StatusComplete {
            return None;
        }
        // SAFETY: the index is the source's own; no options are passed.
        let properties = unsafe { source.properties_at_index(index, None) }?;
        // SAFETY: an image's properties are a dictionary keyed by strings.
        let properties: &CFDictionary<CFString, CFType> = unsafe { properties.cast_unchecked() };
        let number = |key: &CFString| {
            properties
                .get(key)
                .and_then(|n| n.downcast::<CFNumber>().ok())
                .and_then(|n| n.as_i64())
        };
        // SAFETY: constants ImageIO defines.
        let (width, height, model, rgb) = unsafe {
            (
                kCGImagePropertyPixelWidth,
                kCGImagePropertyPixelHeight,
                kCGImagePropertyColorModel,
                kCGImagePropertyColorModelRGB,
            )
        };
        let rgb: &CFType = rgb.as_ref();
        let is_rgb = properties.get(model).is_some_and(|m| *m == *rgb);
        let sized =
            (number(width), number(height)) == (Some(i64::from(size.0)), Some(i64::from(size.1)));
        (is_rgb && sized).then_some((source, index))
    }

    /// Image `index` of `source`, `whole` large, decoded at 1/`factor`, and
    /// the size it decoded to: drawn a pixel to a pixel into the color space
    /// ImageIO decoded it in. Any size other than the whole one's at that
    /// scale ([`super::scaled_size`]) is an error, as it would be stretched.
    fn decode(
        source: &CGImageSource,
        index: usize,
        factor: u32,
        whole: (u32, u32),
    ) -> Result<(Vec<u8>, (u32, u32))> {
        let failed = || anyhow!("{SYSTEM} could not decode the JPEG image");
        // SAFETY: constants ImageIO and CoreFoundation define.
        let (cache, subsample, yes) = unsafe {
            (
                kCGImageSourceShouldCacheImmediately,
                kCGImageSourceSubsampleFactor,
                kCFBooleanTrue.ok_or_else(failed)?,
            )
        };
        let yes: &CFBoolean = yes;
        let scale = CFNumber::new_i32(factor as i32);
        let options = CFDictionary::<CFString, CFType>::from_slices(
            &[cache, subsample],
            &[yes.as_ref(), scale.as_ref()],
        );
        // SAFETY: the index is the source's own; the options are a
        // dictionary of ImageIO keys to the CFBoolean or CFNumber each takes.
        let image =
            unsafe { source.image_at_index(index, Some(options.as_ref())) }.ok_or_else(failed)?;
        let space: CFRetained<CGColorSpace> = CGImage::color_space(Some(&image))
            .filter(|space| CGColorSpace::model(Some(space)) == CGColorSpaceModel::RGB)
            .ok_or_else(|| anyhow!("{SYSTEM} decoded the JPEG image without RGB"))?;
        let (width, height) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
        let size = (u32::try_from(width)?, u32::try_from(height)?);
        ensure!(
            super::scaled_size(whole.0, whole.1, factor, size),
            "{SYSTEM} decoded the JPEG image at another size"
        );
        // Drawn onto black and onto white, an opaque JPEG comes out the same
        // on both, and one ImageIO failed to decode (it decodes lazily, and
        // draws nothing then) as the background. Checked at this size, as
        // [`super::super::imageio::drawn`]'s 16 × 16 draw made ImageIO decode
        // the file again, as long as the decode itself took.
        let black = draw(&image, &space, (width, height), false, 0)?;
        let white = draw(&image, &space, (width, height), false, 255)?;
        ensure!(black == white, "{SYSTEM} could not decode the JPEG image");
        Ok((black, size))
    }
}

#[cfg(test)]
mod tests {
    /// The scale chosen is the smallest, down to 1/4, whose long side reaches
    /// the edge, each side rounded down; none when even 1/2 is smaller than
    /// the edge.
    #[test]
    fn the_smallest_scale_reaching_the_edge_is_chosen() {
        assert_eq!(super::factor(8192, 5464, 640), Some((4, (2048, 1366))));
        assert_eq!(super::factor(4032, 3024, 640), Some((4, (1008, 756))));
        assert_eq!(super::factor(4032, 3024, 240), Some((4, (1008, 756))));
        assert_eq!(super::factor(3024, 4032, 1024), Some((2, (1512, 2016))));
        assert_eq!(super::factor(2003, 1000, 500), Some((4, (500, 250))));
        assert_eq!(super::factor(2001, 1000, 501), Some((2, (1000, 500))));
        assert_eq!(super::factor(1001, 999, 500), Some((2, (500, 499))));
        assert_eq!(super::factor(1001, 999, 501), None);
        assert_eq!(super::factor(1000, 800, 640), None);
    }

    /// A decoded size is the whole one's at the scale, each side rounded
    /// down or up, and nothing else.
    #[test]
    fn a_scaled_size_is_rounded_either_way_and_nothing_else() {
        assert!(super::scaled_size(1001, 999, 2, (500, 499)));
        assert!(super::scaled_size(1001, 999, 2, (501, 500)));
        assert!(super::scaled_size(1001, 999, 2, (500, 500)));
        assert!(!super::scaled_size(1001, 999, 2, (499, 499)));
        assert!(!super::scaled_size(1001, 999, 2, (1001, 999)));
        assert!(!super::scaled_size(1001, 999, 4, (500, 499)));
    }
}
