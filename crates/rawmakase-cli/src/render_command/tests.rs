use super::*;
use rawmakase_core::DefaultChoice;
use rawmakase_interop::presets;
use rawmakase_model::model::recipe::Recipe;

fn chart_fixture() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/charts/synthetic-d65.dng")
}

/// A copy of the synthetic chart in `dir`, named `name`.
fn chart(dir: &Path, name: &str) -> PathBuf {
    let photo = dir.join(name);
    std::fs::copy(chart_fixture(), &photo).unwrap();
    photo
}

/// An XMP preset in `dir` that sets Exposure to `exposure`.
fn exposure_xmp(dir: &Path, name: &str, exposure: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:Exposure2012="{exposure}"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">{name}</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#
        ),
    )
    .unwrap();
    path
}

/// Raw defaults whose master is the preset at `preset`, which need not exist.
fn defaults(preset: &Path) -> RawDefaults {
    RawDefaults {
        master: DefaultChoice::Preset {
            id: preset.to_string_lossy().into_owned(),
            name: "Brighter".into(),
        },
        ..Default::default()
    }
}

/// The context the binary makes for a command, without its folders: with
/// `gpu`, the GPU opened and the exports on it, as `--gpu` asks.
fn context_for(gpu: bool) -> Result<Context> {
    use rawmakase_core::Gpu;
    let builder = if gpu {
        Context::builder()
            .gpu(Gpu::Open(Default::default()))
            .gpu_exports(true)
    } else {
        Context::builder().gpu(Gpu::Off)
    };
    Ok(builder.build()?)
}

/// What a command printed, and how it ended.
struct Run {
    result: Result<()>,
    out: String,
    err: String,
}

fn run(command: impl FnOnce(&mut Console<'_>) -> Result<()>) -> Run {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let result = command(&mut Console {
        out: &mut out,
        err: &mut err,
    });
    Run {
        result,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

/// `render` of `photo` to a small TIFF, saving the recipe it used: the Exposure it
/// rendered with, and what it printed.
fn exposure_rendered_with(
    photo: &Path,
    raw_defaults: &RawDefaults,
    catalog_edit: Option<CatalogEditFn<'_>>,
    legacy_sidecar: Option<LegacySidecarFn<'_>>,
    change: impl FnOnce(&mut Render),
) -> (f32, Run) {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = photo.parent().unwrap();
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let recipe = dir.join(format!("recipe-{n}.json"));
    let mut options = Render {
        input: photo.to_path_buf(),
        output: dir.join(format!("out-{n}.tif")),
        save_recipe: Some(recipe.clone()),
        max_edge: 64,
        ..Default::default()
    };
    change(&mut options);
    let run = run(|console| {
        render(
            &options,
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &|| raw_defaults.clone(),
                catalog_edit,
                legacy_sidecar,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
    let exposure = presets::load_preset(&recipe).unwrap().recipe.exposure;
    (exposure, run)
}

fn exposure_rendered(
    photo: &Path,
    raw_defaults: &RawDefaults,
    change: impl FnOnce(&mut Render),
) -> (f32, Run) {
    exposure_rendered_with(photo, raw_defaults, None, None, change)
}

/// The edit `render` starts from: `--recipe`, else a legacy sidecar (not with
/// `--catalog`), else the catalog's edit or the raw defaults the caller passed;
/// then `--exposure`, and the `--xmp` preset with `--exposure` again over it.
#[test]
fn render_layers_its_edit_sources_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    let photo = chart(&photos, "chart.dng");
    let brighter = defaults(&exposure_xmp(dir.path(), "Brighter.xmp", "+0.70"));

    // Nothing but the raw defaults, which the caller passes, not the session's.
    assert_eq!(exposure_rendered(&photo, &brighter, |_| {}).0, 0.7);

    // A legacy sidecar comes before them.
    let metadata = photo::open(&photo, &photo::LensProfiles::none())
        .unwrap()
        .metadata;
    let sidecar = Recipe {
        exposure: 0.3,
        ..Recipe::for_metadata(&metadata)
    };
    let with_sidecar = |_: &Path| Ok(Some(sidecar.clone()));
    let empty_catalog = |_: &Path, _: &Path, _: &mut dyn Write| Ok(edits::EditRecord::default());
    assert_eq!(
        exposure_rendered_with(&photo, &brighter, None, Some(&with_sidecar), |_| {}).0,
        0.3
    );

    // An explicit recipe before both.
    let explicit = dir.path().join("explicit.json");
    let darker = Recipe {
        exposure: -1.,
        ..Default::default()
    };
    presets::save_preset(&explicit, &darker, &metadata).unwrap();
    let with_recipe = |o: &mut Render| o.recipe = Some(explicit.clone());
    assert_eq!(
        exposure_rendered_with(
            &photo,
            &brighter,
            Some(&empty_catalog),
            Some(&with_sidecar),
            with_recipe
        )
        .0,
        -1.
    );

    // --exposure over whichever it is.
    let (exposure, _) = exposure_rendered_with(
        &photo,
        &brighter,
        Some(&empty_catalog),
        Some(&with_sidecar),
        |o| {
            with_recipe(o);
            o.exposure = Some(0.25);
        },
    );
    assert_eq!(exposure, 0.25);

    // An XMP preset over the edit, and --exposure again over the preset.
    let xmp = exposure_xmp(dir.path(), "Bright.xmp", "+1.50");
    let with_xmp = |o: &mut Render| o.xmp = Some(xmp.clone());
    assert_eq!(
        exposure_rendered_with(
            &photo,
            &brighter,
            Some(&empty_catalog),
            Some(&with_sidecar),
            with_xmp
        )
        .0,
        1.5
    );
    let (exposure, _) = exposure_rendered_with(
        &photo,
        &brighter,
        Some(&empty_catalog),
        Some(&with_sidecar),
        |o| {
            with_xmp(o);
            o.exposure = Some(0.25);
        },
    );
    assert_eq!(exposure, 0.25);

    // With a catalog the sidecar is not read: a photo the catalog has no edit of
    // starts from the raw defaults.
    let catalog = dir.path().join("photos.rawmakase");
    let (exposure, _) = exposure_rendered_with(
        &photo,
        &brighter,
        Some(&empty_catalog),
        Some(&with_sidecar),
        |o| o.catalog = Some(catalog.clone()),
    );
    assert_eq!(exposure, 0.7);
}

/// What resolving the edit warns about is printed on standard error, and the render
/// goes on: here, raw defaults whose preset is gone start from Adobe Default.
#[test]
fn render_prints_the_edits_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let gone = defaults(&dir.path().join("Gone.xmp"));
    let (exposure, run) = exposure_rendered(&photo, &gone, |_| {});
    assert_eq!(exposure, 0.);
    assert!(run.err.contains("Brighter"), "{}", run.err);
    assert!(!run.out.contains("Brighter"), "{}", run.out);
    // What it rendered goes to standard output.
    assert!(run.out.contains("| develop "), "{}", run.out);
}

/// An existing output is refused, and left as it was, unless `--overwrite`.
#[test]
fn render_refuses_an_existing_output_without_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let output = dir.path().join("taken.jpg");
    std::fs::write(&output, b"kept").unwrap();
    let options = Render {
        input: photo,
        output: output.clone(),
        max_edge: 64,
        ..Default::default()
    };
    let raw_defaults = defaults(&dir.path().join("none.xmp"));
    let refused = run(|console| {
        render(
            &options,
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &|| raw_defaults.clone(),
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    let error = refused.result.unwrap_err();
    assert!(error.to_string().contains("already exists"), "{error:#}");
    assert_eq!(std::fs::read(&output).unwrap(), b"kept");
    let replaced = run(|console| {
        render(
            &Render {
                overwrite: true,
                ..options.clone()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &|| raw_defaults.clone(),
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(replaced.result.is_ok(), "{:?}", replaced.result);
    let written = image::open(&output).unwrap();
    assert_eq!(written.width().max(written.height()), 64);
}

/// The raw defaults are read only when the photo starts from them: an explicit
/// recipe, a sidecar or a refused output never wait on the presets the defaults
/// read.
#[test]
fn render_asks_for_what_the_desktop_keeps_only_when_it_needs_it() {
    use std::cell::Cell;
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let raw_defaults = defaults(&dir.path().join("none.xmp"));
    let defaults_read = Cell::new(0);
    let read_defaults = || {
        defaults_read.set(defaults_read.get() + 1);
        raw_defaults.clone()
    };
    let render_to = |output: &str, change: &dyn Fn(&mut Render)| {
        let mut options = Render {
            input: photo.clone(),
            output: dir.path().join(output),
            max_edge: 64,
            ..Default::default()
        };
        change(&mut options);
        let run = run(|console| {
            render(
                &options,
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &read_defaults,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        (run.result.is_ok(), defaults_read.replace(0))
    };
    // A refused output doesn't ask.
    assert_eq!(render_to("out.webp", &|_| {}), (false, 0));
    assert_eq!(
        render_to("out.tif", &|o| o.jxl_quality = Some(80)),
        (false, 0)
    );
    assert_eq!(render_to("out.tif", &|o| o.quality = Some(80)), (false, 0));
    // An explicit recipe needs no raw defaults.
    let explicit = dir.path().join("explicit.json");
    let metadata = photo::open(&photo, &photo::LensProfiles::none())
        .unwrap()
        .metadata;
    presets::save_preset(&explicit, &Recipe::default(), &metadata).unwrap();
    assert_eq!(
        render_to("recipe.tif", &|o| o.recipe = Some(explicit.clone())),
        (true, 0)
    );
    // A stage tap renders without AI Denoise.
    assert_eq!(
        render_to("tap.tif", &|o| o.tap = Some(Tap::SceneOutput)),
        (true, 1)
    );
    // A photo without an edit reads them once.
    assert_eq!(render_to("plain.tif", &|_| {}), (true, 1));
}

/// `--quality` sets a JPEG's quality, 92 when it isn't given as before, and is
/// refused for another format before anything renders.
#[test]
fn render_writes_a_jpeg_at_the_quality_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let raw_defaults = defaults(&dir.path().join("none.xmp"));
    let jpeg = |name: &str, quality: Option<u8>| {
        let output = dir.path().join(name);
        let options = Render {
            input: photo.clone(),
            output: output.clone(),
            max_edge: 256,
            quality,
            ..Default::default()
        };
        let run = run(|console| {
            render(
                &options,
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &|| raw_defaults.clone(),
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        run.result.map(|()| std::fs::read(&output).unwrap())
    };
    let (low, high) = (
        jpeg("10.jpg", Some(10)).unwrap(),
        jpeg("100.jpg", Some(100)).unwrap(),
    );
    assert!(low.len() * 2 < high.len(), "{} / {}", low.len(), high.len());
    assert_eq!(
        jpeg("default.jpg", None).unwrap(),
        jpeg("92.jpg", Some(92)).unwrap()
    );
    let refused = jpeg("out.tif", Some(80)).unwrap_err();
    assert!(refused.to_string().contains("--quality"), "{refused:#}");
    assert!(!dir.path().join("out.tif").exists());
}

/// `render-batch --quality` sets its JPEG jobs' quality, and leaves its other
/// formats as they were.
#[test]
fn render_batch_writes_its_jpegs_at_the_quality_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let xmp = exposure_xmp(dir.path(), "a.xmp", "0");
    let batch = |folder: &str, quality: Option<u8>| {
        let folder = dir.path().join(folder);
        std::fs::create_dir(&folder).unwrap();
        let jobs = serde_json::json!([
            {"xmp": xmp, "output": folder.join("a.jpg"), "max_edge": 256},
            {"xmp": xmp, "output": folder.join("a.png"), "max_edge": 64},
        ]);
        let listing = folder.join("jobs.json");
        std::fs::write(&listing, jobs.to_string()).unwrap();
        let options = RenderBatch {
            input: photo.clone(),
            jobs: listing,
            color_space: OutputSpace::Srgb,
            quality,
            gpu: false,
            preview_edge: 0,
            strict: false,
            sdr_rendition: SdrRenditionArg::HdrOff,
        };
        let run = run(|console| {
            render_batch(
                &options,
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(run.result.is_ok() && run.err.is_empty(), "{}", run.err);
        let read = |name: &str| std::fs::read(folder.join(name)).unwrap();
        (read("a.jpg"), read("a.png"))
    };
    let (default_jpeg, default_png) = batch("default", None);
    let (jpeg_92, _) = batch("92", Some(92));
    let (jpeg_10, png_10) = batch("10", Some(10));
    assert_eq!(default_jpeg, jpeg_92);
    assert!(jpeg_10.len() * 2 < default_jpeg.len());
    assert_eq!(png_10, default_png);
}

/// `render-batch` skips a job whose output exists, reports a job that fails on
/// standard error and renders the rest, and succeeds.
#[test]
fn render_batch_skips_existing_outputs_and_reports_failed_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let out = |name: &str| dir.path().join(name);
    std::fs::write(out("kept.tif"), b"kept").unwrap();
    let broken = dir.path().join("broken.xmp");
    std::fs::write(&broken, "not XMP").unwrap();
    // A preset naming a profile this camera lacks applies only in part: the
    // command takes a preset whole or refuses it, as the corpus gate relies on.
    let partial = dir.path().join("partial.xmp");
    std::fs::write(
        &partial,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:Exposure2012="+1.00" crs:CameraProfile="No Such Profile"/></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let jobs = serde_json::json!([
        {"xmp": exposure_xmp(dir.path(), "a.xmp", "0"), "output": out("kept.tif")},
        {"xmp": broken, "output": out("broken.tif"), "max_edge": 64},
        {"xmp": partial, "output": out("partial.tif"), "max_edge": 64},
        {"xmp": exposure_xmp(dir.path(), "b.xmp", "+1.00"), "output": out("new.tif"), "max_edge": 64},
    ]);
    let listing = dir.path().join("jobs.json");
    std::fs::write(&listing, jobs.to_string()).unwrap();
    let batch = run(|console| {
        render_batch(
            &RenderBatch {
                input: photo.clone(),
                jobs: listing.clone(),
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: false,
                sdr_rendition: SdrRenditionArg::HdrOff,
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(batch.result.is_ok(), "{:?}", batch.result);
    assert_eq!(std::fs::read(out("kept.tif")).unwrap(), b"kept");
    assert!(!batch.err.contains("kept.tif"), "{}", batch.err);
    assert!(batch.err.contains("broken.tif"), "{}", batch.err);
    assert!(!out("broken.tif").exists());
    assert!(batch.err.contains("partial.tif"), "{}", batch.err);
    assert!(
        !out("partial.tif").exists(),
        "a preset applied in part is not rendered"
    );
    assert!(out("new.tif").is_file());
}

#[test]
fn render_batch_preview_edge_reduces_decode_and_matches_full_res_dimensions() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let xmp = exposure_xmp(dir.path(), "look.xmp", "+0.50");
    let render_with = |label: &str, preview_edge: u32| {
        let folder = dir.path().join(label);
        std::fs::create_dir_all(&folder).unwrap();
        let output = folder.join("out.png");
        let jobs = serde_json::json!([
            {"xmp": xmp, "output": output, "max_edge": 64},
        ]);
        let listing = folder.join("jobs.json");
        std::fs::write(&listing, jobs.to_string()).unwrap();
        let batch = run(|console| {
            render_batch(
                &RenderBatch {
                    input: photo.clone(),
                    jobs: listing,
                    color_space: OutputSpace::Srgb,
                    quality: None,
                    gpu: false,
                    preview_edge,
                    strict: false,
                    sdr_rendition: SdrRenditionArg::HdrOff,
                },
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(batch.result.is_ok(), "{:?}", batch.result);
        assert!(batch.err.is_empty(), "{}", batch.err);
        image::open(&output).unwrap().to_rgb8()
    };

    let full = render_with("full", 0);
    let preview = render_with("preview", 512);
    assert_eq!(full.dimensions(), preview.dimensions());
    let channel_means = |img: &image::RgbImage| -> [f32; 3] {
        let mut sums = [0.0f64; 3];
        for p in img.pixels() {
            for (sum, &channel) in sums.iter_mut().zip(&p.0) {
                *sum += channel as f64;
            }
        }
        let n = (img.width() * img.height()) as f64;
        [
            (sums[0] / n) as f32,
            (sums[1] / n) as f32,
            (sums[2] / n) as f32,
        ]
    };
    let full_mean = channel_means(&full);
    let preview_mean = channel_means(&preview);
    for c in 0..3 {
        let diff = (full_mean[c] - preview_mean[c]).abs();
        assert!(
            diff < 4.0,
            "preview-edge channel {c} mean diverged from full-res: full={} preview={}",
            full_mean[c],
            preview_mean[c]
        );
    }
}

fn tap() -> rendered::Rendered {
    rendered::Rendered {
        width: 2,
        height: 1,
        pixels: vec![[0.1, 0.2, 0.3], [0.4, 0.5, 0.6]],
    }
}

#[test]
fn stage_taps_never_replace_raws_their_source_or_unasked_files() {
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("photo.dng");
    std::fs::write(&raw, b"raw bytes").unwrap();
    // Over the RAW it was rendered from, with or without --overwrite.
    for overwrite in [false, true] {
        assert!(save_stage(&raw, &raw, tap(), overwrite).is_err());
        assert_eq!(std::fs::read(&raw).unwrap(), b"raw bytes");
    }
    // Over the source under a non-RAW name.
    let source = dir.path().join("source.tif");
    std::fs::write(&source, b"source").unwrap();
    assert!(save_stage(&source, &source, tap(), true).is_err());
    assert_eq!(std::fs::read(&source).unwrap(), b"source");
    // An existing file only with --overwrite.
    let output = dir.path().join("tap.tif");
    std::fs::write(&output, b"old").unwrap();
    assert!(save_stage(&output, &raw, tap(), false).is_err());
    assert_eq!(std::fs::read(&output).unwrap(), b"old");
    save_stage(&output, &raw, tap(), true).unwrap();
    let written = image::open(&output).unwrap().to_rgb32f();
    assert_eq!(written.dimensions(), (2, 1));
    assert_eq!(written.get_pixel(1, 0).0, [0.4, 0.5, 0.6]);
}

/// An output whose format can't hold the space is refused before anything is read.
#[test]
fn prophoto_is_refused_outside_tiff() {
    use rawmakase_model::color::OutputSpace;
    for name in ["a.jpg", "a.png"] {
        let refused = check_output(std::path::Path::new(name), OutputSpace::ProPhoto);
        assert!(refused.unwrap_err().to_string().contains("TIFF"), "{name}");
        check_output(std::path::Path::new(name), OutputSpace::AdobeRgb).unwrap();
    }
    check_output(std::path::Path::new("a.tiff"), OutputSpace::ProPhoto).unwrap();
    assert!(check_output(std::path::Path::new("a.webp"), OutputSpace::Srgb).is_err());
}

#[test]
fn a_stage_tap_is_only_written_under_a_tiff_name() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("photo.dng");
    for name in ["tap.jpg", "tap.png", "tap.exr", "tap"] {
        let output = dir.path().join(name);
        let refused = save_stage(&output, &source, tap(), false).unwrap_err();
        assert!(refused.to_string().contains(".tif"), "{name}: {refused}");
        assert!(!output.exists(), "{name}");
    }
    for name in ["tap.tif", "tap.TIFF"] {
        save_stage(&dir.path().join(name), &source, tap(), false).unwrap();
    }
}

/// `--gpu` on `render` and `render-batch` succeeds (using GPU when available and
/// falling back cleanly to CPU otherwise) and matches the CPU default output.
#[test]
fn render_and_render_batch_with_gpu_flag_match_cpu_output() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let xmp = exposure_xmp(dir.path(), "a.xmp", "+0.25");

    // Single `render` to PNG (Rgb8 zero-copy) and 16-bit TIFF (Rgb16 zero-copy).
    for ext in ["png", "tif"] {
        let cpu_out = dir.path().join(format!("single-cpu.{ext}"));
        let gpu_out = dir.path().join(format!("single-gpu.{ext}"));
        for (gpu, out) in [(false, &cpu_out), (true, &gpu_out)] {
            let options = Render {
                input: photo.clone(),
                output: out.clone(),
                xmp: Some(xmp.clone()),
                max_edge: 128,
                gpu,
                ..Default::default()
            };
            let res = run(|console| {
                render(
                    &options,
                    &Desktop {
                        context: &context_for,
                        libraries: &Default::default(),
                        raw_defaults: &RawDefaults::default,
                        catalog_edit: None,
                        legacy_sidecar: None,
                        filter_resolver: None,
                    },
                    Cancel::NEVER,
                    console,
                )
            });
            assert!(
                res.result.is_ok(),
                "{ext} gpu={gpu}: {:?} {}",
                res.result,
                res.err
            );
        }
        if ext == "png" {
            let a = image::open(&cpu_out).unwrap().to_rgb8();
            let b = image::open(&gpu_out).unwrap().to_rgb8();
            assert_eq!(a.dimensions(), b.dimensions());
            let max_diff = a
                .as_raw()
                .iter()
                .zip(b.as_raw())
                .map(|(&x, &y)| x.abs_diff(y))
                .max()
                .unwrap_or(0);
            assert!(max_diff <= 1, "PNG max diff {max_diff}");
        } else {
            let a = image::open(&cpu_out).unwrap().to_rgb16();
            let b = image::open(&gpu_out).unwrap().to_rgb16();
            assert_eq!(a.dimensions(), b.dimensions());
            let max_diff = a
                .as_raw()
                .iter()
                .zip(b.as_raw())
                .map(|(&x, &y)| x.abs_diff(y))
                .max()
                .unwrap_or(0);
            assert!(max_diff <= 6, "TIFF max diff {max_diff}");
        }
    }

    // `render-batch` with `--gpu` vs CPU default across multiple jobs.
    let run_batch = |folder: &str, gpu: bool| {
        let folder = dir.path().join(folder);
        std::fs::create_dir(&folder).unwrap();
        let jobs = serde_json::json!([
            {"xmp": xmp, "output": folder.join("a.png"), "max_edge": 96},
            {"xmp": xmp, "output": folder.join("b.tif"), "max_edge": 96},
        ]);
        let listing = folder.join("jobs.json");
        std::fs::write(&listing, jobs.to_string()).unwrap();
        let options = RenderBatch {
            input: photo.clone(),
            jobs: listing,
            color_space: OutputSpace::Srgb,
            quality: None,
            gpu,
            preview_edge: 0,
            strict: false,
            sdr_rendition: SdrRenditionArg::HdrOff,
        };
        let res = run(|console| {
            render_batch(
                &options,
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(
            res.result.is_ok() && res.err.is_empty(),
            "gpu={gpu}: {}",
            res.err
        );
        (folder.join("a.png"), folder.join("b.tif"))
    };
    let (cpu_png, cpu_tif) = run_batch("batch-cpu", false);
    let (gpu_png, gpu_tif) = run_batch("batch-gpu", true);
    let a = image::open(&cpu_png).unwrap().to_rgb8();
    let b = image::open(&gpu_png).unwrap().to_rgb8();
    assert_eq!(a.dimensions(), b.dimensions());
    let png_diff = a
        .as_raw()
        .iter()
        .zip(b.as_raw())
        .map(|(&x, &y)| x.abs_diff(y))
        .max()
        .unwrap_or(0);
    assert!(png_diff <= 1, "batch PNG max diff {png_diff}");
    let a = image::open(&cpu_tif).unwrap().to_rgb16();
    let b = image::open(&gpu_tif).unwrap().to_rgb16();
    assert_eq!(a.dimensions(), b.dimensions());
    let tif_diff = a
        .as_raw()
        .iter()
        .zip(b.as_raw())
        .map(|(&x, &y)| x.abs_diff(y))
        .max()
        .unwrap_or(0);
    assert!(tif_diff <= 6, "batch TIFF max diff {tif_diff}");
}

/// An XMP is the photo's own settings, as Camera Raw saved them: what it
/// records of the photo is kept, Upright's corrections among them, which
/// a preset applied to another photo would leave out (a regression the
/// library's preset application brought, as it re-analyses Upright).
#[test]
fn an_xmp_keeps_the_upright_it_records() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let upright = dir.path().join("upright.xmp");
    std::fs::write(
        &upright,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Version="17.0" crs:ProcessVersion="15.4" crs:Exposure2012="+0.30" crs:PerspectiveUpright="2" crs:UprightTransformCount="6" crs:UprightTransform_0="1,0,0,0,1,0,0,0,1" crs:UprightTransform_1="0.9962,-0.0872,0,0.0872,0.9962,0,0,0,1" crs:UprightTransform_2="0.9962,-0.0872,0,0.0872,0.9962,0,0,0,1" crs:UprightTransform_3="1,0,0,0,1,0,0,0,1" crs:UprightTransform_4="1,0,0,0,1,0,0,0,1" crs:UprightTransform_5="1,0,0,0,1,0,0,0,1" crs:HasSettings="True"/></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let render_to = |name: &str, change: &dyn Fn(&mut Render)| {
        let mut options = Render {
            input: photo.clone(),
            output: dir.path().join(name),
            max_edge: 128,
            ..Default::default()
        };
        change(&mut options);
        let run = run(|console| {
            render(
                &options,
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
        image::open(dir.path().join(name)).unwrap().to_rgb8()
    };
    let with_upright = render_to("upright.tif", &|o| o.xmp = Some(upright.clone()));
    let without = render_to("plain.tif", &|o| o.exposure = Some(0.3));
    assert_ne!(with_upright, without, "the XMP's Upright is rendered");
}

/// The command line writes JPEG XL losslessly unless `render --jxl-quality`
/// asks, as `render-batch`'s help says.
#[test]
fn the_command_lines_jpeg_xl_is_lossless() {
    assert!(!command_line_settings().jxl_lossy);
}

/// `--fast` with `--hdr-export` writes the HDR export it asks for from the
/// half-size decode, as it always has, never an SDR file in its place.
#[test]
fn a_fast_hdr_export_is_an_hdr_export() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let metadata = photo::open(&photo, &photo::LensProfiles::none())
        .unwrap()
        .metadata;
    let mut hdr = Recipe::for_metadata(&metadata);
    hdr.hdr.enabled = true;
    let recipe = dir.path().join("hdr.json");
    presets::save_preset(&recipe, &hdr, &metadata).unwrap();
    let out = dir.path().join("fast-hdr.tif");
    let options = Render {
        input: photo,
        output: out.clone(),
        recipe: Some(recipe),
        fast: true,
        hdr_export: Some(HdrTransferArg::Pq),
        ..Default::default()
    };
    let run = run(|console| {
        render(
            &options,
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
    assert!(run.out.contains("HDR export, peak"), "{}", run.out);
    // A PQ master in Rec. 2020 at half the chart's size: 16 bits a sample.
    let written = image::open(&out).unwrap();
    assert_eq!(written.width(), 485, "half size");
    assert!(
        matches!(written, image::DynamicImage::ImageRgb16(_)),
        "{:?}",
        written.color()
    );
}

/// `--gpu` is the one input that decides where a command renders: the
/// context is made for it, so a GPU run is never the CPU's by a context
/// that disagrees with the option.
#[test]
fn the_context_is_made_as_gpu_asks() {
    use std::cell::RefCell;
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let asked = RefCell::new(Vec::new());
    let context = |gpu: bool| {
        asked.borrow_mut().push(gpu);
        context_for(gpu)
    };
    for gpu in [false, true] {
        let options = Render {
            input: photo.clone(),
            output: dir.path().join(format!("gpu-{gpu}.png")),
            max_edge: 64,
            gpu,
            ..Default::default()
        };
        let run = run(|console| {
            render(
                &options,
                &Desktop {
                    context: &context,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
    }
    assert_eq!(*asked.borrow(), [false, true]);
}
/// `--rule-dump` writes the global tone rule's diagnostics beside a stage tap,
/// for `scripts/corpus/scene-tone-rule.py`; a tap without it writes none.
#[test]
fn a_stage_tap_writes_the_tone_rules_diagnostics_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let xmp = dir.path().join("shadows.xmp");
    std::fs::write(
        &xmp,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Version="15.0" crs:ProcessVersion="11.0" crs:Shadows2012="+100"/></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let dump = dir.path().join("rule");
    let tap = |output: &str, rule_dump: Option<PathBuf>| {
        let options = Render {
            input: photo.clone(),
            output: dir.path().join(output),
            xmp: Some(xmp.clone()),
            tap: Some(Tap::SceneInput),
            rule_dump,
            ..Default::default()
        };
        let run = run(|console| {
            render(
                &options,
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
    };
    tap("plain.tif", None);
    assert!(!dump.with_extension("map").exists());
    tap("dumped.tif", Some(dump.clone()));
    for written in [
        dump.clone(),
        dump.with_extension("map"),
        dump.with_extension("white"),
    ] {
        assert!(written.is_file(), "{}", written.display());
    }
}

/// What an export has to say of its file is said on the error stream, as
/// the desktop says it: a Guided Upright whose one guide can't be solved.
#[test]
fn render_says_what_its_export_noted() {
    use model::transform::{UprightGuide, UprightMode};
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let metadata = photo::open(&photo, &photo::LensProfiles::none())
        .unwrap()
        .metadata;
    let mut guided = Recipe::for_metadata(&metadata);
    guided.upright.mode = UprightMode::Guided;
    guided.upright.guides = vec![UprightGuide {
        a: [0.2, 0.1],
        b: [0.2, 0.9],
    }];
    // A preset can't hold Guided's guides: an edit an older release saved
    // beside the photo can.
    let sidecar = |_: &Path| Ok(Some(guided.clone()));
    let out = dir.path().join("guided.tif");
    let options = Render {
        input: photo,
        output: out,
        max_edge: 64,
        ..Default::default()
    };
    let run = run(|console| {
        render(
            &options,
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: Some(&sidecar),
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
    assert!(
        run.err.contains("Guided Upright: draw two or more guides"),
        "{}",
        run.err
    );
}
/// Guides corrected as nearly as they allow when `render --xmp` applies the
/// XMP on the full decode say why, once: the export then has nothing left to
/// measure.
#[test]
fn render_says_why_its_xmp_corrected_guides_only_partly() {
    use model::transform::{UprightGuide, UprightMode};
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let metadata = photo::open(&photo, &photo::LensProfiles::none())
        .unwrap()
        .metadata;
    let mut guided = Recipe::for_metadata(&metadata);
    guided.upright.mode = UprightMode::Guided;
    let guide = |a, b| UprightGuide { a, b };
    // Two that solve, and one too short to use.
    guided.upright.guides = vec![
        guide([0.2, 0.1], [0.27, 0.9]),
        guide([0.8, 0.1], [0.73, 0.9]),
        guide([0.5, 0.5], [0.5, 0.505]),
    ];
    let sidecar = |_: &Path| Ok(Some(guided.clone()));
    // Auto Settings measure the photo, so the XMP is applied on its decode.
    let auto = dir.path().join("auto.xmp");
    std::fs::write(
        &auto,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:AutoTone="True"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Auto</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let out = dir.path().join("guided.tif");
    let options = Render {
        input: photo,
        output: out.clone(),
        xmp: Some(auto),
        max_edge: 64,
        ..Default::default()
    };
    let run = run(|console| {
        render(
            &options,
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: Some(&sidecar),
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
    let why = format!(
        "{}: Guided Upright: a guide is too short to use; drag it longer",
        out.display()
    );
    assert_eq!(run.err.matches(&why).count(), 1, "{}", run.err);
}

/// The command line reads the desktop's decode cache and adds no decode to
/// it: a render keeps nothing of the photo there.
#[test]
fn a_render_adds_no_decode_to_the_desktops_cache() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let cache = dir.path().join("cache");
    let context = |gpu: bool| -> Result<Context> {
        assert!(!gpu);
        Ok(with_desktops_cache(
            Context::builder(),
            cache.clone(),
            "test",
            None,
            Default::default(),
        )
        .build()?)
    };
    let options = Render {
        input: photo,
        output: dir.path().join("out.tif"),
        auto: true,
        ..Default::default()
    };
    let run = run(|console| {
        render(
            &options,
            &Desktop {
                context: &context,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
    let decoded = std::fs::read_dir(cache.join("decoded")).map_or(0, |d| d.count());
    assert_eq!(decoded, 0, "no decode kept");
}

/// A minimal 16×16 uncompressed Fujifilm DNG carrying an `Adobe\0MakN`
/// `FUJIFILM` maker note with FilmMode `0x1401 = 0x0600` ("Classic Chrome").
fn fujifilm_classic_chrome_dng() -> Vec<u8> {
    let le16 = |v: u16| v.to_le_bytes().to_vec();
    let le32 = |v: u32| v.to_le_bytes().to_vec();
    let srational = |n: i32, d: i32| [n.to_le_bytes(), d.to_le_bytes()].concat();
    let rational = |n: u32, d: u32| [n.to_le_bytes(), d.to_le_bytes()].concat();

    // FUJIFILM maker note: 8-byte signature + u32 offset (12) + 1-entry IFD (0x1401 = 0x0600, SHORT).
    let mut makn_body = b"FUJIFILM".to_vec();
    makn_body.extend(le32(12));
    makn_body.extend(le16(1));
    makn_body.extend(le16(0x1401));
    makn_body.extend(le16(3)); // SHORT
    makn_body.extend(le32(1));
    makn_body.extend(le16(0x0600)); // Classic Chrome
    makn_body.extend(le16(0));
    makn_body.extend(le32(0));

    // Adobe DNGPrivateData record: "Adobe\0" + "MakN" + big-endian length +
    // 6-byte Adobe MakN header ("II\0\0\0\0") + FUJIFILM maker note body.
    let mut private = b"Adobe\0MakN".to_vec();
    private.extend((makn_body.len() as u32 + 6).to_be_bytes());
    private.extend(b"II\0\0\0\0");
    private.extend(makn_body);

    let (width, height) = (16u32, 16u32);
    let strip = width * height * 2;
    let color_matrix: Vec<u8> = [
        10000, 0, 0, //
        0, 10000, 0, //
        0, 0, 10000,
    ]
    .into_iter()
    .flat_map(|n| srational(n, 10000))
    .collect();
    let as_shot_neutral: Vec<u8> = [rational(1, 1), rational(1, 1), rational(1, 1)].concat();

    let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
        (254, 4, 1, le32(0)),
        (256, 4, 1, le32(width)),
        (257, 4, 1, le32(height)),
        (258, 3, 1, le16(16)),
        (259, 3, 1, le16(1)),
        (262, 3, 1, le16(32803)),
        (271, 2, 9, b"FUJIFILM\0".to_vec()),
        (272, 2, 5, b"X-T5\0".to_vec()),
        (277, 3, 1, le16(1)),
        (278, 4, 1, le32(height)),
        (279, 4, 1, le32(strip)),
        (33421, 3, 2, [le16(2), le16(2)].concat()),
        (33422, 1, 4, vec![0, 1, 1, 2]),
        (50706, 1, 4, vec![1, 4, 0, 0]),
        (50721, 10, 9, color_matrix),
        (50728, 5, 3, as_shot_neutral),
        (50740, 1, private.len() as u32, private),
        (50778, 3, 1, le16(21)),
    ];
    entries.sort_by_key(|e| e.0);
    let ifd_at = 8u32;
    let ifd_len = 2 + 12 * (entries.len() as u32 + 1) + 4;
    let image_at = ifd_at + ifd_len;
    let mut values_at = image_at + strip;
    let mut f = b"II*\0".to_vec();
    f.extend(le32(ifd_at));
    f.extend(le16(entries.len() as u16 + 1));
    let mut values: Vec<u8> = Vec::new();
    let mut put = |f: &mut Vec<u8>, tag: u16, kind: u16, count: u32, v: &[u8]| {
        f.extend(le16(tag));
        f.extend(le16(kind));
        f.extend(le32(count));
        if v.len() <= 4 {
            f.extend(v.iter().copied().chain([0; 4]).take(4));
        } else {
            f.extend(le32(values_at));
            values.extend(v);
            values_at += v.len() as u32;
        }
    };
    for (tag, kind, count, v) in &entries {
        if *tag == 279 {
            put(&mut f, 273, 4, 1, &le32(image_at));
        }
        put(&mut f, *tag, *kind, *count, v);
    }
    f.extend(le32(0));
    // Mid-grey pixels so the decoded image is non-degenerate.
    for _ in 0..(width * height) {
        f.extend(le16(8192));
    }
    f.extend(values);
    f
}

/// `rawmakase render` maps desktop picture-style raw defaults through
/// [`library_raw_defaults`] and applies a matching `(camera, style)` rule.
#[test]
fn render_applies_a_picture_style_raw_default_rule() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("xt5.dng");
    std::fs::write(&photo, fujifilm_classic_chrome_dng()).unwrap();
    let preset = exposure_xmp(dir.path(), "Classic Chrome Boost.xmp", "+1.25");

    let mut desktop = raw_defaults::RawDefaults {
        master: raw_defaults::DefaultChoice::Adobe,
        camera_overrides: false,
        cameras: vec![],
        styles: vec![],
        lens_profile_corrections: false,
        remove_chromatic_aberration: false,
        apply_aspect_marker: false,
    };
    desktop.set_style(
        "Fujifilm X-T5",
        "Classic Chrome",
        raw_defaults::DefaultChoice::Preset {
            id: preset.to_string_lossy().into_owned(),
            name: "Classic Chrome Boost".into(),
        },
    );
    let mapped = library_raw_defaults(&desktop);
    assert_eq!(mapped.styles.len(), 1);
    assert_eq!(mapped.styles[0].style, "Classic Chrome");

    let (exposure, first_run) = exposure_rendered(&photo, &mapped, |_| {});
    assert!(first_run.err.is_empty(), "{}", first_run.err);
    assert!((exposure - 1.25).abs() < 1e-4, "got {exposure}");

    // Also check a DefaultChoice::Profile style rule plus optical defaults maps and resolves.
    let mut profile_desktop = raw_defaults::RawDefaults {
        lens_profile_corrections: true,
        remove_chromatic_aberration: true,
        apply_aspect_marker: true,
        ..Default::default()
    };
    profile_desktop.set_style(
        "Fujifilm X-T5",
        "Classic Chrome",
        raw_defaults::DefaultChoice::Profile {
            name: rawmakase_model::camera_profiles::open::STANDARD.into(),
            uuid: None,
        },
    );
    let profile_mapped = library_raw_defaults(&profile_desktop);
    assert!(profile_mapped.lens_profile_corrections);
    assert!(profile_mapped.remove_chromatic_aberration);
    assert!(profile_mapped.apply_aspect_marker);
    let recipe_path = dir.path().join("profile-recipe.json");
    let options = Render {
        input: photo,
        output: dir.path().join("profile-out.tif"),
        save_recipe: Some(recipe_path.clone()),
        max_edge: 64,
        ..Default::default()
    };
    let run = run(|console| {
        render(
            &options,
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &|| profile_mapped.clone(),
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(run.result.is_ok(), "{:?}: {}", run.result, run.err);
    assert!(run.err.is_empty(), "{}", run.err);
    let saved = presets::load_preset(&recipe_path).unwrap();
    assert_eq!(
        saved.recipe.profile.as_ref().map(|p| p.name.as_str()),
        Some(rawmakase_model::camera_profiles::open::STANDARD)
    );
    assert!(saved.recipe.lens_profile);
    assert!(saved.recipe.lens_ca);
}

/// Without catalog callbacks (as a catalog-free `rawmakase-cli` binary runs),
/// file-only rendering succeeds and `--catalog` fails cleanly before rendering.
#[test]
fn render_without_catalog_callbacks_renders_files_and_refuses_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "photo.dng");
    let headless = Desktop {
        context: &context_for,
        libraries: &Default::default(),
        raw_defaults: &RawDefaults::default,
        catalog_edit: None,
        legacy_sidecar: None,
        filter_resolver: None,
    };
    let ok_out = dir.path().join("ok.tif");
    let ok = run(|console| {
        render(
            &Render {
                input: photo.clone(),
                output: ok_out.clone(),
                max_edge: 64,
                ..Default::default()
            },
            &headless,
            Cancel::NEVER,
            console,
        )
    });
    assert!(ok.result.is_ok(), "{:?}: {}", ok.result, ok.err);
    assert!(ok_out.is_file());

    let denied = run(|console| {
        render(
            &Render {
                input: photo,
                output: dir.path().join("denied.tif"),
                catalog: Some(dir.path().join("photos.rawmakase")),
                max_edge: 64,
                ..Default::default()
            },
            &headless,
            Cancel::NEVER,
            console,
        )
    });
    let err = denied.result.unwrap_err().to_string();
    assert!(err.contains("--catalog"), "{err}");
}

/// An XMP sidecar named after the RAW beside it is applied under photo-settings
/// rules even without `photoshop:SidecarForExtension` (so `Adobe Standard`
/// falls back to `RAWmakase Standard`, and zero legacy keys are accepted),
/// while the same file passed from another name still uses strict preset rules.
#[test]
fn render_treats_beside_raw_xmp_without_sidecar_attr_as_photo_settings() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "DSC_0001.dng");
    let xmp_body = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
        <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                crs:Version="15.4" crs:ProcessVersion="15.4"
                crs:CameraProfile="Adobe Standard"
                crs:Exposure2012="+0.50"
                crs:ChromaticAberrationB="0"
                crs:ChromaticAberrationR="0"
                crs:Defringe="0"
                crs:LensProfileEnable="0"
                crs:LensProfileChromaticAberrationScale="100"
                crs:ToneMapStrength="0"
                crs:HasSettings="True"/>
        </rdf:RDF>
    </x:xmpmeta>"#;
    let sidecar = dir.path().join("DSC_0001.xmp");
    std::fs::write(&sidecar, xmp_body).unwrap();
    let out = dir.path().join("sidecar.tif");
    let ok = run(|console| {
        render(
            &Render {
                input: photo.clone(),
                output: out.clone(),
                xmp: Some(sidecar),
                max_edge: 64,
                ..Default::default()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(ok.result.is_ok(), "{:?}: {}", ok.result, ok.err);
    assert!(out.is_file());

    // The same XML passed as an unrelated preset still requires the exact DCP.
    let preset = dir.path().join("some-preset.xmp");
    std::fs::write(&preset, xmp_body).unwrap();
    let refused = run(|console| {
        render(
            &Render {
                input: photo,
                output: dir.path().join("preset.tif"),
                xmp: Some(preset),
                max_edge: 64,
                ..Default::default()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    let err = refused.result.unwrap_err().to_string();
    assert!(err.contains("Adobe Standard"), "{err}");
}

/// Lightroom Classic sidecars with Auto Tone digests, AutoWhiteVersion,
/// ToggleStyle provenance, leftover PV2003/2010 keys on PV2012+, or an in-range
/// ExtendedToneCurvePV2012 render through `render --xmp`, while an active
/// ExtendedToneCurvePV2012 with points beyond 255 is still refused (#1617).
#[test]
fn render_accepts_lightroom_sidecar_bookkeeping_and_refuses_active_extended_curve() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "DSC00001.dng");
    let desktop = Desktop {
        context: &context_for,
        libraries: &Default::default(),
        raw_defaults: &RawDefaults::default,
        catalog_edit: None,
        legacy_sidecar: None,
        filter_resolver: None,
    };

    // Reporter's minimal AutoWhiteVersion repro + full Lightroom bookkeeping & in-range extended curve.
    let sidecar_ok = dir.path().join("DSC00001.xmp");
    std::fs::write(
        &sidecar_ok,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
         <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
          <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
           crs:Version="16.3" crs:ProcessVersion="15.4"
           crs:CameraProfile="Adobe Standard"
           crs:WhiteBalance="Auto" crs:Temperature="5400" crs:Tint="+7"
           crs:Exposure2012="+0.30"
           crs:AutoToneDigest="0A3B3C334432A54B8079C60E590EB6BF"
           crs:AutoToneDigestNoSat="F461B0AE1912DE98569842030004DE7B"
           crs:AutoWhiteVersion="134348800"
           crs:ToggleStyleAmount="1"
           crs:ToggleStyleDigest="FF2A0BD923C99B2991011DB61C0B98B7"
           crs:Brightness="+50" crs:Contrast="+25" crs:Shadows="5"
           crs:ExtendedToneCurveName2012="Linear">
           <crs:ExtendedToneCurvePV2012>
            <rdf:Seq>
             <rdf:li>0, 0</rdf:li>
             <rdf:li>255, 255</rdf:li>
            </rdf:Seq>
           </crs:ExtendedToneCurvePV2012>
          </rdf:Description>
         </rdf:RDF>
        </x:xmpmeta>"#,
    )
    .unwrap();
    let out_ok = dir.path().join("ok.tif");
    let ok = run(|console| {
        render(
            &Render {
                input: photo.clone(),
                output: out_ok.clone(),
                xmp: Some(sidecar_ok.clone()),
                max_edge: 64,
                ..Default::default()
            },
            &desktop,
            Cancel::NEVER,
            console,
        )
    });
    assert!(ok.result.is_ok(), "{:?}: {}", ok.result, ok.err);
    assert!(out_ok.is_file());

    // An active ExtendedToneCurvePV2012 with points beyond 255 is still refused strictly.
    std::fs::write(
        &sidecar_ok,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
         <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
          <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
           crs:Version="16.3" crs:ProcessVersion="15.4" crs:Exposure2012="+0.30">
           <crs:ExtendedToneCurvePV2012>
            <rdf:Seq>
             <rdf:li>0, 0</rdf:li>
             <rdf:li>128, 180</rdf:li>
             <rdf:li>255, 255</rdf:li>
             <rdf:li>300, 320</rdf:li>
            </rdf:Seq>
           </crs:ExtendedToneCurvePV2012>
          </rdf:Description>
         </rdf:RDF>
        </x:xmpmeta>"#,
    )
    .unwrap();
    let refused = run(|console| {
        render(
            &Render {
                input: photo,
                output: dir.path().join("ext.tif"),
                xmp: Some(sidecar_ok),
                max_edge: 64,
                ..Default::default()
            },
            &desktop,
            Cancel::NEVER,
            console,
        )
    });
    let err = refused.result.unwrap_err().to_string();
    assert!(err.contains("ExtendedToneCurvePV2012"), "{err}");
}

/// A synthetic scan of a negative in `dir`: a 16-bit PNG whose film is thin
/// (bright) at the left and dense (dark) at the right, one grey sample a pixel,
/// or RGB with an orange mask's cast when `orange`.
fn negative_scan(dir: &Path, name: &str, orange: bool) -> PathBuf {
    let path = dir.join(name);
    let sample = |x: u32, y: u32, cast: f32| {
        let t = 0.8 * x as f32 / 95. + 0.2 * y as f32 / 63.;
        let v = 0.85 * 10f32.powf(-(0.2 + 1.2 * t));
        (65535. * (v * cast).powf(1. / 2.2)) as u16
    };
    if orange {
        image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(96, 64, |x, y| {
            image::Rgb([1., 0.7, 0.45].map(|cast| sample(x, y, cast)))
        })
        .save(&path)
    } else {
        image::ImageBuffer::<image::Luma<u16>, _>::from_fn(96, 64, |x, y| {
            image::Luma([sample(x, y, 1.)])
        })
        .save(&path)
    }
    .unwrap();
    path
}

/// What a `render` of a scan made: how it ended and what it printed, the
/// recipe it rendered with, and the mean of the output's left and right
/// quarters, 0 to 1.
struct Converted {
    run: Run,
    recipe: Option<Recipe>,
    /// Where that recipe was saved, as a preset `--recipe` takes.
    preset: PathBuf,
    sides: Option<[f32; 2]>,
}

/// `render` of `scan` to a small TIFF, saving the recipe it used.
fn converted(scan: &Path, change: impl FnOnce(&mut Render)) -> Converted {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = scan.parent().unwrap();
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let recipe = dir.join(format!("negative-{n}.json"));
    let mut options = Render {
        input: scan.to_path_buf(),
        output: dir.join(format!("positive-{n}.tif")),
        save_recipe: Some(recipe.clone()),
        ..Default::default()
    };
    change(&mut options);
    let run = run(|console| {
        render(
            &options,
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    let sides = run.result.is_ok().then(|| {
        let out = image::open(&options.output).unwrap().into_luma16();
        let mean = |from: u32, to: u32| {
            let sum: f64 = (from..to)
                .flat_map(|x| (0..out.height()).map(move |y| (x, y)))
                .map(|(x, y)| f64::from(out.get_pixel(x, y).0[0]))
                .sum();
            (sum / f64::from((to - from) * out.height()) / 65535.) as f32
        };
        let w = out.width();
        [mean(0, w / 4), mean(w - w / 4, w)]
    });
    Converted {
        recipe: presets::load_preset(&recipe).ok().map(|p| p.recipe),
        preset: recipe,
        run,
        sides,
    }
}

/// Without `--negative` and `--auto-levels` a scan renders as the file it is, no
/// conversion in its edit. `--negative` converts it, as the Negative panel's Film
/// choice does, with the levels not measured; `--auto-levels` then measures them as
/// the panel's Auto does, and the scan's dense film renders bright.
#[test]
fn negative_and_auto_levels_convert_a_scan() {
    use rawmakase_model::model::negative::FilmType;
    let dir = tempfile::tempdir().unwrap();
    let scan = negative_scan(dir.path(), "scan.png", false);
    let plain = converted(&scan, |_| {});
    assert!(plain.run.result.is_ok(), "{}", plain.run.err);
    assert_eq!(plain.recipe.unwrap().negative, None);
    let [thin, dense] = plain.sides.unwrap();
    assert!(thin > dense, "the scan as it is: {thin} {dense}");
    assert!(!plain.run.err.contains("Negative"), "{}", plain.run.err);

    let chosen = converted(&scan, |o| o.negative = Some(NegativeArg::Bw));
    assert!(chosen.run.result.is_ok(), "{}", chosen.run.err);
    let unmeasured = chosen.recipe.unwrap().negative.expect("a conversion");
    assert_eq!(unmeasured.film, FilmType::BlackWhite);
    assert!(
        chosen.run.err.contains("Negative: bw"),
        "{}",
        chosen.run.err
    );
    assert!(!chosen.run.err.contains("levels"), "{}", chosen.run.err);

    let levelled = converted(&scan, |o| {
        o.negative = Some(NegativeArg::Bw);
        o.auto_levels = true;
    });
    assert!(levelled.run.result.is_ok(), "{}", levelled.run.err);
    let measured = levelled.recipe.unwrap().negative.expect("a conversion");
    assert_eq!(measured.film, FilmType::BlackWhite);
    assert_ne!(
        (measured.dmin, measured.dmax),
        (unmeasured.dmin, unmeasured.dmax),
        "levels not measured"
    );
    assert_eq!(measured.base, unmeasured.base);
    let [thin, dense] = levelled.sides.unwrap();
    assert!(dense > thin + 0.2, "not a positive: {thin} {dense}");
    assert!(
        levelled.run.err.contains("Auto negative levels"),
        "{}",
        levelled.run.err
    );
}

/// `--negative auto` takes the film from the file: black & white for one of one
/// grey sample a pixel, colour for any other, a grey picture stored as RGB among
/// them: nothing is guessed from the picture. `color` and `bw` say it whatever
/// the file.
#[test]
fn negative_auto_takes_the_film_from_the_file() {
    use rawmakase_model::model::negative::FilmType;
    let dir = tempfile::tempdir().unwrap();
    let grey = negative_scan(dir.path(), "grey.png", false);
    let orange = negative_scan(dir.path(), "orange.png", true);
    let film = |scan: &Path, asked: NegativeArg| {
        let made = converted(scan, |o| o.negative = Some(asked));
        assert!(made.run.result.is_ok(), "{}", made.run.err);
        made.recipe.unwrap().negative.expect("a conversion").film
    };
    assert_eq!(film(&grey, NegativeArg::Auto), FilmType::BlackWhite);
    assert_eq!(film(&orange, NegativeArg::Auto), FilmType::Colour);
    assert_eq!(film(&grey, NegativeArg::Color), FilmType::Colour);
    assert_eq!(film(&orange, NegativeArg::Bw), FilmType::BlackWhite);
    let as_rgb = dir.path().join("grey-as-rgb.png");
    image::DynamicImage::from(image::open(&grey).unwrap().into_rgb16())
        .save(&as_rgb)
        .unwrap();
    assert_eq!(film(&as_rgb, NegativeArg::Auto), FilmType::Colour);
    // A camera's RAW is a colour file.
    let raw = chart(dir.path(), "chart.dng");
    assert_eq!(film(&raw, NegativeArg::Auto), FilmType::Colour);
}

/// A profile chosen with `--profile` is kept by the conversion, a look named as
/// the default one over the same base too; without `--profile` the default look
/// gives way to RAWmakase Standard, as in the panel.
#[test]
fn a_profile_given_is_kept_by_a_colour_conversion() {
    use rawmakase_model::camera_profiles::{self, open};
    let dir = tempfile::tempdir().unwrap();
    let raw = chart(dir.path(), "chart.dng");
    let cube = dir.path().join(format!("{}.cube", open::COLOR));
    std::fs::write(
        &cube,
        "LUT_3D_SIZE 2\n0 0 0\n.9 0 0\n0 .9 0\n.9 .9 0\n0 0 .8\n.9 0 .8\n0 .9 .8\n.9 .9 .8\n",
    )
    .unwrap();
    let made =
        camera_profiles::import_into_dir(&[cube], &dir.path().join("looks"), Default::default())
            .unwrap();
    let look = made[0].path.clone();
    // The import names it apart from the built-in look; a file can say the same.
    let text = std::fs::read_to_string(&look)
        .unwrap()
        .replace(&made[0].cube.as_ref().unwrap().name, open::COLOR);
    let based = text.replacen(
        "crs:PresetType=\"Look\"",
        &format!(
            "crs:PresetType=\"Look\" crs:CameraProfile=\"{}\"",
            open::STANDARD
        ),
        1,
    );
    assert_ne!(based, text);
    std::fs::write(&look, based).unwrap();

    let given = |negative: Option<NegativeArg>| {
        let made = converted(&raw, |o| {
            o.profile = Some(look.clone());
            o.negative = negative;
        });
        assert!(made.run.result.is_ok(), "{}", made.run.err);
        (made.recipe.unwrap(), made.preset)
    };
    let (plain, preset) = given(None);
    let profile = plain.profile.as_deref().unwrap();
    // The look the conversion would replace, were it the default.
    assert!(open::standard_of(profile).is_some(), "{}", profile.name);
    for asked in [NegativeArg::Color, NegativeArg::Auto] {
        let (kept, _) = given(Some(asked));
        assert!(kept.negative.is_some());
        assert_eq!(kept.profile, plain.profile);
        assert_eq!(
            (kept.temperature, kept.tint),
            (plain.temperature, plain.tint)
        );
    }

    // A profile that isn't `--profile`'s any more, as after an XMP set another,
    // is converted as any edit's is.
    let photo = context_for(false)
        .unwrap()
        .open(&raw, Cancel::NEVER)
        .unwrap();
    let chosen = photo.adobe_default().unwrap();
    let mut edit = chosen.clone();
    let named = photo.load_profile(&look).unwrap();
    photo.set_profile(&mut edit, &named).unwrap();
    let name = |chosen: &rawmakase_core::Recipe| {
        let made = photo.convert_negative(&edit, Film::Color);
        let made = keeping_profile(made, &edit, chosen).unwrap();
        let saved = model::saved_format::from_text(&made.to_json()).unwrap();
        saved.profile.unwrap().name.clone()
    };
    assert_eq!(name(&chosen), open::STANDARD);
    assert_eq!(name(&edit), open::COLOR);

    // The same look from the starting edit, which `--profile` didn't name.
    let default = converted(&raw, |o| {
        o.recipe = Some(preset.clone());
        o.negative = Some(NegativeArg::Color);
    });
    assert!(default.run.result.is_ok(), "{}", default.run.err);
    let profile = default.recipe.unwrap().profile.unwrap();
    assert_eq!(profile.name, open::STANDARD);
}

/// A conversion the edit starts with is kept: `--negative auto` leaves a
/// recipe's film, base and levels as they are, on a file it would have called
/// colour. `--auto-levels` alone measures that conversion's levels and keeps
/// its film, and `--negative color` changes its film alone.
#[test]
fn a_recipes_conversion_is_kept() {
    use rawmakase_model::model::negative::FilmType;
    let dir = tempfile::tempdir().unwrap();
    let orange = negative_scan(dir.path(), "orange.png", true);
    let first = converted(&orange, |o| {
        o.negative = Some(NegativeArg::Bw);
        o.auto_levels = true;
    });
    assert!(first.run.result.is_ok(), "{}", first.run.err);
    let saved = first.recipe.unwrap().negative.expect("a conversion");
    let preset = first.preset;

    let kept = converted(&orange, |o| {
        o.recipe = Some(preset.clone());
        o.negative = Some(NegativeArg::Auto);
    });
    assert!(kept.run.result.is_ok(), "{}", kept.run.err);
    assert_eq!(kept.recipe.unwrap().negative, Some(saved.clone()));
    assert!(kept.run.err.contains("Negative: bw"), "{}", kept.run.err);

    let other = negative_scan(dir.path(), "other.png", false);
    let levelled = converted(&other, |o| {
        o.recipe = Some(preset.clone());
        o.auto_levels = true;
    });
    assert!(levelled.run.result.is_ok(), "{}", levelled.run.err);
    let again = levelled.recipe.unwrap().negative.expect("a conversion");
    assert_eq!(again.film, FilmType::BlackWhite);
    assert_ne!((again.dmin, again.dmax), (saved.dmin, saved.dmax));

    let recoloured = converted(&orange, |o| {
        o.recipe = Some(preset.clone());
        o.negative = Some(NegativeArg::Color);
    });
    assert!(recoloured.run.result.is_ok(), "{}", recoloured.run.err);
    let changed = recoloured.recipe.unwrap().negative.expect("a conversion");
    assert_eq!(changed.film, FilmType::Colour);
    assert_eq!((changed.dmin, changed.dmax), (saved.dmin, saved.dmax));
}

/// `--auto-levels` on an edit without a conversion is refused before anything is
/// written, and so is a frame Auto can't level; `--auto`, the Basic panel's, is
/// another thing and runs after it, on the positive.
#[test]
fn auto_levels_needs_a_conversion_and_runs_before_auto() {
    let dir = tempfile::tempdir().unwrap();
    let scan = negative_scan(dir.path(), "scan.png", false);
    let refused = converted(&scan, |o| o.auto_levels = true);
    let why = format!("{:#}", refused.run.result.unwrap_err());
    assert!(why.contains("--negative"), "{why}");
    assert!(refused.sides.is_none() && refused.recipe.is_none());

    let flat = dir.path().join("flat.png");
    image::ImageBuffer::<image::Rgb<u16>, _>::from_pixel(96, 64, image::Rgb([30000; 3]))
        .save(&flat)
        .unwrap();
    let unlevelled = converted(&flat, |o| {
        o.negative = Some(NegativeArg::Bw);
        o.auto_levels = true;
    });
    assert!(unlevelled.run.result.is_err());
    assert!(unlevelled.recipe.is_none());

    let both = converted(&scan, |o| {
        o.negative = Some(NegativeArg::Auto);
        o.auto_levels = true;
        o.auto_wb = true;
        o.auto = true;
    });
    assert!(both.run.result.is_ok(), "{}", both.run.err);
    let at = |what: &str| {
        both.run
            .err
            .find(what)
            .unwrap_or_else(|| panic!("{what}: {}", both.run.err))
    };
    assert!(at("Negative: bw") < at("Auto negative levels"));
    assert!(at("Auto negative levels") < at("Auto white balance"));
    assert!(at("Auto white balance") < at("Auto ("));
    let levelled = converted(&scan, |o| {
        o.negative = Some(NegativeArg::Auto);
        o.auto_levels = true;
    });
    assert_eq!(
        both.recipe.unwrap().negative,
        levelled.recipe.unwrap().negative,
        "Auto tone changed the conversion"
    );
}

/// `--sidecar` reads an XMP kept in another folder under photo-settings rules
/// even without `photoshop:SidecarForExtension`: preserving resolved
/// `WhiteBalance="Auto"` and `"As Shot"` Temperature/Tint, substituting missing
/// `Adobe Standard`, and ignoring nested `<crs:Preset>` provenance.
#[test]
fn render_sidecar_reads_photo_settings_from_another_folder() {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    let settings = dir.path().join("settings");
    std::fs::create_dir_all(&photos).unwrap();
    std::fs::create_dir_all(&settings).unwrap();
    let photo = chart(&photos, "DSC_0001.dng");

    for (wb, temp, tint) in [("Auto", 6350.0_f32, 10.0_f32), ("As Shot", 5800.0, 7.0)] {
        let xmp_body = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                        crs:Version="15.4" crs:ProcessVersion="15.4"
                        crs:CameraProfile="Adobe Standard"
                        crs:WhiteBalance="{wb}" crs:Temperature="{temp}" crs:Tint="{tint:+}"
                        crs:Exposure2012="+0.50" crs:HasSettings="True">
                        <crs:Preset><rdf:Description crs:Name="Provenance"/></crs:Preset>
                    </rdf:Description>
                </rdf:RDF>
            </x:xmpmeta>"#
        );
        let beside = photos.join("DSC_0001.xmp");
        let other = settings.join("renamed.xmp");
        std::fs::write(&beside, &xmp_body).unwrap();
        std::fs::write(&other, &xmp_body).unwrap();

        let beside_out = dir.path().join(format!("beside-{wb}.tif"));
        let sidecar_out = dir.path().join(format!("sidecar-{wb}.tif"));
        let beside_recipe = dir.path().join(format!("beside-{wb}.json"));
        let sidecar_recipe = dir.path().join(format!("sidecar-{wb}.json"));

        for (out, rec, use_sidecar) in [
            (&beside_out, &beside_recipe, false),
            (&sidecar_out, &sidecar_recipe, true),
        ] {
            let res = run(|console| {
                render(
                    &Render {
                        input: photo.clone(),
                        output: out.clone(),
                        sidecar: use_sidecar.then(|| other.clone()),
                        xmp: (!use_sidecar).then(|| beside.clone()),
                        save_recipe: Some(rec.clone()),
                        max_edge: 64,
                        ..Default::default()
                    },
                    &Desktop {
                        context: &context_for,
                        libraries: &Default::default(),
                        raw_defaults: &RawDefaults::default,
                        catalog_edit: None,
                        legacy_sidecar: None,
                        filter_resolver: None,
                    },
                    Cancel::NEVER,
                    console,
                )
            });
            assert!(
                res.result.is_ok(),
                "{wb} use_sidecar={use_sidecar}: {:?}: {}",
                res.result,
                res.err
            );
        }

        let r_beside = presets::load_preset(&beside_recipe).unwrap().recipe;
        let r_sidecar = presets::load_preset(&sidecar_recipe).unwrap().recipe;
        assert_eq!(r_sidecar.temperature, temp, "{wb}");
        assert_eq!(r_sidecar.tint, tint, "{wb}");
        assert_eq!(r_sidecar.temperature, r_beside.temperature, "{wb}");
        assert_eq!(r_sidecar.tint, r_beside.tint, "{wb}");
        assert_eq!(
            std::fs::read(&beside_out).unwrap(),
            std::fs::read(&sidecar_out).unwrap(),
            "{wb}: --sidecar in another folder must match beside-photo --xmp"
        );
    }
}

/// `--sidecar` starts from Adobe Default (never calling `raw_defaults` or
/// reading a legacy sidecar), lets `--xmp` and `--exposure` layer on top, and
/// rejects `--recipe` and `--catalog`.
#[test]
fn render_sidecar_uses_adobe_default_base_and_layers_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    let settings = dir.path().join("settings");
    std::fs::create_dir_all(&photos).unwrap();
    std::fs::create_dir_all(&settings).unwrap();
    let photo = chart(&photos, "DSC_0002.dng");

    // Sparse sidecar omitting Exposure2012 (must stay 0.0 from Adobe Default).
    let sidecar = settings.join("DSC_0002.xmp");
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:Version="15.4" crs:ProcessVersion="15.4"
                    crs:WhiteBalance="Auto" crs:Temperature="6100" crs:Tint="+5"
                    crs:Contrast2012="+20" crs:HasSettings="True"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )
    .unwrap();
    let overlay = exposure_xmp(&settings, "Overlay.xmp", "+0.60");
    let metadata = photo::open(&photo, &photo::LensProfiles::none())
        .unwrap()
        .metadata;
    let legacy = Recipe {
        exposure: 1.25,
        ..Recipe::for_metadata(&metadata)
    };
    let with_legacy = |_: &Path| Ok(Some(legacy.clone()));
    let panic_defaults = || -> RawDefaults {
        panic!("desktop.raw_defaults must not be consulted when --sidecar is set");
    };

    // 1. `--sidecar` alone: starts from Adobe Default (exposure = 0.0, not legacy 1.25).
    let rec_base = dir.path().join("base.json");
    let res = run(|console| {
        render(
            &Render {
                input: photo.clone(),
                output: dir.path().join("base.tif"),
                sidecar: Some(sidecar.clone()),
                save_recipe: Some(rec_base.clone()),
                max_edge: 64,
                ..Default::default()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &panic_defaults,
                catalog_edit: None,
                legacy_sidecar: Some(&with_legacy),
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(res.result.is_ok(), "{:?}: {}", res.result, res.err);
    let saved = presets::load_preset(&rec_base).unwrap().recipe;
    assert_eq!(saved.exposure, 0.0);
    assert!((saved.contrast - 0.20).abs() < 1e-6);
    assert_eq!(saved.temperature, 6100.0);

    // 2. `--sidecar` + `--xmp` layers the preset on top while preserving sidecar settings.
    let rec_layered = dir.path().join("layered.json");
    let res = run(|console| {
        render(
            &Render {
                input: photo.clone(),
                output: dir.path().join("layered.tif"),
                sidecar: Some(sidecar.clone()),
                xmp: Some(overlay.clone()),
                save_recipe: Some(rec_layered.clone()),
                max_edge: 64,
                ..Default::default()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &panic_defaults,
                catalog_edit: None,
                legacy_sidecar: Some(&with_legacy),
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(res.result.is_ok(), "{:?}: {}", res.result, res.err);
    let layered = presets::load_preset(&rec_layered).unwrap().recipe;
    assert_eq!(layered.exposure, 0.6);
    assert!((layered.contrast - 0.20).abs() < 1e-6);
    assert_eq!(layered.temperature, 6100.0);

    // 3. `--sidecar` + `--exposure` overrides the sidecar's exposure.
    let rec_exp = dir.path().join("exp.json");
    let res = run(|console| {
        render(
            &Render {
                input: photo.clone(),
                output: dir.path().join("exp.tif"),
                sidecar: Some(sidecar.clone()),
                exposure: Some(-0.4),
                save_recipe: Some(rec_exp.clone()),
                max_edge: 64,
                ..Default::default()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &panic_defaults,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(res.result.is_ok(), "{:?}: {}", res.result, res.err);
    assert_eq!(
        presets::load_preset(&rec_exp).unwrap().recipe.exposure,
        -0.4
    );

    // 4. Programmatic conflict guards against `--recipe` and `--catalog`.
    for (recipe, catalog) in [
        (Some(rec_base), None),
        (None, Some(dir.path().join("photos.rawmakase"))),
    ] {
        let res = run(|console| {
            render(
                &Render {
                    input: photo.clone(),
                    output: dir.path().join("conflict.tif"),
                    sidecar: Some(sidecar.clone()),
                    recipe,
                    catalog,
                    max_edge: 64,
                    ..Default::default()
                },
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &panic_defaults,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(res.result.is_err());
        assert!(
            res.result
                .unwrap_err()
                .to_string()
                .contains("--sidecar cannot be combined"),
        );
    }
}

/// `render-batch` accepts `"sidecar"` in another folder (matching beside-RAW
/// `--xmp`), allows layering `"xmp"` on top of `"sidecar"`, and rejects jobs
/// that specify neither.
#[test]
fn render_batch_supports_sidecar_and_layered_xmp() {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    let settings = dir.path().join("settings");
    std::fs::create_dir_all(&photos).unwrap();
    std::fs::create_dir_all(&settings).unwrap();
    let photo = chart(&photos, "DSC_0003.dng");

    let xmp_body = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
        <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                crs:Version="15.4" crs:ProcessVersion="15.4"
                crs:CameraProfile="Adobe Standard"
                crs:WhiteBalance="Auto" crs:Temperature="6350" crs:Tint="+10"
                crs:Exposure2012="+0.25" crs:HasSettings="True">
                <crs:Preset><rdf:Description crs:Name="Provenance"/></crs:Preset>
            </rdf:Description>
        </rdf:RDF>
    </x:xmpmeta>"#;
    let beside = photos.join("DSC_0003.xmp");
    let other = settings.join("other.xmp");
    std::fs::write(&beside, xmp_body).unwrap();
    std::fs::write(&other, xmp_body).unwrap();
    let overlay = exposure_xmp(&settings, "Brighter.xmp", "+1.00");

    let out_beside = dir.path().join("beside.tif");
    let out_sidecar = dir.path().join("sidecar.tif");
    let out_layered = dir.path().join("layered.tif");
    let jobs = dir.path().join("jobs.json");
    std::fs::write(
        &jobs,
        serde_json::to_string(&serde_json::json!([
            { "xmp": beside, "output": out_beside, "max_edge": 64 },
            { "sidecar": other, "output": out_sidecar, "max_edge": 64 },
            { "sidecar": other, "xmp": overlay, "output": out_layered, "max_edge": 64 },
        ]))
        .unwrap(),
    )
    .unwrap();

    let res = run(|console| {
        render_batch(
            &RenderBatch {
                input: photo.clone(),
                jobs: jobs.clone(),
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: false,
                sdr_rendition: SdrRenditionArg::HdrOff,
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(res.result.is_ok(), "{:?}: {}", res.result, res.err);
    assert!(res.err.is_empty(), "unexpected job error: {}", res.err);
    assert_eq!(
        std::fs::read(&out_beside).unwrap(),
        std::fs::read(&out_sidecar).unwrap(),
        "render-batch sidecar in another folder must match beside-RAW xmp"
    );
    assert_ne!(
        std::fs::read(&out_sidecar).unwrap(),
        std::fs::read(&out_layered).unwrap(),
        "layered xmp preset must alter the sidecar render"
    );

    // A manifest job with neither `xmp` nor `sidecar` is refused.
    let bad_jobs = dir.path().join("bad.json");
    std::fs::write(
        &bad_jobs,
        serde_json::to_string(&serde_json::json!([
            { "output": dir.path().join("nope.tif"), "max_edge": 64 }
        ]))
        .unwrap(),
    )
    .unwrap();
    let bad = run(|console| {
        render_batch(
            &RenderBatch {
                input: photo,
                jobs: bad_jobs,
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: false,
                sdr_rendition: SdrRenditionArg::HdrOff,
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(bad.result.is_err());
    assert!(
        bad.result
            .unwrap_err()
            .to_string()
            .contains("must specify `xmp` or `sidecar`")
    );
}

#[test]
fn render_sidecar_keeps_hdr_off_on_hdr_rendered_photo() {
    let dir = tempfile::tempdir().unwrap();
    let raw = chart(dir.path(), "chart.dng");
    let metadata = photo::open(&raw, &photo::LensProfiles::none())
        .unwrap()
        .metadata;
    let mut hdr = Recipe::for_metadata(&metadata);
    hdr.hdr.enabled = true;
    let hdr_recipe = dir.path().join("hdr.json");
    presets::save_preset(&hdr_recipe, &hdr, &metadata).unwrap();
    let hdr_photo = dir.path().join("hdr-photo.tif");
    let make_hdr = run(|console| {
        render(
            &Render {
                input: raw,
                output: hdr_photo.clone(),
                recipe: Some(hdr_recipe),
                fast: true,
                hdr_export: Some(HdrTransferArg::Pq),
                ..Default::default()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(make_hdr.result.is_ok(), "{:?}", make_hdr.result);

    // An SDR Lightroom sidecar in another folder that omits `crs:HDREditMode`
    // and retains a dormant `crs:SDRBrightness` value must keep HDR off and
    // ignore the dormant SDR rendition slider.
    let sidecar_dir = dir.path().join("sidecars");
    std::fs::create_dir_all(&sidecar_dir).unwrap();
    let sdr_with_dormant = sidecar_dir.join("dormant.xmp");
    let sdr_clean = sidecar_dir.join("clean.xmp");
    std::fs::write(
        &sdr_with_dormant,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="15.4" crs:ProcessVersion="15.4"
    crs:HasSettings="True" crs:Exposure2012="+0.25"
    crs:SDRBrightness="+50"/>
 </rdf:RDF>
</x:xmpmeta>"#,
    )
    .unwrap();
    std::fs::write(
        &sdr_clean,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="15.4" crs:ProcessVersion="15.4"
    crs:HasSettings="True" crs:Exposure2012="+0.25"/>
 </rdf:RDF>
</x:xmpmeta>"#,
    )
    .unwrap();

    let out_dormant = dir.path().join("out-dormant.tif");
    let out_clean = dir.path().join("out-clean.tif");
    let saved_recipe = dir.path().join("saved.json");
    let run_sidecar =
        |sidecar: PathBuf, output: PathBuf, save_recipe: Option<PathBuf>, hdr_export| {
            run(|console| {
                render(
                    &Render {
                        input: hdr_photo.clone(),
                        output,
                        sidecar: Some(sidecar),
                        save_recipe,
                        hdr_export,
                        max_edge: 64,
                        ..Default::default()
                    },
                    &Desktop {
                        context: &context_for,
                        libraries: &Default::default(),
                        raw_defaults: &RawDefaults::default,
                        catalog_edit: None,
                        legacy_sidecar: None,
                        filter_resolver: None,
                    },
                    Cancel::NEVER,
                    console,
                )
            })
        };

    let r1 = run_sidecar(
        sdr_with_dormant.clone(),
        out_dormant.clone(),
        Some(saved_recipe.clone()),
        None,
    );
    assert!(r1.result.is_ok(), "{:?}: {}", r1.result, r1.err);
    let r2 = run_sidecar(sdr_clean.clone(), out_clean.clone(), None, None);
    assert!(r2.result.is_ok(), "{:?}: {}", r2.result, r2.err);
    assert_eq!(
        std::fs::read(&out_dormant).unwrap(),
        std::fs::read(&out_clean).unwrap(),
        "dormant crs:SDRBrightness must not alter pixels when sidecar omits HDREditMode"
    );

    let saved = rawmakase_core::Recipe::load_from(&saved_recipe).unwrap();
    assert!(!saved.hdr(), "saved recipe must keep HDR off");

    // Attempting an HDR export with an SDR sidecar must be refused.
    let r_hdr = run_sidecar(
        sdr_with_dormant.clone(),
        dir.path().join("refused-hdr.tif"),
        None,
        Some(HdrTransferArg::Pq),
    );
    assert!(r_hdr.result.is_err());
    assert!(
        r_hdr.result.unwrap_err().to_string().contains("HDR off"),
        "expected HDR-off refusal"
    );

    // `render-batch` with `sidecar` must also start from `adobe_default` (HDR off).
    let batch_dormant = dir.path().join("batch-dormant.tif");
    let batch_clean = dir.path().join("batch-clean.tif");
    let jobs = dir.path().join("jobs.json");
    std::fs::write(
        &jobs,
        serde_json::to_string(&serde_json::json!([
            { "sidecar": sdr_with_dormant, "output": batch_dormant, "max_edge": 64 },
            { "sidecar": sdr_clean, "output": batch_clean, "max_edge": 64 },
        ]))
        .unwrap(),
    )
    .unwrap();
    let batch = run(|console| {
        render_batch(
            &RenderBatch {
                input: hdr_photo,
                jobs,
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: false,
                sdr_rendition: SdrRenditionArg::HdrOff,
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(batch.result.is_ok(), "{:?}: {}", batch.result, batch.err);
    assert_eq!(
        std::fs::read(&batch_dormant).unwrap(),
        std::fs::read(&batch_clean).unwrap(),
        "render-batch sidecar must keep HDR off and ignore dormant SDRBrightness"
    );
}

#[test]
fn render_sidecar_keeps_layered_xmp_beside_photo_as_preset() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let sidecar_dir = dir.path().join("sidecars");
    std::fs::create_dir_all(&sidecar_dir).unwrap();

    // Base photo sidecar sets a warm white balance.
    let sidecar = sidecar_dir.join("chart.xmp");
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="15.4" crs:ProcessVersion="15.4"
    crs:HasSettings="True" crs:WhiteBalance="Custom"
    crs:Temperature="6500" crs:Tint="+10"/>
 </rdf:RDF>
</x:xmpmeta>"#,
    )
    .unwrap();

    // A develop preset that happens to sit beside `chart.dng` with matching
    // filename (`chart.xmp`), setting `WhiteBalance="As Shot"` while also
    // carrying a dummy `Temperature="9000"`. Under preset rules, `As Shot`
    // resets to the camera's As Shot WB (ignoring `9000`); under photo-settings
    // rules it would apply `9000`.
    let preset_beside = dir.path().join("chart.xmp");
    let preset_elsewhere = dir.path().join("presets-reset.xmp");
    let preset_xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:PresetType="Normal" crs:Version="15.4"
    crs:WhiteBalance="As Shot" crs:Temperature="9000" crs:Tint="+40"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    std::fs::write(&preset_beside, preset_xml).unwrap();
    std::fs::write(&preset_elsewhere, preset_xml).unwrap();

    let out_beside = dir.path().join("out-beside.tif");
    let out_elsewhere = dir.path().join("out-elsewhere.tif");
    for (xmp, out) in [
        (&preset_beside, &out_beside),
        (&preset_elsewhere, &out_elsewhere),
    ] {
        let res = run(|console| {
            render(
                &Render {
                    input: photo.clone(),
                    output: out.clone(),
                    sidecar: Some(sidecar.clone()),
                    xmp: Some(xmp.clone()),
                    fast: true,
                    max_edge: 64,
                    ..Default::default()
                },
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(res.result.is_ok(), "{:?}: {}", res.result, res.err);
    }
    assert_eq!(
        std::fs::read(&out_beside).unwrap(),
        std::fs::read(&out_elsewhere).unwrap(),
        "when --sidecar is passed, --xmp beside the photo must still parse as a preset"
    );

    // Same check for `render-batch`.
    let batch_beside = dir.path().join("batch-beside.tif");
    let batch_elsewhere = dir.path().join("batch-elsewhere.tif");
    let jobs = dir.path().join("jobs.json");
    std::fs::write(
        &jobs,
        serde_json::to_string(&serde_json::json!([
            { "sidecar": sidecar, "xmp": preset_beside, "output": batch_beside, "max_edge": 64 },
            { "sidecar": sidecar, "xmp": preset_elsewhere, "output": batch_elsewhere, "max_edge": 64 },
        ]))
        .unwrap(),
    )
    .unwrap();
    let batch = run(|console| {
        render_batch(
            &RenderBatch {
                input: photo,
                jobs,
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: false,
                sdr_rendition: SdrRenditionArg::HdrOff,
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(batch.result.is_ok(), "{:?}: {}", batch.result, batch.err);
    assert_eq!(
        std::fs::read(&batch_beside).unwrap(),
        std::fs::read(&batch_elsewhere).unwrap(),
        "when render-batch job has sidecar, xmp beside photo must parse as a preset"
    );
}

#[test]
fn render_batch_preview_edge_uses_full_image_for_ai_denoise_jobs() {
    use rawmakase_core::CacheLimits;
    use rawmakase_decode::ai::cache::{AiCache, AiEntry};
    use rawmakase_inference::Provider;

    let dir = tempfile::tempdir().unwrap();
    let photo_path = chart(dir.path(), "chart.dng");
    let local = dir.path().join("local");
    let cache_dir = dir.path().join("cache");
    let build = "render-batch-ai-test";

    // Place a stand-in AI Denoise model pack with a valid receipt so the
    // service sees the pack as installed without downloading weights.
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

    // Seed the AI Denoise disk cache with a valid entry matching the full RAW
    // mosaic layout so AI Denoise resolves from cache without loading ONNX.
    let raw = rawmakase_decode::photo::open(&photo_path, &Default::default()).unwrap();
    let packed = raw.packed_bayer(Cancel::NEVER).unwrap();
    let identity = storage::Identity::read(&photo_path).unwrap();
    let ai_cache = AiCache::under(&cache_dir, CacheLimits::default().ai_denoise, build);
    let entry = AiEntry {
        layout: packed.layout,
        gain: 1.,
        rgb: vec![0.25; 3 * packed.layout.output_pixels()],
        clipped: packed.clipped,
    };
    for provider in [
        Provider::Cpu,
        Provider::Cuda,
        Provider::CoreML,
        Provider::NeuralEngine,
    ] {
        ai_cache
            .store(
                &rawmakase_denoise::key(&ai_cache, &identity, provider),
                &entry,
            )
            .unwrap();
    }

    // Camera Raw Enhance (Denoise 50) photo sidecar.
    const TABLE: &str = "n5000pY/cquVcVffup(T[k}as/H+T2Yttj4-p(NGE{9TVjT]|osF/bt%r%UblZt.U[G3wO:M|ePG#z7'`-7|/`1y`goF:3ufXr8G$ROCv|ed]3z2@V@b`/Moy`c#m3O)kVyC[IqrR'ir=AdrQSzz.LrD%L6ag4+^t79$R*a{37VKHvDy%-(t6I:Or@=@hV*TGSApKx!2U(%jJfygtB{{m89ZVNNr(Uuxv:GeD*:SD|bLsTYMlJKVluiW2tRyNX^^ij=SzPFks8D`jc^HG-pa{K`S{E+`Sl7umBWxkvl-W%X}ozm1)V]bRIq.O$T.CC{}peAZWo'wIY+K0FW(*{$|vhfB(:(RtHMv}@`Ogj36gKA0c5vA/G+0";
    let denoise_sidecar = dir.path().join("denoise.xmp");
    std::fs::write(
        &denoise_sidecar,
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   photoshop:SidecarForExtension="DNG"
   crs:Version="18.7"
   crs:ProcessVersion="15.4"
   crs:LuminanceSmoothing="0"
   crs:ColorNoiseReduction="0"
   crs:CompatibleVersion="285212672"
   crs:AllowFilters="1"
   crs:Table_BACB028467919733C28B990B0C544192="{TABLE}">
   <crs:FilterList rdf:parseType="Resource">
    <crs:Filters>
     <rdf:Seq>
      <rdf:li>
       <rdf:Description
        crs:Name="Enhance"
        crs:Title="$$$/CRaw/Filter/Title/Denoise=Denoise"
        crs:FilterID="1"
        crs:CompressedSettings="BACB028467919733C28B990B0C544192"/>
      </rdf:li>
     </rdf:Seq>
    </crs:Filters>
   </crs:FilterList>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#
        ),
    )
    .unwrap();
    let plain_xmp = exposure_xmp(dir.path(), "plain.xmp", "+0.25");

    let ctx_factory = |_gpu: bool| -> Result<Context> {
        Ok(Context::builder()
            .gpu(rawmakase_core::Gpu::Off)
            .local_data_dir(&local)
            .cache(&cache_dir, CacheLimits::default(), build)
            .onnx_runtimes([dir.path().join("libonnxruntime.so")])
            .build()?)
    };

    let render_pair = |label: &str, preview_edge: u32| {
        let folder = dir.path().join(label);
        std::fs::create_dir_all(&folder).unwrap();
        let out_ai = folder.join("ai.png");
        let out_plain = folder.join("plain.png");
        let jobs = folder.join("jobs.json");
        std::fs::write(
            &jobs,
            serde_json::json!([
                { "sidecar": denoise_sidecar, "output": out_ai, "max_edge": 64 },
                { "xmp": plain_xmp, "output": out_plain, "max_edge": 64 },
            ])
            .to_string(),
        )
        .unwrap();
        let res = run(|console| {
            render_batch(
                &RenderBatch {
                    input: photo_path.clone(),
                    jobs,
                    color_space: OutputSpace::Srgb,
                    quality: None,
                    gpu: false,
                    preview_edge,
                    strict: false,
                    sdr_rendition: SdrRenditionArg::HdrOff,
                },
                &Desktop {
                    context: &ctx_factory,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        });
        assert!(res.result.is_ok(), "{:?}: {}", res.result, res.err);
        assert!(res.err.is_empty(), "unexpected job error: {}", res.err);
        assert!(out_ai.is_file());
        assert!(out_plain.is_file());
        (std::fs::read(&out_ai).unwrap(), out_plain)
    };

    let (ai_full, _) = render_pair("full", 0);
    let (ai_with_preview, _) = render_pair("preview", 256);
    assert_eq!(
        ai_full, ai_with_preview,
        "AI Denoise jobs under --preview-edge must render identically to full-res"
    );
}

/// `--sidecar` skips unsupported spots (`heal_patchmatch`) and AI masks with
/// warnings while rendering the rest of the edit identically to the same
/// sidecar without them (matching `--catalog` import), whereas `--strict`
/// refuses them.
#[test]
fn render_sidecar_skips_unsupported_spots_and_masks_with_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let settings = dir.path().join("settings");
    std::fs::create_dir_all(&settings).unwrap();

    let clean_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="18.7" crs:ProcessVersion="15.4"
    crs:Exposure2012="+0.40" crs:HasSettings="True">
   <crs:RetouchAreas><rdf:Seq>
    <rdf:li><rdf:Description crs:SpotType="heal" crs:SourceX="0.2" crs:OffsetY="0.2" crs:Opacity="1" crs:Feather="0">
     <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.5" crs:Y="0.5" crs:SizeX="0.03" crs:SizeY="0.03"/></rdf:Seq></crs:Masks>
    </rdf:Description></rdf:li>
   </rdf:Seq></crs:RetouchAreas>
   <crs:MaskGroupBasedCorrections><rdf:Seq>
    <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Grad" crs:CorrectionAmount="1" crs:LocalExposure2012="-0.25">
     <crs:CorrectionMasks><rdf:Seq><rdf:li crs:What="Mask/Gradient" crs:MaskBlendMode="0" crs:ZeroX="0.5" crs:ZeroY="0.8" crs:FullX="0.5" crs:FullY="0.2"/></rdf:Seq></crs:CorrectionMasks>
    </rdf:Description></rdf:li>
   </rdf:Seq></crs:MaskGroupBasedCorrections>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    let with_ai_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="18.7" crs:ProcessVersion="15.4"
    crs:Exposure2012="+0.40" crs:HasSettings="True">
   <crs:RetouchAreas><rdf:Seq>
    <rdf:li><rdf:Description crs:SpotType="heal_patchmatch" crs:SourceState="sourceAutoComputed" crs:Opacity="1" crs:Feather="0">
     <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.3" crs:Y="0.3" crs:SizeX="0.04" crs:SizeY="0.04"/></rdf:Seq></crs:Masks>
    </rdf:Description></rdf:li>
    <rdf:li><rdf:Description crs:SpotType="heal" crs:SourceX="0.2" crs:OffsetY="0.2" crs:Opacity="1" crs:Feather="0">
     <crs:Masks><rdf:Seq><rdf:li crs:What="Mask/Ellipse" crs:X="0.5" crs:Y="0.5" crs:SizeX="0.03" crs:SizeY="0.03"/></rdf:Seq></crs:Masks>
    </rdf:Description></rdf:li>
   </rdf:Seq></crs:RetouchAreas>
   <crs:MaskGroupBasedCorrections><rdf:Seq>
    <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Grad" crs:CorrectionAmount="1" crs:LocalExposure2012="-0.25">
     <crs:CorrectionMasks><rdf:Seq><rdf:li crs:What="Mask/Gradient" crs:MaskBlendMode="0" crs:ZeroX="0.5" crs:ZeroY="0.8" crs:FullX="0.5" crs:FullY="0.2"/></rdf:Seq></crs:CorrectionMasks>
    </rdf:Description></rdf:li>
    <rdf:li><rdf:Description crs:What="Correction" crs:CorrectionName="Subject" crs:LocalExposure2012="0.5">
     <crs:CorrectionMasks><rdf:Seq><rdf:li crs:What="Mask/Image" crs:MaskSubType="1"/></rdf:Seq></crs:CorrectionMasks>
    </rdf:Description></rdf:li>
   </rdf:Seq></crs:MaskGroupBasedCorrections>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    let clean_path = settings.join("clean.xmp");
    let ai_path = settings.join("ai.xmp");
    std::fs::write(&clean_path, clean_xmp).unwrap();
    std::fs::write(&ai_path, with_ai_xmp).unwrap();

    let out_clean = dir.path().join("clean.tif");
    let out_ai = dir.path().join("ai.tif");
    let out_strict = dir.path().join("strict.tif");
    let run_sidecar = |sidecar: &Path, output: &Path, strict: bool| {
        run(|console| {
            render(
                &Render {
                    input: photo.clone(),
                    output: output.to_path_buf(),
                    sidecar: Some(sidecar.to_path_buf()),
                    strict,
                    max_edge: 64,
                    ..Default::default()
                },
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        })
    };

    let clean = run_sidecar(&clean_path, &out_clean, false);
    assert!(clean.result.is_ok(), "{:?}: {}", clean.result, clean.err);
    assert!(clean.err.is_empty(), "unexpected warnings: {}", clean.err);

    let ai = run_sidecar(&ai_path, &out_ai, false);
    assert!(ai.result.is_ok(), "{:?}: {}", ai.result, ai.err);
    assert!(
        ai.err
            .contains("Spot 1: heal_patchmatch spots need AI (not supported)"),
        "expected heal_patchmatch warning, got: {}",
        ai.err
    );
    assert!(
        ai.err
            .contains("Subject: Select Subject masks need AI (not supported)"),
        "expected Select Subject warning, got: {}",
        ai.err
    );
    assert_eq!(
        std::fs::read(&out_clean).unwrap(),
        std::fs::read(&out_ai).unwrap(),
        "lenient --sidecar must render identically to the same sidecar without unsupported spots/masks"
    );

    // `--strict` refuses the same sidecar and writes nothing.
    let strict_res = run_sidecar(&ai_path, &out_strict, true);
    let err = strict_res.result.unwrap_err();
    assert!(err.to_string().contains("heal_patchmatch"), "{err:#}");
    assert!(!out_strict.exists());

    // Programmatic guard: `--strict` without `--sidecar` is refused.
    let no_sidecar_strict = run(|console| {
        render(
            &Render {
                input: photo.clone(),
                output: dir.path().join("nope.tif"),
                strict: true,
                max_edge: 64,
                ..Default::default()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(
        no_sidecar_strict
            .result
            .unwrap_err()
            .to_string()
            .contains("--strict requires --sidecar")
    );

    // `render-batch`: default skips unsupported spots/masks on `"sidecar"` jobs
    // with warnings and matches the clean render; `--strict` refuses them.
    let batch_clean = dir.path().join("batch-clean.tif");
    let batch_ai = dir.path().join("batch-ai.tif");
    let batch_strict = dir.path().join("batch-strict.tif");
    let jobs_lenient = dir.path().join("jobs-lenient.json");
    std::fs::write(
        &jobs_lenient,
        serde_json::to_string(&serde_json::json!([
            { "sidecar": clean_path, "output": batch_clean, "max_edge": 64 },
            { "sidecar": ai_path, "output": batch_ai, "max_edge": 64 },
        ]))
        .unwrap(),
    )
    .unwrap();
    let lenient_batch = run(|console| {
        render_batch(
            &RenderBatch {
                input: photo.clone(),
                jobs: jobs_lenient,
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: false,
                sdr_rendition: SdrRenditionArg::HdrOff,
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(lenient_batch.result.is_ok(), "{:?}", lenient_batch.result);
    assert!(
        lenient_batch
            .err
            .contains("Spot 1: heal_patchmatch spots need AI (not supported)"),
        "expected heal_patchmatch warning, got: {}",
        lenient_batch.err
    );
    assert!(
        lenient_batch
            .err
            .contains("Subject: Select Subject masks need AI (not supported)"),
        "expected Select Subject warning, got: {}",
        lenient_batch.err
    );
    assert_eq!(
        std::fs::read(&batch_clean).unwrap(),
        std::fs::read(&batch_ai).unwrap(),
        "render-batch sidecar must match clean sidecar after skipping unsupported local edits"
    );

    let jobs_strict = dir.path().join("jobs-strict.json");
    std::fs::write(
        &jobs_strict,
        serde_json::to_string(&serde_json::json!([
            { "sidecar": ai_path, "output": batch_strict, "max_edge": 64 },
        ]))
        .unwrap(),
    )
    .unwrap();
    let strict_batch = run(|console| {
        render_batch(
            &RenderBatch {
                input: photo,
                jobs: jobs_strict,
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: true,
                sdr_rendition: SdrRenditionArg::HdrOff,
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(strict_batch.result.is_ok(), "{:?}", strict_batch.result);
    assert!(
        strict_batch.err.contains("heal_patchmatch"),
        "expected strict refusal, got: {}",
        strict_batch.err
    );
    assert!(
        !batch_strict.exists(),
        "strict render-batch must not write output for refused sidecar"
    );
}

/// A pre-2012 sidecar with pending Auto Tone (`Exposure="-999999"`) and a
/// dormant `Exposure2012="0"` must measure Auto Tone in single-image
/// `render --sidecar` just as `render-batch` does.
#[test]
fn render_sidecar_measures_legacy_pending_auto_tone_like_render_batch() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let sidecar = dir.path().join("legacy-auto.xmp");
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:Version="6.6"
   crs:ProcessVersion="5.7"
   crs:AutoTone="True"
   crs:Exposure="-999999"
   crs:Exposure2012="0"
   crs:HasSettings="True"/>
 </rdf:RDF>
</x:xmpmeta>"#,
    )
    .unwrap();
    let out_single = dir.path().join("single.tif");
    let out_batch = dir.path().join("batch.tif");
    let jobs = dir.path().join("jobs.json");
    std::fs::write(
        &jobs,
        serde_json::to_string(&serde_json::json!([
            { "sidecar": sidecar, "output": out_batch, "max_edge": 64 },
        ]))
        .unwrap(),
    )
    .unwrap();

    let single = run(|console| {
        render(
            &Render {
                input: photo.clone(),
                output: out_single.clone(),
                sidecar: Some(sidecar.clone()),
                max_edge: 64,
                ..Default::default()
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(single.result.is_ok(), "{:?}: {}", single.result, single.err);

    let batch = run(|console| {
        render_batch(
            &RenderBatch {
                input: photo,
                jobs,
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: false,
                sdr_rendition: SdrRenditionArg::HdrOff,
            },
            &Desktop {
                context: &context_for,
                libraries: &Default::default(),
                raw_defaults: &RawDefaults::default,
                catalog_edit: None,
                legacy_sidecar: None,
                filter_resolver: None,
            },
            Cancel::NEVER,
            console,
        )
    });
    assert!(batch.result.is_ok(), "{:?}: {}", batch.result, batch.err);

    assert_eq!(
        std::fs::read(&out_single).unwrap(),
        std::fs::read(&out_batch).unwrap(),
        "single-image render --sidecar and render-batch must both measure legacy pending Auto Tone"
    );
}

/// `--sdr-rendition camera-raw` tone-maps an HDR edit from its pre-limit HDR master
/// (for both plain SDR exports and gain-map JPEG bases), falls back cleanly with a
/// stderr notice when the HDR master is refused, and rejects non-gain-map HDR exports.
#[test]
fn sdr_rendition_camera_raw_exports_and_falls_back() {
    use rawmakase_model::model::negative::{FilmType, NegativeConversion};
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "chart.dng");
    let metadata = photo::open(&photo, &photo::LensProfiles::none())
        .unwrap()
        .metadata;

    let mut hdr = Recipe::for_metadata(&metadata);
    hdr.hdr.enabled = true;
    let hdr_recipe = dir.path().join("hdr.json");
    presets::save_preset(&hdr_recipe, &hdr, &metadata).unwrap();

    let run_render = |options: Render| {
        run(|console| {
            render(
                &options,
                &Desktop {
                    context: &context_for,
                    libraries: &Default::default(),
                    raw_defaults: &RawDefaults::default,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::NEVER,
                console,
            )
        })
    };

    // 1. Plain SDR export: camera-raw differs from hdr-off and writes a valid TIFF.
    let out_off = dir.path().join("off.tif");
    let out_cr = dir.path().join("cr.tif");
    let r_off = run_render(Render {
        input: photo.clone(),
        output: out_off.clone(),
        recipe: Some(hdr_recipe.clone()),
        max_edge: 128,
        sdr_rendition: SdrRenditionArg::HdrOff,
        ..Default::default()
    });
    assert!(r_off.result.is_ok(), "{:?}: {}", r_off.result, r_off.err);

    let r_cr = run_render(Render {
        input: photo.clone(),
        output: out_cr.clone(),
        recipe: Some(hdr_recipe.clone()),
        max_edge: 128,
        sdr_rendition: SdrRenditionArg::CameraRaw,
        ..Default::default()
    });
    assert!(r_cr.result.is_ok(), "{:?}: {}", r_cr.result, r_cr.err);
    assert!(r_cr.err.is_empty(), "unexpected fallback: {}", r_cr.err);

    let px_off = image::open(&out_off).unwrap().into_rgb16().into_raw();
    let px_cr = image::open(&out_cr).unwrap().into_rgb16().into_raw();
    assert_eq!(px_off.len(), px_cr.len());
    assert_ne!(px_off, px_cr);

    // 2. Gain-map JPEG base with camera-raw matches plain camera-raw JPEG.
    let out_cr_jpg = dir.path().join("cr.jpg");
    let out_gm_jpg = dir.path().join("gm-cr.jpg");
    let r_cr_jpg = run_render(Render {
        input: photo.clone(),
        output: out_cr_jpg.clone(),
        recipe: Some(hdr_recipe.clone()),
        max_edge: 128,
        quality: Some(95),
        sdr_rendition: SdrRenditionArg::CameraRaw,
        ..Default::default()
    });
    assert!(
        r_cr_jpg.result.is_ok(),
        "{:?}: {}",
        r_cr_jpg.result,
        r_cr_jpg.err
    );

    let r_gm = run_render(Render {
        input: photo.clone(),
        output: out_gm_jpg.clone(),
        recipe: Some(hdr_recipe.clone()),
        max_edge: 128,
        quality: Some(95),
        hdr_export: Some(HdrTransferArg::GainMap),
        hdr_gamut: HdrGamutArg::Rec709,
        sdr_rendition: SdrRenditionArg::CameraRaw,
        ..Default::default()
    });
    assert!(r_gm.result.is_ok(), "{:?}: {}", r_gm.result, r_gm.err);
    assert!(r_gm.out.contains("HDR export, peak"), "{}", r_gm.out);
    let base_plain = image::open(&out_cr_jpg).unwrap().into_rgb8().into_raw();
    let base_gm = image::open(&out_gm_jpg).unwrap().into_rgb8().into_raw();
    assert_eq!(base_plain, base_gm);

    // 3. Master-refused HDR edit falls back to bit-identical HDR-off with stderr notice.
    let mut refused = hdr;
    refused.negative = Some(NegativeConversion {
        base: [0.8; 3],
        ..NegativeConversion::new(FilmType::BlackWhite)
    });
    let refused_recipe = dir.path().join("refused.json");
    presets::save_preset(&refused_recipe, &refused, &metadata).unwrap();

    let out_ref_off = dir.path().join("refused-off.tif");
    let out_ref_cr = dir.path().join("refused-cr.tif");
    let r_ref_off = run_render(Render {
        input: photo.clone(),
        output: out_ref_off.clone(),
        recipe: Some(refused_recipe.clone()),
        max_edge: 128,
        sdr_rendition: SdrRenditionArg::HdrOff,
        ..Default::default()
    });
    assert!(
        r_ref_off.result.is_ok(),
        "{:?}: {}",
        r_ref_off.result,
        r_ref_off.err
    );

    let r_ref_cr = run_render(Render {
        input: photo.clone(),
        output: out_ref_cr.clone(),
        recipe: Some(refused_recipe),
        max_edge: 128,
        sdr_rendition: SdrRenditionArg::CameraRaw,
        ..Default::default()
    });
    assert!(
        r_ref_cr.result.is_ok(),
        "{:?}: {}",
        r_ref_cr.result,
        r_ref_cr.err
    );
    assert!(
        r_ref_cr.err.contains("fell back to HDR-off"),
        "expected fallback notice, got: {}",
        r_ref_cr.err
    );
    assert_eq!(
        image::open(&out_ref_off).unwrap().into_rgb16().into_raw(),
        image::open(&out_ref_cr).unwrap().into_rgb16().into_raw()
    );

    // 4. HDR-off edit with --sdr-rendition camera-raw takes the normal photo.export
    // path (matches hdr-off bit-identically, no fallback notice, refuses existing output).
    let mut sdr_only = Recipe::for_metadata(&metadata);
    sdr_only.hdr.enabled = false;
    let sdr_recipe = dir.path().join("sdr.json");
    presets::save_preset(&sdr_recipe, &sdr_only, &metadata).unwrap();
    let out_sdr_off = dir.path().join("sdr-off.tif");
    let out_sdr_cr = dir.path().join("sdr-cr.tif");
    let r_sdr_off = run_render(Render {
        input: photo.clone(),
        output: out_sdr_off.clone(),
        recipe: Some(sdr_recipe.clone()),
        max_edge: 128,
        sdr_rendition: SdrRenditionArg::HdrOff,
        ..Default::default()
    });
    assert!(
        r_sdr_off.result.is_ok(),
        "{:?}: {}",
        r_sdr_off.result,
        r_sdr_off.err
    );
    let r_sdr_cr = run_render(Render {
        input: photo.clone(),
        output: out_sdr_cr.clone(),
        recipe: Some(sdr_recipe.clone()),
        max_edge: 128,
        sdr_rendition: SdrRenditionArg::CameraRaw,
        ..Default::default()
    });
    assert!(
        r_sdr_cr.result.is_ok(),
        "{:?}: {}",
        r_sdr_cr.result,
        r_sdr_cr.err
    );
    assert!(
        r_sdr_cr.err.is_empty(),
        "unexpected notice: {}",
        r_sdr_cr.err
    );
    assert_eq!(
        image::open(&out_sdr_off).unwrap().into_rgb16().into_raw(),
        image::open(&out_sdr_cr).unwrap().into_rgb16().into_raw()
    );
    let r_existing = run_render(Render {
        input: photo.clone(),
        output: out_sdr_cr,
        recipe: Some(sdr_recipe),
        max_edge: 128,
        sdr_rendition: SdrRenditionArg::CameraRaw,
        ..Default::default()
    });
    assert!(
        r_existing.result.is_err(),
        "existing output without --overwrite must be refused"
    );

    // 5. Non-gain-map HDR export rejects --sdr-rendition camera-raw cleanly.
    let r_pq = run_render(Render {
        input: photo,
        output: dir.path().join("pq.tif"),
        recipe: Some(hdr_recipe),
        max_edge: 128,
        hdr_export: Some(HdrTransferArg::Pq),
        sdr_rendition: SdrRenditionArg::CameraRaw,
        ..Default::default()
    });
    let err = r_pq.result.unwrap_err().to_string();
    assert!(
        err.contains("--sdr-rendition camera-raw"),
        "unexpected error: {err}"
    );
}

#[test]
fn render_batch_honors_sdr_rendition_flag_and_per_job_override() {
    let dir = tempfile::tempdir().unwrap();
    let photo = chart(dir.path(), "hdr_batch.dng");
    let desktop = Desktop {
        context: &context_for,
        libraries: &Default::default(),
        raw_defaults: &RawDefaults::default,
        catalog_edit: None,
        legacy_sidecar: None,
        filter_resolver: None,
    };
    let hdr_xmp = dir.path().join("hdr.xmp");
    std::fs::write(
        &hdr_xmp,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
         <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
          <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
           crs:Version="18.7" crs:ProcessVersion="15.4"
           crs:HDREditMode="1" crs:Exposure2012="+2.50"/>
         </rdf:RDF>
        </x:xmpmeta>"#,
    )
    .unwrap();

    let out_cr_default = dir.path().join("batch-cr.tif");
    let out_off_override = dir.path().join("batch-off-override.tif");
    let single_cr = dir.path().join("single-cr.tif");
    let single_off = dir.path().join("single-off.tif");

    for (out, mode) in [
        (&single_cr, SdrRenditionArg::CameraRaw),
        (&single_off, SdrRenditionArg::HdrOff),
    ] {
        let r = run(|console| {
            render(
                &Render {
                    input: photo.clone(),
                    output: out.clone(),
                    xmp: Some(hdr_xmp.clone()),
                    max_edge: 128,
                    sdr_rendition: mode,
                    ..Default::default()
                },
                &desktop,
                Cancel::NEVER,
                console,
            )
        });
        assert!(r.result.is_ok(), "{:?}: {}", r.result, r.err);
    }

    let jobs_file = dir.path().join("jobs.json");
    let jobs = serde_json::json!([
        {
            "output": out_cr_default,
            "xmp": hdr_xmp,
            "max_edge": 128
        },
        {
            "output": out_off_override,
            "xmp": hdr_xmp,
            "max_edge": 128,
            "sdr_rendition": "hdr-off"
        }
    ]);
    std::fs::write(&jobs_file, serde_json::to_string(&jobs).unwrap()).unwrap();

    let batch_run = run(|console| {
        render_batch(
            &RenderBatch {
                input: photo.clone(),
                jobs: jobs_file,
                color_space: OutputSpace::Srgb,
                quality: None,
                gpu: false,
                preview_edge: 0,
                strict: false,
                sdr_rendition: SdrRenditionArg::CameraRaw,
            },
            &desktop,
            Cancel::NEVER,
            console,
        )
    });
    assert!(
        batch_run.result.is_ok(),
        "{:?}: {}",
        batch_run.result,
        batch_run.err
    );
    assert_eq!(
        image::open(&out_cr_default)
            .unwrap()
            .into_rgb16()
            .into_raw(),
        image::open(&single_cr).unwrap().into_rgb16().into_raw(),
        "batch job inherits --sdr-rendition camera-raw"
    );
    assert_eq!(
        image::open(&out_off_override)
            .unwrap()
            .into_rgb16()
            .into_raw(),
        image::open(&single_off).unwrap().into_rgb16().into_raw(),
        "per-job sdr_rendition overrides batch default"
    );
}
