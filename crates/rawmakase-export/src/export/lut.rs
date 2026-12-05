//! Exporting Lightroom `.xmp` presets directly to standard Adobe `.cube` 3D LUTs.
//!
//! Bridges `rawmakase-interop`'s XMP preset parser with `rawmakase-engine`'s
//! rendered-file LUT baker ([`rawmakase_engine::develop::lut::bake_lut`]).
//!
//! Handling of camera-specific and photo-dependent XMP settings:
//! - `CameraProfile` and `Look`: a 3D sRGB LUT targets rendered sRGB footage and
//!   has no camera sensor or DCP profile. Any camera-specific `CameraProfile`
//!   (other than `Embedded` / `Default Profile`) or unresolved `Look` is omitted,
//!   keeping the rendered `Embedded` profile, and recorded in `#` header comments.
//! - RAW Kelvin white balance (`Temperature`, `Tint`, named RAW WB modes such as
//!   `Daylight` / `Cloudy`): only meaningful on RAW sensor data relative to a
//!   camera's as-shot white balance. As in Lightroom on rendered files, these are
//!   omitted and recorded in `#` header comments, while relative white balance
//!   (`IncrementalTemperature`, `IncrementalTint`) is baked into the LUT.
//! - Photo-dependent Auto controls (`AutoTone`, `AutoGrayscaleMix`,
//!   `WhiteBalance="Auto"`): cannot be measured without a target photo, so they
//!   are omitted and recorded in `#` header comments.
//! - `Shadows2012` and `Highlights2012`: baked via RAWmakase's canonical
//!   flat-patch tone curve (`FlatTone`) and noted in `#` header comments.

use crate::develop::lut::{BakedLut, DEFAULT_LUT_SIZE, bake_lut, canonical_rendered_metadata};
use crate::model::recipe::Recipe;
use crate::model::white_balance::NamedWhiteBalance;
use crate::xmp::{self, Preset};
use anyhow::Result;
use rawmakase_model::lens::lensfun::installed::Handle;
use std::path::Path;

/// Configuration for baking an XMP preset into a `.cube` 3D LUT.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LutExportOptions {
    /// Grid divisions per axis (`N`; default 33 → 35,937 entries).
    pub size: usize,
    /// Optional `TITLE` override for the `.cube` header. When `None`, falls back to
    /// the preset's `<crs:Name>` (or input file stem).
    pub title: Option<String>,
}

impl Default for LutExportOptions {
    fn default() -> Self {
        Self {
            size: DEFAULT_LUT_SIZE,
            title: None,
        }
    }
}

/// The result of baking an XMP preset into a `.cube` 3D LUT.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportedLut {
    /// Baked 3D LUT entries, skipped settings and approximation notes.
    pub lut: BakedLut,
    /// Resolved title written into `TITLE` (when non-empty).
    pub title: Option<String>,
    /// Unexpected lenient-apply warnings (for example, malformed or out-of-range
    /// XMP settings), distinct from intentionally skipped non-LUT settings.
    pub warnings: Vec<String>,
    /// Complete Adobe `.cube` 1.0 text ready to write to a file or stream.
    pub cube: String,
}

/// Parses an XMP preset (`xmp_text`, attributed to `source` for fallback naming)
/// and bakes its pointwise color/tone adjustments into a standard Adobe `.cube` 3D LUT.
pub fn export_xmp_lut(
    source: &Path,
    xmp_text: &str,
    options: &LutExportOptions,
) -> Result<ExportedLut> {
    let parsed = xmp::parse(source, xmp_text)?;
    export_preset_lut(&parsed, options)
}

/// Bakes an already-parsed XMP [`Preset`] into a standard Adobe `.cube` 3D LUT.
pub fn export_preset_lut(preset: &Preset, options: &LutExportOptions) -> Result<ExportedLut> {
    let metadata = canonical_rendered_metadata();
    let base = Recipe::for_rendered(&metadata);
    let (sanitized, xmp_skipped) = prepare_preset_for_lut(preset);

    let (recipe, lenient_warnings) =
        sanitized.apply_lenient(&base, &metadata, &[], None, &Handle::none())?;

    let mut warnings = Vec::new();
    for warning in lenient_warnings {
        // Kelvin WB is already reported concisely by `prepare_preset_for_lut`.
        if warning == "Temperature in Kelvin applies to RAW files only" {
            continue;
        }
        push_unique(&mut warnings, warning);
    }

    let mut baked = bake_lut(&recipe, options.size)?;
    let recipe_skipped = std::mem::take(&mut baked.skipped);
    baked.skipped = xmp_skipped;
    for item in recipe_skipped {
        push_unique(&mut baked.skipped, item);
    }
    for warning in &warnings {
        baked.notes.push(format!("Warning: {warning}"));
    }

    let title = options
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            let name = preset.name.trim();
            (!name.is_empty() && name != "-").then(|| name.to_string())
        });
    let cube = baked.to_cube_string(title.as_deref());

    Ok(ExportedLut {
        lut: baked,
        title,
        warnings,
        cube,
    })
}

/// Normalizes a parsed XMP [`Preset`] before lenient application to a rendered LUT
/// recipe: removes empty-value attributes so unset template fields do not roll back
/// entire stages, strips camera-specific profile/look/RAW-WB/auto keys, and records
/// concise human-readable skipped notes for any active omitted settings.
fn prepare_preset_for_lut(preset: &Preset) -> (Preset, Vec<String>) {
    let mut clean = preset.clone();
    let mut skipped = Vec::new();

    // Remove blank attributes (e.g. `crs:Exposure2012=""` from template exports) so
    // `Preset::apply_lenient` does not fail an entire stage on an unset field.
    clean.settings.retain(|_, v| !v.trim().is_empty());

    // Strip spatial detail keys that live inside the Basic stage before `apply_lenient`,
    // so an out-of-range sharpening or noise value cannot roll back Exposure, Contrast,
    // Highlights, Shadows, Whites, Blacks, Saturation or Vibrance.
    for (key, label) in [
        ("Sharpness", "Sharpness"),
        ("LuminanceSmoothing", "LuminanceSmoothing"),
        ("ColorNoiseReduction", "ColorNoiseReduction"),
        ("RAWmakaseAiDenoise", "AI Denoise"),
    ] {
        if let Some(raw) = clean.settings.remove(key) {
            if let Ok(v) = raw.trim().parse::<f32>()
                && v.is_finite()
                && v != 0.
            {
                push_unique(&mut skipped, format!("{label} ({v:.0})"));
            } else if raw
                .trim()
                .parse::<f32>()
                .ok()
                .is_none_or(|v| !v.is_finite())
            {
                push_unique(&mut skipped, label.to_string());
            }
        }
    }
    for key in ["SharpenRadius", "SharpenDetail", "SharpenEdgeMasking"] {
        clean.settings.remove(key);
    }

    // CameraProfile: a rendered sRGB LUT uses the Embedded profile, not RAW camera DCPs.
    if let Some(profile) = clean.settings.remove("CameraProfile") {
        let trimmed = profile.trim();
        if !trimmed.eq_ignore_ascii_case("Embedded")
            && !trimmed.eq_ignore_ascii_case("Default Profile")
        {
            push_unique(
                &mut skipped,
                format!("CameraProfile \"{trimmed}\" (RAW camera profile; LUT uses sRGB Embedded)"),
            );
        }
    }

    // CameraModelRestriction does not restrict a camera-independent sRGB LUT.
    if let Some(model) = clean.settings.remove("CameraModelRestriction") {
        let trimmed = model.trim();
        if !trimmed.is_empty() {
            push_unique(
                &mut skipped,
                format!("CameraModelRestriction \"{trimmed}\""),
            );
        }
    }

    // Enhanced Look profiles require external profile tables not carried in standalone XMP.
    if !clean.look.trim().is_empty() {
        let look_name = clean.look.trim().to_string();
        push_unique(
            &mut skipped,
            format!("Look \"{look_name}\" (external look profile not available)"),
        );
        clean.look.clear();
    }
    clean.settings.remove("RAWmakaseLookUUID");
    clean.settings.remove("RAWmakaseLookAmount");
    clean.settings.remove("RAWmakaseLookGrayscale");
    clean.settings.remove("rawmakase:FittedProfile");

    // RAW Kelvin white balance and named RAW WB modes apply to RAW sensor data only.
    // Relative white balance (`IncrementalTemperature`, `IncrementalTint`) is kept.
    let has_temp = clean.settings.remove("Temperature").is_some();
    let has_tint = clean.settings.remove("Tint").is_some();
    let wb_mode = clean.settings.get("WhiteBalance").cloned();
    let named_wb = wb_mode
        .as_deref()
        .filter(|name| NamedWhiteBalance::from_name(name).is_some())
        .map(str::to_string);
    if has_temp || has_tint || named_wb.is_some() {
        let wb_is_as_shot = wb_mode.as_deref() == Some("As Shot");
        if !wb_is_as_shot || named_wb.is_some() {
            push_unique(
                &mut skipped,
                "RAW Kelvin White Balance (Temperature/Tint applies to RAW files only)".into(),
            );
        }
    }
    if named_wb.is_some() {
        clean.settings.remove("WhiteBalance");
    }

    // Photo-dependent Auto settings cannot be measured without a target photograph.
    let has_inc_wb = clean.settings.contains_key("IncrementalTemperature")
        || clean.settings.contains_key("IncrementalTint");
    if wb_mode.as_deref() == Some("Auto") && !(clean.photo_settings && has_inc_wb) {
        push_unique(&mut skipped, "WhiteBalance Auto (photo-dependent)".into());
        clean.settings.remove("WhiteBalance");
    }
    // Lightroom catalogs store `-999999` placeholders in tone keys when AutoTone is
    // enabled but not yet measured. Keep `AutoTone` in `clean.settings` so `apply.rs`
    // recognizes those placeholders as unmeasured rather than out of range; with
    // `image = None`, `apply_auto_tone` is a no-op.
    let exposure_measured = clean.settings.get("Exposure2012").is_some_and(|v| {
        v.trim()
            .parse::<f32>()
            .ok()
            .is_some_and(|n| n.is_finite() && n != -999999.)
    });
    if is_true_flag(&clean.settings, "AutoTone") && !exposure_measured {
        push_unique(&mut skipped, "AutoTone (photo-dependent)".into());
    }
    if is_true_flag(&clean.settings, "AutoGrayscaleMix")
        && is_true_flag(&clean.settings, "ConvertToGrayscale")
        && !clean.settings.keys().any(|k| k.starts_with("GrayMixer"))
    {
        push_unique(&mut skipped, "AutoGrayscaleMix (photo-dependent)".into());
        clean.settings.remove("AutoGrayscaleMix");
    }

    (clean, skipped)
}

fn is_true_flag(settings: &std::collections::BTreeMap<String, String>, key: &str) -> bool {
    settings
        .get(key)
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"))
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.iter().any(|existing| existing == &item) {
        list.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    fn xmp_doc(attrs: &str, children: &str) -> String {
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
   xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:PresetType="Normal"
   crs:ProcessVersion="6.7"
   crs:HasSettings="True"
   {attrs}>
   {children}
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#
        )
    }

    #[test]
    fn empty_xmp_preset_exports_exact_identity_cube() -> Result<()> {
        let xml = xmp_doc(
            r#"crs:CameraProfile="Embedded" crs:ConvertToGrayscale="""#,
            r#"<crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Neutral</rdf:li></rdf:Alt></crs:Name>
               <crs:Look crs:Name=""/>"#,
        );
        let exported = export_xmp_lut(
            Path::new("neutral.xmp"),
            &xml,
            &LutExportOptions {
                size: 17,
                title: None,
            },
        )?;
        assert_eq!(exported.title.as_deref(), Some("Neutral"));
        assert!(
            exported.lut.skipped.is_empty(),
            "{:?}",
            exported.lut.skipped
        );
        assert!(exported.lut.notes.is_empty(), "{:?}", exported.lut.notes);

        let last = 16.0_f32;
        for b in 0..17 {
            for g in 0..17 {
                for r in 0..17 {
                    assert_eq!(
                        exported.lut.at(r, g, b),
                        [r as f32 / last, g as f32 / last, b as f32 / last]
                    );
                }
            }
        }
        assert!(exported.cube.contains("TITLE \"Neutral\"\n"));
        assert!(exported.cube.contains("LUT_3D_SIZE 17\n"));
        assert!(exported.cube.contains("DOMAIN_MIN 0.0 0.0 0.0\n"));
        assert!(exported.cube.contains("DOMAIN_MAX 1.0 1.0 1.0\n"));
        Ok(())
    }

    #[test]
    fn pixelpeeper_style_xmp_bakes_color_and_records_skipped_settings() -> Result<()> {
        let xml = xmp_doc(
            r#"crs:Contrast2012="25"
               crs:Highlights2012="-40"
               crs:Shadows2012="35"
               crs:Whites2012="10"
               crs:Blacks2012="-12"
               crs:Clarity2012="15"
               crs:Texture="10"
               crs:GrainAmount="25"
               crs:Vibrance="18"
               crs:Saturation="-5"
               crs:HueAdjustmentRed="16"
               crs:SaturationAdjustmentBlue="-30"
               crs:SplitToningShadowHue="220"
               crs:SplitToningShadowSaturation="25"
               crs:SplitToningHighlightHue="45"
               crs:SplitToningHighlightSaturation="20"
               crs:RedHue="-8"
               crs:CameraProfile="Adobe Standard"
               crs:Exposure2012=""
               crs:WhiteBalance="Custom"
               crs:Temperature="6200"
               crs:Tint="+10"
               crs:PostCropVignetteAmount="-35"
               crs:Sharpness="40"
               crs:ConvertToGrayscale="False""#,
            r#"<crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Warm Film</rdf:li></rdf:Alt></crs:Name>
               <crs:ToneCurvePV2012>
                <rdf:Seq>
                 <rdf:li>0, 12</rdf:li>
                 <rdf:li>128, 138</rdf:li>
                 <rdf:li>255, 248</rdf:li>
                </rdf:Seq>
               </crs:ToneCurvePV2012>
               <crs:Look crs:Name=""/>"#,
        );

        let exported = export_xmp_lut(
            Path::new("warm_film.xmp"),
            &xml,
            &LutExportOptions {
                size: 17,
                title: None,
            },
        )?;

        // Black is lifted by the faded point curve (0 -> 12/255 ≈ 0.047).
        let black = exported.lut.at(0, 0, 0);
        assert!(
            black[0] > 0.02 && black[1] > 0.02 && black[2] > 0.02,
            "faded black curve should lift pure black: {black:?}"
        );

        // Skipped spatial/RAW settings are recorded in header comments.
        for expected in [
            "CameraProfile \"Adobe Standard\"",
            "RAW Kelvin White Balance",
            "Clarity2012",
            "Texture",
            "GrainAmount",
            "PostCropVignetteAmount",
            "Sharpness",
        ] {
            assert!(
                exported.lut.skipped.iter().any(|s| s.contains(expected)),
                "expected {expected} in skipped: {:?}",
                exported.lut.skipped
            );
            assert!(
                exported.cube.contains(expected),
                "expected {expected} in .cube header comments"
            );
        }
        assert!(
            exported
                .cube
                .contains("Shadows2012 (+35), Highlights2012 (-40)")
        );

        // Verify the exact number of RGB data lines matches 17³ = 4913.
        let data_lines: Vec<&str> = exported
            .cube
            .lines()
            .filter(|line| {
                let l = line.trim();
                !l.is_empty()
                    && !l.starts_with('#')
                    && !l.starts_with("TITLE")
                    && !l.starts_with("LUT_3D_SIZE")
                    && !l.starts_with("DOMAIN_MIN")
                    && !l.starts_with("DOMAIN_MAX")
            })
            .collect();
        assert_eq!(data_lines.len(), 17 * 17 * 17);
        Ok(())
    }

    #[test]
    fn monochrome_and_relative_wb_xmp_work_as_expected() -> Result<()> {
        let bw_xml = xmp_doc(
            r#"crs:ConvertToGrayscale="True" crs:GrayMixerRed="60" crs:GrayMixerBlue="-60""#,
            "",
        );
        let bw = export_xmp_lut(
            Path::new("bw.xmp"),
            &bw_xml,
            &LutExportOptions {
                size: 9,
                title: Some("B&W Look".into()),
            },
        )?;
        assert_eq!(bw.title.as_deref(), Some("B&W Look"));
        let red_out = bw.lut.at(8, 0, 0);
        let blue_out = bw.lut.at(0, 0, 8);
        assert!((red_out[0] - red_out[1]).abs() < 1e-4);
        assert!((blue_out[0] - blue_out[2]).abs() < 1e-4);
        assert!(red_out[0] > blue_out[0] + 0.15);

        let wb_xml = xmp_doc(
            r#"crs:IncrementalTemperature="40" crs:IncrementalTint="15""#,
            "",
        );
        let wb = export_xmp_lut(
            Path::new("warm.xmp"),
            &wb_xml,
            &LutExportOptions {
                size: 9,
                title: None,
            },
        )?;
        let mid = wb.lut.at(4, 4, 4);
        assert!(mid[0] > mid[2] + 0.03, "expected warm shift, got {mid:?}");
        assert!(wb.lut.skipped.is_empty(), "{:?}", wb.lut.skipped);
        Ok(())
    }

    #[test]
    fn disabled_panel_switch_suppresses_its_adjustments() -> Result<()> {
        let xml = xmp_doc(
            r#"crs:EnableColorAdjustments="False" crs:HueAdjustmentRed="100" crs:SaturationAdjustmentRed="-100""#,
            "",
        );
        let exported = export_xmp_lut(
            Path::new("disabled.xmp"),
            &xml,
            &LutExportOptions {
                size: 9,
                title: None,
            },
        )?;
        let last = 8.0_f32;
        assert_eq!(exported.lut.at(7, 1, 1), [7. / last, 1. / last, 1. / last]);
        Ok(())
    }

    #[test]
    fn newline_in_xmp_profile_cannot_inject_cube_keywords() -> Result<()> {
        let xml = xmp_doc(
            r#"crs:CameraProfile="Evil&#10;LUT_3D_SIZE 2&#10;0 0 0""#,
            "",
        );
        let exported = export_xmp_lut(
            Path::new("crafted.xmp"),
            &xml,
            &LutExportOptions {
                size: 5,
                title: None,
            },
        )?;
        let lut_size_lines: Vec<&str> = exported
            .cube
            .lines()
            .filter(|l| l.trim_start().starts_with("LUT_3D_SIZE"))
            .collect();
        assert_eq!(lut_size_lines, vec!["LUT_3D_SIZE 5"]);
        let data_lines: Vec<&str> = exported
            .cube
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty()
                    && !t.starts_with('#')
                    && !t.starts_with("TITLE")
                    && !t.starts_with("LUT_3D_SIZE")
                    && !t.starts_with("DOMAIN_")
            })
            .collect();
        assert_eq!(data_lines.len(), 5 * 5 * 5);
        Ok(())
    }

    #[test]
    fn invalid_spatial_detail_key_does_not_roll_back_basic_tone_settings() -> Result<()> {
        let xml = xmp_doc(
            r#"crs:Contrast2012="40" crs:SharpenRadius="99" crs:Sharpness="50""#,
            "",
        );
        let exported = export_xmp_lut(
            Path::new("bad_sharpen.xmp"),
            &xml,
            &LutExportOptions {
                size: 9,
                title: None,
            },
        )?;
        assert!(exported.warnings.is_empty(), "{:?}", exported.warnings);
        assert!(
            exported.lut.skipped.iter().any(|s| s.contains("Sharpness")),
            "{:?}",
            exported.lut.skipped
        );
        // Contrast +40 must still darken shadows (node 2/8 = 0.25) and lift highlights.
        let shadow = exported.lut.at(2, 2, 2);
        assert!(
            shadow[0] < 0.23,
            "Contrast +40 should survive invalid SharpenRadius: {shadow:?}"
        );
        Ok(())
    }

    #[test]
    fn unmeasured_auto_tone_placeholder_is_reported_as_skipped() -> Result<()> {
        let xml = xmp_doc(
            r#"crs:AutoTone="True" crs:Exposure2012="-999999" crs:Contrast2012="-999999" crs:Saturation="-50""#,
            "",
        );
        let exported = export_xmp_lut(
            Path::new("auto_tone.xmp"),
            &xml,
            &LutExportOptions {
                size: 5,
                title: None,
            },
        )?;
        assert!(exported.warnings.is_empty(), "{:?}", exported.warnings);
        assert!(
            exported
                .lut
                .skipped
                .iter()
                .any(|s| s.contains("AutoTone (photo-dependent)")),
            "{:?}",
            exported.lut.skipped
        );
        assert!(exported.cube.contains("AutoTone (photo-dependent)"));
        // Real non-placeholder Basic settings in the same preset still apply.
        let red_out = exported.lut.at(4, 0, 0);
        assert!(
            red_out[1] > 0.10,
            "Saturation -50 should still apply beside unmeasured AutoTone: {red_out:?}"
        );
        Ok(())
    }
}
