//! The per-pixel stages: tone, the color mixer and color grading, then the finish into sRGB.
use super::*;
use crate::develop::effects::EffectsRendering;

/// A pixel's mask adjustments, local curves/grading and the render's constants for them.
#[derive(Clone, Copy)]
pub(crate) struct Local<'a> {
    pub(crate) delta: &'a LocalDelta,
    pub(crate) math: &'a LocalMath,
    /// The light of the masks that have one of their own.
    pub(crate) light: Option<PixelLight>,
    pub(crate) hdr_hue: Option<local::HdrHueDelta>,
    pub(crate) finish: Option<(&'a MaskWeights, usize)>,
    /// The weights of masks with Point Color swatches of their own, and the pixel.
    pub(crate) points: Option<(&'a MaskWeights, usize)>,
}
pub(super) fn process_pixel(
    p: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    camera: Camera,
    pos: [f32; 2],
    local: Option<Local>,
) -> [f32; 3] {
    process_pixel_at(p, r, lut, camera, pos, local, None)
}
pub(super) fn process_pixel_at(
    p: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    camera: Camera,
    pos: [f32; 2],
    local: Option<Local>,
    vignette_pos: Option<[f32; 2]>,
) -> [f32; 3] {
    let (scene, clarity_lums) = scene_input(p, r, lut, camera, local);
    if lut.output == PixelOutput::SceneInput {
        return scene;
    }
    let scene = if lut.output == PixelOutput::AutoBasis {
        auto_basis(scene, r, lut)
    } else {
        scene_stage(scene, clarity_lums, r, lut, pos, local, vignette_pos)
    };
    if lut.output == PixelOutput::SceneOutput {
        return scene;
    }
    if let Some(hdr) = &lut.hdr {
        return hdr.finish(scene, r, lut, local, vignette_pos);
    }
    if lut.output == PixelOutput::MixerInput && !lut.rendered_tone && !r.hdr.is_active() {
        return profile_hsl_input(scene, r, lut);
    }
    let rgb = profile_stage(scene, r, lut, vignette_pos);
    color_stage(rgb, r, lut, local)
}
/// Point-wise per-pixel development for 3D `.cube` LUT baking: runs S1–S4 and the
/// full color, curve, look, and grading stages without spatial neighborhoods (no
/// spatial Laplacian base, Clarity, Dehaze, or masks).
pub(crate) fn process_pixel_pointwise(
    p: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    camera: Camera,
) -> [f32; 3] {
    let (scene, [lum, _]) = scene_input(p, r, lut, camera, None);
    let gain = lut.local.as_ref().map_or(1., |map| map.point_gain(lum));
    let scene = lut.scene.global.apply(scene.map(|v| v * gain));
    let rgb = profile_stage(scene, r, lut, None);
    color_stage(rgb, r, lut, None)
}
/// Camera sample to linear display RGB after the camera profile's look and tone curve,
/// through the scene stages S1–S4 (see `docs/scene-tone-stage.md`).
pub(super) fn tone_stage(
    p: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    camera: Camera,
    pos: [f32; 2],
    local: Option<Local>,
) -> [f32; 3] {
    let (scene, clarity_lums) = scene_input(p, r, lut, camera, local);
    profile_stage(
        scene_stage(scene, clarity_lums, r, lut, pos, local, None),
        r,
        lut,
        None,
    )
}
/// S1/S2 output and the fine luminance on the measurement map's pre-mask basis.
/// Mask color and Exposure change the rendered pixel, but must not become detail
/// relative to a map (Clarity blur or Shadows/Highlights local Laplacian base) that
/// was measured before those mask adjustments.
fn scene_input(
    p: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    camera: Camera,
    local: Option<Local>,
) -> ([f32; 3], [f32; 2]) {
    let color = scene_color(p, r, lut, camera, local);
    let scene = exposure_stage(color, lut, local);
    let clarity_scene = if lut.local.is_some()
        && local.is_some_and(|l| {
            l.light.is_some()
                || local::uses(
                    l.delta,
                    &[
                        slot::TEMPERATURE,
                        slot::TINT,
                        slot::EXPOSURE,
                        slot::COLOR,
                        slot::COLOR + 1,
                        slot::COLOR + 2,
                    ],
                )
        }) {
        let color = if local.is_some_and(|l| {
            l.light.is_some() || local::uses(l.delta, &[slot::TEMPERATURE, slot::TINT])
        }) {
            scene_color(p, r, lut, camera, None)
        } else {
            color
        };
        exposure_stage(color, lut, None)
    } else {
        scene
    };
    (
        scene,
        [
            crate::develop::scene_tone::luminance(clarity_scene),
            crate::develop::clarity::l255(clarity_scene),
        ],
    )
}
/// S1: a camera sample's scene color: a scanned negative's conversion to a positive
/// (`develop::negative`), white balance (a mask's too), the profile's matrix and
/// HueSatMap, and Camera Calibration. Linear, sRGB primaries.
pub(super) fn scene_color(
    p: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    camera: Camera,
    local: Option<Local>,
) -> [f32; 3] {
    let p = camera.negative.as_ref().map_or(p, |n| n.apply(p));
    let wb = local.map_or([1.; 3], |l| l.math.white_balance_gain(l.delta));
    // Not `min`, which would turn a NaN sample into the clip.
    let held = |c: usize| {
        if p[c] > camera.clip[c] {
            camera.clip[c]
        } else {
            p[c]
        }
    };
    if let Some(PixelLight { coverage, light }) = local.and_then(|l| l.light) {
        // The photo's white balance over what the masks' lights leave of the pixel.
        let rest = 1. - coverage;
        let sample = std::array::from_fn(|c| held(c) * wb[c]);
        let photo = mul(camera.matrix, std::array::from_fn(|c| sample[c] * r.wb[c]));
        let lit = mul(light.camera, sample);
        let rgb = std::array::from_fn(|c| rest * photo[c] + lit[c]);
        let color = r.profile.as_ref().map_or(rgb, |profile| {
            let weight = rest * profile.weight(r.temperature) + light.hue_weight;
            profile.table_color(rgb, weight, camera.open_gamut_clamp)
        });
        return lut.calibration.apply(color);
    }
    let p = std::array::from_fn(|c| held(c) * r.wb[c] * wb[c]);
    let color = r.profile.as_ref().map_or_else(
        || mul(camera.matrix, p),
        |profile| {
            profile.camera_color_with_clamp(
                p,
                camera.matrix,
                r.temperature,
                camera.open_gamut_clamp,
            )
        },
    );
    lut.calibration.apply(color)
}
/// S2: Exposure (a mask's and its color too), in linear Rec.2020. Returns linear
/// ProPhoto RGB, unclamped: the scene tone stage's input. The black point is the scene
/// tone stage's, as Camera Raw's does not follow the camera's baseline exposure.
pub(super) fn exposure_stage(color: [f32; 3], lut: &CurveSet, local: Option<Local>) -> [f32; 3] {
    let exposure = local.map_or(0., |l| l.delta[slot::EXPOSURE]);
    let mut rgb = mul(TO_2020, color).map(|v| v * lut.exposure_gain * exposure.exp2());
    if let Some(l) = local {
        let strength = match lut.hdr {
            Some(_) => local::color_hdr_strength(rgb),
            None => 1.,
        };
        for (c, v) in rgb.iter_mut().enumerate() {
            *v *= (l.delta[slot::COLOR + c] * strength).exp2();
        }
    }
    mul(crate::camera_profiles::RGB_TO_PRO, mul(FROM_2020, rgb))
}
/// S3: the scene tone stage, on linear ProPhoto RGB, unclamped: Shadows, Highlights and
/// Clarity as a gain from the photo's map at sample position `pos`, then Dehaze (with the
/// photo's haze at `pos`) and the global curves. When SDR Highlight Priority post-crop
/// vignette is active, Dehaze runs before Highlight Priority, which then feeds Shadows,
/// Highlights, Clarity and the global white/black curves (matching Camera Raw 19.0.1).
pub(super) fn scene_stage(
    pro: [f32; 3],
    [clarity_lum, clarity_l255]: [f32; 2],
    r: &Recipe,
    lut: &CurveSet,
    pos: [f32; 2],
    local: Option<Local>,
    vignette_pos: Option<[f32; 2]>,
) -> [f32; 3] {
    let hp_vignette = lut
        .vignette
        .filter(|v| v.style == crate::model::effects::VignetteStyle::HighlightPriority)
        .zip(vignette_pos);
    let local_delta = local.map(|l| l.delta);
    let sliders = local
        .filter(|l| local::uses(l.delta, &[slot::SHADOWS, slot::HIGHLIGHTS, slot::CLARITY]))
        .map(|l| {
            [
                r.shadows + l.delta[slot::SHADOWS],
                r.highlights + l.delta[slot::HIGHLIGHTS],
                r.effects.clarity + l.delta[slot::CLARITY],
            ]
        });
    let mask_clarity = local.map_or(0., |l| l.delta[slot::CLARITY]);
    let apply_post_neg = |toned: [f32; 3]| -> [f32; 3] {
        match &lut.local {
            Some(map) => {
                let g = map.post_neg_clarity_gain(
                    pos[0],
                    pos[1],
                    clarity_l255,
                    mask_clarity,
                    &lut.scene.global,
                );
                if g == 1. { toned } else { toned.map(|v| v * g) }
            }
            None => toned,
        }
    };
    if let Some((v, [nx, ny])) = hp_vignette {
        let (q, mask) = v.radial(nx, ny);
        if v.amount < 0. {
            let g_hp = if v.highlights > 0. {
                let dehazed = lut.scene.apply_dehaze(pro, pos, 1., local_delta);
                v.darkening_gain_for(dehazed, q, mask, lut.vignette_white)
            } else {
                v.darkening_gain(q, mask)
            };
            let lum_hp = clarity_lum * g_hp;
            let gain = match &lut.local {
                Some(map) => match sliders {
                    Some(sliders) => {
                        map.gain_with_vignetted(pos[0], pos[1], clarity_lum, lum_hp, sliders)
                    }
                    None => map.gain_vignetted(pos[0], pos[1], clarity_lum, lum_hp),
                },
                None => 1.,
            };
            // Run Dehaze before applying `g_hp` so Dehaze's dark-floor ramp evaluates the
            // unvignetted luminance (strictly matching Dehaze-before-HP) and the unvignetted
            // centre (`g_hp == 1`) stays bit-identical to `vignette == 0`.
            let dehazed = lut
                .scene
                .apply_dehaze(pro.map(|c| c * gain), pos, gain, local_delta);
            let hp = dehazed.map(|c| c * g_hp);
            return apply_post_neg(lut.scene.apply_global(hp, local_delta));
        }
        let opacity = v.lightening_opacity(mask);
        let lum_hp = clarity_lum + (lut.vignette_white - clarity_lum) * opacity;
        let gain = match &lut.local {
            Some(map) => match sliders {
                Some(sliders) => {
                    map.gain_with_vignetted(pos[0], pos[1], clarity_lum, lum_hp, sliders)
                }
                None => map.gain_vignetted(pos[0], pos[1], clarity_lum, lum_hp),
            },
            None => 1.,
        };
        let dehazed = lut
            .scene
            .apply_dehaze(pro.map(|c| c * gain), pos, gain, local_delta);
        let white = lut.vignette_white * gain;
        let hp = dehazed.map(|c| c + (white - c) * opacity);
        return apply_post_neg(lut.scene.apply_global(hp, local_delta));
    }
    let gain = match &lut.local {
        Some(map) => match sliders {
            Some(sliders) => {
                map.gain_with_vignetted(pos[0], pos[1], clarity_lum, clarity_lum, sliders)
            }
            None => map.gain_vignetted(pos[0], pos[1], clarity_lum, clarity_lum),
        },
        None => 1.,
    };
    apply_post_neg(
        lut.scene
            .apply(pro.map(|v| v * gain), pos, gain, local_delta),
    )
}
/// In place of S3 for Auto tone's measurement (`PixelOutput::AutoBasis`): the DNG SDK's
/// exposure ramp at its default Shadows, with its black at 0.0015 × 2^exposure (none
/// under a profile whose DefaultBlackRender is None, or for a print), as RAWmakase
/// rendered the default before the scene tone stage.
fn auto_basis(pro: [f32; 3], r: &Recipe, lut: &CurveSet) -> [f32; 3] {
    let black = match r.profile.as_ref().map(|p| p.black_render()) {
        _ if lut.print => 0.,
        Some(crate::camera_profiles::BlackRender::None) => 0.,
        _ => 0.0015 * (r.exposure + r.camera_exposure).exp2(),
    };
    let black = black.clamp(0., 0.5);
    let slope = 1. / (1. - black);
    let radius = (0.5 * black).min(1. / 16. / slope);
    let q = if radius > 0. {
        slope / (4. * radius)
    } else {
        0.
    };
    // The ramp ran on Rec.2020 channels.
    let wide = mul(TO_2020, mul(crate::camera_profiles::PRO_TO_RGB, pro)).map(|x| {
        if x <= black - radius {
            0.
        } else if x >= black + radius {
            (x - black) * slope
        } else {
            q * (x - (black - radius)).powi(2)
        }
    });
    mul(crate::camera_profiles::RGB_TO_PRO, mul(FROM_2020, wide))
}
/// S4: RAW SDR Saturation, the profile's look tables, RAW SDR Vibrance, RAW SDR HSL,
/// Color Priority post-crop vignette (when active) and the profile's tone curve, from
/// linear ProPhoto RGB to linear sRGB-primaries display RGB. Without a profile, a
/// scene-referred shoulder anchored at 18% middle gray, on luminance. A print
/// ([`CurveSet::print`]) gets neither curve.
pub(super) fn profile_stage(
    pro: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    vignette_pos: Option<[f32; 2]>,
) -> [f32; 3] {
    let pro = crate::develop::color_mixer::apply_raw_saturation(pro, lut.raw_saturation);
    let cp_vignette = lut
        .vignette
        .filter(|v| v.style == crate::model::effects::VignetteStyle::ColorPriority)
        .zip(vignette_pos);
    let between = |p: [f32; 3]| {
        let p = lut.raw_vibrance.as_ref().map_or(p, |v| v.apply(p));
        let p = lut.raw_hsl.as_ref().map_or(p, |h| h.apply(p));
        match cp_vignette {
            Some((v, [nx, ny])) => {
                let (q, mask) = v.radial(nx, ny);
                v.apply_linear(p, q, mask, 1.0)
            }
            None => p,
        }
    };
    match &r.profile {
        Some(profile) if lut.print => profile.finish_without_tone(pro, between),
        Some(profile) if lut.rendered_tone => profile.finish_rendered_with(pro, between),
        Some(profile) => profile.finish_with(pro, between),
        // Held to 0–1 as `finish_without_tone` holds it, so a print renders as through
        // the camera matrix's profile.
        None if lut.print => mul(
            crate::camera_profiles::PRO_TO_RGB,
            between(pro).map(|v| v.clamp(0., 1.)),
        ),
        None => {
            let rgb = mul(crate::camera_profiles::PRO_TO_RGB, between(pro));
            let y = crate::color::luminance(rgb).max(1e-8);
            let x = y.max(0.);
            rgb.map(|v| v * (x / (x + 0.82)) / y)
        }
    }
}
/// Linear ProPhoto RGB entering RAW SDR HSL: after RAW SDR Saturation, the
/// profile's look tables and RAW SDR Vibrance, before
/// [`crate::develop::color_mixer::RawHsl`] and the profile's tone curve, so the
/// Targeted Adjustment Tool reads the color HSL actually sees even after a
/// strong HSL hue or saturation edit.
fn profile_hsl_input(pro: [f32; 3], r: &Recipe, lut: &CurveSet) -> [f32; 3] {
    let pro = crate::develop::color_mixer::apply_raw_saturation(pro, lut.raw_saturation);
    let mut input = pro;
    let mut capture = |p: [f32; 3]| {
        let p = lut.raw_vibrance.as_ref().map_or(p, |v| v.apply(p));
        input = p;
        p
    };
    match &r.profile {
        Some(profile) => {
            let _ = profile.finish_without_tone(pro, capture);
        }
        None => {
            let _ = capture(pro);
        }
    }
    input
}
/// The tone curves, the color mixer and Point Color: linear display RGB as Point
/// Color leaves it, and Visualize Range's selection.
fn mixer_stage(
    rgb: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    local: Option<&LocalDelta>,
) -> crate::develop::point_color::Rendered {
    let sampled = |color| crate::develop::point_color::Rendered {
        color,
        selection: None,
    };
    if lut.output == PixelOutput::CurveInput {
        return sampled(curve_input(rgb, r, lut, local));
    }
    let rgb = apply_reference_curves(rgb, r, lut, local);
    // Lightroom grades after the tone curves: a faded point curve changes which tones
    // count as shadows. The measured color mixer, after the tone curves, matches
    // Lightroom references with point curves.
    if lut.output == PixelOutput::MixerInput {
        return sampled(mul(crate::camera_profiles::RGB_TO_PRO, rgb));
    }
    let rgb = lut.mixer.as_ref().map_or(rgb, |m| m.apply(rgb));
    // Point Color works where the mixer does, in HSV of linear ProPhoto RGB.
    match &lut.point_colors {
        Some(p) => {
            let out = p.render_prophoto(mul(crate::camera_profiles::RGB_TO_PRO, rgb));
            crate::develop::point_color::Rendered {
                color: mul(crate::camera_profiles::PRO_TO_RGB, out.color),
                selection: out.selection,
            }
        }
        None => crate::develop::point_color::Rendered {
            color: rgb,
            selection: None,
        },
    }
}
/// Basic curves, point curves, color controls, local mask curves and output encoding.
pub(super) fn color_stage(
    rgb: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    local: Option<Local>,
) -> [f32; 3] {
    let local_delta = local.map(|l| l.delta);
    let mixed = mixer_stage(rgb, r, lut, local_delta);
    let rgb = mixed.color;
    match lut.output {
        PixelOutput::PointColor => return mul(crate::camera_profiles::RGB_TO_PRO, rgb),
        PixelOutput::CurveInput | PixelOutput::MixerInput => return rgb,
        PixelOutput::Display
        | PixelOutput::DisplayLinearRec2020
        | PixelOutput::LocalCurveInput
        | PixelOutput::MaskPointColor
        | PixelOutput::ColorInput
        | PixelOutput::AutoBasis => {}
        PixelOutput::SceneInput | PixelOutput::SceneOutput => {
            unreachable!("process_pixel returns the scene stage's taps")
        }
    }
    // The masks' own swatches follow the photo's, on the color those leave.
    let (rgb, selection) = match local.and_then(|l| l.points) {
        Some((weights, pixel)) => {
            let out = weights.apply_point_colors(pixel, rgb);
            (out.color, out.selection.or(mixed.selection))
        }
        None => (rgb, mixed.selection),
    };
    if lut.output == PixelOutput::MaskPointColor {
        return mul(crate::camera_profiles::RGB_TO_PRO, rgb);
    }
    if let Some(grid) = &lut.gray_grid {
        return black_white_stage(rgb, grid, r, lut, local, selection);
    }
    // A look's RGB table runs after the color mixer and before local
    // Hue/Saturation and color grading, matching Camera Raw (#1187, #1622).
    let rgb = lut.rgb_table.as_ref().map_or(rgb, |t| t.apply(rgb));
    let rgb =
        if let Some(d) = local_delta.filter(|d| d[slot::HUE] != 0. || d[slot::SATURATION] != 0.) {
            lab_to_srgb(local::hue_saturation(d, srgb_to_lab(rgb)))
        } else {
            rgb
        };
    let rgb = if let Some(d) = local_delta.filter(|d| d[slot::BLACKS] != 0.) {
        local::blacks_sdr(d[slot::BLACKS], rgb)
    } else {
        rgb
    };
    let rgb = lut.grade.as_ref().map_or(rgb, |g| g.apply(rgb));
    let rgb = mask_curves_and_grades(rgb, local);
    if lut.output == PixelOutput::LocalCurveInput {
        return mul(crate::camera_profiles::RGB_TO_PRO, rgb).map(|v| srgb_encode(v.clamp(0., 1.)));
    }
    let rgb = lut.sdr_rendition.as_ref().map_or(rgb, |t| t.apply(rgb));
    let mut lab = srgb_to_lab(rgb);
    if lut.output == PixelOutput::ColorInput {
        return lab;
    }
    if lut.color_adjustments {
        lab = adjust_color(lab, r);
    } else {
        // Identity color controls need no hue angle or trigonometry.
        lab[0] = lab[0].clamp(0., 1.);
    }
    let rgb = lab_to_srgb(lab);
    if lut.output == PixelOutput::DisplayLinearRec2020 {
        return crate::color::rec2020::srgb_to_rec2020(rgb);
    }
    let out = finish_color_in(rgb, lut.space);
    // Visualize Range grays what the swatch leaves out after every color control, so
    // none of them tints it.
    selection.map_or(out, |w| crate::develop::point_color::visualize(out, w))
}
/// Per-mask Point Curves and Color Grading in mask-list order, immediately after
/// global Color Grading and look split toning, before SDR rendition.
fn mask_curves_and_grades(rgb: [f32; 3], local: Option<Local>) -> [f32; 3] {
    match local.and_then(|l| l.finish) {
        Some((weights, pixel)) => weights.apply_curves_and_grades(pixel, rgb),
        None => rgb,
    }
}
/// The Oklab color controls after the measured mixer: the hue angle round trip and
/// Defringe, with the lightness clipped to 0–1.
fn adjust_color(mut lab: [f32; 3], r: &Recipe) -> [f32; 3] {
    // HSL, Saturation and Vibrance render in the measured color mixer; Defringe works
    // here, on the color's Oklab hue, as the black & white mix does.
    let chroma = lab[1].hypot(lab[2]);
    let hue = lab[2].atan2(lab[1]).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
    let angle = hue * std::f32::consts::TAU;
    lab[0] = lab[0].clamp(0., 1.);
    lab[1] = angle.cos() * chroma;
    lab[2] = angle.sin() * chroma;
    r.effects.defringe_color(lab, hue)
}
/// [`color_stage`]'s end for a black & white render. Camera Raw 18.7 converts the
/// color to gray first and then applies a look's RGB table, global color grading
/// and mask Color Grading to the gray, so a color table or grading tones it (#1187;
/// docs/color-mixer.md#black--white). The color the gray is mixed from has a
/// mask's Hue and Saturation and Defringe, as before.
fn black_white_stage(
    rgb: [f32; 3],
    grid: &[[f32; 3]],
    r: &Recipe,
    lut: &CurveSet,
    local: Option<Local>,
    selection: Option<f32>,
) -> [f32; 3] {
    let mut lab = srgb_to_lab(rgb);
    if let Some(d) = local.map(|l| l.delta) {
        lab = local::hue_saturation(d, lab);
    }
    if lut.output == PixelOutput::ColorInput {
        return lab;
    }
    let lab = adjust_color(lab, r);
    // Linear sRGB, so the gray's Oklab lightness is the cube root of its luminance.
    let gray = crate::develop::black_white::gray(grid, lab_to_srgb(lab)).clamp(0., 1.);
    let has_local_blacks = local.is_some_and(|l| l.delta[slot::BLACKS] != 0.);
    let has_local_finish = local.is_some_and(|l| l.finish.is_some());
    let lab = if lut.rgb_table.is_none()
        && lut.grade.is_none()
        && lut.sdr_rendition.is_none()
        && !has_local_blacks
        && !has_local_finish
    {
        if lut.output == PixelOutput::LocalCurveInput {
            return mul(crate::camera_profiles::RGB_TO_PRO, [gray; 3])
                .map(|v| srgb_encode(v.clamp(0., 1.)));
        }
        [gray.cbrt(), 0., 0.]
    } else {
        let rgb = lut
            .rgb_table
            .as_ref()
            .map_or([gray; 3], |t| t.apply([gray; 3]));
        let rgb = if let Some(d) = local.map(|l| l.delta).filter(|d| d[slot::BLACKS] != 0.) {
            local::blacks_sdr(d[slot::BLACKS], rgb)
        } else {
            rgb
        };
        let rgb = lut.grade.as_ref().map_or(rgb, |g| g.apply(rgb));
        let rgb = mask_curves_and_grades(rgb, local);
        if lut.output == PixelOutput::LocalCurveInput {
            return mul(crate::camera_profiles::RGB_TO_PRO, rgb)
                .map(|v| srgb_encode(v.clamp(0., 1.)));
        }
        let rgb = lut.sdr_rendition.as_ref().map_or(rgb, |t| t.apply(rgb));
        let mut lab = srgb_to_lab(rgb);
        lab[0] = lab[0].clamp(0., 1.);
        lab
    };
    let rgb = lab_to_srgb(lab);
    if lut.output == PixelOutput::DisplayLinearRec2020 {
        return crate::color::rec2020::srgb_to_rec2020(rgb);
    }
    let out = finish_color_in(rgb, lut.space);
    selection.map_or(out, |w| crate::develop::point_color::visualize(out, w))
}
/// The color stage's end, after the color controls and Defringe: each channel
/// clipped into sRGB on its own, as Camera Raw's conversion does
/// (docs/color-pipeline.md#out-of-gamut-colors). Returns encoded sRGB.
pub(super) fn finish_color(lab: [f32; 3]) -> [f32; 3] {
    finish_color_in(lab_to_srgb(lab), crate::color::OutputSpace::Srgb)
}
/// [`finish_color`] into `space` from unclipped linear sRGB: through `space`'s
/// matrix, each channel clipped to 0–1 there and encoded with its curve
/// (docs/color-pipeline.md#export-color-spaces).
pub(super) fn finish_color_in(rgb: [f32; 3], space: crate::color::OutputSpace) -> [f32; 3] {
    match space {
        crate::color::OutputSpace::Srgb => rgb.map(|v| srgb_encode(v.clamp(0., 1.)).clamp(0., 1.)),
        space => space.from_srgb_linear(rgb),
    }
}

/// What the per-pixel stage hands back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PixelOutput {
    /// The finished, encoded color.
    #[default]
    Display,
    /// Unclipped linear Rec. 2020 D65 right before output encoding: the common input
    /// for `display`-stage extension filters across sRGB, Adobe RGB, and ProPhoto exports.
    DisplayLinearRec2020,
    /// Linear ProPhoto RGB after the swatches already there: what Point Color's
    /// dropper samples.
    PointColor,
    /// Linear ProPhoto RGB after the photo's swatches and the masks': what a mask's own
    /// Point Color dropper samples, with the later masks' swatches left out of the
    /// recipe.
    MaskPointColor,
    /// The tone curves' input: each channel of encoded ProPhoto RGB after Contrast, a
    /// mask's tone and Levels, before the parametric and point curves. The Tone
    /// Curve's Targeted Adjustment Tool samples its luma, and its histogram counts it.
    CurveInput,
    /// Encoded ProPhoto RGB (`[0, 1]`) immediately after `apply_local_curves`: what a
    /// mask's point curve histogram and hover indicator read when later masks' curves
    /// are cleared.
    LocalCurveInput,
    /// Linear ProPhoto RGB where the color mixer works (before `RawHsl` and
    /// `ProfileToneCurve` on RAW SDR — including an HDR edit's SDR rendition
    /// sampled by `targeted_sample` — and after the tone curves on rendered SDR):
    /// what the Color Mixer's Targeted Adjustment Tool samples.
    MixerInput,
    /// Oklab where the color controls and the black & white mix take a color's hue
    /// to weigh their bands.
    ColorInput,
    /// Linear ProPhoto RGB entering the scene tone stage (S3): after white balance,
    /// the profile's matrix and HueSatMap, Calibration, Exposure and the black point.
    SceneInput,
    /// Linear ProPhoto RGB leaving the scene tone stage, before the profile's look and
    /// tone curve: where Camera Raw's renders of a linear-profile DNG compare.
    SceneOutput,
    /// The finished color with the DNG exposure ramp in place of the scene tone stage:
    /// the render Auto tone's fit measured (docs/tone-controls.md#auto), kept so Auto
    /// gives the same results.
    AutoBasis,
}
