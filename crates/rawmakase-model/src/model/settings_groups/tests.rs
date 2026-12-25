use super::*;
use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
use crate::model::retouch::{RetouchMode, RetouchOp, RetouchShape};
use crate::model::transform::UprightMode;
use crate::{model::effects::VignetteStyle, model::panels::PanelState};
use serde_json::Value;
use std::collections::BTreeMap;

fn from<'a>(recipe: &'a Recipe, metadata: &'a Metadata) -> Source<'a> {
    Source { recipe, metadata }
}

fn camera(make: &str, model: &str) -> Metadata {
    Metadata {
        make: make.into(),
        model: model.into(),
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[0.9, -0.3, -0.1], [-0.4, 1.2, 0.2], [-0.1, 0.2, 0.6]],
        ..Default::default()
    }
}

/// A recipe with every setting away from its default.
fn everything_changed() -> Recipe {
    let mut r = Recipe {
        lens_builtin: false,
        lens_file_correction: false,
        lens_profile: true,
        lens_profile_choice: crate::lens::choice::LensProfileChoice {
            setup: crate::lens::choice::LensProfileSetup::Custom,
            id: Some(crate::lens::choice::LensProfileRef::Adobe(
                crate::lens::choice::LensProfileId {
                    name: "Adobe (Test 35mm)".into(),
                    ..Default::default()
                },
            )),
        },
        lens_distortion: 0.5,
        lens_vignetting: 1.5,
        lens_manual_distortion: -0.2,
        lens_ca: true,
        preset_name: "Film".into(),
        sharpening_radius: 1.5,
        sharpening_detail: 0.6,
        sharpening_masking: 0.7,
        exposure: 0.7,
        camera_exposure: 0.3,
        temperature: 4000.,
        tint: 12.,
        incremental_temperature: 20.,
        incremental_tint: -10.,
        wb: [1.5, 1., 0.8],
        auto_white_balance: Some([4000., 12.]),
        contrast: 0.1,
        highlights: -0.2,
        shadows: 0.3,
        whites: 0.15,
        blacks: -0.25,
        black_point: 0.05,
        white_point: 0.95,
        midtone: 1.2,
        saturation: 0.1,
        vibrance: 0.2,
        hsl: [[0.1, 0.2, 0.3]; 8],
        point_colors: vec![crate::model::point_color::PointColor {
            shift: [0.2, 0.3, -0.1],
            ..crate::model::point_color::PointColor::sampled([1., 0.5, 0.3])
        }],
        grading: [[0.5, 0.2, 0.1]; 3],
        noise_luma: 0.3,
        noise_chroma: 0.4,
        ai_denoise: crate::model::ai_denoise::AiDenoise {
            enabled: false,
            amount: 0.7,
        },
        ai_upscale: crate::model::ai_upscale::AiUpscale { enabled: true },
        // HDR off, with values kept for when it is switched back on.
        hdr: crate::model::hdr::HdrSettings {
            enabled: false,
            limit: 3.5,
            sdr: crate::model::hdr::SdrRendition {
                brightness: 0.2,
                blend: -0.3,
                ..Default::default()
            },
        },
        sharpening: 0.5,
        crop: [0.1, 0.1, 0.9, 0.9],
        straighten: 2.,
        straighten_auto: Some(crate::model::transform::AutoStraighten::Measured(2.)),
        constrain_crop: true,
        rotation: 1,
        flip_x: true,
        flip_y: true,
        ..Default::default()
    };
    r.profile = crate::camera_profiles::open::color(&camera("Fujifilm", "X100F")).map(Arc::new);
    r.curve.points = vec![[0., 0.1], [1., 1.]];
    r.transform.vertical = 0.2;
    r.upright.mode = UprightMode::Level;
    r.retouch.push(RetouchOp {
        mode: RetouchMode::Heal,
        shape: RetouchShape::Spot {
            center: [0.5, 0.5],
            radius: 0.01,
        },
        feather: 0.5,
        opacity: 1.,
        offset: [0.02, 0.],
        patch: None,
    });
    r.red_eye.push(crate::model::red_eye::RedEyeOp {
        kind: Default::default(),
        center: [0.4, 0.4],
        radius: [0.01; 2],
        correlation: 0.,
        pupil_size: 0.5,
        darken: 0.5,
    });
    r.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Brush {
            strokes: Vec::new(),
        })],
        ..Default::default()
    });
    r.panels.set(Panel::Detail, PanelState::Off);
    r.curve_saturation = 0.4;
    r.profile_amount = 0.6;
    r.negative = Some(crate::model::negative::NegativeConversion {
        base: [0.9, 0.55, 0.3],
        dmin: [0.1, 0.12, 0.15],
        dmax: [1.2, 1.3, 1.4],
        ..crate::model::negative::NegativeConversion::new(crate::model::negative::FilmType::Colour)
    });
    r.infrared_dust = crate::model::infrared_dust::InfraredDust::new(true, 70.);
    r.filters.push(crate::model::filters::FilterInstance {
        instance_id: "f-test".into(),
        extension_id: "dev.jane.optics".into(),
        filter_id: "film-grain".into(),
        enabled: true,
        stage: crate::model::filters::FilterStage::Finish,
        params_version: 1,
        seed: 7,
        params: BTreeMap::from([("amount".into(), Value::from(25.0))]),
    });
    r.film_dust = crate::model::film_dust::FilmDust {
        enabled: true,
        sensitivity: 60.,
        ..Default::default()
    };
    r.unknown
        .insert("from_a_newer_release".into(), Value::Bool(true));
    let e = &mut r.effects;
    e.channels[0].points = vec![[0., 0.2], [1., 1.]];
    e.parametric = [0.1; 4];
    e.splits = [0.2, 0.5, 0.8];
    e.calibration = [[0.1, 0.2]; 3];
    e.shadow_tint = 0.1;
    e.monochrome = true;
    e.gray_mix = [0.1; 8];
    e.balance = 0.2;
    e.blending = 0.6;
    e.global_grade = [0.2, 0.3, 0.1];
    e.clarity = 0.2;
    e.texture = 0.3;
    e.dehaze = 0.1;
    e.grain = 0.2;
    e.grain_size = 0.4;
    e.grain_roughness = 0.6;
    e.grain_seed = 7;
    e.vignette = -0.3;
    e.vignette_midpoint = 0.4;
    e.vignette_roundness = 0.2;
    e.vignette_feather = 0.7;
    e.vignette_highlights = 0.3;
    e.vignette_style = VignetteStyle::PaintOverlay;
    e.lens_vignette = 0.2;
    e.lens_vignette_midpoint = 0.4;
    e.defringe = [0.5, 0.5];
    e.defringe_ranges = [[0.2, 0.8], [0.3, 0.7]];
    e.luma_detail = 0.6;
    e.luma_contrast = 0.2;
    e.chroma_detail = 0.6;
    e.chroma_smoothness = 0.4;
    r
}

/// Each setting's JSON, `effects.*` flattened, so recipes can be compared setting by
/// setting.
fn settings(r: &Recipe) -> BTreeMap<String, Value> {
    let Value::Object(all) = serde_json::to_value(r).unwrap() else {
        unreachable!()
    };
    let mut out = BTreeMap::new();
    for (key, value) in all {
        match (key.as_str(), value) {
            ("effects", Value::Object(effects)) => {
                for (k, v) in effects {
                    out.insert(format!("effects.{k}"), v);
                }
            }
            ("from_a_newer_release", v) => {
                out.insert("unknown".into(), v);
            }
            (_, v) => {
                out.insert(key, v);
            }
        }
    }
    out
}
fn changed(a: &Recipe, b: &Recipe) -> BTreeSet<String> {
    let (a, b) = (settings(a), settings(b));
    a.keys()
        .chain(b.keys())
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

#[test]
fn every_setting_is_classified_and_the_source_changes_all_of_them() {
    let source = everything_changed();
    let listed: BTreeSet<String> = every_setting(&source)
        .into_iter()
        .map(|(k, _)| k.to_string())
        .collect();
    // Upright corrections are omitted when empty, so compare against the source.
    assert_eq!(changed(&Recipe::default(), &source), listed);
}

#[test]
fn each_group_transfers_exactly_its_settings() {
    let source = everything_changed();
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let kinds = every_setting(&source);
    for group in SettingGroup::ALL {
        let mut selection = GroupSelection::none();
        selection.set(group, GroupInclusion::Included);
        let to = Recipe::default();
        let moved = changed(
            &to,
            &transfer(
                from(&source, &m),
                &to,
                &selection,
                target,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .recipe,
        );
        let mut expected: BTreeSet<String> = kinds
            .iter()
            .filter(|(_, kind)| *kind == Kind::Group(group))
            .map(|(k, _)| k.to_string())
            .collect();
        // What is worked out for the target follows its group.
        match group {
            SettingGroup::WhiteBalance => {
                expected.insert("wb".into());
            }
            // A new profile keeps the photo's white balance gains and shows them as
            // its Temperature and Tint, as choosing one in the Profile menu does.
            SettingGroup::TreatmentAndProfile => {
                expected.extend(["camera_exposure", "temperature", "tint", "wb"].map(String::from));
            }
            // The source's angle is Auto's: it is measured on the target, which keeps
            // its own until then.
            SettingGroup::Crop => {
                expected.remove("straighten");
            }
            // The whole of Upright, its mode with it.
            SettingGroup::UprightTransforms => {
                expected.insert("upright".into());
            }
            // The source has Detail switched off.
            SettingGroup::Sharpening
            | SettingGroup::LuminanceNoiseReduction
            | SettingGroup::ColorNoiseReduction
            | SettingGroup::AiDenoise
            | SettingGroup::AiUpscale => {
                expected.insert("panels".into());
            }
            _ => {}
        }
        if group == SettingGroup::ProcessVersion {
            // One engine renders every edit: only the target's own baseline comes back.
            assert!(
                moved.is_subset(&BTreeSet::from(["camera_exposure".to_string()])),
                "{group:?}: {moved:?}"
            );
            continue;
        }
        if group == SettingGroup::TreatmentAndProfile {
            // Only what the profile maps differently moves with it.
            assert!(moved.is_subset(&expected), "{group:?}: {moved:?}");
            assert!(moved.contains("profile") && moved.contains("effects.monochrome"));
            continue;
        }
        assert_eq!(moved, expected, "{group:?}");
    }
}

#[test]
fn nothing_selected_changes_nothing_and_the_photos_own_settings_never_move() {
    let source = everything_changed();
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let to = Recipe::default();
    assert_eq!(
        transfer(
            from(&source, &m),
            &to,
            &GroupSelection::none(),
            target,
            &crate::lens::lensfun::installed::Handle::none()
        )
        .recipe,
        to
    );
    let all = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::all(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    for key in [
        "rotation",
        "flip_x",
        "flip_y",
        "preset_name",
        // Red eye corrections belong to their photo; Lightroom never copies them.
        "red_eye",
    ] {
        assert!(!changed(&to, &all).contains(key), "{key}");
    }
    assert!(all.unknown.is_empty());
    // Paste's default leaves spots and masks where they were made.
    let pasted = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::default(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    assert!(pasted.retouch.is_empty() && pasted.masks.is_empty());
    assert_eq!(pasted.exposure, source.exposure);
}

#[test]
fn profile_and_white_balance_are_resolved_for_the_target_camera() {
    use crate::camera_profiles::open;
    let fuji = camera("Fujifilm", "X100F");
    let m = fuji.clone();
    let sony = camera("Sony", "ILCE-7M2");
    let source = Recipe {
        profile: open::color(&fuji).map(Arc::new),
        profile_amount: 0.5,
        temperature: 4200.,
        tint: 8.,
        ..Default::default()
    };
    let sony_profiles: Vec<_> = open::color(&sony).map(Arc::new).into_iter().collect();
    let to = Recipe {
        profile_amount: 1.2,
        ..Default::default()
    };
    let out = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::default(),
        Target {
            metadata: &sony,
            profiles: &sony_profiles,
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    let profile = out.recipe.profile.as_ref().unwrap();
    assert_eq!(profile.name, open::COLOR);
    assert!(profile.ensure_camera(&sony).is_ok());
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    // The same Temperature and Tint, with this camera's gains.
    assert_eq!((out.recipe.temperature, out.recipe.tint), (4200., 8.));
    let mut expected = out.recipe.clone();
    expected.update_wb(&sony);
    assert_eq!(out.recipe.wb, expected.wb);
    // Without that profile for the target, it keeps its own and says so.
    let out = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::default(),
        Target {
            metadata: &sony,
            profiles: &[],
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    // Its own profile keeps its own Amount.
    assert_eq!(
        (&out.recipe.profile, out.recipe.profile_amount),
        (&to.profile, 1.2)
    );
    assert!(
        out.notes.iter().any(|n| n.contains(open::COLOR)),
        "{:?}",
        out.notes
    );
}

#[test]
fn rendered_target_keeps_embedded_profile_when_syncing_from_none_profile() {
    let rendered = Metadata {
        source: crate::camera_data::Source::Rendered,
        ..Default::default()
    };
    let source = Recipe {
        profile: None,
        profile_amount: 0.5,
        exposure: 0.5,
        ..Default::default()
    };
    let mut to = Recipe::for_new_rendered(&rendered);
    to.profile_amount = 1.2;
    assert!(
        to.profile.is_some(),
        "for_new_rendered must seed an embedded profile"
    );
    let out = transfer(
        from(&source, &rendered),
        &to,
        &GroupSelection::default(),
        Target {
            metadata: &rendered,
            profiles: &[],
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.profile, to.profile);
    assert_eq!(out.recipe.profile_amount, 1.2);
    assert_eq!(out.recipe.exposure, 0.5);
    assert!(out.notes.is_empty(), "{:?}", out.notes);
}

#[test]
fn upright_moves_its_mode_and_guided_needs_this_photos_guides() {
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let mut source = Recipe::default();
    source.upright.mode = UprightMode::Guided;
    let out = transfer(
        from(&source, &m),
        &Recipe::default(),
        &GroupSelection::default(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.upright.mode, UprightMode::Off);
    assert!(!out.notes.is_empty());
    // The target's own analysis stays.
    source.upright.mode = UprightMode::Level;
    let mut to = Recipe::default();
    to.upright.corrections = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 4];
    let out = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::default(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.upright.mode, UprightMode::Level);
    assert_eq!(out.recipe.upright.corrections, to.upright.corrections);
}

/// Lightroom copies the angle the Crop panel's Auto measured; here each photo is
/// measured instead, keeping its own angle until it is. An angle changed since Auto
/// is copied as it is.
#[test]
fn an_auto_straighten_is_measured_again_on_each_photo() {
    use crate::model::transform::AutoStraighten;
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let mut crop = GroupSelection::none();
    crop.set(SettingGroup::Crop, GroupInclusion::Included);
    let mut source = Recipe::default();
    source.set_auto_straighten(Some(2.5));
    assert_eq!(source.straighten, 2.5);
    let to = Recipe {
        straighten: -1.,
        ..Default::default()
    };
    let out = transfer(
        from(&source, &m),
        &to,
        &crop,
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    assert_eq!(out.straighten, -1.);
    assert_eq!(out.straighten_auto, Some(AutoStraighten::Pending(-1.)));
    assert!(out.straighten_pending());
    // Paste's default groups include the Crop.
    let pasted = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::default(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    assert!(pasted.straighten_pending());
    // A photo pasted to and not yet measured passes it on.
    let again = transfer(
        from(&out, &m),
        &Recipe::default(),
        &crop,
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    assert_eq!(again.straighten_auto, Some(AutoStraighten::Pending(0.)));
    // Without the Crop, nothing moves.
    let out = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::none(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    assert_eq!(out, to);
    // Moved since Auto: an angle like any other, copied as Lightroom does.
    source.straighten = 3.;
    assert_eq!(source.auto_straighten(), None);
    let out = transfer(
        from(&source, &m),
        &to,
        &crop,
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    assert_eq!((out.straighten, out.straighten_auto), (3., None));
    // A waiting photo's angle changed by hand is no longer waiting.
    let mut moved = again;
    moved.straighten = 4.;
    assert!(!moved.straighten_pending());
}

#[test]
fn transform_keeps_what_it_shows_on_photos_turned_differently() {
    let m = camera("Fujifilm", "X100F");
    let mut source = Recipe {
        rotation: 1,
        ..Default::default()
    };
    let turned = |r: &Recipe| {
        crate::model::transform::display_axes(
            (crate::model::image_frame::ImageFrame::for_metadata(&m).turns + r.rotation) % 4,
            r.flip_x,
            r.flip_y,
        )
    };
    // Vertical +50 as shown on the turned photo.
    let mut shown = source.transform.displayed(turned(&source));
    shown.vertical = 0.5;
    source.transform = shown.recorded(turned(&source));
    let mut selection = GroupSelection::none();
    selection.set(SettingGroup::TransformAdjustments, GroupInclusion::Included);
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let out = transfer(
        from(&source, &m),
        &Recipe::default(),
        &selection,
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    let pasted = out.transform.displayed(turned(&out));
    assert_eq!((pasted.vertical, pasted.horizontal), (0.5, 0.));
}

#[test]
fn unselected_groups_and_unchanged_lenses_leave_upright_alone() {
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let mut to = Recipe::default();
    to.upright.mode = UprightMode::Guided;
    let out = transfer(
        from(&Recipe::default(), &m),
        &to,
        &GroupSelection::none(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe, to);
    // New lens corrections call for a new analysis.
    let mut to = Recipe::default();
    to.upright.mode = UprightMode::Level;
    to.upright.corrections = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 4];
    to.upright.lightroom = [("UprightVersion".into(), "151388160".into())].into();
    let mut source = Recipe {
        lens_profile: true,
        ..Default::default()
    };
    source.upright.mode = UprightMode::Level;
    let out = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::default(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.upright.mode, UprightMode::Level);
    assert!(out.recipe.upright.corrections.is_empty());
    // Lightroom's analysis details went with its corrections.
    assert!(out.recipe.upright.lightroom.is_empty());
}

#[test]
fn a_profile_resolves_to_the_targets_own_file_of_that_name() {
    use crate::camera_profiles::open;
    let m = camera("Fujifilm", "X100F");
    let source = Recipe {
        profile: open::color(&m).map(Arc::new),
        ..Default::default()
    };
    // The target's own profile of the same name (as a DNG's embedded one would be).
    let own = Arc::new(open::color(&m).unwrap());
    let profiles = [own.clone()];
    let out = transfer(
        from(&source, &m),
        &Recipe::default(),
        &GroupSelection::default(),
        Target {
            metadata: &m,
            profiles: &profiles,
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert!(Arc::ptr_eq(out.recipe.profile.as_ref().unwrap(), &own));
}

#[test]
fn a_lens_panel_switched_off_or_another_process_version_needs_a_new_analysis() {
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    // With profile corrections on, so switching the panel off changes the rendering
    // (a camera's built-in correction stays either way).
    let mut to = Recipe {
        lens_profile: true,
        ..Default::default()
    };
    to.upright.mode = UprightMode::Level;
    to.upright.corrections = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 4];
    let mut source = to.clone();
    source.upright.corrections.clear();
    source.panels.set(Panel::LensCorrections, PanelState::Off);
    let out = transfer(
        from(&source, &m),
        &to,
        &GroupSelection::default(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert!(out.recipe.upright.corrections.is_empty());
}

/// Guides belong to the photo they were drawn on: Upright Mode leaves them behind, a
/// target keeps its own (solving them again after new lens corrections), and only
/// Upright Transforms copies a solved correction, guides and all.
#[test]
fn guides_stay_with_their_photo_unless_upright_transforms_copies_the_correction() {
    use crate::model::transform::UprightGuide;
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let guides = vec![
        UprightGuide {
            a: [0.3, 0.1],
            b: [0.32, 0.9],
        },
        UprightGuide {
            a: [0.7, 0.1],
            b: [0.68, 0.9],
        },
    ];
    let mut solved = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 6];
    solved[5][7] = 0.1;
    let mut source = Recipe::default();
    source.upright.mode = UprightMode::Guided;
    source.upright.guides = guides.clone();
    source.upright.corrections = solved.clone();
    // Upright Mode alone: the guides don't move, so another photo's Guided is left Off.
    let out = transfer(
        from(&source, &m),
        &Recipe::default(),
        &GroupSelection::default(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.upright.mode, UprightMode::Off);
    assert!(out.recipe.upright.guides.is_empty());
    // A photo with guides of its own keeps them, and solves them again once its new
    // lens corrections are analysed.
    let to = Recipe {
        upright: source.upright.clone(),
        ..Default::default()
    };
    let lens = Recipe {
        lens_profile: true,
        ..source.clone()
    };
    let out = transfer(
        from(&lens, &m),
        &to,
        &GroupSelection::default(),
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.upright.mode, UprightMode::Guided);
    assert_eq!(out.recipe.upright.guides, guides);
    assert!(out.recipe.upright.corrections.is_empty());
    assert!(out.recipe.upright.needs_analysis());
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    // Upright Transforms: the correction exactly as solved on the source.
    let mut exact = GroupSelection::none();
    exact.set(SettingGroup::UprightTransforms, GroupInclusion::Included);
    for lens_profile in [false, true] {
        let to = Recipe {
            lens_profile,
            ..Default::default()
        };
        let out = transfer(
            from(&source, &m),
            &to,
            &exact,
            target,
            &crate::lens::lensfun::installed::Handle::none(),
        );
        assert_eq!(out.recipe.upright, source.upright, "{lens_profile}");
    }
    // Paste leaves it out unless asked, as Lightroom does.
    assert!(!GroupSelection::default().contains(SettingGroup::UprightTransforms));
}
#[test]
fn a_black_and_white_profile_carries_its_treatment_to_another_camera() {
    use crate::camera_profiles::open;
    let fuji = camera("Fujifilm", "X100F");
    let sony = camera("Sony", "ILCE-7M2");
    let mut mono = open::color(&fuji).unwrap();
    mono.enhanced.as_mut().unwrap().monochrome = true;
    let source = Recipe {
        profile: Some(Arc::new(mono)),
        ..Default::default()
    };
    assert!(!source.effects.monochrome);
    assert_eq!(
        source.treatment(),
        crate::model::recipe::Treatment::BlackWhite
    );
    // The target camera has no such profile and keeps its own color one.
    let out = transfer(
        from(&source, &fuji),
        &Recipe::default(),
        &GroupSelection::default(),
        Target {
            metadata: &sony,
            profiles: &[],
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(
        out.recipe.treatment(),
        crate::model::recipe::Treatment::BlackWhite
    );
}

#[test]
fn a_lens_profile_the_target_cannot_use_is_reported() {
    use crate::lens::choice::{LensProfileSetup, tests};
    let m = tests::photo();
    let mut source = Recipe {
        lens_profile: true,
        ..Default::default()
    };
    let other = &m
        .lens_profiles
        .all()
        .iter()
        .find(|c| c.profile.filename == tests::OTHER)
        .unwrap()
        .profile;
    source.lens_profile_choice.choose(other);
    let target = |m| Target {
        metadata: m,
        profiles: &[],
    };
    let out = transfer(
        from(&source, &m),
        &Recipe::default(),
        &GroupSelection::default(),
        target(&m),
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    // A photo without that profile keeps the choice and says so.
    let mut bare = m.clone();
    bare.lens_profiles = Default::default();
    let out = transfer(
        from(&source, &m),
        &Recipe::default(),
        &GroupSelection::default(),
        target(&bare),
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(
        out.recipe.lens_profile_choice.setup,
        LensProfileSetup::Custom
    );
    assert!(
        out.notes
            .iter()
            .any(|n| n.contains("Adobe (Lensco 50mm F1.4)")),
        "{:?}",
        out.notes
    );
    // So is the camera's own profile on a photo whose RAW has none.
    let mut embedded = source.clone();
    embedded.lens_profile_choice.id = Some(crate::lens::choice::LensProfileRef::Adobe(
        crate::lens::choice::LensProfileId {
            name: "Camera Settings".into(),
            embedded: true,
            ..Default::default()
        },
    ));
    let out = transfer(
        from(&embedded, &m),
        &Recipe::default(),
        &GroupSelection::default(),
        target(&m),
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert!(
        out.notes.iter().any(|n| n.contains("Camera Settings")),
        "{:?}",
        out.notes
    );
}

const SEPARATE: &str = "White balance and profile apply to RAW and rendered files separately";

fn jpeg() -> Metadata {
    Metadata {
        source: crate::camera_data::Source::Rendered,
        ..Default::default()
    }
}

#[test]
fn syncing_from_a_raw_to_a_jpeg_keeps_the_jpegs_white_balance_and_profile() {
    use crate::camera_profiles::open;
    let raw = camera("Sony", "ILCE-7M2");
    let jpeg = jpeg();
    let mut source = Recipe {
        profile: open::color(&raw).map(Arc::new),
        profile_amount: 0.5,
        temperature: 4200.,
        tint: 8.,
        exposure: 0.5,
        ..Default::default()
    };
    source.update_wb(&raw);
    let mut to = Recipe::for_rendered(&jpeg);
    to.incremental_temperature = 30.;
    to.update_wb(&jpeg);
    let profiles = crate::camera_profiles::ProfileLibrary::none()
        .installed(&jpeg)
        .0;
    let out = transfer(
        from(&source, &raw),
        &to,
        &GroupSelection::default(),
        Target {
            metadata: &jpeg,
            profiles: &profiles,
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    let r = &out.recipe;
    assert_eq!(r.exposure, 0.5);
    assert!(r.profile.as_ref().is_some_and(|p| p.is_embedded()));
    assert_eq!(
        (
            r.profile_amount,
            r.temperature,
            r.tint,
            r.incremental_temperature,
            r.incremental_tint,
            r.wb
        ),
        (to.profile_amount, to.temperature, to.tint, 30., 0., to.wb)
    );
    assert_eq!(r.camera_exposure, 0.);
    assert_eq!(out.notes, vec![SEPARATE.to_string()]);
}

/// AI Denoise runs on a RAW's mosaic: syncing it onto a JPEG keeps the JPEG's own
/// setting (off) and says so; between RAWs it transfers.
#[test]
fn ai_denoise_is_not_synced_onto_a_rendered_file() {
    let raw = camera("Sony", "ILCE-7M2");
    let jpeg = jpeg();
    let source = Recipe {
        ai_denoise: crate::model::ai_denoise::AiDenoise {
            enabled: true,
            amount: 0.8,
        },
        exposure: 0.5,
        ..Default::default()
    };
    let to = Recipe::for_rendered(&jpeg);
    let mut selection = GroupSelection::none();
    selection.set(SettingGroup::AiDenoise, GroupInclusion::Included);
    selection.set(SettingGroup::Exposure, GroupInclusion::Included);
    let out = transfer(
        from(&source, &raw),
        &to,
        &selection,
        Target {
            metadata: &jpeg,
            profiles: &[],
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.ai_denoise, to.ai_denoise);
    assert_eq!(out.recipe.exposure, 0.5);
    assert_eq!(
        out.notes,
        vec!["AI Denoise applies to RAW files only".to_string()]
    );
    // Skipped whole: a source with Detail off does not switch the JPEG's Detail off.
    let mut detail_off = source.clone();
    detail_off.panels.set(
        crate::model::panels::Panel::Detail,
        crate::model::panels::PanelState::Off,
    );
    let mut ai_only = GroupSelection::none();
    ai_only.set(SettingGroup::AiDenoise, GroupInclusion::Included);
    let out = transfer(
        from(&detail_off, &raw),
        &to,
        &ai_only,
        Target {
            metadata: &jpeg,
            profiles: &[],
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe, to);
    let other = camera("Canon", "EOS R10");
    let out = transfer(
        from(&source, &raw),
        &Recipe::default(),
        &selection,
        Target {
            metadata: &other,
            profiles: &[],
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.ai_denoise, source.ai_denoise);
    assert!(out.notes.is_empty());
}

#[test]
fn ai_upscale_and_ai_denoise_resolve_conflicts_on_transfer() {
    let raw = camera("Sony", "ILCE-7M2");
    let jpeg = jpeg();
    let lensfun = crate::lens::lensfun::installed::Handle::none();

    // Syncing AI Upscale onto a RAW with AI Denoise turns AI Denoise off (restoring
    // Color NR defaults) and keeps the resulting recipe valid.
    let mut src_upscale = Recipe::default();
    src_upscale.switch_ai_upscale(true);
    let mut dst_denoise = Recipe::default();
    dst_denoise.switch_ai_denoise(true);
    let mut upscale_only = GroupSelection::none();
    upscale_only.set(SettingGroup::AiUpscale, GroupInclusion::Included);
    let out = transfer(
        from(&src_upscale, &raw),
        &dst_denoise,
        &upscale_only,
        Target {
            metadata: &raw,
            profiles: &[],
        },
        &lensfun,
    );
    assert!(out.recipe.ai_upscale.enabled && !out.recipe.ai_denoise.enabled);
    assert_eq!(out.recipe.noise_chroma, 0.25);
    assert!(out.recipe.validate().is_ok());

    // Symmetrically, syncing AI Denoise onto a RAW with AI Upscale clears AI Upscale.
    let mut denoise_only = GroupSelection::none();
    denoise_only.set(SettingGroup::AiDenoise, GroupInclusion::Included);
    let out = transfer(
        from(&dst_denoise, &raw),
        &src_upscale,
        &denoise_only,
        Target {
            metadata: &raw,
            profiles: &[],
        },
        &lensfun,
    );
    assert!(out.recipe.ai_denoise.enabled && !out.recipe.ai_upscale.enabled);
    assert!(out.recipe.validate().is_ok());

    // AI Upscale also transfers onto rendered files (JPEG/TIFF).
    let out = transfer(
        from(&src_upscale, &raw),
        &Recipe::for_rendered(&jpeg),
        &upscale_only,
        Target {
            metadata: &jpeg,
            profiles: &[],
        },
        &lensfun,
    );
    assert!(out.recipe.ai_upscale.enabled);
    assert!(out.notes.is_empty());
    assert!(out.recipe.validate().is_ok());
}

#[test]
fn syncing_from_a_jpeg_to_a_raw_keeps_the_raws_white_balance_and_profile() {
    use crate::camera_profiles::open;
    let raw = camera("Sony", "ILCE-7M2");
    let jpeg = jpeg();
    let mut source = Recipe::for_rendered(&jpeg);
    source.incremental_temperature = 30.;
    source.incremental_tint = -10.;
    source.exposure = 0.5;
    source.update_wb(&jpeg);
    let profiles: Vec<_> = open::color(&raw).map(Arc::new).into_iter().collect();
    let mut to = Recipe {
        profile: profiles.first().cloned(),
        temperature: 5000.,
        tint: 4.,
        ..Default::default()
    };
    to.update_wb(&raw);
    let out = transfer(
        from(&source, &jpeg),
        &to,
        &GroupSelection::default(),
        Target {
            metadata: &raw,
            profiles: &profiles,
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    let r = &out.recipe;
    assert_eq!(r.exposure, 0.5);
    assert_eq!(r.profile, to.profile);
    assert_eq!(
        (
            r.temperature,
            r.tint,
            r.incremental_temperature,
            r.incremental_tint,
            r.wb
        ),
        (5000., 4., 0., 0., to.wb)
    );
    assert_eq!(out.notes, vec![SEPARATE.to_string()]);
    // Without white balance or profile in the selection, nothing is said.
    let mut exposure = GroupSelection::default();
    for group in SettingGroup::ALL {
        if group != SettingGroup::Exposure {
            exposure.set(group, GroupInclusion::Excluded);
        }
    }
    let out = transfer(
        from(&source, &jpeg),
        &to,
        &exposure,
        Target {
            metadata: &raw,
            profiles: &profiles,
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.exposure, 0.5);
    assert!(out.notes.is_empty(), "{:?}", out.notes);
}

/// A fitted camera look belongs to the photo it was fitted to: Sync copies the
/// source's, never a same-named fit of the target, and not to another camera.
#[test]
fn a_fitted_look_moves_as_the_sources_own() {
    use crate::camera_profiles::fitted;
    let m = camera("Fujifilm", "X100F");
    let fit = |shift: f32| {
        let mut look = fitted::FittedLook::identity();
        look.table[9][0] = shift;
        Arc::new(fitted::with_look(&fitted::standard_base(&m).unwrap(), &look).unwrap())
    };
    let (source_fit, target_fit) = (fit(5.), fit(-5.));
    let source = Recipe {
        profile: Some(source_fit.clone()),
        ..Default::default()
    };
    let profiles = [target_fit];
    let out = transfer(
        from(&source, &m),
        &Recipe::default(),
        &GroupSelection::default(),
        Target {
            metadata: &m,
            profiles: &profiles,
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.profile.as_deref(), Some(&*source_fit));
    // Another camera keeps its own profile, with a note.
    let other = camera("Fujifilm", "X-T5");
    let kept = Recipe::default();
    let out = transfer(
        from(&source, &m),
        &kept,
        &GroupSelection::default(),
        Target {
            metadata: &other,
            profiles: &profiles,
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.profile, kept.profile);
    assert!(!out.notes.is_empty());
}

/// An AI Remove spot's patch was made from its own photo: Copy and Sync with
/// Spot Removal never take one to another photo, and the target keeps its own.
#[test]
fn spot_removal_leaves_ai_remove_spots_on_their_photo() {
    use crate::model::retouch::RetouchPatch;
    let generated = |id: char| RetouchOp {
        mode: RetouchMode::Generate,
        shape: RetouchShape::Spot {
            center: [0.5, 0.5],
            radius: 0.02,
        },
        feather: 0.5,
        opacity: 1.,
        offset: [0.; 2],
        patch: Some(RetouchPatch {
            id: format!("sha256:{}", id.to_string().repeat(64)),
            width: 4,
            height: 4,
            rect: [0.4, 0.4, 0.6, 0.6],
            generator: "dev.pch.ai-remove/remove".into(),
            model: "m".into(),
            ai_denoise: false,
            summary: None,
        }),
    };
    let mut source = everything_changed();
    let heal = source.retouch[0].clone();
    source.retouch.push(generated('a'));
    let mut to = Recipe::default();
    to.retouch.push(generated('b'));
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let mut spots = GroupSelection::none();
    spots.set(SettingGroup::SpotRemoval, GroupInclusion::Included);
    let copied = transfer(
        from(&source, &m),
        &to,
        &spots,
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    assert_eq!(copied.retouch, [heal, generated('b')]);
}

#[test]
fn changed_names_the_chosen_groups_an_edit_changed() {
    let before = Recipe::default();
    let mut after = before.clone();
    after.exposure = 0.5;
    after.contrast = 0.1;
    after.effects.grain = 0.2;
    let mut chosen = GroupSelection::none();
    for group in [
        SettingGroup::Exposure,
        SettingGroup::Grain,
        SettingGroup::Shadows,
    ] {
        chosen.set(group, GroupInclusion::Included);
    }
    let changed = chosen.changed(&before, &after);
    // Contrast changed but is not chosen; Shadows is chosen but unchanged.
    assert_eq!(
        changed.groups().collect::<Vec<_>>(),
        [SettingGroup::Exposure, SettingGroup::Grain]
    );
    assert!(GroupSelection::all().changed(&after, &after).is_empty());
    let mut more = GroupSelection::none();
    more.set(SettingGroup::Crop, GroupInclusion::Included);
    more.add(&changed);
    assert_eq!(more.groups().count(), 3);
}

/// A panel's switch is no setting of the groups beside the one edited: Sharpening
/// moved with Detail off turns Detail on, which leaves its noise reductions as
/// they were; the switch alone is a change of the panel, not of any group.
#[test]
fn a_panel_switch_changes_no_group_beside_the_one_edited() {
    let mut before = Recipe::default();
    before.panels.set(Panel::Detail, PanelState::Off);
    let mut after = before.clone();
    after.panels.set(Panel::Detail, PanelState::On);
    after.sharpening = before.sharpening + 0.5;
    let all = GroupSelection::all();
    assert_eq!(
        all.changed(&before, &after).groups().collect::<Vec<_>>(),
        [SettingGroup::Sharpening]
    );
    assert_eq!(
        all.switches_changed(&before, &after)
            .into_iter()
            .collect::<Vec<_>>(),
        [Panel::Detail]
    );
    let mut switched = before.clone();
    switched.panels.set(Panel::Detail, PanelState::On);
    assert!(all.changed(&before, &switched).is_empty());
    // A panel none of the chosen groups is in is not named.
    let mut exposure = GroupSelection::none();
    exposure.set(SettingGroup::Exposure, GroupInclusion::Included);
    assert!(exposure.switches_changed(&before, &switched).is_empty());
}

/// What copying works out from a recipe is no change of it: the order Copy gives
/// spots (AI Remove's last), and black & white from the profile alone.
#[test]
fn what_copying_works_out_is_no_change() {
    let generated = RetouchOp {
        mode: RetouchMode::Generate,
        shape: RetouchShape::Spot {
            center: [0.3, 0.3],
            radius: 0.02,
        },
        feather: 0.5,
        opacity: 1.,
        offset: [0.; 2],
        patch: None,
    };
    let heal = RetouchOp {
        mode: RetouchMode::Heal,
        offset: [0.02, 0.],
        ..generated.clone()
    };
    let before = Recipe {
        retouch: vec![generated, heal],
        ..Recipe::default()
    };
    let mut after = before.clone();
    after.exposure = 0.5;
    let all = GroupSelection::all();
    assert_eq!(
        all.changed(&before, &after).groups().collect::<Vec<_>>(),
        [SettingGroup::Exposure]
    );
    let mut mono = crate::camera_profiles::open::color(&camera("Fujifilm", "X100F")).unwrap();
    mono.enhanced.as_mut().unwrap().monochrome = true;
    let before = Recipe {
        profile: Some(Arc::new(mono)),
        ..Recipe::default()
    };
    assert!(!before.effects.monochrome);
    assert_eq!(
        before.treatment(),
        crate::model::recipe::Treatment::BlackWhite
    );
    let mut after = before.clone();
    after.exposure = 0.5;
    assert_eq!(
        all.changed(&before, &after).groups().collect::<Vec<_>>(),
        [SettingGroup::Exposure]
    );
}

#[test]
fn copy_as_set_copies_only_the_selection() {
    let from = everything_changed();
    let mut to = Recipe::default();
    let mut exposure = GroupSelection::none();
    exposure.set(SettingGroup::Exposure, GroupInclusion::Included);
    exposure.copy_as_set(&from, &mut to);
    assert_eq!(to.exposure, from.exposure);
    assert_eq!(to.contrast, Recipe::default().contrast);
    assert!(exposure.complement().contains(SettingGroup::Contrast));
    assert!(!exposure.complement().contains(SettingGroup::Exposure));
}

/// The Negative Conversion group carries the conversion, and only it: a roll's frames
/// share their film, so Paste and Sync move it. Copied from a photo without one, it
/// turns the target's off. Between a RAW and a rendered file, whose decoded values
/// differ, the target keeps its own, and says so.
#[test]
fn the_negative_conversion_group_moves_the_conversion_and_nothing_else() {
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let source = everything_changed();
    let mut selection = GroupSelection::none();
    selection.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
    let to = Recipe::default();
    let out = transfer(
        from(&source, &m),
        &to,
        &selection,
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.negative, source.negative);
    assert_eq!(
        changed(&to, &out.recipe),
        BTreeSet::from(["negative".to_string()])
    );
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    let back = transfer(
        from(&to, &m),
        &out.recipe,
        &selection,
        target,
        &crate::lens::lensfun::installed::Handle::none(),
    )
    .recipe;
    assert_eq!(back, to);
    // Paste's default carries it; a preset's Amount doesn't scale it.
    assert!(GroupSelection::default().contains(SettingGroup::NegativeConversion));
    assert!(!SettingGroup::NegativeConversion.scales_with_amount());
    // A RAW's conversion onto a scanned TIFF: kept as the TIFF had it.
    let tiff = jpeg();
    let own = Recipe::for_rendered(&tiff);
    let out = transfer(
        from(&source, &m),
        &own,
        &selection,
        Target {
            metadata: &tiff,
            profiles: &[],
        },
        &crate::lens::lensfun::installed::Handle::none(),
    );
    assert_eq!(out.recipe.negative, None);
    assert_eq!(
        out.notes,
        vec!["Negative Conversion applies to RAW and rendered files separately".to_string()]
    );
}

/// Infrared Dust Removal's group carries the switch and the sensitivity, and only
/// them: a roll shares them, where spots belong to their frame, so Spot Removal
/// leaves them and they leave the spots. Paste leaves the group out until it is
/// chosen; a preset's Amount doesn't scale it.
#[test]
fn the_infrared_dust_group_moves_its_setting_and_nothing_else() {
    let m = camera("Fujifilm", "X100F");
    let target = Target {
        metadata: &m,
        profiles: &[],
    };
    let source = everything_changed();
    let moved = |group| {
        let mut selection = GroupSelection::none();
        selection.set(group, GroupInclusion::Included);
        let to = Recipe::default();
        let out = transfer(
            from(&source, &m),
            &to,
            &selection,
            target,
            &crate::lens::lensfun::installed::Handle::none(),
        );
        (changed(&to, &out.recipe), out.recipe)
    };
    let (names, recipe) = moved(SettingGroup::InfraredDustRemoval);
    assert_eq!(names, BTreeSet::from(["infrared_dust".to_string()]));
    assert_eq!(recipe.infrared_dust, source.infrared_dust);
    let (names, recipe) = moved(SettingGroup::SpotRemoval);
    assert!(!names.contains("infrared_dust"), "{names:?}");
    assert_eq!(recipe.infrared_dust, Recipe::default().infrared_dust);
    assert!(!GroupSelection::default().contains(SettingGroup::InfraredDustRemoval));
    assert!(!SettingGroup::InfraredDustRemoval.scales_with_amount());
}

/// A conversion moves between rendered scans in the light it was measured in. One
/// measured on an ordinary TIFF (as sRGB) and pasted onto a scan SilverFast declares
/// linear renders the same decoded light the same there, rather than being taken for
/// an earlier release's levels and carried again; one an earlier release saved on a
/// linear scan is carried on its own photo before it goes to an ordinary TIFF, and
/// once only onto another linear scan. Between ordinary photos it moves as it is.
#[test]
fn a_conversion_moves_between_rendered_scans_in_the_light_it_was_measured_in() {
    use crate::model::negative::{FilmType, NegativeConversion};
    let ordinary = jpeg();
    let linear = Metadata {
        linear_scan: true,
        ..jpeg()
    };
    let mut selection = GroupSelection::none();
    selection.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
    let measured = NegativeConversion::from_levels(FilmType::Colour, [0.4; 3], [1.4; 3]);
    let source = Recipe {
        negative: Some(measured.clone()),
        ..Default::default()
    };
    let moved = |from_m: &Metadata, to_m: &Metadata| {
        transfer(
            from(&source, from_m),
            &Recipe::for_rendered(to_m),
            &selection,
            Target {
                metadata: to_m,
                profiles: &[],
            },
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .recipe
        .negative
        .unwrap()
    };
    // What decoded light renders at through a conversion on its photo.
    let light = [0.1053029f32; 3];
    let rendered = |n: &NegativeConversion, m: &Metadata| {
        let n = n.for_photo(m);
        n.levels()
            .render(std::array::from_fn(|c| (n.base[c] / light[c]).log10()))
    };
    let was = rendered(&measured, &ordinary);
    let pasted = moved(&ordinary, &linear);
    let is = rendered(&pasted, &linear);
    assert!(
        (0..3).all(|c| (is[c] - was[c]).abs() < 1e-4),
        "{was:?} -> {is:?}: {pasted:?}"
    );
    // An earlier release's levels on a linear scan, onto an ordinary TIFF.
    assert_eq!(moved(&linear, &ordinary), measured.for_photo(&linear));
    // Onto another linear scan: carried once.
    let twice = moved(&linear, &linear);
    assert_eq!(twice.for_photo(&linear), measured.for_photo(&linear));
    // Between ordinary photos, as it is.
    assert_eq!(moved(&ordinary, &ordinary), measured);
}

/// Between a RAW and a rendered file the target keeps its own conversion even when
/// the two are equal: the same saved values are in light the two don't share, so a
/// linear scan's isn't carried onto the RAW and the RAW's isn't marked as of the
/// scan's current decode. Equal, there is nothing to say.
#[test]
fn a_raw_and_a_rendered_file_keep_their_own_conversions_even_when_equal() {
    use crate::model::negative::{FilmType, NegativeConversion};
    let raw = camera("Fujifilm", "X100F");
    let linear = Metadata {
        linear_scan: true,
        ..jpeg()
    };
    let mut selection = GroupSelection::none();
    selection.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
    let n = NegativeConversion::from_levels(FilmType::Colour, [0.4; 3], [1.4; 3]);
    let recipe = Recipe {
        negative: Some(n.clone()),
        ..Default::default()
    };
    for (source, target) in [(&linear, &raw), (&raw, &linear)] {
        let out = transfer(
            from(&recipe, source),
            &recipe,
            &selection,
            Target {
                metadata: target,
                profiles: &[],
            },
            &crate::lens::lensfun::installed::Handle::none(),
        );
        assert_eq!(
            out.recipe.negative,
            Some(n.clone()),
            "{}",
            target.linear_scan
        );
        assert!(out.notes.is_empty(), "{:?}", out.notes);
    }
}

/// What a colour negative conversion turned on over RAWmakase Color brings another
/// photo (`Recipe::set_negative_film`): the conversion and RAWmakase Standard.
fn colour_conversion_step(
    m: &Metadata,
) -> (
    Recipe,
    GroupSelection,
    Vec<Arc<crate::camera_profiles::CameraProfile>>,
) {
    use crate::model::negative::FilmType;
    use crate::model::recipe::ProfilePreference;
    let profiles = crate::camera_profiles::listed_from(&[], m).profiles;
    let mut source = Recipe::with_profile_preference(m, &profiles, ProfilePreference::Rawmakase);
    source.set_negative_film(Some(FilmType::Colour));
    assert_eq!(
        source.profile.as_ref().unwrap().name,
        crate::camera_profiles::open::STANDARD
    );
    let mut selection = GroupSelection::none();
    selection.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
    selection.set(SettingGroup::TreatmentAndProfile, GroupInclusion::Included);
    (source, selection, profiles)
}

/// RAWmakase Standard brought over a raw of the same camera whose profile is
/// RAWmakase Color at 100% only takes the look off: the photo takes its own Color's
/// Standard, and keeps its white balance (gains, Temp and Tint) and its baseline
/// exposure bit for bit, an as-shot white balance beyond the controls' range and a
/// baseline the camera's data no longer gives among them. (It used to reset the
/// baseline and read Temp and Tint back through Standard, which moved those gains.)
#[test]
fn rawmakase_standard_over_rawmakase_color_keeps_white_balance_and_baseline() {
    use crate::camera_profiles::open;
    use crate::model::recipe::ProfilePreference;
    let fuji = camera("Fujifilm", "X100F");
    let (source, selection, profiles) = colour_conversion_step(&fuji);
    let mut ordinary =
        Recipe::with_profile_preference(&fuji, &profiles, ProfilePreference::Rawmakase);
    ordinary.temperature = 6500.;
    ordinary.tint = -8.;
    ordinary.update_wb(&fuji);
    let far = Metadata {
        wb: [8., 1., 1.],
        ..fuji.clone()
    };
    let mut far_shot =
        Recipe::with_profile_preference(&far, &profiles, ProfilePreference::Rawmakase);
    assert_eq!(far_shot.wb, [1.; 3]);
    assert_ne!(far_shot.camera_exposure, 0.);
    far_shot.camera_exposure = 0.;
    // A Color saved when the camera's matrix was another: its own base, not today's.
    let older = Metadata {
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.1, 0.3, 0.7]],
        ..fuji.clone()
    };
    let older_color = Recipe {
        profile: open::color(&older).map(Arc::new),
        ..ordinary.clone()
    };
    for (m, to) in [(&fuji, ordinary), (&far, far_shot), (&fuji, older_color)] {
        let out = transfer(
            from(&source, &fuji),
            &to,
            &selection,
            Target {
                metadata: m,
                profiles: &profiles,
            },
            &crate::lens::lensfun::installed::Handle::none(),
        );
        let own = open::standard_of(to.profile.as_deref().unwrap()).unwrap();
        let want = Recipe {
            negative: source.negative.clone(),
            profile: Some(Arc::new(own)),
            ..to
        };
        assert_eq!(out.recipe, want);
        assert!(out.notes.is_empty(), "{:?}", out.notes);
    }
}

/// RAWmakase Standard brought over a raw of the same camera already on RAWmakase
/// Standard (a frame converted before it) changes nothing of its profile: it keeps
/// its own Standard, white balance (gains, Temp and Tint) and baseline exposure bit
/// for bit, as one with RAWmakase Color does. (It used to take the source's
/// Standard, reset the baseline and read Temp and Tint back, which moved gains the
/// controls can't show.)
#[test]
fn rawmakase_standard_over_rawmakase_standard_keeps_white_balance_and_baseline() {
    use crate::camera_profiles::open;
    use crate::model::negative::FilmType;
    use crate::model::recipe::ProfilePreference;
    let fuji = camera("Fujifilm", "X100F");
    let (source, selection, profiles) = colour_conversion_step(&fuji);
    // A frame converted before, from Color, so its profile is its own Standard.
    let converted = |m: &Metadata| {
        let mut r = Recipe::with_profile_preference(m, &profiles, ProfilePreference::Rawmakase);
        r.set_negative_film(Some(FilmType::Colour));
        assert_eq!(r.profile.as_ref().unwrap().name, open::STANDARD);
        r
    };
    let mut ordinary = converted(&fuji);
    ordinary.temperature = 6500.;
    ordinary.tint = -8.;
    ordinary.update_wb(&fuji);
    let far = Metadata {
        wb: [8., 1., 1.],
        ..fuji.clone()
    };
    let mut far_shot = converted(&far);
    assert_eq!(far_shot.wb, [1.; 3]);
    assert_ne!(far_shot.camera_exposure, 0.);
    far_shot.camera_exposure = 0.;
    // A Standard saved when the camera's matrix was another: kept, not today's.
    let older = Metadata {
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.1, 0.3, 0.7]],
        ..fuji.clone()
    };
    let older_standard = Recipe {
        profile: open::standard(&older).map(Arc::new),
        ..ordinary.clone()
    };
    for (m, to) in [(&fuji, ordinary), (&far, far_shot), (&fuji, older_standard)] {
        let out = transfer(
            from(&source, &fuji),
            &to,
            &selection,
            Target {
                metadata: m,
                profiles: &profiles,
            },
            &crate::lens::lensfun::installed::Handle::none(),
        );
        let want = Recipe {
            negative: source.negative.clone(),
            ..to
        };
        assert_eq!(out.recipe, want);
        assert!(out.notes.is_empty(), "{:?}", out.notes);
    }
}

/// Any other profile change goes on as before: the photo takes the camera's baseline
/// and reads its gains as the new profile's Temp and Tint. That is a profile other
/// than Standard over Color, and Standard over RAWmakase Color at another Amount.
/// Process Version still brings the camera's own baseline when the profile change
/// only takes Color's look off; the white balance stays.
#[test]
fn a_profile_change_that_is_not_only_colors_look_works_out_baseline_and_white_balance() {
    use crate::camera_profiles::{CameraProfile, open};
    use crate::model::recipe::ProfilePreference;
    let fuji = camera("Fujifilm", "X100F");
    let far = Metadata {
        wb: [8., 1., 1.],
        ..fuji.clone()
    };
    let (standard_source, selection, profiles) = colour_conversion_step(&fuji);
    let mut to = Recipe::with_profile_preference(&far, &profiles, ProfilePreference::Rawmakase);
    to.camera_exposure = 0.;
    let matrix_source = Recipe {
        profile: CameraProfile::camera_matrix_default(&fuji).map(Arc::new),
        ..standard_source.clone()
    };
    let lowered = Recipe {
        profile_amount: 0.6,
        ..to.clone()
    };
    let transferred = |source: &Recipe, to: &Recipe, selection: &GroupSelection| {
        transfer(
            from(source, &fuji),
            to,
            selection,
            Target {
                metadata: &far,
                profiles: &profiles,
            },
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .recipe
    };
    let mut with_process = selection.clone();
    with_process.set(SettingGroup::ProcessVersion, GroupInclusion::Included);
    let out = transferred(&standard_source, &to, &with_process);
    let mut baseline = to.clone();
    baseline.use_camera_baseline(&far);
    assert_ne!(baseline.camera_exposure, 0.);
    assert_eq!(
        (out.camera_exposure, out.wb, out.temperature, out.tint),
        (baseline.camera_exposure, to.wb, to.temperature, to.tint)
    );
    for (source, to) in [(&matrix_source, &to), (&standard_source, &lowered)] {
        let out = transferred(source, to, &selection);
        let mut want = to.clone();
        selection.copy_as_set(source, &mut want);
        want.use_camera_baseline(&far);
        want.sync_white_balance_controls(&far);
        assert_ne!(want.camera_exposure, 0.);
        assert_eq!(
            (out.camera_exposure, out.wb, out.temperature, out.tint),
            (want.camera_exposure, want.wb, want.temperature, want.tint)
        );
        assert_ne!(out.profile.as_ref().unwrap().name, open::COLOR);
    }
}

#[test]
fn needs_target_metadata_and_profiles_match_transfer() {
    let raw_target = Metadata {
        width: 4000,
        height: 3000,
        flip: 6,
        wb: [2.1, 1.0, 1.6],
        ..camera("Fujifilm", "X100F")
    };
    let rendered_target = Metadata {
        width: 4000,
        height: 3000,
        source: crate::camera_data::Source::Rendered,
        hdr_source: Some(crate::camera_data::HdrSource {
            transfer: crate::color::hdr_output::HdrTransfer::Pq,
            gain_map: false,
            peak: 6.,
        }),
        ..Default::default()
    };
    let default_target = Metadata::default();
    let profiles = crate::camera_profiles::ProfileLibrary::none()
        .installed(&raw_target)
        .0;
    let source_meta = camera("Sony", "ILCE-7M4");
    let mut source_recipe = everything_changed();
    source_recipe.hdr.enabled = true;
    let to = Recipe::default();
    let lensfun = crate::lens::lensfun::installed::Handle::none();
    for group in SettingGroup::ALL {
        let mut selection = GroupSelection::none();
        selection.set(group, GroupInclusion::Included);
        if !selection.needs_target_metadata() {
            let expected = transfer(
                from(&source_recipe, &source_meta),
                &to,
                &selection,
                Target {
                    metadata: &default_target,
                    profiles: &[],
                },
                &lensfun,
            );
            for meta in [&raw_target, &rendered_target] {
                let actual = transfer(
                    from(&source_recipe, &source_meta),
                    &to,
                    &selection,
                    Target {
                        metadata: meta,
                        profiles: &profiles,
                    },
                    &lensfun,
                );
                assert_eq!(actual, expected, "{group:?} depended on target metadata");
            }
        }
        if !selection.needs_target_profiles() {
            let without = transfer(
                from(&source_recipe, &source_meta),
                &to,
                &selection,
                Target {
                    metadata: &raw_target,
                    profiles: &[],
                },
                &lensfun,
            );
            let with = transfer(
                from(&source_recipe, &source_meta),
                &to,
                &selection,
                Target {
                    metadata: &raw_target,
                    profiles: &profiles,
                },
                &lensfun,
            );
            assert_eq!(with, without, "{group:?} depended on target profiles");
        }
    }
}

#[test]
fn exposure_only_edit_with_masked_filter_does_not_mark_masking_changed() {
    use crate::model::filters::{FilterInstance, FilterStage};
    use crate::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};

    let mut before = Recipe::default();
    before.masks.push(MaskGroup {
        name: "Skin".into(),
        components: vec![MaskComponent {
            op: MaskOp::Add,
            invert: false,
            invert_after: false,
            opacity: 1.0,
            shape: MaskShape::Linear {
                from: [0.0, 0.5],
                to: [1.0, 0.5],
            },
        }],
        filters: vec![FilterInstance {
            instance_id: "mask-f-1".into(),
            extension_id: "dev.test.skin".into(),
            filter_id: "even-tone".into(),
            enabled: true,
            stage: FilterStage::Display,
            params_version: 1,
            seed: 42,
            params: Default::default(),
        }],
        ..Default::default()
    });
    let mut after = before.clone();
    after.exposure = 0.5;

    let changed = GroupSelection::all().changed(&before, &after);
    assert!(changed.contains(SettingGroup::Exposure));
    assert!(
        !changed.contains(SettingGroup::Masking),
        "Exposure-only edit must not mark Masking changed when masked filters are unchanged"
    );
}

#[test]
fn mask_curves_transfer_via_copy_paste_sync_and_auto_sync() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};

    let linear = |from, to| MaskComponent::new(MaskShape::Linear { from, to });
    let mut source = Recipe::default();
    let mut mask = MaskGroup {
        name: "Sky".into(),
        components: vec![linear([0., 0.], [0., 0.5])],
        ..Default::default()
    };
    mask.curves.master.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
    mask.curves.channels[0].points = vec![[0., 0.], [0.5, 0.4], [1., 1.]];
    mask.curves.refine_saturation = 0.6;
    source.masks.push(mask);

    // Copy/Paste & Sync Now (whole mask transfer): copies curves to a target without the mask.
    let target = Recipe::default();
    let selection = GroupSelection::of([SettingGroup::Masking]);
    let m = Metadata::default();
    let lensfun = crate::lens::lensfun::installed::Handle::none();
    let mut target = transfer(
        from(&source, &m),
        &target,
        &selection,
        Target {
            metadata: &m,
            profiles: &[],
        },
        &lensfun,
    )
    .recipe;
    assert_eq!(target.masks.len(), 1);
    assert_eq!(target.masks[0].curves, source.masks[0].curves);

    // Auto Sync (settings-only change on a matched mask): copies updated curves while keeping target's parts.
    let before = source.clone();
    let mut after = source.clone();
    after.masks[0].curves.master.points = vec![[0., 0.], [0.5, 0.3], [1., 1.]];
    after.masks[0].curves.refine_saturation = 0.25;

    target.masks[0].components = vec![linear([0., 0.2], [0., 0.8])];
    let target_parts = target.masks[0].components.clone();
    let changed = GroupSelection::all().changed(&before, &after);
    assert!(changed.contains(SettingGroup::Masking));
    let target = transfer(
        from(&after, &m),
        &target,
        &changed,
        Target {
            metadata: &m,
            profiles: &[],
        },
        &lensfun,
    )
    .recipe;
    assert_eq!(target.masks[0].components, target_parts);
    assert_eq!(target.masks[0].curves, after.masks[0].curves);
}

/// Sync starts without anything that belongs to one photo's frame, and with
/// everything else Paste takes by default.
#[test]
fn sync_starts_without_the_photos_own_crop_spots_and_masks() {
    let sync = GroupSelection::sync_default();
    for own in [
        SettingGroup::Crop,
        SettingGroup::SpotRemoval,
        SettingGroup::Masking,
        SettingGroup::UprightTransforms,
        SettingGroup::InfraredDustRemoval,
    ] {
        assert!(!sync.contains(own), "{own:?}");
    }
    let paste = GroupSelection::default();
    for group in SettingGroup::ALL {
        if group != SettingGroup::Crop {
            assert_eq!(sync.contains(group), paste.contains(group), "{group:?}");
        }
    }
}

/// Sync Scope's panels and tools hold every group once, and the groups that
/// carry one panel's switch sit under one section, so the list can't drift from
/// the switches it carries.
#[test]
fn inspector_sections_hold_every_group_once() {
    let sections: Vec<InspectorSection> = SettingGroup::PANELS
        .into_iter()
        .chain([SettingGroup::TOOLS, SettingGroup::MASKING])
        .collect();
    let listed: Vec<SettingGroup> = sections.iter().flat_map(|s| s.groups()).collect();
    let unique: BTreeSet<SettingGroup> = listed.iter().copied().collect();
    assert_eq!(listed.len(), unique.len(), "a group is listed twice");
    assert_eq!(unique, SettingGroup::ALL.into_iter().collect());
    for panel in Panel::ALL {
        let holding: BTreeSet<&str> = sections
            .iter()
            .filter(|s| s.groups().any(|g| g.panel() == Some(panel)))
            .map(|s| s.title)
            .collect();
        assert!(holding.len() <= 1, "{panel:?} is under {holding:?}");
    }
}

#[test]
fn copy_as_set_preserves_ai_denoise_and_ai_upscale_mutual_exclusion() {
    let mut from_upscale = Recipe::default();
    from_upscale.switch_ai_upscale(true);
    let mut to_denoise = Recipe::default();
    to_denoise.switch_ai_denoise(true);

    let mut sel_upscale = GroupSelection::none();
    sel_upscale.set(SettingGroup::AiUpscale, GroupInclusion::Included);
    sel_upscale.copy_as_set(&from_upscale, &mut to_denoise);
    assert!(to_denoise.ai_upscale.enabled);
    assert!(!to_denoise.ai_denoise.enabled);
    assert!(to_denoise.validate().is_ok());

    let mut from_denoise = Recipe::default();
    from_denoise.switch_ai_denoise(true);
    let mut to_upscale = Recipe::default();
    to_upscale.switch_ai_upscale(true);

    let mut sel_denoise = GroupSelection::none();
    sel_denoise.set(SettingGroup::AiDenoise, GroupInclusion::Included);
    sel_denoise.copy_as_set(&from_denoise, &mut to_upscale);
    assert!(to_upscale.ai_denoise.enabled);
    assert!(!to_upscale.ai_upscale.enabled);
    assert!(to_upscale.validate().is_ok());

    // Copying both AiDenoise (off) and AiUpscale (on) without ColorNoiseReduction
    // restores default Color NR (0.25) when destination had AiDenoise on at 0.
    let mut to_denoise_both = Recipe::default();
    to_denoise_both.switch_ai_denoise(true);
    assert_eq!(to_denoise_both.noise_chroma, 0.);
    let mut sel_both = GroupSelection::none();
    sel_both.set(SettingGroup::AiDenoise, GroupInclusion::Included);
    sel_both.set(SettingGroup::AiUpscale, GroupInclusion::Included);
    sel_both.copy_as_set(&from_upscale, &mut to_denoise_both);
    assert!(to_denoise_both.ai_upscale.enabled && !to_denoise_both.ai_denoise.enabled);
    assert_eq!(to_denoise_both.noise_chroma, 0.25);

    // Same via transfer() onto a RAW target.
    let raw = camera("Sony", "ILCE-7M2");
    let lensfun = crate::lens::lensfun::installed::Handle::none();
    let mut dst_raw = Recipe::default();
    dst_raw.switch_ai_denoise(true);
    let out = transfer(
        from(&from_upscale, &raw),
        &dst_raw,
        &sel_both,
        Target {
            metadata: &raw,
            profiles: &[],
        },
        &lensfun,
    );
    assert!(out.recipe.ai_upscale.enabled && !out.recipe.ai_denoise.enabled);
    assert_eq!(out.recipe.noise_chroma, 0.25);
}
