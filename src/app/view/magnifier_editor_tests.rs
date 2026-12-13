//! Editor tests of `magnifier`: the whole editor driven through its frames.
use crate::app::*;

/// In the Library's Loupe, a RAW (drawn through Develop's pipeline) can be
/// magnified at Fit and zoomed in alike; a point chosen on the minimap of a photo
/// the Loupe draws itself zooms in there.
#[test]
fn the_librarys_loupe_magnifies_raws_at_any_zoom_and_its_minimap_zooms() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    for name in ["a.ARW", "b.ARW"] {
        std::fs::write(photos.join(name), name)?;
    }
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.set_library(library::Library::load(&path, ctx)?);
    e.core.module = Module::Library;
    e.library_host().unwrap().open_loupe();
    assert!(e.core.library.as_ref().unwrap().loupe_develops().is_some());
    assert_eq!(e.magnifier_blocked(), None);
    e.toggle_magnifier();
    assert!(e.view.magnifier.on);
    e.library_inspect([0.25, 0.75]);
    assert!(e.view.zoom.on);
    assert!(e.view.glide.is_some());
    assert_eq!(e.magnifier_blocked(), None);
    assert!(e.view.magnifier.on);
    Ok(())
}

/// Zoomed in on a photo the Loupe draws itself, the lens stays off the minimap
/// drawn over it, as it does in Develop: the minimap, on top, takes the pointer.
#[test]
fn the_loupes_lens_stays_off_its_minimap() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_fn(3000, 2000, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    })
    .save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let mut library = library::Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    e.set_library(library);
    e.core.module = Module::Library;
    e.toggle_magnifier();
    e.view.zoom.on = true;
    // Whether the lens was drawn in a frame with the pointer at `at`.
    let frame = |e: &mut Editor, at: egui::Pos2| {
        let mut lens = false;
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events: vec![egui::Event::PointerMoved(at)],
                ..Default::default()
            },
            |ui| {
                e.library_view(ui, false);
                lens = crate::app::view::magnifier::cue_hidden_this_frame(ui.ctx());
            },
        )
        .textures_delta
        .clear();
        lens
    };
    let middle = egui::pos2(600., 400.);
    let minimap = egui::Id::new("magnifier-minimap");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !(frame(&mut e, middle) && ctx.read_response(minimap).is_some()) {
        assert!(
            std::time::Instant::now() < deadline,
            "the lens and minimap show"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let on_map = ctx.read_response(minimap).unwrap().rect.center();
    // From the frame the pointer moves onto it.
    assert!(!frame(&mut e, on_map));
    assert!(!frame(&mut e, on_map));
    assert!(frame(&mut e, middle));
    Ok(())
}

/// Zoomed in on a photo the Loupe draws itself, the wheel over the lens steps
/// the magnifier's level, as at Fit.
#[test]
fn zoomed_in_the_wheel_steps_the_loupes_magnifier() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_fn(3000, 2000, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    })
    .save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let mut library = library::Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    e.set_library(library);
    e.core.module = Module::Library;
    e.toggle_magnifier();
    // Short of 50%, so 1× still magnifies the view twice.
    e.view.zoom.on = true;
    e.view.zoom.level = 0.4;
    let middle = egui::pos2(600., 400.);
    // Whether the lens was drawn in a frame with the pointer in the middle
    // and `events` after it.
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut lens = false;
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events: [vec![egui::Event::PointerMoved(middle)], events].concat(),
                ..Default::default()
            },
            |ui| {
                e.library_view(ui, false);
                lens = crate::app::view::magnifier::cue_hidden_this_frame(ui.ctx());
            },
        )
        .textures_delta
        .clear();
        lens
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !frame(&mut e, vec![]) {
        assert!(std::time::Instant::now() < deadline, "the lens shows");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let steps = [
        (1., 1),
        (1., 2),
        (1., 3),
        (1., 3),
        (-1., 2),
        (-1., 1),
        (-1., 0),
        (-1., 0),
    ];
    for (delta, level) in steps {
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0., delta),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(frame(&mut e, vec![wheel]));
        assert_eq!(e.view.magnifier.level, level);
    }
    Ok(())
}
