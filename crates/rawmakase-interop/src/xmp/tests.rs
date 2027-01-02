use super::*;
use crate::xml::ns::{CRS, RDF};
use crate::{camera_data::Metadata, model::recipe::Recipe};
use anyhow::{Context, Result};
use std::path::Path;
fn xml(attrs: &str, body: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><r:RDF xmlns:r="{RDF}"><r:Description xmlns:c="{CRS}" {attrs}>{body}</r:Description></r:RDF></x:xmpmeta>"#
    )
}
/// A Look without a UUID resolves only enhanced profiles, never a same-named
/// non-enhanced DCP.
#[test]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
fn look_without_uuid_does_not_match_same_named_dcp() -> Result<()> {
    let m = Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        wb: [2., 1., 1.5],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let mut dcp = crate::camera_profiles::open::standard(&m).unwrap();
    dcp.name = "Same Name".into();
    assert!(dcp.enhanced.is_none());
    let profiles = vec![std::sync::Arc::new(dcp)];
    let xmp_text = xml(
        r#"c:PresetType="Normal" c:Version="15.0""#,
        r#"<c:Look><r:Description c:Name="Same Name"/></c:Look>"#,
    );
    let preset = parse(Path::new("look-only.xmp"), &xmp_text)?;
    assert_eq!(preset.look, "Same Name");
    assert!(!preset.look_available(&m, &profiles));
    assert!(
        preset
            .apply(
                &Recipe::with_profiles(&m, &profiles),
                &m,
                &profiles,
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .is_err()
    );
    // By contrast, profile_named finds the DCP directly.
    assert!(profile_named("Same Name", &m, &profiles).is_some());
    assert!(look_named("Same Name", None, &m, &profiles).is_none());
    Ok(())
}

/// Packets and presets of earlier releases named the operators and white balance a
/// recipe kept from before they were measured. One engine renders every edit now:
/// those markers are ignored, whatever they say, and no longer written.
#[test]
fn markers_of_earlier_releases_are_ignored() -> Result<()> {
    let m = Metadata {
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let fresh = Recipe::with_profiles(&m, &[]);
    let text = write::packet(
        &fresh,
        &m,
        &write::Photo {
            settings: true,
            ..Default::default()
        },
    );
    assert!(!text.contains("RAWmakaseOriginal"), "{text}");
    assert!(!text.contains("RAWmakaseMarkers"), "{text}");
    assert!(!text.contains("RAWmakaseWhiteBalanceModel"), "{text}");
    let plain = r#"c:Temperature="5000" c:Tint="10" c:Sharpness="40" c:Clarity2012="20""#;
    let expected = parse(Path::new("plain.xmp"), &xml(plain, ""))?.apply(
        &fresh,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    for markers in [
        r#"c:RAWmakaseMarkers="2""#,
        r#"c:RAWmakaseMarkers="3" c:RAWmakaseOriginal="Sharpening,Clarity""#,
        r#"c:RAWmakaseWhiteBalanceModel="Original""#,
        r#"c:RAWmakaseWhiteBalanceModel="Unknown""#,
        r#"c:RAWmakasePreset="1""#,
        r#"c:RAWmakasePreset="2""#,
    ] {
        let attrs = format!("{markers} {plain}");
        let back = parse(Path::new("old.xmp"), &xml(&attrs, ""))?.apply(
            &fresh,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert_eq!(
            Recipe {
                preset_name: expected.preset_name.clone(),
                ..back
            },
            expected,
            "{markers}"
        );
    }
    Ok(())
}

#[test]
fn lenient_white_balance_failure_preserves_its_basic_edits() -> Result<()> {
    let m = Metadata {
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let base = Recipe {
        temperature: 5100.,
        tint: 7.,
        wb: [1.1, 1., 0.9],
        ..Recipe::default()
    };
    for attrs in [
        r#"c:Temperature="broken" c:Exposure2012="0.7""#,
        r#"c:WhiteBalance="Unsupported" c:Exposure2012="0.7""#,
    ] {
        let preset = parse(Path::new("broken-wb.xmp"), &xml(attrs, ""))?;
        let (back, warnings) = preset.apply_lenient(
            &base,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert!(!warnings.is_empty());
        assert_eq!(
            (back.temperature, back.tint, back.wb),
            (base.temperature, base.tint, base.wb)
        );
        assert_eq!(back.exposure, 0.7);
    }
    Ok(())
}

/// A photo whose Auto results are fixed, recording what applying settings asked.
#[derive(Default)]
struct FakeMeasures {
    white_balance_crops: std::cell::RefCell<Vec<[f32; 4]>>,
    gray_mix_widths: std::cell::RefCell<Vec<u32>>,
    /// The settings each Auto Tone was asked to measure the photo under.
    tone_bases: std::cell::RefCell<Vec<Recipe>>,
}
impl FakeMeasures {
    const WB: [f32; 3] = [1.5, 1., 1.25];
    const MIX: [f32; 8] = [-0.1, -0.2, -0.2, -0.3, -0.2, 0.1, 0.2, 0.];
    /// Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Vibrance, Saturation.
    const TONE: [f32; 8] = [0.85, 0.06, -0.62, 0.48, 0.21, -0.17, 0.15, 0.04];
    fn tone(r: &Recipe) -> [f32; 8] {
        [
            r.exposure,
            r.contrast,
            r.highlights,
            r.shadows,
            r.whites,
            r.blacks,
            r.vibrance,
            r.saturation,
        ]
    }
    /// How many times applying asked anything of the photo.
    fn asked(&self) -> usize {
        self.white_balance_crops.borrow().len()
            + self.gray_mix_widths.borrow().len()
            + self.tone_bases.borrow().len()
    }
}
impl PhotoMeasures for FakeMeasures {
    fn auto_tone(&self, base: &Recipe) -> Result<Recipe> {
        self.tone_bases.borrow_mut().push(base.clone());
        let [
            exposure,
            contrast,
            highlights,
            shadows,
            whites,
            blacks,
            vibrance,
            saturation,
        ] = Self::TONE;
        Ok(Recipe {
            exposure,
            contrast,
            highlights,
            shadows,
            whites,
            blacks,
            vibrance,
            saturation,
            ..base.clone()
        })
    }
    fn auto_white_balance(&self, base: &Recipe) -> Result<Recipe> {
        self.white_balance_crops.borrow_mut().push(base.crop);
        Ok(Recipe {
            wb: Self::WB,
            temperature: 4321.,
            tint: 12.,
            ..base.clone()
        })
    }
    fn auto_gray_mix(&self, _r: &Recipe, m: &Metadata) -> [f32; 8] {
        self.gray_mix_widths.borrow_mut().push(m.width);
        Self::MIX
    }
}
#[test]
fn legacy_split_toning_restores_full_overlap_but_modern_presets_preserve_it() -> Result<()> {
    let mut base = Recipe::default();
    base.grading[1] = [0.3, 0.4, 0.2];
    base.effects.global_grade = [0.5, 0.6, -0.1];
    base.effects.blending = 0.2;
    let old = parse(
        Path::new("old.xmp"),
        &xml(
            r#"c:SplitToningShadowHue="240" c:SplitToningShadowSaturation="50""#,
            "",
        ),
    )?;
    let r = old.apply(
        &base,
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.grading[0], [2. / 3., 0.5, 0.]);
    assert_eq!(r.effects.blending, 1.);
    assert_eq!(r.grading[1], [0.; 3]);
    assert_eq!(r.effects.global_grade, [0.; 3]);
    let modern = parse(
        Path::new("modern.xmp"),
        &xml(
            r#"c:SplitToningShadowHue="240" c:ColorGradeBlending="75""#,
            "",
        ),
    )?;
    let r = modern.apply(
        &base,
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.effects.blending, 0.75);
    assert_eq!(r.grading[1], base.grading[1]);
    assert_eq!(r.effects.global_grade, base.effects.global_grade);
    Ok(())
}

#[test]
fn photo_sidecar_empty_point_colors_and_preset_provenance() {
    let sentinel = vec!["-1.000000"; 19].join(", ");
    let body = format!(
        "<c:PointColors><r:Seq><r:li>{sentinel}</r:li></r:Seq></c:PointColors><c:ColorVariance><r:Seq><r:li>-50</r:li></r:Seq></c:ColorVariance><c:Preset><r:Description c:Amount=\"100\"><c:Parameters><r:Description c:Exposure2012=\"7\"/></c:Parameters></r:Description></c:Preset>"
    );
    let attrs = "xmlns:ps=\"http://ns.adobe.com/photoshop/1.0/\" ps:SidecarForExtension=\"RAF\" c:Exposure2012=\"0.5\" c:HDREditMode=\"0\" c:CurveRefineSaturation=\"100\"";
    let text = xml(attrs, &body);
    let p = parse(Path::new("photo.xmp"), &text).unwrap();
    assert!(p.blockers.is_empty(), "{:?}", p.blockers);
    let r = p
        .apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert_eq!(r.exposure, 0.5);
    assert!(r.point_colors.is_empty());
    let hdr = text.replace("c:HDREditMode=\"0\"", "c:HDREditMode=\"1\"");
    let r = parse(Path::new("hdr.xmp"), &hdr)
        .unwrap()
        .apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert!(r.hdr.is_active());
    // With an adjustment HDR does not render yet, HDR on is kept, not dropped: the
    // HDR master is what is refused (`model::hdr::check_recipe`).
    let clarity = hdr.replace(
        "c:Exposure2012=\"0.5\"",
        "c:Exposure2012=\"0.5\" c:Clarity2012=\"60\"",
    );
    let p = parse(Path::new("hdr.xmp"), &clarity).unwrap();
    let r = p
        .apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert!(r.hdr.is_active() && r.effects.clarity > 0.);
    let error = crate::model::hdr::check_recipe(&r).unwrap_err().to_string();
    assert!(error.contains("not supported in HDR"), "{error}");
}

/// Swatches as Camera Raw 18.7 stores them: hue in sixths of a turn, then saturation,
/// value, the three shifts, Range and the hue, saturation and luminance ranges.
const SWATCH: &str = "0.425300, 0.729800, 0.603400, 0.500000, -0.300000, 0.200000, 0.500000, 0.000000, 0.333333, 0.666667, 1.000000, 0.000000, 0.549800, 0.909800, 1.000000, 0.072700, 0.622700, 0.982700, 1.000000";

// The same swatch as SWATCH, in Lightroom Classic's catalog field order.
const LUA_SWATCH: &str = "{
    HueRange = { LowerFull = 0.333333, LowerNone = 0, UpperFull = 0.666667, UpperNone = 1 },
    HueShift = 0.5,
    LumRange = { LowerFull = 0.6227, LowerNone = 0.0727, UpperFull = 0.9827, UpperNone = 1 },
    LumScale = 0.2,
    RangeAmount = 0.5,
    SatRange = { LowerFull = 0.5498, LowerNone = 0, UpperFull = 0.9098, UpperNone = 1 },
    SatScale = -0.3,
    SrcHue = 0.4253,
    SrcLum = 0.6034,
    SrcSat = 0.7298,
}";

#[test]
fn catalog_point_color_round_trips_through_xmp() -> Result<()> {
    let m = Metadata::default();
    let text = format!("s = {{ PointColors = {{ {LUA_SWATCH}, }} }}");
    let (recipe, warnings) = crate::lr_develop::convert_develop(&text, &m, &[], None)?;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(recipe.point_colors.len(), 1);
    assert_eq!(recipe.point_colors[0].variance, 0.);

    let photo = write::Photo {
        settings: true,
        ..Default::default()
    };
    let packet = write::packet(&recipe, &m, &photo);
    assert!(packet.contains(&format!("<rdf:li>{SWATCH}</rdf:li>")));
    let (again, _) = crate::lr_develop::convert_develop(&packet, &m, &[], None)?;
    assert_eq!(again.point_colors, recipe.point_colors);
    Ok(())
}

#[test]
fn catalog_point_colors_keep_variances_in_swatch_order() -> Result<()> {
    let invalid = LUA_SWATCH.replace("0.4253", "6");
    let second = LUA_SWATCH
        .replace("0.4253", "5.95")
        .replace("RangeAmount = 0.5", "RangeAmount = 0.2");
    let text = format!(
        r#"s = {{ PointColors = {{ {LUA_SWATCH}, {invalid}, {second}, "{SWATCH}" }},
                   ColorVariance = {{ 0.4, 0, -0.25 }} }}"#
    );
    let (r, warnings) = crate::lr_develop::convert_develop(&text, &Metadata::default(), &[], None)?;
    assert!(warnings.is_empty(), "{warnings:?}");
    let swatches: Vec<_> = r
        .point_colors
        .iter()
        .map(|p| (p.source[0], p.range, p.variance))
        .collect();
    assert_eq!(
        swatches,
        [(0.4253, 0.5, 0.4), (5.95, 0.2, -0.25), (0.4253, 0.5, 0.)]
    );
    Ok(())
}

#[test]
fn malformed_catalog_point_colors_warn_without_losing_other_edits() -> Result<()> {
    for item in [
        LUA_SWATCH.replace("SrcLum = 0.6034,", ""),
        LUA_SWATCH.replace("LumRange =", "OtherRange ="),
        LUA_SWATCH.replace("LowerNone = 0.0727", "LowerNone = {}"),
        LUA_SWATCH.replace("SatScale = -0.3", "SatScale = false"),
        LUA_SWATCH.replace("0.4253", "NaN"),
        LUA_SWATCH.replace("0.4253", "1e300"),
        format!("{LUA_SWATCH}, 0.5"),
    ] {
        let text = format!("s = {{ Exposure2012 = 1.25, PointColors = {{ {item} }} }}");
        let (r, warnings) =
            crate::lr_develop::convert_develop(&text, &Metadata::default(), &[], None)?;
        assert_eq!(r.exposure, 1.25);
        assert!(r.point_colors.is_empty(), "{item}");
        assert_eq!(warnings.len(), 1, "{item}: {warnings:?}");
        assert!(warnings[0].contains("Point"), "{warnings:?}");
    }
    Ok(())
}

#[test]
fn point_colors_import_and_write_back() {
    let second = "5.950000, 0.550000, 0.450000, -0.400000, 0.000000, 0.000000, 0.200000, 0.000000, 0.200000, 0.600000, 1.000000, 0.000000, 0.370000, 0.730000, 1.000000, 0.000000, 0.522000, 0.882000, 1.000000";
    let invalid = SWATCH.replacen("0.425300", "6.100000", 1);
    let body = format!(
        "<c:PointColors><r:Seq><r:li>{SWATCH}</r:li><r:li>{invalid}</r:li><r:li>{second}</r:li></r:Seq></c:PointColors><c:ColorVariance><r:Seq><r:li>0.400000</r:li><r:li>0</r:li><r:li>-0.250000</r:li></r:Seq></c:ColorVariance>"
    );
    let p = parse(
        Path::new("photo.xmp"),
        &xml("c:Exposure2012=\"0.5\"", &body),
    )
    .unwrap();
    assert!(p.blockers.is_empty(), "{:?}", p.blockers);
    let r = p
        .apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    // Camera Raw drops the swatch whose hue is out of range; variances stay paired.
    assert_eq!(r.point_colors.len(), 2);
    let [a, b] = [r.point_colors[0], r.point_colors[1]];
    assert_eq!(a.source, [0.4253, 0.7298, 0.6034]);
    assert_eq!(a.shift, [0.5, -0.3, 0.2]);
    assert_eq!(a.variance, 0.4);
    assert_eq!((b.source[0], b.range, b.variance), (5.95, 0.2, -0.25));
    assert_eq!(b.hue_range, [0., 0.2, 0.6, 1.]);
    // Written back as Camera Raw writes them, and read again unchanged.
    let photo = crate::xmp::write::Photo {
        settings: true,
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&r, &Metadata::default(), &photo);
    assert!(
        packet.contains(&format!("<rdf:li>{SWATCH}</rdf:li>")),
        "{packet}"
    );
    let again = parse(Path::new("again.xmp"), &packet).unwrap();
    let swatches = crate::model::point_color::parse_list(
        &again.settings["PointColors"],
        again.settings.get("ColorVariance").map(String::as_str),
    );
    assert_eq!(swatches.unwrap(), r.point_colors);
    // A photo without swatches writes none.
    let none = crate::xmp::write::packet(&Recipe::default(), &Metadata::default(), &photo);
    assert!(!none.contains("PointColors"));
}

#[test]
fn resolved_photo_white_balance_differs_from_as_shot_preset() -> Result<()> {
    let m = Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let attrs = r#"c:WhiteBalance="As Shot" c:Temperature="6500" c:Tint="25""#;
    let preset = parse(Path::new("preset.xmp"), &xml(attrs, ""))?;
    let result = preset.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(result.wb, [1.; 3]);
    let sidecar = parse(
        Path::new("photo.xmp"),
        &xml(
            &format!(
                r#"{attrs} xmlns:ps="http://ns.adobe.com/photoshop/1.0/" ps:SidecarForExtension="RAF""#
            ),
            "",
        ),
    )?;
    let result = sidecar.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(result.temperature, 6500.);
    assert_eq!(result.tint, 25.);
    assert_ne!(result.wb, [1.; 3]);
    Ok(())
}
/// An angle a preset or sidecar gives is not the Crop panel's Auto, even when it is
/// Auto's own number; one that gives none leaves Auto as it was.
#[test]
fn a_crop_angle_from_xmp_is_not_auto() -> Result<()> {
    use crate::model::transform::AutoStraighten;
    let m = Metadata::default();
    let mut auto = Recipe::default();
    auto.set_auto_straighten(Some(0.));
    let angle = parse(Path::new("preset.xmp"), &xml(r#"c:CropAngle="0""#, ""))?;
    assert_eq!(
        angle
            .apply(
                &auto,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )?
            .straighten_auto,
        None
    );
    let exposure = parse(Path::new("preset.xmp"), &xml(r#"c:Exposure2012="0.5""#, ""))?;
    assert_eq!(
        exposure
            .apply(
                &auto,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )?
            .auto_straighten(),
        Some(AutoStraighten::Measured(0.))
    );
    Ok(())
}

#[test]
fn named_white_balance_presets_apply_their_values() -> Result<()> {
    let m = Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    // A preset naming Lightroom's Daylight without values gets the menu's Daylight.
    let preset = parse(
        Path::new("preset.xmp"),
        &xml(r#"c:WhiteBalance="Daylight""#, ""),
    )?;
    // Applied over Auto, it no longer reads as Auto.
    let auto = Recipe {
        auto_white_balance: Some([5500., 10.]),
        ..Default::default()
    };
    let r = preset.apply(
        &auto,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!((r.temperature, r.tint), (5500., 10.));
    assert_eq!(r.auto_white_balance, None);
    // Stored values win, and one missing value falls back to the name's.
    let attrs = r#"c:WhiteBalance="Flash" c:Temperature="5300""#;
    let preset = parse(Path::new("preset.xmp"), &xml(attrs, ""))?;
    let r = preset.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!((r.temperature, r.tint), (5300., 0.));
    assert!(
        parse(
            Path::new("preset.xmp"),
            &xml(r#"c:WhiteBalance="Moonlight""#, "")
        )?
        .apply(
            &Recipe::default(),
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none()
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn auto_white_balance_presets_use_the_wb_menus_auto() -> Result<()> {
    let m = Metadata {
        width: 32,
        height: 24,
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    // Measured on the preset's crop.
    let attrs =
        r#"c:WhiteBalance="Auto" c:CropLeft="0" c:CropTop="0" c:CropRight="0.45" c:CropBottom="1""#;
    let preset = parse(Path::new("preset.xmp"), &xml(attrs, ""))?;
    let photo = FakeMeasures::default();
    let result = preset.apply(
        &Recipe::default(),
        &m,
        &[],
        Some(&photo),
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(result.crop, [0., 0., 0.45, 1.]);
    assert_eq!(
        photo.white_balance_crops.borrow().as_slice(),
        [[0., 0., 0.45, 1.]]
    );
    assert_eq!(
        (result.wb, result.temperature, result.tint),
        (FakeMeasures::WB, 4321., 12.)
    );
    Ok(())
}
/// A photo the camera cropped to 1:1 starts with that crop, which Camera Raw writes
/// as a crop of the whole frame (CR3 from an EOS M6 Mark II through DNG Converter:
/// CropLeft 0.166667, CropRight 0.833333, HasCrop True). Lightroom's crop values
/// replace it, all four with or without HasCrop; HasCrop False without all four is the
/// whole frame; an edit without crop keeps it.
#[test]
fn lightroom_crops_are_relative_to_the_frame_around_the_camera_crop() -> Result<()> {
    let m = Metadata {
        width: 6984,
        height: 4660,
        crop_left: 12,
        crop_top: 12,
        crop_width: 6960,
        crop_height: 4640,
        camera_crop: Some([1. / 6., 0., 5. / 6., 1.]),
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let base = Recipe::with_profiles(&m, &[]);
    assert_eq!(base.crop, [1. / 6., 0., 5. / 6., 1.]);
    let apply = |attrs: &str| -> Result<Recipe> {
        parse(Path::new("photo.xmp"), &xml(attrs, ""))?.apply(
            &base,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    let adobe = r#"c:HasCrop="True" c:CropTop="0" c:CropLeft="0.166667" c:CropBottom="1" c:CropRight="0.833333""#;
    let square = apply(adobe)?.crop;
    for (got, want) in square.iter().zip([0.166667, 0., 0.833333, 1.]) {
        assert!((got - want).abs() < 1e-6, "{square:?}");
    }
    let wider =
        r#"c:HasCrop="True" c:CropTop="0" c:CropLeft="0.1" c:CropBottom="1" c:CropRight="0.9""#;
    assert_eq!(apply(wider)?.crop, [0.1, 0., 0.9, 1.]);
    assert_eq!(apply(r#"c:HasCrop="False""#)?.crop, [0., 0., 1., 1.]);
    let ignored = r#"c:HasCrop="False" c:CropLeft="0.3" c:CropRight="0.7""#;
    assert_eq!(apply(ignored)?.crop, [0., 0., 1., 1.]);
    // Camera Raw crops to all four corners even with HasCrop False (corners 0.1 to 0.9
    // on a synthetic chart render cropped, docs/transform.md).
    let unflagged =
        r#"c:HasCrop="False" c:CropTop="0" c:CropLeft="0.3" c:CropBottom="1" c:CropRight="0.7""#;
    assert_eq!(apply(unflagged)?.crop, [0.3, 0., 0.7, 1.]);
    let uncropped =
        r#"c:HasCrop="False" c:CropLeft="0" c:CropTop="0" c:CropRight="1" c:CropBottom="1""#;
    assert_eq!(apply(uncropped)?.crop, [0., 0., 1., 1.]);
    assert_eq!(apply(r#"c:Exposure2012="0.5""#)?.crop, base.crop);
    // Written back as Camera Raw writes it, and read back the same.
    let packet = write::packet(
        &base,
        &m,
        &write::Photo {
            settings: true,
            ..Default::default()
        },
    );
    assert!(packet.contains(r#"crs:HasCrop="True""#), "{packet}");
    assert!(packet.contains(r#"crs:CropLeft="0.166667""#), "{packet}");
    Ok(())
}
/// Lightroom records crops on the unrotated frame. A Canon EOS Rebel T6i CR2 held
/// upright (orientation 5) and shot at 4:3 starts at the 5334 × 4000 middle of its
/// 6000 × 4000 sensor; Camera Raw writes CropLeft 0.0555, CropRight 0.9445 and
/// renders it 3:4, so the crop cuts the photo's height, not its width (#483).
#[test]
fn lightroom_crops_of_a_photo_held_upright_are_of_the_unrotated_frame() -> Result<()> {
    let m = Metadata {
        width: 6024,
        height: 4022,
        crop_left: 12,
        crop_top: 12,
        crop_width: 6000,
        crop_height: 4000,
        flip: 5,
        camera_crop: Some([333. / 6000., 0., 5667. / 6000., 1.]),
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let near = |got: [f32; 4], want: [f32; 4]| {
        assert!(
            got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-4),
            "{got:?} != {want:?}"
        );
    };
    let base = Recipe::with_profiles(&m, &[]);
    near(base.crop, [0., 0.0555, 1., 0.9445]);
    let apply = |m: &Metadata, attrs: &str| -> Result<Recipe> {
        parse(Path::new("photo.xmp"), &xml(attrs, ""))?.apply(
            &base,
            m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    let adobe = r#"c:HasCrop="True" c:CropTop="0" c:CropLeft="0.0555" c:CropBottom="1" c:CropRight="0.9445""#;
    let r = apply(&m, adobe)?;
    near(r.crop, [0., 0.0555, 1., 0.9445]);
    // Written back on the unrotated frame, as Camera Raw wrote it.
    let photo = write::Photo {
        settings: true,
        ..Default::default()
    };
    let packet = write::packet(&r, &m, &photo);
    assert!(packet.contains(r#"crs:CropLeft="0.055500""#), "{packet}");
    assert!(packet.contains(r#"crs:CropTop="0.000000""#), "{packet}");
    // One value alone moves only that side of the sensor.
    near(
        apply(&m, r#"c:CropTop="0.25""#)?.crop,
        [0.25, 0.0555, 1., 0.9445],
    );
    // A value past the opposite edge is an invalid crop, not a reordered one.
    assert!(apply(&m, r#"c:CropLeft="0.95""#).is_err());
    // Turned a quarter clockwise (orientation 6), the sensor's left half is the top.
    let cw = Metadata {
        flip: 6,
        camera_crop: None,
        ..m
    };
    let left =
        r#"c:HasCrop="True" c:CropTop="0" c:CropLeft="0" c:CropBottom="1" c:CropRight="0.5""#;
    let r = apply(&cw, left)?;
    near(r.crop, [0., 0., 1., 0.5]);
    assert!(write::packet(&r, &cw, &photo).contains(r#"crs:CropRight="0.500000""#));
    // A preset RAWmakase wrote before this (marked 1) holds the crop as shown.
    let legacy = format!(r#"c:RAWmakasePreset="1" {left}"#);
    near(apply(&cw, &legacy)?.crop, [0., 0., 0.5, 1.]);
    // Presets written now carry it unrotated, and read back as drawn.
    let drawn = Recipe {
        crop: [0., 0., 1., 0.5],
        ..base.clone()
    };
    let preset = crate::xmp::preset_write::preset(
        &drawn,
        &cw,
        &crate::xmp::preset_write::PresetInfo::new("Top", "Mine"),
        &crate::model::settings_groups::GroupSelection::all(),
    );
    let back = parse(Path::new("top.xmp"), &preset)?.apply(
        &base,
        &cw,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    near(back.crop, drawn.crop);
    Ok(())
}
/// A crop past 0–1 writes a preset that reads back: kept where it lies on the turned
/// photo, and as rendered where it no longer does (Straighten changed after a Lightroom
/// crop was read).
#[test]
fn presets_of_crops_past_the_frame_read_back() -> Result<()> {
    let m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let base = Recipe::with_profiles(&m, &[]);
    for (rotation, crop, straighten, want) in [
        // On the photo turned by 3°.
        (0, [-0.02, 0.1, 1.02, 0.9], 3., [-0.02, 0.1, 1.02, 0.9]),
        (0, [-0.02, 0.1, 1.02, 0.9], 0., [0., 0.1, 1., 0.9]),
        // XMP leaves Rotate out, so a crop is converted on the photo before Rotate
        // (3000 × 2000 here, though it renders on the 2000 × 3000 one). This crop
        // reaches past that photo, so it writes its part inside 0–1, which reads back
        // as written.
        (1, [0.1, -0.02, 0.9, 1.02], 3., [0.1, 0., 0.9, 1.]),
        // Wholly past the photo once nearly level.
        (0, [1.01, 0.3, 1.02, 0.4], 0.01, [0., 0., 1., 1.]),
        (0, [1.01, 0.3, 1.02, 0.4], 0., [0., 0., 1., 1.]),
    ] {
        // Rotate stays out of XMP, so the preset is applied to the photo as rotated.
        let base = Recipe {
            rotation,
            ..base.clone()
        };
        let drawn = Recipe {
            crop,
            straighten,
            ..base.clone()
        };
        let preset = crate::xmp::preset_write::preset(
            &drawn,
            &m,
            &crate::xmp::preset_write::PresetInfo::new("Crop", "Mine"),
            &crate::model::settings_groups::GroupSelection::all(),
        );
        let back = parse(Path::new("crop.xmp"), &preset)?.apply(
            &base,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert!(
            back.crop
                .iter()
                .zip(want)
                .all(|(g, w)| (g - w).abs() < 1e-3),
            "{crop:?} at {straighten}: {:?}",
            back.crop
        );
        assert!((back.straighten - straighten).abs() < 1e-3, "{crop:?}");
    }
    Ok(())
}
/// Lightroom's `CropAngle` turns the photo the other way from Straighten, and its
/// corners are opposite corners of the turned crop (#1059). Sizes are Camera Raw's
/// renders of a synthetic 970 × 742 chart (docs/transform.md).
#[test]
fn lightroom_crop_angle_turns_its_crop() -> Result<()> {
    use crate::model::image_frame::straighten_zoom;
    let m = Metadata {
        width: 970,
        height: 742,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let base = Recipe::with_profiles(&m, &[]);
    let apply = |m: &Metadata, attrs: &str| -> Result<Recipe> {
        parse(Path::new("photo.xmp"), &xml(attrs, ""))?.apply(
            &base,
            m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    // The output's size in the photo's pixels, as shown.
    let size = |r: &Recipe, [w, h]: [f32; 2]| {
        let zoom = straighten_zoom(r.straighten, [w, h]);
        [
            (r.crop[2] - r.crop[0]) * w / zoom,
            (r.crop[3] - r.crop[1]) * h / zoom,
        ]
    };
    let near = |got: [f32; 2], want: [f32; 2]| {
        assert!(
            (got[0] - want[0]).abs() < 1. && (got[1] - want[1]).abs() < 1.,
            "{got:?} != {want:?}"
        );
    };
    let turned = r#"c:HasCrop="True" c:CropLeft="0.1" c:CropTop="0.1" c:CropRight="0.9" c:CropBottom="0.9" c:CropAngle="5""#;
    let r = apply(&m, turned)?;
    assert_eq!(r.straighten, -5.);
    near(size(&r, [970., 742.]), [825., 524.]);
    // On a photo the camera turned a quarter, the same crop of the sensor, turned with it.
    let portrait = Metadata {
        flip: 6,
        ..m.clone()
    };
    let p = apply(&portrait, turned)?;
    assert_eq!(p.straighten, -5.);
    near(size(&p, [742., 970.]), [524., 825.]);
    // With an angle but not all four corners, Camera Raw leaves the photo unturned.
    for attrs in [
        r#"c:CropAngle="5""#,
        r#"c:HasCrop="True" c:CropAngle="5""#,
        r#"c:HasCrop="False" c:CropAngle="5""#,
    ] {
        let r = apply(&m, attrs)?;
        assert_eq!((r.straighten, r.crop), (0., [0., 0., 1., 1.]), "{attrs}");
    }
    // Some corners alone move their sides, as a preset that gives them does, but don't
    // turn the photo. (A sidecar with some corners Camera Raw leaves uncropped.)
    let left = apply(&m, r#"c:HasCrop="True" c:CropLeft="0.1" c:CropAngle="5""#)?;
    assert_eq!((left.straighten, left.crop), (0., [0.1, 0., 1., 1.]));
    // Corners on the whole frame turn, shrunk to fit at their aspect (Camera Raw: 922 ×
    // 585, shrunk to the photo itself).
    let whole = apply(
        &m,
        r#"c:HasCrop="True" c:CropLeft="0" c:CropTop="0" c:CropRight="1" c:CropBottom="1" c:CropAngle="5""#,
    )?;
    assert_eq!(whole.straighten, -5.);
    let [w, h] = size(&whole, [970., 742.]);
    assert!((w / h / (922. / 585.) - 1.).abs() < 0.005, "{w} × {h}");
    // At +45 the whole landscape frame makes no rectangle, and Camera Raw 19 renders it unturned.
    let flat = apply(
        &m,
        r#"c:HasCrop="True" c:CropLeft="0" c:CropTop="0" c:CropRight="1" c:CropBottom="1" c:CropAngle="45""#,
    )?;
    assert_eq!((flat.straighten, flat.crop), (0., [0., 0., 1., 1.]));

    // Written back, Lightroom's corners and angle, which read back as the same edit.
    let photo = write::Photo {
        settings: true,
        ..Default::default()
    };
    for (m, r) in [(&m, &r), (&portrait, &p)] {
        let packet = write::packet(r, m, &photo);
        assert!(packet.contains(r#"crs:CropAngle="+5.00""#), "{packet}");
        for (key, value) in [
            ("Left", "0.1"),
            ("Top", "0.1"),
            ("Right", "0.9"),
            ("Bottom", "0.9"),
        ] {
            assert!(
                packet.contains(&format!("crs:Crop{key}=\"{value}00000\"")),
                "{packet}"
            );
        }
    }
    // A photo straightened but not cropped is written as the largest crop at its
    // aspect inside the turned photo, not the whole frame Camera Raw would leave level.
    let straightened = Recipe {
        straighten: 3.,
        ..base.clone()
    };
    let packet = write::packet(&straightened, &m, &photo);
    assert!(packet.contains(r#"crs:CropAngle="-3.00""#), "{packet}");
    assert!(packet.contains(r#"crs:HasCrop="True""#), "{packet}");
    assert!(!packet.contains(r#"crs:CropLeft="0.000000""#), "{packet}");
    let back = parse(Path::new("back.xmp"), &packet)?.apply(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(back.straighten, 3.);
    assert!(
        back.crop
            .iter()
            .zip([0., 0., 1., 1.])
            .all(|(a, b)| (a - b).abs() < 1e-5),
        "{:?}",
        back.crop
    );

    // Presets RAWmakase wrote before (marked 2) hold its own crop and Straighten.
    let attrs = format!(r#"c:RAWmakasePreset="2" {turned}"#);
    let legacy = apply(&m, &attrs)?;
    assert_eq!((legacy.straighten, legacy.crop), (5., [0.1, 0.1, 0.9, 0.9]));
    let mirrored = Metadata {
        flip: 1,
        ..m.clone()
    };
    assert_eq!(apply(&mirrored, &attrs)?.straighten, 5.);
    // Presets written now carry Lightroom's, and read back as drawn.
    let drawn = Recipe {
        straighten: 4.,
        crop: [0.1, 0.2, 0.7, 0.9],
        ..base.clone()
    };
    let preset = crate::xmp::preset_write::preset(
        &drawn,
        &m,
        &crate::xmp::preset_write::PresetInfo::new("Level", "Mine"),
        &crate::model::settings_groups::GroupSelection::all(),
    );
    assert!(preset.contains(r#"crs:CropAngle="-4.00""#), "{preset}");
    let back = parse(Path::new("level.xmp"), &preset)?.apply(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(back.straighten, 4.);
    assert!(
        back.crop
            .iter()
            .zip(drawn.crop)
            .all(|(a, b)| (a - b).abs() < 1e-5),
        "{:?}",
        back.crop
    );
    Ok(())
}
/// A crop at the smallest size, written and read back at any angle and camera
/// orientation, loads: the corners' six decimals and the orientation's turn leave it
/// just under the minimum, which is widened back (found in #1072).
#[test]
fn the_smallest_crop_reads_back_in_every_orientation() -> Result<()> {
    let photo = write::Photo {
        settings: true,
        ..Default::default()
    };
    for flip in [0, 3, 5, 6] {
        let m = Metadata {
            width: 970,
            height: 742,
            flip,
            wb: [2., 1., 1.5],
            daylight_wb: [2., 1., 1.5],
            ..Default::default()
        };
        let base = Recipe::with_profiles(&m, &[]);
        for straighten in [-44.99, -5., -1.23, 0., 1.23, 30.] {
            for crop in [
                [0.75, 0.2, 0.7600001, 0.9],
                [0.3, 0.4, 0.3100001, 0.4100001],
                [0., 0.9899999, 0.5, 1.],
            ] {
                let r = Recipe {
                    straighten,
                    crop,
                    ..base.clone()
                };
                let packet = write::packet(&r, &m, &photo);
                let back = parse(Path::new("min.xmp"), &packet)?
                    .apply(
                        &base,
                        &m,
                        &[],
                        None,
                        &crate::lens::lensfun::installed::Handle::none(),
                    )
                    .with_context(|| format!("flip {flip}, {straighten}°, {crop:?}"))?;
                assert!(
                    back.crop
                        .iter()
                        .zip(crop)
                        .all(|(a, b)| (a - b).abs() < 1e-4),
                    "flip {flip}, {straighten}°, {crop:?}: {:?}",
                    back.crop
                );
            }
        }
    }
    Ok(())
}
#[test]
fn partial_preset_preserves_omitted_settings_and_zero_resets() -> Result<()> {
    let p = parse(
        Path::new("toolkit.xmp"),
        &xml(
            r#"c:Contrast2012="0" c:Saturation="-20" c:ConvertToGrayscale="False""#,
            "",
        ),
    )?;
    let mut r = Recipe {
        exposure: 1.7,
        contrast: 0.5,
        temperature: 4700.,
        ..Default::default()
    };
    r.effects.monochrome = true;
    let out = p.apply(
        &r,
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(out.exposure, 1.7);
    assert_eq!(out.temperature, 4700.);
    assert_eq!(out.contrast, 0.);
    assert!((out.saturation + 0.2).abs() < 1e-6);
    assert!(!out.effects.monochrome);
    Ok(())
}
#[test]
fn names_entities_and_rgb_curves_parse_with_namespace_aliases() -> Result<()> {
    let p = parse(
        Path::new("preset.xmp"),
        &xml(
            "",
            r#"<c:Name><r:Alt><r:li xml:lang="x-default">Warm &amp; soft</r:li></r:Alt></c:Name><c:ToneCurvePV2012Red><r:Seq><r:li>1, 12</r:li><r:li>240, 250</r:li></r:Seq></c:ToneCurvePV2012Red><c:ToneCurvePV2012><r:Seq><r:li>0, 0</r:li><r:li>255, 255</r:li></r:Seq></c:ToneCurvePV2012><c:ToneCurvePV2012Green><r:Seq><r:li>0, 0</r:li><r:li>255, 255</r:li></r:Seq></c:ToneCurvePV2012Green><c:ToneCurvePV2012Blue><r:Seq><r:li>0, 0</r:li><r:li>255, 255</r:li></r:Seq></c:ToneCurvePV2012Blue>"#,
        ),
    )?;
    assert_eq!(p.name, "Warm & soft");
    let r = p.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.curve, ToneCurve::default());
    assert_eq!(r.effects.channels[0].points.len(), 2);
    assert_eq!(r.effects.channels[0].points[0], [1. / 255., 12. / 255.]);
    assert_eq!(r.effects.channels[0].evaluate(0.), 12. / 255.);
    assert_eq!(r.effects.channels[0].evaluate(1.), 250. / 255.);
    Ok(())
}
#[test]
fn child_scalar_values_and_multiple_descriptions() -> Result<()> {
    let text = format!(
        r#"<r:RDF xmlns:r="{RDF}" xmlns:c="{CRS}" xmlns:d="urn:other"><r:Description><d:Exposure2012>99</d:Exposure2012></r:Description><r:Description><c:Exposure2012>+0.5</c:Exposure2012><c:Clarity2012>-20</c:Clarity2012></r:Description></r:RDF>"#
    );
    let p = parse(Path::new("p.xmp"), &text)?;
    let r = p.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.exposure, 0.5);
    assert!((r.effects.clarity + 0.2).abs() < 1e-6);
    Ok(())
}
#[test]
fn missing_profiles_unknown_settings_and_looks_never_partially_apply() -> Result<()> {
    let base = Recipe {
        exposure: 1.,
        ..Default::default()
    };
    for attrs in [
        r#"c:Exposure2012="2" c:CameraProfile="Missing""#,
        r#"c:Exposure2012="2" c:ImaginaryControl="0""#,
    ] {
        let p = parse(Path::new("p.xmp"), &xml(attrs, ""))?;
        assert!(
            p.apply(
                &base,
                &Metadata::default(),
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
        );
        assert_eq!(base.exposure, 1.);
    }
    let p = parse(
        Path::new("look.xmp"),
        &xml(
            r#"c:Exposure2012="2""#,
            r#"<c:Look><r:Description c:Name="Adobe Color" c:Exposure2012="7"/></c:Look>"#,
        ),
    )?;
    assert_eq!(p.settings["Exposure2012"], "2");
    assert!(
        p.apply(
            &base,
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none()
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn profile_amount_applies_to_looks_that_have_one() -> Result<()> {
    use crate::camera_profiles::{CameraProfile, open};
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let profiles: Vec<_> = [
        open::standard(&m),
        open::color(&m),
        Some(CameraProfile::creative_for_test(&m)),
    ]
    .into_iter()
    .flatten()
    .map(std::sync::Arc::new)
    .collect();
    let base = Recipe::with_profiles(&m, &profiles);
    let preset = |look: &str, amount: &str| {
        parse(
            Path::new("look.xmp"),
            &xml(
                r#"c:Exposure2012="2""#,
                &format!(
                    r#"<c:Look><r:Description c:Name="{look}" c:Amount="{amount}"/></c:Look>"#
                ),
            ),
        )
    };
    // Presets with an Amount are no longer blocked, and apply it.
    let p = preset("Test Creative", "0.5")?;
    assert!(p.blockers.is_empty(), "{:?}", p.blockers);
    assert!(p.look_available(&m, &profiles));
    let r = p.apply(
        &base,
        &m,
        &profiles,
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.profile.as_ref().unwrap().name, "Test Creative");
    assert_eq!((r.profile_amount, r.exposure), (0.5, 2.));
    // 0% keeps the look, at no strength.
    let r = preset("Test Creative", "0")?.apply(
        &base,
        &m,
        &profiles,
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.profile.as_ref().unwrap().name, "Test Creative");
    assert_eq!(r.profile_amount, 0.);
    // Camera Raw's photo sidecars use resource children instead of attributes.
    let resource = |amount: &str, uuid: &str| {
        parse(
            Path::new("photo.xmp"),
            &xml(
                r#"c:Exposure2012="0""#,
                &format!(
                    r#"<c:Look r:parseType="Resource"><c:Name>Test Creative</c:Name><c:Amount>{amount}</c:Amount>{uuid}</c:Look>"#
                ),
            ),
        )
    };
    for amount in [0., 0.5, 2.] {
        let p = resource(&amount.to_string(), "")?;
        let r = p.apply(
            &base,
            &m,
            &profiles,
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert_eq!(r.profile_amount, amount);
    }
    for invalid in ["-1", "2.5", "NaN", ""] {
        assert!(resource(invalid, "").is_err());
    }
    let wrong_uuid = resource("0.5", "<c:UUID>not-the-installed-look</c:UUID>")?;
    assert_eq!(
        wrong_uuid.settings["RAWmakaseLookUUID"],
        "not-the-installed-look"
    );
    assert!(!wrong_uuid.look_available(&m, &profiles));
    // A look without an Amount renders at 100%; a preset that names another profile
    // resets an earlier Amount.
    let earlier = Recipe {
        profile_amount: 0.3,
        ..base
    };
    let r = parse(
        Path::new("look.xmp"),
        &xml(
            &format!(r#"c:CameraProfile="{}""#, open::STANDARD),
            &format!(
                r#"<c:Look><r:Description c:Name="{}" c:Amount="0.5"/></c:Look>"#,
                open::COLOR
            ),
        ),
    )?
    .apply(
        &earlier,
        &m,
        &profiles,
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.profile.as_ref().unwrap().name, open::COLOR);
    assert_eq!(r.profile_amount, 1.);
    // An amount Lightroom cannot store is malformed.
    assert!(preset("Test Creative", "-1").is_err());
    assert!(preset("Test Creative", "2.5").is_err());
    Ok(())
}
/// A look renamed in the profile library (Manage Profiles) is still found by the
/// presets and sidecars that name it by its old name, through the UUID they carry,
/// and is not reported as standing in for another. Without a UUID, or with another
/// look's, the old name finds nothing.
#[test]
fn a_renamed_look_is_found_by_its_uuid() -> Result<()> {
    use crate::camera_profiles::{CameraProfile, open};
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let mut renamed = CameraProfile::creative_for_test(&m);
    renamed.name = "Renamed Creative".into();
    // Its own UUID: the creative test look shares RAWmakase Color's.
    let uuid = "00112233445566778899AABBCCDDEEFF".to_string();
    renamed.enhanced.as_mut().unwrap().uuid = uuid.clone();
    let profiles: Vec<_> = [open::standard(&m), open::color(&m), Some(renamed)]
        .into_iter()
        .flatten()
        .map(std::sync::Arc::new)
        .collect();
    let base = Recipe::with_profiles(&m, &profiles);
    let preset = |uuid: &str| {
        parse(
            Path::new("photo.xmp"),
            &xml(
                r#"c:Exposure2012="0""#,
                &format!(
                    r#"<c:Look r:parseType="Resource"><c:Name>Test Creative</c:Name><c:Amount>0.5</c:Amount>{uuid}</c:Look>"#
                ),
            ),
        )
    };
    let p = preset(&format!("<c:UUID>{uuid}</c:UUID>"))?;
    assert!(p.look_available(&m, &profiles));
    assert!(p.profile_substitute(&m, &profiles).is_none());
    let r = p.apply(
        &base,
        &m,
        &profiles,
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.profile.as_ref().unwrap().name, "Renamed Creative");
    assert_eq!(r.profile_amount, 0.5);
    for other in ["", "<c:UUID>0123456789ABCDEF0123456789ABCDEF</c:UUID>"] {
        assert!(!preset(other)?.look_available(&m, &profiles), "{other}");
    }
    Ok(())
}
/// Camera Raw 18.7 takes the Treatment from the settings a look carries, not from the
/// photo's `ConvertToGrayscale` (#666): measured on the synthetic chart, a color look
/// over a photo set to black & white renders in color, a black & white look over a
/// photo set to color in black & white, and a look whose settings leave the flag out
/// in color. A look named without its settings leaves the photo's flag.
#[test]
fn a_looks_own_grayscale_flag_sets_the_treatment() -> Result<()> {
    use crate::camera_profiles::CameraProfile;
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let profiles: Vec<_> = [CameraProfile::creative_for_test(&m)]
        .into_iter()
        .map(std::sync::Arc::new)
        .collect();
    let base = Recipe::with_profiles(&m, &[]);
    let treatment = |photo: &str, parameters: &str| -> Result<bool> {
        let r = parse(
            Path::new("photo.xmp"),
            &xml(
                &format!(r#"c:ConvertToGrayscale="{photo}""#),
                &format!(
                    r#"<c:Look><r:Description c:Name="Test Creative" c:Amount="1">{parameters}</r:Description></c:Look>"#
                ),
            ),
        )?
        .apply(&base, &m, &profiles, None, &crate::lens::lensfun::installed::Handle::none())?;
        assert_eq!(r.profile.as_ref().unwrap().name, "Test Creative");
        Ok(r.effects.monochrome)
    };
    let parameters = |attrs: &str| {
        format!(r#"<c:Parameters><r:Description c:ProcessVersion="15.4" {attrs}/></c:Parameters>"#)
    };
    let colour = parameters(r#"c:ConvertToGrayscale="False""#);
    let black_white = parameters(r#"c:ConvertToGrayscale="True""#);
    let unset = parameters("");
    assert!(!treatment("True", &colour)?);
    assert!(!treatment("True", &unset)?);
    assert!(treatment("False", &black_white)?);
    assert!(treatment("True", &black_white)?);
    assert!(!treatment("False", &colour)?);
    // Without the look's settings, the photo's own flag decides.
    assert!(treatment("True", "")?);
    assert!(!treatment("False", "")?);
    // Camera Raw's resource form of the same.
    let r = parse(
        Path::new("photo.xmp"),
        &xml(
            r#"c:ConvertToGrayscale="True""#,
            r#"<c:Look r:parseType="Resource"><c:Name>Test Creative</c:Name><c:Parameters r:parseType="Resource"><c:ConvertToGrayscale>False</c:ConvertToGrayscale></c:Parameters></c:Look>"#,
        ),
    )?
    .apply(&base, &m, &profiles, None, &crate::lens::lensfun::installed::Handle::none())?;
    assert!(!r.effects.monochrome);
    // A look that isn't available leaves the photo's flag, with the rest of the edit.
    let (r, skipped) = parse(
        Path::new("photo.xmp"),
        &xml(
            r#"c:ConvertToGrayscale="True""#,
            &format!(
                r#"<c:Look><r:Description c:Name="Missing Look">{colour}</r:Description></c:Look>"#
            ),
        ),
    )?
    .apply_lenient(
        &base,
        &m,
        &profiles,
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(!skipped.is_empty());
    assert!(r.effects.monochrome);
    Ok(())
}
#[test]
fn every_lightroom_vignette_style_imports() -> Result<()> {
    use crate::model::effects::VignetteStyle;
    for (code, style) in [
        ("1", VignetteStyle::HighlightPriority),
        ("2", VignetteStyle::ColorPriority),
        ("3", VignetteStyle::PaintOverlay),
    ] {
        let attrs = format!(r#"c:PostCropVignetteAmount="-40" c:PostCropVignetteStyle="{code}""#);
        let r = parse(Path::new("p.xmp"), &xml(&attrs, ""))?.apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert_eq!(r.effects.vignette_style, style);
    }
    let attrs = r#"c:PostCropVignetteAmount="-40" c:PostCropVignetteStyle="4""#;
    assert!(
        parse(Path::new("p.xmp"), &xml(attrs, ""))?
            .apply(
                &Recipe::default(),
                &Metadata::default(),
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    Ok(())
}
#[test]
fn refine_saturation_imports_and_out_of_range_values_are_rejected() -> Result<()> {
    let apply = |value: &str| {
        parse(
            Path::new("p.xmp"),
            &xml(&format!("c:CurveRefineSaturation=\"{value}\""), ""),
        )?
        .apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    assert_eq!(apply("0")?.curve_saturation, 0.);
    assert_eq!(apply("50")?.curve_saturation, 0.5);
    assert_eq!(apply("200")?.curve_saturation, 2.);
    assert!(apply("201").is_err());
    // A preset without it leaves the recipe's own.
    let base = Recipe {
        curve_saturation: 0.3,
        ..Default::default()
    };
    let r = parse(Path::new("p.xmp"), &xml(r#"c:Exposure2012="1""#, ""))?.apply(
        &base,
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.curve_saturation, 0.3);
    Ok(())
}
#[test]
fn malformed_numbers_rejected() -> Result<()> {
    for value in ["NaN", "inf", "oops", "900"] {
        let p = parse(
            Path::new("p.xmp"),
            &xml(&format!("c:Exposure2012=\"{value}\""), ""),
        )?;
        assert!(
            p.apply(
                &Recipe::default(),
                &Metadata::default(),
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
        );
    }
    Ok(())
}
#[test]
fn specific_duplicate_group_repair_is_reported() -> Result<()> {
    let text = format!(
        r#"<rdf:RDF xmlns:rdf="{RDF}" xmlns:crs="{CRS}"><rdf:Description crs:Contrast2012="1">
<crs:Group><rdf:Alt><rdf:li>Film</rdf:li></rdf:Alt>
</crs:Group>
</crs:Group>
</rdf:Description></rdf:RDF>"#
    );
    let p = parse(Path::new("p.xmp"), &text)?;
    assert_eq!(p.group, "Film");
    assert_eq!(p.notes.len(), 1);
    Ok(())
}
#[test]
fn lenient_apply_keeps_supported_settings_and_reports_the_rest() -> Result<()> {
    let base = Recipe {
        exposure: 1.,
        ..Default::default()
    };
    let p = parse(
        Path::new("p.xmp"),
        &xml(r#"c:Exposure2012="2" c:CameraProfile="Missing""#, ""),
    )?;
    let (recipe, skipped) = p.apply_lenient(
        &base,
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(recipe.exposure, 2.);
    assert_eq!(recipe.profile, base.profile);
    assert!(skipped.iter().any(|s| s.contains("Missing camera profile")));
    Ok(())
}
#[test]
fn empty_flags_are_unset_and_curves_still_apply() -> Result<()> {
    let p = parse(
        Path::new("p.xmp"),
        &xml(
            r#"c:ConvertToGrayscale="" c:ToneCurveName2012="Custom""#,
            r#"<c:ToneCurvePV2012><r:Seq><r:li>0, 50</r:li><r:li>255, 255</r:li></r:Seq></c:ToneCurvePV2012>"#,
        ),
    )?;
    let r = p.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(!r.effects.monochrome);
    assert_eq!(r.curve.points[0], [0., 50. / 255.]);
    Ok(())
}
/// Lightroom's spots and masks convert with the conventions measured on Camera Raw:
/// unrotated positions, long-edge sizes, absolute sources (a brush's from its first
/// dab); AI masks are reported, not imported.
#[test]
fn lightroom_spots_and_masks_convert_to_image_space() -> Result<()> {
    use crate::model::masks::{MaskOp, MaskShape};
    use crate::model::retouch::{RetouchMode, RetouchShape};
    let dabs =
        "<r:li>d 0.200000 0.700000</r:li><r:li>r 0.030000</r:li><r:li>d 0.300000 0.700000</r:li>";
    let body = format!(
        r#"<c:RetouchAreas><r:Seq>
            <r:li><r:Description c:SpotType="clone" c:SourceX="0.7" c:OffsetY="0.6" c:Opacity="0.8" c:Feather="0.5">
              <c:Masks><r:Seq><r:li c:What="Mask/Ellipse" c:X="0.3" c:Y="0.3" c:SizeX="0.05" c:SizeY="0.05"/></r:Seq></c:Masks>
            </r:Description></r:li>
            <r:li><r:Description c:SpotType="heal" c:SourceX="0.6" c:OffsetY="0.3">
              <c:Masks><r:Seq><r:li><r:Description c:What="Mask/Paint" c:Radius="0.03" c:Flow="1" c:CenterWeight="1">
                <c:Dabs><r:Seq>{dabs}</r:Seq></c:Dabs></r:Description></r:li></r:Seq></c:Masks>
            </r:Description></r:li>
          </r:Seq></c:RetouchAreas>
          <c:MaskGroupBasedCorrections><r:Seq>
            <r:li><r:Description c:What="Correction" c:CorrectionName="Sky" c:CorrectionAmount="0.8" c:LocalExposure2012="-0.5" c:LocalDehaze="0.3" c:LocalToningHue="180" c:LocalToningSaturation="0.4">
              <c:CorrectionMasks><r:Seq>
                <r:li c:What="Mask/Gradient" c:MaskBlendMode="0" c:ZeroX="0.5" c:ZeroY="0.5" c:FullX="0.5" c:FullY="0.1"/>
                <r:li><r:Description c:What="Mask/Paint" c:MaskBlendMode="1" c:MaskValue="0" c:Radius="0.02" c:Flow="0.5" c:CenterWeight="0.25">
                  <c:Dabs><r:Seq>{dabs}</r:Seq></c:Dabs></r:Description></r:li>
              </r:Seq></c:CorrectionMasks>
            </r:Description></r:li>
            <r:li><r:Description c:What="Correction" c:LocalShadows2012="0.4">
              <c:CorrectionMasks><r:Seq>
                <r:li c:What="Mask/CircularGradient" c:Top="0.2" c:Left="0.1" c:Bottom="0.5" c:Right="0.4" c:Angle="-10" c:Feather="40" c:Flipped="false" c:Midpoint="50" c:Roundness="0"/>
              </r:Seq></c:CorrectionMasks>
            </r:Description></r:li>
            <r:li><r:Description c:What="Correction" c:CorrectionName="Subject" c:LocalExposure2012="1">
              <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Image" c:MaskSubType="1"/></r:Seq></c:CorrectionMasks>
            </r:Description></r:li>
          </r:Seq></c:MaskGroupBasedCorrections>"#
    );
    let preset = parse(
        Path::new("photo.xmp"),
        &xml(r#"c:Exposure2012="0.2""#, &body),
    )?;
    assert!(preset.blockers.is_empty(), "{:?}", preset.blockers);
    let landscape = Metadata {
        width: 6000,
        height: 4000,
        ..Default::default()
    };
    // Strict application reports the AI mask; lenient application imports the rest.
    assert!(
        preset
            .apply(
                &Recipe::default(),
                &landscape,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    let (r, skipped) = preset.apply_lenient(
        &Recipe::default(),
        &landscape,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("Select Subject"));
    assert_eq!(r.exposure, 0.2);
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5;
    let spot = &r.retouch[0];
    assert_eq!(
        (spot.mode, spot.opacity, spot.feather),
        (RetouchMode::Clone, 0.8, 0.5)
    );
    assert!(
        matches!(spot.shape, RetouchShape::Spot { center, radius } if near(center, [0.3, 0.3]) && radius == 0.05)
    );
    assert!(near(spot.offset, [0.4, 0.3]));
    let brush = &r.retouch[1];
    assert!(
        matches!(&brush.shape, RetouchShape::Brush { points, radius } if points.len() == 2 && *radius == 0.03)
    );
    // The source is where the first dab copies from.
    assert!(near(brush.offset, [0.4, -0.4]));
    assert_eq!(r.masks.len(), 2);
    let sky = &r.masks[0];
    assert_eq!((sky.name.as_str(), sky.amount), ("Sky", 0.8));
    // Lightroom stores a mask's Exposure normalised to ±1 for ±4 EV: Camera Raw 18.7
    // renders LocalExposure2012 0.25 as the global Exposure +1 does.
    assert_eq!(sky.adjust.exposure, -2.);
    assert_eq!(sky.adjust.color, [0.5, 0.4]);
    assert!(
        matches!(sky.components[0].shape, MaskShape::Linear { from, to } if near(from, [0.5, 0.1]) && near(to, [0.5, 0.5]))
    );
    let erase = &sky.components[1];
    assert_eq!(erase.op, MaskOp::Subtract);
    assert!(
        matches!(&erase.shape, MaskShape::Brush { strokes } if strokes[0].erase && strokes[0].flow == 0.5 && strokes[0].feather == 0.75)
    );
    let radial = &r.masks[1].components[0];
    // Not flipped: the effect is outside the ellipse, Lightroom's default.
    assert!(radial.invert);
    assert!(
        matches!(radial.shape, MaskShape::Radial { center, radii, angle, feather }
        if near(center, [0.25, 0.35]) && (radii[0] - 0.15).abs() < 1e-5 && (radii[1] - 0.1).abs() < 1e-5
            && angle == 10. && feather == 0.4)
    );
    // A portrait photo (camera turned 90° clockwise): positions turn, sizes do not.
    let portrait = Metadata {
        flip: 6,
        ..landscape
    };
    let (r, _) = preset.apply_lenient(
        &Recipe::default(),
        &portrait,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(
        matches!(r.retouch[0].shape, RetouchShape::Spot { center, radius } if near(center, [0.7, 0.3]) && radius == 0.05)
    );
    assert!(near(r.retouch[0].offset, [-0.3, 0.4]));
    assert!(
        matches!(r.masks[1].components[0].shape, MaskShape::Radial { angle, .. } if angle == 100.)
    );
    Ok(())
}
#[test]
fn lightroom_catalog_tables_parse_as_data() -> Result<()> {
    use super::local::Node;
    let text = r#"{ { Feather = 0,
        Masks = { { CenterWeight = 0.5, Dabs = { "d 0.1 0.2", "r 0.02", "M 0.15 0.2" },
            Flow = 1, MaskValue = 1, Radius = 0.03, What = "Mask/Paint" } },
        OffsetY = 0.3, Opacity = 1, SourceX = 0.4, SpotType = "heal" } }"#;
    let node = Node::from_lua(text)?;
    let mut local = std::collections::BTreeMap::new();
    local.insert("RetouchAreas".to_string(), node);
    let frame = crate::model::image_frame::ImageFrame::for_metadata(&Metadata {
        width: 300,
        height: 200,
        ..Default::default()
    });
    let edits = local::convert(&local, frame);
    assert!(edits.skipped.is_empty(), "{:?}", edits.skipped);
    let ops = edits.retouch.unwrap();
    assert_eq!(ops.len(), 1);
    assert!((ops[0].offset[0] - 0.3).abs() < 1e-6 && (ops[0].offset[1] - 0.1).abs() < 1e-6);
    assert!(Node::from_lua("{ a = os.exit() }").is_err());
    assert!(Node::from_lua("{ \"unterminated }").is_err());
    Ok(())
}
#[test]
fn upright_imports_lightroom_stored_corrections() -> Result<()> {
    let identity = "1.000000000,0.000000000,0.000000000,0.000000000,1.000000000,0.000000000,0.000000000,0.000000000,1.000000000";
    let vertical = "1.324242917,-0.010468300,-0.000000000,-0.979818960,1.404760585,0.799977181,-2.019842538,-0.000002219,3.019842538";
    let attrs = format!(
        r#"c:Exposure2012="0.5" c:PerspectiveUpright="4" c:UprightVersion="151388160" c:UprightCenterMode="0" c:UprightFocalLength35mm="34.9225" c:UprightTransformCount="6" c:UprightTransform_0="{identity}" c:UprightTransform_1="{identity}" c:UprightTransform_2="{identity}" c:UprightTransform_3="{identity}" c:UprightTransform_4="{vertical}" c:UprightTransform_5="{identity}""#
    );
    let r = parse(Path::new("upright.xmp"), &xml(&attrs, ""))?.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    let u = &r.upright;
    assert_eq!(u.mode, crate::model::transform::UprightMode::Vertical);
    assert_eq!(u.corrections.len(), 6);
    assert!((u.corrections[4][6] + 2.019_842_6).abs() < 1e-6);
    assert_eq!(u.lightroom["UprightFocalLength35mm"], "34.9225");
    assert!(!u.lightroom.contains_key("UprightTransformCount"));
    // A preset names only the mode: it applies, and the app analyses each photo.
    let preset = parse(
        Path::new("preset.xmp"),
        &xml(r#"c:Exposure2012="0.5" c:PerspectiveUpright="3""#, ""),
    )?;
    let r = preset.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.exposure, 0.5);
    assert_eq!(r.upright.mode, crate::model::transform::UprightMode::Level);
    assert!(r.upright.corrections.is_empty());
    // A photo's own settings without Lightroom's correction are reported.
    let sidecar = parse(
        Path::new("photo.xmp"),
        &xml(
            r#"xmlns:ps="http://ns.adobe.com/photoshop/1.0/" ps:SidecarForExtension="ARW" c:Exposure2012="0.5" c:PerspectiveUpright="3""#,
            "",
        ),
    )?;
    let (r, warnings) = sidecar.apply_lenient(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.exposure, 0.5);
    assert!(r.upright.is_default());
    assert!(warnings.iter().any(|w| w.contains("PerspectiveUpright")));
    Ok(())
}
#[test]
fn upright_modes_without_a_stored_correction_stay_unanalysed() {
    // Only Vertical's correction, not Off's to Level's: nothing is filled in for them,
    // so the preset's Vertical is analysed like any mode-only preset.
    let preset = parse(
        Path::new("partial.xmp"),
        &xml(
            r#"c:PerspectiveUpright="4" c:UprightTransform_4="1,0,0,0,1,0,0,0.1,1""#,
            "",
        ),
    )
    .unwrap();
    let r = preset
        .apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert!(r.upright.corrections.is_empty());
}
#[test]
fn remove_chromatic_aberration_imports_and_presets_leave_it_when_omitted() -> Result<()> {
    let apply = |attrs: &str, r: &Recipe| {
        parse(Path::new("ca.xmp"), &xml(attrs, ""))?.apply(
            r,
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    let on = apply(r#"c:AutoLateralCA="1""#, &Recipe::default())?;
    assert!(on.lens_ca);
    assert!(apply(r#"c:Exposure2012="0.5""#, &on)?.lens_ca);
    assert!(!apply(r#"c:AutoLateralCA="0""#, &on)?.lens_ca);
    Ok(())
}
#[test]
fn manual_distortion_imports() -> Result<()> {
    let apply = |attrs: &str, r: &Recipe| {
        parse(Path::new("d.xmp"), &xml(attrs, ""))?.apply(
            r,
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    let r = apply(r#"c:LensManualDistortionAmount="-35""#, &Recipe::default())?;
    assert!((r.lens_manual_distortion + 0.35).abs() < 1e-6);
    assert_eq!(
        apply(r#"c:Exposure2012="1""#, &r)?.lens_manual_distortion,
        r.lens_manual_distortion
    );
    assert!(apply(r#"c:LensManualDistortionAmount="101""#, &Recipe::default()).is_err());
    Ok(())
}
/// Settings that change how the lens renders leave no Upright correction analysed
/// through the old lens settings; settings that change nothing rendered keep it.
#[test]
fn new_lens_settings_drop_an_upright_analysis_made_through_the_old_ones() -> Result<()> {
    use crate::model::panels::{Panel, PanelState};
    use crate::model::transform::UprightMode;
    let mut base = Recipe::default();
    base.upright.mode = UprightMode::Level;
    base.upright.corrections = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 4];
    let apply = |attrs: &str, r: &Recipe| {
        parse(Path::new("d.xmp"), &xml(attrs, ""))?.apply(
            r,
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    let r = apply(r#"c:LensManualDistortionAmount="30""#, &base)?;
    assert!(r.upright.corrections.is_empty());
    assert_eq!(r.upright.mode, UprightMode::Level);
    assert_eq!(apply(r#"c:Exposure2012="1""#, &base)?.upright, base.upright);
    // With the Lens Corrections panel off the amount renders nothing.
    let mut off = base.clone();
    off.panels.set(Panel::LensCorrections, PanelState::Off);
    let r = apply(r#"c:LensManualDistortionAmount="30""#, &off)?;
    assert_eq!(r.upright.corrections, base.upright.corrections);
    // Corrections the settings bring are kept, unless they fail to apply.
    let identity = "1, 0, 0, 0, 1, 0, 0, 0, 1";
    let stored = format!(
        r#"c:LensManualDistortionAmount="30" c:PerspectiveUpright="1" c:UprightTransform_0="{identity}" c:UprightTransform_1="1.1, 0, 0, 0, 1, 0, 0, 0, 1""#
    );
    let r = apply(&stored, &base)?;
    assert_eq!(r.upright.corrections.len(), 2);
    let broken =
        r#"c:LensManualDistortionAmount="30" c:PerspectiveUpright="1" c:UprightTransform_1="oops""#;
    let (r, _) = parse(Path::new("d.xmp"), &xml(broken, ""))?.apply_lenient(
        &base,
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(r.upright.corrections.is_empty());
    Ok(())
}
/// Lightroom writes `AutoGrayscaleMix` with the mixer it resolved: stored mixer values
/// win, as in Camera Raw. Auto without values (a preset) is estimated from the photo;
/// without one it keeps the current mix.
#[test]
fn auto_grayscale_mix_uses_stored_mixer_or_estimates_it() -> Result<()> {
    let m = Metadata::default();
    let resolved = parse(
        Path::new("photo.xmp"),
        &xml(
            r#"c:ConvertToGrayscale="True" c:AutoGrayscaleMix="True" c:GrayMixerRed="-12" c:GrayMixerBlue="30""#,
            "",
        ),
    )?;
    let r = resolved.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(r.effects.monochrome);
    assert_eq!(r.effects.gray_mix[0], -12. * 0.01);
    assert_eq!(r.effects.gray_mix[5], 30. * 0.01);
    // Off, or on for a color photo, Auto changes nothing.
    for attrs in [
        r#"c:ConvertToGrayscale="True" c:AutoGrayscaleMix="False""#,
        r#"c:ConvertToGrayscale="False" c:AutoGrayscaleMix="True""#,
    ] {
        let p = parse(Path::new("p.xmp"), &xml(attrs, ""))?;
        p.apply(
            &Recipe::default(),
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
    }
    let invalid = parse(
        Path::new("p.xmp"),
        &xml(
            r#"c:ConvertToGrayscale="False" c:AutoGrayscaleMix="Maybe""#,
            "",
        ),
    )?;
    assert!(
        invalid
            .apply(
                &Recipe::default(),
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    let mut base = Recipe::default();
    base.effects.gray_mix[2] = 0.4;
    let auto = parse(
        Path::new("auto.xmp"),
        &xml(
            r#"c:ConvertToGrayscale="True" c:AutoGrayscaleMix="True" c:Exposure2012="0.5""#,
            "",
        ),
    )?;
    // Without the photo (listing which presets fit it), the current mix stays, as
    // Auto white balance leaves white balance.
    let r = auto.apply(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(r.effects.monochrome);
    assert_eq!(r.exposure, 0.5);
    assert_eq!(r.effects.gray_mix, base.effects.gray_mix);
    // With the photo, Auto alone is estimated from it, as the B&W panel's Auto does.
    let photo_metadata = Metadata {
        width: 16,
        height: 8,
        ..Default::default()
    };
    let photo = FakeMeasures::default();
    let r = auto.apply(
        &base,
        &photo_metadata,
        &[],
        Some(&photo),
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(r.effects.monochrome);
    assert_eq!(r.effects.gray_mix, FakeMeasures::MIX);
    assert_eq!(photo.gray_mix_widths.borrow().as_slice(), [16]);
    // A monochrome profile makes the result black & white as well.
    let m = Metadata {
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let mut profile = crate::camera_profiles::CameraProfile::camera_matrix_default(&m)
        .unwrap()
        .with_test_tables();
    profile.enhanced.as_mut().unwrap().monochrome = true;
    let base = Recipe {
        profile: Some(std::sync::Arc::new(profile)),
        ..Default::default()
    };
    let auto = parse(
        Path::new("auto.xmp"),
        &xml(r#"c:AutoGrayscaleMix="True""#, ""),
    )?;
    assert_eq!(
        auto.apply(
            &base,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none()
        )?
        .effects
        .gray_mix,
        [0.; 8]
    );
    Ok(())
}
/// Camera Raw reads the Red, Green and Blue point curves only as the full set
/// Lightroom writes, with the master curve; a partial set changes nothing.
#[test]
fn channel_curves_apply_only_as_a_full_set() -> Result<()> {
    let seq = |name: &str, points: &[&str]| {
        let items: String = points.iter().map(|p| format!("<r:li>{p}</r:li>")).collect();
        format!("<c:{name}><r:Seq>{items}</r:Seq></c:{name}>")
    };
    let linear = ["0, 0", "255, 255"];
    let red = seq("ToneCurvePV2012Red", &["0, 0", "128, 150", "255, 255"]);
    let full = [
        seq("ToneCurvePV2012", &linear),
        red.clone(),
        seq("ToneCurvePV2012Green", &linear),
        seq("ToneCurvePV2012Blue", &linear),
    ]
    .concat();
    let r = parse(Path::new("full.xmp"), &xml("", &full))?.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.effects.channels[0].points[1], [128. / 255., 150. / 255.]);
    for partial in [
        red.clone(),
        [seq("ToneCurvePV2012", &linear), red.clone()].concat(),
        [
            red,
            seq("ToneCurvePV2012Green", &linear),
            seq("ToneCurvePV2012Blue", &linear),
        ]
        .concat(),
    ] {
        let r = parse(Path::new("partial.xmp"), &xml("", &partial))?.apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert_eq!(r.effects.channels, Recipe::default().effects.channels);
    }
    Ok(())
}
/// Lightroom's Constrain Crop (`CropConstrainToWarp`) imports instead of being refused,
/// apart from `CropConstrainToUnitSquare`, which leaves it off.
#[test]
fn constrain_crop_imports() -> Result<()> {
    let apply = |attrs: &str, r: &Recipe| {
        parse(Path::new("c.xmp"), &xml(attrs, ""))?.apply(
            r,
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    let on = apply(r#"c:CropConstrainToWarp="1""#, &Recipe::default())?;
    assert!(on.constrain_crop);
    assert!(apply(r#"c:Exposure2012="1""#, &on)?.constrain_crop);
    assert!(!apply(r#"c:CropConstrainToWarp="0""#, &on)?.constrain_crop);
    assert!(!apply(r#"c:CropConstrainToUnitSquare="1""#, &Recipe::default())?.constrain_crop);
    Ok(())
}
/// Guided Upright's guides as Camera Raw 18.7 serializes them (captured from its own
/// settings for a synthetic DNG): `UprightFourSegmentsCount` and, per guide,
/// `UprightFourSegments_N` = "x1,y1,x2,y2" with nine decimals. They import as guides,
/// write back the same way, and a Guided sidecar with guides but no stored correction
/// opens to be solved on the photo.
#[test]
fn guided_upright_guides_round_trip_as_camera_raw_writes_them() -> Result<()> {
    use crate::model::transform::{UprightGuide, UprightMode};
    let identity = "1.000000000,0.000000000,0.000000000,0.000000000,1.000000000,0.000000000,0.000000000,0.000000000,1.000000000";
    let guided = "1.000000000,0.000000000,0.000000000,0.000000000,1.000000000,0.000000000,0.000000000,0.100000000,1.000000000";
    let attrs = format!(
        r#"xmlns:ps="http://ns.adobe.com/photoshop/1.0/" ps:SidecarForExtension="ARW" c:PerspectiveUpright="5" c:UprightTransformCount="6" c:UprightTransform_0="{identity}" c:UprightTransform_1="{identity}" c:UprightTransform_2="{identity}" c:UprightTransform_3="{identity}" c:UprightTransform_4="{identity}" c:UprightTransform_5="{guided}" c:UprightGuidedDependentDigest="0123456789ABCDEF0123456789ABCDEF" c:UprightFourSegmentsCount="2" c:UprightFourSegments_0="0.300000000,0.100000000,0.250000000,0.900000000" c:UprightFourSegments_1="0.700000000,0.100000000,0.750000000,0.900000000""#
    );
    // Enough of a camera for the written white balance to read back.
    let m = Metadata {
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let r = parse(Path::new("photo.xmp"), &xml(&attrs, ""))?.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    let u = &r.upright;
    assert_eq!(u.mode, UprightMode::Guided);
    assert_eq!(
        u.guides,
        [
            UprightGuide {
                a: [0.3, 0.1],
                b: [0.25, 0.9]
            },
            UprightGuide {
                a: [0.7, 0.1],
                b: [0.75, 0.9]
            },
        ]
    );
    assert!(
        u.lightroom
            .keys()
            .all(|k| !k.starts_with("UprightFourSegments"))
    );
    assert_eq!(
        u.lightroom["UprightGuidedDependentDigest"],
        "0123456789ABCDEF0123456789ABCDEF"
    );
    let photo = crate::xmp::write::Photo {
        raw_name: "IMG.ARW".into(),
        settings: true,
        format: "image/jpeg".into(),
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&r, &m, &photo);
    assert!(
        packet.contains(r#"crs:UprightFourSegmentsCount="2""#),
        "{packet}"
    );
    assert!(packet.contains(
        r#"crs:UprightFourSegments_1="0.700000000,0.100000000,0.750000000,0.900000000""#
    ));
    let back = parse(Path::new("export.xmp"), &packet)?.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(back.upright, r.upright);
    // Guides without a stored correction are still reported: renders outside the
    // editor (the command line, Library previews) have no analysis to solve them beside.
    let attrs = r#"xmlns:ps="http://ns.adobe.com/photoshop/1.0/" ps:SidecarForExtension="ARW" c:PerspectiveUpright="5" c:UprightFourSegmentsCount="2" c:UprightFourSegments_0="0.3,0.1,0.25,0.9" c:UprightFourSegments_1="0.7,0.1,0.75,0.9""#;
    assert!(
        parse(Path::new("photo.xmp"), &xml(attrs, ""))?
            .apply(
                &Recipe::default(),
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    // A broken guide is refused, not guessed at.
    let attrs = r#"c:PerspectiveUpright="5" c:UprightFourSegmentsCount="1" c:UprightFourSegments_0="0.3 0.1 0.25 0.9""#;
    assert!(
        parse(Path::new("p.xmp"), &xml(attrs, ""))?
            .apply(
                &Recipe::default(),
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    Ok(())
}
#[test]
fn red_eye_corrections_import_from_camera_raw_and_catalogs() -> Result<()> {
    // As Camera Raw 18.7 writes them (synthetic values).
    let red = "x = 0.520833, y = 0.341797, width = 0.013021, height = 0.019531, alpha = 0.200000, density = 0.750000, strength = 0.080000, redBias = 0.200000, pupilSize = 0.300000, pupilDarkenAmount = 0.700000, adaptivePupilColor = 0, gammaEncodeCorrection = 1, showPetEyeHighlight = 1, highlightX = 0.591000, highlightY = 0.424000";
    let pet = "x = 0.2, y = 0.3, width = 0.01, height = 0.015, alpha = 0.000000, density = 0, strength = 0, redBias = 0, pupilSize = 0.5, pupilDarkenAmount = 0.5, adaptivePupilColor = 1, gammaEncodeCorrection = 1, showPetEyeHighlight = 1, highlightX = 0.591000, highlightY = 0.424000";
    let body =
        format!("<c:RedEyeInfo><r:Seq><r:li>{red}</r:li><r:li>{pet}</r:li></r:Seq></c:RedEyeInfo>");
    let preset = parse(
        Path::new("photo.xmp"),
        &xml(r#"c:EnableRedEye="True""#, &body),
    )?;
    let landscape = Metadata {
        width: 1536,
        height: 1024,
        ..Default::default()
    };
    let (r, warnings) = preset.apply_lenient(
        &Recipe::default(),
        &landscape,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(r.red_eye.len(), 2);
    // Pet Eye, with Lightroom's default catchlight: 0.5 is the centre and 0 or 1 a
    // semi-axis away.
    use crate::model::red_eye::EyeKind;
    let EyeKind::Pet {
        catchlight: Some(c),
    } = r.red_eye[1].kind
    else {
        panic!("{:?}", r.red_eye[1].kind)
    };
    assert!(
        (c[0] - 0.182).abs() < 1e-5 && (c[1] + 0.152).abs() < 1e-5,
        "{c:?}"
    );
    let eye = &r.red_eye[0];
    let near = |a: f32, b: f32| (a - b).abs() < 1e-5;
    assert!(near(eye.center[0], 0.520833) && near(eye.center[1], 0.341797));
    // Semi-axes of the frame's width and height: a 20-pixel circle.
    assert!(near(eye.radius[0], 20. / 1536.) && near(eye.radius[1], 20. / 1536.));
    assert!(near(eye.correlation, 0.2));
    assert!(near(eye.pupil_size, 0.3) && near(eye.darken, 0.7));
    // A portrait photo: the centre turns, the axes swap and the tilt mirrors.
    let portrait = Metadata {
        flip: 6,
        ..landscape.clone()
    };
    let (r, _) = preset.apply_lenient(
        &Recipe::default(),
        &portrait,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    let eye = &r.red_eye[0];
    assert!(near(eye.center[0], 1. - 0.341797) && near(eye.center[1], 0.520833));
    assert!(near(eye.correlation, -0.2));
    // The catchlight turns with the photo.
    let EyeKind::Pet {
        catchlight: Some(c),
    } = r.red_eye[1].kind
    else {
        panic!()
    };
    assert!(
        (c[0] - 0.152).abs() < 1e-5 && (c[1] - 0.182).abs() < 1e-5,
        "{c:?}"
    );
    // Without Add Catchlight, or with it outside the pupil, there is none.
    for highlight in [
        "showPetEyeHighlight = 0, highlightX = 0.591000, highlightY = 0.424000",
        "showPetEyeHighlight = 1, highlightX = 0.9, highlightY = 0.1",
    ] {
        let pet = format!(
            "x = 0.2, y = 0.3, width = 0.01, height = 0.015, alpha = 0, pupilSize = 0.5, pupilDarkenAmount = 0.5, adaptivePupilColor = 1, gammaEncodeCorrection = 1, {highlight}"
        );
        let body = format!("<c:RedEyeInfo><r:Seq><r:li>{pet}</r:li></r:Seq></c:RedEyeInfo>");
        let preset = parse(
            Path::new("photo.xmp"),
            &xml(r#"c:EnableRedEye="True""#, &body),
        )?;
        let (r, _) = preset.apply_lenient(
            &Recipe::default(),
            &landscape,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert_eq!(r.red_eye[0].kind, EyeKind::Pet { catchlight: None });
    }
    // The switch turned off keeps the corrections but renders without them.
    let off = parse(
        Path::new("photo.xmp"),
        &xml(r#"c:EnableRedEye="False""#, &body),
    )?;
    let (r, _) = off.apply_lenient(
        &Recipe::default(),
        &landscape,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.red_eye.len(), 2);
    assert!(r.as_rendered().red_eye.is_empty());
    Ok(())
}
#[test]
fn red_eye_catalog_tables_parse_as_data() -> Result<()> {
    use super::local::Node;
    // Lightroom Classic's catalog form (synthetic values).
    let text = r#"{ { adaptivePupilColor = 0, gammaEncodeCorrection = 1, highlightX = 0.591,
        highlightY = 0.424, pupil = { density = 0.7, ellipse = { alpha = -0.1, centerX = 0.5,
        centerY = 0.4, sizeX = 0.001, sizeY = 0.0015 }, redBias = 0.2, strength = 0.05 },
        pupilDarkenAmount = 0.5, pupilSize = 0.5, showPetEyeHighlight = 1 } }"#;
    let mut local = std::collections::BTreeMap::new();
    local.insert("RedEyeInfo".to_string(), Node::from_lua(text)?);
    let frame = crate::model::image_frame::ImageFrame::for_metadata(&Metadata {
        width: 6000,
        height: 4000,
        ..Default::default()
    });
    let edits = local::convert(&local, frame);
    assert!(edits.skipped.is_empty(), "{:?}", edits.skipped);
    let eyes = edits.red_eye.unwrap();
    assert_eq!(eyes.len(), 1);
    assert_eq!(eyes[0].center, [0.5, 0.4]);
    // 6 pixels each way: a circle.
    assert!((eyes[0].radius[0] - 0.001).abs() < 1e-7 && (eyes[0].radius[1] - 0.001).abs() < 1e-7);
    assert_eq!(eyes[0].correlation, -0.1);
    Ok(())
}
/// A photo black & white only by its profile is written as Lightroom writes it,
/// with its black & white mix.
#[test]
fn black_white_by_profile_writes_its_mix() {
    let m = Metadata {
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let mut profile = crate::camera_profiles::CameraProfile::camera_matrix_default(&m)
        .unwrap()
        .with_test_tables();
    profile.enhanced.as_mut().unwrap().monochrome = true;
    let mut r = Recipe {
        profile: Some(std::sync::Arc::new(profile)),
        ..Default::default()
    };
    r.effects.gray_mix[5] = -0.4;
    assert!(!r.effects.monochrome);
    let photo = crate::xmp::write::Photo {
        raw_name: "IMG.ARW".into(),
        settings: true,
        format: "image/jpeg".into(),
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&r, &m, &photo);
    assert!(
        packet.contains(r#"crs:ConvertToGrayscale="True""#),
        "{packet}"
    );
    assert!(packet.contains(r#"crs:GrayMixerBlue="-40""#), "{packet}");
}
/// Lightroom's lens profile Setup and the profile an edit names import, are kept when
/// it isn't imported, and are written back as read.
#[test]
fn lens_profile_identity_round_trips() -> Result<()> {
    use crate::lens::choice::{LensProfileChoice, LensProfileId, LensProfileSetup, tests};
    let mut m = tests::photo();
    m.wb = [1.; 3];
    m.daylight_wb = [1.; 3];
    m.matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let apply = |attrs: &str, r: &Recipe| {
        parse(Path::new("lens.xmp"), &xml(attrs, ""))?.apply(
            r,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    let named = r#"c:LensProfileEnable="1" c:LensProfileSetup="Custom" c:LensProfileName="Adobe (Gone 24mm)" c:LensProfileFilename="Gone (24mm) - RAW.lcp" c:LensProfileDigest="0123456789ABCDEF0123456789ABCDEF" c:LensProfileIsEmbedded="False""#;
    let r = apply(named, &Recipe::default())?;
    let id = LensProfileId {
        name: "Adobe (Gone 24mm)".into(),
        filename: "Gone (24mm) - RAW.lcp".into(),
        digest: "0123456789ABCDEF0123456789ABCDEF".into(),
        embedded: false,
    };
    assert_eq!(
        r.lens_profile_choice,
        LensProfileChoice {
            setup: LensProfileSetup::Custom,
            id: Some(crate::lens::choice::LensProfileRef::Adobe(id)),
        }
    );
    assert!(r.lens_correction(&m).is_none());
    assert!(
        r.missing_lens_profile(&m)
            .unwrap()
            .contains("Adobe (Gone 24mm)")
    );
    let photo = crate::xmp::write::Photo {
        raw_name: "IMG.RAW".into(),
        settings: true,
        format: "image/jpeg".into(),
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&r, &m, &photo);
    for key in [
        r#"crs:LensProfileSetup="Custom""#,
        r#"crs:LensProfileName="Adobe (Gone 24mm)""#,
        r#"crs:LensProfileFilename="Gone (24mm) - RAW.lcp""#,
        r#"crs:LensProfileDigest="0123456789ABCDEF0123456789ABCDEF""#,
    ] {
        assert!(packet.contains(key), "{key} {packet}");
    }
    let back = parse(Path::new("export.xmp"), &packet)?.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(back.lens_profile_choice, r.lens_profile_choice);
    // Lightroom's names for the setups.
    let auto = apply(r#"c:LensProfileSetup="Auto""#, &r)?;
    assert_eq!(
        auto.lens_profile_choice,
        LensProfileChoice {
            setup: LensProfileSetup::Auto,
            id: None
        }
    );
    let default = apply(r#"c:LensProfileSetup="LensDefaults""#, &r)?;
    assert!(default.lens_profile_choice.is_default());
    // A preset without lens settings leaves the choice alone.
    assert_eq!(
        apply(r#"c:Exposure2012="1""#, &r)?.lens_profile_choice,
        r.lens_profile_choice
    );
    // Under Auto, the profile written is the one rendering.
    let on = Recipe {
        lens_profile: true,
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&on, &m, &photo);
    assert!(
        packet.contains(r#"crs:LensProfileSetup="LensDefaults""#),
        "{packet}"
    );
    assert!(
        packet.contains(&format!(r#"crs:LensProfileFilename="{}""#, tests::ADOBE)),
        "{packet}"
    );
    // The profile the RAW carries renders as the built-in correction, even with a
    // matching profile imported, is not reported missing and is written back.
    let embedded = apply(
        r#"c:LensProfileEnable="1" c:LensProfileSetup="LensDefaults" c:LensProfileName="Camera Settings" c:LensProfileIsEmbedded="True""#,
        &Recipe::default(),
    )?;
    assert!(embedded.lens_correction(&m).is_none());
    // Without the RAW's own data, that is said; with it, nothing is missing.
    assert!(
        embedded
            .missing_lens_profile(&m)
            .unwrap()
            .contains("Camera Settings")
    );
    let mut with_builtin = m.clone();
    with_builtin.lens = Some(crate::optics::LensCorrection {
        source: "Testcam built-in".into(),
        vignetting: Some(crate::optics::Radial {
            knots: vec![0., 1.],
            values: vec![1., 1.5],
        }),
        ..Default::default()
    });
    let embedded_on = Recipe {
        lens_builtin: true,
        ..embedded.clone()
    };
    assert_eq!(embedded_on.missing_lens_profile(&with_builtin), None);
    assert_eq!(
        embedded_on
            .lens_correction(&with_builtin)
            .map(|l| l.source.clone())
            .as_deref(),
        Some("Testcam built-in")
    );
    let packet = crate::xmp::write::packet(&embedded, &m, &photo);
    assert!(
        packet.contains(r#"crs:LensProfileIsEmbedded="True""#),
        "{packet}"
    );
    assert!(
        packet.contains(r#"crs:LensProfileName="Camera Settings""#),
        "{packet}"
    );
    // A file replaced under the same name by another profile is written as rendered,
    // without the old digest.
    let stale = apply(
        &format!(
            r#"c:LensProfileEnable="1" c:LensProfileSetup="Custom" c:LensProfileName="Adobe (Old)" c:LensProfileFilename="{}" c:LensProfileDigest="0123ABCD""#,
            tests::ADOBE
        ),
        &Recipe::default(),
    )?;
    let packet = crate::xmp::write::packet(&stale, &m, &photo);
    assert!(
        packet.contains(r#"crs:LensProfileName="Adobe (Testcam 35mm F2)""#),
        "{packet}"
    );
    assert!(!packet.contains("0123ABCD"), "{packet}");
    // Lightroom's other boolean spelling.
    let one = apply(
        r#"c:LensProfileSetup="LensDefaults" c:LensProfileName="Camera Settings" c:LensProfileIsEmbedded="1""#,
        &Recipe::default(),
    )?;
    assert!(one.lens_profile_choice.adobe().unwrap().embedded);
    // Under Auto, a named profile that isn't imported stays named.
    let gone = apply(
        r#"c:LensProfileEnable="1" c:LensProfileSetup="Auto" c:LensProfileName="Adobe (Gone 24mm)" c:LensProfileFilename="Gone (24mm) - RAW.lcp""#,
        &Recipe::default(),
    )?;
    let packet = crate::xmp::write::packet(&gone, &m, &photo);
    assert!(
        packet.contains(r#"crs:LensProfileFilename="Gone (24mm) - RAW.lcp""#),
        "{packet}"
    );
    Ok(())
}
/// The file's own lens correction switched off goes into XMP as RAWmakase's own
/// setting, never a `crs:` key, written only while off so every other edit's
/// settings stay as they were; reading settings without it keeps the photo's.
/// Presets of the lens profile group carry it either way, so applying one sets it
/// as the preset's source had it (#1289).
#[test]
fn the_files_own_lens_correction_travels_as_rawmakases_setting() -> Result<()> {
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    let m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        lens: Some(crate::optics::LensCorrection {
            source: crate::optics::LensCorrection::DNG_OPCODES.into(),
            default_on: true,
            distortion: crate::optics::Radial::new(vec![0., 1.], vec![1., 1.02]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let photo = crate::xmp::write::Photo {
        raw_name: "IMG.DNG".into(),
        settings: true,
        format: "image/jpeg".into(),
        ..Default::default()
    };
    let on = Recipe::with_profiles(&m, &[]);
    assert!(on.lens_file_correction);
    let packet = write::packet(&on, &m, &photo);
    assert!(!packet.contains("FileLensCorrection"), "{packet}");
    let off = Recipe {
        lens_file_correction: false,
        ..on.clone()
    };
    let packet = write::packet(&off, &m, &photo);
    assert!(
        packet.contains(r#"rawmakase:FileLensCorrection="0""#),
        "{packet}"
    );
    assert!(packet.contains(r#"xmlns:rawmakase=""#), "{packet}");
    // The `crs:` lens keys say what they said before.
    assert!(packet.contains(r#"crs:LensProfileEnable="0""#), "{packet}");
    let read = parse(Path::new("IMG.xmp"), &packet)?.apply(
        &on,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(!read.lens_file_correction);
    assert!(read.lens_correction(&m).is_none());
    // Settings without the key leave the photo's as it was.
    let plain = write::packet(&on, &m, &photo);
    let kept = parse(Path::new("IMG.xmp"), &plain)?.apply(
        &off,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(!kept.lens_file_correction);
    // Presets of the group carry it on and off; of other groups, not at all.
    let info = crate::xmp::preset_write::PresetInfo::new("Lens", "Mine");
    let lens_group = {
        let mut g = GroupSelection::none();
        g.set(
            SettingGroup::LensProfileCorrections,
            GroupInclusion::Included,
        );
        g
    };
    let preset_on = crate::xmp::preset_write::preset(&on, &m, &info, &lens_group);
    assert!(
        preset_on.contains(r#"rawmakase:FileLensCorrection="1""#),
        "{preset_on}"
    );
    let back = parse(Path::new("lens.xmp"), &preset_on)?.apply(
        &off,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(back.lens_file_correction);
    let preset_off = crate::xmp::preset_write::preset(&off, &m, &info, &lens_group);
    let back = parse(Path::new("lens.xmp"), &preset_off)?.apply(
        &on,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(!back.lens_file_correction);
    let mut others = GroupSelection::all();
    others.set(
        SettingGroup::LensProfileCorrections,
        GroupInclusion::Excluded,
    );
    let preset = crate::xmp::preset_write::preset(&off, &m, &info, &others);
    assert!(!preset.contains("FileLensCorrection"), "{preset}");
    // A value that isn't a flag is refused, as other flags are.
    let bad = packet.replace(
        r#"rawmakase:FileLensCorrection="0""#,
        r#"rawmakase:FileLensCorrection="maybe""#,
    );
    assert!(
        parse(Path::new("IMG.xmp"), &bad)?
            .apply(
                &on,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    Ok(())
}
/// A Lensfun lens goes into XMP (sidecars, exports, presets) by its identity in
/// RAWmakase's namespace, with Lightroom's Setup at Auto and no Adobe profile, never
/// its calibration; reading it back resolves it against the installed database,
/// else keeps it named and unresolved, never Auto and never an Adobe profile.
#[test]
fn lensfun_lenses_travel_by_identity() -> Result<()> {
    use crate::lens::lensfun::{fixture, installed::Handle};
    let mut m = fixture::photo();
    m.wb = [1.; 3];
    m.daylight_wb = [1.; 3];
    m.matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let mut r = Recipe {
        lens_profile: true,
        ..Default::default()
    };
    r.lens_profile_choice.choose_lensfun(fixture::choice());
    let photo = crate::xmp::write::Photo {
        raw_name: "IMG.CR2".into(),
        settings: true,
        format: "image/jpeg".into(),
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&r, &m, &photo);
    for key in [
        r#"xmlns:rawmakase="https://rawmakase.com/ns/xmp/1.0/""#,
        r#"crs:LensProfileSetup="Auto""#,
        r#"crs:LensProfileEnable="1""#,
        r#"rawmakase:LensfunMaker="Canon""#,
        r#"rawmakase:LensfunModel="Canon EF 70-200mm f/2.8L IS II USM""#,
        r#"rawmakase:LensfunMounts="Canon EF""#,
        r#"rawmakase:LensfunCrop="1""#,
        r#"rawmakase:LensfunAspect="1.5""#,
        r#"rawmakase:LensfunDatabase="1793180205""#,
    ] {
        assert!(packet.contains(key), "{key} {packet}");
    }
    for absent in [
        "LensProfileName",
        "LensProfileFilename",
        "k1",
        "vignetting",
        "0.9997",
    ] {
        assert!(!packet.contains(absent), "{absent} {packet}");
    }
    // Without the database: the lens stays named, unresolved, even with Lightroom's
    // Setup at Auto and an Adobe profile of the lens imported.
    let adobe = crate::lens::lcp::test_profile(
        "Canon",
        "EF70-200mm f/2.8L IS II USM",
        "Adobe (EF70-200)",
        -0.05,
        -0.5,
    );
    m.lens_profiles =
        crate::lens::lcp::Library::from_texts([("a.lcp", adobe.as_str())]).for_photo(&m);
    let read = |m: &Metadata, lensfun: &Handle| {
        parse(Path::new("IMG.xmp"), &packet)?.apply(&Recipe::default(), m, &[], None, lensfun)
    };
    let unresolved = read(&m, &fixture::none())?;
    let choice = unresolved.lens_profile_choice.lensfun().unwrap();
    assert!(!choice.is_resolved());
    assert_eq!(choice.lens, fixture::choice().lens);
    assert_eq!(
        unresolved.lens_profile_choice.setup,
        crate::lens::choice::LensProfileSetup::Custom
    );
    assert!(unresolved.lens_profile_in_use(&m).used.is_none());
    assert!(unresolved.lens_correction(&m).is_none());
    assert!(
        unresolved
            .missing_lens_profile(&m)
            .unwrap()
            .contains("isn't resolved")
    );
    // Written again, it is the same identity.
    let again = crate::xmp::write::packet(&unresolved, &m, &photo);
    assert!(again.contains(r#"rawmakase:LensfunModel="Canon EF 70-200mm f/2.8L IS II USM""#));
    // With the database: resolved now, from the version installed, which may be newer
    // than the one the edit was written with.
    let installed = fixture::installed(-0.05, 1_900_000_000);
    let resolved = read(&m, &installed)?;
    let choice = resolved.lens_profile_choice.lensfun().unwrap();
    assert!(choice.is_resolved());
    assert_eq!(choice.provenance.database, 1_900_000_000);
    assert_eq!(
        choice.calibration.as_deref(),
        Some(&installed.get().unwrap().db.lenses[0].calibration)
    );
    assert!(
        resolved
            .lens_correction(&m)
            .unwrap()
            .source
            .starts_with("Lensfun")
    );
    // Written as elements rather than attributes, it reads the same.
    let elements = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{}"><rdf:Description xmlns:crs="{}" xmlns:rawmakase="https://rawmakase.com/ns/xmp/1.0/" crs:LensProfileEnable="1" crs:LensProfileSetup="Auto"><rawmakase:LensfunMaker>Canon</rawmakase:LensfunMaker><rawmakase:LensfunModel>Canon EF 70-200mm f/2.8L IS II USM</rawmakase:LensfunModel><rawmakase:LensfunMounts>Canon EF</rawmakase:LensfunMounts><rawmakase:LensfunCrop>1</rawmakase:LensfunCrop><rawmakase:LensfunAspect>1.5</rawmakase:LensfunAspect></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        crate::xml::ns::RDF,
        crate::xml::ns::CRS
    );
    let from_elements = parse(Path::new("e.xmp"), &elements)?.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &installed,
    )?;
    assert!(
        from_elements
            .lens_profile_choice
            .lensfun()
            .unwrap()
            .is_resolved()
    );
    // Split into a description per namespace, as ExifTool rewrites a packet, it
    // reads the same, and no Adobe profile stands in.
    let split = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{}"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:format>image/jpeg</dc:format></rdf:Description><rdf:Description rdf:about="" xmlns:crs="{}" crs:LensProfileEnable="1" crs:LensProfileSetup="Auto"/><rdf:Description rdf:about="" xmlns:rawmakase="https://rawmakase.com/ns/xmp/1.0/" rawmakase:LensfunMaker="Canon" rawmakase:LensfunModel="Canon EF 70-200mm f/2.8L IS II USM" rawmakase:LensfunMounts="Canon EF" rawmakase:LensfunCrop="1" rawmakase:LensfunAspect="1.5"/></rdf:RDF></x:xmpmeta>"#,
        crate::xml::ns::RDF,
        crate::xml::ns::CRS
    );
    let from_split =
        parse(Path::new("s.xmp"), &split)?.apply(&Recipe::default(), &m, &[], None, &installed)?;
    assert!(
        from_split
            .lens_profile_choice
            .lensfun()
            .unwrap()
            .is_resolved()
    );
    assert!(from_split.lens_profile_in_use(&m).used.is_none());
    // The database is the one installed when the XMP is applied: removed since, the
    // lens stays named.
    assert!(
        !read(&m, &fixture::none())?
            .lens_profile_choice
            .lensfun()
            .unwrap()
            .is_resolved()
    );
    // A preset of the lens corrections carries it in the same way.
    let mut groups = crate::model::settings_groups::GroupSelection::none();
    groups.set(
        crate::model::settings_groups::SettingGroup::LensProfileCorrections,
        crate::model::settings_groups::GroupInclusion::Included,
    );
    let preset = crate::xmp::preset_write::preset(
        &r,
        &m,
        &crate::xmp::preset_write::PresetInfo::new("Lens", "Mine"),
        &groups,
    );
    assert!(
        preset.contains(r#"xmlns:rawmakase="https://rawmakase.com/ns/xmp/1.0/""#),
        "{preset}"
    );
    assert!(preset.contains("rawmakase:LensfunModel="), "{preset}");
    let applied = parse(Path::new("Lens.xmp"), &preset)?.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &installed,
    )?;
    assert!(applied.lens_profile_choice.lensfun().unwrap().is_resolved());
    // A preset of other groups doesn't.
    let mut other = crate::model::settings_groups::GroupSelection::none();
    other.set(
        crate::model::settings_groups::SettingGroup::Exposure,
        crate::model::settings_groups::GroupInclusion::Included,
    );
    let preset = crate::xmp::preset_write::preset(
        &r,
        &m,
        &crate::xmp::preset_write::PresetInfo::new("Bright", "Mine"),
        &other,
    );
    assert!(!preset.contains("rawmakase"), "{preset}");
    Ok(())
}
#[test]
fn lightroom_manual_vignetting_imports() -> Result<()> {
    let apply = |attrs: &str| {
        parse(Path::new("p.xmp"), &xml(attrs, ""))?.apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
    };
    let r = apply(r#"c:VignetteAmount="-50" c:VignetteMidpoint="20""#)?;
    assert_eq!(r.effects.lens_vignette, -0.5);
    assert!((r.effects.lens_vignette_midpoint - 0.2).abs() < 1e-6);
    Ok(())
}

/// A packet records the crop it is given as rendered, else the recipe's own.
#[test]
fn packets_record_the_rendered_crop() {
    let r = Recipe {
        crop: [0.1, 0.2, 0.9, 0.8],
        ..Default::default()
    };
    let mut photo = crate::xmp::write::Photo {
        settings: true,
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&r, &Metadata::default(), &photo);
    assert!(packet.contains(r#"crs:CropLeft="0.100000""#), "{packet}");
    photo.crop = Some([0.15, 0.25, 0.85, 0.75]);
    let packet = crate::xmp::write::packet(&r, &Metadata::default(), &photo);
    assert!(packet.contains(r#"crs:CropLeft="0.150000""#), "{packet}");
    assert!(packet.contains(r#"crs:CropBottom="0.750000""#), "{packet}");
}
#[test]
fn adobe_standard_resolves_to_the_phone_module_that_took_the_photo() -> Result<()> {
    // Adobe profiles some phones per camera module only; Camera Raw renders this
    // raw.pixls.us Pixel 7 Pro DNG (117 mm equivalent) with the Telephoto profile.
    use crate::camera_profiles::CameraProfile;
    let m = Metadata {
        make: "Google".into(),
        model: "Pixel 7 Pro".into(),
        focal: 19.,
        focal_35mm: 117.,
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let profiles: Vec<_> = ["Front", "Telephoto", "Ultrawide", "Wide"]
        .into_iter()
        .map(|module| {
            let mut p = CameraProfile::camera_matrix_default(&m).unwrap();
            p.name = "Adobe Standard".into();
            p.camera = format!("Google Pixel 7 Pro {module} Camera");
            std::sync::Arc::new(p)
        })
        .collect();
    let p = parse(
        Path::new("p.xmp"),
        &xml(r#"c:CameraProfile="Adobe Standard""#, ""),
    )?;
    let recipe = p.apply(
        &Recipe::default(),
        &m,
        &profiles,
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(
        recipe.profile.unwrap().camera,
        "Google Pixel 7 Pro Telephoto Camera"
    );
    // Without a focal length the module is unknown: an error, not a guess.
    let unknown = Metadata {
        focal_35mm: 0.,
        ..m
    };
    let e = p
        .apply(
            &Recipe::default(),
            &unknown,
            &profiles,
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap_err();
    assert!(format!("{e:#}").contains("Missing camera profile ‘Adobe Standard’"));
    assert!(
        e.chain()
            .any(|c| c.is::<rawmakase_model::error::MissingProfile>())
    );
    Ok(())
}

fn rendered() -> Metadata {
    Metadata {
        source: crate::camera_data::Source::Rendered,
        ..Default::default()
    }
}

#[test]
fn xmp_reads_and_writes_relative_white_balance_for_a_jpeg() -> Result<()> {
    let m = rendered();
    let profiles = crate::camera_profiles::ProfileLibrary::none()
        .installed(&m)
        .0;
    let attrs = r#"c:IncrementalTemperature="+25" c:IncrementalTint="-10" c:WhiteBalance="Custom" c:CameraProfile="Embedded""#;
    let sidecar = parse(Path::new("photo.xmp"), &xml(attrs, ""))?;
    let r = sidecar.apply(
        &Recipe::for_rendered(&m),
        &m,
        &profiles,
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!((r.incremental_temperature, r.incremental_tint), (25., -10.));
    assert_eq!(r.wb, [1.; 3]);
    assert!(r.profile.as_ref().is_some_and(|p| p.is_embedded()));
    let text = write::packet(
        &r,
        &m,
        &write::Photo {
            settings: true,
            ..Default::default()
        },
    );
    for attr in [
        r#"crs:IncrementalTemperature="+25""#,
        r#"crs:IncrementalTint="-10""#,
        r#"crs:WhiteBalance="Custom""#,
        r#"crs:CameraProfile="Embedded""#,
    ] {
        assert!(text.contains(attr), "{attr} in {text}");
    }
    assert!(!text.contains("crs:Temperature="), "{text}");
    assert!(!text.contains("crs:Tint="), "{text}");
    // As shot is written as Lightroom writes it.
    let text = write::packet(
        &Recipe::for_rendered(&m),
        &m,
        &write::Photo {
            settings: true,
            ..Default::default()
        },
    );
    assert!(text.contains(r#"crs:WhiteBalance="As Shot""#), "{text}");
    assert!(text.contains(r#"crs:IncrementalTemperature="0""#), "{text}");
    Ok(())
}

#[test]
fn a_raw_xmp_with_relative_white_balance_is_still_refused() -> Result<()> {
    let m = Metadata::default();
    let preset = parse(
        Path::new("photo.xmp"),
        &xml(r#"c:IncrementalTemperature="+25" c:Exposure2012="0.5""#, ""),
    )?;
    let error = preset
        .apply(
            &Recipe::default(),
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("Active IncrementalTemperature"),
        "{error:#}"
    );
    // Lenient application keeps the RAW's white balance and the rest of the edit.
    let (r, warnings) = preset.apply_lenient(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.exposure, 0.5);
    assert_eq!(
        (r.incremental_temperature, r.wb),
        (0., Recipe::default().wb)
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("IncrementalTemperature")),
        "{warnings:?}"
    );
    // At 0, as Lightroom may write it, it is accepted.
    let zero = parse(
        Path::new("photo.xmp"),
        &xml(r#"c:IncrementalTemperature="0" c:IncrementalTint="0""#, ""),
    )?;
    zero.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    Ok(())
}

#[test]
fn kelvin_white_balance_is_ignored_on_a_rendered_photo() -> Result<()> {
    let m = rendered();
    let mut base = Recipe::for_rendered(&m);
    base.incremental_temperature = 12.;
    base.update_wb(&m);
    let preset = parse(
        Path::new("Warm.xmp"),
        &xml(
            r#"c:WhiteBalance="Custom" c:Temperature="5000" c:Tint="10" c:Exposure2012="0.5""#,
            "",
        ),
    )?;
    let r = preset.apply(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.exposure, 0.5);
    assert_eq!(
        (r.temperature, r.tint, r.incremental_temperature, r.wb),
        (base.temperature, base.tint, 12., base.wb)
    );
    let (r, warnings) = preset.apply_lenient(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!((r.exposure, r.wb), (0.5, base.wb));
    assert_eq!(
        warnings,
        vec!["Temperature in Kelvin applies to RAW files only".to_string()]
    );
    Ok(())
}

/// Lightroom's Auto Settings saved in a preset (`AutoTone`, no slider values) is
/// measured on each photo by the engine's Auto: all six Tone sliders, Vibrance and
/// Saturation, as Auto Settings sets them, and every other setting kept.
#[test]
fn an_auto_tone_preset_sets_what_auto_settings_sets() -> Result<()> {
    let m = Metadata::default();
    let mut base = Recipe {
        temperature: 5200.,
        ..Recipe::default()
    };
    base.effects.clarity = 0.3;
    let preset = parse(
        Path::new("auto.xmp"),
        &xml(r#"c:AutoTone="True" c:Sharpness="50""#, ""),
    )?;
    let photo = FakeMeasures::default();
    let r = preset.apply(
        &base,
        &m,
        &[],
        Some(&photo),
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(FakeMeasures::tone(&r), FakeMeasures::TONE);
    assert_eq!((r.effects.clarity, r.temperature), (0.3, 5200.));
    // Measured on the photo as the preset's other settings leave it.
    let sharpening = photo.tone_bases.borrow()[0].sharpening;
    assert!((sharpening - 50. / 150.).abs() < 1e-6);
    // Lenient application measures the same way.
    let (lenient, warnings) = preset.apply_lenient(
        &base,
        &m,
        &[],
        Some(&photo),
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(FakeMeasures::tone(&lenient), FakeMeasures::TONE);
    Ok(())
}

/// As in Lightroom, Auto wins over a tone value saved in the same preset.
#[test]
fn auto_tone_wins_over_tone_values_saved_with_it() -> Result<()> {
    let m = Metadata::default();
    let preset = parse(
        Path::new("auto-contrast.xmp"),
        &xml(
            r#"c:AutoTone="True" c:Contrast2012="77" c:Saturation="-20""#,
            "",
        ),
    )?;
    let r = preset.apply(
        &Recipe::default(),
        &m,
        &[],
        Some(&FakeMeasures::default()),
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(FakeMeasures::tone(&r), FakeMeasures::TONE);
    Ok(())
}

/// Settings Lightroom resolved (a sidecar or catalog record with the values Auto
/// chose) keep those values: nothing is measured again, so every route renders the
/// same edit.
#[test]
fn a_resolved_auto_tone_keeps_its_values() -> Result<()> {
    let m = Metadata::default();
    let preset = parse(
        Path::new("resolved.xmp"),
        &xml(
            r#"c:AutoTone="True" c:Exposure2012="0.40" c:Contrast2012="6" c:Highlights2012="-55""#,
            "",
        ),
    )?;
    let photo = FakeMeasures::default();
    let r = preset.apply(
        &Recipe::default(),
        &m,
        &[],
        Some(&photo),
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(photo.asked(), 0);
    assert_eq!((r.exposure, r.contrast, r.highlights), (0.4, 0.06, -0.55));
    Ok(())
}

/// Lightroom's catalog holds an Auto not yet measured as -999999 in each of the
/// eight sliders. Those are Auto's placeholders, not values out of range; any other
/// value out of range is still refused, Auto or not.
#[test]
fn lightroom_unresolved_auto_placeholders_are_measured() -> Result<()> {
    let m = Metadata::default();
    let unresolved = [
        "Exposure2012",
        "Contrast2012",
        "Highlights2012",
        "Shadows2012",
        "Whites2012",
        "Blacks2012",
        "Vibrance",
        "Saturation",
    ]
    .map(|key| format!(r#"c:{key}="-999999""#))
    .join(" ");
    let preset = parse(
        Path::new("unresolved.xmp"),
        &xml(&format!(r#"c:AutoTone="True" {unresolved}"#), ""),
    )?;
    let r = preset.apply(
        &Recipe::default(),
        &m,
        &[],
        Some(&FakeMeasures::default()),
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(FakeMeasures::tone(&r), FakeMeasures::TONE);
    // Without the photo to measure (raw defaults, a catalog record read before it
    // opens) the sliders stay as they were.
    let base = Recipe {
        exposure: 0.3,
        ..Recipe::default()
    };
    assert_eq!(
        preset
            .apply(
                &base,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )?
            .exposure,
        0.3
    );
    // Without AutoTone, the placeholder is just a value out of range.
    let plain = parse(
        Path::new("plain.xmp"),
        &xml(r#"c:Exposure2012="-999999""#, ""),
    )?;
    assert!(
        plain
            .apply(
                &base,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    // And with it, other values out of range are not taken for Auto.
    let wrong = parse(
        Path::new("wrong.xmp"),
        &xml(r#"c:AutoTone="True" c:Contrast2012="-5000""#, ""),
    )?;
    assert!(
        wrong
            .apply(
                &base,
                &m,
                &[],
                Some(&FakeMeasures::default()),
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    // A Lightroom catalog record converts the same way.
    let text =
        "s = { AutoTone = true, Exposure2012 = -999999, Contrast2012 = -999999, Sharpness = 40 }";
    let (r, warnings) = crate::lr_develop::convert_develop(text, &m, &[], None)?;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!((r.sharpening - 40. / 150.).abs() < 1e-6);
    Ok(())
}
#[test]
fn lightroom_catalog_but_not_xmp_clears_the_camera_crop_when_omitted() -> Result<()> {
    let camera = [0., 0.079, 1., 0.921];
    let whole = [0., 0., 1., 1.];
    let m = Metadata {
        width: 6000,
        height: 4000,
        camera_crop: Some(camera),
        ..Default::default()
    };
    let convert = |text: &str| -> Result<Recipe> {
        let (r, warnings) = crate::lr_develop::convert_develop(text, &m, &[], None)?;
        assert!(warnings.is_empty(), "{warnings:?}");
        Ok(r)
    };
    let uncropped = convert("s = { Exposure2012 = 0.5 }")?;
    assert_eq!(uncropped.crop, whole);
    assert_eq!(uncropped.exposure, 0.5);
    let kept = convert("s = { CropTop = 0.079, CropBottom = 0.921 }")?;
    assert_eq!(kept.crop, camera);
    assert_eq!(convert("s = { CropLeft = 0.2 }")?.crop, [0.2, 0., 1., 1.]);
    assert_eq!(convert("s = { CropAngle = 5 }")?.straighten, -5.);
    assert_eq!(convert("s = { HasCrop = true }")?.crop, camera);
    assert_eq!(convert("s = { HasCrop = false }")?.crop, whole);

    let sidecar = xml(r#"c:Exposure2012="0.5""#, "");
    assert_eq!(convert(&sidecar)?.crop, camera);
    let reset = xml(r#"c:Exposure2012="0.5" c:HasCrop="False""#, "");
    assert_eq!(convert(&reset)?.crop, whole);
    Ok(())
}

/// A Lightroom catalog leaves crop corners at their defaults out of the record (Lightroom
/// 5 writes no CropLeft or CropRight for a crop that keeps the full width), so its angle
/// still turns the crop.
#[test]
fn lightroom_catalog_crops_without_default_corners_still_turn() -> Result<()> {
    use crate::model::image_frame::straighten_zoom;
    let m = Metadata {
        width: 5472,
        height: 3648,
        ..Default::default()
    };
    let convert = |text: &str| -> Result<Recipe> {
        let (r, warnings) = crate::lr_develop::convert_develop(text, &m, &[], None)?;
        assert!(warnings.is_empty(), "{warnings:?}");
        Ok(r)
    };
    // Lightroom renders this record at 5320×2264 (#1059). The full-width strip reaches past
    // what the straighten zoom fills, so it is fitted about its centre at the same aspect.
    let r = convert(
        "s = { HasCrop = true, CropTop = 0.12944, CropBottom = 0.641451, CropAngle = -4.20443 }",
    )?;
    assert_eq!(r.straighten, 4.20443);
    let zoom = straighten_zoom(r.straighten, [5472., 3648.]);
    let got = [
        (r.crop[2] - r.crop[0]) * 5472. / zoom,
        (r.crop[3] - r.crop[1]) * 3648. / zoom,
    ];
    assert!(got[0] <= 5321. && got[1] <= 2265., "{got:?}");
    assert!(
        (got[0] / got[1] / (5320. / 2264.) - 1.).abs() < 1e-3,
        "{got:?}"
    );
    // Missing corners read as the defaults written out.
    for (short, full) in [
        (
            "CropAngle = 5",
            "CropLeft = 0, CropTop = 0, CropRight = 1, CropBottom = 1, CropAngle = 5",
        ),
        (
            "CropLeft = 0.2, CropAngle = -2",
            "CropLeft = 0.2, CropTop = 0, CropRight = 1, CropBottom = 1, CropAngle = -2",
        ),
    ] {
        let a = convert(&format!("s = {{ HasCrop = true, {short} }}"))?;
        let b = convert(&format!("s = {{ HasCrop = true, {full} }}"))?;
        assert_ne!(a.straighten, 0.);
        assert_eq!((a.crop, a.straighten), (b.crop, b.straighten), "{short}");
    }
    Ok(())
}

/// A Lightroom 5 record before process version 2012 carries the 2012 tone keys at 0, which
/// Lightroom ignores (#1060). Its basic controls convert as Lightroom's process update
/// writes them.
#[test]
fn lightroom_5_legacy_records_convert_over_zeroed_2012_keys() -> Result<()> {
    let text = r#"s = { ProcessVersion = "5.0", Exposure = 1.7, Exposure2012 = 0, Contrast = 17, Contrast2012 = 0, Brightness = 3, FillLight = 100, Shadows = 0, HighlightRecovery = 20, Clarity = 100, Clarity2012 = 0 }"#;
    let (r, warnings) = crate::lr_develop::convert_develop(text, &Metadata::default(), &[], None)?;
    let got = [
        r.exposure,
        r.contrast,
        r.highlights,
        r.shadows,
        r.whites,
        r.blacks,
        r.effects.clarity,
    ];
    let want = [1.76, -0.11, -0.5, 0.5, -0.2, 0.25, 0.2];
    assert!(
        got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6),
        "{got:?}"
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    Ok(())
}

/// Older records may quote their numbers. An explicit Exposure, even 0, means Auto Tone was
/// already applied, while Lightroom's placeholder or a missing Exposure leaves it to be measured.
#[test]
fn lightroom_legacy_records_read_quoted_numbers_and_keep_auto_tone_state() -> Result<()> {
    let convert = |text: &str| {
        let photo = FakeMeasures::default();
        crate::lr_develop::convert_develop(text, &Metadata::default(), &[], Some(&photo))
    };
    let (r, w) =
        convert(r#"s = { ProcessVersion = "5.7", Exposure = "0.75", Brightness = "100" }"#)?;
    assert_eq!(r.exposure, 1.75);
    assert!(w.is_empty(), "{w:?}");
    let (r, _) =
        convert(r#"s = { ProcessVersion = "5.0", AutoTone = true, Exposure = 0, Contrast = 40 }"#)?;
    assert_eq!(r.exposure, 0.);
    assert!((r.contrast - 0.2).abs() < 1e-6, "{}", r.contrast);
    let auto = [
        r#"s = { ProcessVersion = "5.0", AutoTone = true, Exposure = -999999, Contrast = -999999, Clarity = 100 }"#,
        r#"s = { ProcessVersion = "5.0", AutoTone = true, Clarity = 100 }"#,
        r#"s = { ProcessVersion = "5.0", AutoTone = true, Brightness = 100, FillLight = 25, Clarity = 100 }"#,
        r#"s = { ProcessVersion = "5.0", AutoTone = "1", Brightness = 100, Clarity = 100 }"#,
    ];
    // A placeholder on Contrast alone leaves a measured Exposure in place.
    let (r, _) = convert(
        r#"s = { ProcessVersion = "5.0", AutoTone = true, Exposure = 0.5, Contrast = -999999 }"#,
    )?;
    assert_eq!((r.exposure, r.contrast), (0.5, 0.));
    for text in auto {
        let (r, _) = convert(text)?;
        assert_eq!(
            (r.exposure, r.contrast),
            (FakeMeasures::TONE[0], FakeMeasures::TONE[1])
        );
        assert!(
            (r.effects.clarity - 0.2).abs() < 1e-6,
            "{}",
            r.effects.clarity
        );
    }
    // PV2010 keeps its old Clarity conversion.
    let (r, _) = convert(r#"s = { ProcessVersion = "5.7", Clarity = 100 }"#)?;
    assert!(
        (r.effects.clarity - 0.5).abs() < 1e-6,
        "{}",
        r.effects.clarity
    );
    Ok(())
}

/// A Lightroom 5 record before process version 2012 carries both tone curves, the 2012
/// one linear. Lightroom renders its `ToneCurve` set, here Medium Contrast (#1079).
#[test]
fn lightroom_5_legacy_records_keep_their_tone_curve_over_the_2012_one() -> Result<()> {
    let text = r#"s = { ProcessVersion = "5.0", ToneCurveName = "Medium Contrast", ToneCurve = { 0, 0, 32, 22, 64, 56, 128, 128, 192, 196, 255, 255 }, ToneCurveRed = { 0, 0, 128, 150, 255, 255 }, ToneCurveGreen = { 0, 0, 255, 255 }, ToneCurveBlue = { 0, 0, 255, 255 }, ToneCurveName2012 = "Linear", ToneCurvePV2012 = { 0, 0, 255, 255 }, ToneCurvePV2012Red = { 0, 0, 255, 255 }, ToneCurvePV2012Green = { 0, 0, 255, 255 }, ToneCurvePV2012Blue = { 0, 0, 255, 255 } }"#;
    let (r, _) = crate::lr_develop::convert_develop(text, &Metadata::default(), &[], None)?;
    assert_eq!(
        r.curve,
        crate::presets::curves::BuiltinCurve::MediumContrast.curve()
    );
    assert_eq!(r.effects.channels[0].points[1], [128. / 255., 150. / 255.]);
    // From process version 2012 on, the 2012 curves are the ones Lightroom renders.
    let current = text.replace(r#""5.0""#, r#""6.7""#);
    let (r, _) = crate::lr_develop::convert_develop(&current, &Metadata::default(), &[], None)?;
    assert_eq!(r.curve, ToneCurve::default());
    assert_eq!(r.effects.channels, Recipe::default().effects.channels);
    Ok(())
}

/// The same rule for a sidecar Camera Raw wrote with process version 2010 (#1079).
#[test]
fn legacy_sidecars_keep_their_tone_curve_over_the_2012_one() -> Result<()> {
    let seq = |name: &str, points: &[&str]| {
        let items: String = points.iter().map(|p| format!("<r:li>{p}</r:li>")).collect();
        format!("<c:{name}><r:Seq>{items}</r:Seq></c:{name}>")
    };
    let body = [
        seq("ToneCurve", &["0, 0", "128, 100", "255, 255"]),
        seq("ToneCurvePV2012", &["0, 0", "255, 255"]),
    ]
    .concat();
    let curve = |version: &str| -> Result<ToneCurve> {
        let attrs = format!(r#"c:ProcessVersion="{version}""#);
        let preset = parse(Path::new("legacy.xmp"), &xml(&attrs, &body))?;
        Ok(preset
            .apply(
                &Recipe::default(),
                &Metadata::default(),
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )?
            .curve)
    };
    assert_eq!(curve("5.7")?.points[1], [128. / 255., 100. / 255.]);
    assert_eq!(curve("6.7")?, ToneCurve::default());
    assert_eq!(curve("11.0")?, ToneCurve::default());
    Ok(())
}

/// Raw defaults and imports apply settings without the photo: an Auto Tone preset
/// then leaves the sliders as they were rather than guess, and asks nothing.
#[test]
fn auto_tone_without_the_photo_leaves_the_sliders() -> Result<()> {
    let m = Metadata::default();
    let preset = parse(
        Path::new("auto.xmp"),
        &xml(r#"c:AutoTone="True" c:Contrast2012="30""#, ""),
    )?;
    let base = Recipe {
        exposure: 0.25,
        ..Recipe::default()
    };
    let r = preset.apply(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.exposure, 0.25);
    assert!((r.contrast - 0.3).abs() < 1e-6);
    Ok(())
}

/// Whether a preset measures the photo says when a batch must decode it: a preset
/// that says no asks nothing of the photo.
#[test]
fn a_preset_says_whether_it_measures_the_photo() -> Result<()> {
    let m = Metadata::default();
    for (attrs, measures) in [
        (r#"c:Exposure2012="0.5" c:WhiteBalance="As Shot""#, false),
        (r#"c:AutoTone="False" c:Contrast2012="10""#, false),
        (r#"c:AutoTone="True""#, true),
        (r#"c:WhiteBalance="Auto""#, true),
        (
            r#"c:AutoGrayscaleMix="True" c:ConvertToGrayscale="True""#,
            true,
        ),
    ] {
        let preset = parse(Path::new("p.xmp"), &xml(attrs, ""))?;
        assert_eq!(preset.measures_photo(), measures, "{attrs}");
        let photo = FakeMeasures::default();
        preset.apply_lenient(
            &Recipe::default(),
            &m,
            &[],
            Some(&photo),
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        if !measures {
            assert_eq!(photo.asked(), 0, "{attrs}");
        }
    }
    Ok(())
}
/// A fitted camera look travels whole in sidecars and presets and comes back
/// exactly, at its Amount, without any profile of its name installed; one that is
/// missing, damaged or for another camera is refused, never refitted or replaced.
#[test]
fn a_fitted_look_round_trips_whole() -> Result<()> {
    use crate::camera_profiles::fitted;
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        ..Default::default()
    };
    let mut look = fitted::FittedLook::identity();
    for (i, node) in look.table.iter_mut().enumerate() {
        *node = [
            ((i * 7919) % 41) as f32 - 20.,
            1. + (i % 11) as f32 / 50.,
            1.,
        ];
    }
    let profile = fitted::with_look(&fitted::standard_base(&m).unwrap(), &look)?;
    let mut r = Recipe::with_profiles(&m, &[]);
    r.profile = Some(std::sync::Arc::new(profile.clone()));
    r.profile_amount = 1.5;
    let photo = crate::xmp::write::Photo {
        raw_name: "IMG.RAW".into(),
        settings: true,
        format: "image/jpeg".into(),
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&r, &m, &photo);
    assert!(packet.contains("rawmakase:FittedProfile=\"v1:"), "{packet}");
    assert!(packet.contains(&format!(
        "crs:CameraProfile=\"{}\"",
        crate::camera_profiles::open::STANDARD
    )));
    let base = Recipe::with_profiles(&m, &[]);
    let back = parse(Path::new("photo.xmp"), &packet)?.apply(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(back.profile.as_deref(), Some(&profile));
    assert_eq!(back.profile_amount, 1.5);
    // A preset of Treatment & Profile carries it too.
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    let mut groups = GroupSelection::none();
    groups.set(SettingGroup::TreatmentAndProfile, GroupInclusion::Included);
    let info = crate::xmp::preset_write::PresetInfo::new("Fitted", "User Presets");
    let preset = crate::xmp::preset_write::preset(&r, &m, &info, &groups);
    let back = parse(Path::new("fitted.xmp"), &preset)?.apply(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(back.profile.as_deref(), Some(&profile));
    // Another camera, a damaged profile, or none: refused.
    let other = Metadata {
        model: "Other".into(),
        ..m.clone()
    };
    assert!(
        parse(Path::new("p.xmp"), &packet)?
            .apply(
                &base,
                &other,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    let start = packet.find("rawmakase:FittedProfile=\"v1:").unwrap() + 30;
    let mut damaged = packet.clone();
    damaged.replace_range(start..start + 20, "00000000000000000000");
    assert!(
        parse(Path::new("p.xmp"), &damaged)?
            .apply(
                &base,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    let end = packet[start..].find('"').unwrap() + start;
    let mut missing = packet.clone();
    missing.replace_range(packet.find("rawmakase:FittedProfile").unwrap()..end + 1, "");
    assert!(
        parse(Path::new("p.xmp"), &missing)?
            .apply(
                &base,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    let (lenient, warnings) = parse(Path::new("p.xmp"), &missing)?.apply_lenient(
        &base,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(lenient.profile, base.profile, "the photo keeps its profile");
    assert!(
        warnings.iter().any(|w| w.contains("fitted")),
        "{warnings:?}"
    );
    Ok(())
}
/// Under a fitted matrix base (a camera without color data) Temp and Tint are
/// relative to the white as shot; written to XMP and read back they give the same
/// multipliers, with a DNG's CameraCalibration in them too.
#[test]
fn white_balance_round_trips_under_a_fitted_matrix_base() -> Result<()> {
    use crate::camera_profiles::fitted;
    let m = Metadata {
        make: "Test".into(),
        model: "NoMatrix".into(),
        wb: [1.9, 1., 1.4],
        daylight_wb: [1.; 3],
        baseline_exposure: Some(0.),
        dng_neutral_calibration: Some(crate::camera_data::NeutralCalibration {
            gains: [0.9, 1., 1.1],
            signature: String::new(),
        }),
        ..Default::default()
    };
    let d50 = [0.9642f32, 1., 0.8249];
    let raw = [[0.6f32, 0.3, 0.1], [0.25, 0.7, 0.05], [0.0, 0.1, 0.9]];
    let forward = std::array::from_fn(|i| {
        let sum: f32 = raw[i].iter().sum();
        std::array::from_fn(|j| raw[i][j] * d50[i] / sum)
    });
    let base = fitted::matrix_base(&m, forward)?;
    let profile = fitted::with_look(&base, &fitted::FittedLook::identity())?;
    let mut r = Recipe::with_profiles(&m, &[]);
    r.profile = Some(std::sync::Arc::new(profile));
    r.reset_white_balance(&m);
    assert!(
        r.wb.iter().all(|g| (g - 1.).abs() < 1e-3),
        "as shot: {:?}",
        r.wb
    );
    r.temperature = 5200.;
    r.tint = 6.;
    r.update_wb(&m);
    let photo = crate::xmp::write::Photo {
        raw_name: "IMG.DNG".into(),
        settings: true,
        format: "image/jpeg".into(),
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&r, &m, &photo);
    let back = parse(Path::new("photo.xmp"), &packet)?.apply(
        &Recipe::with_profiles(&m, &[]),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    for (a, b) in back.wb.iter().zip(r.wb) {
        assert!((a - b).abs() < 2e-3, "{:?} {:?}", back.wb, r.wb);
    }
    Ok(())
}
/// The `Table_<id>` payloads of a Camera Raw 18.2.1 Enhance filter (issue 789): Raw
/// Details, Super Resolution and Denoise all off, and the same with Denoise on.
const ENHANCE_OFF: (&str, &str) = (
    "6938C31B6948CF8FBEB3F417D97F053B",
    r##"[4000pY/cq)4eJaQTr3XG{'wUn]']f%V{X/jML2JRIdCDSxe1T*Px:)o}OApp{hDlljP@}'y!d=Go)uO!U%wN8YKO^')kAu#.2Ls@84|[ypS*Zx}sLUrqjl14lX$Pl6)lDrL[iJ52:qM$b(Q3?WXyjkq0Wh0aUr}l6T/}2oCvy}Jr2.9F{gQ3%8b{mFwrM%mDm3u0N?}*#F9mNZ^yARSBg/JKZ:OJ7+}`oY.{v4DZ4sqMCaMyrMWNt{3@=%{VGa6qjYnq}xEAAJ@B1XY^M)p#SA]}Q[1UN37AK'%57('6Y'-zd@Nf?Nv.@oHf/MgyDog3T81EO7(bdE)psLHMr!Pu2U/E94:k"##,
);
const DENOISE_ON: (&str, &str) = (
    "0DA5471E2D7C6364EFB8266EED12326C",
    r##")4000pY/cqwUdVfb`J.ekU3+(CNW`vPJQvV]hYxQxC'=hc#.S//]%oVA23|4QN|53W:I^YeRfyL$9pCS]g!izp[%Q?s^yxwOKvGq`}o-xTx%3v2i{5IHAPTqAS5UYW'c)3c|(Q!d%D8Aa`CGn=BRVGhtA6c3xHiz{vv1qMn16^XDTqJJBC@`hwh7P0|OUvh8/Bs]?%Dlid7F)`3E'.^CZq^JTf1Q5kvQ9P{gN]j?e9|QTXluQVQbj|(:+Cw.ds*g3)@=OiR?vtAJQ1s1TY(cCk8qf-!*XgHd1e]jfIcY+:Uz%*/k7i^%niuvII]qwSJk[zW`Y'#*eqXvDWa6Y9Hr$?{}TxvFVZ(jZ6C"##,
);
/// A preset as Camera Raw 18.2.1 exports it with one filter, its settings in `table`
/// (or none) and `compressed` naming them.
fn filter_preset(table: Option<(&str, &str)>, compressed: &str) -> String {
    let table = table
        .map(|(id, text)| format!(r#"c:Table_{id}="{text}""#))
        .unwrap_or_default();
    xml(
        &format!(r#"c:PresetType="Normal" c:GrainAmount="45" c:AllowFilters="1" {table}"#),
        &format!(
            r#"<c:FilterList r:parseType="Resource"><c:Filters><r:Seq><r:li c:Name="" c:FilterID="1" c:OrderIndexN="100000" c:IsSignalForDelete="true" c:CompressedSettings="{compressed}"/></r:Seq></c:Filters></c:FilterList>"#
        ),
    )
}
/// Issue 789: a Lightroom Enhance filter with everything off renders nothing, so a
/// preset that carries one applies in full, and so does a photo's own edit.
#[test]
fn inactive_enhance_filter_is_neutral() -> Result<()> {
    let text = filter_preset(Some(ENHANCE_OFF), ENHANCE_OFF.0);
    let preset = parse(Path::new("filterlist-enhance-off.xmp"), &text)?;
    assert!(preset.blockers.is_empty(), "{:?}", preset.blockers);
    let r = preset.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!((r.effects.grain - 0.45).abs() < 1e-6, "{}", r.effects.grain);
    // Lightroom keeps a photo's Enhance filter in its sidecar the same way.
    let sidecar = text.replace("<r:Description ", r#"<r:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" photoshop:SidecarForExtension="CR3" "#);
    let photo = parse(Path::new("IMG.xmp"), &sidecar)?;
    assert!(photo.photo_settings);
    photo.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    // An empty filter list is neutral too.
    let empty = xml(
        r#"c:GrainAmount="45" c:AllowFilters="1""#,
        r#"<c:FilterList r:parseType="Resource"><c:Filters><r:Seq/></c:Filters></c:FilterList>"#,
    );
    parse(Path::new("empty.xmp"), &empty)?.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    Ok(())
}
#[test]
fn catalog_filter_list_at_rest_is_neutral() -> Result<()> {
    let rest =
        r#"{ Filters = { { Name = "Enhance", CompressedSettings = "A", Table_A = "TABLE" } } }"#
            .replace("TABLE", ENHANCE_OFF.1);
    for list in ["{}", "{ Filters = {} }", &rest] {
        let lua = format!("s = {{ FilterList = {list} }}");
        let (r, warnings) =
            crate::lr_develop::convert_develop(&lua, &Metadata::default(), &[], None)?;
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!r.ai_denoise.enabled);
    }
    Ok(())
}

#[test]
fn catalog_filter_list_warns_without_losing_other_edits() -> Result<()> {
    let lua = r#"s = { Exposure2012 = 1.25, FilterList = { Filters = {
        { Name = "Other", CompressedSettings = "A", Table_A = "TABLE" },
        { Name = "Enhance", CompressedSettings = "B", Table_A = "TABLE" },
        { Name = "Enhance", CompressedSettings = "C", Table_C = "bad" }
    } } }"#
        .replace("TABLE", DENOISE_ON.1);
    let convert = |s: &str| crate::lr_develop::convert_develop(s, &Metadata::default(), &[], None);
    let (r, warnings) = convert(&lua)?;
    assert_eq!(r.exposure, 1.25);
    assert!(!r.ai_denoise.enabled);
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    for reason in ["Other", "missing", "Unreadable Lightroom filter settings"] {
        assert!(warnings.iter().any(|w| w.contains(reason)), "{warnings:?}");
    }
    let mixed = lua.replace(
        r#"Table_C = "bad""#,
        &format!(r#"Table_C = "{}""#, DENOISE_ON.1),
    );
    let (r, warnings) = convert(&mixed)?;
    assert!(r.ai_denoise.enabled);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    Ok(())
}

#[test]
fn malformed_catalog_filter_list_is_a_warning() -> Result<()> {
    for list in [
        "false",
        "{ Unknown = {} }",
        "{ Filters = 1 }",
        "{ Filters = { {} } }",
        "{ Filters = invalid() }",
    ] {
        let lua = format!("s = {{ Exposure2012 = 1.25, FilterList = {list} }}");
        let (r, warnings) =
            crate::lr_develop::convert_develop(&lua, &Metadata::default(), &[], None)?;
        assert_eq!(r.exposure, 1.25);
        assert!(!r.ai_denoise.enabled);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].to_lowercase().contains("filter") && warnings[0] != "FilterList",
            "{warnings:?}"
        );
    }
    Ok(())
}

/// A preset with Lightroom's Denoise isn't applied whole: presets do not carry AI
/// Denoise, so it names that, and best-effort apply still takes the rest.
#[test]
fn active_enhance_filter_is_named() -> Result<()> {
    const NOT_IN_PRESETS: &str = "Enhance (Denoise) is not carried by presets";
    let text = filter_preset(Some(DENOISE_ON), DENOISE_ON.0);
    let preset = parse(Path::new("filterlist-denoise-on.xmp"), &text)?;
    assert_eq!(preset.blockers, [NOT_IN_PRESETS]);
    let m = Metadata::default();
    assert!(
        preset
            .apply(
                &Recipe::default(),
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none()
            )
            .is_err()
    );
    let (r, skipped) = preset.apply_lenient(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!((r.effects.grain - 0.45).abs() < 1e-6, "{}", r.effects.grain);
    assert!(!r.ai_denoise.enabled);
    assert_eq!(skipped, [NOT_IN_PRESETS]);
    // Filters sharing settings are read, and reported, once.
    let shared = text.replace(
        "</r:Seq>",
        &format!(r#"<r:li c:CompressedSettings="{}"/></r:Seq>"#, DENOISE_ON.0),
    );
    let preset = parse(Path::new("shared.xmp"), &shared)?;
    assert_eq!(preset.blockers, [NOT_IN_PRESETS]);
    Ok(())
}
/// A photo sidecar as Camera Raw 18.7 writes it with Denoise at 50: the filter's
/// settings named on the description nested in its list item, the table among the
/// photo's own settings (trimmed to what the import reads). It imports as AI Denoise 50.
#[test]
fn camera_raws_own_denoise_sidecar_imports_as_ai_denoise() -> Result<()> {
    const TABLE: &str = "n5000pY/cquVcVffup(T[k}as/H+T2Yttj4-p(NGE{9TVjT]|osF/bt%r%UblZt.U[G3wO:M|ePG#z7'`-7|/`1y`goF:3ufXr8G$ROCv|ed]3z2@V@b`/Moy`c#m3O)kVyC[IqrR'ir=AdrQSzz.LrD%L6ag4+^t79$R*a{37VKHvDy%-(t6I:Or@=@hV*TGSApKx!2U(%jJfygtB{{m89ZVNNr(Uuxv:GeD*:SD|bLsTYMlJKVluiW2tRyNX^^ij=SzPFks8D`jc^HG-pa{K`S{E+`Sl7umBWxkvl-W%X}ozm1)V]bRIq.O$T.CC{}peAZWo'wIY+K0FW(*{$|vhfB(:(RtHMv}@`Ogj36gKA0c5vA/G+0";
    let text = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   photoshop:SidecarForExtension="ARW"
   crs:Version="18.7"
   crs:ProcessVersion="15.4"
   crs:LuminanceSmoothing="0"
   crs:ColorNoiseReduction="0"
   crs:CompatibleVersion="285212672"
   crs:AllowFilters="1"
   crs:Table_BACB028467919733C28B990B0C544192="{TABLE}">
   <crs:FilterList rdf:parseType="Resource">
    <crs:Filters>
     <rdf:Seq>
      <rdf:li>
       <rdf:Description
        crs:Name="Enhance"
        crs:Title="$$$/CRaw/Filter/Title/Denoise=Denoise"
        crs:FilterID="1"
        crs:CompressedSettings="BACB028467919733C28B990B0C544192"/>
      </rdf:li>
     </rdf:Seq>
    </crs:Filters>
   </crs:FilterList>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#
    );
    let photo = parse(Path::new("DSC00001.xmp"), &text)?;
    assert!(photo.photo_settings);
    assert!(photo.blockers.is_empty(), "{:?}", photo.blockers);
    let r = photo.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(r.ai_denoise.enabled);
    assert_eq!(r.ai_denoise.amount, 0.5);
    assert_eq!((r.noise_luma, r.noise_chroma), (0., 0.));
    Ok(())
}
/// A photo whose Lightroom edit has Denoise imports with AI Denoise on at its Amount.
#[test]
fn a_photos_lightroom_denoise_imports_as_ai_denoise() -> Result<()> {
    let text = filter_preset(Some(DENOISE_ON), DENOISE_ON.0);
    let sidecar = text.replace("<r:Description ", r#"<r:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" photoshop:SidecarForExtension="CR3" "#);
    let photo = parse(Path::new("IMG.xmp"), &sidecar)?;
    assert!(photo.photo_settings);
    assert!(photo.blockers.is_empty(), "{:?}", photo.blockers);
    let r = photo.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(r.ai_denoise.enabled);
    assert!(
        (0. ..=1.).contains(&r.ai_denoise.amount),
        "{}",
        r.ai_denoise.amount
    );
    Ok(())
}
/// A filter whose settings are missing or unreadable is refused by name, never
/// taken as neutral.
#[test]
fn unreadable_filter_settings_are_refused() -> Result<()> {
    let missing = parse(
        Path::new("missing.xmp"),
        &filter_preset(None, ENHANCE_OFF.0),
    )?;
    assert_eq!(
        missing.blockers,
        [format!(
            "Lightroom filter settings Table_{} are missing",
            ENHANCE_OFF.0
        )]
    );
    let corrupt = parse(
        Path::new("corrupt.xmp"),
        &filter_preset(Some((ENHANCE_OFF.0, "[4000pY/cq")), ENHANCE_OFF.0),
    )?;
    assert_eq!(corrupt.blockers.len(), 1);
    assert!(
        corrupt.blockers[0].starts_with("Unreadable Lightroom filter settings"),
        "{:?}",
        corrupt.blockers
    );
    Ok(())
}

/// Camera Raw 18.7's HDR settings: kept while HDR is off and written back as Camera
/// Raw writes them; a limit or SDR slider outside its range reads as Camera Raw
/// renders it (the default limit, 0); HDR on applies strictly and leniently alike, and
/// a preset of the High Dynamic Range group writes it and reads it back on.
#[test]
fn hdr_settings_are_kept_while_off_and_applied_on() {
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    let m = Metadata::default();
    let attrs = "c:Exposure2012=\"0.5\" c:HDREditMode=\"0\" c:HDRMaxValue=\"+5.00\" c:SDRBrightness=\"+30\" c:SDRBlend=\"-50\" c:SDRClarity=\"150\"";
    let p = parse(Path::new("photo.xmp"), &xml(attrs, "")).unwrap();
    let r = p
        .apply(
            &Recipe::default(),
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert!(!r.hdr.enabled);
    assert_eq!(r.hdr.limit, 5.);
    // Read as every slider is: Camera Raw's value times the key table's scale.
    assert_eq!(r.hdr.sdr.brightness, 30. * 0.01);
    assert_eq!(r.hdr.sdr.blend, -50. * 0.01);
    // Outside -100..+100, read as Camera Raw renders it.
    assert_eq!(r.hdr.sdr.clarity, 0.);
    let out_of_range = xml("c:HDRMaxValue=\"10\"", "");
    let limit = parse(Path::new("limit.xmp"), &out_of_range)
        .unwrap()
        .apply(
            &r,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap()
        .hdr
        .limit;
    assert_eq!(limit, crate::model::hdr::DEFAULT_LIMIT);

    // A preset of the group carries them, as Camera Raw writes them, and reads back.
    let mut groups = GroupSelection::none();
    groups.set(SettingGroup::HighDynamicRange, GroupInclusion::Included);
    let info = crate::xmp::preset_write::PresetInfo::new("HDR", "Tests");
    let text = crate::xmp::preset_write::preset(&r, &m, &info, &groups);
    for written in [
        "crs:HDREditMode=\"0\"",
        "crs:HDRMaxValue=\"+5.00\"",
        "crs:SDRBrightness=\"+30\"",
        "crs:SDRBlend=\"-50\"",
        "crs:SupportsAmount=\"False\"",
    ] {
        assert!(text.contains(written), "{written}");
    }
    assert!(!text.contains("Exposure2012"));
    let back = parse(Path::new("hdr.xmp"), &text)
        .unwrap()
        .apply(
            &Recipe::default(),
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert_eq!(back.hdr, r.hdr);
    // The group at its defaults writes them too, so applying it resets HDR.
    let defaults = crate::xmp::preset_write::preset(&Recipe::default(), &m, &info, &groups);
    let reset = parse(Path::new("reset.xmp"), &defaults)
        .unwrap()
        .apply(
            &r,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert!(reset.hdr.is_default());

    // HDR on: applied strictly and leniently alike, with its values; the HDR master
    // renders with the SDR rendition sliders set here, which never change it.
    let on = xml(&attrs.replace("HDREditMode=\"0\"", "HDREditMode=\"1\""), "");
    let p = parse(Path::new("on.xmp"), &on).unwrap();
    let strict = p
        .apply(
            &Recipe::default(),
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert!(strict.hdr.is_active());
    let (lenient, _) = p
        .apply_lenient(
            &Recipe::default(),
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert_eq!(lenient.hdr, strict.hdr);
    crate::model::hdr::check_recipe(&strict).unwrap();
    let text = crate::xmp::preset_write::preset(&strict, &m, &info, &groups);
    assert!(text.contains("crs:HDREditMode=\"1\""), "{text}");
    let back = parse(Path::new("on-preset.xmp"), &text)
        .unwrap()
        .apply(
            &Recipe::default(),
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    assert_eq!(back.hdr, strict.hdr);
}
/// An edit's look is written as Lightroom Classic writes it, so Lightroom and Camera
/// Raw render it (#666): its settings in `Parameters`, with the edit's Treatment as
/// their `ConvertToGrayscale` (Camera Raw takes it from the look), and a user look's
/// table beside the settings. RAWmakase reads both back as they were made.
#[test]
fn looks_are_written_with_their_lightroom_settings() -> Result<()> {
    use crate::camera_profiles::{CameraProfile, look_source::testing};
    use crate::model::settings_groups::GroupSelection;
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let base = CameraProfile::camera_matrix_default(&m).unwrap();
    let uuid = "66600000000000000000000000000020";
    let look = std::sync::Arc::new(testing::look_profile(
        &testing::look_xmp("Written look", uuid, "Someone", "128, 140"),
        &base,
    ));
    let profiles = vec![std::sync::Arc::new(base.clone()), look.clone()];
    let mut r = Recipe {
        profile: Some(look.clone()),
        profile_amount: 0.5,
        ..Recipe::default()
    };
    let info = crate::xmp::preset_write::PresetInfo::new("Look", "Mine");
    let photo = crate::xmp::write::Photo {
        raw_name: "IMG.ARW".into(),
        settings: true,
        format: "image/jpeg".into(),
        ..Default::default()
    };
    for black_white in [false, true] {
        r.effects.monochrome = black_white;
        let flag = if black_white { "True" } else { "False" };
        let preset = crate::xmp::preset_write::preset(&r, &m, &info, &GroupSelection::all());
        let packet = crate::xmp::write::packet(&r, &m, &photo);
        for text in [&preset, &packet] {
            assert!(text.contains("<crs:Parameters>"), "{text}");
            assert!(
                text.contains(&format!(r#"crs:RGBTable="{uuid}""#)),
                "{text}"
            );
            assert!(text.contains(&format!("crs:Table_{uuid}=")), "{text}");
            assert!(text.contains(r#"crs:Amount="0.5""#), "{text}");
            assert!(text.contains(r#"crs:SupportsMonochrome="true""#), "{text}");
            assert!(text.contains("<rdf:li>128, 140</rdf:li>"), "{text}");
            let parameters = &text[text.find("<crs:Parameters>").unwrap()..];
            assert!(
                parameters.contains(&format!(r#"crs:ConvertToGrayscale="{flag}""#)),
                "{text}"
            );
            assert_eq!(text.matches("ConvertToGrayscale").count(), 2, "{text}");
        }
        // Read back by RAWmakase: the look, its Amount and the Treatment.
        let base_recipe = Recipe::with_profiles(&m, &profiles);
        let read = parse(Path::new("look.xmp"), &preset)?.apply(
            &base_recipe,
            &m,
            &profiles,
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )?;
        assert!(std::sync::Arc::ptr_eq(
            read.profile.as_ref().unwrap(),
            &look
        ));
        assert_eq!(read.profile_amount, 0.5);
        assert_eq!(read.effects.monochrome, black_white);
    }
    // Adobe's looks are written without their tables, as Lightroom does.
    let adobe_uuid = "66600000000000000000000000000021";
    let adobe = std::sync::Arc::new(testing::look_profile(
        &testing::look_xmp(
            "Adobe look",
            adobe_uuid,
            "© 2018 Adobe Systems, Inc.",
            "128, 140",
        ),
        &base,
    ));
    let r = Recipe {
        profile: Some(adobe),
        ..Recipe::default()
    };
    let preset = crate::xmp::preset_write::preset(&r, &m, &info, &GroupSelection::all());
    assert!(
        preset.contains(&format!(r#"crs:RGBTable="{adobe_uuid}""#)),
        "{preset}"
    );
    assert!(!preset.contains("Table_"), "{preset}");
    // A look whose settings this process doesn't have is named only, as before.
    let mut unknown = (*look).clone();
    unknown.enhanced.as_mut().unwrap().uuid = "66600000000000000000000000000022".into();
    let r = Recipe {
        profile: Some(std::sync::Arc::new(unknown)),
        ..Recipe::default()
    };
    let preset = crate::xmp::preset_write::preset(&r, &m, &info, &GroupSelection::all());
    assert!(preset.contains("<crs:Look>"), "{preset}");
    assert!(
        !preset.contains("Parameters") && !preset.contains("Table_"),
        "{preset}"
    );
    Ok(())
}
/// Lightroom writes a user look's table beside a photo's settings as `Table_<md5>`;
/// reading the settings accepts it rather than refusing it as unsupported.
#[test]
fn a_user_looks_table_beside_the_settings_is_accepted() -> Result<()> {
    let r = parse(
        Path::new("photo.xmp"),
        &xml(
            r#"c:Exposure2012="0.5" c:Table_F4AC6B5A3A86FA0F70C12C90334518A7="abc""#,
            "",
        ),
    )?
    .apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.exposure, 0.5);
    Ok(())
}

/// Issue 1188: written settings carry the process version RAWmakase renders, so Camera
/// Raw renders them as RAWmakase does. Under 11.0 it renders Profile Amounts above 100%
/// differently (1.8 mean ΔE00 on the chart's `amount-look-200`, 0.01 with 15.4).
#[test]
fn written_settings_carry_the_rendered_process_version() {
    let pv = r#"ProcessVersion="15.4""#;
    let photo = write::Photo {
        settings: true,
        ..Default::default()
    };
    let packet = write::packet(&Recipe::default(), &Metadata::default(), &photo);
    let preset = crate::xmp::preset_write::preset(
        &Recipe::default(),
        &Metadata::default(),
        &crate::xmp::preset_write::PresetInfo::new("Mine", "Mine"),
        &crate::model::settings_groups::GroupSelection::all(),
    );
    let curve = crate::xmp::preset_write::point_curve(&Default::default(), &Default::default());
    for text in [&packet, &preset, &curve] {
        assert!(text.contains(pv), "{text}");
        assert!(!text.contains(r#"ProcessVersion="11.0""#), "{text}");
    }
}

/// A merged DNG's packet holds what Lightroom Classic 15.6's merges hold: the
/// starting settings still to apply, IsMergedHDR, the reference frame as the
/// preserved name and the DNG as the raw's; and it reads back as the same
/// settings.
#[test]
fn a_merged_dngs_packet_is_its_starting_settings() -> Result<()> {
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        width: 6000,
        height: 4000,
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let r = Recipe {
        temperature: 4000.,
        tint: 10.,
        lens_profile: true,
        crop: [0.01, 0.02, 0.99, 0.98],
        ..Default::default()
    };
    let merged = write::MergedDng {
        kind: write::MergeKind::Hdr,
        creator_tool: "RAWmakase 0.0.0".into(),
        name: "IMG_9814-HDR.dng".into(),
        reference: "IMG_9815.CR3".into(),
        captured: Some("2023:09:13 07:07:46".into()),
        now: "2026-11-19T10:15:00Z".into(),
    };
    let packet = write::merged_dng_packet(&r, &m, &merged);
    for attribute in [
        r#"aux:IsMergedHDR="True""#,
        r#"xmpMM:PreservedFileName="IMG_9815.CR3""#,
        r#"crs:RawFileName="IMG_9814-HDR.dng""#,
        r#"crs:AlreadyApplied="False""#,
        r#"crs:HDREditMode="0""#,
        r#"crs:LensProfileEnable="1""#,
        r#"crs:CropLeft="0.010000""#,
        r#"crs:HasCrop="True""#,
        r#"dc:format="image/dng""#,
        r#"xmp:CreateDate="2023-09-13T07:07:46""#,
    ] {
        assert!(packet.contains(attribute), "{attribute} in {packet}");
    }
    assert!(!packet.contains("HDRMaxValue"), "{packet}");
    let back = parse(Path::new("merged.xmp"), &packet)?.apply(
        &Recipe::default(),
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!((back.temperature, back.tint), (4000., 10.));
    assert!(back.lens_profile);
    assert!(!back.hdr.enabled);
    assert!(
        back.crop
            .iter()
            .zip(r.crop)
            .all(|(a, b)| (a - b).abs() < 1e-5),
        "{:?}",
        back.crop
    );
    // An export's packet is unchanged: its settings are applied, its RAW
    // the preserved name.
    let export = write::packet(
        &r,
        &m,
        &write::Photo {
            raw_name: "IMG_9814.CR3".into(),
            settings: true,
            ..Default::default()
        },
    );
    assert!(export.contains(r#"crs:AlreadyApplied="True""#));
    assert!(export.contains(r#"xmpMM:PreservedFileName="IMG_9814.CR3""#));
    assert!(!export.contains("IsMergedHDR"));
    // A panorama's says so instead, and that its distortion is corrected.
    let panorama = write::merged_dng_packet(
        &r,
        &m,
        &write::MergedDng {
            kind: write::MergeKind::Panorama,
            ..merged
        },
    );
    assert!(panorama.contains(r#"aux:IsMergedPanorama="True""#));
    assert!(panorama.contains(r#"aux:DistortionCorrectionAlreadyApplied="True""#));
    assert!(!panorama.contains("IsMergedHDR"));
    assert!(!panorama.contains("VignetteCorrectionAlreadyApplied"));
    Ok(())
}

/// A film negative conversion is RAWmakase's own: an export's XMP and an XMP preset
/// write nothing of it (the preset still offers an Amount), and applying XMP settings
/// to a photo leaves its conversion as it was.
#[test]
fn a_negative_conversion_is_never_written_to_xmp_and_survives_applying_it() -> Result<()> {
    use crate::model::negative::{FilmType, NegativeConversion};
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    let plain = Recipe {
        exposure: 0.5,
        ..Default::default()
    };
    let converted = Recipe {
        negative: Some(NegativeConversion {
            base: [0.8, 0.5, 0.3],
            ..NegativeConversion::new(FilmType::Colour)
        }),
        ..plain.clone()
    };
    let photo = write::Photo {
        settings: true,
        ..Default::default()
    };
    let m = Metadata::default();
    assert_eq!(
        write::packet(&converted, &m, &photo),
        write::packet(&plain, &m, &photo)
    );
    let info = preset_write::PresetInfo {
        uuid: "0".repeat(32),
        ..preset_write::PresetInfo::new("Roll", "User Presets")
    };
    let mut groups = GroupSelection::none();
    for group in [SettingGroup::Exposure, SettingGroup::NegativeConversion] {
        groups.set(group, GroupInclusion::Included);
    }
    let preset = preset_write::preset(&converted, &m, &info, &groups);
    assert_eq!(preset, preset_write::preset(&plain, &m, &info, &groups));
    assert!(preset.contains(r#"crs:SupportsAmount="True""#), "{preset}");
    let parsed = parse(Path::new("Roll.xmp"), &preset)?;
    let applied = parsed.apply(
        &converted,
        &m,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(applied.negative, converted.negative);
    Ok(())
}

/// Infrared Dust Removal is RAWmakase's own: an export's XMP and an XMP preset write
/// nothing of it, even with its group chosen (the preset still offers an Amount),
/// no XMP reads it, and applying XMP
/// settings or a preset to a photo leaves it as it was.
#[test]
fn infrared_dust_removal_is_never_written_to_xmp_and_survives_applying_it() -> Result<()> {
    use crate::model::infrared_dust::InfraredDust;
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    let plain = Recipe {
        exposure: 0.5,
        ..Default::default()
    };
    let healed = Recipe {
        infrared_dust: InfraredDust::new(true, 70.),
        ..plain.clone()
    };
    let photo = write::Photo {
        settings: true,
        ..Default::default()
    };
    let m = Metadata::default();
    let packet = write::packet(&healed, &m, &photo);
    assert_eq!(packet, write::packet(&plain, &m, &photo));
    assert!(!packet.to_lowercase().contains("infrared"), "{packet}");
    let info = preset_write::PresetInfo {
        uuid: "0".repeat(32),
        ..preset_write::PresetInfo::new("Roll", "User Presets")
    };
    let mut groups = GroupSelection::none();
    for group in [SettingGroup::Exposure, SettingGroup::InfraredDustRemoval] {
        groups.set(group, GroupInclusion::Included);
    }
    let preset = preset_write::preset(&healed, &m, &info, &groups);
    assert_eq!(preset, preset_write::preset(&plain, &m, &info, &groups));
    // Nothing of it is written, so it doesn't take Lightroom's Amount away.
    assert!(preset.contains(r#"crs:SupportsAmount="True""#), "{preset}");
    let parsed = parse(Path::new("Roll.xmp"), &preset)?;
    let lensfun = crate::lens::lensfun::installed::Handle::none();
    let applied = parsed.apply(&healed, &m, &[], None, &lensfun)?;
    assert_eq!(applied.infrared_dust, healed.infrared_dust);
    let applied = parsed.apply(&plain, &m, &[], None, &lensfun)?;
    assert_eq!(applied.infrared_dust, InfraredDust::default());
    Ok(())
}

/// Lightroom's correction names come in whole up to the longest a mask
/// holds; a longer one is cut there, at a character's start, and its mask
/// still comes in. A cut that ends on a space leaves none at the end.
#[test]
fn lightroom_mask_names_are_cut_only_past_the_longest_a_mask_holds() -> Result<()> {
    use crate::model::masks::MAX_NAME_BYTES;
    let hundred = "a".repeat(100);
    // "é" is two bytes, across the limit.
    let over = format!("{}é and more", "b".repeat(MAX_NAME_BYTES - 1));
    let spaced = format!("{} c", "d".repeat(MAX_NAME_BYTES - 1));
    let corrections: String = [&hundred, &over, &spaced]
        .iter()
        .map(|name| {
            format!(
                r#"<r:li><r:Description c:What="Correction" c:CorrectionName="{name}" c:LocalExposure2012="0.25">
              <c:CorrectionMasks><r:Seq>
                <r:li c:What="Mask/Gradient" c:MaskBlendMode="0" c:ZeroX="0.5" c:ZeroY="0.5" c:FullX="0.5" c:FullY="0.1"/>
              </r:Seq></c:CorrectionMasks>
            </r:Description></r:li>"#
            )
        })
        .collect();
    let body = format!(
        "<c:MaskGroupBasedCorrections><r:Seq>{corrections}</r:Seq></c:MaskGroupBasedCorrections>"
    );
    let preset = parse(
        Path::new("photo.xmp"),
        &xml(r#"c:Exposure2012="0.2""#, &body),
    )?;
    let landscape = Metadata {
        width: 6000,
        height: 4000,
        ..Default::default()
    };
    let (r, skipped) = preset.apply_lenient(
        &Recipe::default(),
        &landscape,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert!(skipped.is_empty(), "{skipped:?}");
    let names: Vec<&str> = r.masks.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        names,
        [
            hundred.as_str(),
            &over[..MAX_NAME_BYTES - 1],
            &spaced[..MAX_NAME_BYTES - 1]
        ]
    );
    Ok(())
}

/// A photo holds up to `MAX_GROUPS` masks: Lightroom corrections past them
/// are skipped by name, and the masks before them come in.
#[test]
fn lightroom_masks_past_the_limit_are_skipped() -> Result<()> {
    use crate::model::masks::MAX_GROUPS;
    let corrections: String = (1..=MAX_GROUPS + 1)
        .map(|k| {
            format!(
                r#"<r:li><r:Description c:What="Correction" c:CorrectionName="M{k}" c:LocalExposure2012="0.25">
              <c:CorrectionMasks><r:Seq>
                <r:li c:What="Mask/Gradient" c:MaskBlendMode="0" c:ZeroX="0.5" c:ZeroY="0.5" c:FullX="0.5" c:FullY="0.1"/>
              </r:Seq></c:CorrectionMasks>
            </r:Description></r:li>"#
            )
        })
        .collect();
    let body = format!(
        "<c:MaskGroupBasedCorrections><r:Seq>{corrections}</r:Seq></c:MaskGroupBasedCorrections>"
    );
    let preset = parse(
        Path::new("photo.xmp"),
        &xml(r#"c:Exposure2012="0.2""#, &body),
    )?;
    let landscape = Metadata {
        width: 6000,
        height: 4000,
        ..Default::default()
    };
    let (r, skipped) = preset.apply_lenient(
        &Recipe::default(),
        &landscape,
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(r.masks.len(), MAX_GROUPS);
    assert_eq!(r.masks[MAX_GROUPS - 1].name, format!("M{MAX_GROUPS}"));
    assert_eq!(
        skipped,
        [format!("M{}: more than {MAX_GROUPS} masks", MAX_GROUPS + 1)]
    );
    Ok(())
}

/// Legacy zero-valued settings LRTimelapse writes are accepted as no-ops; any
/// non-zero value remains an explicit blocker.
#[test]
fn lrtimelapse_zero_legacy_keys_are_accepted_and_nonzero_refused() -> Result<()> {
    let zeros = xml(
        r#"c:Exposure2012="+0.50"
           c:ChromaticAberrationB="0"
           c:ChromaticAberrationR="0"
           c:Defringe="0"
           c:LensProfileChromaticAberrationScale="0"
           c:ToneMapStrength="0""#,
        "",
    );
    let preset = parse(Path::new("lrt.xmp"), &zeros)?;
    let recipe = preset.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &crate::lens::lensfun::installed::Handle::none(),
    )?;
    assert_eq!(recipe.exposure, 0.5);

    for key in [
        "ChromaticAberrationB",
        "ChromaticAberrationR",
        "Defringe",
        "LensProfileChromaticAberrationScale",
        "ToneMapStrength",
    ] {
        let active = xml(&format!(r#"c:Exposure2012="+0.50" c:{key}="5""#), "");
        let preset = parse(Path::new("active.xmp"), &active)?;
        let err = preset
            .apply(
                &Recipe::default(),
                &Metadata::default(),
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains(key), "{key}: {err}");
    }
    Ok(())
}

/// LRTimelapse writes the lens profile's chromatic aberration scale at its
/// default, 100, beside `LensProfileEnable="0"` (5,037 of 5,037 sidecars of
/// one LRTimelapse 7 project). With profile corrections off the scale scales
/// nothing, so it blocks neither the strict path (the CLI) nor the lenient
/// one; with them on, or unstated, a value other than 0 is still refused.
#[test]
fn lrtimelapse_lens_profile_ca_scale_is_inert_while_profile_corrections_are_off() -> Result<()> {
    let none = crate::lens::lensfun::installed::Handle::none();
    let apply = |attrs: &str| {
        parse(Path::new("lrt.xmp"), &xml(attrs, ""))?.apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &none,
        )
    };
    let off = apply(
        r#"c:Exposure2012="+0.50" c:LensProfileEnable="0"
           c:LensProfileChromaticAberrationScale="100""#,
    )?;
    assert_eq!(off.exposure, 0.5);
    for attrs in [
        r#"c:Exposure2012="+0.50" c:LensProfileEnable="1"
           c:LensProfileChromaticAberrationScale="100""#,
        r#"c:Exposure2012="+0.50" c:LensProfileChromaticAberrationScale="100""#,
    ] {
        let err = apply(attrs).unwrap_err().to_string();
        assert!(
            err.contains("LensProfileChromaticAberrationScale"),
            "{attrs}: {err}"
        );
    }
    // Leniently, geometry that fails to apply leaves the photo's profile
    // corrections on: the scale is then reported with the rest.
    let on = Recipe {
        lens_profile: true,
        ..Default::default()
    };
    let lenient = |attrs: &str| {
        parse(Path::new("lrt.xmp"), &xml(attrs, ""))?.apply_lenient(
            &on,
            &Metadata::default(),
            &[],
            None,
            &none,
        )
    };
    let (r, warnings) =
        lenient(r#"c:LensProfileEnable="0" c:LensProfileChromaticAberrationScale="100""#)?;
    assert!(!r.lens_profile);
    assert!(warnings.is_empty(), "{warnings:?}");
    let (r, warnings) = lenient(
        r#"c:LensProfileEnable="0" c:LensProfileChromaticAberrationScale="100"
           c:LensManualDistortionAmount="oops""#,
    )?;
    assert!(r.lens_profile);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("LensProfileChromaticAberrationScale")),
        "{warnings:?}"
    );
    Ok(())
}

/// The app converts a photo's Lightroom settings key by key: the lens
/// profile's chromatic aberration scale is tried with the photo's
/// `LensProfileEnable`, so LRTimelapse's 100 beside 0 brings no warning, in an
/// XMP sidecar and in a Lightroom catalog record alike.
#[test]
fn lightroom_settings_with_the_lens_profile_ca_scale_convert_with_their_enable_flag() -> Result<()>
{
    let scale = |w: &Vec<String>| {
        w.iter()
            .any(|w| w.contains("LensProfileChromaticAberrationScale"))
    };
    for (on, sidecar, record) in [
        (
            false,
            xml(
                r#"c:Exposure2012="+0.50" c:LensProfileEnable="0" c:LensProfileChromaticAberrationScale="100""#,
                "",
            ),
            r#"s = { Exposure2012 = 0.5, LensProfileEnable = 0, LensProfileChromaticAberrationScale = 100 }"#,
        ),
        (
            true,
            xml(
                r#"c:Exposure2012="+0.50" c:LensProfileEnable="1" c:LensProfileChromaticAberrationScale="100""#,
                "",
            ),
            r#"s = { Exposure2012 = 0.5, LensProfileEnable = 1, LensProfileChromaticAberrationScale = 100 }"#,
        ),
    ] {
        for text in [sidecar.as_str(), record] {
            let (r, warnings) =
                crate::lr_develop::convert_develop(text, &Metadata::default(), &[], None)?;
            assert_eq!(r.exposure, 0.5, "{text}");
            assert_eq!(r.lens_profile, on, "{text}");
            // Profile corrections on: the scale is unsupported, as before.
            assert_eq!(scale(&warnings), on, "{text}: {warnings:?}");
        }
    }
    Ok(())
}

/// `extract_develop_xmp` picks up unapplied Camera Raw develop settings (even
/// without `photoshop:SidecarForExtension`), ignores descriptive-only packets,
/// `HasSettings="False"`, metadata-only `crs:` blocks and `AlreadyApplied="True"`
/// exports, and `lr_develop::convert_develop` + `edit_facts` interpret the XMP.
#[test]
fn sidecar_develop_xmp_extraction_conversion_and_edit_facts() -> Result<()> {
    let descriptive_only = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
        <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/>
        </rdf:RDF>
    </x:xmpmeta>"#;
    assert_eq!(extract_develop_xmp(descriptive_only)?, DevelopXmp::Absent);

    let has_settings_false = xml(
        r#"c:Version="15.4" c:ProcessVersion="15.4" c:HasSettings="False" c:WhiteBalance="As Shot""#,
        "",
    );
    assert_eq!(
        extract_develop_xmp(&has_settings_false)?,
        DevelopXmp::Suppressed
    );

    // Malformed curves/looks inside AlreadyApplied="True" or HasSettings="False"
    // must be suppressed without raising a parse error.
    let already_applied_malformed = xml(
        r#"c:Version="15.4" c:ProcessVersion="15.4" c:HasSettings="True" c:AlreadyApplied="True" c:Exposure2012="+1.25""#,
        r#"<c:ToneCurvePV2012><r:Seq><r:li>not,a,point</r:li></r:Seq></c:ToneCurvePV2012>"#,
    );
    assert_eq!(
        extract_develop_xmp(&already_applied_malformed)?,
        DevelopXmp::Suppressed
    );

    let has_settings_false_malformed = xml(
        r#"c:Version="15.4" c:HasSettings="False""#,
        r#"<c:ToneCurvePV2012><r:Seq><r:li>not,a,point</r:li></r:Seq></c:ToneCurvePV2012>"#,
    );
    assert_eq!(
        extract_develop_xmp(&has_settings_false_malformed)?,
        DevelopXmp::Suppressed
    );

    let metadata_only = xml(
        r#"c:Version="15.4" c:ProcessVersion="15.4" c:RawFileName="DSC_0001.NEF""#,
        "",
    );
    assert_eq!(extract_develop_xmp(&metadata_only)?, DevelopXmp::Absent);

    let lrt = xml(
        r#"c:Version="15.4" c:ProcessVersion="15.4"
           c:WhiteBalance="Custom" c:Temperature="4034" c:Tint="+20"
           c:CameraProfile="Camera Standard" c:Exposure2012="+0.75"
           c:HasCrop="True" c:CropLeft="0.1" c:CropTop="0.1" c:CropRight="0.9" c:CropBottom="0.9"
           c:ConvertToGrayscale="True"
           c:ChromaticAberrationB="0" c:ChromaticAberrationR="0"
           c:Defringe="0" c:LensProfileChromaticAberrationScale="0" c:ToneMapStrength="0""#,
        r#"<c:MaskGroupBasedCorrections><r:Seq>
            <r:li><r:Description c:What="Correction" c:CorrectionName="LRT 1" c:CorrectionAmount="1" c:LocalExposure2012="-0.25">
                <c:CorrectionMasks><r:Seq>
                    <r:li c:What="Mask/Gradient" c:MaskBlendMode="0" c:ZeroX="0.5" c:ZeroY="0.5" c:FullX="0.5" c:FullY="0.1"/>
                </r:Seq></c:CorrectionMasks>
            </r:Description></r:li>
        </r:Seq></c:MaskGroupBasedCorrections>"#,
    );
    let DevelopXmp::Present(extracted) = extract_develop_xmp(&lrt)? else {
        panic!("expected DevelopXmp::Present");
    };
    assert_eq!(
        crate::lr_develop::edit_facts(&extracted),
        Some((true, true))
    );

    let m = Metadata {
        make: "NIKON CORPORATION".into(),
        model: "NIKON D750".into(),
        width: 6000,
        height: 4000,
        wb: [2., 1., 1.5],
        cam_xyz: [
            [0.7866, -0.2108, -0.0555],
            [-0.4869, 1.2483, 0.2681],
            [-0.1176, 0.2069, 0.7501],
        ],
        ..Default::default()
    };
    let profiles: Vec<_> = crate::camera_profiles::open::standard(&m)
        .into_iter()
        .map(std::sync::Arc::new)
        .collect();
    let (recipe, warnings) = crate::lr_develop::convert_develop(&extracted, &m, &profiles, None)?;
    assert_eq!(recipe.temperature, 4034.);
    assert_eq!(recipe.tint, 20.);
    assert_eq!(recipe.exposure, 0.75);
    assert_eq!(recipe.masks.len(), 1);
    assert_eq!(recipe.masks[0].adjust.exposure, -1.0);
    // Missing Camera Standard DCP warns on its own; zero legacy keys do not.
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Camera Standard"), "{warnings:?}");

    // HasCrop="False" with a non-zero CropAngle or partial crop corners must
    // stay uncropped and unturned instead of synthesizing crop corners.
    let no_crop_angle = xml(
        r#"c:Version="15.4" c:ProcessVersion="15.4" c:HasSettings="True"
           c:HasCrop="False" c:CropAngle="3.5" c:Exposure2012="+0.25""#,
        "",
    );
    let DevelopXmp::Present(no_crop_xmp) = extract_develop_xmp(&no_crop_angle)? else {
        panic!("expected DevelopXmp::Present");
    };
    let (uncropped, _) = crate::lr_develop::convert_develop(&no_crop_xmp, &m, &profiles, None)?;
    assert_eq!(uncropped.exposure, 0.25);
    assert_eq!(uncropped.crop, [0., 0., 1., 1.]);
    assert_eq!(uncropped.straighten, 0.0);

    let no_crop_partial = xml(
        r#"c:Version="15.4" c:ProcessVersion="15.4" c:HasSettings="True"
           c:HasCrop="False" c:CropLeft="0.3" c:CropRight="0.7" c:Exposure2012="+0.25""#,
        "",
    );
    let DevelopXmp::Present(partial_xmp) = extract_develop_xmp(&no_crop_partial)? else {
        panic!("expected DevelopXmp::Present");
    };
    let (partial_uncropped, _) =
        crate::lr_develop::convert_develop(&partial_xmp, &m, &profiles, None)?;
    assert_eq!(partial_uncropped.crop, [0., 0., 1., 1.]);

    // HasCrop="False" with all four corners still applies Camera Raw's 4-corner
    // crop and is reported as cropped by `edit_facts`.
    let four_corners = xml(
        r#"c:Version="15.4" c:ProcessVersion="15.4" c:HasSettings="True"
           c:HasCrop="False" c:CropLeft="0.1" c:CropTop="0.1" c:CropRight="0.9" c:CropBottom="0.9""#,
        "",
    );
    let DevelopXmp::Present(four_xmp) = extract_develop_xmp(&four_corners)? else {
        panic!("expected DevelopXmp::Present");
    };
    assert_eq!(
        crate::lr_develop::edit_facts(&four_xmp),
        Some((true, false))
    );
    let (four_cropped, _) = crate::lr_develop::convert_develop(&four_xmp, &m, &profiles, None)?;
    assert_eq!(four_cropped.crop, [0.1, 0.1, 0.9, 0.9]);

    // XMP with CropAngle and no crop corners (even without HasCrop="False")
    // stays uncropped and unturned per Camera Raw's rule, and `edit_facts`
    // agrees.
    let angle_only = xml(
        r#"c:Version="15.4" c:ProcessVersion="15.4" c:HasSettings="True"
           c:CropAngle="5" c:Exposure2012="+0.25""#,
        "",
    );
    let DevelopXmp::Present(angle_only_xmp) = extract_develop_xmp(&angle_only)? else {
        panic!("expected DevelopXmp::Present");
    };
    assert_eq!(
        crate::lr_develop::edit_facts(&angle_only_xmp),
        Some((false, false))
    );
    let (angle_only_recipe, _) =
        crate::lr_develop::convert_develop(&angle_only_xmp, &m, &profiles, None)?;
    assert_eq!(angle_only_recipe.crop, [0., 0., 1., 1.]);
    assert_eq!(angle_only_recipe.straighten, 0.0);

    // Invalid boolean flags propagate an error instead of returning `Absent`
    // (which would allow fallback to stale embedded XMP).
    for invalid in [
        xml(r#"c:HasCrop="garbage""#, ""),
        xml(r#"c:HasSettings="garbage""#, ""),
        xml(r#"c:AlreadyApplied="garbage""#, ""),
    ] {
        assert!(extract_develop_xmp(&invalid).is_err(), "{invalid}");
    }

    // Multiple <rdf:Description> elements with the same rdf:about subject are
    // combined for both suppression and develop settings, while distinct
    // subjects stay separate.
    let split_suppressed = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{}"><rdf:Description rdf:about="" xmlns:crs="{}" crs:Version="15.4"/><rdf:Description rdf:about="" xmlns:crs="{}" crs:HasSettings="False"/></rdf:RDF></x:xmpmeta>"#,
        crate::xml::ns::RDF,
        crate::xml::ns::CRS,
        crate::xml::ns::CRS
    );
    assert_eq!(
        extract_develop_xmp(&split_suppressed)?,
        DevelopXmp::Suppressed
    );

    let split_present = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{}"><rdf:Description rdf:about="" xmlns:crs="{}" crs:Version="15.4"/><rdf:Description rdf:about="" xmlns:crs="{}" crs:Exposure2012="+0.50"/></rdf:RDF></x:xmpmeta>"#,
        crate::xml::ns::RDF,
        crate::xml::ns::CRS,
        crate::xml::ns::CRS
    );
    let DevelopXmp::Present(split_xmp) = extract_develop_xmp(&split_present)? else {
        panic!("expected DevelopXmp::Present for split same-subject descriptions");
    };
    let (split_recipe, _) = crate::lr_develop::convert_develop(&split_xmp, &m, &profiles, None)?;
    assert_eq!(split_recipe.exposure, 0.5);

    let distinct_subject = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{}"><rdf:Description rdf:about="" xmlns:crs="{}" crs:Version="15.4"/><rdf:Description rdf:about="other" xmlns:crs="{}" crs:Exposure2012="+2.00"/></rdf:RDF></x:xmpmeta>"#,
        crate::xml::ns::RDF,
        crate::xml::ns::CRS,
        crate::xml::ns::CRS
    );
    assert_eq!(extract_develop_xmp(&distinct_subject)?, DevelopXmp::Absent);

    // A UTF-8 BOM-prefixed embedded XMP packet is stripped on extraction and
    // still recognized as XMP by `edit_facts` and `convert_develop`.
    let bom_lrt = format!("\u{feff}{lrt}");
    let DevelopXmp::Present(bom_extracted) = extract_develop_xmp(&bom_lrt)? else {
        panic!("expected DevelopXmp::Present for BOM-prefixed XMP");
    };
    assert!(bom_extracted.starts_with('<'));
    assert_eq!(crate::lr_develop::edit_facts(&bom_lrt), Some((true, true)));
    let (bom_recipe, _) = crate::lr_develop::convert_develop(&bom_lrt, &m, &profiles, None)?;
    assert_eq!(bom_recipe.exposure, 0.75);
    Ok(())
}

/// `is_sidecar_for_photo` recognises `<photo>.xmp` for any format and
/// `<stem>.xmp` beside a RAW, rejecting presets or stem sidecars beside JPEGs,
/// and handles multi-byte UTF-8 filenames without panicking.
#[test]
fn is_sidecar_for_photo_matches_raw_stem_and_full_extension_only() {
    let dir = tempfile::tempdir().unwrap();
    let nef = dir.path().join("DSC_0001.NEF");
    let jpg = dir.path().join("DSC_0001.JPG");
    assert!(is_sidecar_for_photo(&dir.path().join("DSC_0001.xmp"), &nef));
    assert!(is_sidecar_for_photo(&dir.path().join("DSC_0001.XMP"), &nef));
    assert!(is_sidecar_for_photo(
        &dir.path().join("DSC_0001.NEF.xmp"),
        &nef
    ));
    assert!(is_sidecar_for_photo(
        &dir.path().join("DSC_0001.JPG.xmp"),
        &jpg
    ));
    assert!(!is_sidecar_for_photo(
        &dir.path().join("DSC_0001.xmp"),
        &jpg
    ));
    assert!(!is_sidecar_for_photo(&dir.path().join("Warm.xmp"), &nef));
    assert!(!is_sidecar_for_photo(
        Path::new("/other/DSC_0001.xmp"),
        &nef
    ));
    // Multi-byte UTF-8 filenames whose lengths land inside a UTF-8 codepoint
    // of a shorter/longer stem must never panic on char boundaries.
    let utf8_nef = dir.path().join("あいう.NEF");
    assert!(is_sidecar_for_photo(
        &dir.path().join("あいう.xmp"),
        &utf8_nef
    ));
    assert!(is_sidecar_for_photo(
        &dir.path().join("あいう.NEF.xmp"),
        &utf8_nef
    ));
    assert!(!is_sidecar_for_photo(
        &dir.path().join("a😀.xmp"),
        &dir.path().join("ab.NEF")
    ));
    assert!(!is_sidecar_for_photo(
        &dir.path().join("あいう"),
        &dir.path().join("ab.NEF")
    ));
}

/// An exported photo's people are written as MWG face regions, read back as written;
/// a photo without any writes none, nor declares their namespaces.
#[test]
fn an_exports_people_are_written_as_face_regions() {
    let regions = vec![crate::xmp::regions::Region {
        name: "Ann".into(),
        area: [0.3, 0.4, 0.1, 0.15],
    }];
    let photo = crate::xmp::write::Photo {
        regions: regions.clone(),
        size: (3000, 2000),
        ..Default::default()
    };
    let packet = crate::xmp::write::packet(&Recipe::default(), &Metadata::default(), &photo);
    assert!(packet.contains("stDim:w=\"3000\""), "{packet}");
    let read = crate::xmp::descriptive::read(&packet).unwrap();
    assert_eq!(read.faces, Some(regions));
    let none = crate::xmp::write::packet(
        &Recipe::default(),
        &Metadata::default(),
        &crate::xmp::write::Photo::default(),
    );
    assert!(!none.contains("mwg-rs"));
}

/// Lightroom / Camera Raw bookkeeping keys (verified 0 pixel diff in Camera Raw
/// 19.0.1) do not block strict XMP application or produce spurious catalog
/// import warnings, and by themselves do not mark a sidecar as carrying develop
/// settings (#1617).
#[test]
fn lightroom_bookkeeping_keys_do_not_block_strict_or_catalog_apply() -> Result<()> {
    let none = crate::lens::lensfun::installed::Handle::none();
    let m = Metadata {
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let attrs = r#"
        c:Version="16.3"
        c:ProcessVersion="15.4"
        c:WhiteBalance="Auto"
        c:Temperature="5400"
        c:Tint="+7"
        c:Exposure2012="+0.30"
        c:AutoToneDigest="0A3B3C334432A54B8079C60E590EB6BF"
        c:AutoToneDigestNoSat="F461B0AE1912DE98569842030004DE7B"
        c:AutoToneDigestPV2="11223344556677889900AABBCCDDEEFF"
        c:AutoWhiteVersion="134348800"
        c:ToggleStyleAmount="1"
        c:ToggleStyleDigest="FF2A0BD923C99B2991011DB61C0B98B7"
        c:MissingCameraProfile="Missing Look"
        c:MissingCameraProfileDigest="00112233445566778899AABBCCDDEEFF"
        c:ExtendedToneCurveName2012="Linear""#;
    let packet = xml(attrs, "");
    let preset = parse_photo_settings(Path::new("DSC00001.xmp"), &packet)?;
    let recipe = preset.apply(&Recipe::default(), &m, &[], None, &none)?;
    assert!((recipe.exposure - 0.3).abs() < 1e-6);
    assert_eq!(recipe.temperature, 5400.);
    assert_eq!(recipe.tint, 7.);

    // Catalog Lua record and XMP packet convert with zero warnings.
    let lua = r#"s = {
        ProcessVersion = "15.4",
        Exposure2012 = 0.3,
        AutoToneDigest = "0A3B3C334432A54B8079C60E590EB6BF",
        AutoToneDigestNoSat = "F461B0AE1912DE98569842030004DE7B",
        AutoWhiteVersion = 134348800,
        ToggleStyleAmount = 1,
        ToggleStyleDigest = "FF2A0BD923C99B2991011DB61C0B98B7",
    }"#;
    let (_, lua_warnings) = crate::lr_develop::convert_develop(lua, &m, &[], None)?;
    assert!(lua_warnings.is_empty(), "{lua_warnings:?}");
    let (_, xmp_warnings) = crate::lr_develop::convert_develop(&packet, &m, &[], None)?;
    assert!(xmp_warnings.is_empty(), "{xmp_warnings:?}");

    // A packet holding only bookkeeping keys without HasSettings="True" has no develop edits.
    let meta_only = xml(
        r#"c:AutoWhiteVersion="134348800" c:AutoToneDigest="0A3B3C334432A54B8079C60E590EB6BF" c:ToggleStyleAmount="1" c:ToggleStyleDigest="FF2A0BD923C99B2991011DB61C0B98B7""#,
        "",
    );
    assert_eq!(extract_develop_xmp(&meta_only)?, DevelopXmp::Absent);
    Ok(())
}

/// Camera Raw 19.1's files of edits with curves above white: the extended curves are
/// read, and written back with the same ordinary ones beside them.
#[test]
fn curves_above_white_are_read_and_written_as_camera_raw_does() -> Result<()> {
    let none = crate::lens::lensfun::installed::Handle::none();
    let list = |tag: &str, pts: &[[i32; 2]]| {
        let items = pts.iter().map(|[x, y]| format!("<r:li>{x}, {y}</r:li>"));
        format!(
            "<c:{tag}><r:Seq>{}</r:Seq></c:{tag}>",
            items.collect::<String>()
        )
    };
    // The extended curve, and the ordinary one Camera Raw wrote beside it.
    type Points<'a> = &'a [[i32; 2]];
    let cases: [(Points, Points); 3] = [
        (&[[0, 0], [255, 255], [500, 476]], &[[0, 0], [255, 255]]),
        (
            &[[0, 0], [132, 110], [255, 255], [500, 433]],
            &[[0, 0], [132, 110], [255, 255]],
        ),
        (
            &[[0, 0], [94, 105], [192, 257], [340, 388], [500, 476]],
            &[
                [0, 0],
                [17, 17],
                [34, 34],
                [51, 52],
                [68, 71],
                [85, 93],
                [102, 117],
                [119, 143],
                [136, 170],
                [153, 197],
                [170, 225],
                [187, 250],
                [204, 255],
                [221, 255],
                [238, 255],
                [255, 255],
            ],
        ),
    ];
    let points = |c: &ToneCurve| -> Vec<[i32; 2]> {
        let units = |p: &[f32; 2]| p.map(|v| (v * 255.).round() as i32);
        c.points.iter().map(units).collect()
    };
    let linear: &[[i32; 2]] = &[[0, 0], [255, 255]];
    for (extended, ordinary) in cases {
        let mut body =
            list("ExtendedToneCurvePV2012", extended) + &list("ToneCurvePV2012", ordinary);
        for c in ["Red", "Green", "Blue"] {
            body += &list(&format!("ExtendedToneCurvePV2012{c}"), linear);
            body += &list(&format!("ToneCurvePV2012{c}"), linear);
        }
        let text = xml(r#"c:ProcessVersion="15.4" c:HDREditMode="1""#, &body);
        let r = parse_photo_settings(Path::new("s.xmp"), &text)?.apply(
            &Recipe::default(),
            &Metadata::default(),
            &[],
            None,
            &none,
        )?;
        assert_eq!(points(&r.curve), extended);
        r.checked()?;
        // A saved curve's file and a preset's go through the same writer.
        let saved = super::preset_write::point_curve(&r.curve, &r.effects.channels);
        let parsed = parse(Path::new("c.xmp"), &saved)?;
        assert!(parsed.blockers.is_empty(), "{:?}", parsed.blockers);
        assert_eq!(points(&parsed.curves["ExtendedToneCurvePV2012"]), extended);
        assert_eq!(points(&parsed.curves["ToneCurvePV2012"]), ordinary);
        for c in ["Red", "Green", "Blue"] {
            for tag in ["ExtendedToneCurvePV2012", "ToneCurvePV2012"] {
                assert_eq!(points(&parsed.curves[&format!("{tag}{c}")]), linear);
            }
        }
    }
    // An extended master curve alone replaces the ordinary set whole, its channels too.
    let red: &[[i32; 2]] = &[[0, 0], [128, 180], [255, 255]];
    let mut body = list("ExtendedToneCurvePV2012", cases[0].0) + &list("ToneCurvePV2012", linear);
    for c in ["Red", "Green", "Blue"] {
        body += &list(&format!("ToneCurvePV2012{c}"), red);
    }
    let text = xml(r#"c:ProcessVersion="15.4" c:HDREditMode="1""#, &body);
    let r = parse_photo_settings(Path::new("s.xmp"), &text)?.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &none,
    )?;
    assert_eq!(points(&r.curve), cases[0].0);
    assert_eq!(r.effects.channels, Recipe::default().effects.channels);
    // Curves up to white are written as before, without an extended set.
    let plain = super::preset_write::point_curve(&ToneCurve::default(), &Default::default());
    assert!(!plain.contains("Extended"));
    Ok(())
}

/// Points nearer to each other than a file's whole steps, as one dragged against its
/// neighbour, are written a step apart: two on the same input couldn't be read back.
#[test]
fn curve_points_on_the_same_step_are_written_apart() -> Result<()> {
    let curve = |points: &[[f32; 2]]| ToneCurve {
        points: points.iter().map(|p| p.map(|v| v / 255.)).collect(),
        ..Default::default()
    };
    let written = |c: &ToneCurve, key: &str| -> Result<Vec<[i32; 2]>> {
        c.validate_extended()?;
        let text = super::preset_write::point_curve(c, &Default::default());
        let parsed = parse(Path::new("c.xmp"), &text)?;
        assert!(parsed.blockers.is_empty(), "{:?}", parsed.blockers);
        let units = |p: &[f32; 2]| p.map(|v| (v * 255.).round() as i32);
        Ok(parsed.curves[key].points.iter().map(units).collect())
    };
    let near = curve(&[[0., 0.], [128., 90.], [128.1275, 140.], [255., 255.]]);
    assert_eq!(
        written(&near, "ToneCurvePV2012")?,
        [[0, 0], [128, 90], [129, 140], [255, 255]]
    );
    let end = curve(&[[0., 0.], [254.7, 200.], [254.87, 230.], [255., 255.]]);
    assert_eq!(
        written(&end, "ToneCurvePV2012")?,
        [[0, 0], [253, 200], [254, 230], [255, 255]]
    );
    let above = curve(&[[0., 0.], [300., 290.], [300.1275, 380.], [500., 500.]]);
    assert_eq!(
        written(&above, "ExtendedToneCurvePV2012")?,
        [[0, 0], [300, 290], [301, 380], [500, 500]]
    );
    // All of a full curve's within its first steps.
    let packed: Vec<[f32; 2]> = (0..32).map(|i| [i as f32 * 0.13, i as f32]).collect();
    let packed = written(&curve(&packed), "ToneCurvePV2012")?;
    assert_eq!(packed.len(), 32);
    assert_eq!((packed[0], packed[31]), ([0, 0], [31, 31]));
    Ok(())
}

/// `ExtendedToneCurvePV2012*` takes precedence over `ToneCurvePV2012*` in Camera
/// Raw 19.0.1: curves inside `0..=500` apply directly, while curves with points beyond
/// `500`, a straight diagonal too, block strict application and warn + fall back to
/// `ToneCurvePV2012*` in lenient / catalog conversion (#1617).
#[test]
fn extended_tone_curve_overrides_standard_curve_and_refuses_active_points_beyond_500() -> Result<()>
{
    let none = crate::lens::lensfun::installed::Handle::none();
    let seq = |tag: &str, pts: &[&str]| {
        let items: String = pts.iter().map(|p| format!("<r:li>{p}</r:li>")).collect();
        format!("<c:{tag}><r:Seq>{items}</r:Seq></c:{tag}>")
    };

    // 1. In-range ExtendedToneCurvePV2012 overrides ToneCurvePV2012 (both master and RGB).
    let body = format!(
        "{}{}{}{}{}{}{}{}",
        seq("ToneCurvePV2012", &["0, 0", "255, 255"]),
        seq("ToneCurvePV2012Red", &["0, 0", "255, 255"]),
        seq("ToneCurvePV2012Green", &["0, 0", "255, 255"]),
        seq("ToneCurvePV2012Blue", &["0, 0", "255, 255"]),
        seq(
            "ExtendedToneCurvePV2012",
            &["0, 0", "64, 16", "192, 240", "255, 255"]
        ),
        seq(
            "ExtendedToneCurvePV2012Red",
            &["0, 0", "128, 160", "255, 255"]
        ),
        seq("ExtendedToneCurvePV2012Green", &["0, 0", "255, 255"]),
        seq("ExtendedToneCurvePV2012Blue", &["0, 0", "255, 255"]),
    );
    let r = parse_photo_settings(
        Path::new("s.xmp"),
        &xml(r#"c:ProcessVersion="15.4""#, &body),
    )?
    .apply(&Recipe::default(), &Metadata::default(), &[], None, &none)?;
    assert_eq!(r.curve.points.len(), 4);
    assert!((r.curve.points[1][0] - 64. / 255.).abs() < 1e-6);
    assert!((r.curve.points[1][1] - 16. / 255.).abs() < 1e-6);
    assert_eq!(r.effects.channels[0].points.len(), 3);
    assert!((r.effects.channels[0].points[1][1] - 160. / 255.).abs() < 1e-6);

    // 2. Identity ExtendedToneCurvePV2012 (in-range OR extended linear y == x) overrides
    // a non-identity ToneCurvePV2012 to linear, matching Camera Raw 19.0.1.
    for ext_pts in [
        &["0, 0", "255, 255"][..],
        &["0, 0", "255, 255", "300, 300"][..],
    ] {
        let body = format!(
            "{}{}",
            seq("ToneCurvePV2012", &["0, 0", "128, 180", "255, 255"]),
            seq("ExtendedToneCurvePV2012", ext_pts),
        );
        let r = parse_photo_settings(
            Path::new("id.xmp"),
            &xml(r#"c:ProcessVersion="15.4""#, &body),
        )?
        .apply(&Recipe::default(), &Metadata::default(), &[], None, &none)?;
        assert_eq!(r.curve, ToneCurve::default(), "{ext_pts:?}");
    }

    // 3. A curve beyond 500, which Camera Raw ignores, is refused strictly, and warns +
    // falls back to ToneCurvePV2012 leniently.
    for ext_pts in [
        &["0, 0", "128, 180", "255, 255", "500, 520"][..],
        &["10, 10", "255, 255", "501, 501"][..],
        &["0, 0", "255, 255", "501, 501"][..],
    ] {
        let body = format!(
            "{}{}",
            seq("ToneCurvePV2012", &["0, 0", "128, 180", "255, 255"]),
            seq("ExtendedToneCurvePV2012", ext_pts),
        );
        let parsed = parse_photo_settings(
            Path::new("ext.xmp"),
            &xml(r#"c:ProcessVersion="15.4""#, &body),
        )?;
        let err = parsed
            .apply(&Recipe::default(), &Metadata::default(), &[], None, &none)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("ExtendedToneCurvePV2012"),
            "{ext_pts:?}: {err}"
        );

        let (lenient, warnings) =
            parsed.apply_lenient(&Recipe::default(), &Metadata::default(), &[], None, &none)?;
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("ExtendedToneCurvePV2012")),
            "{ext_pts:?}: {warnings:?}"
        );
        assert_eq!(lenient.curve.points.len(), 3);
        assert!((lenient.curve.points[1][1] - 180. / 255.).abs() < 1e-6);
    }

    // A channel's curve beyond 500 beside a valid master leaves all three channels straight,
    // and the ordinary ones aren't used, as in Camera Raw 19.1.
    let bent = &["0, 0", "128, 180", "255, 255"][..];
    let straight = &["0, 0", "255, 255"][..];
    let body = [
        seq("ToneCurvePV2012", bent),
        seq("ToneCurvePV2012Red", bent),
        seq("ToneCurvePV2012Green", straight),
        seq("ToneCurvePV2012Blue", straight),
        seq("ExtendedToneCurvePV2012", &["0, 0", "128, 90", "300, 300"]),
        seq("ExtendedToneCurvePV2012Red", &["0, 0", "501, 501"]),
        seq("ExtendedToneCurvePV2012Green", bent),
        seq("ExtendedToneCurvePV2012Blue", straight),
    ]
    .concat();
    let (r, warnings) = parse_photo_settings(
        Path::new("red.xmp"),
        &xml(r#"c:ProcessVersion="15.4""#, &body),
    )?
    .apply_lenient(&Recipe::default(), &Metadata::default(), &[], None, &none)?;
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("ExtendedToneCurvePV2012Red")),
        "{warnings:?}"
    );
    assert!((r.curve.points[1][1] - 90. / 255.).abs() < 1e-6);
    assert!(r.effects.channels.iter().all(ToneCurve::is_identity));

    // 4. Lightroom catalog Lua records handle ExtendedToneCurvePV2012 the same way.
    let lua_ok = r#"s = { ProcessVersion = "15.4", ToneCurvePV2012 = { 0, 0, 128, 180, 255, 255 }, ExtendedToneCurvePV2012 = { 0, 0, 255, 255 } }"#;
    let (r_ok, w_ok) = crate::lr_develop::convert_develop(lua_ok, &Metadata::default(), &[], None)?;
    assert_eq!(r_ok.curve, ToneCurve::default());
    assert!(w_ok.is_empty(), "{w_ok:?}");

    let lua_ext = r#"s = { ProcessVersion = "15.4", ToneCurvePV2012 = { 0, 0, 128, 180, 255, 255 }, ExtendedToneCurvePV2012 = { 0, 0, 128, 180, 255, 255, 501, 320 } }"#;
    let (r_ext, w_ext) =
        crate::lr_develop::convert_develop(lua_ext, &Metadata::default(), &[], None)?;
    assert!(
        w_ext.iter().any(|w| w.contains("ExtendedToneCurvePV2012")),
        "{w_ext:?}"
    );
    assert_eq!(r_ext.curve.points.len(), 3);

    // An invalid optional ExtendedToneCurvePV2012 in a catalog Lua record warns
    // and keeps the rest of the edit rather than discarding the photo's edit.
    let lua_bad_ext = r#"s = { ProcessVersion = "15.4", Exposure2012 = 0.5, ToneCurvePV2012 = { 0, 0, 128, 180, 255, 255 }, ExtendedToneCurvePV2012 = { 0, 0, 128, 100, 128, 120, 255, 255 } }"#;
    let (r_bad_ext, w_bad_ext) =
        crate::lr_develop::convert_develop(lua_bad_ext, &Metadata::default(), &[], None)?;
    assert!((r_bad_ext.exposure - 0.5).abs() < 1e-6);
    assert_eq!(r_bad_ext.curve.points.len(), 3);
    assert!(
        w_bad_ext
            .iter()
            .any(|w| w.contains("ExtendedToneCurvePV2012")),
        "{w_bad_ext:?}"
    );

    // 5. Malformed extended curves (negative coordinates, or malformed Lua table trailing bytes) fail cleanly.
    let bad = seq("ExtendedToneCurvePV2012", &["-10, -10", "255, 255"]);
    assert!(parse_photo_settings(Path::new("bad.xmp"), &xml("", &bad)).is_err());
    assert!(
        crate::lr_develop::convert_develop(
            "s = { ExtendedToneCurvePV2012 = {}é }",
            &Metadata::default(),
            &[],
            None,
        )
        .is_err()
    );

    // 6. Preset group classification maps ExtendedToneCurve* to ToneCurve.
    assert_eq!(
        preset_write::group_of_key("ExtendedToneCurvePV2012"),
        Some(crate::model::settings_groups::SettingGroup::ToneCurve)
    );
    Ok(())
}

/// Real Lightroom PV2012+ sidecars sometimes carry leftover PV2003/2010 tone
/// keys beside the active 2012 sliders. Under an explicit `ProcessVersion >= 6.7`
/// those legacy keys are ignored; without `ProcessVersion` or under `< 6.7` they
/// are still refused strictly (#1617).
#[test]
fn legacy_tone_keys_are_ignored_on_explicit_process_version_2012_and_refused_otherwise()
-> Result<()> {
    let none = crate::lens::lensfun::installed::Handle::none();
    let pv2012 = xml(
        r#"c:ProcessVersion="15.4"
           c:Exposure2012="+1.32"
           c:Contrast2012="+6"
           c:Shadows2012="+42"
           c:Brightness="+50"
           c:Contrast="+25"
           c:Shadows="5"
           c:Exposure="0.00"
           c:Clarity="+10"
           c:FillLight="0"
           c:HighlightRecovery="0""#,
        "",
    );
    let r = parse_photo_settings(Path::new("pv154.xmp"), &pv2012)?.apply(
        &Recipe::default(),
        &Metadata::default(),
        &[],
        None,
        &none,
    )?;
    assert!((r.exposure - 1.32).abs() < 1e-6);
    assert!((r.contrast - 0.06).abs() < 1e-6);
    assert!((r.shadows - 0.42).abs() < 1e-6);

    for attrs in [
        r#"c:Brightness="+50" c:Contrast="+25" c:Shadows="5""#,
        r#"c:ProcessVersion="5.7" c:Brightness="+50" c:Contrast="+25" c:Shadows="5""#,
        r#"c:ProcessVersion="oops" c:Brightness="+50""#,
        r#"c:ProcessVersion="inf" c:Brightness="+50""#,
        r#"c:ProcessVersion="-inf" c:Brightness="+50""#,
        r#"c:ProcessVersion="NaN" c:Brightness="+50""#,
    ] {
        let err = parse_photo_settings(Path::new("old.xmp"), &xml(attrs, ""))?
            .apply(&Recipe::default(), &Metadata::default(), &[], None, &none)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Brightness"), "{attrs}: {err}");
    }
    Ok(())
}

/// Auto white balance is measured on the accepted crop, not the base frame:
/// when the crop leaves no usable pixels for Auto WB, lenient application skips
/// WB with a warning while keeping the crop and Auto Tone; conversely, when the
/// crop isolates usable pixels on a frame whose uncropped average would fail,
/// Auto WB succeeds on the crop.
#[test]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
fn lenient_sidecar_handles_auto_wb_depending_on_accepted_crop() -> Result<()> {
    struct CropSensitiveMeasures {
        fail_when_cropped: bool,
    }
    impl PhotoMeasures for CropSensitiveMeasures {
        fn auto_tone(&self, base: &Recipe) -> Result<Recipe> {
            let mut r = base.clone();
            r.exposure = 0.75;
            Ok(r)
        }
        fn auto_white_balance(&self, base: &Recipe) -> Result<Recipe> {
            let cropped = base.crop != [0., 0., 1., 1.];
            if cropped == self.fail_when_cropped {
                anyhow::bail!("No usable pixels for automatic white balance");
            }
            let mut r = base.clone();
            r.temperature = 6200.;
            r.tint = 8.;
            r.auto_white_balance = Some([6200., 8.]);
            Ok(r)
        }
        fn auto_gray_mix(&self, _: &Recipe, _: &Metadata) -> [f32; 8] {
            FakeMeasures::MIX
        }
    }

    let none = crate::lens::lensfun::installed::Handle::none();
    let m = Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        wb: [2., 1., 1.5],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let base = Recipe::default();
    let preset = parse_photo_settings(
        Path::new("crop-wb.xmp"),
        &xml(
            r#"c:ProcessVersion="15.4"
               c:HasCrop="True"
               c:CropLeft="0.2"
               c:CropTop="0.2"
               c:CropRight="0.8"
               c:CropBottom="0.8"
               c:WhiteBalance="Auto"
               c:AutoTone="True"
               c:Exposure2012="-999999""#,
            "",
        ),
    )?;

    // 1. Base frame succeeds, accepted crop fails Auto WB -> skip WB with warning,
    // keep the crop and still measure Auto Tone.
    let fail_crop = CropSensitiveMeasures {
        fail_when_cropped: true,
    };
    let out = crate::lr_develop::apply_settings_lenient(
        &preset,
        &base,
        &m,
        &[],
        Some(&fail_crop),
        &none,
    )?;
    assert!((out.recipe.crop[0] - 0.2).abs() < 1e-5);
    assert!((out.recipe.crop[2] - 0.8).abs() < 1e-5);
    assert_eq!(out.recipe.temperature, base.temperature);
    assert!((out.recipe.exposure - 0.75).abs() < 1e-5);
    assert!(
        out.skipped
            .iter()
            .any(|w| w.contains("No usable pixels for automatic white balance")),
        "{:?}",
        out.skipped
    );

    // 2. Uncropped frame fails Auto WB, accepted crop succeeds -> even on the
    // slow path (forced here by an unsupported Glow key), keep both crop and
    // Auto WB without a WB warning.
    let slow_ok_crop_preset = parse_photo_settings(
        Path::new("crop-wb-slow.xmp"),
        &xml(
            r#"c:ProcessVersion="15.4"
               c:HasCrop="True"
               c:CropLeft="0.2"
               c:CropTop="0.2"
               c:CropRight="0.8"
               c:CropBottom="0.8"
               c:WhiteBalance="Auto"
               c:AutoTone="True"
               c:Exposure2012="-999999"
               c:Glow="25""#,
            "",
        ),
    )?;
    let ok_crop = CropSensitiveMeasures {
        fail_when_cropped: false,
    };
    let out = crate::lr_develop::apply_settings_lenient(
        &slow_ok_crop_preset,
        &base,
        &m,
        &[],
        Some(&ok_crop),
        &none,
    )?;
    assert!((out.recipe.crop[0] - 0.2).abs() < 1e-5);
    assert_eq!(out.recipe.temperature, 6200.);
    assert!((out.recipe.exposure - 0.75).abs() < 1e-5);
    assert_eq!(out.skipped.len(), 1, "{:?}", out.skipped);
    assert!(out.skipped[0].contains("Glow"), "{:?}", out.skipped);

    // 3. Pre-2012 sidecar with pending Auto Tone and dormant Exposure2012="0"
    // must report `measures_photo() == true` so callers decode before applying.
    let legacy_auto = parse_photo_settings(
        Path::new("legacy-auto.xmp"),
        &xml(
            r#"c:ProcessVersion="5.7"
               c:AutoTone="True"
               c:Exposure="-999999"
               c:Exposure2012="0""#,
            "",
        ),
    )?;
    assert!(legacy_auto.measures_photo());
    // Resolved pre-2012 Auto Tone with finite Exposure does not need measuring.
    let legacy_resolved = parse_photo_settings(
        Path::new("legacy-resolved.xmp"),
        &xml(
            r#"c:ProcessVersion="5.7"
               c:AutoTone="True"
               c:Exposure="+1.25"
               c:Exposure2012="0""#,
            "",
        ),
    )?;
    assert!(!legacy_resolved.measures_photo());

    // 4. Resolved WhiteBalance="Auto" (carrying saved Temperature/Tint) must
    // be preserved when pending Auto Tone fails, even if Auto Tone would have
    // succeeded at the base white balance.
    struct ToneFailsAtSavedWb;
    impl PhotoMeasures for ToneFailsAtSavedWb {
        fn auto_tone(&self, base: &Recipe) -> Result<Recipe> {
            if (base.temperature - 6200.).abs() < 1. {
                anyhow::bail!("auto tone failed at saved WB");
            }
            let mut r = base.clone();
            r.exposure = 0.5;
            Ok(r)
        }
        fn auto_white_balance(&self, base: &Recipe) -> Result<Recipe> {
            Ok(base.clone())
        }
        fn auto_gray_mix(&self, _: &Recipe, _: &Metadata) -> [f32; 8] {
            FakeMeasures::MIX
        }
    }
    let resolved_wb_auto_tone = parse_photo_settings(
        Path::new("resolved-wb-auto-tone.xmp"),
        &xml(
            r#"c:ProcessVersion="15.4"
               c:WhiteBalance="Auto"
               c:Temperature="6200"
               c:Tint="8"
               c:AutoTone="True"
               c:Exposure2012="-999999""#,
            "",
        ),
    )?;
    let out = crate::lr_develop::apply_settings_lenient(
        &resolved_wb_auto_tone,
        &base,
        &m,
        &[],
        Some(&ToneFailsAtSavedWb),
        &none,
    )?;
    assert_eq!(out.recipe.temperature, 6200.);
    assert_eq!(out.recipe.tint, 8.);
    assert_eq!(out.recipe.exposure, base.exposure);
    assert!(
        out.skipped
            .iter()
            .any(|w| w.contains("auto tone failed at saved WB")),
        "{:?}",
        out.skipped
    );
    Ok(())
}

#[test]
fn mask_color_grading_imports_from_xmp_and_lightroom_lua() -> Result<()> {
    use crate::model::color_grading::ColorGrading;
    let m = Metadata {
        width: 6000,
        height: 4000,
        ..Default::default()
    };
    let none = crate::lens::lensfun::installed::Handle::none();

    // 1. Full 14-key XMP MaskGroupBasedCorrections + omitted Blending default + edge cases.
    let body = r#"<c:MaskGroupBasedCorrections><r:Seq>
        <r:li><r:Description c:What="Correction" c:CorrectionName="Grade" c:CorrectionAmount="1.5"
            c:LocalColorGradeShadowHue="210" c:LocalColorGradeShadowSat="40" c:LocalColorGradeShadowLum="-20"
            c:LocalColorGradeMidtoneHue="35" c:LocalColorGradeMidtoneSat="25" c:LocalColorGradeMidtoneLum="10"
            c:LocalColorGradeHighlightHue="50" c:LocalColorGradeHighlightSat="60" c:LocalColorGradeHighlightLum="15"
            c:LocalColorGradeGlobalHue="300" c:LocalColorGradeGlobalSat="10" c:LocalColorGradeGlobalLum="-5"
            c:LocalColorGradeBlending="75" c:LocalColorGradeBalance="-30">
          <c:CorrectionMasks><r:Seq>
            <r:li c:What="Mask/Gradient" c:ZeroX="0.5" c:ZeroY="0.8" c:FullX="0.5" c:FullY="0.2"/>
          </r:Seq></c:CorrectionMasks>
        </r:Description></r:li>
        <r:li><r:Description c:What="Correction" c:CorrectionName="Edges"
            c:LocalColorGradeShadowHue="-1e-9" c:LocalColorGradeShadowSat="150" c:LocalColorGradeShadowLum="-150"
            c:LocalColorGradeMidtoneHue="-0" c:LocalColorGradeMidtoneSat="-10" c:LocalColorGradeMidtoneLum="120"
            c:LocalColorGradeHighlightHue="360" c:LocalColorGradeHighlightSat="0" c:LocalColorGradeHighlightLum="-0"
            c:LocalColorGradeGlobalHue="-30" c:LocalColorGradeGlobalSat="50" c:LocalColorGradeGlobalLum="0"
            c:LocalColorGradeBalance="180">
          <c:CorrectionMasks><r:Seq>
            <r:li c:What="Mask/Gradient" c:ZeroX="0.2" c:ZeroY="0.5" c:FullX="0.8" c:FullY="0.5"/>
          </r:Seq></c:CorrectionMasks>
        </r:Description></r:li>
    </r:Seq></c:MaskGroupBasedCorrections>
    <c:GradientBasedCorrections><r:Seq>
        <r:li><r:Description c:What="Correction" c:LocalColorGradeShadowHue="180" c:LocalColorGradeShadowSat="30">
          <c:CorrectionMasks><r:Seq>
            <r:li c:What="Mask/Gradient" c:ZeroX="0.5" c:ZeroY="0.9" c:FullX="0.5" c:FullY="0.1"/>
          </r:Seq></c:CorrectionMasks>
        </r:Description></r:li>
    </r:Seq></c:GradientBasedCorrections>"#;
    let preset = parse(
        Path::new("mask-grade.xmp"),
        &xml(r#"c:Exposure2012="0""#, body),
    )?;
    let r = preset.apply(&Recipe::default(), &m, &[], None, &none)?;
    r.validate()?;
    assert_eq!(r.masks.len(), 3);

    let g0 = &r.masks[0];
    assert_eq!(g0.amount, 1.5);
    assert_eq!(
        g0.adjust.grading,
        ColorGrading {
            shadows: [210. / 360., 0.4, -0.2],
            midtones: [35. / 360., 0.25, 0.1],
            highlights: [50. / 360., 0.6, 0.15],
            global: [300. / 360., 0.1, -0.05],
            blending: 0.75,
            balance: -0.3,
        }
    );

    // Omitted LocalColorGradeBlending defaults to 0.5; edge hues, clamping and -0 normalize cleanly.
    let g1 = &r.masks[1].adjust.grading;
    assert!(g1.shadows[0].is_finite() && (0. ..=1.).contains(&g1.shadows[0]));
    assert_eq!(g1.shadows[1], 1.0);
    assert_eq!(g1.shadows[2], -1.0);
    assert!(g1.midtones[0] == 0. && g1.midtones[0].is_sign_positive());
    assert!(g1.midtones[1] == 0. && g1.midtones[1].is_sign_positive());
    assert_eq!(g1.midtones[2], 1.0);
    assert!(g1.highlights[0] == 0. && g1.highlights[0].is_sign_positive());
    assert!(g1.highlights[2] == 0. && g1.highlights[2].is_sign_positive());
    assert!((g1.global[0] - 330. / 360.).abs() < 1e-6);
    assert_eq!(g1.global[1], 0.5);
    assert_eq!(g1.blending, 0.5);
    assert_eq!(g1.balance, 1.0);

    // Legacy GradientBasedCorrections also parses LocalColorGrade* keys.
    assert_eq!(r.masks[2].adjust.grading.shadows, [0.5, 0.3, 0.]);
    assert_eq!(r.masks[2].adjust.grading.blending, 0.5);

    // 2. Lightroom catalog Lua table (`lr_develop::convert_develop`).
    let lua = r#"s = {
        ProcessVersion = "15.4",
        MaskGroupBasedCorrections = {
            {
                What = "Correction",
                CorrectionActive = true,
                CorrectionName = "Lua Grade",
                CorrectionAmount = 0.75,
                LocalColorGradeShadowHue = 220,
                LocalColorGradeShadowSat = 50,
                LocalColorGradeShadowLum = -10,
                LocalColorGradeHighlightHue = 45,
                LocalColorGradeHighlightSat = 30,
                LocalColorGradeBalance = -25,
                CorrectionMasks = {
                    {
                        What = "Mask/Gradient",
                        MaskActive = true,
                        MaskBlendMode = 0,
                        ZeroX = 0.5,
                        ZeroY = 0.8,
                        FullX = 0.5,
                        FullY = 0.2,
                    },
                },
            },
        },
    }"#;
    let (lua_recipe, warnings) = crate::lr_develop::convert_develop(lua, &m, &[], None)?;
    assert!(warnings.is_empty(), "{warnings:?}");
    lua_recipe.validate()?;
    assert_eq!(lua_recipe.masks.len(), 1);
    assert_eq!(lua_recipe.masks[0].name, "Lua Grade");
    assert_eq!(lua_recipe.masks[0].amount, 0.75);
    assert_eq!(
        lua_recipe.masks[0].adjust.grading,
        ColorGrading {
            shadows: [220. / 360., 0.5, -0.1],
            midtones: [0.; 3],
            highlights: [45. / 360., 0.3, 0.],
            global: [0.; 3],
            blending: 0.5,
            balance: -0.25,
        }
    );
    Ok(())
}

#[test]
fn local_mask_curves_parse_xml_lua_extended_and_reject_malformed() -> Result<()> {
    let m = Metadata {
        width: 6000,
        height: 4000,
        ..Default::default()
    };
    let none = crate::lens::lensfun::installed::Handle::none();

    // 1. XML with MainCurve, RedCurve, GreenCurve, BlueCurve, LocalCurveRefineSaturation,
    // and ExtendedRedCurve overriding RedCurve within 0..=255.
    let body = r#"<c:MaskGroupBasedCorrections><r:Seq>
      <r:li><r:Description c:What="Correction" c:CorrectionName="Curved" c:CorrectionAmount="1.5" c:LocalCurveRefineSaturation="50">
        <c:MainCurve><r:Seq><r:li>0, 0</r:li><r:li>64, 48</r:li><r:li>192, 210</r:li><r:li>255, 255</r:li></r:Seq></c:MainCurve>
        <c:RedCurve><r:Seq><r:li>0, 0</r:li><r:li>128, 100</r:li><r:li>255, 255</r:li></r:Seq></c:RedCurve>
        <c:ExtendedRedCurve><r:Seq><r:li>0, 0</r:li><r:li>128, 170</r:li><r:li>255, 255</r:li></r:Seq></c:ExtendedRedCurve>
        <c:GreenCurve><r:Seq><r:li>0, 0</r:li><r:li>128, 140</r:li><r:li>255, 255</r:li></r:Seq></c:GreenCurve>
        <c:BlueCurve><r:Seq><r:li>0, 0</r:li><r:li>255, 240</r:li></r:Seq></c:BlueCurve>
        <c:ExtendedBlueCurve><r:Seq><r:li>0, 0</r:li><r:li>255, 255</r:li><r:li>300, 300</r:li></r:Seq></c:ExtendedBlueCurve>
        <c:CorrectionMasks><r:Seq>
          <r:li c:What="Mask/Gradient" c:MaskBlendMode="0" c:ZeroX="0.5" c:ZeroY="1.0" c:FullX="0.5" c:FullY="0.0"/>
        </r:Seq></c:CorrectionMasks>
      </r:Description></r:li>
    </r:Seq></c:MaskGroupBasedCorrections>"#;
    let preset = parse(
        Path::new("mask-curves.xmp"),
        &xml(r#"c:Exposure2012="0""#, body),
    )?;
    let r = preset.apply(&Recipe::default(), &m, &[], None, &none)?;
    assert_eq!(r.masks.len(), 1);
    let c = &r.masks[0].curves;
    assert_eq!(c.refine_saturation, 0.5);
    assert_eq!(c.master.points.len(), 4);
    assert!((c.master.points[1][0] - 64. / 255.).abs() < 1e-6);
    assert!((c.master.points[1][1] - 48. / 255.).abs() < 1e-6);
    // ExtendedRedCurve overrode RedCurve (170 instead of 100).
    assert!((c.channels[0].points[1][1] - 170. / 255.).abs() < 1e-6);
    assert!((c.channels[1].points[1][1] - 140. / 255.).abs() < 1e-6);
    // Identity ExtendedBlueCurve with knot > 255 reduces to identity and overrides BlueCurve.
    assert!(c.channels[2].is_identity());

    // 2. RedCurve alone without MainCurve activates the mask; LocalCurveRefineSaturation > 100 (<= 200) is preserved.
    let red_only = r#"<c:MaskGroupBasedCorrections><r:Seq>
      <r:li><r:Description c:What="Correction" c:CorrectionName="RedOnly" c:LocalCurveRefineSaturation="150">
        <c:RedCurve><r:Seq><r:li>0, 0</r:li><r:li>128, 160</r:li><r:li>255, 255</r:li></r:Seq></c:RedCurve>
        <c:CorrectionMasks><r:Seq>
          <r:li c:What="Mask/Gradient" c:MaskBlendMode="0" c:ZeroX="0.5" c:ZeroY="1.0" c:FullX="0.5" c:FullY="0.0"/>
        </r:Seq></c:CorrectionMasks>
      </r:Description></r:li>
    </r:Seq></c:MaskGroupBasedCorrections>"#;
    let r2 = parse(
        Path::new("red-only.xmp"),
        &xml(r#"c:Exposure2012="0""#, red_only),
    )?
    .apply(&Recipe::default(), &m, &[], None, &none)?;
    assert!(r2.masks[0].curves.master.is_identity());
    assert!(!r2.masks[0].curves.channels[0].is_identity());
    assert_eq!(r2.masks[0].curves.refine_saturation, 1.5);
    assert!(r2.masks[0].is_active());

    // 3. Lightroom catalog Lua flat numeric arrays + LocalCurveRefineSaturation.
    let lua = r#"{
        MaskGroupBasedCorrections = {
            {
                CorrectionActive = true,
                CorrectionAmount = 1,
                CorrectionName = "LuaCurve",
                LocalCurveRefineSaturation = 25,
                MainCurve = { 0, 0, 128, 150, 255, 255 },
                RedCurve = { 0, 10, 255, 255 },
                CorrectionMasks = {
                    {
                        What = "Mask/Gradient",
                        MaskActive = true,
                        MaskBlendMode = 0,
                        FullX = 0.5, FullY = 0, ZeroX = 0.5, ZeroY = 1,
                    },
                },
            },
        },
    }"#;
    let node = super::local::Node::from_lua(lua)?;
    let mut local = std::collections::BTreeMap::new();
    local.insert(
        "MaskGroupBasedCorrections".into(),
        match node {
            super::local::Node::Record(mut map) => map.remove("MaskGroupBasedCorrections").unwrap(),
            _ => unreachable!(),
        },
    );
    let converted = super::local::convert(
        &local,
        crate::model::image_frame::ImageFrame::for_metadata(&m),
    );
    assert!(converted.skipped.is_empty(), "{:?}", converted.skipped);
    let masks = converted.masks.unwrap();
    assert_eq!(masks.len(), 1);
    assert_eq!(masks[0].curves.refine_saturation, 0.25);
    assert_eq!(masks[0].curves.master.points.len(), 3);
    assert!((masks[0].curves.master.points[1][1] - 150. / 255.).abs() < 1e-6);
    assert!((masks[0].curves.channels[0].points[0][1] - 10. / 255.).abs() < 1e-6);

    // 4. Non-identity ExtendedMainCurve beyond 255 and malformed/out-of-range inputs fail strictly.
    let bad_cases = [
        // Extended beyond 255 non-identity
        r#"<r:Description c:What="Correction" c:CorrectionName="ExtHdr">
            <c:ExtendedMainCurve><r:Seq><r:li>0, 0</r:li><r:li>128, 160</r:li><r:li>300, 320</r:li></r:Seq></c:ExtendedMainCurve>
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
        // LocalCurveRefineSaturation NaN / non-numeric / out-of-range
        r#"<r:Description c:What="Correction" c:CorrectionName="BadSat1" c:LocalCurveRefineSaturation="NaN">
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
        r#"<r:Description c:What="Correction" c:CorrectionName="BadSat2" c:LocalCurveRefineSaturation="abc">
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
        r#"<r:Description c:What="Correction" c:CorrectionName="BadSat3" c:LocalCurveRefineSaturation="201">
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
        r#"<r:Description c:What="Correction" c:CorrectionName="BadSat4" c:LocalCurveRefineSaturation="-1">
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
        // Malformed curve entries (non-numeric, out of range, odd count, too few points)
        r#"<r:Description c:What="Correction" c:CorrectionName="BadCurve1">
            <c:MainCurve><r:Seq><r:li>0, 0</r:li><r:li>bad, 128</r:li><r:li>255, 255</r:li></r:Seq></c:MainCurve>
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
        r#"<r:Description c:What="Correction" c:CorrectionName="BadCurve2">
            <c:MainCurve><r:Seq><r:li>0, 0</r:li><r:li>260, 255</r:li></r:Seq></c:MainCurve>
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
        r#"<r:Description c:What="Correction" c:CorrectionName="BadCurve3">
            <c:MainCurve><r:Seq><r:li>0, 0</r:li><r:li>128</r:li></r:Seq></c:MainCurve>
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
        r#"<r:Description c:What="Correction" c:CorrectionName="BadCurve4">
            <c:MainCurve><r:Seq><r:li>0, 0</r:li></r:Seq></c:MainCurve>
            <c:CorrectionMasks><r:Seq><r:li c:What="Mask/Gradient" c:ZeroX="0" c:ZeroY="1" c:FullX="0" c:FullY="0"/></r:Seq></c:CorrectionMasks>
        </r:Description>"#,
    ];
    for case in bad_cases {
        let body = format!(
            "<c:MaskGroupBasedCorrections><r:Seq><r:li>{case}</r:li></r:Seq></c:MaskGroupBasedCorrections>"
        );
        let preset = parse(Path::new("bad.xmp"), &xml(r#"c:Exposure2012="0""#, &body))?;
        assert!(
            preset
                .apply(&Recipe::default(), &m, &[], None, &none)
                .is_err(),
            "expected error for {case}"
        );
    }
    Ok(())
}
