//! Lightroom's Develop settings, either as a catalog stores them (a serialized
//! Lua table) or as an XMP sidecar / embedded XMP packet stores them, translated
//! into a recipe through the XMP settings they share. Both forms are parsed as
//! data; no interpreter runs. Used to show and resolve photos imported from
//! Lightroom or read from XMP sidecars; reading the Lightroom catalog itself is
//! `catalog::lightroom`.
use crate::model::recipe::Recipe;
use crate::xmp::local::Node;
use crate::xmp::look::LookAmount;
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use std::path::PathBuf;
/// A look's own `ConvertToGrayscale`, as [`crate::xmp::look::GRAYSCALE`] holds it, from
/// the settings the catalog stores with the look (`Look = { Name = …, Parameters = { … } }`).
/// `None` when the look carries no settings, or settings that can't be read: the
/// photo's own flag then decides, as before the look's was read.
fn look_grayscale(look: &std::collections::BTreeMap<String, String>) -> Option<&'static str> {
    let parameters = develop_fields(&format!("s = {}", look.get("Parameters")?)).ok()?;
    Some(crate::xmp::look::grayscale(
        parameters.get("ConvertToGrayscale").map(String::as_str),
    ))
}

/// Whether a Lightroom edit's Treatment is Black & White, from its parsed
/// [`develop_fields`]: the look's own `ConvertToGrayscale` when a named look carries
/// its settings (as Camera Raw takes it, #666), else the edit's. Without the photo's
/// profiles at hand it can't tell whether the look is available, which
/// [`convert_develop`] also checks.
pub fn grayscale(fields: &std::collections::BTreeMap<String, String>) -> bool {
    let look = fields
        .get("Look")
        .filter(|v| v.starts_with('{'))
        .and_then(|v| develop_fields(&format!("s = {v}")).ok())
        .filter(|look| look.contains_key("Name"));
    match look.as_ref().and_then(look_grayscale) {
        Some(flag) => flag == "True",
        None => fields
            .get("ConvertToGrayscale")
            .is_some_and(|v| v.trim() == "true"),
    }
}

fn is_xmp_packet(text: &str) -> bool {
    text.trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
}

fn xmp_is_cropped(settings: &std::collections::BTreeMap<String, String>) -> bool {
    const KEYS: [&str; 4] = ["CropLeft", "CropTop", "CropRight", "CropBottom"];
    let all_corners = KEYS.iter().all(|k| settings.contains_key(*k));
    if crate::xmp::boolean(settings, "HasCrop").ok().flatten() == Some(false) && !all_corners {
        return false;
    }
    let mut corners = [0.0f32, 0.0, 1.0, 1.0];
    for (key, out) in KEYS.into_iter().zip(&mut corners) {
        if let Some(raw) = settings.get(key) {
            let Ok(v) = raw.trim().parse::<f32>() else {
                return false;
            };
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return false;
            }
            *out = v;
        }
    }
    let mut angle = 0.0f32;
    if let Some(raw) = settings.get("CropAngle") {
        let Ok(v) = raw.trim().parse::<f32>() else {
            return false;
        };
        if !v.is_finite() || !(-45.0..=45.0).contains(&v) {
            return false;
        }
        angle = v;
    }
    if !all_corners && corners == [0.0, 0.0, 1.0, 1.0] {
        angle = 0.0;
    }
    corners[0] < corners[2]
        && corners[1] < corners[3]
        && (corners != [0.0, 0.0, 1.0, 1.0] || angle != 0.0)
}

/// Whether a Lightroom develop record (serialized Lua table or XMP packet) is
/// cropped and whether its Treatment is Black & White, for smart collection
/// rules (`Cropped` and `Treatment`). Returns `None` when the text cannot be
/// parsed.
pub fn edit_facts(text: &str) -> Option<(bool, bool)> {
    if is_xmp_packet(text) {
        let preset =
            crate::xmp::parse_photo_settings(std::path::Path::new("sidecar.xmp"), text).ok()?;
        let cropped = xmp_is_cropped(&preset.settings);
        let grayscale = match preset
            .settings
            .get(crate::xmp::look::GRAYSCALE)
            .filter(|_| !preset.look.is_empty())
        {
            Some(flag) => flag == "True",
            None => {
                crate::xmp::boolean(&preset.settings, "ConvertToGrayscale")
                    .ok()
                    .flatten()
                    == Some(true)
            }
        };
        return Some((cropped, grayscale));
    }
    let fields = develop_fields(text).ok()?;
    let cropped = fields.get("HasCrop").is_some_and(|v| v.trim() == "true");
    Some((cropped, grayscale(&fields)))
}

/// Parse Lightroom's serialized Lua table as data only. No interpreter is used.
pub fn develop_fields(text: &str) -> Result<std::collections::BTreeMap<String, String>> {
    ensure!(text.len() < 16_000_000, "Develop settings too large");
    let text = text.trim();
    let text = text
        .strip_prefix("s")
        .context("Expected Lightroom settings table")?
        .trim_start()
        .strip_prefix('=')
        .context("Expected settings assignment")?
        .trim_start();
    ensure!(
        text.starts_with('{') && text.ends_with('}'),
        "Malformed settings table"
    );
    let body = &text[1..text.len() - 1];
    let mut fields = std::collections::BTreeMap::new();
    let mut start = 0;
    let mut depth = 0i32;
    let mut quote = None;
    let mut escape = false;
    let mut insert = |part: &str| -> Result<()> {
        let part = part.trim();
        if part.is_empty() {
            return Ok(());
        }
        let (key, value) = part.split_once('=').context("Malformed Develop field")?;
        let key = key.trim();
        ensure!(
            !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "Invalid Develop key"
        );
        ensure!(
            fields.insert(key.into(), value.trim().into()).is_none(),
            "Duplicate Develop field {key}"
        );
        Ok(())
    };
    for (i, c) in body.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false
            } else if c == '\\' {
                escape = true
            } else if c == q {
                quote = None
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '{' => {
                depth += 1;
                ensure!(depth < 128, "Develop nesting too deep");
            }
            '}' => {
                depth -= 1;
                ensure!(depth >= 0, "Unbalanced Develop table");
            }
            ',' if depth == 0 => {
                insert(&body[start..i])?;
                start = i + 1;
            }
            _ => {}
        }
    }
    ensure!(quote.is_none() && depth == 0, "Unterminated Develop value");
    insert(&body[start..])?;
    Ok(fields)
}
/// Lightroom names the two recorded corners along the displayed bottom edge.
/// Reversing the letters mirrors the displayed photo (BC is 90° clockwise).
pub fn orientation(code: &str) -> Option<crate::model::orientation::Orientation> {
    let exif = match code {
        "AB" => 1,
        "BA" => 2,
        "CD" => 3,
        "DC" => 4,
        "CB" => 5,
        "BC" => 6,
        "AD" => 7,
        "DA" => 8,
        _ => return None,
    };
    Some(crate::model::orientation::Orientation::from_exif(exif))
}

/// Lightroom's two-letter orientation code for `orientation` (the inverse of
/// [`orientation`]).
pub fn orientation_code(orientation: crate::model::orientation::Orientation) -> &'static str {
    match orientation.exif() {
        2 => "BA",
        3 => "CD",
        4 => "DC",
        5 => "CB",
        6 => "BC",
        7 => "AD",
        8 => "DA",
        _ => "AB",
    }
}

pub fn convert_develop(
    text: &str,
    m: &crate::camera_data::Metadata,
    profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
    image: Option<&dyn crate::xmp::PhotoMeasures>,
) -> Result<(Recipe, Vec<String>)> {
    if is_xmp_packet(text) {
        return convert_xmp_develop(text, m, profiles, image);
    }
    let fields = develop_fields(text)?;
    let mut preset = crate::xmp::Preset {
        photo_settings: true,
        id: String::new(),
        name: "Imported Lightroom edit".into(),
        group: String::new(),
        path: PathBuf::new(),
        settings: Default::default(),
        curves: Default::default(),
        look: String::new(),
        blockers: Vec::new(),
        notes: Vec::new(),
        local: Default::default(),
        builtin: false,
    };
    let mut warnings = Vec::new();
    // A record from before process version 2012 (6.7). Lightroom 5 stores the 2012 tone
    // keys in these too, all 0, and ignores them (#1060).
    let pv = fields.get("ProcessVersion").map(|v| v.trim_matches('"'));
    let legacy = pv.is_some_and(crate::xmp::before_process_2012);
    // Only real 2003 records (below 5.7); the Clarity scale was fitted on those.
    let pv2003 = pv.is_some_and(|v| v.parse::<f32>().is_ok_and(|v| v < 5.7));
    let mut old = std::collections::BTreeMap::new();
    for (key, value) in &fields {
        if key == "FilterList" {
            warnings.extend(crate::xmp::read_lua_filters(value, &mut preset.settings));
        } else if value.starts_with('{') {
            let table_body = value
                .strip_prefix('{')
                .and_then(|s| s.strip_suffix('}'))
                .with_context(|| format!("Invalid {key}"))?
                .trim();
            if key == "Look" && !table_body.is_empty() {
                let look = develop_fields(&format!("s = {value}"))?;
                if let Some(name) = look.get("Name") {
                    preset.look = serde_json::from_str(name)?;
                }
                if let Some(uuid) = look.get("UUID") {
                    preset
                        .settings
                        .insert("RAWmakaseLookUUID".into(), serde_json::from_str(uuid)?);
                }
                if let Some(flag) = look_grayscale(&look) {
                    preset
                        .settings
                        .insert(crate::xmp::look::GRAYSCALE.into(), flag.into());
                }
                // An amount Lightroom can't store is reported, and the look renders
                // at 100%.
                match look.get("Amount").map(|a| LookAmount::parse(a)) {
                    Some(Ok(amount)) => {
                        preset
                            .settings
                            .insert(crate::xmp::look::SETTING.into(), amount.0.to_string());
                    }
                    Some(Err(e)) => warnings.push(format!("{e:#}; rendered at 100%")),
                    None => {}
                }
            } else if crate::xmp::local::KEYS.contains(&key.as_str()) {
                match Node::from_lua(value) {
                    Ok(node) if !node.is_empty() => {
                        preset.local.insert(key.clone(), node);
                    }
                    Ok(_) => {}
                    Err(e) => warnings.push(format!("{key}: {e:#}")),
                }
            } else if matches!(key.as_str(), "PointColors" | "ColorVariance") {
                match point_color_list(key, value) {
                    Ok(list) => {
                        preset.settings.insert(key.clone(), list);
                    }
                    Err(e) => warnings.push(format!("{key}: {e:#}")),
                }
            } else if key.starts_with("ToneCurve") && !key.contains("Name") {
                let values = value
                    .trim_matches(['{', '}'])
                    .split(',')
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.trim().parse::<f32>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                ensure!(values.len() % 2 == 0 && values.len() >= 4, "Invalid {key}");
                let points: Vec<_> = values
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| [p[0] / 255., p[1] / 255.])
                    .collect();
                let curve = crate::color::curve::ToneCurve {
                    points,
                    ..Default::default()
                };
                curve.validate()?;
                preset.curves.insert(key.clone(), curve);
            } else if crate::xmp::EXTENDED_CURVE_KEYS.contains(&key.as_str()) {
                if !table_body.is_empty() {
                    let parsed: Result<Option<crate::color::curve::ToneCurve>> = (|| {
                        let values = table_body
                            .split(',')
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| s.trim().parse::<f32>())
                            .collect::<std::result::Result<Vec<_>, _>>()?;
                        ensure!(values.len() % 2 == 0 && values.len() >= 4, "Invalid {key}");
                        let raw: Vec<[f32; 2]> = values.as_chunks::<2>().0.to_vec();
                        crate::xmp::parse_extended_curve(&raw)
                    })(
                    );
                    match parsed {
                        Ok(Some(curve)) => {
                            preset.curves.insert(key.clone(), curve);
                        }
                        Ok(None) => warnings.push(format!(
                            "{key} with points beyond 0–255 is not supported yet"
                        )),
                        Err(e) => warnings.push(format!("{key}: {e:#}")),
                    }
                }
            } else if !table_body.is_empty() {
                warnings.push(key.clone())
            }
        } else {
            let value = if value.starts_with('"') {
                serde_json::from_str::<String>(value)
                    .with_context(|| format!("Unsupported string encoding in {key}"))?
            } else {
                ensure!(
                    matches!(value.as_str(), "true" | "false") || value.parse::<f64>().is_ok(),
                    "Unsupported literal for {key}"
                );
                value.clone()
            };
            // Process version 2003/2010 basic controls. Newer records keep them next to
            // their 2012 counterparts; never apply both generations. Older records have
            // only these, and they convert after this loop.
            if legacy
                && matches!(
                    key.as_str(),
                    "Exposure2012"
                        | "Contrast2012"
                        | "Highlights2012"
                        | "Shadows2012"
                        | "Whites2012"
                        | "Blacks2012"
                        | "Clarity2012"
                )
            {
                continue;
            }
            if crate::xmp::LEGACY_TONE_KEYS.contains(&key.as_str()) {
                if legacy {
                    match value.parse::<f64>() {
                        Ok(v) => _ = old.insert(key.clone(), v),
                        Err(_) => warnings.push(format!("{key}: {value} is not a number")),
                    }
                }
                continue;
            }
            if matches!(
                key.as_str(),
                "CustomTemperature"
                    | "CustomTint"
                    | "CropConstrainAspectRatio"
                    | "OverrideLookVignette"
            ) {
                continue;
            }
            preset.settings.insert(key.clone(), value);
        }
    }
    if legacy {
        apply_legacy_tone(&mut preset, &old, pv2003);
    }
    // The catalog leaves out corners at their defaults (Lightroom 5 writes no
    // CropLeft or CropRight for a crop that keeps the full width, #1059). The
    // angle turns the crop only with all four corners, as in Camera Raw's
    // sidecars, so missing ones are written out for Lua catalog records only;
    // XMP packets without corners follow Camera Raw's rule and stay unturned.
    const CORNERS: [(&str, &str); 4] = [
        ("CropLeft", "0"),
        ("CropTop", "0"),
        ("CropRight", "1"),
        ("CropBottom", "1"),
    ];
    let has_crop_false = crate::xmp::boolean(&preset.settings, "HasCrop")
        .ok()
        .flatten()
        == Some(false);
    let any_corner = CORNERS
        .iter()
        .any(|(key, _)| preset.settings.contains_key(*key));
    if !has_crop_false && (any_corner || preset.settings.contains_key("CropAngle")) {
        for (key, default) in CORNERS {
            preset
                .settings
                .entry(key.into())
                .or_insert_with(|| default.into());
        }
    } else if m.camera_crop.is_some() {
        // Lightroom Classic writes corners even for the camera's crop. When
        // it leaves out both corners and angle, the catalog means the whole
        // frame. XMP expresses that with HasCrop=False.
        preset
            .settings
            .entry("HasCrop".into())
            .or_insert_with(|| "false".into());
    }
    convert_preset(preset, warnings, m, profiles, image)
}

/// Converts an XMP packet storing a photo's Camera Raw / Lightroom develop
/// settings through the same lenient Lightroom-edit pipeline as catalog tables.
fn convert_xmp_develop(
    text: &str,
    m: &crate::camera_data::Metadata,
    profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
    image: Option<&dyn crate::xmp::PhotoMeasures>,
) -> Result<(Recipe, Vec<String>)> {
    let mut preset = crate::xmp::parse_photo_settings(std::path::Path::new("sidecar.xmp"), text)?;
    let mut warnings = Vec::new();
    normalize_xmp_photo_settings(&mut preset, &mut warnings);
    convert_preset(preset, warnings, m, profiles, image)
}

/// Normalizes a parsed XMP photo sidecar before lenient application: moves any
/// parser blockers into `warnings`, translates pre-2012 (`ProcessVersion < 6.7`)
/// tone keys into 2012 controls, and drops inert Lightroom bookkeeping keys.
fn normalize_xmp_photo_settings(preset: &mut crate::xmp::Preset, warnings: &mut Vec<String>) {
    warnings.extend(std::mem::take(&mut preset.blockers));
    if !preset.photo_settings {
        return;
    }
    let pv = preset.settings.get("ProcessVersion").map(String::as_str);
    let legacy = pv.is_some_and(crate::xmp::before_process_2012);
    let pv2003 = pv.is_some_and(|v| v.parse::<f32>().is_ok_and(|v| v < 5.7));
    let mut old = std::collections::BTreeMap::new();
    let settings = std::mem::take(&mut preset.settings);
    for (key, value) in settings {
        if legacy
            && matches!(
                key.as_str(),
                "Exposure2012"
                    | "Contrast2012"
                    | "Highlights2012"
                    | "Shadows2012"
                    | "Whites2012"
                    | "Blacks2012"
                    | "Clarity2012"
            )
        {
            continue;
        }
        if crate::xmp::LEGACY_TONE_KEYS.contains(&key.as_str()) {
            if legacy {
                match value.trim().parse::<f64>() {
                    Ok(v) if v.is_finite() => _ = old.insert(key, v),
                    _ => warnings.push(format!("{key}: {value} is not a number")),
                }
            }
            continue;
        }
        if matches!(
            key.as_str(),
            "CustomTemperature"
                | "CustomTint"
                | "CropConstrainAspectRatio"
                | "OverrideLookVignette"
        ) {
            continue;
        }
        preset.settings.insert(key, value);
    }
    if legacy {
        apply_legacy_tone(preset, &old, pv2003);
    }
}

/// The outcome of leniently applying a photo's XMP settings over a base recipe.
#[derive(Clone, Debug)]
pub struct LenientApply {
    pub recipe: Recipe,
    /// Settings, spots, masks, or blockers that could not be applied.
    pub skipped: Vec<String>,
    /// `(asked, used)` when the accepted profile stood in another profile for
    /// one the settings named that this camera lacks.
    pub substitute: Option<(String, String)>,
}

/// Applies parsed XMP settings over `base` through the same per-group/per-key
/// lenient pipeline used by Lightroom catalog import (including pre-2012 tone
/// translation and missing-look fallback to `CameraProfile`), while preserving
/// `base`, `lensfun` resolution, stored Upright corrections, and panel switches.
pub fn apply_settings_lenient(
    preset: &crate::xmp::Preset,
    base: &Recipe,
    m: &crate::camera_data::Metadata,
    profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
    image: Option<&dyn crate::xmp::PhotoMeasures>,
    lensfun: &crate::lens::lensfun::installed::Handle,
) -> Result<LenientApply> {
    let mut normalized = preset.clone();
    let mut warnings = Vec::new();
    normalize_xmp_photo_settings(&mut normalized, &mut warnings);
    convert_preset_over(normalized, warnings, base, m, profiles, image, lensfun)
}

fn apply_legacy_tone(
    preset: &mut crate::xmp::Preset,
    old: &std::collections::BTreeMap<String, f64>,
    pv2003: bool,
) {
    // Any Exposure2012, even 0, means Auto Tone already ran, so without an Exposure in
    // the record an Auto Tone record gets none.
    let auto = crate::xmp::boolean(&preset.settings, "AutoTone")
        .ok()
        .flatten()
        == Some(true);
    for (key, value) in legacy_tone(old, pv2003) {
        let write = if key == "Exposure2012" {
            old.contains_key("Exposure") || (!auto && value != 0.)
        } else {
            value != 0.
        };
        if write {
            preset.settings.insert(key.into(), value.to_string());
        }
    }
}

fn convert_preset(
    preset: crate::xmp::Preset,
    warnings: Vec<String>,
    m: &crate::camera_data::Metadata,
    profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
    image: Option<&dyn crate::xmp::PhotoMeasures>,
) -> Result<(Recipe, Vec<String>)> {
    // Only RAWmakase's own settings name a Lensfun lens, and a Lightroom edit
    // has none of them: it is converted against no database.
    let none = crate::lens::lensfun::installed::Handle::none();
    let base = Recipe::with_profiles(m, profiles);
    let mut out = convert_preset_over(preset, warnings, &base, m, profiles, image, &none)?;
    if let Some((asked, used)) = out.substitute {
        out.skipped
            .push(format!("{asked} isn't imported; rendered with {used}"));
    }
    out.skipped.extend(out.recipe.missing_lens_profile(m));
    out.skipped.sort();
    out.skipped.dedup();
    Ok((out.recipe, out.skipped))
}

fn push_unique(warnings: &mut Vec<String>, msg: String) {
    if !warnings.contains(&msg) {
        warnings.push(msg);
    }
}

fn convert_preset_over(
    mut preset: crate::xmp::Preset,
    mut warnings: Vec<String>,
    base: &Recipe,
    m: &crate::camera_data::Metadata,
    profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
    image: Option<&dyn crate::xmp::PhotoMeasures>,
    lensfun: &crate::lens::lensfun::installed::Handle,
) -> Result<LenientApply> {
    warnings.extend(std::mem::take(&mut preset.blockers));
    // Spots and masks convert on their own and report what they skip.
    let local_settings = std::mem::take(&mut preset.local);

    // Fast path: when all global settings apply cleanly (including sidecars
    // whose only unsupported items are spots/masks or parser blockers already
    // collected above), skip per-group/per-key probing.
    let (mut recipe, substitute) = match preset.apply(base, m, profiles, image, lensfun) {
        Ok(recipe) => (recipe, preset.profile_substitute(m, profiles)),
        Err(_) => {
            // A look that isn't available is reported on its own, so the base
            // profile's fallback and every other setting still apply. Keep a
            // carried fitted camera look for the look group's own validation.
            let is_fitted = preset.look == crate::camera_profiles::fitted::LOOK
                || preset.settings.contains_key(crate::xmp::FITTED_PROFILE_KEY);
            if !is_fitted && !preset.look_available(m, profiles) {
                push_unique(
                    &mut warnings,
                    format!(
                        "Missing or unsupported enhanced profile ‘{}’ for {}",
                        preset.look, m.model
                    ),
                );
                preset.look.clear();
                preset.settings.remove("RAWmakaseLookUUID");
                preset.settings.remove(crate::xmp::look::SETTING);
                preset.settings.remove(crate::xmp::look::GRAYSCALE);
            }
            // Build a compatible patch before application. Related fields are validated together.
            let mut accepted = preset.clone();
            accepted.settings.clear();
            let mut grouped = std::collections::BTreeSet::new();
            // Upright's mode and the corrections Lightroom stored for it.
            let upright: Vec<&str> = std::iter::once("PerspectiveUpright")
                .chain(
                    preset
                        .settings
                        .keys()
                        .map(String::as_str)
                        .filter(|k| k.starts_with("Upright")),
                )
                .collect();
            // Auto black & white is judged with the mix Lightroom resolved for it; without
            // Auto, each mixer channel stands on its own.
            let auto_gray_mix = crate::xmp::boolean(&preset.settings, "AutoGrayscaleMix")
                .ok()
                .flatten()
                == Some(true);
            let gray_mix: Vec<&str> = if auto_gray_mix {
                preset
                    .settings
                    .keys()
                    .map(String::as_str)
                    .filter(|k| *k == "AutoGrayscaleMix" || k.starts_with("GrayMixer"))
                    .collect()
            } else {
                Vec::new()
            };
            let wb_keys: &[&str] = if m.is_rendered() {
                &[
                    "WhiteBalance",
                    "Temperature",
                    "Tint",
                    "IncrementalTemperature",
                    "IncrementalTint",
                ]
            } else {
                &["WhiteBalance", "Temperature", "Tint"]
            };
            let profile_keys = vec![
                "CameraModelRestriction",
                "RequiresRGBTables",
                "CameraProfile",
            ];
            let look_keys = vec![
                "RAWmakaseLookUUID",
                crate::xmp::look::SETTING,
                crate::xmp::look::GRAYSCALE,
                crate::xmp::FITTED_PROFILE_KEY,
            ];
            let lensfun_keys: Vec<&str> = crate::xmp::LENSFUN_KEYS.to_vec();
            for (keep_look, keys) in [
                (false, profile_keys),
                (false, wb_keys.to_vec()),
                (
                    false,
                    vec![
                        "RAWmakasePreset",
                        "HasCrop",
                        "CropLeft",
                        "CropTop",
                        "CropRight",
                        "CropBottom",
                        "CropAngle",
                    ],
                ),
                (
                    false,
                    vec![
                        "ParametricShadowSplit",
                        "ParametricMidtoneSplit",
                        "ParametricHighlightSplit",
                    ],
                ),
                (false, upright),
                (false, gray_mix),
                (false, vec!["PointColors", "ColorVariance"]),
                (true, look_keys),
                (false, lensfun_keys),
            ] {
                let mut p = preset.clone();
                if !keep_look {
                    p.look.clear();
                }
                p.settings.retain(|k, _| keys.contains(&k.as_str()));
                // Keep camera/table restrictions attached when probing a look so
                // a restricted preset cannot install its look either.
                if keep_look {
                    for guard in ["CameraModelRestriction", "RequiresRGBTables"] {
                        if let Some(val) = preset.settings.get(guard) {
                            p.settings.insert(guard.into(), val.clone());
                        }
                    }
                }
                for k in &keys {
                    grouped.insert(k.to_string());
                }
                if p.settings.is_empty() && p.look.is_empty() {
                    continue;
                }
                // Pass `None` for `image` during group probing so Auto WB and
                // Auto B&W are measured once in `apply_accepted` against the
                // accepted crop, Upright, lens and panel settings rather than
                // against the uncropped `base` frame.
                match p.apply(base, m, profiles, None, lensfun) {
                    Ok(_) => {
                        for k in &keys {
                            if let Some(v) = p.settings.get(*k) {
                                accepted.settings.insert((*k).to_string(), v.clone());
                            }
                        }
                    }
                    Err(e) => {
                        if keep_look {
                            accepted.look.clear();
                        }
                        push_unique(&mut warnings, e.to_string());
                    }
                }
            }
            // Each remaining setting is tried on its own, in a copy of the preset
            // without its other settings or look.
            let mut alone = preset.clone();
            alone.look.clear();
            alone.settings.clear();
            let auto_tone = crate::xmp::boolean(&preset.settings, "AutoTone")
                .ok()
                .flatten()
                == Some(true);
            for (key, value) in &preset.settings {
                if grouped.contains(key) {
                    continue;
                }
                let mut p = alone.clone();
                p.settings.insert(key.clone(), value.clone());
                // A tone slider is read with Auto, whose placeholder it may hold.
                // Only attach a valid `AutoTone = true` so a malformed AutoTone
                // does not poison valid tone sliders.
                if auto_tone
                    && crate::xmp::AUTO_TONE_KEYS.contains(&key.as_str())
                    && let Some(auto) = preset.settings.get("AutoTone")
                {
                    p.settings.insert("AutoTone".into(), auto.clone());
                }
                // The lens profile's chromatic aberration scale is inert while profile
                // corrections are off (`validate_remaining`), which only its photo's
                // `LensProfileEnable` tells. Not grouped with it: `LensProfileEnable`
                // 1 would then fail the scale and the switch together.
                if key == "LensProfileChromaticAberrationScale"
                    && let Some(enable) = preset.settings.get("LensProfileEnable")
                    && enable.trim().parse::<f32>().ok() == Some(0.)
                {
                    p.settings
                        .insert("LensProfileEnable".into(), enable.clone());
                }
                // Under ProcessVersion >= 6.7, inert PV2003/2010 leftovers require
                // `ProcessVersion` to be seen by `validate_remaining`.
                if crate::xmp::LEGACY_TONE_KEYS.contains(&key.as_str())
                    && let Some(pv) = preset.settings.get("ProcessVersion")
                {
                    p.settings.insert("ProcessVersion".into(), pv.clone());
                }
                // Pass `None` for `image` during single-key validation so resolved
                // `AutoTone="True"` sidecars do not run `auto_tone` redundantly on
                // every tone key probe; `accepted.apply` below measures once if pending.
                match p.apply(base, m, profiles, None, lensfun) {
                    Ok(_) => {
                        accepted.settings.insert(key.clone(), value.clone());
                    }
                    Err(e) => push_unique(&mut warnings, e.to_string()),
                }
            }
            let recipe = apply_accepted(
                &accepted,
                base,
                m,
                profiles,
                image,
                lensfun,
                wb_keys,
                &mut warnings,
            )?;
            (recipe, accepted.profile_substitute(m, profiles))
        }
    };
    if let Some(note) = preset.ignored_white_balance(m) {
        push_unique(&mut warnings, note);
    }
    let local = crate::xmp::local::convert(
        &local_settings,
        crate::model::image_frame::ImageFrame::for_lightroom(m),
    );
    if let Some(retouch) = local.retouch {
        recipe.retouch = retouch;
    }
    if let Some(red_eye) = local.red_eye {
        recipe.red_eye = red_eye.into();
    }
    if let Some(masks) = local.masks {
        recipe.masks = masks;
    }
    warnings.extend(local.skipped);
    recipe.validate()?;
    Ok(LenientApply {
        recipe,
        skipped: warnings,
        substitute,
    })
}

/// Applies the validated `accepted` preset with photo measurements, falling
/// back with a warning if a combined measurement (Auto white balance on the
/// accepted crop/geometry or Auto Tone) fails on `image` while keeping any
/// other measurements and settings intact.
#[allow(clippy::too_many_arguments)]
fn apply_accepted(
    accepted: &crate::xmp::Preset,
    base: &Recipe,
    m: &crate::camera_data::Metadata,
    profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
    image: Option<&dyn crate::xmp::PhotoMeasures>,
    lensfun: &crate::lens::lensfun::installed::Handle,
    wb_keys: &[&str],
    warnings: &mut Vec<String>,
) -> Result<Recipe> {
    let err = match accepted.apply(base, m, profiles, image, lensfun) {
        Ok(recipe) => return Ok(recipe),
        Err(err) if image.is_some() => err,
        Err(err) => return Err(err),
    };
    let strip_wb = |p: &mut crate::xmp::Preset| {
        for k in wb_keys {
            p.settings.remove(*k);
        }
    };
    let strip_auto_tone = |p: &mut crate::xmp::Preset| {
        p.settings.remove("AutoTone");
        for k in crate::xmp::AUTO_TONE_KEYS {
            if p.settings
                .get(k)
                .is_some_and(|v| v.trim().parse::<f32>().ok() == Some(crate::xmp::UNMEASURED))
            {
                p.settings.remove(k);
            }
        }
    };
    let has_auto_wb = accepted.auto_white_balance_pending(m);
    let has_auto_tone = crate::xmp::boolean(&accepted.settings, "AutoTone")
        .ok()
        .flatten()
        == Some(true);

    // `apply_white_balance` runs before `apply_auto_tone`, so if Auto WB fails
    // on the combined crop/geometry/lens frame, dropping it first lets Auto
    // Tone and Auto B&W still run.
    if has_auto_wb {
        let mut without_wb = accepted.clone();
        strip_wb(&mut without_wb);
        match without_wb.apply(base, m, profiles, image, lensfun) {
            Ok(recipe) => {
                push_unique(warnings, err.to_string());
                return Ok(recipe);
            }
            Err(wb_free_err) if has_auto_tone => {
                let mut without_tone = accepted.clone();
                strip_auto_tone(&mut without_tone);
                if let Ok(recipe) = without_tone.apply(base, m, profiles, image, lensfun) {
                    push_unique(warnings, err.to_string());
                    return Ok(recipe);
                }
                let mut without_both = without_wb;
                strip_auto_tone(&mut without_both);
                if let Ok(recipe) = without_both.apply(base, m, profiles, image, lensfun) {
                    push_unique(warnings, err.to_string());
                    push_unique(warnings, wb_free_err.to_string());
                    return Ok(recipe);
                }
            }
            Err(_) => {}
        }
    } else if has_auto_tone {
        let mut without_tone = accepted.clone();
        strip_auto_tone(&mut without_tone);
        if let Ok(recipe) = without_tone.apply(base, m, profiles, image, lensfun) {
            push_unique(warnings, err.to_string());
            return Ok(recipe);
        }
    }
    Err(err)
}

/// Keep every swatch in place until [`crate::model::point_color::parse_list`]
/// pairs it with its `ColorVariance` and checks whether Camera Raw accepts it.
fn point_color_list(key: &str, value: &str) -> Result<String> {
    use crate::model::point_color::LIST_SEPARATOR;
    let Node::List(entries) = crate::lua::table(value)? else {
        bail!("Expected a list");
    };
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        items.push(match entry {
            Node::Text(text) => text,
            Node::Record(swatch) if key == "PointColors" => point_color_swatch(&swatch)?,
            _ => bail!("Invalid list entry"),
        });
    }
    // A flat list of numbers has no swatch boundaries, unlike records and XMP strings.
    if key == "PointColors" && items.iter().all(|i| !i.contains(',')) {
        items = items.chunks(19).map(|c| c.join(", ")).collect();
    }
    Ok(items.join(LIST_SEPARATOR))
}

/// Lightroom Classic stores the same units as XMP, but names the 19 values.
fn point_color_swatch(swatch: &BTreeMap<String, Node>) -> Result<String> {
    fn number<'a>(record: &'a BTreeMap<String, Node>, key: &str) -> Result<&'a str> {
        match record.get(key) {
            Some(Node::Text(v)) if v.trim().parse::<f32>().is_ok() => Ok(v),
            _ => bail!("Expected a number for {key}"),
        }
    }
    let mut values = Vec::with_capacity(19);
    for key in [
        "SrcHue",
        "SrcSat",
        "SrcLum",
        "HueShift",
        "SatScale",
        "LumScale",
        "RangeAmount",
    ] {
        values.push(number(swatch, key)?);
    }
    for key in ["HueRange", "SatRange", "LumRange"] {
        let Some(Node::Record(range)) = swatch.get(key) else {
            bail!("Expected a table for {key}");
        };
        for point in ["LowerNone", "LowerFull", "UpperFull", "UpperNone"] {
            values.push(number(range, point).context(key)?);
        }
    }
    Ok(values.join(", "))
}

/// Process version 2003/2010 basic controls in process version 2012, as Lightroom 5's
/// "Update to Current Process (2012)" writes them. Every rule here reproduces at least
/// 99% of 341 updated catalog records. Fill Light also adds exposure, 0.02 EV a step up
/// to 25, 0.01 up to 50 and 0.005 above; the records stop at Fill Light 89.
fn legacy_tone(
    old: &std::collections::BTreeMap<String, f64>,
    pv2003: bool,
) -> Vec<(&'static str, f64)> {
    // Lightroom's placeholder for an Auto Tone not yet measured. As in XMP, it on Exposure
    // leaves Auto pending; on another control it counts as that control's default.
    let auto = old.get("Exposure") == Some(&-999999.);
    let get = |key: &str, default: f64| {
        old.get(key)
            .copied()
            .filter(|&v| v != -999999.)
            .unwrap_or(default)
    };
    let fill = get("FillLight", 0.);
    let fill_ev =
        0.02 * fill.min(25.) + 0.01 * (fill.clamp(25., 50.) - 25.) + 0.005 * (fill.max(50.) - 50.);
    let exposure = get("Exposure", 0.) + (get("Brightness", 50.) - 50.) / 50. + fill_ev;
    // The old Shadows slider set the black point; 5 was its default.
    let black = get("Shadows", 5.);
    let clarity = get("Clarity", 0.);
    vec![
        (
            "Exposure2012",
            if auto {
                -999999.
            } else {
                ((exposure * 100.).round() / 100.).clamp(-5., 5.)
            },
        ),
        (
            "Contrast2012",
            ((get("Contrast", 25.) - 25.) * 4. / 3.)
                .round()
                .clamp(-100., 100.),
        ),
        ("Highlights2012", -(fill * 0.5).trunc()),
        ("Shadows2012", (fill * 0.5).clamp(0., 100.).trunc()),
        ("Whites2012", -get("HighlightRecovery", 0.)),
        (
            "Blacks2012",
            if black <= 5. {
                5. * (5. - black)
            } else {
                ((5. - black) / 4.).round()
            },
        ),
        // Lightroom 5 writes half of positive Clarity. On process version 2003 records a
        // fifth comes closer to Camera Raw 19's own rendering of the old edit.
        (
            "Clarity2012",
            if clarity > 0. {
                (clarity * if pv2003 { 0.2 } else { 0.5 }).trunc()
            } else {
                clarity
            },
        ),
    ]
}
