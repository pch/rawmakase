//! A film scan's infrared plane, read from the TIFF page its scanner software keeps
//! it on. Only SilverFast's HDRi convention is known: beside the RGB scan and a
//! reduced preview (`NewSubfileType` 1), one page of 16-bit single-sample
//! BlackIsZero samples the colour page's size, marked with `NewSubfileType`'s
//! transparency-mask bit (4). That bit alone doesn't mean infrared (TIFF uses it for
//! masks), nor does a fourth sample or any grey page; the file must also name
//! SilverFast as its `Software`. A fourth sample's infrared isn't read. A DNG is a
//! RAW, not read here: RAWmakase Scanner's marks its infrared page as its own
//! (the RAW decoders read it), which `raw::Raw::develop` attaches.
//!
//! Only a colour page of 16-bit integer RGB without HDR light, as SilverFast's HDRi
//! scans are, is given its plane ([`may_have`]): an HDR file's light renders without
//! one, so its removal would change the SDR rendition alone.
//!
//! The plane is optional: a file whose infrared can't be found or read opens as the
//! RGB photo it is, without one ([`Infrared::Unsupported`] says why).
use rawmakase_model::camera_data::InfraredPlane;
use std::path::Path;

/// The most pages followed along the file's chain before giving up.
const MAX_PAGES: usize = 16;
/// The longest `Software` read, in bytes.
const SOFTWARE_LIMIT: u64 = 1024;
/// `NewSubfileType`'s bits: a reduced image, and a transparency mask, which
/// SilverFast marks its infrared page with.
const REDUCED: u32 = 1;
const MASK: u32 = 4;
/// `PhotometricInterpretation` BlackIsZero.
const BLACK_IS_ZERO: u16 = 1;

/// What a file holds of an infrared plane.
#[derive(Debug)]
pub(super) enum Infrared {
    /// No plane, or a file from software whose convention isn't known.
    Absent,
    Available(InfraredPlane),
    /// A plane that should be there and can't be read, and why. Nothing shows the
    /// reason yet: the photo opens without a plane.
    Unsupported(#[allow(dead_code)] String),
}

/// Whether a photo whose colour decodes as `color`, with HDR light (or a gain map)
/// when `hdr`, may have an infrared plane: a SilverFast HDRi scan's colour is 16-bit
/// integer RGB of SDR light. An HDR file's master is rendered from its light, which
/// the plane can't heal, so such a file is read without one.
pub(super) fn may_have(color: image::ColorType, hdr: bool) -> bool {
    color == image::ColorType::Rgb16 && !hdr
}

/// The infrared plane of the TIFF at `path`, whose first page is `width` × `height`
/// before its orientation: SilverFast's page of it ([module docs](self)), read whole
/// within the size of the colour image.
pub(super) fn read(path: &Path, width: u32, height: u32) -> Infrared {
    match find(path, width, height) {
        Ok(Some(plane)) => Infrared::Available(plane),
        Ok(None) => Infrared::Absent,
        Err(why) => Infrared::Unsupported(why),
    }
}

/// Whether the TIFF at `path`, whose first page is `width` × `height` before its
/// orientation, has SilverFast's infrared page, judged by its pages' tags alone
/// without reading the page's samples: for a header's metadata
/// (`raster::metadata`), which says what [`read`] would find. A page whose tags fit
/// but whose samples don't read counts here, and opens without a plane.
pub(super) fn present(path: &Path, width: u32, height: u32) -> bool {
    matches!(locate(path, width, height), Ok(Some(_)))
}

fn find(path: &Path, width: u32, height: u32) -> Result<Option<InfraredPlane>, String> {
    let Some((mut tiff, index)) = locate(path, width, height)? else {
        return Ok(None);
    };
    tiff.seek_to_image(index)
        .map_err(|e| format!("the infrared page: {e}"))?;
    match tiff.read_image() {
        Ok(tiff::decoder::DecodingResult::U16(samples)) => {
            InfraredPlane::new(width, height, samples)
                .map(Some)
                .ok_or_else(|| "the infrared page's size".into())
        }
        Ok(_) => Err("the infrared page's samples".into()),
        Err(e) => Err(format!("the infrared page: {e}")),
    }
}

/// The limits an infrared page of `samples` samples is read in. The plane is read
/// whole: as large as the colour page's samples of one channel, which the decoder
/// has already allowed (150 MP at most).
fn limits(samples: usize) -> tiff::decoder::Limits {
    let mut limits = tiff::decoder::Limits::default();
    limits.ifd_value_size = 1 << 20;
    // A page's own tables (its strip offsets) are checked against it too, so a
    // small image still needs room for them.
    limits.decoding_buffer_size = (samples * 2).max(1 << 20);
    // A strip is read whole before it's decoded, and a page may be one strip, whose
    // compressed bytes are checked against this: room for the decoded plane, half
    // as much again for compression that grows incompressible samples (LZW by up to
    // 12 bits a byte), and never less than the decoder's own default (128 MiB). At
    // 150 MP, 451 MiB at most.
    let decoded = samples * 2;
    limits.intermediate_buffer_size = (decoded + decoded / 2 + (1 << 20)).max(128 << 20);
    limits
}

/// A TIFF opened within the limits its infrared page is read in, and the index of
/// that page.
type Located = (
    tiff::decoder::Decoder<std::io::BufReader<std::fs::File>>,
    usize,
);

/// The TIFF at `path`, opened within the limits its infrared page is read in, and
/// the index of SilverFast's infrared page ([module docs](self)) when it has one,
/// found by the pages' tags along a bounded page walk.
fn locate(path: &Path, width: u32, height: u32) -> Result<Option<Located>, String> {
    use std::io::{Read, Seek};
    use tiff::ColorType;
    use tiff::tags::{Tag, Type};
    let Ok(file) = std::fs::File::open(path) else {
        return Ok(None);
    };
    let mut file = std::io::BufReader::new(file);
    let mut magic = [0u8; 4];
    if file.read_exact(&mut magic).is_err()
        || ![*b"II*\0", *b"MM\0*", *b"II+\0", *b"MM\0+"].contains(&magic)
    {
        return Ok(None);
    }
    // The same handle, back at its start: the file isn't opened twice.
    if file.rewind().is_err() {
        return Ok(None);
    }
    let samples = (width as usize)
        .checked_mul(height as usize)
        .filter(|n| *n > 0 && *n <= 150_000_000)
        .ok_or("the colour page's size")?;
    let Ok(decoder) = tiff::decoder::Decoder::new(file) else {
        return Ok(None);
    };
    let mut tiff = decoder.with_limits(limits(samples));
    // SilverFast's own convention, by its name on the first page.
    let software = {
        let page = tiff.image_ifd();
        let within = page
            .find_entry(Tag::Software)
            .is_some_and(|e| e.field_type() == Type::ASCII && e.count() <= SOFTWARE_LIMIT);
        within
            .then(|| tiff.get_tag_ascii_string(Tag::Software).ok())
            .flatten()
    };
    if !software.is_some_and(|s| s.trim_start().starts_with("SilverFast")) {
        return Ok(None);
    }
    let mut found = None;
    for index in 1..MAX_PAGES {
        if !tiff.more_images() {
            break;
        }
        if tiff.next_image().is_err() {
            break;
        }
        let kind = tiff
            .find_tag_unsigned::<u32>(Tag::NewSubfileType)
            .ok()
            .flatten()
            .unwrap_or(0);
        if kind & REDUCED != 0 || kind & MASK == 0 {
            continue;
        }
        let photometric = tiff
            .find_tag_unsigned::<u16>(Tag::PhotometricInterpretation)
            .ok()
            .flatten();
        let fits = tiff.dimensions().ok() == Some((width, height))
            && matches!(tiff.colortype(), Ok(ColorType::Gray(16)))
            && photometric == Some(BLACK_IS_ZERO);
        if !fits {
            continue;
        }
        if found.is_some() {
            return Err("more than one infrared page".into());
        }
        found = Some(index);
    }
    Ok(found.map(|index| (tiff, index)))
}

/// `plane` turned as its colour page is by `orientation`, so its samples lie on the
/// decoded image's.
pub(super) fn oriented(
    plane: InfraredPlane,
    orientation: image::metadata::Orientation,
) -> Option<InfraredPlane> {
    if orientation == image::metadata::Orientation::NoTransforms {
        return Some(plane);
    }
    let buffer = image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(
        plane.width(),
        plane.height(),
        plane.samples().to_vec(),
    )?;
    let mut turned = image::DynamicImage::ImageLuma16(buffer);
    turned.apply_orientation(orientation);
    let (w, h) = (turned.width(), turned.height());
    InfraredPlane::new(w, h, turned.into_luma16().into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::open;
    use rawmakase_cancel::Cancel;
    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::Tag;

    const W: u32 = 6;
    const H: u32 = 4;
    const SILVERFAST: &str = "SilverFast 9.2.9 bd23353e01";

    /// The infrared page of a synthetic scan, as SilverFast's HDRi files have it
    /// unless a field says otherwise.
    #[derive(Clone, Copy)]
    struct Page {
        /// Its `NewSubfileType`, none when `None`.
        kind: Option<u32>,
        size: (u32, u32),
        samples: Samples,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Samples {
        Grey16,
        Grey8,
        Rgb16,
    }

    impl Default for Page {
        fn default() -> Self {
            Self {
                kind: Some(MASK),
                size: (W, H),
                samples: Samples::Grey16,
            }
        }
    }

    /// The colour page's samples: a different value in each pixel and channel.
    fn rgb() -> Vec<u16> {
        (0..W * H * 3).map(|i| 1000 + 97 * i as u16).collect()
    }

    /// The infrared samples: 60000 falling by one a pixel.
    fn infrared(n: u32) -> Vec<u16> {
        (0..n).map(|i| 60000 - i as u16).collect()
    }

    /// A scan written by `software`: the colour page, a reduced preview, and the
    /// infrared `page` when there is one.
    fn scan(software: &str, page: Option<Page>) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scan.tif");
        let mut tiff = TiffEncoder::new(std::fs::File::create(&path).unwrap()).unwrap();
        let mut colour = tiff.new_image::<colortype::RGB16>(W, H).unwrap();
        colour.encoder().write_tag(Tag::Software, software).unwrap();
        colour.write_data(&rgb()).unwrap();
        let mut preview = tiff.new_image::<colortype::RGB16>(W / 2, H / 2).unwrap();
        preview
            .encoder()
            .write_tag(Tag::NewSubfileType, REDUCED)
            .unwrap();
        preview
            .write_data(&vec![1000u16; (W * H * 3 / 4) as usize])
            .unwrap();
        if let Some(page) = page {
            let (w, h) = page.size;
            macro_rules! write {
                ($colortype:ty, $data:expr) => {{
                    let mut ir = tiff.new_image::<$colortype>(w, h).unwrap();
                    if let Some(kind) = page.kind {
                        ir.encoder().write_tag(Tag::NewSubfileType, kind).unwrap();
                    }
                    ir.write_data($data).unwrap();
                }};
            }
            match page.samples {
                Samples::Grey16 => write!(colortype::Gray16, &infrared(w * h)),
                Samples::Grey8 => write!(colortype::Gray8, &vec![200u8; (w * h) as usize]),
                Samples::Rgb16 => {
                    write!(colortype::RGB16, &vec![60000u16; (w * h * 3) as usize])
                }
            }
        }
        (dir, path)
    }

    /// SilverFast's marked page of the colour page's size is the photo's infrared
    /// plane: opened, the photo holds it sample for sample and says it has one.
    #[test]
    fn silverfasts_marked_page_is_the_photos_infrared_plane() {
        let (_dir, path) = scan(SILVERFAST, Some(Page::default()));
        let im = open(&path, Cancel::NEVER).unwrap();
        assert!(im.metadata.has_infrared);
        let plane = im.infrared.plane().expect("a plane");
        assert_eq!((plane.width(), plane.height()), (W, H));
        assert_eq!(plane.samples(), &infrared(W * H)[..]);
    }

    /// No other page is infrared: one of another size (never resampled), one that
    /// isn't 16-bit grey, one not marked as SilverFast marks it, or any page of a file
    /// another program wrote. The photo opens without a plane.
    #[test]
    fn no_other_page_is_infrared() {
        let pages = [
            (
                "another size",
                SILVERFAST,
                Page {
                    size: (W + 1, H),
                    ..Page::default()
                },
            ),
            (
                "half the size",
                SILVERFAST,
                Page {
                    size: (W / 2, H / 2),
                    ..Page::default()
                },
            ),
            (
                "8-bit grey",
                SILVERFAST,
                Page {
                    samples: Samples::Grey8,
                    ..Page::default()
                },
            ),
            (
                "16-bit RGB",
                SILVERFAST,
                Page {
                    samples: Samples::Rgb16,
                    ..Page::default()
                },
            ),
            (
                "unmarked",
                SILVERFAST,
                Page {
                    kind: None,
                    ..Page::default()
                },
            ),
            (
                "a page",
                SILVERFAST,
                Page {
                    kind: Some(0),
                    ..Page::default()
                },
            ),
            (
                "a reduced mask",
                SILVERFAST,
                Page {
                    kind: Some(REDUCED | MASK),
                    ..Page::default()
                },
            ),
            ("another program's", "Other Scanner 1.0", Page::default()),
        ];
        for (what, software, page) in pages {
            let (_dir, path) = scan(software, Some(page));
            let im = open(&path, Cancel::NEVER).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(!im.metadata.has_infrared, "{what}");
            assert!(im.infrared.plane().is_none(), "{what}");
        }
    }

    /// The colour is the same, sample for sample, with the infrared page and
    /// without it.
    #[test]
    fn the_colour_is_the_same_with_and_without_infrared() {
        let (_a, with) = scan(SILVERFAST, Some(Page::default()));
        let (_b, without) = scan(SILVERFAST, None);
        let with = open(&with, Cancel::NEVER).unwrap();
        let without = open(&without, Cancel::NEVER).unwrap();
        assert!(with.metadata.has_infrared && !without.metadata.has_infrared);
        assert_eq!(with.pixels.to_vec(), without.pixels.to_vec());
        assert_eq!(with.metadata.linear_scan, without.metadata.linear_scan);
    }

    #[test]
    fn a_turned_plane_turns_with_its_image() {
        let plane = InfraredPlane::new(2, 1, vec![1, 2]).unwrap();
        let turned = oriented(plane, image::metadata::Orientation::Rotate90).unwrap();
        assert_eq!((turned.width(), turned.height()), (1, 2));
        assert_eq!(turned.samples(), &[1, 2]);
    }

    /// A plane up to the largest colour page reads even when it is one uncompressed
    /// strip, which the decoder reads whole before decoding it. Such a file is too
    /// large to write in a test (300 MB at 150 MP), so the limits are checked.
    #[test]
    fn a_plane_kept_as_one_strip_is_read_within_its_limits() {
        for samples in [1, 64_000_000, 150_000_000] {
            let limits = limits(samples);
            let strip = samples as u64 * 2;
            assert!(limits.decoding_buffer_size as u64 >= strip, "{samples}");
            assert!(limits.intermediate_buffer_size as u64 >= strip, "{samples}");
        }
    }

    /// A plane SilverFast compressed, in one strip, reads sample for sample: LZW and
    /// Deflate grow samples that don't compress past the plane's decoded size, which
    /// the strip's compressed bytes are allowed beyond.
    #[test]
    fn a_compressed_plane_in_one_strip_reads_whole() {
        use tiff::encoder::Compression;
        let (w, h) = (1024u32, 1024u32);
        let mut state = 0x1234_5678u32;
        let samples: Vec<u16> = (0..w * h)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u16
            })
            .collect();
        for (name, compression) in [
            ("LZW", Compression::Lzw),
            ("Deflate", Compression::Deflate(Default::default())),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("scan.tif");
            let file = std::fs::File::create(&path).unwrap();
            let mut tiff = TiffEncoder::new(file)
                .unwrap()
                .with_compression(compression);
            let mut colour = tiff.new_image::<colortype::RGB16>(w, h).unwrap();
            colour
                .encoder()
                .write_tag(Tag::Software, SILVERFAST)
                .unwrap();
            colour
                .write_data(&vec![30000u16; (w * h * 3) as usize])
                .unwrap();
            let mut ir = tiff.new_image::<colortype::Gray16>(w, h).unwrap();
            ir.rows_per_strip(h).unwrap();
            ir.encoder().write_tag(Tag::NewSubfileType, MASK).unwrap();
            ir.write_data(&samples).unwrap();
            drop(tiff);
            let mut decoder =
                tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
            decoder.next_image().unwrap();
            let strips = decoder.get_tag_u64_vec(Tag::StripByteCounts).unwrap();
            assert_eq!(strips.len(), 1);
            assert!(strips[0] > u64::from(w * h * 2), "{name} didn't grow");
            let im = open(&path, Cancel::NEVER).unwrap();
            let plane = im.infrared.plane();
            let plane = plane.unwrap_or_else(|| panic!("{name}: no plane"));
            assert_eq!(plane.samples(), &samples[..], "{name}");
        }
    }

    /// A SilverFast-named file whose colour is floating-point HDR light has no plane,
    /// though it has a marked page: its HDR master is rendered from the light, which
    /// the plane can't heal, so the removal changes neither rendition.
    #[test]
    fn an_hdr_files_marked_page_is_not_its_plane() {
        use crate::photo::{LensProfiles, Opened, open_source};
        use rawmakase_model::model::recipe::Recipe;
        let (w, h) = (64u32, 48u32);
        let speck = |x: u32, y: u32| (x as i32 - 32).pow(2) + (y as i32 - 24).pow(2) <= 9;
        let holder = |x: u32, y: u32| x < 4 || y < 4 || x >= w - 4 || y >= h - 4;
        let mut rgb = Vec::new();
        let mut infrared = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let (v, ir) = match (holder(x, y), speck(x, y)) {
                    (true, _) => (0.01f32, 1000u16),
                    (false, true) => (0.02, 3000),
                    (false, false) => (2., 60000),
                };
                rgb.extend([v; 3]);
                infrared.push(ir);
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("float.tif");
        let mut tiff = TiffEncoder::new(std::fs::File::create(&path).unwrap()).unwrap();
        let mut colour = tiff.new_image::<colortype::RGB32Float>(w, h).unwrap();
        colour
            .encoder()
            .write_tag(Tag::Software, SILVERFAST)
            .unwrap();
        colour.write_data(&rgb).unwrap();
        let mut ir = tiff.new_image::<colortype::Gray16>(w, h).unwrap();
        ir.encoder().write_tag(Tag::NewSubfileType, MASK).unwrap();
        ir.write_data(&infrared).unwrap();
        drop(tiff);
        let Opened::Rendered(im) =
            open_source(&path, &LensProfiles::none(), Cancel::NEVER).unwrap()
        else {
            panic!("not a rendered file");
        };
        assert!(im.hdr().is_some(), "read without its HDR light");
        assert!(im.infrared.plane().is_none(), "an HDR file with a plane");
        assert!(!im.metadata.has_infrared);
        let off = Recipe::for_rendered(&im.metadata);
        let mut on = off.clone();
        on.infrared_dust.enabled = true;
        let render = |r: &Recipe| {
            rawmakase_engine::develop::render(&im, &r.checked().unwrap(), 0, Cancel::NEVER)
                .unwrap()
                .pixels
        };
        assert_eq!(render(&off), render(&on), "the SDR rendition healed alone");
    }
}
