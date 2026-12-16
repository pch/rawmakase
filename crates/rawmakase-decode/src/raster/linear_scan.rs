//! Scans whose samples are linear light though no profile says so: SilverFast's HDR
//! and HDRi scans (`Software` SilverFast, `LSI/` XMP `HDRScan="Yes"`, `Gamma="1"`),
//! raw scanner RGB in 16 bits with no ICC profile, which would otherwise be read as
//! sRGB. Their primaries are taken to be sRGB's, as an untagged file's are: the
//! scanner's own are unknown.
//!
//! Only the file's top-level facts count. SilverFast also embeds a snapshot of its
//! scan settings (`OriginalScanFrame`), which contradicts the file it is in (8 bits,
//! no HDR and an output gamma of 2.2 inside 16-bit HDR scans), so it is never read.
use std::fs::File;
use std::path::Path;

/// `file` again from its start, for the next reader of it. The handle is the same
/// open file, with one position: its readers take turns, each from the start. A
/// file read this way stays the one that was opened, whatever is done to its path
/// meanwhile.
pub(crate) fn again(file: &File) -> Option<File> {
    use std::io::Seek;
    let mut file = file.try_clone().ok()?;
    file.rewind().ok()?;
    Some(file)
}

/// SilverFast's XMP namespace.
const LSI: &str = "LSI/";
/// The most XMP read, in bytes: SilverFast's packet, settings snapshot included, is
/// about 150 KB. A larger tag is refused by its size, before it is read.
const XMP_LIMIT: u64 = 1 << 20;
/// The longest `Software` read, in bytes: SilverFast's is about 40.
const SOFTWARE_LIMIT: u64 = 1024;

/// What the first page of a SilverFast TIFF/DNG without an ICC profile declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScanFacts {
    pub(crate) software: String,
    pub(crate) linear: bool,
    pub(crate) negative: Option<bool>,
}

/// Top-level SilverFast facts of `file` when its `Software` names SilverFast and
/// it carries no ICC profile tag; `None` otherwise.
pub(crate) fn scan_facts(file: &File) -> Option<ScanFacts> {
    let (software, xmp) = tags(file)?;
    if !software.trim_start().starts_with("SilverFast") {
        return None;
    }
    let negative = lsi_attribute(&xmp, "Negative").and_then(|v| match v.as_str() {
        "Yes" => Some(true),
        "No" => Some(false),
        _ => None,
    });
    Some(ScanFacts {
        software,
        linear: declares_linear(&xmp),
        negative,
    })
}

/// Whether the TIFF at `path` is a scan SilverFast wrote and declares linear: its
/// `Software` names SilverFast and its XMP's `LSI/` facts say an HDR scan at gamma 1
/// (and its maker notes, when they give a gamma, 1 too). A file that isn't a TIFF,
/// whose tags don't read or are larger than SilverFast writes, or that has an ICC
/// profile tag at all (even one whose bytes don't read: the file says the profile
/// describes its samples) isn't one. Its depth and colour are the caller's to check.
pub(super) fn declared(path: &Path) -> bool {
    File::open(path)
        .ok()
        .and_then(|file| scan_facts(&file))
        .is_some_and(|f| f.linear)
}

/// The first page's `Software` and XMP of the TIFF in `file`, each only when its
/// size, read from its entry, is within its limit; `None` too for a page with an ICC
/// profile tag.
fn tags(file: &File) -> Option<(String, Vec<u8>)> {
    use std::io::Read;
    use tiff::tags::Tag;
    let mut magic = [0u8; 4];
    again(file)?.read_exact(&mut magic).ok()?;
    if ![*b"II*\0", *b"MM\0*", *b"II+\0", *b"MM\0+"].contains(&magic) {
        return None;
    }
    // Read from the entry table itself: `tiff` drops an entry of a field type it
    // doesn't know from the directory it reads, so a malformed profile tag would
    // pass unseen.
    if lists_tag(file, Tag::IccProfile.to_u16()) != Some(false) {
        return None;
    }
    let reader = std::io::BufReader::new(again(file)?);
    // `tiff` opens the first page as an image and refuses one it can't decode: a
    // DNG whose IFD0 is the LinearRaw image itself, a photometric interpretation
    // it has no name for. Its two tags are then read from the entry table.
    let Ok(mut tiff) = tiff::decoder::Decoder::new(reader) else {
        return tags_from_entries(file);
    };
    let mut page = tiff.image_ifd();
    if page.find_entry(Tag::IccProfile).is_some() {
        return None;
    }
    // Sizes from the entries, before the values are read: `tiff` 0.11 bounds a value
    // only by its decoding buffer, 256 MiB by default, and takes bytes into a
    // `Value` each. `Software` is ASCII and XMP bytes (BYTE or UNDEFINED), a byte a
    // count.
    use tiff::tags::Type;
    let within = |tag: Tag, types: &[Type], limit: u64| {
        page.find_entry(tag)
            .is_some_and(|e| types.contains(&e.field_type()) && e.count() <= limit)
    };
    if !within(Tag::Software, &[Type::ASCII], SOFTWARE_LIMIT)
        || !within(Tag::Unknown(700), &[Type::BYTE, Type::UNDEFINED], XMP_LIMIT)
    {
        return None;
    }
    let software = page.get_tag_ascii_string(Tag::Software).ok()?;
    let xmp = page.get_tag_u8_vec(Tag::Unknown(700)).ok()?;
    Some((software, xmp))
}

/// [`tags`] read from the first directory's entry table of a classic TIFF, without
/// opening its image: the same two tags, of the same types, within the same
/// limits. The caller has refused a page with an ICC profile tag already.
fn tags_from_entries(file: &File) -> Option<(String, Vec<u8>)> {
    use rawmakase_model::tiff::{Tiff, kind};
    const SOFTWARE: u16 = 305;
    const XMP: u16 = 700;
    let mut tiff = Tiff::open(again(file)?, 0)?;
    let first = tiff.first;
    let ifd = tiff.ifd(first)?;
    let software = ifd
        .get(&SOFTWARE)
        .filter(|e| e.kind == kind::ASCII && u64::from(e.count) <= SOFTWARE_LIMIT)?;
    let xmp = ifd.get(&XMP).filter(|e| {
        matches!(e.kind, kind::BYTE | kind::UNDEFINED) && u64::from(e.count) <= XMP_LIMIT
    })?;
    let software = tiff.raw(software)?;
    let software = String::from_utf8(software).ok()?;
    let xmp = tiff.raw(xmp)?;
    Some((software.trim_end_matches('\0').to_string(), xmp))
}

/// Whether the first page's entry table of the TIFF in `file` lists `tag`, whatever
/// its field type; `None` when the table can't be read, or is longer than a page's
/// can be. Classic TIFF and BigTIFF, in either byte order.
fn lists_tag(file: &File, tag: u16) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::io::BufReader::new(again(file)?);
    let mut head = [0u8; 16];
    file.read_exact(&mut head[..8]).ok()?;
    let little = match &head[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |b: &[u8]| {
        let b = [b[0], b[1]];
        if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32_at = |b: &[u8]| {
        let b = [b[0], b[1], b[2], b[3]];
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let u64_at = |b: &[u8]| {
        let b: [u8; 8] = b[..8].try_into().unwrap_or_default();
        if little {
            u64::from_le_bytes(b)
        } else {
            u64::from_be_bytes(b)
        }
    };
    let (big, ifd) = match u16_at(&head[2..4]) {
        42 => (false, u64::from(u32_at(&head[4..8]))),
        43 => {
            file.read_exact(&mut head[8..16]).ok()?;
            (true, u64_at(&head[8..16]))
        }
        _ => return None,
    };
    file.seek(SeekFrom::Start(ifd)).ok()?;
    let count = match big {
        false => {
            let mut n = [0u8; 2];
            file.read_exact(&mut n).ok()?;
            u64::from(u16_at(&n))
        }
        true => {
            let mut n = [0u8; 8];
            file.read_exact(&mut n).ok()?;
            u64_at(&n)
        }
    };
    // A page's tags are numbered by a u16, each listed once.
    if count > u64::from(u16::MAX) {
        return None;
    }
    let size = if big { 20 } else { 12 };
    let mut entry = [0u8; 20];
    for _ in 0..count {
        file.read_exact(&mut entry[..size]).ok()?;
        if u16_at(&entry[..2]) == tag {
            return Some(true);
        }
    }
    Some(false)
}

/// The value of the image's top-level `LSI/` property `name`, trimmed; `None` when
/// absent or contradicted.
fn lsi_attribute(packet: &[u8], name: &str) -> Option<String> {
    let mut fact = Fact::Absent;
    for (n, v) in lsi_properties(packet)? {
        if n == name {
            fact.give(&v);
        }
    }
    match fact {
        Fact::Given(v) => Some(v),
        _ => None,
    }
}

/// Whether the XMP `packet` declares an HDR scan's linear samples: its image's
/// `LSI/` properties `HDRScan` is `Yes` and `Gamma` is 1, and `GammaMakernotes`, if
/// given, is 1 too. A property given twice must say the same each time; a packet
/// that isn't XML declares nothing. Only the image's own properties are read: those
/// of each `rdf:Description` of the packet's `rdf:RDF`, as attributes or as elements
/// of plain text. That `rdf:RDF` is the packet's root or the root `x:xmpmeta`
/// wrapper's child; one nested anywhere else (inside a property) is not the image's.
fn declares_linear(packet: &[u8]) -> bool {
    let Some(properties) = lsi_properties(packet) else {
        return false;
    };
    let mut facts = Facts::default();
    for (name, value) in &properties {
        facts.give(name, value);
    }
    facts.linear()
}

/// Top-level `LSI/` properties of `packet` under `rdf:RDF` (bare or child of
/// `x:xmpmeta` / `x:xapmeta`), as attributes or plain-text elements.
fn lsi_properties(packet: &[u8]) -> Option<Vec<(String, String)>> {
    const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    const META: &str = "adobe:ns:meta/";
    let text = std::str::from_utf8(packet).ok()?;
    let doc = roxmltree::Document::parse(text.trim_end_matches('\0')).ok()?;
    let root = doc.root_element();
    let rdf = match root.has_tag_name((RDF, "RDF")) {
        true => root,
        // Early XMP wrote `x:xapmeta`.
        false if root.has_tag_name((META, "xmpmeta")) || root.has_tag_name((META, "xapmeta")) => {
            root.children().find(|n| n.has_tag_name((RDF, "RDF")))?
        }
        false => return None,
    };
    let mut out = Vec::new();
    for description in rdf
        .children()
        .filter(|n| n.has_tag_name((RDF, "Description")))
    {
        for a in description.attributes() {
            if a.namespace() == Some(LSI) {
                out.push((a.name().to_owned(), a.value().to_owned()));
            }
        }
        for property in description.children().filter(|n| n.is_element()) {
            let name = property.tag_name();
            if name.namespace() != Some(LSI) {
                continue;
            }
            // A value of plain text; anything else (a structure, an array) is no
            // value these properties take.
            let plain = !property.children().any(|c| c.is_element())
                && !property.attributes().any(|a| a.namespace() == Some(RDF));
            let value: String = match plain {
                true => property
                    .children()
                    .filter_map(|c| c.is_text().then(|| c.text()).flatten())
                    .collect(),
                false => String::new(),
            };
            out.push((name.name().to_owned(), value));
        }
    }
    Some(out)
}

/// The `LSI/` properties the declaration is made of, as given.
#[derive(Default)]
struct Facts {
    hdr_scan: Fact,
    gamma: Fact,
    maker_notes_gamma: Fact,
}

/// A property's value; `Contradicted` when it was given more than once, differently.
#[derive(Default, PartialEq)]
enum Fact {
    #[default]
    Absent,
    Given(String),
    Contradicted,
}

impl Fact {
    fn give(&mut self, value: &str) {
        let value = value.trim();
        *self = match std::mem::take(self) {
            Fact::Absent => Fact::Given(value.to_owned()),
            Fact::Given(was) if was == value => Fact::Given(was),
            _ => Fact::Contradicted,
        };
    }
    /// Whether the value is the number 1.
    fn is_one(&self) -> bool {
        matches!(self, Fact::Given(v) if v.parse::<f64>().is_ok_and(|g| g == 1.))
    }
}

impl Facts {
    fn give(&mut self, name: &str, value: &str) {
        match name {
            "HDRScan" => self.hdr_scan.give(value),
            "Gamma" => self.gamma.give(value),
            "GammaMakernotes" => self.maker_notes_gamma.give(value),
            _ => {}
        }
    }
    fn linear(&self) -> bool {
        self.hdr_scan == Fact::Given("Yes".into())
            && self.gamma.is_one()
            && (self.maker_notes_gamma == Fact::Absent || self.maker_notes_gamma.is_one())
    }
}
