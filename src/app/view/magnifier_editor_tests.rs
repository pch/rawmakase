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
        (1., 4),
        (1., 5),
        (1., 6),
        (1., 6),
        (-1., 5),
        (-1., 4),
        (-1., 3),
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

/// Stepping to the next photo in a Loupe that draws its photos itself, the
/// parked loupe stays where it is while that photo loads, as the app's own
/// controls do: only its glass waits for the photo.
#[test]
fn the_loupes_parked_loupe_stays_while_the_next_photo_loads() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_fn(3000, 2000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .save(folder.join(name))?;
    }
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
    let photos: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();
    library.select(Some(photos[0]));
    library.open_loupe();
    e.set_library(library);
    e.core.module = Module::Library;
    e.view
        .magnifier
        .set_mode(crate::app::view::magnifier::Mode::Parked);
    e.toggle_magnifier();
    let level = egui::Id::new("magnifier-parked").with("level");
    // Where the loupe's level is, when the loupe is drawn: over two frames,
    // as a response is read from the frame before too.
    let frame = |e: &mut Editor| {
        for _ in 0..2 {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 800.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    e.library_view(ui, false);
                },
            )
            .textures_delta
            .clear();
        }
        ctx.read_response(level).map(|r| r.rect)
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let at = loop {
        if let Some(at) = frame(&mut e) {
            break at;
        }
        assert!(std::time::Instant::now() < deadline, "the loupe shows");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    e.core.library.as_mut().unwrap().select(Some(photos[1]));
    assert_eq!(frame(&mut e), Some(at), "the next photo is still loading");
    Ok(())
}

/// Each photo view keeps its own mode: the loupe parked in the grid stays
/// parked there, while the Loupe and Develop, chosen nothing of their own, still
/// follow the pointer, and a mode chosen in Develop leaves the grid's alone.
#[test]
fn each_photo_view_keeps_its_own_magnifier_mode() -> anyhow::Result<()> {
    use crate::app::view::magnifier::Mode;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_fn(600, 400, |x, y| {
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
    e.set_library(library);
    e.core.module = Module::Library;
    e.toggle_magnifier();
    let level = egui::Id::new("magnifier-parked").with("level");
    // Whether the Library's view draws the parked loupe: over two frames, as
    // a response is read from the frame before too.
    let parked = |e: &mut Editor| {
        let mut drawn = false;
        for _ in 0..2 {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 800.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    e.library_view(ui, false);
                },
            )
            .textures_delta
            .clear();
            drawn = ctx.read_response(level).is_some();
        }
        drawn
    };
    assert!(!parked(&mut e), "the grid follows the pointer at first");
    // As the menu over the grid chooses it.
    e.view.magnifier.choose_mode(Mode::Parked);
    assert!(parked(&mut e), "parked in the grid");
    e.library_host().unwrap().open_loupe();
    assert!(!parked(&mut e), "the Loupe still follows the pointer");
    e.library_host().unwrap().close_loupe();
    assert!(parked(&mut e), "still parked in the grid");
    e.core.module = Module::Develop;
    e.show_magnifier_in_view();
    assert!(
        e.view.magnifier.follows(),
        "Develop still follows the pointer"
    );
    e.view.magnifier.choose_mode(Mode::Track);
    e.core.module = Module::Library;
    assert!(parked(&mut e), "Develop's mode leaves the grid's alone");
    assert!(e.view.magnifier.shows_under_glass());
    e.core.module = Module::Develop;
    e.show_magnifier_in_view();
    assert!(!e.view.magnifier.follows() && !e.view.magnifier.shows_under_glass());
    Ok(())
}

/// The mode chosen in each photo view is saved, and the next launch opens
/// each view in it; a view or a mode this version doesn't know, saved by
/// another, is written back as it was read.
#[test]
fn each_views_magnifier_mode_is_kept_across_launches() -> anyhow::Result<()> {
    use crate::app::view::magnifier::Mode;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.json");
    let ctx = egui::Context::default();
    let session = crate::app::preferences::session::Session {
        magnifier_modes: [("lightbox", "stay"), ("survey", "orbit")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        ..Default::default()
    };
    let mut e = Editor::with_context(&ctx, None, session, None);
    e.core.session.set_file(Some(path.clone()));
    e.show_magnifier_in_view();
    assert!(
        e.view.magnifier.follows(),
        "Develop follows the pointer at first"
    );
    e.view.magnifier.choose_mode(Mode::Parked);
    e.core.module = Module::Library;
    e.show_magnifier_in_view();
    e.view.magnifier.choose_mode(Mode::Eyes);
    // As each frame does once the views have drawn.
    e.remember_magnifier_mode();
    e.core.session.flush();
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(&path)?)?;
    let modes: Vec<_> = saved
        .magnifier_modes
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        modes,
        [
            ("develop", "stay"),
            ("grid", "track-eyes"),
            ("lightbox", "stay"),
            ("survey", "orbit"),
        ]
    );
    let mut next = Editor::with_context(&ctx, None, saved, None);
    next.show_magnifier_in_view();
    assert!(
        next.view.magnifier.shows_under_glass(),
        "Develop stays in place"
    );
    next.core.module = Module::Library;
    next.show_magnifier_in_view();
    assert!(next.view.magnifier.tracks_eyes(), "the grid tracks eyes");
    Ok(())
}

/// An offline JPEG with no 1:1 preview in the Loupe: the magnifier left on
/// shows unchecked in the menu bar, as the toolbar shows it off.
#[test]
fn a_magnifier_that_cant_magnify_is_unchecked_in_the_menu() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::new(30, 20).save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&folder)?;
    std::fs::remove_file(folder.join("a.jpg"))?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let mut library = library::Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    e.set_library(library);
    e.core.module = Module::Library;
    e.view.magnifier.on = true;
    let magnifier = crate::platform::menu::Action::Command("magnifier");
    assert!(e.menu_state(magnifier, &ctx).1);
    e.library_host().unwrap().open_loupe();
    assert!(e.magnifier_blocked().is_some());
    assert!(!e.menu_state(magnifier, &ctx).1);
    Ok(())
}
