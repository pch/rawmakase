//! Opening a photo: the RAW decoder's facts about the file ([`Raw::open_file`]), then what
//! the file says beyond them and what the user's libraries add: the lens tables
//! the camera embedded, a DNG's profile, baseline exposure, color matrix, lens
//! and default crop, and the imported lens profiles that fit. Everything that
//! develops, previews or exports a photo opens it here; the Library's
//! thumbnails, which need only the file's facts and its embedded preview,
//! use [`Raw::open_file`] and `raw::thumbnail_reaching`.
use crate::raster;
use crate::raw::Raw;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rawmakase_model::camera_data::{CameraImage, Metadata, Source};
use std::path::Path;

/// The imported lens profiles a photo is opened with: the caller's, one handle
/// shared by everything that opens photos (Develop's loaders, the Library's
/// previews, exports, Sync Settings), so they are read once each time the files
/// change, not once per thread.
pub use rawmakase_model::lens::lcp::Profiles as LensProfiles;

/// A photo opened for developing: a RAW still to decode, or a rendered file
/// already decoded (it has no half-size or cached stage).
pub enum Opened {
    Raw(Raw),
    Rendered(CameraImage),
}
impl Opened {
    pub fn metadata(&self) -> &Metadata {
        match self {
            Opened::Raw(raw) => &raw.metadata,
            Opened::Rendered(image) => &image.metadata,
        }
    }
}

/// Opens `bytes` (with original `filename` for extension hints) as a RAW or rendered
/// photo directly in memory without touching the filesystem. Explicitly refuses
/// unsupported formats such as HEIC/HEIF with a clear message.
pub fn open_bytes(
    bytes: Vec<u8>,
    filename: &str,
    lenses: &LensProfiles,
    cancel: Cancel<'_>,
) -> Result<Opened> {
    cancel.check("Opening cancelled")?;
    let path = Path::new(filename);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "heic" | "heif" | "hif") {
        anyhow::bail!(
            "HEIC/HEIF files are not supported in RAWmakase Web. Please use RAW (DNG, ARW, CR3, RAF, NEF, ORF, RW2) or JPEG, PNG, or WebP."
        );
    }
    let looks_like_rendered = crate::raw::is_rendered_bytes(&bytes);
    let try_raw = if rawmakase_model::storage::is_raw(path) {
        !looks_like_rendered
    } else if matches!(ext.as_str(), "tif" | "tiff" | "") {
        crate::raw::may_be_raw_tiff_bytes(&bytes)
            || rawmakase_model::dng::read_bytes(&bytes).is_some()
    } else {
        false
    };
    if try_raw {
        let dng = crate::dng::read_bytes(&bytes);
        if rawmakase_model::storage::is_raw(path) {
            let mut raw = Raw::open_bytes(bytes)?;
            apply_dng_and_lens(&mut raw, dng, lenses);
            return Ok(Opened::Raw(raw));
        }
        if let Ok(mut raw) = Raw::open_bytes(bytes.clone()) {
            apply_dng_and_lens(&mut raw, dng, lenses);
            return Ok(Opened::Raw(raw));
        }
    }
    let image = raster::open_bytes(&bytes, filename, cancel)?;
    let mut image = rawmakase_engine::develop::rendered::to_scene(image);
    image.pixels.share();
    Ok(Opened::Rendered(image))
}

/// Opens `path` as [`source`] says: as a RAW, or as a rendered file
/// ([`raster`]). A rendered file opens as the scene its default rendering is of
/// (`develop::rendered`), which Develop renders as a raw scene. A TIFF under a
/// name the Library lists neither as a RAW nor as a rendered format, as an
/// Olympus high-resolution ORI (an ORF by another name) or a Sinarback STI
/// is, opens as the RAW it is when the RAW decoders read it, though [`source`]
/// calls it rendered. The Library never lists such a file from a folder,
/// though an imported Lightroom catalog's rows may have such names. A
/// cancelled open says so when either opener saw it.
///
/// This is the desktop's opening: a file its Library lists as rendered (a
/// `.tif`, a `.jpg`) opens rendered, as its thumbnail, its starting settings
/// and its catalog row have it, until the desktop moves to
/// [`open_by_content`]'s rule with a catalog pass. [`open_by_content`] opens
/// such a file as the RAW it may be.
pub fn open_source(path: &Path, lenses: &LensProfiles, cancel: Cancel<'_>) -> Result<Opened> {
    match source(path) {
        Source::Raw => open(path, lenses).map(Opened::Raw),
        Source::Rendered if unlisted_tiff(path) => raw_else_rendered(path, lenses, cancel),
        Source::Rendered => rendered(path, cancel),
    }
}

/// Opens `path` as [`open_source`] does, and a file named as a rendered
/// file that is a RAW as that RAW: a RAW some cameras save as a TIFF (the
/// EOS-1D's and 1Ds's, Kodak's DCS, Phase One's and Leaf's backs, a DNG so
/// named) when [`crate::raw::may_be_raw_tiff`] finds its container's mark,
/// and a Raspberry Pi's JPEG with its raw block
/// ([`crate::raw::is_raspberry_pi_raw`]). For a caller with no Library to
/// agree with, the embedding library, which opens one file as what it is.
/// Asking costs a TIFF a few small reads and a JPEG a read of the file whole
/// before it is decoded.
pub fn open_by_content(path: &Path, lenses: &LensProfiles, cancel: Cancel<'_>) -> Result<Opened> {
    use rawmakase_model::storage::RasterFormat;
    let ask_the_raw_decoders = match (source(path), RasterFormat::of(path)) {
        (Source::Raw, _) => return open(path, lenses).map(Opened::Raw),
        (Source::Rendered, Some(RasterFormat::Tiff)) => crate::raw::may_be_raw_tiff(path),
        (Source::Rendered, Some(RasterFormat::Jpeg)) => crate::raw::is_raspberry_pi_raw(path),
        (Source::Rendered, _) => unlisted_tiff(path),
    };
    if ask_the_raw_decoders {
        raw_else_rendered(path, lenses, cancel)
    } else {
        rendered(path, cancel)
    }
}

/// Opens `path` as a RAW when the RAW decoders read it, else as a rendered
/// file; the RAW decoders' error when it is neither, unless the open was
/// cancelled.
fn raw_else_rendered(path: &Path, lenses: &LensProfiles, cancel: Cancel<'_>) -> Result<Opened> {
    match open(path, lenses) {
        Ok(raw) => Ok(Opened::Raw(raw)),
        Err(e) => rendered(path, cancel)
            .map_err(|rendered| if cancel.is_cancelled() { rendered } else { e }),
    }
}

/// Whether `path` is a TIFF under a name the Library lists neither as a RAW
/// nor as a rendered format (an ORI, an STI), which both openings ask the RAW
/// decoders about.
fn unlisted_tiff(path: &Path) -> bool {
    !rawmakase_model::storage::is_raw(path)
        && rawmakase_model::storage::RasterFormat::of(path).is_none()
        && crate::raw::starts_as_tiff(path)
}

fn rendered(path: &Path, cancel: Cancel<'_>) -> Result<Opened> {
    raster::open(path, cancel).map(|image| {
        let mut image = rawmakase_engine::develop::rendered::to_scene(image);
        // Its recovered image is the file as it is (`develop::quality::recovered`):
        // sharing the pixels lets the two be one buffer.
        image.pixels.share();
        Opened::Rendered(image)
    })
}

/// What [`open_source`] opens `path` as, and so how a photo's file is
/// decoded wherever that matters: a RAW, or a rendered file. A file is a RAW
/// when its extension is a RAW's, unless its content is a JPEG or a PNG
/// ([`crate::raw::is_rendered`]), as when a photo tool has saved an edited
/// JPEG under its RAW's name. Reads the first bytes of a file named as a RAW
/// (a JPEG or a PNG whole). A file that can't be read is a RAW, whose
/// opening then says what is wrong. A TIFF under a name listed neither way
/// is rendered here, and [`open_source`] opens it as a RAW when it is one.
pub fn source(path: &Path) -> Source {
    if rawmakase_model::storage::is_raw(path) && !crate::raw::is_rendered(path) {
        Source::Raw
    } else {
        Source::Rendered
    }
}

/// Whether [`open_source`] may open `path` as a RAW (and therefore consult the
/// decode cache before reading the file): a file with a RAW extension (unless its
/// bytes are JPEG/PNG), or an unlisted TIFF (`.ori`, `.sti`). Files listed by
/// [`RasterFormat`](rawmakase_model::storage::RasterFormat) (`.tif`, `.jpg`, etc.)
/// always open rendered on the desktop and return `false`.
pub fn opens_as_raw(path: &Path) -> bool {
    match source(path) {
        Source::Raw => true,
        Source::Rendered => unlisted_tiff(path),
    }
}

/// The camera's EXIF of the photo at `path`, which exports carry and the
/// catalog's defaults give way to: `exif::read`'s, else, for a CR3, MRW or
/// X3F, what RAWmakase's RAW decoders find in the container
/// (`raw::camera_exif`). `None` when the file has none, e.g. a CRW.
pub fn camera_exif(path: &Path) -> Option<rawmakase_interop::exif::CameraExif> {
    rawmakase_interop::exif::read(path).or_else(|| crate::raw::camera_exif(path))
}

/// The XMP a camera embeds in a RAW the catalog can't read it from itself,
/// a CR3's (an in-camera rating, title or description), found by
/// RAWmakase's RAW decoders; nothing decoded. `None` for other files.
pub fn raw_xmp(path: &Path) -> Option<Vec<u8>> {
    crate::raw::embedded_xmp(path)
}

/// The photo at `path`, opened for developing, with the profiles of `lenses`
/// that fit it.
pub fn open(path: &Path, lenses: &LensProfiles) -> Result<Raw> {
    with_file_facts(path, Raw::open_file(path)?, lenses)
}

/// The metadata [`open`] gives the RAW at `path`, from its header read in
/// pieces, without its sensor data ([`Raw::open_header`]): for
/// photo info, where reading the whole file is most of the cost and takes
/// the file's size in memory. Facts the readers take from the sensor data (measured black
/// levels) are not to be relied on. An error when the header can't be read
/// that way, or gives none of ISO, shutter speed and aperture; the caller then
/// opens the file whole.
pub fn header_metadata(path: &Path, lenses: &LensProfiles) -> Result<crate::camera_data::Metadata> {
    let metadata = with_file_facts(path, Raw::open_header(path)?, lenses)?.metadata;
    // An EXIF directory beyond the parts read reads as empty, and photo info
    // is kept once read: none of ISO, shutter speed and aperture is read from
    // the file whole instead, as a file truly without them is today.
    anyhow::ensure!(
        has_exposure(&metadata),
        "No exposure found without reading the whole file"
    );
    Ok(metadata)
}

/// The metadata [`open_source`] gives the photo at `path`, from its header
/// alone without decoding its pixels: [`header_metadata`] for a RAW, and
/// [`raster::metadata`] for a rendered file. An unlisted TIFF (`.ori`, `.sti`)
/// only succeeds when [`header_metadata`] reads it as a RAW; otherwise it
/// returns an error so the caller falls back to [`open_source`] (which tries a
/// full RAW open before treating it as rendered).
pub fn source_metadata(path: &Path, lenses: &LensProfiles) -> Result<crate::camera_data::Metadata> {
    match source(path) {
        Source::Raw => header_metadata(path, lenses),
        Source::Rendered if unlisted_tiff(path) => header_metadata(path, lenses),
        Source::Rendered => raster::metadata(path),
    }
}

/// Whether `metadata` has any of ISO, shutter speed and aperture.
fn has_exposure(metadata: &crate::camera_data::Metadata) -> bool {
    metadata.iso > 0. || metadata.shutter > 0. || metadata.aperture > 0.
}

/// The imported lens profiles that fit the photo `metadata` describes: what
/// [`open`] gives a photo, for a photo opened another way (an editable
/// preview, whose facts are its original's).
pub fn lens_profiles(
    metadata: &Metadata,
    lenses: &LensProfiles,
) -> rawmakase_model::optics::lcp::PhotoProfiles {
    lenses.current().for_photo(metadata)
}

/// Matches imported lens profiles against `metadata` and fills in the lens name
/// when the file recorded only a numeric lens ID or focal/aperture range.
pub fn apply_lens_profiles(metadata: &mut Metadata, lenses: &LensProfiles) {
    // Only clear `lens_model` when it was synthesized on an earlier open, never
    // a lens name recorded by the file itself.
    if metadata.lens_model_derived {
        metadata.lens_model.clear();
        metadata.lens_model_derived = false;
    }
    metadata.lens_profiles = lens_profiles(metadata, lenses);
    // Pentax bodies record no lens name, only the lens ID: name the lens as the
    // profile matched by that ID does. Matched first, as the ID only counts for a
    // file without a lens name.
    if let Some(lens) = metadata.lens_profiles.lens_by_id(metadata) {
        metadata.lens_model = lens.to_string();
        metadata.lens_model_derived = true;
    }
    // Older Nikon bodies record no lens name either, only the lens's focal range and
    // apertures: name it from those, as Camera Raw does, so Lensfun can match it.
    if metadata.lens_model.is_empty()
        && let Some(info) = metadata.lens_info
    {
        metadata.lens_model = rawmakase_model::lens::lcp::lens_info_name(info);
        metadata.lens_model_derived = true;
    }
}

/// `raw`, opened from `path`, with what the file says beyond the decoders'
/// facts: lens tables, a DNG's profile and hints, and the imported lens
/// profiles.
fn with_file_facts(path: &Path, mut raw: Raw, lenses: &LensProfiles) -> Result<Raw> {
    let builtin = crate::raw::lens::read_builtin(path, &raw.metadata);
    (raw.metadata.lens, raw.metadata.lens_stand_in) = (builtin.lens, builtin.stand_in);
    let dng = crate::dng::read(path);
    apply_dng_and_lens(&mut raw, dng, lenses);
    Ok(raw)
}

fn apply_dng_and_lens(raw: &mut Raw, dng: Option<crate::dng::Dng>, lenses: &LensProfiles) {
    let metadata = &mut raw.metadata;
    if let Some(dng) = dng {
        // 0 is the DNG default; the camera table is for other raw formats.
        metadata.baseline_exposure = Some(dng.baseline_exposure.unwrap_or(0.));
        metadata.dng_neutral_calibration = dng.neutral_calibration;
        metadata.distortion_correction_already_applied = dng.distortion_correction_already_applied;
        // A profile needs a forward matrix; one written as color matrices alone
        // still describes the camera's color, so keep that when it is all there is.
        let profile = dng
            .profile
            .as_deref()
            .and_then(|dcp| crate::camera_profiles::from_bytes(dcp).ok());
        let color_matrix = match profile {
            Some(_) => None,
            None => dng
                .profile
                .as_deref()
                .and_then(|dcp| crate::camera_profiles::d65_color_matrix(dcp).ok().flatten()),
        };
        if profile.is_none() && color_matrix.is_some() {
            metadata.dng_matrix_profile_signature = dng
                .profile_calibration_signature
                .filter(|signature| !signature.is_empty());
        }
        let fits = profile
            .as_ref()
            .is_some_and(|p| p.ensure_camera(metadata).is_ok());
        metadata.embedded_profile_status = embedded_profile_status(
            dng.profile.is_some() || dng.profile_unreadable,
            profile.is_some().then_some(fits),
            color_matrix.is_some(),
        );
        metadata.embedded_dcp = dng.profile.filter(|_| fits).map(std::sync::Arc::from);
        // A DNG the decoder found no XYZ-to-camera matrix for, written with
        // color matrices but no profile, would render without a profile at
        // all. Take the file's D65 matrix then: the same matrix in the same
        // direction, so nothing downstream has to know where it came from. A
        // camera the decoder has a matrix for keeps it.
        if metadata.embedded_dcp.is_none()
            && metadata.cam_xyz.iter().flatten().all(|v| *v == 0.)
            && let Some(matrix) = color_matrix
            && matrix.iter().flatten().any(|v| *v != 0.)
        {
            metadata.cam_xyz = matrix;
            metadata.matrix_source = rawmakase_model::camera_data::MatrixSource::File;
        }
        if dng.lens.is_some() {
            metadata.lens = dng.lens;
            metadata.lens_stand_in = None;
        }
        if let Some(crop) = dng.crop {
            metadata.apply_default_crop(crop);
        }
        // Exact where the decoder rounds it to whole, even pixels.
        if dng.user_crop.is_some() {
            metadata.camera_crop = dng.user_crop.filter(|c| *c != [0., 0., 1., 1.]);
        }
    }
    apply_lens_profiles(metadata, lenses);
}

/// What a DNG's embedded profile tags are to its photo: none, a profile that
/// parses and fits the camera, one for another camera, color matrices alone, or
/// tags that are neither (an error that must not read as no profile). `parsed`
/// is whether a profile parsed, and then whether it fits the camera.
fn embedded_profile_status(
    present: bool,
    parsed: Option<bool>,
    matrix_only: bool,
) -> rawmakase_model::camera_data::EmbeddedProfileStatus {
    use rawmakase_model::camera_data::EmbeddedProfileStatus as S;
    match (present, parsed, matrix_only) {
        (false, ..) => S::None,
        (true, Some(true), _) => S::Usable,
        (true, Some(false), _) => S::OtherCamera,
        (true, None, true) => S::MatrixOnly,
        (true, None, false) => S::Unreadable,
    }
}
#[cfg(test)]
mod tests {
    /// Every RAW in `RAWMAKASE_HEADER_FIXTURES` (paths separated by `:`, folders
    /// searched) has the same photo info from its header read in pieces as
    /// from the file opened whole; prints for each variant how many gave the
    /// same, how many another and how many only read whole (by extension where
    /// the header isn't read in pieces), and fails if any gave another.
    #[test]
    #[ignore = "Set RAWMAKASE_HEADER_FIXTURES to RAWs or folders of them"]
    fn photo_info_from_the_header_is_the_whole_file_s() {
        use rawmakase_model::metadata::PhotoInfo;
        use std::collections::BTreeMap;
        let list = std::env::var("RAWMAKASE_HEADER_FIXTURES").expect("RAWMAKASE_HEADER_FIXTURES");
        let mut todo: Vec<std::path::PathBuf> = std::env::split_paths(&list).collect();
        // Per variant: the same, another, read whole.
        let mut tally: BTreeMap<String, [u32; 3]> = BTreeMap::new();
        let mut differ = Vec::new();
        while let Some(path) = todo.pop() {
            if path.is_dir() {
                todo.extend(
                    std::fs::read_dir(&path)
                        .unwrap()
                        .flatten()
                        .map(|e| e.path()),
                );
                continue;
            }
            if !rawmakase_model::storage::is_raw(&path) {
                continue;
            }
            let Ok(whole) = super::open(&path, &crate::photo::LensProfiles::none()) else {
                continue;
            };
            let variant = crate::raw::header_variant(&path);
            let extension = path.extension().unwrap_or_default().to_string_lossy();
            let counts = tally
                .entry(variant.unwrap_or_else(|| format!("{} files", extension.to_uppercase())))
                .or_default();
            let Ok(header) = super::header_metadata(&path, &crate::photo::LensProfiles::none())
            else {
                counts[2] += 1;
                continue;
            };
            let (header_info, whole_info) = (
                PhotoInfo::from_metadata(&header),
                PhotoInfo::from_metadata(&whole.metadata),
            );
            if header_info == whole_info
                && header.camera_look == whole.metadata.camera_look
                && header.aspect_marker == whole.metadata.aspect_marker
            {
                counts[0] += 1;
            } else {
                counts[1] += 1;
                eprintln!(
                    "another: {}\n  info: {header_info:?} vs {whole_info:?}\n  camera_look: {:?} vs {:?}\n  aspect_marker: {:?} vs {:?}",
                    path.display(),
                    header.camera_look,
                    whole.metadata.camera_look,
                    header.aspect_marker,
                    whole.metadata.aspect_marker
                );
                differ.push(path.display().to_string());
            }
        }
        for (variant, [same, other, whole]) in &tally {
            eprintln!("{variant}: same {same}, another {other}, read whole {whole}");
        }
        assert!(tally.values().any(|counts| counts[0] > 0));
        assert!(differ.is_empty(), "another photo info: {differ:?}");
    }

    /// A header counts as read only with any of ISO, shutter speed and
    /// aperture; `header_metadata` is an error without.
    #[test]
    fn a_header_needs_some_exposure() {
        use crate::camera_data::Metadata;
        assert!(!super::has_exposure(&Metadata::default()));
        for metadata in [
            Metadata {
                iso: 100.,
                ..Default::default()
            },
            Metadata {
                shutter: 1. / 250.,
                ..Default::default()
            },
            Metadata {
                aperture: 2.8,
                ..Default::default()
            },
        ] {
            assert!(super::has_exposure(&metadata));
        }
    }

    use rawmakase_cancel::Cancel;
    #[test]
    fn an_embedded_profile_is_told_from_none_and_from_an_unreadable_one() {
        use rawmakase_model::camera_data::{EmbeddedProfileStatus as S, MatrixSource};
        let chart = |name: &str| {
            let path = format!(
                "{}/../../tests/corpus/charts/{name}.dng",
                std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")
            );
            super::open(
                std::path::Path::new(&path),
                &crate::photo::LensProfiles::none(),
            )
            .unwrap()
            .metadata
        };
        let named = chart("synthetic-d65");
        assert_eq!(named.embedded_profile_status, S::Usable);
        let matrix = chart("synthetic-d65-matrix-only");
        assert_eq!(matrix.embedded_profile_status, S::MatrixOnly);
        assert_eq!(matrix.matrix_source, MatrixSource::File);
        // The chart's IFD0 entries rewritten by `patch` (tag, then the entry's 12
        // bytes), in a copy.
        let dir = tempfile::tempdir().unwrap();
        let patched = |name: &str, patch: &dyn Fn(u16, &mut [u8])| {
            let path = format!(
                "{}/../../tests/corpus/charts/synthetic-d65.dng",
                std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")
            );
            let mut bytes = std::fs::read(path).unwrap();
            let first = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
            let count = u16::from_le_bytes(bytes[first..first + 2].try_into().unwrap()) as usize;
            for i in 0..count {
                let at = first + 2 + i * 12;
                let tag = u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap());
                patch(tag, &mut bytes[at..at + 12]);
            }
            let out = dir.path().join(name);
            std::fs::write(&out, bytes).unwrap();
            super::open(&out, &crate::photo::LensProfiles::none())
                .unwrap()
                .metadata
        };
        // A profile tag whose value lies past the file's end: unreadable, not absent.
        let unreadable = patched("unreadable.dng", &|tag, entry| {
            if tag == 50936 {
                entry[8..].copy_from_slice(&0x7fff_ff00u32.to_le_bytes());
            }
        });
        assert_eq!(unreadable.embedded_profile_status, S::Unreadable);
        // No color tags at all (UniqueCameraModel alone): no profile.
        let colourless = patched("colorless.dng", &|tag, entry| {
            if [50721, 50722, 50938, 50939, 50964, 50965, 50982].contains(&tag) {
                entry[..2].copy_from_slice(&(tag + 10000).to_le_bytes());
            }
        });
        assert_eq!(colourless.embedded_profile_status, S::None);
        // Tags that are there but say nothing usable are not "no profile".
        assert_eq!(
            super::embedded_profile_status(true, None, false),
            S::Unreadable
        );
        assert_eq!(
            super::embedded_profile_status(true, Some(false), false),
            S::OtherCamera
        );
        assert_eq!(super::embedded_profile_status(false, None, false), S::None);
    }
    #[test]
    fn matrix_only_dng_keeps_its_profile_calibration_signature() {
        // Append a new IFD without moving the existing compressed mosaic tiles.
        let chart = format!(
            "{}/../../tests/corpus/charts/synthetic-d65-matrix-only.dng",
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")
        );
        let original = std::fs::read(chart).unwrap();
        assert_eq!(&original[..4], b"II*\0");
        let first = u32::from_le_bytes(original[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(original[first..first + 2].try_into().unwrap()) as usize;
        let gains = [0.9f32, 1., 1.1];
        let mut diagonal = Vec::new();
        for n in [9000i32, 0, 0, 0, 10000, 0, 0, 0, 11000] {
            diagonal.extend(n.to_le_bytes());
            diagonal.extend(10000i32.to_le_bytes());
        }
        let dir = tempfile::tempdir().unwrap();
        for (signature, calibrated) in [("test.profile", true), ("other.profile", false)] {
            let mut bytes = original.clone();
            let mut entries: Vec<Vec<u8>> = original[first + 2..first + 2 + count * 12]
                .as_chunks::<12>()
                .0
                .iter()
                .map(|entry| entry.to_vec())
                .collect();
            for (tag, kind, count, data) in [
                (50723u16, 10u16, 9u32, diagonal.clone()),
                (50724, 10, 9, diagonal.clone()),
                (50931, 2, 13, b"test.profile\0".to_vec()),
                (
                    50932,
                    2,
                    signature.len() as u32 + 1,
                    [signature.as_bytes(), b"\0"].concat(),
                ),
            ] {
                let mut entry = tag.to_le_bytes().to_vec();
                entry.extend(kind.to_le_bytes());
                entry.extend(count.to_le_bytes());
                entry.extend((bytes.len() as u32).to_le_bytes());
                bytes.extend(data);
                if !bytes.len().is_multiple_of(2) {
                    bytes.push(0);
                }
                entries.push(entry);
            }
            entries.sort_by_key(|e| u16::from_le_bytes(e[..2].try_into().unwrap()));
            let offset = (bytes.len() as u32).to_le_bytes();
            bytes[4..8].copy_from_slice(&offset);
            bytes.extend((entries.len() as u16).to_le_bytes());
            for entry in entries {
                bytes.extend(entry);
            }
            bytes.extend(0u32.to_le_bytes());
            let path = dir.path().join("matrix-only.dng");
            std::fs::write(&path, bytes).unwrap();
            let m = super::open(&path, &crate::photo::LensProfiles::none())
                .unwrap()
                .metadata;
            assert!(
                m.embedded_dcp.is_none(),
                "fixture must exercise the matrix-only fallback"
            );
            assert_eq!(m.dng_neutral_calibration.as_ref().unwrap().gains, gains);
            let profile = crate::camera_profiles::CameraProfile::camera_matrix_default(&m).unwrap();
            let mut identity = m.clone();
            identity.dng_neutral_calibration = None;
            let expected = profile.white_balance(5600., 12., &identity).unwrap();
            // Exercise both the unnamed fallback and the actual default profile.
            let color = std::sync::Arc::new(crate::camera_profiles::open::color(&m).unwrap());
            for profiles in [vec![], vec![color]] {
                let recipe = rawmakase_model::model::recipe::Recipe::with_profiles(&m, &profiles);
                let mut edited = recipe;
                edited.temperature = 5600.;
                edited.tint = 12.;
                edited.update_wb(&m);
                let mut restored: rawmakase_model::model::recipe::Recipe =
                    serde_json::from_str(&serde_json::to_string(&edited).unwrap()).unwrap();
                restored.update_wb(&m);
                assert_eq!(restored.wb, edited.wb);
                for c in 0..3 {
                    let want = if calibrated {
                        expected[c] / gains[c]
                    } else {
                        expected[c]
                    };
                    assert!(
                        (edited.wb[c] - want).abs() < 1e-5,
                        "{signature}: {:?} expected channel {c} = {want}",
                        edited.wb
                    );
                }
            }
        }
    }

    /// A little-endian monochrome DNG (linear raw of one sample, a Leica M
    /// Monochrom's levels) of `samples`, `width` a row, written to a closed file.
    fn monochrome_dng(width: u32, samples: &[u16]) -> (tempfile::TempDir, std::path::PathBuf) {
        let height = samples.len() as u32 / width;
        let short = |v: u16| v.to_le_bytes().to_vec();
        let long = |v: u32| v.to_le_bytes().to_vec();
        let entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
            (254, 4, 1, long(0)),
            (256, 4, 1, long(width)),
            (257, 4, 1, long(height)),
            (258, 3, 1, short(16)),
            (259, 3, 1, short(1)),
            (262, 3, 1, short(34892)),
            (271, 2, 6, b"Leica\0".to_vec()),
            (272, 2, 12, b"M Monochrom\0".to_vec()),
            (273, 4, 1, Vec::new()),
            (277, 3, 1, short(1)),
            (278, 4, 1, long(height)),
            (279, 4, 1, long(samples.len() as u32 * 2)),
            (50706, 1, 4, vec![1, 4, 0, 0]),
            (50714, 3, 1, short(220)),
            (50717, 3, 1, short(16383)),
        ];
        let data: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        dng_file(entries, data, "monochrome.dng")
    }

    /// A little-endian linear raw DNG of 16-bit camera RGB `samples` (three a
    /// pixel), `width` × `height`, white 4095, black 0, an identity matrix.
    fn linear_rgb_dng(
        width: u32,
        height: u32,
        samples: &[u16],
    ) -> (tempfile::TempDir, std::path::PathBuf) {
        linear_rgb_dng_with(width, height, samples, Vec::new(), "linear.dng")
    }

    /// [`linear_rgb_dng`] with the tags `extra` too, named `name`.
    fn linear_rgb_dng_with(
        width: u32,
        height: u32,
        samples: &[u16],
        extra: Vec<(u16, u16, u32, Vec<u8>)>,
        name: &str,
    ) -> (tempfile::TempDir, std::path::PathBuf) {
        let short = |v: u16| v.to_le_bytes().to_vec();
        let shorts = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let long = |v: u32| v.to_le_bytes().to_vec();
        let srationals = |v: &[i32]| {
            v.iter()
                .flat_map(|n| [n.to_le_bytes(), 10000i32.to_le_bytes()].concat())
                .collect::<Vec<u8>>()
        };
        let entries = vec![
            (254, 4, 1, long(0)),
            (256, 4, 1, long(width)),
            (257, 4, 1, long(height)),
            (258, 3, 3, shorts(&[16; 3])),
            (259, 3, 1, short(1)),
            (262, 3, 1, short(34892)),
            (271, 2, 6, b"Maker\0".to_vec()),
            (272, 2, 6, b"Model\0".to_vec()),
            (273, 4, 1, Vec::new()),
            (277, 3, 1, short(3)),
            (278, 4, 1, long(height)),
            (279, 4, 1, long(samples.len() as u32 * 2)),
            (50706, 1, 4, vec![1, 4, 0, 0]),
            (50717, 3, 3, shorts(&[4095; 3])),
            (
                50721,
                10,
                9,
                srationals(&[10000, 0, 0, 0, 10000, 0, 0, 0, 10000]),
            ),
            (50778, 3, 1, short(21)),
        ];
        let mut entries: Vec<_> = entries.into_iter().chain(extra).collect();
        entries.sort_by_key(|e| e.0);
        let data: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        dng_file(entries, data, name)
    }

    /// A RAW never takes a rendered scan's rule (`raster::linear_scan`): a linear
    /// DNG with SilverFast's software and its declaration of linear samples opens as
    /// the RAW it is, named as a DNG or as a TIFF, with the pixels of the same DNG
    /// without them.
    #[test]
    fn a_dng_with_silverfasts_declaration_opens_as_the_raw_it_is() {
        use rawmakase_model::camera_data::Decode;
        let rgb: Vec<u16> = (0..4 * 2 * 3)
            .map(|i| (300 + i * 331 % 3500) as u16)
            .collect();
        let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:Silverfast="LSI/" Silverfast:HDRScan="Yes" Silverfast:Gamma="1" Silverfast:GammaMakernotes="1"/></rdf:RDF></x:xmpmeta>"#.to_vec();
        let software = b"SilverFast 9.2.9\0".to_vec();
        let marks = || {
            vec![
                (305, 2, software.len() as u32, software.clone()),
                (700, 1, xmp.len() as u32, xmp.clone()),
            ]
        };
        let (_plain_dir, plain) = linear_rgb_dng(4, 2, &rgb);
        let (_dng_dir, dng) = linear_rgb_dng_with(4, 2, &rgb, marks(), "marked.dng");
        let (_tif_dir, tif) = linear_rgb_dng_with(4, 2, &rgb, marks(), "marked.tif");
        let developed = |opened: super::Opened| match opened {
            super::Opened::Raw(raw) => raw
                .develop(Decode::Full(Default::default()), Cancel::NEVER)
                .unwrap(),
            super::Opened::Rendered(_) => panic!("opened as a rendered file"),
        };
        let lenses = crate::photo::LensProfiles::none();
        let want = developed(super::open_source(&plain, &lenses, Cancel::NEVER).unwrap());
        for opened in [
            super::open_source(&dng, &lenses, Cancel::NEVER).unwrap(),
            super::open_by_content(&tif, &lenses, Cancel::NEVER).unwrap(),
        ] {
            let got = developed(opened);
            assert!(!got.metadata.linear_scan);
            assert_eq!(got.pixels[..], want.pixels[..]);
        }
    }

    /// A DNG SilverFast wrote has no infrared plane: its infrared isn't known to be
    /// a page of its own, and a DNG's grey or masked pages are pictures and
    /// transparency. Only RAWmakase Scanner's marked page is one
    /// (`a_scanners_dng_develops_with_its_infrared_plane`).
    #[test]
    fn a_dng_from_silverfast_has_no_infrared_plane() {
        use rawmakase_model::camera_data::Decode;
        let rgb: Vec<u16> = (0..4 * 2 * 3).map(|i| (300 + i * 97) as u16).collect();
        let software = b"SilverFast 9.2.9\0".to_vec();
        let (_dir, dng) = linear_rgb_dng_with(
            4,
            2,
            &rgb,
            vec![(305, 2, software.len() as u32, software)],
            "scan.dng",
        );
        let lenses = crate::photo::LensProfiles::none();
        let super::Opened::Raw(raw) = super::open_source(&dng, &lenses, Cancel::NEVER).unwrap()
        else {
            panic!("opened as a rendered file");
        };
        assert!(!raw.metadata.has_infrared);
        let image = raw
            .develop(Decode::Full(Default::default()), Cancel::NEVER)
            .unwrap();
        assert!(!image.metadata.has_infrared);
        assert!(image.infrared.plane().is_none());
    }

    /// A scan as RAWmakase Scanner writes it: [`linear_rgb_dng_with`] naming the
    /// scanner as its `Software`, with the tags `extra` too, and its infrared page
    /// of `infrared` (the size of the stored image, `width` × `height`) chained
    /// after it when there is one.
    fn scanner_dng(
        width: u32,
        height: u32,
        samples: &[u16],
        mut extra: Vec<(u16, u16, u32, Vec<u8>)>,
        infrared: Option<&[u16]>,
    ) -> (tempfile::TempDir, std::path::PathBuf) {
        let scanner = b"RAWmakase Scanner\0".to_vec();
        extra.push((305, 2, scanner.len() as u32, scanner.clone()));
        let (dir, path) = linear_rgb_dng_with(width, height, samples, extra, "scan.dng");
        let Some(infrared) = infrared else {
            return (dir, path);
        };
        let short = |v: u16| v.to_le_bytes().to_vec();
        let long = |v: u32| v.to_le_bytes().to_vec();
        let mut f = std::fs::read(&path).unwrap();
        // The first directory's link to the next, which the page becomes.
        let link = 8 + 2 + 12 * u16::from_le_bytes([f[8], f[9]]) as usize;
        f.resize(f.len() + f.len() % 2, 0);
        let strip_at = f.len() as u32;
        f.extend(infrared.iter().flat_map(|v| v.to_le_bytes()));
        let description_at = f.len() as u32;
        f.extend(b"Infrared\0\0");
        let software_at = f.len() as u32;
        f.extend(&scanner);
        f.resize(f.len() + f.len() % 2, 0);
        let at = f.len() as u32;
        f[link..link + 4].copy_from_slice(&long(at));
        let entries: [(u16, u16, u32, Vec<u8>); 11] = [
            (254, 4, 1, long(0x8000_0000)),
            (256, 4, 1, long(width)),
            (257, 4, 1, long(height)),
            (258, 3, 1, short(16)),
            (259, 3, 1, short(1)),
            (262, 3, 1, short(1)),
            (270, 2, 9, long(description_at)),
            (273, 4, 1, long(strip_at)),
            (278, 4, 1, long(height)),
            (279, 4, 1, long(infrared.len() as u32 * 2)),
            (305, 2, scanner.len() as u32, long(software_at)),
        ];
        f.extend(short(entries.len() as u16));
        for (tag, kind, count, value) in entries {
            f.extend(short(tag));
            f.extend(short(kind));
            f.extend(long(count));
            f.extend(value.iter().copied().chain([0; 4]).take(4));
        }
        f.extend([0; 4]);
        std::fs::write(&path, f).unwrap();
        (dir, path)
    }

    /// A scan RAWmakase Scanner wrote as a DNG with an infrared page develops with
    /// that page as its infrared plane, sample for sample, in either mode while it
    /// develops at full size; its header alone says it has one, and its colour is
    /// the same scan's without the page. Developed at half size it has no plane:
    /// none is resampled onto another grid.
    #[test]
    fn a_scanners_dng_develops_with_its_infrared_plane() {
        use rawmakase_model::camera_data::Decode;
        let (w, h) = (5u32, 3u32);
        let rgb: Vec<u16> = (0..w * h * 3).map(|i| (300 + i * 97) as u16).collect();
        let infrared: Vec<u16> = (0..w * h).map(|i| 60000 - 11 * i as u16).collect();
        let (_dir, scan) = scanner_dng(w, h, &rgb, Vec::new(), Some(&infrared));
        let (_plain_dir, plain) = scanner_dng(w, h, &rgb, Vec::new(), None);
        let lenses = crate::photo::LensProfiles::none();
        let open = |path: &std::path::Path| match super::open_source(path, &lenses, Cancel::NEVER)
            .unwrap()
        {
            super::Opened::Raw(raw) => raw,
            super::Opened::Rendered(_) => panic!("opened as a rendered file"),
        };
        assert!(open(&scan).metadata.has_infrared);
        assert!(
            crate::raw::Raw::open_header(&scan)
                .unwrap()
                .metadata
                .has_infrared
        );
        assert!(!open(&plain).metadata.has_infrared);
        let without = open(&plain)
            .develop(Decode::Full(Default::default()), Cancel::NEVER)
            .unwrap();
        assert!(without.infrared.plane().is_none());
        for decode in [Decode::Full(Default::default()), Decode::Half] {
            let image = open(&scan).develop(decode, Cancel::NEVER).unwrap();
            assert!(image.metadata.has_infrared);
            let plane = image.infrared.plane().expect("a plane");
            assert_eq!((plane.width(), plane.height()), (w, h));
            assert_eq!(plane.samples(), &infrared[..]);
            assert_eq!(image.pixels[..], without.pixels[..]);
        }
        let half = open(&scan)
            .develop_halving(Decode::Half, 0, Cancel::NEVER)
            .unwrap();
        assert_eq!((half.width, half.height), (3, 2));
        assert!(half.infrared.plane().is_none());
        assert!(!half.metadata.has_infrared);
    }

    /// The plane covers what the scan develops: of a scan with an active area, the
    /// page's samples inside it.
    #[test]
    fn a_scanners_infrared_plane_is_its_active_areas() {
        use rawmakase_model::camera_data::Decode;
        let (w, h) = (5u32, 4u32);
        let rgb: Vec<u16> = (0..w * h * 3).map(|i| (300 + i * 53) as u16).collect();
        let infrared: Vec<u16> = (0..w * h).map(|i| 1000 + i as u16).collect();
        // ActiveArea: top, left, bottom, right.
        let active: Vec<u8> = [1u32, 1, 3, 4]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let (_dir, scan) = scanner_dng(w, h, &rgb, vec![(50829, 4, 4, active)], Some(&infrared));
        let image = super::open(&scan, &crate::photo::LensProfiles::none())
            .unwrap()
            .develop(Decode::Full(Default::default()), Cancel::NEVER)
            .unwrap();
        assert_eq!((image.width, image.height), (3, 2));
        let plane = image.infrared.plane().expect("a plane");
        assert_eq!((plane.width(), plane.height()), (3, 2));
        assert_eq!(plane.samples(), &[1006, 1007, 1008, 1011, 1012, 1013]);
    }

    /// The decode cache keeps a photo's pixels alone, so a scan with an infrared
    /// plane is neither stored nor read from it: shown twice, it has its plane both
    /// times, and a prefetch decodes nothing it couldn't keep.
    #[test]
    fn a_scan_with_an_infrared_plane_is_never_the_decode_caches() {
        use crate::decode::{DecodePolicy, FullSize};
        let (w, h) = (5u32, 3u32);
        let rgb: Vec<u16> = (0..w * h * 3).map(|i| (300 + i * 97) as u16).collect();
        let infrared: Vec<u16> = (0..w * h).map(|i| 60000 - i as u16).collect();
        let (_dir, scan) = scanner_dng(w, h, &rgb, Vec::new(), Some(&infrared));
        let (_plain_dir, plain) = scanner_dng(w, h, &rgb, Vec::new(), None);
        let cache_dir = tempfile::tempdir().unwrap();
        let cache =
            crate::decode_cache::DecodeCache::new(cache_dir.path().to_path_buf(), u64::MAX, "test");
        let lenses = crate::photo::LensProfiles::none();
        let full = FullSize::with_cache(&scan, Default::default(), cache.clone());
        for _ in 0..2 {
            let shown = full
                .get(
                    || super::open(&scan, &lenses),
                    DecodePolicy::Show,
                    Cancel::NEVER,
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                shown.infrared.plane().expect("a plane").samples(),
                &infrared[..]
            );
            let recovered = shown.recovered.get().expect("recovered when shown");
            assert!(recovered.infrared.plane().is_some());
            assert!(!full.is_cached());
        }
        let raw = super::open(&scan, &lenses).unwrap();
        let kept = full.recovered(raw, true, Cancel::NEVER).unwrap();
        assert!(kept.infrared.plane().is_some());
        assert!(!full.is_cached());
        assert!(
            full.get(
                || super::open(&scan, &lenses),
                DecodePolicy::Prefetch,
                Cancel::NEVER
            )
            .unwrap()
            .is_none()
        );
        // The same scan without the page is cached as any photo is.
        let full = FullSize::with_cache(&plain, Default::default(), cache);
        full.get(
            || super::open(&plain, &lenses),
            DecodePolicy::Show,
            Cancel::NEVER,
        )
        .unwrap();
        assert!(full.is_cached());
    }

    /// Infrared Dust Removal heals a scanner's DNG as it heals a scan opened as a
    /// rendered file: a speck the plane shows is dark in the render with the
    /// removal off and healed with it on, and the same scan without the page
    /// renders the same either way.
    #[test]
    fn infrared_dust_removal_heals_a_scanners_dng() {
        use rawmakase_model::camera_data::Decode;
        use rawmakase_model::model::recipe::Recipe;
        let (w, h) = (200u32, 160u32);
        let speck = |x: u32, y: u32| (x as i32 - 100).pow(2) + (y as i32 - 80).pow(2) <= 9;
        let mut rgb = Vec::new();
        let mut infrared = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = 1200 + 4 * x + 2 * y;
                let v = if speck(x, y) { v / 4 } else { v } as u16;
                rgb.extend([v, v, v]);
                infrared.push(if speck(x, y) { 6000 } else { 40000 });
            }
        }
        let lenses = crate::photo::LensProfiles::none();
        let renders = |infrared: Option<&[u16]>| {
            let (_dir, scan) = scanner_dng(w, h, &rgb, Vec::new(), infrared);
            let image = super::open(&scan, &lenses)
                .unwrap()
                .develop(Decode::Full(Default::default()), Cancel::NEVER)
                .unwrap();
            let off = Recipe::with_profiles(&image.metadata, &[]);
            let mut on = off.clone();
            on.infrared_dust.enabled = true;
            [off, on].map(|r| {
                rawmakase_engine::develop::render(&image, &r.checked().unwrap(), 0, Cancel::NEVER)
                    .unwrap()
            })
        };
        let [off, on] = renders(Some(&infrared));
        assert_eq!((off.width, off.height), (w, h));
        let at = |x: u32, y: u32| (y * w + x) as usize;
        let luma = |p: &[f32; 3]| p[0] + p[1] + p[2];
        let (dusty, healed, beside) = (
            luma(&off.pixels[at(100, 80)]),
            luma(&on.pixels[at(100, 80)]),
            luma(&on.pixels[at(110, 80)]),
        );
        assert!(
            dusty * 1.5 < beside,
            "the speck doesn't show: {dusty} beside {beside}"
        );
        assert!(
            (healed - beside).abs() * 10. < beside,
            "not healed: {healed} beside {beside}"
        );
        assert_eq!(off.pixels[at(20, 20)], on.pixels[at(20, 20)]);
        let [off, on] = renders(None);
        assert_eq!(off.pixels, on.pixels, "healed without a plane");
    }

    /// An image that is not a mosaic develops at full size in the reduced mode
    /// while it is within the limit, and beyond it (here a limit of 0) at half
    /// size through `Raw::develop`, laid out as every draft is
    /// (`demosaic::half_block`): ⌈W/2⌉ × ⌈H/2⌉, each pixel the mean of its block
    /// of the full development, odd sides reaching one pixel back. Linear RGB of
    /// 16-bit samples and a monochrome DNG's grey.
    #[test]
    fn an_image_not_a_mosaic_beyond_the_limit_develops_at_half_size() {
        use rawmakase_model::camera_data::Decode;
        let rgb: Vec<u16> = (0..5 * 3 * 3).map(|i| (i * 97 % 4096) as u16).collect();
        let grey: Vec<u16> = (0..5 * 3)
            .map(|i| (220 + i * 1013 % 16000) as u16)
            .collect();
        let files = [linear_rgb_dng(5, 3, &rgb), monochrome_dng(5, &grey)];
        for (_dir, path) in &files {
            let open = || super::open(path, &crate::photo::LensProfiles::none()).unwrap();
            let full = open()
                .develop(Decode::Full(Default::default()), Cancel::NEVER)
                .unwrap();
            assert_eq!((full.width, full.height), (5, 3));
            let within = open().develop(Decode::Half, Cancel::NEVER).unwrap();
            assert_eq!((within.width, within.height), (5, 3));
            assert_eq!(within.pixels[..], full.pixels[..]);
            // The full mode never halves, whatever the limit.
            let unhalved = open()
                .develop_halving(Decode::Full(Default::default()), 0, Cancel::NEVER)
                .unwrap();
            assert!(!unhalved.fast);
            assert_eq!((unhalved.width, unhalved.height), (5, 3));
            assert_eq!(unhalved.pixels[..], full.pixels[..]);
            let half = open()
                .develop_halving(Decode::Half, 0, Cancel::NEVER)
                .unwrap();
            assert!(half.fast);
            assert_eq!((half.width, half.height), (3, 2));
            for j in 0..2 {
                for i in 0..3 {
                    let (xs, ys) = (
                        crate::demosaic::half_block(i, 5),
                        crate::demosaic::half_block(j, 3),
                    );
                    let n = (xs.len() * ys.len()) as f32;
                    for c in 0..3 {
                        let mean = ys
                            .clone()
                            .flat_map(|y| xs.clone().map(move |x| (x, y)))
                            .map(|(x, y)| full.pixels[y * 5 + x][c])
                            .sum::<f32>()
                            / n;
                        let got = half.pixels[j * 3 + i][c];
                        assert!(
                            (got - mean).abs() < 1e-6,
                            "{path:?} ({i}, {j}) {c}: {got} {mean}"
                        );
                    }
                }
            }
        }
    }

    /// A little-endian DNG of IFD0's `entries` (tag, type, count, value;
    /// sorted by tag) and the one strip `data`, its offset written into
    /// entry 273, in a closed file named `name`.
    fn dng_file(
        mut entries: Vec<(u16, u16, u32, Vec<u8>)>,
        data: Vec<u8>,
        name: &str,
    ) -> (tempfile::TempDir, std::path::PathBuf) {
        let short = |v: u16| v.to_le_bytes().to_vec();
        let long = |v: u32| v.to_le_bytes().to_vec();
        let ifd_len = 2 + 12 * entries.len() + 4;
        let mut data_at = 8 + ifd_len;
        for (tag, _, _, value) in &mut entries {
            if *tag == 273 {
                *value = long(data_at as u32);
            }
        }
        let mut bytes = b"II*\0".to_vec();
        bytes.extend(long(8));
        bytes.extend(short(entries.len() as u16));
        let mut values: Vec<u8> = Vec::new();
        data_at += data.len();
        for (tag, kind, count, value) in &entries {
            bytes.extend(short(*tag));
            bytes.extend(short(*kind));
            bytes.extend(long(*count));
            if value.len() <= 4 {
                bytes.extend(value.iter().copied().chain([0; 4]).take(4));
            } else {
                bytes.extend(long((data_at + values.len()) as u32));
                values.extend(value);
            }
        }
        bytes.extend(long(0));
        bytes.extend(data);
        bytes.extend(values);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    /// An HDR merge's floating-point linear raw (camera RGB under a
    /// WhiteLevel of 32768, as Lightroom writes it) develops with its 24
    /// stops intact: each pixel its samples over white, white balanced,
    /// however far below white, where 16-bit levels ended 16 stops down.
    #[test]
    fn floating_point_linear_raw_develops_24_stops() {
        let short = |v: u16| v.to_le_bytes().to_vec();
        let shorts = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let long = |v: u32| v.to_le_bytes().to_vec();
        let srationals = |v: &[i32]| {
            v.iter()
                .flat_map(|n| [n.to_le_bytes(), 10000i32.to_le_bytes()].concat())
                .collect::<Vec<u8>>()
        };
        let width = 25u32;
        let samples: Vec<f32> = (0..width as i32)
            .flat_map(|i| {
                let v = 2f32.powi(15 - i) * (1. + (i * 37 % 1024) as f32 / 1024.);
                [v, v * 0.25, v * 0.5]
            })
            .collect();
        let entries = vec![
            (254, 4, 1, long(0)),
            (256, 4, 1, long(width)),
            (257, 4, 1, long(1)),
            (258, 3, 3, shorts(&[32; 3])),
            (259, 3, 1, short(1)),
            (262, 3, 1, short(34892)),
            (271, 2, 6, b"Maker\0".to_vec()),
            (272, 2, 6, b"Model\0".to_vec()),
            (273, 4, 1, Vec::new()),
            (277, 3, 1, short(3)),
            (278, 4, 1, long(1)),
            (279, 4, 1, long(width * 12)),
            (339, 3, 3, shorts(&[3; 3])),
            (50706, 1, 4, vec![1, 4, 0, 0]),
            (50717, 3, 3, shorts(&[32768; 3])),
            (
                50721,
                10,
                9,
                srationals(&[10000, 0, 0, 0, 10000, 0, 0, 0, 10000]),
            ),
            (50778, 3, 1, short(21)),
        ];
        let data: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        let (_dir, path) = dng_file(entries, data, "merged.dng");
        let raw = super::open(&path, &crate::photo::LensProfiles::none()).unwrap();
        let wb = raw.metadata.wb;
        let im = raw
            .develop(
                rawmakase_model::camera_data::Decode::Full(Default::default()),
                Cancel::NEVER,
            )
            .unwrap();
        assert_eq!((im.width, im.height), (width, 1));
        for (i, (p, s)) in im.pixels.iter().zip(samples.chunks(3)).enumerate() {
            for c in 0..3 {
                let want = s[c] / 32768. * wb[c];
                assert!(
                    (p[c] - want).abs() <= want * 1e-6,
                    "pixel {i}, channel {c}: {} for {want}",
                    p[c]
                );
            }
        }
    }

    /// A monochrome DNG develops as grey, its one sample every channel's (a
    /// sample below black as 0), and
    /// renders grey whatever the white balance: through the default profile
    /// and RAWmakase Color, with Temp and Tint changed (which leave its gains
    /// at 1, as it has no white balance), an eyedropper's pick, and gains an
    /// edit of another photo brought.
    #[test]
    fn monochrome_dngs_develop_and_render_grey() {
        use rawmakase_model::model::recipe::Recipe;
        // 120 lies below the black level: noise there develops as 0.
        let (_dir, path) = monochrome_dng(4, &[220, 2236, 8301, 16383, 1000, 4000, 12000, 120]);
        let raw = super::open(&path, &crate::photo::LensProfiles::none()).unwrap();
        let m = raw.metadata.clone();
        assert!(m.monochrome);
        assert_eq!((m.wb, m.daylight_wb), ([1.; 3], [1.; 3]));
        let im = raw
            .develop(rawmakase_model::camera_data::Decode::Half, Cancel::NEVER)
            .unwrap();
        assert_eq!((im.width, im.height), (4, 2));
        for (p, v) in im
            .pixels
            .iter()
            .zip([220, 2236, 8301, 16383, 1000, 4000, 12000, 120])
        {
            let want = ((v as f32 - 220.) / (16383. - 220.)).max(0.);
            assert_eq!(*p, [want; 3]);
        }
        let color = std::sync::Arc::new(crate::camera_profiles::open::color(&m).unwrap());
        for profiles in [vec![], vec![color]] {
            let start = Recipe::with_profiles(&m, &profiles);
            let mut warmer = start.clone();
            warmer.temperature = 3000.;
            warmer.tint = 40.;
            warmer.update_wb(&m);
            assert_eq!(warmer.wb, [1.; 3]);
            let mut picked = start.clone();
            picked.pick_white_balance([1.5, 1., 0.6], &m);
            assert_eq!(picked.wb, [1.; 3]);
            let mut synced = start.clone();
            synced.wb = [1.5, 1., 0.6];
            for r in [start, warmer, picked, synced] {
                let out =
                    rawmakase_engine::develop::render(&im, &r.checked().unwrap(), 0, Cancel::NEVER)
                        .unwrap();
                for p in &out.pixels {
                    assert!(
                        (p[0] - p[1]).abs() < 1e-3 && (p[2] - p[1]).abs() < 1e-3,
                        "{p:?} with {:?}",
                        r.wb
                    );
                }
                assert!(out.pixels.iter().any(|p| p[1] > 0.5));
            }
        }
    }

    #[test]
    fn dng_without_baseline_exposure_uses_the_dng_default() {
        let chart = format!(
            "{}/../../tests/corpus/charts/synthetic-d65.dng",
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")
        );
        let mut bytes = std::fs::read(chart).unwrap();
        // BaselineExposure, SRATIONAL, count 1: give it an invalid type so it is unread.
        let entry = [0x2a, 0xc6, 10, 0, 1, 0, 0, 0];
        let at = bytes.windows(8).position(|w| w == entry).unwrap();
        bytes[at + 2] = 0;
        // A closed file, written and closed before it is opened.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("no-baseline.dng");
        std::fs::write(&path, bytes).unwrap();
        let m = super::open(&path, &crate::photo::LensProfiles::none())
            .unwrap()
            .metadata;
        // A camera without a table row would otherwise take the table's median.
        assert_eq!(m.baseline_exposure, Some(0.));
        assert_eq!(crate::camera_profiles::reference::baseline_exposure(&m), 0.);
    }
    /// `chart` with the IFD entries `tags` (tag, type, count, data) added, written to
    /// a closed file.
    fn chart_with(
        chart: &str,
        tags: &[(u16, u16, u32, Vec<u8>)],
    ) -> (tempfile::TempDir, std::path::PathBuf) {
        let path = format!(
            "{}/../../tests/corpus/charts/{chart}",
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")
        );
        let original = std::fs::read(path).unwrap();
        let first = u32::from_le_bytes(original[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(original[first..first + 2].try_into().unwrap()) as usize;
        let mut bytes = original.clone();
        let mut entries: Vec<Vec<u8>> = original[first + 2..first + 2 + count * 12]
            .as_chunks::<12>()
            .0
            .iter()
            .map(|entry| entry.to_vec())
            .collect();
        for (tag, kind, count, data) in tags {
            let mut entry = tag.to_le_bytes().to_vec();
            entry.extend(kind.to_le_bytes());
            entry.extend(count.to_le_bytes());
            entry.extend((bytes.len() as u32).to_le_bytes());
            bytes.extend(data);
            entries.push(entry);
        }
        entries.sort_by_key(|e| u16::from_le_bytes(e[..2].try_into().unwrap()));
        let offset = (bytes.len() as u32).to_le_bytes();
        bytes[4..8].copy_from_slice(&offset);
        bytes.extend((entries.len() as u16).to_le_bytes());
        for entry in entries {
            bytes.extend(entry);
        }
        bytes.extend(0u32.to_le_bytes());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(chart);
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }
    fn longs(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|n| n.to_le_bytes()).collect()
    }
    /// A DNG's DefaultUserCrop is the crop Camera Raw starts from (its in-camera
    /// aspect ratio, as Adobe DNG Converter writes it), inside the DefaultCrop frame
    /// that image space and Lightroom's crop values are relative to.
    #[test]
    fn dng_default_user_crop_is_the_starting_crop_inside_the_default_crop() {
        // DefaultCropOrigin and DefaultCropSize (LONG), DefaultUserCrop (RATIONAL top,
        // left, bottom, right, in tenths and quarters).
        let (_dir, path) = chart_with(
            "synthetic-d65.dng",
            &[
                (50719, 4, 2, longs(&[10, 10])),
                (50720, 4, 2, longs(&[900, 700])),
                (51125, 5, 4, longs(&[1, 10, 1, 4, 9, 10, 3, 4])),
            ],
        );
        let m = super::open(&path, &crate::photo::LensProfiles::none())
            .unwrap()
            .metadata;
        let frame = [m.crop_left, m.crop_top, m.crop_width, m.crop_height];
        assert_eq!(frame, [10, 10, 900, 700]);
        let crop = m.camera_crop.expect("the DNG's default user crop");
        for (got, want) in crop.iter().zip([0.25, 0.1, 0.75, 0.9]) {
            assert!((got - want).abs() < 1e-6, "{crop:?}");
        }
        let recipe = rawmakase_model::model::recipe::Recipe::with_profiles(&m, &[]);
        assert_eq!(recipe.crop, crop);
    }

    #[test]
    fn open_source_opens_webp_avif_heif_and_jxl_as_rendered() {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        for name in [
            "metadata.webp",
            "ten-bit.avif",
            // Where this system decodes HEIC: macOS, and Linux with libheif.
            "grid.heic",
            "metadata.jxl",
        ] {
            if name.ends_with(".heic") && (cfg!(windows) || crate::raster::heif_decoder().is_err())
            {
                continue;
            }
            let path = std::path::Path::new(
                &std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
            )
            .join("../../tests/data/formats")
            .join(name);
            match super::open_source(
                &path,
                &crate::photo::LensProfiles::none(),
                Cancel::new(&cancel),
            )
            .unwrap()
            {
                super::Opened::Rendered(image) => assert!(image.metadata.is_rendered(), "{name}"),
                super::Opened::Raw(_) => panic!("{name} must open as rendered"),
            }
        }
    }

    /// A rendered file's recovered image is the file as it is, and the same
    /// pixels in memory: the two hold one buffer, where each had its own.
    #[test]
    fn a_rendered_file_and_its_recovered_image_are_one_buffer() {
        let path =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats")
                .join("corners.png");
        let super::Opened::Rendered(image) =
            super::open_source(&path, &crate::photo::LensProfiles::none(), Cancel::NEVER).unwrap()
        else {
            panic!("a PNG opens as rendered");
        };
        let recovered =
            rawmakase_engine::develop::quality::recovered(&image, Cancel::NEVER).unwrap();
        assert!(!image.pixels.is_empty());
        assert_eq!(image.pixels.as_ptr(), recovered.pixels.as_ptr());
        assert!(image.pixels.shares_buffer(&recovered.pixels));
    }

    /// An HDR file opens for Develop and export as an HDR edit: its light survives
    /// the conversion to the SDR pseudo-scene, it starts with HDR on, and its master
    /// at those settings is its light.
    #[test]
    fn an_hdr_file_opens_as_an_hdr_edit_whose_master_is_its_light() {
        let path =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats")
                .join("pq.avif");
        let super::Opened::Rendered(image) =
            super::open_source(&path, &crate::photo::LensProfiles::none(), Cancel::NEVER).unwrap()
        else {
            panic!("an HDR file opens as rendered");
        };
        let light = image.hdr().expect("its light").clone();
        let recipe = rawmakase_model::model::recipe::Recipe::for_new_rendered(&image.metadata);
        assert!(recipe.hdr.enabled, "an HDR file starts as an HDR edit");
        let master = rawmakase_engine::develop::render_hdr(
            &image,
            &recipe.checked().unwrap(),
            None,
            0,
            Cancel::NEVER,
        )
        .unwrap();
        assert_eq!(
            (master.width, master.height),
            (light.width(), light.height())
        );
        // Within the HDR pseudo-scene's precision (0.0001 stop below 0.5, exact above);
        // the master renders no negative channel.
        for (got, want) in master.pixels.iter().zip(light.pixels()) {
            let want = want.map(|v| v.max(0.));
            assert!(
                (0..3).all(|c| (got[c] - want[c]).abs() <= 2e-4 * want[c].max(0.05)),
                "{got:?} against {want:?}"
            );
        }
    }

    #[test]
    fn open_source_opens_a_png_as_rendered() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        // A mid-grey.
        image::RgbImage::from_pixel(2, 2, image::Rgb([118, 118, 118]))
            .save(&path)
            .unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let raw_pixel = crate::raster::open(&path, Cancel::new(&cancel))
            .unwrap()
            .pixels[0];
        match super::open_source(
            &path,
            &crate::photo::LensProfiles::none(),
            Cancel::new(&cancel),
        )
        .unwrap()
        {
            super::Opened::Rendered(image) => {
                assert!(image.metadata.is_rendered());
                // The pixels are the pseudo-scene of the file's linear values.
                assert_eq!(
                    image.pixels[0],
                    rawmakase_engine::develop::rendered::scene_from_rendered(raw_pixel)
                );
            }
            super::Opened::Raw(_) => panic!("a PNG must open as rendered"),
        }
    }

    #[test]
    fn source_metadata_matches_open_source_for_rendered_files() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("photo.png");
        image::RgbImage::from_pixel(5, 3, image::Rgb([100, 120, 140]))
            .save(&png)
            .unwrap();
        let fixtures =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats");
        let lenses = crate::photo::LensProfiles::none();
        let mut paths = vec![
            png,
            fixtures.join("corners.png"),
            fixtures.join("rotated.webp"),
            fixtures.join("rotated.avif"),
            fixtures.join("exif-rotated.jxl"),
            fixtures.join("metadata.jxl"),
        ];
        if !cfg!(windows) && crate::raster::heif_decoder().is_ok() {
            paths.push(fixtures.join("rotated.heic"));
        }
        for path in paths {
            let opened = super::open_source(&path, &lenses, Cancel::NEVER).unwrap();
            let meta = super::source_metadata(&path, &lenses).unwrap();
            let expected = opened.metadata();
            assert_eq!(meta.source, expected.source, "{}", path.display());
            assert_eq!(
                (meta.width, meta.height, meta.raw_width, meta.raw_height),
                (
                    expected.width,
                    expected.height,
                    expected.raw_width,
                    expected.raw_height
                ),
                "{}",
                path.display()
            );
            assert_eq!(
                (
                    &meta.make,
                    &meta.model,
                    meta.iso,
                    meta.shutter,
                    meta.aperture,
                    meta.focal
                ),
                (
                    &expected.make,
                    &expected.model,
                    expected.iso,
                    expected.shutter,
                    expected.aperture,
                    expected.focal
                ),
                "{}",
                path.display()
            );
            assert_eq!(meta.hdr_source, expected.hdr_source, "{}", path.display());
            assert_eq!(meta.linear_scan, expected.linear_scan, "{}", path.display());
        }
        // Refused rendered formats stay refused by `source_metadata` too.
        for refused in [
            "animated.avif",
            "animated.webp",
            "animated.jxl",
            "tiled.avif",
        ] {
            let path = fixtures.join(refused);
            assert!(
                super::source_metadata(&path, &lenses).is_err(),
                "{refused} must be refused"
            );
        }
        if crate::raster::heif_decoder().is_err() {
            assert!(
                super::source_metadata(&fixtures.join("rotated.heic"), &lenses).is_err(),
                "HEIC must fail without a system decoder"
            );
        }
    }

    /// The header-only metadata Library Sync and Auto Sync read says whether a
    /// scan has an infrared plane as opening it does: a synthetic SilverFast HDRi
    /// TIFF (colour, reduced preview, infrared page) and the same scan without the
    /// infrared page.
    #[test]
    fn source_metadata_says_whether_a_scan_has_infrared_as_open_source_does() {
        use tiff::encoder::{TiffEncoder, colortype};
        use tiff::tags::Tag;
        let (w, h) = (6u32, 4u32);
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, infrared: bool| {
            let path = dir.path().join(name);
            let mut tiff = TiffEncoder::new(std::fs::File::create(&path).unwrap()).unwrap();
            let mut colour = tiff.new_image::<colortype::RGB16>(w, h).unwrap();
            colour
                .encoder()
                .write_tag(Tag::Software, "SilverFast 9.2.9")
                .unwrap();
            colour
                .write_data(&vec![20000u16; (w * h * 3) as usize])
                .unwrap();
            let mut preview = tiff.new_image::<colortype::RGB16>(w / 2, h / 2).unwrap();
            preview
                .encoder()
                .write_tag(Tag::NewSubfileType, 1u32)
                .unwrap();
            preview
                .write_data(&vec![20000u16; (w * h * 3 / 4) as usize])
                .unwrap();
            if infrared {
                let mut page = tiff.new_image::<colortype::Gray16>(w, h).unwrap();
                page.encoder().write_tag(Tag::NewSubfileType, 4u32).unwrap();
                page.write_data(&vec![60000u16; (w * h) as usize]).unwrap();
            }
            path
        };
        let lenses = crate::photo::LensProfiles::none();
        for (path, infrared) in [
            (write("hdri.tif", true), true),
            (write("hdr.tif", false), false),
        ] {
            let opened = super::open_source(&path, &lenses, Cancel::NEVER).unwrap();
            let meta = super::source_metadata(&path, &lenses).unwrap();
            assert_eq!(
                opened.metadata().has_infrared,
                infrared,
                "{}",
                path.display()
            );
            assert_eq!(meta.has_infrared, infrared, "{}", path.display());
        }
    }

    /// A rendered file of one grey sample a pixel is a grey file, with
    /// transparency too, to the header-only metadata as to an open; a grey
    /// picture stored as RGB is not.
    #[test]
    fn a_file_of_one_grey_sample_a_pixel_is_a_grey_file() {
        let dir = tempfile::tempdir().unwrap();
        let grey = image::ImageBuffer::<image::Luma<u16>, _>::from_fn(4, 2, |x, y| {
            image::Luma([8000 * (y * 4 + x) as u16])
        });
        let grey = image::DynamicImage::from(grey);
        let lenses = crate::photo::LensProfiles::none();
        for (name, image, is_grey) in [
            ("grey.tif", grey.clone(), true),
            ("grey.png", grey.clone(), true),
            ("grey.jpg", grey.to_luma8().into(), true),
            ("alpha.png", grey.to_luma_alpha16().into(), true),
            ("rgb.tif", grey.to_rgb16().into(), false),
            ("rgb.png", grey.to_rgb8().into(), false),
        ] {
            let path = dir.path().join(name);
            image.save(&path).unwrap();
            let opened = super::open_source(&path, &lenses, Cancel::NEVER).unwrap();
            assert_eq!(opened.metadata().grey_file, is_grey, "{name}");
            let header = super::source_metadata(&path, &lenses).unwrap();
            assert_eq!(header.grey_file, is_grey, "{name}");
        }
    }

    #[test]
    fn source_metadata_defers_hdr_files_to_open_source() {
        let fixtures =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats");
        let lenses = crate::photo::LensProfiles::none();
        for name in ["pq.avif", "ultrahdr.jpg"] {
            let path = fixtures.join(name);
            assert!(
                super::source_metadata(&path, &lenses).is_err(),
                "{name} must fall back to open_source so hdr_source peak is measured"
            );
            let opened = super::open_source(&path, &lenses, Cancel::NEVER).unwrap();
            assert!(opened.metadata().hdr_source.is_some(), "{name}");
        }
    }

    /// A RAW saved as a TIFF or a JPEG opens as its RAW by its content, and as
    /// the rendered file it is named (its thumbnail, its JPEG) by the
    /// desktop's opening, as its Library lists it; a TIFF with a RAW
    /// container's mark that is no RAW opens rendered by its content too.
    #[test]
    fn a_raw_saved_as_a_tiff_or_a_jpeg_opens_as_a_raw_by_its_content() {
        use crate::raw::saved_as_rendered_test_support as saved;
        let dir = tempfile::tempdir().unwrap();
        let none = crate::photo::LensProfiles::none();
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([118, 118, 118]))
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        for (name, bytes, size) in [
            ("scan.tif", saved::kodak_dcs_tiff(), (2, 1)),
            ("pi.jpg", saved::raspberry_pi_after(jpeg.get_ref()), (8, 8)),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            assert!(
                matches!(
                    super::open_by_content(&path, &none, Cancel::NEVER).unwrap(),
                    super::Opened::Raw(_)
                ),
                "{name}"
            );
            match super::open_source(&path, &none, Cancel::NEVER).unwrap() {
                super::Opened::Rendered(image) => {
                    assert_eq!((image.width, image.height), size, "{name}")
                }
                super::Opened::Raw(_) => panic!("{name}: the desktop opens it as named"),
            }
        }
        let marked = dir.path().join("export.tif");
        std::fs::write(&marked, saved::marked_rendered_tiff()).unwrap();
        assert!(matches!(
            super::open_by_content(&marked, &none, Cancel::NEVER).unwrap(),
            super::Opened::Rendered(_)
        ));
    }

    /// A TIFF under a name the Library lists as neither a RAW nor a
    /// rendered format, as an Olympus high-resolution ORI (an ORF by another
    /// name) is, opens as the RAW it is; another file under such a name opens
    /// as rendered, and a rendered TIFF keeps its name's meaning. Only the
    /// opening reads it: `source` still calls such a file rendered, so the
    /// Library's thumbnails and photo info never read a video or a PSD whole.
    #[test]
    fn a_raw_under_a_name_not_listed_opens_as_a_raw() {
        let dir = tempfile::tempdir().unwrap();
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/corpus/charts/synthetic-d65.dng");
        let ori = dir.path().join("P1010001.ORI");
        std::fs::copy(&chart, &ori).unwrap();
        assert!(matches!(
            super::open_source(&ori, &crate::photo::LensProfiles::none(), Cancel::NEVER).unwrap(),
            super::Opened::Raw(_)
        ));
        assert!(!super::source(&ori).is_raw());
        let jpeg = dir.path().join("P1010002.ORI");
        std::fs::write(&jpeg, turned_jpeg()).unwrap();
        assert!(!super::source(&jpeg).is_raw());
        let movie = dir.path().join("clip.mov");
        std::fs::write(&movie, b"\0\0\0\x14ftypqt  not a photo").unwrap();
        assert!(!super::source(&movie).is_raw());
        // A rendered file under such a name opens as one when the RAW
        // decoders don't read it, and a file that is neither says why in the
        // RAW decoders' words.
        let png = dir.path().join("scan");
        image::RgbImage::from_pixel(2, 2, image::Rgb([118, 118, 118]))
            .save_with_format(&png, image::ImageFormat::Png)
            .unwrap();
        assert!(matches!(
            super::open_source(&png, &crate::photo::LensProfiles::none(), Cancel::NEVER).unwrap(),
            super::Opened::Rendered(_)
        ));
        let neither = dir.path().join("notes.ORI");
        std::fs::write(&neither, b"II*\0 neither a RAW nor an image").unwrap();
        let raw_error = super::open(&neither, &crate::photo::LensProfiles::none())
            .err()
            .unwrap()
            .to_string();
        let error =
            super::open_source(&neither, &crate::photo::LensProfiles::none(), Cancel::NEVER)
                .err()
                .unwrap();
        assert_eq!(error.to_string(), raw_error);
        // A rendered TIFF under such a name opens as one, and a cancelled
        // open says it was cancelled.
        let scan = dir.path().join("scan.ORI");
        image::RgbImage::from_pixel(2, 2, image::Rgb([118, 118, 118]))
            .save_with_format(&scan, image::ImageFormat::Tiff)
            .unwrap();
        assert!(matches!(
            super::open_source(&scan, &crate::photo::LensProfiles::none(), Cancel::NEVER).unwrap(),
            super::Opened::Rendered(_)
        ));
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        let error = super::open_source(
            &scan,
            &crate::photo::LensProfiles::none(),
            Cancel::new(&cancelled),
        )
        .err()
        .unwrap();
        assert!(
            error
                .downcast_ref::<rawmakase_cancel::Cancelled>()
                .is_some(),
            "{error:#}"
        );
        // An Olympus ORF's header and Panasonic's are a TIFF's for the opening.
        for head in [b"IIRO", b"IIRS", b"MMOR", b"IIU\0"] {
            let file = dir.path().join("head.bin");
            std::fs::write(&file, [&head[..], &[8, 0, 0, 0]].concat()).unwrap();
            assert!(crate::raw::starts_as_tiff(&file), "{head:?}");
        }
        let tiff = dir.path().join("export.tif");
        image::RgbImage::from_pixel(2, 2, image::Rgb([118, 118, 118]))
            .save(&tiff)
            .unwrap();
        assert!(!super::source(&tiff).is_raw());
    }

    #[test]
    fn open_source_sends_a_raw_path_to_the_raw_decoder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("garbage.ARW");
        std::fs::write(&path, b"not a raw file").unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let raw = super::open(&path, &crate::photo::LensProfiles::none())
            .err()
            .expect("the decoder refuses garbage");
        let opened = super::open_source(
            &path,
            &crate::photo::LensProfiles::none(),
            Cancel::new(&cancel),
        )
        .err()
        .expect("the decoder refuses garbage");
        assert_eq!(opened.to_string(), raw.to_string());
    }

    /// A Sony DNG's DefaultCrop is its frame at any ratio, unlike an ARW's default
    /// crop, which may be the camera's aspect ratio inside the sensor's frame.
    #[test]
    fn a_sony_dng_default_crop_is_the_frame() {
        let (_dir, path) = chart_with(
            "sony-ilce-7m2-d65.dng",
            &[
                (50719, 4, 2, longs(&[20, 100])),
                (50720, 4, 2, longs(&[900, 500])),
            ],
        );
        let m = super::open(&path, &crate::photo::LensProfiles::none())
            .unwrap()
            .metadata;
        assert_eq!(m.make, "Sony");
        let frame = [m.crop_left, m.crop_top, m.crop_width, m.crop_height];
        assert_eq!(frame, [20, 100, 900, 500]);
        assert_eq!(m.camera_crop, None);
    }

    /// A 2×1 JPEG whose EXIF says Orientation 6 (turned a quarter clockwise).
    fn turned_jpeg() -> Vec<u8> {
        use image::ImageEncoder;
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .write_image(
                &[200, 0, 0, 0, 0, 200],
                2,
                1,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        // Big-endian TIFF: one IFD entry, Orientation (0x0112), SHORT, 1, 6.
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
        exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
        let mut app1 = vec![0xff, 0xe1];
        app1.extend(((exif.len() + 2) as u16).to_be_bytes());
        app1.extend(exif);
        jpeg.splice(2..2, app1);
        jpeg
    }

    /// Some photo tools save an edited JPEG under its RAW's name. It opens as
    /// the JPEG it is, upright by its EXIF, just as it does when named .jpg.
    #[test]
    fn a_jpeg_named_as_a_raw_opens_as_a_jpeg() -> anyhow::Result<()> {
        use rawmakase_model::camera_data::Source;
        let dir = tempfile::tempdir()?;
        for name in ["IMG_1.jpg", "IMG_1.CR2", "DSC_1.NEF", "IMG_1.dng"] {
            let path = dir.path().join(name);
            std::fs::write(&path, turned_jpeg())?;
            assert_eq!(super::source(&path), Source::Rendered, "{name}");
            let super::Opened::Rendered(image) =
                super::open_source(&path, &super::LensProfiles::none(), Cancel::NEVER)?
            else {
                panic!("{name} opened as a RAW");
            };
            assert_eq!((image.width, image.height), (1, 2), "{name}");
            assert_eq!(image.metadata.source, Source::Rendered, "{name}");
        }
        Ok(())
    }

    /// A PNG under a RAW's name opens as a PNG.
    #[test]
    fn a_png_named_as_a_raw_opens_as_a_png() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("IMG_1.CR2");
        image::RgbImage::new(3, 2).save_with_format(&path, image::ImageFormat::Png)?;
        let super::Opened::Rendered(image) =
            super::open_source(&path, &super::LensProfiles::none(), Cancel::NEVER)?
        else {
            panic!("opened as a RAW");
        };
        assert_eq!((image.width, image.height), (3, 2));
        Ok(())
    }

    /// A RAW still opens as a RAW. A file under a RAW's name that is neither a
    /// RAW nor a JPEG or PNG is not taken for a rendered file: it fails to
    /// open, as a RAW that can't be read does.
    #[test]
    fn a_raw_and_a_file_of_no_known_kind_named_as_a_raw_open_as_raws() {
        use rawmakase_model::camera_data::Source;
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/corpus/charts/synthetic-d65.dng");
        assert_eq!(super::source(&chart), Source::Raw);
        assert!(matches!(
            super::open_source(&chart, &super::LensProfiles::none(), Cancel::NEVER),
            Ok(super::Opened::Raw(_))
        ));
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes, source) in [
            (
                "garbage.CR2",
                &b"not a photo at all, only some text"[..],
                Source::Raw,
            ),
            ("empty.NEF", b"", Source::Raw),
            // A JPEG's first bytes and nothing a JPEG decoder can read: a
            // JPEG, which fails as one.
            ("cut.CR2", &[0xff, 0xd8, 0xff], Source::Rendered),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(super::source(&path), source, "{name}");
            assert!(
                super::open_source(&path, &super::LensProfiles::none(), Cancel::NEVER).is_err(),
                "{name} opened"
            );
        }
        // A file that can't be read fails as a RAW, as before.
        let missing = dir.path().join("missing.CR2");
        assert_eq!(super::source(&missing), Source::Raw);
        assert!(super::open_source(&missing, &super::LensProfiles::none(), Cancel::NEVER).is_err());
    }

    /// A merged panorama DNG whose embedded XMP sets
    /// `aux:DistortionCorrectionAlreadyApplied="True"` never applies profile
    /// distortion again when Enable Profile Corrections is turned on, while
    /// still applying the profile's vignetting (#1391).
    #[test]
    fn a_dng_with_distortion_already_applied_skips_profile_distortion() {
        use rawmakase_model::lens::lcp::{Library, test_profile};
        use rawmakase_model::model::recipe::{ProfileCorrections, Recipe};
        use std::sync::Arc;

        let rgb = vec![1000u16; 4 * 2 * 3];
        let xmp = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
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
        let (_dir, pano) = linear_rgb_dng_with(
            4,
            2,
            &rgb,
            vec![(700, 1, xmp.len() as u32, xmp)],
            "merged-pano.dng",
        );
        let (_plain_dir, plain) = linear_rgb_dng(4, 2, &rgb);
        let lcp = test_profile("Maker", "Test 35mm F2", "Adobe (Test 35mm F2)", -0.05, -0.5);
        let lenses =
            super::LensProfiles::fixed(Arc::new(Library::from_texts([("test.lcp", lcp.as_str())])));

        let mut plain_raw = super::open(&plain, &lenses).unwrap();
        plain_raw.metadata.focal = 35.;
        plain_raw.metadata.aperture = 2.;
        // Custom profile selection applies to the DNG even without EXIF lens tags.
        let profile = plain_raw.metadata.lens_profiles.all()[0].profile.clone();
        let mut recipe = Recipe::default();
        recipe.lens_profile_choice.choose(&profile);
        recipe.set_profile_corrections(&plain_raw.metadata, ProfileCorrections::On);
        let plain_corr = recipe.lens_correction(&plain_raw.metadata).unwrap();
        assert!(plain_corr.distortion.is_some());
        assert!(plain_corr.vignetting.is_some());

        for opened in [
            super::open(&pano, &lenses).unwrap(),
            match super::open_bytes(
                std::fs::read(&pano).unwrap(),
                "merged-pano.dng",
                &lenses,
                Cancel::NEVER,
            )
            .unwrap()
            {
                super::Opened::Raw(raw) => raw,
                super::Opened::Rendered(_) => panic!("opened as rendered"),
            },
        ] {
            let mut m = opened.metadata;
            m.focal = 35.;
            m.aperture = 2.;
            let corr = recipe.lens_correction(&m).unwrap();
            assert!(
                corr.distortion.is_none(),
                "profile distortion must be skipped when aux:DistortionCorrectionAlreadyApplied=True"
            );
            assert!(corr.vignetting.is_some());
        }
    }
}
