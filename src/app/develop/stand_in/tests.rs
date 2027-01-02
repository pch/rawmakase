use super::*;
use crate::app::develop::stand_in::StandIns;
use crate::app::testing::editor_with_catalog;
use crate::app::worker::Event;
use crate::catalog::preview_cache::{PreviewCache, PreviewKind, Stamp};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// An editor with a catalog of `names`, its stored previews in its own folder.
fn editor(names: &[&str]) -> (tempfile::TempDir, Editor, Vec<PhotoId>, PathBuf) {
    let (dir, mut e, ids) = editor_with_catalog(names).unwrap();
    let cache = dir.path().join("previews.sqlite3");
    let previews = crate::catalog::preview_cache::Previews::new(cache.clone());
    let tx = e.core.tx.clone();
    e.core.stand_ins = StandIns::new(
        move |stand_in| {
            let _ = tx.send(Event::StandIn(Box::new(stand_in)));
        },
        e.core.wake.clone(),
        previews.clone(),
    );
    e.core.preview_builds.previews = previews.clone();
    if let Some(ui) = e.library_ui.as_mut() {
        ui.set_loupe_previews_for_tests(e.core.wake.clone(), previews);
    }
    (dir, e, ids, cache)
}
/// Stores a `kind` preview of `photo` for the edit it has now, `size` pixels
/// wide and high, filled with `color`.
fn store_kind(
    e: &Editor,
    cache: &Path,
    photo: PhotoId,
    kind: PreviewKind,
    size: (u32, u32),
    color: u8,
) {
    let wanted = e.stand_in_for(photo).unwrap();
    let edge = match kind {
        PreviewKind::Standard => 2048,
        PreviewKind::OneToOne => 0,
    };
    PreviewCache::open(cache)
        .unwrap()
        .store_sized(
            &wanted.path,
            &wanted.identity,
            kind,
            &Stamp::read(&wanted.path).unwrap(),
            edge,
            &image::RgbImage::from_pixel(size.0, size.1, image::Rgb([color; 3])),
        )
        .unwrap();
}
/// Stores a Standard preview of `photo` for the edit it has now, `color` throughout.
fn store(e: &Editor, cache: &Path, photo: PhotoId, color: u8) {
    store_kind(e, cache, photo, PreviewKind::Standard, (40, 20), color);
}
/// Starts loading `photo` as `load_raw` does, without decoding anything.
fn open(e: &mut Editor, photo: PhotoId, neighbour: Option<PhotoId>) -> u64 {
    e.core.document.catalog_photo = Some(photo);
    e.preview.clear_document();
    let (id, _) = e.core.document.start_load();
    e.request_stand_ins(id, photo, neighbour);
    id
}
/// Takes events until `done`, or fails after a while.
fn until(e: &mut Editor, done: impl Fn(&Editor) -> bool) {
    let ctx = e.context.clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(e) {
        assert!(Instant::now() < deadline, "never happened");
        std::thread::sleep(Duration::from_millis(2));
        e.events(&ctx);
    }
}
fn embedded(e: &mut Editor, load: u64) {
    e.core
        .tx
        .send(Event::Embedded {
            id: load,
            image: image::RgbImage::new(30, 20),
        })
        .unwrap();
    let ctx = e.context.clone();
    e.events(&ctx);
}
fn live_render(e: &mut Editor) {
    let ctx = e.context.clone();
    e.set_pixels(&ctx, false, [2, 2], &[0; 12], None, None);
}

#[test]
fn the_stored_preview_shows_before_or_after_the_embedded_one() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    store(&e, &cache, ids[0], 200);
    // The stored preview first: the embedded JPEG is then ignored.
    let load = open(&mut e, ids[0], None);
    until(&mut e, |e| e.preview.stand_in.is_some());
    embedded(&mut e, load);
    assert!(e.preview.standing_in());
    assert!(e.preview.texture.is_none());
    // The embedded JPEG first: the stored preview replaces it.
    e.preview.clear_document();
    let (load, _) = e.core.document.start_load();
    embedded(&mut e, load);
    assert!(e.preview.texture.is_some() && e.preview.embedded);
    e.request_stand_ins(load, ids[0], None);
    until(&mut e, |e| e.preview.stand_in.is_some());
    assert!(e.preview.standing_in());
    // Nothing that reads the photo sees it.
    assert!(e.preview.samples.is_none() && e.core.document.full().is_none());
    // The first render takes over.
    live_render(&mut e);
    assert!(!e.preview.standing_in());
    assert!(e.preview.stand_in.is_none());
}

/// A load that fails after the camera's preview was shown (a network share
/// gone while the whole file is read) takes the preview and its "developing"
/// status down, so the photo shows it couldn't be opened.
#[test]
fn a_failed_load_takes_the_embedded_preview_down() {
    let (_dir, mut e, ids, _cache) = editor(&["a.ARW"]);
    let load = open(&mut e, ids[0], None);
    embedded(&mut e, load);
    assert!(e.preview.texture.is_some() && e.preview.embedded);
    e.core
        .tx
        .send(Event::Failed {
            id: load,
            task: crate::app::worker::TaskKind::Load,
            error: "disconnected".into(),
        })
        .unwrap();
    let ctx = e.context.clone();
    e.events(&ctx);
    assert_eq!(e.core.document.failed.as_deref(), Some("disconnected"));
    assert!(e.preview.texture.is_none());
    assert!(!e.preview.embedded);
    assert!(e.preview.status.is_empty());
}

#[test]
fn a_stored_preview_for_an_old_load_or_after_the_first_render_is_dropped() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    store(&e, &cache, ids[0], 200);
    let first = open(&mut e, ids[0], None);
    let image = PackedRgba::from_rgb([4, 4], &[255; 48]);
    let wanted = e.stand_in_for(ids[0]).unwrap();
    // Opened another photo meanwhile.
    open(&mut e, ids[1], None);
    let ctx = e.context.clone();
    e.stand_in_ready(
        &ctx,
        StandIn::new(Some(first), wanted.clone(), image.clone()),
    );
    assert!(e.preview.stand_in.is_none());
    // Rendered before it arrived.
    let load = open(&mut e, ids[0], None);
    live_render(&mut e);
    e.stand_in_ready(&ctx, StandIn::new(Some(load), wanted, image));
    assert!(e.preview.stand_in.is_none());
}

#[test]
fn a_preview_stored_for_another_edit_is_not_shown() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    store(&e, &cache, ids[0], 200);
    // The edit changes after the preview was built.
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .save_edit(
            ids[0],
            &path,
            &crate::storage::Identity::read(&path).unwrap(),
            &Default::default(),
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )
        .unwrap();
    // The neighbour's, which exists, arrives; the photo's own never does.
    store(&e, &cache, ids[1], 100);
    open(&mut e, ids[0], Some(ids[1]));
    until(&mut e, |e| e.core.stand_ins.prepared_len() > 0);
    assert!(e.preview.stand_in.is_none());
}

#[test]
fn the_neighbour_is_prepared_beside_the_photo_and_shown_at_once() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    store(&e, &cache, ids[0], 200);
    store(&e, &cache, ids[1], 100);
    // Asking for the neighbour never replaces the photo's own request.
    open(&mut e, ids[0], Some(ids[1]));
    until(&mut e, |e| {
        e.preview.stand_in.is_some() && e.core.stand_ins.prepared_len() == 1
    });
    // Moving on shows the prepared one in the first frame.
    open(&mut e, ids[1], None);
    assert!(e.preview.standing_in());
    assert_eq!(e.core.stand_ins.prepared_len(), 0);
}

#[test]
fn an_offline_raw_in_the_loupe_gets_its_stored_preview_identity() {
    let (_dir, mut e, ids, _) = editor(&["a.ARW"]);
    let wanted = e.stand_in_for(ids[0]).unwrap();
    std::fs::remove_file(&wanted.path).unwrap();
    let mut library = e.library_host().unwrap();
    library.refresh().unwrap();
    library.wait_for_availability();
    library.select(Some(ids[0]));
    library.open_loupe();
    e.loupe_stored_preview();
    let stored = e.core.library.as_ref().unwrap().loupe_stored().unwrap();
    assert_eq!(
        (stored.photo, stored.identity.as_str()),
        (ids[0], wanted.identity.as_str())
    );
}

/// An edited JPEG is developed, so it has a stored preview as a RAW does; an
/// unedited one, shown as its file is, has none.
#[test]
fn an_edited_jpeg_has_a_stored_preview_and_an_unedited_one_does_not() {
    let (_dir, mut e, ids, _) = editor(&["a.jpg"]);
    assert!(e.stand_in_for(ids[0]).is_none());
    let library = e.core.library.as_mut().unwrap();
    let path = library.photo(ids[0]).unwrap().path.clone();
    library
        .session
        .save_edit(
            ids[0],
            &path,
            &crate::storage::Identity::read(&path).unwrap(),
            &Default::default(),
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )
        .unwrap();
    let wanted = e.stand_in_for(ids[0]).expect("a stored preview");
    // Offline in the Loupe, it is shown.
    std::fs::remove_file(&path).unwrap();
    let mut library = e.library_host().unwrap();
    library.refresh().unwrap();
    library.wait_for_availability();
    library.select(Some(ids[0]));
    library.open_loupe();
    e.loupe_stored_preview();
    let stored = e.core.library.as_ref().unwrap().loupe_stored().unwrap();
    assert_eq!(
        (stored.photo, stored.identity.as_str()),
        (ids[0], wanted.identity.as_str())
    );
}

#[test]
fn a_load_that_fails_lets_go_of_the_stored_preview() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    store(&e, &cache, ids[0], 200);
    let load = open(&mut e, ids[0], None);
    until(&mut e, |e| e.preview.stand_in.is_some());
    e.core
        .tx
        .send(Event::Failed {
            id: load,
            task: crate::app::worker::TaskKind::Load,
            error: "unreadable".into(),
        })
        .unwrap();
    let ctx = e.context.clone();
    e.events(&ctx);
    assert!(!e.preview.standing_in());
}

#[test]
fn a_first_render_of_a_region_takes_over_too() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    store(&e, &cache, ids[0], 200);
    open(&mut e, ids[0], None);
    until(&mut e, |e| e.preview.stand_in.is_some());
    let ctx = e.context.clone();
    e.set_pixels(&ctx, true, [2, 2], &[0; 12], None, None);
    assert!(!e.preview.standing_in());
}

#[test]
fn a_stored_preview_arriving_after_a_region_render_is_dropped() {
    let (_dir, mut e, ids, _) = editor(&["a.ARW"]);
    let load = open(&mut e, ids[0], None);
    let ctx = e.context.clone();
    e.set_pixels(&ctx, true, [2, 2], &[0; 12], None, None);
    let wanted = e.stand_in_for(ids[0]).unwrap();
    e.stand_in_ready(
        &ctx,
        StandIn::new(Some(load), wanted, PackedRgba::from_rgb([4, 4], &[255; 48])),
    );
    assert!(e.preview.stand_in.is_none());
}

#[test]
fn stepping_onto_a_neighbour_prepared_ahead_does_not_hang() {
    let (dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    store(&e, &cache, ids[1], 200);
    open(&mut e, ids[0], Some(ids[1]));
    until(&mut e, |e| e.core.stand_ins.prepared_len() > 0);
    e.core.module = crate::app::Module::Develop;
    // → in Develop, as a key: showing the prepared preview uploads a texture,
    // which must not happen while the frame's input is locked (issue 455).
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let ctx = e.context.clone();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: [true, false]
                    .map(|pressed| egui::Event::Key {
                        key: egui::Key::ArrowRight,
                        physical_key: Some(egui::Key::ArrowRight),
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                    .into(),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        let _ = done_tx.send((
            e.core.document.catalog_photo,
            e.preview.stand_in.is_some(),
            dir,
        ));
    });
    let (photo, standing_in, _dir) = done_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the frame never finished");
    assert_eq!(photo, Some(ids[1]));
    assert!(standing_in);
}

#[test]
fn stand_in_packed_rgba_to_color_image_reuses_allocation_in_place() {
    let rgb = [10u8, 20, 30, 200, 150, 100];
    let buf = PackedRgba::from_rgb([2, 1], &rgb);
    let ptr = buf.as_ptr() as usize;
    let color = color_image_from_packed(buf);
    assert_eq!(color.size, [2, 1]);
    assert_eq!(color.pixels.as_ptr() as usize, ptr);
    assert_eq!(
        color.pixels,
        vec![
            egui::Color32::from_rgb(10, 20, 30),
            egui::Color32::from_rgb(200, 150, 100),
        ]
    );
}

fn draw_library_frame(e: &mut Editor) -> Vec<String> {
    fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1200., 800.),
            )),
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    let mut texts = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut texts);
    }
    texts
}

#[test]
fn online_raw_loupe_uses_current_standard_preview_without_opening_develop() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    // Without a stored Standard preview, an online RAW still routes through Develop.
    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    e.loupe_stored_preview();
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );

    // Once current Standard previews exist for both photos, Loupe serves photo 0
    // directly from its Standard preview without opening Develop and records
    // photo 1 as the prefetched neighbor.
    store(&e, &cache, ids[0], 180);
    store(&e, &cache, ids[1], 120);
    e.core.library.as_mut().unwrap().forget_loupe_stored();
    e.loupe_stored_preview();
    let stored = e.core.library.as_ref().unwrap().loupe_stored().unwrap();
    assert!(stored.has_standard && stored.one_to_one_size.is_none() && stored.use_stored);
    assert_eq!(stored.next.as_ref().map(|(id, ..)| *id), Some(ids[1]));
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);

    // Drawing the Library Loupe loads the Standard preview without opening the
    // RAW in Develop.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = draw_library_frame(&mut e);
        if e.library_host_ref()
            .and_then(|l| l.loupe_texture_size_for_tests())
            .is_some()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Loupe never showed Standard preview"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(e.core.document.catalog_photo, None);
    assert!(e.library_host_ref().unwrap().loupe_develops().is_none());
}

#[test]
fn online_raw_loupe_zoom_uses_one_to_one_preview_or_falls_back_to_develop() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    store(&e, &cache, ids[0], 180);
    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    e.loupe_stored_preview();
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);

    // Zooming in without a 1:1 preview falls back to Develop's live viewport.
    e.set_zoom(1.0);
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );
    // Returning to Fit restores preview-backed Loupe.
    e.set_zoom(0.0);
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);
    // Turning on the magnifier without a 1:1 preview also falls back to Develop.
    e.view.magnifier.on = true;
    e.loupe_stored_preview();
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );
    e.view.magnifier.on = false;

    // Once a current 1:1 preview exists, both zoom and magnifier stay in the
    // Loupe's preview-backed viewer without opening Develop or showing an
    // offline notice.
    store_kind(&e, &cache, ids[0], PreviewKind::OneToOne, (300, 200), 160);
    e.core.library.as_mut().unwrap().forget_loupe_stored();
    e.view.zoom.on = true;
    e.view.zoom.level = 1.0;
    e.loupe_stored_preview();
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);
    let deadline = Instant::now() + Duration::from_secs(10);
    let texts = loop {
        let texts = draw_library_frame(&mut e);
        if e.library_ui
            .as_ref()
            .and_then(|ui| ui.loupe_regions_full_for_tests())
            == Some([300, 200])
        {
            break texts;
        }
        assert!(Instant::now() < deadline, "1:1 region never loaded");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(e.core.document.catalog_photo, None);
    assert!(
        !texts.iter().any(|t| t.contains("Offline")),
        "online 1:1 zoom must not claim the photo is offline: {texts:?}"
    );
}

#[test]
fn online_raw_loupe_falls_back_to_develop_on_edit_change_unsaved_edit_and_hdr() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    store(&e, &cache, ids[0], 180);
    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    e.loupe_stored_preview();
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);

    // An unsaved Develop edit forces live Develop rendering even while the old
    // saved edit still has a Standard preview.
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.edit.save_state_mut().mark_changed();
    e.loupe_stored_preview();
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );
    e.core.document.edit.save_state_mut().saved();
    e.loupe_stored_preview();
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);

    // Saving a new HDR edit invalidates the old Standard preview (via edit_stamp).
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let mut recipe = crate::model::recipe::Recipe {
        exposure: 0.5,
        ..Default::default()
    };
    recipe.hdr.enabled = true;
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .save_edit(
            ids[0],
            &path,
            &crate::storage::Identity::read(&path).unwrap(),
            &recipe,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )
        .unwrap();
    e.loupe_stored_preview();
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );

    // Once the HDR edit's Standard preview is built: SDR displays use it, while
    // an HDR-capable display keeps live rendering so HDR highlights aren't lost.
    store(&e, &cache, ids[0], 150);
    e.core.library.as_mut().unwrap().forget_loupe_stored();
    e.view.hdr_display = crate::app::shell::display::HdrDisplay::default();
    e.loupe_stored_preview();
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);
    e.view.hdr_display = crate::app::shell::display::HdrDisplay {
        headroom: 4.,
        potential: 4.,
        float_surface: true,
        hdr_switched_off: false,
        sdr_float_surface: false,
        passes_peak: false,
    };
    e.loupe_stored_preview();
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );
}

#[test]
fn online_raw_loupe_falls_back_to_develop_when_stored_preview_fails_to_load() {
    let (dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    // Store both Standard and 1:1 previews for photo 0 (and nothing for neighbor
    // photo 1) so we exercise: (a) `set_display` preserving `loupe_stored`,
    // (b) `same` hitting the cache even when the neighbor has no preview, and
    // (c) `fit_failed` falling back cleanly without looping even when both
    // `has_standard` and `has_one_to_one` were true and rows remain in the
    // lookup cache.
    store(&e, &cache, ids[0], 180);
    store_kind(&e, &cache, ids[0], PreviewKind::OneToOne, (300, 200), 160);
    // Point Loupe's worker at an empty preview database so `loupe_stored_preview`
    // sees both previews present while `stored()` fails on read.
    let empty_cache = dir.path().join("empty-previews.sqlite3");
    PreviewCache::open(&empty_cache).unwrap();
    e.library_ui.as_mut().unwrap().set_loupe_previews_for_tests(
        e.core.wake.clone(),
        crate::catalog::preview_cache::Previews::new(empty_cache),
    );
    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    e.loupe_stored_preview();
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);
    let stored = e.core.library.as_ref().unwrap().loupe_stored().unwrap();
    assert!(stored.has_standard && stored.one_to_one_size.is_some() && stored.next.is_none());

    let deadline = Instant::now() + Duration::from_secs(10);
    while e.core.library.as_ref().unwrap().loupe_develops().is_none() {
        let _ = draw_library_frame(&mut e);
        assert!(
            Instant::now() < deadline,
            "Loupe never fell back to Develop after stored preview read failed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );
    let stored = e.core.library.as_ref().unwrap().loupe_stored().unwrap();
    assert!(stored.standard_failed && stored.one_to_one_failed);
    // Drawing another frame must keep the failure flags (despite `set_display`
    // and the preview-less neighbor) and give Develop a non-zero viewport.
    let _ = draw_library_frame(&mut e);
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );
    assert!(
        e.view.viewport.x > 0. && e.view.viewport.y > 0.,
        "handoff viewport must have non-zero size: {:?}",
        e.view.viewport
    );
    assert!(
        !e.core.messages.line().contains("Preview unavailable"),
        "online fallback must not show a spurious preview-unavailable warning: {}",
        e.core.messages.line()
    );
}

#[test]
fn preview_backed_loupe_fit_level_uses_full_dimensions_and_toggle_magnifier_syncs() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    store_kind(&e, &cache, ids[0], PreviewKind::Standard, (40, 20), 180);
    store_kind(&e, &cache, ids[0], PreviewKind::OneToOne, (4000, 2000), 180);
    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = draw_library_frame(&mut e);
        if e.library_host_ref()
            .and_then(|l| l.loupe_texture_size_for_tests())
            .is_some()
        {
            break;
        }
        assert!(Instant::now() < deadline, "Standard preview never loaded");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Fit level must reflect the 4000x2000 full photo (around 0.25-0.30 in a
    // 1200x800 window), not the 40x20 Standard preview (~25.0).
    let fit = e.fit_level().expect("fit_level at Fit");
    assert!(
        fit < 0.5,
        "fit_level should use full 4000x2000 dimensions, not the 40x20 Standard preview: {fit}"
    );
    // Drop the 1:1 preview so toggling the magnifier must switch to Develop
    // immediately inside `toggle_magnifier()`.
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    PreviewCache::open(&cache)
        .unwrap()
        .discard(&[path], PreviewKind::OneToOne)
        .unwrap();
    e.core.library.as_mut().unwrap().forget_loupe_stored();
    e.loupe_stored_preview();
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);
    e.toggle_magnifier();
    assert!(e.view.magnifier.on);
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0]),
        "toggle_magnifier must immediately hand off to Develop when no 1:1 preview exists"
    );
}

#[test]
fn offline_raw_magnifier_stays_unblocked_across_frames_with_set_display() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    store_kind(&e, &cache, ids[0], PreviewKind::OneToOne, (300, 200), 160);
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    std::fs::remove_file(&path).unwrap();
    {
        let mut library = e.library_host().unwrap();
        library.refresh().unwrap();
        library.wait_for_availability();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    let _ = draw_library_frame(&mut e);
    // `set_display` runs before shortcuts in `Editor::draw`; it must not clear
    // `loupe_stored` and block `Shift+Z` on an offline RAW with a stored preview.
    e.core.library.as_mut().unwrap().set_display(None);
    assert_eq!(e.magnifier_blocked(), None);
}

#[test]
fn opening_loupe_from_grid_does_not_open_develop_when_standard_preview_exists() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    store(&e, &cache, ids[0], 180);
    e.library_host().unwrap().select(Some(ids[0]));
    // Draw one Grid frame first so `loupe_stored` is None.
    let _ = draw_library_frame(&mut e);
    assert!(e.core.library.as_ref().unwrap().loupe_stored().is_none());
    // Press E (or click Loupe in the toolbar): `loupe_stored_preview` resolves
    // before `loupe_viewport` runs, so Develop never opens the RAW.
    e.library_host().unwrap().open_loupe();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = draw_library_frame(&mut e);
        if e.library_host_ref()
            .and_then(|l| l.loupe_texture_size_for_tests())
            .is_some()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Loupe never showed Standard preview"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(e.core.document.catalog_photo, None);
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);
}

#[test]
fn online_raw_loupe_magnifier_at_fit_uses_one_to_one_and_falls_back_on_read_failure() {
    let (dir, mut e, ids, cache) = editor(&["a.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    store_kind(&e, &cache, ids[0], PreviewKind::Standard, (80, 60), 180);
    store_kind(&e, &cache, ids[0], PreviewKind::OneToOne, (400, 300), 160);
    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    // Enable parked magnifier at Fit (`zoom.on == false`) so `regions.request`
    // is never called; the magnifier must still read the 1:1 preview lens.
    e.view.magnifier.on = true;
    e.view
        .magnifier
        .set_mode(crate::app::view::magnifier::Mode::Parked);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = draw_library_frame(&mut e);
        if e.library_ui
            .as_ref()
            .is_some_and(|ui| ui.loupe_lens_loaded_for_tests())
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Magnifier at Fit never loaded 1:1 preview lens"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(e.core.document.catalog_photo, None);
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);

    // Now point Loupe's worker at a cache that has only the Standard preview
    // (1:1 evicted/unreadable) while `loupe_stored_preview` still sees 1:1.
    // The magnifier at Fit must request the lens, detect `lens_unreadable`,
    // and fall back cleanly to Develop.
    let no_one_to_one = dir.path().join("only-standard.sqlite3");
    store_kind(
        &e,
        &no_one_to_one,
        ids[0],
        PreviewKind::Standard,
        (80, 60),
        180,
    );
    e.library_ui.as_mut().unwrap().set_loupe_previews_for_tests(
        e.core.wake.clone(),
        crate::catalog::preview_cache::Previews::new(no_one_to_one),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while e.core.library.as_ref().unwrap().loupe_develops().is_none() {
        let _ = draw_library_frame(&mut e);
        assert!(
            Instant::now() < deadline,
            "Magnifier at Fit never fell back to Develop when 1:1 read failed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );
    assert!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .loupe_stored()
            .unwrap()
            .one_to_one_failed
    );
}

#[test]
fn online_raw_loupe_with_ai_denoise_renders_live_even_with_cached_previews() {
    let (_dir, mut e, ids, cache) = editor(&["a.ARW", "b.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;

    let save_ai = |e: &mut Editor, id: PhotoId, enabled: bool, amount: f32, detail: bool| {
        let path = e
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(id)
            .unwrap()
            .path
            .clone();
        let mut recipe = crate::model::recipe::Recipe {
            exposure: 0.25,
            ..Default::default()
        };
        recipe.ai_denoise.enabled = enabled;
        recipe.ai_denoise.amount = amount;
        recipe.panels.set(
            crate::model::panels::Panel::Detail,
            if detail {
                crate::model::panels::PanelState::On
            } else {
                crate::model::panels::PanelState::Off
            },
        );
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
    };

    // Enable AI Denoise on photo 0 and store both Standard and 1:1 previews.
    save_ai(&mut e, ids[0], true, 0.5, true);
    store_kind(&e, &cache, ids[0], PreviewKind::Standard, (80, 60), 180);
    store_kind(&e, &cache, ids[0], PreviewKind::OneToOne, (300, 200), 160);
    // Also give neighbor photo 1 AI Denoise + Standard preview.
    save_ai(&mut e, ids[1], true, 0.5, true);
    store_kind(&e, &cache, ids[1], PreviewKind::Standard, (80, 60), 120);

    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    e.loupe_stored_preview();
    let stored = e.core.library.as_ref().unwrap().loupe_stored().unwrap();
    assert!(stored.requires_live);
    assert!(!stored.use_stored);
    assert!(
        stored.next.is_none(),
        "AI-denoised neighbor must not be prefetched for stored Loupe"
    );
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );

    // Re-syncing mode (zoom/magnifier/HDR changes) must never re-enable stored
    // mode for an AI-denoised online RAW.
    e.sync_loupe_stored_mode();
    assert_eq!(
        e.core.library.as_ref().unwrap().loupe_develops(),
        Some(ids[0])
    );

    // When offline, the photo still keeps its stored identity so the Loupe can
    // display the cached preview.
    e.core
        .library
        .as_mut()
        .unwrap()
        .availability
        .set_available(Default::default());
    e.loupe_stored_preview();
    let stored = e.core.library.as_ref().unwrap().loupe_stored().unwrap();
    assert!(!stored.available);
    assert!(stored.identity().is_some());
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);

    // Bring it back online with Detail switched off (AI Denoise no longer
    // renders): the stored preview is eligible again.
    let mut avail = std::collections::HashSet::new();
    for id in &ids {
        avail.insert(
            e.core
                .library
                .as_ref()
                .unwrap()
                .photo(*id)
                .unwrap()
                .path
                .clone(),
        );
    }
    e.core
        .library
        .as_mut()
        .unwrap()
        .availability
        .set_available(avail);
    save_ai(&mut e, ids[0], true, 0.5, false);
    store_kind(&e, &cache, ids[0], PreviewKind::Standard, (80, 60), 180);
    e.loupe_stored_preview();
    let stored = e.core.library.as_ref().unwrap().loupe_stored().unwrap();
    assert!(!stored.requires_live);
    assert!(stored.use_stored);
    assert_eq!(e.core.library.as_ref().unwrap().loupe_develops(), None);
}

#[test]
fn online_raw_loupe_zoom_keeps_preview_drawn_before_region_finishes() {
    fn drawn_textures(e: &mut Editor) -> Vec<egui::TextureId> {
        fn collect(shape: &egui::Shape, out: &mut Vec<egui::TextureId>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                other => out.push(other.texture_id()),
            }
        }
        let ctx = e.context.clone();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        let mut ids = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut ids);
        }
        ids
    }

    let (_dir, mut e, ids, cache) = editor(&["a.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    store_kind(&e, &cache, ids[0], PreviewKind::Standard, (80, 60), 180);
    store_kind(&e, &cache, ids[0], PreviewKind::OneToOne, (400, 300), 160);
    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    // Load the Standard preview at Fit so `ui.loupe` holds its own texture.
    let deadline = Instant::now() + Duration::from_secs(10);
    let preview_tex = loop {
        let _ = draw_library_frame(&mut e);
        if let Some(id) = e
            .library_ui
            .as_ref()
            .and_then(|ui| ui.loupe_texture_id_for_tests())
        {
            break id;
        }
        assert!(Instant::now() < deadline, "Standard preview never loaded");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(
        e.library_ui
            .as_ref()
            .and_then(|ui| ui.loupe_regions_full_for_tests()),
        None
    );

    // Suspend background reads so the 1:1 region read has not populated
    // `regions.full` yet, then toggle zoom on: the Standard preview must stay
    // drawn using `one_to_one_size` instead of blanking out.
    e.core.library.as_mut().unwrap().reads_suspended = true;
    e.set_zoom(1.0);
    let textures = drawn_textures(&mut e);
    let current_tex = e
        .library_ui
        .as_ref()
        .and_then(|ui| ui.loupe_texture_id_for_tests())
        .unwrap_or(preview_tex);
    assert_eq!(
        e.library_ui
            .as_ref()
            .and_then(|ui| ui.loupe_regions_full_for_tests()),
        None
    );
    assert!(
        textures.contains(&current_tex),
        "zooming an online stored 1:1 photo must keep its preview drawn while regions.full loads (current={current_tex:?}, drawn={textures:?})"
    );
}

#[test]
fn offline_stored_one_to_one_read_error_falls_back_to_fit_geometry() {
    fn preview_rects(e: &mut Editor, target: egui::TextureId) -> (Vec<egui::Rect>, Vec<String>) {
        fn collect(
            shape: &egui::Shape,
            target: egui::TextureId,
            rects: &mut Vec<egui::Rect>,
            texts: &mut Vec<String>,
        ) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    shapes.iter().for_each(|s| collect(s, target, rects, texts))
                }
                egui::Shape::Text(t) => texts.push(t.galley.text().to_owned()),
                other if other.texture_id() == target => rects.push(other.visual_bounding_rect()),
                _ => {}
            }
        }
        let ctx = e.context.clone();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        let (mut rects, mut texts) = (Vec::new(), Vec::new());
        for clipped in &output.shapes {
            collect(&clipped.shape, target, &mut rects, &mut texts);
        }
        (rects, texts)
    }

    let (dir, mut e, ids, cache) = editor(&["a.ARW"]);
    e.onboarding.visible = false;
    e.core.module = crate::app::Module::Library;
    store_kind(&e, &cache, ids[0], PreviewKind::Standard, (80, 60), 180);
    store_kind(&e, &cache, ids[0], PreviewKind::OneToOne, (4000, 3000), 160);
    // Remove the RAW from disk so availability genuinely treats the photo as
    // offline across frames, while `loupe_stored_preview` still records
    // `one_to_one_size = Some([4000, 3000])`.
    let raw_path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let only_standard = dir.path().join("only-standard-offline.sqlite3");
    store_kind(
        &e,
        &only_standard,
        ids[0],
        PreviewKind::Standard,
        (80, 60),
        180,
    );
    std::fs::remove_file(&raw_path).unwrap();
    e.core
        .library
        .as_mut()
        .unwrap()
        .availability
        .set_available(Default::default());
    {
        let mut library = e.library_host().unwrap();
        library.select(Some(ids[0]));
        library.open_loupe();
    }
    // Load the Standard preview at Fit first.
    let deadline = Instant::now() + Duration::from_secs(10);
    let preview_tex = loop {
        let _ = draw_library_frame(&mut e);
        if let Some(id) = e
            .library_ui
            .as_ref()
            .and_then(|ui| ui.loupe_texture_id_for_tests())
        {
            break id;
        }
        assert!(Instant::now() < deadline, "Standard preview never loaded");
        std::thread::sleep(Duration::from_millis(5));
    };

    // Point Loupe's worker at a cache containing only the Standard preview so
    // zooming fails to read the 1:1 preview while `loupe_stored` still records
    // `one_to_one_size = Some([4000, 3000])`.
    e.library_ui.as_mut().unwrap().set_loupe_previews_for_tests(
        e.core.wake.clone(),
        crate::catalog::preview_cache::Previews::new(only_standard),
    );
    // Re-load Standard from the new worker before zooming so `preview_tex` is fresh.
    let deadline = Instant::now() + Duration::from_secs(10);
    let preview_tex = loop {
        let _ = draw_library_frame(&mut e);
        if let Some(id) = e
            .library_ui
            .as_ref()
            .and_then(|ui| ui.loupe_texture_id_for_tests())
            .filter(|&id| id != preview_tex)
        {
            break id;
        }
        assert!(Instant::now() < deadline, "Standard preview never reloaded");
        std::thread::sleep(Duration::from_millis(5));
    };
    e.view.zoom.on = true;
    e.view.zoom.level = 1.0;

    // Wait for `regions` to fail reading the missing 1:1 preview, then verify
    // the Loupe draws the preview at Fit size (<= 1200x800), not stretched to
    // 4000x3000.
    let deadline = Instant::now() + Duration::from_secs(10);
    let (rects, texts) = loop {
        let (rects, texts) = preview_rects(&mut e, preview_tex);
        if texts.iter().any(|t| t.contains("Zoom unavailable")) {
            let current_tex = e
                .library_ui
                .as_ref()
                .and_then(|ui| ui.loupe_texture_id_for_tests())
                .unwrap_or(preview_tex);
            if current_tex == preview_tex {
                break (rects, texts);
            }
            break preview_rects(&mut e, current_tex);
        }
        assert!(
            Instant::now() < deadline,
            "offline 1:1 zoom failure never reported: {texts:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(
        !rects.is_empty(),
        "offline photo must still show its Fit preview after 1:1 zoom fails: {texts:?}"
    );
    let stage_rect = rects
        .iter()
        .copied()
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .unwrap();
    assert!(
        stage_rect.width() <= 1200. && stage_rect.height() <= 800.,
        "offline 1:1 zoom failure must fall back to Fit rather than stretching to 4000x3000: {stage_rect:?}"
    );
}
