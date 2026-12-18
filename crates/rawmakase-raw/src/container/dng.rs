//! Adobe DNG (DNG Specification 1.7): the raw image directory, its tiles or
//! strips and their compression, the CFA layout, levels and linearization, the
//! active area and default crop, the color tags, and the data opcodes of
//! OpcodeList1 and 2 (`opcodes`). The raw image is a CFA mosaic of one sample
//! per pixel, or linear raw (demosaiced camera RGB, as phones' computational
//! DNGs, Adobe DNG Converter's linear DNGs and Lightroom's HDR and panorama
//! merges store it) of three, interleaved.
use super::tiff::{Ifd, NAME_MAX, TEXT_MAX, TiffFile};
use crate::codec::{bits::Msb, dct, jxl, ljpeg};
use crate::error::{Error, Result, corrupt};
use crate::info::{Cfa, RawInfo, UNSET};
use crate::io::{Bytes, Order};
use crate::sensor::{Sensor, SensorData};
use crate::variant::{Plan, Variant};
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

mod opcodes;
use opcodes::Opcode;

/// Where a DNG's raw image is and how it is coded.
#[derive(Clone, Debug, Default)]
pub(crate) struct DngPlan {
    /// The levels: BlackLevelRepeatDim (rows, columns), BlackLevel (per
    /// row, column and sample of the pattern), BlackLevelDeltaH and DeltaV
    /// (per column and row of the active area), and WhiteLevel (per sample;
    /// empty when the file has none).
    pub black_dim: Option<[u32; 2]>,
    pub black: Vec<f64>,
    pub black_delta_h: Vec<f64>,
    pub black_delta_v: Vec<f64>,
    pub white: Vec<u32>,
    /// Samples per pixel: 1 for a CFA, 3 for linear raw.
    pub samples: u32,
    pub width: u32,
    pub height: u32,
    pub bps: u32,
    pub compression: u32,
    /// SampleFormat: 1 unsigned integers, 3 floating point.
    pub sample_format: u32,
    /// Predictor: 1 none, 2 horizontal differences, 3, 34894 and 34895
    /// Adobe's floating-point predictor (differences of a pixel's bytes 1, 2
    /// or 4 pixels apart; [`unpredict_float`]).
    pub predictor: u32,
    /// Tile (or strip) size; strips are tiles as wide as the image.
    pub tile: [u32; 2],
    /// Each tile's (offset, length).
    pub tiles: Tiles,
    pub little: bool,
    /// LinearizationTable: stored value to linear value.
    pub curve: Vec<u16>,
    /// OpcodeList1 and OpcodeList2's opcodes applied here.
    pub opcodes: [Vec<Opcode>; 2],
    /// The image's transparency mask (DNG 1.4's TransparencyMask), when it
    /// has one this reader can read: one sample a pixel, the image's size.
    pub mask: Option<Box<DngPlan>>,
    /// A film scan's infrared page ([`infrared_page`]), when the file has one
    /// this reader can read: one 16-bit sample a pixel, the image's size.
    pub infrared: Option<Box<DngPlan>>,
    /// Whether a strip or tile holding fewer samples than its rows of the
    /// image is an error (an infrared page's, where 0 is a value), not zeros
    /// (a raw image's, which still opens).
    pub whole: bool,
}

/// Where a DNG keeps DNGPrivateData (50740) and any out-of-line maker-note
/// look values beyond the TIFF directories' short values, for partial header
/// reads.
///
/// Only requests `DNGPrivateData` for makes whose embedded private records
/// [`open`] actually inspects (Pentax/Ricoh, Nikon, Fujifilm), so other DNGs
/// with large private payloads (such as Lumia 950 XL's 1.8 MiB record) still
/// read in pieces.
pub(crate) fn header_parts(bytes: &[u8], t: &TiffFile) -> Vec<(u64, u64)> {
    let mut parts = Vec::new();
    let Some(ifd0) = t.ifds.first() else {
        return parts;
    };
    let Some(entry) = ifd0.entries.get(&50740) else {
        return parts;
    };
    let raw_make = t.text_upto(ifd0, 271, NAME_MAX).unwrap_or_default();
    let make = crate::names::make(&raw_make);
    if !matches!(make.as_str(), "Pentax" | "Ricoh" | "Nikon" | "Fujifilm") {
        return parts;
    }
    if let Some(range) = t.entry_range(entry) {
        parts.push(range);
    }
    parts.extend(crate::vendor::pentax::dng_header_parts(t));
    if let Some(at) = t.offset_of(entry) {
        parts.extend(crate::vendor::nikon::dng_header_parts(
            bytes,
            t.base.saturating_add(at),
        ));
    }
    parts
}

/// Reads a DNG's header facts. `t` is the parsed TIFF.
pub(crate) fn open(bytes: &[u8], t: TiffFile) -> Result<RawInfo> {
    let ifd0 = &t.ifds[0];
    let version = t
        .bytes_of(ifd0, 50706)
        .filter(|v| v.len() >= 4)
        .map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
        .ok_or(Error::NotRaw)?;
    // The raw image: the full-resolution directory (NewSubFileType 0) whose
    // photometric interpretation is a CFA or linear raw.
    let raw = (0..t.ifds.len())
        .find(|&i| {
            let ifd = &t.ifds[i];
            let full = t.int(ifd, 254).unwrap_or(0) & 1 == 0;
            let photometric = t.int(ifd, 262);
            full && matches!(photometric, Some(32803) | Some(34892))
        })
        .ok_or_else(|| Error::Unsupported("DNG without a raw image".into()))?;
    let ifd = &t.ifds[raw];
    let photometric = t.int(ifd, 262).unwrap_or(0);
    let samples = t.int(ifd, 277).unwrap_or(1);
    // Linear raw develops as camera RGB: three samples, interleaved
    // (PlanarConfiguration 1). One sample is a monochrome sensor's (or a
    // film scanner's), which develops as grey.
    let linear = photometric == 34892;
    match (linear, samples) {
        (_, 1) => {}
        (true, 3) if t.int(ifd, 284).unwrap_or(1) == 1 => {}
        (true, 3) => return Err(Error::Unsupported("DNG linear raw in planes".into())),
        (true, n) => {
            return Err(Error::Unsupported(format!("DNG linear raw of {n} samples")));
        }
        (false, n) => return Err(Error::Unsupported(format!("DNG CFA of {n} samples"))),
    }
    let width = t.int(ifd, 256).ok_or_else(|| corrupt("DNG width"))?;
    let height = t.int(ifd, 257).ok_or_else(|| corrupt("DNG height"))?;
    crate::io::samples(width, height, samples)?;
    let bps = t.int(ifd, 258).unwrap_or(1);
    let compression = t.int(ifd, 259).unwrap_or(1);
    let sample_format = t.int(ifd, 339).unwrap_or(1);
    let predictor = t.int(ifd, 317).unwrap_or(1);
    // RowInterleaveFactor and ColumnInterleaveFactor (DNG 1.7) store rows or
    // columns apart, which no reader here undoes.
    if [50975, 52547]
        .iter()
        .any(|&tag| t.int(ifd, tag).unwrap_or(1) > 1)
    {
        return Err(Error::Unsupported(
            "DNG of interleaved rows or columns".into(),
        ));
    }
    let (tile, tiles) = layout(&t, ifd, width, height, samples)?;
    let variant = match (compression, sample_format) {
        (1, 1) => Variant::DngUncompressed,
        (7, 1) => Variant::DngLosslessJpeg,
        (8, _) => Variant::DngDeflate,
        (LOSSY_JPEG, 1) => Variant::DngLossyJpeg,
        (1, 3) => Variant::DngUncompressedFloat,
        (9, _) => Variant::DngVc5,
        (JPEG_XL, 1 | 3) => Variant::DngJpegXl,
        _ => return Err(Error::Unsupported(format!("DNG compression {compression}"))),
    };
    let cfa = if linear { None } else { Some(cfa(&t, ifd)?) };
    // A table maps 16-bit stored values: 65536 entries at most.
    let curve = t
        .ints(ifd, 50712, 1 << 16)
        .map(|c| c.into_iter().map(|v| v.min(65535) as u16).collect())
        .unwrap_or_default();
    // Active area: top, left, bottom, right.
    let active = t
        .ints(ifd, 50829, 4)
        .filter(|a| a.len() == 4 && a[2] > a[0] && a[3] > a[1] && a[2] <= height && a[3] <= width)
        .unwrap_or_else(|| vec![0, 0, height, width]);
    let (top, left) = (active[0], active[1]);
    let mut info = crate::info::base(variant);
    info.dng_version = version;
    info.raw_width = width;
    info.raw_height = height;
    info.margins = [left, top];
    info.width = active[3] - left;
    info.height = active[2] - top;
    // CFAPattern starts at the active area's corner, the visible area's.
    info.cfa = cfa;
    info.monochrome = linear && samples == 1;
    let origin = t.reals(ifd, 50719, 2).filter(|v| v.len() == 2);
    let size = t.reals(ifd, 50720, 2).filter(|v| v.len() == 2);
    // The default crop in sensor coordinates, starting on even rows and
    // columns (keeping its far edges); a crop of the whole image, from the
    // sensor's corner, or outside the sensor data, is none.
    let inside = |v: f64, max: u32| (v >= 0. && v <= f64::from(max)).then_some(v as u32);
    let crop = origin.zip(size).and_then(|(o, s)| {
        Some([
            left.checked_add(inside(o[0], width)?)?,
            top.checked_add(inside(o[1], height)?)?,
            inside(s[0], width)?,
            inside(s[1], height)?,
        ])
    });
    info.frame = match crop {
        Some([mut x, mut y, mut w, mut h]) => {
            if x % 2 == 1 {
                x += 1;
                w = w.saturating_sub(1);
            }
            if y % 2 == 1 {
                y += 1;
                h = h.saturating_sub(1);
            }
            if [x, y] == [0, 0] {
                [UNSET, UNSET, 0, 0]
            } else {
                [x, y, w, h]
            }
        }
        None => [UNSET, UNSET, 0, 0],
    };
    // The aspect-ratio crop: DefaultUserCrop (top, left, bottom, right in
    // fractions of the default crop, else of the visible area), its edges on
    // the even rows and columns inside it.
    let base = if info.frame[0] == UNSET {
        [left, top, info.width, info.height]
    } else {
        info.frame
    };
    if let Some(c) = t.reals(ifd, 51125, 4).filter(|c| {
        c.len() == 4
            && c.iter().all(|v| (0. ..=1.).contains(v))
            && c[2] > c[0]
            && c[3] > c[1]
            && c[..] != [0., 0., 1., 1.]
    }) {
        let at = |start: u32, size: u32, f: f64| f64::from(start) + f * f64::from(size);
        let up = |v: f64| (v.ceil() as u32).next_multiple_of(2);
        let down = |v: f64| v.floor() as u32 & !1;
        let (x0, x1) = (
            up(at(base[0], base[2], c[1])),
            down(at(base[0], base[2], c[3])),
        );
        let (y0, y1) = (
            up(at(base[1], base[3], c[0])),
            down(at(base[1], base[3], c[2])),
        );
        if x1 > x0 && y1 > y0 {
            info.aspect = [x0, y0, x1 - x0, y1 - y0];
        }
    }
    let ifd0 = &t.ifds[0];
    info.make = t.text_upto(ifd0, 271, NAME_MAX).unwrap_or_default();
    info.model = t.text_upto(ifd0, 272, NAME_MAX).unwrap_or_default();
    let unique = t
        .text_upto(ifd0, 50708, TEXT_MAX)
        .filter(|u| !u.trim().is_empty());
    // Apple's DNGs name the camera module (UniqueCameraModel), not the phone.
    if info.make.trim() == "Apple"
        && let Some(unique) = &unique
    {
        info.model = unique.clone();
    }
    // Without Make and Model (Blackmagic's and Parrot's DNGs), the camera is
    // UniqueCameraModel's: the maker's name, then the model.
    if info.make.trim().is_empty()
        && info.model.trim().is_empty()
        && let Some(unique) = &unique
    {
        let unique = unique.trim();
        let (make, model) = unique.split_once(' ').unwrap_or(("", unique));
        info.make = make.to_string();
        info.model = model.trim().to_string();
    }
    info.flip = crate::geometry::flip(t.int(ifd0, 274).unwrap_or(1));
    if let Some(neutral) = t.reals(ifd0, 50728, 3).filter(|n| n.len() == 3) {
        for (mul, n) in info.cam_mul.iter_mut().zip(&neutral) {
            // In single precision, the neutral first: RAWmakase's white
            // balance to the last bit (our measurement on 130 DNGs).
            if *n > 0. {
                *mul = 1. / (*n as f32);
            }
        }
        info.cam_mul[3] = info.cam_mul[1];
    }
    let matrix = |tag| {
        t.reals(ifd0, tag, 9)
            .filter(|m| m.len() == 9 && m.iter().all(|v| v.is_finite()))
    };
    // Or AsShotWhiteXY: the white's camera neutral through the calibrations
    // at its color temperature (`as_shot_neutral`).
    if !t.ifds[0].has(50728)
        && let Some(xy) = t
            .reals(ifd0, 50729, 2)
            .filter(|v| v.len() == 2 && v.iter().all(|v| v.is_finite() && *v > 0.))
    {
        let xy = [xy[0], xy[1]];
        info.as_shot_xy = Some(xy);
        let calibration = Calibration {
            matrices: [matrix(50721), matrix(50722)],
            cameras: [matrix(50723), matrix(50724)],
            analog: t.reals(ifd0, 50727, 3).filter(|a| a.len() == 3),
            illuminants: [t.int(ifd0, 50778), t.int(ifd0, 50779)],
        };
        if let Some(neutral) = calibration.as_shot_neutral(xy) {
            for (mul, n) in info.cam_mul.iter_mut().zip(neutral) {
                *mul = 1. / (n as f32);
            }
            info.cam_mul[3] = info.cam_mul[1];
        }
    }
    let (matrices, illuminants) = (
        [matrix(50721), matrix(50722)],
        [t.int(ifd0, 50778), t.int(ifd0, 50779)],
    );
    info.file_matrix_source = if tungsten_only(&matrices, illuminants) {
        crate::info::MatrixSource::FileTungstenOnly
    } else {
        crate::info::MatrixSource::File
    };
    info.file_matrix = d65_matrix(matrices, illuminants);
    // Linear raw's samples carry AnalogBalance, gains its writer applied
    // (Adobe DNG Converter's for cameras that white balance small RAWs,
    // Apple's): XYZ to the samples is AnalogBalance × ColorMatrix, and
    // AsShotNeutral is of the samples with them. (A mosaic's is left as it
    // was: `docs/camera-parity.md`.)
    if linear
        && let Some(ab) = t
            .reals(ifd0, 50727, 3)
            .filter(|a| a.len() == 3 && a.iter().all(|v| v.is_finite() && *v > 0.))
    {
        info.analog_balance = std::array::from_fn(|c| (ab[c] / ab[1]) as f32);
    }
    super::tiff_exif::read(&t, &mut info);
    if let Some(notes) = crate::vendor::pentax::dng_notes(&t) {
        info.lens_id = notes.lens_id;
        info.camera_look = notes.image_tone;
        // The note's ISO code only without an EXIF ISO speed, as for PEFs.
        if let Some(iso) = notes.iso.filter(|_| info.iso <= 0.) {
            info.iso = iso;
        }
    } else if let Some(entry) = ifd0.entries.get(&50740)
        && let Some(at) = t.offset_of(entry)
    {
        // Nikon's maker note, in Adobe's record of DNGPrivateData.
        let private = t.bytes_of(ifd0, 50740).unwrap_or_default();
        let model = crate::names::model("Nikon", &info.make, &info.model);
        if let Some(notes) = crate::vendor::nikon::read_dng(bytes, at, &model) {
            info.lens_id = notes.lens_id;
            info.lens_info = notes.lens_info;
            info.camera_look = notes.picture_control;
        }
        // Fujifilm's: the maker note's dynamic range and film simulation, and
        // the RAF header's exposure bias Adobe DNG Converter keeps.
        use crate::vendor::fujifilm as fuji;
        if let Some(makn) = adobe_record(private, *b"MakN").and_then(|n| n.get(6..)) {
            if let Some(dr) = fuji::dynamic_range(makn) {
                info.fuji_dynamic_range = dr;
            }
            if info.camera_look.is_none() {
                info.camera_look = fuji::film_simulation(makn);
            }
        }
        if let Some(shift) = adobe_record(private, *b"RAF ")
            .and_then(fuji::dng_directory)
            .and_then(|dir| fuji::exposure_shift(&fuji::Records::parse(dir)))
        {
            info.fuji_exposure_shift = shift;
        }
    }
    info.previews = t.previews();
    // Google's HDR+ (Pixel phones, and Google Camera ports on other phones)
    // embeds a bare JFIF preview: no EXIF, no ICC profile, no
    // PreviewColorSpace. Fitted to Pixel 4 XL, 7 Pro and 8 Pro photos as sRGB
    // and as Display P3, sRGB matched the render better on each.
    if t.text_upto(ifd0, 305, NAME_MAX)
        .is_some_and(|s| s.starts_with("HDR+ "))
    {
        info.preview_space = Some(crate::PreviewSpace::Srgb);
    }
    // A preview that is not baseline JPEG: uncompressed, or a lossless
    // JPEG thumbnail with data (Yuneec's; Kandao's have none).
    info.uncompressed_preview = t.has_uncompressed_thumbnail()
        || t.ifds.iter().any(|d| {
            t.int(d, 254).unwrap_or(0) & 1 == 1
                && t.int(d, 259) == Some(7)
                && matches!(t.int(d, 262), Some(2 | 6))
                && t.pieces(d, 279).is_some_and(|c| c.iter().any(|&n| n > 0))
        });
    let black_dim = t
        .ints(ifd, 50713, 2)
        .filter(|d| d.len() == 2 && (1..=16).contains(&d[0]) && (1..=16).contains(&d[1]))
        .map(|d| [d[0], d[1]]);
    // Levels that are not numbers are none. BlackLevel has a value per
    // sample of its repeat pattern (16 × 16 at most here, up to four
    // samples), the deltas one per column and per row.
    let reals = |tag, max| -> Vec<f64> {
        t.reals(ifd, tag, max)
            .unwrap_or_default()
            .into_iter()
            .map(|v| if v.is_finite() { v } else { 0. })
            .collect()
    };
    let black = reals(50714, 16 * 16 * 4);
    let black_delta_h = reals(50715, width as usize);
    let black_delta_v = reals(50716, height as usize);
    let white = t.ints(ifd, 50717, samples as usize).unwrap_or_default();
    info.plan = Plan::Dng(DngPlan {
        black_dim,
        black,
        black_delta_h,
        black_delta_v,
        white,
        samples,
        width,
        height,
        bps,
        compression,
        sample_format,
        predictor,
        tile,
        tiles,
        little: t.little(),
        curve,
        opcodes: [list(&t, ifd, 51008), list(&t, ifd, 51009)],
        mask: mask(&t, width, height).map(Box::new),
        infrared: (raw == 0 && linear && samples == 3 && bps == 16 && sample_format == 1)
            .then(|| infrared_page(&t, width, height))
            .flatten()
            .map(Box::new),
        whole: false,
    });
    Ok(info)
}

/// The `Software` RAWmakase Scanner gives the directories of the scans it
/// writes.
const SCANNER: &str = "RAWmakase Scanner";
/// The `ImageDescription` of a scan's infrared page.
const INFRARED: &str = "Infrared";
/// The `NewSubFileType` of a scan's infrared page: a private value. Bit 2 (4),
/// which SilverFast's HDRi TIFFs mark theirs with, is a transparency mask's in
/// a DNG, which other readers would lay over the image.
const INFRARED_PAGE: u32 = 0x8000_0000;
/// The samples a tile of the infrared page may hold whatever the image's
/// size: a small scan's tiles may be padded past it.
const INFRARED_TILE_MIN: u64 = 1 << 20;

/// The plan of the infrared page of a film scan RAWmakase Scanner wrote, over
/// a `width` × `height` raw image of 16-bit linear RGB in the file's first
/// directory: the one directory whose `NewSubFileType` is [`INFRARED_PAGE`],
/// whose `ImageDescription` is "Infrared" and whose `Software`, as the first
/// directory's, is "RAWmakase Scanner". It holds one 16-bit unsigned sample a
/// pixel, BlackIsZero, at the image's size, uncompressed or Deflate. Nothing
/// else is infrared: not a transparency mask, a grey page or a fourth sample,
/// nor a page any other program wrote. `None` when there is none, more than
/// one, or one that doesn't fit: the image then opens as it always has.
fn infrared_page(t: &TiffFile, width: u32, height: u32) -> Option<DngPlan> {
    let scanner = |ifd: &Ifd| t.text_upto(ifd, 305, NAME_MAX).as_deref() == Some(SCANNER);
    if !scanner(t.ifds.first()?) {
        return None;
    }
    let mut pages = t.ifds.iter().filter(|ifd| {
        !ifd.nested
            && t.int(ifd, 254) == Some(INFRARED_PAGE)
            && t.text_upto(ifd, 270, NAME_MAX).as_deref() == Some(INFRARED)
            && scanner(ifd)
    });
    let ifd = pages.next()?;
    if pages.next().is_some() {
        return None;
    }
    let fits = t.int(ifd, 262) == Some(1)
        && t.int(ifd, 256) == Some(width)
        && t.int(ifd, 257) == Some(height)
        && t.int(ifd, 277).unwrap_or(1) == 1
        && t.int(ifd, 258) == Some(16)
        && t.int(ifd, 339).unwrap_or(1) == 1
        // Rows or columns stored apart, as `open` refuses in the raw image.
        && [50975, 52547]
            .iter()
            .all(|&tag| t.int(ifd, tag).unwrap_or(1) == 1)
        // Uncompressed, or Deflate with no prediction or horizontal
        // differences, which `int_tile` undoes for Deflate alone.
        && matches!(
            (t.int(ifd, 259).unwrap_or(1), t.int(ifd, 317).unwrap_or(1)),
            (1, 1) | (8, 1 | 2)
        );
    if !fits {
        return None;
    }
    let (tile, tiles) = layout(t, ifd, width, height, 1).ok()?;
    // A tile is decoded whole, whatever the recipe: one far larger than the
    // image it tiles (`layout` allows any up to the size limit) would cost a
    // small file gigabytes.
    let image = u64::from(width) * u64::from(height);
    if u64::from(tile[0]) * u64::from(tile[1]) > image.max(INFRARED_TILE_MIN) {
        return None;
    }
    Some(DngPlan {
        samples: 1,
        width,
        height,
        bps: 16,
        compression: t.int(ifd, 259).unwrap_or(1),
        sample_format: 1,
        predictor: t.int(ifd, 317).unwrap_or(1),
        tile,
        tiles,
        little: t.little(),
        whole: true,
        ..DngPlan::default()
    })
}

/// The samples of the scan's infrared page, row by row at the stored size, 0
/// for no infrared through the film; `None` when the DNG has none (see
/// [`infrared_page`]). A page whose strips or tiles hold less than their rows
/// is an error: the zeros that would fill them in are dust to the removal.
pub(crate) fn infrared(
    plan: &DngPlan,
    bytes: &[u8],
    cancel: Cancel<'_>,
) -> Result<Option<Vec<u16>>> {
    let Some(page) = &plan.infrared else {
        return Ok(None);
    };
    // `infrared_page` takes only integer pages.
    match read_tiles(page, bytes, cancel)? {
        Stored::Int(values) => Ok(Some(values)),
        Stored::Float(_) => Ok(None),
    }
}

/// The plan of the transparency mask over a `width` × `height` raw image:
/// the directory of NewSubFileType bit 2 (transparency) and
/// PhotometricInterpretation 4, of one 8- or 16-bit integer sample a pixel at
/// the image's size (DNG 1.4), stored in a way the image's decoders read.
/// Lightroom writes one for a panorama whose stitched area leaves empty
/// corners. `None` when there is none, or one this reader can't use: the
/// image then opens as it always has.
fn mask(t: &TiffFile, width: u32, height: u32) -> Option<DngPlan> {
    // The first that fits: a preview's mask (NewSubFileType 5) may come
    // before the raw image's.
    let ifd = t.ifds.iter().find(|ifd| {
        t.int(ifd, 254).unwrap_or(0) & 5 == 4
            && t.int(ifd, 262) == Some(4)
            && t.int(ifd, 256) == Some(width)
            && t.int(ifd, 257) == Some(height)
            && t.int(ifd, 277).unwrap_or(1) == 1
            && matches!(t.int(ifd, 258).unwrap_or(1), 8 | 16)
            && t.int(ifd, 339).unwrap_or(1) == 1
            // No prediction, or horizontal differences: what `read_tiles`
            // undoes for integers.
            && matches!(t.int(ifd, 317).unwrap_or(1), 1 | 2)
            && matches!(t.int(ifd, 259).unwrap_or(1), 1 | 7 | 8 | JPEG_XL)
    })?;
    let bps = t.int(ifd, 258).unwrap_or(1);
    let compression = t.int(ifd, 259).unwrap_or(1);
    let (tile, tiles) = layout(t, ifd, width, height, 1).ok()?;
    Some(DngPlan {
        samples: 1,
        width,
        height,
        bps,
        compression,
        sample_format: 1,
        predictor: t.int(ifd, 317).unwrap_or(1),
        tile,
        tiles,
        little: t.little(),
        ..DngPlan::default()
    })
}

/// How much of each stored pixel the image covers, 0 (none: transparent) to
/// 255 (all), row by row at the stored size, from the DNG's transparency
/// mask; `None` when it has none (see [`mask`]).
pub(crate) fn transparency(
    plan: &DngPlan,
    bytes: &[u8],
    cancel: Cancel<'_>,
) -> Result<Option<Vec<u8>>> {
    let Some(mask) = &plan.mask else {
        return Ok(None);
    };
    // `mask` takes only integer masks.
    let Stored::Int(values) = read_tiles(mask, bytes, cancel)? else {
        return Ok(None);
    };
    let top = f32::from(((1u32 << mask.bps) - 1) as u16);
    Ok(Some(
        values
            .into_iter()
            .map(|v| (f32::from(v) / top * 255.).round() as u8)
            .collect(),
    ))
}

/// The data of record `name` in Adobe's DNGPrivateData ("Adobe\0", then
/// records of a four-byte name, a big-endian length and the data; DNG
/// Specification 1.7, DNGPrivateData, and our own reading of Adobe DNG
/// Converter's DNGs).
fn adobe_record(private: &[u8], name: [u8; 4]) -> Option<&[u8]> {
    let mut rest = private.strip_prefix(b"Adobe\0")?;
    while rest.len() >= 8 {
        let len = u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]) as usize;
        let data = rest.get(8..8usize.checked_add(len)?)?;
        if rest[..4] == name {
            return Some(data);
        }
        rest = &rest[8 + len..];
    }
    None
}

/// The color temperature of an Exif LightSource code a calibration names
/// (Exif 2.3's illuminants: CIE standard illuminants A, B, C, D50–D75 and ISO
/// studio tungsten at their correlated temperatures, the others at the
/// middle of their ranges); `None` for unknown and other light.
fn illuminant_temperature(code: u32) -> Option<f64> {
    Some(match code {
        17 => 2856.,
        3 => 2850.,
        16 => 2940.,
        24 => 3200.,
        15 => 3450.,
        2 | 14 => 4150.,
        18 => 4874.,
        13 => 5000.,
        23 => 5003.,
        1 | 4 | 9 => 5500.,
        20 => 5503.,
        12 => 6430.,
        10 => 6500.,
        21 => 6504.,
        19 => 6774.,
        11 => 7500.,
        22 => 7504.,
        _ => return None,
    })
}

/// The weight of the first of two calibrations of `illuminants` at a white of
/// `temperature`, as the DNG Specification's "Mapping Camera Color Space to
/// CIE XYZ Space" interpolates them: by inverse color temperature between
/// them, the nearer one's beyond them; the first with an illuminant of
/// unknown temperature.
fn calibration_weight(illuminants: [Option<u32>; 2], temperature: f64) -> f64 {
    let temps = illuminants.map(|i| i.and_then(illuminant_temperature));
    let (Some(t1), Some(t2)) = (temps[0], temps[1]) else {
        return 1.;
    };
    if t1 == t2 {
        return 1.;
    }
    ((1. / temperature - 1. / t2) / (1. / t1 - 1. / t2)).clamp(0., 1.)
}

/// Two calibrations' values mixed with `g` of the first; one alone is itself.
fn mix(values: &[Option<Vec<f64>>; 2], g: f64) -> Option<Vec<f64>> {
    match values {
        [Some(a), Some(b)] => Some(a.iter().zip(b).map(|(a, b)| g * a + (1. - g) * b).collect()),
        [a, b] => a.clone().or_else(|| b.clone()),
    }
}

/// Whether the only color matrix is of a tungsten calibration (Standard
/// Light A, tungsten, ISO studio tungsten): the D65 matrix is then that one,
/// its color hardly a daylight photo's.
fn tungsten_only(matrices: &[Option<Vec<f64>>; 2], illuminants: [Option<u32>; 2]) -> bool {
    let only = match matrices {
        [Some(_), None] => illuminants[0],
        [None, Some(_)] => illuminants[1],
        _ => return false,
    };
    matches!(only, Some(3 | 17 | 24))
}

/// The XYZ-to-camera matrix at D65 from ColorMatrix1 and 2 (rows of three)
/// and their CalibrationIlluminants (`calibration_weight`): the D65
/// calibration's when there is one (most files).
fn d65_matrix(
    matrices: [Option<Vec<f64>>; 2],
    illuminants: [Option<u32>; 2],
) -> Option<[[f32; 3]; 3]> {
    let m = mix(&matrices, calibration_weight(illuminants, 6504.))?;
    Some(std::array::from_fn(|r| {
        std::array::from_fn(|c| m[r * 3 + c] as f32)
    }))
}

/// A DNG's color calibration: ColorMatrix1 and 2, CameraCalibration1 and 2,
/// AnalogBalance and the CalibrationIlluminants.
struct Calibration {
    matrices: [Option<Vec<f64>>; 2],
    cameras: [Option<Vec<f64>>; 2],
    analog: Option<Vec<f64>>,
    illuminants: [Option<u32>; 2],
}

impl Calibration {
    /// The camera neutral of the white of chromaticity `xy` (DNG
    /// Specification, "Mapping Camera Color Space to CIE XYZ Space"):
    /// AnalogBalance × CameraCalibration × ColorMatrix, both interpolated at
    /// the white's correlated color temperature, times its XYZ.
    fn as_shot_neutral(&self, [x, y]: [f64; 2]) -> Option<[f64; 3]> {
        let g = calibration_weight(self.illuminants, crate::color::temperature([x, y])?);
        let cm = mix(&self.matrices, g)?;
        let identity = vec![1., 0., 0., 0., 1., 0., 0., 0., 1.];
        let cc = mix(&self.cameras, g).unwrap_or(identity);
        let ab = self.analog.clone().unwrap_or(vec![1.; 3]);
        let xyz = [x / y, 1., (1. - x - y) / y];
        let camera: [f64; 3] =
            std::array::from_fn(|r| (0..3).map(|k| cm[r * 3 + k] * xyz[k]).sum());
        let neutral: [f64; 3] =
            std::array::from_fn(|r| ab[r] * (0..3).map(|k| cc[r * 3 + k] * camera[k]).sum::<f64>());
        neutral
            .iter()
            .all(|n| n.is_finite() && *n > 0.)
            .then_some(neutral)
    }
}

/// The opcodes of OpcodeList1 (`tag` 51008) or 2 (51009) applied to the
/// sensor data. OpcodeList2's FixVignetteRadial is not: development reads
/// it as the file's lens correction (rawmakase-model's DNG reader), with
/// OpcodeList3's warps.
fn list(t: &TiffFile, ifd: &Ifd, tag: u16) -> Vec<Opcode> {
    let ops = t
        .bytes_of(ifd, tag)
        .and_then(opcodes::parse)
        .unwrap_or_default();
    ops.into_iter()
        .filter(|op| tag != 51009 || !matches!(op, Opcode::FixVignetteRadial { .. }))
        .collect()
}

/// Each tile's (offset, length) in the file.
type Tiles = Vec<(u64, u64)>;

/// The tile size and every tile's offset and length; strips as tiles.
fn layout(
    t: &TiffFile,
    ifd: &Ifd,
    width: u32,
    height: u32,
    samples: u32,
) -> Result<([u32; 2], Tiles)> {
    let base = t.base;
    if let (Some(tw), Some(th)) = (t.int(ifd, 322), t.int(ifd, 323)) {
        let offsets = t
            .pieces(ifd, 324)
            .ok_or_else(|| corrupt("DNG tile offsets"))?;
        let counts = t
            .pieces(ifd, 325)
            .ok_or_else(|| corrupt("DNG tile counts"))?;
        // A tile is at most the image's size limit (and is decoded whole).
        crate::io::samples(tw, th, samples)?;
        if offsets.len() != counts.len() {
            return Err(corrupt("DNG tiles"));
        }
        let across = width.div_ceil(tw) as usize;
        let down = height.div_ceil(th) as usize;
        if offsets.len() < across * down {
            return Err(corrupt("DNG tile count"));
        }
        let tiles = offsets
            .iter()
            .zip(&counts)
            .map(|(&o, &c)| (base + u64::from(o), u64::from(c)))
            .collect();
        return Ok(([tw, th], tiles));
    }
    let offsets = t
        .pieces(ifd, 273)
        .ok_or_else(|| corrupt("DNG strip offsets"))?;
    let counts = t
        .pieces(ifd, 279)
        .ok_or_else(|| corrupt("DNG strip counts"))?;
    let rows = t.int(ifd, 278).unwrap_or(height).clamp(1, height);
    if offsets.len() != counts.len() || offsets.len() < height.div_ceil(rows) as usize {
        return Err(corrupt("DNG strips"));
    }
    let tiles = offsets
        .iter()
        .zip(&counts)
        .map(|(&o, &c)| (base + u64::from(o), u64::from(c)))
        .collect();
    Ok(([width, rows], tiles))
}

/// The color filter over the raw image from CFARepeatPatternDim, CFAPattern
/// and CFAPlaneColor, from the active area's top-left corner (the visible
/// area's). The green sharing a row with blue is the second green (3).
fn cfa(t: &TiffFile, ifd: &Ifd) -> Result<Cfa> {
    let dim = t
        .ints(ifd, 33421, 2)
        .filter(|d| d.len() == 2)
        .unwrap_or(vec![2, 2]);
    let (rows, cols) = (dim[0] as usize, dim[1] as usize);
    let pattern = t
        .bytes_of(ifd, 33422)
        .ok_or_else(|| corrupt("DNG CFA pattern"))?;
    if rows == 0 || cols == 0 || rows > 16 || cols > 16 || pattern.len() < rows * cols {
        return Err(corrupt("DNG CFA pattern"));
    }
    let planes = t.bytes_of(ifd, 50710).unwrap_or(&[0, 1, 2]);
    let mut colors = Vec::with_capacity(rows * cols);
    for &p in &pattern[..rows * cols] {
        let c = *planes
            .get(usize::from(p))
            .ok_or_else(|| corrupt("DNG CFA plane"))?;
        if c > 2 {
            return Err(Error::Unsupported("DNG with a four-color CFA".into()));
        }
        colors.push(c);
    }
    Ok(crate::info::second_green(Cfa { rows, cols, colors }))
}

/// The stored samples of an image: whole numbers, or floating point
/// (SampleFormat 3) kept as the file stores them.
enum Stored {
    Int(Vec<u16>),
    Float(Vec<f32>),
}

/// The stored samples of the image (or mask) `plan` describes, row by row,
/// `samples` a pixel: its tiles or strips decoded and put in place, before
/// any opcode, table or level.
fn read_tiles(plan: &DngPlan, bytes: &[u8], cancel: Cancel<'_>) -> Result<Stored> {
    let file = Bytes::new(
        bytes,
        if plan.little {
            Order::Little
        } else {
            Order::Big
        },
    );
    if plan.sample_format == 3 {
        let jxl = |v: f32| if v.is_nan() { 0. } else { v };
        return place(plan, &file, cancel, jxl, |tile, _, decoded| {
            float_tile(plan, tile, decoded)
        })
        .map(Stored::Float);
    }
    let jxl = |v: f32| {
        if v.is_nan() {
            0
        } else {
            v.round().clamp(0., 65535.) as u16
        }
    };
    let tile_row = plan.tile[0] as usize * plan.samples as usize;
    place(plan, &file, cancel, jxl, |tile, rows, decoded| {
        int_tile(plan, tile, tile_row, rows, cancel, decoded)
    })
    .map(Stored::Int)
}

/// The image `plan` describes, of `T` samples: each tile decoded by `tile`
/// (its samples in raster order, a tile row's apart; given how many of its
/// rows lie in the image) and put in place; JPEG XL
/// tiles are decoded here, their samples converted by `jxl`. The rows of
/// tiles are decoded side by side (one at a time for tiles over
/// [`PARALLEL_TILE_SAMPLES`], as JPEG XL's are): a merged DNG's hundreds of
/// Deflate tiles took seconds one after another.
fn place<T: Copy + Default + Send>(
    plan: &DngPlan,
    file: &Bytes,
    cancel: Cancel<'_>,
    jxl: impl Fn(f32) -> T + Sync,
    tile: impl Fn(&[u8], usize, &mut Vec<T>) -> Result<()> + Sync,
) -> Result<Vec<T>> {
    let (width, height) = (plan.width as usize, plan.height as usize);
    let spp = plan.samples as usize;
    let mut data = vec![T::default(); crate::io::samples(plan.width, plan.height, plan.samples)?];
    let [tw, th] = [plan.tile[0] as usize, plan.tile[1] as usize];
    // A tile row's samples, and the image's.
    let (tile_row, image_row) = (tw * spp, width * spp);
    let across = width.div_ceil(tw);
    if plan.compression == JPEG_XL {
        jpeg_xl(plan, file, &mut data, jxl, cancel)?;
        return Ok(data);
    }
    // A row of tiles fills `th` rows of the image, which no other row of
    // tiles touches; the last may be cut short by the image's height.
    let band = |decoded: &mut Vec<T>, (row, out): (usize, &mut [T])| {
        for column in 0..across {
            let Some(&(offset, len)) = plan.tiles.get(row * across + column) else {
                break;
            };
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let inside = th.min(height.saturating_sub(row * th));
            tile(file.slice(offset, len)?, inside, decoded)?;
            let tx = column * tw;
            for (k, &v) in decoded.iter().enumerate() {
                let (y, x) = (k / tile_row, tx * spp + k % tile_row);
                if y >= th {
                    break;
                }
                if row * th + y < height && x < image_row {
                    out[y * image_row + x] = v;
                }
            }
        }
        Ok(())
    };
    let rows = (th * image_row).max(1);
    if tw * th * spp > PARALLEL_TILE_SAMPLES {
        let mut decoded = Vec::new();
        data.chunks_mut(rows)
            .enumerate()
            .try_for_each(|b| band(&mut decoded, b))?;
    } else {
        data.par_chunks_mut(rows)
            .enumerate()
            .try_for_each_init(Vec::new, band)?;
    }
    Ok(data)
}

/// A tile of whole-number samples, `tile_row` a row, in raster order; `rows`
/// of its rows lie in the image, which a [`DngPlan::whole`] plan's tile must
/// hold.
fn int_tile(
    plan: &DngPlan,
    tile: &[u8],
    tile_row: usize,
    rows: usize,
    cancel: Cancel<'_>,
    decoded: &mut Vec<u16>,
) -> Result<()> {
    let (th, spp) = (plan.tile[1] as usize, plan.samples as usize);
    let bytes_per = (plan.bps as usize).div_ceil(8);
    // The bytes of the tile's rows in the image, of whole bytes a sample.
    let short = |held: usize| plan.whole && held < tile_row * rows * bytes_per;
    match plan.compression {
        1 => {
            if short(tile.len()) {
                return Err(corrupt("DNG infrared page"));
            }
            unpack(tile, plan.bps, tile_row, th, plan.little, decoded)?;
        }
        8 => {
            let mut bytes = inflate(tile, tile_row * th * bytes_per)?;
            if short(bytes.len()) {
                return Err(corrupt("DNG infrared page"));
            }
            bytes.resize(tile_row * th * bytes_per, 0);
            unpack(&bytes, plan.bps, tile_row, th, plan.little, decoded)?;
            if plan.predictor == 2 {
                // Differences of the pixel before's same sample,
                // wrapping at the samples' precision.
                let mask = ((1u32 << plan.bps.clamp(1, 16)) - 1) as u16;
                for row in decoded.chunks_mut(tile_row) {
                    for i in spp..row.len() {
                        row[i] = row[i].wrapping_add(row[i - spp]) & mask;
                    }
                }
            }
        }
        // Lossless JPEG; some writers (Blackmagic) store DCT JPEG under
        // the same code.
        7 if dct::is_dct(tile) => {
            if dct::decode_into(tile, cancel, decoded)?.components != spp {
                return Err(corrupt("DNG DCT JPEG tile samples"));
            }
        }
        7 => {
            ljpeg::decode_into(&ljpeg::header(tile)?, tile, cancel, decoded)?;
        }
        // DCT JPEG, a pixel's samples side by side. Its frame is as wide as
        // the tile, as `place` lays the samples out, and no taller (a last
        // strip may be shorter); checked before the frame is decoded, so
        // that a header can't make one tile cost more than its size.
        LOSSY_JPEG => {
            let frame = dct::frame_size(tile).ok_or_else(|| corrupt("DNG lossy JPEG tile"))?;
            if frame.components != spp
                || frame.width * spp != tile_row
                || frame.height > plan.tile[1] as usize
            {
                return Err(corrupt("DNG lossy JPEG tile size or samples"));
            }
            dct::decode_into(tile, cancel, decoded)?;
        }
        c => return Err(Error::Unsupported(format!("DNG compression {c}"))),
    }
    Ok(())
}

/// A tile of floating-point samples, in raster order.
fn float_tile(plan: &DngPlan, tile: &[u8], decoded: &mut Vec<f32>) -> Result<()> {
    let [tw, th] = [plan.tile[0] as usize, plan.tile[1] as usize];
    let spp = plan.samples as usize;
    let n = tw * th * spp;
    match plan.compression {
        1 => floats(tile, plan.bps, n, plan.little, decoded),
        8 => {
            let size = (plan.bps as usize).div_ceil(8);
            let mut bytes = inflate(tile, n * size)?;
            bytes.resize(n * size, 0);
            if plan.predictor == 1 {
                floats(&bytes, plan.bps, n, plan.little, decoded)
            } else {
                // The predictor leaves big-endian samples.
                unpredict_float(&mut bytes, tw, spp, size, plan.predictor)?;
                floats(&bytes, plan.bps, n, false, decoded)
            }
        }
        c => Err(Error::Unsupported(format!(
            "DNG of floating-point samples in compression {c}"
        ))),
    }
}

/// A Deflate (zlib) stream's bytes, at most `limit` of them.
fn inflate(tile: &[u8], limit: usize) -> Result<Vec<u8>> {
    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(tile, limit)
        .map_err(|_| corrupt("DNG Deflate tile"))
}

/// Decodes the raw image: every tile into the full stored image, then the
/// linearization table and levels (see [`Sensor`]'s for which stay levels).
pub(crate) fn decode(
    info: &RawInfo,
    plan: &DngPlan,
    bytes: &[u8],
    cancel: Cancel<'_>,
) -> Result<Sensor> {
    match read_tiles(plan, bytes, cancel)? {
        Stored::Int(data) => decode_int(info, plan, data, cancel),
        Stored::Float(data) => decode_float(info, plan, data, cancel),
    }
}

/// Whole-number samples: levels the sensor data can keep stay its levels;
/// other levels, and opcodes of OpcodeList2, make the samples linear
/// reference values on a 16-bit scale.
fn decode_int(
    info: &RawInfo,
    plan: &DngPlan,
    mut data: Vec<u16>,
    cancel: Cancel<'_>,
) -> Result<Sensor> {
    let spp = plan.samples as usize;
    stored_opcodes(plan, &mut data, cancel)?;
    if !plan.curve.is_empty() {
        let last = plan.curve.len() - 1;
        for v in &mut data {
            *v = plan.curve[usize::from(*v).min(last)];
        }
    }
    let area = visible_area(info);
    let whites = whites(plan);
    let rgb_black = rgb_black(plan, &whites);
    if !whole_levels(plan) || !plan.opcodes[1].is_empty() || (spp > 1 && rgb_black.is_none()) {
        linearize(&mut data, plan, area, &whites, cancel)?;
        linear_opcodes(info, plan, &mut data, cancel)?;
        return Ok(linear_sensor(plan, area, data.into(), LINEAR_WHITE));
    }
    let (black, pattern) = match rgb_black {
        Some([r, g, b]) => ([r, g, b, g], (0, 0, Vec::new())),
        None => crate::levels::dng_black(plan.black_dim, &plan.black),
    };
    Ok(Sensor {
        width: plan.width,
        height: plan.height,
        channels: plan.samples,
        data: data.into(),
        area,
        black,
        black_pattern: pattern,
        white: whites[0],
        linear_white: [0; 4],
    })
}

/// Floating-point samples (HDR merges') are always made linear reference
/// values, 0–1 under black 0 and white 1, in floating point: none of their
/// precision below white is lost, however many stops it spans. A
/// LinearizationTable maps 16-bit stored values, so it does not apply to
/// them.
fn decode_float(
    info: &RawInfo,
    plan: &DngPlan,
    mut data: Vec<f32>,
    cancel: Cancel<'_>,
) -> Result<Sensor> {
    stored_opcodes(plan, &mut data, cancel)?;
    let area = visible_area(info);
    linearize(&mut data, plan, area, &whites(plan), cancel)?;
    linear_opcodes(info, plan, &mut data, cancel)?;
    Ok(linear_sensor(plan, area, SensorData::F32(data), 1))
}

/// The visible area development reads: left, top, width, height.
fn visible_area(info: &RawInfo) -> [u32; 4] {
    let [left, top] = info.margins;
    [left, top, info.width, info.height]
}

/// OpcodeList1, which works on the stored image.
fn stored_opcodes<T: opcodes::Sample>(
    plan: &DngPlan,
    data: &mut [T],
    cancel: Cancel<'_>,
) -> Result<()> {
    let mut stored = opcodes::Image {
        data,
        stride: plan.width as usize,
        origin: [0, 0],
        width: plan.width as usize,
        height: plan.height as usize,
        planes: plan.samples as usize,
        linear: false,
    };
    opcodes::apply(&plan.opcodes[0], &mut stored, cancel)
}

/// OpcodeList2, which works on the linear values of the active area.
fn linear_opcodes<T: opcodes::Sample>(
    info: &RawInfo,
    plan: &DngPlan,
    data: &mut [T],
    cancel: Cancel<'_>,
) -> Result<()> {
    let [left, top] = info.margins;
    let mut active = opcodes::Image {
        data,
        stride: plan.width as usize,
        origin: [left as usize, top as usize],
        width: info.width as usize,
        height: info.height as usize,
        planes: plan.samples as usize,
        linear: true,
    };
    opcodes::apply(&plan.opcodes[1], &mut active, cancel)
}

/// Sensor data of linear reference values: black 0 and white `white`. The
/// black pattern, applied, is zeros; linear raw has none.
fn linear_sensor(plan: &DngPlan, area: [u32; 4], data: SensorData, white: u32) -> Sensor {
    let pattern = match plan.black_dim {
        Some([rows, cols]) if plan.samples == 1 => (rows, cols, vec![0; (rows * cols) as usize]),
        _ => (0, 0, Vec::new()),
    };
    Sensor {
        width: plan.width,
        height: plan.height,
        channels: plan.samples,
        data,
        area,
        black: [0; 4],
        black_pattern: pattern,
        white,
        linear_white: [0; 4],
    }
}

/// Each sample's WhiteLevel: the file's (its last value for samples it
/// gives none), else the bit depth's largest value, or 1.0 for floating-point
/// samples (DNG Specification 1.7, WhiteLevel).
fn whites(plan: &DngPlan) -> Vec<u32> {
    let depth = if plan.sample_format == 3 {
        1
    } else {
        ((1u64 << plan.bps.min(16)) - 1) as u32
    };
    (0..plan.samples.max(1) as usize)
        .map(|s| {
            plan.white
                .get(s)
                .or(plan.white.last())
                .copied()
                .unwrap_or(depth)
        })
        .collect()
}

/// Linear raw's whole levels as the sensor data keeps them: a black per
/// sample, the same at every position of BlackLevel's pattern, under one
/// white for all three. `None` for a CFA, and for levels that must be
/// applied to the samples instead (`linearize`).
fn rgb_black(plan: &DngPlan, whites: &[u32]) -> Option<[u32; 3]> {
    if plan.samples != 3 || whites.iter().any(|&w| w != whites[0]) {
        return None;
    }
    let [rows, cols] = plan.black_dim.unwrap_or([1, 1]);
    let value = |i: usize| plan.black.get(i).copied().unwrap_or(0.).max(0.);
    let mut black = [0; 3];
    for (s, b) in black.iter_mut().enumerate() {
        let first = value(s);
        if (0..(rows * cols) as usize).any(|p| value(p * 3 + s) != first) {
            return None;
        }
        *b = first as u32;
    }
    Some(black)
}

/// The white level of linear reference values: 1.0 as 16-bit samples.
const LINEAR_WHITE: u32 = 65535;

/// Whether the levels are whole numbers the sensor data can keep: a
/// BlackLevel of whole values and no BlackLevelDeltaH or DeltaV. Other
/// levels (Google's and Sigma's fractional blacks, Canon EOS-1Ds Mark III's
/// per-row deltas) are applied to the samples instead, as they are for
/// OpcodeList2, which works on linear values.
fn whole_levels(plan: &DngPlan) -> bool {
    plan.black.iter().all(|v| v.fract() == 0.)
        && plan
            .black_delta_h
            .iter()
            .chain(&plan.black_delta_v)
            .all(|&d| d == 0.)
}

/// Maps the samples (after the LinearizationTable) to linear reference
/// values as DNG's processing model has it (DNG Specification 1.7.1.0,
/// "Mapping Raw Values to Linear Reference Values"): each sample's black,
/// BlackLevel's pattern (from the active area's top-left corner, a value
/// per sample of a pixel) plus its column's BlackLevelDeltaH and its row's
/// BlackLevelDeltaV, is subtracted, and the result scaled by 1 /
/// (the sample's WhiteLevel − its largest black), clipped to 0–1 and stored
/// as 0–65535 (whole-number samples) or kept as 0–1 (floating-point ones;
/// [`Linear`]). `area` is the active area (left, top, width, height); the
/// deltas are zero outside it.
fn linearize<T: Linear>(
    data: &mut [T],
    plan: &DngPlan,
    area: [u32; 4],
    whites: &[u32],
    cancel: Cancel<'_>,
) -> Result<()> {
    let spp = whites.len();
    let [rows, cols] = plan.black_dim.unwrap_or([1, 1]).map(|v| v as usize);
    let pattern: Vec<f64> = (0..rows * cols * spp)
        .map(|i| plan.black.get(i).copied().unwrap_or(0.).max(0.))
        .collect();
    let max = |v: &mut dyn Iterator<Item = f64>| {
        v.fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))))
    };
    let deltas = max(&mut plan.black_delta_h.iter().copied()).unwrap_or(0.)
        + max(&mut plan.black_delta_v.iter().copied()).unwrap_or(0.);
    let mut scale = Vec::with_capacity(spp);
    for (s, &white) in whites.iter().enumerate() {
        let largest = max(&mut pattern.iter().copied().skip(s).step_by(spp)).unwrap_or(0.);
        let range = f64::from(white) - largest - deltas;
        if range.is_nan() || range <= 0. {
            return Err(corrupt("DNG white level below its black level"));
        }
        scale.push(T::WHITE / range);
    }
    let [left, top, w, h] = area.map(|v| v as usize);
    let width = plan.width as usize;
    for (y, row) in data.chunks_mut(width * spp).enumerate() {
        if y % 64 == 0 && cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let inside = |i: usize, start: usize, len: usize| i >= start && i < start + len;
        let dv = if inside(y, top, h) {
            plan.black_delta_v.get(y - top).copied().unwrap_or(0.)
        } else {
            0.
        };
        let pattern_row = &pattern[(y + rows - top % rows) % rows * cols * spp..][..cols * spp];
        for (x, pixel) in row.chunks_exact_mut(spp).enumerate() {
            let dh = if inside(x, left, w) {
                plan.black_delta_h.get(x - left).copied().unwrap_or(0.)
            } else {
                0.
            };
            let at = (x + cols - left % cols) % cols * spp;
            for (s, v) in pixel.iter_mut().enumerate() {
                let black = pattern_row[at + s] + dh + dv;
                *v = T::linear((v.value() - black) * scale[s]);
            }
        }
    }
    Ok(())
}

/// A sample [`linearize`] maps to a linear reference value.
trait Linear: Copy {
    /// White as a linear value.
    const WHITE: f64;
    /// The stored sample.
    fn value(self) -> f64;
    /// A linear value (0–`WHITE` in range) as a sample, clipped to the range.
    fn linear(v: f64) -> Self;
}

impl Linear for u16 {
    const WHITE: f64 = LINEAR_WHITE as f64;
    fn value(self) -> f64 {
        f64::from(self)
    }
    fn linear(v: f64) -> Self {
        v.round().clamp(0., Self::WHITE) as u16
    }
}

impl Linear for f32 {
    const WHITE: f64 = 1.;
    fn value(self) -> f64 {
        f64::from(self)
    }
    fn linear(v: f64) -> Self {
        // NaN (an infinite sample less an infinite black) is 0.
        if v.is_nan() {
            0.
        } else {
            v.clamp(0., 1.) as f32
        }
    }
}

/// `n` floating-point samples of `bps` bits (IEEE half and single precision;
/// DNG's 24-bit format: sign, 7-bit exponent biased by 63, 16-bit mantissa),
/// in the given byte order; NaN is 0. Missing ones are 0.
fn floats(data: &[u8], bps: u32, n: usize, little: bool, out: &mut Vec<f32>) -> Result<()> {
    let size = match bps {
        16 | 24 | 32 => bps as usize / 8,
        _ => return Err(Error::Unsupported(format!("DNG with {bps}-bit floats"))),
    };
    out.clear();
    out.reserve(n);
    for c in data.chunks_exact(size).take(n) {
        let mut b = [0u8; 4];
        for (i, v) in c.iter().enumerate() {
            // Most significant byte first.
            b[i] = if little { c[size - 1 - i] } else { *v };
        }
        let v = match size {
            2 => half(u16::from_be_bytes([b[0], b[1]])),
            3 => fp24([b[0], b[1], b[2]]),
            _ => f32::from_be_bytes(b),
        };
        out.push(if v.is_nan() { 0. } else { v });
    }
    out.resize(n, 0.);
    Ok(())
}

/// DNG 1.4's compression code for lossy JPEG.
const LOSSY_JPEG: u32 = 34892;

/// DNG 1.7's compression code for JPEG XL.
const JPEG_XL: u32 = 52546;

/// Tiles of more samples than this decode one at a time: each decode may
/// take `codec::jxl`'s allowance for its tile.
const PARALLEL_TILE_SAMPLES: usize = 4 << 20;

/// Decodes JPEG XL tiles into `data`, the stored image: each row of tiles
/// in parallel (one at a time for tiles over `PARALLEL_TILE_SAMPLES`), a
/// tile at a time, each sample converted by `sample` (integers rounded to
/// levels, floats kept).
fn jpeg_xl<T: Copy + Send>(
    plan: &DngPlan,
    file: &Bytes,
    data: &mut [T],
    sample: impl Fn(f32) -> T + Sync,
    cancel: Cancel<'_>,
) -> Result<()> {
    let (width, spp) = (plan.width as usize, plan.samples as usize);
    let [tw, th] = [plan.tile[0] as usize, plan.tile[1] as usize];
    let across = width.div_ceil(tw);
    let band = |(row, band): (usize, &mut [T])| {
        let rows = band.len() / (width * spp);
        for col in 0..across {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let &(offset, len) = plan
                .tiles
                .get(row * across + col)
                .ok_or_else(|| corrupt("DNG tile count"))?;
            let tile = jxl::decode(file.slice(offset, len)?, [tw, th], spp)?;
            let x0 = col * tw;
            let w = tile.width.min(width - x0);
            for (y, src) in tile
                .samples
                .chunks_exact(tile.width * spp)
                .take(rows)
                .enumerate()
            {
                let dst = &mut band[(y * width + x0) * spp..][..w * spp];
                for (d, &v) in dst.iter_mut().zip(src) {
                    *d = sample(v);
                }
            }
        }
        Ok(())
    };
    let bands = th * width * spp;
    if tw * th * spp > PARALLEL_TILE_SAMPLES {
        data.chunks_mut(bands).enumerate().try_for_each(band)
    } else {
        data.par_chunks_mut(bands).enumerate().try_for_each(band)
    }
}

/// IEEE 754 half precision.
fn half(h: u16) -> f32 {
    let sign = if h >> 15 == 1 { -1. } else { 1. };
    let exp = i32::from(h >> 10 & 0x1f);
    let mant = f32::from(h & 0x3ff);
    sign * match exp {
        0 => mant * (2f32).powi(-24),
        31 => {
            if mant == 0. {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => (1. + mant / 1024.) * (2f32).powi(exp - 15),
    }
}

/// DNG's 24-bit float: sign, a 7-bit exponent biased by 63, a 16-bit mantissa.
fn fp24(b: [u8; 3]) -> f32 {
    let sign = if b[0] >> 7 == 1 { -1. } else { 1. };
    let exp = i32::from(b[0] & 0x7f);
    let mant = f32::from(u16::from_be_bytes([b[1], b[2]]));
    sign * match exp {
        0 => mant * (2f32).powi(-62 - 16),
        127 => {
            if mant == 0. {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => (1. + mant / 65536.) * (2f32).powi(exp - 63),
    }
}

/// Undoes Adobe's floating-point predictor (TIFF Technical Note 3, and
/// DNG's 34894 and 34895) on rows of `width` pixels of `spp` samples of `size`
/// bytes: each row's bytes are differences of the byte `spp × factor`
/// positions before, and hold the samples' bytes as planes, most significant
/// first; the result is big-endian samples. The factor is 1 for predictor 3,
/// 2 for 34894 (FloatingPointX2: HDRMerge's mosaics, whose differences are
/// two bytes apart, the same color's in a Bayer row) and 4 for 34895
/// (FloatingPointX4).
fn unpredict_float(
    bytes: &mut [u8],
    width: usize,
    spp: usize,
    size: usize,
    predictor: u32,
) -> Result<()> {
    let factor = match predictor {
        3 => 1,
        34894 => 2,
        34895 => 4,
        1 => return Ok(()),
        p => return Err(Error::Unsupported(format!("DNG predictor {p}"))),
    } * spp;
    let samples = width * spp;
    let row = samples * size;
    let mut plane = vec![0u8; row];
    for r in bytes.chunks_exact_mut(row) {
        for i in factor..row {
            r[i] = r[i].wrapping_add(r[i - factor]);
        }
        plane.copy_from_slice(r);
        for x in 0..samples {
            for k in 0..size {
                r[x * size + k] = plane[k * samples + x];
            }
        }
    }
    Ok(())
}

/// Uncompressed samples of `bps` bits, packed most significant bit first with
/// rows starting on a byte; 16-bit samples in the file's byte order.
fn unpack(
    data: &[u8],
    bps: u32,
    width: usize,
    rows: usize,
    little: bool,
    out: &mut Vec<u16>,
) -> Result<()> {
    out.clear();
    out.reserve(width * rows);
    match bps {
        8 => out.extend(data.iter().take(width * rows).map(|&b| u16::from(b))),
        16 => out.extend(data.as_chunks::<2>().0.iter().take(width * rows).map(|c| {
            if little {
                u16::from_le_bytes([c[0], c[1]])
            } else {
                u16::from_be_bytes([c[0], c[1]])
            }
        })),
        1..=15 => {
            let stride = (width * bps as usize).div_ceil(8);
            for row in data.chunks(stride).take(rows) {
                let mut bits = Msb::new(row);
                out.extend((0..width).map(|_| bits.get(bps) as u16));
            }
        }
        _ => return Err(Error::Unsupported(format!("DNG with {bps}-bit samples"))),
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use rawmakase_cancel::Cancel;

    /// An IFD entry: tag, type, count and value bytes.
    type Entry = (u16, u16, u32, Vec<u8>);

    /// A little-endian DNG of `width × height` 16-bit samples (zeros) in one
    /// strip, its raw IFD0 holding `extra` entries (tag, type, count, value
    /// bytes) too; values over four bytes are stored after the image. The
    /// strip holds SamplesPerPixel's samples a pixel when `extra` sets it.
    pub(crate) fn dng(width: u32, height: u32, extra: &[Entry]) -> Vec<u8> {
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let spp = extra
            .iter()
            .find(|e| e.0 == 277)
            .map_or(1, |e| u32::from(u16::from_le_bytes([e.3[0], e.3[1]])));
        let strip = width * height * spp * 2;
        let mut entries: Vec<Entry> = vec![
            (254, 4, 1, le32(0)),
            (256, 4, 1, le32(width)),
            (257, 4, 1, le32(height)),
            (258, 3, 1, le16(16)),
            (259, 3, 1, le16(1)),
            (262, 3, 1, le16(32803)),
            (277, 3, 1, le16(1)),
            (278, 4, 1, le32(height)),
            (279, 4, 1, le32(strip)),
            (33421, 3, 2, [le16(2), le16(2)].concat()),
            (33422, 1, 4, vec![0, 1, 1, 2]),
            (50706, 1, 4, vec![1, 4, 0, 0]),
        ];
        entries.extend(extra.iter().cloned());
        entries.sort_by_key(|e| e.0);
        let ifd_at = 8u32;
        let ifd_len = 2 + 12 * (entries.len() as u32 + 1) + 4;
        let image_at = ifd_at + ifd_len;
        let mut values_at = image_at + strip;
        let mut f = b"II*\0".to_vec();
        f.extend(le32(ifd_at));
        f.extend(le16(entries.len() as u16 + 1));
        let mut values: Vec<u8> = Vec::new();
        let mut put = |f: &mut Vec<u8>, tag: u16, kind: u16, count: u32, v: &[u8]| {
            f.extend(le16(tag));
            f.extend(le16(kind));
            f.extend(le32(count));
            if v.len() <= 4 {
                f.extend(v.iter().copied().chain([0; 4]).take(4));
            } else {
                f.extend(le32(values_at));
                values.extend(v);
                values_at += v.len() as u32;
            }
        };
        for (tag, kind, count, v) in &entries {
            if *tag == 279 {
                put(&mut f, 273, 4, 1, &le32(image_at));
            }
            put(&mut f, *tag, *kind, *count, v);
        }
        f.extend(le32(0));
        f.resize((image_at + strip) as usize, 0);
        f.extend(values);
        f
    }

    /// `f` (from [`dng`]) with its strip's samples set to `samples`.
    pub(crate) fn with_samples(mut f: Vec<u8>, samples: &[u16]) -> Vec<u8> {
        let count = usize::from(u16::from_le_bytes([f[8], f[9]]));
        let entry = (0..count)
            .map(|i| 10 + 12 * i)
            .find(|&e| u16::from_le_bytes([f[e], f[e + 1]]) == 273)
            .unwrap();
        let at = u32::from_le_bytes(f[entry + 8..entry + 12].try_into().unwrap()) as usize;
        for (i, v) in samples.iter().enumerate() {
            f[at + 2 * i..at + 2 * i + 2].copy_from_slice(&v.to_le_bytes());
        }
        f
    }

    /// Rationals (type 5) or signed rationals (type 10) of `values` / `den`.
    fn rationals(values: &[i32], den: i32) -> Vec<u8> {
        values
            .iter()
            .flat_map(|v| [v.to_le_bytes(), den.to_le_bytes()].concat())
            .collect()
    }

    fn decode(f: &[u8]) -> crate::Sensor {
        let info = crate::open(f).unwrap();
        crate::decode(&info, f, Cancel::NEVER).unwrap()
    }

    /// A fractional BlackLevel (Google's phones, Sigma fp) is not truncated:
    /// the samples become linear reference values, (v − 63.75) / (1023 −
    /// 63.75) on a 16-bit scale, clipped to it.
    #[test]
    fn a_fractional_black_level_maps_samples_to_linear_values() {
        let f = dng(
            5,
            1,
            &[
                (50714, 5, 1, rationals(&[255], 4)),
                (50717, 3, 1, 1023u16.to_le_bytes().to_vec()),
            ],
        );
        let s = decode(&with_samples(f, &[63, 64, 543, 1023, 1100]));
        assert_eq!(s.data.u16s(), [0, 17, 32742, 65535, 65535]);
        assert_eq!((s.black, s.white), ([0; 4], 65535));
        assert_eq!(s.black_pattern, (0, 0, vec![]));
    }

    /// BlackLevelDeltaH and DeltaV (Canon EOS-1Ds Mark III's per-row black)
    /// add to BlackLevel's pattern, all from the active area's top-left
    /// corner; the scale is 1 / (white − the largest black).
    #[test]
    fn black_level_deltas_are_subtracted_per_row_and_column() {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let le32s = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let f = dng(
            4,
            2,
            &[
                // Active area: columns 1–3 of both rows.
                (50829, 4, 4, le32s(&[0, 1, 2, 4])),
                (50713, 3, 2, [le16(1), le16(2)].concat()),
                (50714, 3, 2, [le16(10), le16(20)].concat()),
                (50715, 10, 3, rationals(&[1, 2, 3], 1)),
                (50716, 10, 2, rationals(&[0, 10], 2)),
                (50717, 3, 1, le16(1028)),
            ],
        );
        let s = decode(&with_samples(f, &[528; 8]));
        // Blacks: row 0 20 (masked, the pattern's second column), 11, 22,
        // 13; row 1 each 5 more; the largest is 20 + 3 + 5 = 28, so
        // (528 − black) × 65535 / 1000.
        assert_eq!(
            s.data.u16s(),
            [33292, 33882, 33161, 33751, 32964, 33554, 32833, 33423]
        );
        assert_eq!((s.black, s.white), ([0; 4], 65535));
        assert_eq!(s.black_pattern, (1, 2, vec![0, 0]));
    }

    /// CFAPattern starts at the active area's top-left corner, as Camera Raw
    /// reads it (a Canon DNG whose active area starts on row 51): an odd
    /// active area offset does not move the filter.
    #[test]
    fn the_cfa_pattern_starts_at_the_active_area() {
        let le32s = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        // Active area from row 1, column 1; RGGB.
        let info = crate::open(&dng(6, 4, &[(50829, 4, 4, le32s(&[1, 1, 4, 6]))])).unwrap();
        let cfa = info.cfa.unwrap();
        assert_eq!(info.margins, [1, 1]);
        assert_eq!((cfa.color(0, 0), cfa.color(1, 1)), (0, 2));
    }

    /// OpcodeList1 works on the stored image (its coordinates include the
    /// masked column), before the LinearizationTable; OpcodeList2 on the
    /// active area's linear values; OpcodeList2's FixVignetteRadial is left
    /// to development.
    #[test]
    fn opcode_lists_apply_at_their_stages() {
        use super::opcodes::tests::{doubles, gain_map, list, longs};
        let le32s = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        // MapTable on the stored image's top-left pixel: 0 → 3, 1 → 4.
        let mut table = longs(&[0, 0, 1, 1, 0, 1, 1, 1, 2]);
        table.extend([0, 3, 0, 4]);
        let list1 = list(&[(7, 0, table)]);
        // Gain 2 on the active area's top-left pixel only.
        let list2 = list(&[(9, 1, gain_map([0, 0, 1, 1, 1], [1, 1], &[2.]))]);
        let len = |l: &Vec<u8>| l.len() as u32;
        let f = dng(
            3,
            1,
            &[
                (50829, 4, 4, le32s(&[0, 1, 1, 3])),
                // A LinearizationTable that doubles.
                (50712, 3, 8, le16s(&[0, 2, 4, 6, 8, 10, 12, 14])),
                (50714, 3, 1, le16s(&[0])),
                (50717, 3, 1, le16s(&[14])),
                (51008, 7, len(&list1), list1.clone()),
                (51009, 7, len(&list2), list2),
            ],
        );
        let s = decode(&with_samples(f, &[0, 7, 7]));
        // Stored 0 → 3 (OpcodeList1) → 6 (the table); 7 → 14. As linear
        // values (white 14): 6 / 14, then 1.0 × 2 clipped, and 1.0.
        assert_eq!(s.data.u16s(), [28086, 65535, 65535]);
        assert_eq!((s.black, s.white), ([0; 4], 65535));
        // FixVignetteRadial in OpcodeList2 alone: the levels stay the file's.
        let mut vignette = doubles(&[1., 0., 0., 0., 0.]);
        vignette.extend(doubles(&[0.5, 0.5]));
        let list2 = list(&[(3, 0, vignette)]);
        let f = dng(2, 1, &[(51009, 7, len(&list2), list2)]);
        let s = decode(&with_samples(f, &[100, 200]));
        assert_eq!((s.data.u16s(), s.white), (&[100, 200][..], 65535));
        assert_eq!(s.black_pattern, (0, 0, vec![]));
        // A list that does not parse is not applied.
        let f = dng(2, 1, &[(51008, 7, 6, list1[..6].to_vec())]);
        assert_eq!(decode(&with_samples(f, &[0, 1])).data.u16s(), [0, 1]);
    }

    /// A linear raw DNG's entries: three samples a pixel, interleaved.
    fn linear_raw() -> Vec<Entry> {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        vec![(262, 3, 1, le16(34892)), (277, 3, 1, le16(3))]
    }

    /// Linear raw (Apple's ProRAW, Samsung's and Adobe DNG Converter's
    /// linear DNGs) opens without a CFA and decodes to three interleaved
    /// samples a pixel, its BlackLevel a value per sample, kept as the
    /// red, green and blue blacks.
    #[test]
    fn linear_raw_decodes_to_rgb() {
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let mut extra = linear_raw();
        extra.extend([
            (50714, 3, 3, le16s(&[10, 20, 30])),
            (50717, 3, 3, le16s(&[4095, 4095, 4095])),
        ]);
        let f = dng(2, 1, &extra);
        let info = crate::open(&f).unwrap();
        assert!(info.cfa.is_none());
        let s = decode(&with_samples(f, &[1, 2, 3, 4, 5, 6]));
        assert_eq!((s.channels, s.data.u16s()), (3, &[1, 2, 3, 4, 5, 6][..]));
        assert_eq!((s.black, s.white), ([10, 20, 30, 20], 4095));
        assert_eq!(s.area, [0, 0, 2, 1]);
    }

    /// Lossy JPEG (compression 34892), as Adobe DNG Converter wrote lossy
    /// DNGs before JPEG XL: linear raw in tiles of 8-bit DCT JPEG, YCbCr
    /// under an Adobe marker, decoded to RGB samples under the file's white.
    /// A tile whose JPEG frame is not the tile's size is refused.
    #[test]
    fn lossy_jpeg_linear_raw_decodes_to_rgb() {
        use crate::codec::dct::tests::three_component_jpeg;
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let mut extra = linear_raw();
        extra.extend([
            (258, 3, 3, le16s(&[8, 8, 8])),
            (50717, 3, 3, le16s(&[255, 255, 255])),
        ]);
        let jpeg = three_component_jpeg(Some(1), [0, 1, 2]);
        let f = one_tile_dng([8, 8], [8, 8], 34892, &jpeg, &extra);
        assert_eq!(
            crate::open(&f).unwrap().variant,
            crate::Variant::DngLossyJpeg
        );
        let s = decode(&f);
        assert_eq!((s.channels, s.white), (3, 255));
        assert_eq!(s.data.u16s(), [135, 129, 131].repeat(64));
        // A frame narrower than its tile, or taller.
        for (image, tile) in [([8, 8], [16, 8]), ([8, 4], [8, 4])] {
            let f = one_tile_dng(image, tile, 34892, &jpeg, &extra);
            let info = crate::open(&f).unwrap();
            assert!(crate::decode(&info, &f, Cancel::NEVER).is_err());
        }
    }

    /// A black pattern that differs by position (Samsung's 2 × 2 of three
    /// samples each) and whites that differ by sample are applied to the
    /// samples: each sample less its pattern position's black, over its own
    /// white less its largest black.
    #[test]
    fn linear_raw_levels_apply_per_sample() {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let mut extra = linear_raw();
        extra.extend([
            (50713, 3, 2, [le16(1), le16(2)].concat()),
            // Column 0: 0, 0, 0; column 1: 10, 0, 100.
            (50714, 3, 6, le16s(&[0, 0, 0, 10, 0, 100])),
            (50717, 3, 3, le16s(&[1010, 1000, 2100])),
        ]);
        let f = dng(2, 1, &extra);
        let s = decode(&with_samples(f, &[505, 500, 1100, 510, 1000, 2100]));
        assert_eq!(s.channels, 3);
        // Red: (505 − 0) / 1000, (510 − 10) / 1000; green over 1000; blue
        // (1100 − 0) / 2000, (2100 − 100) / 2000.
        assert_eq!(s.data.u16s(), [33095, 32768, 36044, 32768, 65535, 65535]);
        assert_eq!((s.black, s.white), ([0; 4], 65535));
        assert_eq!(s.black_pattern, (0, 0, vec![]));
    }

    /// OpcodeList2's opcodes on linear raw work on the planes their area
    /// names: a gain of 2 on blue (plane 2) leaves red and green.
    #[test]
    fn linear_raw_opcodes_apply_to_their_planes() {
        use super::opcodes::tests::{doubles, floats, list, longs};
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        // GainMap over the whole 2 × 1 image, plane 2 of 1, one point.
        let mut gains = longs(&[0, 0, 1, 2, 2, 1, 1, 1, 1, 1]);
        gains.extend(doubles(&[1., 1., 0., 0.]));
        gains.extend(longs(&[1]));
        gains.extend(floats(&[2.]));
        let list2 = list(&[(9, 1, gains)]);
        let mut extra = linear_raw();
        extra.extend([
            (50717, 3, 3, le16s(&[1000, 1000, 1000])),
            (51009, 7, list2.len() as u32, list2),
        ]);
        let f = dng(2, 1, &extra);
        let s = decode(&with_samples(f, &[100, 200, 300, 400, 500, 600]));
        // As linear values (white 1000): v × 65.535, blue doubled.
        assert_eq!(s.data.u16s(), [6554, 13107, 39322, 26214, 32768, 65535]);
    }

    /// Linear raw is in its writer's RGB, which only the file's ColorMatrix
    /// describes: a DNG Lightroom made of a rendered image under a camera's
    /// make and model keeps its own matrix and as-shot white, where a CFA
    /// DNG of that camera takes the camera's matrix from the table.
    #[test]
    fn linear_raw_keeps_the_file_s_matrix() {
        let text = |s: &str| {
            let mut v = s.as_bytes().to_vec();
            v.push(0);
            (v.len() as u32, v)
        };
        let ([make_n, model_n], [make, model]) = {
            let (a, b) = (text("Canon"), text("Canon EOS 5D Mark IV"));
            ([a.0, b.0], [a.1, b.1])
        };
        // An sRGB-like matrix (XYZ to camera) and D50 as shot.
        let matrix = rationals(&[13458, -2556, -510, -5444, 15081, 205, 0, 0, 12120], 10000);
        let entries = |linear: bool| {
            let mut e = vec![
                (271, 2, make_n, make.clone()),
                (272, 2, model_n, model.clone()),
                (50721, 10, 9, matrix.clone()),
                (50729, 5, 2, rationals(&[3457, 3585], 10000)),
            ];
            if linear {
                e.extend(linear_raw());
            }
            e
        };
        let file = [
            [1.3458f32, -0.2556, -0.051],
            [-0.5444, 1.5081, 0.0205],
            [0., 0., 1.212],
        ];
        let cfa = crate::open(&dng(2, 2, &entries(false))).unwrap();
        assert_ne!(cfa.cam_xyz, file, "the camera has a table matrix");
        assert_eq!(cfa.matrix_source, crate::MatrixSource::AdobeDng);
        let info = crate::open(&dng(2, 2, &entries(true))).unwrap();
        assert_eq!(info.cam_xyz, file);
        // One matrix, of no stated illuminant: the file's, not a tungsten one.
        assert_eq!(info.matrix_source, crate::MatrixSource::File);
        // The white through the file's matrix: neutral, as the image is.
        for m in &info.cam_mul[..3] {
            assert!((m - 1.).abs() < 1e-3, "{:?}", info.cam_mul);
        }
    }

    /// Google's HDR+ states no color space for its preview (issue 1211): it
    /// is sRGB. Another writer that states none still states none.
    #[test]
    fn an_hdr_plus_preview_is_srgb() {
        let software = |s: &str| {
            let mut v = s.as_bytes().to_vec();
            v.push(0);
            vec![(305, 2, v.len() as u32, v)]
        };
        let space = |entries: &[Entry]| crate::open(&dng(2, 2, entries)).unwrap().preview_space;
        assert_eq!(
            space(&software("HDR+ 1.0.479933560zd")),
            Some(crate::PreviewSpace::Srgb)
        );
        assert_eq!(space(&software("S911BXXS3AWF7")), None);
        assert_eq!(space(&[]), None);
    }

    /// Linear raw's AnalogBalance (relative to green) is reported, and the
    /// white balance is of the samples with it: as shot from AsShotNeutral
    /// as it is; daylight's through AnalogBalance × ColorMatrix, so under an
    /// identity matrix ½, 1, 2 for gains 2, 1, ½. The matrix stays
    /// ColorMatrix.
    #[test]
    fn linear_raw_reports_analog_balance() {
        let identity = rationals(&[1, 0, 0, 0, 1, 0, 0, 0, 1], 1);
        let mut extra = linear_raw();
        extra.extend([
            (50721, 10, 9, identity),
            (50727, 5, 3, rationals(&[8, 4, 2], 2)),
            (50728, 5, 3, rationals(&[1, 1, 1], 1)),
        ]);
        let info = crate::open(&dng(2, 1, &extra)).unwrap();
        assert_eq!(info.analog_balance, [2., 1., 0.5]);
        assert_eq!(info.cam_mul, [1.; 4]);
        assert_eq!(info.cam_xyz, [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
        let mut without = extra.clone();
        without.retain(|e| e.0 != 50727);
        let plain = crate::open(&dng(2, 1, &without)).unwrap();
        for c in 0..3 {
            let ratio = info.pre_mul[c] / plain.pre_mul[c];
            assert!((ratio - [0.5, 1., 2.][c]).abs() < 1e-5, "{c}: {ratio}");
        }
        // A CFA's AnalogBalance is left as it was.
        let info = crate::open(&dng(2, 2, &extra[2..])).unwrap();
        assert_eq!((info.analog_balance, info.cam_mul), ([1.; 3], [1.; 4]));
    }

    /// A linear raw tile beyond the size limit in its three samples is
    /// refused.
    #[test]
    fn huge_linear_raw_tiles_are_refused() {
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        // 30,000 × 30,000 is under the limit as one sample, not as three.
        let mut tiled = linear_raw();
        tiled.extend([
            (322, 4, 1, le32(30_000)),
            (323, 4, 1, le32(30_000)),
            (324, 4, 1, le32(8)),
            (325, 4, 1, le32(8)),
        ]);
        assert!(crate::open(&dng(1, 1, &tiled)).is_err());
        assert!(crate::open(&dng(1, 1, &tiled[2..])).is_ok());
    }

    /// A DNG of linear raw in one JPEG XL tile (`codec::jxl`'s test
    /// codestreams) at offset 0 of the data after [`dng`]'s file, with
    /// `extra` entries.
    fn jpeg_xl_dng(width: u32, height: u32, tile: &[u8], extra: &[Entry]) -> Vec<u8> {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        let file = |at: u32| {
            let mut e = linear_raw();
            e.extend([
                (259, 3, 1, le16(52546)),
                (322, 4, 1, le32(width)),
                (323, 4, 1, le32(height)),
                (324, 4, 1, le32(at)),
                (325, 4, 1, le32(tile.len() as u32)),
            ]);
            e.extend(extra.iter().cloned());
            dng(width, height, &e)
        };
        let mut f = file(0);
        f = file(f.len() as u32);
        f.extend(tile);
        f
    }

    /// A DNG of `width × height` pixels in one `tile` of `tile_size`, coded by
    /// `compression`, with `extra` entries.
    fn one_tile_dng(
        [width, height]: [u32; 2],
        tile_size: [u32; 2],
        compression: u16,
        tile: &[u8],
        extra: &[Entry],
    ) -> Vec<u8> {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        let file = |at: u32| {
            let mut e = vec![
                (259, 3, 1, le16(compression)),
                (322, 4, 1, le32(tile_size[0])),
                (323, 4, 1, le32(tile_size[1])),
                (324, 4, 1, le32(at)),
                (325, 4, 1, le32(tile.len() as u32)),
            ];
            e.extend(extra.iter().cloned());
            dng(width, height, &e)
        };
        let mut f = file(0);
        f = file(f.len() as u32);
        f.extend(tile);
        f
    }

    /// An image of several rows and columns of tiles, the last of each cut
    /// short by the image, decodes every sample to its place: the rows of
    /// tiles are decoded side by side.
    #[test]
    fn tiles_land_in_place_across_rows_and_columns() {
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let le32s = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let (width, height, size) = (7u32, 5u32, 3u32);
        let value = |x: u32, y: u32, c: u32| ((y * width + x) * 3 + c + 1) as u16;
        let (across, down) = (width.div_ceil(size), height.div_ceil(size));
        let tiles: Vec<Vec<u8>> = (0..down)
            .flat_map(|ty| (0..across).map(move |tx| (tx, ty)))
            .map(|(tx, ty)| {
                let samples: Vec<u16> = (0..size)
                    .flat_map(|yy| (0..size).map(move |xx| (tx * size + xx, ty * size + yy)))
                    .flat_map(|(x, y)| {
                        (0..3).map(move |c| {
                            if x < width && y < height {
                                value(x, y, c)
                            } else {
                                0
                            }
                        })
                    })
                    .collect();
                le16s(&samples)
            })
            .collect();
        let lens: Vec<u32> = tiles.iter().map(|t| t.len() as u32).collect();
        let mut extra = linear_raw();
        extra.extend([(50717, 3, 3, le16s(&[65535, 65535, 65535]))]);
        let file = |at: u32| {
            let offsets: Vec<u32> = lens
                .iter()
                .scan(at, |next, len| {
                    let here = *next;
                    *next += len;
                    Some(here)
                })
                .collect();
            let mut e = vec![
                (322, 4, 1, le32s(&[size])),
                (323, 4, 1, le32s(&[size])),
                (324, 4, lens.len() as u32, le32s(&offsets)),
                (325, 4, lens.len() as u32, le32s(&lens)),
            ];
            e.extend(extra.iter().cloned());
            dng(width, height, &e)
        };
        let mut f = file(0);
        f = file(f.len() as u32);
        f.extend(tiles.concat());
        let s = decode(&f);
        let want: Vec<u16> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| (0..3).map(move |c| value(x, y, c))))
            .collect();
        assert_eq!(s.data.u16s(), &want[..]);
    }

    /// A 24-stop ramp under a WhiteLevel of 32768, as Lightroom's HDR merges
    /// store their samples: 32768 down to 2^-9, each with a fraction, every
    /// value exact in half precision. Red, green and blue of pixel `i`.
    fn ramp(i: usize) -> [f32; 3] {
        let v = 2f32.powi(15 - i as i32) * (1. + ((i * 37) % 1024) as f32 / 1024.);
        [v, v * 0.25, v * 0.5]
    }

    /// Floating-point linear raw keeps its precision far below white: a
    /// 24-stop ramp decodes to linear values (white 1) exactly, not rounded
    /// to a 16-bit scale that ends 16 stops down.
    #[test]
    fn floating_point_linear_raw_keeps_24_stops() {
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let samples: Vec<f32> = (0..25).flat_map(ramp).collect();
        let tile: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut extra = linear_raw();
        extra.extend([
            (258, 3, 3, le16s(&[32, 32, 32])),
            (339, 3, 3, le16s(&[3, 3, 3])),
            (50717, 3, 3, le16s(&[32768, 32768, 32768])),
        ]);
        let f = one_tile_dng([25, 1], [25, 1], 1, &tile, &extra);
        let s = decode(&f);
        assert_eq!((s.channels, s.black, s.white), (3, [0; 4], 1));
        let want: Vec<f32> = samples.iter().map(|v| v / 32768.).collect();
        assert_eq!(s.data.f32s(), want);
    }

    /// Floating-point linear raw in Deflate tiles under Adobe's
    /// floating-point predictor, of each factor (3, 34894 = X2, 34895 = X4):
    /// a pixel's three samples' bytes are differences of the same sample's
    /// in the pixel 1, 2 or 4 before. Half floats; the tile is wider than
    /// the image.
    #[test]
    fn predicted_floating_point_linear_raw_decodes() {
        use miniz_oxide::deflate::compress_to_vec_zlib;
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let half = |v: f32| {
            let exp = v.log2().floor() as i32;
            let mantissa = (v / 2f32.powi(exp) - 1.) * 1024.;
            assert_eq!(mantissa.fract(), 0., "{v} is not a half");
            (((exp + 15) as u16) << 10) | mantissa as u16
        };
        let (tw, th, spp) = (32, 2, 3);
        for (predictor, factor) in [(3u16, 1), (34894, 2), (34895, 4)] {
            let mut tile = Vec::new();
            for y in 0..th {
                // A row's samples (the image's 25 pixels, then padding), as
                // byte planes, most significant first, then differenced.
                let row: Vec<u16> = (0..tw)
                    .flat_map(|x| match x {
                        0..25 => ramp(x + y).map(|v| half(v / (1 << y) as f32)),
                        _ => [0; 3],
                    })
                    .collect();
                let mut planes: Vec<u8> = row.iter().map(|v| (v >> 8) as u8).collect();
                planes.extend(row.iter().map(|v| *v as u8));
                let stride = factor * spp;
                let coded: Vec<u8> = (0..planes.len())
                    .map(|i| match i.checked_sub(stride) {
                        Some(j) => planes[i].wrapping_sub(planes[j]),
                        None => planes[i],
                    })
                    .collect();
                tile.extend(coded);
            }
            let mut extra = linear_raw();
            extra.extend([
                (258, 3, 3, le16s(&[16, 16, 16])),
                (317, 3, 1, le16s(&[predictor])),
                (339, 3, 3, le16s(&[3, 3, 3])),
                (50717, 3, 3, le16s(&[32768, 32768, 32768])),
            ]);
            let f = one_tile_dng(
                [25, 2],
                [tw as u32, th as u32],
                8,
                &compress_to_vec_zlib(&tile, 6),
                &extra,
            );
            let s = decode(&f);
            let want: Vec<f32> = (0..2)
                .flat_map(|y| (0..25).flat_map(move |x| ramp(x + y).map(|v| v / (1 << y) as f32)))
                .map(|v| v / 32768.)
                .collect();
            assert_eq!(s.data.f32s(), want, "predictor {predictor}");
        }
    }

    /// OpcodeList2 works on floating-point linear raw's linear values, and
    /// each opcode leaves them within 0–1, as the specification clips: a gain
    /// of 2 on blue (plane 2), then of 0.5, halves a blue the first took
    /// past white and keeps the others.
    #[test]
    fn floating_point_linear_raw_takes_opcodes() {
        use super::opcodes::tests::{doubles, floats, list, longs};
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let gain = |g: f32| {
            let mut gains = longs(&[0, 0, 1, 2, 2, 1, 1, 1, 1, 1]);
            gains.extend(doubles(&[1., 1., 0., 0.]));
            gains.extend(longs(&[1]));
            gains.extend(floats(&[g]));
            (9, 1, gains)
        };
        let list2 = list(&[gain(2.), gain(0.5)]);
        let samples = [0.125f32, 0.25, 0.375, 0.5, 0.625, 0.75];
        let tile: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut extra = linear_raw();
        extra.extend([
            (258, 3, 3, le16s(&[32, 32, 32])),
            (339, 3, 3, le16s(&[3, 3, 3])),
            (51009, 7, list2.len() as u32, list2),
        ]);
        let s = decode(&one_tile_dng([2, 1], [2, 1], 1, &tile, &extra));
        assert_eq!(s.data.f32s(), [0.125, 0.25, 0.375, 0.5, 0.625, 0.5]);
    }

    /// A floating-point mosaic (HDRMerge's) keeps the fractions of its
    /// samples: they become linear values under its levels, (v − black) /
    /// (white − black), clipped to 0–1, not their integer parts.
    #[test]
    fn floating_point_mosaics_keep_their_fractions() {
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let samples = [2047.5f32, 2048.25, 15488., 20000.];
        let tile: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        let f = one_tile_dng(
            [4, 1],
            [4, 1],
            1,
            &tile,
            &[
                (258, 3, 1, le16s(&[32])),
                (339, 3, 1, le16s(&[3])),
                (50714, 3, 1, le16s(&[2047])),
                (50717, 3, 1, le16s(&[15488])),
            ],
        );
        let s = decode(&f);
        assert_eq!((s.channels, s.black, s.white), (1, [0; 4], 1));
        let scale = 1. / 13441.;
        assert_eq!(
            s.data.f32s(),
            [(0.5 * scale) as f32, (1.25 * scale) as f32, 1., 1.]
        );
    }

    /// Lightroom's HDR merges are linear raw of floats in lossy JPEG XL
    /// tiles, under a WhiteLevel of 32768 (issue 525): they decode, as
    /// floats under it, the sun's values as libjxl's djxl has them (32004.6,
    /// 648.59 and 390.81 in red), not gamut mapped or overflowed.
    #[test]
    fn lossy_floating_point_jpeg_xl_linear_raw_decodes() {
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let tile = include_bytes!("../../tests/data/jxl-hdr-xyb.jxl");
        let f = jpeg_xl_dng(
            32,
            32,
            tile,
            &[
                (258, 3, 3, le16s(&[16, 16, 16])),
                (339, 3, 3, le16s(&[3, 3, 3])),
                (50717, 3, 3, le16s(&[32768, 32768, 32768])),
            ],
        );
        let info = crate::open(&f).unwrap();
        assert_eq!(info.variant, crate::variant::Variant::DngJpegXl);
        let s = decode(&f);
        assert_eq!((s.channels, s.white, s.black), (3, 1, [0; 4]));
        for (x, y, djxl) in [(16, 16, 32004.6), (2, 3, 648.59), (30, 28, 390.81)] {
            let got = f64::from(s.data.f32s()[(y * 32 + x) * 3]);
            let want = djxl / 32768.;
            assert!(
                (got - want).abs() <= want * 1e-3,
                "({x}, {y}): {got}, {want}"
            );
        }
    }

    /// Data of interleaved rows or columns is refused, not decoded wrongly.
    #[test]
    fn interleaving_is_refused() {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        for tag in [50975, 52547] {
            let error = crate::open(&dng(2, 2, &[(tag, 3, 1, le16(2))]))
                .unwrap_err()
                .to_string();
            assert!(error.contains("interleaved"), "{error}");
            assert!(crate::open(&dng(2, 2, &[(tag, 3, 1, le16(1))])).is_ok());
        }
    }

    /// Lightroom's panoramas are linear raw of 16-bit integers in JPEG XL
    /// tiles; a lossless tile's samples are kept exactly.
    #[test]
    fn integer_jpeg_xl_linear_raw_decodes() {
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let tile = include_bytes!("../../tests/data/jxl-int16-lossless.jxl");
        let f = jpeg_xl_dng(8, 4, tile, &[(258, 3, 3, le16s(&[16, 16, 16]))]);
        let s = decode(&f);
        for y in 0..4u32 {
            for x in 0..8u32 {
                let at = ((y * 8 + x) * 3) as usize;
                let want = [x * 8191 + y * 3, y * 16000 + x, 65535 - x * 7000].map(|v| v as u16);
                assert_eq!(s.data.u16s()[at..at + 3], want, "({x}, {y})");
            }
        }
    }

    /// `f` with a transparency mask (NewSubFileType `kind`: 4 the raw
    /// image's, 5 a preview's) chained after its last directory: an
    /// uncompressed strip of one 8-bit sample a pixel, `width` × `height`.
    fn with_mask(mut f: Vec<u8>, kind: u32, width: u32, height: u32, mask: &[u8]) -> Vec<u8> {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        let mut ifd = u32::from_le_bytes(f[4..8].try_into().unwrap()) as usize;
        let next = loop {
            let count = u16::from_le_bytes([f[ifd], f[ifd + 1]]) as usize;
            let next = ifd + 2 + 12 * count;
            match u32::from_le_bytes(f[next..next + 4].try_into().unwrap()) {
                0 => break next,
                at => ifd = at as usize,
            }
        };
        let strip_at = f.len() as u32;
        f.extend(mask);
        f.resize(f.len() + f.len() % 2, 0);
        let at = f.len() as u32;
        f[next..next + 4].copy_from_slice(&le32(at));
        let entries: [(u16, u16, Vec<u8>); 9] = [
            (254, 4, le32(kind)),
            (256, 4, le32(width)),
            (257, 4, le32(height)),
            (258, 3, le16(8)),
            (259, 3, le16(1)),
            (262, 3, le16(4)),
            (273, 4, le32(strip_at)),
            (278, 4, le32(height)),
            (279, 4, le32(mask.len() as u32)),
        ];
        f.extend(le16(entries.len() as u16));
        for (tag, kind, v) in entries {
            f.extend(le16(tag));
            f.extend(le16(kind));
            f.extend(le32(1));
            f.extend(v.iter().copied().chain([0; 4]).take(4));
        }
        f.extend([0; 4]);
        f
    }

    /// A panorama's transparency mask (Lightroom's, over the corners its
    /// stitch leaves empty) is read beside the image as coverage per stored
    /// pixel, past a preview's mask that comes first; one that doesn't fit
    /// the image is passed over, and the image still opens.
    #[test]
    fn a_transparency_mask_is_read_as_coverage() {
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let mut extra = linear_raw();
        extra.push((50717, 3, 3, le16s(&[4095, 4095, 4095])));
        let f = with_samples(dng(3, 2, &extra), &[100; 18]);
        let preview = with_mask(f.clone(), 5, 2, 1, &[0, 0]);
        let masked = with_mask(preview, 4, 3, 2, &[0, 255, 128, 255, 255, 0]);
        let info = crate::open(&masked).unwrap();
        let coverage = crate::transparency(&info, &masked, Cancel::NEVER).unwrap();
        assert_eq!(coverage, Some(vec![0, 255, 128, 255, 255, 0]));
        assert_eq!(
            decode(&masked).data.u16s(),
            decode(&f).data.u16s(),
            "the image is as before"
        );

        let none = crate::open(&f).unwrap();
        assert_eq!(crate::transparency(&none, &f, Cancel::NEVER).unwrap(), None);
        let wrong = with_mask(f, 4, 2, 2, &[0; 4]);
        let info = crate::open(&wrong).unwrap();
        assert_eq!(
            crate::transparency(&info, &wrong, Cancel::NEVER).unwrap(),
            None
        );
    }

    /// An infrared page as RAWmakase Scanner writes it over a 3 × 2 image,
    /// unless a field says otherwise.
    #[derive(Clone, Copy)]
    struct InfraredPage {
        kind: u32,
        description: &'static str,
        software: &'static str,
        size: (u32, u32),
        bits: u16,
        photometric: u16,
        /// Whether the samples are Deflate's, not uncompressed.
        deflate: bool,
        predictor: u16,
        /// How many of the samples' bytes the file holds, when not all.
        held: Option<usize>,
        /// The size of the one tile the page is stored as, when not a strip.
        tile: Option<(u32, u32)>,
        /// A RowInterleaveFactor or ColumnInterleaveFactor of 2, by its tag.
        interleaved: Option<u16>,
    }

    impl Default for InfraredPage {
        fn default() -> Self {
            Self {
                kind: super::INFRARED_PAGE,
                description: "Infrared",
                software: super::SCANNER,
                size: (3, 2),
                bits: 16,
                photometric: 1,
                deflate: false,
                predictor: 1,
                held: None,
                tile: None,
                interleaved: None,
            }
        }
    }

    /// The samples of a page's strip: 60000 falling by 7 a pixel.
    fn infrared_samples(n: u32) -> Vec<u16> {
        (0..n).map(|i| 60000 - 7 * i as u16).collect()
    }

    /// `f` with `page` chained after its last directory: one strip (or tile)
    /// of [`infrared_samples`], its texts stored before it.
    fn with_infrared(mut f: Vec<u8>, page: &InfraredPage) -> Vec<u8> {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        let mut ifd = u32::from_le_bytes(f[4..8].try_into().unwrap()) as usize;
        let next = loop {
            let count = u16::from_le_bytes([f[ifd], f[ifd + 1]]) as usize;
            let next = ifd + 2 + 12 * count;
            match u32::from_le_bytes(f[next..next + 4].try_into().unwrap()) {
                0 => break next,
                at => ifd = at as usize,
            }
        };
        f.resize(f.len() + f.len() % 2, 0);
        let (width, height) = page.size;
        let strip_at = f.len() as u32;
        // The samples as stored: a row's differences under predictor 2, and
        // a tile's rows padded to its size (unless cut short by `held`).
        let mut samples = infrared_samples(width * height);
        if page.predictor == 2 {
            for row in samples.chunks_mut(width as usize) {
                for i in (1..row.len()).rev() {
                    row[i] = row[i].wrapping_sub(row[i - 1]);
                }
            }
        }
        if let (Some((tw, th)), None) = (page.tile, page.held) {
            let mut padded = vec![0; (tw * th) as usize];
            for (y, row) in samples.chunks(width as usize).enumerate() {
                padded[y * tw as usize..][..row.len()].copy_from_slice(row);
            }
            samples = padded;
        }
        let mut strip: Vec<u8> = match page.bits {
            16 => samples.iter().flat_map(|v| v.to_le_bytes()).collect(),
            _ => vec![200; (width * height) as usize],
        };
        strip.truncate(page.held.unwrap_or(strip.len()));
        if page.deflate {
            strip = miniz_oxide::deflate::compress_to_vec_zlib(&strip, 6);
        }
        f.extend(&strip);
        f.resize(f.len() + f.len() % 2, 0);
        let text = |f: &mut Vec<u8>, v: &str| {
            let at = f.len() as u32;
            f.extend(v.as_bytes());
            f.push(0);
            f.resize(f.len() + f.len() % 2, 0);
            (v.len() as u32 + 1, le32(at))
        };
        let description = text(&mut f, page.description);
        let software = text(&mut f, page.software);
        let at = f.len() as u32;
        f[next..next + 4].copy_from_slice(&le32(at));
        let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
            (254, 4, 1, le32(page.kind)),
            (256, 4, 1, le32(width)),
            (257, 4, 1, le32(height)),
            (258, 3, 1, le16(page.bits)),
            (259, 3, 1, le16(if page.deflate { 8 } else { 1 })),
            (262, 3, 1, le16(page.photometric)),
            (270, 2, description.0, description.1),
            (305, 2, software.0, software.1),
            (317, 3, 1, le16(page.predictor)),
        ];
        let length = le32(strip.len() as u32);
        entries.extend(match page.tile {
            Some((tw, th)) => [
                (322, 4, 1, le32(tw)),
                (323, 4, 1, le32(th)),
                (324, 4, 1, le32(strip_at)),
                (325, 4, 1, length),
            ]
            .to_vec(),
            None => [
                (273, 4, 1, le32(strip_at)),
                (278, 4, 1, le32(height)),
                (279, 4, 1, length),
            ]
            .to_vec(),
        });
        entries.extend(page.interleaved.map(|tag| (tag, 4, 1, le32(2))));
        entries.sort_by_key(|e| e.0);
        f.extend(le16(entries.len() as u16));
        for (tag, kind, count, v) in entries {
            f.extend(le16(tag));
            f.extend(le16(kind));
            f.extend(le32(count));
            f.extend(v.iter().copied().chain([0; 4]).take(4));
        }
        f.extend([0; 4]);
        f
    }

    /// A 3 × 2 scan of 16-bit linear RGB whose first directory names
    /// `software`.
    fn scan(software: &str) -> Vec<u8> {
        let le16s = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let mut extra = linear_raw();
        extra.push((50717, 3, 3, le16s(&[65535; 3])));
        let name = [software.as_bytes(), &[0]].concat();
        extra.push((305, 2, name.len() as u32, name));
        let samples: Vec<u16> = (0..18).map(|i| 1000 + 97 * i).collect();
        with_samples(dng(3, 2, &extra), &samples)
    }

    /// The infrared page RAWmakase Scanner chains after a scan's linear RGB
    /// is read beside the image, sample for sample; the image decodes as it
    /// does without the page.
    #[test]
    fn a_scanners_infrared_page_is_read_beside_the_image() {
        let plain = scan(super::SCANNER);
        let f = with_infrared(plain.clone(), &InfraredPage::default());
        let info = crate::open(&f).unwrap();
        assert!(crate::has_infrared(&info));
        assert_eq!(
            crate::infrared(&info, &f, Cancel::NEVER).unwrap(),
            Some(infrared_samples(6))
        );
        assert_eq!(decode(&f).data.u16s(), decode(&plain).data.u16s());
        assert_eq!(crate::transparency(&info, &f, Cancel::NEVER).unwrap(), None);
        assert!(info.previews.is_empty(), "the page is no preview");

        let info = crate::open(&plain).unwrap();
        assert!(!crate::has_infrared(&info));
        assert_eq!(crate::infrared(&info, &plain, Cancel::NEVER).unwrap(), None);
    }

    /// No other page is infrared: a transparency mask's or a plain page's
    /// `NewSubFileType`, another description or program, a page of another
    /// size (never resampled), depth or photometric interpretation, two
    /// pages, or any page of a file another program wrote. Each opens as the
    /// image it is, without a plane.
    #[test]
    fn no_other_page_is_a_scanners_infrared() {
        let page = InfraredPage::default();
        let pages = [
            (
                "a transparency mask's type",
                InfraredPage { kind: 4, ..page },
            ),
            ("a plain page", InfraredPage { kind: 0, ..page }),
            (
                "the private bit with a mask's",
                InfraredPage {
                    kind: super::INFRARED_PAGE | 4,
                    ..page
                },
            ),
            (
                "another description",
                InfraredPage {
                    description: "infrared",
                    ..page
                },
            ),
            (
                "a longer description",
                InfraredPage {
                    description: "Infrared channel",
                    ..page
                },
            ),
            (
                "another program's page",
                InfraredPage {
                    software: "RAWmakase Scanner 2",
                    ..page
                },
            ),
            (
                "another size",
                InfraredPage {
                    size: (2, 2),
                    ..page
                },
            ),
            ("8 bits", InfraredPage { bits: 8, ..page }),
            (
                "white is zero",
                InfraredPage {
                    photometric: 0,
                    ..page
                },
            ),
        ];
        let plain = scan(super::SCANNER);
        for (what, page) in pages {
            let f = with_infrared(plain.clone(), &page);
            let info = crate::open(&f).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(!crate::has_infrared(&info), "{what}");
            assert_eq!(
                crate::infrared(&info, &f, Cancel::NEVER).unwrap(),
                None,
                "{what}"
            );
            assert_eq!(decode(&f).data.u16s(), decode(&plain).data.u16s(), "{what}");
        }
        let twice = with_infrared(with_infrared(plain, &page), &page);
        assert!(
            !crate::has_infrared(&crate::open(&twice).unwrap()),
            "two pages"
        );
        for software in [
            "SilverFast 9.2.9",
            "RAWmakase Scanner 2",
            "rawmakase scanner",
        ] {
            let f = with_infrared(scan(software), &page);
            assert!(
                !crate::has_infrared(&crate::open(&f).unwrap()),
                "{software}"
            );
        }
    }

    /// A page stored another way than the reader undoes is no plane:
    /// uncompressed with horizontal differences, which only Deflate's are
    /// undone for, with its rows or columns apart, or in a tile far larger than the image, which is decoded
    /// whole. A small scan's padded tile, Deflate, and Deflate's differences
    /// are read.
    #[test]
    fn an_infrared_page_stored_another_way_is_not_read() {
        let page = InfraredPage::default();
        let plain = scan(super::SCANNER);
        let pages = [
            (
                "uncompressed differences",
                InfraredPage {
                    predictor: 2,
                    ..page
                },
            ),
            (
                "rows apart",
                InfraredPage {
                    interleaved: Some(50975),
                    ..page
                },
            ),
            (
                "columns apart",
                InfraredPage {
                    interleaved: Some(52547),
                    ..page
                },
            ),
            (
                "a tile of a size the image isn't",
                InfraredPage {
                    tile: Some((40000, 40000)),
                    held: Some(0),
                    ..page
                },
            ),
        ];
        for (what, page) in pages {
            let f = with_infrared(plain.clone(), &page);
            let info = crate::open(&f).unwrap();
            assert!(!crate::has_infrared(&info), "{what}");
            assert_eq!(decode(&f).data.u16s(), decode(&plain).data.u16s(), "{what}");
        }
        // A padded tile of a small scan is read.
        let tiled = InfraredPage {
            tile: Some((16, 16)),
            ..page
        };
        let differences = InfraredPage {
            deflate: true,
            predictor: 2,
            ..page
        };
        let deflate = InfraredPage {
            deflate: true,
            ..page
        };
        for (what, page) in [
            ("a padded tile", tiled),
            ("Deflate", deflate),
            ("Deflate differences", differences),
        ] {
            let f = with_infrared(plain.clone(), &page);
            let info = crate::open(&f).unwrap();
            assert_eq!(
                crate::infrared(&info, &f, Cancel::NEVER).unwrap(),
                Some(infrared_samples(6)),
                "{what}"
            );
        }
    }

    /// A marked page the raw image's directory names in its SubIFDs, not
    /// chained after it, is no plane, and takes none from one that is.
    #[test]
    fn a_nested_infrared_page_is_not_read() {
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        let name = [super::SCANNER.as_bytes(), &[0]].concat();
        let mut extra = linear_raw();
        extra.push((305, 2, name.len() as u32, name));
        extra.push((330, 4, 1, le32(0)));
        let samples: Vec<u16> = (0..18).map(|i| 1000 + 97 * i).collect();
        let page = InfraredPage::default();
        let mut f = with_infrared(with_samples(dng(3, 2, &extra), &samples), &page);
        // The chain's link to the page becomes the SubIFDs entry's offset.
        let u16_at = |f: &[u8], at: usize| u16::from_le_bytes([f[at], f[at + 1]]);
        let ifd = u32::from_le_bytes(f[4..8].try_into().unwrap()) as usize;
        let count = u16_at(&f, ifd) as usize;
        let link = ifd + 2 + 12 * count;
        let subs = (0..count)
            .map(|i| ifd + 2 + 12 * i)
            .find(|&at| u16_at(&f, at) == 330)
            .unwrap();
        f.copy_within(link..link + 4, subs + 8);
        f[link..link + 4].fill(0);
        let t = super::TiffFile::parse(&f, 0).unwrap();
        assert!(t.ifds.len() == 2 && t.ifds[1].nested);
        assert!(!crate::has_infrared(&crate::open(&f).unwrap()));

        let both = with_infrared(f, &page);
        let info = crate::open(&both).unwrap();
        assert_eq!(
            crate::infrared(&info, &both, Cancel::NEVER).unwrap(),
            Some(infrared_samples(6))
        );
    }

    /// A page whose strip holds fewer samples than the image is an error,
    /// uncompressed or Deflate: zeros in their place would be dust.
    #[test]
    fn a_truncated_infrared_page_is_an_error() {
        for deflate in [false, true] {
            for held in [0, 6, 11] {
                let page = InfraredPage {
                    deflate,
                    held: Some(held),
                    ..InfraredPage::default()
                };
                let f = with_infrared(scan(super::SCANNER), &page);
                let info = crate::open(&f).unwrap();
                assert!(
                    crate::infrared(&info, &f, Cancel::NEVER).is_err(),
                    "{held} bytes, Deflate {deflate}"
                );
            }
        }
    }

    /// Only a scan of 16-bit linear RGB has a plane: a monochrome scan's
    /// marked page isn't read (silver film blocks the infrared).
    #[test]
    fn a_monochrome_scans_marked_page_is_not_read() {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let name = [super::SCANNER.as_bytes(), &[0]].concat();
        let extra = [(262, 3, 1, le16(34892)), (305, 2, name.len() as u32, name)];
        let f = with_infrared(dng(3, 2, &extra), &InfraredPage::default());
        let info = crate::open(&f).unwrap();
        assert!(info.monochrome);
        assert!(!crate::has_infrared(&info));
    }

    /// Linear raw of one sample (monochrome sensors, film scanners) opens
    /// without a CFA as a monochrome image of one sample a pixel, its levels
    /// kept as the sensor's. Its color is neutral whatever the file or the
    /// camera table says: camera RGB is linear sRGB (an identity to sRGB,
    /// daylight 1) and it has no white balance as shot.
    #[test]
    fn monochrome_linear_raw_opens_as_one_neutral_sample() {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let text = |s: &str| {
            let mut v = s.as_bytes().to_vec();
            v.push(0);
            (v.len() as u32, v)
        };
        let (make_n, make) = text("Canon");
        let (model_n, model) = text("Canon EOS 5D Mark IV");
        let extra = [
            (262, 3, 1, le16(34892)),
            (271, 2, make_n, make),
            (272, 2, model_n, model),
            (50714, 3, 1, le16(220)),
            (50717, 3, 1, le16(16383)),
            (50721, 10, 9, rationals(&[2, 0, 0, 0, 1, 0, 0, 0, 1], 1)),
            (50728, 5, 3, rationals(&[1, 2, 4], 4)),
        ];
        let f = dng(2, 1, &extra);
        let info = crate::open(&f).unwrap();
        assert!(info.monochrome && info.cfa.is_none());
        assert_eq!(info.cam_mul, [1.; 4]);
        assert_eq!(info.pre_mul, [1.; 4]);
        assert_eq!(info.rgb_cam, [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
        // XYZ to camera is XYZ to linear sRGB: D65's white is R = G = B = 1.
        let d65 = [0.95047f32, 1., 1.08883];
        for row in info.cam_xyz {
            let v: f32 = row.iter().zip(d65).map(|(a, b)| a * b).sum();
            assert!((v - 1.).abs() < 1e-4, "{:?}", info.cam_xyz);
        }
        let s = decode(&with_samples(f, &[220, 8301]));
        assert_eq!((s.channels, s.data.u16s()), (1, &[220, 8301][..]));
        assert_eq!((s.black, s.white), ([220; 4], 16383));
        // A CFA DNG of one sample is still a mosaic.
        assert!(!crate::open(&dng(2, 2, &extra[1..])).unwrap().monochrome);
    }

    /// Linear raw in separate planes is refused, with a message that says
    /// so.
    #[test]
    fn unsupported_linear_raw_is_named() {
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let error = |extra: &[Entry]| crate::open(&dng(2, 1, extra)).unwrap_err().to_string();
        let mut planar = linear_raw();
        planar.push((284, 3, 1, le16(2)));
        assert!(error(&planar).contains("planes"));
    }

    /// The matrix at D65: a D65 calibration's, else interpolated in inverse
    /// temperature between A (2856 K) and D75 (7504 K), else the nearer of
    /// two on one side of D65 (Leica's A and D50: D50's).
    #[test]
    fn colour_matrix_is_taken_at_d65() {
        let ones = Some(vec![1.; 9]);
        let zeros = Some(vec![0.; 9]);
        let at = |ill: [u32; 2]| {
            super::d65_matrix([ones.clone(), zeros.clone()], ill.map(Some)).unwrap()[0][0]
        };
        assert_eq!(at([21, 17]), 1.);
        assert_eq!(at([17, 21]), 0.);
        assert!((at([17, 22]) - 0.094_473_84).abs() < 1e-6);
        assert_eq!(at([17, 23]), 0.);
        assert_eq!(at([20, 17]), 1.);
        // Unknown light: the first; one matrix: that one.
        assert_eq!(at([0, 21]), 1.);
        assert_eq!(
            super::d65_matrix([None, zeros.clone()], [Some(17), Some(21)]).unwrap()[0][0],
            0.
        );
    }

    /// The default crop starts on even rows and columns; one from the
    /// sensor's corner is none. DefaultUserCrop's fractions of it give the
    /// aspect-ratio crop, its edges on the even rows and columns inside.
    #[test]
    fn default_and_user_crops() {
        let le32s = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let crop = |o: [i32; 2], s: [i32; 2], user: Option<[i32; 4]>| {
            let mut extra = vec![
                (50829, 4, 4, le32s(&[2, 4, 102, 204])),
                (50719, 5, 2, rationals(&o, 1)),
                (50720, 5, 2, rationals(&s, 1)),
            ];
            if let Some(u) = user {
                extra.push((51125, 5, 4, rationals(&u, 100)));
            }
            let info = crate::open(&dng(210, 104, &extra)).unwrap();
            (info.frame, info.aspect)
        };
        let none = [crate::UNSET, crate::UNSET, 0, 0];
        // Active area (4, 2) + (3, 5): (7, 7) → (8, 8), the far edges kept.
        assert_eq!(crop([3, 5], [190, 90], None), ([8, 8, 189, 89], none));
        // From the sensor's corner: none (an active area at the corner).
        let info = crate::open(&dng(
            8,
            4,
            &[
                (50719, 5, 2, rationals(&[0, 0], 1)),
                (50720, 5, 2, rationals(&[6, 4], 1)),
            ],
        ))
        .unwrap();
        assert_eq!(info.frame, none);
        // Columns 10%–90%, rows 25%–75% of the crop (8, 8, 100, 80):
        // 18 to 98, 28 to 68.
        let user = Some([25, 10, 75, 90]);
        assert_eq!(crop([4, 6], [100, 80], user).1, [18, 28, 80, 40]);
        // Odd edges move inside: 8 + 15.5 → 24, 8 + 34.5 → 42.
        let user = Some([0, 31, 100, 69]);
        assert_eq!(crop([4, 6], [50, 80], user).1, [24, 8, 18, 80]);
    }

    /// A Fujifilm DNG's dynamic range and exposure bias come from the maker
    /// note and RAF header Adobe keeps in DNGPrivateData.
    #[test]
    fn fujifilm_facts_come_from_adobe_private_data() {
        let mut note = b"FUJIFILM".to_vec();
        note.extend(12u32.to_le_bytes());
        note.extend(1u16.to_le_bytes());
        note.extend([0x03, 0x14, 3, 0, 1, 0, 0, 0, 100, 0, 0, 0]);
        let mut makn = b"II\0\0\0\0".to_vec();
        makn.extend(note);
        let mut dir = 1u32.to_be_bytes().to_vec();
        dir.extend([0x96, 0x50, 0, 4, 0xff, 0xb8, 0, 100]);
        let mut raf = b"MM".to_vec();
        raf.extend(4u32.to_be_bytes());
        raf.extend(b"0201");
        raf.extend((dir.len() as u32).to_be_bytes());
        raf.extend(dir);
        let mut private = b"Adobe\0".to_vec();
        for (name, data) in [(b"MakN", makn), (b"RAF ", raf)] {
            private.extend(name);
            private.extend((data.len() as u32).to_be_bytes());
            private.extend(data);
        }
        let f = dng(2, 1, &[(50740, 1, private.len() as u32, private.clone())]);
        let info = crate::open(&f).unwrap();
        assert_eq!(
            (info.fuji_dynamic_range, info.fuji_exposure_shift),
            (100, -0.72)
        );
        for n in 0..private.len() {
            let _ = super::adobe_record(&private[..n], *b"RAF ");
        }
    }

    /// AsShotWhiteXY's neutral: the calibration (here an identity
    /// ColorMatrix scaled by AnalogBalance 1, 2, 1) times the white's XYZ;
    /// D65's (0.31271, 0.32902) is X 0.95043, Z 1.08890.
    #[test]
    fn as_shot_white_xy_gives_the_neutral() {
        let identity = rationals(&[1, 0, 0, 0, 1, 0, 0, 0, 1], 1);
        let f = dng(
            2,
            1,
            &[
                (50721, 10, 9, identity),
                (50727, 5, 3, rationals(&[1, 2, 1], 1)),
                (50729, 5, 2, rationals(&[31271, 32902], 100_000)),
                (50778, 3, 1, 21u16.to_le_bytes().to_vec()),
            ],
        );
        let info = crate::open(&f).unwrap();
        let (x, y) = (0.31271, 0.32902);
        let want = [y / x, 0.5, y / (1. - x - y)];
        for (got, want) in info.cam_mul.iter().zip(want) {
            assert!((f64::from(*got) - want).abs() < 1e-6, "{:?}", info.cam_mul);
        }
    }

    /// A DNG without Make and Model is named by its UniqueCameraModel.
    #[test]
    fn names_come_from_unique_camera_model_without_make_and_model() {
        let unique = b"Blackmagic Pocket Cinema Camera 4K\0".to_vec();
        let f = dng(2, 1, &[(50708, 2, unique.len() as u32, unique)]);
        let info = crate::open(&f).unwrap();
        assert_eq!(
            [info.make.as_str(), info.model.as_str()],
            ["Blackmagic", "Pocket Cinema Camera 4K"]
        );
        assert_eq!(info.normalized_make, "");
    }

    /// Whole levels stay the file's.
    #[test]
    fn whole_levels_stay_levels() {
        let f = dng(
            2,
            1,
            &[
                (50714, 5, 1, rationals(&[64], 1)),
                (50717, 3, 1, 1023u16.to_le_bytes().to_vec()),
            ],
        );
        let s = decode(&with_samples(f, &[63, 700]));
        assert_eq!(s.data.u16s(), [63, 700]);
        assert_eq!((s.black, s.white), ([64; 4], 1023));
    }

    #[test]
    fn decodes_floats() {
        assert_eq!(super::half(0x3c00), 1.);
        assert_eq!(super::half(0xc000), -2.);
        assert_eq!(super::half(0x0001), 2f32.powi(-24));
        // 24-bit: 1.5 is exponent 63, mantissa 0x8000.
        assert_eq!(super::fp24([63, 0x80, 0]), 1.5);
        assert_eq!(super::fp24([0x80 | 64, 0, 0]), -2.);
        // Kept as they are, NaN as 0; linear values clipped to 0–1.
        let mut out = Vec::new();
        let bytes: Vec<u8> = [2358.53f32, -1., f32::NAN]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        super::floats(&bytes, 32, 4, true, &mut out).unwrap();
        assert_eq!(out, [2358.53, -1., 0., 0.]);
        use super::Linear;
        assert_eq!(<f32 as Linear>::linear(1e9), 1.);
        assert_eq!(<f32 as Linear>::linear(-0.5), 0.);
        assert_eq!(<f32 as Linear>::linear(f64::NAN), 0.);
        assert_eq!(<f32 as Linear>::linear(0.25), 0.25);
    }

    #[test]
    fn undoes_the_floating_point_predictor() {
        // Two big-endian 16-bit samples per row, written as byte planes
        // (high bytes, then low) and differenced two bytes apart.
        let samples = [[0x1234u16, 0x5678], [0x9abc, 0xdef0]];
        let mut bytes = Vec::new();
        for row in samples {
            let mut plane: Vec<u8> = row.iter().map(|v| (v >> 8) as u8).collect();
            plane.extend(row.iter().map(|v| *v as u8));
            let mut coded = plane.clone();
            for i in 2..plane.len() {
                coded[i] = plane[i].wrapping_sub(plane[i - 2]);
            }
            bytes.extend(coded);
        }
        super::unpredict_float(&mut bytes, 2, 1, 2, 34894).unwrap();
        let back: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_be_bytes(*b))
            .collect();
        assert_eq!(back, [0x1234, 0x5678, 0x9abc, 0xdef0]);
    }

    /// GoPro's GPRs code their tiles in VC5 (compression 9): they open, with
    /// their header facts, and only their sensor data is unsupported.
    #[test]
    fn nikon_fuji_and_pentax_dngs_propagate_camera_look() {
        // 1. Nikon DNG: Adobe\0MakN containing Nikon\0 TIFF with 0x0023 v0310.
        let mut pc = b"0310\x00\x01\x02\x03MONOCHROME".to_vec();
        pc.resize(28, 0);
        let mut nikon_note = b"Nikon\0\x02\x10\0\0MM\0\x2a\0\0\0\x08".to_vec();
        nikon_note.extend(1u16.to_be_bytes());
        nikon_note.extend(0x0023u16.to_be_bytes());
        nikon_note.extend(7u16.to_be_bytes());
        nikon_note.extend((pc.len() as u32).to_be_bytes());
        nikon_note.extend(26u32.to_be_bytes());
        nikon_note.extend(0u32.to_be_bytes());
        nikon_note.extend(&pc);
        let mut nikon_priv = b"Adobe\0MakN".to_vec();
        nikon_priv.extend((nikon_note.len() as u32 + 6).to_be_bytes());
        nikon_priv.extend(b"MM\0\0\x01\0");
        nikon_priv.extend(&nikon_note);
        let nikon_dng = dng(4, 2, &[(50740, 1, nikon_priv.len() as u32, nikon_priv)]);
        assert_eq!(
            crate::open(&nikon_dng).unwrap().camera_look.as_deref(),
            Some("Monochrome")
        );

        // 2. Fujifilm DNG: Adobe\0MakN containing FUJIFILM maker note with FilmMode 0x1401 = Classic Chrome.
        let mut fuji_note = b"FUJIFILM".to_vec();
        fuji_note.extend(12u32.to_le_bytes());
        fuji_note.extend(1u16.to_le_bytes());
        fuji_note.extend(0x1401u16.to_le_bytes());
        fuji_note.extend(3u16.to_le_bytes());
        fuji_note.extend(1u32.to_le_bytes());
        fuji_note.extend(0x0600u16.to_le_bytes());
        fuji_note.extend([0, 0]);
        let mut fuji_priv = b"Adobe\0MakN".to_vec();
        fuji_priv.extend((fuji_note.len() as u32 + 6).to_be_bytes());
        fuji_priv.extend(b"II\0\0\0\0");
        fuji_priv.extend(&fuji_note);
        let fuji_dng = dng(4, 2, &[(50740, 1, fuji_priv.len() as u32, fuji_priv)]);
        assert_eq!(
            crate::open(&fuji_dng).unwrap().camera_look.as_deref(),
            Some("Classic Chrome")
        );

        // 3. Pentax / Ricoh DNG: PENTAX \0II maker note in DNGPrivateData with ImageTone 0x004F = Positive Film.
        let mut pentax_priv = b"PENTAX \0II".to_vec();
        pentax_priv.extend(1u16.to_le_bytes());
        pentax_priv.extend(0x004fu16.to_le_bytes());
        pentax_priv.extend(3u16.to_le_bytes());
        pentax_priv.extend(1u32.to_le_bytes());
        pentax_priv.extend(262u16.to_le_bytes());
        pentax_priv.extend([0, 0]);
        pentax_priv.extend(0u32.to_le_bytes());
        let pentax_dng = dng(4, 2, &[(50740, 1, pentax_priv.len() as u32, pentax_priv)]);
        assert_eq!(
            crate::open(&pentax_dng).unwrap().camera_look.as_deref(),
            Some("Positive Film")
        );
    }

    #[test]
    fn vc5_dngs_open_but_do_not_decode() {
        let f = dng(4, 2, &[(259, 3, 1, 9u16.to_le_bytes().to_vec())]);
        let info = crate::open(&f).unwrap();
        assert_eq!(info.variant, crate::Variant::DngVc5);
        assert_eq!([info.width, info.height], [4, 2]);
        let error = crate::decode(&info, &f, Cancel::NEVER).unwrap_err();
        assert!(
            matches!(&error, crate::Error::Unsupported(m) if m.contains("VC5")),
            "{error}"
        );
    }

    #[test]
    fn deflate_tiles_keep_byte_order_and_precision() {
        use miniz_oxide::deflate::compress_to_vec_zlib;
        let le16 = |v: u16| v.to_le_bytes().to_vec();
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        // A 4 × 1 image in one 4 × 1 tile; `data` is the tile before Deflate.
        let file = |bps: u16, format: u16, predictor: u16, data: &[u8]| {
            let tile = compress_to_vec_zlib(data, 6);
            let mut f = dng(
                4,
                1,
                &[
                    (258, 3, 1, le16(bps)),
                    (259, 3, 1, le16(8)),
                    (317, 3, 1, le16(predictor)),
                    (339, 3, 1, le16(format)),
                    (322, 4, 1, le32(4)),
                    (323, 4, 1, le32(1)),
                    (324, 4, 1, le32(0)),
                    (325, 4, 1, le32(tile.len() as u32)),
                ],
            );
            // The tile goes last; its offset entry (inline) is set to it.
            let at = f.len() as u32;
            let count = usize::from(u16::from_le_bytes([f[8], f[9]]));
            let entry = (0..count)
                .map(|i| 10 + 12 * i)
                .find(|&e| u16::from_le_bytes([f[e], f[e + 1]]) == 324)
                .unwrap();
            f[entry + 8..entry + 12].copy_from_slice(&at.to_le_bytes());
            f.extend(&tile);
            f
        };
        let decode = |f: Vec<u8>| {
            let info = crate::open(&f).unwrap();
            crate::decode(&info, &f, Cancel::NEVER).unwrap().data
        };
        // Little-endian floats with no predictor keep the file's byte order
        // and their fractions (under the default white, 1.0).
        let floats: Vec<u8> = [0.5f32, 0.25, 2f32.powi(-20), 0.123_456_7]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(
            decode(file(32, 3, 1, &floats)).f32s(),
            [0.5, 0.25, 2f32.powi(-20), 0.123_456_7]
        );
        // 8-bit horizontal differences wrap at 8 bits: 250, then +10 is 4.
        assert_eq!(
            decode(file(8, 1, 2, &[250, 10, 0, 1])).u16s(),
            [250, 4, 4, 5]
        );
    }

    #[test]
    fn hostile_sizes_are_errors_not_panics() {
        let le32 = |v: u32| v.to_le_bytes().to_vec();
        let rational = |n: u32| [n.to_le_bytes(), 1u32.to_le_bytes()].concat();
        let cases: Vec<Vec<Entry>> = vec![
            // Tiles of the largest size.
            vec![
                (322, 4, 1, le32(u32::MAX)),
                (323, 4, 1, le32(u32::MAX)),
                (324, 4, 1, le32(8)),
                (325, 4, 1, le32(8)),
            ],
            // A black pattern of 65536 × 65536.
            vec![(50713, 4, 2, [le32(65536), le32(65536)].concat())],
            // A default crop beyond the sensor.
            vec![
                (50719, 5, 2, [rational(u32::MAX), rational(0)].concat()),
                (50720, 5, 2, [rational(4), rational(2)].concat()),
            ],
        ];
        for extra in cases {
            let f = dng(4, 2, &extra);
            if let Ok(info) = crate::open(&f) {
                let _ = crate::decode(&info, &f, Cancel::NEVER);
            }
        }
    }
}
