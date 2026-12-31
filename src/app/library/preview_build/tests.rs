use super::*;
use crate::app::testing::editor_with_catalog;
use rawmakase_cancel::Cancel;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Every render the test renderer was asked for, by file.
static RENDERED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// "slow" renders that have started, and those let go.
static STARTED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static RELEASED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Renders by the file's name: "panic…" panics, "fail…" fails, "slow…" waits
/// until released or cancelled, "edited…" resolves its edit first as a build does;
/// anything else is a small solid image.
fn test_render(
    item: &Item,
    _: &ExportBackend,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    RENDERED.lock().unwrap().push(item.path.clone());
    let name = item.path.file_name().unwrap().to_string_lossy().to_string();
    if name.starts_with("panic") {
        panic!("test panic");
    }
    anyhow::ensure!(!name.starts_with("fail"), "test failure");
    if name.starts_with("edited") {
        item_recipe(item, &Metadata::default(), &[])?;
    }
    if name.starts_with("slow") {
        STARTED.lock().unwrap().push(item.path.clone());
        // Wait until this test releases the file or cancels the build. A clock
        // limit stored the preview when the test thread was slow to cancel.
        while !released(&item.path) {
            anyhow::ensure!(!cancel.is_cancelled(), "Cancelled");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    Ok(image::RgbImage::from_pixel(
        64,
        32,
        image::Rgb([200, 120, 60]),
    ))
}
fn released(path: &Path) -> bool {
    RELEASED
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|r| r.contains(path))
}
fn release(path: &Path) {
    RELEASED
        .lock()
        .unwrap()
        .get_or_insert_with(HashSet::new)
        .insert(path.to_path_buf());
}
fn renders_of(path: &Path) -> usize {
    RENDERED
        .lock()
        .unwrap()
        .iter()
        .filter(|p| *p == path)
        .count()
}
/// Holds the file's builds again until it is released.
fn hold(path: &Path) {
    if let Some(released) = RELEASED.lock().unwrap().as_mut() {
        released.remove(path);
    }
}
/// Waits until `n` builds of the file have started.
fn wait_starts(path: &Path, n: usize) {
    let until = Instant::now() + Duration::from_secs(10);
    while STARTED
        .lock()
        .unwrap()
        .iter()
        .filter(|p| *p == path)
        .count()
        < n
    {
        assert!(Instant::now() < until, "the build never started");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn wait_started(path: &Path) {
    let until = Instant::now() + Duration::from_secs(10);
    while !STARTED.lock().unwrap().iter().any(|p| p == path) {
        assert!(Instant::now() < until, "the build never started");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// An editor whose builds go to a cache in its own folder, rendered by `test_render`.
fn editor(names: &[&str]) -> (tempfile::TempDir, Editor, Vec<PhotoId>, PathBuf) {
    let (dir, mut e, ids) = editor_with_catalog(names).unwrap();
    let cache = dir.path().join("previews.sqlite3");
    e.core.preview_builds = PreviewBuilds::for_tests(
        crate::catalog::preview_cache::Previews::new(cache.clone()),
        test_render,
    );
    (dir, e, ids, cache)
}
fn path_of(e: &Editor, id: PhotoId) -> PathBuf {
    e.core
        .library
        .as_ref()
        .unwrap()
        .photo(id)
        .unwrap()
        .path
        .clone()
}
/// Polls until every build asked for has ended.
fn settle(e: &mut Editor) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        e.poll_preview_builds();
        if !e
            .core
            .preview_builds
            .progress()
            .is_some_and(|p| p.running())
        {
            // The last result may still be on its way.
            std::thread::sleep(Duration::from_millis(5));
            e.poll_preview_builds();
            return;
        }
        assert!(Instant::now() < until, "builds never ended");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn identity_of(e: &Editor, id: PhotoId) -> String {
    let record = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .edit_record(id)
        .unwrap();
    identity(
        &record,
        e.core.raw_defaults(),
        e.core.profile_library(),
        e.core.session.demosaic,
    )
}
fn fresh(cache: &Path, e: &Editor, id: PhotoId) -> bool {
    PreviewCache::open(cache)
        .unwrap()
        .sized_fresh(
            &path_of(e, id),
            &identity_of(e, id),
            PreviewKind::Standard,
            DEFAULT_STANDARD_SIZE,
        )
        .unwrap()
}
fn save_edit(e: &mut Editor, id: PhotoId, exposure: f32) {
    let path = path_of(e, id);
    let recipe = Recipe {
        exposure,
        ..Default::default()
    };
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .save_edit(
            id,
            &path,
            &crate::storage::Identity::read(&path).unwrap(),
            &recipe,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )
        .unwrap();
}

#[test]
fn only_stale_raws_and_edited_files_of_the_selection_are_built() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW", "c.JPG", "d.ARW", "e.JPG"]);
    let [a, b, c, d, edited] = ids[..] else {
        panic!("five photos")
    };
    e.build_previews(&[a], PreviewKind::Standard).unwrap();
    settle(&mut e);
    assert!(fresh(&cache, &e, a));
    std::fs::remove_file(path_of(&e, d)).unwrap();
    let library = e.core.library.as_mut().unwrap();
    library.check_files();
    library.wait_for_availability();
    save_edit(&mut e, edited, 1.);
    let queued = e
        .build_previews(&[a, b, c, d, edited], PreviewKind::Standard)
        .unwrap();
    // The unedited JPEG (its file is its preview) and the offline RAW are skipped;
    // the fresh one costs nothing; the edited JPEG is built with its edit.
    assert_eq!(
        queued,
        Queued {
            queued: 3,
            skipped: 2
        }
    );
    settle(&mut e);
    assert_eq!(renders_of(&path_of(&e, a)), 1);
    assert_eq!(renders_of(&path_of(&e, b)), 1);
    assert_eq!(renders_of(&path_of(&e, c)), 0);
    assert_eq!(renders_of(&path_of(&e, edited)), 1);
    assert!(fresh(&cache, &e, b));
    assert!(fresh(&cache, &e, edited));
    let progress = e.core.preview_builds.progress().unwrap();
    assert_eq!((progress.done, progress.total), (3, 3));
    assert!(progress.failed.is_empty());
}

#[test]
fn build_previews_uses_known_availability_without_stat_on_ui_thread() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    e.core.library.as_mut().unwrap().wait_for_availability();
    // Remove the file without refreshing availability: build_previews must not
    // call synchronous `stat` (`path.is_file()`) on the UI thread; the worker
    // reports the missing file as that photo's failure instead.
    std::fs::remove_file(path_of(&e, ids[1])).unwrap();
    let queued = e.build_previews(&ids, PreviewKind::Standard).unwrap();
    assert_eq!(
        queued,
        Queued {
            queued: 2,
            skipped: 0
        }
    );
    settle(&mut e);
    assert!(fresh(&cache, &e, ids[0]));
    let progress = e.core.preview_builds.progress().unwrap();
    assert_eq!(progress.failed.len(), 1);
    assert_eq!(progress.failed[0].0, "b.ARW");
    // Once background availability notices it is offline, build_previews skips it.
    let library = e.core.library.as_mut().unwrap();
    library.check_files();
    library.wait_for_availability();
    let queued = e.build_previews(&ids, PreviewKind::Standard).unwrap();
    assert_eq!(
        queued,
        Queued {
            queued: 1,
            skipped: 1
        }
    );
}

#[test]
fn a_replaced_raw_with_a_saved_edit_fails_as_protected_and_stores_nothing() {
    let (_dir, mut e, ids, cache) = editor(&["edited.ARW"]);
    save_edit(&mut e, ids[0], 1.);
    std::fs::write(path_of(&e, ids[0]), b"another photo, same name").unwrap();
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    settle(&mut e);
    let progress = e.core.preview_builds.progress().unwrap();
    assert_eq!(progress.failed.len(), 1);
    assert!(progress.failed[0].1.contains("protected"), "{progress:?}");
    assert!(!fresh(&cache, &e, ids[0]));
}

#[test]
fn a_failure_or_a_panic_fails_one_photo_and_the_next_still_builds() {
    let (_dir, mut e, ids, cache) = editor(&["fail.ARW", "good.ARW", "panic.ARW"]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    settle(&mut e);
    let progress = e.core.preview_builds.progress().unwrap();
    let mut failed: Vec<&str> = progress.failed.iter().map(|(n, _)| n.as_str()).collect();
    failed.sort();
    assert_eq!(failed, ["fail.ARW", "panic.ARW"]);
    let good = ids
        .iter()
        .copied()
        .find(|id| path_of(&e, *id).ends_with("good.ARW"))
        .unwrap();
    assert!(fresh(&cache, &e, good));
    // The worker carries on after the panic.
    let again = ids
        .iter()
        .copied()
        .find(|id| path_of(&e, *id).ends_with("fail.ARW"))
        .unwrap();
    e.build_previews(&[again], PreviewKind::Standard).unwrap();
    settle(&mut e);
    assert_eq!(e.core.preview_builds.progress().unwrap().failed.len(), 1);
}

#[test]
fn cancel_during_a_render_stores_nothing_and_drops_the_rest() {
    let (_dir, mut e, ids, cache) = editor(&["slow-cancel.ARW", "z-after.ARW"]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    wait_started(&path_of(&e, ids[0]));
    e.core.preview_builds.builder.as_ref().unwrap().cancel();
    settle(&mut e);
    assert!(!fresh(&cache, &e, ids[0]));
    assert_eq!(renders_of(&path_of(&e, ids[1])), 0);
    assert!(e.core.preview_builds.progress().unwrap().failed.is_empty());
}

#[test]
fn a_cancel_seen_after_the_render_still_stores_nothing() {
    // The build's flag, which the render sets as it finishes, as a cancel arriving
    // then would.
    static CANCEL: AtomicBool = AtomicBool::new(false);
    fn cancels(_: &Item, _: &ExportBackend, _: Cancel<'_>) -> anyhow::Result<image::RgbImage> {
        CANCEL.store(true, Ordering::Relaxed);
        Ok(image::RgbImage::new(8, 8))
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.ARW");
    std::fs::write(&path, b"raw").unwrap();
    let mut cache = PreviewCache::open(&dir.path().join("previews.sqlite3")).unwrap();
    let item = Item {
        catalog: CatalogLocation::File(dir.path().join("c.rawmakase")),
        photo: PhotoId(1),
        name: "photo.ARW".into(),
        path: path.clone(),
        record: EditRecord::default(),
        defaults: Default::default(),
        libraries: crate::libraries::Libraries {
            profiles: crate::camera_profiles::ProfileLibrary::none(),
            ..Default::default()
        },
        demosaic: Demosaic::default(),
        decode_cache: crate::decode_cache::DecodeCache::none(),
        identity: "a".into(),
        kind: PreviewKind::Standard,
        edge: 2048,
        ticket: None,
        asked: true,
        filters: None,
        sdr_rendition: Default::default(),
    };
    let outcome = build_one(
        &item,
        Some(&mut cache),
        cancels,
        &ExportBackend::cpu_only(),
        Cancel::new(&CANCEL),
    );
    assert!(matches!(outcome, Outcome::Cancelled));
    assert!(
        !cache
            .sized_fresh(&path, "a", PreviewKind::Standard, 2048)
            .unwrap()
    );
}

#[test]
fn another_catalog_cancels_the_build_and_drops_its_result() {
    let (_dir, mut e, ids, cache) = editor(&["slow-switch.ARW"]);
    let path = path_of(&e, ids[0]);
    let identity = identity_of(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    wait_started(&path);
    let (_other_dir, other, _) = editor_with_catalog(&["x.ARW"]).unwrap();
    e.core.library = other.core.library;
    settle(&mut e);
    assert!(
        !PreviewCache::open(&cache)
            .unwrap()
            .sized_fresh(&path, &identity, PreviewKind::Standard, 2048)
            .unwrap()
    );
}

/// The grid's texture for the photo, by id, to tell which image it shows.
fn shown(e: &Editor, id: PhotoId) -> Option<egui::TextureId> {
    e.library_host_ref().unwrap().thumbnail(id).map(|t| t.id())
}
/// A photo with a saved edit that the grid shows rendered by Develop.
fn edited_in_grid(e: &mut Editor, id: PhotoId) {
    save_edit(e, id, 0.5);
    let ctx = e.context.clone();
    let library = e.core.library.as_mut().unwrap();
    let rendered = crate::storage::Identity::read(&library.photo(id).unwrap().path).ok();
    library.update_edited(
        id,
        rendered
            .as_ref()
            .map(crate::app::library::RenderedFrom::Original),
        crate::app::library::PreviewAi::Off,
        image::RgbImage::new(4, 4),
        &Default::default(),
    );
    e.library_host().unwrap().sync_textures(&ctx);
}

#[test]
fn a_build_shows_in_the_grid_while_it_is_the_latest() {
    let (_dir, mut e, ids, _) = editor(&["photo.ARW"]);
    edited_in_grid(&mut e, ids[0]);
    let before = shown(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    settle(&mut e);
    assert_ne!(shown(&e, ids[0]), before);
}

#[test]
fn a_render_by_develop_during_the_build_wins_over_it() {
    let (_dir, mut e, ids, _) = editor(&["slow-develop.ARW"]);
    edited_in_grid(&mut e, ids[0]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    let path = path_of(&e, ids[0]);
    wait_started(&path);
    // Develop renders the photo again: a newer ticket.
    edited_in_grid(&mut e, ids[0]);
    let newer = shown(&e, ids[0]);
    release(&path);
    settle(&mut e);
    assert_eq!(shown(&e, ids[0]), newer);
}

#[test]
fn an_edit_saved_during_the_build_keeps_the_build_off_the_grid() {
    let (_dir, mut e, ids, _) = editor(&["slow-edit.ARW"]);
    edited_in_grid(&mut e, ids[0]);
    let before = shown(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    let path = path_of(&e, ids[0]);
    wait_started(&path);
    // Saved by Sync, say: the ticket stays, the edit does not.
    save_edit(&mut e, ids[0], 2.);
    release(&path);
    settle(&mut e);
    assert_eq!(shown(&e, ids[0]), before);
}

#[test]
fn a_removed_copy_takes_its_requests_and_waiting_builds_along() {
    let (_dir, mut e, ids, cache) = editor(&["slow-copy.ARW"]);
    let master = ids[0];
    let copy = e
        .core
        .library
        .as_mut()
        .unwrap()
        .create_virtual_copy(master)
        .unwrap()
        .value;
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    let path = path_of(&e, master);
    // The master builds first, so the copy is still waiting when it goes.
    e.build_previews(&[master, copy], PreviewKind::Standard)
        .unwrap();
    wait_started(&path);
    e.remove_virtual_copy(copy);
    release(&path);
    settle(&mut e);
    assert_eq!(renders_of(&path), 1);
    let cache = PreviewCache::open(&cache).unwrap();
    assert!(
        cache
            .has_intent(&catalog, master, &path, PreviewKind::Standard)
            .unwrap()
    );
    assert!(
        !cache
            .has_intent(&catalog, copy, &path, PreviewKind::Standard)
            .unwrap()
    );
    // A new copy given the removed one's id starts without its request.
    let again = e
        .core
        .library
        .as_mut()
        .unwrap()
        .create_virtual_copy(master)
        .unwrap()
        .value;
    assert!(
        !cache
            .has_intent(&catalog, again, &path, PreviewKind::Standard)
            .unwrap()
    );
}

#[test]
fn discarding_drops_rows_and_requests_of_every_kind() {
    let (_dir, mut e, ids, cache) = editor(&["photo.ARW"]);
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    settle(&mut e);
    assert!(fresh(&cache, &e, ids[0]));
    e.discard_previews(&ids, &PreviewKind::ALL);
    // Upkeep runs on the worker.
    let until = Instant::now() + Duration::from_secs(10);
    while fresh(&cache, &e, ids[0]) {
        assert!(Instant::now() < until, "never discarded");
        std::thread::sleep(Duration::from_millis(5));
    }
    let path = path_of(&e, ids[0]);
    let cache = PreviewCache::open(&cache).unwrap();
    assert!(
        !cache
            .has_intent(&catalog, ids[0], &path, PreviewKind::Standard)
            .unwrap()
    );
}

/// A preview stored before RAWmakase developed photos with its own decoders
/// (LibRaw's decoding: an identity that named no decoder), or by an earlier
/// version of them (`raw::developed`), is not used: the lookup misses its row,
/// so the preview is built again.
#[test]
fn previews_developed_by_an_earlier_decoder_are_refused() {
    let defaults = DevelopDefaults::default();
    // The identity as earlier releases computed it: before the switch without a
    // decoder, after it with the decoder they named.
    let earlier = |record: &EditRecord, decoder: Option<&str>| {
        let mut h = DefaultHasher::new();
        "preview-identity-1".hash(&mut h);
        record.recipe.hash(&mut h);
        record.local.hash(&mut h);
        record.lightroom().hash(&mut h);
        if record.recipe.is_none() && record.lightroom().is_none() {
            format!("{defaults:?}").hash(&mut h);
            rawmakase_export::build_info::SOFTWARE.hash(&mut h);
        }
        "Rawmakase".hash(&mut h);
        if let Some(decoder) = decoder {
            decoder.to_string().hash(&mut h);
        }
        format!("{:016x}", h.finish())
    };
    let saved = EditRecord {
        recipe: Some("{\"exposure\":1}".into()),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("photo.ARW");
    std::fs::write(&photo, b"raw").unwrap();
    let stamp = crate::catalog::preview_cache::Stamp::read(&photo).unwrap();
    let mut cache = PreviewCache::open(&dir.path().join("previews.db")).unwrap();
    let image = image::RgbImage::from_pixel(64, 32, image::Rgb([200, 120, 60]));
    let decoders = [None, Some("rawmakase-raw 1")];
    for (record, decoder) in [EditRecord::default(), saved]
        .into_iter()
        .flat_map(|record| decoders.map(|decoder| (record.clone(), decoder)))
    {
        let old = earlier(&record, decoder);
        assert_ne!(old, identity(&record, &defaults, "", Demosaic::Rawmakase));
        cache
            .store_sized(&photo, &old, PreviewKind::Standard, &stamp, 1024, &image)
            .unwrap();
        assert!(
            cache
                .sized_fresh(&photo, &old, PreviewKind::Standard, 1024)
                .unwrap()
        );
        let now = identity(&record, &defaults, "", Demosaic::Rawmakase);
        assert!(
            !cache
                .sized_fresh(&photo, &now, PreviewKind::Standard, 1024)
                .unwrap()
        );
        assert!(
            cache
                .load_sized(&photo, &now, PreviewKind::Standard)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn identity_follows_the_edit_the_defaults_and_the_demosaic() {
    let defaults = DevelopDefaults::default();
    let none = EditRecord::default();
    let saved = EditRecord {
        recipe: Some("{\"exposure\":1}".into()),
        ..Default::default()
    };
    let base = identity(&none, &defaults, "", Demosaic::Rawmakase);
    assert_eq!(base, identity(&none, &defaults, "", Demosaic::Rawmakase));
    assert_ne!(base, identity(&saved, &defaults, "", Demosaic::Rawmakase));
    let local = EditRecord {
        local: Some("[]".into()),
        ..saved.clone()
    };
    assert_ne!(
        identity(&saved, &defaults, "", Demosaic::Rawmakase),
        identity(&local, &defaults, "", Demosaic::Rawmakase)
    );
    let lightroom = EditRecord {
        lightroom: Some("s = {}".into()),
        ..Default::default()
    };
    assert_ne!(
        base,
        identity(&lightroom, &defaults, "", Demosaic::Rawmakase)
    );
    // Only a photo without an edit develops with the raw defaults.
    let other = DevelopDefaults::load(crate::raw_defaults::RawDefaults {
        master: crate::raw_defaults::DefaultChoice::CameraSettings,
        ..Default::default()
    });
    assert_ne!(base, identity(&none, &other, "", Demosaic::Rawmakase));
    assert_eq!(
        identity(&saved, &defaults, "", Demosaic::Rawmakase),
        identity(&saved, &other, "", Demosaic::Rawmakase)
    );
    // Optical raw defaults also change an unedited photo's preview identity
    // independently, without affecting saved edits.
    let with_lens = DevelopDefaults::load(crate::raw_defaults::RawDefaults {
        lens_profile_corrections: true,
        ..Default::default()
    });
    let with_ca = DevelopDefaults::load(crate::raw_defaults::RawDefaults {
        remove_chromatic_aberration: true,
        ..Default::default()
    });
    let with_both = DevelopDefaults::load(crate::raw_defaults::RawDefaults {
        lens_profile_corrections: true,
        remove_chromatic_aberration: true,
        ..Default::default()
    });
    let ids: std::collections::HashSet<_> = [&defaults, &with_lens, &with_ca, &with_both]
        .into_iter()
        .map(|d| identity(&none, d, "", Demosaic::Rawmakase))
        .collect();
    assert_eq!(ids.len(), 4);
    assert_eq!(
        identity(&saved, &defaults, "", Demosaic::Rawmakase),
        identity(&saved, &with_both, "", Demosaic::Rawmakase)
    );
    // Importing or removing any profile (another library fingerprint) changes an
    // unedited photo's preview, never an edited one's.
    assert_ne!(
        base,
        identity(&none, &defaults, "imported", Demosaic::Rawmakase)
    );
    assert_eq!(
        identity(&saved, &defaults, "", Demosaic::Rawmakase),
        identity(&saved, &defaults, "imported", Demosaic::Rawmakase)
    );
}

#[test]
fn the_full_decode_is_used_when_the_half_size_one_falls_short() {
    let m = Metadata {
        width: 6000,
        height: 4000,
        ..Default::default()
    };
    let whole = Recipe::default();
    assert!(!needs_full(&whole, &m, 2048));
    assert!(needs_full(&whole, &m, 0));
    let cropped = Recipe {
        crop: [0.25, 0.25, 0.75, 0.75],
        ..Default::default()
    };
    assert!(needs_full(&cropped, &m, 2048));
    assert!(!needs_full(&cropped, &m, 1440));
    let mut upright = Recipe::default();
    upright.upright.mode = crate::model::transform::UprightMode::Auto;
    assert!(upright.upright.needs_analysis());
    assert!(needs_full(&upright, &m, 1440));
}

fn synthetic(width: u32, height: u32) -> crate::camera_data::CameraImage {
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            // Slanted bars, for Upright to find lines in.
            let v = if (x + y / 3) % 12 < 6 { 0.6 } else { 0.1 };
            [v, v, v]
        })
        .collect();
    crate::camera_data::CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels,
        metadata: Metadata {
            width,
            height,
            wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}

#[test]
fn upright_is_completed_before_rendering() {
    let image = synthetic(96, 64);
    let mut recipe = Recipe::default();
    recipe.upright.mode = crate::model::transform::UprightMode::Auto;
    let out = develop(
        &mut recipe,
        &image,
        48,
        &ExportBackend::cpu_only(),
        Cancel::NEVER,
    )
    .unwrap();
    assert!(!recipe.upright.needs_analysis());
    assert!(out.width().max(out.height()) <= 48);
}

#[test]
fn a_real_render_stops_once_cancelled() {
    let image = synthetic(96, 64);
    let mut recipe = Recipe::default();
    let (backend, cancelled) = (ExportBackend::cpu_only(), AtomicBool::new(true));
    let out = develop(&mut recipe, &image, 48, &backend, Cancel::new(&cancelled));
    assert!(out.is_err());
}

/// A colorful photo with an identity camera matrix, and an edit resolved with its
/// default profile, which the GPU export backend takes.
fn profiled(width: u32, height: u32) -> (crate::camera_data::CameraImage, Recipe) {
    let identity = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let metadata = Metadata {
        width,
        height,
        wb: [1.05, 1., 0.96],
        daylight_wb: [1.05, 1., 0.96],
        matrix: identity,
        cam_xyz: identity,
        ..Default::default()
    };
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
            let bar = if (x / 11 + y / 13) % 2 == 0 { 0.08 } else { 0. };
            [
                (0.04 + 0.55 * fx + bar).min(0.95),
                (0.06 + 0.65 * fy + bar).min(0.95),
                (0.05 + 0.5 * (1. - fx) * (0.4 + 0.6 * fy)).min(0.95),
            ]
        })
        .collect();
    let profile = crate::camera_profiles::CameraProfile::camera_matrix_default(&metadata)
        .expect("a default profile");
    let image = crate::camera_data::CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels,
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let recipe = Recipe {
        profile: Some(Arc::new(profile)),
        exposure: 0.4,
        shadows: 0.3,
        highlights: -0.25,
        vibrance: 0.2,
        noise_luma: 0.15,
        ..Default::default()
    };
    (image, recipe)
}

#[test]
fn builds_and_exports_render_through_one_backend() {
    let (_dir, e, _) = editor_with_catalog(&["a.ARW"]).unwrap();
    assert!(Arc::ptr_eq(
        e.core.export_backend(),
        e.core.preview_builds.backend()
    ));
}

#[test]
fn a_build_on_the_cpu_renders_what_develop_render_did() {
    let (image, mut recipe) = profiled(160, 120);
    let reference = crate::develop::render(&image, &recipe.checked().unwrap(), 96, Cancel::NEVER)
        .unwrap()
        .rgb8();
    let built = develop(
        &mut recipe,
        &image,
        96,
        &ExportBackend::cpu_only(),
        Cancel::NEVER,
    )
    .unwrap();
    assert_eq!(built.into_raw(), reference);
}

#[test]
fn a_build_renders_point_colors_edit_while_visualize_range_is_on() {
    use crate::model::point_color::{PointColor, visualize_range};
    let (image, mut recipe) = profiled(160, 120);
    let mut swatch = PointColor::sampled([0.5, 0.6, 0.4]);
    swatch.shift = [0.4, -0.5, 0.2];
    recipe.point_colors = vec![swatch];
    let mut shown = recipe.clone();
    shown.point_colors = visualize_range(&recipe.point_colors, 0).unwrap();
    // Develop's render of the visualization is not the edit's.
    let visualized = crate::develop::render(&image, &shown.checked().unwrap(), 96, Cancel::NEVER)
        .unwrap()
        .rgb8();
    let backend = ExportBackend::cpu_only();
    let edit = develop(&mut recipe, &image, 96, &backend, Cancel::NEVER).unwrap();
    let built = develop(&mut shown, &image, 96, &backend, Cancel::NEVER).unwrap();
    assert_ne!(edit.as_raw(), &visualized);
    assert_eq!(built, edit);
}

/// The largest difference between two renders, in 8-bit levels.
fn max_level_difference(a: &image::RgbImage, b: &image::RgbImage) -> u8 {
    assert_eq!(a.dimensions(), b.dimensions());
    a.as_raw()
        .iter()
        .zip(b.as_raw())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

/// A Standard preview and a 1:1 large enough to render in several bands: the GPU's
/// build is within a level of the CPU's, and neither fell back to the CPU.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn a_build_on_the_gpu_matches_the_cpu_standard_and_one_to_one() {
    let (image, recipe) = profiled(4800, 3200);
    let gpu = ExportBackend::auto();
    let cpu = ExportBackend::cpu_only();
    for edge in [DEFAULT_STANDARD_SIZE, 0] {
        let on_gpu = develop(&mut recipe.clone(), &image, edge, &gpu, Cancel::NEVER).unwrap();
        let on_cpu = develop(&mut recipe.clone(), &image, edge, &cpu, Cancel::NEVER).unwrap();
        let expected = if edge == 0 { 4800 } else { edge };
        assert_eq!(on_gpu.width().max(on_gpu.height()), expected);
        let worst = max_level_difference(&on_gpu, &on_cpu);
        assert!(worst <= 1, "edge {edge}: {worst} levels apart");
    }
    let status = gpu.status();
    assert!(status.gpu_active, "{status:?}");
    assert_eq!(
        (status.gpu_renders, status.cpu_renders),
        (2, 0),
        "{status:?}"
    );
}

#[test]
fn the_command_builds_what_the_menu_would() {
    use crate::app::shell::commands::{Command, Operation, Outcome as Reply};
    let (_dir, mut e, ids, _) = editor(&["a.ARW", "b.ARW", "c.JPG"]);
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(ids[0]));
    library.select_range_to(ids[2]);
    assert_eq!(e.preview_command_scope(), ids);
    let ctx = e.context.clone();
    let reply = e
        .execute_command(
            Command::new(Operation::BuildPreviews(PreviewKind::Standard)),
            &ctx,
        )
        .unwrap();
    assert!(matches!(
        reply,
        Reply::Previews {
            queued: 2,
            skipped: 1
        }
    ));
    let state = serde_json::to_value(e.command_state()).unwrap();
    assert!(state.get("building_previews").is_some());
    settle(&mut e);
}

#[test]
fn quitting_during_a_build_ends_in_time() {
    let (_dir, mut e, ids, _) = editor(&["slow-exit.ARW"]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    wait_started(&path_of(&e, ids[0]));
    let waited = e.exit_within(Duration::from_secs(3));
    assert_eq!(waited.detached, 0);
}

#[test]
fn upkeep_asked_for_before_exit_still_happens() {
    let (_dir, mut e, ids, cache) = editor(&["upkeep.ARW"]);
    let path = path_of(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    settle(&mut e);
    assert!(fresh(&cache, &e, ids[0]));
    // Rebuilding, then discarding and quitting at once: whatever the worker
    // has got to, the discard comes after the build.
    save_edit(&mut e, ids[0], 1.);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    e.discard_previews(&ids, &PreviewKind::ALL);
    let waited = e.exit_within(Duration::from_secs(3));
    assert_eq!(waited.detached, 0);
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    let cache = PreviewCache::open(&cache).unwrap();
    assert!(
        !cache
            .has_intent(&catalog, ids[0], &path, PreviewKind::Standard)
            .unwrap()
    );
    assert_eq!(cache.usage().unwrap().standard, 0);
}

/// Waits until `path` was rendered `n` times and the worker has nothing left
/// to do, to see no more.
fn wait_renders(e: &Editor, path: &Path, n: usize) {
    let until = Instant::now() + Duration::from_secs(10);
    while renders_of(path) < n {
        assert!(
            Instant::now() < until,
            "rendered {} times",
            renders_of(path)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    wait_idle(e);
    assert_eq!(renders_of(path), n);
}
/// Waits until the worker has no upkeep, refresh or build left, asked for
/// or not: builds nobody asked for show no progress for `settle` to see.
fn wait_idle(e: &Editor) {
    let until = Instant::now() + Duration::from_secs(10);
    while !e
        .core
        .preview_builds
        .builder
        .as_ref()
        .is_none_or(|builder| builder.idle())
    {
        assert!(Instant::now() < until, "the worker never went idle");
        std::thread::sleep(Duration::from_millis(2));
    }
}
/// Develop is shown: a photo `open` leaves is left by Develop.
fn in_develop(e: &mut Editor) {
    e.core.module = crate::app::Module::Develop;
    e.core.stand_ins.in_develop();
}
/// A frame of the Library is shown: the photo open is no longer Develop's,
/// and one `open` leaves is left by the Loupe.
fn in_library(e: &mut Editor) {
    e.core.module = crate::app::Module::Library;
    e.left_develop();
}
/// Opens `id` as Develop or the Loupe would, leaving the photo open before.
/// In Develop, a frame of it was drawn first, which makes the photo open
/// Develop's again.
fn open(e: &mut Editor, id: PhotoId) {
    if e.core.module == crate::app::Module::Develop {
        e.core.stand_ins.in_develop();
    }
    let path = path_of(e, id);
    assert!(e.load_raw(path, Some(id)));
}

#[test]
fn leaving_a_photo_saved_with_another_edit_builds_it_again() {
    let (_dir, mut e, ids, _) = editor(&["a.ARW", "b.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    e.build_previews(&[a], PreviewKind::Standard).unwrap();
    settle(&mut e);
    let path = path_of(&e, a);
    open(&mut e, a);
    // Left unchanged: nothing to do.
    open(&mut e, b);
    open(&mut e, a);
    // Saved with another edit, as autosave does, then left.
    save_edit(&mut e, a, 1.);
    open(&mut e, b);
    wait_renders(&e, &path, 2);
    settle(&mut e);
    assert_eq!(renders_of(&path_of(&e, b)), 0);
}

#[test]
fn an_edit_saved_while_the_first_build_runs_is_built_after_it() {
    let (_dir, mut e, ids, _) = editor(&["slow-first.ARW", "z.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    let path = path_of(&e, a);
    e.build_previews(&[a], PreviewKind::Standard).unwrap();
    wait_started(&path);
    open(&mut e, a);
    save_edit(&mut e, a, 1.);
    open(&mut e, b);
    release(&path);
    wait_renders(&e, &path, 2);
}

#[test]
fn edits_written_elsewhere_rebuild_only_photos_asked_for() {
    let (_dir, mut e, ids, _) = editor(&["a.ARW", "b.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    e.build_previews(&[a], PreviewKind::Standard).unwrap();
    settle(&mut e);
    // As Sync and its Undo do.
    save_edit(&mut e, a, 1.);
    save_edit(&mut e, b, 1.);
    e.refresh_previews(&[a, b]);
    wait_renders(&e, &path_of(&e, a), 2);
    assert_eq!(renders_of(&path_of(&e, b)), 0);
    // Unchanged since: nothing.
    e.refresh_previews(&[a]);
    wait_renders(&e, &path_of(&e, a), 2);
}

#[test]
fn another_copy_or_catalog_of_the_same_file_does_not_inherit_requests() {
    let (dir, mut e, ids, _) = editor(&["a.ARW"]);
    let master = ids[0];
    let path = path_of(&e, master);
    let copy = e
        .core
        .library
        .as_mut()
        .unwrap()
        .create_virtual_copy(master)
        .unwrap()
        .value;
    e.build_previews(&[master], PreviewKind::Standard).unwrap();
    settle(&mut e);
    in_develop(&mut e);
    open(&mut e, copy);
    save_edit(&mut e, copy, 1.);
    open(&mut e, master);
    // Left edited, the copy's Standard preview is built, but not asked for:
    // its next edit isn't built for it.
    wait_renders(&e, &path, 2);
    save_edit(&mut e, copy, 3.);
    e.refresh_previews(&[copy]);
    wait_renders(&e, &path, 2);
    // The same file in a second catalog.
    let other = dir.path().join("other.rawmakase");
    crate::catalog::Catalog::create(&other)
        .unwrap()
        .add_folder(path.parent().unwrap())
        .unwrap();
    let library = crate::app::library::Library::load(&other, e.context.clone()).unwrap();
    let there = library.session.photos()[0].id;
    e.core.document.reset(None);
    e.set_library(library);
    open(&mut e, there);
    save_edit(&mut e, there, 2.);
    e.core.document.catalog_photo = Some(there);
    e.refresh_previews(&[there]);
    wait_renders(&e, &path, 2);
}

#[test]
fn opening_a_photo_whose_preview_went_stale_builds_it_again() {
    let (_dir, mut e, ids, _) = editor(&["a.ARW"]);
    let path = path_of(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    settle(&mut e);
    // Saved as the app quit, say: no photo was left to notice.
    save_edit(&mut e, ids[0], 1.);
    open(&mut e, ids[0]);
    wait_renders(&e, &path, 2);
}

/// Waits until the photo's Standard preview at its edit as it stands is stored.
fn wait_fresh(cache: &Path, e: &Editor, id: PhotoId) {
    // The worker makes the cache's file before its first render; opened here
    // first, the two would race to make it, and the worker would go without.
    wait_starts_rendering(&path_of(e, id));
    let until = Instant::now() + Duration::from_secs(10);
    while !fresh(cache, e, id) {
        assert!(Instant::now() < until, "no Standard preview was stored");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn wait_starts_rendering(path: &Path) {
    let until = Instant::now() + Duration::from_secs(10);
    while renders_of(path) == 0 {
        assert!(Instant::now() < until, "nothing was rendered");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn leaving_an_edited_photo_builds_its_standard_preview_quietly() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    let path = path_of(&e, a);
    in_develop(&mut e);
    open(&mut e, a);
    // Left unchanged: nothing to build.
    open(&mut e, b);
    open(&mut e, a);
    save_edit(&mut e, a, 1.);
    open(&mut e, b);
    wait_fresh(&cache, &e, a);
    assert_eq!(renders_of(&path), 1);
    assert_eq!(renders_of(&path_of(&e, b)), 0);
    // The magnifier finds it, with no 1:1 preview.
    let found = e.look_up_one_to_one(a, 0).unwrap().unwrap();
    assert!(found.standard && !found.stored);
    // Not asked for: no progress bar, and its next edit made elsewhere
    // isn't built for it.
    e.poll_preview_builds();
    assert!(e.core.preview_builds.progress().is_none());
    save_edit(&mut e, a, 2.);
    e.refresh_previews(&[a]);
    wait_idle(&e);
    assert_eq!(renders_of(&path), 1);
}

#[test]
fn leaving_a_jpeg_given_its_first_edit_builds_its_standard_preview() {
    let (_dir, mut e, ids, cache) = editor(&["a.JPG", "b.ARW"]);
    let named = |e: &Editor, name: &str| {
        ids.iter()
            .copied()
            .find(|id| path_of(e, *id).ends_with(name))
            .unwrap()
    };
    let (jpeg, raw) = (named(&e, "a.JPG"), named(&e, "b.ARW"));
    // Opened as its file, with no edit and so no stored preview to show.
    in_develop(&mut e);
    open(&mut e, jpeg);
    save_edit(&mut e, jpeg, 1.);
    open(&mut e, raw);
    wait_fresh(&cache, &e, jpeg);
}

#[test]
fn leaving_a_photo_edited_before_without_a_standard_preview_builds_one_once() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    let path = path_of(&e, a);
    // Edited in an earlier session, before previews were built on leaving.
    save_edit(&mut e, a, 1.);
    in_develop(&mut e);
    open(&mut e, a);
    open(&mut e, b);
    wait_fresh(&cache, &e, a);
    // Left again unchanged, its preview is fresh: nothing more is built.
    // b has no edit: its camera preview stands in, and nothing is built.
    open(&mut e, a);
    open(&mut e, b);
    open(&mut e, a);
    wait_idle(&e);
    assert_eq!(renders_of(&path), 1);
    assert_eq!(renders_of(&path_of(&e, b)), 0);
}

/// The Loupe moving on from an edited photo builds nothing nobody asked for:
/// only Develop leaving one does.
#[test]
fn the_loupe_leaving_an_edited_photo_builds_no_standard_preview() {
    let (_dir, mut e, ids, _cache) = editor(&["a.ARW", "b.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    save_edit(&mut e, a, 1.);
    // Opened and left in the Library, as the Loupe does.
    in_library(&mut e);
    open(&mut e, a);
    in_library(&mut e);
    open(&mut e, b);
    wait_idle(&e);
    assert_eq!(renders_of(&path_of(&e, a)), 0);
    // Nor is one built for an edited photo opened again in Develop, which
    // isn't left.
    in_develop(&mut e);
    open(&mut e, b);
    save_edit(&mut e, b, 1.);
    open(&mut e, b);
    wait_idle(&e);
    assert_eq!(renders_of(&path_of(&e, b)), 0);
}

/// A photo dropped on the window shows the Library and opens the photo in
/// Develop in one go: the edited photo Develop held is still left by Develop.
#[test]
fn dropping_a_photo_on_develop_builds_the_left_photos_standard_preview() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    in_develop(&mut e);
    open(&mut e, a);
    save_edit(&mut e, a, 1.);
    e.add_to_library(path_of(&e, b));
    assert_eq!(e.core.document.catalog_photo, Some(b));
    assert_eq!(e.core.module, crate::app::Module::Develop);
    wait_fresh(&cache, &e, a);
}

/// Develop's photo left by the Loupe opening another, before a Library frame
/// checked it (its save was pending), is Develop's departure: the photo the
/// Loupe opened is not taken for one too on the next Library frame.
#[test]
fn the_loupe_taking_over_develop_s_photo_builds_only_that_one() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    save_edit(&mut e, b, 1.);
    in_develop(&mut e);
    open(&mut e, a);
    save_edit(&mut e, a, 1.);
    // The Library shown, its first frames leaving the photo unchecked.
    e.core.module = crate::app::Module::Library;
    open(&mut e, b);
    in_library(&mut e);
    wait_fresh(&cache, &e, a);
    wait_idle(&e);
    assert_eq!(renders_of(&path_of(&e, b)), 0);
}

/// Photos opened in Develop one after another with no frame between them, as
/// automation can, are each left by Develop.
#[test]
fn photos_opened_in_develop_within_a_frame_are_each_left_by_develop() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW", "c.ARW"]);
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    in_develop(&mut e);
    e.open_raw(path_of(&e, c), Some(c));
    e.open_raw(path_of(&e, a), Some(a));
    save_edit(&mut e, a, 1.);
    e.open_raw(path_of(&e, b), Some(b));
    wait_fresh(&cache, &e, a);
}

/// A photo leaving the catalog while its quiet build is under way stores no
/// preview of it.
#[test]
fn a_photo_removed_while_built_quietly_stores_no_preview() {
    let (_dir, mut e, ids, cache) = editor(&["slow-gone.ARW", "b.ARW"]);
    let named = |e: &Editor, name: &str| {
        ids.iter()
            .copied()
            .find(|id| path_of(e, *id).ends_with(name))
            .unwrap()
    };
    let (gone, b) = (named(&e, "slow-gone.ARW"), named(&e, "b.ARW"));
    let path = path_of(&e, gone);
    in_develop(&mut e);
    open(&mut e, gone);
    save_edit(&mut e, gone, 1.);
    open(&mut e, b);
    wait_started(&path);
    e.forget_preview_intent(gone);
    release(&path);
    wait_idle(&e);
    assert!(!fresh(&cache, &e, gone));
}

#[test]
fn leaving_develop_for_the_library_builds_the_edited_photos_standard_preview_once() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    let a = ids[0];
    let path = path_of(&e, a);
    in_develop(&mut e);
    open(&mut e, a);
    save_edit(&mut e, a, 1.);
    e.core.module = crate::app::Module::Library;
    // Every frame out of Develop.
    e.left_develop();
    e.left_develop();
    wait_fresh(&cache, &e, a);
    // Opening another photo from the Library leaves it as it was then.
    open(&mut e, ids[1]);
    wait_idle(&e);
    assert_eq!(renders_of(&path), 1);
}

/// The magnifier found a photo's Standard preview stored; once Standard
/// previews are cleared it looks the photo up again rather than read the
/// one that is gone, which would leave it with no lens. Compare, which reads
/// only 1:1 previews, keeps what it found.
#[test]
fn the_magnifier_looks_up_a_cleared_standard_preview_again() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    let (a, b) = (ids[0], ids[1]);
    in_develop(&mut e);
    open(&mut e, a);
    save_edit(&mut e, a, 1.);
    open(&mut e, b);
    wait_fresh(&cache, &e, a);
    let stamp = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .edit_stamp(a)
        .unwrap();
    let found = e.look_up_one_to_one(a, stamp).unwrap().unwrap();
    assert!(found.standard);
    e.library_host().unwrap().set_hover_one_to_one(a, found);
    e.clear_previews(PreviewKind::Standard);
    let builder = e.core.preview_builds.builder.as_ref().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !builder.standard_dropped() {
        assert!(
            Instant::now() < until,
            "the Standard previews were never dropped"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!builder.one_to_one_dropped());
    e.compare_one_to_one();
    assert_eq!(e.library_host().unwrap().ui.hover_lens.found_photo(), None);
}

#[test]
fn asking_for_a_preview_waiting_unasked_counts_it_and_keeps_the_request() {
    let (_dir, mut e, ids, _cache) = editor(&["slow-hold.ARW", "c.ARW", "d.ARW"]);
    let named = |e: &Editor, name: &str| {
        ids.iter()
            .copied()
            .find(|id| path_of(e, *id).ends_with(name))
            .unwrap()
    };
    let (slow, c, d) = (
        named(&e, "slow-hold.ARW"),
        named(&e, "c.ARW"),
        named(&e, "d.ARW"),
    );
    let (held, path) = (path_of(&e, slow), path_of(&e, c));
    e.build_previews(&[slow], PreviewKind::Standard).unwrap();
    wait_started(&held);
    // c is left edited while the worker is busy: its build waits, unasked.
    in_develop(&mut e);
    open(&mut e, c);
    save_edit(&mut e, c, 1.);
    open(&mut e, d);
    // Then it is asked for.
    assert_eq!(
        e.build_previews(&[c], PreviewKind::Standard)
            .unwrap()
            .queued,
        1
    );
    release(&held);
    settle(&mut e);
    let progress = e.core.preview_builds.progress().unwrap();
    assert_eq!((progress.done, progress.total), (2, 2));
    assert_eq!(renders_of(&path), 1);
    // Asked for, its next edit is built for it.
    save_edit(&mut e, c, 2.);
    e.refresh_previews(&[c]);
    wait_renders(&e, &path, 2);
}

#[test]
fn cancel_drops_refreshes_not_yet_looked_at() {
    let (_dir, mut e, ids, _) = editor(&["slow-refresh.ARW", "b.ARW"]);
    let named = |e: &Editor, name: &str| {
        ids.iter()
            .copied()
            .find(|id| path_of(e, *id).ends_with(name))
            .unwrap()
    };
    let (a, b) = (named(&e, "slow-refresh.ARW"), named(&e, "b.ARW"));
    let path = path_of(&e, a);
    e.build_previews(&[b], PreviewKind::Standard).unwrap();
    settle(&mut e);
    e.build_previews(&[a], PreviewKind::Standard).unwrap();
    wait_started(&path);
    // While a builds, b's edit changes; then everything is cancelled.
    save_edit(&mut e, b, 1.);
    e.refresh_previews(&[b]);
    e.core.preview_builds.builder.as_ref().unwrap().cancel();
    settle(&mut e);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(renders_of(&path_of(&e, b)), 1);
}

#[test]
fn one_to_one_previews_build_at_full_size_and_discard_on_their_own() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    let path = path_of(&e, ids[0]);
    let identity = identity_of(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    e.build_previews(&ids, PreviewKind::OneToOne).unwrap();
    settle(&mut e);
    let has = |kind| {
        PreviewCache::open(&cache)
            .unwrap()
            .sized_fresh(&path, &identity, kind, 0)
            .unwrap()
    };
    assert!(has(PreviewKind::Standard) && has(PreviewKind::OneToOne));
    e.discard_previews(&ids, &[PreviewKind::OneToOne]);
    let until = Instant::now() + Duration::from_secs(10);
    while has(PreviewKind::OneToOne) {
        assert!(Instant::now() < until, "never discarded");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(has(PreviewKind::Standard));
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    let cache = PreviewCache::open(&cache).unwrap();
    assert!(
        cache
            .has_intent(&catalog, ids[0], &path, PreviewKind::Standard)
            .unwrap()
    );
    assert!(
        !cache
            .has_intent(&catalog, ids[0], &path, PreviewKind::OneToOne)
            .unwrap()
    );
}

#[test]
fn a_photo_too_large_for_a_jpeg_fails_with_why() {
    fn panorama(_: &Item, _: &ExportBackend, _: Cancel<'_>) -> anyhow::Result<image::RgbImage> {
        Ok(image::RgbImage::new(JPEG_LIMIT + 1, 1))
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pano.ARW");
    std::fs::write(&path, b"raw").unwrap();
    let mut cache = PreviewCache::open(&dir.path().join("previews.sqlite3")).unwrap();
    let item = Item {
        catalog: CatalogLocation::File(dir.path().join("c.rawmakase")),
        photo: PhotoId(1),
        name: "pano.ARW".into(),
        path,
        record: EditRecord::default(),
        defaults: Default::default(),
        libraries: crate::libraries::Libraries {
            profiles: crate::camera_profiles::ProfileLibrary::none(),
            ..Default::default()
        },
        demosaic: Demosaic::default(),
        decode_cache: crate::decode_cache::DecodeCache::none(),
        identity: "a".into(),
        kind: PreviewKind::OneToOne,
        edge: 0,
        ticket: None,
        asked: true,
        filters: None,
        sdr_rendition: Default::default(),
    };
    let outcome = build_one(
        &item,
        Some(&mut cache),
        panorama,
        &ExportBackend::cpu_only(),
        Cancel::NEVER,
    );
    assert!(matches!(outcome, Outcome::Failed(why) if why.contains("65535")));
}

#[test]
fn a_one_to_one_preview_asked_for_is_built_again_after_an_edit() {
    let (_dir, mut e, ids, _) = editor(&["one.ARW"]);
    let path = path_of(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::OneToOne).unwrap();
    settle(&mut e);
    save_edit(&mut e, ids[0], 1.);
    e.refresh_previews(&ids);
    // The 1:1 preview only: no Standard one was asked for.
    wait_renders(&e, &path, 2);
}

#[test]
fn the_command_builds_one_to_one_previews_too() {
    use crate::app::shell::commands::{Command, Operation, Outcome as Reply};
    let (_dir, mut e, ids, _) = editor(&["a.ARW"]);
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let ctx = e.context.clone();
    let reply = e
        .execute_command(
            Command::new(Operation::BuildPreviews(PreviewKind::OneToOne)),
            &ctx,
        )
        .unwrap();
    assert!(matches!(
        reply,
        Reply::Previews {
            queued: 1,
            skipped: 0
        }
    ));
    settle(&mut e);
}

#[test]
fn a_new_discard_setting_replaces_the_expiry_not_run_yet() {
    let (_dir, mut e, ids, _) = editor(&["slow-expiry.ARW"]);
    let path = path_of(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    wait_started(&path);
    let expiries = |e: &Editor| {
        e.core
            .preview_builds
            .builder
            .as_ref()
            .unwrap()
            .expiry_count()
    };
    e.core.preview_builds.discard_one_to_one_after = Some(1);
    e.expire_previews();
    e.core.preview_builds.discard_one_to_one_after = Some(30);
    e.expire_previews();
    assert_eq!(expiries(&e), 1);
    e.core.preview_builds.discard_one_to_one_after = None;
    e.expire_previews();
    assert_eq!(expiries(&e), 0);
    release(&path);
    settle(&mut e);
}

#[test]
fn clearing_a_kind_stops_its_build_under_way() {
    let (_dir, mut e, ids, cache) = editor(&["slow-clear.ARW"]);
    let path = path_of(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::OneToOne).unwrap();
    wait_started(&path);
    e.clear_previews(PreviewKind::OneToOne);
    settle(&mut e);
    let identity = identity_of(&e, ids[0]);
    assert!(
        !PreviewCache::open(&cache)
            .unwrap()
            .sized_fresh(&path, &identity, PreviewKind::OneToOne, 0)
            .unwrap()
    );
}

/// The cache's 1:1 previews and the pages its file has free, which it could
/// give back to the disk; read without opening a [`PreviewCache`], which gives
/// some back.
fn rows_and_free_pages(cache: &Path) -> (i64, i64) {
    let db = rusqlite::Connection::open(cache).unwrap();
    let count = |sql| db.query_row(sql, [], |r| r.get(0)).unwrap();
    (
        count("SELECT count(*) FROM sized_previews"),
        count("PRAGMA freelist_count"),
    )
}

/// Stores `n` 1:1 previews of 100 KB each, 25 pages of the file apiece.
fn fill_one_to_one(cache: &Path, n: usize) {
    drop(PreviewCache::open(cache).unwrap());
    let db = rusqlite::Connection::open(cache).unwrap();
    for n in 0..n {
        db.execute(
            "INSERT INTO sized_previews VALUES(?1,'','one_to_one',0,'0',0,0,1,1,zeroblob(100000),0)",
            [format!("{n}.ARW")],
        )
        .unwrap();
    }
}

#[test]
fn clearing_previews_gives_their_space_back_to_the_disk() {
    let (_dir, mut e, _, cache) = editor(&["a.ARW"]);
    fill_one_to_one(&cache, 300);
    e.clear_previews(PreviewKind::OneToOne);
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let (rows, free) = rows_and_free_pages(&cache);
        if rows == 0 && free == 0 {
            break;
        }
        assert!(
            Instant::now() < until,
            "{rows} previews left, {free} pages never given back"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Giving space back takes a short write at a time, so quitting waits for one
/// at most; what is left is given back later. Closing the worker's connection
/// leaves the WAL for later too: folding it into the file took up to 1.65 s on
/// a busy Windows runner.
#[test]
fn quitting_while_space_is_given_back_ends_in_time() {
    let (_dir, mut e, _, cache) = editor(&["a.ARW"]);
    // About 25,000 pages: a hundred steps, each with its pause.
    fill_one_to_one(&cache, 1000);
    e.clear_previews(PreviewKind::OneToOne);
    let until = Instant::now() + Duration::from_secs(20);
    while rows_and_free_pages(&cache).0 > 0 {
        assert!(Instant::now() < until, "the previews were never cleared");
        std::thread::sleep(Duration::from_millis(2));
    }
    // Timed on its own: the rest of quitting (the catalog's save, the other
    // workers) is no faster for it, and slow on a busy Windows runner.
    let started = Instant::now();
    let worker = crate::app::task::Stopping::new(e.core.preview_builds.close());
    let stopped = crate::app::task::wait_for(vec![worker], Duration::from_secs(3));
    let worker = started.elapsed();
    let waited = e.exit_within(Duration::from_secs(3));
    assert_eq!((stopped.detached, waited.detached), (0, 0));
    assert!(
        worker < Duration::from_secs(1),
        "the worker took {worker:?} to stop, quitting {:?} in all",
        started.elapsed()
    );
    assert!(rows_and_free_pages(&cache).1 > 0);
}

#[test]
fn a_build_keeps_its_request_through_an_expiry_while_it_waited() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    let path = path_of(&e, ids[0]);
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.build_previews(&ids, PreviewKind::OneToOne).unwrap();
    // As if the setting changed before the build ran: the request is forgotten.
    e.core.preview_builds.discard_one_to_one_after = Some(1);
    e.expire_previews();
    settle(&mut e);
    let until = Instant::now() + Duration::from_secs(10);
    let cache = loop {
        let cache = PreviewCache::open(&cache).unwrap();
        if cache
            .has_intent(&catalog, ids[0], &path, PreviewKind::OneToOne)
            .unwrap()
        {
            break cache;
        }
        assert!(Instant::now() < until, "the request was lost");
        std::thread::sleep(Duration::from_millis(5));
    };
    drop(cache);
}

#[test]
fn discarding_a_photo_stops_its_build_under_way() {
    let (_dir, mut e, ids, cache) = editor(&["slow-discard.ARW"]);
    let path = path_of(&e, ids[0]);
    e.build_previews(&ids, PreviewKind::OneToOne).unwrap();
    wait_started(&path);
    e.discard_previews(&ids, &[PreviewKind::OneToOne]);
    settle(&mut e);
    let identity = identity_of(&e, ids[0]);
    assert!(
        !PreviewCache::open(&cache)
            .unwrap()
            .sized_fresh(&path, &identity, PreviewKind::OneToOne, 0)
            .unwrap()
    );
}

/// A JPEG renders from the file itself, at full size, with its own defaults:
/// unedited, a preview of it reproduces it.
#[test]
fn a_jpeg_preview_renders_from_the_file() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photo.jpg");
    let colour = image::Rgb([90, 120, 150]);
    image::RgbImage::from_pixel(48, 32, colour).save(&path)?;
    let item = Item {
        catalog: CatalogLocation::File(dir.path().join("c.rawmakase")),
        photo: PhotoId(1),
        name: "photo.jpg".into(),
        path,
        record: EditRecord::default(),
        defaults: Default::default(),
        libraries: crate::libraries::Libraries {
            profiles: crate::camera_profiles::ProfileLibrary::none(),
            ..Default::default()
        },
        demosaic: Demosaic::default(),
        decode_cache: crate::decode_cache::DecodeCache::none(),
        identity: "a".into(),
        kind: PreviewKind::Standard,
        edge: 2048,
        ticket: None,
        asked: true,
        filters: None,
        sdr_rendition: Default::default(),
    };
    let preview = render(&item, &ExportBackend::cpu_only(), Cancel::NEVER)?;
    assert_eq!(preview.dimensions(), (48, 32));
    for p in preview.pixels() {
        for (got, want) in p.0.iter().zip(colour.0) {
            assert!(got.abs_diff(want) <= 2, "{p:?}");
        }
    }
    Ok(())
}

/// The skipped photos are not only the non-RAW ones: an HDR or CMYK file
/// Develop can't open, and a rendered file without an edit, which is its own
/// preview, are skipped too.
#[test]
fn the_status_says_what_skipped_photos_were() {
    assert_eq!(
        queued_message(Queued {
            queued: 2,
            skipped: 3
        }),
        "Building 2 previews · 3 skipped (offline, not editable, or an unedited file that is its own preview)"
    );
    assert_eq!(
        queued_message(Queued {
            queued: 1,
            skipped: 0
        }),
        "Building 1 preview"
    );
}

/// A refresh that queues photos wakes the interface, which paces other work
/// by whether builds run and shows their progress, before the first of them
/// finishes.
#[test]
fn a_refresh_that_queues_photos_wakes_the_interface() {
    let (_dir, mut e, ids, cache) = editor(&["slow-woken.ARW"]);
    let path = path_of(&e, ids[0]);
    let woken = Arc::new(AtomicUsize::new(0));
    let count = woken.clone();
    e.core.preview_builds.builder = Some(Builder::start(
        crate::catalog::preview_cache::Previews::new(cache),
        test_render,
        Arc::new(ExportBackend::cpu_only()),
        move || {
            count.fetch_add(1, Ordering::SeqCst);
        },
    ));
    release(&path);
    e.build_previews(&ids, PreviewKind::Standard).unwrap();
    settle(&mut e);
    // The first build wakes it once, after its result is sent: taken before
    // counting, so only the refresh's wake counts.
    let wait_woken = |n: usize| {
        let until = Instant::now() + Duration::from_secs(10);
        while woken.load(Ordering::SeqCst) < n {
            assert!(Instant::now() < until, "nothing woke the interface");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    wait_woken(1);
    hold(&path);
    save_edit(&mut e, ids[0], 1.);
    e.refresh_previews(&ids);
    wait_starts(&path, 2);
    assert!(e.core.preview_builds.running());
    // Woken by the refresh while its build is held, not after it.
    wait_woken(2);
    assert_eq!(woken.load(Ordering::SeqCst), 2);
    release(&path);
    settle(&mut e);
}

/// A converted negative's Standard and 1:1 previews are built again once its
/// conversion renders differently ([`crate::develop::negatives_rendered`]); an edit
/// without one keeps its identity, so its previews aren't. The review's case:
/// 0.10.0's Standard previews of a negative, without the black point, stood in for
/// Develop's render and counted as built; those of the rendering before the print,
/// through the profile's tone curve; and those of the print before its toe and upper
/// lift.
#[test]
fn a_converted_negatives_previews_follow_its_rendering() {
    let defaults = DevelopDefaults::default();
    // The identity of a saved edit as it was before the conversion's rendering was
    // part of it, and with an earlier rendering `rendered`.
    let at = |record: &EditRecord, rendered: Option<&str>| {
        let mut h = DefaultHasher::new();
        "preview-identity-1".hash(&mut h);
        record.recipe.hash(&mut h);
        record.local.hash(&mut h);
        record.lightroom().hash(&mut h);
        format!("{:?}", Demosaic::Rawmakase).hash(&mut h);
        crate::raw::developed().hash(&mut h);
        if let Some(rendered) = rendered {
            rendered.hash(&mut h);
        }
        format!("{:016x}", h.finish())
    };
    let before = |record: &EditRecord| at(record, None);
    let plain = EditRecord {
        recipe: Some("{\"exposure\":1,\"negative\":null}".into()),
        ..Default::default()
    };
    let negative = EditRecord {
        recipe: Some(
            "{\"exposure\":1,\"negative\":{\"film\":\"colour\",\"base\":[1,1,1],\
             \"dmin\":[0,0,0],\"dmax\":[1.5,1.5,1.5]}}"
                .into(),
        ),
        ..Default::default()
    };
    let now = |r: &EditRecord| identity(r, &defaults, "", Demosaic::Rawmakase);
    assert_eq!(now(&plain), before(&plain));
    assert_ne!(now(&negative), before(&negative));
    // The rendering before the print (#1477's), and the print before its toe and
    // upper lift (0.11.0's).
    for rendered in ["rawmakase-negative 2", "rawmakase-negative 3"] {
        assert_ne!(now(&negative), at(&negative, Some(rendered)), "{rendered}");
    }
    assert_eq!(
        now(&negative),
        at(&negative, Some(crate::develop::negatives_rendered()))
    );
}

/// An edit with Infrared Dust Removal on carries how it renders
/// ([`crate::develop::retouch::infrared::rendered`]) in its previews' identity, so
/// they are built again when it changes; one with it off, or with only a
/// sensitivity kept while off, keeps the identity it had.
#[test]
fn previews_of_an_edit_removing_infrared_dust_follow_its_rendering() {
    let defaults = DevelopDefaults::default();
    let at = |record: &EditRecord, rendered: Option<&str>| {
        let mut h = DefaultHasher::new();
        "preview-identity-1".hash(&mut h);
        record.recipe.hash(&mut h);
        record.local.hash(&mut h);
        record.lightroom().hash(&mut h);
        format!("{:?}", Demosaic::Rawmakase).hash(&mut h);
        crate::raw::developed().hash(&mut h);
        if let Some(rendered) = rendered {
            rendered.hash(&mut h);
        }
        format!("{:016x}", h.finish())
    };
    let record = |text: &str| EditRecord {
        recipe: Some(text.into()),
        ..Default::default()
    };
    let on = record("{\"exposure\":1,\"infrared_dust\":{\"enabled\":true,\"sensitivity\":60}}");
    let off = record("{\"exposure\":1,\"infrared_dust\":{\"enabled\":false,\"sensitivity\":60}}");
    let now = |r: &EditRecord| identity(r, &defaults, "", Demosaic::Rawmakase);
    assert_eq!(now(&off), at(&off, None));
    assert_eq!(
        now(&on),
        at(&on, Some(crate::develop::retouch::infrared::rendered()))
    );
}

/// What a frame of Compare zoomed in on `ids` asks the editor for, and what
/// the editor then found of their 1:1 previews: stored or not.
fn compare_frame(e: &mut Editor, ids: &[PhotoId]) -> Vec<Option<bool>> {
    e.core.library.as_mut().unwrap().view = crate::app::library::core::View::Compare;
    let wants = ids
        .iter()
        .map(|id| {
            let catalog = e.core.library.as_ref().unwrap().session.catalog();
            (*id, catalog.edit_stamp(*id).unwrap())
        })
        .collect();
    e.library_host().unwrap().ui.compare.wants = wants;
    e.compare_one_to_one();
    let host = e.library_host().unwrap();
    ids.iter()
        .map(|id| host.ui.compare.one_to_one.get(id).map(|found| found.stored))
        .collect()
}

/// Compare zoomed in on two RAWs builds each one's 1:1 preview once for its
/// edit and reads it once stored, under the identity it was built with; a new
/// edit builds again; one that fails isn't asked for again by itself.
#[test]
fn compare_builds_the_one_to_one_previews_it_zooms_into() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "fail.ARW"]);
    let [a, failing] = ids[..] else {
        panic!("two photos")
    };
    assert_eq!(compare_frame(&mut e, &ids), [Some(false), Some(false)]);
    settle(&mut e);
    // Built: looked up again.
    assert_eq!(compare_frame(&mut e, &ids), [Some(true), Some(false)]);
    for _ in 0..3 {
        compare_frame(&mut e, &ids);
    }
    settle(&mut e);
    assert_eq!(renders_of(&path_of(&e, a)), 1);
    assert_eq!(renders_of(&path_of(&e, failing)), 1);
    let found = e.library_host().unwrap().ui.compare.one_to_one[&a].clone();
    assert_eq!(found.identity, identity_of(&e, a));
    let stored = PreviewCache::open(&cache)
        .unwrap()
        .load_sized(&path_of(&e, a), &found.identity, PreviewKind::OneToOne)
        .unwrap();
    assert_eq!(stored.map(|image| image.dimensions()), Some((64, 32)));
    // Zoomed in again, the one that failed is tried again.
    {
        let host = e.library_host().unwrap();
        let compare = &mut host.ui.compare;
        compare.select = Some(failing);
        compare.panes[0].zoom.on = true;
        compare.retry_zoomed();
    }
    compare_frame(&mut e, &[failing]);
    settle(&mut e);
    assert_eq!(renders_of(&path_of(&e, failing)), 2);
    // A new edit is built again.
    save_edit(&mut e, a, 1.);
    assert_eq!(compare_frame(&mut e, &[a]), [Some(false)]);
    settle(&mut e);
    assert_eq!(compare_frame(&mut e, &[a]), [Some(true)]);
    assert_eq!(renders_of(&path_of(&e, a)), 2);
}

/// A 1:1 preview already waiting in the queue is waited for, not asked for
/// again; once builds are stopped the photo shows none rather than waiting;
/// clearing the 1:1 previews has them built again.
#[test]
fn compare_waits_for_a_queued_one_to_one_preview_and_hears_of_stop() {
    let (_dir, mut e, ids, _cache) = editor(&["slow-cmp.ARW", "waiting.ARW"]);
    let [slow, waiting] = ids[..] else {
        panic!("two photos")
    };
    let slow_path = path_of(&e, slow);
    hold(&slow_path);
    e.build_previews(&ids, PreviewKind::OneToOne).unwrap();
    wait_started(&slow_path);
    assert_eq!(compare_frame(&mut e, &[waiting]), [Some(false)]);
    assert!(e.library_host().unwrap().ui.compare.building);
    e.core.preview_builds.builder.as_ref().unwrap().cancel();
    release(&slow_path);
    settle(&mut e);
    compare_frame(&mut e, &[waiting]);
    assert!(!e.library_host().unwrap().ui.compare.building);
    assert_eq!(renders_of(&path_of(&e, waiting)), 0);
    e.clear_previews(PreviewKind::OneToOne);
    wait_one_to_one_dropped(&e);
    assert_eq!(compare_frame(&mut e, &[waiting]), [Some(false)]);
    settle(&mut e);
    assert_eq!(compare_frame(&mut e, &[waiting]), [Some(true)]);
    assert_eq!(renders_of(&path_of(&e, waiting)), 1);
}

/// Waits until the worker has discarded, cleared or expired 1:1 previews.
fn wait_one_to_one_dropped(e: &Editor) {
    let builder = e.core.preview_builds.builder.as_ref().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !builder.one_to_one_dropped() {
        assert!(
            Instant::now() < until,
            "the 1:1 previews were never dropped"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Discarding a 1:1 preview while the worker is busy leaves it stored until
/// the worker gets to it; only then does Compare look it up again, and build
/// it again rather than keep reading a preview that is gone. Standard
/// previews cleared don't touch Compare's, and with Compare closed nothing is
/// built for it.
#[test]
fn compare_looks_up_a_discarded_one_to_one_preview_once_it_is_gone() {
    let (_dir, mut e, ids, _cache) = editor(&["kept-discard.ARW", "slow-discard.ARW"]);
    let [kept, slow] = ids[..] else {
        panic!("two photos")
    };
    compare_frame(&mut e, &[kept]);
    settle(&mut e);
    assert_eq!(compare_frame(&mut e, &[kept]), [Some(true)]);
    let slow_path = path_of(&e, slow);
    hold(&slow_path);
    e.build_previews(&[slow], PreviewKind::OneToOne).unwrap();
    wait_started(&slow_path);
    e.discard_previews(&[kept], &[PreviewKind::OneToOne]);
    // Not discarded yet: still read where it is.
    assert_eq!(compare_frame(&mut e, &[kept]), [Some(true)]);
    release(&slow_path);
    wait_one_to_one_dropped(&e);
    assert_eq!(compare_frame(&mut e, &[kept]), [Some(false)]);
    settle(&mut e);
    assert_eq!(compare_frame(&mut e, &[kept]), [Some(true)]);
    assert_eq!(renders_of(&path_of(&e, kept)), 2);
    // Standard previews cleared leave the 1:1 ones found.
    e.clear_previews(PreviewKind::Standard);
    settle(&mut e);
    assert!(
        !e.core
            .preview_builds
            .builder
            .as_ref()
            .unwrap()
            .one_to_one_dropped()
    );
    // Compare closed: what it wanted last is not built.
    e.discard_previews(&[kept], &[PreviewKind::OneToOne]);
    wait_one_to_one_dropped(&e);
    e.core.library.as_mut().unwrap().view = crate::app::library::core::View::Grid;
    let stamp = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .edit_stamp(kept)
        .unwrap();
    e.library_host().unwrap().ui.compare.wants = vec![(kept, stamp)];
    e.compare_one_to_one();
    settle(&mut e);
    assert_eq!(renders_of(&path_of(&e, kept)), 2);
}

/// On the frame Compare queues a 1:1 preview from idle, `compare.building`
/// already reflects the running build so `compare_pane` shows "Building…"
/// rather than the failed-build prompt.
#[test]
fn compare_reports_building_on_the_frame_it_queues_a_one_to_one_preview() {
    let (_dir, mut e, ids, _cache) = editor(&["slow-building-flag.ARW"]);
    let photo = ids[0];
    let path = path_of(&e, photo);
    hold(&path);
    assert_eq!(compare_frame(&mut e, &[photo]), [Some(false)]);
    let building = e.library_host().unwrap().ui.compare.building;
    release(&path);
    settle(&mut e);
    assert!(
        building,
        "compare.building must be true right after compare_one_to_one queues a build"
    );
}

/// The camera's preview stands in for a RAW's 1:1 preview framed as its
/// edit frames it: not at all with the raw defaults; and not in place of a
/// Lightroom edit, whose crop and turn aren't worked out without the RAW's
/// metadata, so that the lens never maps the whole preview onto a cropped
/// thumbnail.
#[test]
fn a_lightroom_edit_leaves_the_camera_preview_unframed() {
    use crate::raw_defaults::{DefaultChoice, RawDefaults};
    let raw = Path::new("photo.RAF");
    let wrap = |s: RawDefaults| DevelopDefaults::with_presets(s, |_| None);
    let defaults = wrap(RawDefaults::default());
    let none = EditRecord::default();
    assert_eq!(
        stand_in_framing(&none, raw, &defaults, Some("Fujifilm X-T5")),
        Some(Framing::default())
    );
    let lightroom = EditRecord {
        lightroom: Some("s = { CropLeft = 0.5 }".into()),
        ..Default::default()
    };
    assert_eq!(
        stand_in_framing(&lightroom, raw, &defaults, Some("Fujifilm X-T5")),
        None
    );
    let preset = DefaultChoice::Preset {
        id: "crop-preset".into(),
        name: "Crop".into(),
    };
    let master_preset = wrap(RawDefaults {
        master: preset.clone(),
        ..Default::default()
    });
    assert_eq!(
        stand_in_framing(&none, raw, &master_preset, Some("Fujifilm X-T5")),
        None
    );
    let mut camera_preset = RawDefaults::default();
    camera_preset.set_camera("Fujifilm X-T5", preset.clone());
    let camera_preset_disabled = wrap(camera_preset.clone());
    assert_eq!(
        stand_in_framing(&none, raw, &camera_preset_disabled, Some("Fujifilm X-T5")),
        Some(Framing::default()),
        "disabled camera overrides do not withhold framing"
    );
    camera_preset.camera_overrides = true;
    let camera_preset = wrap(camera_preset);
    assert_eq!(
        stand_in_framing(&none, raw, &camera_preset, Some("Fujifilm X-T5")),
        None
    );
    assert_eq!(
        stand_in_framing(&none, raw, &camera_preset, Some("Canon EOS R5")),
        Some(Framing::default()),
        "a preset for another brand does not withhold framing for this camera"
    );
    let mut alias_preset = RawDefaults {
        camera_overrides: true,
        ..Default::default()
    };
    alias_preset.set_camera("Canon EOS Rebel T8i", preset.clone());
    let alias_preset = wrap(alias_preset);
    assert_eq!(
        stand_in_framing(&none, raw, &alias_preset, Some("EOS 850D")),
        None,
        "a regional camera alias without brand cannot rule out a framing preset"
    );
    let mut style_preset = RawDefaults::default();
    style_preset.set_style("Fujifilm X-T5", "Acros", preset);
    let style_preset = wrap(style_preset);
    assert_eq!(
        stand_in_framing(&none, raw, &style_preset, Some("Fujifilm X-T5")),
        None
    );
    assert_eq!(
        stand_in_framing(&none, raw, &style_preset, Some("X-T5")),
        None,
        "model-only catalog camera name matches make+model style preset"
    );
    assert_eq!(
        stand_in_framing(&none, raw, &style_preset, Some("Canon EOS R5")),
        Some(Framing::default()),
        "a picture-style preset for another brand does not withhold framing"
    );
    assert_eq!(
        stand_in_framing(&none, raw, &style_preset, None),
        None,
        "unknown camera conservatively withholds framing when any style preset exists"
    );
    // A JPEG's file stands in as a RAW's camera preview does, and is framed
    // the same way: the raw defaults don't frame it, and a Lightroom edit's
    // crop isn't worked out.
    let marker_defaults = DevelopDefaults::with_presets(
        RawDefaults {
            apply_aspect_marker: true,
            ..Default::default()
        },
        |_| None,
    );
    assert_eq!(
        stand_in_framing(&none, raw, &marker_defaults, Some("Sony ILCE-7M5")),
        None,
        "apply_aspect_marker must withhold uncropped RAW stand-in framing"
    );
    let jpeg = Path::new("photo.jpg");
    assert_eq!(
        stand_in_framing(&none, jpeg, &marker_defaults, Some("Sony ILCE-7M5")),
        Some(Framing::default()),
        "raw defaults never frame rendered JPEGs"
    );
    assert_eq!(
        stand_in_framing(&none, jpeg, &master_preset, Some("Fujifilm X-T5")),
        Some(Framing::default())
    );
    assert_eq!(
        stand_in_framing(&lightroom, jpeg, &master_preset, Some("Fujifilm X-T5")),
        None
    );
}

/// A JPEG's file, standing in for its edit's previews in the magnifier, is
/// framed as its edit frames it: turned and cropped as the thumbnail is.
#[test]
fn a_jpeg_s_file_is_framed_as_its_edit_frames_it() {
    let (_dir, mut e, ids, _cache) = editor(&["a.JPG"]);
    let a = ids[0];
    let path = path_of(&e, a);
    let recipe = Recipe {
        rotation: 1,
        crop: [0.1, 0.2, 0.9, 0.8],
        ..Default::default()
    };
    let library = e.core.library.as_mut().unwrap();
    library
        .session
        .save_edit(
            a,
            &path,
            &crate::storage::Identity::read(&path).unwrap(),
            &recipe,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )
        .unwrap();
    let stamp = library.session.catalog().edit_stamp(a).unwrap();
    let found = e.look_up_one_to_one(a, stamp).unwrap().unwrap();
    assert_eq!(found.framing, Some(Framing::of(&recipe)));
}

#[test]
fn preview_build_identity_changes_only_for_hdr_edits_under_sdr_rendition() {
    use crate::model::hdr::SdrRenditionMode;
    use rawmakase_app::app::library::preview_build_worker::identity_with_options;

    let defaults = Default::default();
    let demosaic = Demosaic::default();

    let sdr_record = EditRecord {
        recipe: Some(crate::model::stored_recipe::to_text(&Recipe {
            exposure: 0.4,
            ..Default::default()
        })),
        ..Default::default()
    };
    let mut hdr_recipe = Recipe {
        exposure: 0.4,
        ..Default::default()
    };
    hdr_recipe.hdr.enabled = true;
    let hdr_record = EditRecord {
        recipe: Some(crate::model::stored_recipe::to_text(&hdr_recipe)),
        ..Default::default()
    };

    assert_eq!(
        identity_with_options(
            &sdr_record,
            &defaults,
            "",
            demosaic,
            None,
            SdrRenditionMode::HdrOff
        ),
        identity_with_options(
            &sdr_record,
            &defaults,
            "",
            demosaic,
            None,
            SdrRenditionMode::CameraRaw
        ),
        "SDR edits keep identical Standard/1:1 preview identity"
    );
    assert_ne!(
        identity_with_options(
            &hdr_record,
            &defaults,
            "",
            demosaic,
            None,
            SdrRenditionMode::HdrOff
        ),
        identity_with_options(
            &hdr_record,
            &defaults,
            "",
            demosaic,
            None,
            SdrRenditionMode::CameraRaw
        ),
        "HDR edits must get distinct Standard/1:1 preview identity under Camera Raw SDR"
    );
}
