//! Color conversions the pipeline shares: sRGB and Lab, Rec. 2020, hue weights and the profile matrix.
use super::*;

pub(crate) fn srgb_to_lab(p: [f32; 3]) -> [f32; 3] {
    let a = mul(
        [
            [0.41222146, 0.53633255, 0.051445995],
            [0.2119035, 0.6806995, 0.10739696],
            [0.08830246, 0.28171885, 0.6299787],
        ],
        p,
    )
    .map(f32::cbrt);
    mul(
        [
            [0.21045426, 0.7936178, -0.004072047],
            [1.9779985, -2.4285922, 0.4505937],
            [0.025904037, 0.78277177, -0.80867577],
        ],
        a,
    )
}
pub(crate) fn lab_to_srgb(p: [f32; 3]) -> [f32; 3] {
    let a = mul(
        [
            [1., 0.39633778, 0.21580376],
            [1., -0.105561346, -0.06385417],
            [1., -0.08948418, -1.2914855],
        ],
        p,
    )
    .map(|v| v * v * v);
    mul(
        [
            [4.0767417, -3.3077116, 0.23096994],
            [-1.268438, 2.6097574, -0.3413194],
            [-0.0041960863, -0.7034186, 1.7076147],
        ],
        a,
    )
}
pub(super) const TO_2020: [[f32; 3]; 3] = [
    [0.627404, 0.329283, 0.043313],
    [0.069097, 0.91954, 0.011362],
    [0.016391, 0.088013, 0.895595],
];
pub(super) const FROM_2020: [[f32; 3]; 3] = [
    [1.660491, -0.587641, -0.07285],
    [-0.12455, 1.1329, -0.008349],
    [-0.018151, -0.100579, 1.11873],
];
pub(crate) fn hue_weights(hue: f32) -> [f32; 8] {
    // Centers correspond to red, orange, yellow, green, cyan, blue, purple, magenta in Oklab.
    const CENTERS: [f32; 8] = [0.081, 0.151, 0.305, 0.395, 0.541, 0.733, 0.815, 0.912];
    let mut weights = [0.; 8];
    let hue = hue.rem_euclid(1.);
    for i in 0..8 {
        let left = CENTERS[i];
        let right = if i == 7 {
            CENTERS[0] + 1.
        } else {
            CENTERS[i + 1]
        };
        let h = if hue < left { hue + 1. } else { hue };
        if h >= left && h <= right {
            let t = (h - left) / (right - left);
            weights[i] = 1. - t;
            weights[(i + 1) % 8] = t;
            break;
        }
    }
    weights
}
/// What the camera stage does to a camera sample before the profile's tables: a
/// scanned negative's conversion to a positive, each channel held at most at `clip`,
/// then `matrix`, the profile's (`scene_color`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Camera {
    pub(crate) matrix: [[f32; 3]; 3],
    pub(crate) clip: [f32; 3],
    /// The film negative conversion, prepared for this photo (`develop::negative`).
    pub(crate) negative: Option<crate::develop::negative::Inversion>,
    /// Whether the hue-preserving gamut clamp applies, computed once per render:
    /// for a RAW whose profile asks for it
    /// ([`CameraProfile::uses_open_gamut_clamp`](crate::camera_profiles::CameraProfile::uses_open_gamut_clamp)).
    /// Never for a rendered file, which can carry a fitted look on RAWmakase
    /// Standard but has no inverted ColorMatrix to correct.
    pub(crate) open_gamut_clamp: bool,
}
/// No clip: `Camera::clip` for samples kept as they are.
pub(crate) const UNCLIPPED: f32 = f32::MAX;
/// The camera stage of `m` rendered with `r`. A rendered file's white balance is a
/// matrix and a clip of its own (`white_balance::rendered_white_balance`), before the
/// profile's matrix; a RAW's is `Recipe::wb`, unclipped.
pub(crate) fn camera_stage(m: &Metadata, r: &Recipe) -> Camera {
    let matrix = profile_matrix(m, r);
    let negative = crate::develop::negative::Inversion::of(r, m);
    let open_gamut_clamp = !m.is_rendered()
        && r.profile
            .as_deref()
            .is_some_and(crate::camera_profiles::CameraProfile::uses_open_gamut_clamp);
    if !m.is_rendered() {
        return Camera {
            matrix,
            clip: [UNCLIPPED; 3],
            negative,
            open_gamut_clamp,
        };
    }
    let wb = crate::model::white_balance::rendered_white_balance(
        r.incremental_temperature,
        r.incremental_tint,
    );
    Camera {
        matrix: crate::color::mul_matrix(matrix, wb.matrix),
        // Camera Raw 18.7 does not apply SDR's pre-matrix camera-white clip
        // (`CAMERA_WHITE_SCALE = 6`) to HDR rendered masters, keeping linear WB
        // gains up past 20× graphics white across warming, cooling, and
        // cool-magenta settings.
        clip: if r.hdr.is_active() {
            [UNCLIPPED; 3]
        } else {
            wb.clip.map(|c| c.min(UNCLIPPED))
        },
        negative,
        open_gamut_clamp,
    }
}
pub(crate) fn profile_matrix(m: &Metadata, r: &Recipe) -> [[f32; 3]; 3] {
    r.profile
        .as_ref()
        .map_or(m.matrix, |p| p.camera_matrix_at(r.temperature, r.tint))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::{Metadata, Source};
    use crate::model::recipe::Recipe;

    #[test]
    fn rendered_camera_stage_preserves_cool_magenta_blue_and_clip() {
        let m = Metadata {
            source: Source::Rendered,
            ..Default::default()
        };
        let mut r = Recipe::for_rendered(&m);
        r.incremental_temperature = -25.;
        r.incremental_tint = 100.;
        r.update_wb(&m);
        let stage = camera_stage(&m, &r);
        assert!(
            stage.clip.iter().all(|&c| c >= 0.37),
            "Temp -25 Tint +100 camera stage clip must not collapse: {:?}",
            stage.clip
        );
        // Applying the stage to a dark grey keeps all three sRGB channels positive
        // (warm white rather than neon yellow).
        let srgb = mul(stage.matrix, [0.02; 3]);
        assert!(
            srgb[0] > srgb[1] && srgb[1] > srgb[2] && srgb[2] > 0.01,
            "Temp -25 Tint +100 camera stage should warm grey without dropping blue: {srgb:?}"
        );
    }

    /// Camera Raw 18.7 does not apply SDR's `CAMERA_WHITE_SCALE = 6` pre-matrix clip to
    /// HDR rendered masters (measured on a 16-bit BT.2020 PQ TIFF up to 20× graphics
    /// white across strong warming, strong cooling, and cool-magenta WB).
    #[test]
    fn hdr_rendered_camera_stage_leaves_clip_unclipped() {
        let m = Metadata {
            source: Source::Rendered,
            ..Default::default()
        };
        for (t, n) in [(100., 0.), (-100., 0.), (-50., 50.), (-25., 100.)] {
            let mut sdr = Recipe::for_rendered(&m);
            sdr.incremental_temperature = t;
            sdr.incremental_tint = n;
            sdr.update_wb(&m);
            let sdr_stage = camera_stage(&m, &sdr);
            assert!(
                sdr_stage.clip.iter().any(|&c| c < 10.),
                "SDR ({t}, {n}) should keep its pre-matrix clip: {:?}",
                sdr_stage.clip
            );

            let mut hdr = sdr.clone();
            hdr.hdr.enabled = true;
            let hdr_stage = camera_stage(&m, &hdr);
            assert_eq!(
                hdr_stage.clip, [UNCLIPPED; 3],
                "HDR rendered master ({t}, {n}) must not apply SDR pre-matrix clip"
            );
            assert_eq!(hdr_stage.matrix, sdr_stage.matrix);
        }
    }

    /// A carried fitted look is checked against the camera, not the source type, so
    /// a same-camera JPEG can render through a look layered on RAWmakase Standard.
    /// The hue-preserving clamp is for a RAW's inverted ColorMatrix; a rendered
    /// file's conversion must stay as it was.
    #[test]
    fn open_gamut_clamp_applies_to_raw_sources_only() {
        use crate::camera_profiles::fitted;
        let raw = Metadata {
            make: "Canon".into(),
            model: "EOS R50".into(),
            cam_xyz: [
                [0.9269, -0.2012, -0.1107],
                [-0.3990, 1.1762, 0.2527],
                [-0.0569, 0.2093, 0.4913],
            ],
            wb: [1.7265625, 1.0, 1.6953125],
            ..Default::default()
        };
        let base = fitted::standard_base(&raw).unwrap();
        let look = fitted::with_look(&base, &fitted::FittedLook::identity()).unwrap();
        assert!(look.uses_open_gamut_clamp());

        let mut r = Recipe::for_rendered(&raw);
        r.profile = Some(std::sync::Arc::new(look));
        assert!(camera_stage(&raw, &r).open_gamut_clamp);

        let jpeg = Metadata {
            source: Source::Rendered,
            ..raw
        };
        assert!(!camera_stage(&jpeg, &r).open_gamut_clamp);
    }
}
