//! Editor tests of AI Film Dust Removal's section of the Remove drawer, its
//! click-to-exclude overlay on the photo, stale event cleanup, and visual
//! `RAWMAKASE_UI_SHOTS` snapshots.
use crate::app::testing::{centre, press_and_release};
use crate::app::*;
use crate::camera_data::{CameraImage, Metadata, Source};
use crate::model::film_dust::{FilmDust, FilmDustAsset};
use crate::model::negative::{FilmType, NegativeConversion};
use crate::storage::dust_maps::{DustCandidate, DustMap, encode};
use crate::storage::mask_assets;
use egui::accesskit::{Node, Role, TreeUpdate};
use std::sync::Arc;

const SWITCH: &str = "Remove dust (AI)";
const W: u32 = 320;
const H: u32 = 240;

fn negative_for(film: FilmType) -> NegativeConversion {
    NegativeConversion {
        film,
        base: crate::model::negative::UNPICKED_BASE,
        dmin: [0.1; 3],
        dmax: [1.3; 3],
        decode: crate::model::negative::ScanDecode::Current,
    }
}

fn negative_scan() -> Arc<CameraImage> {
    let image = CameraImage {
        recovered: Default::default(),
        width: W,
        height: H,
        pixels: vec![[0.35; 3]; (W * H) as usize].into(),
        metadata: Metadata {
            width: W,
            height: H,
            source: Source::Rendered,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    Arc::new(
        crate::develop::quality::with_recovered(image, rawmakase_cancel::Cancel::NEVER).unwrap(),
    )
}

/// A blob of dust: `([cx, cy], radius, confidence, contrast)`.
type Blob = ([u32; 2], u32, f32, f32);

/// Registers a sparse [`DustMap`] whose blobs sit at `blobs`.
fn register_dust_asset(blobs: &[Blob], within_contract: bool) -> FilmDustAsset {
    let id = mask_assets::register(dust_bitmap(blobs)).unwrap();
    asset_named(id, within_contract)
}

/// What a detection that found `blobs` hands the editor: its map is prepared,
/// not in the store until the editor accepts the result.
fn detected(blobs: &[Blob]) -> crate::app::develop::film_dust::Detected {
    let map = mask_assets::prepare(dust_bitmap(blobs)).unwrap();
    crate::app::develop::film_dust::Detected {
        asset: asset_named(map.id().to_string(), true),
        candidates: 1,
        map,
    }
}

fn asset_named(id: String, within_contract: bool) -> FilmDustAsset {
    FilmDustAsset {
        id,
        manifest_sha256: rawmakase_dust::pack::MANIFEST_FILE.sha256.to_string(),
        width: W,
        height: H,
        within_contract,
        unknown: Default::default(),
    }
}

/// The encoded sparse [`DustMap`] whose blobs sit at `blobs`.
fn dust_bitmap(blobs: &[Blob]) -> crate::storage::bitmaps::Bitmap {
    let mut candidates = Vec::new();
    for y in 0..H {
        for x in 0..W {
            if let Some((_, _, conf, contrast)) = blobs.iter().find(|([cx, cy], r, _, _)| {
                (x as f32 - *cx as f32).hypot(y as f32 - *cy as f32) <= *r as f32
            }) {
                candidates.push(DustCandidate {
                    index: y * W + x,
                    confidence: *conf,
                    contrast: *contrast,
                });
            }
        }
    }
    encode(&DustMap {
        width: W,
        height: H,
        candidates,
    })
    .unwrap()
}

/// Writes sparse pinned-size files and a matching receipt into `editor`'s
/// isolated temp model directory so [`Installer::installed`] reports true
/// without downloading from GitHub.
fn install_stub_pack(editor: &mut Editor) {
    let dir = editor
        .test_models
        .as_ref()
        .expect("test_models tempdir")
        .path()
        .join("film-dust");
    std::fs::create_dir_all(&dir).unwrap();
    let files = rawmakase_dust::pack::files();
    for f in &files {
        let file = std::fs::File::create(dir.join(f.name)).unwrap();
        file.set_len(f.size_bytes).unwrap();
    }
    std::fs::write(
        dir.join(rawmakase_pack::RECEIPT),
        rawmakase_pack::receipt(&files),
    )
    .unwrap();
    editor.core.film_dust_model = crate::app::develop::model_installer::Installer::film_dust(dir);
    assert!(editor.core.film_dust_model.installed());
}

fn editor_with(ctx: &egui::Context, image: Arc<CameraImage>, film: Option<FilmType>) -> Editor {
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut editor = Editor::with_context(ctx, None, Default::default(), None);
    editor.core.module = Module::Develop;
    editor.core.document.metadata = Some(image.metadata.clone());
    editor.core.document.set_image(image);
    editor.core.document.edit.setup_mut().negative = film.map(negative_for);
    editor
        .view
        .set_tool(crate::app::develop::state::Tool::Remove);
    editor
}

fn in_drawer(editor: &mut Editor, ui: &mut egui::Ui) {
    let _side = crate::app::ui::widgets::SectionSide::enter(
        ui,
        crate::app::ui::widgets::SectionGroup::DevelopRight,
    );
    let _labels = crate::app::ui::widgets::LabelColumn::enter(
        ui,
        crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
    );
    editor.ensure_aspect_read();
    editor.tool_drawer(ui);
    editor.reconcile_view();
}

fn controls_frame(
    ctx: &egui::Context,
    editor: &mut Editor,
    events: Vec<egui::Event>,
) -> TreeUpdate {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(340., 960.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| in_drawer(editor, ui));
        },
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}

fn node(update: &TreeUpdate, role: Role, label: &str) -> Option<Node> {
    update.nodes.iter().find_map(|(_, n)| {
        (n.role() == role
            && (n.label() == Some(label) || n.value() == Some(label))
            && n.bounds().is_some())
        .then(|| n.clone())
    })
}

fn has_label_containing(update: &TreeUpdate, needle: &str) -> bool {
    update.nodes.iter().any(|(_, n)| {
        n.label().is_some_and(|l| l.contains(needle))
            || n.value().is_some_and(|v| v.contains(needle))
    })
}

#[test]
fn hidden_when_negative_conversion_is_off() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), None);
    let shown = controls_frame(&ctx, &mut editor, vec![]);
    assert!(
        node(&shown, Role::CheckBox, SWITCH).is_none(),
        "AI Film Dust Removal must stay hidden when Negative Conversion is off"
    );
}

#[test]
fn visible_for_monochrome_and_colour_negative() {
    for film in [FilmType::BlackWhite, FilmType::Colour] {
        let ctx = egui::Context::default();
        let mut editor = editor_with(&ctx, negative_scan(), Some(film));
        let shown = controls_frame(&ctx, &mut editor, vec![]);
        assert!(
            node(&shown, Role::CheckBox, SWITCH).is_some(),
            "switch should appear for {film:?}"
        );
        assert!(
            has_label_containing(&shown, rawmakase_dust::pack::TITLE),
            "download card title should match the pinned pack for {film:?}"
        );
        assert!(
            has_label_containing(&shown, "Accept and download"),
            "download card should appear before model install for {film:?}"
        );
    }
}

#[test]
fn saved_dust_map_works_without_model_installed() {
    let ctx = egui::Context::default();
    let image = negative_scan();
    let asset = register_dust_asset(&[([100, 80], 4, 0.9, 6.0)], true);
    let mut editor = editor_with(&ctx, image.clone(), Some(FilmType::BlackWhite));
    assert!(!editor.core.film_dust_model.installed());
    editor.core.document.edit.setup_mut().film_dust = FilmDust {
        enabled: true,
        sensitivity: 50.,
        asset: Some(asset),
        excluded: Vec::new(),
        unknown: Default::default(),
    };
    let recipe = editor.core.document.edit.recipe().clone();
    crate::develop::render_fitted(&image, &recipe, 64, rawmakase_cancel::Cancel::NEVER).unwrap();

    let shown = controls_frame(&ctx, &mut editor, vec![]);
    assert!(has_label_containing(&shown, "1 region healed"));
    // Toggle off without the model installed.
    let switch = node(&shown, Role::CheckBox, SWITCH).expect("switch");
    for ev in press_and_release(centre(&switch)) {
        controls_frame(&ctx, &mut editor, ev);
    }
    assert!(!editor.core.document.edit.recipe().film_dust.enabled);
    // Toggle back on without the model installed.
    let shown = controls_frame(&ctx, &mut editor, vec![]);
    let switch = node(&shown, Role::CheckBox, SWITCH).expect("switch");
    for ev in press_and_release(centre(&switch)) {
        controls_frame(&ctx, &mut editor, ev);
    }
    assert!(editor.core.document.edit.recipe().film_dust.enabled);
}

#[test]
fn click_on_ring_toggles_exclusion_with_undo_and_does_not_add_spot() {
    let ctx = egui::Context::default();
    let image = negative_scan();
    let asset = register_dust_asset(
        &[([100, 80], 4, 0.92, 6.0), ([220, 160], 4, 0.92, 6.0)],
        true,
    );
    let mut editor = editor_with(&ctx, image.clone(), Some(FilmType::BlackWhite));
    editor.core.document.edit.setup_mut().film_dust = FilmDust {
        enabled: true,
        sensitivity: 50.,
        asset: Some(asset),
        excluded: Vec::new(),
        unknown: Default::default(),
    };
    editor.view.retouch.show_film_dust = true;

    let render_now = |ed: &Editor| {
        let r = ed.core.document.edit.recipe().clone();
        crate::develop::render_fitted(&image, &r, 64, rawmakase_cancel::Cancel::NEVER).unwrap();
    };
    render_now(&editor);

    let photo_rect = egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(320., 240.));
    let click_photo = |ed: &mut Editor, pos: egui::Pos2| {
        let mut run = |events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(photo_rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| {
                            let response =
                                ui.allocate_rect(photo_rect, egui::Sense::click_and_drag());
                            ed.retouch_overlay(ui, &response, photo_rect);
                        });
                },
            );
            out.textures_delta.clear();
        };
        // Warm up layout so egui's allocated widget has a valid rect before click events.
        run(vec![]);
        for ev in press_and_release(pos) {
            run(ev);
        }
    };

    // Click directly on the first dust ring at (100, 80).
    click_photo(&mut editor, egui::pos2(100., 80.));
    assert!(
        editor.core.document.edit.recipe().retouch.is_empty(),
        "clicking a dust ring must exclude it, not create a manual Heal spot"
    );
    assert_eq!(
        editor.core.document.edit.recipe().film_dust.excluded.len(),
        1
    );
    render_now(&editor);
    let found = crate::develop::retouch::film_dust::found(
        &image,
        &editor.core.document.edit.recipe().film_dust,
        None,
    )
    .expect("healed cache");
    assert_eq!(found.healed_regions, 1);
    assert_eq!(found.excluded_regions, 1);

    // Clicking the excluded ring again includes it back.
    click_photo(&mut editor, egui::pos2(100., 80.));
    assert!(
        editor
            .core
            .document
            .edit
            .recipe()
            .film_dust
            .excluded
            .is_empty()
    );
    assert!(editor.core.document.edit.recipe().retouch.is_empty());

    // Undo restores the exclusion.
    editor.core.document.edit.undo();
    assert_eq!(
        editor.core.document.edit.recipe().film_dust.excluded.len(),
        1
    );

    // Reset exclusions button clears it.
    let shown = controls_frame(&ctx, &mut editor, vec![]);
    let reset = node(&shown, Role::Button, "Reset exclusions").expect("Reset exclusions button");
    for ev in press_and_release(centre(&reset)) {
        controls_frame(&ctx, &mut editor, ev);
    }
    assert!(
        editor
            .core
            .document
            .edit
            .recipe()
            .film_dust
            .excluded
            .is_empty()
    );
}

/// A cancelled detection may hand over its result after the retry made the same
/// map. Its result is dropped without touching the store, so the retry's map,
/// published when the editor accepts it, is there to render and save.
#[test]
fn a_stale_detection_publishes_nothing_and_takes_nothing_from_a_later_one() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), Some(FilmType::BlackWhite));
    let load = editor.core.document.load_id();
    // A map no other test makes, so the store holds it only if this test put it there.
    let blobs = [([137, 91], 3, 0.87, 5.5)];
    let id = detected(&blobs).asset.id;
    assert!(!mask_assets::is_held(&id));

    // Another photo's detection.
    editor.film_dust_detected(load + 99, 1, Ok(detected(&blobs)));
    assert!(editor.core.document.edit.recipe().film_dust.asset.is_none());
    assert!(
        !mask_assets::is_held(&id),
        "a stale result publishes nothing"
    );

    // Cancelled, then started again: both runs end with the same map, the
    // cancelled one's result arriving first and then again after the retry's.
    let (cancelled, _) = editor.core.document.film_dust_detect.start();
    editor.cancel_film_dust_detection();
    let (retry, _) = editor.core.document.film_dust_detect.start();
    editor.film_dust_detected(load, cancelled, Ok(detected(&blobs)));
    assert!(editor.core.document.edit.recipe().film_dust.asset.is_none());
    assert!(!mask_assets::is_held(&id));

    editor.film_dust_detected(load, retry, Ok(detected(&blobs)));
    let recipe = editor.core.document.edit.recipe();
    assert_eq!(recipe.film_dust.asset.as_ref().map(|a| &a.id), Some(&id));
    assert!(recipe.film_dust.enabled);
    editor.film_dust_detected(load, cancelled, Ok(detected(&blobs)));
    assert!(
        mask_assets::resolve_dust_map(&id).is_ok(),
        "the accepted map stays for the edit that refers to it"
    );
    assert_eq!(mask_assets::unsaved([id.as_str()]).len(), 1);
}

/// A detection under way turns removal on when it lands, so switching removal
/// off stops it: its result must not turn healing back on.
#[test]
fn switching_removal_off_stops_a_detection_under_way() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), Some(FilmType::BlackWhite));
    install_stub_pack(&mut editor);
    editor.core.document.edit.setup_mut().film_dust.enabled = true;
    let load = editor.core.document.load_id();
    let (generation, cancel) = editor.core.document.film_dust_detect.start();

    let shown = controls_frame(&ctx, &mut editor, vec![]);
    assert!(has_label_containing(&shown, "Detecting dust"));
    let switch = node(&shown, Role::CheckBox, SWITCH).expect("switch");
    for ev in press_and_release(centre(&switch)) {
        controls_frame(&ctx, &mut editor, ev);
    }
    assert!(!editor.core.document.edit.recipe().film_dust.enabled);
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!editor.core.document.film_dust_detect.is_running());

    editor.film_dust_detected(load, generation, Ok(detected(&[([61, 47], 3, 0.9, 6.0)])));
    let dust = &editor.core.document.edit.recipe().film_dust;
    assert!(!dust.enabled && dust.asset.is_none());

    // Detect dust, asked for explicitly, still turns removal on when it lands.
    let (generation, _) = editor.core.document.film_dust_detect.start();
    editor.film_dust_detected(load, generation, Ok(detected(&[([61, 47], 3, 0.9, 6.0)])));
    let dust = &editor.core.document.edit.recipe().film_dust;
    assert!(dust.enabled && dust.asset.is_some());
}

/// Removal was on when a detection started, and Undo (or History) turned it off
/// while it ran, as the switch would have: its result must not turn it on again.
#[test]
fn a_detection_started_with_removal_on_is_dropped_once_undo_turned_it_off() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), Some(FilmType::BlackWhite));
    let load = editor.core.document.load_id();
    editor.core.document.edit.setup_mut().film_dust.enabled = true;
    let (generation, _) = editor.core.document.film_dust_detect.start();
    editor.core.document.film_dust_detect_on = true;
    // What Undo leaves: the edit as it was before the switch.
    editor.core.document.edit.setup_mut().film_dust.enabled = false;

    editor.film_dust_detected(load, generation, Ok(detected(&[([71, 53], 3, 0.9, 6.0)])));
    let dust = &editor.core.document.edit.recipe().film_dust;
    assert!(!dust.enabled && dust.asset.is_none());
    assert!(!editor.core.document.film_dust_detect.is_running());
}

/// Jumping in History to a step with removal off cancels an in-flight detection
/// that started while removal was on, so jumping back to the On step later
/// cannot let that earlier run overwrite the restored edit.
#[test]
fn history_jump_off_and_back_on_cancels_in_flight_detection() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), Some(FilmType::BlackWhite));
    let load = editor.core.document.load_id();
    let off_mark = editor.core.document.edit.history().mark();
    editor.change_edit(
        Some(crate::app::history::Step::new("AI Film Dust Removal", "On")),
        |r| r.film_dust.enabled = true,
    );
    let on_mark = editor.core.document.edit.history().mark();
    let (generation, cancel) = editor.core.document.film_dust_detect.start();
    editor.core.document.film_dust_detect_on = true;

    assert!(editor.core.jump_history_core(off_mark));
    assert!(
        cancel.load(std::sync::atomic::Ordering::Relaxed),
        "jumping to an Off step must cancel the in-flight detection"
    );
    assert!(!editor.core.document.film_dust_detect.is_running());

    assert!(editor.core.jump_history_core(on_mark));
    editor.film_dust_detected(load, generation, Ok(detected(&[([71, 53], 3, 0.9, 6.0)])));
    assert!(
        editor.core.document.edit.recipe().film_dust.asset.is_none(),
        "a cancelled detection must not land after jumping back to the On step"
    );

    // Detection started while Off, then removal turned On and undone back to Off:
    // the On→Off transition must cancel it too.
    assert!(editor.core.jump_history_core(off_mark));
    let (generation, cancel) = editor.core.document.film_dust_detect.start();
    editor.core.document.film_dust_detect_on = false;
    editor.change_edit(
        Some(crate::app::history::Step::new("AI Film Dust Removal", "On")),
        |r| r.film_dust.enabled = true,
    );
    assert!(editor.core.document.film_dust_detect_on);
    assert!(editor.core.jump_history_core(off_mark));
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    editor.film_dust_detected(load, generation, Ok(detected(&[([71, 53], 3, 0.9, 6.0)])));
    assert!(editor.core.document.edit.recipe().film_dust.asset.is_none());
}

/// Detection gives the same map for the same photo. Detecting again on a saved
/// edit changes nothing, so nothing would save the map again: it must not go
/// back to unsaved, which keeps it in memory for good.
#[test]
fn detecting_the_same_map_again_leaves_a_saved_map_saved() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), Some(FilmType::BlackWhite));
    let load = editor.core.document.load_id();
    let blobs = [([149, 97], 3, 0.88, 5.75)];
    let (first, _) = editor.core.document.film_dust_detect.start();
    editor.film_dust_detected(load, first, Ok(detected(&blobs)));
    let id = (editor.core.document.edit.recipe().film_dust.asset.as_ref())
        .map(|a| a.id.clone())
        .expect("the detected map");
    assert_eq!(mask_assets::unsaved([id.as_str()]).len(), 1);
    mask_assets::mark_saved([id.as_str()]);
    assert!(mask_assets::unsaved([id.as_str()]).is_empty());

    let before = editor.core.document.edit.recipe().clone();
    let (again, _) = editor.core.document.film_dust_detect.start();
    editor.film_dust_detected(load, again, Ok(detected(&blobs)));
    assert_eq!(*editor.core.document.edit.recipe(), before);
    assert!(mask_assets::unsaved([id.as_str()]).is_empty());
    assert!(mask_assets::resolve_dust_map(&id).is_ok());
}

/// Re-detecting a saved edit whose dust map is missing from `bitmaps` produces
/// the same content ID and leaves the recipe unchanged, yet it must still mark
/// the edit dirty (so autosave/flush writes the repaired map) and reschedule
/// Develop's preview render.
#[test]
fn redetecting_a_missing_map_marks_edit_dirty_and_schedules_render() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), Some(FilmType::BlackWhite));
    let load = editor.core.document.load_id();
    let repaired = detected(&[([173, 113], 3, 0.91, 6.25)]);
    let id = repaired.asset.id.clone();
    assert!(
        mask_assets::resolve_dust_map(&id).is_err(),
        "test requires a map not yet present in mask_assets"
    );
    editor.core.document.edit.setup_mut().film_dust = FilmDust {
        enabled: true,
        sensitivity: 50.,
        asset: Some(repaired.asset.clone()),
        excluded: Vec::new(),
        unknown: Default::default(),
    };
    assert!(!editor.core.document.edit.save_state().needs_save());
    let render_before = editor.preview.task.id();

    let (generation, _) = editor.core.document.film_dust_detect.start();
    editor.film_dust_detected(load, generation, Ok(repaired));
    assert!(mask_assets::resolve_dust_map(&id).is_ok());
    assert_eq!(mask_assets::unsaved([id.as_str()]).len(), 1);
    assert!(
        editor.core.document.edit.save_state().needs_save(),
        "repaired dust map must mark the edit dirty so autosave/flush persists it"
    );
    assert!(
        editor.preview.task.id() > render_before,
        "repaired dust map must reschedule Develop's preview render"
    );
}

/// If the model pack disappears from disk while detection is already running,
/// the drawer keeps the detection Cancel button visible and hides Detect/Remove.
#[test]
fn cancel_button_stays_visible_if_model_is_removed_while_detecting() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), Some(FilmType::BlackWhite));
    assert!(!editor.core.film_dust_model.installed());
    let _ = editor.core.document.film_dust_detect.start();
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    let labels: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
    assert!(
        labels.contains(&"Cancel"),
        "Cancel must stay visible while detection is running: {labels:?}"
    );
    assert!(!labels.contains(&"Detect dust"));
    assert!(!labels.contains(&"Remove model"));
}

/// The model's install starts a detection only for the photo that asked for it
/// while it waits: not after a cancelled detection, which leaves removal on with
/// nothing detected, and not on another photo opened during the download.
#[test]
fn an_installed_model_detects_only_where_it_was_asked_for() {
    use crate::app::worker::Event;
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, negative_scan(), Some(FilmType::BlackWhite));
    install_stub_pack(&mut editor);
    editor.core.document.edit.setup_mut().film_dust.enabled = true;
    let started = editor.core.document.film_dust_detect.id();

    editor
        .core
        .tx
        .send(Event::FilmDustModelInstalled(Ok(())))
        .unwrap();
    editor.events(&ctx);
    assert_eq!(editor.core.document.film_dust_detect.id(), started);

    // Asked for on another photo, opened before this one.
    let load = editor.core.document.load_id();
    editor.core.document.film_dust_detect_after_install = Some(load + 1);
    editor
        .core
        .tx
        .send(Event::FilmDustModelInstalled(Ok(())))
        .unwrap();
    editor.events(&ctx);
    assert_eq!(editor.core.document.film_dust_detect.id(), started);

    // Asked for on this photo: its full image arriving meanwhile changes nothing.
    editor.core.document.film_dust_detect_after_install = Some(load);
    let image = editor.core.document.full().cloned().unwrap();
    editor.core.document.set_image(image);
    let before = editor.core.document.film_dust_detect.id();
    editor
        .core
        .tx
        .send(Event::FilmDustModelInstalled(Ok(())))
        .unwrap();
    editor.events(&ctx);
    // Assert the task generation rather than `is_running()`: the stub pack's
    // worker rejects the zero-filled manifest immediately and may finish within
    // the same `events()` drain on fast or contended runners.
    assert_eq!(editor.core.document.film_dust_detect.id(), before + 1);
    assert!(
        editor.core.document.film_dust_detect.is_running()
            || editor.core.document.film_dust_error.is_some()
    );
    assert!(
        editor
            .core
            .document
            .film_dust_detect_after_install
            .is_none()
    );
    assert!(editor.core.document.film_dust_detect_on);
    editor.cancel_film_dust_detection();
}

/// If the model finishes installing while Develop still shows the half-size RAW,
/// the detection request stays pending until the full-resolution `Event::Ready`
/// arrives, then starts detection automatically.
#[test]
fn post_install_detection_waits_for_full_resolution_ready() {
    use crate::app::worker::Event;
    let ctx = egui::Context::default();
    let mut fast = (*negative_scan()).clone();
    fast.fast = true;
    let mut editor = editor_with(&ctx, Arc::new(fast), Some(FilmType::BlackWhite));
    install_stub_pack(&mut editor);
    let load = editor.core.document.load_id();
    let started = editor.core.document.film_dust_detect.id();
    editor.core.document.edit.setup_mut().film_dust.enabled = true;
    editor.core.document.film_dust_detect_after_install = Some(load);

    editor
        .core
        .tx
        .send(Event::FilmDustModelInstalled(Ok(())))
        .unwrap();
    editor.events(&ctx);
    assert_eq!(
        editor.core.document.film_dust_detect.id(),
        started,
        "detection must not start on the half-size RAW"
    );
    assert_eq!(
        editor.core.document.film_dust_detect_after_install,
        Some(load),
        "request must stay pending until full-resolution Ready"
    );

    editor
        .core
        .tx
        .send(Event::Ready {
            id: load,
            full: negative_scan(),
            file: None,
            status: "Decoded".into(),
        })
        .unwrap();
    editor.events(&ctx);
    // `Event::Ready` calls `set_image` (+1 invalidate) and then starts detection (+1).
    assert_eq!(editor.core.document.film_dust_detect.id(), started + 2);
    assert!(
        editor.core.document.film_dust_detect.is_running()
            || editor.core.document.film_dust_error.is_some()
    );
    assert!(editor.core.document.film_dust_detect_on);
    assert!(
        editor
            .core
            .document
            .film_dust_detect_after_install
            .is_none()
    );
    editor.cancel_film_dust_detection();
}

/// The regions are of the whole frame and the photo is drawn cropped: a ring the
/// crop leaves out, or a point beside the photo, hits nothing.
#[test]
fn only_rings_drawn_inside_the_photo_are_hit() {
    use crate::develop::retouch::film_dust::{Found, Region};
    let region = |x: f32, y: f32| Region {
        centre: [x, y],
        radius: 4.,
        excluded: false,
        excluded_points: Vec::new(),
    };
    let found = Found {
        regions: vec![region(50., 50.), region(104., 50.)],
        ..Default::default()
    };
    let shown = egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(100., 100.));
    let hit = |pos: egui::Pos2| {
        crate::app::develop::tools::film_dust::hit_region(
            &found,
            pos,
            shown,
            |p| egui::pos2(p[0], p[1]),
            |_, r| egui::Vec2::splat(r),
        )
    };
    assert_eq!(hit(egui::pos2(52., 50.)), Some(0));
    // Beside the photo, on the ring the crop leaves out, and just inside the
    // photo within that ring's reach.
    assert_eq!(hit(egui::pos2(104., 50.)), None);
    assert_eq!(hit(egui::pos2(99., 50.)), None);

    // Drawing applies the same centre-in-photo rule so cropped-out rings do not
    // paint unclickable arcs or allocate paths on dense maps.
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let painter = ui.painter().with_clip_rect(shown);
        crate::app::develop::tools::film_dust::draw_regions(
            &painter,
            &found,
            None,
            |p| egui::pos2(p[0], p[1]),
            |_, r| egui::Vec2::splat(r),
        );
    });
    out.textures_delta.clear();
    assert_eq!(
        out.shapes.len(),
        1,
        "only the ring whose centre is inside the clip rect should be drawn"
    );

    // When zoomed in or in split Before/After, the visible clip rect is smaller
    // than the full photo rect: a ring inside the photo whose centre sits just
    // outside the visible clip rect must be neither drawn nor hit.
    let visible = shown.intersect(egui::Rect::from_min_size(
        egui::pos2(0., 0.),
        egui::vec2(48., 100.),
    ));
    assert_eq!(
        crate::app::develop::tools::film_dust::hit_region(
            &found,
            egui::pos2(47., 50.),
            visible,
            |p| egui::pos2(p[0], p[1]),
            |_, r| egui::Vec2::splat(r),
        ),
        None
    );
    let mut clipped_out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let painter = ui.painter().with_clip_rect(visible);
        crate::app::develop::tools::film_dust::draw_regions(
            &painter,
            &found,
            None,
            |p| egui::pos2(p[0], p[1]),
            |_, r| egui::Vec2::splat(r),
        );
    });
    clipped_out.textures_delta.clear();
    assert_eq!(
        clipped_out.shapes.len(),
        0,
        "a ring outside the visible clip rect must not be drawn"
    );
}

/// Visual snapshots of every AI Film Dust Removal drawer state and the canvas
/// click-to-exclude overlay (`RAWMAKASE_UI_SHOTS`).
#[test]
fn shots_film_dust() {
    let three_specks = [
        ([90, 75], 5, 0.94, 6.5),
        ([180, 125], 6, 0.91, 5.8),
        ([255, 165], 4, 0.89, 5.2),
    ];
    let too_many: Vec<([u32; 2], u32, f32, f32)> = (0..18)
        .flat_map(|i| (0..12).map(move |j| ([20 + 16 * i, 20 + 16 * j], 3, 0.95, 7.0)))
        .collect();

    // 1. Not installed: download card shown.
    crate::app::ui::shots::shot(
        "film-dust-not-installed",
        egui::Vec2::new(340., 600.),
        |e, _| {
            let image = negative_scan();
            e.core.module = Module::Develop;
            e.core.document.metadata = Some(image.metadata.clone());
            e.core.document.set_image(image);
            e.core.document.edit.setup_mut().negative = Some(negative_for(FilmType::BlackWhite));
            e.view.set_tool(crate::app::develop::state::Tool::Remove);
        },
        draw_drawer,
    );

    // 2. Installed & ready to detect.
    crate::app::ui::shots::shot(
        "film-dust-installed-ready",
        egui::Vec2::new(340., 600.),
        |e, _| {
            let image = negative_scan();
            install_stub_pack(e);
            e.core.module = Module::Develop;
            e.core.document.metadata = Some(image.metadata.clone());
            e.core.document.set_image(image);
            e.core.document.edit.setup_mut().negative = Some(negative_for(FilmType::BlackWhite));
            e.view.set_tool(crate::app::develop::state::Tool::Remove);
        },
        draw_drawer,
    );

    // 3. Detecting in progress (12/42 tiles).
    crate::app::ui::shots::shot(
        "film-dust-detecting",
        egui::Vec2::new(340., 600.),
        |e, _| {
            let image = negative_scan();
            install_stub_pack(e);
            e.core.module = Module::Develop;
            e.core.document.metadata = Some(image.metadata.clone());
            e.core.document.set_image(image);
            e.core.document.edit.setup_mut().negative = Some(negative_for(FilmType::BlackWhite));
            let _ = e.core.document.film_dust_detect.start();
            let progress = Arc::new(crate::app::develop::film_dust::DetectProgress::default());
            progress.set(12, 42);
            e.core.document.film_dust_progress = Some(progress);
            e.view.set_tool(crate::app::develop::state::Tool::Remove);
        },
        draw_drawer,
    );

    // 4. Healed with 2 active + 1 excluded region on Colour negative (shows Reset exclusions).
    let healed_specks = three_specks;
    crate::app::ui::shots::shot(
        "film-dust-healed",
        egui::Vec2::new(340., 620.),
        move |e, _| {
            let image = negative_scan();
            install_stub_pack(e);
            let asset = register_dust_asset(&healed_specks, true);
            e.core.module = Module::Develop;
            e.core.document.metadata = Some(image.metadata.clone());
            e.core.document.set_image(image.clone());
            e.core.document.edit.setup_mut().negative = Some(negative_for(FilmType::Colour));
            e.core.document.edit.setup_mut().film_dust = FilmDust {
                enabled: true,
                sensitivity: 50.,
                asset: Some(asset),
                excluded: vec![[90. / W as f32, 75. / H as f32]],
                unknown: Default::default(),
            };
            e.view.retouch.show_film_dust = true;
            e.view.set_tool(crate::app::develop::state::Tool::Remove);
            let recipe = e.core.document.edit.recipe().clone();
            crate::develop::render_fitted(&image, &recipe, 64, rawmakase_cancel::Cancel::NEVER)
                .unwrap();
        },
        draw_drawer,
    );

    // 5. Refused (>10% covered).
    crate::app::ui::shots::shot(
        "film-dust-refused-too-much",
        egui::Vec2::new(340., 600.),
        move |e, _| {
            let image = negative_scan();
            install_stub_pack(e);
            let asset = register_dust_asset(&too_many, true);
            e.core.module = Module::Develop;
            e.core.document.metadata = Some(image.metadata.clone());
            e.core.document.set_image(image.clone());
            e.core.document.edit.setup_mut().negative = Some(negative_for(FilmType::BlackWhite));
            e.core.document.edit.setup_mut().film_dust = FilmDust {
                enabled: true,
                sensitivity: 50.,
                asset: Some(asset),
                excluded: Vec::new(),
                unknown: Default::default(),
            };
            e.view.set_tool(crate::app::develop::state::Tool::Remove);
            let recipe = e.core.document.edit.recipe().clone();
            crate::develop::render_fitted(&image, &recipe, 64, rawmakase_cancel::Cancel::NEVER)
                .unwrap();
        },
        draw_drawer,
    );

    // 6. Canvas overlay showing active (magenta) and excluded (slashed grey) rings.
    let overlay_specks = three_specks;
    crate::app::ui::shots::shot(
        "film-dust-overlay",
        egui::Vec2::new(360., 280.),
        move |e, _| {
            let image = negative_scan();
            let asset = register_dust_asset(&overlay_specks, true);
            e.core.module = Module::Develop;
            e.core.document.metadata = Some(image.metadata.clone());
            e.core.document.set_image(image.clone());
            e.core.document.edit.setup_mut().negative = Some(negative_for(FilmType::BlackWhite));
            e.core.document.edit.setup_mut().film_dust = FilmDust {
                enabled: true,
                sensitivity: 50.,
                asset: Some(asset),
                excluded: vec![[90. / W as f32, 75. / H as f32]],
                unknown: Default::default(),
            };
            e.view.retouch.show_film_dust = true;
            e.view.set_tool(crate::app::develop::state::Tool::Remove);
            let recipe = e.core.document.edit.recipe().clone();
            crate::develop::render_fitted(&image, &recipe, 64, rawmakase_cancel::Cancel::NEVER)
                .unwrap();
        },
        |e, ctx| {
            let photo_rect =
                egui::Rect::from_min_size(egui::pos2(20., 20.), egui::vec2(320., 240.));
            egui::Area::new(egui::Id::new("shot-overlay"))
                .fixed_pos(egui::Pos2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_size(egui::vec2(360., 280.));
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360., 280.)),
                        0.,
                        egui::Color32::from_rgb(28, 28, 30),
                    );
                    ui.painter()
                        .rect_filled(photo_rect, 0., egui::Color32::from_rgb(58, 58, 62));
                    let response = ui.allocate_rect(photo_rect, egui::Sense::click_and_drag());
                    e.retouch_overlay(ui, &response, photo_rect);
                });
        },
    );

    // 7. Narrow adjustments panel width (ADJUSTMENTS_MIN) with installed/healed/excluded state.
    let narrow_specks = three_specks;
    crate::app::ui::shots::shot(
        "film-dust-narrow",
        egui::Vec2::new(crate::app::shell::workspace::ADJUSTMENTS_MIN, 640.),
        move |e, _| {
            let image = negative_scan();
            install_stub_pack(e);
            let asset = register_dust_asset(&narrow_specks, true);
            e.core.module = Module::Develop;
            e.core.document.metadata = Some(image.metadata.clone());
            e.core.document.set_image(image.clone());
            e.core.document.edit.setup_mut().negative = Some(negative_for(FilmType::Colour));
            e.core.document.edit.setup_mut().film_dust = FilmDust {
                enabled: true,
                sensitivity: 50.,
                asset: Some(asset),
                excluded: vec![[90. / W as f32, 75. / H as f32]],
                unknown: Default::default(),
            };
            e.view.retouch.show_film_dust = true;
            e.view.set_tool(crate::app::develop::state::Tool::Remove);
            let recipe = e.core.document.edit.recipe().clone();
            crate::develop::render_fitted(&image, &recipe, 64, rawmakase_cancel::Cancel::NEVER)
                .unwrap();
        },
        |e, ctx| draw_drawer_in(e, ctx, crate::app::shell::workspace::ADJUSTMENTS_MIN),
    );
}

#[test]
fn the_section_fits_every_panel_width() {
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    let ctx = egui::Context::default();
    let image = negative_scan();
    let asset = register_dust_asset(&[([90, 75], 5, 0.94, 6.5)], true);
    let mut editor = editor_with(&ctx, image.clone(), Some(FilmType::Colour));
    install_stub_pack(&mut editor);
    editor.core.document.edit.setup_mut().film_dust = FilmDust {
        enabled: true,
        sensitivity: 50.,
        asset: Some(asset),
        excluded: vec![[90. / W as f32, 75. / H as f32]],
        unknown: Default::default(),
    };
    let recipe = editor.core.document.edit.recipe().clone();
    crate::develop::render_fitted(&image, &recipe, 64, rawmakase_cancel::Cancel::NEVER).unwrap();

    let mut crowded = Vec::new();
    for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
        let width = panel as f32 - 2. * 8.;
        let mut tree = None;
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800., 900.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let column =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                        in_drawer(&mut editor, ui)
                    });
                },
            );
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        let tree = tree.expect("accessibility is on");
        crowded.extend(
            crate::app::testing::crowded_controls(&tree, width)
                .into_iter()
                .map(|c| format!("{panel} pt: {c}")),
        );
    }
    crowded.truncate(8);
    assert!(crowded.is_empty(), "{}", crowded.join("\n"));
}

#[test]
fn stale_detection_keeps_referenced_unsaved_asset() {
    let ctx = egui::Context::default();
    let image = negative_scan();
    let mut editor = editor_with(&ctx, image, Some(FilmType::BlackWhite));
    let blobs = [([100, 80], 4, 0.92, 6.0)];
    let asset = register_dust_asset(&blobs, true);
    let id = asset.id.clone();
    editor.core.document.edit.setup_mut().film_dust = FilmDust {
        enabled: true,
        sensitivity: 50.,
        asset: Some(asset),
        excluded: Vec::new(),
        unknown: Default::default(),
    };
    // Simulate a stale second detection returning the same deterministic content ID.
    let stale_load = editor.core.document.load_id() + 99;
    editor.film_dust_detected(stale_load, 1, Ok(detected(&blobs)));
    assert!(
        mask_assets::resolve_dust_map(&id).is_ok(),
        "stale detection must not evict an unsaved asset still referenced by the live recipe"
    );
}

#[test]
fn detect_is_gated_on_fast_draft_and_protected_edit() {
    let ctx = egui::Context::default();
    let mut fast = (*negative_scan()).clone();
    fast.fast = true;
    let fast = Arc::new(fast);
    let mut editor = editor_with(&ctx, fast.clone(), Some(FilmType::BlackWhite));
    install_stub_pack(&mut editor);
    assert!(editor.film_dust_detect_unavailable(&fast).is_some());
    editor.start_film_dust_detection();
    assert!(!editor.core.document.film_dust_detect.is_running());

    // A full-resolution image becomes available again.
    let full = negative_scan();
    editor.core.document.set_image(full.clone());
    assert!(editor.film_dust_detect_unavailable(&full).is_none());

    // Protecting the edit blocks detection even on a full-resolution image.
    editor
        .core
        .document
        .edit
        .save_state_mut()
        .protect("Conflicting source identity".into());
    assert!(
        editor
            .film_dust_detect_unavailable(&full)
            .is_some_and(|why| why.contains("protected"))
    );
    editor.start_film_dust_detection();
    assert!(!editor.core.document.film_dust_detect.is_running());
}

#[test]
fn missing_asset_heal_error_stops_retry_loop() {
    let ctx = egui::Context::default();
    let image = negative_scan();
    let mut editor = editor_with(&ctx, image.clone(), Some(FilmType::BlackWhite));
    editor.core.document.edit.setup_mut().film_dust = FilmDust {
        enabled: true,
        sensitivity: 50.,
        asset: Some(FilmDustAsset {
            id: format!("sha256:{}", "9".repeat(64)),
            width: W,
            height: H,
            manifest_sha256: "a".repeat(64),
            within_contract: true,
            unknown: Default::default(),
        }),
        excluded: Vec::new(),
        unknown: Default::default(),
    };
    let dust = editor.core.document.edit.recipe().film_dust.clone();
    let ir_dust = editor.core.document.edit.recipe().infrared_dust.clone();
    let ai_key = crate::develop::retouch::film_dust::applies(&image, &dust).unwrap();
    let ir_key = crate::develop::retouch::infrared::applies(&image, &ir_dust);
    editor.core.document.film_dust_heal_failed = Some(((ir_key, ai_key), "missing asset".into()));
    assert!(editor.found_film_dust(&image, &ir_dust, &dust).is_none());
    assert!(
        !editor.core.document.film_dust_heal.is_running(),
        "a recorded missing-asset error must prevent re-spawning the background heal"
    );
}

#[test]
fn turning_off_negative_keeps_active_film_dust_controls_visible() {
    let ctx = egui::Context::default();
    let image = negative_scan();
    let mut editor = editor_with(&ctx, image, Some(FilmType::BlackWhite));
    let asset = register_dust_asset(&[([100, 80], 4, 0.92, 6.0)], true);
    editor.core.document.edit.setup_mut().film_dust = FilmDust {
        enabled: true,
        sensitivity: 50.,
        asset: Some(asset),
        excluded: Vec::new(),
        unknown: Default::default(),
    };
    editor.core.document.edit.setup_mut().negative = None;
    let tree = controls_frame(&ctx, &mut editor, vec![]);
    assert!(
        tree.nodes.iter().any(|(_, n)| n.label() == Some(SWITCH)),
        "turning off Negative Conversion must not hide active AI Film Dust controls"
    );
}

fn draw_drawer(e: &mut Editor, ctx: &egui::Context) {
    draw_drawer_in(e, ctx, 336.);
}

fn draw_drawer_in(e: &mut Editor, ctx: &egui::Context, panel_width: f32) {
    let fill = crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::WINDOW);
    let width = panel_width - 2. * 8.;
    egui::Area::new(egui::Id::new("shot-panel"))
        .fixed_pos(egui::Pos2::ZERO)
        .show(ctx, |ui| {
            egui::Frame::side_top_panel(&ctx.global_style())
                .fill(fill)
                .show(ui, |ui| {
                    let size = egui::Vec2::new(width, 600.);
                    ui.set_min_size(size);
                    ui.set_max_size(size);
                    in_drawer(e, ui);
                });
        });
}

/// Optional live end-to-end smoke test against a real scan and local ONNX pack.
/// Set `RAWMAKASE_FILM_DUST_PACK`, `RAWMAKASE_FILM_DUST_SCAN`, and `RAWMAKASE_ORT_LIB`,
/// then run with `-- --ignored --nocapture`.
#[test]
#[ignore]
fn live_detect_and_heal_real_scan() {
    let pack = std::path::PathBuf::from(
        std::env::var_os("RAWMAKASE_FILM_DUST_PACK").expect("set RAWMAKASE_FILM_DUST_PACK"),
    );
    let scan = std::path::PathBuf::from(
        std::env::var_os("RAWMAKASE_FILM_DUST_SCAN").expect("set RAWMAKASE_FILM_DUST_SCAN"),
    );
    let opened =
        crate::photo::open_source(&scan, &Default::default(), rawmakase_cancel::Cancel::NEVER)
            .expect("open scan");
    let decoded = match opened {
        crate::photo::Opened::Raw(raw) => raw
            .develop(
                crate::camera_data::Decode::Full(Default::default()),
                rawmakase_cancel::Cancel::NEVER,
            )
            .expect("develop scan"),
        crate::photo::Opened::Rendered(im) => im,
    };
    let image = Arc::new(
        crate::develop::quality::with_recovered(decoded, rawmakase_cancel::Cancel::NEVER)
            .expect("recover scan"),
    );
    let progress = Arc::new(crate::app::develop::film_dust::DetectProgress::default());
    let runtimes = crate::environment::onnx_runtime();
    let t0 = std::time::Instant::now();
    let wake: crate::app::shell::host::Wake = Arc::new(|| {});
    let scan = crate::app::develop::film_dust::ScanFile {
        decoded_from: crate::storage::Identity::read(&scan).expect("the scan's identity"),
        path: scan,
    };
    let detected = crate::app::develop::film_dust::detect_on_image(
        Some(&scan),
        &image,
        &pack,
        &runtimes,
        rawmakase_cancel::Cancel::NEVER,
        &progress,
        &wake,
    )
    .expect("detect_on_image");
    mask_assets::publish(detected.map.clone());
    let detect_s = t0.elapsed().as_secs_f64();

    let dust = FilmDust {
        enabled: true,
        sensitivity: 50.,
        asset: Some(detected.asset.clone()),
        excluded: Vec::new(),
        unknown: Default::default(),
    };
    let recipe = crate::model::recipe::Recipe {
        film_dust: dust.clone(),
        ..Default::default()
    };
    let t1 = std::time::Instant::now();
    crate::develop::quality::prepare_source(&image, &recipe, rawmakase_cancel::Cancel::NEVER)
        .expect("heal scan");
    let heal_s = t1.elapsed().as_secs_f64();
    let healed = match crate::develop::retouch::film_dust::source_now(&image, &image, &dust, None) {
        crate::develop::retouch::film_dust::Source::Ready(im) => im,
        _ => panic!("expected healed image in cache"),
    };
    let found =
        crate::develop::retouch::film_dust::found(&image, &dust, None).expect("found cached");
    eprintln!(
        "LIVE SCAN {}x{}: within_contract={}, candidates={}, healed_regions={}, pixels={}, detect={:.2}s, heal={:.2}s, changed={}",
        image.width,
        image.height,
        detected.asset.within_contract,
        detected.candidates,
        found.healed_regions,
        found.pixels,
        detect_s,
        heal_s,
        !Arc::ptr_eq(&image, &healed),
    );
    assert!(detected.asset.within_contract);
    assert!(found.healed_regions > 0);
    assert!(!Arc::ptr_eq(&image, &healed));
}
