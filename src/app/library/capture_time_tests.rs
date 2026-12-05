//! Edit Capture Time in the app: the window's Change moves the photos and
//! sorts them by their new times, as one change Undo takes back.
use crate::app::testing::editor_with_catalog;
use eframe::egui::{self, Key, Modifiers, Pos2, Rect, Vec2};

fn press(e: &mut crate::app::Editor, key: Key, modifiers: Modifiers) {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            events: [true, false]
                .map(|pressed| egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .into(),
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
}

#[test]
fn correcting_one_cameras_time_moves_its_photos_and_undo_takes_it_back() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let [a, b, c, d] = ids[..] else { panic!() };
    let mut library = e.library_host().unwrap();
    library
        .session
        .catalog_mut_for_tests()
        .fill_capture_times(&[
            (a, "2024-05-01T10:00:00.000".into()),
            (b, "2024-05-01T10:01:00.000".into()),
            // Another camera, its clock five minutes fast: taken before `a`.
            (c, "2024-05-01T10:02:00.000".into()),
            (d, "2024-05-01T10:05:30.000".into()),
        ])?;
    library.session.reload()?;
    library.resort_by_capture_time();
    library.filter();
    assert_eq!(library.shown(), [a, b, c, d]);
    library.select(Some(c));
    library.select_range_to(d);
    library.select(Some(c));
    library.edit_capture_time(vec![c, d]);
    let dialog = library.ui.capture_time.as_mut().unwrap();
    assert_eq!(dialog.typed, "2024-05-01 10:02:00");
    dialog.typed = "2024-05-01 09:57:00".into();
    let dialog = library.ui.capture_time.take().unwrap();
    library.change_capture_time(&dialog)?;
    assert_eq!(library.shown(), [c, a, d, b]);
    assert_eq!(
        library.photo(c).unwrap().captured,
        "2024-05-01T09:57:00.000"
    );
    assert_eq!(
        library.photo(d).unwrap().captured,
        "2024-05-01T10:00:30.000"
    );
    e.undo();
    assert_eq!(e.core.library.as_ref().unwrap().shown(), [a, b, c, d]);
    e.redo();
    assert_eq!(e.core.library.as_ref().unwrap().shown(), [c, a, d, b]);
    Ok(())
}

#[test]
fn the_typed_time_is_taken_from_the_photos_time_when_changed() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let a = ids[0];
    let mut library = e.library_host().unwrap();
    library
        .session
        .catalog_mut_for_tests()
        .fill_capture_times(&[(a, "2024-05-01T10:00:00.000".into())])?;
    library.session.reload()?;
    library.select(Some(a));
    library.edit_capture_time(vec![a]);
    // Read again meanwhile, an hour later (Read Metadata from Files).
    library
        .session
        .catalog_mut_for_tests()
        .shift_capture(&[a], 3600)?;
    library.session.reload()?;
    let mut dialog = library.ui.capture_time.take().unwrap();
    dialog.typed = "2024-05-01 12:00:00".into();
    library.change_capture_time(&dialog)?;
    assert_eq!(
        library.photo(a).unwrap().captured,
        "2024-05-01T12:00:00.000"
    );
    Ok(())
}

#[test]
fn shifting_by_hours_needs_no_time_and_keys_wait_behind_the_window() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let [a, b] = ids[..] else { panic!() };
    let mut library = e.library_host().unwrap();
    library
        .session
        .catalog_mut_for_tests()
        .fill_capture_times(&[(b, "2024-05-01T10:00:00.000".into())])?;
    library.session.reload()?;
    library.select(Some(a));
    library.select_range_to(b);
    library.select(Some(a));
    // The active photo has no time: only whole hours can be given.
    library.edit_capture_time(vec![a, b]);
    let dialog = library.ui.capture_time.as_mut().unwrap();
    assert!(dialog.by_hours);
    dialog.hours = "-2".into();
    assert!(e.capture_time_open());
    press(&mut e, Key::Num3, Modifiers::NONE);
    let mut library = e.library_host().unwrap();
    assert_eq!(library.photo(a).unwrap().rating, 0);
    let dialog = library.ui.capture_time.take().unwrap();
    library.change_capture_time(&dialog)?;
    assert_eq!(library.photo(a).unwrap().captured, "");
    assert_eq!(
        library.photo(b).unwrap().captured,
        "2024-05-01T08:00:00.000"
    );
    Ok(())
}

/// The window as Lightroom's lays it out, typing a time and shifting by
/// hours, and the Metadata panel's Capture Time row with its button.
#[test]
fn shots_of_edit_capture_time() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.RAF", "b.RAF"] {
        std::fs::write(folder.join(name), b"synthetic raw")?;
    }
    let catalog = directory.path().join("shots.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&folder)?;
    let open = move |e: &mut crate::app::Editor, ctx: &egui::Context, hours: bool| {
        let mut library = crate::app::library::Library::load(&catalog, ctx.clone()).unwrap();
        let ids: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();
        library
            .session
            .catalog_mut_for_tests()
            .fill_capture_times(&[
                (ids[0], "2024-05-01T12:30:15.000".into()),
                (ids[1], "2024-05-01T12:31:02.000".into()),
            ])
            .unwrap();
        library.session.reload().unwrap();
        library.filter();
        library.select(Some(ids[0]));
        library.edit_capture_time(ids);
        if hours {
            let dialog = library.ui.capture_time.as_mut().unwrap();
            dialog.by_hours = true;
            dialog.hours = "-2".into();
        }
        e.set_library(library);
    };
    for (name, hours) in [
        ("edit-capture-time", false),
        ("edit-capture-time-hours", true),
    ] {
        let open = open.clone();
        crate::app::ui::shots::shot(
            name,
            egui::vec2(640., 480.),
            move |e, ctx| open(e, ctx, hours),
            |e, ctx| e.library_host().unwrap().capture_time_window(ctx),
        );
    }
    crate::app::ui::shots::shot(
        "metadata-capture-time",
        egui::vec2(320., 900.),
        move |e, ctx| {
            open(e, ctx, false);
            e.library_host().unwrap().ui.capture_time = None;
        },
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 300., |ui| {
                ui.set_height(880.);
                e.library_host().unwrap().info_panel(ui, |_| {});
            });
        },
    );
    Ok(())
}

/// The window's rows line up as Lightroom's: the original time's digits
/// start where the corrected time's field's do, inside its margin, and the
/// hours' field where the corrected time's does.
#[test]
fn the_windows_times_and_fields_share_a_left_edge() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let mut library = e.library_host().unwrap();
    library
        .session
        .catalog_mut_for_tests()
        .fill_capture_times(&[(ids[0], "2024-05-01T12:30:15.000".into())])?;
    library.session.reload()?;
    library.filter();
    library.edit_capture_time(ids);
    let ctx = e.context.clone();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let left = |e: &mut crate::app::Editor, label: &str| {
        let frame = |e: &mut crate::app::Editor| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                    ..Default::default()
                },
                |ui| e.library_host().unwrap().capture_time_window(ui.ctx()),
            )
        };
        frame(e).textures_delta.clear();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                ..Default::default()
            },
            |ui| e.library_host().unwrap().capture_time_window(ui.ctx()),
        );
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.expect("on");
        let edge = |name: &str| {
            update
                .nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| n.label() == Some(name))
                .and_then(|n| n.bounds())
                .unwrap_or_else(|| panic!("no {name}"))
                .x0
        };
        (edge("Original Time"), edge(label))
    };
    let inset = f64::from(super::capture_time::FIELD_TEXT);
    let (original, corrected) = left(&mut e, "Corrected Time");
    assert!(
        (original - corrected - inset).abs() < 1.,
        "{original} {corrected}"
    );
    e.library_host()
        .unwrap()
        .ui
        .capture_time
        .as_mut()
        .unwrap()
        .by_hours = true;
    let (_, hours) = left(&mut e, "Hours");
    assert!((corrected - hours).abs() < 1., "{corrected} {hours}");
    Ok(())
}

/// Hours are typed, whole, -23 to 23, a plus sign allowed.
#[test]
fn hours_are_whole_and_within_a_day() {
    let at = |hours: &str| {
        super::capture_time::CaptureTimeEdit {
            ids: Vec::new(),
            lead: crate::catalog::PhotoId(1),
            by_hours: true,
            typed: String::new(),
            hours: hours.into(),
        }
        .seconds(None)
    };
    assert_eq!(at("+3"), Some(3 * 3600));
    assert_eq!(at(" -23 "), Some(-23 * 3600));
    for refused in ["24", "-24", "", "1.5", "two"] {
        assert_eq!(at(refused), None, "{refused:?}");
    }
}
