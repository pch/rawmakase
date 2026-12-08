use super::Preset;
use crate::color::curve::ToneCurve;
use crate::xml::ns::{CRS, PHOTOSHOP, RAWMAKASE, RDF, XML};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, path::Path};
/// A preset's name and description, not settings.
const LABELS: [&str; 5] = ["Name", "Group", "ShortName", "SortName", "Description"];
/// Lightroom 18.5's empty point color selection: 19 values of -1.
fn is_empty_point_colors(node: roxmltree::Node<'_, '_>) -> bool {
    let values: Vec<_> = node
        .descendants()
        .filter(|n| n.has_tag_name((RDF, "li")))
        .filter_map(|n| n.text())
        .flat_map(|s| s.split(','))
        .collect();
    values.len() == 19 && values.iter().all(|v| v.trim().parse::<f32>() == Ok(-1.))
}
fn child_text(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    let child = node.children().find(|n| n.has_tag_name((CRS, name)))?;
    let item = child
        .descendants()
        .find(|n| n.has_tag_name((RDF, "li")) && n.attribute((XML, "lang")) == Some("x-default"))
        .or_else(|| child.descendants().find(|n| n.has_tag_name((RDF, "li"))));
    Some(
        item.and_then(|n| n.text())
            .or_else(|| child.text())
            .unwrap_or("")
            .trim()
            .to_string(),
    )
}
/// Outcome of inspecting an XMP packet for unapplied Camera Raw / Lightroom
/// develop settings (`crs:*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevelopXmp {
    /// The packet contains no `crs:*` develop settings (for example a
    /// descriptive-only sidecar, or metadata/label-only `crs:` tags). A
    /// sidecar with `Absent` allows falling back to embedded XMP.
    Absent,
    /// The packet carries unapplied `crs:*` develop settings.
    Present(String),
    /// The packet explicitly suppresses develop settings (`crs:HasSettings="False"`
    /// or `crs:AlreadyApplied="True"`). A sidecar with `Suppressed` must not
    /// fall back to embedded XMP develop settings.
    Suppressed,
}

/// Reads a simple scalar `crs:` attribute or text-only child element directly
/// from `description`.
fn crs_scalar<'a>(description: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    if let Some(attr) = description.attribute((CRS, name)) {
        return Some(attr);
    }
    description
        .children()
        .find(|n| {
            n.is_element()
                && n.tag_name().namespace() == Some(CRS)
                && n.tag_name().name() == name
                && !n.children().any(|c| c.is_element())
        })
        .and_then(|n| n.text())
        .map(str::trim)
}

fn parse_bool_flag(raw: Option<&str>) -> Option<bool> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    match s.to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

pub fn parse(path: &Path, text: &str) -> Result<Preset> {
    parse_inner(path, text, false)
}

/// Parses an XMP packet known to belong to a specific photo (for example a
/// sidecar beside the photo or embedded in it), applying photo-settings rules
/// even when the writer omitted `photoshop:SidecarForExtension`.
pub fn parse_photo_settings(path: &Path, text: &str) -> Result<Preset> {
    parse_inner(path, text, true)
}

/// Inspects `text` for unapplied Camera Raw / Lightroom develop settings
/// (`crs:*`) in a single XML parse.
///
/// Packets explicitly marked `crs:AlreadyApplied="True"` (such as
/// Lightroom-exported JPEGs/TIFFs whose edits are baked into the pixels) or
/// `crs:HasSettings="False"` return [`DevelopXmp::Suppressed`] before parsing
/// curves, looks, or local edits. Packets with no `crs:*` description or only
/// metadata/empty/skipped `crs:*` elements return [`DevelopXmp::Absent`].
/// Malformed `crs:*` data on an active packet returns an error.
pub fn extract_develop_xmp(text: &str) -> Result<DevelopXmp> {
    ensure!(
        text.len() <= super::sidecar::MAX_SIDECAR_BYTES,
        "XMP file too large"
    );
    let (normalized, repaired) = repair_duplicate_group_close(text);
    let doc = roxmltree::Document::parse(&normalized)?;
    let Some(description) = find_crs_description(&doc) else {
        return Ok(DevelopXmp::Absent);
    };
    if parse_bool_flag(crs_scalar(description, "AlreadyApplied")) == Some(true)
        || parse_bool_flag(crs_scalar(description, "HasSettings")) == Some(false)
    {
        return Ok(DevelopXmp::Suppressed);
    }
    let preset = parse_description(Path::new("sidecar.xmp"), description, repaired, true)?;
    let has_settings = super::boolean(&preset.settings, "HasSettings")
        .ok()
        .flatten()
        == Some(true)
        || super::boolean(&preset.settings, "HasCrop").ok().flatten() == Some(true)
        || !preset.curves.is_empty()
        || !preset.look.is_empty()
        || !preset.local.is_empty()
        || !preset.blockers.is_empty()
        || preset.settings.keys().any(|k| !super::is_metadata_key(k));
    if has_settings {
        Ok(DevelopXmp::Present(
            text.trim_start_matches('\u{feff}').trim().to_string(),
        ))
    } else {
        Ok(DevelopXmp::Absent)
    }
}

/// Whether `xmp` is named as a sidecar beside `photo`: `<photo>.xmp` for any
/// format, or `<stem>.xmp` when `photo` is a RAW file (case-insensitive).
pub fn is_sidecar_for_photo(xmp: &Path, photo: &Path) -> bool {
    let (Some(xmp_name), Some(photo_name)) = (
        xmp.file_name().and_then(|n| n.to_str()),
        photo.file_name().and_then(|n| n.to_str()),
    ) else {
        return false;
    };
    let Some(base) = xmp_name
        .strip_suffix(".xmp")
        .or_else(|| xmp_name.strip_suffix(".XMP"))
        .or_else(|| {
            xmp_name
                .len()
                .checked_sub(4)
                .filter(|&i| {
                    xmp_name.is_char_boundary(i) && xmp_name[i..].eq_ignore_ascii_case(".xmp")
                })
                .map(|i| &xmp_name[..i])
        })
    else {
        return false;
    };
    fn norm_parent(p: &Path) -> &Path {
        match p.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        }
    }
    let (pa, pb) = (norm_parent(xmp), norm_parent(photo));
    let same_dir = pa == pb
        || matches!(
            (std::fs::canonicalize(pa), std::fs::canonicalize(pb)),
            (Ok(ca), Ok(cb)) if ca == cb
        );
    if !same_dir {
        return false;
    }
    if base.eq_ignore_ascii_case(photo_name) {
        return true;
    }
    if crate::storage::is_raw(photo)
        && let Some(stem) = photo.file_stem().and_then(|s| s.to_str())
    {
        return base.eq_ignore_ascii_case(stem);
    }
    false
}

/// Repairs consecutive duplicate `</crs:Group>` closing tags found in one
/// malformed preset collection without modifying the source file.
fn repair_duplicate_group_close(text: &str) -> (String, bool) {
    let mut normalized = String::with_capacity(text.len());
    let mut previous = "";
    let mut repaired = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "</crs:Group>" && previous == trimmed {
            repaired = true;
            continue;
        }
        normalized.push_str(line);
        normalized.push('\n');
        previous = trimmed;
    }
    (normalized, repaired)
}

fn find_crs_description<'a>(doc: &'a roxmltree::Document<'a>) -> Option<roxmltree::Node<'a, 'a>> {
    doc.descendants().find(|n| {
        n.has_tag_name((RDF, "Description"))
            && (n.attributes().any(|a| a.namespace() == Some(CRS))
                || n.children().any(|c| c.tag_name().namespace() == Some(CRS)))
            && n.parent().is_some_and(|p| p.has_tag_name((RDF, "RDF")))
    })
}

fn parse_inner(path: &Path, text: &str, force_sidecar: bool) -> Result<Preset> {
    ensure!(
        text.len() <= super::sidecar::MAX_SIDECAR_BYTES,
        "XMP file too large"
    );
    let (normalized, repaired) = repair_duplicate_group_close(text);
    let doc = roxmltree::Document::parse(&normalized)?;
    let description = find_crs_description(&doc).context("No top-level XMP description")?;
    let preset = parse_description(path, description, repaired, force_sidecar)?;
    ensure!(
        !preset.settings.is_empty()
            || !preset.curves.is_empty()
            || (force_sidecar
                && (!preset.local.is_empty()
                    || !preset.look.is_empty()
                    || !preset.blockers.is_empty())),
        "No camera settings"
    );
    Ok(preset)
}

fn parse_description(
    path: &Path,
    description: roxmltree::Node<'_, '_>,
    repaired: bool,
    force_sidecar: bool,
) -> Result<Preset> {
    let sidecar = force_sidecar
        || description
            .attribute((PHOTOSHOP, "SidecarForExtension"))
            .is_some();
    let mut settings: BTreeMap<_, _> = description
        .attributes()
        .filter(|a| a.namespace() == Some(CRS))
        .map(|a| (a.name().to_string(), a.value().to_string()))
        .collect();
    // RAWmakase's own settings, under their prefix so no Camera Raw name meets them,
    // as attributes or as elements holding their value, in this description or
    // another of the same subject (ExifTool writes each namespace in its own).
    let about = description.attribute((RDF, "about")).unwrap_or("");
    for d in description
        .parent()
        .into_iter()
        .flat_map(|rdf| rdf.children())
        .filter(|n| n.has_tag_name((RDF, "Description")))
        .filter(|n| n.attribute((RDF, "about")).unwrap_or("") == about)
    {
        settings.extend(
            d.attributes()
                .filter(|a| a.namespace() == Some(RAWMAKASE))
                .map(|a| {
                    (
                        format!("{}{}", super::RAWMAKASE_PREFIX, a.name()),
                        a.value().to_string(),
                    )
                }),
        );
        settings.extend(
            d.children()
                .filter(|n| n.is_element() && n.tag_name().namespace() == Some(RAWMAKASE))
                .filter(|n| !n.children().any(|c| c.is_element()))
                .map(|n| {
                    (
                        format!("{}{}", super::RAWMAKASE_PREFIX, n.tag_name().name()),
                        n.text().unwrap_or("").trim().to_string(),
                    )
                }),
        );
    }
    let mut curves = BTreeMap::new();
    let mut blockers = Vec::new();
    let mut look = String::new();
    let mut local = BTreeMap::new();
    for node in description
        .children()
        .filter(|n| n.is_element() && n.tag_name().namespace() == Some(CRS))
    {
        let name = node.tag_name().name();
        if !node.children().any(|n| n.is_element())
            && !LABELS.contains(&name)
            && !matches!(name, "Look" | "PointColors" | "ColorVariance")
            && let Some(text) = node.text()
        {
            settings.insert(name.to_string(), text.trim().to_string());
            continue;
        }
        if [
            "ToneCurve",
            "ToneCurveRed",
            "ToneCurveGreen",
            "ToneCurveBlue",
            "ToneCurvePV2012",
            "ToneCurvePV2012Red",
            "ToneCurvePV2012Green",
            "ToneCurvePV2012Blue",
        ]
        .contains(&name)
        {
            let mut points = Vec::new();
            for item in node.descendants().filter(|n| n.has_tag_name((RDF, "li"))) {
                let v = item
                    .text()
                    .context("Empty curve point")?
                    .split(',')
                    .map(|s| s.trim().parse::<f32>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                ensure!(v.len() == 2, "Invalid curve point");
                points.push([v[0] / 255., v[1] / 255.]);
            }
            let curve = ToneCurve {
                points,
                smooth: true,
                natural: true,
            };
            curve.validate()?;
            curves.insert(name.to_string(), curve);
        } else if super::local::KEYS.contains(&name) {
            let value = super::local::Node::from_xml(node);
            if !value.is_empty() {
                local.insert(name.to_string(), value);
            }
        } else if name == "Look" {
            let d = node
                .descendants()
                .find(|n| n.has_tag_name((RDF, "Description")))
                .unwrap_or(node);
            look = d
                .attribute((CRS, "Name"))
                .map(str::to_string)
                .or_else(|| child_text(d, "Name"))
                .unwrap_or_default();
            if let Some(amount) = d
                .attribute((CRS, "Amount"))
                .map(str::to_string)
                .or_else(|| child_text(d, "Amount"))
            {
                let amount = super::look::LookAmount::parse(&amount)?;
                settings.insert(super::look::SETTING.into(), amount.0.to_string());
            }
            if let Some(uuid) = d
                .attribute((CRS, "UUID"))
                .map(str::to_string)
                .or_else(|| child_text(d, "UUID"))
                .filter(|_| !look.is_empty())
            {
                settings.insert("RAWmakaseLookUUID".into(), uuid);
            }
            if let Some(parameters) = d
                .children()
                .find(|n| n.has_tag_name((CRS, "Parameters")))
                .filter(|_| !look.is_empty())
            {
                let parameters = parameters
                    .descendants()
                    .find(|n| n.has_tag_name((RDF, "Description")))
                    .unwrap_or(parameters);
                let flag = parameters
                    .attribute((CRS, "ConvertToGrayscale"))
                    .map(str::to_string)
                    .or_else(|| child_text(parameters, "ConvertToGrayscale"));
                settings.insert(
                    super::look::GRAYSCALE.into(),
                    super::look::grayscale(flag.as_deref()).into(),
                );
            }
        } else if name == "Preset" && sidecar {
            // In a photo sidecar, the nested preset-amount record is provenance.
            // The resolved top-level edits (including curves) remain authoritative.
        } else if matches!(name, "PointColors" | "ColorVariance") {
            // Lightroom writes an empty selection as 19 values of -1 (and a variance
            // of -50); `apply` reads both as no swatches.
            let items: Vec<_> = node
                .descendants()
                .filter(|n| n.has_tag_name((RDF, "li")))
                .map(|n| n.text().unwrap_or("").trim().to_string())
                .collect();
            let empty = name == "PointColors" && is_empty_point_colors(node);
            let value = if empty {
                String::new()
            } else {
                items.join("; ")
            };
            settings.insert(name.to_string(), value);
        } else if name == "FilterList" {
            blockers.extend(super::filter_list::read(node, &mut settings));
            // AI Denoise belongs to a photo's settings: presets do not carry it.
            if !sidecar && settings.remove(super::filter_list::AI_DENOISE).is_some() {
                blockers.push("Enhance (Denoise) is not carried by presets".into());
            }
        } else if !LABELS.contains(&name) {
            blockers.push(format!("Unsupported structured setting: {name}"));
        }
    }
    let name = child_text(description, "Name")
        .filter(|s| !s.is_empty())
        .or_else(|| settings.get("Name").cloned())
        .unwrap_or_else(|| {
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    let fallback = path
        .parent()
        .and_then(|p| p.file_name())
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let group = child_text(description, "Group")
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback);
    let id = path.to_string_lossy().to_string();
    let mut notes = Vec::new();
    if repaired {
        notes.push("Recovered duplicated XML Group closing tag; original file unchanged".into());
    }
    Ok(Preset {
        photo_settings: sidecar,
        id,
        name,
        group,
        path: path.to_path_buf(),
        settings,
        curves,
        look,
        blockers,
        notes,
        local,
        builtin: false,
    })
}
