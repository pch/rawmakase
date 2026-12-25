//! A camera profile measured on a photo of a color chart (Profile → ColorChecker…):
//! RAWmakase Standard with its forward matrix replaced by the measured one, as a DCP.
//! The ColorMatrix stays the camera's, so Temp and Tint keep their meaning. The profile
//! an edit uses is the one read back from the DCP's bytes, so the edit and the library
//! hold the same profile once it is saved.
use super::{CameraProfile, Matrix, dcp, fitted};
use crate::camera_data::Metadata;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

const COPYRIGHT: &str = "Measured by RAWmakase on a color chart";

/// The profile for the camera of `m` named `name` and six digits of what it holds, so
/// two measurements don't share a name (Copy, Sync and sidecars go by it), taking white-balanced camera RGB to
/// XYZ D50 by `forward` (camera neutral [1, 1, 1] to D50 white), and its DCP.
pub fn profile(m: &Metadata, name: &str, forward: Matrix) -> Result<(CameraProfile, Vec<u8>)> {
    let base = fitted::standard_base(m).context("The camera has no usable color matrix")?;
    let color = base
        .color1
        .context("The camera has no usable color matrix")?;
    let signature = base
        .matrix_calibration_signature
        .as_deref()
        .unwrap_or(&base.calibration_signature);
    let text = |s: &str| [s.as_bytes(), &[0]].concat();
    let (color, forward) = (rationals(color), rationals(forward));
    let digest = Sha256::digest(
        [&text(&base.camera), &text(signature), &color, &forward]
            .map(Vec::as_slice)
            .concat(),
    );
    let digits: String = digest[..3].iter().map(|b| format!("{b:02X}")).collect();
    let name = format!("{name} {digits}");
    let bytes = write(&[
        (50708, 2, text(&base.camera)),
        (50721, 10, color),
        // CalibrationIlluminant1: D65, the illuminant of the decoder's matrices.
        (50778, 3, 21u16.to_le_bytes().to_vec()),
        (50932, 2, text(signature)),
        (50936, 2, text(&name)),
        // ProfileEmbedPolicy: no restrictions.
        (50941, 4, 3u32.to_le_bytes().to_vec()),
        (50942, 2, text(COPYRIGHT)),
        (50964, 10, forward),
    ]);
    Ok((dcp::from_bytes(&bytes)?, bytes))
}

fn rationals(m: Matrix) -> Vec<u8> {
    const ONE: i32 = 1_000_000;
    m.iter()
        .flatten()
        .flat_map(|v| [(f64::from(*v) * f64::from(ONE)).round() as i32, ONE])
        .flat_map(i32::to_le_bytes)
        .collect()
}

/// A little-endian DCP of `tags` (id, TIFF type, value bytes), in ascending order.
fn write(tags: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"IIRC".to_vec();
    out.extend(8u32.to_le_bytes());
    out.extend((tags.len() as u16).to_le_bytes());
    let data_at = 8 + 2 + tags.len() * 12 + 4;
    let mut data = Vec::new();
    for (id, kind, value) in tags {
        let size = match kind {
            3 => 2,
            4 => 4,
            10 => 8,
            _ => 1,
        };
        out.extend(id.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(((value.len() / size) as u32).to_le_bytes());
        if value.len() <= 4 {
            let mut inline = value.clone();
            inline.resize(4, 0);
            out.extend(inline);
        } else {
            out.extend(((data_at + data.len()) as u32).to_le_bytes());
            data.extend(value);
            data.resize(data.len().next_multiple_of(2), 0);
        }
    }
    out.extend(0u32.to_le_bytes());
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The DCP keeps the camera, its ColorMatrix and Standard's tone, and carries the
    /// measured matrix; importing it lists the very profile the edit uses.
    #[test]
    fn a_measured_profile_is_saved_as_the_profile_the_edit_uses() {
        let m = Metadata {
            make: "Test".into(),
            model: "Camera".into(),
            cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
            ..Default::default()
        };
        let forward = [[0.6, 0.3, 0.0642], [0.25, 0.9, -0.15], [0.02, -0.1, 0.9049]];
        let (p, bytes) = profile(&m, "ColorChecker 2026-12-25 11.41.24", forward).unwrap();
        let standard = fitted::standard_base(&m).unwrap();
        assert_eq!(p.tone, standard.tone);
        // Another chart photographed in the same second is another profile.
        let mut other = forward;
        other[0][0] += 0.01;
        other[0][1] -= 0.01;
        let (other, _) = profile(&m, "ColorChecker 2026-12-25 11.41.24", other).unwrap();
        assert!(p.name.starts_with("ColorChecker 2026-12-25 11.41.24 "));
        assert_ne!(p.name, other.name);
        let near = |a: Matrix, b: Matrix| {
            a.iter()
                .flatten()
                .zip(b.iter().flatten())
                .all(|(a, b)| (a - b).abs() < 2e-6)
        };
        assert!(near(p.color1.unwrap(), standard.color1.unwrap()));
        assert!(near(
            p.camera_matrix(6504.),
            super::super::matmul(super::super::XYZ_TO_PRO, forward)
        ));
        // Under another white the measured matrix is kept, not derived again.
        assert_eq!(p.camera_matrix_at(3700., 5.), p.camera_matrix(3700.));
        p.ensure_camera(&m).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("chart.dcp");
        std::fs::write(&file, &bytes).unwrap();
        let library = dir.path().join("camera-profiles");
        super::super::import_into_dir(&[file], &library, super::super::LutSpace::Srgb).unwrap();
        let listed = super::super::listed_from(&[library], &m).profiles;
        assert!(listed.iter().any(|l| **l == p));
    }
}
