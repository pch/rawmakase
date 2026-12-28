use super::*;
use crate::develop::curve::ToneCurve;
use crate::develop::effects::EffectsRendering;
use rawmakase_cancel::Cancel;
fn adjust(p: [f32; 3], m: &Metadata, r: &Recipe) -> [f32; 3] {
    process_pixel(p, r, &CurveSet::new(r), camera_stage(m, r), [0., 0.], None)
}
fn fixture() -> CameraImage {
    let m = Metadata {
        width: 12,
        height: 8,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    CameraImage {
        recovered: Default::default(),
        width: 12,
        height: 8,
        pixels: (0..96)
            .map(|i| [0.02 + i as f32 / 200., 0.1 + i as f32 / 500., 0.04])
            .collect(),
        metadata: m,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}
/// A rendered file of one row of 8-bit sRGB pixels as `photo::open_source` gives it:
/// the pseudo-scene of these sRGB pixels, decoded to linear ProPhoto RGB.
pub(crate) fn rendered_fixture(srgb: &[[u8; 3]]) -> CameraImage {
    use rawmakase_model::camera_data::Source;
    use rawmakase_model::camera_profiles::RGB_TO_PRO;
    let decode = |v: u8| {
        let v = v as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let width = srgb.len() as u32;
    crate::develop::rendered::to_scene(CameraImage {
        recovered: Default::default(),
        width,
        height: 1,
        pixels: srgb
            .iter()
            .map(|p| crate::color::mul(RGB_TO_PRO, p.map(decode)))
            .collect(),
        metadata: Metadata {
            width,
            height: 1,
            source: Source::Rendered,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    })
}
/// An untouched edit of a rendered file reproduces it (on the CPU): deep shadows, mid
/// tones, saturated colors and near-white, where highlight recovery and the scene
/// tone stage's toe and default black would otherwise act.
#[test]
fn a_rendered_file_at_its_defaults_renders_as_it_is() -> anyhow::Result<()> {
    let mut srgb: Vec<[u8; 3]> = (0..=8).map(|v| [v, v, v]).collect();
    srgb.extend([
        [64, 64, 64],
        [118, 118, 118],
        [200, 30, 40],
        [20, 160, 60],
        [30, 60, 220],
    ]);
    srgb.extend((248..=255).map(|v| [v, v, v]));
    srgb.extend([[255, 250, 240], [255, 255, 200]]);
    let im = rendered_fixture(&srgb);
    let r = Recipe::for_rendered(&im.metadata);
    let out = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    let mut off = Vec::new();
    for (got, want) in out.rgb8().chunks(3).zip(&srgb) {
        if (0..3).any(|c| (got[c] as i16 - want[c] as i16).abs() > 1) {
            off.push((*want, [got[0], got[1], got[2]]));
        }
    }
    assert!(off.is_empty(), "{off:?}");
    Ok(())
}
/// A grey ramp, every 8-bit sRGB level, as a rendered file.
fn grey_ramp() -> CameraImage {
    let srgb: Vec<[u8; 3]> = (0..=255u8).map(|v| [v; 3]).collect();
    rendered_fixture(&srgb)
}
fn rendered_levels(im: &CameraImage, r: &Recipe) -> anyhow::Result<Vec<[u8; 3]>> {
    let out = crate::develop::render(im, &r.checked()?, 0, Cancel::NEVER)?;
    Ok(out.rgb8().chunks(3).map(|p| [p[0], p[1], p[2]]).collect())
}
fn near(got: [u8; 3], want: [u8; 3], tolerance: i16) -> bool {
    (0..3).all(|c| (got[c] as i16 - want[c] as i16).abs() <= tolerance)
}

/// Lightroom Classic 15.6 (Camera Raw 18.7) renders of a grey JPEG chart: Exposure
/// brightens and darkens through the default rendering, so mid-tones move more than a
/// linear gain and white stays white at −1 EV.
#[test]
fn exposure_on_a_rendered_file_follows_lightroom() -> anyhow::Result<()> {
    let im = grey_ramp();
    for (exposure, levels) in [
        (
            1.,
            [
                (48u8, 79u8),
                (96, 146),
                (128, 181),
                (192, 229),
                (240, 251),
                (255, 255),
            ],
        ),
        (
            -1.,
            [
                (48, 27),
                (96, 60),
                (128, 83),
                (192, 141),
                (240, 213),
                (255, 255),
            ],
        ),
    ] {
        let r = Recipe {
            exposure,
            ..Recipe::for_rendered(&im.metadata)
        };
        let out = rendered_levels(&im, &r)?;
        for (input, want) in levels {
            let got = out[input as usize];
            assert!(
                near(got, [want; 3], 2),
                "Exposure {exposure}: {input} -> {got:?}, Lightroom {want}"
            );
        }
    }
    Ok(())
}

/// Camera Raw 18.7 renders of saturated sRGB primary, secondary and vivid patches in
/// a rendered JPEG at Exposure −1, +1, +2 and +3: the Embedded profile's ACR3 tone
/// curve (and `rendered::scene_from_rendered`'s inverse of it) uses PV2012's
/// hue-ratio-preserving channel mixing rather than PV2010 DNG RGBTone.
#[test]
fn exposure_on_a_rendered_files_saturated_colours_follows_lightroom() -> anyhow::Result<()> {
    let patches = [
        [143u8, 1, 0], // red mid
        [206, 0, 0],   // red bright
        [0, 143, 1],   // green mid
        [0, 0, 142],   // blue mid
        [144, 143, 0], // yellow mid
        [0, 143, 143], // cyan mid
        [143, 0, 142], // magenta mid
        [216, 108, 0], // orange vivid
        [65, 0, 128],  // violet vivid
    ];
    let im = rendered_fixture(&patches);
    for (exposure, expected) in [
        (
            -1.,
            [
                [92u8, 2, 2],
                [139, 0, 0],
                [0, 93, 0],
                [0, 0, 92],
                [94, 93, 0],
                [0, 93, 93],
                [93, 0, 92],
                [150, 71, 0],
                [39, 0, 82],
            ],
        ),
        (
            1.,
            [
                [211, 13, 13],
                [255, 44, 44],
                [48, 198, 48],
                [30, 30, 197],
                [197, 196, 46],
                [93, 194, 194],
                [199, 43, 198],
                [255, 146, 66],
                [100, 29, 184],
            ],
        ),
        (
            2.,
            [
                [255, 54, 54],
                [255, 96, 95],
                [117, 235, 117],
                [76, 77, 237],
                [232, 231, 112],
                [171, 229, 229],
                [238, 110, 236],
                [255, 181, 130],
                [138, 81, 229],
            ],
        ),
        (
            3.,
            [
                [255, 108, 108],
                [255, 152, 152],
                [179, 254, 179],
                [133, 133, 255],
                [250, 250, 176],
                [221, 247, 247],
                [255, 174, 255],
                [255, 213, 185],
                [178, 143, 253],
            ],
        ),
    ] {
        let r = Recipe {
            exposure,
            ..Recipe::for_rendered(&im.metadata)
        };
        let out = rendered_levels(&im, &r)?;
        for (i, want) in expected.into_iter().enumerate() {
            let got = out[i];
            assert!(
                near(got, want, 2),
                "Exposure {exposure}: patch {i} ({:?}) -> {got:?}, Camera Raw {want:?}",
                patches[i]
            );
        }
    }
    Ok(())
}

/// An HDR master render (`r.hdr.enabled = true`) keeps `CurveSet::rendered_tone == false`
/// and GPU `P_RENDERED_TONE == 0`, while the SDR base of an HDR rendered file
/// (`r.hdr.enabled = false`) matches opening the plain SDR image and reproduces its base
/// within ±1/255.
#[test]
fn hdr_master_leaves_rendered_tone_disabled() -> anyhow::Result<()> {
    use rawmakase_model::camera_data::{HdrSource, Source};
    use rawmakase_model::camera_profiles::RGB_TO_PRO;
    use rawmakase_model::color::hdr_output::HdrTransfer;
    let srgb = [[206u8, 0, 0], [0, 143, 1], [216, 108, 0]];
    let decode = |v: u8| {
        let v = v as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let linear_pro: Vec<[f32; 3]> = srgb
        .iter()
        .map(|p| crate::color::mul(RGB_TO_PRO, p.map(decode)))
        .collect();
    let im = crate::develop::rendered::to_scene(CameraImage {
        recovered: Default::default(),
        width: srgb.len() as u32,
        height: 1,
        pixels: linear_pro.into(),
        metadata: Metadata {
            width: srgb.len() as u32,
            height: 1,
            source: Source::Rendered,
            hdr_source: Some(HdrSource {
                peak: 4.0,
                transfer: HdrTransfer::Pq,
                gain_map: false,
            }),
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    // HDR master path: rendered_tone stays false and GPU P_RENDERED_TONE stays 0.
    let mut r_hdr = Recipe::for_rendered(&im.metadata);
    r_hdr.hdr.enabled = true;
    let camera_hdr = camera_stage(&im.metadata, &r_hdr);
    let lut_hdr = CurveSet::with_photo_measures((&im).into(), &r_hdr, camera_hdr);
    assert!(!lut_hdr.rendered_tone);
    assert!(lut_hdr.hdr.is_some());
    let gpu_hdr = super::pixel_params::pixel_params_hdr(
        (&im).into(),
        &r_hdr,
        &crate::develop::filters::ResolvedFilters::none(),
    )
    .expect("supported");
    assert_eq!(gpu_hdr.get(super::pixel_params::slot::RENDERED_TONE), &[0.]);
    // SDR base rendition reproduces the SDR base within ±1/255.
    let r_sdr = Recipe::for_rendered(&im.metadata);
    let out = rendered_levels(&im, &r_sdr)?;
    for (got, want) in out.into_iter().zip(srgb) {
        assert!(near(got, want, 1), "{want:?} -> {got:?}");
    }
    Ok(())
}

/// Lightroom's renders of the same chart at Temp +25, +50 and Tint +25.
#[test]
fn white_balance_on_a_rendered_file_follows_lightroom() -> anyhow::Result<()> {
    let im = grey_ramp();
    for (temperature, tint, levels) in [
        (
            25.,
            0.,
            [
                (48u8, [70u8, 61, 45]),
                (96, [132, 117, 92]),
                (128, [170, 152, 124]),
            ],
        ),
        (
            50.,
            0.,
            [
                (48, [91, 73, 42]),
                (96, [165, 136, 87]),
                (128, [202, 170, 120]),
            ],
        ),
        (
            0.,
            25.,
            [
                (48, [52, 47, 54]),
                (96, [102, 95, 106]),
                (128, [136, 127, 140]),
            ],
        ),
    ] {
        let mut r = Recipe::for_rendered(&im.metadata);
        r.incremental_temperature = temperature;
        r.incremental_tint = tint;
        r.update_wb(&im.metadata);
        let out = rendered_levels(&im, &r)?;
        for (input, want) in levels {
            let got = out[input as usize];
            assert!(
                near(got, want, 3),
                "Temp {temperature} Tint {tint}: {input} -> {got:?}, Lightroom {want:?}"
            );
        }
    }
    Ok(())
}

/// Lightroom white-balances a rendered file's colors by a matrix, not channel gains
/// (sky at Temp −35 is 30 levels redder than gains give), and in the cool magenta
/// corner takes blue to 0. There red is 5 levels high: the matrix leaves ProPhoto blue
/// below 0 there, which the tone stage carries and Lightroom's apparently does not.
#[test]
fn white_balance_on_a_rendered_files_colours_follows_lightroom() -> anyhow::Result<()> {
    let (sky, foliage, skin, grey) = (0, 1, 2, 3);
    let im = rendered_fixture(&[[110, 150, 200], [80, 115, 55], [190, 140, 110], [39; 3]]);
    for (temperature, tint, levels) in [
        (
            -35.,
            0.,
            vec![
                (sky, [112u8, 160, 244]),
                (foliage, [35, 129, 101]),
                (skin, [172, 156, 171]),
            ],
        ),
        (
            75.,
            0.,
            vec![(sky, [203, 206, 193]), (foliage, [173, 175, 15])],
        ),
        (-75., 75., vec![(grey, [35, 47, 0])]),
    ] {
        let tolerance = if tint > 50. { 6 } else { 4 };
        let mut r = Recipe::for_rendered(&im.metadata);
        r.incremental_temperature = temperature;
        r.incremental_tint = tint;
        r.update_wb(&im.metadata);
        let out = rendered_levels(&im, &r)?;
        for (patch, want) in levels {
            let got = out[patch];
            assert!(
                near(got, want, tolerance),
                "Temp {temperature} Tint {tint}: patch {patch} -> {got:?}, Lightroom {want:?}"
            );
        }
    }
    Ok(())
}

/// Whites and Blacks act on the pseudo-scene as on a raw scene: Whites +50 lifts the
/// upper tones more than the mid-tones and keeps white white; Blacks −50 darkens shadows.
#[test]
fn whites_and_blacks_move_a_rendered_file() -> anyhow::Result<()> {
    let im = grey_ramp();
    let base = Recipe::for_rendered(&im.metadata);
    let whites = rendered_levels(
        &im,
        &Recipe {
            whites: 0.5,
            ..base.clone()
        },
    )?;
    assert!(
        whites[192][1] as i16 - 192 > whites[96][1] as i16 - 96,
        "{:?} {:?}",
        whites[96],
        whites[192]
    );
    assert_eq!(whites[255], [255; 3]);
    let blacks = rendered_levels(
        &im,
        &Recipe {
            blacks: -0.5,
            ..base
        },
    )?;
    assert!(
        blacks[32][1] < 32 && blacks[255] == [255; 3],
        "{:?} {:?}",
        blacks[32],
        blacks[255]
    );
    Ok(())
}
/// At a rendered file's defaults the render is the file, finer than 8-bit rounding, so
/// a 16-bit export reproduces it too.
#[test]
fn a_rendered_file_at_its_defaults_renders_as_it_is_in_16_bits() -> anyhow::Result<()> {
    let mut srgb: Vec<[u8; 3]> = [0u8, 1, 4, 8, 16, 32, 64, 118, 200, 250, 255]
        .iter()
        .map(|&v| [v; 3])
        .collect();
    srgb.extend([[200, 30, 40], [20, 160, 60], [30, 60, 220], [255, 250, 240]]);
    let im = rendered_fixture(&srgb);
    let r = Recipe::for_rendered(&im.metadata);
    let out = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    for (got, want) in out.pixels.iter().zip(&srgb) {
        // Saturated colors get a wider tolerance than greys: the f32 rounding of the
        // round trip (about 1e-7 relative in ProPhoto, not the inverse table's error) is
        // amplified by the ProPhoto to sRGB conversion, whose large opposing
        // coefficients and sRGB's steep slope at dark channels turn it into up to ~3
        // 16-bit levels. Greys pass through that conversion unamplified.
        let grey = want[0] == want[1] && want[1] == want[2];
        let tolerance = if grey { 2. } else { 4. } / 65535.;
        for c in 0..3 {
            let want = want[c] as f32 / 255.;
            assert!((got[c] - want).abs() < tolerance, "{got:?} vs {want}");
        }
    }
    Ok(())
}
/// Settings earlier releases saved to choose a rendering engine and its operators are
/// dropped as they are read: one engine renders every recipe.
#[test]
fn engine_and_operator_settings_of_earlier_releases_are_dropped() -> anyhow::Result<()> {
    let im = fixture();
    let plain = Recipe::for_metadata(&im.metadata);
    let mut json = serde_json::to_value(&plain)?;
    let fields = serde_json::json!({
        "engine": 3,
        "profile_tone": false,
        "wide_gamut_curves": false,
        "reference_curves": false,
        "reference_calibration": false,
        "reference_color": false,
        "contrast_model": "Original",
        "sharpening_model": "Original",
        "gamut_model": "Compress",
        "a_later_setting": 1,
    });
    for (key, value) in fields.as_object().unwrap() {
        json[key] = value.clone();
    }
    let old: Recipe = serde_json::from_value(json)?;
    // Unrelated settings a later release wrote are kept.
    assert_eq!(old.unknown.keys().collect::<Vec<_>>(), ["a_later_setting"]);
    assert!(serde_json::to_value(&old)?.get("engine").is_none());
    assert_eq!(
        crate::develop::render(&im, &old.checked()?, 0, Cancel::NEVER)?.pixels,
        crate::develop::render(&im, &plain.checked()?, 0, Cancel::NEVER)?.pixels
    );
    // A recipe saved now has none of them.
    let saved: Recipe = serde_json::from_value(serde_json::to_value(&plain)?)?;
    assert!(saved.unknown.is_empty());
    Ok(())
}

#[test]
fn switched_off_panels_render_as_if_at_their_defaults() -> anyhow::Result<()> {
    use crate::model::panels::{Panel, PanelState};
    let im = fixture();
    let mut edited = Recipe::default();
    edited.effects.vignette = -0.8;
    edited.effects.grain = 0.6;
    edited.hsl[0] = [0.4, -0.6, 0.3];
    edited.exposure = 0.3;
    let mut off = edited.clone();
    off.panels.set(Panel::Effects, PanelState::Off);
    off.panels.set(Panel::ColorMixer, PanelState::Off);
    let plain = Recipe {
        exposure: 0.3,
        ..Default::default()
    };
    let pixels = |r: &Recipe| {
        crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER).map(|out| out.pixels)
    };
    assert_ne!(pixels(&edited)?, pixels(&plain)?);
    assert_eq!(pixels(&off)?, pixels(&plain)?);
    // Through the preview renderer too, which the editor and thumbnails use.
    let mut renderer = crate::develop::PreviewRenderer::with_processor(Err(anyhow::anyhow!("CPU")));
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let preview = renderer
        .render(&im, &off, 0, None, Cancel::new(&cancel))?
        .pixels;
    assert_eq!(preview, pixels(&plain)?);
    Ok(())
}
#[test]
fn panel_switches_round_trip_and_old_recipes_have_every_panel_on() {
    use crate::model::panels::{Panel, PanelState};
    let old: Recipe =
        serde_json::from_value(serde_json::to_value(Recipe::default()).unwrap()).unwrap();
    assert!(old.panels.all_on());
    assert!(!serde_json::to_string(&old).unwrap().contains("panels"));
    let mut r = Recipe::default();
    r.panels.set(Panel::Detail, PanelState::Off);
    let back: Recipe = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back.panels.state(Panel::Detail), PanelState::Off);
    assert!(back.unknown.is_empty());
}
/// Refine Saturation is left out of recipes at its default and kept outside `effects`,
/// whose older readers reject unknown fields, so releases that predate it still open
/// every recipe.
#[test]
fn refine_saturation_is_omitted_at_its_default_and_round_trips() {
    let json = serde_json::to_value(Recipe::default()).unwrap();
    assert!(json.get("curve_saturation").is_none());
    assert!(json["effects"].get("curve_saturation").is_none());
    let r = Recipe {
        curve_saturation: 0.25,
        ..Default::default()
    };
    let back: Recipe = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back.curve_saturation, 0.25);
    assert!(back.unknown.is_empty());
    let old: Recipe = serde_json::from_value(json).unwrap();
    assert_eq!(old.curve_saturation, 1.);
}
/// Constrain Crop is left out of recipes while off, so releases that predate it open
/// every recipe that does not use it.
#[test]
fn constrain_crop_is_omitted_while_off_and_round_trips() {
    let json = serde_json::to_value(Recipe::default()).unwrap();
    assert!(json.get("constrain_crop").is_none());
    let r = Recipe {
        constrain_crop: true,
        ..Default::default()
    };
    let back: Recipe = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert!(back.constrain_crop);
    assert!(back.unknown.is_empty());
    let old: Recipe = serde_json::from_value(json).unwrap();
    assert!(!old.constrain_crop);
}
#[test]
fn reference_color_extremes_stay_finite_and_in_gamut() {
    let im = fixture();
    let mut r = Recipe {
        ..Default::default()
    };
    for amount in [-1., 0., 1.] {
        r.saturation = amount;
        r.vibrance = amount;
        r.hsl = [[amount; 3]; 8];
        r.grading = [[0.62, 1., amount]; 3];
        r.effects.global_grade = [0.3, 1., amount];
        r.effects.balance = amount;
        r.effects.blending = (amount + 1.) * 0.5;
        for p in [
            [0.; 3],
            [1.; 3],
            [1., 0., 0.],
            [0., 0., 1.],
            [0.1, 0.5, 0.2],
        ] {
            let output = adjust(p, &im.metadata, &r);
            assert!(
                output
                    .iter()
                    .all(|v| v.is_finite() && (0. ..=1.).contains(v)),
                "{output:?}"
            );
        }
    }
}

#[test]
fn geometry_orientations_and_crop() {
    let im = fixture();
    let mut r = Recipe::default();
    for rotation in 0..4 {
        r.rotation = rotation;
        let g = Geometry::new(&im, &r, 0);
        let expected = if rotation % 2 == 0 { (12, 8) } else { (8, 12) };
        assert_eq!((g.width, g.height), expected);
        let p = g.source(0.5, 0.5);
        assert!((p[0] - 5.5).abs() < 1e-5 && (p[1] - 3.5).abs() < 1e-5);
    }
    r.rotation = 0;
    r.crop = [0.25, 0.25, 0.75, 0.75];
    let g = Geometry::new(&im, &r, 0);
    assert_eq!((g.width, g.height), (6, 4));
    assert_eq!(g.source(0., 0.), [2.5, 1.5]);
    r.crop = [0., 0., 1., 1.];
    r.straighten = 40.;
    let g = Geometry::new(&im, &r, 0);
    for u in [0., 1.] {
        for v in [0., 1.] {
            let [x, y] = g.source(u, v);
            assert!((-0.501..=11.501).contains(&x));
            assert!((-0.501..=7.501).contains(&y));
        }
    }
}
#[test]
fn point_curves_match_lightroom_ramp_references() {
    // Generated sRGB ramps, exported by Lightroom 15.5.1 as 16-bit TIFF.
    // See tests/data/README.md. These isolate curves from RAW/profile errors.
    let samples: Vec<[[u16; 3]; 5]> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/data/lightroom-point-curves.json"
    )))
    .unwrap();
    let curve = |points: &[[f32; 2]]| ToneCurve {
        points: points.iter().map(|p| p.map(|v| v / 255.)).collect(),
        ..Default::default()
    };
    let clipped = curve(&[[32., 16.], [96., 120.], [200., 224.]]);
    let mut recipes = [
        Recipe::default(),
        Recipe::default(),
        Recipe::default(),
        Recipe::default(),
    ];
    recipes[0].curve = curve(&[
        [0., 0.],
        [48., 24.],
        [128., 142.],
        [200., 224.],
        [255., 255.],
    ]);
    recipes[1].effects.channels[0] = curve(&[[0., 12.], [72., 52.], [170., 195.], [255., 244.]]);
    recipes[1].effects.channels[2] = curve(&[[0., 0.], [64., 86.], [192., 168.], [255., 255.]]);
    recipes[2].curve = clipped.clone();
    recipes[3].effects.channels[0] = clipped;
    recipes[3].effects.channels[2] = curve(&[[0., 0.], [64., 180.], [192., 64.], [255., 255.]]);
    for (case, recipe) in recipes.iter().enumerate() {
        let lut = CurveSet::new(recipe);
        let mut sum = 0.;
        let mut count = 0;
        let mut peak = 0f32;
        for (i, sample) in samples.iter().enumerate() {
            // Master curves still have a measured saturated-color residual;
            // only the neutral strip has the tight equivalence established here.
            if case % 2 == 0 && i >= 32 {
                continue;
            }
            let input = sample[0].map(|v| srgb_decode(v as f32 / 65535.));
            let actual = apply_reference_curves(input, recipe, &lut, None)
                .map(|v| srgb_encode(v).clamp(0., 1.));
            for (a, expected) in actual.into_iter().zip(sample[case + 1]) {
                let error = (a - expected as f32 / 65535.).abs();
                sum += error;
                peak = peak.max(error);
                count += 1;
            }
        }
        let mean = sum / count as f32;
        assert!(
            mean < 0.0001 && peak < 0.006,
            "case {case}: MAE {mean}, max {peak}"
        );
        if case % 2 == 0 {
            assert!(mean < 0.00003, "neutral MAE {mean}");
        }
    }
}

#[test]
fn viewport_matches_full_export_with_detail_and_geometry() -> Result<()> {
    let im = fixture();
    let mut r = Recipe {
        rotation: 1,
        straighten: 8.,
        noise_luma: 0.2,
        noise_chroma: 0.3,
        sharpening: 0.4,
        exposure: 0.5,
        camera_exposure: 0.15,
        vibrance: 0.6,
        grading: [[0.6, 0.3, 0.1]; 3],
        ..Default::default()
    };
    r.effects.calibration = [[0.2, -0.3], [-0.4, 0.5], [0.6, -0.7]];
    r.effects.shadow_tint = 0.3;
    r.curve.insert([0.4, 0.5]);
    r.effects.channels[0].insert([0.6, 0.7]);
    let full = render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    let tile = render_region(&im, &r.checked()?, [1, 2, 4, 5])?;
    for y in 0..5 {
        for x in 0..4 {
            let a = full.pixels[(y + 2) * full.width as usize + x + 1];
            let b = tile.pixels[y * 4 + x];
            for c in 0..3 {
                assert!((a[c] - b[c]).abs() < 1e-6, "{a:?} vs {b:?}");
            }
        }
    }
    Ok(())
}
#[test]
fn wb_at_estimated_as_shot_is_continuous() {
    let m = fixture().metadata;
    let mut r = Recipe::for_metadata(&m);
    r.update_wb(&m);
    for v in r.wb {
        assert!((v - 1.).abs() < 1e-6);
    }
    r.temperature += 1.;
    r.update_wb(&m);
    for v in r.wb {
        assert!((v - 1.).abs() < 0.01);
    }
}
#[test]
fn neutral_picker_balances_channels() {
    let mut im = fixture();
    im.pixels.fill([0.4, 0.2, 0.1]);
    let r = Recipe::default();
    assert_eq!(neutral_pick(&im, &r, 0.5, 0.5), [0.5, 1., 2.]);
}
#[test]
fn neutral_picker_samples_through_optical_lens_warp() {
    use crate::model::panels::{Panel, PanelState};
    use crate::optics::{LensCorrection, Radial};
    let (w, h) = (64u32, 64u32);
    let mut pixels = vec![[0.1, 0.2, 0.4]; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if !(12..52).contains(&x) {
                pixels[(y * w + x) as usize] = [0.4, 0.2, 0.1];
            }
        }
    }
    let mut im = fixture();
    im.width = w;
    im.height = h;
    im.metadata.width = w;
    im.metadata.height = h;
    im.pixels = pixels.into();
    // Optical distortion pulling peripheral samples strongly inward toward the cool center.
    im.metadata.lens = Some(LensCorrection {
        source: "Built-in test".into(),
        default_on: true,
        distortion: Some(Radial {
            knots: vec![0., 1.],
            values: vec![1., 0.5],
        }),
        ..Default::default()
    });
    let mut r = Recipe::for_metadata(&im.metadata);
    let warped = neutral_pick(&im, &r, 0.08, 0.5);
    assert!(
        warped[0] > 1.5 && warped[2] < 0.7,
        "Expected warped pick to sample the cool inner patch, got {warped:?}"
    );
    // Always-on built-in correction stays active even when the Lens Corrections panel is bypassed.
    r.panels.set(Panel::LensCorrections, PanelState::Off);
    let builtin_while_panel_off = neutral_pick(&im, &r, 0.08, 0.5);
    assert!(
        builtin_while_panel_off[0] > 1.5 && builtin_while_panel_off[2] < 0.7,
        "Expected always-on built-in correction to stay active with panel bypassed, got {builtin_while_panel_off:?}"
    );
    // Optional built-in correction (`default_on: false`) IS bypassed when Lens Corrections is Off.
    im.metadata.lens.as_mut().unwrap().default_on = false;
    let optional_panel_off = neutral_pick(&im, &r, 0.08, 0.5);
    assert!(
        optional_panel_off[0] < 0.7 && optional_panel_off[2] > 1.5,
        "Expected optional built-in correction to be bypassed when panel is Off, got {optional_panel_off:?}"
    );
    r.panels.set(Panel::LensCorrections, PanelState::On);
    let optional_panel_on = neutral_pick(&im, &r, 0.08, 0.5);
    assert!(
        optional_panel_on[0] > 1.5 && optional_panel_on[2] < 0.7,
        "Expected optional built-in correction to apply when panel is On, got {optional_panel_on:?}"
    );
    // Turning off built-in correction reverts to the unwarped warm peripheral patch.
    r.lens_builtin = false;
    let unwarped = neutral_pick(&im, &r, 0.08, 0.5);
    assert!(
        unwarped[0] < 0.7 && unwarped[2] > 1.5,
        "Expected unwarped pick to sample the warm outer patch, got {unwarped:?}"
    );
    // Bypassing the Lens Corrections panel also disables profile-gated lens warp.
    im.metadata.lens_stand_in = im.metadata.lens.take();
    r.lens_builtin = true;
    r.lens_profile = true;
    let profile_on = neutral_pick(&im, &r, 0.08, 0.5);
    assert!(
        profile_on[0] > 1.5 && profile_on[2] < 0.7,
        "Expected profile-corrected pick to sample the cool inner patch, got {profile_on:?}"
    );
    r.panels.set(Panel::LensCorrections, PanelState::Off);
    let bypassed = neutral_pick(&im, &r, 0.08, 0.5);
    assert!(
        bypassed[0] < 0.7 && bypassed[2] > 1.5,
        "Expected bypassed Lens Corrections panel to sample the warm outer patch, got {bypassed:?}"
    );
}
#[test]
fn clipped_channels_do_not_make_magenta_highlights() -> Result<()> {
    let mut im = fixture();
    im.metadata.wb = [2.5, 1., 1.4];
    im.metadata.matrix = [
        [2.0124, -0.9049, -0.1075],
        [-0.1196, 1.564, -0.4444],
        [0.0402, -0.4608, 1.4206],
    ];
    // Every channel clipped: highlight recovery makes the pixel neutral.
    im.pixels.fill([2.5, 1., 1.4]);
    for exposure in [-3., 0., 2.] {
        let r = Recipe {
            exposure,
            ..Recipe::for_metadata(&im.metadata)
        };
        let p = render(&im, &r.checked()?, 0, Cancel::NEVER)?.pixels[0];
        assert!(
            (p[0] - p[1]).abs() < 0.0001 && (p[1] - p[2]).abs() < 0.0001,
            "{p:?}"
        );
    }
    Ok(())
}
/// The photo's maximum is measured with the camera's as-shot color: a Temperature
/// change under a profile whose matrices follow the illuminant leaves it in place.
#[test]
fn temperature_leaves_the_photos_maximum_in_place() -> anyhow::Result<()> {
    let mut im = fixture();
    for p in im.pixels.iter_mut().step_by(3) {
        *p = [0.9, 0.5, 0.2];
    }
    let profile: crate::camera_profiles::CameraProfile =
        serde_json::from_value(serde_json::json!({
            "name": "dual", "camera": "", "copyright": "",
            "color1": [[1.2, -0.1, -0.1], [-0.2, 1.1, 0.1], [0.0, 0.2, 0.9]],
            "color2": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "forward1": [[0.5, 0.3, 0.2], [0.2, 0.7, 0.1], [0.0, 0.1, 0.8]],
            "forward2": [[0.8, 0.1, 0.1], [0.3, 0.6, 0.1], [0.0, 0.0, 0.9]],
            "kelvin1": 2856.0, "kelvin2": 6504.0,
            "hue1": null, "hue2": null, "look": null, "tone": [], "exposure": 0.0
        }))?;
    let maximum = |temperature: f32| {
        let r = Recipe {
            profile: Some(std::sync::Arc::new(profile.clone())),
            temperature,
            ..Default::default()
        };
        let camera = camera_stage(&im.metadata, &r);
        CurveSet::with_photo_measures((&im).into(), &r, camera)
            .measures
            .max
    };
    assert_eq!(maximum(3000.), maximum(7500.));
    Ok(())
}
/// Under a profile without forward matrices, whose matrix follows Tint as well as
/// Temperature (`CameraProfile::camera_matrix_at`), a Tint change leaves the photo's
/// maximum in place too.
#[test]
fn tint_leaves_the_photos_maximum_in_place_without_forward_matrices() {
    let mut im = fixture();
    for p in im.pixels.iter_mut().step_by(3) {
        *p = [0.9, 0.5, 0.2];
    }
    im.metadata.cam_xyz = [[1.2, -0.1, -0.1], [-0.2, 1.1, 0.1], [0.0, 0.2, 0.9]];
    let profile = crate::camera_profiles::open::standard(&im.metadata).unwrap();
    let maximum = |tint: f32| {
        let r = Recipe {
            profile: Some(std::sync::Arc::new(profile.clone())),
            tint,
            ..Recipe::for_metadata(&im.metadata)
        };
        let camera = camera_stage(&im.metadata, &r);
        CurveSet::with_photo_measures((&im).into(), &r, camera)
            .measures
            .max
    };
    assert_eq!(maximum(-60.), maximum(60.));
}
/// The level the default black follows is the photo's 0.1th percentile of luminance:
/// a few dark pixels (a darkened red-eye pupil) move the minimum, which Blacks reads,
/// but not it.
#[test]
fn a_few_dark_pixels_move_the_minimum_but_not_the_dark_level() {
    let (width, height) = (128, 96);
    let mut im = fixture();
    im.width = width;
    im.height = height;
    im.metadata.width = width;
    im.metadata.height = height;
    im.pixels = (0..(width * height) as usize)
        .map(|i| [0.05 + (i % 128) as f32 / 400.; 3])
        .collect();
    let r = Recipe::default();
    let camera = camera_stage(&im.metadata, &r);
    let measures = |im: &CameraImage| CurveSet::with_photo_measures(im.into(), &r, camera).measures;
    let plain = measures(&im);
    for (x, y) in [(60, 40), (61, 40), (60, 41), (61, 41)] {
        im.pixels[y * width as usize + x] = [0.001; 3];
    }
    let spotted = measures(&im);
    assert!(
        spotted.min < plain.min - 3.,
        "{} {}",
        spotted.min,
        plain.min
    );
    assert_eq!(spotted.dark, plain.dark);
}
/// Every scene stage control, and the settings after the stage that read the photo.
fn scene_stage_recipe() -> Recipe {
    let mut r = Recipe {
        exposure: 0.4,
        whites: 0.5,
        blacks: -0.3,
        shadows: 0.4,
        highlights: -0.5,
        contrast: 0.3,
        saturation: 0.2,
        ..Default::default()
    };
    r.effects.dehaze = 0.3;
    r
}
/// The display render is the stages after the scene stage replayed from its output,
/// with the same photo measures: nothing after the scene stage is folded into it.
#[test]
fn the_display_render_replays_the_stages_after_the_scene_stage() {
    let im = fixture();
    let r = scene_stage_recipe();
    let camera = camera_stage(&im.metadata, &r);
    let lut = CurveSet::with_photo_measures((&im).into(), &r, camera);
    let mut tap = CurveSet::with_photo_measures((&im).into(), &r, camera);
    tap.output = PixelOutput::SceneOutput;
    for (i, p) in im.pixels.iter().enumerate() {
        let pos = [(i % 12) as f32, (i / 12) as f32];
        let shown = process_pixel(*p, &r, &lut, camera, pos, None);
        let scene = process_pixel(*p, &r, &tap, camera, pos, None);
        assert_eq!(
            shown,
            color_stage(profile_stage(scene, &r, &lut, None), &r, &lut, None)
        );
    }
}
/// A camera without color data (no matrix, no profile) renders through no profile:
/// its camera RGB as sRGB through a luminance shoulder, on the CPU only. Pinned so
/// a fitted default (Camera Look) can only change it on purpose.
#[test]
fn a_camera_without_colour_data_renders_through_no_profile() {
    let im = fixture();
    let r = Recipe::with_profiles(&im.metadata, &[]);
    assert!(r.profile.is_none());
    assert!(!super::pixel_params::supported(&r));
    let pro = mul(crate::camera_profiles::RGB_TO_PRO, [0.4, 0.2, 0.1]);
    let lut = CurveSet::new(&r);
    let out = profile_stage(pro, &r, &lut, None);
    let y = crate::color::luminance([0.4, 0.2, 0.1]);
    let k = 1. / (y + 0.82);
    for (got, want) in out.iter().zip([0.4 * k, 0.2 * k, 0.1 * k]) {
        assert!((got - want).abs() < 1e-5, "{out:?}");
    }
}
/// The camera input stage is the decoder's samples times the white balance, through
/// the render's geometry: bright channels keep what the sensor recorded, where
/// highlight reconstruction pulls them (a fitted camera matrix must not learn it).
#[test]
fn the_camera_input_stage_is_before_highlight_reconstruction() -> anyhow::Result<()> {
    let mut im = fixture();
    im.pixels[13] = [0.8, 0.5, 0.4];
    let r = Recipe {
        wb: [1.5, 1., 0.8],
        ..Default::default()
    };
    let camera = crate::develop::quality::render_stage(
        &im,
        &r,
        crate::develop::quality::Stage::CameraInput,
        Cancel::NEVER,
    )?;
    assert_eq!([camera.width, camera.height], [12, 8]);
    for (got, p) in camera.pixels.iter().zip(&im.pixels) {
        let want: [f32; 3] = std::array::from_fn(|c| p[c] * r.wb[c]);
        assert!(
            got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6),
            "{got:?} {want:?}"
        );
    }
    let recovered = crate::develop::quality::recovered(&im, Cancel::NEVER)?;
    assert_ne!(
        recovered.pixels[13], im.pixels[13],
        "the bright color is reconstructed"
    );
    Ok(())
}
/// The scene stage reads nothing computed after it: settings applied after the stage
/// leave its output unchanged.
#[test]
fn settings_after_the_scene_stage_leave_it_unchanged() -> anyhow::Result<()> {
    let im = fixture();
    let scene = |r: &Recipe| {
        crate::develop::quality::render_stage(
            &im,
            r,
            crate::develop::quality::Stage::SceneOutput,
            Cancel::NEVER,
        )
    };
    let base = scene_stage_recipe();
    let expected = scene(&base)?.pixels;
    let edits: [&dyn Fn(&mut Recipe); 10] = [
        &|r| r.contrast = -0.6,
        &|r| r.curve.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]],
        &|r| r.effects.parametric = [0.3, -0.2, 0.1, 0.],
        &|r| r.saturation = -0.5,
        &|r| r.vibrance = 0.6,
        &|r| r.hsl[2] = [0.2, -0.4, 0.3],
        &|r| r.grading[0] = [0.3, 0.4, 0.],
        &|r| {
            r.effects.vignette = -0.5;
            r.effects.vignette_style = crate::model::effects::VignetteStyle::ColorPriority;
        },
        &|r| {
            r.effects.vignette = -0.5;
            r.effects.vignette_style = crate::model::effects::VignetteStyle::PaintOverlay;
        },
        &|r| r.effects.monochrome = true,
    ];
    for (i, edit) in edits.iter().enumerate() {
        let mut r = base.clone();
        edit(&mut r);
        assert_eq!(scene(&r)?.pixels, expected, "edit {i}");
    }
    // Highlight Priority runs inside S3 and therefore changes SceneOutput.
    let mut hp = base;
    hp.effects.vignette = -0.5;
    hp.effects.vignette_style = crate::model::effects::VignetteStyle::HighlightPriority;
    assert_ne!(scene(&hp)?.pixels, expected);
    Ok(())
}
#[test]
fn exposure_reveals_retained_highlights() {
    // A photo whose highlights were rebuilt to twice the sensor's white.
    let mut im = fixture();
    for p in im.pixels.iter_mut().step_by(2) {
        *p = [2.; 3];
    }
    let pixel = |exposure: f32, v: f32| {
        let r = Recipe {
            exposure,
            ..Default::default()
        };
        let camera = camera_stage(&im.metadata, &r);
        let lut = CurveSet::with_photo_measures((&im).into(), &r, camera);
        process_pixel([v; 3], &r, &lut, camera, [0., 0.], None)
    };
    // At Exposure 0 everything above the sensor's white rolls on to the top; lower
    // Exposure separates the rebuilt levels again. The photo's maximum stays at the
    // top, as the white point follows Exposure.
    let (a, b) = (pixel(0., 1.5)[1], pixel(0., 2.)[1]);
    assert!((a - b).abs() < 1e-4, "{a} {b}");
    let (a, b) = (pixel(-2., 1.5)[1], pixel(-2., 2.)[1]);
    assert!(a < b - 0.05 && a > 0.5, "{a} {b}");
    assert!(pixel(-2., 1.)[1] < a - 0.05);
    assert!(pixel(0., 2.).iter().all(|v| v.is_finite()));
}
#[test]
fn invalid_recipes_rejected() {
    let mut r = Recipe {
        exposure: f32::NAN,
        ..Default::default()
    };
    assert!(r.validate().is_err());
    r = Recipe::default();
    r.crop = [0.5, 0., 0.4, 1.];
    assert!(r.validate().is_err());
    r = Recipe::default();
    r.curve.points = vec![[0., 0.], [0.5, 0.8], [0.4, 0.5], [1., 1.]];
    assert!(r.validate().is_err());
}
#[test]
fn perceptual_roundtrip() {
    for p in [[0.1, 0.2, 0.4], [0.8, 0.2, 0.01], [-0.01, 0.3, 1.2]] {
        let q = lab_to_srgb(srgb_to_lab(p));
        for c in 0..3 {
            assert!((p[c] - q[c]).abs() < 1e-5);
        }
    }
}
#[test]
fn hue_bands_wrap_without_discontinuity() {
    let a = hue_weights(-0.00001);
    let b = hue_weights(0.00001);
    for c in 0..8 {
        assert!((a[c] - b[c]).abs() < 0.001);
    }
    for i in 0..1000 {
        assert!((hue_weights(i as f32 / 1000.).iter().sum::<f32>() - 1.).abs() < 1e-6);
    }
}
#[test]
fn neutral_color_fast_path_matches_general_processing() {
    let metadata = Metadata {
        wb: [2., 1., 1.5],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let recipe = Recipe {
        exposure: 0.4,
        ..Recipe::default()
    };
    let fast = CurveSet::new(&recipe);
    let mut general = CurveSet::new(&recipe);
    general.color_adjustments = true;
    let camera = camera_stage(&metadata, &recipe);
    for i in 0..4096 {
        let p = [
            (i % 16) as f32 / 8.,
            ((i / 16) % 16) as f32 / 8.,
            (i / 256) as f32 / 8.,
        ];
        let a = process_pixel(p, &recipe, &fast, camera, [0., 0.], None);
        let b = process_pixel(p, &recipe, &general, camera, [0., 0.], None);
        for c in 0..3 {
            assert!((a[c] - b[c]).abs() < 2e-5, "{p:?}: {a:?} vs {b:?}");
        }
    }
}
#[test]
fn builtin_lens_correction_brightens_corners_and_keeps_regions_consistent() {
    use crate::optics::{LensCorrection, Radial};
    let mut im = fixture();
    im.pixels = vec![[0.1; 3]; 96].into();
    im.metadata.lens = Some(LensCorrection {
        source: "test".into(),
        default_on: true,
        vignetting: Some(Radial {
            knots: vec![0., 1.],
            values: vec![1., 2.],
        }),
        distortion: Some(Radial {
            knots: vec![0., 1.],
            values: vec![1., 1.01],
        }),
        chromatic: None,
        gain_map: None,
        ..Default::default()
    });
    let on = Recipe::for_metadata(&im.metadata);
    assert!(on.lens_builtin);
    let off = Recipe {
        lens_builtin: false,
        ..on.clone()
    };
    let lum = |p: [f32; 3]| p.iter().sum::<f32>();
    let a = render(&im, &on.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let b = render(&im, &off.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let corner = |r: &Rendered| lum(r.pixels[0]);
    let centre = |r: &Rendered| lum(r.pixels[(4 * r.width + 6) as usize]);
    assert!(corner(&a) > corner(&b) + 0.01);
    assert!(corner(&a) > centre(&a) && (corner(&b) - centre(&b)).abs() < 1e-5);
    let region = render_region(&im, &on.checked().unwrap(), [3, 2, 4, 3]).unwrap();
    let full = render(&im, &on.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    for y in 0..3 {
        for x in 0..4 {
            let p = region.pixels[(y * 4 + x) as usize];
            let q = full.pixels[((y + 2) * full.width + x + 3) as usize];
            assert!((0..3).all(|c| (p[c] - q[c]).abs() < 2e-6));
        }
    }
}
/// A DNG's OpcodeList3 GainMap brightens each channel where its grid says, with the
/// vignetting, and follows the lens Vignetting amount.
#[test]
fn opcode_gain_maps_scale_each_channel_where_the_grid_says() {
    use crate::optics::{GainGrid, LensCorrection};
    let mut im = fixture();
    im.pixels = vec![[0.1; 3]; 96].into();
    let w = im.width as f32;
    // Two columns of points: gain 1 on the first column of pixels; on the last, red 2,
    // green 1.5, blue 1.
    im.metadata.lens = Some(LensCorrection {
        source: "DNG opcodes".into(),
        default_on: true,
        gain_map: Some(GainGrid {
            points: [1, 2],
            // Points on the first and last pixels' centres.
            origin: [0., 0.5 / w],
            spacing: [1., (w - 1.) / w],
            planes: 3,
            gains: vec![1., 1., 1., 2., 1.5, 1.],
            ..Default::default()
        }),
        ..Default::default()
    });
    let on = Recipe::for_metadata(&im.metadata);
    let field = |r: &Recipe| GainField::new(&im, r).unwrap();
    assert_eq!(field(&on).gain(0., 3.), [1.; 3]);
    let right = field(&on).gain(w - 1., 3.);
    assert!(
        right
            .iter()
            .zip([2., 1.5, 1.])
            .all(|(g, want)| (g - want).abs() < 1e-5),
        "{right:?}"
    );
    let half = field(&on).gain((w - 1.) / 2., 0.);
    assert!((half[0] - 1.5).abs() < 1e-5, "{half:?}");
    // Outside the image, nothing.
    assert_eq!(field(&on).gain(w, 0.), [1.; 3]);
    let amount = |a: f32| {
        field(&Recipe {
            lens_vignetting: a,
            ..on.clone()
        })
        .gain(w - 1., 0.)[0]
    };
    // Camera Raw applies a file's opcodes whatever the profile's Vignetting amount.
    assert!((amount(0.) - 2.).abs() < 1e-5);
    assert!((amount(2.) - 2.).abs() < 1e-5);
    // Rendered: the right edge is brighter than the left, and nothing changes with the
    // built-in correction off.
    let off = Recipe {
        lens_builtin: false,
        ..on.clone()
    };
    let lum = |p: [f32; 3]| p.iter().sum::<f32>();
    let a = render(&im, &on.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let b = render(&im, &off.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let at = |r: &Rendered, x: u32| lum(r.pixels[(4 * r.width + x) as usize]);
    assert!(at(&a, a.width - 1) > at(&a, 0) + 0.05);
    assert!((at(&b, b.width - 1) - at(&b, 0)).abs() < 1e-5);
}
/// The copy the photo is measured on carries its GainMap, as the render corrects it.
#[test]
fn measurement_copies_carry_the_gain_map() {
    use crate::optics::{GainGrid, LensCorrection};
    let mut im = fixture();
    im.pixels = vec![[0.1; 3]; 96].into();
    im.metadata.lens = Some(LensCorrection {
        source: "DNG opcodes".into(),
        default_on: true,
        gain_map: Some(GainGrid {
            points: [1, 2],
            spacing: [1., 1.],
            gains: vec![1., 1., 1., 3., 2., 1.],
            planes: 3,
            ..Default::default()
        }),
        ..Default::default()
    });
    let copy = measurement_source((&im).into(), 4, true);
    let (w, row) = (copy.width as usize, copy.width as usize);
    let (left, right) = (copy.pixels[row], copy.pixels[row + w - 1]);
    assert!(
        right[0] > left[0] * 2. && right[1] > left[1] * 1.5 && (right[2] - left[2]).abs() < 1e-6,
        "{left:?} {right:?}"
    );
    // Without a GainMap the copy is the photo reduced.
    im.metadata.lens = None;
    assert_eq!(
        measurement_source((&im).into(), 4, true).pixels,
        preview_source((&im).into(), 4).pixels
    );
}
/// The copy the photo is measured on carries a DNG's OpcodeList3 FixVignetteRadial
/// about its optical centre, with the GainMap when there is one. Vignetting Camera Raw
/// is not known to measure after (a maker's own table, OpcodeList2's opcode) is not on
/// the copy.
#[test]
fn measurement_copies_carry_a_dngs_opcode_list3_vignette() {
    use crate::optics::{GainGrid, LensCorrection, Radial};
    let mut im = fixture();
    im.pixels = vec![[0.1; 3]; 96].into();
    let lens = LensCorrection {
        source: "DNG opcodes".into(),
        default_on: true,
        vignetting: Radial::new(vec![0., 2.], vec![1., 3.]),
        vignetting_measured: true,
        centre: [0., 0.5],
        ..Default::default()
    };
    im.metadata.lens = Some(lens.clone());
    let copy = measurement_source((&im).into(), 4, true);
    let (w, h) = (copy.width as usize, copy.height as usize);
    let half = (w as f32).hypot(h as f32) * 0.5;
    for (i, p) in copy.pixels.iter().enumerate() {
        let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
        let gain = 1. + x.hypot(y - h as f32 * 0.5) / half;
        assert!(
            (p[0] - 0.1 * gain).abs() < 1e-6 && p[0] == p[2],
            "{i}: {p:?}"
        );
    }
    // With a GainMap both apply.
    let mut both = lens.clone();
    both.gain_map = Some(GainGrid {
        gains: vec![2.],
        ..Default::default()
    });
    im.metadata.lens = Some(both);
    let doubled = measurement_source((&im).into(), 4, true);
    for (p, q) in doubled.pixels.iter().zip(&copy.pixels) {
        assert!((p[1] - 2. * q[1]).abs() < 1e-6);
    }
    im.metadata.lens = Some(LensCorrection {
        vignetting_measured: false,
        ..lens
    });
    assert_eq!(
        measurement_source((&im).into(), 4, true).pixels,
        preview_source((&im).into(), 4).pixels
    );
}
/// The file's own correction switched off (`Recipe::lens_file_correction`) leaves
/// it off the measurement copy too: the copy is the photo's without it.
#[test]
fn measurement_copies_leave_the_files_correction_out_when_it_is_off() {
    use crate::optics::{GainGrid, LensCorrection, Radial};
    let mut im = fixture();
    im.metadata.lens = Some(LensCorrection {
        source: LensCorrection::DNG_OPCODES.into(),
        default_on: true,
        vignetting: Radial::new(vec![0., 2.], vec![1., 3.]),
        vignetting_measured: true,
        gain_map: Some(GainGrid {
            gains: vec![2.],
            ..Default::default()
        }),
        ..Default::default()
    });
    let plain = preview_source((&im).into(), 4).pixels;
    assert_ne!(measurement_source((&im).into(), 4, true).pixels, plain);
    assert_eq!(measurement_source((&im).into(), 4, false).pixels, plain);
}
/// Optical black corners that a camera's built-in barrel-distortion correction crops
/// away must not pollute the measurement copy (or drag Shadows/Highlights' dark floor
/// down), while in-frame pixels stay untouched.
#[test]
fn measurement_copies_clamp_corners_cropped_by_builtin_distortion() {
    use crate::optics::{LensCorrection, Radial};
    let (w, h) = (64u32, 48u32);
    // Strong barrel distortion (k < 1 at outer radii) pulls corners inward.
    let lens = LensCorrection {
        source: "Panasonic built-in".into(),
        default_on: true,
        distortion: Radial::new(vec![0., 0.5, 1., 1.5], vec![1., 0.92, 0.78, 0.65]),
        ..Default::default()
    };
    let mut pixels = vec![[0.2; 3]; (w * h) as usize];
    // Black optical corners outside the built-in crop.
    for y in 0..6u32 {
        for x in 0..6u32 {
            pixels[(y * w + x) as usize] = [0.; 3];
            pixels[(y * w + (w - 1 - x)) as usize] = [0.; 3];
            pixels[((h - 1 - y) * w + x) as usize] = [0.; 3];
            pixels[((h - 1 - y) * w + (w - 1 - x)) as usize] = [0.; 3];
        }
    }
    let im = CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: crate::camera_data::Metadata {
            width: w,
            height: h,
            wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            lens: Some(lens),
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    };
    let copy = measurement_source((&im).into(), 64, true);
    assert!(
        copy.pixels[0][1] > 0.15,
        "optical black corner was not clamped away: {:?}",
        copy.pixels[0]
    );
    // Centre pixel stays untouched.
    assert_eq!(copy.pixels[(24 * w + 32) as usize], [0.2; 3]);
}
/// Optical-black margins outside the camera's default crop (`crop_left/top/width/height`,
/// e.g. Sony A7R VI raw borders) must not leak into the measurement copy.
#[test]
fn measurement_copies_clamp_optical_black_outside_default_crop() {
    let (w, h) = (64u32, 48u32);
    let mut pixels = vec![[0.; 3]; (w * h) as usize];
    for y in 2..40u32 {
        for x in 4..56u32 {
            pixels[(y * w + x) as usize] = [0.25; 3];
        }
    }
    let im = CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: crate::camera_data::Metadata {
            width: w,
            height: h,
            crop_left: 4,
            crop_top: 2,
            crop_width: 52,
            crop_height: 38,
            wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    };
    for max in [64, 32] {
        let copy = measurement_source((&im).into(), max, true);
        for p in copy.pixels.iter() {
            assert!(
                (p[1] - 0.25).abs() < 1e-6,
                "optical black leaked at max={max}: {p:?}"
            );
        }
    }
    // Non-power-of-two full-res frame (`47x502`, where `(1/47)*47 < 1` in f32) and
    // reduced decode with odd crop offset must also never leak optical-black edges.
    let (nw, nh) = (47u32, 502u32);
    let mut npix = vec![[0.; 3]; (nw * nh) as usize];
    for y in 1..501u32 {
        for x in 1..46u32 {
            npix[(y * nw + x) as usize] = [0.25; 3];
        }
    }
    let non_pow2 = CameraImage {
        width: nw,
        height: nh,
        pixels: npix.into(),
        metadata: Metadata {
            width: nw,
            height: nh,
            crop_left: 1,
            crop_top: 1,
            crop_width: 45,
            crop_height: 500,
            wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    };
    let copy_np = measurement_source((&non_pow2).into(), 512, true);
    assert!(
        copy_np.pixels.iter().all(|p| (p[1] - 0.25).abs() < 1e-6),
        "optical black leaked on non-power-of-two default crop"
    );
    // Half-size decode (`32x24` of `64x48`) with odd raw `crop_left = 11`: inner rect
    // must round inward to `x0 = 6`, not outward to `5`.
    let half = CameraImage {
        width: 32,
        height: 24,
        pixels: vec![[0.25; 3]; 32 * 24].into(),
        metadata: Metadata {
            width: 64,
            height: 48,
            crop_left: 11,
            crop_top: 5,
            crop_width: 42,
            crop_height: 38,
            ..Default::default()
        },
        fast: true,
        scale_factor: 0.5,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    };
    assert_eq!(
        crate::develop::local_tone::inner_crop_rect(&half),
        Some([6, 3, 26, 21])
    );
}
/// Built-in barrel-distortion corner clamping must only replace genuinely dark optical
/// black corners (>3 stops darker than the rectified edge), leaving illuminated outer
/// pixels and Sony's user-resettable `camera_crop` margins intact.
#[test]
fn measurement_copies_preserve_illuminated_outer_borders_and_sony_camera_crop() {
    use crate::optics::{LensCorrection, Radial};
    let (w, h) = (64u32, 48u32);
    let mut pixels = vec![[0.2; 3]; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if x < 12 || x >= w - 12 || y < 6 || y >= h - 6 {
                pixels[(y * w + x) as usize] = [0.35; 3];
            }
        }
    }
    let im = CameraImage {
        width: w,
        height: h,
        pixels: pixels.clone().into(),
        metadata: crate::camera_data::Metadata {
            make: "SONY".into(),
            width: w,
            height: h,
            camera_crop: Some([1. / 6., 0., 5. / 6., 1.]),
            wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            lens: Some(LensCorrection {
                source: LensCorrection::SONY_BUILTIN.into(),
                default_on: true,
                distortion: Radial::new(vec![0., 0.5, 1., 1.5], vec![1., 0.96, 0.92, 0.88]),
                ..Default::default()
            }),
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    };
    let copy = measurement_source((&im).into(), 64, true);
    assert_eq!(copy.pixels[0], [0.35; 3]);
    assert_eq!(copy.pixels[(24 * w + 2) as usize], [0.35; 3]);
}
/// A non-empty `CameraImage` with zero-sized metadata (`Metadata::default()`) must not
/// produce a `NaN` inset or panic in `measurement_source` or `active_crop_rect`.
#[test]
fn zero_metadata_dimensions_do_not_panic_in_crop_helpers() {
    let im = CameraImage {
        width: 16,
        height: 12,
        pixels: vec![[0.2; 3]; 16 * 12].into(),
        metadata: Metadata::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    };
    assert_eq!(crate::develop::local_tone::active_crop_rect(&im), None);
    let copy = measurement_source((&im).into(), 16, true);
    assert_eq!((copy.width, copy.height), (16, 12));
}
/// Single-pass `measurement_source_pair` matches running `measurement_source` and
/// `signed_measurement_source` separately bit for bit, with and without an inner
/// sensor crop, negative noise samples, and a `Pixels::pair` patch that must not
/// materialize its whole buffer.
#[test]
fn measurement_source_pair_is_bit_identical_to_separate_passes() {
    let bits = |im: &CameraImage| -> Vec<[u32; 3]> {
        im.pixels
            .range(0..im.pixels.len())
            .iter()
            .map(|p| p.map(f32::to_bits))
            .collect()
    };
    for &(w, h, cropped) in &[(401u32, 269u32, false), (401, 269, true), (200, 133, true)] {
        let mut base = vec![[0f32; 3]; (w * h) as usize];
        let mut changes = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let r = ((x as f32 * 0.13 + y as f32 * 0.07).sin()) * 0.4;
                let g = ((x as f32 * 0.11 - y as f32 * 0.09).cos()) * 0.4 + 0.05;
                let b = ((x as f32 * 0.05 + y as f32 * 0.17).sin()) * 0.4 - 0.02;
                base[i] = [r, g, b];
                if i.is_multiple_of(11) {
                    changes.push((i, [r - 0.15, g + 0.08, b - 0.05]));
                }
            }
        }
        let (patched, twin) = crate::camera_data::Pixels::pair(base, changes).unwrap();
        let mut metadata = Metadata {
            width: w,
            height: h,
            ..Default::default()
        };
        if cropped {
            metadata.crop_left = 13;
            metadata.crop_top = 9;
            metadata.crop_width = w - 29;
            metadata.crop_height = h - 19;
        }
        let im = CameraImage {
            width: w,
            height: h,
            pixels: patched,
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
            recovered: Default::default(),
        };
        let (pair_clipped, pair_signed) = measurement_source_pair((&im).into(), 192, 48, true);
        let sep_clipped = measurement_source((&im).into(), 192, true);
        let sep_signed = signed_measurement_source((&im).into(), 48, true);
        assert_eq!(
            (pair_clipped.width, pair_clipped.height),
            (sep_clipped.width, sep_clipped.height)
        );
        assert_eq!(
            (pair_signed.width, pair_signed.height),
            (sep_signed.width, sep_signed.height)
        );
        assert_eq!(
            bits(&pair_clipped),
            bits(&sep_clipped),
            "clipped mismatch for {w}x{h} cropped={cropped}"
        );
        assert_eq!(
            bits(&pair_signed),
            bits(&sep_signed),
            "signed mismatch for {w}x{h} cropped={cropped}"
        );
        assert!(
            im.pixels.shares_buffer(&twin),
            "row-wise reduction must not materialize Patch::whole"
        );
    }
}
/// Cached (`PreviewRenderer`) and uncached (`develop::render`) renders must agree on a
/// cropped-sensor photo with Shadows/Highlights active (`MapBase::with_crop`).
#[test]
fn cached_and_uncached_renders_match_on_cropped_sensor_with_shadows_and_highlights() {
    let (w, h) = (64u32, 48u32);
    let mut pixels = vec![[0.; 3]; (w * h) as usize];
    for y in 4..40u32 {
        for x in 6..54u32 {
            let v = 0.01 + 0.5 * ((x - 6) as f32 / 48.) * ((y - 4) as f32 / 36.);
            pixels[(y * w + x) as usize] = [v, v * 0.9, v * 0.8];
        }
    }
    let im = CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: Metadata {
            width: w,
            height: h,
            crop_left: 6,
            crop_top: 4,
            crop_width: 48,
            crop_height: 36,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    };
    let r = Recipe {
        shadows: 0.7,
        highlights: -0.6,
        ..Default::default()
    };
    let valid = r.checked().unwrap();
    let uncached = crate::develop::render(&im, &valid, 0, Cancel::NEVER).unwrap();
    let mut renderer = crate::develop::PreviewRenderer::default();
    let cached = renderer.render(&im, &r, 0, None, Cancel::NEVER).unwrap();
    assert_eq!(cached.pixels, uncached.pixels);
}
/// Shadows' `default_black` key shift must sample map cells at their exact centers, so
/// the shifted black curve is invariant to the source image resolution.
#[test]
fn shadows_default_black_shift_is_resolution_invariant() {
    let make = |w: u32, h: u32| {
        let mut pixels = vec![[0.02; 3]; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let u = x as f32 / w as f32;
                let v = if u < 0.05 { 0.002 } else { 0.02 + 0.5 * u };
                pixels[(y * w + x) as usize] = [v; 3];
            }
        }
        CameraImage {
            width: w,
            height: h,
            pixels: pixels.into(),
            metadata: Metadata {
                width: w,
                height: h,
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
            recovered: Default::default(),
        }
    };
    let small_im = Arc::new(make(64, 48));
    let large_im = make(256, 192);
    let r = Recipe {
        shadows: 1.0,
        ..Default::default()
    };
    let c_small = CurveSet::for_image(
        Source {
            measured: Some(&small_im),
            ..Source::new(&small_im)
        },
        &r,
        camera_stage(&small_im.metadata, &r),
        false,
    );
    let c_large = CurveSet::for_image(
        Source {
            measured: Some(&small_im),
            ..Source::new(&large_im)
        },
        &r,
        camera_stage(&large_im.metadata, &r),
        false,
    );
    let a = c_small.scene.global.apply([0.005; 3])[0];
    let b = c_large.scene.global.apply([0.005; 3])[0];
    assert!(
        (a - b).abs() < 1e-5,
        "default_black shift varied with source resolution: {a} vs {b}"
    );
}
/// Before a per-channel warp (lateral chromatic aberration), each channel reads the
/// GainMap where it samples the photo, not where green does.
#[test]
fn gain_maps_before_a_warp_follow_each_channels_source() {
    use crate::optics::{GainGrid, LensCorrection, Radial};
    let mut im = fixture();
    im.pixels = vec![[0.1; 3]; 96].into();
    let w = im.width as f32;
    im.metadata.lens = Some(LensCorrection {
        source: "DNG opcodes".into(),
        default_on: true,
        // Red samples well inside green at the edges.
        chromatic: Some([
            Radial {
                knots: vec![0., 1.],
                values: vec![1., 0.8],
            },
            Radial {
                knots: vec![0., 1.],
                values: vec![1., 1.],
            },
        ]),
        // Every channel's gain rises from 1 on the left to 3 on the right.
        gain_map: Some(GainGrid {
            points: [1, 2],
            spacing: [1., 1.],
            gains: vec![1., 1., 1., 3., 3., 3.],
            planes: 3,
            ..Default::default()
        }),
        ..Default::default()
    });
    let r = Recipe::for_metadata(&im.metadata);
    let (x, y) = (w - 1., 3.);
    let red_before = {
        let warp = LensWarp::new(&im, &r).unwrap();
        let p = warp.sample(Source::new(&im), x, y, 0.);
        let m = &warp.map;
        let ([dx, dy], scale) = m.scales(x, y);
        let field = warp.gain_map.as_ref().unwrap();
        let want = |c: usize| {
            let at = [
                m.center[0] + dx * scale[c] - 0.5,
                m.center[1] + dy * scale[c] - 0.5,
            ];
            0.1 * field.gain(at[0], at[1])[c]
        };
        assert!(want(1) - want(0) > 0.01, "{} {}", want(0), want(1));
        for c in 0..3 {
            assert!((p[c] - want(c)).abs() < 1e-5, "{c}: {p:?} {}", want(c));
        }
        want(0) / 0.1
    };
    // After the warp: every channel at the corrected position, at the fill's scale.
    if let Some(l) = im.metadata.lens.as_mut() {
        l.gain_map.as_mut().unwrap().after_warp = true;
    }
    let warp = LensWarp::new(&im, &r).unwrap();
    let p = warp.sample(Source::new(&im), x, y, 0.);
    let m = &warp.map;
    let ([dx, dy], _) = m.scales(x, y);
    let g = warp
        .gain_map
        .as_ref()
        .unwrap()
        .gain(m.center[0] + dx - 0.5, m.center[1] + dy - 0.5);
    for c in 0..3 {
        assert!((p[c] - 0.1 * g[c]).abs() < 1e-5, "{c}: {p:?} {g:?}");
    }
    assert!(g[0] > red_before + 0.01);
}
#[test]
fn transform_scales_and_fills_uncovered_area_with_white() {
    let im = fixture();
    let mut r = Recipe::for_metadata(&im.metadata);
    let plain = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    r.transform.scale = 0.5;
    let small = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert_eq!((small.width, small.height), (plain.width, plain.height));
    // Halving the scale leaves the corners uncovered and keeps the centre.
    assert_eq!(small.pixels[0], [1.; 3]);
    let centre = |x: &Rendered| x.pixels[(4 * x.width + 6) as usize];
    assert!((0..3).all(|c| (centre(&small)[c] - centre(&plain)[c]).abs() < 0.05));
    r.transform = crate::model::transform::Transform {
        vertical: 0.6,
        horizontal: -0.3,
        rotate: 4.,
        aspect: 0.2,
        offset_x: 0.1,
        ..Default::default()
    };
    assert!(r.validate().is_ok());
    let full = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let region = render_region(&im, &r.checked().unwrap(), [2, 1, 5, 4]).unwrap();
    for y in 0..4 {
        for x in 0..5 {
            let p = region.pixels[(y * 5 + x) as usize];
            let q = full.pixels[((y + 1) * full.width + x + 2) as usize];
            assert!((0..3).all(|c| (p[c] - q[c]).abs() < 2e-6));
        }
    }
    r.transform.scale = 2.;
    assert!(r.validate().is_err());
}
/// Where a DNG's transparency mask says the file has no image (a panorama's
/// empty corners), the render is white whatever the edit, as Lightroom shows
/// it and as an area a transform leaves uncovered; the rest renders as
/// without a mask. A mask at another size than the image (the photo's, over a
/// reduced copy) marks the same area.
#[test]
fn a_transparency_mask_renders_its_empty_area_white() {
    let plain = fixture();
    let mut r = Recipe::for_metadata(&plain.metadata);
    r.exposure = -1.5;
    let r = r.checked().unwrap();
    let without = render(&plain, &r, 0, Cancel::NEVER).unwrap();
    for scale in [1, 2] {
        let (w, h) = (12 * scale, 8 * scale);
        let values = (0..w * h)
            .map(|i| if i % w < 4 * scale { 0 } else { 255 })
            .collect();
        let mut im = fixture();
        im.metadata.coverage = Some(std::sync::Arc::new(
            crate::camera_data::Coverage::new(w, h, values).unwrap(),
        ));
        let out = render(&im, &r, 0, Cancel::NEVER).unwrap();
        let region = render_region(&im, &r, [0, 0, 12, 8]).unwrap();
        for y in 0..8 {
            for x in 0..12 {
                let i = (y * 12 + x) as usize;
                if x < 4 {
                    assert_eq!(out.pixels[i], [1.; 3], "({x}, {y}) of a {w} × {h} mask");
                    assert_eq!(region.pixels[i], [1.; 3]);
                } else if x >= 6 {
                    let (p, q) = (out.pixels[i], without.pixels[i]);
                    assert!(
                        (0..3).all(|c| (p[c] - q[c]).abs() < 0.02),
                        "({x}, {y}): {p:?} {q:?}"
                    );
                }
            }
        }
    }
}
#[test]
fn fringe_selector_reaches_the_hue_defringe_tests() {
    // A purple and a green fringe as Defringe sees them.
    for (hue, range) in [(0.85f32, 0), (0.45, 1)] {
        let angle = hue * std::f32::consts::TAU;
        let lab = [0.6, angle.cos() * 0.08, angle.sin() * 0.08];
        let mut r = Recipe::default();
        let shown = finish_color(lab);
        let chroma = |lab: [f32; 3]| lab[1].hypot(lab[2]);
        assert_eq!(pick_fringe(&mut r, shown), Some(range));
        assert!(chroma(r.effects.defringe_color(lab, hue)) < chroma(lab) * 0.6);
    }
}

/// Camera Raw 18.7's master point curve on saturated colors uses a C1-smooth
/// hue-preserving secant (not plain RGBTone) and Refine Saturation 0 takes its
/// Photoshop luma (`0.30 R + 0.59 G + 0.11 B`) from the per-channel curved color
/// rather than the master-curved color.
#[test]
fn strong_s_master_curve_and_refine_saturation_match_camera_raw_18_7() {
    use crate::camera_profiles::{PRO_TO_RGB, RGB_TO_PRO};
    let recipe = Recipe {
        curve: ToneCurve {
            points: vec![
                [0., 0.],
                [64. / 255., 28. / 255.],
                [128. / 255., 128. / 255.],
                [192. / 255., 228. / 255.],
                [1., 1.],
            ],
            ..Default::default()
        },
        ..Default::default()
    };
    let render_pro = |enc_pro: [f32; 3], amount: f32| {
        let mut r = recipe.clone();
        r.curve_saturation = amount;
        let lin_rgb = mul(PRO_TO_RGB, enc_pro.map(srgb_decode));
        let out_rgb = apply_reference_curves(lin_rgb, &r, &CurveSet::new(&r), None);
        mul(RGB_TO_PRO, out_rgb).map(|v| srgb_encode(v.clamp(0., 1.)))
    };

    // Measured Camera Raw 18.7 encoded ProPhoto outputs on synthetic-d65 strong S-curve
    // at Refine Saturation = 100: #270 (ColorChecker 7), #92 (saturated purple),
    // #75 (dark orange), and #242 (wide-gamut red with clipped endpoints).
    let cases_100: [([f32; 3], [f32; 3]); 4] = [
        ([0.8330, 0.6445, 0.2894], [0.9909, 0.6985, 0.1475]),
        ([0.4987, 0.2109, 0.8231], [0.4860, 0.0488, 0.9788]),
        ([0.5186, 0.3253, 0.0246], [0.5044, 0.3070, 0.0000]),
        ([0.9126, 0.2808, 0.0000], [1.0000, 0.3077, 0.0000]),
    ];
    for (input, want) in cases_100 {
        let got = render_pro(input, 1.);
        for c in 0..3 {
            assert!(
                (got[c] - want[c]).abs() < 0.002,
                "100% {input:?}: got {got:?}, want {want:?}"
            );
        }
    }

    // Measured Camera Raw 18.7 encoded ProPhoto outputs at Refine Saturation = 0 and 50
    // for #270 and #75: 0% takes target luma [0.30, 0.59, 0.11] from per-channel f(RGB),
    // and 50% blends linearly between 0% and 100%.
    let cases_refine: [([f32; 3], [f32; 3], [f32; 3]); 2] = [
        (
            [0.8330, 0.6445, 0.2894],
            [0.9178, 0.7294, 0.3742],
            [0.9543, 0.7139, 0.2608],
        ),
        (
            [0.5186, 0.3253, 0.0246],
            [0.4228, 0.2573, 0.0000],
            [0.4636, 0.2821, 0.0000],
        ),
    ];
    let luma = |p: [f32; 3]| 0.30 * p[0] + 0.59 * p[1] + 0.11 * p[2];
    let lut = CurveLut::new(&recipe.curve);
    for (input, want_0, want_50) in cases_refine {
        let none = render_pro(input, 0.);
        let half = render_pro(input, 0.5);
        let full = render_pro(input, 1.);
        let per_ch = input.map(|v| lut.evaluate(v));
        assert!(
            (luma(none) - luma(per_ch)).abs() < 1e-3,
            "0% luma {input:?}: got {} vs per-channel {}",
            luma(none),
            luma(per_ch)
        );
        for c in 0..3 {
            assert!(
                (none[c] - want_0[c]).abs() < 0.002,
                "0% {input:?}: got {none:?}, want {want_0:?}"
            );
            assert!(
                (half[c] - want_50[c]).abs() < 0.002,
                "50% {input:?}: got {half:?}, want {want_50:?}"
            );
            assert!(
                (half[c] - 0.5 * (none[c] + full[c])).abs() < 1e-3,
                "50% blend {input:?}: got {half:?}, none={none:?}, full={full:?}"
            );
        }
    }
}

/// Refine Saturation 0 keeps each color's channel spread (encoded ProPhoto, before the
/// point curve) and takes its Photoshop luma (`0.30 R + 0.59 G + 0.11 B`) from the
/// per-channel curved color; other amounts blend linearly, and amounts above 1 render as
/// 1 (Camera Raw 18.7 on the synthetic chart).
#[test]
fn refine_saturation_zero_keeps_the_colours_saturation_through_the_point_curve() {
    let mut recipe = Recipe {
        ..Default::default()
    };
    recipe.curve = ToneCurve {
        points: vec![[0., 0.], [0.25, 0.1], [0.75, 0.9], [1., 1.]],
        ..Default::default()
    };
    let pro = |rgb: [f32; 3]| mul(crate::camera_profiles::RGB_TO_PRO, rgb).map(srgb_encode);
    let spread = |p: [f32; 3]| {
        p.iter().copied().fold(f32::MIN, f32::max) - p.iter().copied().fold(f32::MAX, f32::min)
    };
    let luma = |p: [f32; 3]| 0.30 * p[0] + 0.59 * p[1] + 0.11 * p[2];
    let input = [0.25, 0.08, 0.04];
    let lut = CurveLut::new(&recipe.curve);
    let per_channel = pro(input).map(|v| lut.evaluate(v));
    let render = |amount: f32| {
        let mut r = recipe.clone();
        r.curve_saturation = amount;
        pro(apply_reference_curves(input, &r, &CurveSet::new(&r), None))
    };
    let (full, none, half) = (render(1.), render(0.), render(0.5));
    assert!((spread(none) - spread(pro(input))).abs() < 1e-3, "{none:?}");
    assert!(spread(full) > spread(none) + 0.05, "{full:?} {none:?}");
    assert!((luma(none) - luma(per_channel)).abs() < 1e-3);
    for c in 0..3 {
        assert!(
            (half[c] - (full[c] + none[c]) / 2.).abs() < 1e-3,
            "{half:?}"
        );
    }
    assert_eq!(render(2.), full);
}
/// Constrain Crop renders without the white areas Vertical uncovers, at the crop's
/// aspect.
#[test]
fn constrain_crop_renders_no_white() {
    let m = Metadata {
        width: 90,
        height: 60,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let im = CameraImage {
        recovered: Default::default(),
        width: 90,
        height: 60,
        pixels: vec![[0.1; 3]; 90 * 60].into(),
        metadata: m,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut r = Recipe::default();
    r.transform.vertical = 0.6;
    r.transform.rotate = 3.;
    let white = |out: &Rendered| {
        out.pixels
            .iter()
            .filter(|p| p.iter().all(|v| *v > 0.99))
            .count()
    };
    let free = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert!(white(&free) > 100, "{}", white(&free));
    r.constrain_crop = true;
    let constrained = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert_eq!(white(&constrained), 0);
    let aspect = constrained.width as f32 / constrained.height as f32;
    assert!((aspect - 1.5).abs() < 0.06, "{aspect}");
    assert!(constrained.width < free.width && constrained.width > 45);
}
/// A look's RGB table goes after the color controls: a fully desaturated gray still
/// takes the table's tint, and so does a black & white photo's gray, as Camera Raw 18.7
/// renders a color look under black and white (#1187).
#[test]
fn rgb_tables_follow_the_colour_controls() {
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let profile = crate::camera_profiles::CameraProfile::creative_for_test(&m)
        .with_test_rgb_tables()
        .remove(0);
    let r = Recipe {
        profile: Some(Arc::new(profile)),
        saturation: -1.,
        ..Default::default()
    };
    let spread = |r: &Recipe| {
        let lut = CurveSet::new(r);
        let rgb = profile_stage([0.05, 0.2, 0.1], r, &lut, None);
        let out = color_stage(rgb, r, &lut, None);
        out.iter().fold(0f32, |a, v| a.max(*v)) - out.iter().fold(1f32, |a, v| a.min(*v))
    };
    assert!(spread(&r) > 0.01);
    // Black & white comes before the table, which tints the gray.
    let mut mono = r;
    mono.effects.monochrome = true;
    assert!(spread(&mono) > 0.01, "{}", spread(&mono));
}
/// Black & white converts to gray before color grading, so grading tones the gray
/// in SDR and in an HDR master, as Camera Raw 18.7 renders split toning on black and
/// white (#1187).
#[test]
fn grading_tones_black_and_white() {
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let profile = crate::camera_profiles::CameraProfile::camera_matrix_default(&m).unwrap();
    let mut r = Recipe {
        profile: Some(Arc::new(profile)),
        ..Default::default()
    };
    r.effects.monochrome = true;
    let spread =
        |v: [f32; 3]| v.iter().fold(0f32, |a, x| a.max(*x)) - v.iter().fold(1f32, |a, x| a.min(*x));
    let sdr = |r: &Recipe| color_stage([0.05, 0.2, 0.1], r, &CurveSet::new(r), None);
    let hdr = |r: &Recipe| {
        let lut = CurveSet::new(r);
        lut.hdr
            .as_ref()
            .unwrap()
            .finish([0.05, 0.2, 0.1], r, &lut, None, None)
    };
    assert!(spread(sdr(&r)) < 1e-3, "{:?}", sdr(&r));
    // Shadows toward blue.
    r.grading[0] = [210. / 360., 0.5, 0.];
    let toned = sdr(&r);
    assert!(toned[2] > toned[0] + 0.01, "{toned:?}");
    r.hdr.enabled = true;
    r.hdr.limit = 4.;
    let toned = hdr(&r);
    assert!(toned[2] > toned[0] * 1.05, "{toned:?}");
    r.grading[0] = [0.; 3];
    assert!(spread(hdr(&r)) < 1e-4, "{:?}", hdr(&r));
}
/// A `.cube` imports as a look whose RGB table is the cube: an identity cube at 100%
/// renders as the base profile does, within the table's 16-bit rounding, at 0% exactly
/// as it does, and a cube that changes color changes it.
#[test]
fn an_identity_cube_renders_as_its_base_profile() {
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let base = crate::camera_profiles::open::standard(&m).unwrap();
    let cube = |size: usize, f: &dyn Fn([f32; 3]) -> [f32; 3]| {
        let last = (size - 1) as f32;
        let mut text = format!("LUT_3D_SIZE {size}\n");
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let [x, y, z] = f([r as f32 / last, g as f32 / last, b as f32 / last]);
                    text += &format!("{x} {y} {z}\n");
                }
            }
        }
        text
    };
    let identity = base.with_cube_for_test(&cube(33, &|p| p)).unwrap();
    let swap = base
        .with_cube_for_test(&cube(17, &|[r, g, b]| [g, b, r]))
        .unwrap();
    let recipe = |profile: &crate::camera_profiles::CameraProfile, amount: f32| Recipe {
        profile: Some(Arc::new(profile.clone())),
        profile_amount: amount,
        ..Default::default()
    };
    let plain = recipe(&base, 1.);
    // Profile Amount is folded into the look where rendering starts.
    let colour = |r: &Recipe, rgb: [f32; 3]| {
        let r = r.with_profile_adjustments();
        color_stage(rgb, &r, &CurveSet::new(&r), None)
    };
    let mut worst = 0f32;
    for i in 0..400u32 {
        let rgb = [
            (i * 37 % 101) as f32 / 101.,
            (i * 91 % 97) as f32 / 97.,
            (i * 53 % 89) as f32 / 89.,
        ]
        .map(|v| 0.6 * v);
        let want = colour(&plain, rgb);
        let got = colour(&recipe(&identity, 1.), rgb);
        worst = (0..3).fold(worst, |w, c| w.max((got[c] - want[c]).abs()));
        assert_eq!(colour(&recipe(&identity, 0.), rgb), want, "{rgb:?}");
        assert_eq!(colour(&recipe(&swap, 0.), rgb), want, "{rgb:?}");
    }
    assert!(worst < 2e-5, "{worst}");
    let rgb = [0.3, 0.1, 0.05];
    let (want, got) = (colour(&plain, rgb), colour(&recipe(&swap, 1.), rgb));
    assert!(
        got[2] > want[2] + 0.05 && got[0] < want[0] - 0.05,
        "{want:?} {got:?}"
    );
}
#[test]
fn point_colors_render_in_color_only_and_round_trip() -> anyhow::Result<()> {
    use crate::model::panels::{Panel, PanelState};
    use crate::model::point_color::PointColor;
    let im = fixture();
    let plain = Recipe {
        ..Default::default()
    };
    // A swatch whose ranges hold every color, so the fixture's greens change.
    let mut edited = plain.clone();
    edited.point_colors = vec![PointColor {
        shift: [0.5, -0.5, 0.3],
        hue_range: [0., 0., 1., 1.],
        saturation_range: [0., 0., 1., 1.],
        luminance_range: [0., 0., 1., 1.],
        range: 1.,
        ..PointColor::sampled([2., 0.5, 0.2])
    }];
    let pixels = |r: &Recipe| {
        crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER).map(|out| out.pixels)
    };
    assert_ne!(pixels(&edited)?, pixels(&plain)?);
    // Camera Raw leaves Point Color out of black & white.
    let mono = |r: &Recipe| {
        let mut r = r.clone();
        r.effects.monochrome = true;
        r
    };
    assert_eq!(pixels(&mono(&edited))?, pixels(&mono(&plain))?);
    // The Color Mixer's switch turns it off with the mixer.
    let mut off = edited.clone();
    off.panels.set(Panel::ColorMixer, PanelState::Off);
    assert_eq!(pixels(&off)?, pixels(&plain)?);
    // Saved with the recipe, and left out while there are none.
    let back: Recipe = serde_json::from_str(&serde_json::to_string(&edited)?)?;
    assert_eq!(back.point_colors, edited.point_colors);
    assert!(!serde_json::to_string(&plain)?.contains("point_colors"));
    Ok(())
}
#[test]
fn point_colors_dropper_samples_the_photo_as_rendered() -> anyhow::Result<()> {
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    use crate::{develop::point_color::add_sample, model::point_color::PointColor};
    let im = fixture();
    let plain = Recipe {
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let pick = |r: &Recipe| {
        crate::develop::quality::point_color_pick(&im, r, 0.05, 0.5, Cancel::new(&cancel))
    };
    let before = pick(&plain)?;
    // A mask brightening the left of the photo: the dropper sees it, as the photo
    // shows it.
    let mut masked = plain.clone();
    masked.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.2, 0.5],
            to: [0.8, 0.5],
        })],
        adjust: LocalAdjust {
            exposure: 1.,
            ..Default::default()
        },
        ..Default::default()
    });
    let brighter = pick(&masked)?;
    assert!(brighter[2] > 1.3 * before[2], "{before:?} {brighter:?}");
    // A swatch picked there selects that color: Saturation −100 grays the spot.
    let mut edited = plain;
    let i = add_sample(&mut edited.point_colors, before).unwrap();
    edited.point_colors[i] = PointColor {
        shift: [0., -1., 0.],
        ..edited.point_colors[i]
    };
    assert!(pick(&edited)?[1] < 0.6 * before[1]);
    Ok(())
}
#[test]
fn visualize_range_leaves_what_it_does_not_select_gray_under_grading() -> anyhow::Result<()> {
    use crate::model::point_color::{PointColor, visualize_range};
    let im = fixture();
    let mut r = Recipe {
        ..Default::default()
    };
    // Color grading tints everything after Point Color.
    r.effects.global_grade = [0.6, 0.5, 0.];
    // A magenta swatch, which none of the fixture's greens is.
    r.point_colors = vec![PointColor::sampled([5., 0.8, 0.3])];
    r.point_colors = visualize_range(&r.point_colors, 0).unwrap();
    let out = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    for p in &out.pixels {
        assert!(
            (p[0] - p[1]).abs() < 2e-3 && (p[1] - p[2]).abs() < 2e-3,
            "{p:?}"
        );
    }
    Ok(())
}
#[test]
fn visualize_range_leaves_color_range_masks_selecting_the_photo() -> anyhow::Result<()> {
    use crate::develop::point_color::visualize;
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    use crate::model::point_color::{PointColor, visualize_range};
    let im = fixture();
    // Without sharpening, which works on luminance across neighbours and so differs
    // between a gray and the colors it grays.
    let mut r = Recipe {
        sharpening: 0.,
        ..Default::default()
    };
    // A magenta swatch, which none of the fixture's greens is.
    r.point_colors = vec![PointColor::sampled([5., 0.8, 0.3])];
    // A Color Range mask on the fixture's own green brightens it.
    let green = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?.pixels[40];
    r.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::ColorRange {
            samples: vec![crate::model::masks::ColorSample::point(srgb_to_lab(
                green.map(srgb_decode),
            ))],
            amount: 0.5,
        })],
        adjust: LocalAdjust {
            exposure: 1.,
            ..Default::default()
        },
        ..Default::default()
    });
    let shown = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    let mut visualized = r.clone();
    visualized.point_colors = visualize_range(&r.point_colors, 0).unwrap();
    let gray = crate::develop::render(&im, &visualized.checked()?, 0, Cancel::NEVER)?;
    // The mask still brightens the greens: Visualize Range only grays them.
    for (a, b) in shown.pixels.iter().zip(&gray.pixels) {
        let expected = visualize(*a, 0.);
        assert!(
            (0..3).all(|c| (expected[c] - b[c]).abs() < 2e-3),
            "{a:?} {b:?}"
        );
    }
    Ok(())
}
#[test]
fn targeted_adjustments_sample_the_photo_where_each_control_sees_it() -> anyhow::Result<()> {
    use crate::develop::targeted::{HslChannel, Target, TargetWeights};
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    // Four patches: a dark gray, an orange, a light gray and a blue.
    let patches = [
        [0.03, 0.03, 0.03],
        [0.5, 0.25, 0.08],
        [0.6, 0.6, 0.6],
        [0.05, 0.1, 0.4],
    ];
    let m = Metadata {
        width: 40,
        height: 10,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let im = CameraImage {
        recovered: Default::default(),
        width: 40,
        height: 10,
        pixels: (0..400).map(|i| patches[(i % 40) / 10]).collect(),
        metadata: m,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let r = Recipe {
        ..Default::default()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let u = |patch: usize| (patch as f32 * 10. + 5.) / 40.;
    let sample = |r: &Recipe, patch| {
        crate::develop::quality::targeted_sample(&im, r, u(patch), 0.5, Cancel::new(&cancel))
    };
    // The rendered patch, encoded sRGB.
    let shown = |r: &Recipe, patch: usize| -> anyhow::Result<[f32; 3]> {
        let out = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
        Ok(out.pixels[5 * out.width as usize + patch * 10 + 5])
    };
    let luma = |p: [f32; 3]| crate::color::luminance(p);
    // Tone Curve: the region chosen is the one the patch's tone falls in, between the
    // splits, and raising it brightens the patch.
    for patch in [0, 2] {
        let s = sample(&r, patch)?;
        let w = TargetWeights::new(Target::ToneCurve, &s, &r);
        let chosen = (0..4).find(|i| w.shares[*i] == 1.).unwrap();
        assert_eq!(chosen, r.effects.parametric_region(s.tone), "patch {patch}");
        let mut moved = r.clone();
        moved.effects.parametric[chosen] = 1.;
        assert!(luma(shown(&moved, patch)?) > luma(shown(&r, patch)?) + 0.01);
    }
    let dark = sample(&r, 0)?.tone;
    assert!(dark < 0.25 && sample(&r, 2)?.tone > 0.5, "{dark}");
    // As rendered: a mask brightening the dark patch raises what the curve sees.
    let mut masked = r.clone();
    masked.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.2, 0.5],
            to: [0.3, 0.5],
        })],
        adjust: LocalAdjust {
            exposure: 2.,
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(sample(&masked, 0)?.tone > dark + 0.1);
    // Color Mixer: orange leads on the orange patch, blue on the blue one, and a
    // drag up saturates the patch; the grays have no color to adjust.
    let saturation = |p: [f32; 3]| {
        let max = p.into_iter().fold(0f32, f32::max);
        (max - p.into_iter().fold(1f32, f32::min)) / max
    };
    let target = Target::Hsl(HslChannel::Saturation);
    for (patch, band) in [(1, 1), (3, 5)] {
        let w = TargetWeights::new(target, &sample(&r, patch)?, &r);
        assert_eq!(w.shares[band], 1., "patch {patch}: {:?}", w.shares);
        let mut moved = r.clone();
        w.apply(&r, 0.5, &mut moved);
        assert!(
            saturation(shown(&moved, patch)?) > saturation(shown(&r, patch)?) + 0.02,
            "patch {patch}"
        );
    }
    assert!(TargetWeights::new(target, &sample(&r, 2)?, &r).is_empty());
    // Black & white: the mix's own hue weights at the patch, and a drag up brightens it.
    let mut mono = r;
    mono.effects.monochrome = true;
    let s = sample(&mono, 1)?;
    let w = TargetWeights::new(Target::BlackWhite, &s, &mono);
    let hue = s.color[2]
        .atan2(s.color[1])
        .rem_euclid(std::f32::consts::TAU)
        / std::f32::consts::TAU;
    let weights = crate::develop::pipeline::hue_weights(hue);
    let main = (0..8)
        .max_by(|a, b| weights[*a].total_cmp(&weights[*b]))
        .unwrap();
    assert_eq!(w.shares[main], 1., "{:?} {weights:?}", w.shares);
    let mut moved = mono.clone();
    w.apply(&mono, 0.5, &mut moved);
    assert!(luma(shown(&moved, 1)?) > luma(shown(&mono, 1)?) + 0.02);
    Ok(())
}
/// A flat image of the synthetic lens photo, with its imported test profiles.
fn lens_photo() -> CameraImage {
    let mut m = crate::lens::choice::tests::photo();
    m.width = 90;
    m.height = 60;
    m.wb = [1.; 3];
    m.daylight_wb = [1.; 3];
    m.matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    // Listed for the photo's own size: corrections fit its frame.
    m.lens_profiles = crate::lens::choice::tests::library().for_photo(&m);
    CameraImage {
        recovered: Default::default(),
        width: 90,
        height: 60,
        pixels: vec![[0.1; 3]; 90 * 60].into(),
        metadata: m,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}
fn profile_recipe(setup: crate::lens::choice::LensProfileSetup, filename: &str) -> Recipe {
    Recipe {
        lens_profile: true,
        lens_profile_choice: crate::lens::choice::LensProfileChoice {
            setup,
            id: (!filename.is_empty()).then(|| {
                crate::lens::choice::LensProfileRef::Adobe(crate::lens::choice::LensProfileId {
                    name: String::new(),
                    filename: filename.into(),
                    digest: String::new(),
                    embedded: false,
                })
            }),
        },
        ..Default::default()
    }
}
/// The lens profile choice is left out of recipes at its default, so releases that
/// predate it open them, and round trips with the profile it names.
#[test]
fn lens_profile_choice_round_trips_and_is_omitted_by_default() {
    use crate::lens::choice::LensProfileSetup;
    let json = serde_json::to_value(Recipe::default()).unwrap();
    assert!(json.get("lens_profile_choice").is_none());
    let mut r = profile_recipe(LensProfileSetup::Custom, "Mine 35mm F2.lcp");
    r.lens_profile_choice.adobe_mut().unwrap().digest = "0123ABCD".into();
    let back: Recipe = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back.lens_profile_choice, r.lens_profile_choice);
    assert!(back.unknown.is_empty());
    let old: Recipe = serde_json::from_value(json).unwrap();
    assert!(old.lens_profile_choice.is_default());
}
/// The chosen profile is the one rendered; Default and Auto render the best match.
#[test]
fn the_chosen_lens_profile_renders() {
    use crate::lens::choice::{
        LensProfileSetup,
        tests::{ADOBE, MINE},
    };
    let im = lens_photo();
    let m = &im.metadata;
    let corner = |r: &Recipe| r.lens_correction(m).unwrap().vignetting_gain(1.);
    let auto = corner(&profile_recipe(LensProfileSetup::Default, ""));
    assert_eq!(auto, corner(&profile_recipe(LensProfileSetup::Auto, ADOBE)));
    let mine = corner(&profile_recipe(LensProfileSetup::Custom, MINE));
    assert!(auto > mine + 0.05 && mine > 1.01, "{auto} {mine}");
    // Off, nothing renders and nothing is reported.
    let off = Recipe {
        lens_profile: false,
        ..profile_recipe(LensProfileSetup::Custom, MINE)
    };
    assert!(off.lens_correction(m).is_none());
    assert_eq!(off.missing_lens_profile(m), None);
}
/// The Distortion and Vignetting amounts scale the chosen profile: 0 leaves the photo
/// as without it, 200 doubles the correction.
#[test]
fn lens_profile_amounts_scale_the_correction() {
    use crate::lens::choice::{LensProfileSetup, tests::OTHER};
    let im = lens_photo();
    let base = profile_recipe(LensProfileSetup::Custom, OTHER);
    let at = |distortion: f32, vignetting: f32| Recipe {
        lens_distortion: distortion,
        lens_vignetting: vignetting,
        ..base.clone()
    };
    let gain = |r: &Recipe| VignetteField::new(&im, r).unwrap().gain(0., 0.);
    let (g0, g1, g2) = (gain(&at(1., 0.)), gain(&at(1., 1.)), gain(&at(1., 2.)));
    assert_eq!(g0, 1.);
    assert!(g1 > 1.2 && (g2 - g1 * g1).abs() < 1e-4, "{g1} {g2}");
    let scale = |r: &Recipe| {
        let map = crate::develop::image_space::LensMap::new(&im, r).unwrap();
        map.lens.radial_scale_with(1., map.amount)[1]
    };
    let (s0, s1, s2) = (scale(&at(0., 1.)), scale(&at(1., 1.)), scale(&at(2., 1.)));
    assert_eq!(s0, 1.);
    assert!(
        s1 > 1.005 && ((s2 - 1.) - 2. * (s1 - 1.)).abs() < 1e-5,
        "{s1} {s2}"
    );
    // As rendered: corners brighten with the amount, and 0 matches no profile.
    let lum = |r: &Recipe| {
        let out = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        out.pixels[0].iter().sum::<f32>()
    };
    let none = lum(&Recipe::default());
    assert!((lum(&at(0., 0.)) - none).abs() < 1e-4);
    assert!(lum(&at(0., 2.)) > lum(&at(0., 1.)) + 0.01 && lum(&at(0., 1.)) > none + 0.01);
}
/// A profile's distortion never uncovers white, at any amount, and Constrain Crop
/// still crops out what the Transform sliders uncover through it.
#[test]
fn lens_profile_distortion_with_constrain_crop_renders_no_white() {
    use crate::lens::choice::{LensProfileSetup, tests::OTHER};
    let im = lens_photo();
    let white = |out: &Rendered| {
        out.pixels
            .iter()
            .filter(|p| p.iter().all(|v| *v > 0.99))
            .count()
    };
    let mut r = Recipe {
        lens_distortion: 2.,
        ..profile_recipe(LensProfileSetup::Custom, OTHER)
    };
    assert_eq!(
        white(&render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap()),
        0
    );
    r.transform.vertical = 0.6;
    assert!(white(&render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap()) > 100);
    r.constrain_crop = true;
    let constrained = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert_eq!(white(&constrained), 0);
    let aspect = constrained.width as f32 / constrained.height as f32;
    assert!((aspect - 1.5).abs() < 0.06, "{aspect}");
}
/// Switching the Lens Corrections panel off renders no profile, keeps the choice and
/// reports nothing missing.
#[test]
fn lens_corrections_panel_off_bypasses_the_chosen_profile() {
    use crate::lens::choice::{LensProfileSetup, tests::MINE};
    use crate::model::panels::{Panel, PanelState};
    let im = lens_photo();
    let mut r = profile_recipe(LensProfileSetup::Custom, "Gone.lcp");
    assert!(r.missing_lens_profile(&im.metadata).is_some());
    r.lens_profile_choice = profile_recipe(LensProfileSetup::Custom, MINE).lens_profile_choice;
    r.panels.set(Panel::LensCorrections, PanelState::Off);
    assert!(r.as_rendered().lens_correction(&im.metadata).is_none());
    assert_eq!(r.lens_profile_choice.setup, LensProfileSetup::Custom);
    assert_eq!(
        render(&im, &r.checked().unwrap(), 0, Cancel::NEVER)
            .unwrap()
            .pixels,
        render(&im, &Recipe::default().checked().unwrap(), 0, Cancel::NEVER)
            .unwrap()
            .pixels
    );
    r.lens_profile_choice.id = profile_recipe(LensProfileSetup::Custom, "Gone.lcp")
        .lens_profile_choice
        .id;
    assert_eq!(r.missing_lens_profile(&im.metadata), None);
}
/// A profile the edit names that isn't imported is reported with what renders instead.
#[test]
fn a_missing_named_lens_profile_is_reported() {
    use crate::lens::choice::LensProfileSetup;
    let im = lens_photo();
    let m = &im.metadata;
    let mut custom = profile_recipe(LensProfileSetup::Custom, "Gone.lcp");
    custom.lens_profile_choice.adobe_mut().unwrap().name = "Adobe (Gone)".into();
    assert_eq!(
        custom.missing_lens_profile(m).as_deref(),
        Some("Lens profile \"Adobe (Gone)\" isn't imported; no lens correction")
    );
    assert!(custom.lens_correction(m).is_none());
    let auto = Recipe {
        lens_profile_choice: crate::lens::choice::LensProfileChoice {
            setup: LensProfileSetup::Auto,
            ..custom.lens_profile_choice.clone()
        },
        ..custom.clone()
    };
    assert_eq!(
        auto.missing_lens_profile(m).as_deref(),
        Some("Lens profile \"Adobe (Gone)\" isn't imported; using Adobe (Testcam 35mm F2)")
    );
    assert!(
        profile_recipe(LensProfileSetup::Auto, "")
            .missing_lens_profile(m)
            .is_none()
    );
}
/// Changing the lens profile choice is an edit of the Lens Corrections panel, so a
/// switched-off panel turns on with it.
#[test]
fn a_lens_profile_choice_belongs_to_the_lens_corrections_panel() {
    use crate::lens::choice::{LensProfileSetup, tests::MINE};
    use crate::model::panels::Panel;
    let before = profile_recipe(LensProfileSetup::Auto, "");
    let after = profile_recipe(LensProfileSetup::Custom, MINE);
    assert!(Panel::LensCorrections.holds_change(&before, &after));
}

/// The Contrast pivot and the Whites curve are the photo's: the same for the GPU's map pass (whose
/// parameters also run the final pass) as for the plain per-pixel parameters, and not
/// moved by the measured Texture.
#[test]
fn contrast_and_the_scene_stage_are_measured_on_the_photo_alone() {
    use crate::develop::basic_tone::TYPICAL_PIVOT;
    let mut im = fixture();
    im.metadata.cam_xyz = [
        [1.1434, -0.4948, -0.121],
        [-0.3746, 1.2042, 0.1903],
        [-0.0666, 0.1479, 0.52],
    ];
    // Dark with a few bright pixels, so the pivot is not the typical one.
    for (i, p) in im.pixels.iter_mut().enumerate() {
        *p = if i % 9 == 0 {
            [0.9; 3]
        } else {
            p.map(|v| v * 0.3)
        };
    }
    let profile =
        crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata).unwrap();
    let r = Recipe {
        profile: Some(std::sync::Arc::new(profile)),
        contrast: 0.6,
        whites: 0.5,
        shadows: 0.3,
        ..Default::default()
    };
    let camera = camera_stage(&im.metadata, &r);
    let plain = CurveSet::for_image((&im).into(), &r, camera, false);
    let pivot = plain.photo.contrast_pivot;
    assert!((pivot - TYPICAL_PIVOT).abs() > 0.01, "{pivot}");
    assert_ne!(plain.measures, Default::default());
    let gpu = pixel_params::pixel_params((&im).into(), &r).unwrap();
    assert_eq!(gpu.get(pixel_params::slot::LOCAL_PIVOT), [pivot]);
    let map_pass = CurveSet::with_photo_measures((&im).into(), &r, camera);
    assert_eq!(map_pass.photo, plain.photo);
    assert_eq!(map_pass.measures, plain.measures);
    assert_eq!(map_pass.basic.as_ref(), plain.basic.as_ref());
    // The measured Texture, which makes a new image, does not move them.
    let textured = crate::develop::texture::TextureDetail::of(&im, 1., Cancel::NEVER)
        .unwrap()
        .apply(&im, 1.);
    let source = Source {
        untextured: Some(&im),
        ..Source::new(&textured)
    };
    let textured = CurveSet::with_photo_measures(source, &r, camera);
    assert_eq!(textured.photo, plain.photo);
    assert_eq!(textured.measures, plain.measures);
}

/// An HDR edit's Contrast pivots where its SDR rendition's does, as Camera Raw's does:
/// the pivot is measured on the default SDR rendering, never on the HDR master.
#[test]
fn hdr_contrast_pivots_where_its_sdr_rendition_does() {
    let mut im = fixture();
    im.metadata.cam_xyz = [
        [1.1434, -0.4948, -0.121],
        [-0.3746, 1.2042, 0.1903],
        [-0.0666, 0.1479, 0.52],
    ];
    for (i, p) in im.pixels.iter_mut().enumerate() {
        *p = if i % 7 == 0 {
            [0.95; 3]
        } else {
            p.map(|v| v * 0.4)
        };
    }
    let profile =
        crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata).unwrap();
    let mut r = Recipe {
        profile: Some(std::sync::Arc::new(profile)),
        contrast: -0.6,
        ..Default::default()
    };
    let camera = camera_stage(&im.metadata, &r);
    let sdr = CurveSet::for_image((&im).into(), &r, camera, false);
    r.hdr.enabled = true;
    r.hdr.limit = 4.;
    let hdr = CurveSet::for_image((&im).into(), &r, camera, false);
    assert_eq!(hdr.photo, sdr.photo);
    assert!(hdr.hdr.as_ref().is_some_and(|h| h.has_contrast()));
}

/// An HDR rendered file's Contrast pivot still matches its SDR rendition under strong
/// white balance, even though the HDR master leaves the camera stage's pre-matrix clip
/// unclipped (`camera_stage`).
#[test]
fn hdr_rendered_contrast_pivots_where_its_sdr_rendition_does() {
    let srgb: Vec<[u8; 3]> = (0..96u8)
        .map(|i| if i % 5 == 0 { [240; 3] } else { [50 + i; 3] })
        .collect();
    let im = rendered_fixture(&srgb);
    let mut sdr_recipe = Recipe {
        incremental_temperature: -50.,
        incremental_tint: 100.,
        contrast: 0.6,
        ..Recipe::for_rendered(&im.metadata)
    };
    sdr_recipe.update_wb(&im.metadata);
    let sdr_camera = camera_stage(&im.metadata, &sdr_recipe);
    let sdr = CurveSet::for_image((&im).into(), &sdr_recipe, sdr_camera, false);

    let mut hdr_recipe = sdr_recipe.clone();
    hdr_recipe.hdr.enabled = true;
    hdr_recipe.hdr.limit = 4.;
    let hdr_camera = camera_stage(&im.metadata, &hdr_recipe);
    assert_ne!(hdr_camera.clip, sdr_camera.clip);
    let hdr = CurveSet::for_image((&im).into(), &hdr_recipe, hdr_camera, false);
    assert_eq!(hdr.photo, sdr.photo);
}

/// A rendered file's Contrast pivot keeps its Lightroom-calibrated offset above the
/// post-profile rendered block rule (`basic_tone::RENDERED_PIVOT_OFFSET`), while a raw
/// photo's Contrast pivot is measured directly on the linear scene input and stays
/// invariant to Exposure, Dehaze, Whites, Blacks, Shadows, Highlights, ProfileToneCurve
/// and non-negative Crop.
#[test]
fn a_rendered_photos_contrast_keeps_its_rendered_pivot_offset() {
    use crate::develop::basic_tone::RENDERED_PIVOT_OFFSET;
    // Dark with a few bright pixels, so the rendered pivot stays away from its bounds.
    let srgb: Vec<[u8; 3]> = (0..96u8)
        .map(|i| if i % 9 == 0 { [240; 3] } else { [40 + i; 3] })
        .collect();
    let rendered = rendered_fixture(&srgb);
    let r = Recipe {
        contrast: 0.6,
        ..Recipe::for_rendered(&rendered.metadata)
    };
    let camera = camera_stage(&rendered.metadata, &r);
    let rendered_set = CurveSet::with_photo_measures((&rendered).into(), &r, camera);
    let blocks = crate::develop::basic_tone::blocks(
        &rendered
            .pixels
            .iter()
            .map(|p| {
                tone_stage(
                    *p,
                    &Recipe {
                        exposure: 0.,
                        whites: 0.,
                        blacks: 0.,
                        saturation: 0.,
                        vibrance: 0.,
                        ..r.clone()
                    },
                    &rendered_set,
                    camera,
                    [0., 0.],
                    None,
                )
                .map(|v| srgb_encode(v.clamp(0., 1.)))
            })
            .collect::<Vec<_>>(),
        rendered.width as usize,
        rendered.height as usize,
    );
    let base_rendered = crate::develop::basic_tone::photo_pivot(&blocks);
    assert!(
        (rendered_set.photo.contrast_pivot - base_rendered - RENDERED_PIVOT_OFFSET).abs() < 1e-6,
        "rendered {}, base {}",
        rendered_set.photo.contrast_pivot,
        base_rendered
    );
}

/// Camera Raw 18.7 measures a raw photo's Contrast pivot on the linear ProPhoto scene
/// input: scale-invariant across exposure, invariant to Dehaze, tone sliders, and user
/// crop, and using signed below-black averages so high-ISO shadow read noise does not
/// rectify upward and pull the pivot down.
#[test]
fn raw_contrast_pivot_is_scene_invariant_and_uses_signed_shadows() {
    let mut im = fixture();
    im.width = 256;
    im.height = 256;
    let mut pixels = Vec::with_capacity(256 * 256);
    for y in 0..256 {
        for x in 0..256 {
            let v = if x < 64 && y < 64 {
                // Dark shadow with zero-mean read noise crossing below zero.
                let noise = if (x + y) % 2 == 0 { 0.008 } else { -0.008 };
                0.0005 + noise
            } else if x >= 192 && y >= 192 {
                0.80
            } else {
                0.05
            };
            pixels.push([v; 3]);
        }
    }
    im.pixels = pixels.into();
    im.metadata.source = rawmakase_model::camera_data::Source::Raw;
    im.metadata.wb = [1., 1., 1.];
    im.metadata.matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

    let base_r = Recipe {
        contrast: 0.75,
        ..Default::default()
    };
    let cam = camera_stage(&im.metadata, &base_r);
    let base_p = CurveSet::with_photo_measures((&im).into(), &base_r, cam)
        .photo
        .contrast_pivot;

    // Scale invariance: scaling the entire linear raw scene by 4× keeps the same pivot.
    let mut bright = im.clone();
    bright.pixels = im
        .pixels
        .iter()
        .map(|p| p.map(|v| v * 4.))
        .collect::<Vec<_>>()
        .into();
    let bright_p = CurveSet::with_photo_measures((&bright).into(), &base_r, cam)
        .photo
        .contrast_pivot;
    assert!(
        (base_p - bright_p).abs() < 1e-4,
        "base={base_p} bright={bright_p}"
    );

    // Invariant to Exposure, Dehaze, Whites, Blacks, Shadows, Highlights, and user Crop.
    let mut edited = base_r.clone();
    edited.exposure = 1.5;
    edited.effects.dehaze = 0.6;
    edited.whites = 0.5;
    edited.blacks = -0.5;
    edited.shadows = 0.4;
    edited.highlights = -0.4;
    edited.crop = [0.25, 0.25, 0.75, 0.75];
    let edited_p = CurveSet::with_photo_measures((&im).into(), &edited, cam)
        .photo
        .contrast_pivot;
    assert_eq!(base_p, edited_p);

    // Signed shadow preservation: clamping the negative noise to 0 rectifies the dark
    // quadrant upward (~0.004 instead of 0.0005), which lowers `t` and the pivot.
    let mut clamped = im.clone();
    clamped.pixels = im
        .pixels
        .iter()
        .map(|p| crate::develop::color_noise::clip_at_black(*p))
        .collect::<Vec<_>>()
        .into();
    let clamped_p = CurveSet::with_photo_measures((&clamped).into(), &base_r, cam)
        .photo
        .contrast_pivot;
    assert!(
        base_p > clamped_p + 0.03,
        "signed={base_p} should sit well above rectified={clamped_p}"
    );
}

/// A look's parametric curve: a second curve after the user's, as Camera Raw 18.7
/// renders it.
#[test]
fn a_looks_parametric_curve_follows_the_users() {
    use crate::develop::parametric::curve;
    let mut m = fixture().metadata;
    m.cam_xyz = [
        [1.1434, -0.4948, -0.121],
        [-0.3746, 1.2042, 0.1903],
        [-0.0666, 0.1479, 0.52],
    ];
    let mut look = crate::camera_profiles::CameraProfile::creative_for_test(&m);
    let settings = &mut look.enhanced.as_mut().unwrap().settings;
    settings.parametric = [0., -0.15, -0.2, -0.33];
    settings.splits = [0.25, 0.5, 0.75];
    let mut r = Recipe {
        profile: Some(std::sync::Arc::new(look)),
        ..Default::default()
    };
    r.effects.parametric = [0., 0.3, 0., 0.];
    let user = curve([0., 0.3, 0., 0.], [0.25, 0.5, 0.75]).unwrap();
    let own = curve([0., -0.15, -0.2, -0.33], [0.25, 0.5, 0.75]).unwrap();
    let layered = r.with_profile_adjustments().into_owned();
    assert_eq!(layered.effects.parametric, [0., 0.3, 0., 0.]);
    let curve = CurveSet::new(&layered).parametric.unwrap();
    for x in [0.1, 0.3, 0.5, 0.7, 0.9] {
        assert!((curve.eval(x) - own.eval(user.eval(x))).abs() < 1e-3, "{x}");
    }
}

/// The point curves take in what the look's parametric curve leaves, at the
/// Profile Amount, so the Tone Curve's hover mark and targeted point sit where the
/// render reads the pixel.
#[test]
fn point_curve_inputs_follow_the_looks_parametric_curve() {
    use crate::develop::parametric::curve;
    let mut m = fixture().metadata;
    m.cam_xyz = [
        [1.1434, -0.4948, -0.121],
        [-0.3746, 1.2042, 0.1903],
        [-0.0666, 0.1479, 0.52],
    ];
    let mut look = crate::camera_profiles::CameraProfile::creative_for_test(&m);
    let settings = &mut look.enhanced.as_mut().unwrap().settings;
    settings.parametric = [0., -0.15, -0.2, -0.33];
    settings.splits = [0.25, 0.5, 0.75];
    let mut r = Recipe {
        profile: Some(std::sync::Arc::new(look)),
        ..Default::default()
    };
    r.effects.parametric = [0., 0.3, 0., 0.];
    let user = curve([0., 0.3, 0., 0.], [0.25, 0.5, 0.75]).unwrap();
    let own = curve([0., -0.15, -0.2, -0.33], [0.25, 0.5, 0.75]).unwrap();
    let (rgb, channels) = point_curve_inputs([0.5; 3], &r);
    let expected = own.eval(user.eval(0.5));
    assert!((rgb[1] - expected).abs() < 1e-3, "{rgb:?} {expected}");
    // No RGB curve: the channel curves take in the same.
    assert_eq!(rgb, channels);
    // At Profile Amount 0 the look's curve is gone.
    r.profile_amount = 0.;
    let (rgb, _) = point_curve_inputs([0.5; 3], &r);
    assert!((rgb[1] - user.eval(0.5)).abs() < 1e-3, "{rgb:?}");
    // Between and above, the look's curve is the one the render applies.
    for amount in [0.4, 1.6] {
        r.profile_amount = amount;
        let rendered = parametric_curve(&r.with_profile_adjustments()).unwrap();
        for x in [0.1, 0.5, 0.9] {
            let (rgb, _) = point_curve_inputs([x; 3], &r);
            assert_eq!(rgb, rendered.apply([x; 3]), "{amount} {x}");
        }
    }
}

#[test]
fn measured_manual_vignetting_darkens_the_photo_not_the_crop() {
    let mut im = fixture();
    im.pixels = vec![[0.1; 3]; 96].into();
    let mut r = Recipe::for_metadata(&im.metadata);
    r.effects.lens_vignette = -0.5;
    let lum = |p: [f32; 3]| p.iter().sum::<f32>();
    let full = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let at = |im: &Rendered, x: u32, y: u32| lum(im.pixels[(y * im.width + x) as usize]);
    let (corner, centre) = (at(&full, 11, 0), at(&full, 6, 4));
    assert!(corner < centre * 0.9, "{corner} {centre}");
    // Lightroom's positive amounts lighten the corners.
    let lighter = Recipe {
        effects: crate::model::effects::Effects {
            lens_vignette: 0.5,
            ..r.effects.clone()
        },
        ..r.clone()
    };
    assert!(
        at(
            &render(&im, &lighter.checked().unwrap(), 0, Cancel::NEVER).unwrap(),
            11,
            0
        ) > centre * 1.1
    );
    // The gain belongs to the whole photo: a crop keeps each pixel's.
    let cropped = Recipe {
        crop: [0.5, 0., 1., 1.],
        ..r
    };
    let half = render(&im, &cropped.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert!((at(&half, half.width - 1, 0) - corner).abs() < 1e-3);
}

#[test]
fn out_of_gamut_channels_clip_as_camera_raw() {
    // Clipping keeps the channels inside sRGB as they are.
    let lab = srgb_to_lab([1.3, 0.2, -0.1]);
    let out = finish_color(lab).map(srgb_decode);
    assert!(
        (out[0] - 1.).abs() < 1e-5 && (out[1] - 0.2).abs() < 1e-3 && out[2] == 0.,
        "{out:?}"
    );
}
/// New edits render Grain as strong as Camera Raw 18.7 does: Amount 50, Size 25 on a
/// flat mid gray 1500 pixels wide measured an L* standard deviation of 7.3 there.
#[test]
fn new_edits_render_grain_at_camera_raw_strength() -> anyhow::Result<()> {
    let (width, height) = (1500, 40);
    let m = Metadata {
        width,
        height,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let im = CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: vec![[0.18; 3]; (width * height) as usize].into(),
        metadata: m.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut r = Recipe::with_profiles(&m, &[]);
    r.sharpening = 0.;
    r.noise_chroma = 0.;
    let flat = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    r.effects.grain = 0.5;
    let grain = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    let lightness = |p: &[f32; 3]| {
        let v = p[1];
        let y = if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        };
        116. * y.cbrt() - 16.
    };
    let n = flat.pixels.len() as f32;
    let deltas: Vec<f32> = (flat.pixels.iter().zip(&grain.pixels))
        .map(|(a, b)| lightness(b) - lightness(a))
        .collect();
    let mean = deltas.iter().sum::<f32>() / n;
    let deviation = (deltas.iter().map(|d| (d - mean).powi(2)).sum::<f32>() / n).sqrt();
    let gray = flat.pixels.iter().map(lightness).sum::<f32>() / n;
    assert!((35. ..75.).contains(&gray), "{gray}");
    assert!((5.8..8.8).contains(&deviation), "{deviation}");
    Ok(())
}
/// New edits start at Lightroom's Color noise reduction of 25, which takes out a
/// flat's color noise as Camera Raw does on photos.
#[test]
fn new_edits_reduce_colour_noise_as_camera_raw() -> anyhow::Result<()> {
    let (width, height) = (160, 120);
    let m = Metadata {
        width,
        height,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let noise = |x: u32, y: u32, c: u32| {
        let mut v =
            x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b) ^ c.wrapping_mul(0xc2b2ae35);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2c1b3c6d);
        v ^= v >> 12;
        (v as f32 / u32::MAX as f32) * 2. - 1.
    };
    let im = CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                std::array::from_fn(|c| 0.18 * (1. + 0.08 * noise(x, y, c as u32)))
            })
            .collect(),
        metadata: m.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut r = Recipe::with_profiles(&m, &[]);
    assert_eq!(r.noise_chroma, 0.25);
    r.sharpening = 0.;
    let chroma_noise = |r: &Recipe| -> anyhow::Result<f32> {
        let out = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
        let ab: Vec<[f32; 2]> = out
            .pixels
            .iter()
            .map(|p| [p[0] - p[1], p[2] - p[1]])
            .collect();
        let n = ab.len() as f32;
        let mean = ab
            .iter()
            .fold([0.; 2], |a, v| [a[0] + v[0] / n, a[1] + v[1] / n]);
        Ok((ab
            .iter()
            .map(|v| (v[0] - mean[0]).powi(2) + (v[1] - mean[1]).powi(2))
            .sum::<f32>()
            / n)
            .sqrt())
    };
    let on = chroma_noise(&r)?;
    let mut off = r;
    off.noise_chroma = 0.;
    let off = chroma_noise(&off)?;
    let ratio = on / off;
    assert!(ratio < 0.15, "{ratio}");
    Ok(())
}
/// Issue 465: at ISO 2000 a photo's color noise, demosaiced, forms blotches several
/// pixels across, which Lightroom's default Color noise reduction takes out. They are
/// taken out; the noise is measured in the photo, so a photo four times as noisy loses
/// as much of it.
#[test]
fn colour_blotches_are_taken_out() -> anyhow::Result<()> {
    let (width, height) = (256, 256);
    let m = Metadata {
        width,
        height,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let hash = |x: u32, y: u32, c: u32| {
        let mut v =
            x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b) ^ c.wrapping_mul(0xc2b2ae35);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2c1b3c6d);
        v ^= v >> 12;
        (v as f32 / u32::MAX as f32) * 2. - 1.
    };
    // Fine noise plus blotches: noise on a 4-pixel grid, interpolated.
    let blotch = |x: u32, y: u32, c: u32| {
        let (fx, fy) = ((x % 4) as f32 / 4., (y % 4) as f32 / 4.);
        let (gx, gy) = (x / 4, y / 4);
        let at = |dx, dy| hash(gx + dx, gy + dy, c + 7);
        (at(0, 0) * (1. - fx) + at(1, 0) * fx) * (1. - fy)
            + (at(0, 1) * (1. - fx) + at(1, 1) * fx) * fy
    };
    let image = |amplitude: f32| CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                std::array::from_fn(|c| {
                    let c = c as u32;
                    0.18 * (1. + amplitude * (0.5 * hash(x, y, c) + blotch(x, y, c)))
                })
            })
            .collect(),
        metadata: m.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    // The color noise of 8×8 block averages: the blotches, without the finest noise.
    let blotches = |im: &CameraImage, r: &Recipe| -> anyhow::Result<f32> {
        let out = crate::develop::render(im, &r.checked()?, 0, Cancel::NEVER)?;
        let blocks: Vec<[f32; 2]> = (0..(width / 8) * (height / 8))
            .map(|b| {
                let (bx, by) = (b % (width / 8) * 8, b / (width / 8) * 8);
                let mut s = [0.; 2];
                for y in by..by + 8 {
                    for x in bx..bx + 8 {
                        let p = out.pixels[(y * width + x) as usize];
                        s = [s[0] + (p[0] - p[1]) / 64., s[1] + (p[2] - p[1]) / 64.];
                    }
                }
                s
            })
            .collect();
        let n = blocks.len() as f32;
        let mean = blocks
            .iter()
            .fold([0.; 2], |a, v| [a[0] + v[0] / n, a[1] + v[1] / n]);
        Ok((blocks
            .iter()
            .map(|v| (v[0] - mean[0]).powi(2) + (v[1] - mean[1]).powi(2))
            .sum::<f32>()
            / n)
            .sqrt())
    };
    let mut r = Recipe::with_profiles(&m, &[]);
    r.sharpening = 0.;
    let mut off = r.clone();
    off.noise_chroma = 0.;
    for amplitude in [0.04, 0.16] {
        let im = image(amplitude);
        let before = blotches(&im, &off)?;
        let kept = blotches(&im, &r)? / before;
        assert!(kept < 0.3, "{amplitude}: {kept}");
    }
    Ok(())
}

fn noisy_luminance_fixture() -> CameraImage {
    let mut im = fixture();
    im.width = 128;
    im.height = 128;
    im.metadata.width = 128;
    im.metadata.height = 128;
    let hash = |x: u32, y: u32| {
        let mut v = x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2c1b3c6d);
        v ^= v >> 12;
        v as f32 / u32::MAX as f32 - 0.5
    };
    im.pixels = (0..128 * 128)
        .map(|i| {
            let (x, y) = (i % 128, i / 128);
            [0.1 + 0.02 * hash(x, y) + 0.025 * hash(x / 4, y / 4); 3]
        })
        .collect();
    im
}

/// Issue #386: luminance NR must suppress multi-pixel blotches, not only soften
/// single-pixel grain. Measure the rendered flat in 4×4 blocks, as in the photo
/// investigation, relative to the same render at Amount 0.
#[test]
fn luminance_noise_reduces_coarse_capture_noise() -> Result<()> {
    let im = noisy_luminance_fixture();
    let mut r = Recipe {
        sharpening: 0.,
        noise_chroma: 0.,
        ..Recipe::for_metadata(&im.metadata)
    };
    let energy = |out: &Rendered| {
        let mut means = Vec::new();
        for by in 4..28 {
            for bx in 4..28 {
                let mut sum = 0.;
                for y in by * 4..by * 4 + 4 {
                    for x in bx * 4..bx * 4 + 4 {
                        sum += out.pixels[y * 128 + x][1] / 16.;
                    }
                }
                means.push(sum);
            }
        }
        let mean = means.iter().sum::<f32>() / means.len() as f32;
        means.iter().map(|v| (v - mean).powi(2)).sum::<f32>()
    };
    let baseline = energy(&render(&im, &r.checked()?, 0, Cancel::NEVER)?);
    r.noise_luma = 0.5;
    let reduced = energy(&render(&im, &r.checked()?, 0, Cancel::NEVER)?);
    let retained = (reduced / baseline).sqrt();
    assert!(retained < 0.65, "coarse noise retained: {retained}");
    Ok(())
}

#[test]
fn color_detail_does_not_control_luminance_noise_reduction() -> Result<()> {
    let im = noisy_luminance_fixture();
    let mut r = Recipe {
        noise_luma: 0.5,
        noise_chroma: 0.,
        sharpening: 0.,
        ..Recipe::for_metadata(&im.metadata)
    };
    r.effects.chroma_detail = 0.;
    let low = render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    r.effects.chroma_detail = 1.;
    let high = render(&im, &r.checked()?, 0, Cancel::NEVER)?;
    assert_eq!(low.pixels, high.pixels);
    Ok(())
}

#[test]
fn lens_ca_protects_finite_stripes_at_every_phase() {
    for period in [3.03, 3.6, 3.8, 4.] {
        for phase in [0., std::f32::consts::FRAC_PI_4, std::f32::consts::FRAC_PI_2] {
            let error = lens_ca_stripe_error(period, phase);
            assert!(error < 0.001, "period={period} phase={phase}: {error}");
        }
    }
}

fn lens_ca_stripe_error(period: f32, phase: f32) -> f32 {
    use crate::optics::{LensCorrection, Radial};
    let mut im = fixture();
    im.width = 192;
    im.height = 192;
    im.metadata.width = im.width;
    im.metadata.height = im.height;
    im.metadata.xtrans = true;
    im.pixels = (0..192 * 192)
        .map(|i| {
            let l = 0.1
                + if (76..112).contains(&(i / 192)) {
                    0.06 * (std::f32::consts::TAU * (i % 192) as f32 / period + phase).sin()
                } else {
                    0.
                };
            [1.08 * l, l, 0.92 * l]
        })
        .collect();
    im.metadata.lens = Some(LensCorrection {
        source: "test".into(),
        default_on: true,
        vignetting: None,
        distortion: None,
        chromatic: Some([
            Radial {
                knots: vec![0., 1.],
                values: vec![1.004; 2],
            },
            Radial {
                knots: vec![0., 1.],
                values: vec![1.; 2],
            },
        ]),
        gain_map: None,
        ..Default::default()
    });
    let r = Recipe::for_metadata(&im.metadata);
    let warp = LensWarp::new(&im, &r).unwrap();
    let mut error = 0f32;
    for y in 75..113 {
        for x in 30..162 {
            let p = warp.sample((&im).into(), x as f32, y as f32, 0.);
            error = error.max((p[0] / p[1] - 1.08).abs());
        }
    }
    error
}

#[test]
fn stripe_ca_guard_keeps_isolated_edges_resolved_colour_and_noise() {
    use crate::optics::{LensCorrection, Radial};
    let mut im = fixture();
    im.width = 192;
    im.height = 64;
    im.metadata.width = im.width;
    im.metadata.height = im.height;
    im.metadata.xtrans = true;
    im.metadata.lens = Some(LensCorrection {
        source: "test".into(),
        default_on: true,
        vignetting: None,
        distortion: None,
        chromatic: Some([
            Radial {
                knots: vec![0., 1.],
                values: vec![1.004; 2],
            },
            Radial {
                knots: vec![0., 1.],
                values: vec![0.997; 2],
            },
        ]),
        gain_map: None,
        ..Default::default()
    });
    for case in 0..5 {
        let mut seed = 0x23456789u32;
        im.pixels = (0..192 * 64)
            .map(|i| {
                let x = (i % 192) as f32;
                if case == 1 {
                    let v = (std::f32::consts::TAU * x / 3.03).sin();
                    [0.1 + 0.07 * v, 0.1 - 0.06 * v, 0.1 + 0.04 * v]
                } else if case == 3 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let l = 0.08 + 0.04 * (seed >> 8) as f32 / 16777216.;
                    [1.08 * l, l, 0.92 * l]
                } else if case == 2 {
                    std::array::from_fn(|_| {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        0.1 + 0.04 * ((seed >> 8) as f32 / 16777216. - 0.5)
                    })
                } else {
                    let edge = |x: f32| 0.03 + 0.2 / (1. + (-(x - 70.) / 2.).exp());
                    let slat = if case == 4 && x < 68. {
                        1. + 0.25 * (std::f32::consts::TAU * (i / 192) as f32 / 3.03).sin()
                    } else {
                        1.
                    };
                    [edge(x + 0.3) * slat, edge(x) * slat, edge(x - 0.2) * slat]
                }
            })
            .collect();
        let mut unguarded = im.clone();
        unguarded.metadata.xtrans = false;
        let r = Recipe::for_metadata(&im.metadata);
        let a = LensWarp::new(&im, &r).unwrap();
        let b = LensWarp::new(&unguarded, &r).unwrap();
        let mut changed = 0;
        for y in 10..54 {
            for x in 10..182 {
                // The textured side may need alias protection; the ordinary
                // CA edge beside it must retain the original correction.
                if case == 4 && x < 68 {
                    continue;
                }
                let p = a.sample((&im).into(), x as f32, y as f32, 0.);
                let q = b.sample((&unguarded).into(), x as f32, y as f32, 0.);
                if case == 3 {
                    changed += usize::from(p.iter().zip(q).any(|(a, b)| (a - b).abs() > 1e-5));
                } else {
                    assert_eq!(p, q, "changed case={case} at {x},{y}");
                }
            }
        }
        assert!(changed < 44 * 172 / 20, "noise pixels changed: {changed}");
    }
}

/// A Lensfun lens the edit chose renders from its own copy of the calibration: the
/// warp carries it, with lateral CA read at green's source radius, on the CPU and in
/// the GPU's parameters, and with nothing installed.
#[test]
fn a_lensfun_choice_reaches_the_warp_and_the_gpu() {
    use crate::lens::lensfun::fixture;
    let metadata = fixture::photo();
    let im = CameraImage {
        width: metadata.width,
        height: metadata.height,
        pixels: vec![[0.2; 3]; (metadata.width * metadata.height) as usize].into(),
        metadata,
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut r = Recipe {
        lens_profile: true,
        lens_distortion: 2.,
        ..Default::default()
    };
    r.lens_profile_choice.choose_lensfun(fixture::choice());
    let warp = LensWarp::new(&im, &r).unwrap();
    assert!(warp.map.lens.source.starts_with("Lensfun"));
    assert!(warp.map.lens.chromatic_at_source);
    assert_eq!(warp.map.amount, 2.);
    assert!(warp.vignetting.is_some());
    let mut tables = Vec::new();
    let params = super::gpu_params::lens_gpu_params(&im, &r, false, 0, &mut tables);
    assert_eq!(params[0], 2., "lateral CA at the source radius");
    assert!(params[8] >= 0. && params[10] >= 0., "red and blue tables");
    // Switched off, the edit renders no Lensfun correction.
    r.lens_profile = false;
    assert!(LensWarp::new(&im, &r).is_none_or(|w| !w.map.lens.source.starts_with("Lensfun")));
}
/// A render uses a small part of a worker's stack. Rayon can run another render's
/// task on a thread that waits inside a render, so renders nest on one stack: with
/// each render's curve tables on its stack (over 768 KiB for this one), two or three
/// of them overflowed Rayon's 2 MiB threads in the color tests. An overflow aborts
/// the test binary and names this test's thread.
#[test]
fn a_render_fits_in_an_eighth_of_a_worker_stack() -> anyhow::Result<()> {
    let curve = ToneCurve {
        points: vec![[0., 0.], [0.25, 0.3], [0.75, 0.7], [1., 1.]],
        ..Default::default()
    };
    // An HDR edit with every point curve holds the most curve tables: its master
    // and its SDR rendition (which `render` gives) are both checked.
    let mut im = fixture();
    im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let mut r = Recipe {
        profile: crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata)
            .map(std::sync::Arc::new),
        exposure: 0.4,
        contrast: 0.3,
        ..Default::default()
    };
    r.hdr.enabled = true;
    r.curve = curve.clone();
    r.effects.channels = [curve.clone(), curve.clone(), curve];
    let r = r.checked()?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .stack_size(256 * 1024)
        .thread_name(|_| "a_render_fits_in_an_eighth_of_a_worker_stack".into())
        .build()?;
    pool.install(|| {
        crate::develop::render(&im, &r, 0, Cancel::NEVER)?;
        crate::develop::render_hdr(&im, &r, None, 0, Cancel::NEVER)
    })?;
    Ok(())
}

/// Masked Texture applies the same positive-channel guard as global `TextureDetail::apply`
/// so a whole-photo Texture mask renders signed below-black pixels identically to the
/// global Texture slider without amplifying negative noise.
#[test]
fn masked_texture_matches_global_texture_on_signed_pixels() -> anyhow::Result<()> {
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};

    let (w, h) = (32u32, 32u32);
    let mut im = fixture();
    im.width = w;
    im.height = h;
    im.metadata.width = w;
    im.metadata.height = h;
    im.pixels = (0..(w * h) as usize)
        .map(|i| {
            let (x, y) = (i % w as usize, i / w as usize);
            let checker = if (x + y) % 2 == 0 { 0.04 } else { 0.002 };
            if y < 12 {
                [-0.015 * ((x % 3) as f32 + 1.), checker - 0.01, -0.008]
            } else {
                [checker, checker * 0.8, checker * 1.1]
            }
        })
        .collect::<Vec<_>>()
        .into();

    let plain = crate::develop::render(&im, &Recipe::default().checked()?, 0, Cancel::NEVER)?;

    let mut global_recipe = Recipe::default();
    global_recipe.effects.texture = 0.8;
    let global = crate::develop::render(&im, &global_recipe.checked()?, 0, Cancel::NEVER)?;
    assert_ne!(global.pixels, plain.pixels);

    let mut masked_recipe = Recipe::default();
    masked_recipe.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.5, 2.0],
            to: [0.5, 3.0],
        })],
        adjust: LocalAdjust {
            texture: 0.8,
            ..Default::default()
        },
        ..Default::default()
    });
    let masked = crate::develop::render(&im, &masked_recipe.checked()?, 0, Cancel::NEVER)?;

    assert_eq!(global.pixels, masked.pixels);
    Ok(())
}

/// Camera Raw 18.7 runs RAW SDR Saturation before `ProfileLookTable` and RAW SDR
/// Vibrance between `ProfileLookTable` and `ProfileToneCurve`.
#[test]
fn raw_sdr_saturation_precedes_profile_look_and_vibrance_follows_it() {
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let profile = Arc::new(
        crate::camera_profiles::CameraProfile::camera_matrix_default(&m)
            .unwrap()
            .with_test_tables(),
    );
    let pro = [0.42, 0.24, 0.14];
    let r = Recipe {
        profile: Some(profile.clone()),
        saturation: 0.6,
        vibrance: -0.5,
        ..Default::default()
    };
    let lut = CurveSet::new(&r);
    let actual = profile_stage(pro, &r, &lut, None);
    let sat = crate::develop::color_mixer::apply_raw_saturation(pro, 0.6);
    let vib = crate::develop::color_mixer::RawVibrance::new(-0.5).unwrap();
    let expected = profile.finish_with(sat, |p| vib.apply(p));
    assert_eq!(actual, expected);
    // Swapping Saturation after the profile's look tables produces a visibly different color.
    let wrong_order = profile.finish_with(pro, |p| {
        vib.apply(crate::develop::color_mixer::apply_raw_saturation(p, 0.6))
    });
    let diff: f32 = actual
        .iter()
        .zip(&wrong_order)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f32::max);
    assert!(
        diff > 1e-3,
        "expected look-table ordering difference, got {diff}"
    );
}

/// Camera Raw 19.0.1 runs RAW SDR HSL between RAW SDR Vibrance and
/// `ProfileToneCurve` (after `ProfileLookTable`), and `PixelOutput::MixerInput`
/// taps the linear ProPhoto RGB entering `RawHsl` so Targeted Adjustment keeps
/// seeing the pre-HSL color even after a strong HSL hue or saturation edit.
#[test]
fn raw_sdr_hsl_runs_after_vibrance_before_profile_tone_and_mixer_input_precedes_it() {
    let m = Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    let profile = Arc::new(
        crate::camera_profiles::CameraProfile::camera_matrix_default(&m)
            .unwrap()
            .with_test_tables(),
    );
    let pro = [0.16, 0.40, 0.12];
    let mut r = Recipe {
        profile: Some(profile.clone()),
        saturation: 0.25,
        vibrance: 0.4,
        ..Default::default()
    };
    r.hsl[3] = [0.6, -0.74, -0.2];
    let lut = CurveSet::new(&r);
    assert!(lut.raw_hsl.is_some());
    assert!(lut.mixer.is_none());

    let actual = profile_stage(pro, &r, &lut, None);
    let sat = crate::develop::color_mixer::apply_raw_saturation(pro, 0.25);
    let vib = crate::develop::color_mixer::RawVibrance::new(0.4).unwrap();
    let hsl = crate::develop::color_mixer::RawHsl::new(r.hsl).unwrap();
    let expected = profile.finish_with(sat, |p| hsl.apply(vib.apply(p)));
    assert_eq!(actual, expected);

    // Swapping Vibrance and HSL order produces a measurably different result.
    let swapped = profile.finish_with(sat, |p| vib.apply(hsl.apply(p)));
    let diff: f32 = actual
        .iter()
        .zip(&swapped)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f32::max);
    assert!(
        diff > 1e-3,
        "expected Vibrance->HSL ordering diff, got {diff}"
    );

    // `PixelOutput::MixerInput` stays invariant to HSL edits on RAW SDR.
    let mut r_gray_green = r.clone();
    r_gray_green.hsl[3] = [1.0, -1.0, -0.5];
    let cam = camera_stage(&m, &r);
    let r_no_hsl = Recipe {
        hsl: [[0.; 3]; 8],
        ..r
    };
    let mut lut_no_hsl = CurveSet::new(&r_no_hsl);
    lut_no_hsl.output = PixelOutput::MixerInput;
    let mut lut_with_hsl = CurveSet::new(&r_gray_green);
    lut_with_hsl.output = PixelOutput::MixerInput;
    let in_without = process_pixel(pro, &r_no_hsl, &lut_no_hsl, cam, [0., 0.], None);
    let in_with = process_pixel(pro, &r_gray_green, &lut_with_hsl, cam, [0., 0.], None);
    assert_eq!(in_without, in_with);
    assert!(
        in_with[1] > in_with[0] && in_with[1] > in_with[2],
        "MixerInput should still see the green input before HSL: {in_with:?}"
    );
}

/// A positive photo of scene exposures within the synthetic film's range: smooth
/// gradients across about 1.9 decades, some saturated, and a grey patch.
fn film_scene() -> CameraImage {
    crate::develop::negative::tests::image(48, 32, |x, y| {
        if (20..28).contains(&x) && (12..20).contains(&y) {
            return [0.18; 3];
        }
        let (x, y) = (x as f32 / 47., y as f32 / 31.);
        [
            10f32.powf(-1.9 + 1.85 * x),
            10f32.powf(-1.9 + 1.85 * y),
            10f32.powf(-1.9 + 1.85 * (1. - x) * (0.5 + 0.5 * y)),
        ]
    })
}
/// The synthetic colour film's scan of [`film_scene`], and the recipes that render
/// the positive and the scan with its conversion: the same but for it.
fn scanned_scene(plain: Recipe) -> (CameraImage, CameraImage, Recipe, Recipe) {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let positive = film_scene();
    let negative = COLOUR.scanned(&positive);
    let converted = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        ..plain.clone()
    };
    (positive, negative, plain, converted)
}

/// A scanned negative with its conversion gives back the positive it was made from:
/// the scene tone stage's input, the photo's measures and white point, and what the
/// controls that read the photo measure of it (Shadows and Highlights' map, Dehaze's
/// haze, Contrast's pivot, which a raw's measures take on the scene tone stage's
/// input), as the conversion gives the scene back within the film's range. What it
/// renders as, a print, is
/// `a_converted_negatives_neutral_scale_renders_from_paper_black_linear_up_to_white`'s.
#[test]
fn a_converted_negative_renders_as_its_positive() {
    let (positive, negative, plain, converted) = scanned_scene(scene_stage_recipe());
    let close = |a: f32, b: f32, tolerance: f32| (a - b).abs() <= tolerance;
    let tap = |im: &CameraImage, r: &Recipe| {
        let camera = camera_stage(&im.metadata, r);
        let mut lut = CurveSet::with_photo_measures(im.into(), r, camera);
        lut.output = PixelOutput::SceneInput;
        let pixels: Vec<[f32; 3]> = im
            .pixels
            .iter()
            .map(|p| process_pixel(*p, r, &lut, camera, [0., 0.], None))
            .collect();
        (lut.measures, pixels)
    };
    let (want, scene) = tap(&positive, &plain);
    let (got, converted_scene) = tap(&negative, &converted);
    for (a, b) in scene.iter().zip(&converted_scene) {
        assert!(
            (0..3).all(|c| close(a[c], b[c], 2e-3 * a[c].abs().max(1e-3))),
            "{a:?} {b:?}"
        );
    }
    // In stops. The white is the conversion's, at 1 as the positive's sensor clips:
    // the scan's own clip is its film base.
    for (name, a, b) in [
        ("sensor white", want.sensor_white, got.sensor_white),
        ("max", want.max, got.max),
        ("min", want.min, got.min),
        ("dark", want.dark, got.dark),
        ("p99", want.p99, got.p99),
        ("whites p99", want.whites_p99, got.whites_p99),
        ("contrast pivot", want.contrast_pivot, got.contrast_pivot),
    ] {
        assert!(close(a, b, 0.01), "{name}: {a} {b}");
    }
    let prepared = |im: &CameraImage, r: &Recipe| {
        let camera = camera_stage(&im.metadata, r);
        CurveSet::for_image(im.into(), r, camera, false)
    };
    let (want, got) = (prepared(&positive, &plain), prepared(&negative, &converted));
    let (a, b) = (want.local.as_ref().unwrap(), got.local.as_ref().unwrap());
    for (i, p) in scene.iter().enumerate() {
        let (x, y) = ((i % 48) as f32, (i / 48) as f32);
        let lum = crate::develop::scene_tone::luminance(*p);
        let (a, b) = (a.gain(x, y, lum), b.gain(x, y, lum));
        assert!(close(a, b, 2e-3 * a), "map at {x} {y}: {a} {b}");
    }
    let (a, b) = (want.scene.haze.unwrap().air, got.scene.haze.unwrap().air);
    assert!(
        (0..3).all(|c| close(a[c], b[c], 2e-3 * a[c])),
        "{a:?} {b:?}"
    );
    // And without its conversion, the scan renders as the negative it is.
    let shown =
        |im: &CameraImage, r: &Recipe| render(im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert_ne!(
        shown(&negative, &plain).pixels,
        shown(&negative, &converted).pixels
    );
}

/// A converted negative's white is its own brightest, but no lower than the
/// conversion's `dmax` at 1: highlights the film holds above `dmax` (Auto places the
/// midtones, not the densest film) roll off into the white point as a photo's do
/// below its sensor's clip, rather than clipping at 1.
#[test]
fn a_converted_negatives_white_follows_its_highlights_above_dmax() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let measures = |gain: f32| {
        let mut positive = film_scene();
        for p in positive.pixels.iter_mut() {
            *p = p.map(|v| v * gain);
        }
        let negative = COLOUR.scanned(&positive);
        let r = Recipe {
            negative: Some(COLOUR.conversion(FilmType::Colour)),
            ..Default::default()
        };
        let camera = camera_stage(&negative.metadata, &r);
        CurveSet::with_photo_measures((&negative).into(), &r, camera).measures
    };
    // Within `dmax`: the white is 1, as before.
    let within = measures(1.);
    assert!(within.sensor_white.abs() < 0.01, "{within:?}");
    // Two stops above it: the white is the brightest, two stops up.
    let above = measures(4.);
    assert!((above.sensor_white - above.max).abs() < 1e-3, "{above:?}");
    assert!(
        (above.sensor_white - (within.max + 2.)).abs() < 0.05,
        "{above:?} {within:?}"
    );
}

/// A converted scan's white follows its highlights whether the scan is a RAW or a
/// rendered file (a TIFF from a scanner): its light is the conversion's, not the
/// file's, so a rendered file's own white (its pseudo-scene's) doesn't apply. The
/// review's case: as a TIFF, a highlight 1.8 stops over `dmax` clipped with it at 1;
/// it rolls off into white above `dmax`, which stays below it.
#[test]
fn a_converted_rendered_scans_white_follows_its_highlights() {
    use crate::develop::quality::{Stage, render_stage};
    use crate::model::negative::{FilmType, NegativeConversion};
    let n = NegativeConversion {
        decode: Default::default(),
        film: FilmType::BlackWhite,
        base: [0.5; 3],
        dmin: [0.; 3],
        dmax: [0.6; 3],
    };
    let out = |rendered: bool| {
        let mut im = crate::develop::negative::tests::image(64, 64, |x, _| {
            [0.5 * 10f32.powf(-if x < 32 { 0.6 } else { 0.9 }); 3]
        });
        if rendered {
            im.metadata.source = crate::camera_data::Source::Rendered;
            im = crate::develop::rendered::to_scene(im);
        }
        let mut r = if rendered {
            Recipe::for_rendered(&im.metadata)
        } else {
            Recipe::default()
        };
        r.negative = Some(n.clone());
        let shown = render_stage(&im, &r, Stage::SceneOutput, Cancel::NEVER).unwrap();
        let at = |x: usize| shown.pixels[32 * 64 + x][1];
        (at(16), at(48))
    };
    let (raw, tiff) = (out(false), out(true));
    assert!(
        raw.1 > raw.0 * 1.05 && raw.0 < 0.95 && raw.1 <= 1.,
        "{raw:?}"
    );
    assert!(
        (tiff.0 - raw.0).abs() < 0.02 && (tiff.1 - raw.1).abs() < 0.02,
        "{tiff:?} against {raw:?}"
    );
}

/// A converted rendered scan takes Highlights as a RAW scan does: its white is
/// re-measured after them, and their map is a RAW's, not a rendered file's whose white
/// is pinned at 1. The review's case: the TIFF kept its white from before Highlights,
/// and the rendered file's near-white trim on Highlights up.
#[test]
fn a_converted_rendered_scan_takes_highlights_as_a_raw_scan() {
    use crate::develop::quality::{Stage, render_stage};
    use crate::model::negative::{FilmType, NegativeConversion};
    let n = NegativeConversion {
        decode: Default::default(),
        film: FilmType::BlackWhite,
        base: [0.5; 3],
        dmin: [0.; 3],
        dmax: [0.6; 3],
    };
    let out = |rendered: bool, highlights: f32| {
        let mut im = crate::develop::negative::tests::image(64, 64, |x, y| {
            let d = 0.3 + 0.9 * (x as f32 / 63.) * (0.5 + 0.5 * y as f32 / 63.);
            [0.5 * 10f32.powf(-d); 3]
        });
        if rendered {
            im.metadata.source = crate::camera_data::Source::Rendered;
            im = crate::develop::rendered::to_scene(im);
        }
        let mut r = if rendered {
            Recipe::for_rendered(&im.metadata)
        } else {
            Recipe::default()
        };
        r.negative = Some(n.clone());
        r.highlights = highlights;
        render_stage(&im, &r, Stage::SceneOutput, Cancel::NEVER)
            .unwrap()
            .pixels
    };
    // What Highlights does, apart from how either scan renders at 0: the file's own
    // rendering differs from the RAW's by about a percent.
    let (raw0, tiff0) = (out(false, 0.), out(true, 0.));
    for highlights in [-1., -0.5, 0.5, 1.] {
        let (raw, tiff) = (out(false, highlights), out(true, highlights));
        let worst = (0..raw.len())
            .map(|i| {
                let effect = |a: &[[f32; 3]], at0: &[[f32; 3]]| a[i][1] / at0[i][1].max(1e-3);
                (effect(&raw, &raw0) - effect(&tiff, &tiff0)).abs()
            })
            .fold(0f32, f32::max);
        assert!(worst < 0.004, "Highlights {highlights}: {worst}");
    }
}

/// Black & white film converts to equal channels before white balance: a scan of a
/// toned base renders as greys at neutral white balance.
#[test]
fn a_converted_black_and_white_negative_renders_grey() {
    use crate::develop::negative::synthetic::BLACK_WHITE;
    use crate::model::negative::FilmType;
    let im = BLACK_WHITE.scanned(&film_scene());
    let r = Recipe {
        negative: Some(BLACK_WHITE.conversion(FilmType::BlackWhite)),
        ..Default::default()
    };
    let camera = camera_stage(&im.metadata, &r);
    let mut lut = CurveSet::with_photo_measures((&im).into(), &r, camera);
    lut.output = PixelOutput::SceneInput;
    for p in &im.pixels {
        let out = process_pixel(*p, &r, &lut, camera, [0., 0.], None);
        let spread =
            out.iter().copied().fold(0., f32::max) - out.iter().copied().fold(1., f32::min);
        assert!(spread < 1e-4 * out[1].max(1e-3), "{out:?}");
    }
}

/// A neutral scale from deep shadow to two stops above the synthetic film's `dmax`
/// (scene 1.0), its greys a 64th of the range apart, under a camera matrix so a
/// profile can be derived from it.
fn grey_scale() -> CameraImage {
    let mut im = crate::develop::negative::tests::image(64, 4, |x, _| {
        [0.004 * (1000f32).powf(x as f32 / 63.); 3]
    });
    im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    im
}
/// The camera profile a recipe for `im` renders through: none (the default shoulder
/// without one) or the camera matrix's, with the DNG default tone curve.
fn profiles_of(im: &CameraImage) -> [Option<Arc<crate::camera_profiles::CameraProfile>>; 2] {
    [
        None,
        Some(Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata).unwrap(),
        )),
    ]
}
/// A converted negative renders as a print, not as a photo of a scene: its neutral
/// scale starts at the paper black and is linear from the toe's end up to white,
/// without the camera profile's tone curve (or the shoulder a photo without a profile
/// gets) or the scene tone stage's default white point and black, and above white it
/// rolls off instead of clipping. The scale reaches above white, so nothing lifts its
/// upper tones.
#[test]
fn a_converted_negatives_neutral_scale_renders_from_paper_black_linear_up_to_white() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::develop::scene_tone::print::{PAPER_BLACK, TOE_END};
    use crate::model::negative::FilmType;
    let positive = grey_scale();
    let negative = COLOUR.scanned(&positive);
    for profile in profiles_of(&positive) {
        let r = Recipe {
            negative: Some(COLOUR.conversion(FilmType::Colour)),
            profile: profile.clone(),
            ..Default::default()
        };
        let camera = camera_stage(&negative.metadata, &r);
        let mut tap = CurveSet::with_photo_measures((&negative).into(), &r, camera);
        tap.output = PixelOutput::SceneInput;
        let shown = render(&negative, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let named = profile.as_ref().map_or("none", |p| p.name.as_str());
        let mut previous = 0f32;
        let mut above = Vec::new();
        for x in 0..64 {
            let scene = crate::develop::scene_tone::luminance(process_pixel(
                negative.pixels[x],
                &r,
                &tap,
                camera,
                [x as f32, 0.],
                None,
            ));
            let out = crate::color::luminance(shown.pixels[x].map(srgb_decode));
            assert!(
                out >= previous - 1e-4,
                "{named}: not monotone at {scene}: {out}"
            );
            previous = out;
            if scene <= 0.75 {
                let print = scene + PAPER_BLACK * (1. - scene / TOE_END).max(0.).powi(3);
                assert!(
                    (out - print).abs() <= 0.015 * print + 2e-4,
                    "{named}: scene {scene} renders at {out}, not {print}"
                );
            } else if scene > 1. {
                above.push((scene, out));
            }
        }
        // Above white the brightest still reach white, and get there gradually.
        let (&(_, first), &(_, last)) = (above.first().unwrap(), above.last().unwrap());
        assert!(above.len() > 8, "{named}: {above:?}");
        assert!(last > 0.98 && first < last - 0.03, "{named}: {above:?}");
    }
}
/// A print renders film that let almost no light through (a holder's edge, the film
/// past the frame) as plain paper white: such film converts to values far above
/// white whose channels differ by the scan's noise, and they go to neutral white
/// together rather than each clipping on its own into coloured speckles. What lies
/// below white is untouched by them. (A frame dimmer than the print's lift target
/// would lose its upper lift to the border, which keys it on the frame's brightest;
/// this one reaches the target without it.)
#[test]
fn a_converted_negatives_unlit_border_renders_neutral_white() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let (w, h) = (64u32, 32u32);
    let border = |x: u32| !(4..60).contains(&x);
    let positive = {
        let mut im = crate::develop::negative::tests::image(w, h, |x, y| match (x / 14, y / 16) {
            (0, 0) => [0.18; 3],
            (1, 0) => [0.4, 0.1, 0.05],
            (2, 0) => [0.05, 0.3, 0.1],
            (3, 0) => [0.08, 0.1, 0.45],
            (0, 1) => [0.9; 3],
            (1, 1) => [0.02; 3],
            (2, 1) => [0.7, 0.55, 0.1],
            _ => [0.3, 0.2, 0.25],
        });
        im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        im
    };
    let clean = COLOUR.scanned(&positive);
    // The border recorded next to no light: film denser than `dmax` by one to four
    // stops of scene exposure, in each channel by its own noise.
    let mut noisy = clean.clone();
    for (i, p) in noisy.pixels.iter_mut().enumerate() {
        if border(i as u32 % w) {
            let n =
                |k: u32| 2f32.powf(1. + 3. * ((i as u32 * 7919 + k * 104_729) % 97) as f32 / 96.);
            *p = COLOUR.scan([n(1), n(2), n(3)]);
        }
    }
    let [_, profile] = profiles_of(&positive);
    // Without sharpening and noise reduction, which reach across the border's edge.
    let r = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        profile,
        sharpening: 0.,
        noise_chroma: 0.,
        ..Default::default()
    };
    let shown = |im: &CameraImage| {
        render(im, &r.checked().unwrap(), 0, Cancel::NEVER)
            .unwrap()
            .pixels
            .into_iter()
            .map(|p| p.map(srgb_decode))
            .collect::<Vec<[f32; 3]>>()
    };
    let (with, without) = (shown(&noisy), shown(&clean));
    let scene = crate::develop::quality::render_stage(
        &clean,
        &r,
        crate::develop::quality::Stage::SceneInput,
        Cancel::NEVER,
    )
    .unwrap()
    .pixels;
    for (i, p) in with.iter().enumerate() {
        let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        if border(i as u32 % w) {
            assert!(lo > 0.95 && hi - lo < 0.02, "border at {i}: {p:?}");
        } else if scene[i].iter().all(|v| *v < 0.75) {
            // Below the shoulder's knee nothing changes for the border's sake, but for
            // the white curves' sampling (0.2% of the value), whose top follows the
            // frame's brightest.
            let q = without[i];
            assert!(
                (0..3).all(|c| (p[c] - q[c]).abs() <= 2e-3 * q[c].max(0.1)),
                "{i}: {p:?} {q:?}"
            );
        }
    }
}
/// A neutral scale from no light (the conversion's black point) to 0.75 of white: a
/// dim, flat frame whose brightest stays below the print's lift target. `ramp` is its
/// width; the first eighth of it is black.
fn dim_scale(ramp: u32) -> CameraImage {
    let mut im = crate::develop::negative::tests::image(ramp, 4, |x, _| {
        if x < ramp / 8 {
            [0.; 3]
        } else {
            [0.004 * (0.75f32 / 0.004).powf(x as f32 / (ramp - 1) as f32); 3]
        }
    });
    im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    im
}
/// A dim frame, one whose brightest stays below the print's lift target (a flat,
/// overcast scene), has its upper tones lifted: its brightest renders brighter than
/// the scene has it, and middle grey where it is. The lift is keyed on the frame's
/// brightest before Exposure, so Exposure moves the tones through the same lift rather
/// than fitting another, the GPU port's as the CPU's.
#[test]
fn a_dim_prints_upper_tones_are_lifted_the_same_at_any_exposure() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::develop::scene_tone::print::{PIVOT, TOE_END};
    use crate::model::negative::FilmType;
    let positive = dim_scale(64);
    let negative = COLOUR.scanned(&positive);
    let [_, profile] = profiles_of(&positive);
    let r = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        profile,
        ..Default::default()
    };
    let camera = camera_stage(&negative.metadata, &r);
    let mut tap = CurveSet::with_photo_measures((&negative).into(), &r, camera);
    tap.output = PixelOutput::SceneInput;
    let shown = render(&negative, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    for x in 8..64 {
        let scene = crate::develop::scene_tone::luminance(process_pixel(
            negative.pixels[x],
            &r,
            &tap,
            camera,
            [x as f32, 0.],
            None,
        ));
        let out = crate::color::luminance(shown.pixels[x].map(srgb_decode));
        if (TOE_END..=PIVOT).contains(&scene) {
            assert!(
                (out - scene).abs() <= 0.015 * scene,
                "scene {scene} renders at {out}"
            );
        } else if x == 63 {
            assert!(
                out > 1.1 * scene,
                "the brightest, {scene}, renders at {out}"
            );
        }
    }
    let lift = |exposure: f32| {
        let r = Recipe {
            exposure,
            ..r.clone()
        };
        pixel_params::pixel_params((&negative).into(), &r)
            .unwrap()
            .get(pixel_params::slot::SCENE_PRINT)[3]
    };
    let at_0 = lift(0.);
    assert!(at_0 > 0., "{at_0}");
    // Below and above the lift's target, before and after Exposure.
    for exposure in [-1., -0.5, 0.5, 1.] {
        assert_eq!(lift(exposure), at_0, "Exposure {exposure}");
    }
}
/// A print's deepest shadows render at its paper black, a dark grey, not at 0: the
/// conversion's black point and the film thinner than it come out at the toe's floor.
/// Blacks works after the print curve, so Blacks −50 still takes them to pure black.
#[test]
fn a_prints_black_is_paper_black_and_blacks_takes_it_to_black() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::develop::scene_tone::print::PAPER_BLACK;
    use crate::model::negative::FilmType;
    let positive = dim_scale(64);
    let negative = COLOUR.scanned(&positive);
    let [_, profile] = profiles_of(&positive);
    let base = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        profile,
        sharpening: 0.,
        noise_chroma: 0.,
        ..Default::default()
    };
    let black = |r: &Recipe| {
        let shown = render(&negative, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        (0..8)
            .map(|x| crate::color::luminance(shown.pixels[x].map(srgb_decode)))
            .fold(0f32, f32::max)
    };
    let paper = black(&base);
    assert!(
        (paper - PAPER_BLACK).abs() < 0.1 * PAPER_BLACK,
        "black renders at {paper}"
    );
    let blacks = black(&Recipe {
        blacks: -0.5,
        ..base
    });
    assert!(blacks < 1e-5, "Blacks -50 renders black at {blacks}");
}
/// A black & white conversion stays neutral through the print curve, its toe, its
/// upper lift and its shoulder: every pixel renders with equal channels, a dim frame's
/// lifted upper tones and a bright frame's highlights above white alike.
#[test]
fn a_converted_black_and_white_negative_prints_neutral() {
    use crate::develop::negative::synthetic::BLACK_WHITE;
    use crate::model::negative::FilmType;
    for positive in [dim_scale(64), grey_scale(), film_scene()] {
        let mut positive = positive;
        positive.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let negative = BLACK_WHITE.scanned(&positive);
        for profile in profiles_of(&positive) {
            let r = Recipe {
                negative: Some(BLACK_WHITE.conversion(FilmType::BlackWhite)),
                profile,
                ..Default::default()
            };
            let shown = render(&negative, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
            for p in &shown.pixels {
                let spread =
                    p.iter().copied().fold(0., f32::max) - p.iter().copied().fold(1., f32::min);
                assert!(spread < 2e-4, "{p:?}");
            }
        }
    }
}
/// Settings that push a print far past the white its shoulder was measured for (an
/// extreme white balance, Exposure, Whites down) still take what they push two stops
/// or more above white to neutral white, whatever its colour. Highlights works before
/// the shoulder, so what it brings back under white keeps its colour, as on a photo;
/// and a saturated colour below white can clip in one channel on leaving the output's
/// gamut, as any photo's does.
#[test]
fn a_print_pushed_past_its_white_clips_to_neutral_white() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let positive = crate::develop::negative::tests::image(64, 8, |x, y| {
        let v = 0.004 * (1000f32).powf(x as f32 / 63.);
        match y % 4 {
            0 => [v; 3],
            1 => [v, 0.4 * v, 0.2 * v],
            2 => [0.3 * v, v, 0.5 * v],
            _ => [0.2 * v, 0.4 * v, v],
        }
    });
    let mut positive = positive;
    positive.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let negative = COLOUR.scanned(&positive);
    let [_, profile] = profiles_of(&positive);
    let base = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        profile,
        sharpening: 0.,
        noise_chroma: 0.,
        ..Default::default()
    };
    let cases = [
        (
            "warm",
            Recipe {
                temperature: 2000.,
                tint: 60.,
                ..base.clone()
            },
        ),
        (
            "cool",
            Recipe {
                temperature: 40000.,
                tint: -60.,
                ..base.clone()
            },
        ),
        (
            "exposure +3",
            Recipe {
                exposure: 3.,
                ..base.clone()
            },
        ),
        (
            "whites -50",
            Recipe {
                whites: -0.5,
                exposure: 2.,
                ..base
            },
        ),
    ];
    for (name, r) in cases {
        let shown = render(&negative, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let scene = crate::develop::quality::render_stage(
            &negative,
            &r,
            crate::develop::quality::Stage::SceneInput,
            Cancel::NEVER,
        )
        .unwrap();
        let mut above = 0;
        for (p, s) in shown.pixels.iter().zip(&scene.pixels) {
            let p = p.map(srgb_decode);
            let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
            // A sixteenth of the way left two stops above white, a 256th four stops.
            let x = s.iter().copied().fold(0f32, f32::max);
            if x >= 4. {
                above += 1;
                let spread = if x >= 16. { 0.01 } else { 0.1 };
                assert!(
                    lo > 0.9 && hi - lo < spread,
                    "{name}: {s:?} renders at {p:?}"
                );
            }
        }
        assert!(above > 0, "{name}");
    }
}
/// A print without a camera profile finishes as one through the camera matrix's
/// profile does: its ProPhoto values held to 0–1 before they turn into display RGB,
/// so a colour Whites, Saturation or Vibrance takes out of range lands where it does
/// under a profile. (The GPU port renders only recipes with a profile.)
#[test]
fn a_print_without_a_profile_finishes_as_one_with_the_matrix_profile() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let im = grey_scale();
    let [none, matrix] = profiles_of(&im);
    let print = |profile| Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        profile,
        ..Default::default()
    };
    let (bare, profiled) = (print(none), print(matrix));
    let (a, b) = (CurveSet::new(&bare), CurveSet::new(&profiled));
    assert!(a.print && b.print);
    for pro in [
        [1.4, -0.2, 0.5],
        [0.3, 1.2, -0.05],
        [-0.1, 0.2, 0.9],
        [0.5; 3],
    ] {
        let (x, y) = (
            profile_stage(pro, &bare, &a, None),
            profile_stage(pro, &profiled, &b, None),
        );
        assert!(
            (0..3).all(|c| (x[c] - y[c]).abs() < 1e-5),
            "{pro:?}: {x:?} {y:?}"
        );
    }
}
/// A print has no default black, so Shadows, which moves the dark key the default
/// black follows, leaves its white curves as the measures make them, globally and in
/// masks; nothing is measured for it.
#[test]
fn shadows_leave_a_prints_white_curves_as_measured() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let positive = grey_scale();
    let negative = COLOUR.scanned(&positive);
    let [_, profile] = profiles_of(&positive);
    let r = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        profile,
        shadows: 0.6,
        ..Default::default()
    };
    let camera = camera_stage(&negative.metadata, &r);
    for masked in [false, true] {
        let lut = CurveSet::for_image((&negative).into(), &r, camera, masked);
        let measured = crate::develop::scene_tone::SceneTone::new(&r, &lut.measures, None);
        assert_eq!(lut.scene.global, measured.global, "masked {masked}");
        assert!(lut.scene.global.shadow_black_samples().is_none());
    }
}
/// A photo keeps its photographic rendition: the profile's tone curve lifts its
/// midtones, and the scene tone stage keeps its default black.
#[test]
fn a_photo_keeps_its_photographic_rendition() {
    let im = grey_scale();
    let [_, profile] = profiles_of(&im);
    let r = Recipe {
        profile,
        ..Default::default()
    };
    let camera = camera_stage(&im.metadata, &r);
    let lut = CurveSet::with_photo_measures((&im).into(), &r, camera);
    assert!(lut.scene.global.default_black_samples().is_some());
    let shown = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    // The grey nearest 0.18 of the scene.
    let x = (0..64)
        .min_by(|&a, &b| {
            let at = |x: usize| (im.pixels[x][1] - 0.18).abs();
            at(a).total_cmp(&at(b))
        })
        .unwrap();
    let out = crate::color::luminance(shown.pixels[x].map(srgb_decode));
    assert!(out > 1.5 * im.pixels[x][1], "{out}");
}
/// The Basic panel works on a converted negative as on any photo: each control moves
/// the print the way it moves a photo.
#[test]
fn basic_controls_act_on_a_converted_negative() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let positive = grey_scale();
    let negative = COLOUR.scanned(&positive);
    let [_, profile] = profiles_of(&positive);
    let base = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        profile,
        ..Default::default()
    };
    let shown = |r: &Recipe| {
        render(&negative, &r.checked().unwrap(), 0, Cancel::NEVER)
            .unwrap()
            .pixels
            .iter()
            .map(|p| crate::color::luminance(p.map(srgb_decode)))
            .collect::<Vec<f32>>()
    };
    let plain = shown(&base);
    // A deep shadow, a midtone, a light tone below white, and above white a bright
    // tone and the brightest.
    let (dark, mid, light, bright, top) = (8, 32, 45, 55, 63);
    let at = |r: Recipe, x: usize| shown(&r)[x] / plain[x];
    let cases: [(&str, Recipe, usize, bool); 8] = [
        (
            "Exposure +1",
            Recipe {
                exposure: 1.,
                ..base.clone()
            },
            mid,
            true,
        ),
        (
            "Contrast +50",
            Recipe {
                contrast: 0.5,
                ..base.clone()
            },
            dark,
            false,
        ),
        (
            "Contrast +50",
            Recipe {
                contrast: 0.5,
                ..base.clone()
            },
            light,
            true,
        ),
        (
            "Highlights -80",
            Recipe {
                highlights: -0.8,
                ..base.clone()
            },
            top,
            false,
        ),
        (
            "Shadows +80",
            Recipe {
                shadows: 0.8,
                ..base.clone()
            },
            dark,
            true,
        ),
        (
            "Whites +50",
            Recipe {
                whites: 0.5,
                ..base.clone()
            },
            light,
            true,
        ),
        (
            "Whites -50",
            Recipe {
                whites: -0.5,
                ..base.clone()
            },
            bright,
            false,
        ),
        (
            "Blacks -50",
            Recipe {
                blacks: -0.5,
                ..base
            },
            dark,
            false,
        ),
    ];
    for (name, r, x, brighter) in cases {
        let ratio = at(r, x);
        assert!(
            if brighter { ratio > 1.01 } else { ratio < 0.99 },
            "{name} at {x}: {ratio}"
        );
    }
}

/// A converted raw's HDR master is refused, as an HDR file's is, with an ordinary and
/// with an HDR camera profile: the print renders in SDR only. Neither the CPU nor the
/// GPU port renders the master, and the edit's SDR rendition is the print, its
/// middle grey where the scene has it.
#[test]
fn a_converted_raws_hdr_master_is_refused_and_its_sdr_rendition_is_the_print() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let positive = crate::develop::negative::tests::image(8, 4, |_, _| [0.18; 3]);
    let mut negative = COLOUR.scanned(&positive);
    negative.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let ordinary =
        crate::camera_profiles::CameraProfile::camera_matrix_default(&negative.metadata).unwrap();
    for profile in [ordinary.clone(), ordinary.as_hdr_for_test()] {
        let hdr = profile.is_hdr();
        let mut r = Recipe {
            negative: Some(COLOUR.conversion(FilmType::Colour)),
            profile: Some(Arc::new(profile)),
            ..Default::default()
        };
        r.hdr.enabled = true;
        let error = crate::develop::quality::render_hdr(
            &negative,
            &r.checked().unwrap(),
            None,
            0,
            Cancel::NEVER,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("negative conversion"),
            "{hdr}: {error}"
        );
        let master = r.resolved_hdr(&negative.metadata).into_owned();
        assert!(
            pixel_params::pixel_params_hdr(
                (&negative).into(),
                &master,
                &crate::develop::filters::ResolvedFilters::none(),
            )
            .is_none()
        );
        let shown = render(&negative, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let grey = crate::color::luminance(shown.pixels[2 * 8 + 4].map(srgb_decode));
        assert!((grey / 0.18 - 1.).abs() < 0.02, "{hdr}: {grey}");
    }
}

/// The white balance picker reads a scanned negative's positive: picking a grey of the
/// scene gives the gains picking it on the positive gives.
#[test]
fn the_neutral_picker_reads_the_converted_negative() {
    let (mut positive, _, plain, converted) = scanned_scene(Recipe::default());
    // A grey under warm light.
    for (i, p) in positive.pixels.iter_mut().enumerate() {
        if (8..24).contains(&(i / 48)) {
            *p = [0.3, 0.2, 0.12];
        }
    }
    let negative = crate::develop::negative::synthetic::COLOUR.scanned(&positive);
    let want = neutral_pick(&positive, &plain, 0.5, 0.5);
    let got = neutral_pick(&negative, &converted, 0.5, 0.5);
    for c in 0..3 {
        assert!((got[c] / want[c] - 1.).abs() < 2e-3, "{got:?} {want:?}");
    }
    assert!((want[0] - 2. / 3.).abs() < 1e-3 && (want[2] - 0.2 / 0.12).abs() < 1e-3);
}

/// Auto white balance and Auto tone measure a scanned negative through its
/// conversion: Auto white balance chooses for it what it chooses for its positive, and
/// Auto tone measures the print it renders as, whose midtones stay where the scene has
/// them, where the photo's rendition through the profile's tone curve lifts them. Only
/// what Auto tone measures is checked: the sliders it sets from it are fitted to
/// photos (docs/negative-conversion.md#limits).
#[test]
fn auto_reads_a_converted_negatives_positive() {
    let (mut positive, _, plain, converted) = scanned_scene(Recipe::default());
    positive.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let [_, profile] = profiles_of(&positive);
    let (plain, converted) = (
        Recipe {
            profile: profile.clone(),
            ..plain
        },
        Recipe {
            profile,
            ..converted
        },
    );
    // A cast for Auto white balance to find.
    for p in positive.pixels.iter_mut() {
        *p = [p[0] * 1.2, p[1], p[2] * 0.8];
    }
    let negative = crate::develop::negative::synthetic::COLOUR.scanned(&positive);
    let want = crate::develop::auto_white_balance(&positive, &plain, Cancel::NEVER).unwrap();
    let got = crate::develop::auto_white_balance(&negative, &converted, Cancel::NEVER).unwrap();
    assert!(
        (got.temperature - want.temperature).abs() < 20. && (got.tint - want.tint).abs() < 1.,
        "{} {} against {} {}",
        got.temperature,
        got.tint,
        want.temperature,
        want.tint
    );
    assert_eq!(got.negative, converted.negative);
    use crate::develop::quality::{Stage, render_stage};
    // The grey patch's middle.
    let at = 16 * 48 + 24;
    let measured = |im: &CameraImage, r: &Recipe, stage: Stage| {
        let r = crate::develop::auto_tone_basis(r);
        render_stage(im, &r, stage, Cancel::NEVER).unwrap().pixels[at]
    };
    let scene =
        crate::develop::scene_tone::luminance(measured(&negative, &converted, Stage::SceneInput));
    let shown = |p: [f32; 3]| crate::color::luminance(p.map(srgb_decode));
    let print = shown(measured(&negative, &converted, Stage::AutoBasis));
    let photo = shown(measured(&positive, &plain, Stage::AutoBasis));
    assert!((print / scene - 1.).abs() < 0.02, "{print} {scene}");
    assert!(photo > 1.5 * print, "{photo} {print}");
    let got = crate::develop::auto_tone(&negative, &converted, Cancel::NEVER).unwrap();
    assert_eq!(got.negative, converted.negative);
}

/// The Auto black & white mix measures a scanned negative's positive: the same mix as
/// for the positive it was made from, colours spread along the same axis.
#[test]
fn the_auto_black_and_white_mix_reads_a_converted_negatives_positive() {
    use crate::model::measures::PhotoMeasures;
    let (positive, negative, plain, converted) = scanned_scene(Recipe::default());
    let want = crate::develop::Measures(&positive).auto_gray_mix(&plain, &positive.metadata);
    let got = crate::develop::Measures(&negative).auto_gray_mix(&converted, &negative.metadata);
    assert!(
        (0..8).all(|band| (got[band] - want[band]).abs() < 0.015),
        "{got:?} against {want:?}"
    );
}

/// Point Color's dropper and the Targeted Adjustment Tool sample the positive, as the
/// print renders it: below white and without a profile, the scene values through the
/// print's toe (the scene reaches above white, so nothing lifts its upper tones).
#[test]
fn panel_samples_read_a_converted_negatives_positive() {
    use crate::develop::quality::{Stage, point_color_pick, render_stage, targeted_sample};
    use crate::develop::scene_tone::print::{PAPER_BLACK, TOE_END};
    let (positive, negative, plain, converted) = scanned_scene(Recipe::default());
    let mut scene = render_stage(&positive, &plain, Stage::SceneInput, Cancel::NEVER).unwrap();
    let toe = |x: f32| x + PAPER_BLACK * (1. - x / TOE_END).max(0.).powi(3);
    for p in &mut scene.pixels {
        *p = crate::develop::scene_tone::rgb_tone(*p, toe);
    }
    // The 5 × 5 pixels the samples average.
    let mean = |u: f32, v: f32, f: &dyn Fn([f32; 3]) -> [f32; 3]| {
        let at = |t: f32, size: u32| ((t * size as f32) as u32).saturating_sub(2).min(size - 5);
        let (x0, y0) = (at(u, 48), at(v, 32));
        let mut sum = [0f32; 3];
        for y in y0..y0 + 5 {
            for x in x0..x0 + 5 {
                let p = f(scene.pixels[(y * 48 + x) as usize].map(|v| v.max(0.)));
                (0..3).for_each(|c| sum[c] += p[c] / 25.);
            }
        }
        sum
    };
    for (u, v) in [(0.5, 0.5), (0.2, 0.7), (0.8, 0.3)] {
        let [h, s, value] = crate::color::hsv::rgb_to_hsv(mean(u, v, &|p| p));
        let want = [(h / std::f32::consts::TAU * 6.).rem_euclid(6.), s, value];
        let got = point_color_pick(&negative, &converted, u, v, Cancel::NEVER).unwrap();
        // A grey has no hue to compare.
        let compared = if want[1] > 0.05 { 0..3 } else { 1..3 };
        assert!(
            compared
                .into_iter()
                .all(|c| (got[c] - want[c]).abs() < 0.01),
            "{got:?} {want:?}"
        );
        let [red, green, blue] = mean(u, v, &|p| p.map(srgb_encode));
        let want = 0.299 * red + 0.587 * green + 0.114 * blue;
        let got = targeted_sample(&negative, &converted, u, v, Cancel::NEVER).unwrap();
        assert!((got.tone - want).abs() < 0.01, "{} {}", got.tone, want);
    }
}

/// A scanned TIFF or JPEG (a rendered file) converts its own linear values, as the
/// conversion's film base is measured in them: a grey ramp's negative renders as a
/// neutral ramp, brighter for a brighter scene.
#[test]
fn a_rendered_scan_renders_a_neutral_positive() {
    use crate::develop::negative::synthetic::BLACK_WHITE;
    use crate::model::negative::FilmType;
    let greys: Vec<[f32; 3]> = (0..=20)
        .map(|i| [10f32.powf(-2. * (1. - i as f32 / 20.)); 3])
        .collect();
    let mut im = crate::develop::negative::tests::image(greys.len() as u32, 1, |x, _| {
        BLACK_WHITE.scan(greys[x as usize])
    });
    im.metadata.source = crate::camera_data::Source::Rendered;
    let im = crate::develop::rendered::to_scene(im);
    let mut r = Recipe::for_rendered(&im.metadata);
    r.negative = Some(BLACK_WHITE.conversion(FilmType::BlackWhite));
    let out = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let mut last = -1f32;
    for p in &out.pixels {
        assert!(
            (p[0] - p[1]).abs() < 0.01 && (p[1] - p[2]).abs() < 0.01,
            "{p:?}"
        );
        assert!(p[1] >= last, "{:?}", out.pixels);
        last = p[1];
    }
    // The darkest grey, 0.01 of white, renders dark: through the print's toe, so no more
    // than the paper black above it.
    let darkest = srgb_decode(out.pixels[0][1]);
    assert!(
        darkest < 0.01 + crate::develop::scene_tone::print::PAPER_BLACK + 0.002
            && out.pixels[20][1] > 0.8,
        "{:?}",
        out.pixels
    );
}

/// The GPU port renders a RAW's conversion and a rendered file's
/// (`gpu::tests::gpu_develop_matches_cpu_pixel_stage` compares both with the CPU). A
/// rendered file's reads the file's linear values, so the port gets the tables that
/// render them from its pseudo-scene; without a conversion the port's slot is off.
#[test]
fn the_gpu_port_takes_a_raws_conversion_and_a_rendered_files() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let mut im = film_scene();
    im.metadata.cam_xyz = [[0.9, -0.3, -0.1], [-0.4, 1.2, 0.2], [-0.1, 0.2, 0.6]];
    let profile =
        crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata).unwrap();
    let positive = Recipe {
        profile: Some(std::sync::Arc::new(profile)),
        ..Default::default()
    };
    let params = pixel_params::pixel_params((&im).into(), &positive).unwrap();
    assert_eq!(params.get(pixel_params::slot::NEGATIVE), [0.; 19]);
    let converted = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        ..positive
    };
    let params = pixel_params::pixel_params((&im).into(), &converted).unwrap();
    let negative = params.get(pixel_params::slot::NEGATIVE);
    assert_eq!([negative[0], negative[17], negative[18]], [1., 0., 0.]);
    let rendered = rendered_fixture(&[[200, 120, 80], [20, 10, 5]]);
    let mut r = Recipe::for_rendered(&rendered.metadata);
    let unconverted = pixel_params::pixel_params((&rendered).into(), &r).unwrap();
    assert_eq!(unconverted.get(pixel_params::slot::NEGATIVE), [0.; 19]);
    r.negative = converted.negative;
    let params = pixel_params::pixel_params((&rendered).into(), &r).unwrap();
    let negative = params.get(pixel_params::slot::NEGATIVE);
    assert_eq!([negative[0], negative[17]], [1., 1.]);
    // Its tables are among the port's.
    let tables = crate::develop::rendered::gpu_tables();
    assert_eq!(
        params.table_slice(negative[18] as usize, tables.len()),
        tables
    );
}
/// The GPU port renders a converted negative as the CPU does, as a print: without the
/// profile's tone curve or the default black, and with the shoulder above white; a
/// photo keeps both and gets no shoulder.
#[test]
fn the_gpu_port_renders_a_converted_negative_as_a_print() {
    use crate::develop::negative::synthetic::COLOUR;
    use crate::model::negative::FilmType;
    let positive = grey_scale();
    let negative = COLOUR.scanned(&positive);
    let [_, profile] = profiles_of(&positive);
    let photo = Recipe {
        profile,
        ..Default::default()
    };
    let converted = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        ..photo.clone()
    };
    let tone = photo.profile.as_ref().unwrap().gpu_tables(0.).tone.len() as f32;
    let params = pixel_params::pixel_params((&positive).into(), &photo).unwrap();
    assert_eq!(params.get(pixel_params::slot::TONE_COUNT), [tone]);
    assert_eq!(params.get(pixel_params::slot::PROFILE_TONE), [1.]);
    assert_eq!(params.get(pixel_params::slot::SCENE_KEYS)[2], 1.);
    assert_eq!(params.get(pixel_params::slot::SCENE_PRINT), [0.; 6]);
    let params = pixel_params::pixel_params((&negative).into(), &converted).unwrap();
    // The curve's points stay in the parameters, so nothing that reads them finds an
    // empty table; the profile stage leaves the curve out.
    assert_eq!(params.get(pixel_params::slot::TONE_COUNT), [tone]);
    assert_eq!(params.get(pixel_params::slot::PROFILE_TONE), [0.]);
    assert_eq!(params.get(pixel_params::slot::SCENE_KEYS)[2], 0.);
    assert_eq!(params.get(pixel_params::slot::SCENE_DEFAULT_BLACK), [-1.]);
    let [black, _, _, _, knee, curvature] = params.get(pixel_params::slot::SCENE_PRINT) else {
        unreachable!()
    };
    assert_eq!(*knee, crate::develop::scene_tone::print::KNEE);
    assert_eq!(*black, crate::develop::scene_tone::print::PAPER_BLACK);
    assert!(*curvature > 0., "{curvature}");
}

#[test]
fn preview_clamps_extreme_aspect_ratios_to_at_least_one_pixel() {
    assert_eq!(sampling::measurement_size(1000, 4000, 1), (1, 1));
    assert_eq!(sampling::measurement_size(4000, 1000, 1), (1, 1));
    assert_eq!(sampling::measurement_size(6000, 4000, 512), (512, 341));
    assert_eq!(sampling::measurement_size(6000, 4000, 0), (6000, 4000));

    let make = |width: u32, height: u32| CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: vec![[0.2, 0.3, 0.4]; (width * height) as usize].into(),
        metadata: Metadata {
            width,
            height,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };

    let portrait = preview(&make(10, 40), 1);
    assert_eq!((portrait.width, portrait.height), (1, 1));
    assert_eq!(portrait.pixels.len(), 1);

    let landscape = preview(&make(40, 10), 1);
    assert_eq!((landscape.width, landscape.height), (1, 1));
    assert_eq!(landscape.pixels.len(), 1);
}

fn vignette_test_image(w: u32, h: u32, fill: impl Fn(u32, u32) -> [f32; 3]) -> CameraImage {
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.push(fill(x, y));
        }
    }
    CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: Metadata {
            width: w,
            height: h,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}

fn linear_vignette_recipe(im: &CameraImage) -> Recipe {
    let profile = crate::camera_profiles::CameraProfile::embedded(&im.metadata).for_hdr_light();
    Recipe {
        profile: Some(std::sync::Arc::new(profile)),
        ..Default::default()
    }
}

fn srgb_luminance(rgb: [f32; 3]) -> f32 {
    let [r, g, b] = rgb.map(srgb_decode);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Issue #1732: Highlight Priority (`Style=1`) runs in S3 after Exposure & Dehaze and
/// before Shadows/Highlights, Clarity, Whites/Blacks, Contrast, Point Curve and Look,
/// so positive Clarity, Whites/Blacks, Contrast and S-curves strongly amplify darkening
/// while negative Clarity weakens it and Dehaze leaves the darkening ratio unchanged.
#[test]
fn vignette_highlight_priority_interacts_with_scene_tone_and_curves() {
    use crate::model::effects::VignetteStyle;
    let flat = vignette_test_image(128, 96, |_, _| [0.18; 3]);
    let base_r = linear_vignette_recipe(&flat);
    let corner_ev = |edit: &dyn Fn(&mut Recipe)| -> (f32, f32) {
        let mut r0 = base_r.clone();
        edit(&mut r0);
        let mut r1 = r0.clone();
        r1.effects.vignette = -0.34;
        r1.effects.vignette_style = VignetteStyle::HighlightPriority;
        let out0 = render(&flat, &r0.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let out1 = render(&flat, &r1.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let c = (out0.height / 2 * out0.width + out0.width / 2) as usize;
        let centre_diff = (out1.pixels[c][1] - out0.pixels[c][1]).abs();
        let ev = (srgb_luminance(out1.pixels[0]).max(1e-6)
            / srgb_luminance(out0.pixels[0]).max(1e-6))
        .log2();
        (centre_diff, ev)
    };

    let (c_neut, ev_neut) = corner_ev(&|_| {});
    assert!(c_neut < 1e-4, "centre drifted: {c_neut}");

    let (c_cl_pos, ev_cl_pos) = corner_ev(&|r| r.effects.clarity = 0.37);
    assert!(
        c_cl_pos < 1e-4,
        "centre drifted under Clarity +37: {c_cl_pos}"
    );
    assert!(
        ev_cl_pos / ev_neut > 1.5,
        "Clarity +37 must amplify HP darkening: neut={ev_neut:.3} EV, cl+37={ev_cl_pos:.3} EV"
    );

    let (c_cl_neg, ev_cl_neg) = corner_ev(&|r| r.effects.clarity = -0.37);
    assert!(
        c_cl_neg < 1e-4,
        "centre drifted under Clarity -37: {c_cl_neg}"
    );
    assert!(
        ev_cl_neg / ev_neut < 0.85,
        "Clarity -37 must weaken HP darkening: neut={ev_neut:.3} EV, cl-37={ev_cl_neg:.3} EV"
    );

    let (_, ev_wb) = corner_ev(&|r| {
        r.whites = 0.26;
        r.blacks = -0.18;
    });
    assert!(
        ev_wb / ev_neut > 1.10,
        "Whites/Blacks must amplify HP darkening: neut={ev_neut:.3} EV, wb={ev_wb:.3} EV"
    );

    let (_, ev_con) = corner_ev(&|r| r.contrast = 0.40);
    assert!(
        ev_con / ev_neut > 1.20,
        "Contrast +40 must amplify HP darkening: neut={ev_neut:.3} EV, con={ev_con:.3} EV"
    );

    let (_, ev_scurve) = corner_ev(&|r| {
        r.curve = ToneCurve {
            points: vec![[0., 0.], [0.25, 0.12], [0.75, 0.88], [1., 1.]],
            ..Default::default()
        };
    });
    assert!(
        ev_scurve / ev_neut > 1.30,
        "Point S-curve must amplify HP darkening: neut={ev_neut:.3} EV, scurve={ev_scurve:.3} EV"
    );

    // Multi-tone textured scene: Highlights -90 / Shadows +82 and Clarity +37 amplify HP
    // darkening without drifting the unvignetted centre, and Dehaze +50 leaves HP darkening
    // EV invariant (Dehaze runs before Highlight Priority).
    let tex = vignette_test_image(128, 96, |x, y| {
        let fx = x as f32 / 127.;
        let base = (0.015f32 * (0.45 / 0.015f32).powf(fx)).clamp(0.01, 0.50);
        let mod_v = if ((x / 8) + (y / 8)) % 2 == 0 {
            1.1
        } else {
            0.9
        };
        [base * mod_v; 3]
    });
    let tex_r = linear_vignette_recipe(&tex);
    let corner_r_ev = |base_r: &Recipe, edit: &dyn Fn(&mut Recipe)| -> (f32, f32) {
        let mut r0 = base_r.clone();
        edit(&mut r0);
        let mut r1 = r0.clone();
        r1.effects.vignette = -0.60;
        r1.effects.vignette_style = VignetteStyle::HighlightPriority;
        let out0 = render(&tex, &r0.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let out1 = render(&tex, &r1.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let c = (out0.height / 2 * out0.width + out0.width / 2) as usize;
        let centre_diff = (out1.pixels[c][1] - out0.pixels[c][1]).abs();
        let tr = (out0.width - 1) as usize;
        let ev = (srgb_luminance(out1.pixels[tr]).max(1e-6)
            / srgb_luminance(out0.pixels[tr]).max(1e-6))
        .log2();
        (centre_diff, ev)
    };
    let (_, tex_neut) = corner_r_ev(&tex_r, &|_| {});
    let (c_tcl, tex_cl) = corner_r_ev(&tex_r, &|r| r.effects.clarity = 0.37);
    assert!(c_tcl < 1e-3, "centre drifted under Clarity +37: {c_tcl}");
    assert!(
        tex_cl / tex_neut > 1.15,
        "Textured Clarity +37 must amplify HP darkening: neut={tex_neut:.3}, cl={tex_cl:.3}"
    );
    let (c_dh, tex_dh) = corner_r_ev(&tex_r, &|r| r.effects.dehaze = 0.50);
    assert!(c_dh < 1e-3, "centre drifted under Dehaze +50: {c_dh}");
    assert!(
        (tex_dh - tex_neut).abs() < 0.05,
        "Dehaze +50 must not distort HP darkening EV: neut={tex_neut:.3}, dh={tex_dh:.3}"
    );
    // Through a filmic profile tone curve, Highlights -90 / Shadows +82 pulls the bright
    // corner off the shoulder onto the steeper midtone slope, amplifying HP darkening.
    let filmic_r = Recipe {
        profile: Some(std::sync::Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&tex.metadata).unwrap(),
        )),
        ..Default::default()
    };
    let (_, filmic_neut) = corner_r_ev(&filmic_r, &|_| {});
    let (c_hlsh, filmic_hlsh) = corner_r_ev(&filmic_r, &|r| {
        r.highlights = -0.90;
        r.shadows = 0.82;
    });
    assert!(
        c_hlsh < 1e-3,
        "centre drifted under Highlights -90 / Shadows +82: {c_hlsh}"
    );
    assert!(
        filmic_hlsh / filmic_neut > 1.03,
        "Highlights -90 / Shadows +82 must amplify bright-corner HP darkening: neut={filmic_neut:.3}, hlsh={filmic_hlsh:.3}"
    );
}

/// Issue #1732: Color Priority (`Style=2`) sits after S3 (Shadows/Highlights, Clarity,
/// Whites/Blacks) and before Contrast, Point Curves and Look, while Paint Overlay
/// (`Style=3`) runs at the end of the pipeline and stays invariant under all tone controls.
#[test]
fn vignette_color_priority_and_paint_overlay_stage_placement() {
    use crate::model::effects::VignetteStyle;
    let flat = vignette_test_image(128, 96, |_, _| [0.18; 3]);
    let base_r = linear_vignette_recipe(&flat);
    let corner_ev = |style: VignetteStyle, amount: f32, edit: &dyn Fn(&mut Recipe)| -> f32 {
        let mut r0 = base_r.clone();
        edit(&mut r0);
        let mut r1 = r0.clone();
        r1.effects.vignette = amount;
        r1.effects.vignette_style = style;
        let out0 = render(&flat, &r0.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let out1 = render(&flat, &r1.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        (srgb_luminance(out1.pixels[0]).max(1e-6) / srgb_luminance(out0.pixels[0]).max(1e-6)).log2()
    };

    // Color Priority darkening (-60): invariant under Clarity and Whites/Blacks,
    // amplified by Contrast and Point S-curve.
    let cp_neut = corner_ev(VignetteStyle::ColorPriority, -0.60, &|_| {});
    let cp_cl = corner_ev(VignetteStyle::ColorPriority, -0.60, &|r| {
        r.effects.clarity = 0.37;
    });
    let cp_wb = corner_ev(VignetteStyle::ColorPriority, -0.60, &|r| {
        r.whites = 0.26;
        r.blacks = -0.18;
    });
    let cp_con = corner_ev(VignetteStyle::ColorPriority, -0.60, &|r| r.contrast = 0.40);
    let cp_scurve = corner_ev(VignetteStyle::ColorPriority, -0.60, &|r| {
        r.curve = ToneCurve {
            points: vec![[0., 0.], [0.25, 0.12], [0.75, 0.88], [1., 1.]],
            ..Default::default()
        };
    });
    assert!(
        (cp_cl - cp_neut).abs() < 0.02,
        "Color Priority must be invariant to Clarity: neut={cp_neut:.3}, cl={cp_cl:.3}"
    );
    assert!(
        (cp_wb - cp_neut).abs() < 0.02,
        "Color Priority must be invariant to Whites/Blacks: neut={cp_neut:.3}, wb={cp_wb:.3}"
    );
    assert!(
        cp_con / cp_neut > 1.15,
        "Color Priority must be amplified by Contrast: neut={cp_neut:.3}, con={cp_con:.3}"
    );
    assert!(
        cp_scurve / cp_neut > 1.25,
        "Color Priority must be amplified by Point S-curve: neut={cp_neut:.3}, scurve={cp_scurve:.3}"
    );

    // Color Priority lightening (+60) is also amplified by Point S-curve (runs before curves).
    let cp_pos_neut = corner_ev(VignetteStyle::ColorPriority, 0.60, &|_| {});
    let cp_pos_scurve = corner_ev(VignetteStyle::ColorPriority, 0.60, &|r| {
        r.curve = ToneCurve {
            points: vec![[0., 0.], [0.25, 0.12], [0.75, 0.88], [1., 1.]],
            ..Default::default()
        };
    });
    assert!(
        cp_pos_scurve / cp_pos_neut > 1.15,
        "Color Priority lightening must pass through Point S-curve: neut={cp_pos_neut:.3}, scurve={cp_pos_scurve:.3}"
    );

    // Paint Overlay darkening (-34): invariant under Clarity, Whites/Blacks, Contrast and S-curve.
    let po_neut = corner_ev(VignetteStyle::PaintOverlay, -0.34, &|_| {});
    let po_full = corner_ev(VignetteStyle::PaintOverlay, -0.34, &|r| {
        r.effects.clarity = 0.37;
        r.whites = 0.26;
        r.blacks = -0.18;
        r.contrast = 0.40;
        r.curve = ToneCurve {
            points: vec![[0., 0.], [0.25, 0.12], [0.75, 0.88], [1., 1.]],
            ..Default::default()
        };
    });
    assert!(
        (po_full - po_neut).abs() < 0.02,
        "Paint Overlay must stay invariant under full tone stack: neut={po_neut:.3}, full={po_full:.3}"
    );
}

/// Issue #1732 secondary finding (Edit D: Amount=-16, Midpoint=22, Feather=76, Roundness=45):
/// exact radial gain profile matches Camera Raw 19.0.1 on linear-profile flat gray.
#[test]
fn vignette_edit_d_radial_shape_matches_camera_raw() {
    use crate::model::effects::VignetteStyle;
    let flat = vignette_test_image(256, 192, |_, _| [0.18; 3]);
    let mut r = linear_vignette_recipe(&flat);
    r.effects.vignette = -0.16;
    r.effects.vignette_midpoint = 0.22;
    r.effects.vignette_feather = 0.76;
    r.effects.vignette_roundness = 0.45;
    r.effects.vignette_style = VignetteStyle::HighlightPriority;
    let out = render(&flat, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let gain_at = |nx: f32, ny: f32| -> f32 {
        let x = (((nx * 0.5 + 0.5) * out.width as f32) as u32).min(out.width - 1);
        let y = (((ny * 0.5 + 0.5) * out.height as f32) as u32).min(out.height - 1);
        let p = out.pixels[(y * out.width + x) as usize];
        srgb_decode(p[1]) / 0.18
    };
    // Camera Raw 19.0.1 measured linear gains on flat_lin = 0.18 (512×384, corner = 0.6225):
    let expected = [
        ("centre", 0.0, 0.0, 1.000),
        ("r=0.3", 0.3, 0.0, 0.983),
        ("r=0.5", 0.5, 0.0, 0.936),
        ("edge_x", 0.99, 0.0, 0.751),
        ("r=0.875", 0.875, 0.875, 0.683),
        ("corner", 0.995, 0.995, 0.622),
    ];
    for (name, nx, ny, exp_g) in expected {
        let got = gain_at(nx, ny);
        assert!(
            (got - exp_g).abs() < 0.015,
            "Edit D {name} ({nx},{ny}): got gain {got:.4}, expected {exp_g:.4}"
        );
    }
}

/// Highlights protection (`PostCropVignetteHighlightContrast`) keys on `max(R, G, B)` as
/// a uniform scalar gain normalized by `2^(exposure + camera_exposure)` (HP) or `1.0` (CP).
#[test]
fn vignette_highlights_protection_uses_max_rgb_and_white_ceiling() {
    use crate::model::effects::VignetteStyle;
    // Bright saturated pixel whose linear ProPhoto peak is ~0.90; render to ProPhoto so
    // sRGB gamut clipping does not hide the red channel's ratio.
    let col = vignette_test_image(64, 48, |_, _| [0.90, 0.30, 0.05]);
    let mut r0 = linear_vignette_recipe(&col);
    let render_pro = |r: &Recipe| {
        render_export(
            &col,
            &r.checked().unwrap(),
            None,
            0,
            crate::color::OutputSpace::ProPhoto,
            Cancel::NEVER,
        )
        .unwrap()
    };
    let out0 = render_pro(&r0);
    let base_rgb = out0.pixels()[0].map(|v| crate::color::OutputSpace::ProPhoto.decode(v));
    for style in [
        VignetteStyle::HighlightPriority,
        VignetteStyle::ColorPriority,
    ] {
        r0.effects.vignette = -0.60;
        r0.effects.vignette_style = style;
        r0.effects.vignette_highlights = 1.0;
        let out = render_pro(&r0);
        let got_rgb = out.pixels()[0].map(|v| crate::color::OutputSpace::ProPhoto.decode(v));
        let r_ratio = got_rgb[0] / base_rgb[0];
        let g_ratio = got_rgb[1] / base_rgb[1];
        // Camera Raw 19.0.1 measured: uniform scalar gain ~0.894 on all channels (not ~0.44 from Y).
        assert!(
            (r_ratio - 0.894).abs() < 0.02 && (g_ratio - r_ratio).abs() < 0.01,
            "{style:?}: expected uniform max-RGB protection ~0.894, got R={r_ratio:.4}, G={g_ratio:.4}"
        );
    }
}

/// Cropped & straightened output framing, 100% region parity (with sharpening halo),
/// Fit pyramid parity, and range-mask invariance under pipeline vignette.
#[test]
fn vignette_pipeline_crop_region_fit_and_range_mask_invariance() {
    use crate::model::effects::VignetteStyle;
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    let im = vignette_test_image(160, 120, |x, y| {
        let fx = x as f32 / 160.;
        let fy = y as f32 / 120.;
        let stripe = if ((x / 9) + (y / 7)) % 2 == 0 {
            0.04
        } else {
            0.0
        };
        [
            0.12 + 0.25 * fx + stripe,
            0.14 + 0.20 * fy + stripe,
            0.10 + 0.22 * (1. - fx),
        ]
    });
    let mut r = Recipe {
        profile: Some(std::sync::Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata).unwrap(),
        )),
        crop: [0.15, 0.10, 0.85, 0.90],
        straighten: 10.0,
        sharpening: 0.5,
        ..Default::default()
    };
    r.effects.clarity = 0.37;
    r.effects.vignette = -0.34;
    r.effects.vignette_style = VignetteStyle::HighlightPriority;

    // 1. 100% region render must match the corresponding slice of the full render.
    let valid = r.checked().unwrap();
    let full = render(&im, &valid, 0, Cancel::NEVER).unwrap();
    let region = [12, 10, 48, 36];
    let sub = render_region(&im, &valid, region).unwrap();
    let mut max_diff = 0f32;
    for y in 0..region[3] {
        for x in 0..region[2] {
            let a = sub.pixels[(y * region[2] + x) as usize];
            let b = full.pixels[((region[1] + y) * full.width + (region[0] + x)) as usize];
            for c in 0..3 {
                max_diff = max_diff.max((a[c] - b[c]).abs());
            }
        }
    }
    assert!(
        max_diff < 1e-5,
        "100% region must match full render under HP vignette + Clarity + sharpening: {max_diff}"
    );

    // 2. Fit pyramid render via PreviewRenderer matches full render resized closely.
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let fit = crate::develop::PreviewRenderer::default()
        .render(&im, &r, 64, None, Cancel::new(&cancel))
        .unwrap();
    let full_resized = crate::develop::quality::resize(full, 64);
    assert_eq!(
        (fit.width, fit.height),
        (full_resized.width, full_resized.height)
    );
    let mean_diff = fit
        .pixels
        .iter()
        .zip(&full_resized.pixels)
        .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
        .sum::<f32>()
        / (fit.pixels.len() * 3) as f32;
    assert!(
        mean_diff < 0.02,
        "Fit pyramid render must match full render resized: mean_diff={mean_diff}"
    );

    // 3. Range mask weights stay invariant to changing Highlight/Color Priority vignette.
    let mut masked = linear_vignette_recipe(&im);
    masked.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.25,
            high: 0.75,
            falloff: [0.1, 0.1],
        })],
        adjust: LocalAdjust {
            exposure: 0.5,
            ..Default::default()
        },
        ..Default::default()
    });
    let g = Geometry::new(&im, &masked, 0);
    let reg = [0, 0, g.width, g.height];
    let empty = crate::develop::filters::ResolvedFilters::none();
    let toned = Toned {
        image: std::sync::Arc::new(im),
        ca_applied: false,
        scale: 1.,
        untextured: None,
        measured: None,
        unretouched: None,
        signed_measured: None,
        measures: None,
        measure_crop: None,
    };
    let samples = std::sync::Arc::new(
        sample_region(toned.source(), &masked, &g, reg, 0., Cancel::NEVER).unwrap(),
    );
    let w0 = mask_weights(
        &toned,
        &masked,
        &empty,
        &g,
        reg,
        0.,
        Some(&samples),
        None,
        Cancel::NEVER,
    )
    .unwrap()
    .unwrap();
    for style in [
        VignetteStyle::HighlightPriority,
        VignetteStyle::ColorPriority,
    ] {
        let mut mv = masked.clone();
        mv.effects.vignette = -0.80;
        mv.effects.vignette_style = style;
        let w1 = mask_weights(
            &toned,
            &mv,
            &empty,
            &g,
            reg,
            0.,
            Some(&samples),
            None,
            Cancel::NEVER,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            w0.data, w1.data,
            "range mask weights must stay invariant to {style:?} vignette"
        );
    }
}

/// Regression tests for review edge cases:
/// 1. Dark unvignetted centre stays invariant under `Dehaze != 0` + `Shadows +100` + HP.
/// 2. `Stage::AutoBasis` fast and slow paths agree with active Color Priority vignette.
/// 3. Converted negative prints pin Highlight Priority white ceiling to paper white `1.0`.
#[test]
fn vignette_edge_cases_dehaze_center_auto_basis_and_negative_print() {
    use crate::model::effects::VignetteStyle;

    // 1. Dark-shadow unvignetted centre invariance under Dehaze ±50 + Shadows +100 + HP.
    let dark = vignette_test_image(64, 48, |x, y| {
        // Dark centre (0.001) surrounded by brighter mid-tones so Dehaze airlight is non-trivial.
        if (x as i32 - 32).abs() <= 6 && (y as i32 - 24).abs() <= 6 {
            [0.001; 3]
        } else {
            [0.18; 3]
        }
    });
    let mut base_r = linear_vignette_recipe(&dark);
    base_r.shadows = 1.0;
    for dehaze in [0.5, -0.5] {
        base_r.effects.dehaze = dehaze;
        let out0 = render(&dark, &base_r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let c = (out0.height / 2 * out0.width + out0.width / 2) as usize;
        for amount in [-0.01, -0.50, 0.50] {
            let mut rv = base_r.clone();
            rv.effects.vignette = amount;
            rv.effects.vignette_style = VignetteStyle::HighlightPriority;
            let out1 = render(&dark, &rv.checked().unwrap(), 0, Cancel::NEVER).unwrap();
            let diff = (0..3)
                .map(|ch| (out1.pixels[c][ch] - out0.pixels[c][ch]).abs())
                .fold(0f32, f32::max);
            assert!(
                diff < 1e-4,
                "centre drifted under Dehaze={dehaze}, Shadows=+100, HP={amount}: diff={diff} ({:?} vs {:?})",
                out0.pixels[c],
                out1.pixels[c]
            );
        }
    }

    // 2. Stage::AutoBasis agrees between fast path (no masks) and slow path (empty mask)
    // and ignores Color Priority vignette in both.
    let im = vignette_test_image(48, 36, |x, y| {
        [
            0.08 + 0.25 * (x as f32 / 48.),
            0.10 + 0.20 * (y as f32 / 36.),
            0.09,
        ]
    });
    let r_plain = Recipe {
        profile: Some(std::sync::Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata).unwrap(),
        )),
        ..Default::default()
    };
    let mut r_cp = r_plain.clone();
    r_cp.effects.vignette = -0.7;
    r_cp.effects.vignette_style = VignetteStyle::ColorPriority;
    let plain = crate::develop::quality::render_stage(
        &im,
        &r_plain,
        crate::develop::quality::Stage::AutoBasis,
        Cancel::NEVER,
    )
    .unwrap();
    let fast = crate::develop::quality::render_stage(
        &im,
        &r_cp,
        crate::develop::quality::Stage::AutoBasis,
        Cancel::NEVER,
    )
    .unwrap();
    // Adding a zero-adjustment mask forces `render_stage_sized` off the fast path onto
    // `stage_samples` without changing any pixel's adjustments.
    let mut r_slow = r_cp;
    r_slow.masks.push(crate::model::masks::MaskGroup {
        components: vec![crate::model::masks::MaskComponent::new(
            crate::model::masks::MaskShape::Linear {
                from: [0., 0.],
                to: [1., 1.],
            },
        )],
        ..Default::default()
    });
    let slow = crate::develop::quality::render_stage(
        &im,
        &r_slow,
        crate::develop::quality::Stage::AutoBasis,
        Cancel::NEVER,
    )
    .unwrap();
    assert_eq!(
        fast.pixels, plain.pixels,
        "Stage::AutoBasis fast path must ignore Color Priority vignette"
    );
    assert_eq!(
        slow.pixels, plain.pixels,
        "Stage::AutoBasis slow path must agree with fast path under Color Priority vignette"
    );

    // 3. Converted negative print pins HP white ceiling to 1.0 even when sensor_white is huge.
    let mut r_print = Recipe::default();
    r_print.effects.vignette = 0.20;
    r_print.effects.vignette_style = VignetteStyle::HighlightPriority;
    assert_eq!(CurveSet::vignette_white_for(&r_print, 12.0, true), 1.0);
    r_print.effects.vignette = -0.50;
    assert_eq!(CurveSet::vignette_white_for(&r_print, 12.0, true), 1.0);

    // 4. Positive Dehaze dark-floor boundary under strong HP darkening: a corner pixel
    // right at Dehaze's dark-floor top (y ≈ 0.003) keeps its full pre-vignette haze
    // removal instead of being pushed below DARK_FLOOR_LO (0.0005) by `g_hp`.
    let hazy_shadow = vignette_test_image(64, 48, |x, y| {
        if x < 8 && y < 8 {
            // Hazy dark corner: linear luminance ~0.003 with slight color cast so Dehaze
            // removes airlight cleanly when dark_weight(y) == 1.
            [0.0035, 0.0030, 0.0032]
        } else {
            // Bright hazy interior sets a non-trivial airlight (~0.5).
            [0.50, 0.50, 0.50]
        }
    });
    let mut r_dehaze = linear_vignette_recipe(&hazy_shadow);
    r_dehaze.effects.dehaze = 0.80;
    let out_dehaze = crate::develop::quality::render_stage(
        &hazy_shadow,
        &r_dehaze,
        crate::develop::quality::Stage::SceneOutput,
        Cancel::NEVER,
    )
    .unwrap();
    let mut r_dehaze_hp = r_dehaze;
    r_dehaze_hp.effects.vignette = -1.0;
    r_dehaze_hp.effects.vignette_style = VignetteStyle::HighlightPriority;
    let out_dehaze_hp = crate::develop::quality::render_stage(
        &hazy_shadow,
        &r_dehaze_hp,
        crate::develop::quality::Stage::SceneOutput,
        Cancel::NEVER,
    )
    .unwrap();
    let mut r_plain_hp = linear_vignette_recipe(&hazy_shadow);
    r_plain_hp.effects.vignette = -1.0;
    r_plain_hp.effects.vignette_style = VignetteStyle::HighlightPriority;
    let out_plain_hp = crate::develop::quality::render_stage(
        &hazy_shadow,
        &r_plain_hp,
        crate::develop::quality::Stage::SceneOutput,
        Cancel::NEVER,
    )
    .unwrap();
    // At corner (0, 0) with no local tone or global whites/blacks, SceneOutput under
    // Dehaze + HP must equal `SceneOutput(Dehaze) * g_hp` (and differ noticeably from
    // HP without Dehaze, proving Dehaze was not suppressed by HP darkening).
    let v = crate::develop::effects::PostCropVignette::new(&r_dehaze_hp.effects, [64, 48]).unwrap();
    let nx = (0.5 / 64. - 0.5) * 2.;
    let ny = (0.5 / 48. - 0.5) * 2.;
    let (q, mask) = v.radial(nx, ny);
    let g_hp = v.darkening_gain(q, mask);
    let expected = out_dehaze.pixels[0].map(|c| c * g_hp);
    let actual = out_dehaze_hp.pixels[0];
    let plain = out_plain_hp.pixels[0];
    assert!(
        (plain[1] - expected[1]).abs() > 1e-5,
        "test setup must have active Dehaze at corner: plain={plain:?}, expected={expected:?}"
    );
    for ch in 0..3 {
        assert!(
            (actual[ch] - expected[ch]).abs() < 1e-6,
            "channel {ch}: Dehaze dark-floor drifted under HP darkening: actual={actual:?}, expected={expected:?}, plain_hp={plain:?}"
        );
    }
}

#[test]
fn local_mask_curves_render_order_amount_refine_bw_blend_and_overlap() {
    use crate::color::curve::ToneCurve;
    use crate::model::masks::{LocalCurves, MaskComponent, MaskGroup, MaskShape};

    let im = vignette_test_image(32, 16, |x, y| {
        let u = (x as f32 + 0.5) / 32.;
        let v = (y as f32 + 0.5) / 16.;
        [
            0.05 + 0.45 * u,
            0.04 + 0.30 * v,
            0.03 + 0.25 * (1. - u * 0.5),
        ]
    });
    let base = Recipe {
        profile: Some(std::sync::Arc::new(
            crate::camera_profiles::open::color(&im.metadata)
                .unwrap_or_else(|| crate::camera_profiles::CameraProfile::embedded(&im.metadata)),
        )),
        sharpening: 0.,
        ..Default::default()
    };
    let full_mask = |curves: LocalCurves, amount: f32| MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [-1., 0.5],
            to: [-0.5, 0.5],
        })],
        invert: true, // outside gradient (every pixel w = 1)
        amount,
        curves,
        ..Default::default()
    };
    let s_curve = ToneCurve {
        points: vec![[0., 0.], [0.25, 0.15], [0.75, 0.85], [1., 1.]],
        ..Default::default()
    };
    let lift_curve = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.72], [1., 1.]],
        ..Default::default()
    };
    let red_boost = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.75], [1., 1.]],
        ..Default::default()
    };

    // 1. Full-coverage mask with master S-curve matches global point curve at refine 0, 50, 100, and 150 == 100.
    for refine in [0.0f32, 0.5, 1.0] {
        let mut r_global = base.clone();
        r_global.curve = s_curve.clone();
        r_global.curve_saturation = refine;

        let mut r_local = base.clone();
        let lc = LocalCurves {
            master: s_curve.clone(),
            refine_saturation: refine,
            ..Default::default()
        };
        r_local.masks.push(full_mask(lc, 1.0));

        let out_g = render(&im, &r_global.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let out_l = render(&im, &r_local.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let max_diff = out_g
            .pixels
            .iter()
            .zip(&out_l.pixels)
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0f32, f32::max);
        assert!(
            max_diff < 1e-4,
            "full-coverage local master curve drifted from global at refine={refine}: {max_diff}"
        );
    }
    // Refine Saturation 150 renders identically to 100.
    let mut r100 = base.clone();
    let lc100 = LocalCurves {
        master: s_curve,
        refine_saturation: 1.0,
        ..Default::default()
    };
    r100.masks.push(full_mask(lc100, 1.0));
    let mut r150 = r100.clone();
    r150.masks[0].curves.refine_saturation = 1.5;
    let o100 = render(&im, &r100.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let o150 = render(&im, &r150.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert_eq!(o100.pixels, o150.pixels);

    // 2. B&W + local RedCurve tints grayscale output (proving local curves run after B&W).
    let mut r_bw = base.clone();
    r_bw.effects.monochrome = true;
    let lc_red = LocalCurves {
        channels: [red_boost, ToneCurve::default(), ToneCurve::default()],
        ..Default::default()
    };
    r_bw.masks.push(full_mask(lc_red, 1.0));
    let out_bw = render(&im, &r_bw.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    assert!(
        out_bw.pixels.iter().any(|p| p[0] > p[1] + 0.05),
        "local RedCurve must tint B&W grayscale output"
    );

    // 3. Uncurved pixels (w = 0) stay bit-identical to unmasked render (no matrix round-trip drift).
    let mut r_half = base.clone();
    let lc_half = LocalCurves {
        master: lift_curve.clone(),
        ..Default::default()
    };
    r_half.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.0, 0.5],
            to: [0.4, 0.5],
        })],
        curves: lc_half,
        ..Default::default()
    });
    let out_plain = render(&im, &base.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let out_half = render(&im, &r_half.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    // Right half (x >= 20 -> u > 0.6) has w = 0.
    for y in 0..16 {
        for x in 20..32 {
            let i = y * 32 + x;
            assert_eq!(
                out_half.pixels[i], out_plain.pixels[i],
                "uncurved pixel ({x},{y}) must stay bit-identical"
            );
        }
    }

    // 4. Amount scaling 0.5 < 1.0 < 1.5 < 2.0 monotonically increases lift.
    let mid_luma = |amount: f32| {
        let mut r = base.clone();
        let lc = LocalCurves {
            master: lift_curve.clone(),
            ..Default::default()
        };
        r.masks.push(full_mask(lc, amount));
        let out = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        out.pixels[8 * 32 + 16][1]
    };
    let (y0, y05, y1, y15, y2) = (
        mid_luma(0.0),
        mid_luma(0.5),
        mid_luma(1.0),
        mid_luma(1.5),
        mid_luma(2.0),
    );
    assert!(
        y0 < y05 && y05 < y1 && y1 < y15 && y15 < y2,
        "Amount scaling must increase lift monotonically: {y0} {y05} {y1} {y15} {y2}"
    );

    // 5. Overlapping masks compose sequentially in mask-list order (order matters for non-commuting curves).
    let lc_a = LocalCurves {
        master: ToneCurve {
            points: vec![[0., 0.], [0.5, 0.8], [1., 1.]],
            ..Default::default()
        },
        ..Default::default()
    };
    let lc_b = LocalCurves {
        channels: [
            ToneCurve {
                points: vec![[0., 0.], [0.5, 0.25], [1., 1.]],
                ..Default::default()
            },
            ToneCurve::default(),
            ToneCurve::default(),
        ],
        ..Default::default()
    };
    let mut r_ab = base.clone();
    r_ab.masks.push(full_mask(lc_a.clone(), 1.0));
    r_ab.masks.push(full_mask(lc_b.clone(), 1.0));
    let mut r_ba = base.clone();
    r_ba.masks.push(full_mask(lc_b, 1.0));
    r_ba.masks.push(full_mask(lc_a, 1.0));
    let o_ab = render(&im, &r_ab.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let o_ba = render(&im, &r_ba.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let diff = o_ab
        .pixels
        .iter()
        .zip(&o_ba.pixels)
        .map(|(a, b)| (a[0] - b[0]).abs())
        .fold(0f32, f32::max);
    assert!(
        diff > 0.02,
        "overlapping mask curves must compose in order: {diff}"
    );

    // 6. Camera Raw 19.0.1 parity: inside a single mask, Point Curve runs before
    // Color Grading (`M1(curve+grade) == M1(curve) -> M2(grade)`), distinct from
    // `M1(grade) -> M2(curve)`, in both color and B&W.
    let grading = crate::model::color_grading::ColorGrading {
        shadows: [210. / 360., 0.8, -0.4],
        highlights: [40. / 360., 0.8, 0.4],
        ..Default::default()
    };
    let curve_both = LocalCurves {
        master: ToneCurve {
            points: vec![
                [0., 0.],
                [64. / 255., 25. / 255.],
                [192. / 255., 235. / 255.],
                [1., 1.],
            ],
            ..Default::default()
        },
        channels: [
            ToneCurve {
                points: vec![[0., 0.], [128. / 255., 190. / 255.], [1., 1.]],
                ..Default::default()
            },
            ToneCurve::default(),
            ToneCurve::default(),
        ],
        ..Default::default()
    };
    for monochrome in [false, true] {
        let mut r_single = base.clone();
        r_single.effects.monochrome = monochrome;
        let mut m_single = full_mask(curve_both.clone(), 1.0);
        m_single.adjust.grading = grading;
        r_single.masks.push(m_single);

        let mut r_cg = base.clone();
        r_cg.effects.monochrome = monochrome;
        r_cg.masks.push(full_mask(curve_both.clone(), 1.0));
        let mut m_g = full_mask(LocalCurves::default(), 1.0);
        m_g.adjust.grading = grading;
        r_cg.masks.push(m_g.clone());

        let mut r_gc = base.clone();
        r_gc.effects.monochrome = monochrome;
        r_gc.masks.push(m_g);
        r_gc.masks.push(full_mask(curve_both.clone(), 1.0));

        let o_single = render(&im, &r_single.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let o_cg = render(&im, &r_cg.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let o_gc = render(&im, &r_gc.checked().unwrap(), 0, Cancel::NEVER).unwrap();

        let single_vs_cg = o_single
            .pixels
            .iter()
            .zip(&o_cg.pixels)
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0f32, f32::max);
        let cg_vs_gc = o_cg
            .pixels
            .iter()
            .zip(&o_gc.pixels)
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0f32, f32::max);
        assert!(
            single_vs_cg < 1e-6,
            "monochrome={monochrome}: single mask (curve+grade) must match M1(curve)->M2(grade) (max={single_vs_cg})"
        );
        assert!(
            cg_vs_gc > 0.02,
            "monochrome={monochrome}: M1(curve)->M2(grade) must differ from M1(grade)->M2(curve) (max={cg_vs_gc})"
        );
    }
}

#[test]
fn neg_clarity_preserves_flat_field_under_sh_dehaze_saturated_and_feathered_mask() {
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    let (w, h) = (96u32, 64u32);
    let m = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let make_flat = |px: [f32; 3]| CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: vec![px; (w * h) as usize].into(),
        metadata: m.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let base = Recipe {
        profile: Some(Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&m).unwrap(),
        )),
        ..Default::default()
    };
    let max_diff = |a: &[[f32; 3]], b: &[[f32; 3]]| -> f32 {
        a.iter()
            .zip(b)
            .flat_map(|(x, y)| {
                (0..3).map(move |c| {
                    let d = (x[c] - y[c]).abs();
                    if d.is_nan() { f32::INFINITY } else { d }
                })
            })
            .fold(0f32, f32::max)
    };

    // 1. Flat mid-gray under Shadows +100, Highlights -100, and Dehaze +80:
    // negative Clarity must be exact identity (no flat-field cancellation).
    let flat_gray = make_flat([0.12; 3]);
    for (name, setup) in [
        (
            "shadows+100",
            (|r: &mut Recipe| r.shadows = 1.0) as fn(&mut Recipe),
        ),
        ("highlights-100", |r: &mut Recipe| r.highlights = -1.0),
        ("dehaze+80", |r: &mut Recipe| r.effects.dehaze = 0.8),
    ] {
        let mut r0 = base.clone();
        setup(&mut r0);
        let mut r1 = r0.clone();
        r1.effects.clarity = -1.0;
        let o0 = render(&flat_gray, &r0.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let o1 = render(&flat_gray, &r1.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let d = max_diff(&o0.pixels, &o1.pixels);
        assert!(
            d < 1e-4,
            "{name} + Clarity -100 shifted flat field: max_diff={d}"
        );
    }

    // 2. Flat saturated highlight in SDR: no spurious lift from RGBTone Jensen gap.
    let flat_red = make_flat([0.9, 0.08, 0.05]);
    let mut r_sat = base.clone();
    r_sat.effects.clarity = -1.0;
    let o0 = render(&flat_red, &base.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let o1 = render(&flat_red, &r_sat.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let d_sat = max_diff(&o0.pixels, &o1.pixels);
    assert!(
        d_sat < 1e-4,
        "saturated flat patch shifted under Clarity -100: max_diff={d_sat}"
    );

    // 3. Feathered mask with Exposure +2, Shadows +0.6, and Clarity -100 on a flat frame:
    // negative Clarity must not jump at mask weight 0 -> 1/255 or shift the flat gradient.
    let mut r_mask_base = base;
    r_mask_base.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.25, 0.5],
            to: [0.75, 0.5],
        })],
        adjust: LocalAdjust {
            exposure: 2.0,
            shadows: 0.6,
            ..Default::default()
        },
        ..Default::default()
    });
    let mut r_mask_cl = r_mask_base.clone();
    r_mask_cl.masks[0].adjust.clarity = -1.0;
    let o_base = render(
        &flat_gray,
        &r_mask_base.checked().unwrap(),
        0,
        Cancel::NEVER,
    )
    .unwrap();
    let o_cl = render(&flat_gray, &r_mask_cl.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let d_mask = max_diff(&o_base.pixels, &o_cl.pixels);
    assert!(
        d_mask < 1e-4,
        "feathered mask Exposure+Shadows+Clarity -100 shifted flat field: max_diff={d_mask}"
    );
}

#[test]
fn neg_clarity_hp_vignette_does_not_double_dampen_and_attenuates_masked_clarity() {
    use crate::model::effects::VignetteStyle;
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    let (w, h) = (96u32, 64u32);
    let m = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let flat = CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: vec![[0.18; 3]; (w * h) as usize].into(),
        metadata: m.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut base = Recipe {
        profile: Some(Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&m).unwrap(),
        )),
        ..Default::default()
    };
    base.effects.vignette = -0.6;
    base.effects.vignette_style = VignetteStyle::HighlightPriority;

    // Corner pixel (0, 0) where HP vignette darkens strongly.
    let corner_luma = |r: &Recipe| -> f32 {
        let out = render(&flat, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let p = out.pixels[0];
        0.25 * p[0] + 0.5 * p[1] + 0.25 * p[2]
    };
    let no_cl = corner_luma(&base);
    let mut global_cl = base.clone();
    global_cl.effects.clarity = -1.0;
    let glob = corner_luma(&global_cl);

    let mut mask_cl = base;
    mask_cl.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0., 2.],
            to: [0., 3.],
        })],
        adjust: LocalAdjust {
            clarity: -1.0,
            ..Default::default()
        },
        ..Default::default()
    });
    let masked = corner_luma(&mask_cl);

    // Global Clarity -100 dampens HP corner darkening, and masked Clarity -100 dampens
    // strictly less (0.75x attenuation) without double-dampening from post_neg_clarity.
    assert!(glob > no_cl + 0.02, "no_cl={no_cl} glob={glob}");
    assert!(
        masked > no_cl + 0.01 && masked < glob - 0.005,
        "expected masked HP dampening between no_cl and glob: no_cl={no_cl} masked={masked} glob={glob}"
    );
}

#[test]
fn neg_clarity_negative_conversion_with_lens_vignetting_preserves_flat_film() {
    use crate::model::negative::{FilmType, NegativeConversion};
    use crate::optics::{LensCorrection, Radial};
    let (w, h) = (96u32, 64u32);
    // Synthetic film scan with radial falloff in raw scan values, paired with a lens
    // vignetting correction that flattens the scan to a uniform midtone positive.
    let vig = Radial {
        knots: vec![0.0, 0.5, 1.0],
        values: vec![1.0, 1.25, 1.8],
    };
    let half = (w as f32).hypot(h as f32) * 0.5;
    let (cx, cy) = (0.5 * w as f32, 0.5 * h as f32);
    let pixels: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let x = (i % w) as f32 + 0.5;
            let y = (i / w) as f32 + 0.5;
            let r = (x - cx).hypot(y - cy) / half;
            let g = vig.eval(r);
            [0.25 / g; 3]
        })
        .collect();
    let m = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        lens: Some(LensCorrection {
            vignetting: Some(vig),
            vignetting_measured: false,
            default_on: true,
            centre: [0.5, 0.5],
            ..Default::default()
        }),
        ..Default::default()
    };
    let im = CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: m.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut r0 = Recipe {
        profile: Some(Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&m).unwrap(),
        )),
        negative: Some(NegativeConversion {
            film: FilmType::Colour,
            base: [0.9; 3],
            dmin: [0.1; 3],
            dmax: [1.1; 3],
            decode: crate::model::negative::ScanDecode::Current,
        }),
        ..Default::default()
    };
    // Turn off default lens correction vs keep it on: both have non-unit vignetting
    // relative to the copy (`vignetting_measured = false`).
    r0.lens_vignetting = 1.0;
    let mut r1 = r0.clone();
    r1.effects.clarity = -1.0;
    let o0 = render(&im, &r0.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let o1 = render(&im, &r1.checked().unwrap(), 0, Cancel::NEVER).unwrap();
    let corner_diff = (0..3)
        .map(|c| {
            let d = (o0.pixels[0][c] - o1.pixels[0][c]).abs();
            if d.is_nan() { f32::INFINITY } else { d }
        })
        .fold(0f32, f32::max);
    let max_diff = o0
        .pixels
        .iter()
        .zip(&o1.pixels)
        .flat_map(|(a, b)| {
            (0..3).map(move |c| {
                let d = (a[c] - b[c]).abs();
                if d.is_nan() { f32::INFINITY } else { d }
            })
        })
        .fold(0f32, f32::max);
    assert!(
        max_diff < 5e-3,
        "flat converted negative with lens vignetting + Clarity -100 produced corner halo: corner={corner_diff} max={max_diff}"
    );
}

#[test]
fn neg_clarity_three_plane_gain_map_removed_preserves_flat_red_field() {
    use crate::optics::{GainGrid, LensCorrection};
    let (w, h) = (96u32, 64u32);
    // Constant chromatic three-plane GainMap [2, 1, 1] baked into `measurement_source`
    // (default_on: false so the copy applies it, while lens_vignetting = 0 or
    // lens_builtin = false removes it in the render).
    let m = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        lens: Some(LensCorrection {
            source: "DNG opcodes".into(),
            default_on: false,
            gain_map: Some(GainGrid {
                points: [1, 1],
                origin: [0., 0.],
                spacing: [1., 1.],
                planes: 3,
                gains: vec![2., 1., 1.],
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let im = CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: vec![[0.2, 0.02, 0.02]; (w * h) as usize].into(),
        metadata: m.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut r0 = Recipe {
        profile: Some(Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&m).unwrap(),
        )),
        lens_profile: true,
        lens_builtin: false,
        ..Default::default()
    };
    // Test disabling built-in correction as well as scaling lens_vignetting to 0.0 and 0.5.
    for (builtin, vig) in [(false, 1.0), (true, 0.0), (true, 0.5)] {
        r0.lens_builtin = builtin;
        r0.lens_vignetting = vig;
        if builtin {
            assert_eq!(GainField::new(&im, &r0).unwrap().amount, vig);
        } else {
            assert!(GainField::new(&im, &r0).is_none());
        }
        let mut r1 = r0.clone();
        r1.effects.clarity = -1.0;
        let o0 = render(&im, &r0.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let o1 = render(&im, &r1.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let max_diff = o0
            .pixels
            .iter()
            .zip(&o1.pixels)
            .flat_map(|(a, b)| {
                (0..3).map(move |c| {
                    let d = (a[c] - b[c]).abs();
                    if d.is_nan() { f32::INFINITY } else { d }
                })
            })
            .fold(0f32, f32::max);
        assert!(
            max_diff < 1e-4,
            "builtin={builtin} vig={vig}: three-plane GainMap + Clarity -100 shifted flat red field: max_diff={max_diff}"
        );
    }
}

#[test]
fn neg_clarity_radial_vignetting_at_clip_preserves_flat_field() {
    use crate::camera_data::Source;
    use crate::optics::{LensCorrection, Radial};
    let (w, h) = (96u32, 64u32);
    // Rendered photo with Temp -25 / Tint +100 so `camera_stage` has a finite pre-matrix
    // `camera.clip` (`wb.clip`), paired with a uniform 2x radial lens vignetting table and
    // a flat pixel straddling `clip` (unclipped at 1x, clipped at 2x):
    // - case 1 (`vignetting_measured = false`, `lens_builtin = true`): copy stays unclipped
    //   while the render clips inside `scene_color`;
    // - case 2 (`vignetting_measured = true`, `lens_builtin = false`): copy clips inside
    //   `scene_color` while the render stays unclipped.
    // Scaling cached post-`scene_color` luminance by a scalar ratio would disagree with
    // per-pixel `clarity_l255`; re-weighting in camera space preserves exact flat-field identity.
    for (vignetting_measured, default_on, lens_builtin) in
        [(false, true, true), (true, false, false)]
    {
        let m = Metadata {
            source: Source::Rendered,
            width: w,
            height: h,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            lens: Some(LensCorrection {
                vignetting: Some(Radial {
                    knots: vec![0.0, 1.0],
                    values: vec![2.0, 2.0],
                }),
                vignetting_measured,
                default_on,
                centre: [0.5, 0.5],
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut r0 = Recipe::for_rendered(&m);
        r0.incremental_temperature = -25.;
        r0.incremental_tint = 100.;
        r0.update_wb(&m);
        r0.lens_builtin = lens_builtin;
        let clip = super::color::camera_stage(&m, &r0).clip;
        let clip_min = clip.into_iter().fold(f32::INFINITY, f32::min);
        assert!(
            clip_min.is_finite() && clip_min > 0.05 && clip_min < 10.0,
            "expected finite pre-matrix clip: {clip:?}"
        );
        let px = 0.7 * clip_min;
        assert!(px < clip_min && 2.0 * px > clip_min);
        let im = CameraImage {
            recovered: Default::default(),
            width: w,
            height: h,
            pixels: vec![[px; 3]; (w * h) as usize].into(),
            metadata: m.clone(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let mut r1 = r0.clone();
        r1.effects.clarity = -1.0;
        let o0 = render(&im, &r0.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let o1 = render(&im, &r1.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let max_diff = o0
            .pixels
            .iter()
            .zip(&o1.pixels)
            .flat_map(|(a, b)| {
                (0..3).map(move |c| {
                    let d = (a[c] - b[c]).abs();
                    if d.is_nan() { f32::INFINITY } else { d }
                })
            })
            .fold(0f32, f32::max);
        assert!(
            max_diff < 1e-4,
            "measured={vignetting_measured} builtin={lens_builtin}: radial vignetting at clip + Clarity -100 shifted flat field: max_diff={max_diff}"
        );
    }
}

#[test]
fn hdr_whites_quantiles_applies_builtin_vignetting_excludes_flat_cells_and_preserves_p01() {
    use rawmakase_model::optics::{LensCorrection, Radial};

    // 256x256 measurement frame (> 128 px edge so 3x3 median and 2x2 cell reduction run).
    // Most cells have a subtle textured ramp around 0.25; a 24x24 flat highlight sits at
    // 0.90 (excluded as flat from p99); a 24x24 textured highlight sits in the corner at
    // 0.40 (lifted by built-in vignetting to ~0.80); and 2% of pixels are fine dark dots
    // (0.01) interleaved inside bright cells so 128 px box-averaging would wash them out
    // while pre-reduction `hdr_whites_p01` preserves them.
    let (w, h) = (256usize, 256usize);
    let mut pixels = vec![[0f32; 3]; w * h];
    for y in 0..h {
        for x in 0..w {
            let v = if x < 40 && y < 40 {
                // Smoothly ramped corner highlight (~2.4% of frame; survives 3x3 median and non-flat check).
                0.36 + 0.08 * (x as f32 / 40.)
            } else if (100..148).contains(&x) && (100..148).contains(&y) {
                // Strictly flat interior highlight (~3.5% of frame, excluded from non-flat p99).
                0.90
            } else if (220..236).contains(&y) && x % 2 == 0 {
                // Fine dark texture (dark dots adjacent to midtones, ~3% of pixels).
                0.01
            } else {
                0.20 + 0.05 * (x as f32 / w as f32)
            };
            pixels[y * w + x] = [v; 3];
        }
    }

    let make_image = |lens: Option<LensCorrection>| CameraImage {
        recovered: Default::default(),
        width: w as u32,
        height: h as u32,
        pixels: pixels.clone().into(),
        metadata: Metadata {
            width: w as u32,
            height: h as u32,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            lens,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };

    let measure = |im: &CameraImage, r: &Recipe| {
        let cam = camera_stage(&im.metadata, r);
        crate::develop::pipeline::tone::photo_measures(Source::new(im), r, cam)
    };

    let base_recipe = Recipe::default();
    let plain_im = make_image(None);
    let plain_m = measure(&plain_im, &base_recipe);
    // Flat 0.90 patch (-0.15 EV) is excluded from `hdr_whites_p99`; textured corner sits near 0.40 (-1.32 EV).
    assert!(
        plain_m.hdr_whites_p99 > -1.6 && plain_m.hdr_whites_p99 < -1.0,
        "expected textured corner (~-1.32 EV) and flat 0.90 (-0.15 EV) excluded, got {}",
        plain_m.hdr_whites_p99
    );
    // Fine dark pixels (0.01 = -6.64 EV) survive pre-reduction `hdr_whites_p01` (not averaged to ~-3 EV).
    assert!(
        plain_m.hdr_whites_p01 < -5.0,
        "expected fine dark tail preserved in hdr_whites_p01, got {}",
        plain_m.hdr_whites_p01
    );

    // Built-in vignetting (2x gain at r = 1) with `default_on = true, vignetting_measured = false`
    // lifts the corner highlight in `hdr_whites_p99` while leaving SDR `whites_p99` untouched.
    let vig_lens = LensCorrection {
        source: "test".into(),
        default_on: true,
        vignetting: Radial::new(vec![0.0, 1.0], vec![1.0, 2.0]),
        vignetting_measured: false,
        ..Default::default()
    };
    let vig_im = make_image(Some(vig_lens.clone()));
    let vig_m = measure(&vig_im, &base_recipe);
    assert!(
        vig_m.hdr_whites_p99 > plain_m.hdr_whites_p99 + 0.5,
        "built-in vignetting should lift corner hdr_whites_p99 by > 0.5 EV: plain={} vig={}",
        plain_m.hdr_whites_p99,
        vig_m.hdr_whites_p99
    );
    assert!(
        (vig_m.whites_p99 - plain_m.whites_p99).abs() < 1e-6,
        "SDR whites_p99 must stay unchanged: plain={} vig={}",
        plain_m.whites_p99,
        vig_m.whites_p99
    );

    // Turning off built-in file lens correction, disabling `lens_builtin`, or marking
    // vignetting already measured skips applying it in `hdr_whites_quantiles`.
    let no_lens_recipe = Recipe {
        lens_file_correction: false,
        ..Default::default()
    };
    let off_m = measure(&vig_im, &no_lens_recipe);
    assert!(
        (off_m.hdr_whites_p99 - plain_m.hdr_whites_p99).abs() < 1e-5,
        "disabling file lens correction should match plain: off={} plain={}",
        off_m.hdr_whites_p99,
        plain_m.hdr_whites_p99
    );
    let no_builtin_recipe = Recipe {
        lens_builtin: false,
        ..Default::default()
    };
    let no_builtin_m = measure(&vig_im, &no_builtin_recipe);
    assert!(
        (no_builtin_m.hdr_whites_p99 - plain_m.hdr_whites_p99).abs() < 1e-5,
        "disabling lens_builtin should match plain: no_builtin={} plain={}",
        no_builtin_m.hdr_whites_p99,
        plain_m.hdr_whites_p99
    );
    // Cached `CurveSet::with_photo_measures` must also distinguish `lens_builtin` in `MeasuresKey`.
    let vig_arc = std::sync::Arc::new(vig_im);
    let cache = crate::develop::stage_cache::MeasuresCache::default();
    let cached_source = Source {
        measured: Some(&vig_arc),
        measures: Some(&cache),
        ..Source::new(&vig_arc)
    };
    let cam_on = camera_stage(&vig_arc.metadata, &base_recipe);
    let cached_on = CurveSet::with_photo_measures(cached_source, &base_recipe, cam_on);
    let cam_off = camera_stage(&vig_arc.metadata, &no_builtin_recipe);
    let cached_off = CurveSet::with_photo_measures(cached_source, &no_builtin_recipe, cam_off);
    assert_eq!(
        cache.lock().unwrap().len(),
        2,
        "MeasuresKey must not alias lens_builtin=true and lens_builtin=false"
    );
    assert!(
        (cached_on.measures.hdr_whites_p99 - vig_m.hdr_whites_p99).abs() < 1e-5
            && (cached_off.measures.hdr_whites_p99 - plain_m.hdr_whites_p99).abs() < 1e-5,
        "cached hdr_whites_p99 must honor lens_builtin: on={} off={} plain={}",
        cached_on.measures.hdr_whites_p99,
        cached_off.measures.hdr_whites_p99,
        plain_m.hdr_whites_p99
    );
    // Marking `vignetting_measured = true` means `measured_copy` itself carries vignetting,
    // so `hdr_whites_quantiles` must NOT double-apply it (comparing on a scene without the
    // flat interior patch, which vignetting turns into a radial gradient).
    let no_flat_pixels: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let v = if x < 40 && y < 40 {
                0.36 + 0.08 * (x as f32 / 40.)
            } else {
                0.20 + 0.05 * (x as f32 / w as f32)
            };
            [v; 3]
        })
        .collect();
    let make_no_flat = |lens: Option<LensCorrection>| CameraImage {
        pixels: no_flat_pixels.clone().into(),
        ..make_image(lens)
    };
    let once_unmeasured = measure(&make_no_flat(Some(vig_lens.clone())), &base_recipe);
    let mut already_measured = vig_lens;
    already_measured.vignetting_measured = true;
    let once_measured = measure(&make_no_flat(Some(already_measured)), &base_recipe);
    assert!(
        (once_measured.hdr_whites_p99 - once_unmeasured.hdr_whites_p99).abs() < 0.05,
        "vignetting_measured=true should apply vignetting once, not twice: measured={} unmeasured={}",
        once_measured.hdr_whites_p99,
        once_unmeasured.hdr_whites_p99
    );
}
