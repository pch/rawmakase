//! RAWmakase's measured film looks: "Provia-ish", "Classic Chrome-ish" and the other
//! Fuji-ish looks, built in for every raw photo with a color matrix
//! (docs/lightroom-profiles.md#fuji-ish-film-looks).
//!
//! Each is a look XMP in `assets/looks/fuji-ish`: an HSV table and a tone curve fitted
//! to film simulations rendered by the X100F and X100VI in-camera RAW converters
//! (`scripts/film-looks`). The X100F measurements support using the same mapping for
//! different illuminants. Both bodies' looks go over [`base`], RAWmakase Standard with
//! forward matrices
//! of its own, not over RAWmakase Standard itself, whose matrix adapts the chosen white
//! by Bradford. Fujifilm's bodies also differ in how far their JPEGs lift the raw data,
//! which [`EXPOSURE`] makes up for. Other makes' color matrices place saturated colors
//! differently from a Fujifilm's; [`MATRIX`] corrects the bodies measured against one.
use super::{CameraProfile, enhanced::LookFile, matmul, open};
use crate::camera_data::Metadata;
use std::sync::OnceLock;

/// The Profile menu group the looks are listed under.
pub const GROUP: &str = "Fuji-ish";

macro_rules! files {
    ($($name:literal => $path:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../../../../assets/looks/fuji-ish/", $path)))),*]
    };
}
/// Every look, by the name its file gives it. The Profile menu sorts them by name.
const FILES: &[(&str, &str)] = files![
    "Provia-ish" => "provia-ish.xmp",
    "Velvia-ish" => "velvia-ish.xmp",
    "Astia-ish" => "astia-ish.xmp",
    "Classic Chrome-ish" => "classic-chrome-ish.xmp",
    "Pro Neg Hi-ish" => "pro-neg-hi-ish.xmp",
    "Pro Neg Std-ish" => "pro-neg-std-ish.xmp",
    "Monochrome-ish" => "monochrome-ish.xmp",
    "Monochrome +Ye-ish" => "monochrome-plus-ye-ish.xmp",
    "Monochrome +R-ish" => "monochrome-plus-r-ish.xmp",
    "Monochrome +G-ish" => "monochrome-plus-g-ish.xmp",
    "Acros-ish" => "acros-ish.xmp",
    "Acros +Ye-ish" => "acros-plus-ye-ish.xmp",
    "Acros +R-ish" => "acros-plus-r-ish.xmp",
    "Acros +G-ish" => "acros-plus-g-ish.xmp",
    "Sepia-ish" => "sepia-ish.xmp",
    "Classic Neg-ish" => "classic-neg-ish.xmp",
    "Eterna-ish" => "eterna-ish.xmp",
    "Eterna Bleach Bypass-ish" => "eterna-bleach-bypass-ish.xmp",
    "Nostalgic Neg-ish" => "nostalgic-neg-ish.xmp",
    "Reala Ace-ish" => "reala-ace-ish.xmp",
];

/// Stops a Fujifilm body's JPEGs sit above the X100F's, the looks' reference, for the
/// same raw data at the same baseline exposure: measured against each body's own
/// film-simulation JPEGs at DR100 with tones and color at 0 (raw.pixls.us samples,
/// `scripts/film-looks/exposure_offsets.py`, 2026-11-30), rounded to 0.05 EV. A body is
/// listed when its offset is at least 0.1 EV and brings the look at least 0.3 ΔE00
/// closer to its JPEGs; the others (the X100F, X100V, X-T2, X-T4, X-T20 and the GFX
/// bodies measured) were within 0.07 EV, and bodies not measured take 0 too. When a
/// body's baseline exposure changed after the measurement, its offset moved the other
/// way by as much, so the look's exposure stays where it was measured: the X-T30 II's
/// baseline rose 0.15 EV and the X100VI's 0.05 EV on 2026-12-04 (docs/cameras.md).
const EXPOSURE: &[(&str, f32)] = &[
    ("X-A5", 0.3),
    ("X-A7", 0.25),
    ("X-E1", 0.15),
    ("X-E4", 0.1),
    ("X-H1", 0.1),
    ("X-S10", 0.25),
    ("X-T1", 0.15),
    ("X-T10", 0.1),
    ("X-T100", 0.35),
    ("X-T200", 0.2),
    ("X-T30", 0.15),
    ("X-T30 II", 0.25),
    ("X-T5", 0.25),
    ("X100S", 0.15),
    ("X100VI", 0.2),
    ("X70", 0.2),
];

/// Corrections to a body's forward matrix, in XYZ (D50), that bring its colors to where
/// a Fujifilm body's land before the look, for bodies measured against one: each was
/// fitted on a chart shot by both under the same light, as the X-Trans body's colors
/// in linear ProPhoto RGB at the look's input (`render --tap scene-input`) from the
/// other's, keeping D50 white. Bodies not listed take none.
///
/// The Nikon Z f was measured against an X100VI on a 30 × 30 Magic Palette chart
/// (869 patches) in daylight, at five exposures from −1 to +1/3 EV (2026-12-02): the
/// correction takes it from 1.3 to 0.55 ΔE00 (median) of the X100VI there, and to the
/// same on each exposure when fitted without it. It was fitted over the decoder's
/// matrix for the body.
const MATRIX: &[(&str, &str, [[f32; 3]; 3])] = &[(
    "Nikon",
    "Z f",
    [
        [1.0951, -0.0908, -0.0011],
        [0.144, 0.8539, 0.0088],
        [0.0548, -0.021, 0.9614],
    ],
)];

/// The looks' names, which no imported profile may take.
pub fn names() -> impl Iterator<Item = &'static str> {
    FILES.iter().map(|(name, _)| *name)
}

fn parsed() -> &'static [LookFile] {
    static LOOKS: OnceLock<Vec<LookFile>> = OnceLock::new();
    LOOKS.get_or_init(|| {
        FILES
            .iter()
            .filter_map(|(name, text)| match LookFile::parse(text) {
                Ok(look) if look.name == *name => Some(look),
                // A file that doesn't parse or is misnamed is a bug the tests catch.
                _ => None,
            })
            .collect()
    })
}

/// What the looks go over: RAWmakase Standard for the photo with its D65 forward
/// matrix kept for both illuminants, so white-balanced camera RGB maps the same way at
/// every white (Temp and Tint still read through its color matrix), the body's
/// [`MATRIX`] correction and its exposure offset. `None` without a usable color matrix. The fit uses it too
/// (`rawmakase_decode`'s `film_looks_fit`).
pub fn base(m: &Metadata) -> Option<CameraProfile> {
    let mut p = open::standard(m)?;
    p.color2 = p.color1;
    p.kelvin2 = p.kelvin1;
    if let Some(c) = correction(m) {
        p.forward1 = matmul(c, p.forward1);
        p.forward2 = matmul(c, p.forward2);
    }
    p.exposure += exposure(m);
    p.validate().ok()?;
    Some(p)
}

fn correction(m: &Metadata) -> Option<[[f32; 3]; 3]> {
    MATRIX
        .iter()
        .find(|(make, model, _)| {
            make.eq_ignore_ascii_case(m.make.trim()) && model.eq_ignore_ascii_case(m.model.trim())
        })
        .map(|(_, _, c)| *c)
}

/// The body's offset. It was measured on raw files, over the camera table's baseline
/// exposure; a DNG keeps its own BaselineExposure under it, as it does under
/// RAWmakase Standard, since that tag can describe how the DNG's samples are scaled
/// (an HDR merge's or a panorama's).
fn exposure(m: &Metadata) -> f32 {
    if !m.make.eq_ignore_ascii_case("Fujifilm") {
        return 0.;
    }
    EXPOSURE
        .iter()
        .find(|(model, _)| model.eq_ignore_ascii_case(m.model.trim()))
        .map_or(0., |(_, ev)| *ev)
}

/// Every film look over the photo's [`base`]; none without a color matrix.
pub(super) fn listed(m: &Metadata) -> Vec<CameraProfile> {
    let Some(base) = base(m) else {
        return Vec::new();
    };
    parsed()
        .iter()
        .filter_map(|look| look.compose(&base).ok())
        .collect()
}

/// Every built-in film look composed over a rendered photo's `Embedded` profile,
/// so rendered files (JPEG/PNG/WebP) can also preview Fuji-ish film looks.
pub fn listed_over_embedded(m: &Metadata) -> Vec<CameraProfile> {
    let base = CameraProfile::embedded(m);
    parsed()
        .iter()
        .filter_map(|look| look.compose_over_embedded(&base).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
    fn camera(make: &str, model: &str) -> Metadata {
        Metadata {
            make: make.into(),
            model: model.into(),
            cam_xyz: [
                [1.1434, -0.4948, -0.121],
                [-0.3746, 1.2042, 0.1903],
                [-0.0666, 0.1479, 0.5235],
            ],
            ..Default::default()
        }
    }

    /// Every file parses, carries the name it is listed under and goes over the base.
    #[test]
    fn every_look_parses_and_composes() {
        assert_eq!(parsed().len(), FILES.len());
        let listed = listed(&camera("Fujifilm", "X100F"));
        assert_eq!(
            listed.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            names().collect::<Vec<_>>()
        );
        for p in &listed {
            let look = p.enhanced.as_ref().unwrap();
            assert_eq!(look.base_name, open::STANDARD);
            assert!(!look.uuid.is_empty());
            let tinted = matches!(
                p.name.as_str(),
                "Classic Neg-ish" | "Nostalgic Neg-ish" | "Sepia-ish"
            );
            assert_eq!(look.channels().is_some(), tinted, "{}", p.name);
        }
    }

    /// They go over any camera with a matrix, not only Fujifilm's, and over none
    /// without one.
    #[test]
    fn any_camera_with_a_matrix_gets_them() {
        assert_eq!(listed(&camera("SONY", "ILCE-7M3")).len(), FILES.len());
        let bare = Metadata {
            cam_xyz: [[0.; 3]; 3],
            ..camera("Fujifilm", "X100F")
        };
        assert!(listed(&bare).is_empty());
    }

    /// The base maps white-balanced camera RGB the same way at every white, as the
    /// camera does; RAWmakase Standard adapts the white instead.
    #[test]
    fn the_base_does_not_adapt_the_white() {
        let m = camera("Fujifilm", "X100F");
        let fixed = base(&m).unwrap();
        let standard = open::standard(&m).unwrap();
        let at = |p: &CameraProfile, kelvin: f32| p.camera_matrix_at(kelvin, 0.);
        let within = |a: [[f32; 3]; 3], b: [[f32; 3]; 3], e: f32| {
            a.iter()
                .flatten()
                .zip(b.iter().flatten())
                .all(|(x, y)| (x - y).abs() < e)
        };
        assert!(within(at(&fixed, 2850.), at(&fixed, 6500.), 1e-6));
        assert!(!within(at(&standard, 2850.), at(&standard, 6500.), 1e-2));
        // Whatever the white, it is RAWmakase Standard's own D65 derivation.
        assert!(within(
            at(&fixed, 2850.),
            standard.camera_matrix(6504.),
            1e-6
        ));
    }

    /// A listed body's offset raises the look's exposure; others keep the base's.
    #[test]
    fn listed_bodies_take_their_exposure_offset() {
        let standard = open::standard(&camera("Fujifilm", "X100F"))
            .unwrap()
            .exposure;
        for (model, ev) in EXPOSURE {
            let p = base(&camera("FUJIFILM", model)).unwrap();
            assert!((p.exposure - standard - ev).abs() < 1e-6, "{model}");
        }
        assert_eq!(base(&camera("Canon", "X-T5")).unwrap().exposure, standard);
    }

    /// A DNG keeps its own BaselineExposure under the offset, which may describe its
    /// samples (an HDR merge's): the look moves it as much as for the raw file.
    #[test]
    fn a_dng_keeps_its_own_baseline_under_the_offset() {
        let raw = camera("Fujifilm", "X-T5");
        let merged = Metadata {
            baseline_exposure: Some(2.),
            ..raw.clone()
        };
        let standard = open::standard(&raw).unwrap().exposure;
        assert_eq!(
            base(&merged).unwrap().exposure,
            base(&raw).unwrap().exposure
        );
        assert!(base(&merged).unwrap().exposure > standard);
    }

    /// A measured body's correction keeps neutrals neutral and changes only its
    /// forward matrix; others keep RAWmakase Standard's.
    #[test]
    fn measured_bodies_take_their_matrix_correction() {
        let d50 = [0.9642, 1., 0.8249];
        for (make, model, c) in MATRIX {
            let white = crate::color::mul(*c, d50);
            assert!(
                white.iter().zip(d50).all(|(a, b)| (a - b).abs() < 1e-3),
                "{model}: {white:?}"
            );
            let m = camera(make, model);
            let (fixed, standard) = (base(&m).unwrap(), open::standard(&m).unwrap());
            assert_eq!(fixed.forward1, matmul(*c, standard.forward1));
            assert_eq!(fixed.color1, standard.color1);
        }
        let other = camera("Nikon", "Z 6");
        assert_eq!(
            base(&other).unwrap().forward1,
            open::standard(&other).unwrap().forward1
        );
    }
}
