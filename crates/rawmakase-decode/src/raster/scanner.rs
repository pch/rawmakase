//! Reading a SilverFast linear negative scan's untouched 16-bit samples for AI
//! Film Dust Removal: exact scanner RGB or grayscale samples turned upright by
//! TIFF orientation, matching the `film-dust` model contract.
//!
//! Files outside the SilverFast linear negative contract (such as camera-digitized
//! RAW negatives or generic scans) return `Ok(None)` from [`read_contract`] so
//! callers can fall back to the decoded linear `CameraImage` and mark
//! `within_contract = false`.
use super::linear_scan;
use anyhow::Result;
use image::{DynamicImage, ImageDecoder};
use rawmakase_cancel::Cancel;
use std::path::Path;

/// A SilverFast linear negative scan's upright 16-bit code values.
#[derive(Debug)]
pub struct ScannerSamples {
    pub width: u32,
    pub height: u32,
    /// 3 for RGB, 1 for grayscale.
    pub channels: usize,
    /// `width` × `height` × `channels` linear 16-bit code values.
    pub samples: Vec<u16>,
    pub software: String,
}

/// Reads the untouched 16-bit samples of `path` when it meets the strict
/// SilverFast linear negative contract (`Software` SilverFast, no ICC profile,
/// XMP `HDRScan="Yes"`, `Gamma="1"`, `Negative="Yes"`, 16-bit integer RGB or
/// grayscale TIFF or uncompressed LinearRaw DNG without rescaling/crop tags).
/// Returns `Ok(None)` when `path` is not a contract SilverFast negative scan.
pub fn read_contract(path: &Path, cancel: Cancel<'_>) -> Result<Option<ScannerSamples>> {
    let Some(facts) = linear_scan::scan_facts(path) else {
        return Ok(None);
    };
    if !facts.linear || facts.negative != Some(true) {
        return Ok(None);
    }
    if let Some(raw) = dng::locate(path)? {
        return dng::read(path, raw, facts.software, cancel).map(Some);
    }
    let mut decoder = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let (file_width, file_height) = decoder.dimensions();
    if u64::from(file_width) * u64::from(file_height) > 150_000_000 {
        return Ok(None);
    }
    let channels = match decoder.color_type() {
        image::ColorType::Rgb16 => 3,
        image::ColorType::L16 => 1,
        _ => return Ok(None),
    };
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    cancel.check("Reading cancelled")?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let (width, height) = (image.width(), image.height());
    let samples = match image {
        DynamicImage::ImageRgb16(buffer) => buffer.into_raw(),
        DynamicImage::ImageLuma16(buffer) => buffer.into_raw(),
        _ => return Ok(None),
    };
    Ok(Some(ScannerSamples {
        width,
        height,
        channels,
        samples,
        software: facts.software,
    }))
}

mod dng {
    use super::ScannerSamples;
    use anyhow::{Context, Result, bail};
    use rawmakase_cancel::Cancel;
    use rawmakase_model::tiff::{Entry, Tiff, kind};
    use std::collections::BTreeMap;
    use std::io::{Read, Seek, SeekFrom};
    use std::path::Path;

    const DNG_VERSION: u16 = 50706;
    const SUB_IFDS: u16 = 330;
    const NEW_SUBFILE_TYPE: u16 = 254;
    const WIDTH: u16 = 256;
    const HEIGHT: u16 = 257;
    const BITS: u16 = 258;
    const COMPRESSION: u16 = 259;
    const PHOTOMETRIC: u16 = 262;
    const ORIENTATION: u16 = 274;
    const SAMPLES: u16 = 277;
    const STRIP_OFFSETS: u16 = 273;
    const STRIP_BYTES: u16 = 279;
    const PLANAR: u16 = 284;
    const TILE_WIDTH: u16 = 322;
    const SAMPLE_FORMAT: u16 = 339;
    const LINEAR_RAW: f32 = 34892.;
    const RESCALING: [u16; 8] = [50712, 50714, 50715, 50716, 50717, 50719, 50720, 50829];

    pub(super) struct Raw {
        entries: BTreeMap<u16, Entry>,
        little: bool,
        orientation: u16,
    }

    pub(super) fn locate(path: &Path) -> Result<Option<Raw>> {
        let file = std::fs::File::open(path).with_context(|| path.display().to_string())?;
        let Some(mut tiff) = Tiff::open(file, 0) else {
            return Ok(None);
        };
        let first = tiff.first;
        let Some(ifd0) = tiff.ifd(first) else {
            return Ok(None);
        };
        if !ifd0.contains_key(&DNG_VERSION) {
            return Ok(None);
        }
        let number = |tiff: &mut Tiff, ifd: &BTreeMap<u16, Entry>, tag| {
            ifd.get(&tag)
                .and_then(|e| tiff.numbers(e))
                .and_then(|v| v.first().copied())
        };
        let orientation = number(&mut tiff, &ifd0, ORIENTATION).unwrap_or(1.) as u16;
        let subs = ifd0
            .get(&SUB_IFDS)
            .and_then(|e| tiff.offsets(e))
            .unwrap_or_default();
        let mut candidates = vec![first];
        candidates.extend(subs.into_iter().take(8));
        for offset in candidates {
            let Some(ifd) = tiff.ifd(offset) else {
                continue;
            };
            let sub_kind = number(&mut tiff, &ifd, NEW_SUBFILE_TYPE).unwrap_or(0.);
            if sub_kind == 0. && number(&mut tiff, &ifd, PHOTOMETRIC) == Some(LINEAR_RAW) {
                return Ok(Some(Raw {
                    entries: ifd,
                    little: tiff.little,
                    orientation,
                }));
            }
        }
        Ok(None)
    }

    pub(super) fn read(
        path: &Path,
        raw: Raw,
        software: String,
        cancel: Cancel<'_>,
    ) -> Result<ScannerSamples> {
        let file = std::fs::File::open(path)?;
        let mut tiff = Tiff::open(file, 0).context("the DNG's header")?;
        let ifd = &raw.entries;
        let number = |tiff: &mut Tiff, tag| {
            ifd.get(&tag)
                .and_then(|e| tiff.numbers(e))
                .and_then(|v| v.first().copied())
        };
        if let Some(tag) = RESCALING.iter().find(|t| ifd.contains_key(t)) {
            bail!(
                "{}'s raw image has tag {tag}, which rescales or crops its samples",
                path.display()
            );
        }
        if ifd.contains_key(&TILE_WIDTH) {
            bail!("{}'s raw image is tiled, which isn't read", path.display());
        }
        let width = number(&mut tiff, WIDTH).context("no width")? as usize;
        let height = number(&mut tiff, HEIGHT).context("no height")? as usize;
        let channels = number(&mut tiff, SAMPLES).unwrap_or(1.) as usize;
        let bits = ifd
            .get(&BITS)
            .and_then(|e| tiff.numbers(e))
            .unwrap_or_default();
        let compression = number(&mut tiff, COMPRESSION).unwrap_or(1.);
        let unsigned = ifd
            .get(&SAMPLE_FORMAT)
            .map(|e| tiff.numbers(e).is_some_and(|v| v.iter().all(|f| *f == 1.)))
            .unwrap_or(true);
        let planar = number(&mut tiff, PLANAR).unwrap_or(1.);
        if !matches!(channels, 1 | 3)
            || bits.len() != channels
            || bits.iter().any(|b| *b != 16.)
            || compression != 1.
            || planar != 1.
            || !unsigned
        {
            bail!(
                "{}'s raw image is not uncompressed interleaved 16-bit unsigned grey or RGB",
                path.display()
            );
        }
        let pixels = (width as u64)
            .checked_mul(height as u64)
            .filter(|&n| n > 0 && n <= 150_000_000)
            .with_context(|| format!("{}'s raw image is {width} × {height}", path.display()))?;
        let expected_u64 = pixels
            .checked_mul(channels as u64)
            .and_then(|n| n.checked_mul(2))
            .context("the raw image's size overflows")?;
        let expected = usize::try_from(expected_u64).context("the raw image's size overflows")?;
        let offsets = ifd
            .get(&STRIP_OFFSETS)
            .and_then(|e| strip_values(&mut tiff, e))
            .context("no strip offsets")?;
        let counts = ifd
            .get(&STRIP_BYTES)
            .and_then(|e| strip_values(&mut tiff, e))
            .context("no strip byte counts")?;
        anyhow::ensure!(
            offsets.len() == counts.len(),
            "the strips don't match their sizes"
        );
        let total = counts
            .iter()
            .try_fold(0u64, |a, &c| a.checked_add(c))
            .context("the strips' sizes overflow")?;
        anyhow::ensure!(
            total == expected_u64,
            "the strips hold {total} bytes, the image {expected_u64}"
        );
        let mut bytes = Vec::with_capacity(expected);
        let mut file = std::fs::File::open(path)?;
        for (offset, count) in offsets.iter().zip(&counts) {
            if bytes.len().is_multiple_of(1 << 24) {
                cancel.check("Reading cancelled")?;
            }
            file.seek(SeekFrom::Start(*offset))?;
            let start = bytes.len();
            bytes.resize(start + *count as usize, 0);
            file.read_exact(&mut bytes[start..])
                .context("the raw image is cut off")?;
        }
        let samples: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| match raw.little {
                true => u16::from_le_bytes(*b),
                false => u16::from_be_bytes(*b),
            })
            .collect();
        let (width, height, samples) =
            oriented(width, height, channels, samples, raw.orientation, path)?;
        Ok(ScannerSamples {
            width: width as u32,
            height: height as u32,
            channels,
            samples,
            software,
        })
    }

    fn strip_values(tiff: &mut Tiff, e: &Entry) -> Option<Vec<u64>> {
        match e.kind {
            kind::SHORT => {
                let b = read_all(tiff, e, 2)?;
                Some(
                    b.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u64::from(tiff.u16(c)))
                        .collect(),
                )
            }
            kind::LONG => tiff.offsets(e),
            _ => None,
        }
    }

    fn read_all(tiff: &mut Tiff, e: &Entry, size: usize) -> Option<Vec<u8>> {
        let len = (e.count as usize).checked_mul(size)?;
        if len <= 4 {
            return Some(e.value[..len].to_vec());
        }
        tiff.bytes(u64::from(tiff.u32(&e.value)), len)
    }

    fn oriented(
        width: usize,
        height: usize,
        channels: usize,
        samples: Vec<u16>,
        orientation: u16,
        path: &Path,
    ) -> Result<(usize, usize, Vec<u16>)> {
        if orientation == 1 {
            return Ok((width, height, samples));
        }
        let Some(turn) = image::metadata::Orientation::from_exif(orientation as u8) else {
            bail!("{} has orientation {orientation}", path.display());
        };
        let mut image = match channels {
            1 => image::DynamicImage::ImageLuma16(
                image::ImageBuffer::from_raw(width as u32, height as u32, samples)
                    .context("size")?,
            ),
            _ => image::DynamicImage::ImageRgb16(
                image::ImageBuffer::from_raw(width as u32, height as u32, samples)
                    .context("size")?,
            ),
        };
        image.apply_orientation(turn);
        let (w, h) = (image.width() as usize, image.height() as usize);
        let samples = match image {
            image::DynamicImage::ImageLuma16(b) => b.into_raw(),
            image::DynamicImage::ImageRgb16(b) => b.into_raw(),
            _ => unreachable!("turned images keep their sample type"),
        };
        Ok((w, h, samples))
    }
}
