use super::synthetic::*;
use super::*;
use crate::model::negative::MID_GREY;

/// A RAW-like camera image `width` × `height` of `pixel(x, y)`, its as-shot white
/// balance neutral (so the sensor clips at 1).
pub(crate) fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [f32; 3]) -> CameraImage {
    CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: (0..width * height)
            .map(|i| pixel(i % width, i / width))
            .collect(),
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
    }
}

/// A grey ramp across the scene's range.
fn greys() -> impl Iterator<Item = [f32; 3]> {
    (0..=20).map(|i| [10f32.powf(-SCENE_DECADES * (1. - i as f32 / 20.)); 3])
}
/// Saturated scene colours within the film's range.
const PATCHES: [[f32; 3]; 5] = [
    [0.6, 0.05, 0.03],
    [0.04, 0.35, 0.05],
    [0.03, 0.06, 0.5],
    [0.5, 0.45, 0.02],
    [0.02, 0.3, 0.4],
];
fn relative_error(out: [f32; 3], want: [f32; 3]) -> f32 {
    (0..3)
        .map(|c| (out[c] / want[c] - 1.).abs())
        .fold(0., f32::max)
}

/// A picked film base is the black point: it renders black in every channel, which
/// takes a colour film's mask out of the shadows, and so does film thinner than it.
/// Without a picked base the frame's thin end (`dmin`) renders black. Film denser than
/// `dmax` renders above 1, unclamped.
#[test]
fn a_picked_film_base_renders_black_in_every_channel() {
    for (film, kind) in [
        (&COLOUR, FilmType::Colour),
        (&COLOUR, FilmType::BlackWhite),
        (&BLACK_WHITE, FilmType::BlackWhite),
    ] {
        let picked = Inversion::new(&film.picked(kind), false);
        assert_eq!(picked.apply(film.base), [0.; 3], "{kind:?}");
        let thinner = film.base.map(|b| b * 1.05);
        assert_eq!(picked.apply(thinner), [0.; 3], "{kind:?}");
        // Just above the base, a little light in every channel.
        let above = picked.apply(film.base.map(|b| b * 0.9));
        assert!(
            above.iter().all(|v| *v > 0. && *v < 0.05),
            "{kind:?} {above:?}"
        );

        let n = film.conversion(kind);
        let unpicked = Inversion::new(&n, false);
        let thin_end: [f32; 3] = std::array::from_fn(|c| 10f32.powf(-n.dmin[c]));
        let black = unpicked.apply(thin_end);
        assert!(black.iter().all(|v| *v < 1e-6), "{kind:?} {black:?}");
        let dense: [f32; 3] = std::array::from_fn(|c| 10f32.powf(-n.dmax[c] - 0.2));
        assert!(unpicked.apply(dense).iter().all(|v| *v > WHITE), "{kind:?}");
    }
}

/// The per-pixel conversion is the model's levels ([`NegativeConversion::levels`]),
/// picked or not, colour or black & white.
#[test]
fn the_conversion_renders_the_models_levels() {
    for n in [
        COLOUR.conversion(FilmType::Colour),
        COLOUR.picked(FilmType::Colour),
        BLACK_WHITE.picked(FilmType::BlackWhite),
        NegativeConversion::new(FilmType::Colour),
    ] {
        let inversion = Inversion::new(&n, false);
        let levels = n.levels();
        for e in greys().chain(PATCHES).chain([[3., 0.4, 0.05]]) {
            let v = COLOUR.scan(e);
            let got = inversion.apply(v);
            let want = levels.render(inversion.density(v));
            for c in 0..3 {
                assert!(
                    (got[c] - want[c]).abs() <= 1e-5 + 1e-4 * want[c],
                    "{n:?} {e:?}: {got:?} {want:?}"
                );
            }
        }
    }
}

/// A long density range renders as the levels say all the way up: the bound that keeps
/// the output finite applies to it as rendered, past its white, not to the exposure
/// before it is scaled down. The review's case: a picked base under levels 0 to 3.6
/// rendered densities 3.0 and 3.6 alike, `dmax` at 0.0655.
#[test]
fn a_long_density_range_renders_as_its_levels_say() {
    for base in [[0.5; 3], UNPICKED_BASE] {
        let n = NegativeConversion {
            decode: Default::default(),
            film: FilmType::BlackWhite,
            base,
            dmin: [0.; 3],
            dmax: [3.6; 3],
        };
        n.validate().unwrap();
        let inversion = Inversion::new(&n, false);
        let levels = n.levels();
        let mut last = 0f32;
        for i in 1..=40 {
            let d = 0.1 * i as f32;
            let got = inversion.apply(base.map(|b| b * 10f32.powf(-d)));
            let want = levels.render([d; 3]);
            assert!(
                (got[0] / want[0] - 1.).abs() < 1e-3,
                "{base:?} at {d}: {got:?} {want:?}"
            );
            assert!(got[0] > last, "{base:?} at {d}: {got:?} after {last}");
            last = got[0];
        }
    }
}

/// With the black point at the film's fog (no light) and `dmax` at the scene's white,
/// the conversion gives back the scene the negative was exposed to: greys stay
/// neutral whatever the layers' gammas and the base's colour, and so do colours.
#[test]
fn a_grey_ramp_converts_to_a_neutral_ramp() {
    let inversion = Inversion::new(&COLOUR.conversion(FilmType::Colour), false);
    for e in greys().chain(PATCHES) {
        let out = inversion.apply(COLOUR.scan(e));
        assert!(relative_error(out, e) < 1e-3, "{e:?} -> {out:?}");
    }
    let white = inversion.apply(COLOUR.scan([1.; 3]));
    assert!(relative_error(white, [WHITE; 3]) < 1e-4, "{white:?}");
}

/// With the base picked as the black point, a grey ramp stays neutral through the
/// midtones and highlights, and rises steadily from black. Only the darkest greys,
/// a hundredth of the scene's white, carry the fog's tint: the layers' fog differs, and
/// the base, not the fog, renders black.
#[test]
fn a_grey_ramp_stays_neutral_with_the_base_picked() {
    let inversion = Inversion::new(&COLOUR.picked(FilmType::Colour), false);
    let mut last = 0f32;
    for e in greys() {
        let out = inversion.apply(COLOUR.scan(e));
        let tolerance = if e[0] >= 0.04 { 0.02 } else { 0.2 };
        let mean = (out[0] + out[1] + out[2]) / 3.;
        assert!(
            out.iter().all(|v| (v / mean - 1.).abs() < tolerance),
            "{e:?} -> {out:?}"
        );
        assert!(mean > last, "{e:?} -> {out:?}");
        last = mean;
    }
}

/// With a picked base, a gain on the camera values before the conversion (another
/// light, the scan's exposure, a camera's channel sensitivities) cancels: the base is
/// in the same values and scales with them.
#[test]
fn a_gain_before_the_conversion_cancels() {
    let gain = [1.8, 1., 0.6];
    let n = COLOUR.picked(FilmType::Colour);
    let plain = Inversion::new(&n, false);
    let lit = Inversion::new(
        &NegativeConversion {
            base: std::array::from_fn(|c| n.base[c] * gain[c]),
            ..n
        },
        false,
    );
    for e in greys().chain(PATCHES) {
        let v = COLOUR.scan(e);
        let out = plain.apply(v);
        let scaled = lit.apply(std::array::from_fn(|c| v[c] * gain[c]));
        assert!(relative_error(scaled, out) < 1e-4, "{out:?} {scaled:?}");
    }
}

/// Black & white film has one density, the channels' mean: no cast from a toned base
/// or the light, whatever the scan's colour.
#[test]
fn black_and_white_film_converts_to_equal_channels() {
    for n in [
        COLOUR.conversion(FilmType::BlackWhite),
        COLOUR.picked(FilmType::BlackWhite),
    ] {
        let inversion = Inversion::new(&n, false);
        for e in greys().chain(PATCHES) {
            let out = inversion.apply(COLOUR.scan(e));
            assert!(out[0] == out[1] && out[1] == out[2], "{out:?}");
        }
    }
    let film = BLACK_WHITE.conversion(FilmType::BlackWhite);
    let inversion = Inversion::new(&film, false);
    for e in greys() {
        let out = inversion.apply(BLACK_WHITE.scan(e));
        assert!(relative_error(out, e) < 1e-3, "{e:?} -> {out:?}");
    }
}

/// A 0.10.0 conversion renders with the black point it never had: its thin end
/// (`dmin`), which rendered at a dark grey, renders black, and `dmax` at 1.0 as
/// before. The issue's frame: B&W, no base picked, Auto's levels.
#[test]
fn a_0_10_conversion_renders_its_thin_end_black_and_dmax_white() {
    let saved = NegativeConversion {
        base: [1.; 3],
        dmin: [1.2539886; 3],
        dmax: [1.8913952; 3],
        ..NegativeConversion::new(FilmType::BlackWhite)
    };
    let inversion = Inversion::new(&saved, false);
    let at = |d: f32| inversion.apply([10f32.powf(-d); 3]);
    assert_eq!(at(1.2539886), [0.; 3]);
    assert!(at(1.8913952).iter().all(|v| (v - 1.).abs() < 1e-4));
    // In 0.10.0 the thin end rendered at 10^-R, R = (dmax − dmin) / 0.6: 0.087.
    assert!(at(1.3)[0] < 0.02, "{:?}", at(1.3));
}

/// Camera values of 0, below it after black subtraction, or not numbers are the
/// densest film, never NaN.
#[test]
fn empty_samples_stay_finite() {
    let inversion = Inversion::new(&NegativeConversion::new(FilmType::Colour), false);
    for v in [
        [0.; 3],
        [-0.01, 0., 0.2],
        [f32::MIN_POSITIVE; 3],
        [f32::NAN; 3],
    ] {
        assert!(inversion.apply(v).iter().all(|x| x.is_finite()), "{v:?}");
    }
}

/// A rendered file's decoded values are its pseudo-scene: its own linear values, the
/// light the film let through, are what convert. A TIFF scan converts as the RAW of
/// the same scan does.
#[test]
fn a_rendered_scan_converts_its_own_linear_values() {
    let n = COLOUR.conversion(FilmType::Colour);
    let raw = Inversion::new(&n, false);
    let rendered = Inversion::new(&n, true);
    for e in greys().chain(PATCHES) {
        let linear = COLOUR.scan(e);
        let decoded = crate::develop::rendered::scene_from_rendered(linear);
        let want = raw.apply(linear);
        let got = rendered.apply(decoded);
        assert!(relative_error(got, want) < 2e-3, "{e:?}: {got:?} {want:?}");
        // Converting the pseudo-scene as it is would not.
        assert!(relative_error(raw.apply(decoded), want) > 0.02, "{e:?}");
    }
}

/// Scene exposures for Auto, 300 × 200, a normal frame: a deep shadow down the left
/// tenth at a hundredth of the scene's white (the frame's thinnest film), its white
/// down the right tenth, a grey ramp between them along the bottom fifth, and above
/// the ramp texture around middle grey: squares a stop and a third either side of it,
/// mixed with colour patches for a colour frame.
fn auto_scene(colour: bool) -> impl Fn(u32, u32) -> [f32; 3] {
    move |x, y| {
        if x < 30 {
            return [10f32.powf(-SCENE_DECADES); 3];
        }
        if x >= 270 {
            return [1.; 3];
        }
        if y >= 160 {
            let t = (x - 30) as f32 / 239.;
            return [10f32.powf(-SCENE_DECADES * (1. - t)); 3];
        }
        let (cx, cy) = (x / 6, y / 6);
        let grey = MID_GREY * 10f32.powf(if (cx + cy) % 2 == 0 { 0.4 } else { -0.4 });
        if colour && (cx + 2 * cy) % 7 == 3 {
            // A colour as bright, in the mean of its logs, as the grey, and half as
            // saturated as the patch, so no channel is darker than the shadow.
            let p = PATCHES[((cx + cy) % 5) as usize];
            let mean = (p[0] * p[1] * p[2]).cbrt();
            return p.map(|v| grey * (v / mean).sqrt());
        }
        [grey; 3]
    }
}

/// `film`'s scan of `scene`, 300 × 200.
fn scanned(film: &Film, scene: impl Fn(u32, u32) -> [f32; 3]) -> CameraImage {
    image(300, 200, |x, y| film.scan(scene(x, y)))
}

/// `scene` with a bright sky, flat, across its top `rows`.
fn with_sky(
    scene: impl Fn(u32, u32) -> [f32; 3],
    rows: u32,
    sky: f32,
) -> impl Fn(u32, u32) -> [f32; 3] {
    move |x, y| if y < rows { [sky; 3] } else { scene(x, y) }
}

/// The recipe Auto starts from: `kind`'s conversion, nothing measured, with `film`'s
/// base picked or not.
fn unlevelled(film: &Film, kind: FilmType, picked: bool) -> Recipe {
    let n = NegativeConversion::new(kind);
    Recipe {
        negative: Some(match picked {
            true => n.with_base(film.base, MID_GREY),
            false => n,
        }),
        ..Default::default()
    }
}

/// Auto's result on `im`, which must measure.
fn auto(im: &CameraImage, r: &Recipe) -> AutoLevels {
    auto_negative(im, r, Cancel::NEVER).unwrap()
}

/// What scene exposure `e` renders at, before white balance, through `n`, scanned
/// on `film`.
fn rendered(film: &Film, n: &NegativeConversion, e: [f32; 3]) -> [f32; 3] {
    Inversion::new(n, false).apply(film.scan(e))
}

/// On a normal frame Auto places middle grey at middle grey, within a few percent,
/// for either film, picked or not: its anchor in the frame's range, which the texture
/// agrees with. Only the levels are Auto's: the film and the base stay.
#[test]
fn auto_places_a_normal_frames_middle_grey_at_middle_grey() {
    for (film, kind) in [
        (&BLACK_WHITE, FilmType::BlackWhite),
        (&COLOUR, FilmType::Colour),
    ] {
        let im = scanned(film, auto_scene(kind == FilmType::Colour));
        for picked in [false, true] {
            let r = unlevelled(film, kind, picked);
            let got = auto(&im, &r).conversion;
            assert_eq!(
                (got.film, got.base),
                (kind, r.negative.as_ref().unwrap().base)
            );
            assert!(got.levels_measured());
            let mid = rendered(film, &got, [MID_GREY; 3]);
            assert!(
                mid.iter().all(|v| (v / MID_GREY - 1.).abs() < 0.06),
                "{kind:?} picked {picked}: {mid:?}"
            );
        }
    }
}

/// The camera's baseline exposure applies after the conversion, as to any photo from
/// it, but is the sensor's: Auto leaves it out, so a frame converted with a baseline of
/// a stop renders its middle grey at half of middle grey before it, at middle grey
/// after it.
#[test]
fn auto_leaves_out_the_cameras_baseline_exposure() {
    let im = scanned(&BLACK_WHITE, auto_scene(false));
    let r = unlevelled(&BLACK_WHITE, FilmType::BlackWhite, false);
    let plain = auto(&im, &r).conversion;
    let lifted = auto(
        &im,
        &Recipe {
            camera_exposure: 1.,
            ..r
        },
    )
    .conversion;
    let (a, b) = (
        rendered(&BLACK_WHITE, &plain, [MID_GREY; 3]),
        rendered(&BLACK_WHITE, &lifted, [MID_GREY; 3]),
    );
    assert!((b[0] / a[0] - 0.5).abs() < 0.03, "{a:?} {b:?}");
}

/// Without a picked base, Auto puts the black point at the frame's thinnest film; with
/// one, the base renders black. Either way the thinnest film renders at or near black.
#[test]
fn auto_puts_the_black_point_at_the_thin_end_or_the_base() {
    for (film, kind) in [
        (&BLACK_WHITE, FilmType::BlackWhite),
        (&COLOUR, FilmType::Colour),
    ] {
        let im = scanned(film, auto_scene(kind == FilmType::Colour));
        let unpicked = auto(&im, &unlevelled(film, kind, false)).conversion;
        assert!(!unpicked.base_picked());
        let shadow = rendered(film, &unpicked, [10f32.powf(-SCENE_DECADES); 3]);
        assert!(shadow.iter().all(|v| *v < 1e-3), "{kind:?}: {shadow:?}");
        let picked = auto(&im, &unlevelled(film, kind, true)).conversion;
        assert_eq!(Inversion::new(&picked, false).apply(film.base), [0.; 3]);
        let shadow = rendered(film, &picked, [10f32.powf(-SCENE_DECADES); 3]);
        assert!(shadow.iter().all(|v| *v < 0.03), "{kind:?}: {shadow:?}");
    }
}

/// Picking the base before Auto or after it gives the same conversion, exactly, and
/// picking it after Auto leaves the midtones where Auto put them.
#[test]
fn picking_the_base_before_or_after_auto_gives_the_same_conversion() {
    for (film, kind) in [
        (&BLACK_WHITE, FilmType::BlackWhite),
        (&COLOUR, FilmType::Colour),
    ] {
        // With the camera's baseline exposure or without: Auto places middle grey
        // lower by it, and a picked base keeps it there (the review's case: a pick
        // after Auto undid part of a +1 EV baseline's compensation).
        for baseline in [0., 1.] {
            let im = scanned(film, auto_scene(kind == FilmType::Colour));
            let with = |r: Recipe| Recipe {
                camera_exposure: baseline,
                ..r
            };
            let base_then_auto = auto(&im, &with(unlevelled(film, kind, true))).conversion;
            let auto_alone = auto(&im, &with(unlevelled(film, kind, false))).conversion;
            let grey = crate::model::negative::grey_before(baseline);
            let auto_then_base = auto_alone.with_base(film.base, grey);
            assert_eq!(base_then_auto, auto_then_base, "{kind:?} {baseline}");
            let at =
                |n: &NegativeConversion| Inversion::new(n, false).apply(film.scan([MID_GREY; 3]));
            let (before, after) = (at(&auto_alone), at(&auto_then_base));
            for c in 0..3 {
                assert!(
                    (after[c] / before[c] - 1.).abs() < 0.02,
                    "{kind:?} {baseline}: {before:?} {after:?}"
                );
                assert!(
                    (before[c] / grey - 1.).abs() < 0.06,
                    "{kind:?} {baseline}: {before:?}"
                );
            }
        }
    }
}

/// A bright, flat sky across a third of the frame, or a small specular highlight far
/// brighter than anything else, doesn't move the midtones: the sky is no texture and
/// no denser than the frame's white, the highlight too small to be the dense end. A
/// sky denser than the white is the frame's white: the midtones then darken, by about
/// a stop for a sky two stops over the white, and the sky renders above 1, for the
/// white point and Highlights to take.
#[test]
fn a_flat_sky_or_a_specular_highlight_leaves_the_midtones() {
    for (film, kind) in [
        (&BLACK_WHITE, FilmType::BlackWhite),
        (&COLOUR, FilmType::Colour),
    ] {
        let r = unlevelled(film, kind, false);
        let scene = auto_scene(kind == FilmType::Colour);
        let alone = auto(&scanned(film, &scene), &r).conversion;
        let want = rendered(film, &alone, [MID_GREY; 3]);
        let sky = auto(&scanned(film, with_sky(&scene, 70, 0.9)), &r).conversion;
        let over = auto(&scanned(film, with_sky(&scene, 70, 4.)), &r).conversion;
        let specular = auto(
            &scanned(film, |x, y| {
                match (100..112).contains(&x) && (60..72).contains(&y) {
                    true => [60.; 3],
                    false => scene(x, y),
                }
            }),
            &r,
        )
        .conversion;
        for n in [&sky, &specular] {
            let got = rendered(film, n, [MID_GREY; 3]);
            assert!(
                (0..3).all(|c| (got[c] / want[c] - 1.).abs() < 0.04),
                "{kind:?}: {got:?} against {want:?}"
            );
        }
        let darker = rendered(film, &over, [MID_GREY; 3]);
        let stops = (want[1] / darker[1]).log2();
        assert!(
            (0.5..1.5).contains(&stops),
            "{kind:?}: {darker:?} against {want:?}"
        );
        let sky = rendered(film, &over, [4.; 3]);
        assert!(sky.iter().all(|v| *v > 1.), "{kind:?}: {sky:?}");
    }
}

/// A ColorChecker on a white wall above a dark table: a bright, flat field, and the
/// chart's black frame around grey patches of 90% to 3%. Its texture is mostly the
/// frame's dark edges, which metered alone would put the chart a stop or two over.
/// The texture only nudges middle grey from its place in the frame's range, so the
/// 19% patch renders near middle grey and the 90% one below 1.
#[test]
fn a_frame_whose_texture_is_dark_edges_stays_near_the_anchor() {
    const GREYS: [f32; 6] = [0.9, 0.59, 0.36, 0.19, 0.09, 0.031];
    let chart = |x: u32, y: u32| -> [f32; 3] {
        if y >= 180 {
            return [0.05; 3];
        }
        if !(36..264).contains(&x) || !(20..172).contains(&y) {
            return [0.9; 3];
        }
        let (px, py) = ((x - 36) % 38, (y - 20) % 38);
        if px < 6 || py < 6 {
            return [0.031; 3];
        }
        let (col, row) = ((x - 36) / 38, (y - 20) / 38);
        [GREYS[((col + row) % 6) as usize]; 3]
    };
    for (film, kind) in [
        (&BLACK_WHITE, FilmType::BlackWhite),
        (&COLOUR, FilmType::Colour),
    ] {
        let n = auto(&scanned(film, chart), &unlevelled(film, kind, false)).conversion;
        let grey = rendered(film, &n, [0.19; 3]);
        let white = rendered(film, &n, [0.9; 3]);
        assert!(
            grey.iter().all(|v| (0.11..0.25).contains(v)),
            "{kind:?}: the 19% patch at {grey:?}"
        );
        assert!(
            white.iter().all(|v| *v < 1.05),
            "{kind:?}: the 90% patch at {white:?}"
        );
    }
}

/// Dust and specks on the scan, single pixels far denser or thinner than the film
/// around them, don't change Auto's levels.
#[test]
fn dust_and_specks_leave_autos_levels() {
    for (film, kind) in [
        (&BLACK_WHITE, FilmType::BlackWhite),
        (&COLOUR, FilmType::Colour),
    ] {
        let r = unlevelled(film, kind, false);
        let clean = scanned(film, auto_scene(kind == FilmType::Colour));
        let mut dusty = clean.clone();
        // One pixel in about 150, alternately dark (dust) and clear (a scratch).
        let mut state = 0x2545_f491_u32;
        for (i, p) in dusty.pixels.iter_mut().enumerate() {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            if state.is_multiple_of(150) {
                *p = match i % 2 {
                    0 => p.map(|v| v * 0.01),
                    _ => film.base,
                };
            }
        }
        let (a, b) = (auto(&clean, &r).conversion, auto(&dusty, &r).conversion);
        for c in 0..3 {
            assert!(
                (a.dmin[c] - b.dmin[c]).abs() < 0.01 && (a.dmax[c] - b.dmax[c]).abs() < 0.01,
                "{kind:?}: {a:?} {b:?}"
            );
        }
    }
}

/// Auto keeps a colour negative's greys grey, from just above black through the
/// highlights, whatever its layers' gammas and the mask; a picked base keeps them grey
/// but for the darkest, which carry the fog's tint.
#[test]
fn auto_keeps_a_colour_negatives_greys_neutral() {
    let im = scanned(&COLOUR, auto_scene(true));
    for picked in [false, true] {
        let n = auto(&im, &unlevelled(&COLOUR, FilmType::Colour, picked)).conversion;
        // The frame's darkest grey is its black point, black in every channel.
        for e in greys().skip(1) {
            let out = rendered(&COLOUR, &n, e);
            let mean = (out[0] + out[1] + out[2]) / 3.;
            let tolerance = if picked && e[0] < 0.04 { 0.25 } else { 0.03 };
            assert!(
                out.iter().all(|v| (v / mean - 1.).abs() < tolerance),
                "picked {picked}: {e:?} -> {out:?}"
            );
        }
    }
}

/// Black & white film has one density, so one level for every channel.
#[test]
fn auto_levels_black_and_white_film_alike_in_every_channel() {
    let im = scanned(&COLOUR, auto_scene(true));
    for picked in [false, true] {
        let got = auto(&im, &unlevelled(&COLOUR, FilmType::BlackWhite, picked)).conversion;
        assert!(got.dmin.iter().all(|d| *d == got.dmin[0]), "{got:?}");
        assert!(got.dmax.iter().all(|d| *d == got.dmax[0]), "{got:?}");
        assert_eq!(got.film, FilmType::BlackWhite);
    }
}

/// A coloured highlight denser in one layer than the frame's white (a red a stop over
/// it, across a tenth of the frame) doesn't set that layer's balance: it is read from
/// the near-neutral tones, so greys still render grey.
#[test]
fn a_coloured_highlight_does_not_cast_the_greys() {
    let scene = auto_scene(true);
    let im = scanned(&COLOUR, |x, y| {
        match (200..260).contains(&x) && (20..140).contains(&y) {
            true => [2.2, 0.4, 0.15],
            false => scene(x, y),
        }
    });
    let n = auto(&im, &unlevelled(&COLOUR, FilmType::Colour, false)).conversion;
    for e in greys().filter(|e| e[0] >= 0.02) {
        let out = rendered(&COLOUR, &n, e);
        let mean = (out[0] + out[1] + out[2]) / 3.;
        assert!(
            out.iter().all(|v| (v / mean - 1.).abs() < 0.03),
            "{e:?} -> {out:?}"
        );
    }
}

/// A sliver of the film holder inside the crop, which recorded no light (a thousandth
/// of the sensor's white, as camera scans of film in a holder record it: flare and the
/// black level's noise), along one edge with a blurred border, covering up to about 7%
/// of the crop.
fn with_holder(im: &CameraImage, side: usize, share: f32) -> CameraImage {
    let (w, h) = (im.width as f32, im.height as f32);
    let holder = [0.001; 3];
    let mut out = im.clone();
    for (i, p) in out.pixels.iter_mut().enumerate() {
        let (x, y) = ((i as u32 % im.width) as f32, (i as u32 / im.width) as f32);
        // Distance into the holder from its edge, in pixels.
        let into = match side {
            0 => w * share - x,
            1 => x - w * (1. - share),
            2 => h * share - y,
            _ => y - h * (1. - share),
        };
        // Two pixels of blur, as a lens and the scan's reduction leave a holder's
        // edge: mixed light.
        let cover = ((into + 1.) / 2.).clamp(0., 1.);
        *p = std::array::from_fn(|c| p[c] * (1. - cover) + holder[c] * cover);
    }
    out
}

/// A holder's sliver inside the crop, along any edge, for either film: Auto says the
/// crop holds part of the holder, and measures it as part of the frame all the same.
/// Being flat, it doesn't move the midtones' brightness, though it can sway a colour
/// negative's balance (it reads as the densest grey there is). The frame alone gets no
/// such note.
#[test]
fn auto_says_the_crop_holds_a_holder_sliver() {
    for (film, kind) in [
        (&BLACK_WHITE, FilmType::BlackWhite),
        (&COLOUR, FilmType::Colour),
    ] {
        let r = unlevelled(film, kind, true);
        let frame = scanned(film, auto_scene(kind == FilmType::Colour));
        let alone = auto(&frame, &r);
        assert!(!alone.holder_in_crop, "{kind:?}");
        let want = rendered(film, &alone.conversion, [MID_GREY; 3]);
        for side in 0..4 {
            for share in [0.065, 0.07] {
                let got = auto(&with_holder(&frame, side, share), &r);
                assert!(got.holder_in_crop, "{kind:?} side {side} {share}");
                let mid = rendered(film, &got.conversion, [MID_GREY; 3]);
                let mean = |v: [f32; 3]| (v[0] + v[1] + v[2]) / 3.;
                assert!(
                    (mean(mid) / mean(want) - 1.).abs() < 0.1,
                    "{kind:?} side {side} {share}: {mid:?} against {want:?}"
                );
            }
        }
    }
}

/// A 256 × 192 frame of densities 0.1 to 0.7 above `base`, its top `sky` rows at
/// density 1.5, and its top `holder` rows a holder recording no light (0.001 of the
/// sensor's white) above the sky.
fn sky_frame(base: f32, sky: u32, holder: u32) -> CameraImage {
    image(256, 192, |x, y| {
        if y < holder {
            return [0.001; 3];
        }
        let d = if y < sky {
            1.5
        } else {
            0.1 + 0.6 * x as f32 / 255.
        };
        [base * 10f32.powf(-d); 3]
    })
}
fn on_base(base: f32, kind: FilmType) -> Recipe {
    Recipe {
        negative: Some(NegativeConversion::new(kind).with_base([base; 3], MID_GREY)),
        ..Default::default()
    }
}

/// The holder note is detection only. A sky along a whole edge, on a bright base, gets
/// none; on a dark one (0.1) the sky lets through less than a holder's light floor, so
/// Auto may say the crop holds part of the holder: a needless note, with the levels as
/// they are. A holder above a sky along the same edge gets one.
#[test]
fn the_holder_note_is_only_a_note() {
    for kind in [FilmType::BlackWhite, FilmType::Colour] {
        for (base, note) in [(0.8, false), (0.1, true)] {
            let got = auto(&sky_frame(base, 16, 0), &on_base(base, kind));
            assert_eq!(got.holder_in_crop, note, "{kind:?} on {base}");
            got.conversion.validate().unwrap();
        }
        for holder in [12, 14, 16] {
            let got = auto(&sky_frame(0.8, 24, holder), &on_base(0.8, kind));
            assert!(got.holder_in_crop, "{kind:?} {holder}");
        }
    }
}

/// Auto needs a conversion to level, unclipped film inside the crop, and a frame with
/// a range of densities: a blank frame has none, and its levels would stretch its
/// noise. A cancelled Auto stops with an error.
#[test]
fn auto_refuses_what_it_cannot_level() {
    let r = unlevelled(&COLOUR, FilmType::Colour, true);
    let frame = scanned(&COLOUR, auto_scene(true));
    let error = auto_negative(&frame, &Recipe::default(), Cancel::NEVER).unwrap_err();
    assert!(error.to_string().contains("film type"), "{error}");
    let blank = image(300, 200, |_, _| [0.4, 0.2, 0.1]);
    let error = auto_negative(&blank, &r, Cancel::NEVER).unwrap_err();
    assert!(error.to_string().contains("too flat"), "{error}");
    let clipped = image(300, 200, |_, _| [1.; 3]);
    let error = auto_negative(&clipped, &r, Cancel::NEVER).unwrap_err();
    assert!(error.to_string().contains("unclipped"), "{error}");
    let flag = std::sync::atomic::AtomicBool::new(true);
    assert!(auto_negative(&frame, &r, Cancel::new(&flag)).is_err());
}

/// With a lens's distortion corrected, the picker reads the pixels shown where it is
/// clicked: the click is mapped through the correction, as rendering maps it. On a
/// scan that brightens to the right, the shown point maps outward, to brighter
/// pixels, than the uncorrected geometry alone gives.
#[test]
fn the_film_base_picker_reads_through_the_lens_correction() {
    use crate::optics::{LensCorrection, Radial};
    let mut im = image(200, 120, |x, _| [0.1 + 0.002 * x as f32; 3]);
    im.metadata.lens = Some(LensCorrection {
        source: "test".into(),
        default_on: true,
        distortion: Some(Radial {
            knots: vec![0., 1.],
            values: vec![1., 0.7],
        }),
        ..Default::default()
    });
    let r = Recipe::for_metadata(&im.metadata);
    assert!(r.lens_correction(&im.metadata).is_some());
    let (u, v) = (0.85, 0.5);
    let view = crate::develop::ViewMapping::new(&im, &r);
    let [x, _] = view.frame().to_source(view.to_image(u, v));
    let shown = 0.1 + 0.002 * x.round();
    let unmapped = 0.1 + 0.002 * crate::develop::Geometry::new(&im, &r, 0).source(u, v)[0].round();
    assert!((shown - unmapped).abs() > 0.005, "{shown} {unmapped}");
    let got = film_base_pick(&im, &r, u, v).unwrap();
    assert!((got[0] - shown).abs() < 1e-4, "{got:?}, shown {shown}");
}

/// A scan whose left quarter is the film's clear rebate (the bare base) and the rest a
/// negative of a ramp.
fn scan_with_rebate(base: [f32; 3]) -> CameraImage {
    image(48, 32, |x, y| {
        if x < 12 {
            return base;
        }
        COLOUR.scan([10f32.powf(-1.9 + 1.85 * (x as f32 / 47. + y as f32 / 62.) / 1.5); 3])
    })
}

/// The film base picker reads the scan's own values, not the converted ones, averaged
/// over a patch: on the rebate it gives back the base the film was made with, whether
/// or not a conversion is on yet.
#[test]
fn the_film_base_picker_reads_the_rebate_as_scanned() {
    let im = scan_with_rebate(COLOUR.base);
    let (u, v) = (6. / 48., 0.5);
    for negative in [None, Some(COLOUR.conversion(FilmType::Colour))] {
        let r = Recipe {
            negative,
            ..Default::default()
        };
        let got = film_base_pick(&im, &r, u, v).unwrap();
        assert!(relative_error(got, COLOUR.base) < 1e-5, "{got:?}");
    }
    // Inside the frame the film is denser than the rebate, which is more than a
    // tenth of the frame: no base.
    assert_eq!(
        film_base_pick(&im, &Recipe::default(), 0.6, 0.5),
        Err(FilmBaseRefusal::Dense)
    );
}

/// A scan, 120 × 80, of a colour negative of a chart on a bright wall: its left
/// 8 columns the clear rebate (the bare base), the wall at nine tenths of the scene's
/// white over most of the frame, a black square (2% of the white) over a tenth of it,
/// and a smaller grey one.
fn chart_scan() -> CameraImage {
    image(120, 80, |x, y| {
        if x < 8 {
            return COLOUR.base;
        }
        let e = if (25..55).contains(&x) && (25..55).contains(&y) {
            0.02
        } else if (70..90).contains(&x) && (30..50).contains(&y) {
            0.18
        } else {
            0.9
        };
        COLOUR.scan([e; 3])
    })
}

/// A film base is the thinnest film there is. The picker refuses a spot denser than
/// a tenth of the frame (the wall, a grey patch), which as the black point would
/// render most of the frame black, and takes the rebate, or the frame's thinnest
/// film where there is no rebate.
#[test]
fn the_film_base_picker_refuses_film_denser_than_the_frames_thin_end() {
    let im = chart_scan();
    let r = Recipe {
        negative: Some(NegativeConversion::new(FilmType::Colour)),
        ..Default::default()
    };
    let at = |x: f32, y: f32| film_base_pick(&im, &r, x / 120., y / 80.);
    for (name, x, y) in [
        ("wall", 100., 15.),
        ("grey", 80., 40.),
        ("wall's edge", 60., 70.),
    ] {
        assert_eq!(at(x, y), Err(FilmBaseRefusal::Dense), "{name}");
    }
    let rebate = at(4., 40.).unwrap();
    assert!(relative_error(rebate, COLOUR.base) < 1e-5, "{rebate:?}");
    assert!(at(40., 40.).is_ok(), "the black square: {:?}", at(40., 40.));
}

/// A clear base over much of the frame is taken, however bright or dark the scan: the
/// spot picked and the frame are measured alike. The review's case: half the frame the
/// base, half film twice as dense, and the base refused as denser than the frame.
#[test]
fn the_film_base_picker_takes_a_base_covering_much_of_the_frame() {
    for b in [0.02, 0.035, 0.055, 0.105, 0.115, 0.5] {
        let im = image(256, 256, |x, _| [if x < 128 { b } else { b / 2. }; 3]);
        let got = film_base_pick(&im, &Recipe::default(), 0.25, 0.5);
        assert!(got.is_ok(), "{b}: {got:?}");
        // The denser half is no base.
        let dense = film_base_pick(&im, &Recipe::default(), 0.75, 0.5);
        assert_eq!(dense, Err(FilmBaseRefusal::Dense), "{b}");
    }
}

/// A clipped patch has no film base to read, only the light's colour; nor has a patch
/// with no light.
#[test]
fn the_film_base_picker_refuses_clipped_or_dark_patches() {
    let r = Recipe::default();
    let (u, v) = (6. / 48., 0.5);
    let pick = |im: &CameraImage| film_base_pick(im, &r, u, v);
    assert_eq!(
        pick(&scan_with_rebate([1.; 3])),
        Err(FilmBaseRefusal::Clipped)
    );
    assert_eq!(
        pick(&scan_with_rebate([0.99, 0.6, 0.3])),
        Err(FilmBaseRefusal::Clipped)
    );
    // At the sensor's clip only once the as-shot white balance is counted: camera
    // values clip at it.
    let mut im = scan_with_rebate([0.9, 0.55, 0.3]);
    assert!(pick(&im).is_ok());
    im.metadata.wb = [0.9, 1., 1.];
    assert_eq!(pick(&im), Err(FilmBaseRefusal::Clipped));
    // One clipped pixel in the patch is enough: the average would hide it.
    let mut im = scan_with_rebate([0.9, 0.55, 0.3]);
    im.pixels[16 * 48 + 4] = [1.; 3];
    assert_eq!(pick(&im), Err(FilmBaseRefusal::Clipped));
    let mut im = scan_with_rebate([0.9, 0.55, 0.3]);
    im.pixels[16 * 48 + 4] = [0.5, f32::NAN, 0.3];
    assert_eq!(pick(&im), Err(FilmBaseRefusal::Clipped));
    assert_eq!(
        pick(&scan_with_rebate([0., 0.2, 0.1])),
        Err(FilmBaseRefusal::Dark)
    );
}

/// A rendered file's base is its linear value, which the conversion reads.
#[test]
fn the_film_base_picker_reads_a_rendered_files_linear_values() {
    let mut im = scan_with_rebate(COLOUR.base);
    im.metadata.source = crate::camera_data::Source::Rendered;
    let im = crate::develop::rendered::to_scene(im);
    let got = film_base_pick(&im, &Recipe::default(), 6. / 48., 0.5).unwrap();
    assert!(relative_error(got, COLOUR.base) < 2e-3, "{got:?}");
}

/// Valid narrow-range recipes stay finite on unlit / zero pixels and never produce
/// `inf` or `NaN` in the per-pixel pipeline.
#[test]
fn narrow_range_conversion_stays_finite_on_unlit_samples() {
    let n = NegativeConversion {
        decode: Default::default(),
        film: FilmType::Colour,
        base: [1.; 3],
        dmin: [0.; 3],
        dmax: [0.05, 5., 5.],
    };
    n.validate().expect("valid conversion");
    let inv = Inversion::new(&n, false);
    for sample in [[0.; 3], [1e-6; 3], [-0.1, 0., 0.5], [f32::NAN; 3]] {
        let out = inv.apply(sample);
        assert!(
            out.iter().all(|v| v.is_finite() && *v > 0.),
            "non-finite inversion for {sample:?}: {out:?}"
        );
    }
    let im = image(32, 32, |x, _| if x < 8 { [0.; 3] } else { [0.2; 3] });
    let r = Recipe {
        negative: Some(n),
        ..Default::default()
    };
    let rendered = crate::develop::render(&im, &r.checked().unwrap(), 32, Cancel::NEVER).unwrap();
    let bright = rendered.pixels.iter().filter(|p| p[0] > 0.5).count();
    assert!(
        bright > 0,
        "unlit samples should render bright, not NaN-black"
    );
    assert!(
        rendered
            .pixels
            .iter()
            .all(|p| p.iter().all(|v| v.is_finite())),
        "non-finite rendered pixel"
    );
}

/// For a rendered negative scan, `ColorSpread::measure` checks clipping in the scan's
/// linear values (`negative::clipped`), not on Camera Raw's pseudo-scene values: bright
/// unclipped scan pixels (`0.95`) stay included, while clipped light-table pixels
/// (`0.985`, whose pseudo-scene falls below `0.94` so the raw `peak > 0.94` check kept
/// them) are excluded.
#[test]
fn color_spread_checks_rendered_negative_clip_in_linear_scan_space() {
    let n = COLOUR.conversion(FilmType::Colour);
    // Clean unclipped scan pixels (linear r = 0.95 < 0.98) vs. same scan with a clipped
    // light-table border (linear 0.985 >= 0.98, pseudo-scene < 0.94).
    let clean_raw = image(32, 32, |x, y| {
        if x < 16 {
            [0.95, 0.70, 0.45]
        } else {
            let t = (x - 16) as f32 / 15.;
            let s = (y as f32) / 31.;
            COLOUR.scan([0.05 + 0.8 * t, 0.05 + 0.8 * s, 0.05 + 0.8 * (1. - t)])
        }
    });
    let with_clipped_raw = image(32, 32, |x, y| {
        if x < 8 {
            [0.985; 3]
        } else {
            clean_raw.pixels[(y * 32 + x) as usize]
        }
    });
    let to_rendered = |mut im: CameraImage| {
        im.metadata.source = crate::camera_data::Source::Rendered;
        crate::develop::rendered::to_scene(im)
    };
    let clean_rendered = to_rendered(clean_raw.clone());
    let with_clipped_rendered = to_rendered(with_clipped_raw.clone());
    // Sanity check: the clipped light-table pixel (linear 0.985) really has pseudo-scene
    // < 0.94 (where the old raw-value check failed to exclude it), while `clipped` catches it.
    let clipped_px = with_clipped_rendered.pixels[0];
    assert!(
        clipped_px[0] < 0.94 && clipped(clipped_px, &with_clipped_rendered.metadata),
        "expected pseudo-scene < 0.94 and clipped=true, got {clipped_px:?}"
    );
    // Rendered matches RAW on the clean bright scan.
    let raw_spread = crate::develop::ColorSpread::measure(&clean_raw, Some(&n));
    let rendered_spread = crate::develop::ColorSpread::measure(&clean_rendered, Some(&n));
    for c in 0..3 {
        assert!(
            rendered_spread.mean[c] > 0.
                && (rendered_spread.mean[c] / raw_spread.mean[c] - 1.).abs() < 0.02,
            "channel {c}: rendered={:?} raw={:?}",
            rendered_spread.mean,
            raw_spread.mean
        );
    }
    // And clipped light-table pixels in the rendered scan are excluded just as in the RAW scan.
    let raw_with_clip = crate::develop::ColorSpread::measure(&with_clipped_raw, Some(&n));
    let rendered_with_clip = crate::develop::ColorSpread::measure(&with_clipped_rendered, Some(&n));
    for c in 0..3 {
        assert!(
            (rendered_with_clip.mean[c] / raw_with_clip.mean[c] - 1.).abs() < 0.02,
            "clipped exclusion mismatch c={c}: rendered={:?} raw={:?}",
            rendered_with_clip.mean,
            raw_with_clip.mean
        );
    }
}

/// A black film holder cropped out of a negative scan must not distort Shadows,
/// Highlights, Dehaze, Contrast, Clarity, or `ColorSpread::for_recipe`.
#[test]
fn cropped_out_film_holder_does_not_corrupt_tone_haze_or_color_spread() {
    let (w, h) = (160u32, 120u32);
    let scene_at = |x: u32, y: u32| -> [f32; 3] {
        let u = (x as f32 / (w - 1) as f32).clamp(0., 1.);
        let v = (y as f32 / (h - 1) as f32).clamp(0., 1.);
        // Rich tonal gradient with midtones, shadows and a highlight band.
        let l = 10f32.powf(-1.8 + 1.75 * (0.75 * u + 0.25 * v));
        [l, l * (0.85 + 0.15 * v), l * (0.75 + 0.25 * (1. - u))]
    };
    let clean = image(w, h, |x, y| COLOUR.scan(scene_at(x, y)));
    let with_holder = image(w, h, |x, y| {
        if x < 16 || x >= w - 16 || y < 12 || y >= h - 12 {
            [0.0005; 3]
        } else {
            COLOUR.scan(scene_at(x, y))
        }
    });
    let n = COLOUR.conversion(FilmType::Colour);
    let base = Recipe {
        negative: Some(n),
        crop: [0.1, 0.1, 0.9, 0.9],
        ..Default::default()
    };

    // ColorSpread::for_recipe matches the clean crop.
    let spread_clean = crate::develop::ColorSpread::for_recipe(&clean, &base);
    let spread_holder = crate::develop::ColorSpread::for_recipe(&with_holder, &base);
    for c in 0..3 {
        assert!(
            (spread_holder.mean[c] - spread_clean.mean[c]).abs() < 1e-4,
            "ColorSpread mean mismatch c={c}: holder={:?} clean={:?}",
            spread_holder.mean,
            spread_clean.mean
        );
    }

    // Tone, local tone, Dehaze, Contrast and Clarity must agree closely between
    // clean and holder-framed scans once cropped.
    type Edit = fn(&mut Recipe);
    let cases: [(&str, Edit); 5] = [
        ("Shadows +50", |r| r.shadows = 0.5),
        ("Highlights -50", |r| r.highlights = -0.5),
        ("Dehaze -50", |r| r.effects.dehaze = -0.5),
        ("Dehaze +50", |r| r.effects.dehaze = 0.5),
        ("Contrast +50 & Clarity +50", |r| {
            r.contrast = 0.5;
            r.effects.clarity = 0.5;
        }),
    ];
    for (name, edit) in cases {
        let mut r = base.clone();
        edit(&mut r);
        let valid = r.checked().unwrap();
        let a = crate::develop::render(&clean, &valid, 256, Cancel::NEVER).unwrap();
        let b = crate::develop::render(&with_holder, &valid, 256, Cancel::NEVER).unwrap();
        assert_eq!(a.pixels.len(), b.pixels.len());
        let mean_diff: f32 = a
            .pixels
            .iter()
            .zip(&b.pixels)
            .map(|(p, q)| {
                (p[0] - q[0])
                    .abs()
                    .max((p[1] - q[1]).abs())
                    .max((p[2] - q[2]).abs())
            })
            .sum::<f32>()
            / a.pixels.len() as f32;
        assert!(
            mean_diff < 0.02,
            "{name}: cropped-out film holder shifted render (mean diff {mean_diff:.4})"
        );
    }
    // Rendering through a shared PreviewRenderer (StageCache) before and after cropping
    // must invalidate the cached measures rather than reusing the uncropped holder's.
    let mut renderer = crate::develop::PreviewRenderer::default();
    let uncropped = Recipe {
        shadows: 0.5,
        crop: [0., 0., 1., 1.],
        ..base.clone()
    };
    let cropped = Recipe {
        shadows: 0.5,
        ..base
    };
    let _ = renderer
        .render(&with_holder, &uncropped, 256, None, Cancel::NEVER)
        .unwrap();
    let cached_cropped = renderer
        .render(&with_holder, &cropped, 256, None, Cancel::NEVER)
        .unwrap();
    let fresh_clean =
        crate::develop::render(&clean, &cropped.checked().unwrap(), 256, Cancel::NEVER).unwrap();
    let diff: f32 = cached_cropped
        .pixels
        .iter()
        .zip(&fresh_clean.pixels)
        .map(|(p, q)| {
            (p[0] - q[0])
                .abs()
                .max((p[1] - q[1]).abs())
                .max((p[2] - q[2]).abs())
        })
        .sum::<f32>()
        / fresh_clean.pixels.len() as f32;
    assert!(
        diff < 0.02,
        "cached measures stayed stale after cropping out holder (mean diff {diff:.4})"
    );
}

/// While the Crop tool displays the full uncropped scan, `MeasureCrop` keeps measuring
/// inside the active crop so entering or leaving the Crop tool does not shift tone.
#[test]
fn measure_crop_keeps_negative_tone_steady_in_crop_tool() {
    let (w, h) = (160u32, 120u32);
    let with_holder = image(w, h, |x, y| {
        if x < 16 || x >= w - 16 || y < 12 || y >= h - 12 {
            [0.0005; 3]
        } else {
            let u = (x as f32 / (w - 1) as f32).clamp(0., 1.);
            let v = (y as f32 / (h - 1) as f32).clamp(0., 1.);
            let l = 10f32.powf(-1.8 + 1.75 * (0.75 * u + 0.25 * v));
            COLOUR.scan([l, l * 0.9, l * 0.8])
        }
    });
    let crop = [0.1, 0.1, 0.9, 0.9];
    let cropped_recipe = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        crop,
        shadows: 0.5,
        sharpening: 0.,
        effects: crate::model::effects::Effects {
            dehaze: 0.5,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut crop_tool_recipe = cropped_recipe.clone();
    crop_tool_recipe.crop = [0., 0., 1., 1.];
    crop_tool_recipe.constrain_crop = false;

    let mut renderer = crate::develop::PreviewRenderer::default();
    let normal = renderer
        .render(&with_holder, &cropped_recipe, 0, None, Cancel::NEVER)
        .unwrap();
    let without_override = renderer
        .render(&with_holder, &crop_tool_recipe, 0, None, Cancel::NEVER)
        .unwrap();
    renderer.set_measure_crop(Some(crate::develop::MeasureCrop {
        crop,
        constrain_crop: cropped_recipe.constrain_crop,
    }));
    let in_crop_tool = renderer
        .render(&with_holder, &crop_tool_recipe, 0, None, Cancel::NEVER)
        .unwrap();

    // Without MeasureCrop the uncropped holder shifts tone; with it every pixel inside
    // the active crop matches the normal cropped view without a tone jump.
    assert_eq!((in_crop_tool.width, in_crop_tool.height), (w, h));
    assert_eq!((normal.width, normal.height), (128, 96));
    let mut max_diff_without = 0f32;
    let mut max_diff_with = 0f32;
    for y in 0..normal.height {
        for x in 0..normal.width {
            let a = normal.pixels[(y * normal.width + x) as usize];
            let idx = ((y + 12) * in_crop_tool.width + (x + 16)) as usize;
            let b_without = without_override.pixels[idx];
            let b_with = in_crop_tool.pixels[idx];
            for c in 0..3 {
                max_diff_without = max_diff_without.max((a[c] - b_without[c]).abs());
                max_diff_with = max_diff_with.max((a[c] - b_with[c]).abs());
            }
        }
    }
    assert!(
        max_diff_without > 0.05,
        "test setup must show a tone jump without MeasureCrop (got {max_diff_without:.6})"
    );
    assert!(
        max_diff_with < 1e-5,
        "Crop tool shifted negative tone inside active crop (max diff {max_diff_with:.6})"
    );
}

/// Switching the Transform panel off must make `ColorSpread::for_recipe` sample the
/// untransformed frame, matching what renders.
#[test]
fn color_spread_respects_switched_off_transform_panel() {
    use crate::model::panels::{Panel, PanelState};
    let (w, h) = (120u32, 90u32);
    let scan = image(w, h, |x, y| {
        let u = x as f32 / (w - 1) as f32;
        let v = y as f32 / (h - 1) as f32;
        let scene = if v < 0.35 {
            [0.8, 0.2, 0.1]
        } else {
            [0.1 + 0.3 * u, 0.5, 0.7]
        };
        COLOUR.scan(scene)
    });
    let base = Recipe {
        negative: Some(COLOUR.conversion(FilmType::Colour)),
        ..Default::default()
    };
    let mut transformed_on = base.clone();
    transformed_on.transform.vertical = 0.6;
    let mut transformed_off = transformed_on.clone();
    transformed_off
        .panels
        .set(Panel::Transform, PanelState::Off);

    let spread_base = crate::develop::ColorSpread::for_recipe(&scan, &base);
    let spread_on = crate::develop::ColorSpread::for_recipe(&scan, &transformed_on);
    let spread_off = crate::develop::ColorSpread::for_recipe(&scan, &transformed_off);
    assert_ne!(spread_base, spread_on, "active transform changes spread");
    assert_eq!(
        spread_base, spread_off,
        "switched-off Transform panel must match the untransformed frame"
    );
}

/// A small neutral specular on a colour negative, denser than the frame's dense
/// percentile, isn't the frame's white: the dense end's neutral is brought back to the
/// percentile's level, so it leaves the midtones as it does on black & white film. The
/// review's case: a 0.4% specular among warm and cool highlights set the dense end
/// half again as dense and took the colour frame's midtones down 1.65 stops.
#[test]
fn a_neutral_specular_is_not_a_colour_negatives_white() {
    let lo = [0.1f32, 0.2, 0.3];
    let at = |t: [f32; 3]| -> [f32; 3] { std::array::from_fn(|c| lo[c] + t[c]) };
    let mut blocks = Vec::new();
    blocks.extend(std::iter::repeat_n(at([0.; 3]), 300));
    blocks.extend(std::iter::repeat_n(at([0.6; 3]), 600));
    for i in 0..96 {
        blocks.push(at(match i % 2 {
            0 => [1.03, 1., 0.97],
            _ => [0.97, 1., 1.03],
        }));
    }
    blocks.extend(std::iter::repeat_n(at([1.6; 3]), 4));
    let (thin, dense) = colour_ends(&blocks);
    let hi = percentiles(&blocks, 1. - AUTO_PERCENTILE);
    assert!((0..3).all(|c| (thin[c] - lo[c]).abs() < 1e-6), "{thin:?}");
    // Its level between the thin end and the percentiles, on average over the
    // channels: 1 at the percentiles' own.
    let level = (0..3)
        .map(|c| (dense[c] - lo[c]) / (hi[c] - lo[c]))
        .sum::<f32>()
        / 3.;
    assert!(
        (0.95..=1.001).contains(&level),
        "{dense:?} against {hi:?}: {level}"
    );
}

/// A thin colour frame whose near-neutral highlights sit only a little above its thin
/// end, thinner than its coloured ones, keeps the narrowest range in every channel, so
/// Auto levels it as it levels the same frame on black & white film. The review's case:
/// the neutral, 0.044 above the thin end, was taken as the dense end, and the frame
/// refused as too flat.
#[test]
fn a_thin_colour_frames_neutral_keeps_the_narrowest_range() {
    let mut blocks = Vec::new();
    blocks.extend(std::iter::repeat_n([0.5f32; 3], 470));
    blocks.extend(std::iter::repeat_n([0.544f32; 3], 500));
    for c in 0..3 {
        let mut coloured = [0.5f32; 3];
        coloured[c] = 0.58;
        blocks.extend(std::iter::repeat_n(coloured, 10));
    }
    let (thin, dense) = colour_ends(&blocks);
    assert!(
        (0..3).all(|c| dense[c] - thin[c] >= MIN_DENSITY_RANGE),
        "{thin:?} {dense:?}"
    );
}

/// Auto's levels at the narrowest range are valid with or without a base picked: a
/// channel whose range only just reaches it rounded under it as `f32`s, and Auto
/// failed with "Invalid film density range" unless a base was picked first.
#[test]
fn auto_levels_at_the_narrowest_range_are_valid_without_a_base() {
    let frame = image(300, 200, |x, _| match x < 150 {
        true => [10f32.powf(-1.), 10f32.powf(-0.2), 10f32.powf(-0.2)],
        false => [10f32.powf(-1.051), 10f32.powf(-2.2), 10f32.powf(-2.2)],
    });
    let r = unlevelled(&COLOUR, FilmType::Colour, false);
    auto(&frame, &r).conversion.validate().unwrap();
    let dark = image(300, 200, |x, _| match x < 150 {
        true => [10f32.powf(-0.2); 3],
        false => [10f32.powf(-0.2501); 3],
    });
    let r = Recipe {
        camera_exposure: -2.,
        ..unlevelled(&BLACK_WHITE, FilmType::BlackWhite, false)
    };
    auto(&dark, &r).conversion.validate().unwrap();
}

/// A dark scan whose film all sits below the unlit floor is levelled from all of it,
/// a pinhole letting more light through or not: one lit block isn't the frame. The
/// review's case: an 8 × 8 pinhole left Auto one block, and it refused the frame as
/// too flat.
#[test]
fn a_pinhole_in_a_dark_scan_leaves_auto_its_frame() {
    let ramp = |x: u32| [0.0002 * 10f32.powf(1.2 * x as f32 / 299.); 3];
    let r = unlevelled(&BLACK_WHITE, FilmType::BlackWhite, false);
    let plain = auto(&image(300, 200, |x, _| ramp(x)), &r).conversion;
    let pinhole = image(300, 200, |x, y| {
        match (100..108).contains(&x) && (100..108).contains(&y) {
            true => [0.005; 3],
            false => ramp(x),
        }
    });
    let pierced = auto(&pinhole, &r).conversion;
    assert!(
        close_levels(&plain, &pierced),
        "{pierced:?} against {plain:?}"
    );
    // A crop of under ten blocks, none of them lit: all of them, not none.
    let small = image(12, 12, |x, _| {
        [0.0002 * 10f32.powf(1.2 * x as f32 / 11.); 3]
    });
    auto(&small, &r).conversion.validate().unwrap();
}

fn close_levels(a: &NegativeConversion, b: &NegativeConversion) -> bool {
    (0..3).all(|c| (a.dmin[c] - b.dmin[c]).abs() < 0.02 && (a.dmax[c] - b.dmax[c]).abs() < 0.02)
}

/// The samples a scanner stores of film letting through light `t` (in sRGB's
/// primaries, its white at 1): linear light, scaled so the clear base doesn't clip.
fn stored(t: [f32; 3]) -> [f32; 3] {
    t.map(|v| 0.7 * v)
}

/// A rendered scan of `film`'s negative of `scene`, 300 × 200, holding its light as
/// linear samples ([`stored`]) and decoded as a scan SilverFast declares linear is:
/// as that light (`linear`), as this release decodes it, or through sRGB's curve, as
/// earlier releases did. Decoded as a rendered file is, to its pseudo-scene.
fn linear_scan(film: &Film, scene: impl Fn(u32, u32) -> [f32; 3], linear: bool) -> CameraImage {
    use crate::camera_profiles::RGB_TO_PRO;
    use crate::color::{mul, srgb_decode};
    let mut im = image(300, 200, |x, y| {
        let s = stored(film.scan(scene(x, y)));
        let decoded = match linear {
            true => s,
            false => s.map(srgb_decode),
        };
        mul(RGB_TO_PRO, decoded)
    });
    im.metadata.source = crate::camera_data::Source::Rendered;
    im.metadata.linear_scan = linear;
    crate::develop::rendered::to_scene(im)
}

/// The value film of density `d` above `base` (decoded values of the earlier
/// decode) decodes to now: the samples it was decoded from, decoded as linear light,
/// in the pseudo-scene.
fn decoded_now(base: [f32; 3], d: [f32; 3]) -> [f32; 3] {
    use crate::camera_profiles::{PRO_TO_RGB, RGB_TO_PRO};
    use crate::color::{mul, srgb_encode};
    let then: [f32; 3] = std::array::from_fn(|c| base[c] * 10f32.powf(-d[c]));
    let samples = mul(PRO_TO_RGB, then).map(srgb_encode);
    crate::develop::rendered::scene_from_rendered(mul(RGB_TO_PRO, samples))
}

/// A conversion an earlier release measured on a linear scan, in its decode through
/// sRGB's curve, renders on the linear decode with the same film black and the same
/// film white, and with Auto's middle grey within three quarters of a stop of where
/// it was (brighter: the linear decode's density range is shorter). Its saved levels
/// read as they are would render the frame almost black.
#[test]
fn a_conversion_saved_before_renders_its_film_alike_on_the_linear_decode() {
    for (film, kind) in [
        (&COLOUR, FilmType::Colour),
        (&BLACK_WHITE, FilmType::BlackWhite),
    ] {
        let then = linear_scan(film, auto_scene(kind == FilmType::Colour), false);
        let now = linear_scan(film, auto_scene(kind == FilmType::Colour), true);
        let saved = auto(&then, &unlevelled(film, kind, false)).conversion;
        assert_eq!(saved.decode, crate::model::negative::ScanDecode::Earlier);
        let r = Recipe {
            negative: Some(saved.clone()),
            ..Default::default()
        };
        let inversion = Inversion::of(&r, &now.metadata).unwrap();
        let black = inversion.apply(decoded_now(saved.base, saved.dmin));
        assert!(black.iter().all(|v| *v < 2e-3), "{kind:?}: {black:?}");
        let white = inversion.apply(decoded_now(saved.base, saved.dmax));
        assert!(
            white.iter().all(|v| (v - 1.).abs() < 0.01),
            "{kind:?}: {white:?}"
        );
        // Middle grey, at the frame's texture.
        let at = |im: &CameraImage, inversion: &Inversion| {
            inversion.apply(im.pixels[(100 * 300 + 150) as usize])
        };
        let was = at(&then, &Inversion::of(&r, &then.metadata).unwrap());
        let is = at(&now, &inversion);
        for c in 0..3 {
            assert!(
                (is[c] / was[c]).log2().abs() < 0.75,
                "{kind:?}: {was:?} -> {is:?}"
            );
        }
        // Read as they are, the old levels lie far denser than the linear decode's
        // film: the frame renders black.
        let as_saved = Inversion::new(&saved, true);
        assert!(at(&now, &as_saved).iter().all(|v| *v < 0.01), "{kind:?}");
    }
}

/// Auto on a conversion saved before, its base picked in the earlier decode, measures
/// in the linear decode on that base carried into it: the conversion Auto gives the
/// base picked on the linear decode, and its result is marked as of that decode.
/// The picker reads the same base there as the saved one carried.
#[test]
fn auto_carries_a_base_picked_before_into_the_linear_decode() {
    use crate::model::negative::ScanDecode;
    let scene = auto_scene(true);
    let then = linear_scan(&COLOUR, &scene, false);
    let now = linear_scan(&COLOUR, &scene, true);
    // The base as each decode reads the clear film.
    let clear = |im: &CameraImage| {
        let rebate = linear_scan(&COLOUR, |_, _| [0.; 3], im.metadata.linear_scan);
        let v = transmitted(rebate.pixels[0], true);
        let n = NegativeConversion::new(FilmType::Colour).for_photo(&rebate.metadata);
        (n.with_base(v, MID_GREY), v)
    };
    let (picked_then, base_then) = clear(&then);
    let (picked_now, base_now) = clear(&now);
    assert_eq!(picked_then.decode, ScanDecode::Earlier);
    let carried = picked_then.for_photo(&now.metadata);
    assert!(
        relative_error(carried.base, base_now) < 1e-4,
        "{carried:?} {base_now:?}"
    );
    assert!(relative_error(base_then, base_now) > 0.05);
    let measure = |n: NegativeConversion| {
        auto(
            &now,
            &Recipe {
                negative: Some(n),
                ..Default::default()
            },
        )
        .conversion
    };
    let from_saved = measure(picked_then);
    let from_now = measure(picked_now);
    assert_eq!(from_saved.decode, ScanDecode::Current);
    assert!(relative_error(from_saved.base, from_now.base) < 1e-4);
    assert!(
        (0..3).all(|c| (from_saved.dmax[c] - from_now.dmax[c]).abs() < 1e-3),
        "{from_saved:?} {from_now:?}"
    );
}
