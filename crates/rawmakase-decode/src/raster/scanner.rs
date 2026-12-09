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
        return dng::read(path, raw, facts.software, cancel);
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
    use anyhow::{Context, Result};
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
    const SAMPLES: u16 = 277;
    const STRIP_OFFSETS: u16 = 273;
    const STRIP_BYTES: u16 = 279;
    const PLANAR: u16 = 284;
    const TILE_WIDTH: u16 = 322;
    const SAMPLE_FORMAT: u16 = 339;
    const LINEAR_RAW: f32 = 34892.;
    const CFA: f32 = 32803.;
    const RESCALING: [u16; 8] = [50712, 50714, 50715, 50716, 50717, 50719, 50720, 50829];

    pub(super) struct Raw {
        entries: BTreeMap<u16, Entry>,
        little: bool,
    }

    /// The directory holding `path`'s raw image when it is LinearRaw: the first
    /// full-resolution directory (NewSubFileType's reduced bit clear) that is CFA
    /// or LinearRaw, which is the one `rawmakase-raw`'s DNG reader develops the
    /// photo from. `None` when that directory is CFA, even if a later one is
    /// LinearRaw: its samples would be another image's than the decoded photo's.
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
            let sub_kind = number(&mut tiff, &ifd, NEW_SUBFILE_TYPE).unwrap_or(0.) as u32;
            if sub_kind & 1 != 0 {
                continue;
            }
            match number(&mut tiff, &ifd, PHOTOMETRIC) {
                Some(LINEAR_RAW) => {
                    return Ok(Some(Raw {
                        entries: ifd,
                        little: tiff.little,
                    }));
                }
                Some(CFA) => return Ok(None),
                _ => {}
            }
        }
        Ok(None)
    }

    pub(super) fn read(
        path: &Path,
        raw: Raw,
        software: String,
        cancel: Cancel<'_>,
    ) -> Result<Option<ScannerSamples>> {
        let file = std::fs::File::open(path)?;
        let file_len = file.metadata()?.len();
        let mut tiff = Tiff::open(file, 0).context("the DNG's header")?;
        let ifd = &raw.entries;
        let number = |tiff: &mut Tiff, tag| {
            ifd.get(&tag)
                .and_then(|e| tiff.numbers(e))
                .and_then(|v| v.first().copied())
        };
        if RESCALING.iter().any(|t| ifd.contains_key(t)) || ifd.contains_key(&TILE_WIDTH) {
            return Ok(None);
        }
        let Some(width) = number(&mut tiff, WIDTH).map(|v| v as usize) else {
            return Ok(None);
        };
        let Some(height) = number(&mut tiff, HEIGHT).map(|v| v as usize) else {
            return Ok(None);
        };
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
            return Ok(None);
        }
        let Some(pixels) = (width as u64)
            .checked_mul(height as u64)
            .filter(|&n| n > 0 && n <= 150_000_000)
        else {
            return Ok(None);
        };
        let Some(expected_u64) = pixels
            .checked_mul(channels as u64)
            .and_then(|n| n.checked_mul(2))
        else {
            return Ok(None);
        };
        let Ok(expected) = usize::try_from(expected_u64) else {
            return Ok(None);
        };
        let Some(offsets) = ifd
            .get(&STRIP_OFFSETS)
            .and_then(|e| strip_values(&mut tiff, e))
        else {
            return Ok(None);
        };
        let Some(counts) = ifd
            .get(&STRIP_BYTES)
            .and_then(|e| strip_values(&mut tiff, e))
        else {
            return Ok(None);
        };
        if offsets.len() != counts.len() {
            return Ok(None);
        }
        let Some(total) = counts.iter().try_fold(0u64, |a, &c| a.checked_add(c)) else {
            return Ok(None);
        };
        if total != expected_u64 {
            return Ok(None);
        }
        // Validate every strip lies within the file before allocating the sample buffer.
        if !offsets
            .iter()
            .zip(&counts)
            .all(|(&offset, &count)| offset.checked_add(count).is_some_and(|end| end <= file_len))
        {
            return Ok(None);
        }
        cancel.check("Reading cancelled")?;
        let mut bytes = Vec::with_capacity(expected);
        let mut file = std::fs::File::open(path)?;
        let mut since_check = 0usize;
        for (&offset, &count) in offsets.iter().zip(&counts) {
            if since_check >= (1 << 24) {
                cancel.check("Reading cancelled")?;
                since_check = 0;
            }
            file.seek(SeekFrom::Start(offset))?;
            let start = bytes.len();
            let len = count as usize;
            bytes.resize(start + len, 0);
            file.read_exact(&mut bytes[start..])
                .context("the raw image is cut off")?;
            since_check += len;
        }
        // DNG files open via `Raw::develop`, which keeps `CameraImage::pixels` in
        // stored sensor orientation and records any turn in `Metadata::flip`.
        // Keep the raw samples in that same unoriented grid so dust map indices
        // match `CameraImage::pixels` and `ImageFrame` handles orientation once.
        let samples: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| match raw.little {
                true => u16::from_le_bytes(*b),
                false => u16::from_be_bytes(*b),
            })
            .collect();
        Ok(Some(ScannerSamples {
            width: width as u32,
            height: height as u32,
            channels,
            samples,
            software,
        }))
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

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A little-endian DNG of two directories, IFD0 and its one SubIFD, each
        /// with the NewSubFileType and PhotometricInterpretation given.
        fn dng(ifd0: (u32, u16), sub: (u32, u16)) -> tempfile::NamedTempFile {
            let entry = |tag: u16, kind: u16, count: u32, value: [u8; 4]| {
                let mut e = Vec::new();
                e.extend(tag.to_le_bytes());
                e.extend(kind.to_le_bytes());
                e.extend(count.to_le_bytes());
                e.extend(value);
                e
            };
            let short = |v: u16| [v.to_le_bytes()[0], v.to_le_bytes()[1], 0, 0];
            // Header (8 bytes), IFD0 (2 + 4 × 12 + 4 = 54 bytes), then the SubIFD.
            let sub_at = 8 + 54u32;
            let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
            bytes.extend(4u16.to_le_bytes());
            bytes.extend(entry(NEW_SUBFILE_TYPE, 4, 1, ifd0.0.to_le_bytes()));
            bytes.extend(entry(PHOTOMETRIC, 3, 1, short(ifd0.1)));
            bytes.extend(entry(SUB_IFDS, 4, 1, sub_at.to_le_bytes()));
            bytes.extend(entry(DNG_VERSION, 1, 4, [1, 4, 0, 0]));
            bytes.extend(0u32.to_le_bytes());
            bytes.extend(2u16.to_le_bytes());
            bytes.extend(entry(NEW_SUBFILE_TYPE, 4, 1, sub.0.to_le_bytes()));
            bytes.extend(entry(PHOTOMETRIC, 3, 1, short(sub.1)));
            bytes.extend(0u32.to_le_bytes());
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), bytes).unwrap();
            file
        }

        #[test]
        fn the_raw_directory_is_the_one_the_photo_decodes_from() {
            const RGB: u16 = 2;
            // A preview in IFD0 and the LinearRaw image in its SubIFD.
            let scan = dng((1, RGB), (0, LINEAR_RAW as u16));
            assert!(locate(scan.path()).unwrap().is_some());
            // LinearRaw in IFD0 itself.
            let flat = dng((0, LINEAR_RAW as u16), (1, RGB));
            assert!(locate(flat.path()).unwrap().is_some());
            // A full-resolution CFA image first: the photo decodes from it, so a
            // LinearRaw SubIFD after it is not the photo's samples.
            let mosaic = dng((0, CFA as u16), (0, LINEAR_RAW as u16));
            assert!(locate(mosaic.path()).unwrap().is_none());
        }
    }
}
