//! Lightroom's filters (`crs:FilterList`): today the Enhance filter (Raw Details,
//! Super Resolution and Denoise). Denoise alone imports as AI Denoise at its Amount,
//! and Super Resolution (`SuperResolution="2/1"`, with or without `Details="True"`)
//! imports as AI Upscale (both in a photo's settings, not a preset); Raw Details alone
//! and Enhance whose result Camera Raw flattened into the image are not rendered.
//!
//! Each filter names its `Table_<id>` with `CompressedSettings`. XMP stores the
//! table on the photo or preset description. A Lightroom catalog stores it on
//! the filter itself. Both encode a 16-byte header (its last word the length
//! of the rest) and an XMP packet of Camera Raw settings. A filter whose settings are
//! all at rest renders nothing; Denoise alone (`Denoise="True"`, `DenoiseLumaAmount`
//! 0–100, as Camera Raw 18.7 writes it) becomes [`AI_DENOISE`]; Super Resolution
//! (`SuperResolution="2/1"`, `Denoise="False"`) becomes [`AI_UPSCALE`]; any other is a
//! blocker naming what it needs.
use super::local::Node;
use crate::xml::ns::{CRS, RDF};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The setting a Denoise-only Enhance filter leaves for `apply`: its Amount, 0–100.
pub(crate) const AI_DENOISE: &str = "RAWmakaseAiDenoise";
/// The setting a 2× Super Resolution Enhance filter leaves for `apply`: `"1"`.
pub(crate) const AI_UPSCALE: &str = "RAWmakaseAiUpscale";

/// What an Enhance filter's settings ask for.
#[derive(Debug, PartialEq)]
enum Enhance {
    /// Everything at rest: nothing to render.
    Rest,
    /// Denoise alone, at this Amount (0–100).
    Denoise(f32),
    /// 2× Super Resolution (with or without Raw Details), importing as AI Upscale.
    Upscale,
    /// A single Enhance table combining both Denoise and Super Resolution: clears
    /// both settings and keeps the conflict sticky across the rest of the photo.
    Conflict(String),
    /// What RAWmakase cannot render, for the user.
    Blocker(String),
}

/// The blockers of a `crs:FilterList` element. The `Table_<id>` settings its
/// filters name are taken out of `settings`: they belong to the filter.
///
/// `state` is shared across every `crs:FilterList` element on the same photo so
/// splitting Denoise and Super Resolution across multiple nodes still keeps the
/// conflict sticky.
pub(super) fn read(
    node: roxmltree::Node<'_, '_>,
    settings: &mut BTreeMap<String, String>,
    state: &mut EnhanceState,
) -> Vec<String> {
    let mut blockers = Vec::new();
    for child in node.children().filter(|n| n.is_element()) {
        if !child.has_tag_name((CRS, "Filters")) {
            blockers.push(format!(
                "Unsupported Lightroom filter list entry: {}",
                child.tag_name().name()
            ));
            continue;
        }
        let filters = child
            .children()
            .filter(|n| n.is_element())
            .flat_map(|seq| seq.children().filter(|n| n.is_element()));
        for filter in filters {
            // On the list item itself (Camera Raw's presets), or on the description
            // nested in it (Camera Raw's photo sidecars).
            let id = filter.attribute((CRS, "CompressedSettings")).or_else(|| {
                filter
                    .children()
                    .filter(|n| n.has_tag_name((RDF, "Description")))
                    .find_map(|d| d.attribute((CRS, "CompressedSettings")))
            });
            let Some(id) = id else {
                blockers.push("Lightroom filter without settings is not supported".into());
                continue;
            };
            let key = format!("Table_{id}");
            if state.tables.contains(&key) {
                continue;
            }
            let Some(text) = settings.remove(&key) else {
                blockers.push(format!("Lightroom filter settings {key} are missing"));
                continue;
            };
            read_table(&text, settings, state, &mut blockers);
            state.tables.insert(key);
        }
    }
    blockers
}

/// A catalog's `FilterList` is a Lua record, or an empty table when no filters apply.
pub(crate) fn read_lua(text: &str, settings: &mut BTreeMap<String, String>) -> Vec<String> {
    let mut list = match Node::from_lua(text) {
        Ok(Node::List(items)) if items.is_empty() => return Vec::new(),
        Ok(Node::Record(list)) => list,
        _ => return vec!["Malformed Lightroom FilterList".into()],
    };
    let Some(Node::List(filters)) = list.remove("Filters") else {
        return vec!["Lightroom FilterList is missing a valid Filters list".into()];
    };
    let mut warnings: Vec<_> = list
        .keys()
        .map(|key| format!("Unsupported Lightroom filter list entry: {key}"))
        .collect();
    let mut state = EnhanceState::default();
    for filter in filters {
        match lua_table(&filter) {
            Ok(text) => read_table(text, settings, &mut state, &mut warnings),
            Err(e) => warnings.push(e.to_string()),
        }
    }
    warnings
}

fn lua_table(filter: &Node) -> Result<&str> {
    let name = filter
        .text("Name")
        .context("Lightroom filter without a name")?;
    ensure!(name == "Enhance", "Unsupported Lightroom filter: {name}");
    let id = filter
        .text("CompressedSettings")
        .filter(|id| !id.is_empty())
        .context("Lightroom filter without settings is not supported")?;
    filter
        .text(&format!("Table_{id}"))
        .context("Lightroom Enhance filter settings are missing")
}

/// Tracks Enhance filters seen across a whole photo's `FilterList`s so a
/// conflicted list carrying both Denoise and Super Resolution never re-enables
/// either one on a later entry and emits the conflict blocker once.
#[derive(Default)]
pub(super) struct EnhanceState {
    saw_denoise: bool,
    saw_upscale: bool,
    conflicted: bool,
    /// Content-addressed `Table_<id>` keys already consumed across earlier
    /// `<crs:FilterList>` nodes of the same photo.
    tables: BTreeSet<String>,
}

fn read_table(
    text: &str,
    settings: &mut BTreeMap<String, String>,
    state: &mut EnhanceState,
    blockers: &mut Vec<String>,
) {
    apply_enhance(active(text), settings, state, blockers);
}

fn apply_enhance(
    enhance: Result<Enhance>,
    settings: &mut BTreeMap<String, String>,
    state: &mut EnhanceState,
    blockers: &mut Vec<String>,
) {
    match enhance {
        Ok(Enhance::Rest) => {}
        Ok(Enhance::Denoise(amount)) => {
            state.saw_denoise = true;
            if state.conflicted {
                return;
            }
            if state.saw_upscale || settings.remove(AI_UPSCALE).is_some() {
                state.conflicted = true;
                settings.remove(AI_DENOISE);
                settings.remove(AI_UPSCALE);
                blockers.push("Enhance (Denoise, Super Resolution) is not supported".into());
            } else {
                settings.insert(AI_DENOISE.into(), amount.to_string());
            }
        }
        Ok(Enhance::Upscale) => {
            state.saw_upscale = true;
            if state.conflicted {
                return;
            }
            if state.saw_denoise || settings.remove(AI_DENOISE).is_some() {
                state.conflicted = true;
                settings.remove(AI_DENOISE);
                settings.remove(AI_UPSCALE);
                blockers.push("Enhance (Denoise, Super Resolution) is not supported".into());
            } else {
                settings.insert(AI_UPSCALE.into(), "1".into());
            }
        }
        Ok(Enhance::Conflict(why)) => {
            state.saw_denoise = true;
            state.saw_upscale = true;
            settings.remove(AI_DENOISE);
            settings.remove(AI_UPSCALE);
            if !state.conflicted {
                state.conflicted = true;
                blockers.push(why);
            }
        }
        Ok(Enhance::Blocker(why)) => blockers.push(why),
        Err(e) => blockers.push(format!("Unreadable Lightroom filter settings: {e:#}")),
    }
}

/// What a filter's settings ask for.
fn active(text: &str) -> Result<Enhance> {
    let data = rawmakase_model::camera_profiles::table_bytes(text)?;
    ensure!(data.len() >= 16, "truncated header");
    let length = u32::from_le_bytes(data[12..16].try_into()?) as usize;
    ensure!(length == data.len() - 16, "invalid length");
    classify(std::str::from_utf8(&data[16..])?.trim_end_matches('\0'))
}

/// [`active`] for a filter's decoded XMP packet.
fn classify(packet: &str) -> Result<Enhance> {
    let doc = roxmltree::Document::parse(packet)?;
    // Every description: XMP may spread one subject's settings over several;
    // preserve first-seen key order while letting later descriptions or element
    // overrides supersede earlier values cleanly without sticky latches.
    let mut values: Vec<(&str, &str)> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    let mut set_value = |k, v| {
        if let Some(&pos) = index.get(k) {
            values[pos].1 = v;
        } else {
            index.insert(k, values.len());
            values.push((k, v));
        }
    };
    for d in doc
        .descendants()
        .filter(|n| n.has_tag_name((RDF, "Description")))
    {
        for a in d.attributes().filter(|a| a.namespace() == Some(CRS)) {
            set_value(a.name(), a.value().trim());
        }
        for n in d
            .children()
            .filter(|n| n.is_element() && n.tag_name().namespace() == Some(CRS))
        {
            set_value(n.tag_name().name(), n.text().unwrap_or("").trim());
        }
    }
    // An absent switch is off, as in Camera Raw, but a filter naming none of them
    // isn't known to be an Enhance filter at rest.
    ensure!(
        values
            .iter()
            .any(|(key, _)| matches!(*key, "Details" | "SuperResolution" | "Denoise")),
        "no Enhance settings"
    );
    let parse_bool = |v: &str| {
        if v.eq_ignore_ascii_case("True") {
            Some(true)
        } else if v.eq_ignore_ascii_case("False") {
            Some(false)
        } else {
            None
        }
    };
    let mut enhance = Vec::new();
    let mut unknown = Vec::new();
    let mut amount = None;
    let mut baked = false;
    let mut super_res_2x = false;
    let mut denoise = false;
    for (key, value) in values {
        match key {
            "Details" => match parse_bool(value) {
                Some(true) => enhance.push("Raw Details"),
                Some(false) => {}
                None => unknown.push(key),
            },
            "SuperResolution" if value == "2/1" => {
                super_res_2x = true;
                enhance.push("Super Resolution");
            }
            "SuperResolution" if value == "1/1" => {}
            "SuperResolution" => enhance.push("Super Resolution"),
            "Denoise" => match parse_bool(value) {
                Some(true) => {
                    denoise = true;
                    enhance.push("Denoise");
                }
                Some(false) => {}
                None => unknown.push(key),
            },
            // Denoise's strength, which does nothing while Denoise is off.
            "DenoiseLumaAmount" => amount = value.parse::<f32>().ok(),
            // Camera Raw flattened an earlier AI result into the image: not a setting
            // RAWmakase can redo.
            "UpstreamWasBaked" => match parse_bool(value) {
                Some(v) => baked = v,
                None => unknown.push(key),
            },
            // Lightroom Classic also writes this switch for ordinary RAW Denoise.
            "UseNonRawDenoise" if parse_bool(value) == Some(false) => {}
            _ => unknown.push(key),
        }
    }
    Ok(if !unknown.is_empty() {
        Enhance::Blocker(format!(
            "Unsupported Lightroom filter settings: {}",
            unknown.join(", ")
        ))
    } else if baked {
        Enhance::Blocker("Enhance with flattened AI settings is not supported".into())
    } else if super_res_2x && !denoise {
        Enhance::Upscale
    } else if super_res_2x && denoise {
        Enhance::Conflict(format!("Enhance ({}) is not supported", enhance.join(", ")))
    } else if enhance == ["Denoise"] {
        match amount.filter(|a| a.is_finite() && (0. ..=100.).contains(a)) {
            Some(amount) => Enhance::Denoise(amount),
            None => Enhance::Blocker("Enhance (Denoise) without a valid amount".into()),
        }
    } else if !enhance.is_empty() {
        Enhance::Blocker(format!("Enhance ({}) is not supported", enhance.join(", ")))
    } else {
        Enhance::Rest
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(attrs: &str) -> String {
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description xmlns:crs="{CRS}" {attrs}/></rdf:RDF></x:xmpmeta>"#
        )
    }
    #[test]
    fn each_enhance_setting_is_named() -> Result<()> {
        let rest = r#"crs:Details="False" crs:SuperResolution="1/1" crs:Denoise="False" crs:DenoiseLumaAmount="50""#;
        assert_eq!(classify(&packet(rest))?, Enhance::Rest);
        let denoise = r#"crs:Denoise="True" crs:DenoiseLumaAmount="40" crs:UpstreamWasBaked="False" crs:UseNonRawDenoise="False""#;
        assert_eq!(classify(&packet(denoise))?, Enhance::Denoise(40.));
        // 2× Super Resolution imports as AI Upscale whether Details is False or True.
        assert_eq!(
            classify(&packet(r#"crs:SuperResolution="2/1""#))?,
            Enhance::Upscale
        );
        assert_eq!(
            classify(&packet(
                r#"crs:Details="True" crs:SuperResolution="2/1" crs:Denoise="False" crs:UpstreamWasBaked="False""#
            ))?,
            Enhance::Upscale
        );
        for (attrs, expected) in [
            (
                r#"crs:Denoise="True" crs:DenoiseLumaAmount="40" crs:UseNonRawDenoise="True""#,
                "Unsupported Lightroom filter settings: UseNonRawDenoise",
            ),
            (
                r#"crs:Details="True""#,
                "Enhance (Raw Details) is not supported",
            ),
            (
                r#"crs:Denoise="True""#,
                "Enhance (Denoise) without a valid amount",
            ),
            (
                r#"crs:Denoise="True" crs:DenoiseLumaAmount="150""#,
                "Enhance (Denoise) without a valid amount",
            ),
            (
                r#"crs:Denoise="True" crs:DenoiseLumaAmount="50" crs:UpstreamWasBaked="True""#,
                "Enhance with flattened AI settings is not supported",
            ),
            (
                r#"crs:SuperResolution="2/1" crs:UpstreamWasBaked="True""#,
                "Enhance with flattened AI settings is not supported",
            ),
            (
                r#"crs:SuperResolution="3/1""#,
                "Enhance (Super Resolution) is not supported",
            ),
            (
                r#"crs:Details="True" crs:Denoise="True""#,
                "Enhance (Raw Details, Denoise) is not supported",
            ),
            (
                r#"crs:Denoise="False" crs:ReflectionRemoval="True""#,
                "Unsupported Lightroom filter settings: ReflectionRemoval",
            ),
        ] {
            assert_eq!(
                classify(&packet(attrs))?,
                Enhance::Blocker(expected.into()),
                "{attrs}"
            );
        }
        assert_eq!(
            classify(&packet(
                r#"crs:SuperResolution="2/1" crs:Denoise="True" crs:DenoiseLumaAmount="50""#
            ))?,
            Enhance::Conflict("Enhance (Super Resolution, Denoise) is not supported".into()),
        );
        // A filter with no settings, or only Denoise's strength, is not known to be
        // neutral.
        assert!(classify(&packet("")).is_err());
        assert!(classify(&packet(r#"crs:DenoiseLumaAmount="50""#)).is_err());
        // Settings in a second description of the subject count too.
        let split = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description xmlns:crs="{CRS}" crs:Details="False" crs:SuperResolution="1/1"/><rdf:Description xmlns:crs="{CRS}" crs:Denoise="True"/></rdf:RDF></x:xmpmeta>"#
        );
        assert_eq!(
            classify(&split)?,
            Enhance::Blocker("Enhance (Denoise) without a valid amount".into())
        );
        Ok(())
    }

    /// Camera Raw 18.7's own Enhance tables for Denoise at 25, 50 and 100, as it wrote
    /// them on 2026-11-02 (the same at every Amount across five cameras and a DNG): the
    /// Amount comes through as AI Denoise's.
    #[test]
    fn camera_raws_denoise_tables_import_as_their_amount() -> Result<()> {
        for (table, amount) in [(DENOISE_25, 25.), (DENOISE_50, 50.), (DENOISE_100, 100.)] {
            assert_eq!(active(table)?, Enhance::Denoise(amount));
            let lua = r#"s = { AllowFilters = 1, FilterList = { Filters = { {
                Name = "Enhance", CompressedSettings = "A", Table_A = "TABLE",
                Title = "$$$/CRaw/Filter/Title/Denoise=Denoise",
                ShouldDeleteImagesDueToUpstream = true, Images = { { BlendParams = { 0, 1 } } }
            } } } }"#
                .replace("TABLE", table);
            let (r, warnings) =
                crate::lr_develop::convert_develop(&lua, &Default::default(), &[], None)?;
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(r.ai_denoise.enabled);
            assert_eq!(r.ai_denoise.amount, amount / 100.);
        }
        Ok(())
    }

    /// Camera Raw 19.0.1 / Lightroom Classic 16.0.1 Super Resolution table
    /// (`Table_A0F7710F5E380FEBD226974D8C53114D`): imports as AI Upscale for both
    /// RAW and rendered files in XMP sidecars and catalog Lua, refuses presets, and
    /// rejects multi-filter combinations with Denoise.
    #[test]
    fn camera_raws_super_resolution_table_imports_as_ai_upscale() -> Result<()> {
        assert_eq!(active(SUPER_RESOLUTION_2X)?, Enhance::Upscale);
        let lua = r#"s = { AllowFilters = 1, FilterList = { Filters = { {
            Name = "Enhance", CompressedSettings = "A0F7710F5E380FEBD226974D8C53114D",
            Table_A0F7710F5E380FEBD226974D8C53114D = "TABLE",
            Title = "$$$/CRaw/Filter/Title/SuperResolution=Super Resolution",
            ShouldDeleteImagesDueToUpstream = true, Images = { { Opacity = "1,1" } }
        } } } }"#
            .replace("TABLE", SUPER_RESOLUTION_2X);
        // RAW and rendered files both import AI Upscale cleanly.
        for source in [
            crate::camera_data::Source::Raw,
            crate::camera_data::Source::Rendered,
        ] {
            let m = crate::camera_data::Metadata {
                source,
                ..Default::default()
            };
            let (r, warnings) = crate::lr_develop::convert_develop(&lua, &m, &[], None)?;
            assert!(warnings.is_empty(), "{source:?}: {warnings:?}");
            assert!(r.ai_upscale.enabled, "{source:?}");
            assert!(!r.ai_denoise.enabled, "{source:?}");
            assert!(r.validate().is_ok());
        }
        // XMP sidecar import.
        let sidecar = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}">
            <rdf:Description xmlns:crs="{CRS}" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
                photoshop:SidecarForExtension="CR2"
                crs:Table_A0F7710F5E380FEBD226974D8C53114D="{SUPER_RESOLUTION_2X}"
                crs:AllowFilters="1" crs:HasSettings="True">
              <crs:FilterList rdf:parseType="Resource">
                <crs:Filters><rdf:Seq><rdf:li>
                  <rdf:Description crs:Name="Enhance" crs:CompressedSettings="A0F7710F5E380FEBD226974D8C53114D"/>
                </rdf:li></rdf:Seq></crs:Filters>
              </crs:FilterList>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let parsed = crate::xmp::parse(std::path::Path::new("photo.xmp"), &sidecar)?;
        assert!(parsed.blockers.is_empty(), "{:?}", parsed.blockers);
        let mut base = crate::model::recipe::Recipe::default();
        base.ai_denoise.enabled = true;
        let applied = parsed.apply(
            &base,
            &Default::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert!(applied.ai_upscale.enabled);
        assert!(!applied.ai_denoise.enabled);
        assert!(applied.validate().is_ok());

        // Presets reject Super Resolution.
        let preset_xml = sidecar.replace(r#"photoshop:SidecarForExtension="CR2""#, "");
        let parsed_preset = crate::xmp::parse(std::path::Path::new("preset.xmp"), &preset_xml)?;
        assert_eq!(
            parsed_preset.blockers,
            ["Enhance (Super Resolution) is not carried by presets"]
        );

        // Multi-filter FilterList carrying both Denoise and Super Resolution is blocked,
        // even with a third Enhance entry that would otherwise re-enable one.
        let both_lua = r#"s = { AllowFilters = 1, FilterList = { Filters = {
            { Name = "Enhance", CompressedSettings = "A", Table_A = "DENOISE" },
            { Name = "Enhance", CompressedSettings = "B", Table_B = "SR" },
            { Name = "Enhance", CompressedSettings = "C", Table_C = "SR" }
        } } }"#
            .replace("DENOISE", DENOISE_50)
            .replace("SR", SUPER_RESOLUTION_2X);
        let (r, warnings) =
            crate::lr_develop::convert_develop(&both_lua, &Default::default(), &[], None)?;
        assert!(!r.ai_denoise.enabled && !r.ai_upscale.enabled);
        assert_eq!(
            warnings,
            ["Enhance (Denoise, Super Resolution) is not supported"]
        );

        // Combined Enhance table (Denoise + Super Resolution in one table) followed
        // by a standalone Super Resolution table keeps both disabled.
        let mut settings = BTreeMap::new();
        let mut state = EnhanceState::default();
        let mut warnings = Vec::new();
        let combined = classify(&packet(
            r#"crs:Denoise="True" crs:DenoiseLumaAmount="50" crs:SuperResolution="2/1""#,
        ));
        apply_enhance(combined, &mut settings, &mut state, &mut warnings);
        apply_enhance(
            active(SUPER_RESOLUTION_2X),
            &mut settings,
            &mut state,
            &mut warnings,
        );
        assert!(!settings.contains_key(AI_DENOISE));
        assert!(!settings.contains_key(AI_UPSCALE));
        assert_eq!(
            warnings,
            ["Enhance (Denoise, Super Resolution) is not supported"]
        );

        // Split across multiple `crs:FilterList` nodes in one photo sidecar: conflict
        // state persists across nodes so a third node cannot re-enable AI Upscale.
        let split_sidecar = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}">
            <rdf:Description xmlns:crs="{CRS}" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
              photoshop:SidecarForExtension="CR2" crs:Version="15.0"
              crs:Table_A="{DENOISE_50}" crs:Table_B="{SUPER_RESOLUTION_2X}" crs:Table_C="{SUPER_RESOLUTION_2X}">
              <crs:FilterList><crs:Filters><rdf:Seq><rdf:li><rdf:Description crs:CompressedSettings="A"/></rdf:li></rdf:Seq></crs:Filters></crs:FilterList>
              <crs:FilterList><crs:Filters><rdf:Seq><rdf:li><rdf:Description crs:CompressedSettings="B"/></rdf:li></rdf:Seq></crs:Filters></crs:FilterList>
              <crs:FilterList><crs:Filters><rdf:Seq><rdf:li><rdf:Description crs:CompressedSettings="C"/></rdf:li></rdf:Seq></crs:Filters></crs:FilterList>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let parsed_split = crate::xmp::parse(std::path::Path::new("split.xmp"), &split_sidecar)?;
        assert!(!parsed_split.ai_upscale());
        assert!(parsed_split.ai_denoise_amount().is_none());
        assert_eq!(
            parsed_split.blockers,
            ["Enhance (Denoise, Super Resolution) is not supported"]
        );

        // Two `<crs:FilterList>` nodes referencing the same content-addressed
        // `Table_<id>` must not emit a spurious missing-table blocker.
        let shared_table_sidecar = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}">
            <rdf:Description xmlns:crs="{CRS}" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
              photoshop:SidecarForExtension="CR2" crs:Version="15.0"
              crs:Table_A0F7710F5E380FEBD226974D8C53114D="{SUPER_RESOLUTION_2X}">
              <crs:FilterList><crs:Filters><rdf:Seq><rdf:li><rdf:Description crs:CompressedSettings="A0F7710F5E380FEBD226974D8C53114D"/></rdf:li></rdf:Seq></crs:Filters></crs:FilterList>
              <crs:FilterList><crs:Filters><rdf:Seq><rdf:li><rdf:Description crs:CompressedSettings="A0F7710F5E380FEBD226974D8C53114D"/></rdf:li></rdf:Seq></crs:Filters></crs:FilterList>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let parsed_shared =
            crate::xmp::parse(std::path::Path::new("shared.xmp"), &shared_table_sidecar)?;
        assert!(parsed_shared.ai_upscale());
        assert!(
            parsed_shared.blockers.is_empty(),
            "{:?}",
            parsed_shared.blockers
        );

        // Element override superseding an attribute does not latch SuperResolution="2/1",
        // and invalid boolean syntax is rejected as an unsupported setting.
        let overridden = format!(
            r#"<rdf:RDF xmlns:rdf="{RDF}">
            <rdf:Description xmlns:crs="{CRS}" crs:SuperResolution="2/1" crs:Denoise="False">
              <crs:SuperResolution>1/1</crs:SuperResolution>
            </rdf:Description></rdf:RDF>"#
        );
        assert_eq!(classify(&overridden)?, Enhance::Rest);
        assert!(matches!(
            classify(&packet(r#"crs:SuperResolution="2/1" crs:Details="bogus""#))?,
            Enhance::Blocker(msg) if msg.contains("Details")
        ));
        Ok(())
    }
    const SUPER_RESOLUTION_2X: &str = "U5000pY/cq'KcVfG'+7/!ZTkT{DIRK3Szw9FFP=:rIbH7.l]-L5uMl:u9sEB'h2A+EY6$}@%Y-j'^woHb..DVNT!]d/A:=SmOZDio3{t:8i)^7)@l!*`68NK'.E.zKWMY:3odz7BF@Cp2oNveTq+b76lcv4N@'mtyIzPWKvAwu7k1bXlS1'=HnlQ?:vL4vK3cRkURi8Vk`L9nJD9|o9b3S.r0[I/(2qw^zviNfyy+2KpJ*)Cs6Cc/?r4$btHOIP=J)^I*eBZX)]n0@:8I+jr6xie@d0=vKckyZOy8gj?wAtl#CgSf0hpQRLj|84?1ry`S#M:}E)K]fV|)`scjZ(|cx+piZ=EdZi0IeCtf|0M{T@(6}3Bq-*0L9PuZF8";
    const DENOISE_25: &str = "n5000pY/cq'KcVfG'+7/!ZTkTS.KRK4Vzw91n@]ow}y^8.l]-Lr*jLtj!J|Xw8U]Aaif/EP2M)enDg5(/uI05F}^odCGiBhbn]%kts6QKHn'%0[CEbje6(/5hX:DNXvLr:[?VY:xf'T+.YV6.+SGn]@Ek@2$*yZh5SoQ*@9)D?LjOeBYa%S{#uxn-s^[SsL.1]q3=o9e)mrP4/NuQreO.`yOFYa?%dv?5rxEG=Ym|*P9mY}gGkIDhCGXnoY'xmd#GC+jRIIdt)7uh3vKrZLKn$=hjRk(-rVp4[|uGG.q}8gEKS5'[TJhfzO7yKoTqM4aLtvCS4FJ4NaE!v/L3n:pXgXg:H-a?8CbDCoLbNyiS(mNIUuv0Vux2";
    const DENOISE_50: &str = "n5000pY/cquVcVffup(T[k}as/H+T2Yttj4-p(NGE{9TVjT]|osF/bt%r%UblZt.U[G3wO:M|ePG#z7'`-7|/`1y`goF:3ufXr8G$ROCv|ed]3z2@V@b`/Moy`c#m3O)kVyC[IqrR'ir=AdrQSzz.LrD%L6ag4+^t79$R*a{37VKHvDy%-(t6I:Or@=@hV*TGSApKx!2U(%jJfygtB{{m89ZVNNr(Uuxv:GeD*:SD|bLsTYMlJKVluiW2tRyNX^^ij=SzPFks8D`jc^HG-pa{K`S{E+`Sl7umBWxkvl-W%X}ozm1)V]bRIq.O$T.CC{}peAZWo'wIY+K0FW(*{$|vhfB(:(RtHMv}@`Ogj36gKA0c5vA/G+0";
    const DENOISE_100: &str = "o5000pY/cqgVcVfV.v5/PunbM=h8GP%xck.z/`Hxn[v)Be315LYq{3]G-|Gn+9b+'iw@S{/u!dxxvw/CZ30f{Pv`hmY+HoyH^!j`!*L6+9tDRFfCWtPb.8639u6q-odS%BIin(nVfD9+$K%@V*Bwlg4^%I.+|jf*}gcR*#eUc.p^WO{)QH'Bg:%$Qc6Lot|J7o|1@y(pTLTl{HR=iUWp$0w@[wKrcI^!sMAO5tP{yg-C3?^^7iHiYVP?HeTaV+6kJe#i*YD8ovr%43hzJ0r*LzM!a-Qq*EqJHzCMZYA3MZ^?zV7G@cR6AisfXhz0'A4QbigDRM[GtN^*AFWdfjUS*l1ZCtqM@mEl$EAr8Q13Xa3cLMf{-Gp1";
}
