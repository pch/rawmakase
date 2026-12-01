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
    let library = e.library.as_mut().unwrap();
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
    let dialog = library.capture_time.as_mut().unwrap();
    assert_eq!(dialog.typed, "2024-05-01 10:02:00");
    dialog.typed = "2024-05-01 09:57:00".into();
    let dialog = library.capture_time.take().unwrap();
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
    assert_eq!(e.library.as_ref().unwrap().shown(), [a, b, c, d]);
    e.redo();
    assert_eq!(e.library.as_ref().unwrap().shown(), [c, a, d, b]);
    Ok(())
}

#[test]
fn the_typed_time_is_taken_from_the_photos_time_when_changed() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let a = ids[0];
    let library = e.library.as_mut().unwrap();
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
    let mut dialog = library.capture_time.take().unwrap();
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
    let library = e.library.as_mut().unwrap();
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
    let dialog = library.capture_time.as_mut().unwrap();
    assert!(dialog.by_hours);
    dialog.hours = -2;
    assert!(e.capture_time_open());
    press(&mut e, Key::Num3, Modifiers::NONE);
    let library = e.library.as_mut().unwrap();
    assert_eq!(library.photo(a).unwrap().rating, 0);
    let dialog = library.capture_time.take().unwrap();
    library.change_capture_time(&dialog)?;
    assert_eq!(library.photo(a).unwrap().captured, "");
    assert_eq!(
        library.photo(b).unwrap().captured,
        "2024-05-01T08:00:00.000"
    );
    Ok(())
}
