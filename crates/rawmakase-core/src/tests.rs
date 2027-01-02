//! The library used as an app uses it, on a color-chart DNG.
use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn chart() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/charts/synthetic-d65.dng")
}

fn context() -> Context {
    Context::builder().build().unwrap()
}

/// Adobe Default, which photos start from without other raw defaults.
fn adobe() -> Defaults {
    context().raw_defaults(&RawDefaults::default())
}

/// An export to `target` with `settings`, replacing a file there when
/// `replace`.
#[cfg(feature = "export")]
fn request(target: impl Into<PathBuf>, settings: &ExportSettings, replace: bool) -> ExportRequest {
    let mut request = ExportRequest::new(target);
    request.settings = settings.clone();
    if replace {
        request.existing = Existing::Replace;
    }
    request
}

/// The chart copied into `dir`, for a test that changes or replaces it.
fn chart_in(dir: &Path) -> PathBuf {
    let copy = dir.join("chart.dng");
    std::fs::copy(chart(), &copy).unwrap();
    copy
}

/// The handles an app shares between threads can be, and a renderer can move
/// to the thread that keeps it.
#[test]
fn handles_are_send_and_sync_where_the_docs_say() {
    fn shared<T: Send + Sync>() {}
    fn movable<T: Send>() {}
    shared::<Context>();
    shared::<Photo>();
    shared::<Image>();
    shared::<Error>();
    shared::<RenderLoop>();
    shared::<RenderJob>();
    movable::<Rendered>();
    movable::<Renderer>();
    movable::<Frame>();
}

/// Whether this system decodes a HEIC's pixels: macOS, and Linux with
/// libheif; not Windows, whose extensions CI lacks. Where
/// RAWMAKASE_REQUIRE_HEIF is set, a missing decoder fails rather than skips.
fn heic_decodes() -> bool {
    let decoder = rawmakase_decode::raster::heif_decoder();
    let decodes = !cfg!(windows) && decoder.is_ok();
    if !decodes {
        assert!(
            std::env::var_os("RAWMAKASE_REQUIRE_HEIF").is_none(),
            "a HEIC decoder is required: {decoder:?}"
        );
        eprintln!("HEIC not tested: {decoder:?}");
    }
    decodes
}

/// Runs `work` on a thread of `kb` kilobytes of stack, as an app's own
/// thread would call the library.
fn on_a_stack_of(kb: usize, work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(kb * 1024)
        .spawn(work)
        .unwrap()
        .join()
        .unwrap();
}

/// The library's whole path, opening, a full decode, an edit of the tones and
/// local contrast, a render and an export, runs on a thread of a quarter
/// megabyte of stack, so an app may call it from any thread it has (Swift's
/// secondary threads have half a megabyte). Pixel work runs on rayon's pool.
#[test]
#[cfg(feature = "export")]
fn the_whole_path_runs_on_a_small_stack() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("small-stack.jpg");
    on_a_stack_of(256, move || {
        let ctx = context();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        for (parameter, value) in [
            (Parameter::Exposure, 0.5),
            (Parameter::Contrast, 0.4),
            (Parameter::Highlights, -0.6),
            (Parameter::Shadows, 0.5),
            (Parameter::Clarity, 0.3),
            (Parameter::Dehaze, 0.2),
            (Parameter::Texture, 0.2),
        ] {
            photo.set(&mut recipe, parameter, value).unwrap();
        }
        let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
        ctx.render(&image, &recipe, View::Fit(2048), Cancel::NEVER)
            .unwrap();
        photo
            .export(&recipe, &ExportRequest::new(&out), Cancel::NEVER, |_| {})
            .unwrap();
        assert!(out.exists());
    });
}

/// A rendered file opens, decodes and renders on the same quarter megabyte,
/// and an AVIF, whose AV1 decoder opens with a larger frame (about 336 KB
/// measured, 400 KB built at `opt-level` 3), on the half megabyte Swift's
/// secondary threads have. The HEIC is opened where this system decodes one:
/// macOS, and Linux with libheif, which CI's Arch job requires
/// (RAWMAKASE_REQUIRE_HEIF).
#[test]
fn a_rendered_file_runs_on_a_small_stack() {
    let formats = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/data/formats");
    for (name, kb) in [
        ("ultrahdr.jpg", 256),
        ("corners.png", 256),
        ("metadata.heic", 256),
        ("metadata.jxl", 256),
        ("metadata.webp", 256),
        ("ten-bit.avif", 512),
    ] {
        if name.ends_with(".heic") && !heic_decodes() {
            continue;
        }
        let path = formats.join(name);
        on_a_stack_of(kb, move || {
            let ctx = context();
            let photo = ctx.open(&path, Cancel::NEVER).unwrap();
            let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
            let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
            ctx.render(&image, &recipe, View::Fit(2048), Cancel::NEVER)
                .unwrap();
        });
    }
}

#[test]
fn a_photo_opens_with_its_metadata_and_a_valid_starting_recipe() {
    let photo = context().open(chart(), Cancel::NEVER).unwrap();
    assert_eq!(photo.path(), chart());
    let m = photo.metadata();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    // The decode's own facts, as the photo shows them.
    assert_eq!(*m, Metadata::of(&image.camera().metadata));
    assert!(m.width > 0 && m.height > 0 && !m.make.is_empty() && !m.rendered);
    // Adobe's profiles fit every camera the chart's could be.
    assert!(photo.profiles().iter().all(|p| !p.name().is_empty()));
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    recipe.validate().unwrap();
    assert_eq!(recipe.0.exposure, 0.);
}

#[test]
fn a_file_that_is_not_there_is_missing_and_one_not_a_photo_unsupported() {
    let e = context()
        .open("/nonexistent/photo.dng", Cancel::NEVER)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Missing(Missing::File), "{e:#}");
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("notes.dng");
    std::fs::write(&text, b"not a photo").unwrap();
    let e = context().open(&text, Cancel::NEVER).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e:#}");
}

/// A RAW saved under a rendered file's name, as a Kodak DCS's TIFF and a
/// Raspberry Pi's JPEG are, opens as the RAW it is and decodes, and an open
/// of one cancelled before it starts is cancelled; a TIFF and a JPEG that are
/// rendered files open as rendered files.
#[test]
fn a_raw_saved_as_a_tiff_or_a_jpeg_opens_as_a_raw() {
    use rawmakase_decode::raw::saved_as_rendered_test_support as saved;
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes, make) in [
        ("scan.tif", saved::kodak_dcs_tiff(), "Kodak"),
        ("pi.jpg", saved::raspberry_pi_jpeg(), "Broadcom"),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let stop = AtomicBool::new(true);
        let e = context().open(&path, Cancel::new(&stop)).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Cancelled, "{name}: {e:#}");
        let photo = context().open(&path, Cancel::NEVER).unwrap();
        let m = photo.metadata();
        assert!(!m.rendered && m.make == make, "{name}: {m:?}");
        let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
        assert_eq!(
            (
                image.camera().metadata.width,
                image.camera().metadata.height
            ),
            (m.width, m.height),
            "{name}"
        );
    }
    let rgb = ::image::RgbImage::from_pixel(4, 2, ::image::Rgb([200, 100, 50]));
    for name in ["export.tif", "export.jpg"] {
        let path = dir.path().join(name);
        rgb.save(&path).unwrap();
        let photo = context().open(&path, Cancel::NEVER).unwrap();
        assert!(photo.metadata().rendered, "{name}");
    }
}

/// A file of a kind the readers know but don't read, an AVIF that needs a
/// crop applied here, is unsupported: an app says so and moves on.
#[test]
fn a_file_its_readers_refuse_is_unsupported() {
    let cropped = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/data/formats/cropped.avif");
    let e = context().open(&cropped, Cancel::NEVER).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e:#}");
    assert!(format!("{e:#}").contains("clap"), "{e:#}");
}

/// A decode reads the file again, and refuses one that is no longer the file
/// opened, so a replaced photo is never shown as the one opened.
#[test]
fn a_decode_refuses_a_file_changed_since_it_was_opened() {
    let dir = tempfile::tempdir().unwrap();
    let path = chart_in(dir.path());
    let photo = context().open(&path, Cancel::NEVER).unwrap();
    photo.decode(Decode::Half, Cancel::NEVER).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.push(0);
    std::fs::write(&path, bytes).unwrap();
    let e = photo.decode(Decode::Half, Cancel::NEVER).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Changed, "{e:#}");
    std::fs::remove_file(&path).unwrap();
    let e = photo.decode(Decode::Full, Cancel::NEVER).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Missing(Missing::File), "{e:#}");
}

/// A cancelled open or decode returns the cancelled kind, the fast paths
/// (a rendered file, the cache's copy) included; a file only touched since
/// it was opened is still the photo.
#[test]
fn cancel_is_heard_everywhere_and_a_touched_file_is_the_same_photo() {
    let dir = tempfile::tempdir().unwrap();
    let path = chart_in(dir.path());
    let ctx = Context::builder()
        .cache(dir.path().join("cache"), CacheLimits::default(), "test")
        .build()
        .unwrap();
    let stop = AtomicBool::new(true);
    let e = ctx.open(&path, Cancel::new(&stop)).unwrap_err();
    assert!(e.is_cancelled(), "{e:#}");
    let photo = ctx.open(&path, Cancel::NEVER).unwrap();
    photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let e = photo.decode(Decode::Full, Cancel::new(&stop)).unwrap_err();
    assert!(e.is_cancelled(), "a cache hit is cancelled too: {e:#}");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    photo.decode(Decode::Half, Cancel::NEVER).unwrap();
}

/// What a view's size is said to be is what the renderer gives it, for a
/// straightened photo whose sizes round, at any edge.
#[test]
fn an_image_s_size_at_a_view_is_its_frame_s() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    recipe.0.straighten = 7.3;
    let mut renderer = ctx.renderer();
    for view in [View::Full, View::Fit(101), View::Fit(333), View::Fit(640)] {
        let frame = renderer
            .render(&image, &recipe, view, Cancel::NEVER)
            .unwrap();
        assert_eq!(
            image.size_in(&recipe, view).unwrap(),
            (frame.width(), frame.height()),
            "{view:?}"
        );
    }
    let draft = renderer
        .render_draft(&image, &recipe, View::Fit(400), Cancel::NEVER)
        .unwrap();
    assert!(
        !draft.is_draft(),
        "a photo too small for a draft is rendered whole"
    );
}

/// A photo starts from the raw defaults it is given: the preset they name.
#[test]
fn a_photo_starts_from_the_raw_defaults_it_is_given() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let adobe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let (presets, _) = ctx.presets();
    let starts = presets
        .iter()
        .filter(|p| p.is_builtin() && p.id().starts_with("builtin:"))
        .map(|preset| {
            let choices = RawDefaults {
                master: DefaultChoice::preset(preset),
                ..Default::default()
            };
            let defaults = ctx.raw_defaults(&choices);
            assert_eq!(defaults.choices(), choices);
            photo.starting_recipe(&defaults).unwrap().recipe
        });
    let mut starts = starts.peekable();
    assert!(starts.peek().is_some(), "built-in presets");
    assert!(
        starts.any(|start| start != adobe),
        "a built-in preset as the defaults changes where a photo starts"
    );
}

/// Temp and Tint bring the white balance the renderer multiplies by along; a
/// value a recipe may not hold changes nothing.
#[test]
fn setting_a_parameter_follows_the_models_rules() {
    let photo = context().open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let before = recipe.0.wb;
    photo
        .set(&mut recipe, Parameter::Temperature, 3200.)
        .unwrap();
    assert_eq!(recipe.0.temperature, 3200.);
    assert_ne!(recipe.0.wb, before, "white balance follows Temp");
    assert_eq!(photo.value(&recipe, Parameter::Temperature), 3200.);
    photo.set(&mut recipe, Parameter::Exposure, 1.25).unwrap();
    assert_eq!(recipe.0.exposure, 1.25);
    let kept = recipe.clone();
    for value in [f32::NAN, 100., -100.] {
        let e = photo
            .set(&mut recipe, Parameter::Exposure, value)
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Invalid);
    }
    assert_eq!(recipe, kept);
    assert_eq!(
        Parameter::named("temperature"),
        Some(Parameter::Temperature)
    );
}

/// A recipe saved whole reads back as it was, its spots, masks and profile
/// with it; text that isn't one is invalid.
#[test]
fn a_recipe_reads_back_from_its_saved_form() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    photo.set(&mut recipe, Parameter::Exposure, 0.7).unwrap();
    recipe.0.straighten = 2.5;
    use rawmakase_model::model::retouch::{RetouchMode, RetouchOp, RetouchShape};
    recipe.0.add_retouch(RetouchOp {
        mode: RetouchMode::Clone,
        shape: RetouchShape::Spot {
            center: [0.3, 0.3],
            radius: 0.05,
        },
        feather: 0.5,
        opacity: 1.,
        offset: [0.2, 0.],
        patch: None,
    });
    assert!(recipe.profile().is_some());
    let text = recipe.to_json();
    assert_eq!(Recipe::from_json(&text).unwrap(), recipe);
    for refused in [
        "",
        "{}",
        r#"{"schema": 999, "pipeline": 999, "recipe": {}}"#,
    ] {
        let e = Recipe::from_json(refused).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Invalid, "{refused:?}: {e:#}");
    }
    // Saved whole at a path, over what was there, and read back; a file
    // that isn't there is missing, one that isn't a recipe invalid.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("edit.json");
    std::fs::write(&file, "an earlier save").unwrap();
    recipe.save_to(&file).unwrap();
    assert_eq!(Recipe::load_from(&file).unwrap(), recipe);
    let missing = Recipe::load_from(dir.path().join("none.json")).unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::Missing(Missing::File));
    std::fs::write(&file, "{}").unwrap();
    let e = Recipe::load_from(&file).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid);
    assert!(format!("{e}").contains(&file.display().to_string()), "{e}");
    std::fs::write(&file, [0xff, 0xfe, 0xfd]).unwrap();
    assert_eq!(
        Recipe::load_from(&file).unwrap_err().kind(),
        ErrorKind::Invalid
    );
    // A recipe that doesn't validate is not saved over the last good one.
    std::fs::write(&file, "the last save").unwrap();
    let mut broken = recipe.clone();
    broken.0.exposure = f32::NAN;
    assert_eq!(
        broken.save_to(&file).unwrap_err().kind(),
        ErrorKind::Invalid
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "the last save");
    // A save that can't be put in place (over a folder) leaves nothing
    // beside it, and says where it was to go.
    let folder = dir.path().join("folder");
    std::fs::create_dir(&folder).unwrap();
    let e = recipe.save_to(&folder).unwrap_err();
    assert!(
        format!("{e:#}").contains(&folder.display().to_string()),
        "{e:#}"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

/// A preset's Upright mode is measured for the photo when it is applied with
/// the full decode, so a render shows what an export writes; with a
/// half-size draft, which gives other corrections, or no image, it is left
/// for the export.
#[test]
fn a_presets_upright_is_measured_on_a_full_decode() {
    use rawmakase_model::model::transform::UprightMode;
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let file = dir.path().join("upright.xmp");
    std::fs::write(
        &file,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:PerspectiveUpright="1"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Upright</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let preset = ctx.load_preset(&file).unwrap();
    let applied = |image: Option<&Image>| {
        photo
            .apply_preset(&recipe, &preset, image)
            .unwrap()
            .recipe
            .0
            .upright
    };
    assert!(applied(None).needs_analysis());
    let half = photo.decode(Decode::Half, Cancel::NEVER).unwrap();
    assert!(half.camera().photo_scale() < 1.);
    assert!(applied(Some(&half)).needs_analysis());
    let full = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let measured = applied(Some(&full));
    assert_ne!(measured.mode, UprightMode::Off);
    assert!(!measured.needs_analysis());
    let settings = photo.apply_settings(&recipe, &preset, Some(&full)).unwrap();
    assert!(!settings.recipe.0.upright.needs_analysis());
    // A Guided Upright whose guides can't be solved is left for the export,
    // which says why.
    let mut guided = recipe.clone();
    guided.0.upright.mode = UprightMode::Guided;
    guided.0.upright.guides = vec![rawmakase_model::model::transform::UprightGuide {
        a: [0.2, 0.1],
        b: [0.2, 0.9],
    }];
    let exposure = dir.path().join("exposure.xmp");
    std::fs::write(
        &exposure,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:Exposure2012="+0.50"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Brighter</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let brighter = ctx.load_preset(&exposure).unwrap();
    // Whether to decode before applying says so for an Upright mode too,
    // with Lightroom's transforms or without: they are another photo's.
    assert!(preset.measures_photo());
    assert!(!brighter.measures_photo());
    let transforms = dir.path().join("transforms.xmp");
    std::fs::write(
        &transforms,
        std::fs::read_to_string(&file).unwrap().replace(
            r#"crs:PerspectiveUpright="1""#,
            r#"crs:PerspectiveUpright="1" crs:UprightTransform_0="1,0,0,0,1,0,0,0,1""#,
        ),
    )
    .unwrap();
    assert!(ctx.load_preset(&transforms).unwrap().measures_photo());
    let applied = photo
        .apply_preset(&guided, &brighter, Some(&full))
        .unwrap()
        .recipe;
    assert!(applied.0.upright.needs_analysis());
    #[cfg(feature = "export")]
    {
        let out = dir.path().join("guided.tif");
        let exported = photo
            .export(&applied, &ExportRequest::new(&out), Cancel::NEVER, |_| {})
            .unwrap();
        assert_eq!(exported.notices.len(), 1);
    }
    // Guides that correct as nearly as they allow (one too short to use
    // beside two that are) are measured here, so a render shows them.
    let guide = |a, b| rawmakase_model::model::transform::UprightGuide { a, b };
    guided.0.upright.guides = vec![
        guide([0.2, 0.1], [0.27, 0.9]),
        guide([0.8, 0.1], [0.73, 0.9]),
        guide([0.5, 0.5], [0.5, 0.505]),
    ];
    let applied = photo
        .apply_preset(&guided, &brighter, Some(&full))
        .unwrap()
        .recipe;
    assert!(!applied.0.upright.needs_analysis());
    // One usable guide beside one too short corrects nothing: left for the
    // export, which says why. A Straighten Auto still to measure beside it is
    // measured all the same.
    guided.0.upright.guides = vec![
        guide([0.2, 0.1], [0.2, 0.9]),
        guide([0.5, 0.5], [0.5, 0.505]),
    ];
    guided.0.straighten_auto = Some(rawmakase_model::model::transform::AutoStraighten::Pending(
        0.,
    ));
    assert!(guided.0.straighten_pending());
    let applied = photo
        .apply_preset(&guided, &brighter, Some(&full))
        .unwrap()
        .recipe;
    assert!(applied.0.upright.needs_analysis());
    assert!(!applied.0.straighten_pending());
    #[cfg(feature = "export")]
    {
        let out = dir.path().join("short.tif");
        let exported = photo
            .export(&applied, &ExportRequest::new(&out), Cancel::NEVER, |_| {})
            .unwrap();
        assert_eq!(
            exported.notices,
            [Notice::GuidedUpright(UprightIssue::TooShort)]
        );
    }
}

/// A preset applied with the full decode says why the edit's Guided Upright
/// corrects less than its guides might, as one of the reasons Develop gives,
/// in Develop's words: corrected as nearly as the guides allow, or not at all
/// and left for the export. Guides that solve say nothing, and so does an
/// Upright left unmeasured on a half-size draft.
#[test]
fn a_guided_uprights_reason_comes_with_the_preset_applied() {
    use rawmakase_engine::develop::guided::Issue;
    use rawmakase_model::model::transform::{UprightGuide, UprightMode};
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let exposure = dir.path().join("exposure.xmp");
    std::fs::write(
        &exposure,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:Exposure2012="+0.50"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Brighter</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let brighter = ctx.load_preset(&exposure).unwrap();
    let full = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let guide = |a, b| UprightGuide { a, b };
    let applied = |guides: Vec<UprightGuide>, image: &Image| {
        let mut guided = recipe.clone();
        guided.0.upright.mode = UprightMode::Guided;
        guided.0.upright.guides = guides;
        let preset = photo.apply_preset(&guided, &brighter, Some(image)).unwrap();
        let settings = photo
            .apply_settings(&guided, &brighter, Some(image))
            .unwrap();
        assert_eq!(settings.upright, preset.upright);
        assert_eq!(
            settings.recipe.0.upright.needs_analysis(),
            preset.recipe.0.upright.needs_analysis()
        );
        preset
    };
    let not_applied = |guides, issue| {
        let applied = applied(guides, &full);
        assert_eq!(applied.upright, Some(GuidedUpright::NotApplied(issue)));
        assert!(applied.recipe.0.upright.needs_analysis());
    };
    let partial = |guides, issue| {
        let applied = applied(guides, &full);
        assert_eq!(applied.upright, Some(GuidedUpright::Partial(issue)));
        assert!(!applied.recipe.0.upright.needs_analysis());
    };
    let vertical = guide([0.2, 0.1], [0.2, 0.9]);
    let short = guide([0.5, 0.5], [0.5, 0.505]);
    let converging = || {
        vec![
            guide([0.2, 0.1], [0.27, 0.9]),
            guide([0.8, 0.1], [0.73, 0.9]),
        ]
    };
    not_applied(vec![vertical], UprightIssue::TooFew);
    not_applied(vec![vertical, short], UprightIssue::TooShort);
    not_applied(vec![vertical, vertical], UprightIssue::SameLine);
    not_applied(
        vec![
            guide([0.1, 0.1], [0.45, 0.9]),
            guide([0.9, 0.1], [0.55, 0.9]),
        ],
        UprightIssue::TooSteep,
    );
    partial([converging(), vec![short]].concat(), UprightIssue::TooShort);
    let leaning = guide([0.2, 0.1], [0.25, 0.9]);
    partial(
        vec![leaning, leaning, guide([0.1, 0.5], [0.9, 0.55])],
        UprightIssue::SameLine,
    );
    partial(
        [
            converging(),
            vec![
                guide([0.1, 0.4], [0.9, 0.3]),
                guide([0.1, 0.6], [0.9, 0.75]),
            ],
        ]
        .concat(),
        UprightIssue::Disagree,
    );
    // Guides that solve say nothing; nor does a draft, on which nothing is
    // measured.
    assert_eq!(applied(converging(), &full).upright, None);
    let half = photo.decode(Decode::Half, Cancel::NEVER).unwrap();
    let draft = applied(vec![vertical], &half);
    assert_eq!(draft.upright, None);
    assert!(draft.recipe.0.upright.needs_analysis());
    // Every reason Develop gives, in its words, and shown as them.
    for (issue, engine) in [
        (UprightIssue::TooFew, Issue::TooFew),
        (UprightIssue::TooShort, Issue::TooShort),
        (UprightIssue::SameLine, Issue::SameLine),
        (UprightIssue::TooSteep, Issue::TooSteep),
        (UprightIssue::Disagree, Issue::Disagree),
    ] {
        assert_eq!(UprightIssue::of(engine), issue);
        assert_eq!(issue.message(), engine.message());
        assert_eq!(issue.to_string(), engine.message());
        assert_eq!(GuidedUpright::Partial(issue).issue(), issue);
        assert_eq!(
            GuidedUpright::NotApplied(issue).to_string(),
            engine.message()
        );
    }
    assert_eq!(
        UprightIssue::TooFew.message(),
        "Guided Upright: draw two or more guides along verticals or horizontals"
    );
}

/// A profile is chosen from the photo's own, as the Profile menu chooses it:
/// at 100%, with the white balance following. Another camera's is refused.
#[test]
fn a_profile_is_chosen_from_the_photos_own() {
    // A black & white look over any of the chart's profiles, in a data
    // folder as an app installs one. Its table is an HSV table of 2 hues,
    // 2 saturations and 1 value, each sample a 120° hue turn.
    let data = tempfile::tempdir().unwrap();
    let looks = data.path().join("camera-profiles");
    std::fs::create_dir(&looks).unwrap();
    std::fs::write(
        looks.join("mono.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><r:Description xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/" c:PresetType="Look" c:UUID="0123456789ABCDEF0123456789ABCDEF" c:ConvertToGrayscale="True" c:LookTable="0123456789ABCDEF0123456789ABCDEF" c:Table_0123456789ABCDEF0123456789ABCDEF="`0000kHl/-pLqAfD9'Mzovcb8X?'L0.#*Q68Jzd@vN4|q[zR%-"><c:Name><r:Alt><r:li xml:lang="x-default">Test Monochrome</r:li></r:Alt></c:Name></r:Description></r:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let ctx = Context::builder().data_dirs([data.path()]).build().unwrap();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let start = recipe.profile().map(str::to_owned);
    assert!(start.is_some(), "a RAW starts with a profile");
    let other = photo
        .profiles()
        .iter()
        .find(|p| Some(p.name()) != start.as_deref() && p.name() != "Test Monochrome")
        .expect("the chart has more than one profile");
    recipe.0.profile_amount = 0.5;
    photo.set_profile(&mut recipe, other).unwrap();
    assert_eq!(recipe.profile(), Some(other.name()));
    assert_eq!(recipe.0.profile_amount, 1., "a new profile starts at 100%");
    recipe.validate().unwrap();
    // The profile it has already: nothing changes.
    recipe.0.profile_amount = 0.5;
    photo.set_profile(&mut recipe, other).unwrap();
    assert_eq!(recipe.0.profile_amount, 0.5);
    let canon = chart().with_file_name("canon-eos-r5-mark-ii-d65.dng");
    let theirs = context().open(canon, Cancel::NEVER).unwrap();
    let kept = recipe.clone();
    let e = photo
        .set_profile(&mut recipe, &theirs.profiles()[0])
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "another camera's: {e:#}");
    assert_eq!(recipe, kept);
    // A profile read from a file for this photo is chosen as a listed one is.
    let read = photo.load_profile(looks.join("mono.xmp")).unwrap();
    assert_eq!(read.name(), "Test Monochrome");
    let mut chosen = kept;
    photo.set_profile(&mut chosen, &read).unwrap();
    assert_eq!(chosen.profile(), Some("Test Monochrome"));
    let e = photo.load_profile(looks.join("gone.dcp")).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Missing(Missing::File), "{e:#}");
    // The treatment follows a monochrome profile, and a colour one after it.
    let mono = photo
        .profiles()
        .iter()
        .find(|p| p.name() == "Test Monochrome")
        .unwrap_or_else(|| panic!("{:?}", photo.profile_errors()));
    photo.set_profile(&mut recipe, mono).unwrap();
    assert!(
        recipe.0.effects.monochrome,
        "Black & White with a monochrome profile"
    );
    photo.set_profile(&mut recipe, other).unwrap();
    assert!(
        !recipe.0.effects.monochrome,
        "Color again with a colour profile"
    );
    recipe.validate().unwrap();
}

/// A rendered file's recipe renders with its own colors, which its profile
/// list names.
#[cfg(feature = "export")]
#[test]
fn a_rendered_file_has_its_embedded_profile() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let jpeg = dir.path().join("photo.jpg");
    photo
        .export(
            &recipe,
            &request(&jpeg, &ExportSettings::default(), false),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap();
    let rendered = ctx.open(&jpeg, Cancel::NEVER).unwrap();
    let start = rendered.starting_recipe(&adobe()).unwrap().recipe;
    assert_eq!(start.profile(), Some("Embedded"));
    assert!(rendered.profiles().iter().any(|p| p.name() == "Embedded"));
}

/// Settings applied whole to a rendered file still leave out the Kelvin white
/// balance they carry, which applies to RAW files only, and say so as
/// `apply_preset` does.
#[cfg(feature = "export")]
#[test]
fn settings_applied_to_a_rendered_file_say_they_left_its_kelvin_out() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let jpeg = dir.path().join("photo.jpg");
    photo
        .export(
            &recipe,
            &request(&jpeg, &ExportSettings::default(), false),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap();
    let rendered = ctx.open(&jpeg, Cancel::NEVER).unwrap();
    let start = rendered.starting_recipe(&adobe()).unwrap().recipe;
    let warm = dir.path().join("warm.xmp");
    std::fs::write(
        &warm,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:WhiteBalance="Custom" crs:Temperature="5000" crs:Tint="10" crs:Exposure2012="+0.50"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Warm</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let warm = ctx.load_preset(&warm).unwrap();
    let settings = rendered.apply_settings(&start, &warm, None).unwrap();
    assert_eq!(
        settings.skipped,
        ["Temperature in Kelvin applies to RAW files only"]
    );
    assert_eq!(rendered.value(&settings.recipe, Parameter::Exposure), 0.5);
    let preset = rendered.apply_preset(&start, &warm, None).unwrap();
    assert_eq!(settings.skipped, preset.skipped);
    // A RAW takes it, and skips nothing.
    let raw = photo.apply_settings(&recipe, &warm, None).unwrap();
    assert!(raw.skipped.is_empty(), "{:?}", raw.skipped);
}

/// A photo's own settings naming an Adobe profile this camera lacks render
/// with RAWmakase's stand-in, which `apply_settings` names as `apply_preset`
/// does.
#[test]
fn settings_name_the_profile_they_stand_in_for() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let sidecar = dir.path().join("chart.xmp");
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" photoshop:SidecarForExtension="DNG" crs:Version="15.0" crs:ProcessVersion="15.4" crs:CameraProfile="Adobe Color" crs:Exposure2012="+0.50" crs:HasSettings="True"/></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let settings = ctx.load_preset(&sidecar).unwrap();
    let applied = photo.apply_settings(&recipe, &settings, None).unwrap();
    let preset = photo.apply_preset(&recipe, &settings, None).unwrap();
    assert!(preset.substitute.is_some());
    assert_eq!(applied.substitute, preset.substitute);
    assert_eq!(applied.recipe.profile(), preset.recipe.profile());
}

/// `apply_settings_lenient` applies every supported setting, spot and mask of a
/// photo's sidecar, keeps its stored Upright corrections and panel switches
/// (unlike `apply_preset`), reports unsupported spots/masks in `skipped` and
/// any profile stand-in in `substitute`, while strict `apply_settings` refuses
/// the same sidecar.
#[test]
fn apply_settings_lenient_skips_unsupported_local_edits_and_keeps_upright_and_panels() {
    use rawmakase_model::model::panels::{Panel, PanelState};
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let base = photo.adobe_default().unwrap();
    let identity = "1,0,0,0,1,0,0,0,1";
    let level = "0.9962,-0.0872,0,0.0872,0.9962,0,0,0,1";
    let sidecar = dir.path().join("chart.xmp");
    std::fs::write(
        &sidecar,
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="18.7" crs:ProcessVersion="15.4"
    crs:CameraProfile="Adobe Color"
    crs:Exposure2012="+0.50"
    crs:EnableDetail="False" crs:Sharpness="60"
    crs:PerspectiveUpright="3" crs:UprightTransformCount="6"
    crs:UprightTransform_0="{identity}" crs:UprightTransform_1="{identity}"
    crs:UprightTransform_2="{identity}" crs:UprightTransform_3="{level}"
    crs:UprightTransform_4="{identity}" crs:UprightTransform_5="{identity}"
    crs:HasSettings="True">
   <crs:RetouchAreas><rdf:Seq>
    <rdf:li><rdf:Description crs:SpotType="heal_patchmatch" crs:SourceState="sourceAutoComputed" crs:Opacity="1" crs:Feather="0">
     <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.3" crs:Y="0.3" crs:SizeX="0.04" crs:SizeY="0.04"/></rdf:Seq></crs:Masks>
    </rdf:Description></rdf:li>
    <rdf:li><rdf:Description crs:SpotType="heal" crs:SourceX="0.2" crs:OffsetY="0.2" crs:Opacity="1" crs:Feather="0">
     <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.5" crs:Y="0.5" crs:SizeX="0.03" crs:SizeY="0.03"/></rdf:Seq></crs:Masks>
    </rdf:Description></rdf:li>
   </rdf:Seq></crs:RetouchAreas>
   <crs:MaskGroupBasedCorrections><rdf:Seq>
    <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Subject" crs:LocalExposure2012="0.5">
     <crs:CorrectionMasks><rdf:Seq><rdf:li crs:What="Mask/Image" crs:MaskSubType="1"/></rdf:Seq></crs:CorrectionMasks>
    </rdf:Description></rdf:li>
   </rdf:Seq></crs:MaskGroupBasedCorrections>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#
        ),
    )
    .unwrap();
    let settings = ctx.load_photo_settings(&sidecar).unwrap();

    // Strict `apply_settings` refuses the unsupported spot and mask.
    let err = photo.apply_settings(&base, &settings, None).unwrap_err();
    assert!(err.to_string().contains("heal_patchmatch"), "{err}");

    // Lenient `apply_settings_lenient` applies everything else and reports what was skipped.
    let lenient = photo
        .apply_settings_lenient(&base, &settings, None)
        .unwrap();
    assert_eq!(photo.value(&lenient.recipe, Parameter::Exposure), 0.5);
    assert_eq!(lenient.recipe.0.retouch.len(), 1);
    assert!(lenient.recipe.0.masks.is_empty());
    assert_eq!(
        lenient.recipe.0.panels.state(Panel::Detail),
        PanelState::Off
    );
    assert_eq!(lenient.recipe.0.upright.corrections.len(), 6);
    assert!(lenient.substitute.is_some());
    assert!(
        lenient
            .skipped
            .iter()
            .any(|s| s.contains("Spot 1: heal_patchmatch")),
        "{:?}",
        lenient.skipped
    );
    assert!(
        lenient.skipped.iter().any(|s| s.contains("Select Subject")),
        "{:?}",
        lenient.skipped
    );

    // Unlike `apply_preset`, `apply_settings_lenient` keeps Lightroom's stored Upright.
    let preset = photo.apply_preset(&base, &settings, None).unwrap();
    assert!(preset.recipe.0.upright.corrections.is_empty());
}

/// `apply_settings_lenient` matches Lightroom catalog import on tricky sidecars:
/// - a missing enhanced `Look` still falls back to the sidecar's `CameraProfile`
///   and reports that profile's stand-in in `substitute`;
/// - pre-2012 (`ProcessVersion < 6.7`) sidecars translate legacy tone keys;
/// - a single bad key in a multi-setting stage does not roll back valid peers;
/// - a rejected `CameraModelRestriction` does not apply `CameraProfile` or report
///   a false `substitute`;
/// - multiple unsupported global keys are all reported in `skipped`.
#[test]
fn apply_settings_lenient_matches_catalog_import_edge_cases() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let base = photo.adobe_default().unwrap();
    let load = |name: &str, body: &str| {
        let path = dir.path().join(name);
        std::fs::write(
            &path,
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" {body}</rdf:Description></rdf:RDF></x:xmpmeta>"#
            ),
        )
        .unwrap();
        ctx.load_photo_settings(&path).unwrap()
    };

    // 1. Missing enhanced Look keeps CameraProfile ("Adobe Standard" -> DNG embedded),
    //    rather than rolling back to a `RAWmakase Color` base.
    let color = photo
        .profiles()
        .iter()
        .find(|p| p.name() == "RAWmakase Color")
        .cloned()
        .unwrap();
    let mut color_base = base.clone();
    photo.set_profile(&mut color_base, &color).unwrap();
    let missing_look = load(
        "missing-look.xmp",
        r#"crs:Version="18.7" crs:ProcessVersion="15.4" crs:CameraProfile="Adobe Standard" crs:Exposure2012="+0.50" crs:HasSettings="True"><crs:Look><rdf:Description crs:Name="Adobe Vivid" crs:Amount="1"/></crs:Look>"#,
    );
    let r = photo
        .apply_settings_lenient(&color_base, &missing_look, None)
        .unwrap();
    assert_eq!(photo.value(&r.recipe, Parameter::Exposure), 0.5);
    assert_ne!(
        r.recipe.profile(),
        color_base.profile(),
        "missing Look must fall back to sidecar's CameraProfile rather than rolling back to base"
    );
    assert_eq!(
        r.substitute.as_deref(),
        r.recipe.profile(),
        "substitute must match the actually applied CameraProfile fallback"
    );
    assert!(
        r.skipped.iter().any(|w| w.contains("Adobe Vivid")),
        "{:?}",
        r.skipped
    );

    // 2. Pre-2012 sidecar translates legacy tone controls.
    let pv2010 = load(
        "pv2010.xmp",
        r#"crs:Version="6.6" crs:ProcessVersion="5.7" crs:Exposure="+1.50" crs:HasSettings="True">"#,
    );
    let r = photo.apply_settings_lenient(&base, &pv2010, None).unwrap();
    assert!((photo.value(&r.recipe, Parameter::Exposure) - 1.5).abs() < 1e-4);
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);

    // 3. One bad key in Effects does not roll back sibling Effects sliders.
    let bad_style = load(
        "bad-style.xmp",
        r#"crs:Version="18.7" crs:ProcessVersion="15.4" crs:Clarity2012="+40" crs:Dehaze="+25" crs:PostCropVignetteAmount="-30" crs:PostCropVignetteStyle="4" crs:HasSettings="True">"#,
    );
    let r = photo
        .apply_settings_lenient(&base, &bad_style, None)
        .unwrap();
    assert!((r.recipe.0.effects.clarity - 0.4).abs() < 1e-4);
    assert!((r.recipe.0.effects.dehaze - 0.25).abs() < 1e-4);
    assert!((r.recipe.0.effects.vignette + 0.3).abs() < 1e-4);
    assert!(
        r.skipped
            .iter()
            .any(|w| w.contains("PostCropVignetteStyle")),
        "{:?}",
        r.skipped
    );

    // 4. Failed CameraModelRestriction keeps base profile and reports no false substitute.
    let standard = photo
        .profiles()
        .iter()
        .find(|p| p.name() == "RAWmakase Standard")
        .cloned()
        .unwrap();
    let mut standard_base = base.clone();
    photo.set_profile(&mut standard_base, &standard).unwrap();
    let restricted = load(
        "restricted.xmp",
        r#"crs:Version="18.7" crs:ProcessVersion="15.4" crs:CameraModelRestriction="Other Camera" crs:CameraProfile="Adobe Color" crs:Exposure2012="+0.25" crs:HasSettings="True">"#,
    );
    let r = photo
        .apply_settings_lenient(&standard_base, &restricted, None)
        .unwrap();
    assert_eq!(r.recipe.profile(), Some("RAWmakase Standard"));
    assert_eq!(r.substitute, None);
    assert!(
        r.skipped.iter().any(|w| w.contains("Other Camera")),
        "{:?}",
        r.skipped
    );
    assert_eq!(photo.value(&r.recipe, Parameter::Exposure), 0.25);

    // 5. Multiple active unsupported/unknown global keys are all reported.
    let multi = load(
        "multi-unsupported.xmp",
        r#"crs:Version="18.7" crs:ProcessVersion="15.4" crs:Glow="25" crs:ReshapeAmount="10" crs:UnknownFutureKey="1" crs:Exposure2012="+0.20" crs:HasSettings="True">"#,
    );
    let r = photo.apply_settings_lenient(&base, &multi, None).unwrap();
    assert_eq!(photo.value(&r.recipe, Parameter::Exposure), 0.2);
    for needle in ["Glow", "ReshapeAmount", "UnknownFutureKey"] {
        assert!(
            r.skipped.iter().any(|w| w.contains(needle)),
            "expected {needle} in {:?}",
            r.skipped
        );
    }

    // 6. Malformed AutoTone does not poison valid tone sliders.
    let bad_auto = load(
        "bad-auto.xmp",
        r#"crs:Version="18.7" crs:ProcessVersion="15.4" crs:AutoTone="bogus" crs:Exposure2012="+0.75" crs:Contrast2012="+20" crs:HasSettings="True">"#,
    );
    let r = photo
        .apply_settings_lenient(&base, &bad_auto, None)
        .unwrap();
    assert!((photo.value(&r.recipe, Parameter::Exposure) - 0.75).abs() < 1e-4);
    assert!((photo.value(&r.recipe, Parameter::Contrast) - 0.20).abs() < 1e-4);
    assert!(
        r.skipped.iter().any(|w| w.contains("AutoTone")),
        "{:?}",
        r.skipped
    );
}

/// A change to a switched-off panel turns it back on, as Lightroom does, so
/// that it shows; a change elsewhere leaves it off.
#[test]
fn an_edit_turns_its_switched_off_panel_back_on() {
    use rawmakase_model::model::panels::{Panel, PanelState};
    let photo = context().open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    recipe.0.panels.set(Panel::Detail, PanelState::Off);
    recipe.0.panels.set(Panel::ToneCurve, PanelState::Off);
    photo.set(&mut recipe, Parameter::Exposure, 0.5).unwrap();
    assert_eq!(recipe.0.panels.state(Panel::Detail), PanelState::Off);
    photo
        .set(&mut recipe, Parameter::SharpeningAmount, 0.8)
        .unwrap();
    assert_eq!(recipe.0.panels.state(Panel::Detail), PanelState::On);
    assert_eq!(recipe.0.panels.state(Panel::ToneCurve), PanelState::Off);
    recipe.curve_mut().insert([0.5, 0.3]);
    assert_eq!(recipe.0.panels.state(Panel::ToneCurve), PanelState::On);
}

/// A control carries the model's range, step and formatting, so a front end
/// hard-codes none of them.
#[test]
fn a_control_describes_its_slider_from_the_model() {
    let photo = context().open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    photo.set(&mut recipe, Parameter::Exposure, 0.5).unwrap();
    photo.set(&mut recipe, Parameter::Contrast, -0.35).unwrap();
    let exposure = photo.control(&recipe, Parameter::Exposure);
    assert_eq!(
        (exposure.id, exposure.label, exposure.min, exposure.max),
        ("exposure", "Exposure", -5., 5.)
    );
    assert_eq!((exposure.step, exposure.scale), (0.05, Scale::Linear));
    assert_eq!((exposure.value, exposure.text.as_str()), (0.5, "+0.50"));
    let contrast = photo.control(&recipe, Parameter::Contrast);
    assert_eq!((contrast.step, contrast.text.as_str()), (0.01, "-35"));
    let temp = photo.control(&recipe, Parameter::Temperature);
    assert_eq!(
        (temp.id, temp.label, temp.scale),
        ("temperature", "Temp", Scale::Reciprocal)
    );
}

#[test]
fn a_decode_gives_its_statistics_and_decodes_again() {
    let photo = context().open(chart(), Cancel::NEVER).unwrap();
    let full = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let stats = full.stats();
    assert_eq!((stats.width, stats.height), (970, 742));
    assert!(!stats.reduced);
    assert!(stats.highest_level > 0.5, "{stats:?}");
    assert_eq!(full.source(), chart());
    let half = photo.decode(Decode::Half, Cancel::NEVER).unwrap();
    let stats = half.stats();
    assert_eq!((stats.width, stats.height, stats.reduced), (485, 371, true));
}

/// A full decode is kept in the context's cache folder, under its build id,
/// and the cache's copy renders the same pixels.
#[test]
fn a_full_decode_is_kept_in_the_contexts_cache() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::builder()
        .cache(dir.path(), CacheLimits::default(), "test-1")
        .build()
        .unwrap();
    let render = |ctx: &Context| {
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
        let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        ctx.render(&image, &recipe, View::Full, Cancel::NEVER)
            .unwrap()
            .rgb16()
    };
    let decoded = render(&ctx);
    let entries = std::fs::read_dir(dir.path().join("decoded"))
        .unwrap()
        .count();
    assert_eq!(entries, 1);
    assert_eq!(render(&ctx), decoded, "the cache's copy");
    assert_eq!(render(&context()), decoded, "no cache");
}

/// A full decode the cache has is read from it without the RAW.
#[test]
fn a_cached_full_decode_reads_no_file() {
    use rawmakase_decode::raw::whole_file_reads;
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::builder()
        .cache(dir.path(), CacheLimits::default(), "test-1")
        .build()
        .unwrap();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let decoded = photo.decode(Decode::Full, Cancel::NEVER).unwrap().stats();
    let before = whole_file_reads();
    let cached = photo.decode(Decode::Full, Cancel::NEVER).unwrap().stats();
    assert_eq!(whole_file_reads(), before, "read from the cache");
    assert_eq!(cached, decoded);
}

/// A full decode an app holds is the next one's, and an export's: nothing is
/// read again, but a file changed since it was opened is still refused.
#[test]
fn a_held_full_decode_is_used_again() {
    let dir = tempfile::tempdir().unwrap();
    let file = chart_in(dir.path());
    let ctx = context();
    let photo = ctx.open(&file, Cancel::NEVER).unwrap();
    // An export's own decode, which the cache doesn't keep, is not used
    // again: a decode after it decodes, and keeps, its own.
    let exported = photo.decode_in(Decode::Full, true, Cancel::NEVER).unwrap();
    let held = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    assert!(!Arc::ptr_eq(held.camera(), exported.camera()));
    let again = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    assert!(Arc::ptr_eq(held.camera(), again.camera()));
    let half = photo.decode(Decode::Half, Cancel::NEVER).unwrap();
    assert!(!Arc::ptr_eq(held.camera(), half.camera()));
    drop((again, held));
    let _held = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    // Held, and the file changed: refused all the same.
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.push(0);
    std::fs::write(&file, bytes).unwrap();
    let e = photo.decode(Decode::Full, Cancel::NEVER).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Changed, "{e:#}");
}

#[test]
fn a_renderer_renders_the_whole_photo_at_a_size_and_a_region_at_full_size() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let (width, height) = image.output_size(&recipe).unwrap();
    let mut renderer = ctx.renderer();
    let fit = renderer
        .render(&image, &recipe, View::Fit(400), Cancel::NEVER)
        .unwrap();
    assert_eq!(fit.width().max(fit.height()), 400);
    assert_eq!(
        (fit.width(), fit.height()),
        image.size_in(&recipe, View::Fit(400)).unwrap()
    );
    assert!(!fit.is_draft());
    let rgba = fit.rgba8();
    let rgb = fit.rgb8();
    assert_eq!(rgba.len(), (fit.width() * fit.height() * 4) as usize);
    assert!(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .zip(rgb.as_chunks::<3>().0)
            .all(|(a, b)| a[..3] == *b && a[3] == 255)
    );
    let full = renderer
        .render(&image, &recipe, View::Full, Cancel::NEVER)
        .unwrap();
    assert_eq!((full.width(), full.height()), (width, height));
    let region = renderer
        .render(
            &image,
            &recipe,
            View::Region([100, 50, 200, 120]),
            Cancel::NEVER,
        )
        .unwrap();
    assert_eq!((region.width(), region.height()), (200, 120));
    // A fit within no pixels is refused, not taken for the full size.
    for refused in [
        image.size_in(&recipe, View::Fit(0)).map(drop),
        renderer
            .render(&image, &recipe, View::Fit(0), Cancel::NEVER)
            .map(drop),
        renderer
            .render_draft(&image, &recipe, View::Fit(0), Cancel::NEVER)
            .map(drop),
    ] {
        assert_eq!(refused.unwrap_err().kind(), ErrorKind::Invalid);
    }
    assert_eq!(renderer.draft_due(&image, &recipe, View::Fit(0)), None);
}

/// A draft is due only while the view shown is edited, and a quick full
/// frame needs none: the desktop's rule. The chart is too small for a whole
/// photo's draft; a region's draft covers it at half resolution or less.
#[test]
fn a_draft_is_due_while_a_view_is_edited_unless_its_frames_are_quick() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let mut renderer = ctx.renderer();
    let region = View::Region([0, 0, 600, 400]);
    assert_eq!(
        renderer.draft_due(&image, &recipe, region),
        None,
        "new view"
    );
    renderer
        .render(&image, &recipe, region, Cancel::NEVER)
        .unwrap();
    // Whether the frame was quick depends on the machine: a draft is due
    // exactly when it wasn't.
    let due = renderer.draft_due(&image, &recipe, region);
    if let Some(size) = due {
        assert_eq!(size, (600, 400));
        let draft = renderer
            .render_draft(&image, &recipe, region, Cancel::NEVER)
            .unwrap();
        assert!(draft.is_draft());
        assert!(draft.width() <= 300 && draft.height() <= 200, "{draft:?}");
    }
    assert_eq!(
        renderer.draft_due(&image, &recipe, View::Fit(400)),
        None,
        "another view, and a small photo"
    );
}

/// A render whose `Cancel` is set returns the cancelled kind, whatever the
/// engine's own text for it; an edit the recipe may not hold is invalid.
#[test]
fn a_cancelled_render_and_an_invalid_recipe_have_their_kinds() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let mut renderer = ctx.renderer();
    let stop = AtomicBool::new(true);
    let e = renderer
        .render(&image, &recipe, View::Fit(400), Cancel::new(&stop))
        .unwrap_err();
    assert!(e.is_cancelled(), "{e:#}");
    renderer
        .render(&image, &recipe, View::Fit(400), Cancel::NEVER)
        .unwrap();
    recipe.0.exposure = 99.;
    let e = renderer
        .render(&image, &recipe, View::Fit(400), Cancel::NEVER)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid);
}

#[test]
fn an_edit_and_a_curve_point_change_the_pixels() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let mut renderer = ctx.renderer();
    let mut render = |recipe: &Recipe| {
        renderer
            .render(&image, recipe, View::Fit(300), Cancel::NEVER)
            .unwrap()
            .rgb8()
    };
    let start = render(&recipe);
    photo.set(&mut recipe, Parameter::Exposure, 1.).unwrap();
    let brighter = render(&recipe);
    assert_ne!(brighter, start);
    let Inserted::Added(point) = recipe.curve_mut().insert([0.5, 0.3]) else {
        panic!("a point added");
    };
    assert_eq!(recipe.curve().sampled(3)[1][0], 0.5);
    let curved = render(&recipe);
    assert_ne!(curved, brighter);
    assert!(recipe.curve_mut().remove(point));
    assert_eq!(render(&recipe), brighter);
}

/// Auto measures the decode, and a preset with Auto settings applied with
/// the decode gets them measured.
#[test]
fn auto_tone_measures_the_photo() {
    let photo = context().open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let auto = photo.auto_tone(&recipe, &image, Cancel::NEVER).unwrap();
    auto.validate().unwrap();
    assert_eq!(
        auto.0.temperature, recipe.0.temperature,
        "white balance kept"
    );
    let balanced = photo
        .auto_white_balance(&recipe, &image, Cancel::NEVER)
        .unwrap();
    balanced.validate().unwrap();
}

/// A negative's conversion is the Negative panel's: the film chosen, a second
/// choice changing the film of the same conversion, and Auto's levels measured
/// on the photo's own decode alone. A camera's RAW is a colour file.
#[test]
fn a_negative_is_converted_and_levelled_on_its_own_decode() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    assert_eq!(recipe.negative(), None);
    assert_eq!(photo.film_of(), Film::Color);
    let e = (photo.auto_negative_levels(&recipe, &image, Cancel::NEVER)).unwrap_err();
    assert!(format!("{e:#}").contains("film"), "{e:#}");
    let converted = photo.convert_negative(&recipe, Film::Color);
    converted.validate().unwrap();
    assert_eq!(converted.negative(), Some(Film::Color));
    let levelled = photo
        .auto_negative_levels(&converted, &image, Cancel::NEVER)
        .unwrap();
    levelled.validate().unwrap();
    let (was, now) = (
        converted.0.negative.unwrap(),
        levelled.0.negative.clone().unwrap(),
    );
    assert_eq!((now.film, now.base), (was.film, was.base));
    assert_ne!((now.dmin, now.dmax), (was.dmin, was.dmax));
    // Another film keeps the base, and carries the levels as the panel does.
    let other = photo.convert_negative(&levelled, Film::BlackWhite);
    assert_eq!(other.negative(), Some(Film::BlackWhite));
    assert_eq!(other.0.negative.unwrap().base, now.base);
    assert_eq!(levelled.0.exposure, recipe.0.exposure);

    let theirs = ctx
        .open(
            chart().with_file_name("canon-eos-r100-d65.dng"),
            Cancel::NEVER,
        )
        .unwrap();
    let image = theirs.decode(Decode::Half, Cancel::NEVER).unwrap();
    let e = (photo.auto_negative_levels(&levelled, &image, Cancel::NEVER)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
}

/// Auto, and a preset's Auto settings, measure the photo they are asked of:
/// another photo's decode is refused, a copy of the file elsewhere too, and
/// the same file opened again, by another spelling of its path, is the same
/// photo.
#[test]
fn auto_refuses_another_photos_decode() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    let other = chart().with_file_name("canon-eos-r100-d65.dng");
    let theirs = ctx.open(&other, Cancel::NEVER).unwrap();
    let image = theirs.decode(Decode::Half, Cancel::NEVER).unwrap();
    let e = photo.auto_tone(&recipe, &image, Cancel::NEVER).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
    let e = (photo.auto_white_balance(&recipe, &image, Cancel::NEVER)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
    let (presets, _) = ctx.presets();
    let e = (photo.apply_preset(&recipe, &presets[0], Some(&image))).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
    let dir = tempfile::tempdir().unwrap();
    let copy = ctx.open(chart_in(dir.path()), Cancel::NEVER).unwrap();
    let copied = copy.decode(Decode::Half, Cancel::NEVER).unwrap();
    let e = photo
        .auto_tone(&recipe, &copied, Cancel::NEVER)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
    let charts = chart().parent().unwrap().to_path_buf();
    let spelled = charts
        .join("..")
        .join(charts.file_name().unwrap())
        .join(chart().file_name().unwrap());
    assert_ne!(spelled, chart());
    let again = ctx.open(spelled, Cancel::NEVER).unwrap();
    let ours = again.decode(Decode::Half, Cancel::NEVER).unwrap();
    photo.auto_tone(&recipe, &ours, Cancel::NEVER).unwrap();
}

#[cfg(feature = "export")]
mod export {
    use super::*;

    /// An export writes the format its extension names, never over a file
    /// unless asked.
    #[test]
    fn an_export_writes_the_photo_and_never_over_a_file_unless_asked() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
        let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        photo.set(&mut recipe, Parameter::Exposure, 0.5).unwrap();
        recipe.curve_mut().insert([0.3, 0.22]);
        let (width, height) = image.output_size(&recipe).unwrap();
        let settings = ExportSettings::default();
        let jpeg = dir.path().join("out.jpg");
        let progress = std::sync::Mutex::new(Vec::new());
        photo
            .export(
                &recipe,
                &request(&jpeg, &settings, false),
                Cancel::NEVER,
                |p| {
                    progress.lock().unwrap().push(p);
                },
            )
            .unwrap();
        assert_eq!(::image::image_dimensions(&jpeg).unwrap(), (width, height));
        assert_eq!(progress.lock().unwrap().last(), Some(&1.));
        let e = photo
            .export(
                &recipe,
                &request(&jpeg, &settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Exists, "{e:#}");
        photo
            .export(
                &recipe,
                &request(&jpeg, &settings, true),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        let tiff = dir.path().join("out.tif");
        photo
            .export(
                &recipe,
                &request(&tiff, &settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        assert_eq!(::image::image_dimensions(&tiff).unwrap(), (width, height));
        // A saved recipe read back exports the same pixels.
        let saved = dir.path().join("recipe.json");
        photo.save_as_preset(&recipe, &saved).unwrap();
        let loaded = ctx.recipe_from_preset(&saved).unwrap();
        let reread = dir.path().join("reread.tif");
        photo
            .export(
                &loaded,
                &request(&reread, &settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        let pixels = |path: &Path| ::image::open(path).unwrap().into_rgb16().into_raw();
        assert_eq!(pixels(&tiff), pixels(&reread));
        let e = ctx
            .recipe_from_preset(dir.path().join("none.json"))
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Missing(Missing::File), "{e:#}");
        // The settings' own format doesn't decide the file's: a ProPhoto
        // export, which only a TIFF holds, goes to a .tif from JPEG settings.
        let mut prophoto = settings;
        prophoto.color_space = OutputSpace::ProPhoto;
        let wide = dir.path().join("wide.tif");
        photo
            .export(
                &recipe,
                &request(&wide, &prophoto, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        assert!(wide.is_file());
    }

    /// A JPEG no quality fits within its size limit is written at the
    /// lowest, and the export says so, with both sizes, in the desktop's
    /// words. One that fits says nothing.
    #[test]
    fn an_export_over_its_size_limit_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        let out = dir.path().join("small.jpg");
        let settings = ExportSettings {
            size_limit: Some(1),
            ..Default::default()
        };
        let notice = photo
            .export(
                &recipe,
                &request(&out, &settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        let written = std::fs::metadata(&out).unwrap().len();
        assert!(written > 1000);
        let [ref notice] = notice.notices[..] else {
            panic!("one notice")
        };
        assert_eq!(
            *notice,
            Notice::OverSizeLimit {
                limit: 1000,
                written
            }
        );
        assert_eq!(
            notice.to_string(),
            rawmakase_export::export::OverLimit {
                limit: 1000,
                written
            }
            .to_string()
        );
        let roomy = ExportSettings {
            size_limit: Some(100_000),
            ..Default::default()
        };
        let fits = photo
            .export(&recipe, &request(&out, &roomy, true), Cancel::NEVER, |_| {})
            .unwrap();
        assert_eq!(fits.notices, []);
        // What was written: the photo's rendered size, in SDR.
        let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
        assert_eq!(
            (fits.width, fits.height),
            image.output_size(&recipe).unwrap()
        );
        assert_eq!(fits.hdr_peak, None);
    }

    /// An Upright or a Straighten Auto the edit has yet to measure (a preset's,
    /// which a photo applies without its own corrections) is measured on the
    /// full decode the export holds, as the desktop's batch export does: a
    /// Guided Upright whose guides can't be solved says why, in Develop's
    /// words, and the rest is exported as it is.
    #[test]
    fn an_export_measures_what_the_edit_has_yet_to_measure() {
        use rawmakase_model::model::transform::{UprightGuide, UprightMode};
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        recipe.0.upright.mode = UprightMode::Guided;
        recipe.0.upright.guides = vec![UprightGuide {
            a: [0.2, 0.1],
            b: [0.2, 0.9],
        }];
        assert!(recipe.0.upright.needs_analysis());
        let out = dir.path().join("guided.tif");
        let exported = photo
            .export(
                &recipe,
                &request(&out, &ExportSettings::default(), false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        assert_eq!(
            exported.notices,
            [Notice::GuidedUpright(UprightIssue::TooFew)]
        );
        assert_eq!(
            exported.notices[0].to_string(),
            "Guided Upright: draw two or more guides along verticals or horizontals"
        );
    }

    /// An export reads the cache and leaves it as it was, as the desktop's
    /// does: only a decode for showing is kept.
    #[test]
    fn an_export_keeps_nothing_in_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::builder()
            .cache(dir.path().join("cache"), CacheLimits::default(), "test")
            .build()
            .unwrap();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        let out = dir.path().join("out.jpg");
        photo
            .export(
                &recipe,
                &request(&out, &ExportSettings::default(), false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        let kept = |dir: &Path| std::fs::read_dir(dir).map_or(0, |d| d.count());
        assert_eq!(kept(&dir.path().join("cache/decoded")), 0);
        photo.decode(Decode::Full, Cancel::NEVER).unwrap();
        assert_eq!(kept(&dir.path().join("cache/decoded")), 1);
    }

    /// A context that keeps no decodes adds nothing to the cache, and its
    /// photo's full decode is still held for the export, which reuses it.
    #[test]
    fn a_context_that_keeps_no_decodes_adds_none() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::builder()
            .cache(dir.path().join("cache"), CacheLimits::default(), "test")
            .keep_decodes(false)
            .build()
            .unwrap();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let held = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
        let kept = |dir: &Path| std::fs::read_dir(dir).map_or(0, |d| d.count());
        assert_eq!(kept(&dir.path().join("cache/decoded")), 0);
        let again = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
        assert!(
            Arc::ptr_eq(held.camera(), again.camera()),
            "the held decode"
        );
        let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        let out = dir.path().join("out.jpg");
        let settings = ExportSettings::default();
        photo
            .export(
                &recipe,
                &request(&out, &settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        assert_eq!(
            kept(&dir.path().join("cache/decoded")),
            0,
            "nor by the export"
        );
    }

    /// An HDR export needs the edit in HDR, which the recipe turns on.
    #[test]
    fn an_hdr_export_needs_hdr_on() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        assert!(!recipe.hdr());
        let settings = ExportSettings {
            hdr: Some(HdrOutput::default()),
            ..ExportSettings::default()
        };
        let out = dir.path().join("hdr.tif");
        let export = |recipe: &Recipe| {
            photo.export(
                recipe,
                &request(&out, &settings, true),
                Cancel::NEVER,
                |_| {},
            )
        };
        let e = export(&recipe).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
        recipe.set_hdr(true);
        assert!(recipe.hdr());
        let exported = export(&recipe).unwrap();
        assert!(out.exists());
        assert!(
            exported.hdr_peak.is_some_and(|peak| peak > 0.),
            "{exported:?}"
        );
        recipe.set_hdr(false);
        assert!(!recipe.hdr());
    }

    #[test]
    fn camera_raw_sdr_export_and_fallback_notice() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        recipe.set_hdr(true);
        photo.set(&mut recipe, Parameter::Exposure, 2.5).unwrap();

        let off_path = dir.path().join("off.png");
        let cr_path = dir.path().join("cr.png");
        let off_settings = ExportSettings {
            long_edge: Some(128),
            ..ExportSettings::default()
        };
        let cr_settings = ExportSettings {
            sdr_rendition: SdrRenditionMode::CameraRaw,
            ..off_settings
        };
        let off_res = photo
            .export(
                &recipe,
                &request(&off_path, &off_settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        assert!(off_res.notices.is_empty());
        let cr_res = photo
            .export(
                &recipe,
                &request(&cr_path, &cr_settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        assert!(cr_res.notices.is_empty());
        assert_ne!(
            ::image::open(&off_path).unwrap().to_rgb8().into_raw(),
            ::image::open(&cr_path).unwrap().to_rgb8().into_raw(),
            "Camera Raw SDR export must differ from HDR-off"
        );

        // Pre-decode destination refusal still works under Camera Raw SDR.
        let exists_err = photo
            .export(
                &recipe,
                &request(&cr_path, &cr_settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap_err();
        assert_eq!(exists_err.kind(), ErrorKind::Exists, "{exists_err:#}");

        // Master-refused HDR edit falls back cleanly and emits Notice::SdrRenditionFallback.
        let mut refused = recipe.clone();
        photo.set(&mut refused, Parameter::Clarity, 0.6).unwrap();
        let ref_off = dir.path().join("ref-off.png");
        let ref_cr = dir.path().join("ref-cr.png");
        photo
            .export(
                &refused,
                &request(&ref_off, &off_settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        let ref_res = photo
            .export(
                &refused,
                &request(&ref_cr, &cr_settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        assert!(
            ref_res.notices.iter().any(|n| matches!(
                n,
                Notice::SdrRenditionFallback { reason } if reason.contains("Clarity")
            )),
            "expected SdrRenditionFallback notice, got {:?}",
            ref_res.notices
        );
        assert_eq!(
            ::image::open(&ref_off).unwrap().to_rgb8().into_raw(),
            ::image::open(&ref_cr).unwrap().to_rgb8().into_raw(),
        );
    }

    #[test]
    fn adobe_default_keeps_hdr_off_on_hdr_rendered_photo() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let raw = ctx.open(chart(), Cancel::NEVER).unwrap();
        let mut hdr_recipe = raw.starting_recipe(&adobe()).unwrap().recipe;
        hdr_recipe.set_hdr(true);
        let settings = ExportSettings {
            hdr: Some(HdrOutput::default()),
            ..ExportSettings::default()
        };
        let hdr_tif = dir.path().join("hdr.tif");
        raw.export(
            &hdr_recipe,
            &request(&hdr_tif, &settings, true),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap();

        let rendered = ctx.open(&hdr_tif, Cancel::NEVER).unwrap();
        let started = rendered.starting_recipe(&adobe()).unwrap().recipe;
        let baseline = rendered.adobe_default().unwrap();
        assert!(
            started.hdr(),
            "new HDR rendered photo starts with HDR on under starting_recipe"
        );
        assert!(
            !baseline.hdr(),
            "adobe_default must keep HDR off for rendered files"
        );
        assert_eq!(
            baseline.0.hdr.limit,
            rawmakase_model::model::hdr::DEFAULT_LIMIT
        );
    }

    #[test]
    fn exports_refuse_what_they_cannot_write() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        let settings = ExportSettings::default();
        let export = |recipe: &Recipe, out: &Path, cancel| {
            photo.export(recipe, &request(out, &settings, false), cancel, |_| {})
        };
        let e = export(&recipe, &dir.path().join("sub/out.bmp"), Cancel::NEVER).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
        assert!(
            !dir.path().join("sub").exists(),
            "refused before anything is made"
        );
        // A rendered photo's own file.
        let jpeg = dir.path().join("photo.jpg");
        photo
            .export(
                &recipe,
                &request(&jpeg, &settings, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap();
        let rendered = ctx.open(&jpeg, Cancel::NEVER).unwrap();
        let start = rendered.starting_recipe(&adobe()).unwrap().recipe;
        let e = rendered
            .export(
                &start,
                &request(&jpeg, &settings, true),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Invalid, "the photo's own file: {e:#}");
        // Settings the file can't take, refused before a decode.
        let mut prophoto = settings.clone();
        prophoto.color_space = OutputSpace::ProPhoto;
        let e = photo
            .export(
                &recipe,
                &request(dir.path().join("wide2.jpg"), &prophoto, false),
                Cancel::NEVER,
                |_| {},
            )
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Invalid, "ProPhoto in a JPEG: {e:#}");
        let mut denoised = recipe.clone();
        denoised.set_ai_denoise(true);
        let e = export(&denoised, &dir.path().join("out.jpg"), Cancel::NEVER).unwrap_err();
        if cfg!(feature = "ai-denoise") {
            assert_eq!(e.kind(), ErrorKind::Invalid, "no service: {e:#}");
        } else {
            assert_eq!(e.kind(), ErrorKind::Unsupported, "{e:#}");
        }
        assert!(!dir.path().join("out.jpg").exists());
        let stop = AtomicBool::new(true);
        let out = dir.path().join("cancelled.jpg");
        let e = export(&recipe, &out, Cancel::new(&stop)).unwrap_err();
        assert!(e.is_cancelled(), "{e:#}");
        assert!(!out.exists());
    }
}

/// AI Denoise is switched on through the recipe, as the Detail panel's
/// switch does it: Luminance and Color noise reduction go to 0, Amount is
/// kept, and switching off brings Color's defaults back. Amount alone
/// doesn't turn it on.
#[test]
fn ai_denoise_is_switched_on_through_the_recipe() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    photo
        .set(&mut recipe, Parameter::AiDenoiseAmount, 0.8)
        .unwrap();
    assert!(
        !recipe.ai_denoise() && !recipe.uses_ai_denoise(),
        "Amount alone"
    );
    let color = photo.value(&recipe, Parameter::ColorNoise);
    assert!(color > 0., "the starting recipe's Color: {color}");
    recipe.set_ai_denoise(true);
    assert!(recipe.ai_denoise() && recipe.uses_ai_denoise());
    assert_eq!(photo.value(&recipe, Parameter::LuminanceNoise), 0.);
    assert_eq!(photo.value(&recipe, Parameter::ColorNoise), 0.);
    assert_eq!(photo.value(&recipe, Parameter::AiDenoiseAmount), 0.8);
    recipe.set_ai_denoise(false);
    assert!(!recipe.ai_denoise() && !recipe.uses_ai_denoise());
    assert!(
        photo.value(&recipe, Parameter::ColorNoise) > 0.,
        "Color's defaults"
    );
    recipe.set_ai_denoise(true);
    photo
        .set(&mut recipe, Parameter::AiDenoiseAmount, 0.)
        .unwrap();
    assert!(recipe.ai_denoise() && !recipe.uses_ai_denoise(), "on at 0");
}

/// Switching AI Denoise on in a switched-off Detail panel turns the panel
/// back on, as a slider in it does, so the export runs it.
#[test]
fn switching_ai_denoise_on_turns_a_switched_off_detail_panel_on() {
    use rawmakase_model::model::panels::{Panel, PanelState};
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    recipe.0.panels.set(Panel::Detail, PanelState::Off);
    recipe.set_ai_denoise(true);
    assert_eq!(recipe.0.panels.state(Panel::Detail), PanelState::On);
    assert!(recipe.uses_ai_denoise());
}

/// A recipe of another camera's photo is one this photo may not take: an
/// invalid edit, not an unknown failure.
#[test]
fn a_recipe_with_another_cameras_profile_is_invalid() {
    let ctx = context();
    let chart = |name: &str| {
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join(format!("../../tests/corpus/charts/{name}"))
    };
    let canon = ctx
        .open(chart("canon-eos-r100-d65.dng"), Cancel::NEVER)
        .unwrap();
    let fuji = ctx
        .open(chart("fujifilm-x100f-d65.dng"), Cancel::NEVER)
        .unwrap();
    let recipe = canon.starting_recipe(&adobe()).unwrap().recipe;
    let image = fuji.decode(Decode::Full, Cancel::NEVER).unwrap();
    let e = ctx
        .render(&image, &recipe, View::Fit(200), Cancel::NEVER)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
}

/// A preset can't hold a mask made from a selection: refused as invalid, as
/// `Photo::save_as_preset` says.
#[test]
fn a_recipe_with_a_selection_mask_is_refused_as_invalid() {
    use rawmakase_model::model::masks::{
        BITMAP_SAMPLING, BitmapMask, MaskComponent, MaskGroup, MaskShape,
    };
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    recipe.0.masks = vec![MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Bitmap(BitmapMask {
            id: format!("sha256:{}", "ab".repeat(32)),
            width: 2,
            height: 2,
            sampling: BITMAP_SAMPLING,
            source: None,
        }))],
        ..Default::default()
    }];
    let dir = tempfile::tempdir().unwrap();
    let e = photo
        .save_as_preset(&recipe, dir.path().join("preset.json"))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
}

/// AI Denoise's service, made by a context and owned by the app.
#[cfg(feature = "ai-denoise")]
mod ai_denoise {
    use super::*;
    use std::time::Duration;

    fn denoised(photo: &Photo) -> Recipe {
        let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
        photo
            .set(&mut recipe, Parameter::AiDenoiseAmount, 1.)
            .unwrap();
        recipe.set_ai_denoise(true);
        assert!(recipe.uses_ai_denoise());
        recipe
    }

    /// Its model is looked for in the local data folder's `models`, where
    /// the desktop installs it: without it, an export of an edit with AI
    /// Denoise on says what is missing, and writes nothing.
    #[test]
    fn an_export_without_the_model_says_it_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::builder()
            .local_data_dir(dir.path().join("local"))
            .onnx_runtimes([dir.path().join("libonnxruntime.so")])
            .build()
            .unwrap();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let ai = ctx.ai_denoise();
        assert!(!ai.is_installed());
        let out = dir.path().join("out.jpg");
        let mut request = ExportRequest::new(&out);
        request.set_ai_denoise(Some(ai.clone()));
        let e = photo
            .export(&denoised(&photo), &request, Cancel::NEVER, |_| {})
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Missing(Missing::Model), "{e:#}");
        assert!(!out.exists());
        // An edit with it off exports with the service given, which runs nothing.
        let plain = photo.starting_recipe(&adobe()).unwrap().recipe;
        photo
            .export(&plain, &request, Cancel::NEVER, |_| {})
            .unwrap();
        assert!(out.exists());
        // Stopping a worker that never started ends at once.
        assert!(ai.stop(Duration::from_secs(1)));
    }

    /// The Neural Engine is the app's to choose, and spares the context an ONNX
    /// Runtime library only where the device has one and while it runs. One that
    /// fails is given up, and says so: in the export that met it, and in the
    /// refusal of the next.
    #[test]
    fn the_neural_engine_is_the_apps_choice_and_needs_no_onnx_runtime_while_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local");
        let pack = rawmakase_denoise::pack::dir(&local);
        std::fs::create_dir_all(&pack).unwrap();
        // The pack's files are empty stand-ins of their sizes: no model loads.
        for file in rawmakase_denoise::pack::files() {
            std::fs::File::create(pack.join(file.name))
                .unwrap()
                .set_len(file.size_bytes)
                .unwrap();
        }
        std::fs::write(
            pack.join(rawmakase_pack::RECEIPT),
            rawmakase_pack::receipt(&rawmakase_denoise::pack::files()),
        )
        .unwrap();
        let ctx = Context::builder().local_data_dir(&local).build().unwrap();
        let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
        let ai = ctx.ai_denoise();
        let no_runtime = |e: Error| {
            assert_eq!(e.kind(), ErrorKind::Invalid, "{e:#}");
            assert!(e.to_string().contains("ONNX Runtime library"), "{e}");
            e
        };
        assert!(!ai.neural_engine());
        no_runtime(ai.ready(&ctx).err().expect("refused"));
        ai.set_neural_engine(true);
        assert!(ai.neural_engine());
        if !AiDenoise::neural_engine_available() {
            no_runtime(ai.ready(&ctx).err().expect("refused"));
            return;
        }
        ai.ready(&ctx).unwrap();
        let export = |name: &str| {
            let mut request = ExportRequest::new(dir.path().join(name));
            request.set_ai_denoise(Some(ai.clone()));
            photo
                .export(&denoised(&photo), &request, Cancel::NEVER, |_| {})
                .unwrap_err()
        };
        // The stand-in model doesn't load on the Neural Engine, which is given up;
        // the GPU has no runtime, and the error says why the Neural Engine went.
        let first = no_runtime(export("first.jpg"));
        assert!(
            first.to_string().contains("Neural Engine was given up"),
            "{first}"
        );
        assert!(ai.neural_engine_failure().is_some());
        let next = no_runtime(ai.ready(&ctx).err().expect("refused"));
        assert!(
            next.to_string().contains("gave up the Neural Engine"),
            "{next}"
        );
        // Chosen again, it is tried again.
        ai.set_neural_engine(true);
        assert!(ai.neural_engine_failure().is_none());
        ai.ready(&ctx).unwrap();
        assert!(ai.stop(Duration::from_secs(5)));
    }

    /// Without a local data folder there is no model to find.
    #[test]
    fn a_context_without_a_local_data_folder_has_no_model() {
        let ai = Context::builder().build().unwrap().ai_denoise();
        assert!(!ai.is_installed());
        assert_eq!(ai.clone(), ai, "clones share the service");
        assert_ne!(ai, context().ai_denoise(), "each call makes its own");
    }
}

/// What an export refuses an AI Denoise service for, each of a kind an app
/// shows: another context's, one stopped, and a context with no runtime
/// or one that won't load.
#[cfg(feature = "ai-denoise")]
#[test]
fn an_export_refuses_a_service_it_cannot_run() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    // The model's files at their sizes, with the receipt an install writes.
    let local = dir.path().join("local");
    let pack = rawmakase_denoise::pack::dir(&local);
    std::fs::create_dir_all(&pack).unwrap();
    for file in rawmakase_denoise::pack::files() {
        std::fs::File::create(pack.join(file.name))
            .unwrap()
            .set_len(file.size_bytes)
            .unwrap();
    }
    std::fs::write(
        pack.join(rawmakase_pack::RECEIPT),
        rawmakase_pack::receipt(&rawmakase_denoise::pack::files()),
    )
    .unwrap();
    let ctx = Context::builder().local_data_dir(&local).build().unwrap();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let mut recipe = photo.starting_recipe(&adobe()).unwrap().recipe;
    photo
        .set(&mut recipe, Parameter::AiDenoiseAmount, 1.)
        .unwrap();
    recipe.set_ai_denoise(true);
    let export = |ai: &AiDenoise| {
        let out = dir.path().join("out.jpg");
        let mut request = ExportRequest::new(&out);
        request.set_ai_denoise(Some(ai.clone()));
        let e = photo
            .export(&recipe, &request, Cancel::NEVER, |_| {})
            .unwrap_err();
        assert!(!out.exists());
        e
    };
    let theirs = Context::builder()
        .local_data_dir(&local)
        .build()
        .unwrap()
        .ai_denoise();
    assert!(theirs.is_installed());
    assert_eq!(
        export(&theirs).kind(),
        ErrorKind::Invalid,
        "another context's"
    );
    let unplaced = Context::builder().build().unwrap();
    let theirs_photo = unplaced.open(chart(), Cancel::NEVER).unwrap();
    let mut unplaced_request = ExportRequest::new(dir.path().join("unplaced.jpg"));
    unplaced_request.set_ai_denoise(Some(unplaced.ai_denoise()));
    let e = theirs_photo
        .export(&recipe, &unplaced_request, Cancel::NEVER, |_| {})
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Invalid, "no local data folder: {e:#}");
    assert!(e.to_string().contains("local data folder"), "{e}");
    let ai = ctx.ai_denoise();
    let e = export(&ai);
    assert_eq!(e.kind(), ErrorKind::Invalid, "no runtime: {e:#}");
    assert!(e.to_string().contains("ONNX Runtime"), "{e}");
    // Runtimes given none of which loads are the context's configuration
    // too, each named with why.
    let not_a_library = dir.path().join("libonnxruntime.so");
    std::fs::write(&not_a_library, b"not a library").unwrap();
    let not_there = dir.path().join("gone").join("libonnxruntime.so");
    let given = Context::builder()
        .local_data_dir(&local)
        .onnx_runtimes([&not_a_library, &not_there])
        .build()
        .unwrap();
    let given_photo = given.open(chart(), Cancel::NEVER).unwrap();
    let given_ai = given.ai_denoise();
    let mut given_request = ExportRequest::new(dir.path().join("given.jpg"));
    given_request.set_ai_denoise(Some(given_ai.clone()));
    let e = given_photo
        .export(&recipe, &given_request, Cancel::NEVER, |_| {})
        .unwrap_err();
    assert_eq!(
        e.kind(),
        ErrorKind::Invalid,
        "a runtime that won't load: {e:#}"
    );
    for named in [&not_a_library, &not_there] {
        assert!(
            format!("{e:#}").contains(&named.display().to_string()),
            "{e:#}"
        );
    }
    assert!(given_ai.stop(Duration::from_secs(1)));
    assert!(ai.stop(Duration::from_secs(1)));
    let e = export(&ai);
    assert_eq!(e.kind(), ErrorKind::Other, "stopped: {e:#}");
    assert!(e.to_string().contains("stopped"), "{e}");
}

#[test]
fn profile_and_style_raw_defaults_round_trip_and_match_set_profile() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    // Metadata exposes camera_look (None on the synthetic DNG chart).
    assert_eq!(photo.metadata().camera_look, None);

    // Camera Look (fitted) is refused by DefaultChoice::profile.
    let mut fitted_profile = (*photo.profiles()[0].0).clone();
    fitted_profile.name = rawmakase_model::camera_profiles::fitted::LOOK.into();
    let fitted = Profile(Arc::new(fitted_profile));
    assert_eq!(DefaultChoice::profile(&fitted), None);

    // Every listed profile can be chosen as a DefaultChoice::Profile, round-trips
    // through Defaults::choices, and resolves identically to applying the profile
    // with Photo::set_profile over Adobe Default (for a normal color RAW with
    // unclamped white balance).
    assert!(!photo.profiles().is_empty());
    let base = photo.starting_recipe(&adobe()).unwrap().recipe;
    for p in photo.profiles() {
        let Some(choice) = DefaultChoice::profile(p) else {
            continue;
        };
        let raw_defaults = RawDefaults {
            master: choice.clone(),
            camera_overrides: false,
            cameras: vec![],
            styles: vec![StyleDefault {
                camera: format!("{} {}", photo.metadata().make, photo.metadata().model),
                style: "Monochrome".into(),
                choice,
            }],
            lens_profile_corrections: false,
            remove_chromatic_aberration: false,
            apply_aspect_marker: false,
        };
        let loaded = ctx.raw_defaults(&raw_defaults);
        assert_eq!(loaded.choices(), raw_defaults);

        let started = photo.starting_recipe(&loaded).unwrap();
        assert_eq!(started.note, None, "profile {}", p.name());

        let mut via_set = base.clone();
        photo.set_profile(&mut via_set, p).unwrap();
        assert_eq!(started.recipe, via_set, "profile {}", p.name());
    }
}

#[test]
fn optical_raw_defaults_round_trip_and_apply_to_starting_recipe() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let base = photo.starting_recipe(&adobe()).unwrap().recipe;
    assert!(!base.0.lens_profile);
    assert!(!base.0.lens_ca);

    let choices = RawDefaults {
        master: DefaultChoice::Rawmakase,
        lens_profile_corrections: true,
        remove_chromatic_aberration: true,
        apply_aspect_marker: true,
        ..Default::default()
    };
    let loaded = ctx.raw_defaults(&choices);
    assert_eq!(loaded.choices(), choices);

    let started = photo.starting_recipe(&loaded).unwrap();
    assert_eq!(started.note, None);
    assert!(started.recipe.0.lens_profile);
    assert!(started.recipe.0.lens_ca);
    let rawmakase_only = ctx.raw_defaults(&RawDefaults {
        master: DefaultChoice::Rawmakase,
        ..Default::default()
    });
    let expected_profile = photo
        .starting_recipe(&rawmakase_only)
        .unwrap()
        .recipe
        .0
        .profile;
    assert_eq!(started.recipe.0.profile, expected_profile);
}

#[test]
fn active_extension_filters_are_refused_as_unsupported() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Half, Cancel::NEVER).unwrap();
    let mut raw_recipe = rawmakase_model::model::recipe::Recipe::default();
    raw_recipe
        .filters
        .push(rawmakase_model::model::filters::FilterInstance {
            instance_id: "f1".into(),
            extension_id: "dev.test.ext".into(),
            filter_id: "grain".into(),
            enabled: true,
            stage: rawmakase_model::model::filters::FilterStage::Finish,
            params_version: 1,
            seed: 1,
            params: Default::default(),
        });
    let recipe =
        Recipe::from_json(&rawmakase_model::model::saved_format::to_text(&raw_recipe)).unwrap();
    let err = ctx
        .render(&image, &recipe, View::Fit(64), Cancel::NEVER)
        .expect_err("active extension filters must be refused by rawmakase-core");
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    #[cfg(feature = "export")]
    {
        let dir = tempfile::tempdir().unwrap();
        let req = ExportRequest::new(dir.path().join("out.jpg"));
        let err = photo
            .export(&recipe, &req, Cancel::NEVER, |_| {})
            .expect_err("export with active extension filters must be refused by rawmakase-core");
        assert_eq!(err.kind(), ErrorKind::Unsupported);
    }
}

#[test]
fn image_preview_preserves_photo_scale_and_honours_cancel() {
    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let full = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let full_stats = full.stats();
    assert!(!full_stats.reduced);
    assert_eq!(full.camera().photo_scale(), 1.);

    // Zero or >= full edge returns the image unchanged.
    let same_zero = full.preview(0, Cancel::NEVER).unwrap();
    assert_eq!(same_zero.stats().width, full_stats.width);
    assert!(!same_zero.stats().reduced);
    let same_large = full.preview(full_stats.width + 100, Cancel::NEVER).unwrap();
    assert_eq!(same_large.stats().width, full_stats.width);
    assert!(!same_large.stats().reduced);

    // Reduction sets `reduced`/`fast`, preserves `photo_scale()`, and marks
    // highlights recovered without duplicating the buffer.
    let reduced = full.preview(320, Cancel::NEVER).unwrap();
    let stats = reduced.stats();
    assert_eq!(stats.width.max(stats.height), 320);
    assert!(stats.reduced);
    let expected_scale = 320. / full_stats.width.max(full_stats.height) as f32;
    assert!(
        (reduced.camera().photo_scale() - expected_scale).abs() < 1e-5,
        "photo_scale={}, expected={expected_scale}",
        reduced.camera().photo_scale()
    );
    let rec = reduced
        .camera()
        .recovered
        .get()
        .expect("preview is already highlight-recovered");
    assert!(rec.pixels.shares_buffer(&reduced.camera().pixels));

    // Cancellation stops before work starts.
    let flag = std::sync::atomic::AtomicBool::new(true);
    let err = full
        .preview(320, Cancel::new(&flag))
        .expect_err("cancelled preview must fail");
    assert!(err.is_cancelled(), "{err:#}");
}

#[cfg(feature = "export")]
#[test]
fn export_image_uses_reduced_preview_and_validates_provenance_and_live_file() {
    let dir = tempfile::tempdir().unwrap();
    let path_a = dir.path().join("a.dng");
    let path_b = dir.path().join("b.dng");
    std::fs::copy(chart(), &path_a).unwrap();
    std::fs::copy(chart(), &path_b).unwrap();

    let ctx = context();
    let photo_a = ctx.open(&path_a, Cancel::NEVER).unwrap();
    let photo_b = ctx.open(&path_b, Cancel::NEVER).unwrap();
    let full_a = photo_a.decode(Decode::Full, Cancel::NEVER).unwrap();
    let full_b = photo_b.decode(Decode::Full, Cancel::NEVER).unwrap();
    let preview_a = full_a.preview(320, Cancel::NEVER).unwrap();
    let preview_b = full_b.preview(320, Cancel::NEVER).unwrap();

    let mut recipe = photo_a.starting_recipe(&adobe()).unwrap().recipe;
    photo_a
        .set(&mut recipe, Parameter::SharpeningAmount, 0.9)
        .unwrap();
    photo_a
        .set(&mut recipe, Parameter::SharpeningRadius, 2.5)
        .unwrap();

    // Exporting `preview_a` without a long-edge cap renders at the preview's
    // own size rather than re-decoding full sensor resolution, and scales
    // sharpening by `photo_scale()` rather than full-photo pixels.
    let out_reduced = dir.path().join("reduced.png");
    let exported = photo_a
        .export_image(
            &preview_a,
            &recipe,
            &ExportRequest::new(&out_reduced),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap();
    assert_eq!(
        (exported.width, exported.height),
        (preview_a.stats().width, preview_a.stats().height)
    );
    let rendered_img = ::image::open(&out_reduced).unwrap().to_rgb8();
    assert_eq!(
        rendered_img.dimensions(),
        (preview_a.stats().width, preview_a.stats().height)
    );
    // Verify `export_image` applied `photo_scale()` rather than unscaled full-res
    // sharpening radii (`fast = false`): compare against an unscaled copy of the
    // same reduced pixels.
    let mut unscaled_cam = (**preview_a.camera()).clone();
    unscaled_cam.fast = false;
    unscaled_cam.pixels.share();
    let _ = unscaled_cam
        .recovered
        .set(std::sync::Arc::new(unscaled_cam.clone()));
    let unscaled_out = rawmakase_engine::develop::render_export(
        &unscaled_cam,
        &recipe.0.checked().unwrap(),
        None,
        0,
        OutputSpace::Srgb,
        Cancel::NEVER,
    )
    .unwrap();
    let scaled_out = rawmakase_engine::develop::render_export(
        preview_a.camera(),
        &recipe.0.checked().unwrap(),
        None,
        0,
        OutputSpace::Srgb,
        Cancel::NEVER,
    )
    .unwrap();
    assert_eq!(
        rendered_img.as_raw().as_slice(),
        scaled_out.rgb8().as_slice()
    );
    assert_ne!(
        rendered_img.as_raw().as_slice(),
        unscaled_out.rgb8().as_slice(),
        "export_image must scale sharpening by photo_scale(), not full-photo pixels"
    );

    // Rendering a reduced preview with Auto Lateral CA enabled must not prime
    // or poison the full-resolution source decode's `metadata.lateral_ca`.
    let mut ca_recipe = recipe.clone();
    ca_recipe.0.lens_ca = true;
    assert!(full_a.camera().metadata.lateral_ca.get().is_none());
    let out_ca = dir.path().join("reduced_ca.png");
    photo_a
        .export_image(
            &preview_a,
            &ca_recipe,
            &ExportRequest::new(&out_ca),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap();
    assert!(
        preview_a.camera().metadata.lateral_ca.get().is_some(),
        "preview export should prime its own lateral_ca"
    );
    assert!(
        full_a.camera().metadata.lateral_ca.get().is_none(),
        "preview export must not poison the full-resolution decode's lateral_ca"
    );

    // Passing another photo's image (full or preview) is refused.
    for (name, foreign) in [
        ("foreign_full.png", &full_b),
        ("foreign_preview.png", &preview_b),
    ] {
        let target = dir.path().join(name);
        let err = photo_a
            .export_image(
                foreign,
                &recipe,
                &ExportRequest::new(&target),
                Cancel::NEVER,
                |_| {},
            )
            .expect_err("another photo's image must be refused");
        assert_eq!(err.kind(), ErrorKind::Invalid, "{err:#}");
        assert!(!target.exists());
    }

    // AI Denoise on a reduced image is refused as Invalid before any render.
    let mut ai_recipe = recipe.clone();
    photo_a
        .set(&mut ai_recipe, Parameter::AiDenoiseAmount, 1.)
        .unwrap();
    ai_recipe.set_ai_denoise(true);
    assert!(full_a.can_export(&ai_recipe));
    assert!(!preview_a.can_export(&ai_recipe));
    let ai_target = dir.path().join("ai_reduced.png");
    let err = photo_a
        .export_image(
            &preview_a,
            &ai_recipe,
            &ExportRequest::new(&ai_target),
            Cancel::NEVER,
            |_| {},
        )
        .expect_err("AI Denoise on a reduced preview must be refused");
    assert_eq!(err.kind(), ErrorKind::Invalid, "{err:#}");
    assert!(!ai_target.exists());

    // AI Film Dust Removal with an active dust map is refused on a reduced image
    // instead of silently skipping dust healing and asset validation.
    let mut film_dust_recipe = recipe.clone();
    film_dust_recipe.0.film_dust = rawmakase_model::model::film_dust::FilmDust {
        enabled: true,
        asset: Some(rawmakase_model::model::film_dust::FilmDustAsset {
            id: format!("sha256:{}", "0".repeat(64)),
            width: full_a.stats().width,
            height: full_a.stats().height,
            manifest_sha256: "0".repeat(64),
            within_contract: false,
            unknown: Default::default(),
        }),
        ..Default::default()
    };
    assert!(full_a.can_export(&film_dust_recipe));
    assert!(!preview_a.can_export(&film_dust_recipe));
    let dust_target = dir.path().join("film_dust_reduced.png");
    let err = photo_a
        .export_image(
            &preview_a,
            &film_dust_recipe,
            &ExportRequest::new(&dust_target),
            Cancel::NEVER,
            |_| {},
        )
        .expect_err("AI Film Dust Removal on a reduced preview must be refused");
    assert_eq!(err.kind(), ErrorKind::Invalid, "{err:#}");
    assert!(
        err.to_string().contains("AI Film Dust Removal"),
        "expected film-dust full-size message, got {err:#}"
    );
    assert!(!dust_target.exists());

    // Infrared Dust Removal without an infrared plane on the photo is a no-op
    // at full resolution, so `can_export` stays true on a reduced preview.
    let mut ir_recipe = recipe.clone();
    ir_recipe.0.infrared_dust.enabled = true;
    assert!(preview_a.can_export(&ir_recipe));

    // Cancellation stops before exporting.
    let flag = std::sync::atomic::AtomicBool::new(true);
    let cancelled_target = dir.path().join("cancelled.png");
    let err = photo_a
        .export_image(
            &preview_a,
            &recipe,
            &ExportRequest::new(&cancelled_target),
            Cancel::new(&flag),
            |_| {},
        )
        .expect_err("cancelled export_image must fail");
    assert!(err.is_cancelled(), "{err:#}");
    assert!(!cancelled_target.exists());

    // Replacing the source file on disk is detected even with a held preview.
    let mut bytes = std::fs::read(&path_a).unwrap();
    bytes.push(0);
    std::fs::write(&path_a, &bytes).unwrap();
    for (name, img) in [
        ("changed_preview.png", &preview_a),
        ("changed_full.png", &full_a),
    ] {
        let target = dir.path().join(name);
        let err = photo_a
            .export_image(
                img,
                &recipe,
                &ExportRequest::new(&target),
                Cancel::NEVER,
                |_| {},
            )
            .expect_err("replaced source file must return Changed");
        assert_eq!(err.kind(), ErrorKind::Changed, "{err:#}");
        assert!(!target.exists());
    }
}

#[test]
fn mask_overlay_weights_handles_full_size_panels_range_and_errors() {
    use rawmakase_model::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use rawmakase_model::model::panels::{Panel, PanelState};

    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let base = photo.starting_recipe(&adobe()).unwrap().recipe;

    // Missing mask index returns Ok(None).
    assert!(image.mask_overlay_weights(&base, 0, 128).unwrap().is_none());

    // Invalid recipe returns ErrorKind::Invalid rather than Ok(None).
    let mut invalid = base.clone();
    invalid.0.exposure = f32::NAN;
    let err = image
        .mask_overlay_weights(&invalid, 0, 128)
        .expect_err("invalid recipe must fail");
    assert_eq!(err.kind(), ErrorKind::Invalid, "{err:#}");

    // Linear gradient mask.
    let mut with_linear = base.clone();
    with_linear.0.masks.push(MaskGroup {
        name: "Linear".into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.0, 0.2],
            to: [0.0, 0.8],
        })],
        ..Default::default()
    });

    // max_edge == 0 evaluates at full output resolution (not 1x1).
    let (full_w, full_h) = image.output_size(&with_linear).unwrap();
    let (w, h, alpha) = image
        .mask_overlay_weights(&with_linear, 0, 0)
        .unwrap()
        .expect("linear mask overlay");
    assert_eq!((w, h), (full_w, full_h));
    assert_eq!(alpha.len(), (full_w as usize) * (full_h as usize));
    assert!(alpha.iter().any(|&v| v > 200));
    assert!(alpha.iter().any(|&v| v < 50));

    // Switched-off Transform panel must match the untransformed overlay.
    let baseline = image
        .mask_overlay_weights(&with_linear, 0, 128)
        .unwrap()
        .expect("baseline linear overlay");
    let mut transform_off = with_linear.clone();
    transform_off.0.transform.vertical = 0.5;
    transform_off.0.transform.rotate = 10.0;
    transform_off
        .0
        .panels
        .set(Panel::Transform, PanelState::Off);
    let after_off = image
        .mask_overlay_weights(&transform_off, 0, 128)
        .unwrap()
        .expect("transform-off linear overlay");
    assert_eq!(after_off, baseline);

    // Switched-off Masks panel returns Ok(None), matching resolved recipe policy.
    let mut masks_off = with_linear.clone();
    masks_off.0.panels.set(Panel::Masks, PanelState::Off);
    assert!(
        image
            .mask_overlay_weights(&masks_off, 0, 128)
            .unwrap()
            .is_none()
    );

    // Luminance range mask reads developed pixels rather than an all-black buffer.
    let mut with_range = base.clone();
    with_range.0.masks.push(MaskGroup {
        name: "Highlights".into(),
        components: vec![MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.4,
            high: 1.0,
            falloff: [0.0, 0.0],
        })],
        ..Default::default()
    });
    let (rw, rh, range_alpha) = image
        .mask_overlay_weights(&with_range, 0, 128)
        .unwrap()
        .expect("luminance range overlay");
    assert_eq!(range_alpha.len(), (rw as usize) * (rh as usize));
    assert!(
        range_alpha.iter().any(|&v| v > 0),
        "luminance range 0.4..=1.0 must select non-black chart pixels"
    );
    assert!(
        range_alpha.iter().any(|&v| v < 255),
        "luminance range 0.4..=1.0 must exclude dark chart pixels"
    );

    // Missing bitmap mask asset returns ErrorKind::Missing(Missing::Raster), never zeros.
    let mut with_missing_bitmap = base;
    with_missing_bitmap.0.masks.push(MaskGroup {
        name: "Missing".into(),
        components: vec![MaskComponent::new(MaskShape::Bitmap(
            rawmakase_model::model::masks::BitmapMask {
                id: "00000000000000000000000000000000".into(),
                width: 8,
                height: 8,
                sampling: rawmakase_model::model::masks::BITMAP_SAMPLING,
                source: None,
            },
        ))],
        ..Default::default()
    });
    let err = image
        .mask_overlay_weights(&with_missing_bitmap, 0, 128)
        .expect_err("missing bitmap raster must fail");
    assert_eq!(err.kind(), ErrorKind::Missing(Missing::Raster), "{err:#}");
}

#[test]
fn view_mapping_helpers_round_trip_and_follow_resolved_lens_policy() {
    use rawmakase_model::model::panels::{Panel, PanelState};
    use rawmakase_model::optics::{LensCorrection, Radial};

    let ctx = context();
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Half, Cancel::NEVER).unwrap();
    let base = photo.starting_recipe(&adobe()).unwrap().recipe;

    // image_aspect matches the camera-oriented frame dimensions.
    let (w, h) = image.output_size(&base).unwrap();
    let expected_aspect = w as f32 / h as f32;
    assert!((image.image_aspect() - expected_aspect).abs() < 1e-3);

    // Round-trip under crop, straighten, rotation, and transform.
    let mut edited = base.clone();
    edited.0.crop = [0.1, 0.15, 0.85, 0.9];
    edited.0.straighten = 7.5;
    edited.0.rotation = 1;
    edited.0.transform.vertical = 0.25;
    edited.0.transform.horizontal = -0.15;

    for (u, v) in [(0.2, 0.3), (0.5, 0.5), (0.8, 0.7)] {
        let [x, y] = image.view_to_image(&edited, u, v);
        let [u2, v2] = image.image_to_view(&edited, x, y);
        assert!(
            (u2 - u).abs() < 1e-3 && (v2 - v).abs() < 1e-3,
            "round-trip failed for ({u}, {v}) -> [{x}, {y}] -> [{u2}, {v2}]"
        );
    }

    // view_radius returns positive finite radii that grow with input radius
    // (and scale linearly when no perspective warp is applied).
    let [bx1, by1] = image.view_radius(&base, 0.5, 0.5, 0.1);
    let [bx2, by2] = image.view_radius(&base, 0.5, 0.5, 0.2);
    assert!((bx2 / bx1 - 2.0).abs() < 1e-4 && (by2 / by1 - 2.0).abs() < 1e-4);
    let [rx1, ry1] = image.view_radius(&edited, 0.5, 0.5, 0.1);
    let [rx2, ry2] = image.view_radius(&edited, 0.5, 0.5, 0.2);
    assert!(rx1 > 0.0 && ry1 > 0.0 && rx1.is_finite() && ry1.is_finite());
    assert!(rx2 > rx1 && ry2 > ry1);

    // view_points_to_image matches view_to_image and ignores a trailing odd element.
    let packed = [0.2, 0.3, 0.75, 0.6, 0.99];
    let batch = image.view_points_to_image(&edited, &packed);
    assert_eq!(batch.len(), 4);
    let p0 = image.view_to_image(&edited, 0.2, 0.3);
    let p1 = image.view_to_image(&edited, 0.75, 0.6);
    assert_eq!(&batch[0..2], &p0);
    assert_eq!(&batch[2..4], &p1);

    // Switched-off LensCorrections panel disables optional built-in distortion (default_on == false),
    // matching Recipe::resolved(&image.metadata), while preserving always-on (default_on == true).
    let optional_lens_image = image.with_lens(Some(LensCorrection {
        source: "Optional built-in".into(),
        default_on: false,
        distortion: Radial::new(vec![0.0, 1.0], vec![1.0, 1.15]),
        ..Default::default()
    }));
    let mut lens_on = base.clone();
    lens_on.0.lens_builtin = true;
    lens_on.0.panels.set(Panel::LensCorrections, PanelState::On);
    let mut lens_off = lens_on.clone();
    lens_off
        .0
        .panels
        .set(Panel::LensCorrections, PanelState::Off);
    let mut no_lens = base;
    no_lens.0.lens_builtin = false;

    let with_on = optional_lens_image.view_to_image(&lens_on, 0.1, 0.1);
    let with_off = optional_lens_image.view_to_image(&lens_off, 0.1, 0.1);
    let without = optional_lens_image.view_to_image(&no_lens, 0.1, 0.1);
    assert!(
        (with_on[0] - without[0]).abs() > 1e-3,
        "optional built-in distortion should shift coordinates when panel is on"
    );
    assert!(
        (with_off[0] - without[0]).abs() < 1e-6 && (with_off[1] - without[1]).abs() < 1e-6,
        "optional built-in distortion must be bypassed when LensCorrections panel is off"
    );

    let fixed_lens_image = image.with_lens(Some(LensCorrection {
        source: "Always-on built-in".into(),
        default_on: true,
        distortion: Radial::new(vec![0.0, 1.0], vec![1.0, 1.15]),
        ..Default::default()
    }));
    let fixed_on = fixed_lens_image.view_to_image(&lens_on, 0.1, 0.1);
    let fixed_off = fixed_lens_image.view_to_image(&lens_off, 0.1, 0.1);
    assert!(
        (fixed_off[0] - fixed_on[0]).abs() < 1e-6 && (fixed_off[1] - fixed_on[1]).abs() < 1e-6,
        "always-on camera distortion must be preserved when LensCorrections panel is off"
    );
}
