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
//! `image` (grey, or CMYK, which `image` converts to RGB itself), that ImageIO
//! doesn't read as an RGB JPEG of the same size, or whose profile the rest of
//! RAWmakase can't read as RGB, which it then ignores.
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
    return imageio::Scaled::reaching(path, whole, edge);
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (path, edge);
        Ok(whole)
    }
}

/// The larger of 4 and 2 that divides a `width` × `height` image to a long
/// side of at least `edge` (each side rounded up, as a scaled decode rounds
/// it), and the size it decodes to; `None` when neither does.
fn factor(width: u32, height: u32, edge: u32) -> Option<(u32, (u32, u32))> {
    [4, 2]
        .into_iter()
        .map(|f| (f, (width.div_ceil(f), height.div_ceil(f))))
        .find(|(_, (w, h))| *w.max(h) >= edge.max(1))
}

#[cfg(target_vendor = "apple")]
mod imageio {
    use super::super::imageio::{SYSTEM, draw};
    use anyhow::{Result, anyhow, ensure};
    use image::metadata::Orientation;
    use image::{ColorType, ImageDecoder, ImageResult};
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
    use std::path::Path;

    /// A JPEG's decoder, decoding at a scaled size by ImageIO.
    pub(super) struct Scaled {
        /// The `image` crate's decoder of the same file, for all but its pixels.
        whole: Box<dyn ImageDecoder>,
        /// The file as ImageIO reads it, and which of its images is the photo.
        source: CFRetained<CGImageSource>,
        index: usize,
        factor: u32,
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
            let Some((factor, size)) = super::factor(width, height, edge).filter(|_| small) else {
                return Ok(whole);
            };
            if whole.color_type() != ColorType::Rgb8 || !profile_read(whole.as_mut()) {
                return Ok(whole);
            }
            let bytes = std::fs::read(path)?;
            let source = autoreleasepool(|_| source(&bytes, (width, height)));
            let Some((source, index)) = source else {
                return Ok(whole);
            };
            Ok(Box::new(Self {
                whole,
                source,
                index,
                factor,
                size,
            }))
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
            let rgb = autoreleasepool(|_| self.decode()).map_err(|e| {
                image::ImageError::Decoding(image::error::DecodingError::new(
                    image::error::ImageFormatHint::Exact(image::ImageFormat::Jpeg),
                    e.to_string(),
                ))
            })?;
            if rgb.len() != buf.len() {
                return Err(image::ImageError::Decoding(
                    image::error::DecodingError::new(
                        image::error::ImageFormatHint::Exact(image::ImageFormat::Jpeg),
                        "The JPEG image is not the size it says",
                    ),
                ));
            }
            buf.copy_from_slice(&rgb);
            Ok(())
        }
        fn read_image_boxed(self: Box<Self>, buf: &mut [u8]) -> ImageResult<()> {
            (*self).read_image(buf)
        }
    }

    impl Scaled {
        /// The photo decoded at [`Scaled::factor`], drawn into the color space
        /// ImageIO decoded it in at [`Scaled::size`] (a pixel to a pixel when
        /// ImageIO rounds as [`super::factor`] does).
        fn decode(&self) -> Result<Vec<u8>> {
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
            let factor = CFNumber::new_i32(self.factor as i32);
            let options = CFDictionary::<CFString, CFType>::from_slices(
                &[cache, subsample],
                &[yes.as_ref(), factor.as_ref()],
            );
            // SAFETY: the index is the source's own; the options are a
            // dictionary of ImageIO keys to the CFBoolean or CFNumber each takes.
            let image = unsafe {
                self.source
                    .image_at_index(self.index, Some(options.as_ref()))
            }
            .ok_or_else(failed)?;
            let space: CFRetained<CGColorSpace> = CGImage::color_space(Some(&image))
                .filter(|space| CGColorSpace::model(Some(space)) == CGColorSpaceModel::RGB)
                .ok_or_else(|| anyhow!("{SYSTEM} decoded the JPEG image without RGB"))?;
            let (width, height) = (self.size.0 as usize, self.size.1 as usize);
            // Drawn onto black and onto white, an opaque JPEG comes out the same
            // on both, and one ImageIO failed to decode (it decodes lazily, and
            // draws nothing then) as the background. Checked at this size, as
            // [`super::super::imageio::drawn`]'s 16 × 16 draw made ImageIO decode
            // the file again, as long as the decode itself took.
            let black = draw(&image, &space, (width, height), false, 0)?;
            let white = draw(&image, &space, (width, height), false, 255)?;
            ensure!(black == white, "{SYSTEM} could not decode the JPEG image");
            Ok(black)
        }
    }
}

#[cfg(test)]
mod tests {
    /// The scale chosen is the smallest, down to 1/4, whose long side reaches
    /// the edge, each side rounded up; none when even 1/2 is smaller than the
    /// edge.
    #[test]
    fn the_smallest_scale_reaching_the_edge_is_chosen() {
        assert_eq!(super::factor(8192, 5464, 640), Some((4, (2048, 1366))));
        assert_eq!(super::factor(4032, 3024, 640), Some((4, (1008, 756))));
        assert_eq!(super::factor(4032, 3024, 240), Some((4, (1008, 756))));
        assert_eq!(super::factor(3024, 4032, 1024), Some((2, (1512, 2016))));
        assert_eq!(super::factor(2001, 1000, 500), Some((4, (501, 250))));
        assert_eq!(super::factor(1001, 999, 500), Some((2, (501, 500))));
        assert_eq!(super::factor(1000, 800, 640), None);
    }
}
