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
    match dng::locate(path)? {
        dng::Located::Raw(raw) => return dng::read(path, raw, facts.software, cancel),
        // A DNG's photo is its raw image. IFD0 is often a preview a TIFF reader
        // opens happily: its pixels are not the samples the photo decodes from.
        dng::Located::NoLinearRaw => return Ok(None),
        dng::Located::NotDng => {}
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
    const ROWS_PER_STRIP: u16 = 278;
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

    /// What [`locate`] found of `path`'s raw image.
    pub(super) enum Located {
        /// Not a DNG: a TIFF, read as one.
        NotDng,
        /// A DNG whose photo does not decode from LinearRaw samples: its raw
        /// image is a mosaic, or it has none this reader follows.
        NoLinearRaw,
        Raw(Raw),
    }

    /// As many directories as `rawmakase-raw`'s TIFF reader keeps, and follows.
    const MAX_IFDS: usize = 64;
    const MAX_FOLLOWED: usize = 4 * MAX_IFDS;
    /// How deep SubIFDs are followed below a directory of the chain.
    const MAX_DEPTH: u32 = 3;

    /// The directory holding `path`'s raw image when it is LinearRaw: the first
    /// full-resolution directory (NewSubFileType's reduced bit clear) that is CFA
    /// or LinearRaw, which is the one `rawmakase-raw`'s DNG reader develops the
    /// photo from (`container/dng.rs`). The directories are visited in that
    /// reader's order (`container/tiff.rs`, `follow`): IFD0 and its chain, each
    /// followed by its SubIFDs, depth first, within the same bounds. When that
    /// first directory is CFA there is none, even if a later one is LinearRaw:
    /// its samples would be another image's than the decoded photo's.
    pub(super) fn locate(path: &Path) -> Result<Located> {
        let file = std::fs::File::open(path).with_context(|| path.display().to_string())?;
        let Some(mut tiff) = Tiff::open(file, 0) else {
            return Ok(Located::NotDng);
        };
        let first = tiff.first;
        let Some(ifd0) = tiff.ifd(first) else {
            return Ok(Located::NotDng);
        };
        if !ifd0.contains_key(&DNG_VERSION) {
            return Ok(Located::NotDng);
        }
        let number = |tiff: &mut Tiff, ifd: &BTreeMap<u16, Entry>, tag| {
            ifd.get(&tag)
                .and_then(|e| tiff.numbers(e))
                .and_then(|v| v.first().copied())
        };
        let mut directories = Vec::new();
        let mut seen = Vec::new();
        let mut next = first;
        while next != 0
            && directories.len() < MAX_IFDS
            && seen.len() < MAX_FOLLOWED
            && !seen.contains(&next)
        {
            seen.push(next);
            let Some(entries) = tiff.ifd(next) else { break };
            let Some(count) = tiff.bytes(next, 2).map(|b| u64::from(tiff.u16(&b))) else {
                break;
            };
            let link = tiff
                .bytes(next + 2 + count * 12, 4)
                .map(|b| u64::from(tiff.u32(&b)))
                .unwrap_or(0);
            let subs = entries.get(&SUB_IFDS).and_then(|e| tiff.offsets(e));
            directories.push(entries);
            for sub in subs.into_iter().flatten() {
                walk(&mut tiff, sub, &mut directories, &mut seen, 1);
            }
            next = link;
        }
        for ifd in directories {
            let sub_kind = number(&mut tiff, &ifd, NEW_SUBFILE_TYPE).unwrap_or(0.) as u32;
            if sub_kind & 1 != 0 {
                continue;
            }
            match number(&mut tiff, &ifd, PHOTOMETRIC) {
                Some(LINEAR_RAW) => {
                    return Ok(Located::Raw(Raw {
                        entries: ifd,
                        little: tiff.little,
                    }));
                }
                Some(CFA) => return Ok(Located::NoLinearRaw),
                _ => {}
            }
        }
        Ok(Located::NoLinearRaw)
    }

    /// The directory at `at` and, after it, its SubIFDs: [`locate`]'s order.
    fn walk(
        tiff: &mut Tiff,
        at: u64,
        directories: &mut Vec<BTreeMap<u16, Entry>>,
        seen: &mut Vec<u64>,
        depth: u32,
    ) {
        if depth > MAX_DEPTH
            || directories.len() >= MAX_IFDS
            || seen.len() >= MAX_FOLLOWED
            || seen.contains(&at)
        {
            return;
        }
        seen.push(at);
        let Some(entries) = tiff.ifd(at) else { return };
        let subs = entries.get(&SUB_IFDS).and_then(|e| tiff.offsets(e));
        directories.push(entries);
        for sub in subs.into_iter().flatten() {
            walk(tiff, sub, directories, seen, depth + 1);
        }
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
        // Each strip holds its own whole rows, the last one what is left of the
        // height. The photo's decoder places a strip's samples at the strip's
        // rows, so strips of other sizes with the same total would be read here
        // onto other pixels than the decoded photo's.
        let rows_per_strip = match number(&mut tiff, ROWS_PER_STRIP) {
            Some(rows) if rows >= 1. => (rows as u64).min(height as u64),
            Some(_) => return Ok(None),
            None => height as u64,
        };
        let row_bytes = (width as u64) * (channels as u64) * 2;
        if counts.len() as u64 != (height as u64).div_ceil(rows_per_strip)
            || counts.iter().enumerate().any(|(i, &count)| {
                let rows = rows_per_strip.min(height as u64 - i as u64 * rows_per_strip);
                count != rows * row_bytes
            })
        {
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

        /// One directory of a test DNG: its NewSubFileType, its
        /// PhotometricInterpretation, its ImageWidth (which names it in a
        /// test) and its SubIFDs, as places in the list.
        struct Dir {
            kind: u32,
            photometric: u16,
            width: u32,
            subs: &'static [usize],
        }

        /// A little-endian DNG of `dirs`, the first of them IFD0.
        fn dng(dirs: &[Dir]) -> tempfile::NamedTempFile {
            let entries =
                |d: &Dir, first: bool| 3 + usize::from(!d.subs.is_empty()) + usize::from(first);
            let size = |d: &Dir, first: bool| 2 + 12 * entries(d, first) + 4;
            let mut at = Vec::new();
            let mut end = 8;
            for (i, d) in dirs.iter().enumerate() {
                at.push(end as u32);
                end += size(d, i == 0);
            }
            // The lists of two or more SubIFDs follow the directories.
            let mut lists = Vec::new();
            let mut list_at = Vec::new();
            for d in dirs {
                list_at.push((end + lists.len()) as u32);
                if d.subs.len() > 1 {
                    for sub in d.subs {
                        lists.extend(at[*sub].to_le_bytes());
                    }
                }
            }
            let entry = |tag: u16, kind: u16, count: u32, value: [u8; 4]| {
                let mut e = Vec::new();
                e.extend(tag.to_le_bytes());
                e.extend(kind.to_le_bytes());
                e.extend(count.to_le_bytes());
                e.extend(value);
                e
            };
            let short = |v: u16| [v.to_le_bytes()[0], v.to_le_bytes()[1], 0, 0];
            let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
            for (i, d) in dirs.iter().enumerate() {
                bytes.extend((entries(d, i == 0) as u16).to_le_bytes());
                bytes.extend(entry(NEW_SUBFILE_TYPE, 4, 1, d.kind.to_le_bytes()));
                bytes.extend(entry(WIDTH, 4, 1, d.width.to_le_bytes()));
                bytes.extend(entry(PHOTOMETRIC, 3, 1, short(d.photometric)));
                match d.subs {
                    [] => {}
                    [one] => bytes.extend(entry(SUB_IFDS, 4, 1, at[*one].to_le_bytes())),
                    many => bytes.extend(entry(
                        SUB_IFDS,
                        4,
                        many.len() as u32,
                        list_at[i].to_le_bytes(),
                    )),
                }
                if i == 0 {
                    bytes.extend(entry(DNG_VERSION, 1, 4, [1, 4, 0, 0]));
                }
                bytes.extend(0u32.to_le_bytes());
            }
            bytes.extend(lists);
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), bytes).unwrap();
            file
        }

        const RGB: u16 = 2;
        const LINEAR: u16 = LINEAR_RAW as u16;
        const MOSAIC: u16 = CFA as u16;

        /// The ImageWidth of the directory `locate` takes the samples from.
        fn located(dirs: &[Dir]) -> Option<u32> {
            let file = dng(dirs);
            match locate(file.path()).unwrap() {
                Located::Raw(raw) => {
                    let mut tiff = Tiff::open(std::fs::File::open(file.path()).unwrap(), 0)?;
                    let width = tiff.numbers(raw.entries.get(&WIDTH)?)?;
                    Some(width[0] as u32)
                }
                Located::NoLinearRaw => None,
                Located::NotDng => panic!("the file is a DNG"),
            }
        }
        fn dir(kind: u32, photometric: u16, width: u32, subs: &'static [usize]) -> Dir {
            Dir {
                kind,
                photometric,
                width,
                subs,
            }
        }

        #[test]
        fn the_raw_directory_is_the_one_the_photo_decodes_from() {
            // A preview in IFD0 and the LinearRaw image in its SubIFD.
            let scan = [dir(1, RGB, 10, &[1]), dir(0, LINEAR, 11, &[])];
            assert_eq!(located(&scan), Some(11));
            // LinearRaw in IFD0 itself.
            let flat = [dir(0, LINEAR, 10, &[1]), dir(1, RGB, 11, &[])];
            assert_eq!(located(&flat), Some(10));
            // A full-resolution CFA image first: the photo decodes from it, so a
            // LinearRaw SubIFD after it is not the photo's samples, and neither
            // is IFD0's preview, which a TIFF reader would open.
            let mosaic = [
                dir(0, RGB, 10, &[1, 2]),
                dir(0, MOSAIC, 11, &[]),
                dir(0, LINEAR, 12, &[]),
            ];
            assert_eq!(located(&mosaic), None);
        }

        /// A 4 × 4 one-channel LinearRaw DNG, its sample `i` holding `i`, in strips
        /// of `counts` bytes with `rows_per_strip` when given.
        fn linear_dng(rows_per_strip: Option<u32>, counts: &[u32]) -> tempfile::NamedTempFile {
            // (tag, type, count, inline value or the bytes kept after the directory)
            let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
                (254, 4, 1, 0u32.to_le_bytes().to_vec()),
                (256, 4, 1, 4u32.to_le_bytes().to_vec()),
                (257, 4, 1, 4u32.to_le_bytes().to_vec()),
                (258, 3, 1, 16u16.to_le_bytes().to_vec()),
                (259, 3, 1, 1u16.to_le_bytes().to_vec()),
                (262, 3, 1, 34892u16.to_le_bytes().to_vec()),
                (273, 4, counts.len() as u32, Vec::new()),
                (277, 3, 1, 1u16.to_le_bytes().to_vec()),
                (279, 4, counts.len() as u32, Vec::new()),
                (50706, 1, 4, vec![1, 4, 0, 0]),
            ];
            if let Some(rows) = rows_per_strip {
                entries.push((278, 4, 1, rows.to_le_bytes().to_vec()));
            }
            entries.sort_by_key(|e| e.0);
            let directory = 2 + 12 * entries.len() + 4;
            // The samples follow the directory, then the values too long to be inline.
            let samples_at = (8 + directory) as u32;
            let mut offsets = Vec::new();
            let mut at = samples_at;
            for count in counts {
                offsets.extend(at.to_le_bytes());
                at += count;
            }
            let byte_counts: Vec<u8> = counts.iter().flat_map(|c| c.to_le_bytes()).collect();
            for e in &mut entries {
                match e.0 {
                    273 => e.3 = offsets.clone(),
                    279 => e.3 = byte_counts.clone(),
                    _ => {}
                }
            }
            let mut tail_at = samples_at + 32;
            let mut tail = Vec::new();
            let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
            bytes.extend((entries.len() as u16).to_le_bytes());
            for (tag, kind, count, value) in &entries {
                bytes.extend(tag.to_le_bytes());
                bytes.extend(kind.to_le_bytes());
                bytes.extend(count.to_le_bytes());
                if value.len() <= 4 {
                    let mut inline = value.clone();
                    inline.resize(4, 0);
                    bytes.extend(inline);
                } else {
                    bytes.extend(tail_at.to_le_bytes());
                    tail_at += value.len() as u32 + value.len() as u32 % 2;
                    tail.extend(value);
                    if value.len() % 2 == 1 {
                        tail.push(0);
                    }
                }
            }
            bytes.extend(0u32.to_le_bytes());
            bytes.extend((0..16u16).flat_map(|i| i.to_le_bytes()));
            bytes.extend(tail);
            let file = tempfile::Builder::new().suffix(".dng").tempfile().unwrap();
            std::fs::write(file.path(), bytes).unwrap();
            file
        }

        /// The photo's decoder places each strip's samples at the strip's rows, so
        /// strips that don't hold whole rows would be read onto other pixels here.
        #[test]
        fn strips_must_hold_their_own_rows() {
            let read = |rows, counts: &[u32]| {
                let file = linear_dng(rows, counts);
                let Located::Raw(raw) = locate(file.path()).unwrap() else {
                    panic!("the file's raw image is LinearRaw");
                };
                read(file.path(), raw, String::new(), Cancel::NEVER)
                    .unwrap()
                    .map(|scan| scan.samples)
            };
            let all: Vec<u16> = (0..16).collect();
            assert_eq!(read(None, &[32]), Some(all.clone()));
            assert_eq!(read(Some(2), &[16, 16]), Some(all.clone()));
            // A last strip cut short by the image's height.
            assert_eq!(read(Some(3), &[24, 8]), Some(all));
            // The same total in strips of other sizes than their rows.
            assert_eq!(read(Some(2), &[24, 8]), None);
            assert_eq!(read(Some(2), &[32]), None);
            assert_eq!(read(None, &[16, 16]), None);
            assert_eq!(read(Some(0), &[32]), None);
        }

        /// IFD0's SubIFDs are A and B, and A's is C: the RAW reader visits IFD0,
        /// A, C, B and decodes the photo from C.
        #[test]
        fn a_nested_raw_directory_comes_before_a_later_sibling() {
            let nested = [
                dir(1, RGB, 10, &[1, 3]),
                dir(1, RGB, 11, &[2]),
                dir(0, LINEAR, 12, &[]),
                dir(0, LINEAR, 13, &[]),
            ];
            assert_eq!(located(&nested), Some(12));
            // A mosaic nested there hides the sibling as well.
            let nested_mosaic = [
                dir(1, RGB, 10, &[1, 3]),
                dir(1, RGB, 11, &[2]),
                dir(0, MOSAIC, 12, &[]),
                dir(0, LINEAR, 13, &[]),
            ];
            assert_eq!(located(&nested_mosaic), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4 × 2 RGB16 TIFF SilverFast declares a linear negative. With `mosaic`
    /// it is a DNG whose IFD0 is that image, as a preview a TIFF reader opens,
    /// and whose SubIFD is a full-resolution CFA image: the photo's raw image.
    fn silverfast(mosaic: bool) -> tempfile::NamedTempFile {
        use tiff::encoder::{TiffEncoder, colortype};
        use tiff::tags::Tag;
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:Silverfast="LSI/" Silverfast:HDRScan="Yes" Silverfast:Gamma="1" Silverfast:GammaMakernotes="1" Silverfast:Negative="Yes"/></rdf:RDF></x:xmpmeta>"#;
        let file = tempfile::Builder::new().suffix(".tif").tempfile().unwrap();
        let mut tiff = TiffEncoder::new(std::fs::File::create(file.path()).unwrap()).unwrap();
        let mut image = tiff.new_image::<colortype::RGB16>(4, 2).unwrap();
        let encoder = image.encoder();
        encoder
            .write_tag(Tag::Software, "SilverFast 9.2.9")
            .unwrap();
        encoder
            .write_tag(Tag::Unknown(700), xmp.as_bytes())
            .unwrap();
        if mosaic {
            // SubIFDs, pointed at the directory appended below, and DNGVersion.
            encoder.write_tag(Tag::Unknown(330), 0u32).unwrap();
            encoder
                .write_tag(Tag::Unknown(50706), &[1u8, 4, 0, 0][..])
                .unwrap();
        }
        image.write_data(&[30_000u16; 4 * 2 * 3]).unwrap();
        drop(tiff);
        if mosaic {
            let mut bytes = std::fs::read(file.path()).unwrap();
            assert_eq!(&bytes[..4], b"II\x2a\0", "the encoder writes little-endian");
            let ifd0 = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
            let count = u16::from_le_bytes(bytes[ifd0..ifd0 + 2].try_into().unwrap()) as usize;
            let sub_ifds = (0..count)
                .map(|i| ifd0 + 2 + 12 * i)
                .find(|at| u16::from_le_bytes(bytes[*at..*at + 2].try_into().unwrap()) == 330)
                .expect("the SubIFDs entry");
            let sub_at = bytes.len() as u32 + bytes.len() as u32 % 2;
            bytes.resize(sub_at as usize, 0);
            bytes[sub_ifds + 8..sub_ifds + 12].copy_from_slice(&sub_at.to_le_bytes());
            // NewSubFileType 0 and PhotometricInterpretation CFA.
            bytes.extend(2u16.to_le_bytes());
            bytes.extend([254u16.to_le_bytes(), 4u16.to_le_bytes()].concat());
            bytes.extend([1u32.to_le_bytes(), 0u32.to_le_bytes()].concat());
            bytes.extend([262u16.to_le_bytes(), 3u16.to_le_bytes()].concat());
            bytes.extend([1u32.to_le_bytes(), 32803u32.to_le_bytes()].concat());
            bytes.extend(0u32.to_le_bytes());
            std::fs::write(file.path(), bytes).unwrap();
        }
        file
    }

    /// A DNG's photo decodes from its raw image. When that is a mosaic, IFD0's
    /// preview must not pass as the scanner's samples just because it reads as
    /// a 16-bit TIFF of the right size.
    #[test]
    fn a_mosaic_dngs_preview_is_not_read_as_scanner_samples() {
        let scan = silverfast(false);
        let read = read_contract(scan.path(), Cancel::NEVER).unwrap().unwrap();
        assert_eq!((read.width, read.height, read.channels), (4, 2, 3));
        assert_eq!(read.samples, [30_000; 24]);

        let dng = silverfast(true);
        assert!(matches!(
            dng::locate(dng.path()).unwrap(),
            dng::Located::NoLinearRaw
        ));
        assert!(read_contract(dng.path(), Cancel::NEVER).unwrap().is_none());
    }
}
