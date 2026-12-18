//! RAWmakase's own RAW decoders, in pure Rust: containers, maker notes,
//! sensor codecs, camera facts and embedded previews.
//!
//! Three operations, cheapest first, each on the file's bytes in memory:
//! [`open`] reads the header facts ([`RawInfo`]) without decoding the
//! sensor data, [`preview`](fn@preview) finds the embedded JPEG, and [`decode`] unpacks
//! the sensor data ([`Sensor`]), checking `cancel` as it goes. One selector
//! ([`Variant`]) decides which reader and codec handle a file; a file of a
//! known container in a variant not decoded here is [`Error::Unsupported`].
//! [`capture_dates`] and [`exif_tiffs`](fn@exif_tiffs) read, from the file itself, the few
//! parts that date a photo and hold its camera's EXIF in the containers
//! whose EXIF is not a TIFF at the file's start; [`embedded_xmp`] the XMP a
//! CR3 keeps in a box of its own.
#![forbid(unsafe_code)]
// Every public item says what it is for: the decoders' boundary is a contract
// the decoding crate builds on.
#![warn(missing_docs)]
use rawmakase_cancel::Cancel;
mod captured;
mod codec;
mod color;
mod container;
mod error;
mod exif_tiffs;
mod facts;
mod geometry;
mod info;
mod io;
mod levels;
mod names;
mod partial;
mod preview;
mod saved_as_rendered;
mod sensor;
mod variant;
mod vendor;

pub use captured::{CaptureDates, Stamp};
pub use error::{Error, Result};
pub use exif_tiffs::ExifTiffs;
pub use info::{Cfa, MatrixSource, Presets, PreviewSpace, RawInfo, SuperCcd, UNSET};
pub use partial::{
    PartialHeader, PartialPreview, PlaceholderPreviews, header_from_file,
    largest_preview_from_file, placeholder_previews_from_file, preview_from_file,
};
pub use preview::{NoPreview, is_jpeg_xl};
pub use saved_as_rendered::{is_raspberry_pi_raw, may_be_raw_tiff};
pub use sensor::{Sensor, SensorData};
pub use variant::Variant;

/// Synthetic High Efficiency codestreams, for other crates' tests.
#[cfg(any(test, feature = "test-support"))]
pub use codec::nikon_he::tests as nikon_high_efficiency_test_support;
/// RAWs saved under a rendered file's name, for other crates' tests.
#[cfg(any(test, feature = "test-support"))]
pub use saved_as_rendered::test_support as saved_as_rendered_test_support;

/// The decoders' version, for the About window and fingerprints.
pub const VERSION: &str = concat!("RAWmakase ", env!("CARGO_PKG_VERSION"));

/// The header facts of the RAW file in `bytes`.
pub fn open(bytes: &[u8]) -> Result<RawInfo> {
    variant::open(bytes)
}

/// Whether the file `file` reads is a JPEG or a PNG, whatever its name says.
/// [`open`] says such a file is not RAW. Some photo tools save an edited
/// JPEG under its RAW's name. A JPEG followed by a Raspberry Pi's raw block
/// is a RAW, not a rendered file. Reads the first 8 bytes of any other
/// file, and a JPEG or a PNG whole, since the raw block follows the JPEG's
/// end.
pub fn is_rendered(file: &mut impl std::io::Read) -> std::io::Result<bool> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.by_ref().take(8).read_to_end(&mut bytes)?;
    if !variant::may_be_rendered(&bytes) {
        return Ok(false);
    }
    file.read_to_end(&mut bytes)?;
    Ok(variant::is_rendered(&bytes))
}

/// A camera's make and model as its file writes them, before RAWmakase's
/// naming: "Canon" and "Canon EOS R6m2" where [`RawInfo`] says "Canon" and
/// "EOS R6 Mark II".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileNames {
    /// The maker, as the file writes it.
    pub make: String,
    /// The model, as the file writes it.
    pub model: String,
}

/// The make and model the RAW file in `bytes` writes, from its header.
pub fn file_camera_names(bytes: &[u8]) -> Result<FileNames> {
    let info = open(bytes)?;
    Ok(FileNames {
        make: info.file_make,
        model: info.file_model,
    })
}

/// The maker a file's make names, as RAWmakase spells it ("SONY" is
/// "Sony", "NIKON CORPORATION" "Nikon"); another maker's name, trimmed.
pub fn maker_name(file_make: &str) -> String {
    names::make(file_make)
}

/// Curated in-camera picture style names for `make` (normalized as
/// [`RawInfo::make`] or a file's raw EXIF make), drawn directly from the
/// vendor maker-note tables so UI suggestions stay in sync with emitted
/// [`RawInfo::camera_look`] keys. Empty for makers without a table.
pub fn known_camera_looks(make: &str) -> &'static [&'static str] {
    let normalized = names::make(make);
    match normalized.as_str() {
        "Canon" => vendor::canon::KNOWN_LOOKS,
        "Fujifilm" => vendor::fujifilm::KNOWN_LOOKS,
        "Nikon" => vendor::nikon::KNOWN_LOOKS,
        "Sony" => vendor::sony::KNOWN_LOOKS,
        "Olympus" | "OM Digital" => vendor::olympus::KNOWN_LOOKS,
        "Pentax" | "Ricoh" => vendor::pentax::KNOWN_LOOKS,
        other if other.eq_ignore_ascii_case("OM System") => vendor::olympus::KNOWN_LOOKS,
        _ => &[],
    }
}

/// When the CR3, CRW, MRW or X3F `file` was taken, from the parts of it
/// that say so, nothing else read; none for another file or one that can't
/// be read. Holds for files whose sensor data is not decoded here (X3F).
pub fn capture_dates(file: &mut (impl std::io::Read + std::io::Seek)) -> CaptureDates {
    captured::read(file)
}

/// Where the CR3, MRW or X3F `file` keeps its camera's EXIF, as TIFFs of
/// their own, nothing else read; none for another file (a CRW has no
/// TIFF) or one that can't be read. Holds for files whose sensor data is
/// not decoded here (X3F).
pub fn exif_tiffs(file: &mut (impl std::io::Read + std::io::Seek)) -> ExifTiffs {
    let Some(mut f) = io::Pieces::new(file) else {
        return ExifTiffs::default();
    };
    let head = f.read_upto(0, 16).unwrap_or_default();
    exif_tiffs::read(&mut f, &head)
}

/// The XMP packet a camera embeds in the CR3 `file` (an in-camera rating,
/// title or description), the box holding it read alone; none for another
/// file, one without, or one that can't be read.
pub fn embedded_xmp(file: &mut (impl std::io::Read + std::io::Seek)) -> Option<Vec<u8>> {
    let mut f = io::Pieces::new(file)?;
    let head = f.read_upto(0, 16)?;
    container::cr3::is_cr3(&head)
        .then(|| container::cr3::xmp(&mut f))
        .flatten()
}

/// What RAWmakase reads of an X3F, whose sensor data it doesn't decode: all
/// the photo info it has of one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct X3fMetadata {
    /// The preview's EXIF, a TIFF of its own, as [`exif_tiffs`](fn@exif_tiffs) finds it;
    /// none on the SD9 and SD10.
    pub exif: Option<Vec<u8>>,
    /// What its property list says.
    pub properties: X3fProperties,
}

/// What an X3F's property list says of its camera and exposure, which the
/// SD9 and SD10 write instead of a preview's EXIF. Values not given are
/// empty or `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct X3fProperties {
    /// CAMMANUF, as the file writes it.
    pub make: String,
    /// CAMMODEL.
    pub model: String,
    /// In seconds.
    pub exposure: Option<f64>,
    /// The f-number.
    pub aperture: Option<f64>,
    /// ISO speed.
    pub iso: Option<f64>,
    /// In millimetres.
    pub focal: Option<f64>,
}

/// The preview's EXIF and the property list of the X3F `file`, its
/// directory and these sections read alone; `None` for a file that is no
/// X3F, or when a section holding them can't be read (a file still being
/// copied), so that what can't be read is not taken for absent.
pub fn x3f_metadata(file: &mut (impl std::io::Read + std::io::Seek)) -> Option<X3fMetadata> {
    let mut f = io::Pieces::new(file)?;
    let head = f.read_upto(0, 16)?;
    if !container::x3f::is_x3f(&head) {
        return None;
    }
    container::x3f::metadata(&mut f)
}

/// The embedded preview of the file `info` was read from, JPEG or JPEG XL
/// ([`is_jpeg_xl`] tells which; a JPEG is copied when its start of image
/// marker needs mending).
pub fn preview<'a>(
    info: &RawInfo,
    bytes: &'a [u8],
) -> std::result::Result<std::borrow::Cow<'a, [u8]>, NoPreview> {
    embedded(bytes, preview::find(info, bytes)?)
}

/// The embedded preview a thumbnail `edge` pixels on its long side is best
/// made from, as [`preview`](fn@preview) gives it: the smallest JPEG that reaches `edge`
/// and has the largest preview's shape, else the largest.
pub fn preview_reaching<'a>(
    info: &RawInfo,
    bytes: &'a [u8],
    edge: u32,
) -> std::result::Result<std::borrow::Cow<'a, [u8]>, NoPreview> {
    embedded(bytes, preview::find_reaching(info, bytes, edge)?)
}

/// [`preview_reaching`]'s preview when it isn't the largest, [`preview`](fn@preview)'s:
/// a smaller one that still reaches `edge`, which decodes in a fraction of
/// the time, to show first. `None` when the largest is the only one that
/// reaches `edge`, or the file has none.
pub fn smaller_preview_reaching<'a>(
    info: &RawInfo,
    bytes: &'a [u8],
    edge: u32,
) -> Option<std::borrow::Cow<'a, [u8]>> {
    embedded(bytes, preview::find_smaller_reaching(info, bytes, edge)?).ok()
}

fn embedded(
    bytes: &[u8],
    (at, len): (u64, u64),
) -> std::result::Result<std::borrow::Cow<'_, [u8]>, NoPreview> {
    let range = usize::try_from(at)
        .ok()
        .zip(usize::try_from(at.saturating_add(len)).ok());
    let jpeg = range
        .and_then(|(start, end)| bytes.get(start..end))
        .ok_or(NoPreview::Missing)?;
    Ok(match jpeg {
        [first, rest @ ..] if *first != 0xff && !preview::is_jpeg_xl(jpeg, 0) => {
            let mut mended = vec![0xff];
            mended.extend_from_slice(rest);
            std::borrow::Cow::Owned(mended)
        }
        _ => std::borrow::Cow::Borrowed(jpeg),
    })
}

/// The sensor data of the file `info` was read from; stops with
/// [`Error::Cancelled`] soon after `cancel` is set.
pub fn decode(info: &RawInfo, bytes: &[u8], cancel: Cancel<'_>) -> Result<Sensor> {
    variant::decode(info, bytes, cancel)
}

/// How much of each stored pixel of [`decode`]'s sensor data the image
/// covers, 0 (transparent) to 255, row by row at its stored size (`width` ×
/// `height` of [`Sensor`]), from a DNG's transparency mask: Lightroom's
/// panoramas mark the empty corners their stitch leaves. `None` for a file
/// without one.
pub fn transparency(info: &RawInfo, bytes: &[u8], cancel: Cancel<'_>) -> Result<Option<Vec<u8>>> {
    match &info.plan {
        variant::Plan::Dng(plan) => container::dng::transparency(plan, bytes, cancel),
        _ => Ok(None),
    }
}

/// Whether the file `info` was read from is a film scan with an infrared page
/// [`infrared`] reads: known from its header alone.
pub fn has_infrared(info: &RawInfo) -> bool {
    matches!(&info.plan, variant::Plan::Dng(plan) if plan.infrared.is_some())
}

/// A film scan's infrared samples, 16 bits each, 0 for no infrared through
/// the film, row by row at the stored size of [`decode`]'s sensor data
/// (`width` × `height` of [`Sensor`]): the page RAWmakase Scanner writes
/// beside a DNG's linear RGB, marked as its own (`NewSubFileType`
/// 0x80000000, `ImageDescription` "Infrared", `Software` "RAWmakase Scanner"
/// on it and on the first directory). `None` for a file without one.
pub fn infrared(info: &RawInfo, bytes: &[u8], cancel: Cancel<'_>) -> Result<Option<Vec<u16>>> {
    match &info.plan {
        variant::Plan::Dng(plan) => container::dng::infrared(plan, bytes, cancel),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_camera_looks_cover_every_supported_maker() {
        for make in [
            "Canon",
            "CANON",
            "Fujifilm",
            "FUJIFILM",
            "Nikon",
            "NIKON CORPORATION",
            "Sony",
            "SONY",
            "Olympus",
            "OLYMPUS CORPORATION",
            "OM Digital",
            "OM Digital Solutions",
            "OM System",
            "Pentax",
            "PENTAX",
            "Ricoh",
            "RICOH IMAGING COMPANY, LTD.",
        ] {
            assert!(!known_camera_looks(make).is_empty(), "empty for {make}");
        }
        assert!(known_camera_looks("Panasonic").is_empty());
        assert!(known_camera_looks("").is_empty());
    }
}
