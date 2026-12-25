//! Editor tests of `color_checker`: its window and what Use and Close do.
use super::*;
use crate::app::testing::{centre, press_and_release};
use crate::camera_data::Metadata;
use eframe::egui::Rect;

fn metadata() -> Metadata {
    Metadata {
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    }
}

fn found() -> Box<Measured> {
    let forward = [[0.6, 0.3, 0.0642], [0.25, 0.9, -0.15], [0.02, -0.1, 0.9049]];
    let name = "ColorChecker 2026-12-25 11.41.24";
    let (profile, dcp) =
        crate::camera_profiles::measured::profile(&metadata(), name, forward).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let file = staging.path().join(format!("{name}.dcp"));
    std::fs::write(&file, dcp).unwrap();
    let patch = |i: usize| {
        let (x, y) = (0.2 + 0.1 * (i % 6) as f32, 0.3 + 0.12 * (i / 6) as f32);
        [[x, y], [x + 0.05, y], [x + 0.05, y + 0.06], [x, y + 0.06]]
    };
    let picture = |warm: u8| {
        image::RgbImage::from_fn(300, 200, |x, y| {
            image::Rgb([(x / 2) as u8 + warm, (y / 2) as u8 + 60, 120 - warm])
        })
    };
    Box::new(Measured {
        profile: Arc::new(profile),
        dcp: file,
        staging: Arc::new(staging),
        gains: [1.2, 1., 0.8],
        patches: (0..24).map(patch).collect(),
        error_before: 3.9,
        error_after: 2.1,
        before: picture(60),
        after: picture(0),
    })
}

/// An editor with the window open and its search running.
fn looking(ctx: &egui::Context) -> (Editor, u64) {
    let mut e = Editor::with_context(
        ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.document.metadata = Some(metadata());
    e.core.module = Module::Develop;
    let (generation, _) = e.core.document.color_checker.start();
    e.color_checker.open = Some(Window {
        load: e.core.document.load_id(),
        recipe: e.core.document.edit.recipe().clone(),
        shown: Shown::Looking,
    });
    (e, generation)
}

/// Draws the window's frames and clicks its button `label`.
fn click(ctx: &egui::Context, e: &mut Editor, label: &str) {
    let mut frame = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| e.color_checker_window(ui.ctx()),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("on")
    };
    frame(vec![]);
    let shown = frame(vec![]);
    let node = shown
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label() == Some(label))
        .unwrap_or_else(|| panic!("no {label}"))
        .clone();
    let [down, up] = press_and_release(centre(&node));
    frame(down);
    frame(up);
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    ctx
}

/// Finding a chart changes nothing by itself; Use puts the profile and the white
/// balance in the edit as one step, which Undo takes back.
#[test]
fn use_is_one_step_with_the_profile_and_white_balance() {
    let ctx = context();
    let (mut e, generation) = looking(&ctx);
    assert!(e.command_modal() && e.workspace_modal());
    assert_eq!(e.running_work()[0].key, "color checker");
    let before = e.core.document.edit.recipe().clone();
    let found = found();
    e.color_checker_ready(generation, Ok(found.clone()));
    assert!(e.running_work().is_empty());
    assert_eq!(e.core.document.edit.recipe(), &before);

    click(&ctx, &mut e, "Use");
    assert!(!e.color_checker_open());
    let mut expected = before.clone();
    apply(
        &mut expected,
        found.profile.clone(),
        found.gains,
        &metadata(),
    );
    let used = e.core.document.edit.recipe();
    assert_eq!(used.profile.as_ref(), Some(&found.profile));
    assert_eq!(used.wb, expected.wb);
    assert_ne!(used.wb, before.wb);
    let (steps, applied) = e.core.document.edit.history().steps();
    assert_eq!((applied, steps[0].name.as_str()), (1, "ColorChecker"));
    e.undo();
    assert_eq!(e.core.document.edit.recipe().profile, before.profile);
    assert_eq!(e.core.document.edit.recipe().wb, before.wb);
}

/// Cancel stops the search, and what it still finds opens nothing, nor does it answer
/// a search started after it.
#[test]
fn a_cancelled_search_opens_nothing() {
    let ctx = context();
    let (mut e, first) = looking(&ctx);
    click(&ctx, &mut e, "Cancel");
    assert!(!e.color_checker_open() && e.running_work().is_empty());
    e.color_checker_ready(first, Ok(found()));
    assert!(!e.color_checker_open());

    let (second, _) = e.core.document.color_checker.start();
    e.color_checker.open = Some(Window {
        load: e.core.document.load_id(),
        recipe: e.core.document.edit.recipe().clone(),
        shown: Shown::Looking,
    });
    e.color_checker_ready(first, Ok(found()));
    assert!(e.core.document.color_checker.is_running());
    e.color_checker_ready(second, Err("No ColorChecker Classic found".into()));
    assert!(e.running_work().is_empty());
    click(&ctx, &mut e, "Close");
    assert!(!e.color_checker_open());
    assert_eq!(e.core.document.edit.history().steps().1, 0);
}

/// Save Profile adds the profile to the library, where the open photo's Profile menu
/// lists the one Use puts in the edit; the profile stays unused. The file being
/// imported outlives the window.
#[test]
fn a_saved_profile_is_listed_for_the_photo() {
    let ctx = context();
    let temp = tempfile::tempdir().unwrap();
    let (mut e, _) = looking(&ctx);
    e.core.libraries.profiles =
        crate::camera_profiles::ProfileLibrary::in_dirs(vec![temp.path().join("library")]);
    e.core.document.path = Some(temp.path().join("photo.dng"));
    // The photo's starting edit, as opening it settles it.
    e.list_profiles_after_import();
    let (generation, _) = e.core.document.color_checker.start();
    let edit = e.core.document.edit.recipe().clone();
    e.color_checker.open.as_mut().unwrap().recipe = edit.clone();
    let found = found();
    let (profile, file) = (found.profile.clone(), found.dcp.clone());
    e.color_checker_ready(generation, Ok(found));
    click(&ctx, &mut e, "Save Profile");
    assert!(e.color_checker_open());
    e.close_color_checker();
    assert!(file.exists(), "deleted before it is imported");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !e.core.document.profiles.contains(&profile) {
        assert!(
            std::time::Instant::now() < deadline,
            "not listed: {}",
            e.core.messages.line()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        e.events(&ctx);
    }
    assert_eq!(e.core.document.edit.recipe(), &edit);
}

/// Another photo opened meanwhile, by a command from outside, or Library shown
/// closes the window and stops its search.
#[test]
fn the_window_closes_with_its_photo_and_develop() {
    let ctx = context();
    let leave: [fn(&mut Editor); 2] = [
        |e| {
            e.core.document.start_load();
        },
        |e| e.core.module = Module::Library,
    ];
    for leave in leave {
        let (mut e, _) = looking(&ctx);
        leave(&mut e);
        e.color_checker_window(&ctx);
        assert!(!e.color_checker_open() && e.running_work().is_empty());
    }
}

/// An edit changed while the window is open, from outside, is not the one compared:
/// neither a running search nor a result is used for it.
#[test]
fn an_edit_changed_meanwhile_is_not_measured_over() {
    let ctx = context();
    for arrived in [false, true] {
        let (mut e, generation) = looking(&ctx);
        if arrived {
            e.color_checker_ready(generation, Ok(found()));
        }
        e.change_edit(Some(Step::new("Exposure", "")), |r| r.exposure = 1.);
        // Fails unless the window only offers to close.
        click(&ctx, &mut e, "Close");
        e.color_checker_ready(generation, Ok(found()));
        assert!(!e.color_checker_open());
        assert_eq!(e.core.document.edit.recipe().profile, None);
    }
}

/// A search waits for what is still to land in the edit.
#[test]
fn a_search_waits_for_a_running_fit() {
    let ctx = context();
    let (mut e, _) = looking(&ctx);
    e.close_color_checker();
    e.core.document.path = Some("photo.dng".into());
    e.core.document.camera_look.start();
    e.start_color_checker();
    assert!(!e.color_checker_open());
    assert!(e.core.messages.line().contains("still being worked out"));
}

/// The window in each state, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_color_checker() {
    let shot = |name: &str, shown: fn() -> Shown, saved: bool| {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(860., 640.),
            move |e, _| {
                let shown = shown();
                if let (true, Shown::Found(found, _)) = (saved, &shown) {
                    e.core.document.profiles = vec![found.profile.clone()];
                }
                e.color_checker.open = Some(Window {
                    load: e.core.document.load_id(),
                    recipe: e.core.document.edit.recipe().clone(),
                    shown,
                });
            },
            |e, ctx| e.color_checker_window(ctx),
        );
    };
    shot("color-checker-looking", || Shown::Looking, false);
    shot(
        "color-checker-none",
        || {
            Shown::Failed("No ColorChecker Classic found. Its 24 patches must all be visible; if they are small in the photo, crop closer to them and try again".into())
        },
        false,
    );
    shot("color-checker-found", || Shown::Found(found(), None), false);
    shot("color-checker-saved", || Shown::Found(found(), None), true);
}
