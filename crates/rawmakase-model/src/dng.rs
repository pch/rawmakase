//! Rendering hints that a DNG carries for its raw image, as Lightroom uses them:
//! the embedded camera profile, BaselineExposure, the default crop, and the
//! FixVignetteRadial (OpcodeList2 and 3), and GainMap and WarpRectilinear (OpcodeList3)
//! lens corrections.
use crate::{
    optics::{GainGrid, LensCorrection, Radial},
    tiff::{Entry, Tiff},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Cursor, Read, Seek},
    path::Path,
};

#[derive(Default)]
pub struct Dng {
    pub baseline_exposure: Option<f32>,
    pub neutral_calibration: Option<crate::camera_data::NeutralCalibration>,
    pub profile_calibration_signature: Option<String>,
    /// Left, top, width, height, relative to the active area.
    pub crop: Option<[u32; 4]>,
    /// DefaultUserCrop as `[left, top, right, bottom]` fractions of the default crop:
    /// the crop Camera Raw starts from, such as the camera's aspect ratio.
    pub user_crop: Option<[f32; 4]>,
    /// The profile tags, rewritten as a standalone DCP: the embedded camera
    /// profile when they make one, else at least the file's color matrices.
    /// `None` when IFD0 has no color tags (color or forward matrices, tables).
    pub profile: Option<Vec<u8>>,
    /// Profile tags are there but one could not be read (an offset past the end):
    /// `profile` is then `None`, which must not read as no profile.
    pub profile_unreadable: bool,
    pub lens: Option<LensCorrection>,
    /// Whether the DNG's embedded XMP sets `aux:DistortionCorrectionAlreadyApplied="True"`,
    /// as merged panorama DNGs do once the stitch has undone lens distortion.
    pub distortion_correction_already_applied: bool,
}

/// IFD0 tags that make up an embedded camera profile, in DCP form.
const PROFILE_TAGS: &[u16] = &[
    50708, // UniqueCameraModel
    50721, 50722, // ColorMatrix1/2
    50778, 50779, // CalibrationIlluminant1/2
    50932, // ProfileCalibrationSignature
    50936, // ProfileName
    50937, 50938, 50939, // ProfileHueSatMap dims, data 1/2
    50940, // ProfileToneCurve
    50941, // ProfileEmbedPolicy
    50942, // ProfileCopyright
    50964, 50965, // ForwardMatrix1/2
    50981, 50982, // ProfileLookTable dims, data
    51107, 51108, // ProfileHueSatMapEncoding, ProfileLookTableEncoding
    51109, // BaselineExposureOffset
    51110, // DefaultBlackRender
];

/// `None` unless the file is a DNG.
pub fn read(path: &Path) -> Option<Dng> {
    read_from(File::open(path).ok()?)
}

/// `None` unless `bytes` hold a DNG.
pub fn read_bytes(bytes: &[u8]) -> Option<Dng> {
    read_from(Cursor::new(bytes))
}

fn read_from<R: Read + Seek>(reader: R) -> Option<Dng> {
    let mut t = Tiff::open(reader, 0)?;
    let ifd0 = t.ifd(t.first)?;
    ifd0.get(&50706)?; // DNGVersion
    let profile = profile_tags(&mut t, &ifd0);
    let mut dng = Dng {
        baseline_exposure: ifd0
            .get(&50730)
            .and_then(|e| t.numbers(e))
            .and_then(|v| v.first().copied())
            .filter(|v| v.is_finite() && v.abs() <= 5.),
        profile_unreadable: profile.is_err(),
        profile: profile.unwrap_or_default(),
        profile_calibration_signature: ifd0
            .get(&50932)
            .and_then(|entry| String::from_utf8(t.raw(entry)?).ok())
            .map(|value| value.trim_end_matches('\0').to_owned()),
        distortion_correction_already_applied: ifd0
            .get(&700)
            .filter(|e| {
                matches!(
                    e.kind,
                    crate::tiff::kind::BYTE
                        | crate::tiff::kind::UNDEFINED
                        | crate::tiff::kind::ASCII
                )
            })
            .and_then(|entry| t.raw(entry))
            .is_some_and(|xmp| xmp_distortion_correction_already_applied(&xmp)),
        ..Default::default()
    };
    let vignette_limit = ifd0
        .get(&50708)
        .and_then(|entry| String::from_utf8(t.raw(entry)?).ok())
        .and_then(|model| vignette_limit(model.trim_end_matches('\0')));
    // The full-resolution raw image is the SubIFD (or IFD0) with NewSubfileType 0.
    let mut candidates = vec![ifd0];
    if let Some(subs) = candidates[0].get(&330).and_then(|e| t.offsets(e)) {
        for offset in subs.into_iter().take(16) {
            if let Some(ifd) = t.ifd(offset) {
                candidates.push(ifd);
            }
        }
    }
    // Strips or tiles, and NewSubfileType 0 (the main image) when recorded.
    let at = candidates.iter().position(|ifd| {
        (ifd.contains_key(&273) || ifd.contains_key(&324))
            && ifd
                .get(&254)
                .is_none_or(|e| t.numbers(e).is_some_and(|v| v.first() == Some(&0.)))
    })?;
    // Linear raw's AnalogBalance is the decoder's, applied apart
    // (`Metadata::dng_analog_balance`); a mosaic's keeps its calibration out.
    let linear = candidates[at]
        .get(&262)
        .and_then(|e| t.numbers(e))
        .is_some_and(|v| v.first() == Some(&34892.));
    dng.neutral_calibration = neutral_calibration(&mut t, &candidates[0], linear);
    let raw = candidates.swap_remove(at);
    let pair = |t: &mut Tiff<R>, tag| -> Option<[u32; 2]> {
        let v = t.numbers(raw.get(&tag)?)?;
        (v.len() == 2 && v.iter().all(|x| x.is_finite() && *x >= 0.))
            .then(|| [v[0].round() as u32, v[1].round() as u32])
    };
    if let (Some(origin), Some(size)) = (pair(&mut t, 50719), pair(&mut t, 50720)) {
        dng.crop = Some([origin[0], origin[1], size[0], size[1]]);
    }
    // Top, left, bottom, right.
    if let Some(&[top, left, bottom, right]) = raw
        .get(&51125)
        .and_then(|e| t.numbers(e))
        .as_deref()
        .filter(|v| v.iter().all(|x| (0. ..=1.).contains(x)))
        && right - left >= 0.01
        && bottom - top >= 0.01
    {
        dng.user_crop = Some([left, top, right, bottom]);
    }
    // OpcodeList2 and 3 apply to the active area (or the whole stored image), which
    // their optical centres are fractions of, whose size OpcodeList3's GainMaps must
    // cover and which the decoder decodes.
    let area = raw.get(&50829).and_then(|e| t.numbers(e));
    let size = match area.as_deref() {
        Some(&[top, left, bottom, right]) if bottom > top && right > left => {
            Some([(bottom - top) as u32, (right - left) as u32])
        }
        _ => {
            let dim = |t: &mut Tiff<R>, tag| Some(*t.numbers(raw.get(&tag)?)?.first()? as u32);
            dim(&mut t, 257).zip(dim(&mut t, 256)).map(|(h, w)| [h, w])
        }
    };
    let frame = size.map(|[h, w]| [w as f32, h as f32]);
    let list2 = raw.get(&51009).and_then(|e| t.raw(e));
    let list3 = raw.get(&51022).and_then(|e| t.raw(e));
    let (warp_at, warp) = (list3.as_deref()).map_or((None, None), |b| read_warp(b, frame));
    // The decoder leaves OpcodeList2's FixVignetteRadials to this correction. Phones
    // and drones write theirs in OpcodeList3 instead (iPhones alone, DJI drones ahead
    // of the warp and the GainMap), which Camera Raw applies just the same. Each is
    // kept with whether OpcodeList3 held it.
    let vignettes: Vec<(Radial, [f32; 2], bool)> = (list2.iter())
        .flat_map(|b| opcodes(b, 3).into_iter().map(|p| (p, false)))
        .chain(
            list3
                .iter()
                .flat_map(|b| vignettes_before(b, warp_at).into_iter().map(|p| (p, true))),
        )
        .filter_map(|(p, third)| vignette(&p, frame, vignette_limit).map(|(v, c)| (v, c, third)))
        .collect();
    let gain_map = list3
        .as_deref()
        .zip(size)
        .and_then(|(b, size)| gain_grid(b, size, warp_at));
    // One centre for the correction: the warp's, which moves the image. A vignette
    // centred elsewhere (no file seen) is left out rather than moved.
    let centre = match (&warp, vignettes.first()) {
        (Some(((_, _, c), _)), _) | (None, Some((_, c, _))) => *c,
        (None, None) => LensCorrection::image_centre(),
    };
    // Vignettes about that centre multiply, as applying each opcode in turn does. A
    // product the correction does not hold is left out on its own, as a GainMap is:
    // the file's warp and gain map still apply.
    let (vignetting, vignetting_measured) = vignettes
        .into_iter()
        .filter(|(_, c, _)| frame.is_none_or(|[w, h]| same_centre(*c, centre, [w, h])))
        .map(|(v, _, third)| (v, third))
        .reduce(|(a, measured), (b, third)| {
            let values = (a.knots.iter().zip(&a.values))
                .map(|(r, gain)| gain * b.eval(*r))
                .collect();
            let knots = a.knots;
            (Radial { knots, values }, measured || third)
        })
        .filter(|(v, _)| v.valid())
        .map_or((None, false), |(v, measured)| (Some(v), measured));
    let ((distortion, chromatic, _), chromatic_at_source) =
        warp.unwrap_or(((None, None, centre), false));
    let lens = LensCorrection {
        source: crate::optics::LensCorrection::DNG_OPCODES.into(),
        default_on: true,
        vignetting,
        vignetting_measured,
        distortion,
        chromatic,
        chromatic_at_source,
        gain_map,
        centre,
    };
    dng.lens = (!lens.is_empty() && lens.validate()).then_some(lens);
    Some(dng)
}

fn neutral_calibration<R: Read + Seek>(
    t: &mut Tiff<R>,
    ifd: &BTreeMap<u16, Entry>,
    linear: bool,
) -> Option<crate::camera_data::NeutralCalibration> {
    // Absence means no per-file correction. The DNG discriminator still prevents
    // falling back to a native camera's calibration.
    if !ifd.contains_key(&50723) && !ifd.contains_key(&50724) {
        return None;
    }
    let identity = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
    let mut numbers = |tag, default: &[f32]| match ifd.get(&tag) {
        Some(entry) => t.numbers(entry),
        None => Some(default.to_vec()),
    };
    let a = numbers(50723, &identity)?;
    // A file of one illuminant (no ColorMatrix2) has one calibration.
    let b = if ifd.contains_key(&50722) {
        numbers(50724, &identity)?
    } else {
        a.clone()
    };
    let analog = if linear {
        vec![1.; 3]
    } else {
        numbers(50727, &[1.; 3])?
    };
    let gains = constant_diagonal(&a, &b, &analog)?;
    let signature = match ifd.get(&50931) {
        Some(entry) => String::from_utf8(t.raw(entry)?)
            .ok()?
            .trim_end_matches('\0')
            .to_owned(),
        None => String::new(),
    };
    Some(crate::camera_data::NeutralCalibration { gains, signature })
}

/// Do not flatten illuminant-dependent or non-diagonal matrices into three gains.
fn constant_diagonal(a: &[f32], b: &[f32], analog: &[f32]) -> Option<[f32; 3]> {
    if a.len() != 9 || a != b || analog != [1.; 3] || [1, 2, 3, 5, 6, 7].iter().any(|i| a[*i] != 0.)
    {
        return None;
    }
    let gains = [a[0], a[4], a[8]];
    gains
        .iter()
        .all(|v| v.is_finite() && *v > 0. && *v < 4.)
        .then_some(gains)
}

/// Tags that give a profile color: color and forward matrices and tables.
const COLOUR_TAGS: &[u16] = &[50721, 50722, 50938, 50939, 50964, 50965, 50982];

/// Rewrites the profile tags as a standalone DCP so the regular parser validates them.
/// Returns the bytes rather than a profile, since the matrix is readable from
/// them even when the profile itself is not; `None` without color tags, an error
/// when a tag that is there can't be read.
fn profile_tags<R: Read + Seek>(
    t: &mut Tiff<R>,
    ifd0: &BTreeMap<u16, Entry>,
) -> Result<Option<Vec<u8>>, ()> {
    if !COLOUR_TAGS.iter().any(|tag| ifd0.contains_key(tag)) {
        return Ok(None);
    }
    let mut entries = Vec::new();
    for tag in PROFILE_TAGS {
        if let Some(e) = ifd0.get(tag) {
            entries.push((*tag, e.kind, e.count, t.raw(e).ok_or(())?));
        }
    }
    let le = t.little;
    let u16b = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
    let u32b = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
    let mut out: Vec<u8> = if le { b"II".to_vec() } else { b"MM".to_vec() };
    out.extend(u16b(0x4352)); // DCP magic
    out.extend(u32b(8));
    out.extend(u16b(entries.len() as u16));
    let mut data_at = 8 + 2 + entries.len() * 12 + 4;
    let mut data: Vec<u8> = Vec::new();
    for (tag, kind, count, bytes) in &entries {
        out.extend(u16b(*tag));
        out.extend(u16b(*kind));
        out.extend(u32b(*count));
        if bytes.len() <= 4 {
            let mut v = bytes.clone();
            v.resize(4, 0);
            out.extend(v);
        } else {
            out.extend(u32b(data_at as u32));
            data.extend(bytes);
            if bytes.len() % 2 == 1 {
                data.push(0);
            }
            data_at = 8 + 2 + entries.len() * 12 + 4 + data.len();
        }
    }
    out.extend(u32b(0));
    out.extend(data);
    Ok(Some(out))
}

/// An opcode of a DNG opcode list.
struct Opcode<'a> {
    id: u32,
    /// Whether a reader that doesn't know it may leave it out (bit 0 of its flags).
    optional: bool,
    params: &'a [u8],
}
/// The opcodes of a big-endian DNG opcode list, in order, up to the first that does not
/// parse, and whether those are all it says it has.
fn parse(b: &[u8]) -> (Vec<Opcode<'_>>, bool) {
    let be = |o: usize| Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?));
    let count = be(0).unwrap_or(0);
    let mut found = Vec::new();
    let mut o = 4;
    for _ in 0..count.min(64) {
        let (Some(id), Some(flags), Some(size)) = (be(o), be(o + 8), be(o + 12)) else {
            break;
        };
        let end = o.saturating_add(16).saturating_add(size as usize);
        let Some(params) = b.get(o + 16..end) else {
            break;
        };
        let optional = flags & 1 != 0;
        found.push(Opcode {
            id,
            optional,
            params,
        });
        o = end;
    }
    let all = found.len() == count as usize;
    (found, all)
}
/// The ids of a big-endian DNG opcode list's opcodes, in order, up to the first that
/// does not parse.
fn opcode_ids(b: &[u8]) -> Vec<u32> {
    parse(b).0.iter().map(|op| op.id).collect()
}
/// Parameters of every opcode with `id` in a big-endian DNG opcode list, in order, up
/// to the first that does not parse.
fn opcodes(b: &[u8], id: u32) -> Vec<Vec<u8>> {
    let all = parse(b).0.into_iter();
    all.filter(|op| op.id == id)
        .map(|op| op.params.to_vec())
        .collect()
}
/// The parameters of OpcodeList3's FixVignetteRadials (opcode 3) that come before its
/// warp, at `warp_at` ([`read_warp`]), in order. Such a vignette applies to the image as
/// decoded, where the renderer evaluates vignetting. One after the warp would apply to the
/// corrected image instead (no file seen) and is not read.
fn vignettes_before(list: &[u8], warp_at: Option<usize>) -> Vec<Vec<u8>> {
    let before = parse(list)
        .0
        .into_iter()
        .take(warp_at.unwrap_or(usize::MAX));
    before
        .filter(|op| op.id == 3)
        .map(|op| op.params.to_vec())
        .collect()
}
/// OpcodeList3's GainMaps (opcode 9) as one gain per channel, on an image of `size`
/// [height, width]. Each must cover a rectangle inside the image, every row and column,
/// with planes among the three channels, each plane at most once; maps for separate
/// planes must share one grid and area, and the warp, at `warp_at` ([`read_warp`]), may come
/// before them or after them, not between.
/// Anything else is not read, and the photo renders as before.
fn gain_grid(list: &[u8], [height, width]: [u32; 2], warp_at: Option<usize>) -> Option<GainGrid> {
    let after_warp = warp_at
        .zip(opcode_ids(list).iter().position(|id| *id == 9))
        .is_some_and(|(warp, gain)| warp < gain);
    if opcode_ids(list)
        .iter()
        .skip_while(|id| **id != 9)
        .skip_while(|id| **id == 9)
        .any(|id| *id == 9)
    {
        return None;
    }
    let mut grid: Option<GainGrid> = None;
    let mut per_plane: [Option<Vec<f32>>; 3] = Default::default();
    for p in opcodes(list, 9) {
        let long = |i: usize| {
            Some(u32::from_be_bytes(
                p.get(i * 4..i * 4 + 4)?.try_into().ok()?,
            ))
        };
        let double = |o: usize| Some(f64::from_be_bytes(p.get(o..o + 8)?.try_into().ok()?));
        let header: Vec<u32> = (0..10).map(long).collect::<Option<_>>()?;
        let &[
            top,
            left,
            bottom,
            right,
            plane,
            planes,
            row_pitch,
            col_pitch,
            rows,
            columns,
        ] = header.as_slice()
        else {
            return None;
        };
        let [spacing_v, spacing_h, origin_v, origin_h] =
            [40, 48, 56, 64].map(|o| double(o).map(|v| v as f32));
        let map_planes = long(18)?;
        let (rows, columns) = (rows as usize, columns as usize);
        let gains: Vec<f32> = p
            .get(76..)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_be_bytes(*c))
            .collect();
        if top >= bottom
            || left >= right
            || bottom > height
            || right > width
            || (row_pitch, col_pitch) != (1, 1)
            || planes == 0
            || plane >= 3
            || planes > 3 - plane
            || map_planes == 0
            || map_planes > planes
            || !(1..=256).contains(&rows)
            || !(1..=256).contains(&columns)
            || gains.len() != rows * columns * map_planes as usize
        {
            return None;
        }
        let shape = GainGrid {
            area: [
                top as f32 / height as f32,
                left as f32 / width as f32,
                bottom as f32 / height as f32,
                right as f32 / width as f32,
            ],
            after_warp,
            points: [rows, columns],
            origin: [origin_v?, origin_h?],
            spacing: [spacing_v?, spacing_h?],
            planes: 1,
            gains: Vec::new(),
        };
        if grid.as_ref().is_some_and(|g| *g != shape) {
            return None;
        }
        grid = Some(shape);
        for c in plane..plane + planes {
            // The DNG SDK reads the map's plane of the image plane itself, the last
            // one for planes beyond the map's.
            let m = c.min(map_planes - 1) as usize;
            // Two maps on one plane multiply sample by sample, which a single grid
            // holds only where their points coincide: not read.
            if per_plane[c as usize].is_some() {
                return None;
            }
            per_plane[c as usize] = Some(gains.chunks(map_planes as usize).map(|g| g[m]).collect());
        }
    }
    let mut grid = grid?;
    let points = grid.points[0] * grid.points[1];
    let one = vec![1.; points];
    let planes: [&Vec<f32>; 3] = std::array::from_fn(|c| per_plane[c].as_ref().unwrap_or(&one));
    grid.planes = 3;
    grid.gains = (0..points).flat_map(|i| planes.map(|p| p[i])).collect();
    // A map the lens correction does not hold is left out on its own: the file's
    // warp and vignetting still apply.
    (grid.valid() && grid.gains.iter().any(|g| (g - 1.).abs() > 1e-4)).then_some(grid)
}
fn doubles(p: &[u8]) -> Vec<f64> {
    p.as_chunks::<8>()
        .0
        .iter()
        .map(|c| f64::from_be_bytes(*c))
        .collect()
}
/// An opcode's optical centre (fractions of the image of `frame` pixels) and the
/// factor from our radius, 1 at the half diagonal, to the opcode's, 1 at the image's
/// corner farthest from that centre (the DNG SDK's normalization), with our knots out
/// to that corner. Without the image's size only a centred opcode is read.
fn opcode_frame(cx: f64, cy: f64, frame: Option<[f32; 2]>) -> Option<([f32; 2], f32, Vec<f32>)> {
    let centre = [cx as f32, cy as f32];
    let Some(size) = frame else {
        return ((cx - 0.5).abs() < 0.02 && (cy - 0.5).abs() < 0.02)
            .then(|| (LensCorrection::image_centre(), 1., knots(1.)));
    };
    if !centre.iter().all(|c| (0. ..=1.).contains(c)) {
        return None;
    }
    let reach = crate::optics::reach(centre, size);
    Some((centre, 1. / reach, knots(reach)))
}
fn knots(reach: f32) -> Vec<f32> {
    (0..=32).map(|i| i as f32 / 32. * reach).collect()
}
/// Two optical centres within half a pixel of each other on an image of `size`.
fn same_centre(a: [f32; 2], b: [f32; 2], size: [f32; 2]) -> bool {
    ((a[0] - b[0]) * size[0]).hypot((a[1] - b[1]) * size[1]) <= 0.5
}
/// The Apple devices whose back camera's FixVignetteRadial Camera Raw limits
/// ([`vignette_limit`]): iPhone 6s to iPhone 11 Pro Max, both iPhone SEs since, and
/// three iPad Pros.
const LIMITED_BACK_CAMERAS: &[&str] = &[
    "iPhone8,1",
    "iPhone8,2",
    "iPhone8,4",
    "iPhone9,1",
    "iPhone9,2",
    "iPhone9,3",
    "iPhone9,4",
    "iPhone10,1",
    "iPhone10,2",
    "iPhone10,3",
    "iPhone10,4",
    "iPhone10,5",
    "iPhone10,6",
    "iPhone11,2",
    "iPhone11,4",
    "iPhone11,6",
    "iPhone11,8",
    "iPhone12,1",
    "iPhone12,3",
    "iPhone12,5",
    "iPhone12,8",
    "iPhone14,6",
    "iPad6,3",
    "iPad6,4",
    "iPad7,1",
    "iPad7,2",
    "iPad7,3",
    "iPad7,4",
];
/// Those of them whose telephoto camera's opcode is limited too.
const LIMITED_TELEPHOTO_CAMERAS: &[&str] = &[
    "iPhone9,2",
    "iPhone9,4",
    "iPhone10,2",
    "iPhone10,3",
    "iPhone10,5",
    "iPhone10,6",
    "iPhone11,2",
    "iPhone11,4",
    "iPhone11,6",
    "iPhone12,3",
    "iPhone12,5",
];
/// The most gain Camera Raw 18.7 gives the image's farthest corner when it applies a
/// FixVignetteRadial of the camera with this UniqueCameraModel: 2.5 for the Apple
/// cameras above ("iPhone11,6 back camera", "iPhone11,6 back telephoto camera"), no
/// limit for any other. It goes by that tag alone, not by Make or Model. Measured on
/// copies of an iPhone 7 Plus DNG: with the opcode scaled to a corner gain of 2.29 it
/// applies in full, and scaled to anything from 2.50 to 4.88 it renders the same; under
/// another camera's name (an iPhone 12's, an ultra wide or a front camera's, a drone's)
/// its own 3.16 applies in full.
fn vignette_limit(unique_camera_model: &str) -> Option<f64> {
    let listed = |devices: &[&str], camera: &str| {
        (unique_camera_model.strip_suffix(camera)).is_some_and(|device| devices.contains(&device))
    };
    (listed(LIMITED_BACK_CAMERAS, " back camera")
        || listed(LIMITED_TELEPHOTO_CAMERAS, " back telephoto camera"))
    .then_some(2.5)
}
/// FixVignetteRadial: gain 1 + k0 r² + k1 r⁴ + k2 r⁶ + k3 r⁸ + k4 r¹⁰, and its centre.
/// With a `limit` ([`vignette_limit`]), an opcode whose gain at radius 1, the image's
/// farthest corner, is more has its gain above 1 scaled at every radius so that the
/// corner's is the limit, as Camera Raw scales it.
fn vignette(p: &[u8], frame: Option<[f32; 2]>, limit: Option<f64>) -> Option<(Radial, [f32; 2])> {
    // Five coefficients and the centre: seven doubles, with no bytes left over.
    if p.len() != 56 {
        return None;
    }
    let v = doubles(p);
    let (centre, to_opcode, knots) = opcode_frame(v[5], v[6], frame)?;
    let corner = 1. + v[..5].iter().sum::<f64>();
    let share = match limit {
        Some(limit) if corner > limit => (limit - 1.) / (corner - 1.),
        _ => 1.,
    };
    let values = knots
        .iter()
        .map(|r| {
            let r2 = f64::from(*r * to_opcode).powi(2);
            (1. + share * (0..5).map(|i| v[i] * r2.powi(i as i32 + 1)).sum::<f64>()) as f32
        })
        .collect();
    let r = Radial { knots, values };
    r.values
        .iter()
        .any(|g| (g - 1.).abs() > 1e-4)
        .then_some((r, centre))
}
/// The distortion and lateral CA of a WarpRectilinear warp, whose source radius ratio
/// is kr0 + kr1 r² + kr2 r⁴ + kr3 r⁶ per plane, and its centre. Tangential terms are
/// ignored.
type Warp = (Option<Radial>, Option<[Radial; 2]>, [f32; 2]);
fn warp(p: &[u8], frame: Option<[f32; 2]>) -> Option<Warp> {
    let planes = u32::from_be_bytes(p.get(..4)?.try_into().ok()?) as usize;
    let v = doubles(p.get(4..)?);
    if !matches!(planes, 1 | 3) || v.len() != planes * 6 + 2 {
        return None;
    }
    let (centre, to_opcode, knots) = opcode_frame(v[planes * 6], v[planes * 6 + 1], frame)?;
    let ratio = |plane: usize, r: f32| {
        let k = &v[plane * 6..plane * 6 + 4];
        let r2 = f64::from(r * to_opcode).powi(2);
        (k[0] + k[1] * r2 + k[2] * r2 * r2 + k[3] * r2 * r2 * r2) as f32
    };
    let green = if planes == 3 { 1 } else { 0 };
    let curve = |f: &dyn Fn(f32) -> f32| Radial {
        knots: knots.clone(),
        values: knots.iter().map(|r| f(*r)).collect(),
    };
    let distortion = curve(&|r| ratio(green, r));
    let chromatic = (planes == 3).then(|| {
        [
            curve(&|r| ratio(0, r) / ratio(1, r)),
            curve(&|r| ratio(2, r) / ratio(1, r)),
        ]
    });
    let changes = |r: &Radial| r.values.iter().any(|v| (v - 1.).abs() > 1e-6);
    Some((
        Some(distortion).filter(changes),
        chromatic.filter(|[a, b]| changes(a) || changes(b)),
        centre,
    ))
}

/// The spans of a WarpRectilinear2's tables: degree 14 bends more than the 32 of a
/// WarpRectilinear's follow.
const WARP2_SPANS: u16 = 128;
/// The most a file's warps may differ, in pixels, from the correction read for them
/// ([`warps_2`]). They stay well below this upper bound: of 105 Pixel photos the ordinary
/// ones reach 1.1 and differ by up to 0.25 px. The lateral CA of the strongly zoomed ones
/// starts at 3.4.
const WARPS_2_OFF: f64 = 1.5;
/// A WarpRectilinear2 (opcode 14): per plane, the source radius over the output radius as a
/// polynomial of the output radius, 1 at the corner farthest from the centre, and the length
/// of its tangential terms.
struct Warp2 {
    planes: Vec<([f64; 15], f64)>,
    centre: [f32; 2],
    /// The farthest corner's radius in ours.
    reach: f32,
}
impl Warp2 {
    /// `None` for one that is broken, that is valid over less than the whole image or gives
    /// the reciprocal (no file seen).
    fn read(op: &Opcode, frame: [f32; 2]) -> Option<Self> {
        let (count, rest) = op.params.split_first_chunk::<4>()?;
        let (terms, reciprocal) = rest.split_last_chunk::<4>()?;
        let planes = u32::from_be_bytes(*count) as usize;
        let v = doubles(terms);
        // Per plane 15 radial and 2 tangential terms and the valid range; then the centre.
        // Pixels' terms reach 200,000; far larger ones would round.
        if op.id != 14
            || !matches!(planes, 1 | 3)
            || terms.len() != 8 * (planes * 19 + 2)
            || !v.iter().all(|v| v.abs() < 1e9)
            || *reciprocal != [0; 4]
        {
            return None;
        }
        let (k, centre) = v.split_at(planes * 19);
        let (centre, to_opcode, _) = opcode_frame(centre[0], centre[1], Some(frame))?;
        let planes = k.as_chunks::<19>().0.iter().map(|k| {
            let radial = k.first_chunk::<15>()?;
            (k[17..] == [0., 1.]).then_some((*radial, k[15].hypot(k[16])))
        });
        Some(Self {
            planes: planes.collect::<Option<_>>()?,
            centre,
            reach: 1. / to_opcode,
        })
    }
    fn table(&self, plane: usize) -> Option<Radial> {
        let share = |i: u16| f32::from(i) / f32::from(WARP2_SPANS);
        let (knots, values) = (0..=WARP2_SPANS)
            .map(|i| {
                let value = polynomial(&self.planes[plane].0, f64::from(share(i)));
                (share(i) * self.reach, value as f32)
            })
            .unzip();
        Radial::new(knots, values)
    }
    /// The most that [`Self::table`] and leaving out the tangential terms move a point, in
    /// our radius.
    fn left_out(&self) -> f64 {
        let off = |(k, tangential): &([f64; 15], f64)| {
            // Between two knots a line is off by an eighth of the second derivative.
            let bend = most(&derivative(&derivative(k))) / f64::from(WARP2_SPANS).powi(2) / 8.;
            bend + 3. * tangential
        };
        self.planes.iter().map(off).fold(0., f64::max) * f64::from(self.reach)
    }
    /// How much farther the radial terms move one point than another, at most, over their
    /// distance.
    fn slope(&self) -> f64 {
        let slope = |(k, _): &([f64; 15], f64)| {
            // The derivative of r (ratio - 1). Its most is no less than that of ratio - 1.
            let mut k: [f64; 15] = std::array::from_fn(|i| k[i] * (i + 1) as f64);
            k[0] -= 1.;
            most(&k)
        };
        self.planes.iter().map(slope).fold(0., f64::max)
    }
}
fn polynomial(k: &[f64; 15], r: f64) -> f64 {
    k.iter().rev().fold(0., |sum, k| sum * r + k)
}
fn derivative(k: &[f64; 15]) -> [f64; 15] {
    std::array::from_fn(|i| k.get(i + 1).map_or(0., |k| k * (i + 1) as f64))
}
/// The most a polynomial comes to between 0 and 1, up or down. One of degree 14 gets less
/// than 6% beyond its values at 4,096 even steps (Markov's inequality: 1 / (1 - 14² / 4096)).
fn most(k: &[f64; 15]) -> f64 {
    let at = |i: u16| polynomial(k, f64::from(i) / 4096.).abs();
    (0..=4096).map(at).fold(0., f64::max) * 1.06
}
/// OpcodeList3's warp, whether its lateral CA is a function of green's source radius, and
/// where in the list it starts.
///
/// In a list with a WarpRectilinear2 every warp applies in order, except a WarpRectilinear
/// or WarpFisheye right after an optional WarpRectilinear2, which is there for readers older
/// than DNG 1.6. Such a list is read where the renderer can follow it ([`warps_2`]). Any
/// other is read by its first WarpRectilinear alone.
fn read_warp(list: &[u8], frame: Option<[f32; 2]>) -> (Option<usize>, Option<(Warp, bool)>) {
    let (ops, all) = parse(list);
    if all && let Some((at, warp)) = frame.and_then(|frame| warps_2(&ops, frame)) {
        return (Some(at), Some((warp, true)));
    }
    let at = ops.iter().position(|op| op.id == 1);
    let warp = at.and_then(|at| warp(ops[at].params, frame));
    (at, warp.map(|warp| (warp, false)))
}
/// A list whose warps are WarpRectilinear2s as Pixel phones write them: the lateral CA, which
/// leaves green alone, and then the distortion, the same for every plane; or one of the two.
/// An output position goes through the last one first, so the lateral CA is read where the
/// distortion samples, as the renderer can.
///
/// The correction is about the distortion's centre and has no tangential terms. A warp that
/// could be off by more than [`WARPS_2_OFF`] that way is not read: `None` for a distortion,
/// and the distortion alone without its lateral CA, as in a zoomed Pixel photo, whose lateral
/// CA names a centre far off the image's.
fn warps_2(ops: &[Opcode], frame: [f32; 2]) -> Option<(usize, Warp)> {
    let for_older = |at: usize| {
        let before = at.checked_sub(1).map(|before| &ops[before]);
        matches!(ops[at].id, 1 | 2) && before.is_some_and(|op| op.id == 14 && op.optional)
    };
    let applied: Vec<usize> = (0..ops.len())
        .filter(|at| matches!(ops[*at].id, 1 | 2 | 14) && !for_older(*at))
        .collect();
    let (&first, &last) = (applied.first()?, applied.last()?);
    // Two at most, with nothing between them: the renderer has no gain map or vignette there,
    // and opcodes this reader doesn't know could move the image too.
    if last > first + 1 {
        return None;
    }
    // Nor anywhere something else that could move the image, as TrimBounds (6) and opcodes
    // this reader doesn't know: the warps are about the whole one.
    if ops.iter().any(|op| !matches!(op.id, 1..=5 | 7..=14)) {
        return None;
    }
    let mut warps = (applied.iter())
        .map(|at| Warp2::read(&ops[*at], frame))
        .collect::<Option<Vec<_>>>()?;
    let distortion = warps.pop_if(|w| w.planes.len() == 1);
    let ca = warps.pop();
    let only_ca = |w: &Warp2| {
        let [_, (green, _), _] = &w.planes[..] else {
            return false;
        };
        green[0] == 1. && green[1..].iter().all(|k| *k == 0.)
    };
    if !warps.is_empty() || !ca.iter().all(only_ca) {
        return None;
    }
    let [w, h] = frame;
    let follows = |off: f64| off * f64::from(w.hypot(h) * 0.5) <= WARPS_2_OFF;
    let off = distortion.as_ref().map_or(0., Warp2::left_out);
    if !follows(off) {
        return None;
    }
    let centre = distortion.as_ref().or(ca.as_ref())?.centre;
    let ca = ca.filter(|ca| {
        let apart = ((ca.centre[0] - centre[0]) * w).hypot((ca.centre[1] - centre[1]) * h);
        let apart = f64::from(apart / (w.hypot(h) * 0.5));
        follows(off * (1. + ca.slope()) + ca.left_out() + apart * ca.slope())
    });
    if distortion.is_none() && ca.is_none() {
        return None;
    }
    let distortion = match &distortion {
        Some(w) => Some(w.table(0)?),
        None => None,
    };
    let chromatic = match &ca {
        Some(w) => Some([w.table(0)?, w.table(2)?]),
        None => None,
    };
    Some((first, (distortion, chromatic, centre)))
}

/// Whether the DNG's embedded XMP packet declares
/// `aux:DistortionCorrectionAlreadyApplied="True"` on the image's own top-level
/// `rdf:Description` (as an attribute or a plain-text child element, with child
/// elements overriding attributes). Nested descriptions such as history records
/// are ignored, and invalid XML returns `false`.
fn xmp_distortion_correction_already_applied(packet: &[u8]) -> bool {
    use crate::xml::ns::{AUX, RDF};
    const META: &str = "adobe:ns:meta/";
    const PROP: &str = "DistortionCorrectionAlreadyApplied";
    let Ok(text) = std::str::from_utf8(packet) else {
        return false;
    };
    let Ok(doc) = roxmltree::Document::parse(text.trim_end_matches('\0')) else {
        return false;
    };
    let root = doc.root_element();
    let Some(rdf) = (if root.has_tag_name((RDF, "RDF")) {
        Some(root)
    } else if root.has_tag_name((META, "xmpmeta")) || root.has_tag_name((META, "xapmeta")) {
        root.children().find(|n| n.has_tag_name((RDF, "RDF")))
    } else {
        None
    }) else {
        return false;
    };
    let all_descriptions: Vec<_> = rdf
        .children()
        .filter(|n| n.has_tag_name((RDF, "Description")))
        .collect();
    let about = if all_descriptions
        .iter()
        .any(|d| d.attribute((RDF, "about")).unwrap_or("").is_empty())
    {
        ""
    } else {
        all_descriptions
            .first()
            .and_then(|d| d.attribute((RDF, "about")))
            .unwrap_or("")
    };
    let descriptions: Vec<_> = all_descriptions
        .into_iter()
        .filter(|d| d.attribute((RDF, "about")).unwrap_or("") == about)
        .collect();
    let mut value: Option<&str> = None;
    for &d in &descriptions {
        if let Some(attr) = d.attribute((AUX, PROP)) {
            value = Some(attr);
        }
    }
    for &d in &descriptions {
        for child in d.children().filter(|n| {
            n.is_element()
                && n.has_tag_name((AUX, PROP))
                && !n.children().any(|c| c.is_element())
                && !n.attributes().any(|a| a.namespace() == Some(RDF))
        }) {
            if let Some(text) = child.text() {
                value = Some(text);
            }
        }
    }
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_per_file_calibration_and_does_not_flatten_complex_matrices() {
        let matrix: [f32; 9] = [0.9817, 0., 0., 0., 1., 0., 0., 0., 0.9687];
        let rationals = |v: &[f32]| {
            v.iter()
                .flat_map(|v| {
                    let mut b = ((*v * 10000.).round() as i32).to_le_bytes().to_vec();
                    b.extend(10000i32.to_le_bytes());
                    b
                })
                .collect::<Vec<_>>()
        };
        // The tags of a file of two illuminants, or with `one`, of one: its
        // ColorMatrix1 and CameraCalibration1 alone.
        let tags = |analog: [f32; 3], photometric: u16, one: bool| {
            let mut entries = vec![
                (262u16, 3u16, 1u32, photometric.to_le_bytes().to_vec()),
                (273, 4, 1, 0u32.to_le_bytes().to_vec()),
                (50706, 1, 4, vec![1, 4, 0, 0]),
                (
                    50721,
                    10,
                    9,
                    rationals(&[1., 0., 0., 0., 1., 0., 0., 0., 1.]),
                ),
                (
                    50722,
                    10,
                    9,
                    rationals(&[1., 0., 0., 0., 1., 0., 0., 0., 1.]),
                ),
                (50723, 10, 9, rationals(&matrix)),
                (50724, 10, 9, rationals(&matrix)),
                (50727, 10, 3, rationals(&analog)),
                (50931, 2, 10, b"com.adobe\0".to_vec()),
            ];
            if one {
                entries.retain(|e| e.0 != 50722 && e.0 != 50724);
            }
            entries
        };
        let read_tags = |entries: Vec<(u16, u16, u32, Vec<u8>)>| {
            let mut bytes = b"II*\0\x08\0\0\0".to_vec();
            bytes.extend((entries.len() as u16).to_le_bytes());
            let mut data: Vec<u8> = Vec::new();
            for (tag, kind, count, value) in &entries {
                bytes.extend(tag.to_le_bytes());
                bytes.extend(kind.to_le_bytes());
                bytes.extend(count.to_le_bytes());
                if value.len() <= 4 {
                    bytes.extend(value.iter().copied().chain([0; 4]).take(4));
                } else {
                    let at = 8 + 2 + entries.len() * 12 + 4 + data.len();
                    bytes.extend((at as u32).to_le_bytes());
                    data.extend(value);
                }
            }
            bytes.extend(0u32.to_le_bytes());
            bytes.extend(data);
            let f = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(f.path(), bytes).unwrap();
            read(f.path()).unwrap().neutral_calibration
        };
        let file = |analog, photometric| read_tags(tags(analog, photometric, false));
        let calibration = file([1.; 3], 32803).unwrap();
        assert_eq!(calibration.gains, [0.9817, 1., 0.9687]);
        assert_eq!(calibration.signature, "com.adobe");
        // A mosaic's AnalogBalance keeps its calibration out; linear raw's is
        // applied apart, so its calibration stays.
        assert!(file([1., 2., 1.], 32803).is_none());
        let linear = file([1., 2., 1.], 34892).unwrap();
        assert_eq!(linear.gains, [0.9817, 1., 0.9687]);
        // A file of one illuminant has one calibration: CameraCalibration1.
        let one = read_tags(tags([1.; 3], 34892, true)).unwrap();
        assert_eq!(one.gains, [0.9817, 1., 0.9687]);
        // Of two, CameraCalibration2 left out is the identity: it differs.
        let mut two = tags([1.; 3], 34892, false);
        two.retain(|e| e.0 != 50724);
        assert!(read_tags(two).is_none());
        let mut other = matrix;
        other[0] = 0.99;
        assert!(constant_diagonal(&matrix, &other, &[1.; 3]).is_none());
        other = matrix;
        other[1] = 0.1;
        assert!(constant_diagonal(&other, &other, &[1.; 3]).is_none());
        assert!(constant_diagonal(&matrix, &matrix, &[1., 2., 1.]).is_none());
        other = matrix;
        other[0] = f32::NAN;
        assert!(constant_diagonal(&other, &other, &[1.; 3]).is_none());
    }
    fn list(id: u32, params: &[u8]) -> Vec<u8> {
        let mut b = 1u32.to_be_bytes().to_vec();
        for v in [id, 0x0103_0000, 0, params.len() as u32] {
            b.extend(v.to_be_bytes());
        }
        b.extend(params);
        b
    }
    /// [`gain_grid`] of a list on its own.
    fn gains_of(list: &[u8], size: [u32; 2]) -> Option<GainGrid> {
        let frame = [size[1] as f32, size[0] as f32];
        gain_grid(list, size, read_warp(list, Some(frame)).0)
    }
    fn be(v: &[f64]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_be_bytes()).collect()
    }
    fn opcode(b: &[u8], id: u32) -> Option<Vec<u8>> {
        opcodes(b, id).into_iter().next()
    }
    #[test]
    fn decodes_vignette_and_warp_opcodes() {
        // DSCF7853's FixVignetteRadial from Lightroom's DNG.
        let p = be(&[0.2599, 0.3424, 0.0630, 0.0346, -0.0300, 0.5, 0.5]);
        let (v, _) = vignette(&opcode(&list(3, &p), 3).unwrap(), None, None).unwrap();
        assert!((v.eval(1.) - 1.67).abs() < 0.01);
        assert!((v.eval(0.5) - 1.087).abs() < 0.002);
        assert!(opcode(&list(3, &p), 1).is_none());
        let mut w = 3u32.to_be_bytes().to_vec();
        w.extend(be(&[1.0002, 0.0005, 0., 0., 0., 0.]));
        w.extend(be(&[1., 0., 0., 0., 0., 0.]));
        w.extend(be(&[1., 0., 0., 0., 0., 0.]));
        w.extend(be(&[0.5, 0.5]));
        let (distortion, chromatic, _) = warp(&w, None).unwrap();
        assert!(distortion.is_none());
        let [red, blue] = chromatic.unwrap();
        assert!((red.eval(1.) - 1.0007).abs() < 1e-5);
        assert_eq!(blue.eval(1.), 1.);
        // Off-centre corrections need the image's size, to normalize the radius.
        assert!(vignette(&be(&[0.2, 0., 0., 0., 0., 0.3, 0.5]), None, None).is_none());
        // The parameters are seven doubles exactly: a block with bytes left over is
        // not this opcode's.
        let mut long = be(&[0.2, 0., 0., 0., 0., 0.5, 0.5]);
        assert!(vignette(&long, None, None).is_some());
        long.push(0);
        assert!(vignette(&long, None, None).is_none());
    }
    /// An optical centre off the image's: the radius is 1 at the image's corner farthest
    /// from it, as the DNG SDK normalizes it (Adobe's DNG of a Panasonic LX100, whose
    /// warp is centred 8 px left of its 4144 px active area's centre; a Z 6's 7.5 px
    /// left and 26 px down).
    #[test]
    fn reads_off_centre_opcodes_about_their_centre() {
        let size = [4144f32, 3104.];
        let (cx, cy) = (0.4980694980694981, 0.5);
        let mut w = 1u32.to_be_bytes().to_vec();
        w.extend(be(&[0.99995, -0.19355, 0.07209, -0.01145, 0., 0.]));
        w.extend(be(&[cx, cy]));
        let (distortion, _, centre) = warp(&w, Some(size)).unwrap();
        assert_eq!(centre, [cx as f32, cy as f32]);
        let distortion = distortion.unwrap();
        let half = 4144f64.hypot(3104.) / 2.;
        let far = (cx * 4144.).max((1. - cx) * 4144.).hypot(1552.);
        let opcode = |q: f64| 0.99995 - 0.19355 * q * q + 0.07209 * q.powi(4) - 0.01145 * q.powi(6);
        for px in [500., 1500., 2500., far] {
            let ours = f64::from(distortion.eval((px / half) as f32));
            assert!((ours - opcode(px / far)).abs() < 2e-4, "{px}: {ours}");
        }
        // Knots reach the far corner.
        assert!(*distortion.knots.last().unwrap() as f64 >= far / half - 1e-4);
        let p = be(&[0.3, 0.1, 0., 0., 0., 0.46, 0.53]);
        let (v, centre) = vignette(&p, Some([6000., 4000.]), None).unwrap();
        assert_eq!(centre, [0.46, 0.53]);
        let far = (0.54f64 * 6000.).hypot(0.53 * 4000.);
        let half = 6000f64.hypot(4000.) / 2.;
        let at = f64::from(v.eval((far / half) as f32));
        assert!((at - 1.4).abs() < 1e-3, "{at}");
        // A centre outside the image is not one.
        assert!(vignette(&be(&[0.2, 0., 0., 0., 0., 1.3, 0.5]), Some(size), None).is_none());
    }
    /// A GainMap opcode's parameters: `area` (top, left, bottom, right), its planes,
    /// a `rows` × `columns` map over the whole area and `map_planes` gains per point.
    fn gain_map(
        area: [u32; 4],
        plane: u32,
        planes: u32,
        map_planes: u32,
        gains: &[f32],
    ) -> Vec<u8> {
        let (rows, columns) = (2u32, 3u32);
        let mut p: Vec<u8> = area
            .into_iter()
            .chain([plane, planes, 1, 1, rows, columns])
            .flat_map(u32::to_be_bytes)
            .collect();
        p.extend(be(&[1., 0.5, 0., 0.]));
        p.extend(map_planes.to_be_bytes());
        p.extend(gains.iter().flat_map(|g| g.to_be_bytes()));
        p
    }
    fn lists(ops: &[(u32, Vec<u8>)]) -> Vec<u8> {
        flagged(ops.iter().map(|(id, params)| (*id, 0, params.clone())))
    }
    /// An opcode list of opcodes with these ids, flags (1: optional) and parameters.
    fn flagged(ops: impl IntoIterator<Item = (u32, u32, Vec<u8>)>) -> Vec<u8> {
        let ops: Vec<_> = ops.into_iter().collect();
        let mut b = (ops.len() as u32).to_be_bytes().to_vec();
        for (id, flags, params) in ops {
            let version = if id == 14 { 0x0106_0000 } else { 0x0103_0000 };
            for v in [id, version, flags, params.len() as u32] {
                b.extend(v.to_be_bytes());
            }
            b.extend(params);
        }
        b
    }
    /// A WarpRectilinear's parameters with these radial terms.
    fn warp1(k: [f64; 4], centre: [f64; 2]) -> Vec<u8> {
        let mut p = 1u32.to_be_bytes().to_vec();
        p.extend(be(&[k[0], k[1], k[2], k[3], 0., 0.]));
        p.extend(be(&centre));
        p
    }
    /// A WarpRectilinear2's parameters with these radial terms per plane, valid over the
    /// whole image.
    fn warp2(planes: &[&[f64]], centre: [f64; 2]) -> Vec<u8> {
        let mut p = (planes.len() as u32).to_be_bytes().to_vec();
        for k in planes {
            let mut v = [0.; 19];
            v[..k.len()].copy_from_slice(k);
            v[18] = 1.;
            p.extend(be(&v));
        }
        p.extend(be(&centre));
        p.extend(0u32.to_be_bytes());
        p
    }
    /// A Pixel 10 Pro XL telephoto's OpcodeList3: the lateral CA and then the distortion as
    /// optional WarpRectilinear2s, and the distortion again as a WarpRectilinear for older
    /// readers. Every channel samples where the first two take it from.
    #[test]
    fn reads_warp_rectilinear_2_in_place_of_the_copy_for_older_readers() {
        let frame = [8028f32, 6044.];
        let (ca_centre, centre) = ([0.505_829, 0.4975], [0.503_586_933, 0.497_169_56]);
        let distort = [0.989_04, 0., 0.003_58, 0., 0.027_15, 0., -0.020_13];
        let (red, blue) = ([0.9999, -0.0002, 0.0001], [1.0001, 0., 0.0003]);
        let list = flagged([
            (14, 1, warp2(&[&red, &[1.], &blue], ca_centre)),
            (14, 1, warp2(&[&distort], centre)),
            (1, 1, warp1([0.9, 0.003_58, 0.027_15, -0.020_13], centre)),
        ]);
        let lens = dng_with(8028, 6044, &[(51022, list)]).lens.unwrap();
        assert!((lens.centre[0] - 0.503_586_93).abs() < 1e-6);
        assert!((lens.centre[1] - 0.497_169_56).abs() < 1e-6);
        assert!(lens.chromatic_at_source);
        let far = |c: [f64; 2]| f64::from(crate::optics::reach(c.map(|c| c as f32), frame));
        let sum = |k: &[f64], q: f64| k.iter().rev().fold(0., |sum, k| sum * q + k);
        for r in [0f32, 0.21, 0.5, 0.83, 1.] {
            let green = sum(&distort, f64::from(r) / far(centre));
            // The lateral CA is read where the distortion left the radius.
            let q = f64::from(r) * green / far(ca_centre);
            let want = [green * sum(&red, q), green, green * sum(&blue, q)];
            let got = lens.radial_scale_with(r, 1.);
            for (got, want) in got.into_iter().zip(want) {
                assert!((f64::from(got) - want).abs() < 2e-6, "{r}: {got} {want}");
            }
        }
    }
    /// Every warp of a list with a WarpRectilinear2 applies in order, except one for older
    /// readers right after an optional one (DNG 1.6's rule and its examples). Where that
    /// isn't a lateral CA and a distortion after it, or one of the two, the first
    /// WarpRectilinear is read alone, as before DNG 1.6.
    #[test]
    fn reads_the_warps_that_apply_or_the_copy_for_older_readers() {
        let mid = [0.5, 0.5];
        let new = |k: f64| warp2(&[&[k]], mid);
        let ca = |red: f64, green: f64| warp2(&[&[red], &[green], &[1.]], mid);
        let old = || (1, 1, warp1([0.8, 0., 0., 0.], mid));
        let gains = || gain_map([0, 0, 3024, 4032], 0, 3, 1, &[2.; 6]);
        let vignette = || be(&[0.3, 0.1, 0., 0., 0., 0.5, 0.5]);
        let mut reciprocal = new(1.25);
        *reciprocal.last_mut().unwrap() = 1;
        for (ops, [red, green]) in [
            (vec![(14, 1, new(0.9)), old()], [0.9; 2]),
            (vec![(14, 1, new(0.9)), old(), (9, 0, gains())], [0.9; 2]),
            (vec![(14, 1, new(0.9)), (9, 0, gains())], [0.9; 2]),
            (vec![(14, 1, ca(0.999, 1.)), old()], [0.999, 1.]),
            (
                vec![(14, 1, ca(0.999, 1.)), (14, 1, new(0.9)), old()],
                [0.8991, 0.9],
            ),
            // Both apply, or three do.
            (vec![(14, 0, new(0.9)), old()], [0.8; 2]),
            (vec![(14, 1, new(0.9)), old(), (1, 0, old().2)], [0.8; 2]),
            (vec![(14, 1, new(0.9)), (14, 1, new(0.9)), old()], [0.8; 2]),
            // The distortion first, one of its own per channel, and a reciprocal.
            (
                vec![(14, 1, new(0.9)), (14, 1, ca(0.999, 1.)), old()],
                [0.8; 2],
            ),
            (vec![(14, 1, ca(0.899, 0.9)), old()], [0.8; 2]),
            (vec![(14, 1, reciprocal), old()], [0.8; 2]),
            // TrimBounds before or after a warp, which moves what it is about or what it
            // makes; a gain map doesn't.
            (
                vec![(14, 1, new(0.9)), old(), (6, 1, vec![0; 16])],
                [0.8; 2],
            ),
            (
                vec![(6, 1, vec![0; 16]), (14, 1, new(0.9)), old()],
                [0.8; 2],
            ),
            (vec![(9, 0, gains()), (14, 1, new(0.9)), old()], [0.9; 2]),
            // A gain map, a vignette or an opcode not read here (TrimBounds) between the two.
            (
                vec![
                    (14, 1, ca(0.999, 1.)),
                    (6, 1, vec![0; 16]),
                    (14, 1, new(0.9)),
                    old(),
                ],
                [0.8; 2],
            ),
            (
                vec![
                    (14, 1, ca(0.999, 1.)),
                    (9, 0, gains()),
                    (14, 1, new(0.9)),
                    old(),
                ],
                [0.8; 2],
            ),
            (
                vec![
                    (14, 1, ca(0.999, 1.)),
                    (3, 0, vignette()),
                    (14, 1, new(0.9)),
                    old(),
                ],
                [0.8; 2],
            ),
        ] {
            let ids: Vec<_> = ops.iter().map(|(id, flags, _)| (*id, *flags)).collect();
            let lens = dng_with(4032, 3024, &[(51022, flagged(ops))]).lens.unwrap();
            let [r, g, _] = lens.radial_scale_with(0.5, 1.);
            assert!(
                (r - red).abs() < 1e-6 && (g - green).abs() < 1e-6,
                "{ids:?}: {r} {g}"
            );
            assert_eq!(lens.gain_map.is_some(), ids.contains(&(9, 0)), "{ids:?}");
            assert_eq!(lens.vignetting.is_some(), ids.contains(&(3, 0)), "{ids:?}");
        }
    }
    /// A WarpRectilinear2 that is broken, or a distortion that moves the image otherwise than
    /// a table can follow, leaves the copy for older readers. A lateral CA that the tables
    /// about one centre can't follow is left out by itself.
    #[test]
    fn reads_the_copy_for_older_readers_where_the_newer_warp_cant_be_followed() {
        let mid = [0.5, 0.5];
        let old = || (1, 1, warp1([0.8, 0., 0., 0.], mid));
        let is = |list: Vec<u8>, want: f32, what: &str| {
            let lens = dng_with(4032, 3024, &[(51022, list)]).lens.unwrap();
            let got = lens.distortion.unwrap().eval(0.5);
            assert!((got - want).abs() < 1e-3, "{what}: {got}");
        };
        // Its terms 15 and 16 are tangential, 17 and 18 the valid range.
        let with = |term: usize, value: f64| {
            let mut p = warp2(&[&[0.9]], mid);
            p[4 + 8 * term..][..8].copy_from_slice(&value.to_be_bytes());
            flagged([(14, 1, p), old()])
        };
        is(with(15, 1e-6), 0.9, "a tangential term of 0.008 px");
        is(with(15, 3e-4), 0.8, "one of 2.3 px");
        for (term, value) in [(17, 0.1), (18, 0.9), (0, f64::NAN), (3, 1e12)] {
            is(with(term, value), 0.8, "a range or term no file has");
        }
        // The lateral CA about a point 400 px away is read about the distortion's centre, or
        // left out, not the distortion with it.
        for (red, off, read) in [(0.999, "0.4 px", true), (0.99, "4 px", false)] {
            let ca = warp2(&[&[red], &[1.], &[1.]], [0.6, 0.5]);
            let list = flagged([(14, 1, ca), (14, 1, warp2(&[&[0.9]], mid)), old()]);
            let lens = dng_with(4032, 3024, &[(51022, list.clone())]).lens.unwrap();
            assert_eq!(lens.chromatic.is_some(), read, "{off}");
            is(list, 0.9, off);
        }
        // 0.9 and a Chebyshev polynomial of degree 14, which bends most at the corner.
        let bent = |a: f64| {
            let t = [-1., 98., -1568., 9408., -26880., 39424., -28672., 8192.];
            let mut k = [0.; 15];
            for (i, t) in t.iter().enumerate() {
                k[2 * i] = a * t;
            }
            k[0] += 0.9;
            flagged([(14, 1, warp2(&[&k], mid)), old()])
        };
        is(bent(1e-4), 0.9, "a table 0.02 px off between its knots");
        is(bent(0.01), 0.8, "one 2.4 px off");
        let new = (14, 1, warp2(&[&[0.9]], mid));
        let mut cut = flagged([new, old(), old()]);
        cut.truncate(cut.len() - 1);
        is(cut, 0.8, "a list that ends early");
        // The vignette and the gain map lie before the warp that applies.
        let mut broken = warp2(&[&[0.9]], mid);
        broken.truncate(100);
        let vignette = be(&[0.3, 0.1, 0., 0., 0., 0.5, 0.5]);
        let gains = gain_map([0, 0, 3024, 4032], 0, 3, 1, &[2.; 6]);
        let list = flagged([(14, 1, broken), (3, 0, vignette), (9, 0, gains), old()]);
        let lens = dng_with(4032, 3024, &[(51022, list)]).lens.unwrap();
        assert!(lens.vignetting.is_some());
        assert!(!lens.gain_map.unwrap().after_warp);
    }
    #[test]
    fn reads_opcode_list3_gain_maps_per_channel() {
        let area = [0, 0, 300, 400];
        // One map for all three planes, as DJI and Hasselblad drones write it, before
        // the warp.
        let rgb: Vec<f32> = (0..6)
            .flat_map(|i| [1. + i as f32 * 0.1, 1., 1.5])
            .collect();
        let warp = {
            let mut w = 1u32.to_be_bytes().to_vec();
            w.extend(be(&[1., 0.01, 0., 0., 0., 0., 0.5, 0.5]));
            w
        };
        let list = lists(&[(9, gain_map(area, 0, 3, 3, &rgb)), (1, warp.clone())]);
        let grid = gains_of(&list, [300, 400]).unwrap();
        assert_eq!((grid.points, grid.planes), ([2, 3], 3));
        assert_eq!(grid.gain(0., 0.), [1., 1., 1.5]);
        // Towards the last point, and halfway along the first row: bilinear.
        let [r, ..] = grid.gain(0.9999, 0.9999);
        assert!((r - 1.5).abs() < 1e-3);
        let [r, ..] = grid.gain(0., 0.25);
        assert!((r - 1.05).abs() < 1e-6);
        // Outside the image, nothing.
        assert_eq!(grid.gain(1., 0.5), [1.; 3]);
        // A map per plane, and a plane without one keeps its level.
        let list = lists(&[
            (9, gain_map(area, 0, 1, 1, &[2.; 6])),
            (9, gain_map(area, 2, 1, 1, &[3.; 6])),
        ]);
        assert_eq!(
            gains_of(&list, [300, 400]).unwrap().gain(0.5, 0.5),
            [2., 1., 3.]
        );
        // A map of one plane for all three.
        let list = lists(&[(9, gain_map(area, 0, 3, 1, &[2.; 6]))]);
        assert_eq!(gains_of(&list, [300, 400]).unwrap().gain(0.5, 0.5), [2.; 3]);
        // Planes from 1: each reads the map's plane of its own index, as the DNG SDK
        // does, the map's last for planes beyond it.
        let two: Vec<f32> = (0..6).flat_map(|_| [2., 3.]).collect();
        let list = lists(&[(9, gain_map(area, 1, 2, 2, &two))]);
        assert_eq!(
            gains_of(&list, [300, 400]).unwrap().gain(0.5, 0.5),
            [1., 3., 3.]
        );
        // A map of part of the image, after the warp (the Sigma fp's): no gain outside
        // its area, and its points over the area.
        let list = lists(&[
            (1, warp.clone()),
            (9, gain_map([30, 40, 270, 360], 0, 3, 3, &rgb)),
        ]);
        let grid = gains_of(&list, [300, 400]).unwrap();
        assert!(grid.after_warp);
        assert_eq!(grid.gain(0.05, 0.5), [1.; 3]);
        // Inside it, the points are over the whole image, as without an area.
        assert_eq!(grid.gain(0.5, 0.5), [1.25, 1., 1.5]);
        assert!(
            !gains_of(&lists(&[(9, gain_map(area, 0, 3, 3, &rgb))]), [300, 400])
                .unwrap()
                .after_warp
        );
        // Grids beyond 256 points a side, however large, are not read.
        let mut huge = gain_map(area, 0, 3, 3, &[2.; 18]);
        huge[32..40].copy_from_slice(&[u32::MAX.to_be_bytes(), u32::MAX.to_be_bytes()].concat());
        assert!(gains_of(&lists(&[(9, huge)]), [300, 400]).is_none());
        // Planes beyond the image's three, however large, are not read.
        assert!(
            gains_of(
                &lists(&[(9, gain_map(area, u32::MAX, 2, 1, &[2.; 6]))]),
                [300, 400]
            )
            .is_none()
        );
        // Maps beyond the image, with a warp between them, or of gains 1, are not read.
        for (list, size) in [
            (lists(&[(9, gain_map(area, 0, 3, 3, &rgb))]), [290, 400]),
            (
                lists(&[
                    (9, gain_map(area, 0, 1, 1, &[2.; 6])),
                    (1, warp),
                    (9, gain_map(area, 1, 1, 1, &[2.; 6])),
                ]),
                [300, 400],
            ),
            (lists(&[(9, gain_map(area, 0, 3, 1, &[1.; 6]))]), [300, 400]),
            // Two maps on one plane, and gains a lens correction does not hold.
            (
                lists(&[
                    (9, gain_map(area, 0, 1, 1, &[2.; 6])),
                    (9, gain_map(area, 0, 1, 1, &[3.; 6])),
                ]),
                [300, 400],
            ),
            (lists(&[(9, gain_map(area, 0, 3, 1, &[9.; 6]))]), [300, 400]),
        ] {
            assert!(gains_of(&list, size).is_none());
        }
    }
    /// A minimal DNG of `width` × `height` with these further IFD0 tags of undefined
    /// bytes (opcode lists, a UniqueCameraModel), in ascending order, as [`read`] reads it.
    fn dng_with(width: u32, height: u32, tags: &[(u16, Vec<u8>)]) -> Dng {
        let mut entries = vec![
            (256u16, 4u16, 1u32, width.to_le_bytes().to_vec()),
            (257, 4, 1, height.to_le_bytes().to_vec()),
            (273, 4, 1, 0u32.to_le_bytes().to_vec()),
            (50706, 1, 4, vec![1, 4, 0, 0]),
        ];
        entries.extend(
            tags.iter()
                .map(|(tag, bytes)| (*tag, 7, bytes.len() as u32, bytes.clone())),
        );
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        bytes.extend((entries.len() as u16).to_le_bytes());
        let mut data: Vec<u8> = Vec::new();
        for (tag, kind, count, value) in &entries {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(count.to_le_bytes());
            if value.len() <= 4 {
                bytes.extend(value.iter().copied().chain([0; 4]).take(4));
            } else {
                let at = 8 + 2 + entries.len() * 12 + 4 + data.len();
                bytes.extend((at as u32).to_le_bytes());
                data.extend(value);
            }
        }
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(data);
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), bytes).unwrap();
        read(f.path()).unwrap()
    }
    fn vignetting(dng: &Dng) -> &Radial {
        let lens = dng.lens.as_ref().expect("a lens correction");
        lens.vignetting.as_ref().expect("vignetting")
    }
    /// A FixVignetteRadial in OpcodeList3, where phones and drones put it (an iPhone's
    /// alone; a DJI FC7303's before its warp and gain map), is the photo's
    /// vignetting like one in OpcodeList2. Camera Raw applies it: without it an iPhone
    /// XS Max photo's corners rendered 1 stop darker than Camera Raw's.
    #[test]
    fn reads_a_vignette_from_opcode_list3() {
        // A DJI FC220's opcode, alone in the list, on its 4000 × 3000 image.
        let k = [2.2847, -5.3943, 16.1074, -18.2383, 7.4375];
        let corner: f64 = 1. + k.iter().sum::<f64>();
        let alone = lists(&[(3, be(&[k[0], k[1], k[2], k[3], k[4], 0.5, 0.5]))]);
        let drone = dng_with(4000, 3000, &[(51022, alone)]);
        let at_corner = f64::from(vignetting(&drone).eval(1.));
        assert!((at_corner - corner).abs() < 2e-3, "{at_corner}");
        let lens = drone.lens.as_ref().unwrap();
        // Camera Raw measures the photo after it, as after that list's GainMap.
        assert!(lens.default_on && lens.vignetting_measured);
        // Before a warp and a gain map (a DJI FC7303's order): each is read.
        let centred = be(&[0.3, 0.1, 0., 0., 0., 0.5, 0.5]);
        let warp = {
            let mut w = 1u32.to_be_bytes().to_vec();
            w.extend(be(&[1., 0.01, 0., 0., 0., 0., 0.5, 0.5]));
            w
        };
        let gains = gain_map([0, 0, 3024, 4032], 0, 3, 1, &[2.; 6]);
        let all = lists(&[(3, centred.clone()), (1, warp.clone()), (9, gains)]);
        let drone = dng_with(4032, 3024, &[(51022, all)]);
        let lens = drone.lens.as_ref().unwrap();
        assert!((vignetting(&drone).eval(1.) - 1.4).abs() < 1e-3);
        assert!(lens.distortion.is_some() && lens.gain_map.is_some());
        // After a warp it would apply to the corrected image, where the renderer does
        // not evaluate vignetting (no file seen): left out, the warp kept.
        let after = lists(&[(1, warp.clone()), (3, centred.clone())]);
        let after = dng_with(4032, 3024, &[(51022, after)]);
        let lens = after.lens.as_ref().unwrap();
        assert!(lens.vignetting.is_none() && lens.distortion.is_some());
        assert!(!lens.vignetting_measured);
        // OpcodeList2's is read too, and one in each list about one centre
        // multiply, as applying both does.
        let second = dng_with(4032, 3024, &[(51009, lists(&[(3, centred.clone())]))]);
        assert!((vignetting(&second).eval(1.) - 1.4).abs() < 1e-3);
        assert!(!second.lens.as_ref().unwrap().vignetting_measured);
        let both = dng_with(
            4032,
            3024,
            &[
                (51009, lists(&[(3, centred.clone())])),
                (51022, lists(&[(3, centred)])),
            ],
        );
        assert!((vignetting(&both).eval(1.) - 1.96).abs() < 2e-3);
        assert!(both.lens.as_ref().unwrap().vignetting_measured);
        // A gain the correction's tables do not hold is left out without the warp.
        let steep = lists(&[(3, be(&[9., 0., 0., 0., 0., 0.5, 0.5])), (1, warp)]);
        let steep = dng_with(4032, 3024, &[(51022, steep)]);
        let lens = steep.lens.as_ref().unwrap();
        assert!(lens.vignetting.is_none() && lens.distortion.is_some());
        assert!(!lens.vignetting_measured);
    }
    /// Camera Raw limits the gain of the iPhones' own strong opcode: an iPhone XS Max's
    /// wide camera states 3.43 at the corner and renders with 2.5 there, the gain above
    /// 1 scaled alike at every radius. Applied in full, such a photo's corners rendered
    /// 0.3 stop brighter than Camera Raw's.
    #[test]
    fn limits_the_vignette_gain_of_the_iphones_camera_raw_limits() {
        // The wide camera's opcode, on its 4032 × 3024 image.
        let k = [1.5123, 4.1918, -9.2382, 8.7175, -2.7503];
        let centre = [0.49976f32, 0.49841];
        let params = be(&[k[0], k[1], k[2], k[3], k[4], 0.49976, 0.49841]);
        let stated = |r: f64| 1. + (0..5).map(|i| k[i] * r.powi(2 * i as i32 + 2)).sum::<f64>();
        let far = crate::optics::reach(centre, [4032., 3024.]);
        let photo = |camera: &str, list: u16| {
            let name = (50708, format!("{camera}\0").into_bytes());
            dng_with(4032, 3024, &[name, (list, lists(&[(3, params.clone())]))])
        };
        let gain = |dng: &Dng, r: f64| f64::from(vignetting(dng).eval(far * r as f32));
        let share = 1.5 / (stated(1.) - 1.);
        for list in [51009, 51022] {
            let wide = photo("iPhone11,6 back camera", list);
            assert_eq!(wide.lens.as_ref().unwrap().centre, centre);
            assert!((gain(&wide, 1.) - 2.5).abs() < 2e-3, "{}", gain(&wide, 1.));
            let half = 1. + share * (stated(0.5) - 1.);
            assert!(
                (gain(&wide, 0.5) - half).abs() < 2e-3,
                "{}",
                gain(&wide, 0.5)
            );
        }
        // Its telephoto camera is limited too, which its own opcode (1.56) never reaches.
        let telephoto = photo("iPhone11,6 back telephoto camera", 51022);
        assert!((gain(&telephoto, 1.) - 2.5).abs() < 2e-3);
        let weak = be(&[0.1135, 3.2415, -7.9973, 7.7698, -2.5675, 0.48985, 0.49282]);
        let name = (50708, b"iPhone11,6 back telephoto camera\0".to_vec());
        let telephoto = dng_with(4032, 3024, &[name, (51022, lists(&[(3, weak)]))]);
        let far = crate::optics::reach([0.48985, 0.49282], [4032., 3024.]);
        assert!((vignetting(&telephoto).eval(far) - 1.56).abs() < 2e-3);
        // Cameras Camera Raw does not limit: an iPhone 12 Pro, an ultra wide camera, a
        // front camera, a file that names none.
        for camera in [
            "iPhone13,3 back camera",
            "iPhone12,3 back ultra wide camera",
            "iPhone11,6 front camera",
            "iPhone11,8 back telephoto camera",
            "FC220",
        ] {
            let full = photo(camera, 51022);
            assert!((gain(&full, 1.) - stated(1.)).abs() < 3e-3, "{camera}");
        }
        let unnamed = dng_with(4032, 3024, &[(51022, lists(&[(3, params.clone())]))]);
        assert!((gain(&unnamed, 1.) - stated(1.)).abs() < 3e-3);
    }
    #[test]
    fn non_dng_files_are_ignored() {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), b"II*\0\x08\0\0\0\0\0\0\0").unwrap();
        assert!(read(f.path()).is_none());
    }

    #[test]
    fn reads_distortion_correction_already_applied_from_embedded_xmp() {
        let with_xmp = |xml: &[u8]| dng_with(400, 300, &[(700, xml.to_vec())]);
        // Attribute form (as `xmp::write::merged_dng_packet` writes for panoramas),
        // with trailing NUL padding and case-insensitive boolean.
        let mut attr = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:aux="http://ns.adobe.com/exif/1.0/aux/"
    aux:IsMergedPanorama="True"
    aux:DistortionCorrectionAlreadyApplied="True"/>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#
            .to_vec();
        attr.extend_from_slice(&[0, 0]);
        assert!(with_xmp(&attr).distortion_correction_already_applied);

        // Element form under `x:xapmeta` with lowercase boolean and surrounding spaces.
        let elem = br#"<x:xapmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/">
   <aux:DistortionCorrectionAlreadyApplied> true </aux:DistortionCorrectionAlreadyApplied>
  </rdf:Description>
 </rdf:RDF>
</x:xapmeta>"#;
        assert!(with_xmp(elem).distortion_correction_already_applied);

        // Bare `rdf:RDF` root.
        let bare = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description xmlns:aux="http://ns.adobe.com/exif/1.0/aux/"
   aux:DistortionCorrectionAlreadyApplied="True"/>
</rdf:RDF>"#;
        assert!(with_xmp(bare).distortion_correction_already_applied);

        // Multiple `rdf:about=""` descriptions for the same subject combine, and a
        // sole non-empty `rdf:about` subject (e.g. a UUID) is still read.
        let split = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:CreatorTool="test"/>
  <rdf:Description rdf:about="" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/"
    aux:DistortionCorrectionAlreadyApplied="True"/>
 </rdf:RDF>
</x:xmpmeta>"#;
        assert!(with_xmp(split).distortion_correction_already_applied);
        let uuid = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="uuid:1234" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/"
    aux:DistortionCorrectionAlreadyApplied="True"/>
 </rdf:RDF>
</x:xmpmeta>"#;
        assert!(with_xmp(uuid).distortion_correction_already_applied);

        // Child element overrides attribute (`False` beats `True`).
        let overridden = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:aux="http://ns.adobe.com/exif/1.0/aux/"
    aux:DistortionCorrectionAlreadyApplied="True">
   <aux:DistortionCorrectionAlreadyApplied>False</aux:DistortionCorrectionAlreadyApplied>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
        assert!(!with_xmp(overridden).distortion_correction_already_applied);

        // False, absent, malformed, wrong namespace, or nested inside a property
        // (e.g. a history entry) must not set the flag.
        for negative in [
            &b""[..],
            b"not xml at all",
            br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:aux="http://ns.adobe.com/exif/1.0/aux/" aux:DistortionCorrectionAlreadyApplied="False"/></rdf:RDF></x:xmpmeta>"#,
            br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:aux="http://example.com/other/" aux:DistortionCorrectionAlreadyApplied="True"/></rdf:RDF></x:xmpmeta>"#,
            br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/"><xmpMM:History><rdf:Seq><rdf:li><rdf:Description aux:DistortionCorrectionAlreadyApplied="True"/></rdf:li></rdf:Seq></xmpMM:History></rdf:Description></rdf:RDF></x:xmpmeta>"#,
            // A different RDF subject must not override the image's own `rdf:about=""` subject.
            br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/" aux:DistortionCorrectionAlreadyApplied="False"/><rdf:Description rdf:about="other" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/" aux:DistortionCorrectionAlreadyApplied="True"/></rdf:RDF></x:xmpmeta>"#,
            br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:CreatorTool="test"/><rdf:Description rdf:about="other" xmlns:aux="http://ns.adobe.com/exif/1.0/aux/" aux:DistortionCorrectionAlreadyApplied="True"/></rdf:RDF></x:xmpmeta>"#,
        ] {
            assert!(
                !with_xmp(negative).distortion_correction_already_applied,
                "unexpectedly true for {:?}",
                String::from_utf8_lossy(negative)
            );
        }
        assert!(!dng_with(400, 300, &[]).distortion_correction_already_applied);
    }
}
