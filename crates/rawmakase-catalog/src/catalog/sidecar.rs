//! Descriptive metadata and Lightroom/Camera Raw develop settings (`crs:*`)
//! read from XMP sidecars and from the XMP inside JPEG,
//! TIFF, PNG, WebP, AVIF, HEIF, JPEG XL, DNG, Fujifilm RAF (plus older
//! Fujifilm RAFs' MakerNote Rating `0x1431`) and CR3 files (a CR3's found by
//! the reader the app passes in): when a folder is added, for its
//! new photos, and on Read Metadata from Files, for photos already in the
//! catalog. Never at render time; the catalog stays the source of truth.
use super::db::{LightroomWrite, Reads, Write, sql, sqlite_sql};
use super::value::{TextOrBlob, row};
use super::{Catalog, FolderId, PhotoId, RootId};
use crate::jpeg::{APP1, Segments};
use crate::metadata::{Capture, LangAlt, Value};
use crate::storage::RasterFormat;
use crate::xml::ns::JPEG_HEADER;
use crate::xmp::descriptive::{self, Read};
use crate::xmp::sidecar::{MAX_SIDECAR_BYTES, MergeOutcome, SidecarFields, SidecarMetadata};
use crate::xmp::write::KeywordPath;
use crate::{isobmff, riff};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::hash::{BuildHasher, Hasher};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// What reading sidecars found besides the metadata.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidecarReport {
    /// Files that could not be read, with the reason.
    pub unreadable: Vec<(PathBuf, String)>,
    /// A second sidecar of a RAW, unused because the first one wins.
    pub ignored: Vec<PathBuf>,
    /// Photos whose edit changed while their files were read, left as they are.
    pub changed: Vec<PathBuf>,
}
impl SidecarReport {
    pub(super) fn add(&mut self, other: SidecarReport) {
        self.unreadable.extend(other.unreadable);
        self.ignored.extend(other.ignored);
        self.changed.extend(other.changed);
    }
    /// "2 sidecars could not be read", or nothing to say.
    pub fn summary(&self) -> Option<String> {
        let plural = |n: usize| if n == 1 { "sidecar" } else { "sidecars" };
        let mut parts = Vec::new();
        let n = self.unreadable.len();
        if n > 0 {
            parts.push(format!("{n} {} could not be read", plural(n)));
        }
        let n = self.ignored.len();
        if n > 0 {
            parts.push(format!("{n} {} ignored", plural(n)));
        }
        let n = self.changed.len();
        if n > 0 {
            let photos = if n == 1 { "photo" } else { "photos" };
            parts.push(format!(
                "{n} {photos} edited during the read, left as they were"
            ));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
    /// Each unreadable file and why, and each ignored sidecar, one per line.
    pub fn details(&self) -> String {
        self.unreadable
            .iter()
            .map(|(path, why)| format!("{}: {why}", path.display()))
            .chain(
                self.ignored
                    .iter()
                    .map(|p| format!("{}: ignored, another sidecar is used", p.display())),
            )
            .chain(self.changed.iter().map(|p| {
                format!(
                    "{}: edited while its file was read; read it again",
                    p.display()
                )
            }))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The suffix a sidecar's name adds, in the case lookup tries first.
const SUFFIX: &str = ".xmp";

/// `base` with [`SUFFIX`] added, in lower or upper case, if it exists: as
/// `listing` says where it settles it, else as the file system says.
fn existing(base: &Path, listing: Option<&Listing>) -> Option<PathBuf> {
    [SUFFIX.to_ascii_lowercase(), SUFFIX.to_ascii_uppercase()]
        .into_iter()
        .map(|s| {
            let mut name = base.as_os_str().to_owned();
            name.push(s);
            PathBuf::from(name)
        })
        .find(|p| is_file(p, listing))
}

/// A folder's names, read once: whether a file exists beside a photo is then
/// answered without asking the file system for each name, which on a network
/// share is a round trip each. It is as old as the read: a sidecar another
/// program adds or removes afterwards is missed, or reported unreadable, as
/// one changed between asking the file system and reading it would be, only
/// over a longer time.
pub(in crate::catalog) struct Listing {
    /// The regular files, by their exact names.
    files: HashSet<OsString>,
    /// Every entry, files, folders and links, as [`caseless`] compares them.
    loose: HashSet<String>,
}

impl Listing {
    /// The names in `folder`; `None` when it can't be listed.
    pub(in crate::catalog) fn read(folder: &Path) -> Option<Self> {
        let mut listing = Self {
            files: HashSet::new(),
            loose: HashSet::new(),
        };
        for entry in std::fs::read_dir(folder).ok()? {
            let entry = entry.ok()?;
            let name = entry.file_name();
            listing.loose.insert(caseless(&name));
            if entry.file_type().ok()?.is_file() {
                listing.files.insert(name);
            }
        }
        Some(listing)
    }
    /// Whether the entry `name` of this folder is a regular file, when the
    /// listing settles it: `true` for a file of exactly that name, `false`
    /// when no entry matches it even loosely. `None` otherwise (only another
    /// case or form matches, or the entry is a link or a folder), where only
    /// the file system can say, as the volume compares names its own way.
    pub(in crate::catalog) fn settles(&self, name: &OsStr) -> Option<bool> {
        if self.files.contains(name) {
            Some(true)
        } else if self.loose.contains(&caseless(name)) {
            None
        } else {
            Some(false)
        }
    }
}

/// Whether `path` is a file, as `listing` of its folder settles it, else as
/// [`Path::is_file`] answers.
fn is_file(path: &Path, listing: Option<&Listing>) -> bool {
    match (listing, path.file_name()) {
        (Some(listing), Some(name)) => listing.settles(name).unwrap_or_else(|| path.is_file()),
        _ => path.is_file(),
    }
}

/// What the sidecars `file` could have are named after, in the order lookup
/// tries them; each takes [`SUFFIX`]. A RAW's are digiKam's
/// "IMG_1234.NEF.xmp", then "IMG_1234.xmp"; a JPEG, TIFF or PNG has only
/// "IMG_1234.JPG.xmp", as "IMG_1234.xmp" beside a RAW of the same name is the
/// RAW's. The one rule of which file reads which sidecar.
pub(super) fn sidecar_candidates(file: &Path) -> Vec<PathBuf> {
    let mut bases = vec![file.to_path_buf()];
    if crate::storage::is_raw(file) {
        bases.push(file.with_extension(""));
    }
    bases.dedup();
    bases
}

/// `name` compared as loosely as a volume may compare names: in Unicode
/// compatibility form (NFKC) and case-folded through lower and upper case,
/// so `ẞ`, `ß` and `SS` are `ss` and `ﬁ` is `fi`. Meant to be at least as
/// coarse as APFS's and NTFS's own comparisons, so it may take two names
/// for one that no volume does: what refusals compare (whether a name is
/// taken, whether another file reads a sidecar), never what picks a file
/// to move.
pub(super) fn caseless(name: &OsStr) -> String {
    use unicode_normalization::UnicodeNormalization;
    let text: String = name.to_string_lossy().nfkc().collect();
    // Lower first, so `ẞ` becomes `ß` and then, through upper case, `ss`.
    text.to_lowercase()
        .to_uppercase()
        .to_lowercase()
        .nfkc()
        .collect()
}

/// The sidecar names `file` reads by [`sidecar_candidates`], exactly.
pub(super) fn sidecar_names(file: &Path) -> Vec<OsString> {
    sidecar_candidates(file)
        .into_iter()
        .map(|base| {
            let mut name = base.into_os_string();
            name.push(SUFFIX);
            name
        })
        .collect()
}

/// The sidecar names `file` reads by [`sidecar_candidates`], as
/// [`caseless`] compares them.
pub(super) fn sidecar_names_caseless(file: &Path) -> Vec<String> {
    sidecar_candidates(file)
        .into_iter()
        .map(|base| {
            let mut name = base.into_os_string();
            name.push(SUFFIX);
            caseless(&name)
        })
        .collect()
}

/// The sidecars of `file`, the one used first (see [`sidecar_candidates`]).
pub fn sidecars(file: &Path) -> Vec<PathBuf> {
    sidecars_listed(file, None)
}
/// [`sidecars`], with `listing` of `file`'s folder answering where it can.
fn sidecars_listed(file: &Path, listing: Option<&Listing>) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = sidecar_candidates(file)
        .iter()
        .filter_map(|base| existing(base, listing))
        .collect();
    found.dedup();
    found
}

/// Reads the XMP a camera embeds in a RAW the catalog can't read it from
/// itself (a CR3's, found by RAWmakase's RAW decoders), so the app passes
/// its reader in: `photo::raw_xmp`. `None` for other files.
pub type RawXmpReader = fn(&Path) -> Option<Vec<u8>>;

/// Removes trailing NUL bytes that containers or cameras (TIFF tag 700,
/// Leica DNGs, iPhones, Fujifilm RAF APP1 XMP) sometimes append after an XMP
/// packet, which XML parsers reject.
fn trim_trailing_nuls(text: String) -> String {
    match text.trim_end_matches('\0') {
        trimmed if trimmed.len() == text.len() => text,
        trimmed => trimmed.to_string(),
    }
}

/// The XMP inside a JPEG (its standard APP1 packet), TIFF (tag 700), PNG (its
/// XMP text chunk), WebP ("XMP " chunk), AVIF or HEIF (its XMP item) or JPEG
/// XL ("xml " box, or "brob" box compressing one); in another file, what
/// `raw_xmp` finds.
fn embedded(file: &Path, raw_xmp: RawXmpReader) -> Result<Option<String>> {
    Ok(embedded_packet(file, raw_xmp)?.map(trim_trailing_nuls))
}

/// Reads descriptive metadata and optional develop settings embedded inside
/// `file`: for a Fujifilm RAF, its preview JPEG's APP1 XMP packet and (when
/// that packet is absent or omits `xmp:Rating`) its MakerNote Rating tag
/// `0x1431`; for other formats, [`embedded`]. Errors are recorded in `report`.
fn read_embedded(
    file: &Path,
    raw_xmp: RawXmpReader,
    report: &mut SidecarReport,
) -> Option<(Read, crate::xmp::DevelopXmp)> {
    if RasterFormat::of(file).is_none()
        && file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("raf"))
    {
        match std::fs::File::open(file) {
            Ok(mut f) => match crate::raf::preview_meta(&mut f) {
                Ok(Some(mut meta)) => {
                    return match meta.xmp.take() {
                        Some(bytes) => match text(Some(bytes))
                            .map(|x| x.map(trim_trailing_nuls))
                            .and_then(|x| x.map(|t| read_packet(&t, file, report)).transpose())
                        {
                            Ok(Some((mut desc, dev))) => {
                                if desc.rating.is_none() {
                                    match meta.makernote_rating(&mut f) {
                                        Ok(rating) => desc.rating = rating,
                                        Err(e) => {
                                            report
                                                .unreadable
                                                .push((file.to_path_buf(), format!("{e:#}")));
                                        }
                                    }
                                }
                                Some((desc, dev))
                            }
                            Ok(None) => None,
                            Err(e) => {
                                report
                                    .unreadable
                                    .push((file.to_path_buf(), format!("{e:#}")));
                                None
                            }
                        },
                        None => match meta.makernote_rating(&mut f) {
                            Ok(Some(rating)) => Some((
                                Read {
                                    rating: Some(rating),
                                    ..Default::default()
                                },
                                crate::xmp::DevelopXmp::Absent,
                            )),
                            Ok(None) => None,
                            Err(e) => {
                                report
                                    .unreadable
                                    .push((file.to_path_buf(), format!("{e:#}")));
                                None
                            }
                        },
                    };
                }
                Ok(None) => {}
                Err(e) => {
                    report
                        .unreadable
                        .push((file.to_path_buf(), format!("{e:#}")));
                    return None;
                }
            },
            // Offline RAF: leave existing catalog metadata untouched on reread.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                report
                    .unreadable
                    .push((file.to_path_buf(), format!("{e:#}")));
                return None;
            }
        }
    }
    match embedded(file, raw_xmp).and_then(|x| x.map(|t| read_packet(&t, file, report)).transpose())
    {
        Ok(read) => read,
        Err(e) => {
            report
                .unreadable
                .push((file.to_path_buf(), format!("{e:#}")));
            None
        }
    }
}

/// [`embedded`]'s packet as its container holds it.
fn embedded_packet(file: &Path, raw_xmp: RawXmpReader) -> Result<Option<String>> {
    match RasterFormat::of(file) {
        Some(RasterFormat::Jpeg) => {
            use std::io::Read as _;
            // Segment by segment up to the image data, not the whole file.
            let Some(mut segments) = Segments::new(std::fs::File::open(file)?)? else {
                return Ok(None);
            };
            while let Some(segment) = segments.next_segment()? {
                if segment.marker == APP1 && segment.length > JPEG_HEADER.len() {
                    let mut data = vec![0u8; segment.length];
                    segments.reader().read_exact(&mut data)?;
                    if let Some(xmp) = data.strip_prefix(JPEG_HEADER) {
                        return Ok(Some(
                            String::from_utf8(xmp.to_vec())
                                .context("embedded XMP is not valid UTF-8")?,
                        ));
                    }
                }
            }
            Ok(None)
        }
        Some(RasterFormat::Tiff) => in_tiff(file),
        Some(RasterFormat::Png) => in_png(file),
        Some(RasterFormat::Webp) => in_webp(file),
        Some(RasterFormat::Avif | RasterFormat::Heif) => in_heif(file),
        Some(RasterFormat::Jxl) => in_jxl(file),
        // A DNG keeps its XMP in the same TIFF tag.
        None if file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dng")) =>
        {
            in_tiff(file)
        }
        None => text(raw_xmp(file)),
    }
}

/// The XMP in a WebP's "XMP " chunk.
fn in_webp(file: &Path) -> Result<Option<String>> {
    let mut f = std::fs::File::open(file)?;
    let Some(chunk) =
        riff::webp_chunks(&mut f).and_then(|c| c.into_iter().find(|c| &c.kind == b"XMP "))
    else {
        return Ok(None);
    };
    text(riff::chunk_data(&mut f, &chunk))
}

/// The XMP item ("application/rdf+xml") describing an AVIF's or a HEIF's
/// primary image.
fn in_heif(file: &Path) -> Result<Option<String>> {
    let mut f = std::fs::File::open(file)?;
    let Some(heif) = isobmff::Heif::read(&mut f) else {
        return Ok(None);
    };
    let xmp = heif
        .describing(*b"cdsc", heif.primary)
        .into_iter()
        .find(|id| {
            heif.item(*id)
                .is_some_and(|i| &i.kind == b"mime" && i.content_type == "application/rdf+xml")
        });
    match xmp {
        // No larger than a WebP chunk or a JPEG XL box read for its XMP.
        Some(id) => text(heif.data_up_to(&mut f, id, 16 << 20)),
        None => Ok(None),
    }
}

/// The XMP in a JPEG XL container's "xml " box, brotli-compressed ("brob")
/// or not.
fn in_jxl(file: &Path) -> Result<Option<String>> {
    let mut f = std::fs::File::open(file)?;
    text(isobmff::jxl_metadata(&mut f, *b"xml "))
}

/// Embedded XMP bytes as text; malformed containers (`None`) have none.
fn text(bytes: Option<Vec<u8>>) -> Result<Option<String>> {
    bytes
        .map(|b| String::from_utf8(b).context("embedded XMP is not valid UTF-8"))
        .transpose()
}

/// The XMP in a PNG's "XML:com.adobe.xmp" text chunk, uncompressed as the
/// XMP standard has it, before or after the image data.
fn in_png(file: &Path) -> Result<Option<String>> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    const KEYWORD: &[u8] = b"XML:com.adobe.xmp\0";
    let mut f = std::fs::File::open(file)?;
    let mut at = 8u64;
    loop {
        f.seek(SeekFrom::Start(at))?;
        let mut header = [0u8; 8];
        if f.read_exact(&mut header).is_err() {
            return Ok(None);
        }
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as u64;
        match &header[4..] {
            b"iTXt" if length <= 16_000_000 => {
                let mut data = vec![0u8; length as usize];
                f.read_exact(&mut data)?;
                // Keyword, then compression flag and method, language and
                // translated keyword, each ended by a NUL, then the text.
                if let Some([0, _, rest @ ..]) = data.strip_prefix(KEYWORD) {
                    let mut parts = rest.splitn(3, |b| *b == 0);
                    if let (Some(_), Some(_), Some(text)) =
                        (parts.next(), parts.next(), parts.next())
                    {
                        return Ok(Some(
                            String::from_utf8(text.to_vec())
                                .context("embedded XMP is not valid UTF-8")?,
                        ));
                    }
                }
            }
            b"IEND" => return Ok(None),
            _ => {}
        }
        at += 12 + length;
    }
}

/// The XMP in a TIFF's tag 700.
fn in_tiff(file: &Path) -> Result<Option<String>> {
    let Some(mut t) = crate::tiff::Tiff::open(std::fs::File::open(file)?, 0) else {
        return Ok(None);
    };
    let Some(main) = t.ifd(t.first) else {
        return Ok(None);
    };
    main.get(&crate::exif::tag::XMP)
        .and_then(|e| t.raw(e))
        .map(String::from_utf8)
        .transpose()
        .context("embedded XMP is not valid UTF-8")
}

/// A sidecar's text: UTF-8, or UTF-16 by its byte order mark, as XML allows.
fn decode(bytes: &[u8]) -> Result<String> {
    let utf16 = |big: bool| -> Result<String> {
        let (pairs, rest) = bytes[2..].as_chunks::<2>();
        anyhow::ensure!(rest.is_empty(), "UTF-16 text cut short");
        let units: Vec<u16> = pairs
            .iter()
            .map(|c| {
                if big {
                    u16::from_be_bytes(*c)
                } else {
                    u16::from_le_bytes(*c)
                }
            })
            .collect();
        Ok(String::from_utf16(&units)?)
    };
    match bytes {
        [0xfe, 0xff, ..] => utf16(true),
        [0xff, 0xfe, ..] => utf16(false),
        _ => Ok(
            std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))?.to_string(),
        ),
    }
}

/// Descriptive metadata and optional Lightroom/Camera Raw develop settings
/// read from a photo's XMP sidecar and embedded XMP.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileMetadata {
    pub descriptive: Read,
    /// Raw XMP packet holding unapplied `crs:*` develop settings, when present.
    pub develop: Option<String>,
    /// Read from a sidecar alone, the photo's own file missing: the face
    /// regions that file may hold are unknown, so the catalog's are kept
    /// unless the sidecar has named faces.
    pub sidecar_only: bool,
}
/// Whether `read` has a face People keeps, as `people::import_regions` keeps
/// one: named.
pub fn names_a_face(read: &Read) -> bool {
    read.faces.as_ref().is_some_and(|f| {
        f.iter()
            .any(|r| !crate::metadata::keyword_name(&r.name).is_empty())
    })
}

impl FileMetadata {
    /// Each descriptive field and the develop packet from `self`, else from
    /// `fallback` (a sidecar wins over embedded XMP).
    pub fn or(self, fallback: Self) -> Self {
        Self {
            descriptive: self.descriptive.or(fallback.descriptive),
            develop: self.develop.or(fallback.develop),
            sidecar_only: self.sidecar_only || fallback.sidecar_only,
        }
    }
}
impl From<Read> for FileMetadata {
    fn from(descriptive: Read) -> Self {
        Self {
            descriptive,
            develop: None,
            sidecar_only: false,
        }
    }
}

/// Parses both descriptive metadata and optional unapplied `crs:*` develop
/// settings from one XMP packet. A malformed `crs:*` section is reported in
/// `report.unreadable` and suppresses fallback to embedded develop settings
/// without discarding readable descriptive fields.
fn read_packet(
    text: &str,
    path: &Path,
    report: &mut SidecarReport,
) -> Result<(Read, crate::xmp::DevelopXmp)> {
    let descriptive = descriptive::read(text)?;
    let develop = match crate::xmp::extract_develop_xmp(text) {
        Ok(develop) => develop,
        Err(e) => {
            report
                .unreadable
                .push((path.to_path_buf(), format!("{e:#}")));
            crate::xmp::DevelopXmp::Suppressed
        }
    };
    Ok((descriptive, develop))
}

/// The metadata and optional develop settings of `file`'s sidecar and its own
/// XMP (see [`embedded`]; a RAW's as `raw_xmp` reads it): field by field the
/// sidecar's where it has one, an explicitly empty value included, else the
/// file's. `None` when neither has any.
pub fn read_file(file: &Path, raw_xmp: RawXmpReader) -> (Option<FileMetadata>, SidecarReport) {
    read_file_listed(file, raw_xmp, None)
}
/// [`read_file`] for Read Metadata from Files, which takes a file's metadata as it
/// is now: a file that opens and has no XMP at all, its sidecar deleted say, reads
/// as a packet with nothing in it, so [`apply`] with [`Merge::Overwrite`] takes the
/// face regions read from it before away and leaves every other field alone. A file
/// that doesn't open (offline, say), or whose XMP couldn't be read, still reads as
/// `None`: its photo keeps what it had.
pub fn reread_file(file: &Path, raw_xmp: RawXmpReader) -> (Option<FileMetadata>, SidecarReport) {
    let (read, report) = read_file(file, raw_xmp);
    if read.is_none() && report.unreadable.is_empty() && std::fs::File::open(file).is_ok() {
        return (Some(FileMetadata::default()), report);
    }
    (read, report)
}
/// [`read_file`], with `listing` of `file`'s folder saying which sidecars
/// exist where it can.
pub(in crate::catalog) fn read_file_listed(
    file: &Path,
    raw_xmp: RawXmpReader,
    listing: Option<&Listing>,
) -> (Option<FileMetadata>, SidecarReport) {
    use crate::xmp::DevelopXmp;
    let mut report = SidecarReport::default();
    let mut found = sidecars_listed(file, listing).into_iter();
    let first = found.next();
    report.ignored.extend(found);
    let sidecar_present = first.is_some();
    let sidecar = first.and_then(|path| {
        // Larger than any sidecar: not read into memory.
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        match (if size > 16_000_000 {
            Err(anyhow::anyhow!("too large for a sidecar"))
        } else {
            std::fs::read(&path).context("not readable")
        })
        .and_then(|bytes| read_packet(&decode(&bytes)?, &path, &mut report))
        {
            Ok(read) => Some(read),
            Err(e) => {
                report.unreadable.push((path, format!("{e:#}")));
                None
            }
        }
    });
    let sidecar_failed = sidecar_present && sidecar.is_none();
    let inside = read_embedded(file, raw_xmp, &mut report).map(|(mut desc, dev)| {
        // Per MWG guidelines, native EXIF orientation wins over embedded XMP's
        // `tiff:Orientation`; only sidecar `tiff:Orientation` overrides orientation.
        desc.orientation = None;
        (desc, dev)
    });
    let read = match (sidecar, inside) {
        (Some((s_desc, s_dev)), Some((i_desc, i_dev))) => {
            let develop = match s_dev {
                DevelopXmp::Present(xmp) => Some(xmp),
                DevelopXmp::Suppressed => None,
                DevelopXmp::Absent => match i_dev {
                    DevelopXmp::Present(xmp) => Some(xmp),
                    DevelopXmp::Absent | DevelopXmp::Suppressed => None,
                },
            };
            Some(FileMetadata {
                descriptive: s_desc.or(i_desc),
                develop,
                sidecar_only: false,
            })
        }
        (Some((descriptive, dev)), None) => Some(FileMetadata {
            descriptive,
            develop: match dev {
                DevelopXmp::Present(xmp) => Some(xmp),
                DevelopXmp::Absent | DevelopXmp::Suppressed => None,
            },
            sidecar_only: false,
        }),
        (None, Some((descriptive, dev))) => Some(FileMetadata {
            descriptive,
            develop: if sidecar_failed {
                None
            } else {
                match dev {
                    DevelopXmp::Present(xmp) => Some(xmp),
                    DevelopXmp::Absent | DevelopXmp::Suppressed => None,
                }
            },
            sidecar_only: false,
        }),
        (None, None) => None,
    };
    (read, report)
}

/// How metadata read from files meets the catalog's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merge {
    /// Only fields a photo has no value for; keywords are added.
    FillEmpty,
    /// Every field a file has; keywords replace the photo's.
    Overwrite,
}

/// Writes what was read (descriptive metadata and optional `crs:*` develop
/// settings) into photo `id`'s rows, in `w`'s transaction, as `merge` says. The
/// file's face regions are left alone unless `regions`.
pub(super) fn apply(
    w: &mut Write<'_>,
    id: PhotoId,
    read: &FileMetadata,
    merge: Merge,
    regions: bool,
) -> Result<()> {
    let faces = names_a_face(&read.descriptive);
    let regions = regions && (faces || !read.sidecar_only);
    apply_descriptive(w, id, &read.descriptive, merge, regions)?;
    if let Some(develop) = &read.develop {
        super::edit_rows::write_sidecar_develop(w, id, develop, merge == Merge::Overwrite)?;
    }
    Ok(())
}

/// Writes descriptive metadata into photo `id`'s rows, in `w`'s transaction, as
/// `merge` says. Rating, label and flag are set where the file has them, and its face
/// regions only if `regions`.
fn apply_descriptive(
    w: &mut Write<'_>,
    id: PhotoId,
    read: &Read,
    merge: Merge,
    regions: bool,
) -> Result<()> {
    let overwrite = merge == Merge::Overwrite;
    let mut d = super::descriptive::read(w, id)?;
    fn put<T: Clone>(slot: &mut Option<T>, value: &Option<T>, overwrite: bool) {
        if value.is_some() && (overwrite || slot.is_none()) {
            slot.clone_from(value);
        }
    }
    put(&mut d.title, &read.title, overwrite);
    put(&mut d.caption, &read.caption, overwrite);
    put(&mut d.copyright, &read.copyright, overwrite);
    put(&mut d.creator, &read.creator, overwrite);
    put(&mut d.capture, &read.capture, overwrite);
    put(&mut d.location, &read.location, overwrite);
    super::descriptive::write(w, id, &d)?;
    if let Some(paths) = &read.keywords {
        let mut keywords = Vec::new();
        for path in paths {
            keywords.push(super::descriptive::keyword_at(w, path)?);
        }
        if overwrite {
            // Only those the file doesn't have: one that stays is still naming's to
            // take back (`face_keywords`), as when the file says it because RAWmakase
            // wrote its sidecar.
            let had: Vec<i64> = w.read(
                sql!("SELECT keyword FROM photo_keywords WHERE photo=?"),
                &[&id],
            )?;
            for keyword in had.iter().filter(|k| !keywords.contains(k)) {
                w.execute(
                    sql!("DELETE FROM photo_keywords WHERE photo=? AND keyword=?"),
                    &[&id, keyword],
                )?;
            }
        }
        for keyword in keywords {
            super::descriptive::tag_photo(w, id, keyword)?;
        }
    }
    if let Some(rating) = read.rating {
        w.execute(
            sql!("UPDATE photos SET rating=? WHERE id=?"),
            &[&rating, &id],
        )?;
    }
    if let Some(label) = &read.label {
        w.execute(sql!("UPDATE photos SET label=? WHERE id=?"), &[label, &id])?;
    }
    if let Some(flag) = read.flag {
        w.execute(sql!("UPDATE photos SET flag=? WHERE id=?"), &[&flag, &id])?;
    }
    if let Some(orientation) = read.orientation {
        let code = crate::lr_develop::orientation_code(orientation);
        if overwrite {
            w.execute(
                sql!("UPDATE photos SET orientation=? WHERE id=?"),
                &[&code, &id],
            )?;
        } else {
            w.execute(
                sql!("UPDATE photos SET orientation=? WHERE id=? AND orientation IS NULL"),
                &[&code, &id],
            )?;
        }
    }
    // Read Metadata from Files takes the regions the file has now, none when it has
    // none: they are hints, not a field the user set.
    match &read.faces {
        _ if !regions => {}
        Some(regions) => {
            super::people::import_regions(w, id, super::people::MWG, regions, overwrite)?;
        }
        None if overwrite => {
            super::people::import_regions(w, id, super::people::MWG, &[], true)?;
        }
        None => {}
    }
    Ok(())
}

impl Catalog {
    /// Lightroom's Read Metadata from Files, for the masters of `ids`: every
    /// field a photo's sidecar or embedded XMP has replaces the catalog's,
    /// edits included; fields the files lack are left alone. One
    /// transaction. Virtual copies are never read.
    #[cfg(test)]
    pub fn read_metadata_from_files(&mut self, ids: &[PhotoId]) -> Result<SidecarReport> {
        let mut report = SidecarReport::default();
        let reads: Vec<(PhotoId, PathBuf, FileMetadata)> = self
            .photos()?
            .into_iter()
            .filter(|p| ids.contains(&p.id) && p.master.is_none())
            .filter_map(|p| {
                let (read, found) = reread_file(&p.path, |_| None);
                report.add(found);
                read.map(|r| (p.id, p.path, r))
            })
            .collect();
        report.add(self.apply_file_metadata(&reads, &[], Merge::Overwrite, None)?);
        Ok(report)
    }
    /// Writes what was read from files, in one transaction, as `merge`
    /// says. A photo whose values can't be written (an impossible date) is
    /// left as it was, the camera's location included, and reported with
    /// its file. `locations`, from the
    /// cameras' EXIF GPS, go only to photos the catalog then has no location
    /// for, never over one given or removed. Read when all face data had been
    /// deleted `deletions` times ([`Catalog::face_data_deletions`]) and deleted
    /// since, in another window say, the files' face regions are left out: they
    /// would bring back names the user deleted.
    pub fn apply_file_metadata(
        &mut self,
        reads: &[(PhotoId, PathBuf, FileMetadata)],
        locations: &[(PhotoId, crate::metadata::Location)],
        merge: Merge,
        deletions: Option<i64>,
    ) -> Result<SidecarReport> {
        self.apply_file_metadata_with_edits(
            reads,
            locations,
            merge,
            deletions,
            Vec::new(),
            &Default::default(),
        )
        .map(|written| written.report)
    }
    /// [`Self::apply_file_metadata`], saving `ready` in the same transaction:
    /// each photo's develop settings as converted, with its History. A
    /// photo's edit is saved after what its files hold, and one that can't be
    /// saved leaves that photo as it was, reported as one whose values can't
    /// be written. A photo whose [`Self::edit_state`] is no longer its value in
    /// `states` is left as it was too, reported as changed. Also gives each
    /// photo's edit rows the write changed, before and after, as the write
    /// found and left them: what Undo puts back; and the photos left, by id.
    pub fn apply_file_metadata_with_edits(
        &mut self,
        reads: &[(PhotoId, PathBuf, FileMetadata)],
        locations: &[(PhotoId, crate::metadata::Location)],
        merge: Merge,
        deletions: Option<i64>,
        ready: Vec<super::PreparedEdit>,
        states: &std::collections::HashMap<PhotoId, u64>,
    ) -> Result<FilesWritten> {
        let prepared: std::collections::HashMap<_, _> = ready
            .into_iter()
            .map(|r| (r.id(), r.into_change()))
            .collect();
        let edited_at = rawmakase_model::time::now_text();
        let (written, committed) = self.db.write_immediate(|w| {
            let mut written = FilesWritten::default();
            let mut report = SidecarReport::default();
            let mut left = std::collections::HashSet::new();
            let mut committed = Vec::new();
            let mut metadata = Vec::new();
            let mut assets = std::collections::HashSet::new();
            let regions = match deletions {
                Some(deletions) => super::people::face_data_deletions(w)? == deletions,
                None => true,
            };
            let mut prepared = prepared;
            for (id, path, read) in reads {
                let edit = prepared.remove(id);
                // An edit worked out from a state the photo's edit has left since
                // would overwrite what was saved in between.
                if states
                    .get(id)
                    .is_some_and(|s| super::edits::edit_state(&*w, *id).ok() != Some(*s))
                {
                    report.changed.push(path.clone());
                    written.changed.push(*id);
                    left.insert(*id);
                    continue;
                }
                // What a photo rolled back had stored is stored again by the next.
                let own = edit.as_ref().map(|e| e.asset_ids()).unwrap_or_default();
                // One photo that can't be written leaves the others saved.
                let touches = edit.is_some()
                    || read.develop.is_some()
                    || read.descriptive.orientation.is_some();
                let applied = w.savepoint(|w| {
                    let before = touches
                        .then(|| super::edit_rows::snapshot_edit_rows(&*w, *id))
                        .transpose()?;
                    let checked = edit.map(|e| e.check_stored(w)).transpose()?;
                    let ratings_before = super::ratings_in(w, *id)?;
                    let metadata_before = super::descriptive::metadata_snapshot(&*w, *id)?;
                    apply(w, *id, read, merge, regions)?;
                    let ratings_after = super::ratings_in(w, *id)?;
                    if let Some(checked) = &checked {
                        super::edit_rows::write_edit_sharing(w, checked, &edited_at, &mut assets)?;
                    }
                    let rows = match before {
                        Some(before) => {
                            let after = super::edit_rows::snapshot_edit_rows(&*w, *id)?;
                            (before != after).then_some((before, after))
                        }
                        None => None,
                    };
                    let ratings = (ratings_before != ratings_after)
                        .then_some((ratings_before, ratings_after));
                    Ok((checked, rows, ratings, metadata_before))
                });
                match applied {
                    Ok((checked, rows, ratings, metadata_before)) => {
                        committed.extend(checked);
                        written.changes.extend(rows);
                        written.ratings.extend(ratings);
                        metadata.push(metadata_before);
                    }
                    // A write that ended the transaction ends the read.
                    Err(e) if w.is_lost() => return Err(e),
                    Err(e) => {
                        own.iter().for_each(|id| _ = assets.remove(id));
                        report.unreadable.push((path.clone(), format!("{e:#}")));
                        written.failed.push(*id);
                        left.insert(*id);
                    }
                }
            }
            // A photo left as it was gets no location either.
            let snapped: std::collections::HashSet<PhotoId> = metadata
                .iter()
                .map(|m: &super::MetadataSnapshot| m.photo)
                .collect();
            for (id, location) in locations.iter().filter(|(id, _)| !left.contains(id)) {
                if !snapped.contains(id) {
                    metadata.push(super::descriptive::metadata_snapshot(&*w, *id)?);
                }
                super::descriptive::fill_location(w, *id, location)?;
            }
            // What the write changed, as it found and left it: only what Undo
            // puts back.
            for before in metadata {
                let after = super::descriptive::metadata_snapshot(&*w, before.photo)?;
                if before != after {
                    written.metadata.push((before, after));
                }
            }
            written.report = report;
            Ok((written, committed))
        })?;
        committed.iter().for_each(|change| change.committed());
        Ok(written)
    }
}

/// What [`Catalog::apply_file_metadata_with_edits`] wrote.
#[derive(Debug, Default)]
pub struct FilesWritten {
    pub report: SidecarReport,
    /// Each photo's edit rows the write changed, before and after.
    pub changes: Vec<(super::EditRowSnapshot, super::EditRowSnapshot)>,
    /// Each photo's rating, flag and label the write changed, before and after.
    pub ratings: Vec<(super::Ratings, super::Ratings)>,
    /// Each photo's descriptive metadata the write changed, before and after.
    pub metadata: Vec<(super::MetadataSnapshot, super::MetadataSnapshot)>,
    /// The photos left as they were because their edit changed since.
    pub changed: Vec<PhotoId>,
    /// The photos left as they were because they couldn't be written.
    pub failed: Vec<PhotoId>,
}

/// Title, caption, creator, copyright, capture time and location from the XMP
/// a Lightroom catalog keeps per photo (attached as `lr`), for the photos
/// that have no row yet. Keywords, rating, label and flag come from
/// Lightroom's own tables. Returns the photos read.
pub(super) fn copy_lightroom_metadata(lr: &mut LightroomWrite<'_>) -> Result<usize> {
    if !lr.has_table("Adobe_AdditionalMetadata")? {
        return Ok(0);
    }
    row! {
        struct Packet {
            id: PhotoId,
            xmp: TextOrBlob,
            captured: String,
        }
    }
    let rows: Vec<Packet> = lr.read_sqlite(
        sqlite_sql!(concat!(
            // Only photos that are still that Lightroom image: a photo
            // added since may have taken a removed copy's id.
            "SELECT m.image, m.xmp, p.captured FROM lr.Adobe_AdditionalMetadata m
             JOIN photos p ON p.id = m.image
             JOIN lr.Adobe_images i ON i.id_local = m.image
             JOIN lr.AgLibraryFile f ON f.id_local = i.rootFile
             JOIN lr.AgLibraryFolder d ON d.id_local = f.folder
             JOIN lr.AgLibraryRootFolder r ON r.id_local = d.rootFolder
             WHERE p.original_path = r.absolutePath || d.pathFromRoot || ",
            super::lightroom::lightroom_filename!()
        )),
        &[],
    )?;
    let mut read = 0;
    for Packet { id, xmp, captured } in rows {
        // Lightroom compresses it as it does history. Invalid text is left out
        // rather than imported mangled.
        let xmp = xmp
            .0
            .and_then(|t| super::lightroom::history::decode_text(&t, MAX_SIDECAR_BYTES))
            .unwrap_or_default();
        // A packet that can't be read is left out, as Lightroom's own data.
        let Ok(found) = descriptive::read(&xmp) else {
            continue;
        };
        // Lightroom's own table says when the photo was taken. The XMP can add
        // subseconds and an offset to that, but not give another time.
        // Without a date in the XMP, that time may only be when the file was
        // last modified, so it sorts the photo but is not kept as the photo's
        // own: an export would write it as DateTimeOriginal.
        let second = match captured.len() {
            16 => format!("{captured}:00"),
            _ => captured.get(..19).unwrap_or(&captured).to_string(),
        };
        let subsec = captured
            .split_once('.')
            .map(|(_, s)| s.to_string())
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
        let capture = found.capture.and_then(|c| {
            if second.is_empty() || c.captured == second {
                let subsec = c.subsec.or(subsec);
                return Some(Capture { subsec, ..c });
            }
            // Kept as the photo's own, or an export would leave the file's.
            crate::exif::lightroom_time(&second, subsec.as_deref())?;
            Some(Capture {
                captured: second,
                subsec,
                offset: None,
            })
        });
        // Keywords, ratings, labels and flags come from Lightroom's own tables,
        // which its XMP only mirrors; its face regions are not brought, as the
        // faces Lightroom keeps are in tables of its own that no import reads.
        let descriptive_only = Read {
            keywords: None,
            rating: None,
            label: None,
            flag: None,
            faces: None,
            orientation: None,
            capture,
            ..found
        };
        apply_descriptive(lr.write(), id, &descriptive_only, Merge::FillEmpty, true)?;
        read += 1;
    }
    Ok(read)
}

/// The captions and copyrights Lightroom keeps in a table of its own (attached
/// as `lr`), for the photos whose XMP gave none: Lightroom doesn't always write
/// them into the XMP it keeps, such as those it read from a JPEG's IPTC.
pub(super) fn copy_lightroom_captions(lr: &mut LightroomWrite<'_>) -> Result<()> {
    if !lr.has_table("AgLibraryIPTC")? || !lr.has_column("AgLibraryIPTC", "image")? {
        return Ok(());
    }
    /// Far above any caption: a larger value is a damaged catalog's, left out.
    const MAX_BYTES: i64 = 1 << 20;
    row! {
        struct Text {
            rowid: i64,
            id: PhotoId,
            text: TextOrBlob,
        }
    }
    let caption = sqlite_sql!(
        "SELECT i.rowid, i.image, i.caption FROM lr.AgLibraryIPTC i
         WHERE i.rowid >= ? AND octet_length(i.caption) <= ? AND trim(i.caption) <> ''
           AND EXISTS (SELECT 1 FROM photos WHERE id = i.image)
         ORDER BY i.rowid LIMIT 16"
    );
    let copyright = sqlite_sql!(
        "SELECT i.rowid, i.image, i.copyright FROM lr.AgLibraryIPTC i
         WHERE i.rowid >= ? AND octet_length(i.copyright) <= ? AND trim(i.copyright) <> ''
           AND EXISTS (SELECT 1 FROM photos WHERE id = i.image)
         ORDER BY i.rowid LIMIT 16"
    );
    for (column, query) in [("caption", caption), ("copyright", copyright)] {
        if !lr.has_column("AgLibraryIPTC", column)? {
            continue;
        }
        let mut next = Some(i64::MIN);
        while let Some(first) = next {
            let rows: Vec<Text> = lr.read_sqlite(query, &[&first, &MAX_BYTES])?;
            next = rows.last().and_then(|row| row.rowid.checked_add(1));
            for Text { id, text, .. } in rows {
                let value = text
                    .0
                    .and_then(|t| String::from_utf8(t).ok())
                    .filter(|t| !t.trim().is_empty())
                    .map(|t| Value::Set(LangAlt::new(&t)));
                let mut read = Read::default();
                match column {
                    "caption" => read.caption = value,
                    _ => read.copyright = value,
                }
                apply_descriptive(lr.write(), id, &read, Merge::FillEmpty, false)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "sidecar_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sidecar_write_tests.rs"]
mod write_tests;

/// Catalog `meta` key for automatic XMP sidecar writing (`"1"` or `"0"`).
pub(super) const SIDECAR_AUTO_WRITE: &str = "sidecar_auto_write";
/// Catalog `meta` key for including Camera Raw Develop settings (`crs:*`) in
/// XMP sidecars (`"1"` or `"0"`, opt-in).
pub(super) const SIDECAR_WRITE_DEVELOP: &str = "sidecar_write_develop";
/// Catalog `meta` key for new sidecar naming (`"full"` or `"stem"`).
const SIDECAR_NAMING: &str = "sidecar_naming";
/// `catalog_counters` key for monotonic, never-reused `sidecar_pending.seq`.
const SIDECAR_SEQ_COUNTER: &str = "sidecar_seq";

/// How newly created XMP sidecars are named beside RAW files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidecarNaming {
    /// `IMG_1234.ARW.xmp` (digiKam and darktable default).
    #[default]
    FullExtension,
    /// `IMG_1234.xmp` for RAWs when no other file in the folder shares that
    /// stem sidecar (Lightroom convention); non-RAWs always use `<file>.xmp`.
    StemForRaw,
}

impl SidecarNaming {
    fn as_meta(self) -> &'static str {
        match self {
            Self::FullExtension => "full",
            Self::StemForRaw => "stem",
        }
    }

    fn from_meta(value: Option<&str>) -> Self {
        match value {
            Some("stem") => Self::StemForRaw,
            _ => Self::FullExtension,
        }
    }
}

/// Per-catalog XMP sidecar writing preferences stored in `meta`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SidecarSettings {
    pub auto_write: bool,
    /// Opt-in: include Camera Raw Develop settings (`crs:*`, `rawmakase:*`,
    /// `tiff:Orientation`) in automatic and manual sidecar writes.
    pub write_develop: bool,
    pub naming: SidecarNaming,
}

/// Resolved destination path for writing a photo's XMP sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteTarget {
    /// Sidecar file path to create or update in place.
    pub path: PathBuf,
    /// When a RAW shares a stem sidecar (`IMG_1.xmp`) with another RAW in the
    /// same folder, `path` falls back to `<file>.xmp` and `seed_from` points to
    /// the shared stem sidecar so foreign tags carry over instead of being
    /// shadowed by a blank file.
    pub seed_from: Option<PathBuf>,
}

/// Outcome of writing one photo's XMP sidecar to disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Written(PathBuf),
    Unchanged(PathBuf),
    Offline(PathBuf),
    Missing(PathBuf),
}

/// Guard holding the catalog's operation lock for one XMP sidecar write.
#[must_use]
pub struct SidecarGuard {
    _lock: Option<super::file_ops::OperationLock>,
}

/// Result of preparing a catalog for one XMP sidecar write.
pub enum SidecarAcquire {
    /// Ready to snapshot, write one sidecar, and CAS-complete while holding the guard.
    Acquired(SidecarGuard),
    /// Another process or in-process file operation holds the operation lock.
    Busy,
    /// Unfinished file operations exist; defer sidecar writes until recovery finishes.
    Unresolved,
}

fn full_xmp_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(SUFFIX);
    PathBuf::from(name)
}

fn stem_xmp_path(file: &Path) -> PathBuf {
    let mut name = file.with_extension("").into_os_string();
    name.push(SUFFIX);
    PathBuf::from(name)
}

/// Resolves the actual on-disk filename casing of an existing regular file
/// without changing its parent path or scanning its directory. On case-insensitive
/// filesystems (Windows NTFS, default macOS APFS), `existing()` probes `.xmp`
/// before `.XMP` and `Path::is_file` matches either; reading the canonical
/// filename preserves an existing uppercase `.XMP` spelling in place.
fn preserve_on_disk_name(parent: &Path, path: PathBuf) -> PathBuf {
    let Some(found_name) = path.file_name() else {
        return path;
    };
    if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
        return path;
    }
    if let Ok(canon) = std::fs::canonicalize(&path)
        && let Some(disk_name) = canon.file_name()
        && caseless(disk_name) == caseless(found_name)
    {
        return parent.join(disk_name);
    }
    path
}

/// Resolves which sidecar path `file` should write to, honoring any existing
/// unshared sidecar (preserving its `.xmp`/`.XMP` casing) and avoiding shared
/// stem collisions between multiple RAWs in the same folder.
pub fn write_target(file: &Path, naming: SidecarNaming) -> WriteTarget {
    let parent = crate::storage::parent_dir(file);
    let stem_path = stem_xmp_path(file);
    let full_path = full_xmp_path(file);
    let stem_key = stem_path.file_name().map(caseless);
    let full_key = full_path.file_name().map(caseless);
    let self_name = file.file_name();

    let is_raw = crate::storage::is_raw(file);
    // Only scan the directory when a shared `<stem>.xmp` collision is possible
    // (an existing stem sidecar, or creating a new sidecar under `StemForRaw`).
    let is_stem_shared = || -> bool {
        if !is_raw {
            return false;
        }
        let Some(stem_key) = stem_key.as_ref() else {
            return true;
        };
        let Ok(entries) = std::fs::read_dir(parent) else {
            // If the folder cannot be listed, err toward the unshared full name.
            return true;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if self_name.is_some_and(|own| own == name) {
                continue;
            }
            // Only another RAW file reads `<stem>.xmp`.
            if !crate::storage::is_raw(Path::new(&name)) {
                continue;
            }
            if sidecar_names_caseless(Path::new(&name))
                .iter()
                .any(|candidate| candidate == stem_key)
            {
                return true;
            }
        }
        false
    };

    if let Some(found) = sidecars(file).into_iter().next() {
        let found = preserve_on_disk_name(parent, found);
        let is_full = found
            .file_name()
            .zip(full_key)
            .is_some_and(|(name, key)| caseless(name) == key);
        if is_full || !is_stem_shared() {
            return WriteTarget {
                path: found,
                seed_from: None,
            };
        }
        return WriteTarget {
            path: full_path,
            seed_from: Some(found),
        };
    }

    if naming == SidecarNaming::StemForRaw && is_raw && !is_stem_shared() {
        WriteTarget {
            path: stem_path,
            seed_from: None,
        }
    } else {
        WriteTarget {
            path: full_path,
            seed_from: None,
        }
    }
}

fn read_sidecar_text(path: &Path) -> Result<String> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("could not read {}", path.display()))?
        .len();
    ensure!(size <= MAX_SIDECAR_BYTES as u64, "too large for a sidecar");
    let bytes =
        std::fs::read(path).with_context(|| format!("could not read {}", path.display()))?;
    ensure!(bytes.len() <= MAX_SIDECAR_BYTES, "too large for a sidecar");
    decode(&bytes)
}

/// Strips a leading `<?xml ...?>` declaration from decoded UTF-8 seed XML so
/// writing UTF-8 bytes never keeps a stale `encoding="UTF-16"` header.
fn strip_xml_decl(xml: &str) -> &str {
    let trimmed = xml.trim_start_matches('\u{feff}').trim_start();
    if let Some(rest) = trimmed.strip_prefix("<?xml")
        && let Some(end) = rest.find("?>")
    {
        return rest[end + 2..].trim_start_matches(['\r', '\n']);
    }
    xml
}

struct StagedCleanup(Option<PathBuf>);
impl Drop for StagedCleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

static STAGE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates a unique `rawmakase-<rand>.partial` staging file in `dir` with
/// `O_CREAT | O_EXCL` so new sidecars inherit the process umask (typically
/// `0o644` on Unix) rather than `tempfile`'s forced `0o600`.
fn create_staging_file(dir: &Path) -> std::io::Result<(std::fs::File, PathBuf)> {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.write_u64(STAGE_COUNTER.fetch_add(1, Ordering::Relaxed));
    let seed = hasher.finish();
    for attempt in 0u64..64 {
        let token = seed.wrapping_add(attempt.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let path = dir.join(format!("rawmakase-{token:016x}.partial"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a unique sidecar staging file",
    ))
}

fn existing_sidecar_text(photo_path: &Path, naming: SidecarNaming) -> Option<String> {
    let target = write_target(photo_path, naming);
    let source = if target.path.is_file() {
        &target.path
    } else if let Some(seed) = &target.seed_from {
        seed
    } else {
        return None;
    };
    read_sidecar_text(source).ok()
}

/// Whether `photo_path`'s resolved sidecar (or shared seed sidecar) already
/// exists and contains unapplied `crs:*` develop settings.
pub fn existing_has_develop(photo_path: &Path, naming: SidecarNaming) -> bool {
    let Some(xml) = existing_sidecar_text(photo_path, naming) else {
        return false;
    };
    matches!(
        crate::xmp::extract_develop_xmp(&xml),
        Ok(crate::xmp::DevelopXmp::Present(_))
    )
}

/// Whether `photo_path`'s resolved sidecar (or shared seed sidecar) contains
/// active Camera Raw develop settings that were written externally (not by
/// RAWmakase's sidecar writer) or still match `lr_text` untouched.
pub fn existing_has_external_develop(
    photo_path: &Path,
    naming: SidecarNaming,
    lr_text: Option<&str>,
) -> bool {
    let Some(xml) = existing_sidecar_text(photo_path, naming) else {
        return false;
    };
    crate::xmp::sidecar::is_external_develop(&xml, lr_text)
}

/// Writes or merges `data` into `photo_path`'s XMP sidecar atomically.
/// Never modifies the photo file itself; never creates an orphan sidecar when
/// the photo file is missing or its volume is offline.
pub fn write_file(
    photo_path: &Path,
    volume_online: bool,
    naming: SidecarNaming,
    data: &SidecarMetadata,
    fields: SidecarFields,
) -> Result<WriteOutcome> {
    if !photo_path.is_file() {
        return Ok(if volume_online {
            WriteOutcome::Missing(photo_path.to_path_buf())
        } else {
            WriteOutcome::Offline(photo_path.to_path_buf())
        });
    }

    let target = write_target(photo_path, naming);
    let replacing = std::fs::symlink_metadata(&target.path).is_ok();

    let content = if replacing {
        let existing_xml = read_sidecar_text(&target.path)?;
        match crate::xmp::sidecar::merge(&existing_xml, data, fields)? {
            MergeOutcome::Written(xml) => xml,
            MergeOutcome::Unchanged => return Ok(WriteOutcome::Unchanged(target.path)),
        }
    } else if let Some(seed) = &target.seed_from {
        // Creating `<file>.xmp` from a shared stem sidecar: validate and merge
        // `seed` so foreign tags carry over; refuse on unreadable/malformed seed.
        let seed_xml = read_sidecar_text(seed)?;
        let seed_fields = if fields.contains(SidecarFields::DEVELOP) {
            let mut f = SidecarFields::ALL_WITH_DEVELOP;
            if fields.contains(SidecarFields::REVERT_DEVELOP) {
                f |= SidecarFields::REVERT_DEVELOP;
            }
            f
        } else {
            SidecarFields::ALL
        };
        match crate::xmp::sidecar::merge(&seed_xml, data, seed_fields)? {
            MergeOutcome::Written(xml) => xml,
            MergeOutcome::Unchanged => strip_xml_decl(&seed_xml).to_string(),
        }
    } else {
        crate::xmp::sidecar::write_new(data)
    };

    let parent = crate::storage::parent_dir(&target.path);
    let existing_perms = if replacing {
        std::fs::metadata(&target.path)
            .ok()
            .map(|m| m.permissions())
    } else {
        None
    };

    let (mut file, staged_path) = create_staging_file(parent)
        .with_context(|| format!("could not stage sidecar in {}", parent.display()))?;
    let mut cleanup = StagedCleanup(Some(staged_path.clone()));

    file.write_all(content.as_bytes())
        .with_context(|| format!("could not write {}", staged_path.display()))?;
    if let Some(perms) = existing_perms {
        let _ = file.set_permissions(perms);
    }
    if replacing {
        // Best-effort: volumes without xattrs (FAT/exFAT/tmpfs) still succeed.
        let _ = crate::fsops::copy_extras(&target.path, &staged_path, Some(&file));
    }
    crate::storage::sync_file(&file)
        .with_context(|| format!("could not sync {}", staged_path.display()))?;
    drop(file);

    std::fs::rename(&staged_path, &target.path)
        .with_context(|| format!("could not replace sidecar {}", target.path.display()))?;
    cleanup.0 = None;
    let _ = crate::storage::sync_dir(parent);

    Ok(WriteOutcome::Written(target.path))
}

/// Enqueues master photos in `ids` into `sidecar_pending` with `fields` inside
/// an active write transaction, only when `sidecar_auto_write` is enabled.
pub(super) fn enqueue_if_auto(
    w: &mut Write<'_>,
    ids: &[PhotoId],
    fields: SidecarFields,
) -> Result<()> {
    if ids.is_empty() || fields.is_empty() {
        return Ok(());
    }
    let enabled: Option<String> = w.read_optional(
        sql!("SELECT value FROM meta WHERE key=?"),
        &[&SIDECAR_AUTO_WRITE],
    )?;
    if enabled.as_deref() != Some("1") {
        return Ok(());
    }

    // Filter to unique master photos (`master_id IS NULL`).
    let mut masters = Vec::new();
    let mut seen = HashSet::new();
    for &id in ids {
        if !seen.insert(id) {
            continue;
        }
        let is_master: Option<Option<PhotoId>> =
            w.read_optional(sql!("SELECT master_id FROM photos WHERE id=?"), &[&id])?;
        if matches!(is_master, Some(None)) {
            masters.push(id);
        }
    }
    if masters.is_empty() {
        return Ok(());
    }

    let last: Option<i64> = w.read_optional(
        sql!("SELECT value FROM catalog_counters WHERE name=?"),
        &[&SIDECAR_SEQ_COUNTER],
    )?;
    let mut seq = last.unwrap_or(0);
    let mask = i64::from(fields.bits());
    for id in masters {
        seq += 1;
        w.execute(
            sql!(
                "INSERT INTO sidecar_pending(photo, seq, fields) VALUES (?, ?, ?)
                 ON CONFLICT(photo) DO UPDATE SET
                     seq = excluded.seq,
                     fields = sidecar_pending.fields | excluded.fields"
            ),
            &[&id, &seq, &mask],
        )?;
    }
    w.execute(
        sql!(
            "INSERT INTO catalog_counters(name, value) VALUES (?, ?)
             ON CONFLICT(name) DO UPDATE SET value = excluded.value"
        ),
        &[&SIDECAR_SEQ_COUNTER, &seq],
    )?;
    Ok(())
}

/// Enqueues master photos in `ids` for Develop sidecar writing inside an active
/// write transaction, only when both `sidecar_auto_write` and
/// `sidecar_write_develop` are enabled.
pub(super) fn enqueue_develop_if_auto(
    w: &mut Write<'_>,
    ids: &[PhotoId],
    cleared: bool,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let write_dev: Option<String> = w.read_optional(
        sql!("SELECT value FROM meta WHERE key=?"),
        &[&SIDECAR_WRITE_DEVELOP],
    )?;
    if write_dev.as_deref() != Some("1") {
        return Ok(());
    }
    let fields = if cleared {
        SidecarFields::DEVELOP | SidecarFields::REVERT_DEVELOP
    } else {
        SidecarFields::DEVELOP
    };
    enqueue_if_auto(w, ids, fields)
}

/// Resolves one folder's path on `computer` inside `db`.
fn folder_path(db: &impl Reads, folder: FolderId, computer: &str) -> Result<PathBuf> {
    row! {
        struct FolderRow {
            root: RootId,
            original: String,
            relative: String,
            logical: Option<String>,
        }
    }
    row! {
        struct LocRow {
            relative: String,
            path: String,
        }
    }
    let Some(f): Option<FolderRow> = db.read_optional(
        sql!(
            "SELECT f.root, r.original_path, f.relative_path, p.path
             FROM folders f JOIN roots r ON r.id = f.root
             LEFT JOIN folder_paths p ON p.folder = f.id
             WHERE f.id = ?"
        ),
        &[&folder],
    )?
    else {
        return Ok(PathBuf::new());
    };
    let locs: Vec<LocRow> = db.read(
        sql!(
            "SELECT relative_path, path FROM folder_locations
             WHERE root = ? AND computer = ? ORDER BY relative_path"
        ),
        &[&f.root, &computer],
    )?;
    let own: Vec<(String, PathBuf)> = locs
        .into_iter()
        .map(|l| (l.relative, PathBuf::from(l.path)))
        .collect();
    let relative = f
        .logical
        .unwrap_or_else(|| super::locations::logical_from_legacy(&f.original, &f.relative));
    Ok(
        super::locations::resolve_in(&f.original, &own, &relative, cfg!(windows))
            .unwrap_or_default(),
    )
}

/// Consistent catalog snapshot for writing a master photo's XMP sidecar.
#[derive(Clone, Debug, PartialEq)]
pub struct SidecarSnapshot {
    /// Resolved path to the master photo file on this computer.
    pub path: PathBuf,
    /// Pending queue entry `(seq, fields)` captured in the same snapshot, if any.
    pub pending: Option<(i64, SidecarFields)>,
    /// Full catalog metadata to write or merge into the sidecar.
    pub data: SidecarMetadata,
    /// Stored edit record captured in the same snapshot for Develop sidecar resolution.
    pub edit: crate::edits::EditRecord,
    /// Per-catalog `write_develop` setting captured in the same snapshot transaction.
    pub write_develop: bool,
}

impl Catalog {
    /// Per-catalog XMP sidecar writing settings.
    pub fn sidecar_settings(&self) -> Result<SidecarSettings> {
        let auto_write = self.meta(SIDECAR_AUTO_WRITE)?.as_deref() == Some("1");
        let write_develop = self.meta(SIDECAR_WRITE_DEVELOP)?.as_deref() == Some("1");
        let naming = SidecarNaming::from_meta(self.meta(SIDECAR_NAMING)?.as_deref());
        Ok(SidecarSettings {
            auto_write,
            write_develop,
            naming,
        })
    }

    /// Updates per-catalog XMP sidecar writing settings. Turning `auto_write`
    /// from `true` to `false` clears any queued `sidecar_pending` rows in the
    /// same transaction so re-enabling it later never writes stale edits;
    /// turning `write_develop` off clears queued `DEVELOP` bits the same way.
    pub fn set_sidecar_settings(&mut self, settings: SidecarSettings) -> Result<()> {
        self.db.write(|w| {
            let was_auto: Option<String> = w.read_optional(
                sql!("SELECT value FROM meta WHERE key=?"),
                &[&SIDECAR_AUTO_WRITE],
            )?;
            let was_dev: Option<String> = w.read_optional(
                sql!("SELECT value FROM meta WHERE key=?"),
                &[&SIDECAR_WRITE_DEVELOP],
            )?;
            if was_auto.as_deref() == Some("1") && !settings.auto_write {
                w.execute(sql!("DELETE FROM sidecar_pending"), &[])?;
            } else if was_dev.as_deref() == Some("1") && !settings.write_develop {
                let keep_mask = i64::from(
                    !(SidecarFields::DEVELOP.bits() | SidecarFields::REVERT_DEVELOP.bits()),
                );
                w.execute(
                    sql!("UPDATE sidecar_pending SET fields = fields & ?"),
                    &[&keep_mask],
                )?;
                w.execute(sql!("DELETE FROM sidecar_pending WHERE fields = 0"), &[])?;
            }
            super::set_meta(
                w,
                SIDECAR_AUTO_WRITE,
                if settings.auto_write { "1" } else { "0" },
            )?;
            super::set_meta(
                w,
                SIDECAR_WRITE_DEVELOP,
                if settings.write_develop { "1" } else { "0" },
            )?;
            super::set_meta(w, SIDECAR_NAMING, settings.naming.as_meta())?;
            Ok(())
        })
    }

    /// Lists pending automatic sidecar writes `(photo, seq)` for candidate
    /// selection only. Callers must read `(seq, fields)` atomically from
    /// [`Self::sidecar_snapshot`] for both writing and CAS completion.
    pub fn pending_sidecars(&self) -> Result<Vec<(PhotoId, i64)>> {
        row! {
            struct PendingRow {
                photo: PhotoId,
                seq: i64,
            }
        }
        let rows: Vec<PendingRow> = self.db.read(
            sql!("SELECT photo, seq FROM sidecar_pending ORDER BY seq, photo"),
            &[],
        )?;
        Ok(rows.into_iter().map(|r| (r.photo, r.seq)).collect())
    }

    /// Number of master photos queued in `sidecar_pending`.
    pub fn pending_sidecar_count(&self) -> Result<usize> {
        let count: i64 = self
            .db
            .read_one(sql!("SELECT count(*) FROM sidecar_pending"), &[])?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Acquires the operation lock and verifies no unfinished file operations
    /// exist before writing one sidecar.
    pub fn acquire_sidecar_write(&self) -> Result<SidecarAcquire> {
        match super::file_ops::try_acquire_for_sidecar(self) {
            Ok(lock) => {
                if super::file_ops::any_unresolved(&self.db)? {
                    return Ok(SidecarAcquire::Unresolved);
                }
                Ok(SidecarAcquire::Acquired(SidecarGuard { _lock: Some(lock) }))
            }
            Err(super::file_ops::FileOpError::Busy) => Ok(SidecarAcquire::Busy),
            Err(super::file_ops::FileOpError::Unsupported(_)) => {
                if super::file_ops::any_unresolved(&self.db)? {
                    return Ok(SidecarAcquire::Unresolved);
                }
                Ok(SidecarAcquire::Acquired(SidecarGuard { _lock: None }))
            }
            Err(e) => Err(anyhow::anyhow!("{e}")),
        }
    }

    /// Reads master photo `id`'s path, pending `(seq, fields)` (if any), and
    /// full [`SidecarMetadata`] in one consistent snapshot. Returns `None` for
    /// virtual copies or photos no longer in the catalog.
    pub fn sidecar_snapshot(
        &self,
        id: PhotoId,
        creator_tool: &str,
        now: &str,
    ) -> Result<Option<SidecarSnapshot>> {
        row! {
            struct PhotoRow {
                folder: FolderId,
                filename: String,
                rating: i32,
                flag: i32,
                label: String,
                master: Option<PhotoId>,
            }
        }
        row! {
            struct PendingRow {
                seq: i64,
                fields: i64,
            }
        }
        let computer = self.opener.computer.id.clone();
        self.db.snapshot(|s| {
            let Some(photo): Option<PhotoRow> = s.read_optional(
                sql!(
                    "SELECT folder, filename, rating, flag, label, master_id FROM photos WHERE id=?"
                ),
                &[&id],
            )?
            else {
                return Ok(None);
            };
            if photo.master.is_some() {
                return Ok(None);
            }
            let dir = folder_path(s, photo.folder, &computer)?;
            let path = if dir.as_os_str().is_empty() {
                PathBuf::new()
            } else {
                dir.join(&photo.filename)
            };
            let pending: Option<(i64, SidecarFields)> = s
                .read_optional::<PendingRow>(
                    sql!("SELECT seq, fields FROM sidecar_pending WHERE photo=?"),
                    &[&id],
                )?
                .map(|r| (r.seq, SidecarFields::from_bits_truncate(r.fields as u32)));
            let descriptive = super::descriptive::read(s, id)?;
            let keywords: Vec<KeywordPath> = super::descriptive::keywords(s, id)?
                .into_iter()
                .map(|k| KeywordPath {
                    path: k.path,
                    exported: k.exported,
                })
                .collect();
            let edit = super::edit_records::edit_record(s, id, &self.assets)?;
            let write_develop = s
                .read_optional::<String>(
                    sql!("SELECT value FROM meta WHERE key=?"),
                    &[&SIDECAR_WRITE_DEVELOP],
                )?
                .as_deref()
                == Some("1");
            let data = SidecarMetadata {
                creator_tool: creator_tool.to_string(),
                now: now.to_string(),
                rating: photo.rating,
                flag: photo.flag,
                label: photo.label,
                keywords,
                descriptive,
                develop: None,
            };
            Ok(Some(SidecarSnapshot {
                path,
                pending,
                data,
                edit,
                write_develop,
            }))
        })
    }

    /// Compare-and-swap completion of a pending sidecar write: deletes the
    /// `sidecar_pending` row only if its `seq` still matches the snapshot's
    /// `seq`, returning whether a row was removed.
    pub fn complete_sidecar_write(&mut self, id: PhotoId, seq: i64) -> Result<bool> {
        self.db.write(|w| {
            Ok(w.execute(
                sql!("DELETE FROM sidecar_pending WHERE photo=? AND seq=?"),
                &[&id, &seq],
            )? > 0)
        })
    }
}
