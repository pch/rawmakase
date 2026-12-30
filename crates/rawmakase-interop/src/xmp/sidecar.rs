//! Non-destructive, diff-aware XMP sidecar writer and XML merger.
//!
//! Creates new XMP sidecars from catalog metadata and patches existing sidecars
//! in place, rewriting only the field groups included in [`SidecarFields`] that
//! actually differ from the sidecar's current values. Foreign namespaces,
//! elements, attributes, unused namespace declarations, and comments survive
//! untouched, and no-op merges return [`MergeOutcome::Unchanged`] so callers
//! skip rewriting the file and leave its modification time intact.
use crate::metadata::{Capture, DEFAULT_LANG, Descriptive, LangAlt, Location, Value};
use crate::xml::{
    escape_attribute, escape_text,
    ns::{
        ACDSEE, CRS, DC, DIGIKAM, EXIF, LR, MEDIA_PRO, MICROSOFT_PHOTO, PHOTOSHOP, RAWMAKASE, RDF,
        TIFF, XML, XMP, XMP_DM,
    },
};
use crate::xmp::{
    descriptive,
    write::{KeywordPath, SidecarDevelop, keyword_lists},
};
use anyhow::{Result, ensure};
use roxmltree::{Node, NodeId, NodeType};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::ops::{BitOr, BitOrAssign};

/// Legacy trailing-slash variant of [`MICROSOFT_PHOTO`] accepted by Exiv2.
const MICROSOFT_PHOTO_SLASH: &str = "http://ns.microsoft.com/photo/1.0/";

/// Maximum XMP sidecar size accepted for merging (matching [`descriptive::read`]).
pub const MAX_SIDECAR_BYTES: usize = 16_000_000;

/// Bitmask of catalog-owned metadata field groups to write or merge into an
/// XMP sidecar. Automatic writes pass only the groups that changed in
/// RAWmakase so concurrent edits to other fields in digiKam survive; manual
/// **Save Metadata to Files** passes [`SidecarFields::ALL`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SidecarFields(u32);

impl SidecarFields {
    pub const EMPTY: Self = Self(0);
    pub const RATING: Self = Self(1 << 0);
    pub const FLAG: Self = Self(1 << 1);
    pub const LABEL: Self = Self(1 << 2);
    pub const KEYWORDS: Self = Self(1 << 3);
    pub const TITLE: Self = Self(1 << 4);
    pub const CAPTION: Self = Self(1 << 5);
    pub const COPYRIGHT: Self = Self(1 << 6);
    pub const CREATOR: Self = Self(1 << 7);
    pub const CAPTURE: Self = Self(1 << 8);
    pub const LOCATION: Self = Self(1 << 9);
    /// Camera Raw / Lightroom develop settings (`crs:*`, `rawmakase:*`,
    /// `tiff:Orientation`), written only when Develop sidecars are enabled.
    pub const DEVELOP: Self = Self(1 << 10);
    /// Strip a descriptive property when its catalog value reverted to `None`
    /// (for example after undoing a title, capture shift, or Clear Location).
    /// Excluded from [`Self::ALL`] so manual saves preserve untouched sidecar values.
    pub const REVERT_TITLE: Self = Self(1 << 16);
    pub const REVERT_CAPTION: Self = Self(1 << 17);
    pub const REVERT_COPYRIGHT: Self = Self(1 << 18);
    pub const REVERT_CREATOR: Self = Self(1 << 19);
    pub const REVERT_CAPTURE: Self = Self(1 << 20);
    pub const REVERT_LOCATION: Self = Self(1 << 21);
    /// Clear previously written `crs:*` develop settings when a photo's edit
    /// is explicitly cleared (`EditChange::Clear`).
    pub const REVERT_DEVELOP: Self = Self(1 << 22);
    pub const ALL: Self = Self((1 << 10) - 1);
    pub const ALL_WITH_DEVELOP: Self = Self(Self::ALL.0 | Self::DEVELOP.0);
    const KNOWN: Self = Self(
        Self::ALL.0
            | Self::DEVELOP.0
            | Self::REVERT_TITLE.0
            | Self::REVERT_CAPTION.0
            | Self::REVERT_COPYRIGHT.0
            | Self::REVERT_CREATOR.0
            | Self::REVERT_CAPTURE.0
            | Self::REVERT_LOCATION.0
            | Self::REVERT_DEVELOP.0,
    );

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & Self::KNOWN.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOr for SidecarFields {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for SidecarFields {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// How to update Camera Raw develop settings (`crs:*`, `rawmakase:*`,
/// `tiff:Orientation`) in a sidecar when [`SidecarFields::DEVELOP`] is set.
#[derive(Clone, Debug, PartialEq)]
pub enum DevelopAction {
    /// Replace all `crs:*` / `rawmakase:*` properties and `tiff:Orientation`
    /// with these resolved develop settings.
    Settings(SidecarDevelop),
    /// The photo's edit was explicitly cleared: strip `crs:*` / `rawmakase:*`
    /// and `tiff:Orientation` from an existing sidecar, mark
    /// `crs:HasSettings="False"` when active develop settings were present, and
    /// optionally preserve `orientation` (`1..=8`) if the catalog still carries
    /// an orientation override for the photo.
    Cleared {
        /// Surviving EXIF orientation (`1..=8`) to keep in `tiff:Orientation`,
        /// or `None` to remove `tiff:Orientation` with the cleared edit.
        orientation: Option<u8>,
    },
}

/// Catalog metadata snapshot to write or merge into a photo's XMP sidecar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidecarMetadata {
    /// Written to `xmp:CreatorTool` only on brand-new sidecars or when an
    /// existing sidecar has no `xmp:CreatorTool`.
    pub creator_tool: String,
    /// UTC ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SSZ`), written to
    /// `xmp:MetadataDate` only when creating a sidecar or changing at least
    /// one property.
    pub now: String,
    /// Star rating (`0..=5`).
    pub rating: i32,
    /// Pick/reject flag (`-1` rejected, `0` unflagged, `1` picked).
    pub flag: i32,
    /// Color label name (empty for none).
    pub label: String,
    /// Assigned keyword paths with their export flags.
    pub keywords: Vec<KeywordPath>,
    /// Three-state descriptive overrides (`None` = untouched,
    /// `Some(Cleared)` = explicitly cleared, `Some(Set)` = set).
    pub descriptive: Descriptive,
    /// Optional Camera Raw develop settings to write when
    /// [`SidecarFields::DEVELOP`] is requested.
    pub develop: Option<DevelopAction>,
}

/// Outcome of merging catalog metadata into an existing sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    /// At least one property differed and the merged XMP packet was produced.
    Written(String),
    /// Every requested field group already matched the sidecar.
    Unchanged,
}

/// Maps a color label name to digiKam's `digiKam:ColorLabel` integer code.
pub fn color_label_code(label: &str) -> u8 {
    match label.trim().to_ascii_lowercase().as_str() {
        "red" => 1,
        "orange" => 2,
        "yellow" => 3,
        "green" => 4,
        "blue" => 5,
        "purple" | "magenta" => 6,
        "gray" | "grey" => 7,
        "black" => 8,
        "white" => 9,
        _ => 0,
    }
}

/// Maps a pick/reject flag (`-1`, `0`, `1`) to digiKam's `digiKam:PickLabel` code.
fn pick_label_code(flag: i32) -> &'static str {
    match flag.clamp(-1, 1) {
        -1 => "1",
        1 => "3",
        _ => "0",
    }
}

/// Replaces digiKam's `digiKam:PickLabel` (when `write_digikam` is true) and
/// Lightroom Classic's `xmpDM:pick` (when `write_xmp_dm` is true) with the
/// canonical representations of `flag_val`.
fn emit_flag(
    flag_val: i32,
    write_xmp_dm: bool,
    write_digikam: bool,
    strip_props: &mut HashSet<(&'static str, &'static str)>,
    new_attrs: &mut Vec<(&'static str, String, String)>,
) {
    if write_xmp_dm {
        strip_props.insert((XMP_DM, "pick"));
        new_attrs.push((XMP_DM, "pick".into(), flag_val.to_string()));
    }
    if write_digikam {
        strip_props.insert((DIGIKAM, "PickLabel"));
        new_attrs.push((
            DIGIKAM,
            "PickLabel".into(),
            pick_label_code(flag_val).into(),
        ));
    }
}

/// Builds `digiKam:TagsList` (`/`-joined paths) honoring the same export rules
/// as [`keyword_lists`]; paths whose names contain `/` are omitted because `/`
/// is digiKam's hierarchy separator.
fn digikam_tag_list(keywords: &[KeywordPath]) -> Vec<String> {
    let mut tags = Vec::new();
    for keyword in keywords {
        let names: Vec<(&str, bool)> = keyword
            .path
            .iter()
            .zip(keyword.exported.iter().chain(std::iter::repeat(&true)))
            .map(|(n, e)| (n.trim(), *e))
            .filter(|(n, _)| !n.is_empty())
            .collect();
        if !names.last().is_some_and(|(_, e)| *e) {
            continue;
        }
        let path: Vec<&str> = if names.iter().all(|(_, e)| *e) {
            names.iter().map(|(n, _)| *n).collect()
        } else {
            names.last().map(|(n, _)| *n).into_iter().collect()
        };
        if !path.is_empty() && path.iter().all(|n| !n.contains('/')) {
            let joined = path.join("/");
            if !tags.contains(&joined) {
                tags.push(joined);
            }
        }
    }
    tags
}

/// Escapes an attribute value while stripping XML 1.0 illegal control
/// characters so malformed XML can never be emitted.
fn escape_attr(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|&c| (c as u32) >= 0x20 || matches!(c, '\t' | '\n' | '\r'))
        .collect();
    escape_attribute(&cleaned)
}

fn format_capture(c: &Capture) -> String {
    let mut s = c.captured.clone();
    if let Some(sub) = &c.subsec
        && !sub.is_empty()
    {
        s.push('.');
        s.push_str(sub);
    }
    if let Some(off) = &c.offset
        && !off.is_empty()
    {
        s.push_str(off);
    }
    s
}

/// Formats a signed degree coordinate in XMP's `DD,MM.MMMMMM[N|S|E|W]` form.
fn format_coord(value: f64, pos: char, neg: char) -> String {
    let hemi = if value < 0.0 { neg } else { pos };
    let total_micro_min = (value.abs() * 60.0 * 1_000_000.0).round() as u64;
    let deg = total_micro_min / 60_000_000;
    let rem = total_micro_min % 60_000_000;
    let min_int = rem / 1_000_000;
    let min_frac = rem % 1_000_000;
    format!("{deg},{min_int:02}.{min_frac:06}{hemi}")
}

/// Formats altitude in meters as an XMP rational string (`N/100`) and
/// `exif:GPSAltitudeRef` (`"0"` above sea level, `"1"` below).
fn format_altitude(alt: f64) -> (String, &'static str) {
    let below = alt < 0.0;
    let scaled = (alt.abs() * 100.0).round() as u64;
    (format!("{scaled}/100"), if below { "1" } else { "0" })
}

fn location_matches(a: Option<&Location>, b: Option<&Location>) -> bool {
    match (a, b) {
        (Some(Location::Cleared), Some(Location::Cleared)) => true,
        (
            Some(Location::At {
                lat: a_lat,
                lon: a_lon,
                alt: a_alt,
            }),
            Some(Location::At {
                lat: b_lat,
                lon: b_lon,
                alt: b_alt,
            }),
        ) => {
            (a_lat - b_lat).abs() <= 1e-7
                && (a_lon - b_lon).abs() <= 1e-7
                && match (a_alt, b_alt) {
                    (None, None) => true,
                    (Some(x), Some(y)) => (x - y).abs() <= 1e-2,
                    _ => false,
                }
        }
        _ => false,
    }
}

/// A structured child element to emit on the primary `<rdf:Description>`.
enum ChildProp {
    /// `<ns:local><rdf:Alt>...</rdf:Alt></ns:local>` (cleared emits an empty `x-default` item).
    LangAlt {
        ns: &'static str,
        local: &'static str,
        langs: Vec<(String, String)>,
    },
    /// `<ns:local><rdf:Seq>...</rdf:Seq></ns:local>` or `<rdf:Bag>`.
    List {
        ns: &'static str,
        local: &'static str,
        kind: &'static str,
        items: Vec<String>,
    },
}

impl ChildProp {
    fn ns(&self) -> &'static str {
        match self {
            Self::LangAlt { ns, .. } | Self::List { ns, .. } => ns,
        }
    }

    fn write_xml(&self, out: &mut String, indent: &str, prefix: &str, rdf: &str) {
        match self {
            Self::LangAlt { local, langs, .. } => {
                let _ = writeln!(out, "{indent}<{prefix}:{local}>");
                let _ = writeln!(out, "{indent} <{rdf}:Alt>");
                if langs.is_empty() {
                    let _ = writeln!(
                        out,
                        "{indent}  <{rdf}:li xml:lang=\"{DEFAULT_LANG}\"></{rdf}:li>"
                    );
                } else {
                    for (lang, text) in langs {
                        let _ = writeln!(
                            out,
                            "{indent}  <{rdf}:li xml:lang=\"{}\">{}</{rdf}:li>",
                            escape_attr(lang),
                            escape_text(text)
                        );
                    }
                }
                let _ = writeln!(out, "{indent} </{rdf}:Alt>");
                let _ = writeln!(out, "{indent}</{prefix}:{local}>");
            }
            Self::List {
                local, kind, items, ..
            } => {
                let _ = writeln!(out, "{indent}<{prefix}:{local}>");
                if items.is_empty() {
                    let _ = writeln!(out, "{indent} <{rdf}:{kind}/>");
                } else {
                    let _ = writeln!(out, "{indent} <{rdf}:{kind}>");
                    for item in items {
                        let _ =
                            writeln!(out, "{indent}  <{rdf}:li>{}</{rdf}:li>", escape_text(item));
                    }
                    let _ = writeln!(out, "{indent} </{rdf}:{kind}>");
                }
                let _ = writeln!(out, "{indent}</{prefix}:{local}>");
            }
        }
    }
}

fn normalize_lang_alt(value: &Value<LangAlt>) -> Value<LangAlt> {
    match value {
        Value::Cleared => Value::Cleared,
        Value::Set(langs) => {
            let kept: Vec<(String, String)> = langs
                .0
                .iter()
                .map(|(lang, text)| (lang.clone(), text.trim().to_string()))
                .filter(|(_, text)| !text.is_empty())
                .collect();
            if kept.is_empty() {
                Value::Cleared
            } else {
                Value::Set(LangAlt(kept))
            }
        }
    }
}

fn lang_alt_prop(ns: &'static str, local: &'static str, value: &Value<LangAlt>) -> ChildProp {
    let langs = match value {
        Value::Cleared => Vec::new(),
        Value::Set(langs) => langs.0.clone(),
    };
    ChildProp::LangAlt { ns, local, langs }
}

fn normalize_creators(value: &Value<Vec<String>>) -> Value<Vec<String>> {
    match value {
        Value::Cleared => Value::Cleared,
        Value::Set(names) => {
            let kept: Vec<String> = names
                .iter()
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .collect();
            if kept.is_empty() {
                Value::Cleared
            } else {
                Value::Set(kept)
            }
        }
    }
}

fn creator_prop(value: &Value<Vec<String>>) -> ChildProp {
    let items = match value {
        Value::Cleared => Vec::new(),
        Value::Set(names) => names.clone(),
    };
    ChildProp::List {
        ns: DC,
        local: "creator",
        kind: "Seq",
        items,
    }
}

/// Minimal empty XMP packet that [`write_new`] merges into so fresh and merged
/// sidecars share one serialization path.
const EMPTY_SIDECAR: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
  <rdf:Description rdf:about=\"\"/>\n \
 </rdf:RDF>\n\
</x:xmpmeta>\n";

/// Writes a brand-new XMP sidecar packet from `data`, omitting `None`
/// descriptive overrides and including Develop settings when
/// [`DevelopAction::Settings`] is supplied.
pub fn write_new(data: &SidecarMetadata) -> String {
    let fields = match &data.develop {
        Some(DevelopAction::Settings(_)) => SidecarFields::ALL_WITH_DEVELOP,
        Some(DevelopAction::Cleared {
            orientation: Some(_),
        }) => SidecarFields::ALL_WITH_DEVELOP | SidecarFields::REVERT_DEVELOP,
        _ => SidecarFields::ALL,
    };
    match merge(EMPTY_SIDECAR, data, fields) {
        Ok(MergeOutcome::Written(xml)) => xml,
        _ => unreachable!("merging ALL into an empty sidecar always writes"),
    }
}

/// Merges `data`'s `fields` into `existing_xml`, preserving all untouched
/// fields, foreign properties, unused namespace declarations, and comments.
/// Returns [`MergeOutcome::Unchanged`] if no requested field differs.
pub fn merge(
    existing_xml: &str,
    data: &SidecarMetadata,
    fields: SidecarFields,
) -> Result<MergeOutcome> {
    ensure!(existing_xml.len() <= MAX_SIDECAR_BYTES, "XMP is too large");
    let existing = descriptive::read(existing_xml)?;
    if fields.is_empty() {
        return Ok(MergeOutcome::Unchanged);
    }

    let doc = roxmltree::Document::parse(existing_xml)?;
    let descriptions: Vec<Node> = doc
        .descendants()
        .filter(|n| {
            n.has_tag_name((RDF, "Description"))
                && n.parent().is_some_and(|p| p.has_tag_name((RDF, "RDF")))
        })
        .collect();
    ensure!(!descriptions.is_empty(), "No XMP description");
    let primary = descriptions[0];

    let mut strip_props: HashSet<(&'static str, &'static str)> = HashSet::new();
    let mut strip_namespaces: HashSet<&'static str> = HashSet::new();
    let mut new_attrs: Vec<(&'static str, String, String)> = Vec::new();
    let mut new_children: Vec<ChildProp> = Vec::new();
    let mut develop_elements: Option<&SidecarDevelop> = None;

    let rating_val = data.rating.clamp(0, 5);
    let flag_val = data.flag.clamp(-1, 1);

    let raw_rating = raw_text(&descriptions, XMP, "Rating");
    let raw_negative_rating = raw_rating
        .as_deref()
        .and_then(|s| s.parse::<f64>().ok())
        .is_some_and(|v| v.is_finite() && v < 0.0);
    let raw_xmp_dm_pick = raw_text(&descriptions, XMP_DM, "pick");
    let xmp_dm_flag = raw_xmp_dm_pick
        .as_deref()
        .and_then(descriptive::xmp_dm_pick);
    let raw_pick_label = raw_text(&descriptions, DIGIKAM, "PickLabel");
    let digikam_flag = raw_pick_label
        .as_deref()
        .and_then(descriptive::digikam_pick_label);

    let mut wrote_rating = false;
    let mut wrote_flag = false;

    if (fields.contains(SidecarFields::RATING) || fields.contains(SidecarFields::FLAG))
        && raw_negative_rating
    {
        if !(flag_val == -1 && rating_val == 0) {
            strip_props.insert((XMP, "Rating"));
            strip_props.insert((MICROSOFT_PHOTO, "Rating"));
            strip_props.insert((MICROSOFT_PHOTO_SLASH, "Rating"));
            new_attrs.push((XMP, "Rating".into(), rating_val.to_string()));
            wrote_rating = true;

            // Only materialize the flag here when the negative rating was the
            // sole valid flag encoding; otherwise let the FLAG branch below
            // handle explicit xmpDM:pick / digiKam:PickLabel values consistently.
            if xmp_dm_flag.is_none() && digikam_flag.is_none() {
                emit_flag(flag_val, true, true, &mut strip_props, &mut new_attrs);
                wrote_flag = true;
            }
        } else if fields.contains(SidecarFields::FLAG)
            && (xmp_dm_flag != Some(-1) || digikam_flag != Some(-1))
        {
            // Keep Bridge/darktable's negative rating untouched while setting
            // Lightroom's xmpDM:pick and digiKam's PickLabel to Rejected when
            // either is absent or contradicts it.
            emit_flag(flag_val, true, true, &mut strip_props, &mut new_attrs);
            wrote_flag = true;
        } else {
            // Negative xmp:Rating stays untouched for rejected unrated photos.
            wrote_rating = true;
            wrote_flag = true;
        }
    }

    if fields.contains(SidecarFields::RATING)
        && !wrote_rating
        && !raw_negative_rating
        && existing.rating != Some(rating_val)
    {
        strip_props.insert((XMP, "Rating"));
        strip_props.insert((MICROSOFT_PHOTO, "Rating"));
        strip_props.insert((MICROSOFT_PHOTO_SLASH, "Rating"));
        new_attrs.push((XMP, "Rating".into(), rating_val.to_string()));
    }

    if fields.contains(SidecarFields::FLAG) && !wrote_flag {
        let unchanged = if flag_val == 0 {
            existing.flag == Some(0)
                && (raw_xmp_dm_pick.is_none() || xmp_dm_flag == Some(0))
                && (raw_pick_label.is_none() || digikam_flag == Some(0))
        } else {
            xmp_dm_flag == Some(flag_val) && digikam_flag == Some(flag_val)
        };
        if !unchanged {
            // Only emit xmpDM:pick="0" when updating or repairing an existing
            // xmpDM:pick so fresh/digiKam-only unflagged sidecars do not shadow
            // later digiKam PickLabel edits, and keep digiKam Pending ("2")
            // intact when only repairing a malformed xmpDM:pick on flag=0.
            let write_xmp_dm = flag_val != 0 || raw_xmp_dm_pick.is_some();
            let preserve_pending =
                flag_val == 0 && existing.flag == Some(0) && raw_pick_label.as_deref() == Some("2");
            emit_flag(
                flag_val,
                write_xmp_dm,
                !preserve_pending,
                &mut strip_props,
                &mut new_attrs,
            );
        }
    }

    if fields.contains(SidecarFields::LABEL) {
        let label_text = data.label.trim().to_string();
        let mapped_color = color_label_code(&label_text);
        let raw_color =
            raw_text(&descriptions, DIGIKAM, "ColorLabel").and_then(|s| s.parse::<u8>().ok());
        if existing.label.as_deref() != Some(label_text.as_str()) || raw_color != Some(mapped_color)
        {
            strip_props.insert((XMP, "Label"));
            strip_props.insert((DIGIKAM, "ColorLabel"));
            new_attrs.push((XMP, "Label".into(), label_text));
            new_attrs.push((DIGIKAM, "ColorLabel".into(), mapped_color.to_string()));
        }
    }

    if fields.contains(SidecarFields::KEYWORDS) {
        let (subject, hierarchical) = keyword_lists(&data.keywords);
        let digikam_tags = digikam_tag_list(&data.keywords);

        let same_list = |existing: Option<Vec<String>>, wanted: &[String]| -> bool {
            let Some(mut have) = existing else {
                return false;
            };
            let mut want = wanted.to_vec();
            have.sort();
            want.sort();
            have == want
        };
        let keywords_unchanged =
            same_list(raw_list(&descriptions, DIGIKAM, "TagsList"), &digikam_tags)
                && same_list(
                    raw_list(&descriptions, LR, "hierarchicalSubject"),
                    &hierarchical,
                )
                && same_list(raw_list(&descriptions, DC, "subject"), &subject);

        if !keywords_unchanged {
            strip_props.insert((DIGIKAM, "TagsList"));
            strip_props.insert((LR, "hierarchicalSubject"));
            strip_props.insert((DC, "subject"));
            // Strip stale keyword mirrors only when primary lists actually change.
            strip_props.insert((ACDSEE, "categories"));
            strip_props.insert((MICROSOFT_PHOTO, "LastKeywordXMP"));
            strip_props.insert((MICROSOFT_PHOTO_SLASH, "LastKeywordXMP"));
            strip_props.insert((MEDIA_PRO, "CatalogSets"));
            strip_props.insert((LR, "HierarchicalSubject"));

            new_children.push(ChildProp::List {
                ns: DIGIKAM,
                local: "TagsList",
                kind: "Seq",
                items: digikam_tags,
            });
            new_children.push(ChildProp::List {
                ns: LR,
                local: "hierarchicalSubject",
                kind: "Bag",
                items: hierarchical,
            });
            new_children.push(ChildProp::List {
                ns: DC,
                local: "subject",
                kind: "Bag",
                items: subject,
            });
        }
    }

    for (bit, revert_bit, local, wanted, current) in [
        (
            SidecarFields::TITLE,
            SidecarFields::REVERT_TITLE,
            "title",
            &data.descriptive.title,
            &existing.title,
        ),
        (
            SidecarFields::CAPTION,
            SidecarFields::REVERT_CAPTION,
            "description",
            &data.descriptive.caption,
            &existing.caption,
        ),
        (
            SidecarFields::COPYRIGHT,
            SidecarFields::REVERT_COPYRIGHT,
            "rights",
            &data.descriptive.copyright,
            &existing.copyright,
        ),
    ] {
        if !fields.contains(bit) {
            continue;
        }
        if let Some(value) = wanted {
            let normalized = normalize_lang_alt(value);
            if current.as_ref() != Some(&normalized) {
                strip_props.insert((DC, local));
                new_children.push(lang_alt_prop(DC, local, &normalized));
            }
        } else if fields.contains(revert_bit) && has_prop(&descriptions, DC, local) {
            strip_props.insert((DC, local));
        }
    }

    if fields.contains(SidecarFields::CREATOR) {
        if let Some(creator) = &data.descriptive.creator {
            let normalized = normalize_creators(creator);
            if existing.creator.as_ref() != Some(&normalized) {
                strip_props.insert((DC, "creator"));
                new_children.push(creator_prop(&normalized));
            }
        } else if fields.contains(SidecarFields::REVERT_CREATOR)
            && has_prop(&descriptions, DC, "creator")
        {
            strip_props.insert((DC, "creator"));
        }
    }

    if fields.contains(SidecarFields::CAPTURE) {
        if let Some(capture) = &data.descriptive.capture {
            let formatted = format_capture(capture);
            let normalized = descriptive::capture(&formatted);
            if normalized.is_some() && existing.capture != normalized {
                let old_dto_raw = raw_text(&descriptions, EXIF, "DateTimeOriginal");
                let old_dto_parsed = old_dto_raw.as_deref().and_then(descriptive::capture);
                let old_ref = old_dto_parsed.as_ref().or(existing.capture.as_ref());

                strip_props.insert((EXIF, "DateTimeOriginal"));
                new_attrs.push((EXIF, "DateTimeOriginal".into(), formatted.clone()));

                for (ns, name) in [(PHOTOSHOP, "DateCreated"), (XMP, "CreateDate")] {
                    let current = raw_text(&descriptions, ns, name);
                    let should_update = match current {
                        None => true,
                        Some(ref raw) => {
                            old_dto_raw.as_deref() == Some(raw.as_str())
                                || (old_ref.is_some()
                                    && descriptive::capture(raw).as_ref() == old_ref)
                        }
                    };
                    if should_update {
                        strip_props.insert((ns, name));
                        new_attrs.push((ns, name.into(), formatted.clone()));
                    }
                }
            }
        } else if fields.contains(SidecarFields::REVERT_CAPTURE) {
            for prop in [
                (EXIF, "DateTimeOriginal"),
                (PHOTOSHOP, "DateCreated"),
                (XMP, "CreateDate"),
            ] {
                if has_prop(&descriptions, prop.0, prop.1) {
                    strip_props.insert(prop);
                }
            }
        }
    }

    if fields.contains(SidecarFields::LOCATION) {
        if let Some(location) = &data.descriptive.location {
            if !location_matches(existing.location.as_ref(), Some(location)) {
                strip_props.insert((EXIF, "GPSLatitude"));
                strip_props.insert((EXIF, "GPSLongitude"));
                strip_props.insert((EXIF, "GPSAltitude"));
                strip_props.insert((EXIF, "GPSAltitudeRef"));
                match location {
                    Location::Cleared => {
                        new_attrs.push((EXIF, "GPSLatitude".into(), String::new()));
                        new_attrs.push((EXIF, "GPSLongitude".into(), String::new()));
                    }
                    Location::At { lat, lon, alt } => {
                        new_attrs.push((EXIF, "GPSLatitude".into(), format_coord(*lat, 'N', 'S')));
                        new_attrs.push((EXIF, "GPSLongitude".into(), format_coord(*lon, 'E', 'W')));
                        if let Some(a) = alt {
                            let (rational, r) = format_altitude(*a);
                            new_attrs.push((EXIF, "GPSAltitude".into(), rational));
                            new_attrs.push((EXIF, "GPSAltitudeRef".into(), r.into()));
                        }
                    }
                }
            }
        } else if fields.contains(SidecarFields::REVERT_LOCATION) {
            for prop in [
                (EXIF, "GPSLatitude"),
                (EXIF, "GPSLongitude"),
                (EXIF, "GPSAltitude"),
                (EXIF, "GPSAltitudeRef"),
            ] {
                if has_prop(&descriptions, prop.0, prop.1) {
                    strip_props.insert(prop);
                }
            }
        }
    }

    if fields.contains(SidecarFields::DEVELOP) {
        match &data.develop {
            Some(DevelopAction::Settings(dev)) => {
                if !develop_matches(&descriptions, dev) {
                    strip_namespaces.insert(CRS);
                    strip_namespaces.insert(RAWMAKASE);
                    strip_props.insert((TIFF, "Orientation"));
                    new_attrs.push((TIFF, "Orientation".into(), dev.orientation.to_string()));
                    for (ns, local, value) in &dev.attrs {
                        new_attrs.push((*ns, local.clone(), value.clone()));
                    }
                    develop_elements = Some(dev);
                }
            }
            Some(DevelopAction::Cleared { orientation })
                if fields.contains(SidecarFields::REVERT_DEVELOP) =>
            {
                let has_active = !develop_is_cleared(&descriptions);
                if has_active {
                    strip_namespaces.insert(CRS);
                    strip_namespaces.insert(RAWMAKASE);
                    strip_props.insert((TIFF, "Orientation"));
                    new_attrs.push((CRS, "HasSettings".into(), "False".into()));
                    if let Some(code) = orientation {
                        new_attrs.push((TIFF, "Orientation".into(), code.to_string()));
                    }
                } else if let Some(code) = orientation {
                    let wanted = code.to_string();
                    if raw_text(&descriptions, TIFF, "Orientation").as_deref()
                        != Some(wanted.as_str())
                    {
                        strip_props.insert((TIFF, "Orientation"));
                        new_attrs.push((TIFF, "Orientation".into(), wanted));
                    }
                }
            }
            Some(DevelopAction::Cleared { .. }) | None => {}
        }
    }

    if new_attrs.is_empty()
        && new_children.is_empty()
        && develop_elements.is_none()
        && strip_props.is_empty()
        && strip_namespaces.is_empty()
    {
        return Ok(MergeOutcome::Unchanged);
    }

    // Update xmp:MetadataDate only when at least one property changed; set
    // xmp:CreatorTool only when the existing sidecar lacks one.
    if !data.now.is_empty() {
        strip_props.insert((XMP, "MetadataDate"));
        new_attrs.push((XMP, "MetadataDate".into(), data.now.clone()));
    }
    if !data.creator_tool.is_empty() && raw_text(&descriptions, XMP, "CreatorTool").is_none() {
        strip_props.insert((XMP, "CreatorTool"));
        new_attrs.push((XMP, "CreatorTool".into(), data.creator_tool.clone()));
    }

    let mut required_uris: Vec<&'static str> = Vec::new();
    for (ns, _, _) in &new_attrs {
        if !required_uris.contains(ns) {
            required_uris.push(ns);
        }
    }
    for child in &new_children {
        if !required_uris.contains(&child.ns()) {
            required_uris.push(child.ns());
        }
    }
    if develop_elements.is_some() {
        for uri in [CRS, RDF] {
            if !required_uris.contains(&uri) {
                required_uris.push(uri);
            }
        }
    }
    if !new_children.is_empty() && !required_uris.contains(&RDF) {
        required_uris.push(RDF);
    }

    let (ns_prefixes, extra_ns_decls) = resolve_primary_namespaces(primary, &required_uris);

    let description_ids: HashSet<NodeId> = descriptions.iter().map(|n| n.id()).collect();
    let ctx = SerializeContext {
        primary_id: primary.id(),
        description_ids,
        strip_props,
        strip_namespaces,
        new_attrs,
        new_children,
        develop_elements,
        ns_prefixes,
        extra_ns_decls,
    };

    let mut body = String::with_capacity(existing_xml.len() + 512);
    serialize_node(doc.root_element(), &ctx, &mut body);

    Ok(MergeOutcome::Written(format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n{body}\n<?xpacket end=\"w\"?>"
    )))
}

fn has_prop(descriptions: &[Node<'_, '_>], ns: &str, local: &str) -> bool {
    descriptions.iter().any(|desc| {
        desc.attributes()
            .any(|a| a.namespace() == Some(ns) && a.name() == local)
            || desc.children().any(|c| {
                c.is_element()
                    && c.tag_name().namespace() == Some(ns)
                    && c.tag_name().name() == local
            })
    })
}

fn canonical_prefix(uri: &str) -> &'static str {
    match uri {
        XMP => "xmp",
        XMP_DM => "xmpDM",
        DIGIKAM => "digiKam",
        DC => "dc",
        LR => "lr",
        EXIF => "exif",
        PHOTOSHOP => "photoshop",
        RDF => "rdf",
        CRS => "crs",
        RAWMAKASE => "rawmakase",
        TIFF => "tiff",
        _ => "ns",
    }
}

/// Namespace- and whitespace-normalized XML element used to check whether an
/// existing sidecar's `crs:*` / `rawmakase:*` develop block already matches
/// `dev` without touching file modification times.
#[derive(PartialEq, Eq)]
struct CanonNode {
    ns: String,
    local: String,
    attrs: std::collections::BTreeMap<(String, String), String>,
    text: String,
    children: Vec<CanonNode>,
}

impl CanonNode {
    fn from_node(node: Node<'_, '_>) -> Self {
        let mut attrs = std::collections::BTreeMap::new();
        for a in node.attributes() {
            attrs.insert(
                (
                    a.namespace().unwrap_or("").to_string(),
                    a.name().to_string(),
                ),
                a.value().to_string(),
            );
        }
        let mut children = Vec::new();
        let mut text = String::new();
        for c in node.children() {
            if c.is_element() {
                children.push(Self::from_node(c));
            } else if c.is_text()
                && let Some(t) = c.text()
            {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    text.push_str(trimmed);
                }
            }
        }
        Self {
            ns: node.tag_name().namespace().unwrap_or("").to_string(),
            local: node.tag_name().name().to_string(),
            attrs,
            text,
            children,
        }
    }
}

type DevelopProps = (
    std::collections::BTreeMap<(String, String), String>,
    std::collections::BTreeMap<(String, String), Vec<CanonNode>>,
);

fn top_descriptions<'a, 'input>(doc: &'a roxmltree::Document<'input>) -> Vec<Node<'a, 'input>> {
    doc.descendants()
        .filter(|n| {
            n.has_tag_name((RDF, "Description"))
                && n.parent().is_some_and(|p| p.has_tag_name((RDF, "RDF")))
        })
        .collect()
}

fn collect_develop_props(descriptions: &[Node<'_, '_>]) -> DevelopProps {
    let mut existing_attrs: std::collections::BTreeMap<(String, String), String> =
        std::collections::BTreeMap::new();
    let mut existing_elems: std::collections::BTreeMap<(String, String), Vec<CanonNode>> =
        std::collections::BTreeMap::new();
    for d in descriptions {
        for a in d.attributes() {
            if matches!(a.namespace(), Some(CRS) | Some(RAWMAKASE)) {
                existing_attrs.insert(
                    (
                        a.namespace().unwrap_or("").to_string(),
                        a.name().to_string(),
                    ),
                    a.value().to_string(),
                );
            }
        }
        for c in d.children().filter(|c| c.is_element()) {
            if matches!(c.tag_name().namespace(), Some(CRS) | Some(RAWMAKASE)) {
                let key = (
                    c.tag_name().namespace().unwrap_or("").to_string(),
                    c.tag_name().name().to_string(),
                );
                existing_elems
                    .entry(key)
                    .or_default()
                    .push(CanonNode::from_node(c));
            }
        }
    }
    (existing_attrs, existing_elems)
}

/// Whether `xml`'s Camera Raw (`crs:*`, `rawmakase:*`) properties and
/// `tiff:Orientation` match `dev` identically.
pub fn matches_develop(xml: &str, dev: &SidecarDevelop) -> bool {
    let xml = xml.trim_start_matches('\u{feff}');
    if xml.len() > MAX_SIDECAR_BYTES {
        return false;
    }
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return false;
    };
    let descriptions = top_descriptions(&doc);
    !descriptions.is_empty() && develop_matches(&descriptions, dev)
}

/// Whether `existing_xml` contains active Camera Raw develop settings written
/// externally (not by RAWmakase's sidecar writer) or still matching `lr_text`
/// untouched.
///
/// Lightroom Classic and Camera Raw always emit top-level `crs:Version`, which
/// RAWmakase's sidecar writer strips and never emits. When `lr_text` is an XMP
/// packet, comparing its normalized `crs:*`/`rawmakase:*` properties also
/// recognizes an untouched sidecar that omits `crs:Version`.
pub fn is_external_develop(existing_xml: &str, lr_text: Option<&str>) -> bool {
    let existing_xml = existing_xml.trim_start_matches('\u{feff}');
    if existing_xml.len() > MAX_SIDECAR_BYTES {
        return false;
    }
    if !matches!(
        super::extract_develop_xmp(existing_xml),
        Ok(super::DevelopXmp::Present(_))
    ) {
        return false;
    }
    let Ok(doc) = roxmltree::Document::parse(existing_xml) else {
        return false;
    };
    let descriptions = top_descriptions(&doc);
    if descriptions.is_empty() {
        return false;
    }
    if raw_text(&descriptions, CRS, "Version").is_some() {
        return true;
    }
    if let Some(lr) = lr_text.map(|s| s.trim_start_matches('\u{feff}'))
        && lr.len() <= MAX_SIDECAR_BYTES
        && let Ok(lr_doc) = roxmltree::Document::parse(lr)
    {
        let lr_descriptions = top_descriptions(&lr_doc);
        if !lr_descriptions.is_empty()
            && raw_text(&descriptions, TIFF, "Orientation")
                == raw_text(&lr_descriptions, TIFF, "Orientation")
            && collect_develop_props(&descriptions) == collect_develop_props(&lr_descriptions)
        {
            return true;
        }
    }
    false
}

fn develop_matches(descriptions: &[Node<'_, '_>], dev: &SidecarDevelop) -> bool {
    if raw_text(descriptions, TIFF, "Orientation").as_deref() != Some(&dev.orientation.to_string())
    {
        return false;
    }
    let (existing_attrs, existing_elems) = collect_develop_props(descriptions);

    let mut wanted_attrs: std::collections::BTreeMap<(String, String), String> =
        std::collections::BTreeMap::new();
    for (ns, local, value) in &dev.attrs {
        // Normalize control characters the same way `escape_attr` strips them
        // on emission so repeated writes still compare equal.
        let cleaned: String = value
            .chars()
            .filter(|&c| (c as u32) >= 0x20 || matches!(c, '\t' | '\n' | '\r'))
            .collect();
        wanted_attrs.insert(((*ns).to_string(), local.clone()), cleaned);
    }
    if existing_attrs != wanted_attrs {
        return false;
    }

    let mut rendered = format!("<root xmlns:crs=\"{CRS}\" xmlns:rdf=\"{RDF}\">\n");
    dev.write_elements(&mut rendered, " ", "crs", "rdf");
    rendered.push_str("</root>");
    let Ok(doc) = roxmltree::Document::parse(&rendered) else {
        return false;
    };
    let mut wanted_elems: std::collections::BTreeMap<(String, String), Vec<CanonNode>> =
        std::collections::BTreeMap::new();
    for c in doc.root_element().children().filter(|c| c.is_element()) {
        let key = (
            c.tag_name().namespace().unwrap_or("").to_string(),
            c.tag_name().name().to_string(),
        );
        wanted_elems
            .entry(key)
            .or_default()
            .push(CanonNode::from_node(c));
    }
    existing_elems == wanted_elems
}

fn develop_is_cleared(descriptions: &[Node<'_, '_>]) -> bool {
    // Only clear when the sidecar actually carries active `crs:*` or
    // `rawmakase:*` develop settings; leave foreign orientation-only sidecars,
    // already-applied export packets, Lightroom unedited `HasSettings="False"`
    // sidecars, and metadata-only `crs:*` sidecars untouched.
    let parse_bool = |name: &str| -> Option<bool> {
        match raw_text(descriptions, CRS, name)?
            .to_ascii_lowercase()
            .as_str()
        {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        }
    };
    for d in descriptions {
        if d.attributes().any(|a| a.namespace() == Some(RAWMAKASE))
            || d.children()
                .any(|c| c.is_element() && c.tag_name().namespace() == Some(RAWMAKASE))
        {
            return false;
        }
    }
    if parse_bool("AlreadyApplied") == Some(true) || parse_bool("HasSettings") == Some(false) {
        return true;
    }
    if parse_bool("HasSettings") == Some(true) || parse_bool("HasCrop") == Some(true) {
        return false;
    }
    for d in descriptions {
        for a in d.attributes() {
            if a.namespace() == Some(CRS) && !super::is_metadata_key(a.name()) {
                return false;
            }
        }
        for c in d.children().filter(|c| c.is_element()) {
            if c.tag_name().namespace() == Some(CRS) && !super::is_metadata_key(c.tag_name().name())
            {
                return false;
            }
        }
    }
    true
}

/// Resolves prefixes for `required_uris` on `primary`, reusing any non-default
/// prefix already bound to that URI in scope on `primary`, or allocating a new
/// declaration on `primary` without colliding with existing bindings.
fn resolve_primary_namespaces(
    primary: Node<'_, '_>,
    required_uris: &[&'static str],
) -> (HashMap<&'static str, String>, Vec<(String, &'static str)>) {
    let mut uri_to_prefix: HashMap<&'static str, String> = HashMap::new();
    let mut used_prefixes: HashMap<String, String> = HashMap::new();

    for ns in primary.namespaces() {
        if let Some(prefix) = ns.name() {
            used_prefixes.entry(prefix.to_string()).or_insert_with(|| {
                primary
                    .lookup_namespace_uri(Some(prefix))
                    .unwrap_or(ns.uri())
                    .to_string()
            });
        }
    }

    let mut extra_decls: Vec<(String, &'static str)> = Vec::new();
    for &uri in required_uris {
        if uri_to_prefix.contains_key(uri) {
            continue;
        }
        // Prefer any prefix already bound to this URI in scope on primary.
        if let Some(existing) = primary.lookup_prefix(uri) {
            uri_to_prefix.insert(uri, existing.to_string());
            continue;
        }
        let base = canonical_prefix(uri);
        let chosen = if !used_prefixes.contains_key(base) {
            base.to_string()
        } else {
            let mut n = 1usize;
            loop {
                let candidate = format!("ns{n}");
                if !used_prefixes.contains_key(&candidate) {
                    break candidate;
                }
                n += 1;
            }
        };
        used_prefixes.insert(chosen.clone(), uri.to_string());
        uri_to_prefix.insert(uri, chosen.clone());
        extra_decls.push((chosen, uri));
    }

    (uri_to_prefix, extra_decls)
}

struct SerializeContext<'a> {
    primary_id: NodeId,
    description_ids: HashSet<NodeId>,
    strip_props: HashSet<(&'static str, &'static str)>,
    strip_namespaces: HashSet<&'static str>,
    new_attrs: Vec<(&'static str, String, String)>,
    new_children: Vec<ChildProp>,
    develop_elements: Option<&'a SidecarDevelop>,
    ns_prefixes: HashMap<&'static str, String>,
    extra_ns_decls: Vec<(String, &'static str)>,
}

impl SerializeContext<'_> {
    fn is_stripped(&self, ns: Option<&str>, local: &str) -> bool {
        let Some(ns) = ns else {
            return false;
        };
        self.strip_namespaces.contains(ns)
            || self
                .strip_props
                .iter()
                .any(|&(s_ns, s_local)| s_ns == ns && s_local == local)
    }
}

/// Active prefix bound to `uri` in scope on `node` (non-default only).
fn active_prefix<'a>(node: Node<'a, '_>, uri: &str) -> Option<&'a str> {
    if uri == XML {
        return Some("xml");
    }
    node.lookup_prefix(uri)
}

/// Active default namespace URI in scope on `node`, if any.
fn active_default_ns<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.lookup_namespace_uri(None)
}

/// Namespace declarations introduced or overridden directly on `node`.
fn own_namespace_decls<'a>(node: Node<'a, '_>) -> Vec<(Option<&'a str>, &'a str)> {
    let parent = node.parent_element();
    let mut seen: HashSet<Option<&str>> = HashSet::new();
    let mut decls: Vec<(Option<&'a str>, &'a str)> = Vec::new();
    for ns in node.namespaces() {
        let name = ns.name();
        if name == Some("xml") || !seen.insert(name) {
            continue;
        }
        let Some(active_uri) = node.lookup_namespace_uri(name) else {
            continue;
        };
        if parent.and_then(|p| p.lookup_namespace_uri(name)) != Some(active_uri) {
            decls.push((name, active_uri));
        }
    }
    decls
}

fn qualified_element_name(node: Node<'_, '_>) -> String {
    let local = node.tag_name().name();
    match node.tag_name().namespace() {
        None => local.to_string(),
        Some(uri) => {
            if let Some(prefix) = active_prefix(node, uri) {
                format!("{prefix}:{local}")
            } else {
                // Element is in the active default namespace.
                local.to_string()
            }
        }
    }
}

fn qualified_attr_name(node: Node<'_, '_>, attr: roxmltree::Attribute<'_, '_>) -> String {
    let local = attr.name();
    match attr.namespace() {
        None => local.to_string(),
        Some(uri) => {
            if let Some(prefix) = active_prefix(node, uri) {
                format!("{prefix}:{local}")
            } else {
                local.to_string()
            }
        }
    }
}

fn serialize_node(node: Node<'_, '_>, ctx: &SerializeContext, out: &mut String) {
    match node.node_type() {
        NodeType::Element => {
            let is_desc = ctx.description_ids.contains(&node.id());
            let is_primary = node.id() == ctx.primary_id;
            let tag = qualified_element_name(node);
            out.push('<');
            out.push_str(&tag);

            // Emit namespace declarations declared directly on this element.
            let mut emitted_default = false;
            for (prefix, uri) in own_namespace_decls(node) {
                match prefix {
                    Some(p) => {
                        let _ = write!(out, " xmlns:{p}=\"{}\"", escape_attr(uri));
                    }
                    None => {
                        emitted_default = true;
                        let _ = write!(out, " xmlns=\"{}\"", escape_attr(uri));
                    }
                }
            }
            // If an ancestor bound a default namespace and this element has no
            // namespace, re-emit xmlns="" when not already emitted.
            if !emitted_default
                && node.tag_name().namespace().is_none()
                && node.parent_element().and_then(active_default_ns).is_some()
                && active_default_ns(node).is_none()
            {
                out.push_str(" xmlns=\"\"");
            }

            if is_primary {
                for (prefix, uri) in &ctx.extra_ns_decls {
                    let _ = write!(out, " xmlns:{prefix}=\"{}\"", escape_attr(uri));
                }
            }

            for attr in node.attributes() {
                if is_desc && ctx.is_stripped(attr.namespace(), attr.name()) {
                    continue;
                }
                let name = qualified_attr_name(node, attr);
                let _ = write!(out, " {name}=\"{}\"", escape_attr(attr.value()));
            }

            if is_primary {
                for (ns, local, value) in &ctx.new_attrs {
                    let prefix = &ctx.ns_prefixes[ns];
                    let _ = write!(out, "\n    {prefix}:{local}=\"{}\"", escape_attr(value));
                }
            }

            let kept_children: Vec<Node<'_, '_>> = node
                .children()
                .filter(|child| {
                    !(is_desc
                        && child.is_element()
                        && ctx.is_stripped(child.tag_name().namespace(), child.tag_name().name()))
                })
                .collect();

            let has_new_children =
                is_primary && (!ctx.new_children.is_empty() || ctx.develop_elements.is_some());
            if kept_children.is_empty() && !has_new_children {
                out.push_str("/>");
                return;
            }

            out.push('>');

            // Emit kept children, dropping whitespace-only text nodes that only
            // served to indent a stripped direct child of <rdf:Description>.
            let mut child_iter = node.children().peekable();
            while let Some(child) = child_iter.next() {
                if is_desc
                    && child.is_element()
                    && ctx.is_stripped(child.tag_name().namespace(), child.tag_name().name())
                {
                    continue;
                }
                if is_desc
                    && child.is_text()
                    && child.text().is_some_and(|t| t.trim().is_empty())
                    && child_iter.peek().is_some_and(|next| {
                        next.is_element()
                            && ctx.is_stripped(next.tag_name().namespace(), next.tag_name().name())
                    })
                {
                    continue;
                }
                serialize_node(child, ctx, out);
            }

            if has_new_children {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                let rdf = &ctx.ns_prefixes[&RDF];
                for child in &ctx.new_children {
                    let prefix = &ctx.ns_prefixes[&child.ns()];
                    child.write_xml(out, "   ", prefix, rdf);
                }
                if let Some(dev) = ctx.develop_elements {
                    let crs = &ctx.ns_prefixes[&CRS];
                    dev.write_elements(out, "   ", crs, rdf);
                }
                out.push_str("  ");
            }

            let _ = write!(out, "</{tag}>");
        }
        NodeType::Text => {
            if let Some(t) = node.text() {
                out.push_str(&escape_text(t));
            }
        }
        NodeType::Comment => {
            if let Some(t) = node.text() {
                let _ = write!(out, "<!--{t}-->");
            }
        }
        NodeType::PI => {
            if let Some(pi) = node.pi() {
                match pi.value {
                    Some(v) => {
                        let _ = write!(out, "<?{} {v}?>", pi.target);
                    }
                    None => {
                        let _ = write!(out, "<?{}?>", pi.target);
                    }
                }
            }
        }
        NodeType::Root => {}
    }
}

/// Reads a simple property's trimmed text from top-level `<rdf:Description>` nodes.
fn raw_text(descriptions: &[Node<'_, '_>], ns: &str, name: &str) -> Option<String> {
    for d in descriptions {
        if let Some(v) = d.attribute((ns, name)) {
            return Some(v.trim().to_string());
        }
        if let Some(e) = d.children().find(|c| c.has_tag_name((ns, name))) {
            return Some(
                e.attribute((RDF, "resource"))
                    .or_else(|| e.text())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            );
        }
    }
    None
}

/// Reads a list property's trimmed non-empty items from top-level
/// `<rdf:Description>` nodes (`None` if absent, `Some(vec![])` if present empty).
fn raw_list(descriptions: &[Node<'_, '_>], ns: &str, name: &str) -> Option<Vec<String>> {
    for d in descriptions {
        if let Some(v) = d.attribute((ns, name)) {
            let trimmed = v.trim();
            return Some(if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            });
        }
        if let Some(e) = d.children().find(|c| c.has_tag_name((ns, name))) {
            let array = e.children().find(|c| {
                c.is_element()
                    && c.tag_name().namespace() == Some(RDF)
                    && matches!(c.tag_name().name(), "Alt" | "Bag" | "Seq")
            });
            return Some(match array {
                Some(array) => array
                    .children()
                    .filter(|c| c.has_tag_name((RDF, "li")))
                    .map(|li| li.text().unwrap_or("").trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect(),
                None => {
                    let trimmed = e.text().unwrap_or("").trim();
                    if trimmed.is_empty() {
                        Vec::new()
                    } else {
                        vec![trimmed.to_string()]
                    }
                }
            });
        }
    }
    None
}

#[cfg(test)]
#[path = "sidecar_tests.rs"]
mod tests;
