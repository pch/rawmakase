//! The magnifier over the photos Survey, the grid and the filmstrip show
//! (`hover_lens`), drawn as frames with the pointer over them.
use super::Library;
use super::compare::{Framing, OneToOne};
use super::zoom::{Regions, Source, Turn};
use crate::app::view::magnifier::Magnifier;
use crate::app::view::navigator::Zoom;
use crate::catalog::preview_cache::{PreviewCache, PreviewKind, Previews, Stamp};
use crate::catalog::{Catalog, PhotoId};
use anyhow::Result;
use eframe::egui;
use std::path::PathBuf;

/// The camera preview each RAW made here holds, in pixels.
const PREVIEW: [u32; 2] = [720, 480];

/// A catalog of `names`: a `.dng` is a RAW holding a camera preview
/// [`PREVIEW`] pixels in size, anything else a 3000 × 2000 JPEG. Its
/// photos' 1:1 previews are read from a cache of its own, whose path is
/// returned. It draws in `ctx`.
fn catalog(names: &[&str], ctx: &egui::Context) -> Result<(tempfile::TempDir, Library, PathBuf)> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in names {
        if name.ends_with(".dng") {
            let made = tempfile::tempdir()?;
            let preview = image::RgbImage::from_fn(PREVIEW[0], PREVIEW[1], |x, y| {
                image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
            });
            let raw = crate::environment::preview_reads::fixture::with_previews(
                made.path(),
                &[preview],
                None,
            );
            std::fs::copy(raw, folder.join(name))?;
        } else {
            image::RgbImage::from_fn(3000, 2000, |x, y| {
                image::Rgb([(x % 256) as u8, (y % 256) as u8, 40])
            })
            .save(folder.join(name))?;
        }
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let cache = directory.path().join("previews.sqlite3");
    library.ui.hover_lens.regions =
        Regions::with_previews(crate::app::shell::host::noop_wake(), Previews::new(&cache));
    Ok((directory, library, cache))
}

/// Draws the Library as the app does, the filmstrip and then the view, with
/// the pointer `at` and the magnifier on; `settle` draws again as the
/// reader brings a pixel of the photo, for its size, and then the region
/// under the lens.
struct Frames {
    ctx: egui::Context,
    zoom: Zoom,
    magnifier: Magnifier,
}
impl Frames {
    fn new() -> Self {
        let mut magnifier = Magnifier::default();
        magnifier.on = true;
        Self {
            ctx: egui::Context::default(),
            zoom: Zoom::default(),
            magnifier,
        }
    }
    fn draw(&mut self, library: &mut Library, at: egui::Pos2, events: Vec<egui::Event>) {
        let mut events = events;
        events.insert(0, egui::Event::PointerMoved(at));
        let active = library.selection.active;
        self.ctx
            .run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 800.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    library.filmstrip_panel(ui, active, super::Module::Library, None);
                    library.grid(
                        ui,
                        &mut self.zoom,
                        true,
                        self.magnifier.on.then_some(&mut self.magnifier),
                        Default::default(),
                        Default::default(),
                    );
                },
            )
            .textures_delta
            .clear();
    }
    fn frame(&mut self, library: &mut Library, at: egui::Pos2) {
        self.draw(library, at, vec![]);
    }
    fn settle(&mut self, library: &mut Library, at: egui::Pos2) {
        for k in 0..4 {
            if k > 0 {
                library.ui.hover_lens.regions.wait();
            }
            self.frame(library, at);
        }
    }
    /// Gives every photo a 3:2 grid preview, as the preview workers would,
    /// and draws a frame.
    fn previews(&mut self, library: &mut Library) {
        for photo in library.session.photos().to_vec() {
            library
                .cache
                .insert_thumb(photo.path, &image::RgbImage::new(300, 200));
        }
        library.sync_textures(&self.ctx);
        self.frame(library, egui::Pos2::ZERO);
    }
    /// Where `id`'s cell is in the grid, from the last frame.
    fn cell(&self, id: PhotoId) -> egui::Rect {
        self.ctx
            .read_response(egui::Id::new(("catalog-photo-cell", id)))
            .expect("a cell drawn")
            .rect
    }
}

/// The ids of `library`'s photos, in catalog order.
fn ids(library: &Library) -> Vec<PhotoId> {
    library.session.photos().iter().map(|p| p.id).collect()
}

/// What the editor finds of `id`'s 1:1 preview at the edit stamp the lens
/// asked at: stored or not, under the identity "edit", for an edit that
/// frames the photo as `framing` says.
fn found(library: &mut Library, framing: Framing, stored: bool) {
    let (id, stamp) = library.hover_lens_wants().expect("a photo to look up");
    let path = library.photo(id).unwrap().path.clone();
    library.set_hover_one_to_one(
        id,
        OneToOne {
            stamp,
            path,
            identity: "edit".into(),
            stored,
            standard: false,
            framing: Some(framing),
            dimensions: None,
        },
    );
}

/// The middle of the lens's region, as fractions of the image read.
fn centre(library: &Library) -> [f32; 2] {
    let (_, [x, y, w, h]) = library
        .ui
        .hover_lens
        .regions
        .lens
        .as_ref()
        .expect("a lens region");
    [x + w / 2., y + h / 2.]
}

/// The point `[x, y]` of the way across the photo drawn at `at`.
fn into(at: egui::Rect, [x, y]: [f32; 2]) -> egui::Pos2 {
    at.min + egui::vec2(x * at.width(), y * at.height())
}

/// With the magnifier on, the lens over a RAW in the grid, drawn with its
/// edit, reads the camera's embedded preview while no 1:1 preview of its
/// edit is stored, at the preview's own size and through the edit's crop,
/// and marks it as the camera's. Once a Standard preview of the edit is
/// stored, it reads that instead, unmarked, at its size; once a 1:1 preview
/// is, that, unmarked. Nothing is ever built for it. What was read for an edit that has since turned
/// the photo, for an older edit, or for the photo the pointer has left, is
/// never shown.
#[test]
fn the_grid_magnifies_a_raw_s_camera_preview_through_its_crop() -> Result<()> {
    let mut frames = Frames::new();
    let (_directory, mut library, cache) = catalog(&["a.dng", "b.dng"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    // The first photo's thumbnail is its edit's, cut to the crop below.
    library
        .cache
        .insert_edited(ids[0], &image::RgbImage::new(150, 200));
    library.sync_textures(&frames.ctx);
    let over_a = frames.cell(ids[0]).center();
    frames.frame(&mut library, over_a);
    // Its 1:1 preview is looked up first; until then, no lens.
    assert_eq!(library.hover_lens_wants().map(|(id, _)| id), Some(ids[0]));
    assert!(!library.ui.hover_lens.regions.holds());
    assert!(library.ui.hover_lens.shown.is_none());
    // The edit keeps the right half of the photo.
    let cropped = Framing {
        crop: [0.5, 0., 1., 1.],
        ..Framing::default()
    };
    found(&mut library, cropped, false);
    assert_eq!(library.hover_lens_wants(), None);
    frames.settle(&mut library, over_a);
    let at = library.ui.hover_lens.shown.as_ref().expect("a lens").at;
    let over = into(at, [1. / 3., 1. / 3.]);
    frames.settle(&mut library, over);
    let upright = Source::Embedded(Turn::default());
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(ids[0], &library.photo(ids[0]).unwrap().path, &upright),
        "{:?}",
        regions.source()
    );
    assert_eq!(regions.full, Some(PREVIEW));
    // A third of the way into the crop is two thirds of the way across the
    // camera's preview.
    let c = centre(&library);
    assert!(
        (c[0] - 2. / 3.).abs() < 0.05 && (c[1] - 1. / 3.).abs() < 0.05,
        "{c:?}"
    );
    let shown = library.ui.hover_lens.shown.as_ref().expect("a lens");
    assert_eq!(shown.id, ids[0]);
    assert!(shown.camera);
    // Nothing was asked to be built.
    assert!(library.ui.compare.wants.is_empty());

    // The edit now turns the photo a quarter, at the same stamp here, so
    // nothing else lets the old preview go: the upright one goes at once.
    let turned = Turn {
        quarters: 1,
        ..Turn::default()
    };
    let mut again = library.ui.hover_lens.found_for_tests(ids[0]).unwrap();
    again.framing = Some(Framing {
        turn: turned,
        ..Framing::default()
    });
    library.set_hover_one_to_one(ids[0], again);
    frames.frame(&mut library, over);
    let regions = &library.ui.hover_lens.regions;
    assert_eq!(regions.source(), &Source::Embedded(turned));
    assert_eq!((regions.full, regions.lens.is_some()), (None, false));
    frames.settle(&mut library, over);
    assert_eq!(library.ui.hover_lens.regions.full, Some([480, 720]));

    // A Standard preview of its edit is stored, as Develop leaving it
    // stores one: the lens reads the edit, smaller, not the camera's.
    let path = library.photo(ids[0]).unwrap().path.clone();
    PreviewCache::open(&cache)?.store_sized(
        &path,
        "edit",
        PreviewKind::Standard,
        &Stamp::read(&path)?,
        640,
        &image::RgbImage::new(640, 427),
    )?;
    let mut standard = library.ui.hover_lens.found_for_tests(ids[0]).unwrap();
    standard.standard = true;
    library.set_hover_one_to_one(ids[0], standard);
    frames.settle(&mut library, over);
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(
            ids[0],
            &library.photo(ids[0]).unwrap().path,
            &Source::Standard("edit".into())
        ),
        "{:?}",
        regions.source()
    );
    assert_eq!(regions.full, Some([640, 427]));
    assert!(regions.lens.is_some());
    assert!(!library.ui.hover_lens.shown.as_ref().unwrap().camera);

    // Its 1:1 preview is stored too: the lens reads it, unmarked.
    PreviewCache::open(&cache)?.store_sized(
        &path,
        "edit",
        PreviewKind::OneToOne,
        &Stamp::read(&path)?,
        0,
        &image::RgbImage::new(1440, 960),
    )?;
    let mut stored = library.ui.hover_lens.found_for_tests(ids[0]).unwrap();
    stored.stored = true;
    library.set_hover_one_to_one(ids[0], stored);
    frames.settle(&mut library, over);
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(
            ids[0],
            &library.photo(ids[0]).unwrap().path,
            &Source::Stored("edit".into())
        ),
        "{:?}",
        regions.source()
    );
    assert_eq!(regions.full, Some([1440, 960]));
    assert!(regions.lens.is_some());
    assert!(!library.ui.hover_lens.shown.as_ref().unwrap().camera);

    // Over the other photo, what was read of the first is not shown, and
    // what is on its way for it is dropped. A lookup made at an older
    // edit is not used: it is looked up again.
    let over_b = frames.cell(ids[1]).center();
    frames.frame(&mut library, over_b);
    assert!(library.ui.hover_lens.shown.is_none());
    let (id, stamp) = library.hover_lens_wants().unwrap();
    assert_eq!(id, ids[1]);
    let path = library.photo(id).unwrap().path.clone();
    let older = OneToOne {
        stamp: stamp.wrapping_add(1),
        path,
        identity: "edit".into(),
        standard: false,
        stored: false,
        framing: Some(Framing::default()),
        dimensions: None,
    };
    library.set_hover_one_to_one(id, older);
    frames.frame(&mut library, over_b);
    assert_eq!(library.hover_lens_wants(), Some((ids[1], stamp)));
    assert!(library.ui.hover_lens.shown.is_none());
    assert!(!library.ui.hover_lens.regions.reads(
        ids[1],
        &library.photo(ids[1]).unwrap().path,
        &upright
    ));
    found(&mut library, Framing::default(), false);
    frames.frame(&mut library, over_b);
    let regions = &library.ui.hover_lens.regions;
    assert!(regions.reads(ids[1], &library.photo(ids[1]).unwrap().path, &upright));
    assert_eq!((regions.full, regions.lens.is_some()), (None, false));
    frames.settle(&mut library, over_b);
    let regions = &library.ui.hover_lens.regions;
    assert_eq!(regions.full, Some(PREVIEW));
    assert_eq!(library.ui.hover_lens.shown.as_ref().unwrap().id, ids[1]);

    // Off, the photo's pixels go.
    frames.magnifier.on = false;
    frames.frame(&mut library, over_b);
    assert!(!library.ui.hover_lens.regions.holds());
    assert!(library.ui.hover_lens.shown.is_none());
    Ok(())
}

/// Parked Track Pointer over a cropped RAW standing in with its camera preview
/// aims at the centre of the edit's crop (`target.at`) when stepped to without
/// hovering, not the centre of the uncropped camera preview (`read.frame`).
/// A Standard preview found stored but gone when read, evicted for the
/// cache's budget without the lens being told, gives way to the RAW's camera
/// preview rather than leaving the photo with no lens.
#[test]
fn a_standard_preview_gone_when_read_falls_back_to_the_camera_s() -> Result<()> {
    let mut frames = Frames::new();
    let (_directory, mut library, _cache) = catalog(&["a.dng"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    library
        .cache
        .insert_edited(ids[0], &image::RgbImage::new(300, 200));
    library.sync_textures(&frames.ctx);
    let over = frames.cell(ids[0]).center();
    frames.frame(&mut library, over);
    found(&mut library, Framing::default(), false);
    let mut standard = library.ui.hover_lens.found_for_tests(ids[0]).unwrap();
    standard.standard = true;
    library.set_hover_one_to_one(ids[0], standard);
    frames.settle(&mut library, over);
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(
            ids[0],
            &library.photo(ids[0]).unwrap().path,
            &Source::Embedded(Turn::default())
        ),
        "{:?}",
        regions.source()
    );
    assert!(regions.lens.is_some());
    assert!(library.ui.hover_lens.shown.as_ref().expect("a lens").camera);
    Ok(())
}

#[test]
fn parked_track_pointer_defaults_to_crop_centre_of_camera_preview() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let mut frames = Frames::new();
    frames.magnifier.set_mode(Mode::Track);
    let (_directory, mut library, _cache) = catalog(&["a.dng"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    library
        .cache
        .insert_edited(ids[0], &image::RgbImage::new(150, 200));
    library.sync_textures(&frames.ctx);
    library.select(Some(ids[0]));
    // Pointer stays off the thumbnail: Track Pointer defaults to the crop's centre.
    frames.frame(&mut library, egui::Pos2::ZERO);
    let cropped = Framing {
        crop: [0.5, 0., 1., 1.],
        ..Framing::default()
    };
    found(&mut library, cropped, false);
    frames.settle(&mut library, egui::Pos2::ZERO);
    // The centre of the right-half crop is x = 0.75 in the uncropped preview.
    let c = centre(&library);
    assert!(
        (c[0] - 0.75).abs() < 0.05 && (c[1] - 0.5).abs() < 0.05,
        "expected crop centre (0.75, 0.5) in uncropped preview, got {c:?}"
    );
    Ok(())
}

/// Until the edit's thumbnail of a RAW is drawn, the grid shows the
/// camera's own, which the edit hasn't cropped or turned: the lens reads
/// the camera's preview upright and aims where the pointer is on that
/// thumbnail, marked as the camera's. Once the edit's thumbnail is drawn,
/// it reads the preview turned and aims through the crop, and what was
/// read upright is never shown over it.
#[test]
fn the_lens_follows_the_camera_s_thumbnail_until_the_edit_s_is_drawn() -> Result<()> {
    let mut frames = Frames::new();
    let (_directory, mut library, _cache) = catalog(&["a.dng"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    let cell = frames.cell(ids[0]).center();
    frames.frame(&mut library, cell);
    // The edit turns the photo a quarter and keeps its right half.
    let turned = Turn {
        quarters: 1,
        ..Turn::default()
    };
    let framing = Framing {
        turn: turned,
        crop: [0.5, 0., 1., 1.],
    };
    found(&mut library, framing, false);
    frames.settle(&mut library, cell);
    let at = library.ui.hover_lens.shown.as_ref().expect("a lens").at;
    let over = into(at, [1. / 3., 1. / 3.]);
    frames.settle(&mut library, over);
    let regions = &library.ui.hover_lens.regions;
    let upright = Source::Embedded(Turn::default());
    assert!(
        regions.reads(ids[0], &library.photo(ids[0]).unwrap().path, &upright),
        "{:?}",
        regions.source()
    );
    assert_eq!(regions.full, Some(PREVIEW));
    let c = centre(&library);
    assert!(
        (c[0] - 1. / 3.).abs() < 0.05 && (c[1] - 1. / 3.).abs() < 0.05,
        "{c:?}"
    );
    let shown = library.ui.hover_lens.shown.as_ref().expect("a lens");
    assert!(shown.camera);
    assert_eq!(shown.at, at);

    // The edit's thumbnail comes in: turned and cut to its crop, a third as
    // wide as it is tall.
    library
        .cache
        .insert_edited(ids[0], &image::RgbImage::new(100, 300));
    library.sync_textures(&frames.ctx);
    frames.frame(&mut library, cell);
    let regions = &library.ui.hover_lens.regions;
    assert_eq!(regions.source(), &Source::Embedded(turned));
    assert_eq!((regions.full, regions.lens.is_some()), (None, false));
    frames.settle(&mut library, cell);
    let at = library.ui.hover_lens.shown.as_ref().expect("a lens").at;
    assert!(at.height() > at.width() * 2., "{at:?}");
    let over = into(at, [1. / 3., 1. / 3.]);
    frames.settle(&mut library, over);
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(
            ids[0],
            &library.photo(ids[0]).unwrap().path,
            &Source::Embedded(turned)
        ),
        "{:?}",
        regions.source()
    );
    assert_eq!(regions.full, Some([PREVIEW[1], PREVIEW[0]]));
    // A third of the way into the crop is two thirds of the way across the
    // turned preview.
    let c = centre(&library);
    assert!(
        (c[0] - 2. / 3.).abs() < 0.05 && (c[1] - 1. / 3.).abs() < 0.05,
        "{c:?}"
    );
    assert!(library.ui.hover_lens.shown.as_ref().unwrap().camera);
    Ok(())
}

/// Over the photo as its file holds it, a stored 1:1 preview of the edit,
/// cropped and turned, isn't read: a RAW's lens reads the camera's preview
/// upright, marked, and a JPEG with an edit gets no lens. Once the edit's
/// thumbnail is drawn, both read the stored 1:1 preview.
#[test]
fn a_stored_one_to_one_preview_waits_for_the_edit_s_thumbnail() -> Result<()> {
    let mut frames = Frames::new();
    let (_directory, mut library, cache) = catalog(&["a.dng", "b.jpg"], &frames.ctx)?;
    let ids = ids(&library);
    let b = library.photo(ids[1]).unwrap().path.clone();
    library.session.save_edit(
        ids[1],
        &b,
        &crate::storage::Identity::read(&b)?,
        &crate::model::recipe::Recipe {
            exposure: 1.,
            ..Default::default()
        },
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    for id in &ids {
        let path = library.photo(*id).unwrap().path.clone();
        PreviewCache::open(&cache)?.store_sized(
            &path,
            "edit",
            PreviewKind::OneToOne,
            &Stamp::read(&path)?,
            0,
            &image::RgbImage::new(1440, 960),
        )?;
    }
    frames.previews(&mut library);
    let framing = Framing {
        turn: Turn {
            quarters: 1,
            ..Turn::default()
        },
        crop: [0.5, 0., 1., 1.],
    };
    let stored = Source::Stored("edit".into());
    let over_a = frames.cell(ids[0]).center();
    frames.frame(&mut library, over_a);
    found(&mut library, framing, true);
    frames.settle(&mut library, over_a);
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(
            ids[0],
            &library.photo(ids[0]).unwrap().path,
            &Source::Embedded(Turn::default())
        ),
        "{:?}",
        regions.source()
    );
    assert!(library.ui.hover_lens.shown.as_ref().expect("a lens").camera);

    let over_b = frames.cell(ids[1]).center();
    frames.frame(&mut library, over_b);
    found(&mut library, Framing::default(), true);
    frames.settle(&mut library, over_b);
    assert!(library.ui.hover_lens.shown.is_none());
    assert!(library.ui.hover_lens.regions.photo != Some(ids[1]));

    for id in &ids {
        library
            .cache
            .insert_edited(*id, &image::RgbImage::new(300, 200));
    }
    library.sync_textures(&frames.ctx);
    frames.settle(&mut library, over_b);
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(ids[1], &library.photo(ids[1]).unwrap().path, &stored),
        "{:?}",
        regions.source()
    );
    assert!(!library.ui.hover_lens.shown.as_ref().expect("a lens").camera);
    frames.frame(&mut library, over_a);
    if library.hover_lens_wants().is_some() {
        found(&mut library, framing, true);
    }
    frames.settle(&mut library, over_a);
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(ids[0], &library.photo(ids[0]).unwrap().path, &stored),
        "{:?}",
        regions.source()
    );
    assert!(!library.ui.hover_lens.shown.as_ref().expect("a lens").camera);
    Ok(())
}

/// A JPEG without an edit is magnified from its file, with no camera mark
/// and nothing to look up; one with an edit and no 1:1 preview stored has
/// no camera preview to stand in, and gets no lens.
#[test]
fn a_photo_that_is_not_a_raw_gets_no_camera_preview() -> Result<()> {
    let mut frames = Frames::new();
    let (_directory, mut library, _cache) = catalog(&["a.jpg", "b.jpg"], &frames.ctx)?;
    let ids = ids(&library);
    let b = library.photo(ids[1]).unwrap().path.clone();
    library.session.save_edit(
        ids[1],
        &b,
        &crate::storage::Identity::read(&b)?,
        &crate::model::recipe::Recipe {
            exposure: 1.,
            ..Default::default()
        },
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    frames.previews(&mut library);
    let over_a = frames.cell(ids[0]).center();
    frames.settle(&mut library, over_a);
    assert_eq!(library.hover_lens_wants(), None);
    let regions = &library.ui.hover_lens.regions;
    assert!(
        regions.reads(ids[0], &library.photo(ids[0]).unwrap().path, &Source::File),
        "{:?}",
        regions.source()
    );
    assert_eq!(regions.full, Some([3000, 2000]));
    assert!(regions.lens.is_some());
    let shown = library.ui.hover_lens.shown.as_ref().expect("a lens");
    assert!(!shown.camera);

    let over_b = frames.cell(ids[1]).center();
    frames.frame(&mut library, over_b);
    found(&mut library, Framing::default(), false);
    frames.settle(&mut library, over_b);
    assert!(library.ui.hover_lens.shown.is_none());
    assert!(library.ui.hover_lens.regions.photo != Some(ids[1]));
    Ok(())
}

/// Survey's lens follows the pointer over a RAW and shows its camera
/// preview, as the grid's does; the wheel over it sets its level there,
/// while over the grid the wheel scrolls the grid.
#[test]
fn survey_magnifies_a_raw_s_camera_preview_and_its_wheel_sets_the_level() -> Result<()> {
    let mut frames = Frames::new();
    let (_directory, mut library, _cache) = catalog(&["a.dng", "b.dng"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    // The grid first: the wheel over the lens leaves its level.
    let over_a = frames.cell(ids[0]).center();
    frames.frame(&mut library, over_a);
    found(&mut library, Framing::default(), false);
    frames.settle(&mut library, over_a);
    let scale = library.ui.hover_lens.shown.as_ref().expect("a lens").scale;
    let level = frames.magnifier.level(scale);
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0., 1.),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    };
    frames.draw(&mut library, over_a, vec![wheel.clone()]);
    assert_eq!(frames.magnifier.level(scale), level);

    library.select_all();
    library.open_survey();
    frames.frame(&mut library, egui::Pos2::ZERO);
    let tile = frames
        .ctx
        .read_response(egui::Id::new(("library-survey", ids[1])))
        .expect("a tile")
        .rect;
    frames.frame(&mut library, tile.center());
    if library.hover_lens_wants().is_some() {
        found(&mut library, Framing::default(), false);
    }
    frames.settle(&mut library, tile.center());
    let regions = &library.ui.hover_lens.regions;
    assert!(regions.reads(
        ids[1],
        &library.photo(ids[1]).unwrap().path,
        &Source::Embedded(Turn::default())
    ));
    assert_eq!(regions.full, Some(PREVIEW));
    let shown = library.ui.hover_lens.shown.as_ref().expect("a lens");
    assert!(shown.camera);
    let scale = shown.scale;
    let level = frames.magnifier.level(scale);
    frames.draw(&mut library, tile.center(), vec![wheel]);
    assert!(frames.magnifier.level(scale) > level);
    Ok(())
}

/// The filmstrip's lens, under the grid, shows a RAW's camera preview, and
/// the one photo held moves from the grid's photo to the strip's.
#[test]
fn the_filmstrip_magnifies_a_raw_s_camera_preview() -> Result<()> {
    let mut frames = Frames::new();
    let (_directory, mut library, _cache) = catalog(&["a.dng", "b.dng"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    // Along the strip, at the bottom of the window, until the pointer is
    // over the second photo.
    let y = 800. - super::filmstrip::HEIGHT / 2. + 4.;
    let mut x = 0.;
    let over = loop {
        assert!(x < 1200., "no strip cell for the second photo");
        let at = egui::pos2(x, y);
        frames.frame(&mut library, at);
        if library.ui.hover_lens.hovered() == Some(ids[1]) {
            break at;
        }
        x += 10.;
    };
    if library.hover_lens_wants().is_some() {
        found(&mut library, Framing::default(), false);
    }
    frames.settle(&mut library, over);
    let regions = &library.ui.hover_lens.regions;
    assert!(regions.reads(
        ids[1],
        &library.photo(ids[1]).unwrap().path,
        &Source::Embedded(Turn::default())
    ));
    assert_eq!(regions.full, Some(PREVIEW));
    assert!(library.ui.hover_lens.shown.as_ref().expect("a lens").camera);
    Ok(())
}

/// Beside the Loupe, the filmstrip feeds its parked loupe rather than
/// opening a lens of its own: over another photo in the strip, no lens
/// follows the pointer there, and the parked loupe reads that photo's pixels
/// at the point the pointer is on. Following the pointer, the strip's own
/// lens shows as ever. Beside Compare, whose parked loupe shows one of the
/// two photos compared, the strip shows no lens while it is parked.
#[test]
fn the_filmstrip_feeds_the_loupe_parked_beside_it() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let mut frames = Frames::new();
    frames.magnifier.set_mode(Mode::Parked);
    let (_directory, mut library, _cache) = catalog(&["a.jpg", "b.jpg"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    library.open_loupe();
    assert_eq!(library.selection.active, Some(ids[0]));
    // Along the strip until the pointer is over the second photo.
    let y = 800. - super::filmstrip::HEIGHT / 2. + 4.;
    let mut x = 0.;
    let over = loop {
        assert!(x < 1200., "no strip cell for the second photo");
        let at = egui::pos2(x, y);
        frames.frame(&mut library, at);
        if library.ui.hover_lens.hovered() == Some(ids[1]) {
            break at;
        }
        x += 4.;
    };
    frames.settle(&mut library, over);
    assert!(
        library.ui.hover_lens.shown.is_none(),
        "no lens in the strip"
    );
    let regions = &library.ui.hover_lens.regions;
    assert!(regions.reads(ids[1], &library.photo(ids[1]).unwrap().path, &Source::File));
    assert!(regions.lens.is_some(), "the parked loupe's region");
    // Further along the photo, the loupe shows further along it.
    let before = centre(&library);
    let along = over + egui::vec2(12., 0.);
    frames.settle(&mut library, along);
    assert_eq!(library.ui.hover_lens.hovered(), Some(ids[1]));
    assert!(centre(&library)[0] > before[0], "{before:?}");

    // Following the pointer, the strip's own lens.
    frames.magnifier.set_mode(Mode::Follow);
    frames.settle(&mut library, along);
    assert_eq!(
        library.ui.hover_lens.shown.as_ref().map(|s| s.id),
        Some(ids[1])
    );

    // Beside Compare, parked, none.
    frames.magnifier.set_mode(Mode::Parked);
    library.select_all();
    library.open_compare();
    assert!(library.compare_open());
    frames.settle(&mut library, along);
    assert_eq!(library.ui.hover_lens.hovered(), Some(ids[1]));
    assert!(
        library.ui.hover_lens.shown.is_none(),
        "no lens in the strip"
    );
    Ok(())
}

/// While the magnifier is on and follows the pointer, its cue rides beside
/// the pointer in Survey, but not in the grid, where most of the view isn't
/// a photo; with the loupe parked, Survey shows the loupe instead. Turned
/// off, the photo the lens read is let go, wherever the pointer is.
#[test]
fn the_cue_shows_in_survey_and_not_in_the_grid() -> Result<()> {
    let (_d, mut e, ids) = crate::app::testing::editor_with_catalog(&["a.ARW", "b.ARW"])?;
    let ctx = e.context.clone();
    let cue_shapes = |e: &mut crate::app::Editor, time: f64| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events: vec![egui::Event::PointerMoved(egui::pos2(50., 50.))],
                ..Default::default()
            },
            |ui| e.magnifier_cue(ui.ctx()),
        );
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter(|s| matches!(s.shape, egui::epaint::Shape::Circle(_)))
            .count()
    };
    e.toggle_magnifier();
    assert_eq!(cue_shapes(&mut e, 0.), 0, "the grid");
    {
        let mut library = e.library_host().unwrap();
        library.select_all();
        library.open_survey();
        assert_eq!(library.selected_ids(), ids);
    }
    // The first frame it can show in waits, as the views show whether the
    // lens is out under the pointer.
    cue_shapes(&mut e, 0.1);
    assert!(cue_shapes(&mut e, 0.2) > 0, "Survey");
    e.view
        .magnifier
        .set_mode(crate::app::view::magnifier::Mode::Parked);
    assert_eq!(cue_shapes(&mut e, 0.3), 0, "Survey, parked");

    // A photo the lens read is let go once the magnifier is off.
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let regions_held = {
        let library = e.library_host().unwrap();
        let regions = &mut library.ui.hover_lens.regions;
        regions.request_lens(ids[0], &path, &Source::File, [0.5, 0.5], [1, 1]);
        regions.holds()
    };
    assert!(regions_held);
    e.toggle_magnifier();
    assert!(!e.library_host().unwrap().ui.hover_lens.regions.holds());
    Ok(())
}

/// The wheel turned one notch, `by` lines down (negative) or up.
fn notch(by: f32) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0., by),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    }
}

/// Drags the parked loupe by its glass's middle to `to`, in steps, and lets
/// it go there.
fn drag_loupe(frames: &mut Frames, library: &mut Library, to: egui::Pos2) {
    let from = library
        .ui
        .hover_lens
        .loupe()
        .expect("a parked loupe")
        .center();
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frames.draw(library, from, vec![press(from, true)]);
    for k in 1..=10 {
        frames.frame(library, from.lerp(to, k as f32 / 10.));
    }
    frames.draw(library, to, vec![press(to, false)]);
}

/// With Stay in Place, Track Pointer, the grid parks the one loupe in its
/// view rather than opening a lens beside the pointer: it shows the photo
/// the pointer is on, at the point it is on, and keeps showing it while the
/// pointer is between photos. A photo made active, as a key or a click
/// does, shows in it in its place.
#[test]
fn the_grid_parks_the_loupe_tracking_the_pointer() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let mut frames = Frames::new();
    frames.magnifier.set_mode(Mode::Track);
    let (_directory, mut library, _cache) = catalog(&["a.jpg", "b.jpg", "c.jpg"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    let over_b = frames.cell(ids[1]).center();
    frames.settle(&mut library, over_b);
    assert!(
        library.ui.hover_lens.shown.is_none(),
        "no lens beside the pointer"
    );
    let loupe = library.ui.hover_lens.loupe().expect("the parked loupe");
    assert!(!loupe.contains(over_b), "parked away from the pointer");
    assert!(library.ui.hover_lens.regions.reads(
        ids[1],
        &library.photo(ids[1]).unwrap().path,
        &Source::File
    ));
    let middle = centre(&library);
    // Further along the photo, further along it.
    frames.settle(&mut library, over_b + egui::vec2(20., 0.));
    assert!(centre(&library)[0] > middle[0], "{middle:?}");

    // Below the row, on no photo, it keeps showing the last one.
    let cell = frames.cell(ids[1]);
    let between = cell.center() + egui::vec2(0., cell.height());
    assert!(!loupe.contains(between));
    frames.settle(&mut library, between);
    assert_eq!(library.ui.hover_lens.hovered(), None);
    assert!(library.ui.hover_lens.regions.reads(
        ids[1],
        &library.photo(ids[1]).unwrap().path,
        &Source::File
    ));
    assert!(library.ui.hover_lens.regions.lens.is_some());

    // The arrow keys make another photo active: it shows.
    library.make_active(ids[2]);
    frames.settle(&mut library, between);
    assert!(library.ui.hover_lens.regions.reads(
        ids[2],
        &library.photo(ids[2]).unwrap().path,
        &Source::File
    ));
    Ok(())
}

/// With Stay in Place alone, the grid's parked loupe magnifies the photo
/// under its own glass, as Aperture's did: over none, its glass is empty,
/// and dragged over a photo, it shows that one, wherever the pointer then
/// goes.
#[test]
fn the_grid_s_parked_loupe_shows_the_photo_under_it() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let mut frames = Frames::new();
    frames.magnifier.set_mode(Mode::Parked);
    let (_directory, mut library, _cache) = catalog(&["a.jpg", "b.jpg", "c.jpg"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    let over_b = frames.cell(ids[1]).center();
    frames.settle(&mut library, over_b);
    let loupe = library.ui.hover_lens.loupe().expect("the parked loupe");
    assert!(
        ids.iter()
            .all(|id| !frames.cell(*id).contains(loupe.center())),
        "parked below the photos"
    );
    assert!(!library.ui.hover_lens.regions.holds(), "nothing under it");

    let over_a = frames.cell(ids[0]).center();
    drag_loupe(&mut frames, &mut library, over_a);
    frames.settle(&mut library, over_b);
    let loupe = library.ui.hover_lens.loupe().expect("the parked loupe");
    assert!(loupe.center().distance(over_a) < 1., "{loupe:?}");
    assert!(library.ui.hover_lens.regions.reads(
        ids[0],
        &library.photo(ids[0]).unwrap().path,
        &Source::File
    ));
    assert!(library.ui.hover_lens.regions.lens.is_some());
    Ok(())
}

/// A photo whose size can't be read, as a damaged file's, leaves the parked
/// loupe empty rather than waiting for ever with its spinner turning.
#[test]
fn the_grid_s_parked_loupe_does_not_wait_on_a_damaged_photo() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let mut frames = Frames::new();
    frames.magnifier.set_mode(Mode::Parked);
    let (_directory, mut library, _cache) = catalog(&["a.jpg", "b.jpg"], &frames.ctx)?;
    let ids = ids(&library);
    let a = library.photo(ids[0]).unwrap().path.clone();
    std::fs::write(&a, b"not a jpeg")?;
    frames.previews(&mut library);
    let over_a = frames.cell(ids[0]).center();
    frames.settle(&mut library, over_a);
    drag_loupe(&mut frames, &mut library, over_a);
    frames.settle(&mut library, over_a);
    assert!(library.ui.hover_lens.regions.lens_unreadable(
        ids[0],
        &library.photo(ids[0]).unwrap().path,
        &Source::File
    ));
    frames.frame(&mut library, over_a);
    assert!(!library.ui.hover_lens.loupe_waits());
    // Mended, it shows once looked at again.
    image::RgbImage::new(300, 200).save(&a)?;
    library.ui.hover_lens.forget_one_to_one();
    frames.settle(&mut library, over_a);
    assert!(library.ui.hover_lens.regions.lens.is_some());
    Ok(())
}

/// A photo id given to another file, as after the photo that had it was
/// removed, doesn't take on the failure of the file that had it: the parked
/// loupe reads the new file.
#[test]
fn the_grid_s_parked_loupe_reads_a_file_given_a_failed_photo_s_id() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let mut frames = Frames::new();
    frames.magnifier.set_mode(Mode::Parked);
    let (directory, mut library, _cache) = catalog(&["a.jpg", "b.jpg"], &frames.ctx)?;
    let ids = ids(&library);
    // The reader last failed on another file under a's id.
    let gone = directory.path().join("gone.jpg");
    std::fs::write(&gone, b"not a jpeg")?;
    let regions = &mut library.ui.hover_lens.regions;
    regions.request_lens(ids[0], &gone, &Source::File, [0.5, 0.5], [1, 1]);
    regions.wait();
    assert!(regions.lens_unreadable(ids[0], &gone, &Source::File));
    frames.previews(&mut library);
    let over_a = frames.cell(ids[0]).center();
    frames.settle(&mut library, over_a);
    drag_loupe(&mut frames, &mut library, over_a);
    frames.settle(&mut library, over_a);
    let a = library.photo(ids[0]).unwrap().path.clone();
    let regions = &library.ui.hover_lens.regions;
    assert!(regions.reads(ids[0], &a, &Source::File));
    assert_eq!(regions.full, Some([3000, 2000]));
    assert!(regions.lens.is_some());
    assert!(!library.ui.hover_lens.loupe_waits());
    Ok(())
}

/// The wheel over the grid's parked loupe steps its level, and doesn't
/// scroll the grid under it; elsewhere it scrolls the grid, as ever.
#[test]
fn the_wheel_over_the_grid_s_parked_loupe_sets_its_level() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let mut frames = Frames::new();
    frames.magnifier.set_mode(Mode::Track);
    frames.magnifier.set_raise(false);
    frames.magnifier.set_level(4.);
    let names = [
        "a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg", "f.jpg", "g.jpg",
    ];
    let (_directory, mut library, _cache) = catalog(&names, &frames.ctx)?;
    let ids = ids(&library);
    library.ui.thumb_size = 360.;
    frames.previews(&mut library);
    let over_a = frames.cell(ids[0]).center();
    frames.settle(&mut library, over_a);
    let on_loupe = library
        .ui
        .hover_lens
        .loupe()
        .expect("the parked loupe")
        .center();
    frames.frame(&mut library, on_loupe);
    frames.draw(&mut library, on_loupe, vec![notch(-1.)]);
    for _ in 0..10 {
        frames.frame(&mut library, on_loupe);
    }
    assert_eq!(frames.magnifier.level(1.), 2.);
    assert_eq!(library.ui.grid_offset, 0., "the grid stays put");

    frames.frame(&mut library, over_a);
    frames.draw(&mut library, over_a, vec![notch(-1.)]);
    for _ in 0..10 {
        frames.frame(&mut library, over_a);
    }
    assert!(library.ui.grid_offset > 0., "the grid scrolls");
    assert_eq!(frames.magnifier.level(1.), 2.);
    Ok(())
}

/// Survey parks the loupe too: with Track Pointer, the photo the pointer is
/// on shows in it, and no lens opens beside the pointer.
#[test]
fn survey_parks_the_loupe_tracking_the_pointer() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let mut frames = Frames::new();
    frames.magnifier.set_mode(Mode::Track);
    let (_directory, mut library, _cache) = catalog(&["a.jpg", "b.jpg"], &frames.ctx)?;
    let ids = ids(&library);
    frames.previews(&mut library);
    library.select_all();
    library.open_survey();
    frames.frame(&mut library, egui::Pos2::ZERO);
    let tile = frames
        .ctx
        .read_response(egui::Id::new(("library-survey", ids[1])))
        .expect("a tile")
        .rect;
    frames.settle(&mut library, tile.center());
    assert!(library.ui.hover_lens.shown.is_none());
    assert!(library.ui.hover_lens.loupe().is_some(), "the parked loupe");
    assert!(library.ui.hover_lens.regions.reads(
        ids[1],
        &library.photo(ids[1]).unwrap().path,
        &Source::File
    ));
    assert!(library.ui.hover_lens.regions.lens.is_some());
    Ok(())
}

/// Rings `size` pixels across: sharp edges, so a lens shows its pixels.
fn rings([w, h]: [u32; 2]) -> image::RgbImage {
    image::RgbImage::from_fn(w, h, |x, y| {
        let (dx, dy) = (x as f32 - w as f32 / 2., y as f32 - h as f32 / 2.);
        let ring = ((dx * dx + dy * dy).sqrt() / (w as f32 / 250.)) as u32;
        let v = if ring.is_multiple_of(2) { 225 } else { 35 };
        image::Rgb([v, v.saturating_sub(10), v.saturating_sub(25)])
    })
}

/// A catalog for the shots: `names` as in [`catalog`], but each RAW's camera
/// preview and each JPEG of rings.
fn shot_catalog(names: &[&str]) -> Result<(tempfile::TempDir, PathBuf, PathBuf)> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in names {
        if name.ends_with(".dng") {
            let made = tempfile::tempdir()?;
            let raw = crate::environment::preview_reads::fixture::with_previews(
                made.path(),
                &[rings([1440, 960])],
                None,
            );
            std::fs::copy(raw, folder.join(name))?;
        } else {
            rings([3000, 2000]).save(folder.join(name))?;
        }
    }
    let catalog = directory.path().join("shots.rawmakase");
    Catalog::create(&catalog)?.add_folder(&folder)?;
    let cache = directory.path().join("previews.sqlite3");
    Ok((directory, catalog, cache))
}

/// Draws the Library of [`shot_catalog`]'s `names` as a shot `name`: the
/// filmstrip, the view and its toolbar, as the app draws them, after
/// `setup`, with the pointer resting at `pointer`; frames are drawn until
/// the lens's pixels are in.
fn library_shot(
    name: &str,
    names: &[&str],
    pointer: Option<egui::Pos2>,
    setup: impl FnOnce(&mut crate::app::Editor) + 'static,
) -> Result<()> {
    let (_directory, catalog, cache) = shot_catalog(names)?;
    let size = egui::vec2(1200., 760.);
    crate::app::ui::shots::shot_after(
        name,
        size,
        move |e, ctx| {
            let mut library = Library::load(&catalog, ctx.clone()).unwrap();
            library.wait_for_availability();
            for photo in library.session.photos().to_vec() {
                library.cache.insert_thumb(photo.path, &rings([360, 240]));
            }
            library.ui.hover_lens.regions =
                Regions::with_previews(crate::app::shell::host::noop_wake(), Previews::new(&cache));
            e.set_library(library);
            e.core.module = super::Module::Library;
            setup(e);
        },
        move |e, ctx| {
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            // The lookup the editor makes each frame.
            e.hover_one_to_one();
            egui::Area::new(egui::Id::new("shot-library"))
                .fixed_pos(egui::Pos2::ZERO)
                .show(ctx, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(window), |ui| {
                        e.library_host().unwrap().library_filmstrip(ui);
                        e.library_view(ui, true);
                        e.library_host().unwrap().ui.hover_lens.regions.wait();
                    });
                });
            e.magnifier_cue(ctx);
        },
        |harness| {
            if let Some(at) = pointer {
                harness.hover_at(at);
            }
            for _ in 0..30 {
                harness.run_steps(1);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        },
    );
    Ok(())
}

/// The grid with the magnifier on: over a RAW with no 1:1 preview, the
/// camera's preview, marked; over a JPEG without an edit, its file; and the
/// grid's toolbar, with the magnifier's controls, while it is off.
#[test]
fn shots_of_the_grid_magnifier() -> Result<()> {
    let names = ["a.dng", "b.jpg", "c.dng", "d.jpg"];
    library_shot(
        "grid-magnifier-camera",
        &names,
        Some(egui::pos2(160., 160.)),
        |e| e.toggle_magnifier(),
    )?;
    library_shot(
        "grid-magnifier-file",
        &names,
        Some(egui::pos2(300., 160.)),
        |e| e.toggle_magnifier(),
    )?;
    library_shot(
        "grid-magnifier-off",
        &names,
        Some(egui::pos2(160., 160.)),
        |_| {},
    )
}

/// The lens over a RAW in the filmstrip, under the grid.
#[test]
fn shots_of_the_filmstrip_magnifier() -> Result<()> {
    library_shot(
        "filmstrip-magnifier",
        &["a.dng", "b.jpg", "c.dng", "d.jpg"],
        Some(egui::pos2(260., 700.)),
        |e| e.toggle_magnifier(),
    )
}

/// Survey of three photos with the magnifier on, over a JPEG, and its
/// toolbar with the magnifier's controls. (The fixture RAW's camera preview
/// is rings while its raw data is a chart, so over it the lens and the tile
/// disagree, as no camera's would.)
#[test]
fn shots_of_the_survey_magnifier() -> Result<()> {
    library_shot(
        "survey-magnifier",
        &["a.dng", "b.jpg", "c.dng"],
        Some(egui::pos2(900., 140.)),
        |e| {
            let mut library = e.library_host().unwrap();
            library.select_all();
            library.open_survey();
            e.toggle_magnifier();
        },
    )
}

/// The loupe parked in the grid: with Track Pointer, showing the photo the
/// pointer is on; with Stay in Place alone, parked over no photo, its glass
/// empty; and in Survey, with Track Pointer.
#[test]
fn shots_of_the_parked_grid_magnifier() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let names = ["a.dng", "b.jpg", "c.dng", "d.jpg"];
    library_shot(
        "grid-magnifier-parked-track",
        &names,
        Some(egui::pos2(300., 160.)),
        |e| {
            e.toggle_magnifier();
            e.view.magnifier.set_mode(Mode::Track);
        },
    )?;
    library_shot(
        "grid-magnifier-parked-empty",
        &names,
        Some(egui::pos2(300., 160.)),
        |e| {
            e.toggle_magnifier();
            e.view.magnifier.set_mode(Mode::Parked);
        },
    )?;
    library_shot(
        "survey-magnifier-parked-track",
        &["a.dng", "b.jpg", "c.dng"],
        Some(egui::pos2(900., 140.)),
        |e| {
            let mut library = e.library_host().unwrap();
            library.select_all();
            library.open_survey();
            e.toggle_magnifier();
            e.view.magnifier.set_mode(Mode::Track);
        },
    )
}
