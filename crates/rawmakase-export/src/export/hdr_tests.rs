//! HDR exports through the whole export path: the pixels as the `tiff` crate's
//! decoder reads them back and decoded by PQ's EOTF or read as float, the embedded
//! profile's CICP as moxcms reads it, and the refusals before rendering.
use super::srgb_fixtures::{photo, synthetic};
use crate::{
    camera_profiles::CameraProfile,
    color::hdr_output::{GRAPHICS_WHITE_NITS, HdrGamut, HdrOutput, HdrTransfer, pq_decode},
    export::{Replace, job},
    export_settings::{ExportSettings, Format, Include},
    model::recipe::Recipe,
};
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::path::{Path, PathBuf};

fn settings(output: Option<HdrOutput>) -> ExportSettings {
    let mut s = ExportSettings {
        include: Include::AllExceptCameraRaw,
        ..Default::default()
    };
    s.choose_format(Format::Tiff);
    s.hdr = output;
    s
}

fn hdr_recipe(image: &crate::camera_data::CameraImage) -> Recipe {
    let mut r = Recipe {
        profile: CameraProfile::camera_matrix_default(&image.metadata).map(std::sync::Arc::new),
        sharpening: 0.,
        ..Default::default()
    };
    r.hdr.enabled = true;
    r.hdr.limit = 4.;
    r.exposure = 3.;
    r
}

fn export(
    photo: &job::Photo,
    settings: &ExportSettings,
    dir: &Path,
    name: &str,
) -> Result<PathBuf> {
    let target = dir.join(format!("{name}.tif"));
    job::run(
        photo.clone(),
        settings,
        &target,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    Ok(target)
}

/// The TIFF's pixels as floats (16-bit as 0–1) and its ICC profile.
fn read(path: &Path) -> Result<(Vec<f32>, Vec<u8>)> {
    let mut d = tiff::decoder::Decoder::new(std::fs::File::open(path)?)?;
    let icc = d.get_tag_u8_vec(tiff::tags::Tag::IccProfile)?;
    let pixels = match d.read_image()? {
        tiff::decoder::DecodingResult::U16(v) => v.iter().map(|v| *v as f32 / 65535.).collect(),
        tiff::decoder::DecodingResult::F32(v) => v,
        _ => anyhow::bail!("unexpected sample type"),
    };
    Ok((pixels, icc))
}

/// An export's peak is that of the light in its file: a color saturated in ProPhoto has a
/// brighter channel in a smaller gamut, and PQ and HLG end at 10,000 and 1,000 cd/m².
#[test]
fn the_peak_is_the_files_own() {
    use HdrTransfer::*;
    let white = crate::color::mul(crate::camera_profiles::RGB_TO_PRO, [1.; 3]);
    let peak = |pixel: [f32; 3], gamut, transfer| {
        let master = crate::rendered::HdrImage {
            width: 2,
            height: 1,
            pixels: vec![pixel, [0.2; 3]],
            peak: 65_536.,
        };
        let output = HdrOutput {
            gamut,
            transfer,
            gain_map: false,
        };
        crate::export::HdrPixels::encode(&master, output).brightest()
    };
    let near = |a: f32, b: f32| (a / b - 1.).abs() < 0.01;
    let red = [8., 0., 0.];
    let wider = peak(red, HdrGamut::Rec2020, Linear);
    let smaller = peak(red, HdrGamut::Rec709, Linear);
    assert!(
        near(smaller, 8. * 2.034) && wider < smaller,
        "{wider} {smaller}"
    );
    assert!(near(peak(red, HdrGamut::Rec709, Pq), smaller));
    for (transfer, nits) in [(Pq, 10_000.), (Hlg, 1_000.)] {
        let bright = peak(white.map(|v| v * 200.), HdrGamut::Rec2020, transfer);
        assert!(
            near(bright, nits / GRAPHICS_WHITE_NITS),
            "{transfer:?} {bright}"
        );
        let gray = peak(white.map(|v| v * 3.), HdrGamut::Rec2020, transfer);
        assert!(near(gray, 3.), "{transfer:?} {gray}");
    }
    // HLG's light follows the whole pixel: its fullest red is less of it than a gray whose
    // signal is lower.
    let red = crate::color::mul(
        crate::color::inverse(HdrGamut::Rec2020.prophoto_to_rgb()),
        [200., 0., 0.],
    );
    let red = peak(red, HdrGamut::Rec2020, Hlg);
    assert!(red < 4., "{red}");
}

/// A PQ export carries light above graphics white as absolute luminance, no channel
/// above the limit, and a profile whose CICP names Rec. 2020 PQ; a linear one the
/// same light as floats.
#[test]
fn an_hdr_tiff_keeps_highlights_above_white() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = synthetic(96, 48);
    let recipe = hdr_recipe(&image);
    let photo = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    let pq = HdrOutput {
        gamut: HdrGamut::Rec2020,
        transfer: HdrTransfer::Pq,
        gain_map: false,
    };
    let (pixels, icc) = read(&export(&photo, &settings(Some(pq)), dir.path(), "pq")?)?;
    let white: Vec<f32> = pixels
        .iter()
        .map(|v| pq_decode(*v) / GRAPHICS_WHITE_NITS)
        .collect();
    let peak = white.iter().copied().fold(0f32, f32::max);
    assert!(peak > 2. && peak <= 16.02, "{peak}");
    let profile =
        moxcms::ColorProfile::new_from_slice(&icc).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let cicp = profile.cicp.expect("cicp");
    assert_eq!(
        (
            cicp.color_primaries as u8,
            cicp.transfer_characteristics as u8
        ),
        (9, 16)
    );
    let linear = HdrOutput {
        transfer: HdrTransfer::Linear,
        ..pq
    };
    let (floats, _) = read(&export(
        &photo,
        &settings(Some(linear)),
        dir.path(),
        "linear",
    )?)?;
    let float_peak = floats.iter().copied().fold(0f32, f32::max);
    assert!((float_peak / peak - 1.).abs() < 0.01, "{float_peak} {peak}");
    let hlg = HdrOutput {
        transfer: HdrTransfer::Hlg,
        ..pq
    };
    let (signal, _) = read(&export(&photo, &settings(Some(hlg)), dir.path(), "hlg")?)?;
    assert!(signal.iter().any(|v| *v > 0.75) && signal.iter().all(|v| *v <= 1.));
    Ok(())
}

/// An HDR export needs an HDR edit and a format that holds its encoding (HDR pixels
/// in a JPEG are refused); each is refused before anything is written.
#[test]
fn an_hdr_export_refuses_what_it_cannot_write() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = synthetic(32, 24);
    let mut recipe = hdr_recipe(&image);
    let output = Some(HdrOutput::default());
    recipe.hdr.enabled = false;
    let off = photo(
        image.clone(),
        &dir.path().join("in.dng"),
        dir.path(),
        recipe.clone(),
    );
    let error = export(&off, &settings(output), dir.path(), "off").unwrap_err();
    assert!(error.to_string().contains("HDR off"), "{error}");
    recipe.hdr.enabled = true;
    let on = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    let mut jpeg = settings(output);
    jpeg.choose_format(Format::Jpeg);
    assert!(export(&on, &jpeg, dir.path(), "jpeg").is_err());
    assert!(std::fs::read_dir(dir.path())?.all(|e| {
        e.map(|e| e.path().extension().is_none_or(|x| x != "tif"))
            .unwrap_or(true)
    }));
    Ok(())
}

/// An SDR export of an HDR edit is its SDR rendition: the edit with HDR off.
#[test]
fn an_sdr_export_of_an_hdr_edit_is_its_sdr_rendition() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = synthetic(32, 24);
    let recipe = hdr_recipe(&image);
    let mut off = recipe.clone();
    off.hdr.enabled = false;
    let a = export(
        &photo(
            image.clone(),
            &dir.path().join("in.dng"),
            dir.path(),
            recipe,
        ),
        &settings(None),
        dir.path(),
        "a",
    )?;
    let b = export(
        &photo(image, &dir.path().join("in.dng"), dir.path(), off),
        &settings(None),
        dir.path(),
        "b",
    )?;
    assert_eq!(read(&a)?.0, read(&b)?.0);
    Ok(())
}

/// An HDR JPEG XL export decodes in jxl-oxide with its header's PQ encoding and the
/// same light as the TIFF; linear light is TIFF only, and an SDR JPEG XL is sRGB.
#[test]
fn an_hdr_jpeg_xl_carries_the_same_light_as_the_tiff() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = synthetic(64, 32);
    let recipe = hdr_recipe(&image);
    let photo = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    let pq = HdrOutput {
        gamut: HdrGamut::DisplayP3,
        transfer: HdrTransfer::Pq,
        gain_map: false,
    };
    let tiff = export(&photo, &settings(Some(pq)), dir.path(), "pq")?;
    let mut jxl_settings = settings(Some(pq));
    jxl_settings.choose_format(Format::Jxl);
    jxl_settings.jxl_lossy = false;
    let target = dir.path().join("pq.jxl");
    job::run(
        photo.clone(),
        &jxl_settings,
        &target,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    let bytes = std::fs::read(&target)?;
    let decoded = jxl_oxide::JxlImage::builder()
        .read(std::io::Cursor::new(&bytes))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let encoding = format!("{:?}", decoded.image_header().metadata.colour_encoding);
    assert!(
        encoding.contains("P3") && encoding.contains("Pq"),
        "{encoding}"
    );
    let frame = decoded
        .render_frame(0)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let signal: Vec<u16> = frame
        .image_all_channels()
        .buf()
        .iter()
        .map(|v| (v * 65535.).round() as u16)
        .collect();
    let (from_tiff, _) = read(&tiff)?;
    let tiff_signal: Vec<u16> = from_tiff
        .iter()
        .map(|v| (v * 65535.).round() as u16)
        .collect();
    assert_eq!(
        signal, tiff_signal,
        "lossless: the JPEG XL holds the TIFF's samples"
    );
    let mut linear = jxl_settings.clone();
    linear.choose_hdr(Some(HdrOutput {
        transfer: HdrTransfer::Linear,
        ..pq
    }));
    assert!(linear.hdr_output().is_err());
    // An SDR JPEG XL holds exactly the PNG's 8-bit sRGB samples.
    let mut sdr = jxl_settings;
    sdr.choose_hdr(None);
    let sdr_jxl = dir.path().join("sdr.jxl");
    job::run(
        photo.clone(),
        &sdr,
        &sdr_jxl,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    let mut png = sdr.clone();
    png.choose_format(Format::Png);
    let sdr_png = dir.path().join("sdr.png");
    job::run(
        photo,
        &png,
        &sdr_png,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    let decoded = jxl_oxide::JxlImage::builder()
        .read(std::io::Cursor::new(std::fs::read(&sdr_jxl)?))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let encoding = format!("{:?}", decoded.image_header().metadata.colour_encoding);
    assert!(encoding.contains("Srgb"), "{encoding}");
    let frame = decoded
        .render_frame(0)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let samples: Vec<u8> = frame
        .image_all_channels()
        .buf()
        .iter()
        .map(|v| (v * 255.).round() as u8)
        .collect();
    let png_samples = image::open(&sdr_png)?.to_rgb8().into_raw();
    assert_eq!(samples, png_samples);
    sdr.choose_color_space(crate::color::OutputSpace::AdobeRgb);
    assert!(sdr.output_space().is_err());
    Ok(())
}

/// A lossy HDR JPEG XL export (the Export dialog's JPEG XL quality, without Lossless)
/// decodes in jxl-oxide with its header's encoding (PQ in Display P3, HLG in Rec. 2020
/// with HLG's 1,000 cd/m² reference display) and within a few hundredths of a stop of
/// the TIFF's light, above graphics white too. Compared on the fixture's neutral rows:
/// its other rows are camera primaries far outside BT.709, whose negative channels
/// jxl-oxide clips when it converts XYB's light to the file's primaries (color on a
/// photo is measured in docs/records/hdr-stage1-results.md).
#[test]
fn a_lossy_hdr_jpeg_xl_carries_the_tiffs_light() -> Result<()> {
    use crate::color::hdr_output::hlg_decode;
    let dir = tempfile::tempdir()?;
    let image = synthetic(96, 64);
    let recipe = hdr_recipe(&image);
    let photo = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    for (gamut, transfer, encoding, target_nits) in [
        (HdrGamut::DisplayP3, HdrTransfer::Pq, ["P3", "Pq"], None),
        (
            HdrGamut::Rec2020,
            HdrTransfer::Hlg,
            ["Bt2100", "Hlg"],
            Some(1000.),
        ),
    ] {
        let output = HdrOutput {
            gamut,
            transfer,
            gain_map: false,
        };
        let name = format!("{}-{}", gamut.cicp(), transfer.cicp());
        let tiff = export(&photo, &settings(Some(output)), dir.path(), &name)?;
        let mut s = settings(Some(output));
        s.choose_format(Format::Jxl);
        s.jxl_lossy = true;
        s.quality = 92;
        let target = dir.path().join(format!("{name}.jxl"));
        job::run(
            photo.clone(),
            &s,
            &target,
            Replace::NoClobber,
            None,
            Cancel::NEVER,
            |_| {},
        )?;
        let decoded = jxl_oxide::JxlImage::builder()
            .read(std::io::Cursor::new(std::fs::read(&target)?))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let header = decoded.image_header();
        assert!(header.metadata.xyb_encoded, "{name}: lossy");
        let target_nits = target_nits.unwrap_or_else(|| brightest_nits(&tiff, gamut));
        let target = header.metadata.tone_mapping.intensity_target;
        assert!(
            target >= target_nits && target - target_nits <= 2.,
            "{name}: {target} for {target_nits}"
        );
        let signalled = format!("{:?}", header.metadata.colour_encoding);
        assert!(
            encoding.iter().all(|e| signalled.contains(e)),
            "{signalled}"
        );
        let frame = decoded
            .render_frame(0)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let weights = gamut.luminance();
        let light = |p: &[f32]| {
            let p = [p[0], p[1], p[2]];
            match transfer {
                HdrTransfer::Hlg => hlg_decode(p.map(|v| v.clamp(0., 1.)), weights),
                _ => p.map(|v| pq_decode(v) / GRAPHICS_WHITE_NITS),
            }
        };
        // The neutral rows: the last sixth (`synthetic`).
        let neutral = (96 * 64 - 96 * 64 / 6) * 3;
        let ours: Vec<[f32; 3]> = frame.image_all_channels().buf()[neutral..]
            .chunks(3)
            .map(light)
            .collect();
        let (from_tiff, _) = read(&tiff)?;
        let theirs: Vec<[f32; 3]> = from_tiff[neutral..].chunks(3).map(light).collect();
        let y = |p: &[f32; 3]| (0..3).map(|c| weights[c] * p[c]).sum::<f32>();
        let errors = |above: bool| {
            let mut e: Vec<f32> = theirs
                .iter()
                .zip(&ours)
                .filter(|(t, _)| if above { y(t) > 1. } else { y(t) > 0.05 })
                .map(|(t, o)| (y(o).max(1e-6) / y(t)).log2().abs())
                .collect();
            e.sort_by(f32::total_cmp);
            assert!(e.len() > 50, "{name}: {} pixels", e.len());
            (e[e.len() / 2], e[e.len() * 95 / 100])
        };
        for above in [false, true] {
            let (median, p95) = errors(above);
            assert!(
                median < 0.03 && p95 < 0.1,
                "{name} above white {above}: {median} {p95}"
            );
        }
    }
    Ok(())
}

/// The brightest channel, in cd/m², of a PQ TIFF's light in its own primaries and in
/// BT.709's: what a PQ JPEG XL of the same pixels gives as its intensity target.
fn brightest_nits(tiff: &Path, gamut: HdrGamut) -> f32 {
    let to_709 = crate::color::mul_matrix(
        HdrGamut::Rec709.prophoto_to_rgb(),
        crate::color::inverse(gamut.prophoto_to_rgb()),
    );
    read(tiff)
        .unwrap()
        .0
        .chunks(3)
        .flat_map(|p| {
            let nits = [p[0], p[1], p[2]].map(pq_decode);
            nits.into_iter().chain(crate::color::mul(to_709, nits))
        })
        .fold(0f32, f32::max)
}

/// The boxes of a JPEG XL container (ISO/IEC 18181-2), by type, with their payloads.
fn jxl_boxes(bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = bytes[at + 4..at + 8].try_into().unwrap();
        out.push((kind, &bytes[at + 8..at + size]));
        at += size;
    }
    out
}

/// A lossless HDR JPEG XL holds 16-bit modular samples, which need wider buffers than
/// codestream Level 5 allows (ISO/IEC 18181-1; libjxl's encoder says "Too high modular
/// bit depth"). Its container declares Level 10 in a `jxll` box before the codestream,
/// as cjxl's lossless 16-bit files do, and still opens in RAWmakase as an HDR file. A
/// lossy one (XYB), an SDR one and a gain map's (8-bit) are Level 5, which needs no box.
#[test]
fn a_lossless_hdr_jpeg_xl_declares_level_10() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = synthetic(32, 24);
    let recipe = hdr_recipe(&image);
    let photo = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    let pq = HdrOutput {
        gamut: HdrGamut::Rec2020,
        transfer: HdrTransfer::Pq,
        gain_map: false,
    };
    let gain_map = HdrOutput {
        gamut: HdrGamut::Rec709,
        gain_map: true,
        ..Default::default()
    };
    for (name, output, lossy, level) in [
        ("lossless", Some(pq), false, Some(10)),
        ("lossy", Some(pq), true, None),
        ("sdr", None, false, None),
        ("gain-map", Some(gain_map), false, None),
    ] {
        let mut s = settings(output);
        s.choose_format(Format::Jxl);
        s.jxl_lossy = lossy;
        let target = dir.path().join(format!("{name}.jxl"));
        job::run(
            photo.clone(),
            &s,
            &target,
            Replace::NoClobber,
            None,
            Cancel::NEVER,
            |_| {},
        )?;
        let bytes = std::fs::read(&target)?;
        let boxes = jxl_boxes(&bytes);
        let kinds: Vec<&[u8; 4]> = boxes.iter().map(|(k, _)| k).collect();
        let declared = boxes
            .iter()
            .find(|(k, _)| k == b"jxll")
            .map(|(_, payload)| payload.to_vec());
        assert_eq!(declared, level.map(|l| vec![l]), "{name}: {kinds:?}");
        if level.is_some() {
            let at = |kind: &[u8; 4]| kinds.iter().position(|k| *k == kind);
            assert_eq!(at(b"jxll"), Some(2), "{name}: right after ftyp: {kinds:?}");
            assert!(at(b"jxll") < at(b"jxlc"), "{name}: {kinds:?}");
            // RAWmakase's own reader still opens it as an HDR file.
            let crate::photo::Opened::Rendered(reopened) = crate::photo::open_source(
                &target,
                &crate::photo::LensProfiles::none(),
                Cancel::NEVER,
            )?
            else {
                anyhow::bail!("{name}: a JPEG XL opens as rendered");
            };
            assert!(reopened.metadata.hdr_source.is_some(), "{name}");
        }
    }
    Ok(())
}

/// An HDR export never uses the SDR color space: one left from a TIFF export
/// (Adobe RGB) doesn't stop an HDR JPEG XL. The target's format is checked against
/// the transfer before anything renders: linear light into a .jxl is refused.
#[test]
fn an_hdr_export_checks_its_own_encoding_in_the_targets_format() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = synthetic(32, 24);
    let recipe = hdr_recipe(&image);
    let photo = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    let mut s = settings(Some(HdrOutput::default()));
    s.choose_color_space(crate::color::OutputSpace::AdobeRgb);
    s.choose_format(Format::Jxl);
    assert!(s.check_output().is_ok());
    let target = dir.path().join("kept.jxl");
    job::run(
        photo.clone(),
        &s,
        &target,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    assert!(target.exists());
    let mut linear = settings(Some(HdrOutput {
        transfer: HdrTransfer::Linear,
        ..Default::default()
    }));
    linear.choose_format(Format::Tiff);
    let wrong = dir.path().join("linear.jxl");
    let error = job::run(
        photo,
        &linear,
        &wrong,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )
    .unwrap_err();
    assert!(error.to_string().contains("Linear"), "{error}");
    assert!(!wrong.exists());
    Ok(())
}

/// A gain-map JPEG: its base is the SDR rendition (the plain SDR JPEG export's
/// pixels, as `image` decodes both), its MPF index finds the gain map, and the map
/// with its ISO 21496-1 metadata turns the base back into the master's light.
#[test]
fn a_gain_map_jpeg_rebuilds_the_master_from_its_sdr_base() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = synthetic(96, 48);
    let mut recipe = hdr_recipe(&image);
    recipe.hdr.limit = 8.;
    let photo = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    let gain = HdrOutput {
        gamut: HdrGamut::Rec709,
        gain_map: true,
        ..Default::default()
    };
    let mut s = settings(Some(gain));
    s.choose_format(Format::Jpeg);
    s.quality = 100;
    let target = dir.path().join("gm.jpg");
    job::run(
        photo.clone(),
        &s,
        &target,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    let bytes = std::fs::read(&target)?;
    // The MPF index: the second entry's size and offset from the TIFF header.
    let mpf = bytes.windows(4).position(|w| w == b"MPF\0").expect("MPF");
    let tiff = mpf + 4;
    let field = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let (size, offset) = (field(tiff + 50 + 20), field(tiff + 50 + 24));
    let map_jpeg = &bytes[tiff + offset..];
    assert_eq!(map_jpeg.len(), size);
    assert!(map_jpeg.starts_with(&[0xff, 0xd8]));
    let iso = map_jpeg
        .windows(28)
        .position(|w| w == b"urn:iso:std:iso:ts:21496:-1\0")
        .expect("ISO 21496-1 metadata");
    let meta = &map_jpeg[iso + 28..];
    let rational = |at: usize| {
        i32::from_be_bytes(meta[at..at + 4].try_into().unwrap()) as f32
            / u32::from_be_bytes(meta[at + 4..at + 8].try_into().unwrap()) as f32
    };
    let (min, max) = (rational(21), rational(29));
    // The base is the SDR rendition, as the SDR JPEG export writes it.
    let mut sdr = settings(None);
    sdr.choose_format(Format::Jpeg);
    sdr.quality = 100;
    let plain = dir.path().join("sdr.jpg");
    job::run(
        photo,
        &sdr,
        &plain,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    let base = image::load_from_memory(&bytes)?.to_rgb8();
    assert_eq!(base.as_raw(), image::open(&plain)?.to_rgb8().as_raw());
    // Applied at full weight, the map brings back light above white.
    let map = image::load_from_memory(map_jpeg)?.to_luma8();
    let k = 1. / 64.;
    let peak = base
        .pixels()
        .zip(map.pixels())
        .map(|(b, g)| {
            let gain = (min + (max - min) * g.0[0] as f32 / 255.).exp2();
            let lin = b.0.map(|v| crate::color::srgb_decode(v as f32 / 255.));
            let [r, g, b] = lin.map(|v| (v + k) * gain - k);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        })
        .fold(0f32, f32::max);
    assert!(peak > 2., "{peak}");
    // The alternate's headroom is that light's, not the limit's 8 stops.
    let headroom = rational(13);
    assert!(
        (headroom - peak.log2()).abs() < 0.05 && headroom < 7.,
        "{headroom} {}",
        peak.log2()
    );
    Ok(())
}

/// A gain-map JPEG XL: its base decodes (jxl-oxide, which leaves the `jhgm` box
/// alone) as the SDR JPEG XL export's pixels, and its `jhgm` box holds the ISO 21496-1
/// metadata and the map's codestream, which decodes to the map's size.
#[test]
fn a_gain_map_jpeg_xl_carries_its_base_and_map() -> Result<()> {
    for lossy in [false, true] {
        gain_map_jpeg_xl(lossy)?;
    }
    Ok(())
}

/// [`a_gain_map_jpeg_xl_carries_its_base_and_map`], lossless or lossy: a lossy one's
/// base is the lossy SDR export, and its map is lossy too.
fn gain_map_jpeg_xl(lossy: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = synthetic(48, 32);
    let recipe = hdr_recipe(&image);
    let photo = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    let gain = HdrOutput {
        gamut: HdrGamut::Rec709,
        gain_map: true,
        ..Default::default()
    };
    let mut s = settings(Some(gain));
    s.choose_format(Format::Jxl);
    s.jxl_lossy = lossy;
    let target = dir.path().join("gm.jxl");
    job::run(
        photo.clone(),
        &s,
        &target,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    let mut sdr = settings(None);
    sdr.choose_format(Format::Jxl);
    sdr.jxl_lossy = lossy;
    let plain = dir.path().join("sdr.jxl");
    job::run(
        photo,
        &sdr,
        &plain,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    let pixels = |path: &Path| -> Result<Vec<f32>> {
        let image = jxl_oxide::JxlImage::builder()
            .read(std::io::Cursor::new(std::fs::read(path)?))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let frame = image.render_frame(0).map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(frame.image_all_channels().buf().to_vec())
    };
    assert_eq!(pixels(&target)?, pixels(&plain)?);
    // The boxes, by their 8-byte headers.
    let bytes = std::fs::read(&target)?;
    let mut at = 12;
    let mut bundle = None;
    while at + 8 <= bytes.len() {
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        if &bytes[at + 4..at + 8] == b"jhgm" {
            bundle = Some(&bytes[at + 8..at + size]);
        }
        at += size;
    }
    let bundle = bundle.expect("jhgm box");
    let meta = u16::from_be_bytes([bundle[1], bundle[2]]) as usize;
    assert_eq!(meta, 61);
    let codestream = &bundle[3 + meta + 1 + 4..];
    let map = jxl_oxide::JxlImage::builder()
        .read(std::io::Cursor::new(codestream))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let size = &map.image_header().size;
    assert_eq!((size.width, size.height), (48, 32));
    assert_eq!(map.image_header().metadata.xyb_encoded, lossy);
    Ok(())
}

/// A lossless HDR JPEG XL of a grainy photo with a pure black area, PQ or HLG, opens
/// in RAWmakase. With zune-jpegxl 0.5.2 as the lossless encoder, both were written
/// as files no decoder could read (etemesi254/zune-image#511), and the export still
/// succeeded.
#[test]
fn a_lossless_hdr_jpeg_xl_of_grain_beside_black_opens() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (w, h) = (512u32, 384u32);
    let mut image = synthetic(w, h);
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut grain = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        ((state >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.04
    };
    for (i, p) in image.pixels.iter_mut().enumerate() {
        *p = if i as u32 / w >= h * 6 / 10 {
            [0.; 3]
        } else {
            [0.18 + grain(), 0.18 + grain(), 0.18 + grain()]
        };
    }
    let recipe = hdr_recipe(&image);
    let photo = photo(image, &dir.path().join("in.dng"), dir.path(), recipe);
    for transfer in [HdrTransfer::Pq, HdrTransfer::Hlg] {
        let mut s = settings(Some(HdrOutput {
            gamut: HdrGamut::Rec2020,
            transfer,
            gain_map: false,
        }));
        s.choose_format(Format::Jxl);
        s.jxl_lossy = false;
        let target = dir.path().join(format!("{transfer:?}.jxl"));
        job::run(
            photo.clone(),
            &s,
            &target,
            Replace::NoClobber,
            None,
            Cancel::NEVER,
            |_| {},
        )?;
        crate::photo::open_source(&target, &crate::photo::LensProfiles::none(), Cancel::NEVER)
            .map_err(|e| anyhow::anyhow!("{transfer:?}: {e}"))?;
    }
    Ok(())
}

/// Camera Raw SDR rendition works through `job::run` for plain SDR exports (with
/// output sharpening), produces a gain-map base matching the plain Camera Raw SDR
/// export, and falls back to HDR-off with a `sdr_fallback` note when the HDR master
/// refuses the edit.
#[test]
fn camera_raw_sdr_export_gain_map_and_fallback() -> Result<()> {
    use crate::model::hdr::SdrRenditionMode;
    use crate::model::output_sharpening::{OutputSharpening, SharpenAmount, SharpenMedia};

    let dir = tempfile::tempdir()?;
    let image = synthetic(96, 64);
    let mut recipe = hdr_recipe(&image);
    recipe.hdr.sdr.blend = 0.6;
    let p = photo(
        image.clone(),
        &dir.path().join("in.dng"),
        dir.path(),
        recipe.clone(),
    );

    let mut s_off = settings(None);
    s_off.choose_format(Format::Png);
    let off_path = dir.path().join("off.png");
    let off_noted = job::run(
        p.clone(),
        &s_off,
        &off_path,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    assert!(off_noted.sdr_fallback.is_none());

    let mut s_cr = s_off.clone();
    s_cr.choose_sdr_rendition(Some(SdrRenditionMode::CameraRaw));
    let cr_path = dir.path().join("cr.png");
    let cr_noted = job::run(
        p.clone(),
        &s_cr,
        &cr_path,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    assert!(cr_noted.sdr_fallback.is_none());
    let off_bytes = image::open(&off_path)?.to_rgb8().into_raw();
    let cr_bytes = image::open(&cr_path)?.to_rgb8().into_raw();
    assert_ne!(
        off_bytes, cr_bytes,
        "Camera Raw SDR must differ from HDR-off"
    );

    // Output sharpening applies on the Camera Raw SDR plain export path.
    let mut s_sharp = s_cr.clone();
    s_sharp.output_sharpening = OutputSharpening {
        enabled: true,
        media: SharpenMedia::Screen,
        amount: SharpenAmount::High,
        ..Default::default()
    };
    let sharp_path = dir.path().join("cr_sharp.png");
    job::run(
        p.clone(),
        &s_sharp,
        &sharp_path,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    assert_ne!(
        image::open(&sharp_path)?.to_rgb8().into_raw(),
        cr_bytes,
        "output sharpening must apply to Camera Raw SDR export"
    );

    // Gain-map JPEG base uses Camera Raw SDR and matches a plain Camera Raw SDR JPEG.
    let mut gm = ExportSettings {
        include: Include::AllExceptCameraRaw,
        quality: 95,
        ..Default::default()
    };
    gm.choose_format(Format::Jpeg);
    gm.choose_sdr_rendition(Some(SdrRenditionMode::CameraRaw));
    let plain_jpg = dir.path().join("plain_cr.jpg");
    job::run(
        p.clone(),
        &gm,
        &plain_jpg,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    gm.choose_hdr(Some(HdrOutput {
        gamut: HdrGamut::Rec709,
        gain_map: true,
        ..Default::default()
    }));
    let gm_jpg = dir.path().join("gm_cr.jpg");
    let gm_noted = job::run(
        p,
        &gm,
        &gm_jpg,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    assert!(gm_noted.sdr_fallback.is_none());
    assert_eq!(
        image::open(&gm_jpg)?.to_rgb8().into_raw(),
        image::open(&plain_jpg)?.to_rgb8().into_raw(),
        "gain-map base must match plain Camera Raw SDR JPEG"
    );

    // Master-refused HDR edit falls back to HDR-off and populates sdr_fallback.
    let mut refused_recipe = recipe;
    refused_recipe.effects.clarity = 0.6;
    let refused_photo = photo(
        image,
        &dir.path().join("refused.dng"),
        dir.path(),
        refused_recipe,
    );
    let refused_off_path = dir.path().join("refused_off.png");
    job::run(
        refused_photo.clone(),
        &s_off,
        &refused_off_path,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    let refused_cr_path = dir.path().join("refused_cr.png");
    let refused_noted = job::run(
        refused_photo,
        &s_cr,
        &refused_cr_path,
        Replace::NoClobber,
        None,
        Cancel::NEVER,
        |_| {},
    )?;
    assert!(
        refused_noted
            .sdr_fallback
            .as_deref()
            .is_some_and(|r| r.contains("Clarity")),
        "{:?}",
        refused_noted.sdr_fallback
    );
    assert_eq!(
        image::open(&refused_cr_path)?.to_rgb8().into_raw(),
        image::open(&refused_off_path)?.to_rgb8().into_raw(),
        "refused HDR edit must fall back to exact HDR-off pixels"
    );
    Ok(())
}
