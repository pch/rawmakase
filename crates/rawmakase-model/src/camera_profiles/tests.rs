use super::*;
#[test]
fn a7ii_native_neutral_matches_adobe_as_shot() {
    // Anonymous native RAW metadata and Adobe DNG Converter 18.7 calibration.
    // Two daylight presets exercise the per-file correction, not a fixed gain.
    for (daylight_blue, calibration_blue) in [(1500., 0.9707), (1520., 0.9579)] {
        let m = Metadata {
            make: "Sony".into(),
            model: "ILCE-7M2".into(),
            wb_presets: daylight_preset([2412., 1024., daylight_blue]),
            wb: [2.453125, 1., 1.3945312],
            ..x100f()
        };
        let mut p = CameraProfile::camera_matrix_default(&m).unwrap();
        p.color1 = Some([
            [0.7491, -0.3027, 0.0351],
            [-0.4231, 1.1579, 0.3031],
            [-0.0818, 0.1721, 0.7466],
        ]);
        p.color2 = Some([
            [0.5271, -0.0712, -0.0347],
            [-0.6153, 1.3653, 0.2763],
            [-0.1601, 0.2366, 0.7242],
        ]);
        p.kelvin1 = 2856.;
        p.kelvin2 = 6504.;
        p.calibration_signature = "com.adobe".into();
        assert_eq!(p.neutral_calibration(&m), [1.01, 1., calibration_blue]);
        let actual = p.as_shot_white_balance(&m).unwrap();
        if daylight_blue == 1500. {
            assert!((actual[0] - 5420.98).abs() < 1., "{actual:?}");
            assert!((actual[1] - 4.4767).abs() < 0.01, "{actual:?}");
        }
        let gains = p.white_balance(actual[0], actual[1], &m).unwrap();
        assert!(gains.iter().all(|v| (v - 1.).abs() < 0.0005));
        let mut dng = m;
        dng.baseline_exposure = Some(0.35);
        dng.dng_neutral_calibration = Some(crate::camera_data::NeutralCalibration {
            gains: [1.01, 1., calibration_blue],
            signature: "com.adobe".into(),
        });
        assert_eq!(actual, p.as_shot_white_balance(&dng).unwrap());
    }
}

#[test]
fn a7iv_dng_neutral_solves_adobe_as_shot_and_custom_white_balance() {
    // Public raw.pixls.us A7 IV sample, independently converted with Adobe DNG
    // Converter. These are metadata measurements, not a fit to rendered pixels.
    let m = Metadata {
        make: "Sony".into(),
        model: "ILCE-7M4".into(),
        wb_presets: daylight_preset([2456., 1024., 1691.]),
        wb: [2380. / 1024., 1., 1920. / 1024.],
        ..x100f()
    };
    let mut p = CameraProfile::camera_matrix_default(&m).unwrap();
    p.color1 = Some([
        [0.8784, -0.4791, 0.1177],
        [-0.3468, 1.0693, 0.3213],
        [0.0009, 0.0507, 0.7395],
    ]);
    p.color2 = Some([
        [0.746, -0.2365, -0.0588],
        [-0.5687, 1.3442, 0.2474],
        [-0.0624, 0.1156, 0.6584],
    ]);
    p.kelvin1 = 2856.;
    p.kelvin2 = 6504.;
    p.calibration_signature = "com.adobe".into();
    let [t, tint] = p.as_shot_white_balance(&m).unwrap();
    assert!(
        (t - 4700.).abs() < 50. && (tint - 24.).abs() < 1.,
        "{t} / {tint}"
    );
    let gains = p.white_balance(t, tint, &m).unwrap();
    assert!(gains.iter().all(|v| (v - 1.).abs() < 0.0005));
    for t in [3200., 5600., 7500.] {
        let gains = p.white_balance(t, 0., &m).unwrap();
        let mut adjusted = m.clone();
        adjusted.wb = std::array::from_fn(|c| m.wb[c] * gains[c]);
        let actual = p.as_shot_white_balance(&adjusted).unwrap();
        assert!((actual[0] / t - 1.).abs() < 0.002 && actual[1].abs() < 0.15);
    }
    p.calibration_signature.clear();
    assert_eq!(p.neutral_calibration(&m), [1.; 3]);
}
#[test]
fn dng_without_calibration_does_not_inherit_a_native_camera_correction() {
    let mut m = Metadata {
        make: "Sony".into(),
        model: "ILCE-7M4".into(),
        wb_presets: daylight_preset([2456., 1024., 1691.]),
        baseline_exposure: Some(0.),
        ..x100f()
    };
    let mut p = CameraProfile::camera_matrix_default(&m).unwrap();
    p.calibration_signature = "com.adobe".into();
    assert_eq!(p.neutral_calibration(&m), [1.; 3]);
    m.dng_neutral_calibration = Some(crate::camera_data::NeutralCalibration {
        gains: [0.95, 1., 1.02],
        signature: "com.adobe".into(),
    });
    assert_eq!(p.neutral_calibration(&m), [0.95, 1., 1.02]);
    p.calibration_signature = "different".into();
    assert_eq!(p.neutral_calibration(&m), [1.; 3]);
}
fn daylight_preset(v: [f32; 3]) -> crate::camera_data::WhiteBalancePresets {
    crate::camera_data::WhiteBalancePresets {
        daylight: Some(v),
        ..Default::default()
    }
}
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
fn x100f() -> Metadata {
    // X100F D65 ColorMatrix, as Adobe writes it into DNGs and LibRaw reports as cam_xyz.
    Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        wb: [2.0198677, 1., 1.8874172],
        // This unit's stored D65 preset gives the calibration in Lightroom's DNGs.
        wb_presets: crate::camera_data::WhiteBalancePresets {
            d65: Some([681., 302., 484.]),
            ..Default::default()
        },
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    }
}
/// A published DCP for the tests that need a real one. None are bundled; point
/// RAWMAKASE_TEST_DCP at RawTherapee's `SONY ILCE-7M2.dcp` to run them.
fn sony_dcp() -> Vec<u8> {
    std::fs::read(std::env::var_os("RAWMAKASE_TEST_DCP").expect("Set RAWMAKASE_TEST_DCP")).unwrap()
}
#[test]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
fn dng_camera_neutral_matches_reference_and_roundtrips() {
    let mut p = CameraProfile::camera_matrix_default(&x100f()).unwrap();
    // Metadata from two Lightroom DNG exports, independent of rendered pixels.
    p.color1 = Some([
        [1.339, -0.731, 0.0216],
        [-0.3983, 1.1994, 0.2238],
        [-0.0435, 0.1035, 0.6328],
    ]);
    p.color2 = Some([
        [1.1434, -0.4948, -0.121],
        [-0.3746, 1.2042, 0.1903],
        [-0.0666, 0.1479, 0.5235],
    ]);
    p.calibration_signature = "com.adobe".into();
    p.kelvin1 = 2856.;
    p.kelvin2 = 6504.;
    let m = x100f();
    let [temperature, tint] = p.as_shot_white_balance(&m).unwrap();
    assert!((temperature - 5050.).abs() < 10.);
    assert!((tint - 21.).abs() < 0.2);
    let gains = p.white_balance(temperature, tint, &m).unwrap();
    assert!(gains.iter().all(|g| (g - 1.).abs() < 0.0005), "{gains:?}");
    for t in [2856., 4000., 6504., 10000.] {
        for tint in [-30., 0., 40.] {
            let gains = p.white_balance(t, tint, &m).unwrap();
            let mut adjusted = m.clone();
            adjusted.wb = std::array::from_fn(|c| m.wb[c] * gains[c]);
            let roundtrip = p.as_shot_white_balance(&adjusted).unwrap();
            assert!(
                (roundtrip[0] - t).abs() / t < 0.002,
                "{t} {tint}: {roundtrip:?}"
            );
            assert!((roundtrip[1] - tint).abs() < 0.15);
        }
    }
    p.calibration_signature.clear();
    assert_eq!(p.neutral_calibration(&m), [1.; 3]);
    // An old embedded profile has no new calibration matrices.
    p.color1 = None;
    p.color2 = None;
    assert!(p.white_balance(5000., 10., &m).is_none());
}
#[test]
fn reference_tone_preserves_neutrals_and_channel_order() {
    let mut p = CameraProfile::camera_matrix_default(&x100f()).unwrap();
    p.look = None;
    p.tone = crate::camera_profiles::dng_tone::DEFAULT_TONE
        .iter()
        .enumerate()
        .map(|(i, y)| [i as f32 / 1024., *y])
        .collect();
    let neutral = p.finish([0.18; 3]);
    assert!(neutral.iter().all(|v| (v - 0.388).abs() < 0.004));
    let color = p.finish([0.3, 0.15, 0.05]);
    assert!(color[0] > color[1] && color[1] > color[2]);
    assert!(color.iter().all(|v| v.is_finite()));
}
/// Without its tone curve a profile finishes as with a straight one: its look's table
/// and curve, and what goes between them, stay.
#[test]
fn a_finish_without_the_tone_curve_keeps_the_look() {
    let looked = CameraProfile::creative_for_test(&x100f());
    let mut straight = looked.clone();
    straight.tone = vec![[0., 0.], [1., 1.]];
    let lift = |p: [f32; 3]| p.map(|v| v * 1.1);
    for pro in [
        [0.18; 3],
        [0.3, 0.15, 0.05],
        [0.9, 1.2, 0.4],
        [0.02, 0.05, 0.6],
    ] {
        let (a, b) = (
            looked.finish_without_tone(pro, lift),
            straight.finish_with(pro, lift),
        );
        assert!((0..3).all(|c| (a[c] - b[c]).abs() < 1e-5), "{a:?} {b:?}");
    }
    assert_ne!(
        looked.finish_without_tone([0.3, 0.15, 0.05], lift),
        looked.finish_with([0.3, 0.15, 0.05], lift)
    );
}

#[test]
#[ignore = "Needs a published DCP; set RAWMAKASE_TEST_DCP"]
fn published_sony_profile_parses_and_rejects_other_cameras() -> Result<()> {
    let p = from_bytes(&sony_dcp())?;
    assert!(p.copyright.contains("Dworak"));
    let m = Metadata {
        make: "Sony".into(),
        model: "ILCE-7M2".into(),
        ..Default::default()
    };
    p.ensure_camera(&m)?;
    assert!(p.ensure_camera(&Metadata::default()).is_err());
    for t in [2856., 5000., 6504.] {
        let rgb = p.camera_color([0.2; 3], p.camera_matrix(t), t);
        assert!((rgb[0] - rgb[1]).abs() < 0.01);
        assert!((rgb[1] - rgb[2]).abs() < 0.01);
    }
    Ok(())
}
#[test]
#[ignore = "Needs a published DCP; set RAWMAKASE_TEST_DCP"]
fn truncated_profiles_never_panic() {
    let b = sony_dcp();
    for n in [0, 1, 7, 8, 24, 256, 65536] {
        assert!(from_bytes(&b[..n]).is_err());
    }
}
#[test]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
fn camera_matrix_default_keeps_neutrals_and_uses_dng_tone() {
    let m = x100f();
    let p = CameraProfile::camera_matrix_default(&m).unwrap();
    p.ensure_camera(&m).unwrap();
    assert_eq!(p.tone.len(), 1025);
    let rgb = p.camera_color([0.18; 3], p.camera_matrix(5000.), 5000.);
    assert!(rgb.iter().all(|v| (v - 0.18).abs() < 0.001), "{rgb:?}");
    assert!(p.as_shot_white_balance(&m).is_some());
    assert!(CameraProfile::camera_matrix_default(&Metadata::default()).is_none());
}

#[test]
fn white_balance_darkens_no_raw_channel() {
    // At 2000 K red is the camera white's largest channel, at 50000 K blue.
    let m = x100f();
    let p = CameraProfile::camera_matrix_default(&m).unwrap();
    for t in [2000., 5000., 50000.] {
        let wb = p.white_balance(t, 0., &m).unwrap();
        let least = (0..3).map(|c| wb[c] * m.wb[c]).fold(f32::MAX, f32::min);
        assert!((least - 1.).abs() < 1e-4, "{t} K: {wb:?}");
    }
}

#[test]
fn camera_matrix_adapts_the_chosen_white_to_d50_by_bradford() {
    // A color lit by the chosen white, white balanced, comes out as its XYZ adapted from
    // that white to D50, as the DNG SDK renders a profile without forward matrices.
    let m = x100f();
    let p = CameraProfile::camera_matrix_default(&m).unwrap();
    let cm = p.color1.unwrap();
    let xyz = |[x, y]: [f32; 2]| [x / y, 1., (1. - x - y) / y];
    let patch = [0.3, 0.2, 0.1];
    for (t, tint) in [(3000., 0.), (6500., 20.), (12000., -50.)] {
        let white = xyz(temperature::xy(t, tint));
        let (camera, neutral) = (mul(cm, patch), mul(cm, white));
        let balanced: [f32; 3] = std::array::from_fn(|c| camera[c] / neutral[c]);
        let got = mul(p.camera_matrix_at(t, tint), balanced);
        let adapt = crate::model::white_balance::map_white(white, xyz([0.3457, 0.3585]));
        let want = mul(XYZ_TO_PRO, mul(adapt, patch));
        assert!(
            (0..3).all(|c| (got[c] - want[c]).abs() < 1e-3),
            "{t} K: {got:?} {want:?}"
        );
    }
}

#[test]
fn looks_and_saved_edits_keep_their_bases_white_adaptation() {
    // A look composed on RAWmakase Standard (a .cube or Creative look takes the look's
    // name), RAWmakase Color, a fitted Camera Look and a profile read back from a saved
    // edit adapt the chosen white as their base does; a fitted look's grey tint stays
    // in front of the adaptation.
    let m = x100f();
    let standard = open::standard(&m).unwrap();
    let cube = "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n0.9 0.95 1\n";
    let look = standard.with_cube_for_test(cube).unwrap();
    assert_ne!(look.name, standard.name);
    let fitted = fitted::with_look(&standard, &fitted::FittedLook::identity()).unwrap();
    let saved: CameraProfile =
        serde_json::from_str(&serde_json::to_string(&look).unwrap()).unwrap();
    let gains = [1.02, 0.97, 1.01];
    let tinted = fitted::with_grey_gains(&fitted, gains);
    for (t, tint) in [(2800., 0.), (12000., -40.)] {
        let base = standard.camera_matrix_at(t, tint);
        assert_ne!(
            base,
            standard.camera_matrix(t),
            "{t} K adapts its own white"
        );
        for p in [&look, &open::color(&m).unwrap(), &fitted, &saved] {
            assert_eq!(p.camera_matrix_at(t, tint), base, "{} at {t} K", p.name);
        }
        // Linear ProPhoto grey from camera neutral, tinted by the grey gains.
        let grey = |m: Matrix| mul(m, [1.; 3]);
        let (want, got) = (grey(base), grey(tinted.camera_matrix_at(t, tint)));
        for c in 0..3 {
            assert!(
                (got[c] / want[c] - gains[c]).abs() < 1e-4,
                "{t} K: {got:?} {want:?}"
            );
        }
    }
}

#[test]
#[allow(clippy::approx_constant)] // Exact matrix coefficients, not mathematical constants.
fn profiles_with_forward_matrices_keep_them_at_every_white() {
    // A single-illuminant DCP's ForwardMatrix, from a published profile, beside the
    // ColorMatrix it was made with.
    let mut p = CameraProfile::camera_matrix_default(&x100f()).unwrap();
    p.name = "RAWmakase Standard".into();
    let forward = [
        [0.7978, 0.1352, 0.0313],
        [0.288, 0.7119, 0.0001],
        [0., 0., 0.8251],
    ];
    (p.forward1, p.forward2) = (forward, forward);
    for (t, tint) in [(2800., 0.), (6504., 0.), (12000., -40.)] {
        assert_eq!(p.camera_matrix_at(t, tint), p.camera_matrix(t));
    }
}

#[test]
fn fitted_matrix_bases_and_their_looks_keep_their_forward_matrix() {
    // A fitted matrix base derives its ColorMatrix from its forward matrix, so the
    // ColorMatrix at D65 gives back that forward matrix: still a forward matrix of its
    // own, kept at every white, under a look and from a saved edit.
    let m = Metadata {
        wb: [2., 1., 1.5],
        ..x100f()
    };
    let forward = [
        [0.7978, 0.1352, 0.0313],
        [0.288, 0.7119, 0.0001],
        [0., 0., 0.8251],
    ];
    let base = fitted::matrix_base(&m, forward).unwrap();
    let look = fitted::with_look(&base, &fitted::FittedLook::identity()).unwrap();
    let saved: CameraProfile =
        serde_json::from_str(&serde_json::to_string(&look).unwrap()).unwrap();
    for p in [&base, &look, &saved] {
        for (t, tint) in [(3000., 0.), (12000., -40.)] {
            assert_eq!(
                p.camera_matrix_at(t, tint),
                p.camera_matrix(t),
                "{}",
                p.name
            );
        }
    }
}

#[test]
fn a7cr_native_units_use_their_own_daylight_metadata() {
    for (daylight, expected) in [
        ([2569., 1024., 1800.], [0.9432, 1., 0.9994]),
        ([2610., 1024., 1771.], [0.9284, 1., 1.0158]),
    ] {
        let mut m = Metadata {
            make: "Sony".into(),
            model: "ILCE-7CR".into(),
            wb_presets: daylight_preset(daylight),
            ..x100f()
        };
        let mut profile = CameraProfile::camera_matrix_default(&m).unwrap();
        profile.calibration_signature = "com.adobe".into();
        assert_eq!(profile.neutral_calibration(&m), expected);
        m.model = "A7CR".into();
        assert_eq!(profile.neutral_calibration(&m), expected);
        m.wb_presets.daylight = None;
        assert_eq!(profile.neutral_calibration(&m), [1.; 3]);
        m.wb_presets.daylight = Some([0., 1024., 1800.]);
        assert_eq!(profile.neutral_calibration(&m), [1.; 3]);
        m.wb_presets.daylight = Some(daylight);
        profile.calibration_signature.clear();
        assert_eq!(profile.neutral_calibration(&m), [1.; 3]);
    }
}
#[test]
fn phone_module_profiles_fit_the_module_that_took_the_photo() {
    // Camera Raw's picks, checked against its CameraProfileDigest for raw.pixls.us DNGs.
    let fits = |make: &str, model: &str, focal_35mm: f32, lens: &str, camera: &str| {
        let m = Metadata {
            make: make.into(),
            model: model.into(),
            focal_35mm,
            lens_model: lens.into(),
            ..x100f()
        };
        let mut p = CameraProfile::camera_matrix_default(&m).unwrap();
        p.camera = camera.into();
        p.ensure_camera(&m).is_ok()
    };
    let pixel = |f, lens, module: &str| {
        fits(
            "Google",
            "Pixel 7 Pro",
            f,
            lens,
            &format!("Google Pixel 7 Pro {module} Camera"),
        )
    };
    assert!(pixel(117., "", "Telephoto"));
    assert!(!pixel(117., "", "Wide"));
    assert!(pixel(24., "", "Wide"));
    assert!(!pixel(24., "", "Front"));
    assert!(pixel(13., "", "Ultrawide"));
    assert!(pixel(24., "Pixel 7 Pro front camera 2.7mm f/2.2", "Front"));
    assert!(!pixel(0., "", "Wide"));
    // Pixel 4 XL at 43 mm took its Rear Telephoto profile; Pixel 6 Pro its Rear Main.
    assert!(fits(
        "Google",
        "Pixel 4 XL",
        43.,
        "",
        "Google Pixel 4 XL Rear Telephoto Camera"
    ));
    assert!(fits(
        "Google",
        "Pixel 6 Pro",
        24.,
        "",
        "Google Pixel 6 Pro Rear Main Camera"
    ));
    let galaxy = |model: &str, f, camera: &str| fits("samsung", model, f, "", camera);
    assert!(galaxy(
        "Galaxy S23 Ultra",
        230.,
        "Samsung Galaxy S23 Ultra Rear Super Telephoto Camera"
    ));
    assert!(!galaxy(
        "Galaxy S23 Ultra",
        230.,
        "Samsung Galaxy S23 Ultra Rear Telephoto Camera"
    ));
    assert!(galaxy(
        "Galaxy S23 Ultra",
        69.,
        "Samsung Galaxy S23 Ultra Rear Telephoto Camera"
    ));
    // Another phone whose name extends this one's is not a module.
    assert!(!galaxy(
        "Galaxy S23",
        23.,
        "Samsung Galaxy S23 Ultra Rear Wide Camera"
    ));
    assert!(galaxy(
        "Galaxy S23",
        23.,
        "Samsung Galaxy S23 Rear Wide Camera"
    ));
    // Nor is any other suffix.
    assert!(!fits("Ricoh", "GXR", 28., "", "Ricoh GXR MOUNT A12"));
}

#[test]
fn profiles_fit_under_the_names_adobe_uses() {
    let fits =
        |make: &str, model: &str, normalized: (&str, &str), focal_35mm: f32, camera: &str| {
            let m = Metadata {
                make: make.into(),
                model: model.into(),
                adobe_names: crate::cameras::adobe_names(make, model, normalized),
                focal_35mm,
                ..x100f()
            };
            let mut p = CameraProfile::camera_matrix_default(&m).unwrap();
            p.camera = camera.into();
            p.ensure_camera(&m).is_ok()
        };
    // Spaces and underscores.
    assert!(fits(
        "Nikon",
        "Z 6_2",
        ("Nikon", "Z 6_2"),
        0.,
        "Nikon Z 6 2"
    ));
    assert!(fits(
        "Nikon",
        "Z50_2",
        ("Nikon", "Z50_2"),
        0.,
        "Nikon Z 50 2"
    ));
    assert!(fits(
        "Fujifilm",
        "GFX100RF",
        ("Fujifilm", "GFX100RF"),
        0.,
        "Fujifilm GFX 100RF"
    ));
    assert!(!fits("Nikon", "Z 6_2", ("Nikon", "Z 6_2"), 0., "Nikon Z 6"));
    // LibRaw's canonical name for a regional twin.
    assert!(fits(
        "Panasonic",
        "DC-G95",
        ("Panasonic", "DC-G99"),
        0.,
        "Panasonic DC-G99"
    ));
    assert!(fits(
        "Panasonic",
        "DC-GX880",
        ("Panasonic", "DC-GF10"),
        0.,
        "Panasonic DC-GF10"
    ));
    assert!(!fits(
        "Panasonic",
        "DC-G95",
        ("Panasonic", "DC-G95"),
        0.,
        "Panasonic DC-G99"
    ));
    // Twins LibRaw names as themselves, which Camera Raw profiles as the G99 (#664).
    for model in ["DC-G97", "DC-G95D", "DC-G99D", "DC-G99M2"] {
        assert!(
            fits(
                "Panasonic",
                model,
                ("Panasonic", model),
                0.,
                "Panasonic DC-G99"
            ),
            "{model}"
        );
    }
    // The Lumix DC-S5D shares the DC-S5's Adobe profiles (#1683).
    assert!(fits(
        "Panasonic",
        "DC-S5D",
        ("Panasonic", "DC-S5D"),
        0.,
        "Panasonic DC-S5"
    ));
    // The make Adobe spells otherwise, and the table.
    assert!(fits(
        "OM Digital",
        "OM-5",
        ("OM Digital", "OM-5"),
        0.,
        "OM Digital Solutions OM-5"
    ));
    assert!(fits(
        "Olympus",
        "E-M10MarkIIIS",
        ("Olympus", "E-M10MarkIIIS"),
        0.,
        "Olympus E-M10 Mark III"
    ));
    assert!(fits(
        "Samsung",
        "SM-G965F",
        ("Samsung", "SM-G965F"),
        0.,
        "Samsung Galaxy S9+"
    ));
    assert!(!fits(
        "Samsung",
        "SM-G965F",
        ("Samsung", "SM-G965F"),
        0.,
        "Samsung Galaxy S9"
    ));
    // Older Google phones, and a phone's module under its Adobe name.
    assert!(fits(
        "Google",
        "Pixel 2 XL",
        ("Google", "Pixel 2 XL"),
        0.,
        "Pixel 2 XL-Google-google"
    ));
    assert!(fits(
        "Huawei",
        "VOG-L29",
        ("Huawei", "VOG-L29"),
        27.,
        "HUAWEI P30 Pro Rear Main Camera"
    ));
    assert!(!fits(
        "Huawei",
        "VOG-L29",
        ("Huawei", "VOG-L29"),
        125.,
        "HUAWEI P30 Pro Rear Main Camera"
    ));
    // Huawei's "Rear Wide" is its ultrawide module; Google's "Wide" is the main one.
    let huawei = |focal, camera| fits("Huawei", "VOG-L29", ("Huawei", "VOG-L29"), focal, camera);
    assert!(!huawei(27., "HUAWEI P30 Pro Rear Wide Camera"));
    assert!(huawei(16., "HUAWEI P30 Pro Rear Wide Camera"));
    assert!(fits(
        "Google",
        "Pixel 7 Pro",
        ("Google", "Pixel 7 Pro"),
        24.,
        "Google Pixel 7 Pro Wide Camera"
    ));
    // Fujifilm's "FinePix" series prefix: the RAW decoder strips it while Adobe's DCP
    // UniqueCameraModel keeps it (e.g. HS30EXR and its HS33EXR twin).
    assert!(fits(
        "Fujifilm",
        "HS30EXR",
        ("Fujifilm", "HS30EXR"),
        0.,
        "Fujifilm FinePix HS30EXR"
    ));
    assert!(fits(
        "Fujifilm",
        "HS33EXR",
        ("Fujifilm", "HS30EXR"),
        0.,
        "Fujifilm FinePix HS30EXR"
    ));
    assert!(fits(
        "Fujifilm",
        "X100",
        ("Fujifilm", "X100"),
        0.,
        "Fujifilm FinePix X100"
    ));
    assert!(!fits(
        "Fujifilm",
        "HS30EXR",
        ("Fujifilm", "HS30EXR"),
        0.,
        "Fujifilm FinePix HS20EXR"
    ));
    assert!(!fits(
        "Fujifilm",
        "FinePix",
        ("Fujifilm", "FinePix"),
        0.,
        "Fujifilm"
    ));
}

#[test]
fn the_embedded_profile_renders_with_camera_raws_default_tone_curve() {
    use crate::camera_data::Source;
    for m in [
        Metadata {
            source: Source::Rendered,
            ..Default::default()
        },
        Metadata {
            source: Source::Rendered,
            make: "Apple".into(),
            model: "iPhone 15".into(),
            ..Default::default()
        },
    ] {
        let p = CameraProfile::embedded(&m);
        assert!(p.is_embedded());
        assert!(p.ensure_camera(&m).is_ok());
        for v in [
            [0.0, 0.0, 0.0],
            [0.18, 0.18, 0.18],
            [0.9, 0.2, 0.05],
            [1.0, 1.0, 1.0],
        ] {
            // camera_color, as pixel.rs runs S1: the color is linear ProPhoto as it is.
            let rgb = p.camera_color(v, p.camera_matrix(6500.), 6500.);
            let pro = mul(RGB_TO_PRO, rgb);
            for c in 0..3 {
                assert!((pro[c] - v[c]).abs() < 1e-5, "{v:?} -> {pro:?}");
            }
        }
        // finish converts to the working RGB, which leaves greys grey.
        let out = mul(RGB_TO_PRO, p.finish([0.5; 3]));
        let want = crate::camera_profiles::default_tone_at(0.5);
        for c in 0..3 {
            assert!((out[c] - want).abs() < 1e-5, "{out:?} vs {want}");
        }
    }
}

#[test]
fn linear_dng_analog_balance_scales_the_camera_neutral() {
    // Samples stored with AnalogBalance 2, 1, ½ (and `wb` of them): a white
    // set by temperature balances them as the profile's neutral times those
    // gains, and the as-shot temperature is the same as without them.
    let plain = Metadata {
        dng_analog_balance: None,
        ..x100f()
    };
    let p = CameraProfile::camera_matrix_default(&plain).unwrap();
    let gains = [2., 1., 0.5];
    let stored = Metadata {
        wb: std::array::from_fn(|c| plain.wb[c] / gains[c]),
        dng_analog_balance: Some(gains),
        ..plain.clone()
    };
    let as_shot = p.as_shot_white_balance(&plain).unwrap();
    let with = p.as_shot_white_balance(&stored).unwrap();
    assert!((as_shot[0] - with[0]).abs() < 1. && (as_shot[1] - with[1]).abs() < 0.01);
    // The balanced samples are the same: stored samples (plain ones times the
    // gains) times their `wb` (plain over the gains) are the plain ones times
    // theirs, so the white's gains on top must be the same too.
    let a = p.white_balance(5500., 0., &plain).unwrap();
    let b = p.white_balance(5500., 0., &stored).unwrap();
    for c in 0..3 {
        assert!((a[c] - b[c]).abs() < 1e-4, "{a:?} {b:?}");
    }
}

/// A look whose curve is the identity applies no curve in HDR, as Camera Raw 18.7
/// renders a `.cube` look's: light above four stops over white is not held at 16, as
/// a curve that ends at white holds it.
#[test]
fn an_identity_look_curve_leaves_hdr_light_above_sixteen() {
    let base = CameraProfile::camera_matrix_default(&x100f()).unwrap();
    let identity = base
        .clone()
        .with_test_look(1, |_| 1., &[[0., 0.], [1., 1.]]);
    assert_eq!(identity.hdr_look(), None);
    let tone = identity.hdr_tone().unwrap();
    let plain = base.finish_hdr([40.; 3], &tone, None);
    let looked = identity.finish_hdr([40.; 3], &tone, identity.hdr_look().as_ref());
    assert!(
        looked
            .iter()
            .zip(plain)
            .all(|(a, b)| (a - b).abs() < 1e-3 * b),
        "{looked:?} {plain:?}"
    );
    assert!(looked.iter().all(|v| *v > 20.), "{looked:?}");
    let lifting = base.with_test_look(1, |_| 1., &[[0., 0.], [0.5, 0.6], [1., 1.]]);
    assert!(lifting.hdr_look().is_some());
}

/// An ordinary profile's sRGB-encoded look table renders in HDR as in SDR below white,
/// and keeps light above it (Camera Raw 18.7's HDR render of the Leica D-Lux 7's Adobe
/// Standard); an HDR profile's looks up the sRGB encoding of the overrange-encoded
/// value (its render of Nikon's Camera Standard HDR on the Z5 II and Z50 II,
/// docs/records/hdr-stage1-results.md#srgb-encoded-tables).
#[test]
fn srgb_encoded_tables_render_in_hdr() {
    let profile = CameraProfile::camera_matrix_default(&x100f())
        .unwrap()
        .with_test_srgb_look();
    let tone = profile.hdr_tone().unwrap();
    let below = [0.2, 0.15, 0.1];
    let hdr = profile.finish_hdr(below, &tone, None);
    assert!(hdr.iter().all(|v| v.is_finite() && *v > 0.), "{hdr:?}");
    let bright = profile.finish_hdr([6., 5., 4.], &tone, None);
    assert!(
        bright.iter().all(|v| v.is_finite() && *v > 2.),
        "{bright:?}"
    );
    let hdr = profile.as_hdr_for_test();
    let tone = hdr.hdr_tone().unwrap();
    let plain = CameraProfile {
        look: None,
        ..hdr.clone()
    };
    for p in [below, [6., 5., 4.]] {
        let table = hdr.look.as_ref().unwrap();
        // The table's own lookup (of the sRGB-encoded value) on the overrange encoding,
        // then the rest of the finish.
        let looked = table
            .apply(p.map(overrange::encode), None, 0.)
            .map(overrange::decode);
        let expected = plain.finish_hdr(looked, &tone, None);
        let got = hdr.finish_hdr(p, &tone, None);
        assert!(
            got.iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() <= 1e-4 * b.abs().max(1.)),
            "{p:?}: {got:?} {expected:?}"
        );
    }
}

#[test]
fn profile_table_clamps_negative_channels_before_hue_conversion() {
    let profile = CameraProfile::camera_matrix_default(&x100f())
        .unwrap()
        .with_test_srgb_look();
    let table = profile.look.as_ref().unwrap();
    for p in [
        [-0.08, 0.04, 0.01],
        [0.05, -0.03, 0.02],
        [0.02, 0.01, -0.06],
        [-0.05, -0.02, -0.01],
    ] {
        let got = table.apply(p, None, 0.);
        let want = table.apply(p.map(|v| v.max(0.)), None, 0.);
        assert_eq!(got, want, "{p:?}");
        assert!(got.iter().all(|v| v.is_finite() && *v >= 0.), "{got:?}");
    }
}

#[test]
fn default_tone_inv_at_inverts_default_tone_at() {
    assert_eq!(default_tone_inv_at(0.), 0.);
    assert_eq!(default_tone_inv_at(1.), 1.);
    assert_eq!(default_tone_inv_at(-0.5), 0.);
    assert_eq!(default_tone_inv_at(1.5), 1.);
    assert_eq!(default_tone_inv_at(f32::NAN), 0.);
    for i in 0..=2048 {
        let x = i as f32 / 2048.;
        let y = default_tone_at(x);
        let back = default_tone_inv_at(y);
        assert!((back - x).abs() <= 1e-5, "{x} -> {y} -> {back}");
        let y2 = default_tone_at(back);
        assert!((y2 - y).abs() <= 1e-6, "{y} -> {back} -> {y2}");
    }
}

#[test]
fn pv2012_tone_is_permutation_symmetric_clamps_before_mid_and_inverts_exactly() {
    // Linear curve is the exact identity.
    for p in [[0.8, 0.35, 0.05], [0.1, 0.9, 0.4], [0.5, 0.5, 0.5]] {
        let got = pv2012_tone(p, |x| x);
        for c in 0..3 {
            assert!((got[c] - p[c]).abs() < 1e-6, "{p:?} -> {got:?}");
        }
    }
    // Exact channel permutation symmetry and hue-ratio preservation.
    let base = [0.78_f32, 0.27, 0.04];
    let ref_out = pv2012_tone(base, default_tone_at);
    let perms = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for perm in perms {
        let q = [base[perm[0]], base[perm[1]], base[perm[2]]];
        let out = pv2012_tone(q, default_tone_at);
        for c in 0..3 {
            assert!(
                (out[c] - ref_out[perm[c]]).abs() < 1e-6,
                "perm {perm:?}: {out:?} vs {ref_out:?}"
            );
        }
        // Round-trip inversion with default_tone_inv_at.
        let back = pv2012_tone(out, default_tone_inv_at);
        for c in 0..3 {
            assert!(
                (back[c] - q[c]).abs() < 2e-5,
                "{q:?} -> {out:?} -> {back:?}"
            );
        }
    }
    // Clamping order: extreme corner where unclamped o_lo < 0 clamps o_lo to 0 before mid.
    let corner = [1.0_f32, 0.28125, 0.0];
    let inv = pv2012_tone(corner, default_tone_inv_at);
    assert_eq!(inv[2], 0.);
    assert!((inv[1] - 0.28125 * inv[0]).abs() < 1e-6, "{inv:?}");
    // Embedded profile finish_rendered matches pv2012_tone followed by PRO_TO_RGB,
    // while finish stays on DNG RGBTone.
    let embedded = CameraProfile::embedded(&Metadata::default());
    let via_finish_rendered = embedded.finish_rendered(base);
    let via_pv2012 = mul(PRO_TO_RGB, pv2012_tone(base, default_tone_at));
    for c in 0..3 {
        assert!((via_finish_rendered[c] - via_pv2012[c]).abs() < 1e-6);
    }
    let via_raw_finish = embedded.finish(base);
    assert!(
        (0..3).any(|c| (via_raw_finish[c] - via_finish_rendered[c]).abs() > 1e-3),
        "finish_rendered should differ from DNG RGBTone finish on saturated input"
    );
}

#[test]
fn open_profiles_preserve_hue_for_out_of_gamut_samples() {
    // Canon EOS R50 D65 ColorMatrix: inverting it into ProPhoto RGB drives green
    // negative on narrowband purple/blue LEDs. RAWmakase Standard and Color clamp
    // negative ProPhoto channels toward achromatic so hue is preserved instead of
    // twisting purple into electric blue.
    let m = Metadata {
        make: "Canon".into(),
        model: "EOS R50".into(),
        cam_xyz: [
            [0.9269, -0.2012, -0.1107],
            [-0.3990, 1.1762, 0.2527],
            [-0.0569, 0.2093, 0.4913],
        ],
        wb: [1.7265625, 1.0, 1.6953125],
        ..Metadata::default()
    };
    let standard = open::standard(&m).unwrap();
    let color = open::color(&m).unwrap();
    let mut custom_look = color.clone();
    custom_look.name = "Artistic 01".into();
    let plain = CameraProfile::camera_matrix_default(&m).unwrap();
    let fuji_base = film_looks::base(&m).unwrap();

    // Narrowband purple LED sample in camera RGB.
    let led = [0.05, 0.02, 0.25];
    let t = 6504.;
    let raw_pro = mul(plain.camera_matrix_at(t, 0.), led);
    assert!(
        raw_pro[1] < -0.05,
        "test sample must drive ProPhoto green negative: {raw_pro:?}"
    );

    // Default (camera matrix) stays untouched for Camera Raw / DNG parity.
    assert!(!plain.uses_open_gamut_clamp());
    let plain_pro = mul(
        RGB_TO_PRO,
        plain.camera_color(led, plain.camera_matrix_at(t, 0.), t),
    );
    assert!(
        (plain_pro[1] - raw_pro[1]).abs() < 1e-5,
        "Default (camera matrix) must not be altered: {plain_pro:?} vs {raw_pro:?}"
    );
    // Fuji-ish film looks keep both illuminants' color2 set and stay unclamped.
    assert!(!fuji_base.uses_open_gamut_clamp());
    let fuji_looks = film_looks::listed(&m);
    assert!(!fuji_looks.is_empty());
    assert!(fuji_looks.iter().all(|p| !p.uses_open_gamut_clamp()));

    for profile in [&standard, &color, &custom_look] {
        assert!(
            profile.uses_open_gamut_clamp(),
            "{} should use the open gamut clamp",
            profile.name
        );
        let mat = profile.camera_matrix_at(t, 0.);
        let rgb = profile.camera_color(led, mat, t);
        let pro = mul(RGB_TO_PRO, rgb);

        // No negative ProPhoto channels survive into the tone curve.
        assert!(
            pro.iter().all(|&v| v >= -1e-6),
            "{}: negative ProPhoto channel: {pro:?}",
            profile.name
        );

        // Hue preservation: the middle channel keeps its exact fractional position
        // between the smallest and largest channels of the unclamped ProPhoto color.
        let ach = raw_pro[0].max(raw_pro[1]).max(raw_pro[2]);
        let mn = raw_pro[0].min(raw_pro[1]).min(raw_pro[2]);
        let expected_r = ach - (ach - raw_pro[0]) * (ach / (ach - mn));
        assert!(
            (pro[0] - expected_r).abs() < 1e-4,
            "{}: expected hue-preserving R={expected_r}, got {pro:?}",
            profile.name
        );

        // Exposure linearity (homogeneous of degree 1).
        let doubled = profile.camera_color(led.map(|v| v * 2.), mat, t);
        for c in 0..3 {
            assert!(
                (doubled[c] - rgb[c] * 2.).abs() < 1e-5,
                "{}: not linear in exposure: {doubled:?} vs {:?}",
                profile.name,
                rgb.map(|v| v * 2.)
            );
        }

        // In-gamut samples are untouched.
        let in_gamut = [0.18, 0.20, 0.16];
        let in_rgb = profile.camera_color(in_gamut, mat, t);
        let want_rgb = plain.camera_color(in_gamut, plain.camera_matrix_at(t, 0.), t);
        for c in 0..3 {
            assert!(
                (in_rgb[c] - want_rgb[c]).abs() < 1e-6,
                "{}: in-gamut sample shifted: {in_rgb:?} vs {want_rgb:?}",
                profile.name
            );
        }
    }
}

/// Luminance of linear ProPhoto RGB (D50).
fn luminance_pro(p: [f32; 3]) -> f32 {
    0.2880402 * p[0] + 0.7118741 * p[1] + 0.0000857 * p[2]
}

/// HSV hue (0–1) and saturation of linear RGB.
fn hue_sat(p: [f32; 3]) -> (f32, f32) {
    let hi = p.into_iter().fold(0f32, f32::max);
    let lo = p.into_iter().fold(f32::MAX, f32::min);
    let d = hi - lo;
    let h = if d < 1e-9 {
        0.
    } else if hi == p[0] {
        ((p[1] - p[2]) / d).rem_euclid(6.) / 6.
    } else if hi == p[1] {
        ((p[2] - p[0]) / d + 2.) / 6.
    } else {
        ((p[0] - p[1]) / d + 4.) / 6.
    };
    (h, if hi > 0. { d / hi } else { 0. })
}

/// An ordinary profile's linear look table renders in HDR as in SDR up to scene value
/// 1, and above it its hue shift fades out over `HDR_TABLE_FADE` stops in place of
/// holding its top slice's, its saturation scale kept
/// (docs/records/hdr-stage1-results.md#hue-above-white).
#[test]
fn look_tables_fade_out_above_scene_value_one_in_hdr() {
    // Every hue shifted 10° and its saturation halved, at every value.
    let table = Table {
        dims: [4, 2, 2],
        data: vec![[10., 0.5, 1.]; 16],
        srgb: false,
    };
    let warm = [0.8, 0.4, 0.1];
    assert_eq!(table.apply_hdr(warm), table.apply(warm, None, 0.));
    // Past the fade the hue is the light's own and the saturation still halved.
    let far = warm.map(|v| v * 1.25 * HDR_TABLE_FADE.exp2());
    let ((h, s), (h0, s0)) = (hue_sat(table.apply_hdr(far)), hue_sat(far));
    assert!((h - h0).abs() < 1e-4, "{h} {h0}");
    assert!((s - s0 * 0.5).abs() < 1e-4, "{s} {s0}");
    // Half way, about half the hue shift.
    let half = warm.map(|v| v * 1.25 * (HDR_TABLE_FADE / 2.).exp2());
    let shift = (hue_sat(table.apply_hdr(half)).0 - hue_sat(half).0) * 360.;
    assert!((4. ..6.).contains(&shift), "{shift}");
}

/// An sRGB-encoded look table (a camera-matching profile's) holds its top slice above
/// scene value 1, as measured (docs/records/hdr-stage1-results.md#srgb-encoded-tables).
#[test]
fn an_srgb_encoded_look_table_holds_its_top_slice_in_hdr() {
    let table = Table {
        dims: [4, 2, 2],
        data: vec![[10., 0.5, 1.]; 16],
        srgb: true,
    };
    for v in [0.5f32, 1.5, 3., 8.] {
        let p = [0.8, 0.4, 0.1].map(|c| c * v);
        assert_eq!(table.apply_hdr(p), table.apply(p, None, 0.), "{v}");
    }
}

/// Through the whole HDR finish, the look table's fade and then the profile's curve
/// channel by channel above white, brighter light stays brighter: every channel and the
/// luminance rise with it, even where a table shifts hue far near blue (a review's
/// example, which a fade keeping luminance before the curve reversed by 3.8 stops).
#[test]
fn brightness_keeps_its_order_through_the_hdr_finish() {
    let mut profile = CameraProfile::camera_matrix_default(&x100f()).unwrap();
    profile.look = Some(Table {
        dims: [4, 2, 2],
        data: vec![[60., 1.4, 1.]; 16],
        srgb: false,
    });
    let tone = profile.hdr_tone().unwrap();
    let finish = |p: [f32; 3]| mul(RGB_TO_PRO, profile.finish_hdr(p, &tone, None));
    let (dim, bright) = (finish([0.099, 1.0395, 1.98]), finish([0.1, 1.05, 2.]));
    assert!(
        luminance_pro(bright) >= luminance_pro(dim),
        "{dim:?} {bright:?}"
    );
    for k in 0..24 {
        let color = crate::color::hsv::hsv_to_rgb(k as f32 / 24. * std::f32::consts::TAU, 0.95, 1.);
        let mut last = finish(color.map(|c| c * 0.5));
        for i in 1..=600 {
            let v = 0.5 * (i as f32 / 600. * 5.).exp2();
            let out = finish(color.map(|c| c * v));
            // To float precision of the brightest channel: the matrices round a
            // channel near 0.
            let tol = 1e-5 * last.into_iter().fold(1e-3f32, f32::max);
            assert!(
                (0..3).all(|c| out[c] >= last[c] - tol),
                "hue {k}/24 at {v}: {out:?} after {last:?}"
            );
            last = out;
        }
    }
}

/// A table that takes the color out, as a camera Monochrome profile's does (its
/// saturation scale 0 in every slice), keeps it out through the HDR fade.
#[test]
fn a_monochrome_look_table_stays_neutral_through_the_hdr_fade() {
    for srgb in [false, true] {
        let table = Table {
            dims: [4, 2, 2],
            data: vec![[20., 0., 1.]; 16],
            srgb,
        };
        for i in 0..=400 {
            let v = 0.5 * (i as f32 / 400. * 5.).exp2();
            let got = table.apply_hdr([v, 0.5 * v, 0.1 * v]);
            assert!(hue_sat(got).1 < 1e-5, "sRGB {srgb}: {v} renders {got:?}");
        }
    }
}

/// Through the HDR fade luminance never falls as the light brightens, whatever the
/// hue the fade restores and however the table scales saturation: strong hue shifts
/// with the saturation scaled down and up, on saturated colors of every hue.
#[test]
fn look_tables_keep_luminance_in_order_through_the_hdr_fade() {
    for (shift, scale) in [(60., 0.3), (-90., 1.4), (150., 1.)] {
        for srgb in [false, true] {
            let table = Table {
                dims: [4, 2, 2],
                data: vec![[shift, scale, 1.]; 16],
                srgb,
            };
            for k in 0..24 {
                let hue = k as f32 / 24.;
                let color = crate::color::hsv::hsv_to_rgb(hue * std::f32::consts::TAU, 0.95, 1.);
                let mut last = 0f32;
                for i in 0..=600 {
                    let v = 0.5 * (i as f32 / 600. * 5.).exp2();
                    let y = luminance_pro(table.apply_hdr(color.map(|c| c * v)));
                    assert!(
                        y >= last * (1. - 1e-6),
                        "{shift}° ×{scale} sRGB {srgb}, hue {hue}: {v} gives {y} after {last}"
                    );
                    last = y;
                }
            }
        }
    }
}

/// Through the HDR fade the table's value scale stays the top slice's, so brighter
/// light never comes out darker however much the table brightens: a value scale of 10,
/// the most a DCP may hold, on a linear and an sRGB-encoded table.
#[test]
fn look_tables_keep_brightness_in_order_through_the_hdr_fade() {
    for srgb in [false, true] {
        let table = Table {
            dims: [4, 2, 2],
            data: vec![[10., 0.5, 10.]; 16],
            srgb,
        };
        let mut last = 0f32;
        for i in 0..=2000 {
            let v = 0.5 * (i as f32 / 2000. * 5.).exp2();
            let out = table
                .apply_hdr([v, 0.9 * v, 0.8 * v])
                .into_iter()
                .fold(0f32, f32::max);
            assert!(out > last, "sRGB {srgb}: {v} renders {out} after {last}");
            last = out;
        }
    }
}
