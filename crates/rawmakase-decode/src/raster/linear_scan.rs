//! Scans whose samples are linear light though no profile says so: SilverFast's HDR
//! and HDRi scans (`Software` SilverFast, `LSI/` XMP `HDRScan="Yes"`, `Gamma="1"`),
//! raw scanner RGB in 16 bits with no ICC profile, which would otherwise be read as
//! sRGB. Their primaries are taken to be sRGB's, as an untagged file's are: the
//! scanner's own are unknown.
//!
//! Only the file's top-level facts count. SilverFast also embeds a snapshot of its
//! scan settings (`OriginalScanFrame`), which contradicts the file it is in (8 bits,
//! no HDR and an output gamma of 2.2 inside 16-bit HDR scans), so it is never read.
use std::path::Path;

/// SilverFast's XMP namespace.
const LSI: &str = "LSI/";
/// The most XMP read, in bytes: SilverFast's packet, settings snapshot included, is
/// about 150 KB. A larger tag is refused by its size, before it is read.
const XMP_LIMIT: u64 = 1 << 20;
/// The longest `Software` read, in bytes: SilverFast's is about 40.
const SOFTWARE_LIMIT: u64 = 1024;

/// Whether the TIFF at `path` is a scan SilverFast wrote and declares linear: its
/// `Software` names SilverFast and its XMP's `LSI/` facts say an HDR scan at gamma 1
/// (and its maker notes, when they give a gamma, 1 too). A file that isn't a TIFF,
/// whose tags don't read or are larger than SilverFast writes, or that has an ICC
/// profile tag at all (even one whose bytes don't read: the file says the profile
/// describes its samples) isn't one. Its depth and colour are the caller's to check.
pub(super) fn declared(path: &Path) -> bool {
    let Some((software, xmp)) = tags(path) else {
        return false;
    };
    software.trim_start().starts_with("SilverFast") && declares_linear(&xmp)
}

/// The first page's `Software` and XMP of the TIFF at `path`, each only when its
/// size, read from its entry, is within its limit; `None` too for a page with an ICC
/// profile tag.
fn tags(path: &Path) -> Option<(String, Vec<u8>)> {
    use std::io::Read;
    use tiff::tags::Tag;
    let mut file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).ok()?;
    if ![*b"II*\0", *b"MM\0*", *b"II+\0", *b"MM\0+"].contains(&magic) {
        return None;
    }
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut tiff = tiff::decoder::Decoder::new(file).ok()?;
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

/// Whether the XMP `packet` declares an HDR scan's linear samples: its image's
/// `LSI/` properties `HDRScan` is `Yes` and `Gamma` is 1, and `GammaMakernotes`, if
/// given, is 1 too. A property given twice must say the same each time; a packet
/// that isn't XML declares nothing. Only the image's own properties are read: those
/// of each `rdf:Description` of the packet's `rdf:RDF`, as attributes or as elements
/// of plain text. That `rdf:RDF` is the packet's root or the root `x:xmpmeta`
/// wrapper's child; one nested anywhere else (inside a property) is not the image's.
fn declares_linear(packet: &[u8]) -> bool {
    const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    let Ok(text) = std::str::from_utf8(packet) else {
        return false;
    };
    let Ok(doc) = roxmltree::Document::parse(text.trim_end_matches('\0')) else {
        return false;
    };
    const META: &str = "adobe:ns:meta/";
    let root = doc.root_element();
    let rdf = match root.has_tag_name((RDF, "RDF")) {
        true => Some(root),
        // Early XMP wrote `x:xapmeta`.
        false if root.has_tag_name((META, "xmpmeta")) || root.has_tag_name((META, "xapmeta")) => {
            root.children().find(|n| n.has_tag_name((RDF, "RDF")))
        }
        false => None,
    };
    let Some(rdf) = rdf else {
        return false;
    };
    let mut facts = Facts::default();
    for description in rdf
        .children()
        .filter(|n| n.has_tag_name((RDF, "Description")))
    {
        for a in description.attributes() {
            if a.namespace() == Some(LSI) {
                facts.give(a.name(), a.value());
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
            facts.give(name.name(), &value);
        }
    }
    facts.linear()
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
