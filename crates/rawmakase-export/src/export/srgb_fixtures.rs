//! sRGB exports as they were before wide-gamut export (issue #604), recorded on
//! macOS arm64: the SHA-256 of each file's decoded pixels and its embedded ICC
//! profile. Default and explicitly chosen sRGB must keep writing exactly these.
//!
//! The render calls the platform's `powf` and `exp`, which other systems' libm
//! may round an ulp differently, so the recorded values are checked on macOS
//! arm64 only; elsewhere the cases still run and their exports are checked
//! against each other.
use crate::{
    camera_data::{CameraImage, Demosaic, Metadata},
    decode_cache::DecodeCache,
    export::{Replace, job},
    export_settings::{ExportSettings, Format},
    model::{
        effects::VignetteStyle,
        masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape},
        recipe::Recipe,
    },
};
use anyhow::Result;
use image::ImageDecoder;
use rawmakase_cancel::Cancel;
use std::{path::Path, sync::Arc};

/// The formats with recorded fixtures and an `image` decoder; JPEG XL exports are
/// checked through jxl-oxide in `hdr_tests.rs`.
const FIXTURE_FORMATS: [Format; 3] = [Format::Jpeg, Format::Tiff, Format::Png];

/// The SHA-256 of `assets/srgb.icc`, which every sRGB export embeds.
const SRGB_ICC: &str = "d68baed8428c7b500c33a60da52a08a845b4bf4ae4745cbda046811e2b0eb3c9";

/// The SHA-256 of the decoded pixels, per case and format.
const RECORDED: &[(&str, &str)] = &[
    (
        "plain.jpg",
        "5c06097a866c6437011002744458d3e67eb9f077e700db6c64fe0f709029031c",
    ),
    (
        "plain.tif",
        "46a2d9bb0a8f5026df5f31c4acf693d9ddd19637cff8eb7256a4501a199af9d1",
    ),
    (
        "plain.png",
        "2eed34c11f4874b5ed7f48f3a515c8c63c2238820abc613717264bd75d729bdf",
    ),
    (
        "resized.jpg",
        "c4a2c16be64e839167a482c16cb8ae55c211e108f984e26244145c105d015226",
    ),
    (
        "resized.tif",
        "8ad2a9fd993b79ce1002bc2616b35696399fbe04eb833003366ddb1f1432d80b",
    ),
    (
        "resized.png",
        "2f465e1e67991f5c5dd6b33bab0fa222e72bf9d59745a0727d1351ddc7b62f13",
    ),
    (
        "sharpened.jpg",
        "5b93d0c31df5bfc7a38bab904bc8ea67fa4bb4eb015c1222c972cbffb5b64de6",
    ),
    (
        "sharpened.tif",
        "75492756d538e941c1e08b1cfdfbe304dca9d9172904e56206b55a9486fa41cd",
    ),
    (
        "sharpened.png",
        "d175555db0fc959133b053575f3d34fc76d8100a2b8b6d0d0e18414d41fe1d22",
    ),
    (
        "local-detail.jpg",
        "12ef7c68efda782c86a1bb1aa4be5afa1f237155e6fc62ee236f8d12e1e25437",
    ),
    (
        "local-detail.tif",
        "79492570303a0a0a0d36c9711c00001f3f6387f4cbd35ff57cea794b848783fe",
    ),
    (
        "local-detail.png",
        "067f597ca85bb5de56caf62b850bd6dd67dd8ee8c601c883834e8a6ffb84cd46",
    ),
    (
        "grain.jpg",
        "c08437399566fee70f2bd3504da2c586e086c1f00417c6c1844507d6c4249bda",
    ),
    (
        "grain.tif",
        "c3c19c01a587d005d0ceb93447ed2dedbb1eb8b6ddd7d6931004cac768c05cfe",
    ),
    (
        "grain.png",
        "8073b8c90395ccca80d1d43fe3702aaa2240858b41c4c7256a52915216a76280",
    ),
    (
        "vignette-highlight.jpg",
        "764fd1ed2ce0391fe6e946908abbd4782f4353c22044ceaeee3f073057ab6337",
    ),
    (
        "vignette-highlight.tif",
        "31e4a83c4658f3c2bb5d0b65e150222495c510f1e571f38cefc13e835a4b5659",
    ),
    (
        "vignette-highlight.png",
        "4c7514351d956c3765a10069a382619b002379e05333662bf2bc6f27d763bfb9",
    ),
    (
        "vignette-color.jpg",
        "86b3392fc21dc82545cd9501007c0d900f63fc03bb7bf6131e6f730d3ff996ed",
    ),
    (
        "vignette-color.tif",
        "22b025575488e36d558c07500f580d8d4287394e30314eeb4c29b428f563c755",
    ),
    (
        "vignette-color.png",
        "195c67898d612bca8d9227cb18330b21ff7c3f35144e6eaef6eee4a8e0592912",
    ),
    (
        "vignette-paint.jpg",
        "1e8f51d1e2995e264f85df1cedd6838eeaa347a8704befd1b3862cedc04a2aff",
    ),
    (
        "vignette-paint.tif",
        "575f985cec84a13c445e2bb0f861d904033e9e7ab18a9a1b87fba9c57362f136",
    ),
    (
        "vignette-paint.png",
        "b298d9543dd29774c878a8d9bda77d7d52409f0d4844f32852548f3b29040aa5",
    ),
    (
        "watermark.jpg",
        "87f3c80ffb3e505939fe6ff811810a7fb0786863d57d316993b9ab7adb8a042d",
    ),
    (
        "watermark.tif",
        "f7168437ba886cda349b81cf8f6c5207de4b43b67b46d79fd2805e586c7f16de",
    ),
    (
        "watermark.png",
        "2d864e04f60a4f24efd626b60f4260e6090f6506bc71d57a3912e133c154f87b",
    ),
    (
        "chart.jpg",
        "34d8ee75c427c2370f8d7f970049e09d502ef7971cf4db9ff78ef89b8f0c6588",
    ),
    (
        "chart.tif",
        "587435f71af0efa56ad6f1e8abcd770d6afedd743b8c0364816cf8b399e1d38a",
    ),
    (
        "chart.png",
        "9bae417a2d80e8f48f368f6be8158e2b9bd9299b9da6ac8a2da2edab863ca2bb",
    ),
];

/// A synthetic photo with saturated colors and smooth ramps, in a camera whose
/// matrix is the identity.
pub(super) fn synthetic(width: u32, height: u32) -> CameraImage {
    let metadata = Metadata {
        make: "Synthetic".into(),
        model: "Ramp".into(),
        width,
        height,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let t = x as f32 / (width - 1) as f32;
            let band = y * 6 / height;
            let level = 0.02 + 0.9 * t;
            match band {
                0 => [level, level * 0.08, level * 0.04],
                1 => [level * 0.05, level, level * 0.1],
                2 => [level * 0.03, level * 0.06, level],
                3 => [level, level * 0.7, 0.01],
                4 => [0.01, level * 0.8, level],
                _ => [level; 3],
            }
        })
        .collect();
    CameraImage {
        width,
        height,
        recovered: Default::default(),
        pixels,
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}

pub(super) fn photo(image: CameraImage, source: &Path, cache: &Path, recipe: Recipe) -> job::Photo {
    job::Photo {
        image: Arc::new(image),
        source: source.to_path_buf(),
        recipe,
        values: Default::default(),
        watermark: None,
        watermarks: Default::default(),
        demosaic: Demosaic::default(),
        cache: Some(DecodeCache::new(cache.to_path_buf(), u64::MAX, "test")),
        lenses: crate::photo::LensProfiles::none(),
        ai: crate::ai_denoise::AiService::refusing("no AI Denoise here"),
        ai_upscale: rawmakase_decode::ai::upscale::UpscaleService::refusing("no AI Upscale here"),
        file: None,
        filters: Arc::new(crate::develop::filters::ResolvedFilters::none()),
    }
}

/// A mask over the right half that sharpens and smooths there.
fn local_detail(r: &mut Recipe) {
    r.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.4, 0.5],
            to: [0.6, 0.5],
        })],
        adjust: LocalAdjust {
            sharpness: 0.8,
            noise: 0.6,
            ..Default::default()
        },
        ..Default::default()
    });
}

/// A translucent red text mark with a shadow.
pub(super) fn text_watermark() -> crate::watermark::Watermark {
    crate::watermark::Watermark {
        name: "fixture".into(),
        text: "RAWmakase".into(),
        color: [0.9, 0.1, 0.1],
        opacity: 0.6,
        shadow: crate::watermark::Shadow {
            enabled: true,
            ..Default::default()
        },
        size: crate::watermark::Size::Proportional(0.6),
        ..crate::watermark::fonts::test_watermark()
    }
}

type Case = (&'static str, u32, fn(&mut Recipe), bool);

/// The recipe changes, export long edge (0 for full size) and whether a text
/// watermark goes on top.
pub(super) const CASES: [Case; 9] = [
    ("plain", 0, |_| {}, false),
    ("resized", 48, |_| {}, false),
    ("sharpened", 0, |r| r.sharpening = 0.8, false),
    ("local-detail", 0, local_detail, false),
    ("grain", 0, |r| r.effects.grain = 0.5, false),
    (
        "vignette-highlight",
        0,
        |r| {
            r.effects.vignette = -0.6;
            r.effects.vignette_highlights = 0.5;
        },
        false,
    ),
    (
        "vignette-color",
        0,
        |r| {
            r.effects.vignette = -0.5;
            r.effects.vignette_style = VignetteStyle::ColorPriority;
            r.effects.vignette_highlights = 0.4;
        },
        false,
    ),
    (
        "vignette-paint",
        0,
        |r| {
            r.effects.vignette = 0.5;
            r.effects.vignette_style = VignetteStyle::PaintOverlay;
        },
        false,
    ),
    ("watermark", 0, |_| {}, true),
];

/// The SHA-256 of `bytes`, in hexadecimal.
fn sha256(bytes: &[u8]) -> String {
    let sha: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(bytes).into();
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

/// The decoded pixels of the export at `path` and its ICC profile. A TIFF's
/// profile is read with `tiff`: `image` 0.25.10's TIFF decoder finds none in
/// some small files that have one.
pub(super) fn decoded(path: &Path) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut decoder = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let icc = if Format::from_path(path) == Some(Format::Tiff) {
        tiff::decoder::Decoder::new(std::fs::File::open(path)?)?
            .get_tag_u8_vec(tiff::tags::Tag::IccProfile)?
    } else {
        decoder.icc_profile()?.unwrap_or_default()
    };
    let image = image::DynamicImage::from_decoder(decoder)?;
    Ok((image.into_bytes(), icc))
}

/// The SHA-256 of the decoded pixels of the export at `path` and of its ICC
/// profile.
pub(super) fn fingerprint(path: &Path) -> Result<(String, String)> {
    let (pixels, icc) = decoded(path)?;
    Ok((sha256(&pixels), sha256(&icc)))
}

/// Every case's fingerprint in every format, through the export job with
/// `settings` (its format replaced by each in turn).
pub(super) fn fingerprints(
    settings: &ExportSettings,
    dir: &Path,
) -> Result<Vec<(String, String, String)>> {
    let source = dir.join("source.dng");
    std::fs::write(&source, b"synthetic")?;
    let mut out = Vec::new();
    for (name, edge, edit, watermark) in CASES {
        let mut recipe = Recipe::default();
        edit(&mut recipe);
        let mut photo = photo(synthetic(96, 64), &source, &dir.join("cache"), recipe);
        if watermark {
            photo.watermark = Some(text_watermark());
        }
        for format in FIXTURE_FORMATS {
            let mut settings = settings.clone();
            settings.choose_format(format);
            settings.resize = edge > 0;
            settings.fit = crate::export_settings::Fit::long_edge(edge.max(1));
            let target = dir.join(format!("{name}.{}", format.extension()));
            job::run(
                photo.clone(),
                &settings,
                &target,
                Replace::NoClobber,
                None,
                Cancel::NEVER,
                |_| {},
            )?;
            let (pixels, icc) = fingerprint(&target)?;
            out.push((format!("{name}.{}", format.extension()), pixels, icc));
        }
    }
    // The synthetic chart DNG, decoded and rendered with its embedded profile.
    let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/charts/synthetic-d65.dng");
    let raw = crate::photo::open(&chart, &crate::photo::LensProfiles::none())?;
    let image = raw.develop(
        crate::camera_data::Decode::full(Default::default()),
        Cancel::NEVER,
    )?;
    let recipe = Recipe::for_metadata(&image.metadata);
    let chart_photo = photo(image, &chart, &dir.join("cache"), recipe);
    for format in FIXTURE_FORMATS {
        let mut settings = settings.clone();
        settings.choose_format(format);
        settings.resize = true;
        settings.fit = crate::export_settings::Fit::long_edge(200);
        let target = dir.join(format!("chart.{}", format.extension()));
        job::run(
            chart_photo.clone(),
            &settings,
            &target,
            Replace::NoClobber,
            None,
            Cancel::NEVER,
            |_| {},
        )?;
        let (pixels, icc) = fingerprint(&target)?;
        out.push((format!("chart.{}", format.extension()), pixels, icc));
    }
    Ok(out)
}

/// Checks `found` against `recorded`: the sRGB profile everywhere, the pixels
/// on macOS arm64. Prints what was found, as a recording is made.
pub(super) fn check_recorded(found: &[(String, String, String)], recorded: &[(&str, &str)]) {
    for (name, pixels, _) in found {
        println!("    (\"{name}\", \"{pixels}\"),");
    }
    for (name, _, icc) in found {
        assert_eq!(icc, SRGB_ICC, "{name} embeds another ICC profile");
    }
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return;
    }
    let names = |rows: &mut dyn Iterator<Item = &str>| rows.map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(
        names(&mut found.iter().map(|(n, ..)| n.as_str())),
        names(&mut recorded.iter().map(|(n, _)| *n)),
        "the cases recorded"
    );
    for ((name, pixels, _), (_, recorded)) in found.iter().zip(recorded) {
        assert_eq!(pixels, recorded, "{name}'s pixels changed");
    }
}

/// The default export settings (sRGB) write the recorded files.
#[test]
fn default_srgb_exports_match_the_recorded_fixtures() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let found = fingerprints(&ExportSettings::default(), dir.path())?;
    check_recorded(&found, RECORDED);
    Ok(())
}

/// sRGB chosen in the settings writes the recorded files too.
#[test]
fn chosen_srgb_exports_match_the_recorded_fixtures() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut settings = ExportSettings::default();
    settings.choose_color_space(crate::color::OutputSpace::Srgb);
    let found = fingerprints(&settings, dir.path())?;
    check_recorded(&found, RECORDED);
    Ok(())
}

/// A graphic watermark's pixels, translucent, over a plain export.
#[test]
fn a_graphic_watermark_over_an_srgb_export_matches_its_fixture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let images = dir.path().join("images");
    std::fs::create_dir_all(&images)?;
    let logo = image::RgbaImage::from_fn(24, 12, |x, y| {
        image::Rgba([(x * 10) as u8, 200, (y * 20) as u8, 160])
    });
    logo.save(images.join("logo.png"))?;
    let mark = crate::watermark::Watermark {
        name: "logo".into(),
        style: crate::watermark::Style::Graphic,
        image: Some("logo.png".into()),
        opacity: 0.7,
        ..crate::watermark::fonts::test_watermark()
    };
    let ready = mark.ready_in(&images, &Default::default())?;
    let image = synthetic(96, 64);
    let mut rendered = crate::develop::ExportImage::srgb(crate::develop::render(
        &image,
        &Recipe::default().checked()?,
        0,
        Cancel::NEVER,
    )?);
    assert!(ready.apply(&mut rendered));
    let source = dir.path().join("source.dng");
    std::fs::write(&source, b"synthetic")?;
    let mut found = Vec::new();
    for format in FIXTURE_FORMATS {
        let target = dir.path().join(format!("graphic.{}", format.extension()));
        super::export_image(
            &target,
            &source,
            &rendered,
            &image.metadata,
            &Default::default(),
            &Default::default(),
            Replace::NoClobber,
        )?;
        let (pixels, icc) = fingerprint(&target)?;
        found.push((format!("graphic.{}", format.extension()), pixels, icc));
    }
    check_recorded(&found, RECORDED_GRAPHIC);
    Ok(())
}

/// [`RECORDED`] of the graphic watermark's exports.
const RECORDED_GRAPHIC: &[(&str, &str)] = &[
    (
        "graphic.jpg",
        "bb3eb8c1334f8b14d372d0275c682bdefb6712c22fb8eb762f584c2b02857952",
    ),
    (
        "graphic.tif",
        "b1d348d038556ba57163bd59d7bcffd36a289e05d5f5df3b741b44b8634095da",
    ),
    (
        "graphic.png",
        "19439227f5699b512b6c2de5efa31c18c4bb7b83ec007b5262207073e46181f6",
    ),
];
