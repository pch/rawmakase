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
        "b56a3ce76edb0427788efd6e5b0acb99d36377eccee6b497c5727041b06e393b",
    ),
    (
        "plain.tif",
        "af9d561d11c4a15c7540c3b22db71df1f3e1b10a4543b4e048062767857060d7",
    ),
    (
        "plain.png",
        "225cf051d056158e8380208e0d963b381444caba36335a9098e4acbec603854f",
    ),
    (
        "resized.jpg",
        "d62295148a64dfb733fb8484fd733a3380e4061a643aa8797fcc916fd100c798",
    ),
    (
        "resized.tif",
        "8f0bb747b66e998947892e93a312d147e582312b264e8ababf8918936f78c020",
    ),
    (
        "resized.png",
        "bb2ea3fd010c83ae3cc236fbb85faa8cbc5426c840c4b56c36bb6a3328dab7de",
    ),
    (
        "sharpened.jpg",
        "a58c9f4efbee8fd047c50e53bd5a7a465ffab8386dc413c41733038defdae3d8",
    ),
    (
        "sharpened.tif",
        "873b61e13bfed25406ac5cc91b4e7d55363c353e43cde4eccbecbf005967af83",
    ),
    (
        "sharpened.png",
        "e0cc1c86438631cb729d9b682e2f98a9f275dfcd0124d811f321dcf2df4efda8",
    ),
    (
        "local-detail.jpg",
        "4c89122d71976ff355b2940d22280f95199577d0f98a513eb4f7a6a4fc604159",
    ),
    (
        "local-detail.tif",
        "bab6cf825b57bb93f218903063f911a0169af7c24b4c20e77321ca82160526db",
    ),
    (
        "local-detail.png",
        "f5cf8bb3aaa38b582d82960c72a144bfa26d76237747542c1c0329a57029ca78",
    ),
    (
        "grain.jpg",
        "71597575277287b25a48fdd170ddb519912d4deb7df626b6b93fb73d3f8993cf",
    ),
    (
        "grain.tif",
        "2575c33edb6e0acdadeac573d79d66160aa21e49134888bced700b05adb5ff38",
    ),
    (
        "grain.png",
        "b1573f8af6d871bd5b492ac09bb49f748b7b2dd0bcc4670f826537ce9382c211",
    ),
    (
        "vignette-highlight.jpg",
        "337bd7263c42a79aaa1dc7034e2ea475add80753ba7ec2be61804e9e581da952",
    ),
    (
        "vignette-highlight.tif",
        "e4b5f15da3c7379ee955127681087ff401334fb1bc421eada5c1711a67315cff",
    ),
    (
        "vignette-highlight.png",
        "4734c0b4209857980296f1b599a8b818c10d8acd28ca8f47cd9f8722286b8389",
    ),
    (
        "vignette-color.jpg",
        "9f84cd84cdba78e8b52de386e0099bdc44a34397cf12786188a4d000ef3a901d",
    ),
    (
        "vignette-color.tif",
        "d8bbe30acc919a93ab4ffc40ae2f21614c5d73bf2dfff980eda3d8e8d39563cf",
    ),
    (
        "vignette-color.png",
        "682344c09bf722f2a2fcf547218e76cbf1169683fd4091028bcbc8079785b1f3",
    ),
    (
        "vignette-paint.jpg",
        "3f5668f7e1d4dce9033e6ee524ee8bb3f10ce8a873a1bb4dc104e8718eac403d",
    ),
    (
        "vignette-paint.tif",
        "9e22fd0755c9242497c9c0839f9a40e320305ad5bb83f7b2fa53a9ff30771660",
    ),
    (
        "vignette-paint.png",
        "9c93b892448bd024a4cca91a90749314fde3696c420d73b47b1211fe5d882b19",
    ),
    (
        "watermark.jpg",
        "348836374cd6f939d33749ab5ec630d59686080872dfe32db937316bbe97a56f",
    ),
    (
        "watermark.tif",
        "bf889f6f005b461ad21b98432f26cd2172dc6e6528cc8854a228346c9f202ffc",
    ),
    (
        "watermark.png",
        "f4f05d81bb9f29fa6ae89e614f35b80ce7e27d3588ece81956ddccacd9c984fe",
    ),
    (
        "chart.jpg",
        "62efe1893f4bf10bce81cd2d98fadfe2d470a64e89e81c6efd8cbd0c75c1237f",
    ),
    (
        "chart.tif",
        "88d4603b7251251275bd0f0dd3cc437f669b613b92c4d7168a9785fc8bccf852",
    ),
    (
        "chart.png",
        "e3bbc1a4ddb8084b59c1211e0b4cead10bb7bf461e73af9b5463c44e160087f1",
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
        "e792a20f0be347baaf79456719a9a71db1b238ca8d0b03d7761c59aa8a02ea89",
    ),
    (
        "graphic.tif",
        "8c97d6a516cbab7b4f38eb3e53639c232a4a754207806a5f52869e1763a8969d",
    ),
    (
        "graphic.png",
        "0a90549dafefd4cc006499a6b0ffa06deb3c1cd2d12b3c104ad6c73cffe4bb51",
    ),
];
