//! Thumbnails of photo files, made from what the file already holds: a RAW's
//! embedded preview, or a rendered file (JPEG, PNG, TIFF, HEIC…) decoded.
//! Nothing is developed, and no lens tables or imported lens profiles are
//! read, which [`rawmakase_decode::photo::open`] adds for developing. The Library's
//! thumbnails, Import Photos' and `rawmakase thumbnail` / `rawmakase-cli thumbnail`
//! (a freedesktop thumbnailer's command) are made here.
use anyhow::{Context, Result};
use image::RgbImage;
use rawmakase_decode::{photo, raster, raw};
use std::path::Path;

/// A thumbnail of the photo file at `path` within `edge` pixels, upright: a
/// RAW's from the smallest embedded preview that reaches `edge`, else (none
/// reaching it, or that one not decoding) from the largest, shrunk before it
/// is turned. That preview is read alone, without the rest of the file, where
/// its format allows ([`crate::environment::preview_reads`]); the file is read
/// whole only when it doesn't.
pub fn within(path: &Path, edge: u32) -> Result<RgbImage> {
    Ok(within_upright(path, edge)?.0)
}

/// [`within`], with the EXIF orientation (1 to 8) its decoding turned it upright
/// by: a RAW's preview's own, else the RAW's; another file's, as its header
/// gives it, read as the file is decoded rather than by opening it again.
pub fn within_upright(path: &Path, edge: u32) -> Result<(RgbImage, Option<u8>)> {
    if !photo::source(path).is_raw() {
        let (image, orientation) = raster::decode_reaching_upright(path, edge)?;
        return Ok((downscale(&image, edge), Some(orientation)));
    }
    if crate::environment::preview_reads::in_pieces()
        && let Ok((image, orientation)) = raw::thumbnail_reaching_upright_from_file(path, edge)
            .or_else(|_| raw::largest_thumbnail_within_upright_from_file(path, edge))
    {
        return Ok((image, Some(orientation)));
    }
    let mut raw_file = open_whole(path)?;
    let (image, orientation) = raw::thumbnail_reaching_upright(&mut raw_file, edge)
        .or_else(|_| raw::thumbnail_within_upright(&mut raw_file, edge))?;
    Ok((image, Some(orientation)))
}

/// The photo file at `path` at the size it holds, upright: a RAW's largest
/// embedded preview, read alone where its format allows as [`within`] reads
/// one, or a rendered file decoded whole.
pub fn whole(path: &Path) -> Result<RgbImage> {
    if !photo::source(path).is_raw() {
        return raster::decode(path);
    }
    if crate::environment::preview_reads::in_pieces()
        && let Ok(image) = raw::largest_thumbnail_from_file(path)
    {
        return Ok(image);
    }
    raw::thumbnail(&mut open_whole(path)?)
}

/// The most a RAW read whole for its thumbnail may be. The largest photos
/// are about 300 MB (a 150 MP medium-format camera's, uncompressed), and a
/// file named as a RAW can be something else: a disk image named `*.raw`,
/// which shared-mime-info calls a Panasonic RAW, was read whole into memory
/// for a file manager's thumbnail, 2 GB in 3.7 s, before it failed.
const MAX_READ_WHOLE: u64 = 512 << 20;

/// The RAW at `path`, read whole: refused above [`MAX_READ_WHOLE`].
fn open_whole(path: &Path) -> Result<raw::Raw> {
    let len = std::fs::metadata(path)?.len();
    anyhow::ensure!(
        len <= MAX_READ_WHOLE,
        "{} is {} MB, too large for a RAW",
        path.display(),
        len >> 20
    );
    raw::Raw::open_file(path)
}

/// `image` within `edge`×`edge`; never enlarged.
pub fn downscale(image: &RgbImage, edge: u32) -> RgbImage {
    let (width, height) = fit(image.width(), image.height(), edge);
    if (width, height) == image.dimensions() {
        return image.clone();
    }
    raw::shrink(image, width, height)
}

/// Largest size within `edge`×`edge` that keeps the source aspect ratio.
pub fn fit(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let scale = (edge as f32 / width.max(height).max(1) as f32).min(1.);
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

/// `rawmakase thumbnail`: the thumbnail of `input` written to `output`,
/// replacing any file there but `input` itself, within `size` pixels on its long side when given
/// ([`within`]), else at the size the file holds ([`whole`]). Encoded as
/// `output`'s extension names it: JPEG (`.jpg`, `.jpeg`), WebP (`.webp`,
/// lossless) or PNG, which an unknown extension gets too. A freedesktop
/// thumbnailer's output ends in `.png` and must be a PNG.
pub fn command(input: &Path, output: &Path, size: Option<u32>) -> Result<()> {
    // Replacing the output must never replace the photo.
    if let (Ok(a), Ok(b)) = (input.canonicalize(), output.canonicalize()) {
        anyhow::ensure!(
            a != b,
            "The output is the photo itself: {}",
            output.display()
        );
    }
    let image = match size {
        Some(edge) => within(input, edge),
        None => whole(input),
    }
    .with_context(|| format!("No thumbnail of {}", input.display()))?;
    let bytes = encode(&image, output)?;
    // Encoded first, so a failure leaves no partial file at `output`.
    std::fs::write(output, bytes).with_context(|| format!("Could not write {}", output.display()))
}

fn encode(image: &RgbImage, output: &Path) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    let extension = output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (width, height) = image.dimensions();
    let mut bytes = Vec::new();
    match extension.as_str() {
        "jpg" | "jpeg" => image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
            .write_image(image, width, height, image::ExtendedColorType::Rgb8)?,
        "webp" => image::codecs::webp::WebPEncoder::new_lossless(&mut bytes).write_image(
            image,
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )?,
        // Fast compression: a file manager waits on it, and a thumbnail's PNG
        // is small either way.
        _ => image::codecs::png::PngEncoder::new_with_quality(
            &mut bytes,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        )
        .write_image(image, width, height, image::ExtendedColorType::Rgb8)?,
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use crate::environment::preview_reads::fixture;

    /// A RAW the camera wrote turned comes out upright, at the size asked
    /// for and at its preview's own without one, read in pieces or whole.
    #[test]
    fn a_turned_raw_s_thumbnail_is_upright() -> anyhow::Result<()> {
        let [width, height] = fixture::PREVIEW;
        let stored = super::whole(&fixture::dng(tempfile::tempdir()?.path()))?;
        for orientation in [6, 8] {
            let dir = tempfile::tempdir()?;
            let path = fixture::turned_dng(dir.path(), orientation);
            let whole = super::whole(&path)?;
            assert_eq!(whole.dimensions(), (height, width), "{orientation}");
            let small = super::within(&path, 240)?;
            assert_eq!(small.dimensions(), (160, 240), "{orientation}");
            let mut raw_file = rawmakase_decode::raw::Raw::open_file(&path)?;
            assert_eq!(
                rawmakase_decode::raw::thumbnail(&mut raw_file)?,
                whole,
                "{orientation}"
            );
            // Turned back by the orientation the file names, it is the
            // preview as stored.
            let back = if orientation == 6 {
                image::imageops::rotate270(&whole)
            } else {
                image::imageops::rotate90(&whole)
            };
            assert_eq!(back, stored, "{orientation}");
        }
        Ok(())
    }

    /// `--size` gives the long edge and never enlarges; the output is
    /// encoded as its extension says, PNG when it names none known, and
    /// replaces a file already there.
    #[test]
    fn the_command_writes_the_size_and_format_asked_for() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let input = fixture::dng(dir.path());
        let cases = [
            ("a.png", Some(256), image::ImageFormat::Png, (256, 171)),
            ("b.jpg", Some(128), image::ImageFormat::Jpeg, (128, 85)),
            ("c.JPEG", None, image::ImageFormat::Jpeg, (720, 480)),
            ("d.webp", Some(100), image::ImageFormat::WebP, (100, 67)),
            ("e.thumb", Some(5000), image::ImageFormat::Png, (720, 480)),
            ("f", None, image::ImageFormat::Png, (720, 480)),
        ];
        for (name, size, format, dimensions) in cases {
            let output = dir.path().join(name);
            std::fs::write(&output, b"an older thumbnail")?;
            super::command(&input, &output, size)?;
            let bytes = std::fs::read(&output)?;
            assert_eq!(image::guess_format(&bytes)?, format, "{name}");
            let image = image::load_from_memory(&bytes)?;
            assert_eq!((image.width(), image.height()), dimensions, "{name}");
        }
        Ok(())
    }

    /// A RAW is read in pieces when its preview is smaller than the size
    /// asked for, or when the preview's own size is asked for: a 49 MB RAW
    /// read whole for a file manager's 1024-pixel thumbnail took its size in
    /// memory and reads.
    #[test]
    fn a_raw_is_not_read_whole_for_a_preview_smaller_than_asked_for() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = fixture::turned_dng(dir.path(), 8);
        let before = rawmakase_decode::raw::whole_file_reads();
        assert_eq!(super::within(&path, 1024)?.dimensions(), (480, 720));
        assert_eq!(super::within(&path, 512)?.dimensions(), (341, 512));
        assert_eq!(super::whole(&path)?.dimensions(), (480, 720));
        assert_eq!(
            rawmakase_decode::raw::whole_file_reads(),
            before,
            "read whole"
        );
        Ok(())
    }

    /// A JPEG's or HEIC's thumbnail, decoded small where its format allows
    /// (`raster::decode_reaching`), is upright and has the colors of the whole
    /// photo shrunk: a JPEG turned by its EXIF and in Adobe RGB, and a HEIC
    /// turned by its header and made from its own thumbnail, as an iPhone's.
    #[test]
    fn a_rendered_photo_s_thumbnail_is_the_whole_photo_shrunk() -> anyhow::Result<()> {
        use image::ImageEncoder;
        let dir = tempfile::tempdir()?;
        let jpeg = dir.path().join("turned.jpg");
        let image = image::RgbImage::from_fn(1200, 800, |x, y| match (x < 600, y < 400) {
            (true, true) => image::Rgb([220, 40, 30]),
            (false, true) => image::Rgb([30, 200, 60]),
            (true, false) => image::Rgb([40, 60, 210]),
            (false, false) => image::Rgb([230, 230, 220]),
        });
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(std::fs::File::create(&jpeg)?, 95);
        let adobe_rgb = rawmakase_model::color::OutputSpace::AdobeRgb;
        encoder.set_icc_profile(
            rawmakase_decode::color_management::output_profile(adobe_rgb).to_vec(),
        )?;
        // Big-endian TIFF: one IFD entry, Orientation (0x0112), SHORT, 1, 6.
        let mut exif = b"MM\0\x2a\0\0\0\x08\0\x01".to_vec();
        exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
        encoder.set_exif_metadata(exif)?;
        encoder.write_image(image.as_raw(), 1200, 800, image::ExtendedColorType::Rgb8)?;
        let heic =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats/thumbnailed.heic");
        let heic_decodes = !cfg!(windows) && rawmakase_decode::raster::heif_decoder().is_ok();
        for (path, edge, upright) in [(&jpeg, 240, (160, 240)), (&heic, 240, (180, 240))] {
            if path == &heic && !heic_decodes {
                continue;
            }
            let small = super::within(path, edge)?;
            assert_eq!(small.dimensions(), upright, "{}", path.display());
            let whole = super::downscale(&rawmakase_decode::raster::decode(path)?, edge);
            let apart = small
                .as_raw()
                .iter()
                .zip(whole.as_raw())
                .map(|(a, b)| f64::from(a.abs_diff(*b)))
                .sum::<f64>()
                / small.as_raw().len() as f64;
            assert!(apart <= 4., "{} on average {apart} apart", path.display());
        }
        Ok(())
    }

    /// The photo is never written over with its own thumbnail.
    #[test]
    fn the_output_may_not_be_the_photo() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let input = fixture::dng(dir.path());
        let before = std::fs::read(&input)?;
        let same = dir.path().join(".").join(input.file_name().unwrap());
        assert!(super::command(&input, &same, Some(256)).is_err());
        assert_eq!(std::fs::read(&input)?, before);
        Ok(())
    }

    /// A large file named as a RAW that isn't one (a disk image named
    /// `*.raw`) is refused without being read whole.
    #[test]
    fn a_file_too_large_for_a_raw_is_not_read_whole() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("disk.raw");
        // Sparse: no space taken, and read whole it would be 600 MB of zeros.
        std::fs::File::create(&path)?.set_len(600 << 20)?;
        let before = rawmakase_decode::raw::whole_file_reads();
        let error = super::within(&path, 256).expect_err("not a RAW");
        assert!(format!("{error:#}").contains("too large"), "{error:#}");
        assert!(super::whole(&path).is_err());
        assert_eq!(
            rawmakase_decode::raw::whole_file_reads(),
            before,
            "read whole"
        );
        Ok(())
    }

    /// A file with no preview to show fails and leaves nothing behind.
    #[test]
    fn a_file_without_a_preview_is_an_error() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("broken.ARW");
        std::fs::write(&input, b"not a photo at all, only some text")?;
        let output = dir.path().join("out.png");
        assert!(super::command(&input, &output, Some(256)).is_err());
        assert!(super::command(&input, &output, None).is_err());
        assert!(!output.exists());
        Ok(())
    }
}
