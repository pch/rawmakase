use super::edits::*;
use super::progress::*;
use super::render::*;
use super::source::*;
use super::thumbnails::*;
use crate::catalog::PhotoId;
use crate::catalog::preview_cache::{PreviewCache, Stamp};
use crate::model::recipe::Recipe;
use eframe::egui;
use rawmakase_cancel::Cancel;
use rawmakase_decode::ai::cache::AiCache;
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::Receiver,
};
use std::time::Duration;

/// A grey JPEG at `path`, and a saved edit of it one stop brighter.
pub(in crate::app::library) fn edited_jpeg(path: &Path) -> anyhow::Result<EditSource> {
    image::RgbImage::from_pixel(64, 48, image::Rgb([60, 60, 60])).save(path)?;
    let m = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        ..Default::default()
    };
    let recipe = crate::model::recipe::Recipe {
        exposure: 1.,
        ..crate::model::recipe::Recipe::for_rendered(&m)
    };
    Ok(EditSource::saved(recipe))
}

#[test]
fn an_edited_jpeg_renders_with_its_edit() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("photo.jpg");
    let edit = edited_jpeg(&path)?;
    let image = render_edited(
        &path,
        &crate::libraries::Libraries::default(),
        &edit,
        Cancel::NEVER,
    )?;
    assert_eq!(image.dimensions(), (64, 48));
    // One stop brighter than the file's 60.
    assert!(
        image.pixels().all(|p| p.0[1] > 75),
        "{:?}",
        image.get_pixel(0, 0)
    );
    Ok(())
}

#[test]
fn an_edited_preview_is_rendered_as_develops_fit_draws_it() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("textured.png");
    // Larger than the preview, with edges and gradients a few pixels wide
    // that a reduced copy keeps, as a photo's.
    image::RgbImage::from_fn(1800, 1200, |x, y| {
        let v = (((x / 9) * 5 + (y / 7) * 3) % 200 + 20) as u8;
        image::Rgb([v, 255 - v, (x / 4 % 128 + 64) as u8])
    })
    .save(&path)?;
    let m = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        ..Default::default()
    };
    let mut recipe = Recipe {
        exposure: 0.5,
        shadows: 0.4,
        highlights: -0.3,
        ..Recipe::for_rendered(&m)
    };
    recipe.effects.clarity = 0.2;
    let edit = EditSource::saved(recipe);
    let cancel = AtomicBool::new(false);
    let preview = render_edited(
        &path,
        &crate::libraries::Libraries::default(),
        &edit,
        Cancel::new(&cancel),
    )?;
    let (image, recipe) = open_quickly(
        &path,
        &crate::libraries::Libraries::default(),
        Some(&edit),
        Cancel::new(&cancel),
    )?;
    let fitted = rgb(crate::develop::render_fitted(
        &image,
        &recipe,
        640,
        Cancel::new(&cancel),
    )?)?;
    assert_eq!(preview, fitted);
    // Close to the photo rendered whole and reduced, as before.
    let whole = finish_quickly(&image, &recipe, 640, Cancel::new(&cancel))?;
    assert_eq!(preview.dimensions(), whole.dimensions());
    let difference = preview
        .as_raw()
        .iter()
        .zip(whole.as_raw())
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / preview.as_raw().len() as f64;
    assert!(difference < 4., "{difference}");
    Ok(())
}

#[test]
fn an_edited_render_stops_once_cancelled() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("photo.png");
    let edited = edited_jpeg(&path)?;
    let recipe: Recipe = edited.saved_recipe().unwrap().clone();
    let crate::photo::Opened::Rendered(image) =
        crate::photo::open_source(&path, &crate::photo::LensProfiles::none(), Cancel::NEVER)?
    else {
        unreachable!("a PNG opens rendered")
    };
    assert!(finish_quickly(&image, &recipe, 640, Cancel::NEVER).is_ok());
    // Set as the render begins, as when the pace drops.
    assert!(finish_quickly(&image, &recipe, 640, Cancel::new(&AtomicBool::new(true))).is_err());
    Ok(())
}

#[test]
fn worker_persists_previews_and_reuses_them_when_original_is_offline() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("photo.png");
    image::RgbImage::new(720, 480).save(&source)?;
    let cache_path = directory.path().join("previews.sqlite3");
    let (tx, rx, _) = spawn(
        crate::catalog::preview_cache::Previews::new(cache_path.clone()),
        crate::app::shell::host::noop_wake(),
        ShownFiles::default(),
    );
    tx.try_send(source.clone().into())?;
    let result = rx.recv_timeout(Duration::from_secs(10))?;
    assert_eq!(result.image.unwrap().dimensions(), (640, 427));
    assert!(result.cache_error.is_none());
    // Reopen through another worker: a memory-only result cannot pass this.
    std::fs::remove_file(&source)?;
    let (tx, rx, _) = spawn(
        crate::catalog::preview_cache::Previews::new(cache_path),
        crate::app::shell::host::noop_wake(),
        ShownFiles::default(),
    );
    tx.try_send(source.clone().into())?;
    let result = rx.recv_timeout(Duration::from_secs(10))?;
    assert_eq!(result.path, source);
    assert!(result.image.is_some());
    assert!(result.cache_error.is_none());
    Ok(())
}

#[test]
fn a_panicking_preview_is_unavailable_and_the_next_one_is_made() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let [panics, works] = ["panics.png", "works.png"].map(|name| directory.path().join(name));
    for path in [&panics, &works] {
        image::RgbImage::new(16, 16).save(path)?;
    }
    fn thumbnail(path: &Path) -> anyhow::Result<image::RgbImage> {
        assert!(!path.ends_with("panics.png"), "thumbnail panics");
        Ok(image::open(path)?.to_rgb8())
    }
    let (tx, rx, _) = spawn_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        crate::app::shell::host::noop_wake(),
        thumbnail,
        ShownFiles::default(),
    );
    tx.try_send(panics.clone().into())?;
    tx.try_send(works.clone().into())?;
    // Made side by side, so in either order.
    let mut results = [
        rx.recv_timeout(Duration::from_secs(10))?,
        rx.recv_timeout(Duration::from_secs(10))?,
    ];
    results.sort_by(|a, b| a.path.cmp(&b.path));
    let [first, second] = results;
    assert_eq!(first.path, panics);
    assert!(first.image.is_none());
    assert_eq!(second.path, works);
    assert!(second.image.is_some());
    Ok(())
}

#[test]
fn a_panicking_edited_preview_fails_and_the_next_one_is_rendered() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let [panics, works] = ["panics.png", "works.png"].map(|name| directory.path().join(name));
    for path in [&panics, &works] {
        image::RgbImage::new(16, 16).save(path)?;
    }
    fn render(
        path: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        assert!(!path.ends_with("panics.png"), "render panics");
        Ok(image::open(path)?.to_rgb8())
    }
    let wanted = Wanted::default();
    wanted.lock().unwrap().extend([PhotoId(1), PhotoId(2)]);
    let (tx, rx, _) = spawn_edited_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted,
        crate::app::shell::host::noop_wake(),
        render,
    );
    let source = EditSource::saved(Recipe::default());
    let job = |id, path: &PathBuf| EditJob::Render {
        id,
        ticket: 0,
        path: path.clone(),
        copy: None,
        source: source.clone(),
        ahead: false,
        develop: false,
        display: Default::default(),
    };
    tx.send(job(PhotoId(1), &panics))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10))?,
        EditResult::Failed(PhotoId(1), 0)
    ));
    tx.send(job(PhotoId(2), &works))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10))?,
        EditResult::Ready(PhotoId(2), 0, _)
    ));
    Ok(())
}

/// Develop's render of a file replaced since is not kept as the new file's
/// preview: it is stored under the file as it was rendered, or not at all.
#[test]
fn a_stored_render_of_a_file_replaced_since_is_not_kept() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("photo.png");
    image::RgbImage::new(16, 16).save(&source)?;
    let rendered = Stamp::read(&source)?;
    image::RgbImage::new(24, 24).save(&source)?;
    let cache = directory.path().join("previews.sqlite3");
    let (tx, rx, _) = spawn_edited(
        crate::catalog::preview_cache::Previews::new(cache.clone()),
        Wanted::default(),
        crate::app::shell::host::noop_wake(),
    );
    tx.send(EditJob::Store {
        path: source.clone(),
        family: "edit".into(),
        tag: "edit".into(),
        stamp: rendered,
        image: image::RgbImage::new(4, 4),
    })?;
    // Stores go first: once a later job is answered, the store is done.
    tx.send(EditJob::Render {
        id: PhotoId(1),
        ticket: 0,
        path: source.clone(),
        copy: None,
        source: EditSource::saved(Recipe::default()),
        ahead: false,
        develop: false,
        display: Default::default(),
    })?;
    match rx.recv_timeout(Duration::from_secs(10))? {
        EditResult::Skipped(PhotoId(1), 0) => {}
        EditResult::CacheError(error) => panic!("reported as a failure: {error}"),
        _ => panic!("unexpected result"),
    }
    assert!(
        PreviewCache::open(&cache)?
            .load_tagged(&source, "edit")?
            .is_none(),
        "kept as the replaced file's preview"
    );
    Ok(())
}

/// The photo at `path` developed with the defaults, as resolved against the
/// profile library `profiles`, on a worker that reads the library with
/// `library` and renders with `render`: whether the preview was shown, and
/// whether it was kept under its request's identity.
fn render_of_the_defaults(
    path: &Path,
    profiles: &str,
    render: fn(
        &Path,
        &crate::libraries::Libraries,
        &EditSource,
        Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage>,
    library: fn(&crate::camera_profiles::ProfileLibrary) -> String,
) -> anyhow::Result<(bool, bool)> {
    let directory = tempfile::tempdir()?;
    let cache = directory.path().join("previews.sqlite3");
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    let (tx, rx, _) = spawn_edited_with_profiles(
        crate::catalog::preview_cache::Previews::new(cache.clone()),
        wanted,
        crate::app::shell::host::noop_wake(),
        render,
        render_edited_with_ai,
        library,
    );
    let source = EditSource::Defaults(
        PreviewDefaults {
            develop: Default::default(),
            profiles: profiles.into(),
            sdr_rendition: Default::default(),
        },
        None,
    );
    tx.send(EditJob::Render {
        id: PhotoId(1),
        ticket: 1,
        path: path.into(),
        copy: None,
        source: source.clone(),
        ahead: false,
        develop: false,
        display: Default::default(),
    })?;
    // The render's answer comes after its store, so the cache is as it left it.
    let shown = match rx.recv_timeout(Duration::from_secs(10))? {
        EditResult::Ready(PhotoId(1), 1, _) => true,
        EditResult::CacheError(error) => panic!("{error}"),
        EditResult::Failed(..) | EditResult::Skipped(..) | EditResult::Kept(..) => false,
        EditResult::Ready(..) => panic!("another photo"),
    };
    let kept = PreviewCache::open(&cache)?
        .load_tagged(path, &source.preview_tag(PreviewAi::Off))?
        .is_some();
    Ok((shown, kept))
}

/// A preview of the defaults is kept under the profile library its request
/// named only when it was resolved against that library: profiles imported
/// (or removed) while it was being rendered leave it shown but not kept, so
/// a later request naming that library, as after the change is undone or the
/// app starts again, never finds a render made with other profiles.
#[test]
fn a_render_of_the_defaults_is_kept_only_under_the_library_it_was_resolved_against()
-> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = edited_png(directory.path(), "scan.png")?;

    static STEADY: Mutex<&str> = Mutex::new("before");
    fn steady(_: &crate::camera_profiles::ProfileLibrary) -> String {
        STEADY.lock().unwrap().to_string()
    }
    fn renders(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        Ok(image::RgbImage::new(4, 3))
    }
    assert_eq!(
        render_of_the_defaults(&path, "before", renders, steady)?,
        (true, true)
    );

    static CHANGING: Mutex<&str> = Mutex::new("before");
    fn changing(_: &crate::camera_profiles::ProfileLibrary) -> String {
        CHANGING.lock().unwrap().to_string()
    }
    // Profiles imported as the render resolves the defaults.
    fn renders_as_profiles_are_imported(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        *CHANGING.lock().unwrap() = "after";
        Ok(image::RgbImage::new(4, 3))
    }
    assert_eq!(
        render_of_the_defaults(&path, "before", renders_as_profiles_are_imported, changing)?,
        (true, false),
        "kept under the library before the import"
    );

    // Asked for with a library that has changed since: rendered with the
    // library as it is, shown, and not kept under the one asked for.
    assert_eq!(
        render_of_the_defaults(&path, "stale", renders, steady)?,
        (true, false)
    );
    Ok(())
}

/// Develop's render of a photo opened from its editable preview is kept under
/// the copy's file, and found only by a lookup that names the copy, as the
/// Library makes for an offline photo with an up-to-date copy; a lookup of the
/// original alone, as made once it is online, never finds it.
#[test]
fn a_render_from_an_editable_preview_is_found_only_under_the_copy() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let original = directory.path().join("photo.ARW");
    let copy = directory.path().join("copies").join("1-key.dng");
    std::fs::create_dir_all(copy.parent().unwrap())?;
    std::fs::write(&copy, b"the copy")?;
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    let (tx, rx, _) = spawn_edited(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted,
        crate::app::shell::host::noop_wake(),
    );
    let source = EditSource::saved(Recipe::default());
    tx.send(EditJob::Store {
        path: copy.clone(),
        family: source.tag(),
        tag: source.preview_tag(PreviewAi::Off),
        stamp: Stamp::read(&copy)?,
        image: image::RgbImage::new(4, 4),
    })?;
    let render = |copy: Option<PathBuf>| EditJob::Render {
        id: PhotoId(1),
        ticket: 0,
        path: original.clone(),
        copy,
        source: source.clone(),
        ahead: false,
        develop: false,
        display: Default::default(),
    };
    // Offline: under the copy, and only when the lookup names it.
    tx.send(render(None))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10))?,
        EditResult::Failed(PhotoId(1), 0)
    ));
    tx.send(render(Some(copy)))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10))?,
        EditResult::Ready(PhotoId(1), 0, _)
    ));
    // Online again: the original's path alone, where nothing of the copy is.
    std::fs::write(&original, b"the original")?;
    tx.send(render(None))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10))?,
        EditResult::Failed(PhotoId(1), 0)
    ));
    Ok(())
}

/// Stand-ins for the edited-preview renders: a plain one dark, one from AI
/// Denoise's result bright, each counted by file and kind.
static RENDERS: Mutex<Vec<(PathBuf, PreviewAi)>> = Mutex::new(Vec::new());

fn renders_of(path: &Path, kind: PreviewAi) -> usize {
    let renders = RENDERS.lock().unwrap();
    renders
        .iter()
        .filter(|(p, k)| p == path && *k == kind)
        .count()
}

fn plain(
    path: &Path,
    _: &crate::libraries::Libraries,
    _: &EditSource,
    _: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    RENDERS
        .lock()
        .unwrap()
        .push((path.into(), PreviewAi::Plain));
    Ok(image::RgbImage::from_pixel(8, 8, image::Rgb([10; 3])))
}

fn with_ai(
    path: &Path,
    _: &crate::libraries::Libraries,
    _: &crate::storage::Identity,
    _: &EditSource,
    _: &rawmakase_decode::ai::cache::AiEntry,
    _: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    RENDERS
        .lock()
        .unwrap()
        .push((path.into(), PreviewAi::Finished));
    Ok(image::RgbImage::from_pixel(8, 8, image::Rgb([200; 3])))
}

/// An edit with AI Denoise on.
fn with_ai_denoise() -> anyhow::Result<EditSource> {
    let mut recipe = Recipe::default();
    recipe.switch_ai_denoise(true);
    Ok(EditSource::saved(recipe))
}

/// Stores a finished AI Denoise result for the file at `path` in `cache`.
fn finish_ai(cache: &AiCache, path: &Path) -> anyhow::Result<()> {
    let layout = rawmakase_decode::ai::denoise::Layout::new(4, 4, [0, 0]);
    let entry = rawmakase_decode::ai::cache::AiEntry {
        layout,
        gain: 1.,
        rgb: vec![0.5; 3 * layout.output_pixels()],
        clipped: vec![false; layout.packed_width * layout.packed_height],
    };
    let key = crate::ai_denoise::key(
        cache,
        &crate::storage::Identity::read(path)?,
        rawmakase_inference::Provider::Cpu,
    );
    cache.store(&key, &entry)
}

/// What photo 1's preview, asked for with `ticket`, comes back as: whether it
/// is bright (rendered from AI Denoise's result).
fn preview_of(
    tx: &EditQueue,
    rx: &Receiver<EditResult>,
    path: &Path,
    source: &EditSource,
    ticket: u64,
) -> anyhow::Result<bool> {
    tx.send(EditJob::Render {
        id: PhotoId(1),
        ticket,
        path: path.into(),
        copy: None,
        source: source.clone(),
        ahead: false,
        develop: false,
        display: Default::default(),
    })?;
    match rx.recv_timeout(Duration::from_secs(10))? {
        EditResult::Ready(PhotoId(1), t, image) if t == ticket => {
            Ok(image.get_pixel(0, 0).0[0] > 100)
        }
        _ => anyhow::bail!("no preview"),
    }
}

/// An edit with AI Denoise shows its plain render until a finished result is
/// cached, then the result's, kept apart from the plain one; offline, the one
/// kept is still shown.
#[test]
fn an_ai_denoise_preview_follows_its_finished_result_and_stays_offline() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("photo.png");
    image::RgbImage::new(16, 16).save(&path)?;
    let ai = AiCache::new(directory.path().join("ai"), u64::MAX, "test");
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    let (tx, rx, _) = spawn_edited_with_ai(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted,
        crate::app::shell::host::noop_wake(),
        plain,
        with_ai,
    );
    tx.set_ai_cache(ai.clone());
    let source = with_ai_denoise()?;
    assert!(
        !preview_of(&tx, &rx, &path, &source, 0)?,
        "plain without a result"
    );
    assert!(!preview_of(&tx, &rx, &path, &source, 1)?);
    assert_eq!(renders_of(&path, PreviewAi::Plain), 1, "the plain one kept");
    finish_ai(&ai, &path)?;
    assert!(
        preview_of(&tx, &rx, &path, &source, 2)?,
        "the result's once finished"
    );
    assert!(preview_of(&tx, &rx, &path, &source, 3)?);
    assert_eq!(
        renders_of(&path, PreviewAi::Finished),
        1,
        "the result's kept"
    );
    // Offline: no file to check a result against, the preview kept is shown.
    std::fs::rename(&path, directory.path().join("away.png"))?;
    assert!(preview_of(&tx, &rx, &path, &source, 4)?, "shown offline");
    assert_eq!(renders_of(&path, PreviewAi::Finished), 1);
    Ok(())
}

/// A finished result renders a RAW's preview from it: decoded at full size and
/// the result assembled over it, as Develop shows it.
#[test]
fn a_raw_renders_its_preview_from_a_finished_result() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("photo.dng");
    std::fs::copy(
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-a.dng"),
        &path,
    )?;
    let cancel = AtomicBool::new(false);
    let packed = crate::photo::open(&path, &crate::photo::LensProfiles::none())?
        .packed_bayer(Cancel::new(&cancel))?;
    let layout = packed.layout;
    // A flat result: the preview shows it, not the chart.
    let entry = rawmakase_decode::ai::cache::AiEntry {
        layout,
        gain: 1.,
        rgb: vec![0.3; 3 * layout.output_pixels()],
        clipped: packed.clipped,
    };
    let ai = AiCache::new(directory.path().join("ai"), u64::MAX, "test");
    let key = crate::ai_denoise::key(
        &ai,
        &crate::storage::Identity::read(&path)?,
        rawmakase_inference::Provider::Cpu,
    );
    ai.store(&key, &entry)?;
    let mut recipe = Recipe::default();
    recipe.switch_ai_denoise(true);
    recipe.ai_denoise.amount = 1.;
    let source = EditSource::saved(recipe.clone());
    let (plain, shows) = develop_for_preview(
        &path,
        &crate::libraries::Libraries::default(),
        &source,
        Within::Edge(256),
        None,
        Cancel::new(&cancel),
    )?;
    assert_eq!(shows, PreviewAi::Plain);
    let (denoised, shows) = develop_for_preview(
        &path,
        &crate::libraries::Libraries::default(),
        &source,
        Within::Edge(256),
        Some(&ai),
        Cancel::new(&cancel),
    )?;
    assert_eq!(shows, PreviewAi::Finished);
    assert_eq!(plain.dimensions(), denoised.dimensions());
    // Rendered from the flat result: far from the chart's own colors.
    let difference = plain
        .as_raw()
        .iter()
        .zip(denoised.as_raw())
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / plain.as_raw().len() as f64;
    assert!(difference > 30., "{difference}");
    Ok(())
}

/// A preview made from another model's result is not shown for this one's.
#[test]
fn a_preview_of_another_models_result_is_made_again() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("photo.png");
    image::RgbImage::new(16, 16).save(&path)?;
    let ai = AiCache::new(directory.path().join("ai"), u64::MAX, "test");
    finish_ai(&ai, &path)?;
    let source = with_ai_denoise()?;
    let previews = directory.path().join("previews.sqlite3");
    PreviewCache::open(&previews)?.store_tagged(
        &path,
        &source.tag(),
        &source.preview_tag_of(PreviewAi::Finished, "an-earlier-model"),
        &Stamp::read(&path)?,
        &image::RgbImage::from_pixel(8, 8, image::Rgb([90; 3])),
    )?;
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    let (tx, rx, _) = spawn_edited_with_ai(
        crate::catalog::preview_cache::Previews::new(previews),
        wanted,
        crate::app::shell::host::noop_wake(),
        plain,
        with_ai,
    );
    tx.set_ai_cache(ai);
    assert!(
        preview_of(&tx, &rx, &path, &source, 0)?,
        "rendered from this model's"
    );
    assert_eq!(renders_of(&path, PreviewAi::Finished), 1);
    Ok(())
}

#[test]
fn edited_preview_cache_failures_are_reported() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("photo.png");
    image::RgbImage::new(16, 16).save(&source)?;
    let (tx, rx, _) = spawn_edited(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        Wanted::default(),
        crate::app::shell::host::noop_wake(),
    );
    // Larger than the cache keeps.
    tx.send(EditJob::Store {
        stamp: Stamp::read(&source)?,
        path: source,
        family: "edit".into(),
        tag: "edit".into(),
        image: image::RgbImage::new(2048, 8),
    })?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10))?,
        EditResult::CacheError(_)
    ));
    Ok(())
}

#[test]
fn cache_failure_does_not_stop_previews_or_completion() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("photo.png");
    image::RgbImage::new(16, 16).save(&source)?;
    // A directory cannot be opened as a SQLite database.
    let (tx, rx, _) = spawn(
        crate::catalog::preview_cache::Previews::new(directory.path()),
        crate::app::shell::host::noop_wake(),
        ShownFiles::default(),
    );
    let mut progress = Progress::default();
    for path in [source.clone(), directory.path().join("missing.ARW")] {
        tx.try_send(path.into())?;
        progress.queued();
    }
    // Made side by side, so in either order.
    let first = rx.recv_timeout(Duration::from_secs(10))?;
    let second = rx.recv_timeout(Duration::from_secs(10))?;
    let (made, missing) = if first.path == source {
        (first, second)
    } else {
        (second, first)
    };
    assert!(made.image.is_some());
    assert!(made.cache_error.is_some());
    assert!(missing.image.is_none());
    progress.finish(&made);
    assert_eq!((progress.completed, progress.total), (1, 2));
    progress.finish(&missing);
    assert_eq!(
        (progress.completed, progress.total, progress.failed.len()),
        (2, 2, 1)
    );
    assert!(progress.cache_error.is_some());
    progress.queued();
    assert_eq!(
        (progress.completed, progress.total, progress.failed.len()),
        (0, 1, 0)
    );
    Ok(())
}

/// Waits up to 20 s for `done`.
fn until(done: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(20), "timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(super) fn edited_png(directory: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let path = directory.join(name);
    image::RgbImage::new(16, 16).save(&path)?;
    Ok(path)
}

pub(super) fn render_job(id: i64, path: &Path, ahead: bool) -> EditJob {
    EditJob::Render {
        id: PhotoId(id),
        ticket: id as u64,
        path: path.into(),
        copy: None,
        source: EditSource::saved(Recipe {
            unknown: [("photo".to_string(), id.into())].into(),
            ..Default::default()
        }),
        ahead,
        develop: false,
        display: Default::default(),
    }
}

#[test]
fn edited_previews_render_side_by_side_at_full_pace() -> anyhow::Result<()> {
    static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    // Ends once the other render is under way too.
    fn render(
        path: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        until(|| RUNNING.load(Ordering::SeqCst) >= 2);
        Ok(image::open(path)?.to_rgb8())
    }
    let directory = tempfile::tempdir()?;
    let wanted = Wanted::default();
    wanted.lock().unwrap().extend([PhotoId(1), PhotoId(2)]);
    let (tx, rx, _) = spawn_edited_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted,
        crate::app::shell::host::noop_wake(),
        render,
    );
    tx.set_pace(Pace::Full);
    for id in [1, 2] {
        tx.send(render_job(
            id,
            &edited_png(directory.path(), &format!("{id}.png"))?,
            false,
        ))?;
    }
    for _ in 0..2 {
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(30))?,
            EditResult::Ready(..)
        ));
    }
    Ok(())
}

#[test]
fn edited_previews_render_one_at_a_time_in_the_background() -> anyhow::Result<()> {
    static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static MOST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn render(
        path: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        let running = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
        MOST.fetch_max(running, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        Ok(image::open(path)?.to_rgb8())
    }
    let directory = tempfile::tempdir()?;
    let wanted = Wanted::default();
    wanted.lock().unwrap().extend((1..=3).map(PhotoId));
    let (tx, rx, _) = spawn_edited_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted,
        crate::app::shell::host::noop_wake(),
        render,
    );
    for id in 1..=3 {
        tx.send(render_job(
            id,
            &edited_png(directory.path(), &format!("{id}.png"))?,
            false,
        ))?;
    }
    for _ in 0..3 {
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(30))?,
            EditResult::Ready(..)
        ));
    }
    assert_eq!(MOST.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn full_pace_renders_give_way_when_the_pace_drops() -> anyhow::Result<()> {
    static STARTED: AtomicBool = AtomicBool::new(false);
    fn render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        cancel: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        STARTED.store(true, Ordering::SeqCst);
        until(|| cancel.is_cancelled());
        anyhow::bail!("Cancelled")
    }
    let directory = tempfile::tempdir()?;
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    let (tx, rx, _) = spawn_edited_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted,
        crate::app::shell::host::noop_wake(),
        render,
    );
    tx.set_pace(Pace::Full);
    tx.send(render_job(
        1,
        &edited_png(directory.path(), "1.png")?,
        false,
    ))?;
    until(|| STARTED.load(Ordering::SeqCst));
    // Develop came to the front: asked again when shown.
    tx.set_pace(Pace::Background);
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(30))?,
        EditResult::Skipped(PhotoId(1), 1)
    ));
    Ok(())
}

#[test]
fn photos_asked_ahead_are_kept_and_then_shown_from_the_cache() -> anyhow::Result<()> {
    static RENDERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn render(
        path: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        RENDERS.fetch_add(1, Ordering::SeqCst);
        Ok(image::open(path)?.to_rgb8())
    }
    let directory = tempfile::tempdir()?;
    let path = edited_png(directory.path(), "1.png")?;
    let wanted = Wanted::default();
    let (tx, rx, _) = spawn_edited_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted.clone(),
        crate::app::shell::host::noop_wake(),
        render,
    );
    // Not rendered ahead in the background.
    tx.send(render_job(1, &path, true))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(30))?,
        EditResult::Skipped(PhotoId(1), 1)
    ));
    assert_eq!(RENDERS.load(Ordering::SeqCst), 0);
    tx.set_pace(Pace::Full);
    tx.send(render_job(1, &path, true))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(30))?,
        EditResult::Kept(PhotoId(1), 1)
    ));
    // Shown, it comes from the cache.
    wanted.lock().unwrap().insert(PhotoId(1));
    tx.send(render_job(1, &path, false))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(30))?,
        EditResult::Ready(PhotoId(1), 1, _)
    ));
    assert_eq!(RENDERS.load(Ordering::SeqCst), 1);
    // Asked ahead again, it is kept without a render.
    wanted.lock().unwrap().clear();
    tx.send(render_job(1, &path, true))?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(30))?,
        EditResult::Kept(PhotoId(1), 1)
    ));
    assert_eq!(RENDERS.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn thumbnails_are_made_side_by_side() -> anyhow::Result<()> {
    static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    // Ends once the other thumbnail is under way too.
    fn thumbnail(path: &Path) -> anyhow::Result<image::RgbImage> {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        until(|| RUNNING.load(Ordering::SeqCst) >= 2);
        Ok(image::open(path)?.to_rgb8())
    }
    let directory = tempfile::tempdir()?;
    let (tx, rx, _) = spawn_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        crate::app::shell::host::noop_wake(),
        thumbnail,
        ShownFiles::default(),
    );
    for name in ["1.png", "2.png"] {
        tx.try_send(edited_png(directory.path(), name)?.into())?;
    }
    for _ in 0..2 {
        assert!(rx.recv_timeout(Duration::from_secs(30))?.image.is_some());
    }
    Ok(())
}

#[test]
fn closing_cancels_the_edited_preview_under_way() -> anyhow::Result<()> {
    static STARTED: AtomicBool = AtomicBool::new(false);
    fn render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        cancel: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        STARTED.store(true, Ordering::Relaxed);
        // A render that only a cancel ends.
        while !cancel.is_cancelled() {
            std::thread::sleep(Duration::from_millis(1));
        }
        anyhow::bail!("Cancelled")
    }
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("photo.png");
    image::RgbImage::new(16, 16).save(&source)?;
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    let (tx, rx, thread) = spawn_edited_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted,
        crate::app::shell::host::noop_wake(),
        render,
    );
    let job = |ticket| EditJob::Render {
        id: PhotoId(1),
        ticket,
        path: source.clone(),
        copy: None,
        source: EditSource::saved(Recipe::default()),
        ahead: false,
        develop: false,
        display: Default::default(),
    };
    tx.send(job(0))?;
    let started = std::time::Instant::now();
    while !STARTED.load(Ordering::Relaxed) {
        assert!(started.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(1));
    }
    // Queued behind it, and never rendered.
    tx.send(job(1))?;
    tx.close();
    let stopping = crate::app::task::Stopping::new(Some(thread));
    let waited = crate::app::task::wait_for(vec![stopping], Duration::from_secs(20));
    assert_eq!(waited.detached, 0);
    assert!(matches!(
        rx.try_recv(),
        Ok(EditResult::Skipped(PhotoId(1), 0))
    ));
    assert!(rx.try_recv().is_err());
    Ok(())
}

/// A thumbnail asked for and no longer shown when a worker comes to it (the
/// grid moved on to another folder) is skipped, not made and not failed; one
/// still shown is made. Before the views have said what they show, every one
/// is made.
#[test]
fn thumbnails_no_longer_shown_are_skipped() -> anyhow::Result<()> {
    static MADE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    fn thumbnail(path: &Path) -> anyhow::Result<image::RgbImage> {
        MADE.lock().unwrap().push(path.to_path_buf());
        Ok(image::open(path)?.to_rgb8())
    }
    let directory = tempfile::tempdir()?;
    let [left, shown, first] = ["left.png", "shown.png", "first.png"]
        .map(|name| edited_png(directory.path(), name))
        .map(Result::unwrap);
    let wanted = ShownFiles::default();
    let (tx, rx, _) = spawn_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        crate::app::shell::host::noop_wake(),
        thumbnail,
        wanted.clone(),
    );
    // Nothing said yet: made.
    tx.try_send(first.into())?;
    let made = rx.recv_timeout(Duration::from_secs(30))?;
    assert!(made.image.is_some() && !made.skipped);
    *wanted.lock().unwrap() = Some([shown.clone()].into_iter().collect());
    tx.try_send(left.clone().into())?;
    tx.try_send(shown.clone().into())?;
    let mut results = [
        rx.recv_timeout(Duration::from_secs(30))?,
        rx.recv_timeout(Duration::from_secs(30))?,
    ];
    results.sort_by(|a, b| a.path.cmp(&b.path));
    let [skipped, made] = results;
    assert_eq!(skipped.path, left);
    assert!(skipped.skipped && skipped.image.is_none());
    assert_eq!(made.path, shown);
    assert!(made.image.is_some() && !made.skipped);
    assert!(!MADE.lock().unwrap().contains(&left));
    // A skipped thumbnail is neither done nor failed for the progress line.
    let mut progress = Progress::default();
    progress.queued();
    progress.finish(&skipped);
    assert!(progress.failed.is_empty());
    Ok(())
}

/// Only previews that show AI Denoise's result with Remove Chromatic Aberration name how
/// that renders. The others, which an offline photo couldn't make again, keep their tags.
#[test]
fn only_previews_of_ai_denoises_result_name_how_chromatic_aberration_renders() {
    use crate::model::panels::{Panel, PanelState};
    let shown = |r: &Recipe| {
        let source = EditSource::saved(r.clone());
        let family = source.tag();
        [PreviewAi::Plain, PreviewAi::Finished].map(|ai| {
            let tag = source.preview_tag_of(ai, "model");
            tag.strip_prefix(&family).unwrap().to_owned()
        })
    };
    let mut recipe = Recipe::default();
    recipe.ai_denoise.enabled = true;
    assert_eq!(shown(&recipe), ["-fit-noai", "-fit-ai-model"]);
    recipe.lens_ca = true;
    let ca = format!("-fit-ai-model-{}", crate::develop::ca_rendered_with_ai());
    assert_eq!(shown(&recipe), ["-fit-noai", ca.as_str()]);
    recipe.panels.set(Panel::LensCorrections, PanelState::Off);
    assert_eq!(shown(&recipe), ["-fit-noai", "-fit-ai-model"]);
}

/// An edit's preview is kept under one tag whether it comes from Develop or from
/// the catalog: with spots and masks or without, freshly saved or upgraded from a
/// catalog that held its profile inline.
#[test]
fn an_edit_has_one_preview_tag_from_develop_and_the_catalog() -> anyhow::Result<()> {
    use crate::catalog::upgrade_fixtures::{Earlier, inline};
    let profile = std::sync::Arc::new(
        crate::camera_profiles::CameraProfile::camera_matrix_default(
            &crate::camera_data::Metadata {
                cam_xyz: [[0.9, -0.2, 0.3], [-0.4, 1.2, 0.15], [-0.05, 0.1, 0.6]],
                ..Default::default()
            },
        )
        .unwrap()
        .with_test_srgb_look(),
    );
    let plain = Recipe {
        profile: Some(profile),
        exposure: 0.4,
        ..Default::default()
    };
    let mut masked = plain.clone();
    masked.masks.push(crate::model::masks::MaskGroup {
        components: vec![crate::model::masks::MaskComponent::new(
            crate::model::masks::MaskShape::Radial {
                center: [0.5, 0.5],
                radii: [0.2, 0.1],
                angle: 0.,
                feather: 0.5,
            },
        )],
        ..Default::default()
    });
    let develop = |r: &Recipe| EditSource::saved(r.clone()).tag();
    let catalog = |c: &crate::catalog::Catalog, id| -> anyhow::Result<String> {
        Ok(EditSource::of(c.preview_edit(id)?).unwrap().tag())
    };
    // Upgraded: stored inline by an earlier release.
    let mut f = Earlier::new(6, 2)?;
    f.set_edit(0, &plain)?;
    f.set_edit(1, &plain)?;
    let mut c = f.open()?;
    let upgraded: Recipe = serde_json::from_value(inline(&plain))?;
    assert_eq!(catalog(&c, f.photos[0].0)?, develop(&upgraded));
    // Freshly saved, with masks and without.
    for r in [&plain, &masked] {
        let (id, file) = &f.photos[1];
        c.save_edit(
            *id,
            file,
            &crate::storage::Identity::read(file)?,
            r,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
        assert_eq!(catalog(&c, *id)?, develop(r));
    }
    assert_ne!(develop(&plain), develop(&masked));
    Ok(())
}

/// Photo `id`'s preview of `path` with `source`, asked with `ticket`.
fn render_for(
    tx: &EditQueue,
    rx: &Receiver<EditResult>,
    id: PhotoId,
    path: &Path,
    source: &EditSource,
    ticket: u64,
) -> anyhow::Result<()> {
    tx.send(EditJob::Render {
        id,
        ticket,
        path: path.into(),
        copy: None,
        source: source.clone(),
        ahead: false,
        develop: false,
        display: Default::default(),
    })?;
    match rx.recv_timeout(Duration::from_secs(10))? {
        EditResult::Ready(got, t, _) if got == id && t == ticket => Ok(()),
        _ => anyhow::bail!("no preview"),
    }
}

/// Whether the cache at `previews` still holds `source`'s preview of `path`.
fn kept(previews: &Path, path: &Path, source: &EditSource) -> anyhow::Result<bool> {
    Ok(PreviewCache::open(previews)?
        .load_tagged(path, &source.preview_tag(PreviewAi::Off))?
        .is_some())
}

/// Saving edit after edit of one photo, each saved recipe rendering its own
/// preview, leaves the previews of the eight latest, not one per save.
#[test]
fn successive_edits_of_a_photo_keep_eight_previews() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("photo.png");
    image::RgbImage::new(16, 16).save(&path)?;
    let previews = directory.path().join("previews.sqlite3");
    let wanted = Wanted::default();
    wanted.lock().unwrap().extend([PhotoId(1), PhotoId(2)]);
    let (tx, rx, _) = spawn_edited_with(
        crate::catalog::preview_cache::Previews::new(previews.clone()),
        wanted,
        crate::app::shell::host::noop_wake(),
        plain,
    );
    let edits: Vec<EditSource> = (0..10)
        .map(|n| {
            EditSource::saved(Recipe {
                exposure: n as f32 / 10.,
                ..Recipe::default()
            })
        })
        .collect();
    for (n, edit) in edits.iter().enumerate() {
        render_for(&tx, &rx, PhotoId(1), &path, edit, n as u64)?;
    }
    let left = edits
        .iter()
        .map(|edit| kept(&previews, &path, edit))
        .collect::<anyhow::Result<Vec<_>>>()?;
    assert_eq!(left.iter().filter(|k| **k).count(), 8, "{left:?}");
    assert!(left[9], "the latest edit's preview");
    // A virtual copy's edit is kept beside the photo's.
    let copy = EditSource::saved(Recipe {
        contrast: 0.5,
        ..Recipe::default()
    });
    render_for(&tx, &rx, PhotoId(2), &path, &copy, 10)?;
    render_for(&tx, &rx, PhotoId(1), &path, &edits[9], 11)?;
    assert!(kept(&previews, &path, &copy)?);
    assert!(kept(&previews, &path, &edits[9])?);
    Ok(())
}

/// Edited previews are converted to the monitor profile the job captured
/// as they are answered; the cache keeps them as sRGB, so another profile, or
/// none, is served from it.
#[test]
fn edited_previews_are_converted_for_the_monitor_and_cached_as_srgb() -> anyhow::Result<()> {
    use crate::app::preferences::monitor::DisplayProfile;
    const RED: [u8; 3] = [200, 40, 30];
    fn render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        Ok(image::RgbImage::from_pixel(32, 24, image::Rgb(RED)))
    }
    let p3 = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("crates/rawmakase-decode/tests/data/monitor/display-p3-v4.icc");
    let mut expected = RED.to_vec();
    crate::color_management::display_transform(&p3, &mut expected)?;
    let close = |got: &image::RgbImage, want: &[u8]| {
        got.get_pixel(0, 0)
            .0
            .iter()
            .zip(want)
            .all(|(a, b)| a.abs_diff(*b) <= 1)
    };
    let directory = tempfile::tempdir()?;
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    let (tx, rx, _) = spawn_edited_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        wanted,
        crate::app::shell::host::noop_wake(),
        render,
    );
    let path = edited_png(directory.path(), "1.png")?;
    let job = |ticket, display: DisplayProfile| match render_job(1, &path, false) {
        EditJob::Render {
            id,
            path,
            copy,
            source,
            ahead,
            develop: false,
            ..
        } => EditJob::Render {
            id,
            ticket,
            path,
            copy,
            source,
            ahead,
            develop: false,
            display,
        },
        _ => unreachable!(),
    };
    let ready = |rx: &Receiver<EditResult>| match rx.recv_timeout(Duration::from_secs(30)).unwrap()
    {
        EditResult::Ready(_, ticket, image) => (ticket, image),
        EditResult::CacheError(e) => panic!("{e}"),
        _ => panic!("not ready"),
    };
    // Rendered, then from the cache: converted both times.
    for ticket in [1, 2] {
        tx.send(job(ticket, DisplayProfile::new(Some(p3.clone()))))?;
        let (got, image) = ready(&rx);
        assert_eq!(got, ticket);
        assert!(close(&image, &expected), "{:?}", image.get_pixel(0, 0));
    }
    // The cache holds sRGB: without a profile it is shown as it is.
    tx.send(job(3, DisplayProfile::default()))?;
    let (_, image) = ready(&rx);
    assert!(close(&image, &RED), "{:?}", image.get_pixel(0, 0));
    // A preview rendered elsewhere (Develop's) is converted too.
    tx.send(EditJob::Convert {
        id: PhotoId(1),
        ticket: 4,
        image: image::RgbImage::from_pixel(8, 8, image::Rgb(RED)),
        display: DisplayProfile::new(Some(p3)),
    })?;
    let (got, image) = ready(&rx);
    assert_eq!(got, 4);
    assert!(close(&image, &expected));
    Ok(())
}

/// The thumbnail workers convert to the profile each request captured and
/// say which, and keep the embedded preview in the cache as sRGB.
#[test]
fn thumbnails_are_converted_for_the_monitor_and_cached_as_srgb() -> anyhow::Result<()> {
    use crate::app::preferences::monitor::DisplayProfile;
    const RED: [u8; 3] = [200, 40, 30];
    fn thumbnail(_: &Path) -> anyhow::Result<image::RgbImage> {
        Ok(image::RgbImage::from_pixel(32, 24, image::Rgb(RED)))
    }
    let p3 = DisplayProfile::new(Some(
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("crates/rawmakase-decode/tests/data/monitor/display-p3-v4.icc"),
    ));
    let directory = tempfile::tempdir()?;
    let path = edited_png(directory.path(), "1.png")?;
    let (tx, rx, _) = spawn_with(
        crate::catalog::preview_cache::Previews::new(directory.path().join("previews.sqlite3")),
        crate::app::shell::host::noop_wake(),
        thumbnail,
        ShownFiles::default(),
    );
    let mut expected = image::RgbImage::from_pixel(1, 1, image::Rgb(RED));
    p3.convert(&mut expected);
    let expected = expected.get_pixel(0, 0).0;
    assert_ne!(expected, RED);
    for display in [p3.clone(), p3.clone(), DisplayProfile::default()] {
        tx.try_send(ThumbJob::new(path.clone(), display.clone()))?;
        let result = rx.recv_timeout(Duration::from_secs(10))?;
        assert_eq!(result.display, display);
        let got = result.image.unwrap().get_pixel(0, 0).0;
        let want = if display.converts() { expected } else { RED };
        assert!(
            got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1),
            "{got:?} is not {want:?}"
        );
    }
    Ok(())
}

/// The preview status line for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]),
/// right-aligned as the status row draws it: photos developed in place of an
/// embedded preview their files cannot give, alone and beside edited previews;
/// all of them shown (nothing to say); and one that could not be developed.
#[test]
fn shots_of_the_preview_status_line() {
    let unavailable = || {
        let mut progress = Progress::default();
        progress.not_developed(Path::new("/photos/scan.dng"));
        progress
    };
    let preparing = || Progress {
        total: 420,
        completed: 120,
        ..Default::default()
    };
    let states = [
        ("preview-status-developing", Progress::default(), 0, 1, None),
        (
            "preview-status-developing-and-edited",
            Progress::default(),
            2,
            3,
            None,
        ),
        ("preview-status-developed", Progress::default(), 0, 0, None),
        ("preview-status-unavailable", unavailable(), 0, 0, None),
        (
            "preview-status-checking-folders",
            Progress::default(),
            0,
            0,
            Some((87, 420)),
        ),
        (
            "preview-status-checking-and-preparing",
            preparing(),
            0,
            0,
            Some((87, 420)),
        ),
    ];
    for (name, progress, edits, developing, checking) in states {
        crate::app::ui::shots::shot(
            name,
            egui::Vec2::new(560., 28.),
            |_, _| {},
            |_, ctx| {
                crate::app::ui::shots::panel(ctx, 540., |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if progress.active() || edits > 0 || developing > 0 || checking.is_some() {
                            super::progress_ui::show(
                                &progress, ui, edits, false, developing, checking,
                            );
                        }
                    });
                });
            },
        );
    }
}

/// A converted negative's previews are made again once its conversion renders
/// differently ([`crate::develop::negatives_rendered`]); an edit without one keeps
/// its tag, so its previews aren't made again. The review's case: 0.10.0's previews
/// of a negative, without the black point, were shown in the Library under the same
/// tag as before; and so were those of the rendering before the print, through the
/// profile's tone curve, and those of the print before its toe and upper lift.
#[test]
fn a_converted_negatives_previews_follow_its_rendering() -> anyhow::Result<()> {
    use std::hash::{Hash, Hasher};
    // The tag as it was before the conversion's rendering was part of it, and with an
    // earlier rendering `rendered`.
    let at = |r: &Recipe, rendered: Option<&str>| {
        let mut identity = std::collections::hash_map::DefaultHasher::new();
        crate::model::stored_recipe::to_text(r).hash(&mut identity);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("stored recipe", identity.finish()).hash(&mut h);
        if let Some(rendered) = rendered {
            rendered.hash(&mut h);
        }
        crate::raw::developed().hash(&mut h);
        format!("edit-{:016x}", h.finish())
    };
    let before = |r: &Recipe| at(r, None);
    let plain = Recipe {
        exposure: 0.4,
        ..Default::default()
    };
    let negative = Recipe {
        negative: Some(crate::model::negative::NegativeConversion::new(
            crate::model::negative::FilmType::Colour,
        )),
        ..plain.clone()
    };
    assert_eq!(EditSource::saved(plain.clone()).tag(), before(&plain));
    assert_ne!(EditSource::saved(negative.clone()).tag(), before(&negative));
    assert_eq!(
        EditSource::saved(negative.clone()).tag(),
        at(&negative, Some(crate::develop::negatives_rendered()))
    );
    // A thumbnail kept by the rendering before the print (#1477's), or by the print
    // before its toe and upper lift (0.11.0's), isn't found, in a preview cache as in
    // name; a photo without a conversion finds its own.
    let image = image::RgbImage::new(4, 3);
    for rendered in ["rawmakase-negative 2", "rawmakase-negative 3"] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("scan.dng");
        std::fs::write(&path, b"scan")?;
        let stamp = Stamp::read(&path)?;
        let mut cache = PreviewCache::open(&dir.path().join("previews.sqlite3"))?;
        for (r, kept) in [(&plain, true), (&negative, false)] {
            let earlier = if r.negative.is_some() {
                at(r, Some(rendered))
            } else {
                before(r)
            };
            cache.store_tagged(&path, &earlier, &format!("{earlier}-fit"), &stamp, &image)?;
            let now = EditSource::saved(r.clone()).preview_tag(PreviewAi::Off);
            assert_eq!(
                cache.load_tagged(&path, &now)?.is_some(),
                kept,
                "{rendered}: {now}"
            );
        }
    }
    Ok(())
}

/// An edit with Infrared Dust Removal on carries how it renders
/// ([`crate::develop::retouch::infrared::rendered`]) in its tag, so its previews are
/// made again when it changes; with it off the tag is the one it had.
#[test]
fn previews_of_an_edit_removing_infrared_dust_follow_its_rendering() {
    use std::hash::{Hash, Hasher};
    let at = |r: &Recipe, rendered: Option<&str>| {
        let mut identity = std::collections::hash_map::DefaultHasher::new();
        crate::model::stored_recipe::to_text(r).hash(&mut identity);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("stored recipe", identity.finish()).hash(&mut h);
        if let Some(rendered) = rendered {
            rendered.hash(&mut h);
        }
        crate::raw::developed().hash(&mut h);
        format!("edit-{:016x}", h.finish())
    };
    let dust = |enabled| Recipe {
        exposure: 0.4,
        infrared_dust: crate::model::infrared_dust::InfraredDust::new(enabled, 60.),
        ..Default::default()
    };
    assert_eq!(EditSource::saved(dust(false)).tag(), at(&dust(false), None));
    assert_eq!(
        EditSource::saved(dust(true)).tag(),
        at(
            &dust(true),
            Some(crate::develop::retouch::infrared::rendered())
        )
    );
}

/// Toggling the SDR rendition preference changes the preview cache tag for HDR edits
/// (saved HDR recipes and Lightroom XMP edits with `HDREditMode="1"`), while leaving
/// ordinary SDR edits bit-identical so they are never invalidated.
#[test]
fn hdr_sdr_rendition_invalidates_only_hdr_edits() {
    use crate::model::hdr::SdrRenditionMode;

    let sdr_recipe = Recipe {
        exposure: 0.5,
        ..Default::default()
    };
    let mut hdr_recipe = sdr_recipe.clone();
    hdr_recipe.hdr.enabled = true;

    let sdr_off =
        EditSource::saved(sdr_recipe.clone()).with_sdr_rendition(SdrRenditionMode::HdrOff);
    let sdr_cr = EditSource::saved(sdr_recipe).with_sdr_rendition(SdrRenditionMode::CameraRaw);
    assert_eq!(
        sdr_off.tag(),
        sdr_cr.tag(),
        "ordinary SDR edits must keep the same preview cache key"
    );

    let hdr_off =
        EditSource::saved(hdr_recipe.clone()).with_sdr_rendition(SdrRenditionMode::HdrOff);
    let hdr_cr = EditSource::saved(hdr_recipe).with_sdr_rendition(SdrRenditionMode::CameraRaw);
    assert_ne!(
        hdr_off.tag(),
        hdr_cr.tag(),
        "HDR edits must invalidate cached previews when sdr_rendition changes"
    );

    let lr_sdr =
        r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:Exposure2012="+0.50"/></rdf:RDF></x:xmpmeta>"#;
    let lr_hdr = r#"<x:xmpmeta><rdf:RDF><rdf:Description crs:HDREditMode="1" crs:Exposure2012="+0.50"/></rdf:RDF></x:xmpmeta>"#;
    let lr_sdr_off = EditSource::Lightroom(lr_sdr.into(), None, SdrRenditionMode::HdrOff);
    let lr_sdr_cr = EditSource::Lightroom(lr_sdr.into(), None, SdrRenditionMode::CameraRaw);
    assert_eq!(lr_sdr_off.tag(), lr_sdr_cr.tag());

    let lr_hdr_off = EditSource::Lightroom(lr_hdr.into(), None, SdrRenditionMode::HdrOff);
    let lr_hdr_cr = EditSource::Lightroom(lr_hdr.into(), None, SdrRenditionMode::CameraRaw);
    assert_ne!(lr_hdr_off.tag(), lr_hdr_cr.tag());

    // XML child-element form (<crs:HDREditMode>1</crs:HDREditMode>) is also detected.
    let lr_elem_hdr = r#"<x:xmpmeta><rdf:RDF><rdf:Description><crs:HDREditMode>1</crs:HDREditMode></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let lr_elem_sdr = r#"<x:xmpmeta><rdf:RDF><rdf:Description><crs:HDREditMode>0</crs:HDREditMode></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    assert_ne!(
        EditSource::Lightroom(lr_elem_hdr.into(), None, SdrRenditionMode::HdrOff).tag(),
        EditSource::Lightroom(lr_elem_hdr.into(), None, SdrRenditionMode::CameraRaw).tag(),
        "XML child-element HDREditMode=1 must invalidate on sdr_rendition change"
    );
    assert_eq!(
        EditSource::Lightroom(lr_elem_sdr.into(), None, SdrRenditionMode::HdrOff).tag(),
        EditSource::Lightroom(lr_elem_sdr.into(), None, SdrRenditionMode::CameraRaw).tag(),
        "XML child-element HDREditMode=0 must keep identical cache tag"
    );

    // JSON/Lua unicode-escaped quoted values (`HDREditMode = "\u0031"`) are decoded.
    let lr_esc_hdr = r#"s = { HDREditMode = "\u0031", Exposure2012 = 1.0 }"#;
    let lr_esc_sdr = r#"s = { HDREditMode = "\u0030", Exposure2012 = 1.0 }"#;
    assert_ne!(
        EditSource::Lightroom(lr_esc_hdr.into(), None, SdrRenditionMode::HdrOff).tag(),
        EditSource::Lightroom(lr_esc_hdr.into(), None, SdrRenditionMode::CameraRaw).tag(),
        "quoted unicode-escaped HDREditMode=\\u0031 must invalidate on sdr_rendition change"
    );
    assert_eq!(
        EditSource::Lightroom(lr_esc_sdr.into(), None, SdrRenditionMode::HdrOff).tag(),
        EditSource::Lightroom(lr_esc_sdr.into(), None, SdrRenditionMode::CameraRaw).tag(),
        "quoted unicode-escaped HDREditMode=\\u0030 must keep identical cache tag"
    );

    // Picture-style preset defaults invalidate HDR-capable defaults even when camera_overrides is false.
    let mut style_defaults = crate::raw_defaults::RawDefaults::default();
    assert!(!style_defaults.camera_overrides);
    style_defaults.set_style(
        "Fujifilm X-T5",
        "Acros",
        crate::raw_defaults::DefaultChoice::Preset {
            id: "hdr-preset".into(),
            name: "HDR Preset".into(),
        },
    );
    let develop = std::sync::Arc::new(crate::raw_defaults::DevelopDefaults::with_presets(
        style_defaults,
        |_| None,
    ));
    let def_off = EditSource::Defaults(
        PreviewDefaults {
            develop: develop.clone(),
            profiles: "".into(),
            sdr_rendition: SdrRenditionMode::HdrOff,
        },
        None,
    );
    let def_cr = EditSource::Defaults(
        PreviewDefaults {
            develop,
            profiles: "".into(),
            sdr_rendition: SdrRenditionMode::CameraRaw,
        },
        None,
    );
    assert_ne!(
        def_off.tag(),
        def_cr.tag(),
        "picture-style preset default must vary cache tag with sdr_rendition even when camera_overrides is off"
    );
}
