//! Editor tests of `events`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use crate::camera_data::{CameraImage, Metadata};
use crate::{catalog::PhotoId, develop};
use std::sync::Arc;

#[test]
fn stale_preview_results_are_discarded() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let (old, _) = e.preview.task.start();
    e.preview.task.start();
    e.core
        .tx
        .send(Event::Rendered {
            id: old,
            pane: worker::Pane::After,
            preview: worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 1,
                    height: 1,
                    pixels: vec![[1.; 3]],
                },
                display_rgb: vec![255; 3],
                navigator: None,
            },
            histogram: Box::new(crate::rendered::Histogram::EMPTY),
            thumbnail: None,
            samples: None,
            scope: None,
            stage: worker::RenderStage::Fit,
            status: "stale".into(),
            filter_notices: Vec::new(),
        })
        .unwrap();
    e.events(&ctx);
    assert!(e.preview.texture.is_none());
}

/// A slider moving starts a render on every change. On a slow GPU each render
/// takes longer than the next change, so cancelling the running one showed
/// nothing until the drag stopped; it now finishes and shows on the way.
#[test]
fn a_render_overtaken_by_an_edit_still_shows_with_its_own_settings() {
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    // Only the results sent here arrive: the renderer takes a job and holds it.
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(40., 40.);
    e.schedule();
    let first = e.preview.task.id();
    let first_recipe = e.effective_recipe();
    assert_eq!(
        taken.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(first)
    );
    // Many changes while the first still renders, as on a slow GPU:
    // those replaced before the renderer took them are forgotten, not the first.
    for i in 0..30 {
        e.change_edit(None, |r| r.exposure = 0.5 + i as f32 / 100.);
    }
    e.change_edit(None, |r| r.exposure = 1.);
    let second = e.preview.task.id();
    assert!(second > first);
    assert_eq!(e.preview.overtaken.len(), 1);
    let rendered = |id, status: &str| Event::Rendered {
        id,
        pane: worker::Pane::After,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: 1,
                height: 1,
                pixels: vec![[0.5; 3]],
            },
            display_rgb: vec![128; 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: None,
        samples: None,
        scope: None,
        stage: worker::RenderStage::Fit,
        status: status.into(),
        filter_notices: Vec::new(),
    };
    e.core.tx.send(rendered(first, "first")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "first");
    // Pickers sample it as what it is: the edit before the change.
    assert_eq!(e.preview.samples_recipe.as_ref(), Some(&first_recipe));
    assert!(e.preview.task.is_running());
    e.core.tx.send(rendered(second, "second")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "second");
    assert_eq!(
        e.preview.samples_recipe.as_ref().map(|r| r.exposure),
        Some(1.)
    );
    assert!(!e.preview.task.is_running());
    // An earlier frame arriving late never replaces a later one.
    e.core.tx.send(rendered(first, "late")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "second");
    // A render for anything but an edit, a new view say, cancels what runs.
    e.schedule();
    e.core.tx.send(rendered(second, "cancelled")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "second");
    // So does an edit of another document of the same decoded photo.
    let running = e.preview.task.id();
    e.core.document.catalog_photo = Some(PhotoId(7));
    e.change_edit(None, |r| r.exposure = 2.);
    e.core
        .tx
        .send(rendered(running, "another document"))
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "second");
}

/// A frame an edit overtook shows on the way, but never becomes the photo's Library
/// thumbnail: that is cached under the current edit, which it was not rendered with.
#[test]
fn only_the_latest_render_becomes_the_library_thumbnail() -> anyhow::Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.RAF"), b"fixture")?;
    let path = d.path().join("test.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    drop(catalog);
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    let library = library::Library::load(&path, ctx.clone())?;
    let photo = library.session.photos()[0].id;
    e.set_library(library);
    e.core.document.catalog_photo = Some(photo);
    e.core.document.opened_at(photos.join("a.RAF"));
    e.view.viewport = Vec2::new(40., 40.);
    e.schedule();
    let first = e.preview.task.id();
    assert_eq!(
        taken.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(first)
    );
    e.change_edit(None, |r| r.exposure = 1.);
    let second = e.preview.task.id();
    let rendered = |id, status: &str| Event::Rendered {
        id,
        pane: worker::Pane::After,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: 1,
                height: 1,
                pixels: vec![[0.5; 3]],
            },
            display_rgb: vec![128; 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: Some(image::RgbImage::new(4, 4)),
        samples: None,
        scope: None,
        stage: worker::RenderStage::Fit,
        status: status.into(),
        filter_notices: Vec::new(),
    };
    let cached = |e: &Editor| e.core.library.as_ref().unwrap().has_edited_thumbnail(photo);
    e.core.tx.send(rendered(first, "first")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "first");
    assert!(!cached(&e));
    e.core.tx.send(rendered(second, "second")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "second");
    assert!(cached(&e));
    Ok(())
}

/// A Develop render with AI Denoise becomes the Library's preview only once the
/// result is complete, and under its own tag: a plain request of the same edit
/// (no result cached for the Library) never gets it, nor a partial result.
#[test]
fn develop_renders_with_ai_denoise_are_kept_apart_from_plain_previews() -> anyhow::Result<()> {
    use crate::ai_denoise::{State, Update};
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.RAF"), b"fixture")?;
    let path = d.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let (mut e, image) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    let mut library = library::Library::load(&path, ctx.clone())?;
    let sent = library.detach_edited_previews();
    let photo = library.session.photos()[0].id;
    e.set_library(library);
    e.core.document.catalog_photo = Some(photo);
    e.core.document.opened_at(photos.join("a.RAF"));
    e.core.document.image_file = e.core.document.file.clone();
    e.view.viewport = Vec2::new(40., 40.);
    e.change_edit(None, |r| r.switch_ai_denoise(true));
    let source = develop::AiSource::recover((*image).clone(), rawmakase_cancel::Cancel::NEVER)?;
    let render = |e: &mut Editor| {
        e.schedule();
        let id = e.preview.task.id();
        e.core
            .tx
            .send(Event::Rendered {
                id,
                pane: worker::Pane::After,
                preview: worker::PreviewSurface::CpuRgb8 {
                    image: crate::rendered::Rendered {
                        width: 1,
                        height: 1,
                        pixels: vec![[0.5; 3]],
                    },
                    display_rgb: vec![128; 3],
                    navigator: None,
                },
                histogram: Box::new(crate::rendered::Histogram::EMPTY),
                thumbnail: Some(image::RgbImage::new(4, 4)),
                samples: None,
                scope: None,
                stage: worker::RenderStage::Fit,
                status: "rendered".into(),
                filter_notices: Vec::new(),
            })
            .unwrap();
        e.events(&ctx);
    };
    e.core.document.ai.begin_test_request(&image);
    e.ai_denoise_update(Update {
        plain: Arc::downgrade(&image),
        state: State::Partial(source.clone()),
    });
    render(&mut e);
    assert!(
        sent.stored_tags().is_empty(),
        "a partial result is not kept"
    );
    e.ai_denoise_update(Update {
        plain: Arc::downgrade(&image),
        state: State::Ready(source),
    });
    render(&mut e);
    let source = library::EditSource::saved(e.core.document.edit.recipe().clone());
    let stored = sent.stored_tags();
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_ne!(
        stored[0],
        source.preview_tag(library::PreviewAi::Plain),
        "kept as the plain preview"
    );
    assert_eq!(stored[0], source.preview_tag(library::PreviewAi::Finished));
    Ok(())
}

/// The edit, Before and the reference each take only their own renders, so
/// Before and the reference can show at once.
#[test]
fn before_and_after_renders_go_to_their_own_side() {
    use worker::Pane;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    // Each side counts its renders from the same start: ids alone do not tell them apart.
    let (after, _) = e.preview.task.start();
    let (before, _) = e.preview.before.task.start();
    let (reference, _) = e.preview.reference.task.start();
    assert_eq!(after, before);
    assert_eq!(after, reference);
    let rendered = |pane, value: u8| Event::Rendered {
        id: after,
        pane,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: 1,
                height: 1,
                pixels: vec![[0.5; 3]],
            },
            display_rgb: vec![value; 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: None,
        samples: None,
        scope: None,
        stage: worker::RenderStage::Fit,
        status: "rendered".into(),
        filter_notices: Vec::new(),
    };
    e.core.tx.send(rendered(Pane::Before, 10)).unwrap();
    e.events(&ctx);
    assert!(e.preview.texture.is_none());
    assert!(e.preview.before.texture.is_some());
    assert!(!e.preview.before.task.is_running());
    assert!(e.preview.task.is_running());
    assert!(e.preview.reference.texture.is_none());
    assert!(e.preview.reference.task.is_running());
    e.core.tx.send(rendered(Pane::Reference, 90)).unwrap();
    e.events(&ctx);
    assert!(e.preview.reference.texture.is_some());
    assert!(!e.preview.reference.task.is_running());
    assert_ne!(
        e.preview.reference.texture.as_ref().map(|p| p.id()),
        e.preview.before.texture.as_ref().map(|p| p.id()),
        "each its own texture"
    );
    assert!(e.preview.task.is_running());
    e.core.tx.send(rendered(Pane::After, 200)).unwrap();
    e.events(&ctx);
    assert!(e.preview.texture.is_some());
    assert!(!e.preview.task.is_running());
}

/// A failed render of Before finishes Before's task without rescheduling
/// Before or disturbing the edit's displayed texture (leased textures stay
/// alive across renderer panics).
#[test]
fn a_failed_before_render_leaves_the_edit_untouched_and_does_not_retry_before() {
    use worker::{Pane, TaskKind};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 2,
        height: 2,
        pixels: vec![[0.2; 3]; 4].into(),
        metadata: Metadata {
            width: 2,
            height: 2,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    e.view.viewport = Vec2::new(40., 40.);
    e.set_compare(crate::app::develop::before_after::Compare::SideBySide(
        crate::app::develop::before_after::Axis::LeftRight,
    ));
    e.schedule();
    let after = e.preview.task.id();
    e.preview.task.finish(after);
    crate::app::develop::state::Picture::upload(
        &mut e.preview.texture,
        &ctx,
        "edit",
        egui::ColorImage::filled([2, 2], egui::Color32::GRAY),
    );
    let before = e.preview.before.task.id();
    e.core
        .tx
        .send(Event::Failed {
            id: before,
            task: TaskKind::Render(Pane::Before),
            error: "Rendering failed".into(),
        })
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.task.id(), after);
    assert!(!e.preview.task.is_running());
    assert!(e.preview.texture.is_some());
    assert_eq!(e.preview.before.task.id(), before);
    assert!(!e.preview.before.task.is_running());
}

/// A failed magnifier render finishes only the magnifier task and leaves the
/// edit and side panes untouched.
#[test]
fn a_failed_magnifier_render_leaves_edit_and_sides_untouched() {
    use crate::app::develop::before_after::{Axis, Compare};
    use worker::{Pane, TaskKind};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 2,
        height: 2,
        pixels: vec![[0.2; 3]; 4].into(),
        metadata: Metadata {
            width: 2,
            height: 2,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    e.core.document.set_image(image.clone());
    e.view.viewport = Vec2::new(40., 40.);
    e.show_reference(PhotoId(9), image, Default::default());
    e.set_compare(Compare::SideBySide(Axis::LeftRight));
    e.schedule();
    for task in [
        &mut e.preview.task,
        &mut e.preview.before.task,
        &mut e.preview.reference.task,
    ] {
        task.finish(task.id());
    }
    let (after, before, reference) = (
        e.preview.task.id(),
        e.preview.before.task.id(),
        e.preview.reference.task.id(),
    );
    let (magnifier, _) = e.preview.magnifier.task.start();
    let (before_magnifier, _) = e.preview.before_magnifier.task.start();
    e.core
        .tx
        .send(Event::Failed {
            id: magnifier,
            task: TaskKind::Render(Pane::Magnifier),
            error: "Rendering failed".into(),
        })
        .unwrap();
    e.core
        .tx
        .send(Event::Failed {
            id: before_magnifier,
            task: TaskKind::Render(Pane::BeforeMagnifier),
            error: "Rendering failed".into(),
        })
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.task.id(), after);
    assert_eq!(e.preview.before.task.id(), before);
    assert_eq!(e.preview.reference.task.id(), reference);
    assert_eq!(e.preview.magnifier.task.id(), magnifier);
    assert!(!e.preview.magnifier.task.is_running());
    assert_eq!(e.preview.before_magnifier.task.id(), before_magnifier);
    assert!(!e.preview.before_magnifier.task.is_running());
}

/// A failed edit render finishes only the edit task without disturbing Before.
#[test]
fn a_failed_edit_render_leaves_before_untouched() {
    use worker::{Pane, TaskKind};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 2,
        height: 2,
        pixels: vec![[0.2; 3]; 4].into(),
        metadata: Metadata {
            width: 2,
            height: 2,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    e.view.viewport = Vec2::new(40., 40.);
    e.set_compare(crate::app::develop::before_after::Compare::Split(
        crate::app::develop::before_after::Axis::LeftRight,
    ));
    e.schedule();
    let before = e.preview.before.task.id();
    e.preview.before.task.finish(before);
    let after = e.preview.task.id();
    e.core
        .tx
        .send(Event::Failed {
            id: after,
            task: TaskKind::Render(Pane::After),
            error: "Rendering failed".into(),
        })
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.before.task.id(), before);
    assert!(!e.preview.before.task.is_running());
    assert_eq!(e.preview.task.id(), after);
    assert!(!e.preview.task.is_running());
}

#[test]
fn worker_failures_are_scoped_and_render_stages_do_not_depend_on_status_text() {
    use worker::{RenderStage, TaskKind};
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let (load_id, _) = editor.core.document.start_load();
    let (render_id, _) = editor.preview.task.start();
    editor
        .core
        .tx
        .send(Event::Failed {
            id: render_id,
            task: TaskKind::Render(worker::Pane::After),
            error: "render failed".into(),
        })
        .unwrap();
    editor.events(&ctx);
    assert!(editor.core.document.loading());
    assert!(!editor.preview.task.is_running());

    let (current, _) = editor.preview.task.start();
    editor
        .core
        .tx
        .send(Event::Failed {
            id: render_id,
            task: TaskKind::Render(worker::Pane::After),
            error: "stale failure".into(),
        })
        .unwrap();
    editor
        .core
        .tx
        .send(Event::Failed {
            id: load_id,
            task: TaskKind::Load,
            error: "load failed".into(),
        })
        .unwrap();
    editor.events(&ctx);
    assert!(!editor.core.document.loading());
    assert!(editor.preview.task.is_running());
    for (stage, status, running) in [
        (RenderStage::Draft, "localized preview text", true),
        (RenderStage::Fit, "Draft is just text here", false),
    ] {
        editor
            .core
            .tx
            .send(Event::Rendered {
                id: current,
                pane: worker::Pane::After,
                preview: worker::PreviewSurface::CpuRgb8 {
                    image: crate::rendered::Rendered {
                        width: 1,
                        height: 1,
                        pixels: vec![[0.5; 3]],
                    },
                    display_rgb: vec![128; 3],
                    navigator: None,
                },
                histogram: Box::new(crate::rendered::Histogram::EMPTY),
                thumbnail: None,
                samples: None,
                scope: None,
                stage,
                status: status.into(),
                filter_notices: Vec::new(),
            })
            .unwrap();
        editor.events(&ctx);
        assert_eq!(editor.preview.task.is_running(), running);
    }
}

#[test]
fn catalog_header_keeps_the_recipe_resolved_by_the_loader() -> anyhow::Result<()> {
    use worker::LoadedHeader;
    let dir = tempfile::tempdir()?;
    let raw = dir.path().join("photo.ARW");
    std::fs::write(&raw, b"identity fixture")?;
    let path = dir.path().join("photos.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(dir.path())?;
    let id = catalog.photos()?[0].id;
    drop(catalog);
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(library::Library::load(&path, ctx.clone())?);
    editor.core.document.catalog_photo = Some(id);
    let opened = crate::storage::Identity::read(&raw)?;
    std::fs::write(&raw, b"replaced before the header arrived")?;
    let (generation, _) = editor.core.document.start_load();
    let recipe = Recipe {
        exposure: 0.75,
        ..Default::default()
    };
    editor
        .core
        .tx
        .send(Event::Header(Box::new(LoadedHeader {
            from: Default::default(),
            id: generation,
            file: Some(opened.clone()),
            path: raw,
            metadata: Metadata::default(),
            recipe: recipe.clone(),
            export: Default::default(),
            status: "Original".into(),
        })))
        .unwrap();
    editor.events(&ctx);
    assert_eq!(*editor.core.document.edit.recipe(), recipe);
    // The file as the loader read it before opening it, which saves are checked
    // against, not as it is when the header arrives.
    assert_eq!(editor.core.document.file, Some(opened));
    Ok(())
}

/// The texts one frame of `editor` paints.
fn painted_texts(editor: &mut Editor, ctx: &egui::Context) -> Vec<String> {
    fn collect(shape: &egui::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, texts)),
            _ => {}
        }
    }
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| editor.draw(ui));
    output.textures_delta.clear();
    let mut texts = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut texts);
    }
    texts
}

/// A photo whose opening failed is not shown as still loading: no image is
/// coming, and the status line says why.
#[test]
fn a_photo_that_failed_to_open_is_not_shown_loading() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    editor.onboarding.visible = false;
    editor.core.module = Module::Develop;
    editor.core.document.reset(Some(PhotoId(1)));
    let (load_id, _) = editor.core.document.start_load();
    assert!(painted_texts(&mut editor, &ctx).contains(&"Loading photo…".to_string()));
    editor
        .core
        .tx
        .send(Event::Failed {
            id: load_id,
            task: worker::TaskKind::Load,
            error: "Could not read the WebP file: An expected chunk was missing".into(),
        })
        .unwrap();
    editor.events(&ctx);
    let texts = painted_texts(&mut editor, &ctx);
    assert!(!texts.contains(&"Loading photo…".to_string()), "{texts:?}");
    assert!(
        texts.contains(&"Couldn't open this photo".to_string()),
        "{texts:?}"
    );
    // Opening it again shows it loading again.
    editor.core.document.reset(Some(PhotoId(1)));
    editor.core.document.start_load();
    assert!(painted_texts(&mut editor, &ctx).contains(&"Loading photo…".to_string()));
}

/// With a current Standard preview already standing in, the "Loading photo…"
/// badge waits briefly so fast opens don't flash it, appears if loading takes
/// longer, and never delays a failure message.
#[test]
fn loading_badge_waits_briefly_when_standard_stand_in_is_shown() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    editor.onboarding.visible = false;
    editor.core.module = Module::Develop;
    editor.core.document.reset(Some(PhotoId(1)));
    let (load_id, _) = editor.core.document.start_load();
    editor.preview.stand_in = Some(
        ctx.load_texture(
            "test-stand-in",
            egui::ColorImage::filled([4, 4], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    let immediate = painted_texts(&mut editor, &ctx);
    assert!(
        !immediate.contains(&"Loading photo…".to_string()),
        "fast open over a current Standard preview should not flash the badge: {immediate:?}"
    );
    // Zoomed in before `zoom_geometry()` arrives, no stand-in is painted on
    // screen, so the badge must not be suppressed over a blank viewport.
    editor.view.zoom.on = true;
    let zoomed_blank = painted_texts(&mut editor, &ctx);
    assert!(
        zoomed_blank.contains(&"Loading photo…".to_string()),
        "blank zoomed viewport must still show the loading badge immediately: {zoomed_blank:?}"
    );
    editor.view.zoom.on = false;
    editor
        .core
        .document
        .set_load_started(std::time::Instant::now() - std::time::Duration::from_millis(600));
    let delayed = painted_texts(&mut editor, &ctx);
    assert!(
        delayed.contains(&"Loading photo…".to_string()),
        "slow open over a Standard preview should show the badge after the delay: {delayed:?}"
    );
    // Failure is always shown immediately even within the delay window.
    editor
        .core
        .document
        .set_load_started(std::time::Instant::now());
    editor
        .core
        .tx
        .send(Event::Failed {
            id: load_id,
            task: worker::TaskKind::Load,
            error: "unreadable".into(),
        })
        .unwrap();
    editor.events(&ctx);
    let failed = painted_texts(&mut editor, &ctx);
    assert!(
        failed.contains(&"Couldn't open this photo".to_string()),
        "failure must not be delayed: {failed:?}"
    );
}

/// Auto Standard Preview Size tracks the window's physical monitor long edge
/// (`monitor_size * pixels_per_point`).
#[test]
fn auto_standard_preview_size_follows_monitor_physical_long_edge() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    editor.onboarding.visible = false;
    assert_eq!(
        editor.core.preview_builds.standard_size,
        crate::session::StandardPreviewSize::Auto
    );
    let mut input = egui::RawInput::default();
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .native_pixels_per_point = Some(1.5);
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .monitor_size = Some(egui::vec2(1920., 1200.));
    let mut out = ctx.run_ui(input, |ui| editor.draw(ui));
    out.textures_delta.clear();
    assert_eq!(editor.core.preview_builds.resolved_standard_size(), 2880);
}

/// Panning at 100% or more renders the region panned to on every frame. On a GPU
/// slower than the frames, cancelling the running region showed no sharp pixels
/// until the drag stopped, and the photo jumped between blurry and sharp; the
/// running region now finishes and shows where it was rendered.
#[test]
fn a_region_overtaken_by_a_pan_still_shows_where_it_was_rendered() {
    use crate::app::develop::state::TextureMode;
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([32, 24], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    e.view.zoom.on = true;
    e.view.zoom.level = 4.;
    let frame = |e: &mut Editor| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(40., 40.),
                )),
                ..Default::default()
            },
            |ui| {
                e.viewport_ui(ui);
            },
        )
        .textures_delta
        .clear();
    };
    frame(&mut e);
    let first = e.preview.task.id();
    let first_region = e.region().expect("zoomed in to a region");
    assert_eq!(
        taken.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(first)
    );
    // Dragged on while the first region still renders, past its margin.
    for i in 1..=5 {
        e.view.zoom.pan[0] = 0.5 + i as f32 / 25.;
        frame(&mut e);
    }
    let last = e.preview.task.id();
    assert!(last > first);
    assert_ne!(e.region(), Some(first_region));
    let rendered = |id, status: &str| Event::Rendered {
        id,
        pane: worker::Pane::After,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: 1,
                height: 1,
                pixels: vec![[0.5; 3]],
            },
            display_rgb: vec![128; 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: None,
        samples: None,
        scope: None,
        stage: worker::RenderStage::Region,
        status: status.into(),
        filter_notices: Vec::new(),
    };
    e.core.tx.send(rendered(first, "first")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "first");
    assert_eq!(e.preview.mode, TextureMode::Region(first_region));
    assert!(e.preview.task.is_running());
    e.core.tx.send(rendered(last, "last")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "last");
    assert_eq!(e.preview.mode, TextureMode::Region(e.region().unwrap()));
    assert!(!e.preview.task.is_running());
    // A new zoom level still cancels the region running.
    e.view.zoom.pan[0] = 0.4;
    frame(&mut e);
    let panned = e.preview.task.id();
    assert!(panned > last && e.preview.task.is_running());
    e.view.zoom.level = 8.;
    frame(&mut e);
    e.core.tx.send(rendered(panned, "another level")).unwrap();
    e.events(&ctx);
    assert_eq!(e.preview.status, "last");
}

/// AI Denoise's model events reach AI Denoise's installer, and its removal is
/// named for what was removed. (Select Subject's and Sky's models are the AI
/// masks extension's, which installs them itself.)
#[test]
fn ai_denoise_model_events_reach_its_own_installer() {
    use crate::model_install::InstallError;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core
        .tx
        .send(Event::ModelInstalled(Err(InstallError::Failed(
            "timed out".into(),
        ))))
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.core.ai_denoise_model.failure(), Some("timed out"));
    e.core.tx.send(Event::ModelRemoved(Ok(()))).unwrap();
    e.events(&ctx);
    assert_eq!(e.core.messages.line(), "AI Denoise model removed");
}

/// An After render's result, of the whole photo.
fn after_render(id: u64, stage: worker::RenderStage) -> Event {
    Event::Rendered {
        id,
        pane: worker::Pane::After,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: 1,
                height: 1,
                pixels: vec![[1.; 3]],
            },
            display_rgb: vec![255; 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: None,
        samples: None,
        scope: None,
        stage,
        status: String::new(),
        filter_notices: Vec::new(),
    }
}

/// An editor with a photo open whose neighbour, the synthetic chart, waits to be
/// decoded ahead into the cache the second value tells about. Its renderer
/// renders nothing: only the results a test sends arrive.
fn editor_with_a_neighbour_waiting(
    ctx: &egui::Context,
    cache: &std::path::Path,
) -> (
    Editor,
    Arc<CameraImage>,
    crate::decode::FullSize,
    std::sync::mpsc::Sender<()>,
) {
    let (mut e, image) = editor_with_blue_photo(
        ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    let cache = crate::decode_cache::DecodeCache::new(cache.into(), u64::MAX, "test");
    task::wait_for(
        e.core.loader.stop().into(),
        std::time::Duration::from_secs(5),
    );
    e.core.loader = worker::Loader::new(
        e.core.tx.clone(),
        e.core.wake.clone(),
        cache.clone(),
        crate::libraries::Libraries {
            profiles: crate::camera_profiles::ProfileLibrary::none(),
            ..Default::default()
        },
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken, _) = std::sync::mpsc::channel();
    let (hold, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken, release);
    e.view.viewport = Vec2::new(40., 40.);
    let cached = crate::decode::FullSize::with_cache(&chart, e.core.session.demosaic, cache);
    e.core
        .neighbour_prefetch
        .open(Some(chart), e.core.session.demosaic);
    (e, image, cached, hold)
}

/// Whether the neighbour reaches the decode cache within half a minute.
fn decoded_ahead(cached: &crate::decode::FullSize) -> bool {
    let started = std::time::Instant::now();
    while !cached.is_cached() && started.elapsed() < std::time::Duration::from_secs(30) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cached.is_cached()
}

/// The neighbour's decode used to start as the open photo's full-size image
/// arrived, beside that image's first render and its noise reduction: the two
/// largest bursts of memory of an open at once (7.5 GB opening a 61-megapixel
/// RAW). It now waits for that render.
#[test]
fn the_neighbour_is_decoded_ahead_after_the_first_full_size_render() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut e, image, cached, _hold) = editor_with_a_neighbour_waiting(&ctx, dir.path());
    // The half-size draft's render is not the one waited for.
    e.core.document.set_image(Arc::new(CameraImage {
        fast: true,
        ..(*image).clone()
    }));
    e.schedule();
    e.core
        .tx
        .send(after_render(e.preview.task.id(), worker::RenderStage::Fit))
        .unwrap();
    e.events(&ctx);
    assert!(e.core.neighbour_prefetch.waiting().is_some());
    // Nor is a reduced render of the full-size image that comes before its
    // own: the image's noise reduction is still to run.
    e.core.document.set_image(image);
    e.schedule();
    let full = e.preview.task.id();
    e.core
        .tx
        .send(after_render(full, worker::RenderStage::Draft))
        .unwrap();
    e.events(&ctx);
    assert!(e.core.neighbour_prefetch.waiting().is_some());
    assert!(!cached.is_cached());
    // The full-size image's own render starts it, once.
    e.core
        .tx
        .send(after_render(full, worker::RenderStage::Fit))
        .unwrap();
    e.events(&ctx);
    assert!(e.core.neighbour_prefetch.waiting().is_none());
    assert!(decoded_ahead(&cached));
}

/// A first render that fails has ended too: the neighbour is not left waiting
/// for a render that may never come.
#[test]
fn the_neighbour_is_decoded_ahead_when_the_first_full_size_render_fails() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut e, _, cached, _hold) = editor_with_a_neighbour_waiting(&ctx, dir.path());
    e.schedule();
    e.core
        .tx
        .send(Event::Failed {
            id: e.preview.task.id(),
            task: worker::TaskKind::Render(worker::Pane::After),
            error: "no memory".into(),
        })
        .unwrap();
    e.events(&ctx);
    assert!(e.core.neighbour_prefetch.waiting().is_none());
    assert!(decoded_ahead(&cached));
}

/// Stale completion: the render of a photo moved past, arriving after the next
/// photo began opening, starts neither photo's prefetch.
#[test]
fn a_render_of_the_photo_left_starts_no_prefetch() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut e, _, cached, _hold) = editor_with_a_neighbour_waiting(&ctx, dir.path());
    e.schedule();
    let left = e.preview.task.id();
    let job_of_the_photo_left = e.core.neighbour_prefetch.waiting().map(|p| p.to_path_buf());
    // The next photo starts opening, as `load_raw` does it: the last one's
    // renders no longer count, and its neighbour gives way to this one's.
    e.preview.clear_document();
    e.core
        .neighbour_prefetch
        .open(job_of_the_photo_left, e.core.session.demosaic);
    e.core
        .tx
        .send(after_render(left, worker::RenderStage::Fit))
        .unwrap();
    e.events(&ctx);
    assert!(e.core.neighbour_prefetch.waiting().is_some());
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!cached.is_cached());
}

/// A turn changes the photo's aspect at once, and its render comes later: until
/// it lands the last render is drawn turned with the photo, not stretched into
/// the turned frame, so the photo doesn't jump from a squashed picture to the
/// right one.
#[test]
fn a_turned_photo_shows_its_last_render_turned_until_the_new_one_lands() {
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(400., 400.);
    e.schedule();
    e.core
        .tx
        .send(Event::Rendered {
            id: e.preview.task.id(),
            pane: worker::Pane::After,
            preview: worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 32,
                    height: 24,
                    pixels: vec![[0.5; 3]; 32 * 24],
                },
                display_rgb: vec![128; 32 * 24 * 3],
                navigator: None,
            },
            histogram: Box::new(crate::rendered::Histogram::EMPTY),
            thumbnail: None,
            samples: None,
            scope: None,
            stage: worker::RenderStage::Fit,
            status: "landscape".into(),
            filter_notices: Vec::new(),
        })
        .unwrap();
    e.events(&ctx);
    let texture = e.preview.texture.as_ref().expect("rendered").id();
    // The render for the turn is held: the landscape render is all there is.
    e.change_edit(None, |r| {
        crate::model::orientation::turn(r, crate::model::orientation::QuarterTurn::Right)
    });
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(400., 400.),
            )),
            ..Default::default()
        },
        |ui| {
            e.viewport_ui(ui);
        },
    );
    output.textures_delta.clear();
    let mesh = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::epaint::Shape::Mesh(mesh) if mesh.texture_id == texture => Some(mesh),
            _ => None,
        })
        .expect("the last render is drawn");
    let bounds = mesh.calc_bounds();
    assert!(bounds.height() > bounds.width(), "{bounds:?}");
    // Turned right: the render's bottom-left corner shows at the top left.
    let top_left = mesh
        .vertices
        .iter()
        .find(|v| (v.pos - bounds.left_top()).length() < 0.5)
        .expect("a corner at the top left");
    assert_eq!(top_left.uv, egui::Pos2::new(0., 1.));
}

/// At 100% a render after a turn lands as a region alone, with the whole-photo
/// render still the one from before the turn: the region shows, rendered as the
/// photo now is, over the turned whole render.
#[test]
fn a_region_rendered_after_a_turn_shows_at_once() {
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    let rendered = |id, width: usize, height: usize| Event::Rendered {
        id,
        pane: worker::Pane::After,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: width as u32,
                height: height as u32,
                pixels: vec![[0.5; 3]; width * height],
            },
            display_rgb: vec![128; width * height * 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: None,
        samples: None,
        scope: None,
        stage: worker::RenderStage::Fit,
        status: String::new(),
        filter_notices: Vec::new(),
    };
    e.view.viewport = Vec2::new(400., 400.);
    e.schedule();
    e.core
        .tx
        .send(rendered(e.preview.task.id(), 32, 24))
        .unwrap();
    e.events(&ctx);
    // 100% in a view smaller than the photo: renders are regions.
    let frame = |e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(16., 16.),
                )),
                ..Default::default()
            },
            |ui| {
                e.viewport_ui(ui);
            },
        );
        output.textures_delta.clear();
        output
    };
    e.set_zoom(1.);
    frame(&mut e);
    e.change_edit(None, |r| {
        crate::model::orientation::turn(r, crate::model::orientation::QuarterTurn::Right)
    });
    assert!(
        matches!(
            e.preview.pending.mode,
            crate::app::develop::state::TextureMode::Region(_)
        ),
        "a region is asked for"
    );
    e.core
        .tx
        .send(rendered(e.preview.task.id(), 16, 16))
        .unwrap();
    e.events(&ctx);
    let region = e.preview.region.as_ref().expect("the region landed").id();
    let output = frame(&mut e);
    assert!(
        output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::epaint::Shape::Mesh(m) if m.texture_id == region)),
        "the region rendered after the turn is drawn"
    );
}

/// Opened at 100%, with only a region rendered: after a turn the region is
/// drawn turned where it now sits until the one for the turn lands, and the
/// samples kept from before the turn no longer fit.
#[test]
fn a_region_alone_is_drawn_turned_until_the_one_for_the_turn_lands() {
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    let frame = |e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(16., 16.),
                )),
                ..Default::default()
            },
            |ui| {
                e.viewport_ui(ui);
            },
        );
        output.textures_delta.clear();
        output
    };
    // Opened at 100%: a region is all there is.
    e.view.viewport = Vec2::new(400., 400.);
    e.set_zoom(1.);
    frame(&mut e);
    e.core
        .tx
        .send(Event::Rendered {
            id: e.preview.task.id(),
            pane: worker::Pane::After,
            preview: worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 16,
                    height: 16,
                    pixels: vec![[0.5; 3]; 16 * 16],
                },
                display_rgb: vec![128; 16 * 16 * 3],
                navigator: None,
            },
            histogram: Box::new(crate::rendered::Histogram::EMPTY),
            thumbnail: None,
            samples: None,
            scope: None,
            stage: worker::RenderStage::Fit,
            status: String::new(),
            filter_notices: Vec::new(),
        })
        .unwrap();
    e.events(&ctx);
    let region = e.preview.region.as_ref().expect("the region landed").id();
    assert!(e.preview.texture.is_none(), "no whole render");
    e.change_edit(None, |r| {
        crate::model::orientation::turn(r, crate::model::orientation::QuarterTurn::Right)
    });
    // The pixels kept for the readout were sampled before the turn.
    e.preview.samples_recipe = None;
    assert!(e.samples_fit(&e.effective_recipe()));
    let mut before = e.effective_recipe();
    before.rotation = (before.rotation + 3) % 4;
    e.preview.samples_recipe = Some(before);
    assert!(
        !e.samples_fit(&e.effective_recipe()),
        "samples from before a turn don't fit"
    );
    let output = frame(&mut e);
    assert!(
        output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::epaint::Shape::Mesh(m) if m.texture_id == region)),
        "the region from before the turn is still drawn, turned"
    );
}

/// Zoomed in, the minimap keeps its picture from before a turn: it is drawn
/// turned, at the turned photo's shape, so its outline and clicks, which follow
/// the turned photo, land on the part they show.
#[test]
fn the_minimap_turns_its_picture_from_before_a_turn() {
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(400., 400.);
    e.schedule();
    e.core
        .tx
        .send(Event::Rendered {
            id: e.preview.task.id(),
            pane: worker::Pane::After,
            preview: worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 32,
                    height: 24,
                    pixels: vec![[0.5; 3]; 32 * 24],
                },
                display_rgb: vec![128; 32 * 24 * 3],
                navigator: Some(image::RgbImage::new(32, 24)),
            },
            histogram: Box::new(crate::rendered::Histogram::EMPTY),
            thumbnail: None,
            samples: None,
            scope: None,
            stage: worker::RenderStage::Fit,
            status: String::new(),
            filter_notices: Vec::new(),
        })
        .unwrap();
    e.events(&ctx);
    e.set_zoom(2.);
    e.change_edit(None, |r| {
        crate::model::orientation::turn(r, crate::model::orientation::QuarterTurn::Right)
    });
    let crate::app::view::navigator::Photo { size, turns, .. } =
        e.navigator_view().0.expect("a minimap picture");
    assert_eq!((size, turns), (Vec2::new(24., 32.), 1));
}

/// At 100%, a flip leaves the region rendered before it drawn, as before
/// turns were drawn: only a turn holds it back, with a flip or without.
#[test]
fn a_flip_leaves_the_region_drawn() {
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    let rendered = |id, width: usize, height: usize| Event::Rendered {
        id,
        pane: worker::Pane::After,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: width as u32,
                height: height as u32,
                pixels: vec![[0.5; 3]; width * height],
            },
            display_rgb: vec![128; width * height * 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: None,
        samples: None,
        scope: None,
        stage: worker::RenderStage::Fit,
        status: String::new(),
        filter_notices: Vec::new(),
    };
    e.view.viewport = Vec2::new(400., 400.);
    e.schedule();
    e.core
        .tx
        .send(rendered(e.preview.task.id(), 32, 24))
        .unwrap();
    e.events(&ctx);
    let frame = |e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(16., 16.),
                )),
                ..Default::default()
            },
            |ui| {
                e.viewport_ui(ui);
            },
        );
        output.textures_delta.clear();
        output
    };
    e.set_zoom(1.);
    frame(&mut e);
    e.core
        .tx
        .send(rendered(e.preview.task.id(), 16, 16))
        .unwrap();
    e.events(&ctx);
    let region = e.preview.region.as_ref().expect("the region landed").id();
    e.change_edit(None, |r| {
        crate::model::orientation::mirror(r, crate::model::orientation::Mirror::Horizontal)
    });
    let output = frame(&mut e);
    assert!(
        output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::epaint::Shape::Mesh(m) if m.texture_id == region)),
        "the region from before the flip is still drawn"
    );
    e.change_edit(None, |r| {
        crate::model::orientation::turn(r, crate::model::orientation::QuarterTurn::Right)
    });
    let output = frame(&mut e);
    assert!(
        !output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::epaint::Shape::Mesh(m) if m.texture_id == region)),
        "a turn as well holds the region back"
    );
}

/// The Library thumbnail behind the minimap was made from the edit the photo
/// opened with, so that edit's orientation is kept, not the first render's:
/// a turn before that render lands still turns the thumbnail.
#[test]
fn the_minimap_thumbnail_counts_turns_from_the_edit_opened() {
    let ctx = egui::Context::default();
    let (mut e, image) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    let (generation, _) = e.core.document.start_load();
    let opened = Recipe {
        rotation: 1,
        ..Default::default()
    };
    e.core
        .tx
        .send(Event::Header(Box::new(worker::LoadedHeader {
            from: Default::default(),
            id: generation,
            file: None,
            path: std::path::PathBuf::from("blue.dng"),
            metadata: image.metadata.clone(),
            recipe: opened.clone(),
            export: Default::default(),
            status: String::new(),
        })))
        .unwrap();
    e.events(&ctx);
    e.change_edit(None, |r| {
        crate::model::orientation::turn(r, crate::model::orientation::QuarterTurn::Right)
    });
    e.view.viewport = Vec2::new(400., 400.);
    e.schedule();
    e.core
        .tx
        .send(Event::Rendered {
            id: e.preview.task.id(),
            pane: worker::Pane::After,
            preview: worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 24,
                    height: 32,
                    pixels: vec![[0.5; 3]; 24 * 32],
                },
                display_rgb: vec![128; 24 * 32 * 3],
                navigator: None,
            },
            histogram: Box::new(crate::rendered::Histogram::EMPTY),
            thumbnail: None,
            samples: None,
            scope: None,
            stage: worker::RenderStage::Fit,
            status: String::new(),
            filter_notices: Vec::new(),
        })
        .unwrap();
    e.events(&ctx);
    assert_eq!(
        e.preview.opened_orientation,
        Some(crate::app::develop::state::Orientation::of(&opened))
    );
}

/// With the Crop tool open Develop renders the photo uncropped, never as its
/// thumbnail: a turn there asks the Library to render the turned edit instead,
/// so the filmstrip and the grid show it at once, and once only (#1330).
#[test]
fn a_turn_with_the_crop_tool_open_renders_the_library_thumbnail() -> anyhow::Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.RAF"), b"fixture")?;
    let path = d.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    let mut library = library::Library::load(&path, ctx.clone())?;
    let sent = library.detach_edited_previews();
    let photo = library.session.photos()[0].id;
    e.set_library(library);
    e.core.document.catalog_photo = Some(photo);
    e.core.document.opened_at(photos.join("a.RAF"));
    e.view.viewport = Vec2::new(40., 40.);
    // As the header's arrival records it: the thumbnail shows the edit opened.
    e.preview.library_thumbnail = Some(e.core.document.edit.recipe().clone());
    e.view.set_tool(crate::app::develop::state::Tool::Crop);
    let render = |e: &mut Editor| {
        e.schedule();
        let id = e.preview.task.id();
        e.core
            .tx
            .send(Event::Rendered {
                id,
                pane: worker::Pane::After,
                preview: worker::PreviewSurface::CpuRgb8 {
                    image: crate::rendered::Rendered {
                        width: 1,
                        height: 1,
                        pixels: vec![[0.5; 3]],
                    },
                    display_rgb: vec![128; 3],
                    navigator: None,
                },
                histogram: Box::new(crate::rendered::Histogram::EMPTY),
                // Develop asks for no thumbnail while the Crop tool is open.
                thumbnail: None,
                samples: None,
                scope: None,
                stage: worker::RenderStage::Fit,
                status: "rendered".into(),
                filter_notices: Vec::new(),
            })
            .unwrap();
        e.events(&ctx);
    };
    render(&mut e);
    assert!(sent.render_tags().is_empty(), "the edit opened is shown");
    e.change_edit(None, |r| {
        crate::model::orientation::turn(r, crate::model::orientation::QuarterTurn::Right)
    });
    render(&mut e);
    let turned = library::EditSource::saved(e.core.document.edit.recipe().clone());
    assert_eq!(sent.render_tags(), vec![(photo, turned.tag())]);
    render(&mut e);
    assert_eq!(sent.render_tags().len(), 1, "asked for once");
    Ok(())
}

/// The vectorscope measures the frames the preview renders: a whole-photo
/// render's frame, or at 100% the whole photo's that comes with its histogram,
/// each with the edit it was rendered from; a stale render's is dropped, and
/// showing the scope renders the photo again so its frames carry one.
#[test]
fn the_vectorscope_follows_the_previews_frames() {
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(40., 40.);
    let before = e.preview.task.id();
    e.toggle_vectorscope();
    assert!(
        e.preview.task.id() > before,
        "shown: the photo renders again"
    );
    let id = e.preview.task.id();
    let frame = |v: f32| -> worker::ScopeFrame {
        Arc::new(crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[v; 3]],
        })
    };
    let rendered = |id, scope| Event::Rendered {
        id,
        pane: worker::Pane::After,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: 1,
                height: 1,
                pixels: vec![[0.5; 3]],
            },
            display_rgb: vec![128; 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: None,
        samples: None,
        scope,
        stage: worker::RenderStage::Draft,
        status: String::new(),
        filter_notices: Vec::new(),
    };
    e.core.tx.send(rendered(id, Some(frame(0.2)))).unwrap();
    e.events(&ctx);
    let kept = e.preview.scope.clone().expect("the frame kept");
    let key = e.vectorscope_due().unwrap().0;
    assert!(key == crate::app::develop::vectorscope::Key::of_frame(&kept));
    // At 100%, the whole photo's frame comes with its histogram.
    e.core
        .tx
        .send(Event::Histogram {
            id,
            histogram: Box::new(crate::rendered::Histogram::EMPTY),
            scope: Some(frame(0.4)),
        })
        .unwrap();
    e.events(&ctx);
    let whole = e.vectorscope_due().unwrap().0;
    assert!(whole != key, "the newer frame");
    // A render overtaken by a view change is stale: its frame is dropped.
    e.schedule();
    e.core.tx.send(rendered(id, Some(frame(0.9)))).unwrap();
    e.events(&ctx);
    assert!(
        e.vectorscope_due().unwrap().0 == whole,
        "the stale frame dropped"
    );
    // While the scope is shown, a Draft render that omits `scope` (e.g. a Camera Raw
    // GPU HDR draft) preserves the previous scope frame until Fit arrives.
    e.core.tx.send(rendered(e.preview.task.id(), None)).unwrap();
    e.events(&ctx);
    assert!(
        e.vectorscope_due().is_some_and(|(k, _)| k == whole),
        "Draft without scope must preserve the previous vectorscope frame while visible"
    );
    // The scope hidden, a whole render brings none, and none stays.
    e.toggle_vectorscope();
    e.core.tx.send(rendered(e.preview.task.id(), None)).unwrap();
    e.events(&ctx);
    assert!(e.vectorscope_due().is_none());
}

/// A frame that both moves a slider and changes what is shown in place of the
/// photo, as letting go of Alt mid-drag ends the threshold view, cancels the
/// running render: finishing, it would show the view after it was let go.
#[test]
fn a_render_of_a_view_left_mid_drag_never_shows() {
    use crate::app::develop::{clipping::ClipSide, state::AltView};
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(40., 40.);
    // Whites held with Alt: its threshold view's render is taken and runs.
    in_edit_frame(&ctx, &mut e, |e| {
        e.view.alt_view = Some(AltView::Threshold(ClipSide::Highlights));
        e.change_edit(None, |r| r.whites = 0.2);
    });
    let threshold = e.preview.task.id();
    assert_eq!(
        taken.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(threshold)
    );
    // Alt let go while the slider moves on, in one frame.
    in_edit_frame(&ctx, &mut e, |e| {
        e.view.alt_view = None;
        e.change_edit(None, |r| r.whites = 0.3);
    });
    assert!(e.preview.task.id() > threshold);
    assert!(
        e.preview.request(threshold).is_none(),
        "the threshold view's render is dropped"
    );
}

/// Alt let go in a frame that also pans (a minimap glide, a zoom animation, a
/// resize) with the slider still: the pan's render would let the running
/// threshold view's render finish, and it would show after the view ended.
#[test]
fn a_render_of_a_view_left_in_a_panning_frame_never_shows() {
    use crate::app::develop::{clipping::ClipSide, state::AltView};
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(40., 40.);
    e.view.zoom.on = true;
    e.view.zoom.level = 4.;
    in_edit_frame(&ctx, &mut e, |e| {
        e.view.alt_view = Some(AltView::Threshold(ClipSide::Highlights));
    });
    let threshold = e.preview.task.id();
    assert!(e.preview.pending.alt_view);
    assert!(e.region().is_some(), "zoomed in");
    assert_eq!(
        taken.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(threshold)
    );
    in_edit_frame(&ctx, &mut e, |e| {
        e.view.alt_view = None;
        e.view.zoom.pan = [0.2, 0.2];
        assert_ne!(e.region(), e.preview.last_region, "panned");
        e.schedule_pan();
    });
    assert!(e.preview.task.id() > threshold);
    assert!(!e.preview.pending.alt_view);
    assert!(
        e.preview.request(threshold).is_none(),
        "the threshold view's render is dropped"
    );
}

/// Leaving Develop while a slider's Alt view shows (E pressed as Alt is let go)
/// renders the photo again and drops the view's render: the Library's Loupe
/// draws through the same viewport, and would keep showing the view.
#[test]
fn leaving_develop_mid_view_renders_the_photo_again() {
    use crate::app::develop::{clipping::ClipSide, state::AltView};
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(40., 40.);
    in_edit_frame(&ctx, &mut e, |e| {
        e.view.alt_view = Some(AltView::Threshold(ClipSide::Highlights));
    });
    let view = e.preview.task.id();
    assert_eq!(
        taken.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(view)
    );
    e.core.module = Module::Library;
    e.left_develop();
    assert_eq!(e.view.alt_view, None);
    assert_eq!(e.overlay(), worker::Overlay::None);
    assert!(e.preview.task.id() > view, "the photo renders again");
    assert!(
        e.preview.request(view).is_none(),
        "the view's render is dropped"
    );
}

/// A whole-photo frame of a slider's Alt view is no picture of the photo once the
/// view ends. Zoomed in, only 100% regions render, so it would stay under them,
/// showing wherever panning uncovers it: the first region of the photo to land over
/// it lets it go. Until then it stays, so zooming in mid-drag never blanks the view,
/// and the view's own regions keep it. A new document starts without it.
#[test]
fn an_alt_views_whole_frame_goes_under_the_photos_first_region() {
    use crate::app::develop::{clipping::ClipSide, state::AltView};
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(40., 40.);
    let rendered = |id, stage| Event::Rendered {
        id,
        pane: worker::Pane::After,
        preview: worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: 1,
                height: 1,
                pixels: vec![[0.; 3]],
            },
            display_rgb: vec![0; 3],
            navigator: None,
        },
        histogram: Box::new(crate::rendered::Histogram::EMPTY),
        thumbnail: None,
        samples: None,
        scope: None,
        stage,
        status: String::new(),
        filter_notices: Vec::new(),
    };
    let land = |e: &mut Editor, stage| {
        e.core
            .tx
            .send(rendered(e.preview.task.id(), stage))
            .unwrap();
        e.events(&ctx);
    };
    let held = Some(AltView::Threshold(ClipSide::Highlights));
    in_edit_frame(&ctx, &mut e, |e| e.view.alt_view = held);
    land(&mut e, worker::RenderStage::Fit);
    assert!(e.preview.texture_alt_view);
    // Zoomed in while the slider stays held: the view's own region.
    in_edit_frame(&ctx, &mut e, |e| {
        e.view.zoom.on = true;
        e.view.zoom.level = 4.;
    });
    assert!(e.preview.texture.is_some(), "zooming in blanks nothing");
    land(&mut e, worker::RenderStage::Region);
    assert!(e.preview.texture.is_some(), "the view's region keeps it");
    // Let go: the photo's region renders, and until it lands the frame stays.
    in_edit_frame(&ctx, &mut e, |e| e.view.alt_view = None);
    assert!(
        e.preview.texture.is_some(),
        "nothing blanks while it renders"
    );
    land(&mut e, worker::RenderStage::Region);
    assert!(e.preview.texture.is_none(), "the photo's region lets it go");
    assert!(!e.preview.texture_alt_view);
    // A whole frame of the photo, as an embedded JPEG's, is the photo's.
    in_edit_frame(&ctx, &mut e, |e| {
        e.view.zoom.on = false;
        e.view.alt_view = held;
    });
    land(&mut e, worker::RenderStage::Fit);
    assert!(e.preview.texture_alt_view);
    e.set_pixels(&ctx, false, [1, 1], &[0; 3], None, None);
    assert!(!e.preview.texture_alt_view, "an embedded JPEG is the photo");
    land(&mut e, worker::RenderStage::Fit);
    e.preview.clear_document();
    assert!(
        !e.preview.texture_alt_view,
        "a new document starts without it"
    );
}

/// A shortcut run while the frame has the slider's Alt view cleared, before the
/// slider sets it again (Cmd+Option+0 with Option and the slider held), asks for a
/// render of the photo: the frame's end finds the view held and asks for it again,
/// so the view stays.
#[test]
fn a_render_asked_for_mid_frame_follows_the_view_the_frame_ends_with() {
    use crate::app::develop::{clipping::ClipSide, state::AltView};
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(40., 40.);
    let held = Some(AltView::Threshold(ClipSide::Highlights));
    in_edit_frame(&ctx, &mut e, |e| e.view.alt_view = held);
    assert!(e.preview.pending.alt_view);
    in_edit_frame(&ctx, &mut e, |e| {
        e.view.alt_view = None;
        e.schedule();
        assert!(!e.preview.pending.alt_view, "the shortcut's render");
        e.view.alt_view = held;
    });
    assert!(e.preview.pending.alt_view, "the view is asked for again");
}

/// When the render that was to replace a slider's Alt view fails (Alt let go, then
/// the photo's render fails), the view's frames go rather than stay on screen as
/// the photo: the whole frame at Fit, and a 100% region's.
#[test]
fn a_failed_render_after_an_alt_view_leaves_none_of_its_frames() {
    use crate::app::develop::{clipping::ClipSide, state::AltView};
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, _taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    e.view.viewport = Vec2::new(40., 40.);
    let land = |e: &mut Editor, stage| {
        e.core
            .tx
            .send(Event::Rendered {
                id: e.preview.task.id(),
                pane: worker::Pane::After,
                preview: worker::PreviewSurface::CpuRgb8 {
                    image: crate::rendered::Rendered {
                        width: 1,
                        height: 1,
                        pixels: vec![[0.; 3]],
                    },
                    display_rgb: vec![0; 3],
                    navigator: None,
                },
                histogram: Box::new(crate::rendered::Histogram::EMPTY),
                thumbnail: None,
                samples: None,
                scope: None,
                stage,
                status: String::new(),
                filter_notices: Vec::new(),
            })
            .unwrap();
        e.events(&ctx);
    };
    let fail = |e: &mut Editor| {
        e.core
            .tx
            .send(Event::Failed {
                id: e.preview.task.id(),
                task: worker::TaskKind::Render(worker::Pane::After),
                error: "failed".into(),
            })
            .unwrap();
        e.events(&ctx);
    };
    let held = Some(AltView::Threshold(ClipSide::Shadows));
    for zoomed in [false, true] {
        in_edit_frame(&ctx, &mut e, |e| {
            e.view.zoom.on = zoomed;
            e.view.zoom.level = 4.;
            e.view.alt_view = held;
        });
        land(
            &mut e,
            if zoomed {
                worker::RenderStage::Region
            } else {
                worker::RenderStage::Fit
            },
        );
        let shown = |e: &Editor| {
            if zoomed {
                e.preview.region.is_some()
            } else {
                e.preview.texture.is_some()
            }
        };
        assert!(shown(&e), "the view shows, zoomed in: {zoomed}");
        in_edit_frame(&ctx, &mut e, |e| e.view.alt_view = None);
        fail(&mut e);
        assert!(!shown(&e), "the view's frame goes, zoomed in: {zoomed}");
        assert_eq!(
            e.placeholder_failure(),
            Some("Couldn't show this photo"),
            "the canvas says so, not that it is loading"
        );
        // Dismissing the top bar's error leaves the canvas saying it.
        e.core
            .messages
            .settle(crate::app::shell::messages::Topic::Render);
        assert_eq!(e.placeholder_failure(), Some("Couldn't show this photo"));
    }
    // A failed render of the half-size decode, with the full-size one to come, is
    // no reason to stop saying the photo is loading.
    let fast = Arc::new(CameraImage {
        fast: true,
        ..(*crate::app::testing::blue_image()).clone()
    });
    e.core.document.set_image(fast);
    e.change_edit(None, |r| r.exposure = 0.5);
    fail(&mut e);
    assert_eq!(
        e.placeholder_failure(),
        None,
        "the full-size photo is coming"
    );
    // A frame of the photo ends it.
    e.core.document.set_image(crate::app::testing::blue_image());
    e.change_edit(None, |r| r.exposure = 0.6);
    fail(&mut e);
    assert!(e.placeholder_failure().is_some());
    land(&mut e, worker::RenderStage::Fit);
    assert_eq!(e.placeholder_failure(), None, "shown");
}

/// Active slider drags defer the 640 px library thumbnail readback and SQLite store
/// until the gesture settles, refreshing the thumbnail cleanly whether the last drag
/// render lands before or after pointer release.
#[test]
fn slider_drag_defers_library_thumbnail_until_gesture_settles() -> anyhow::Result<()> {
    use crate::app::develop::gestures::{HoldKind, id as gesture_id};
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.RAF"), b"fixture")?;
    std::fs::write(photos.join("b.RAF"), b"fixture-b")?;
    let path = d.path().join("test.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    drop(catalog);
    let ctx = egui::Context::default();
    let (mut e, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken_tx, taken) = std::sync::mpsc::channel();
    let (_release, release) = std::sync::mpsc::channel();
    e.core.renderer = worker::holding(taken_tx, release);
    let library = library::Library::load(&path, ctx.clone())?;
    let photo = library
        .session
        .photos()
        .iter()
        .find(|p| p.path.ends_with("a.RAF"))
        .unwrap()
        .id;
    let photo_b = library
        .session
        .photos()
        .iter()
        .find(|p| p.path.ends_with("b.RAF"))
        .unwrap()
        .id;
    e.set_library(library);
    e.core.document.catalog_photo = Some(photo);
    e.core.document.opened_at(photos.join("a.RAF"));
    e.view.viewport = Vec2::new(40., 40.);

    let land = |e: &mut Editor, id: u64, with_thumb: bool| {
        e.core
            .tx
            .send(Event::Rendered {
                id,
                pane: worker::Pane::After,
                preview: worker::PreviewSurface::CpuRgb8 {
                    image: crate::rendered::Rendered {
                        width: 1,
                        height: 1,
                        pixels: vec![[0.5; 3]],
                    },
                    display_rgb: vec![128; 3],
                    navigator: None,
                },
                histogram: Box::new(crate::rendered::Histogram::EMPTY),
                thumbnail: with_thumb.then(|| image::RgbImage::new(4, 4)),
                samples: None,
                scope: None,
                stage: worker::RenderStage::Fit,
                status: "ok".into(),
                filter_notices: Vec::new(),
            })
            .unwrap();
        e.events(&ctx);
    };

    // Case 1: drag render finishes BEFORE pointer release.
    let g = gesture_id::INSPECTOR;
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.25);
    let drag_id = e.preview.task.id();
    assert_eq!(
        taken.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(drag_id)
    );
    assert!(
        e.preview.deferred_library_thumbnail,
        "active gesture defers library thumbnail"
    );
    land(&mut e, drag_id, false);
    assert!(
        !e.core.library.as_ref().unwrap().has_edited_thumbnail(photo),
        "no library thumbnail stored mid-drag"
    );
    // Releasing the gesture schedules the deferred thumbnail refresh.
    e.release_gesture(g);
    let refresh_id = e.preview.task.id();
    assert_ne!(refresh_id, drag_id, "release schedules thumbnail refresh");
    assert!(
        e.preview.deferred_library_thumbnail,
        "deferred debt remains armed until the thumbnail actually lands"
    );
    land(&mut e, refresh_id, true);
    assert!(!e.preview.deferred_library_thumbnail);
    assert!(
        e.core.library.as_ref().unwrap().has_edited_thumbnail(photo),
        "library thumbnail stored once drag settled"
    );

    // Case 2: pointer releases WHILE the last drag render is still in flight.
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.5);
    let drag2_id = e.preview.task.id();
    assert!(e.preview.deferred_library_thumbnail);
    e.release_gesture(g);
    assert_eq!(
        e.preview.task.id(),
        drag2_id,
        "release does not cancel the in-flight drag render"
    );
    land(&mut e, drag2_id, false);
    let refresh2_id = e.preview.task.id();
    assert_ne!(
        refresh2_id, drag2_id,
        "landing deferred drag frame after release triggers thumbnail refresh"
    );
    land(&mut e, refresh2_id, true);
    assert!(!e.preview.deferred_library_thumbnail);
    assert_eq!(
        e.preview.library_thumbnail.as_ref(),
        Some(e.core.document.edit.recipe()),
        "library thumbnail tracks final settled edit"
    );

    // Case 3: finishing an active gesture via `finish_gesture` (e.g. pressing G)
    // flushes the deferred thumbnail once the deferred drag frame has landed.
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.75);
    let drag3_id = e.preview.task.id();
    assert!(e.preview.deferred_library_thumbnail);
    land(&mut e, drag3_id, false);
    e.finish_gesture();
    let refresh3_id = e.preview.task.id();
    assert_ne!(
        refresh3_id, drag3_id,
        "finish_gesture flushes deferred thumbnail"
    );
    land(&mut e, refresh3_id, true);
    assert!(!e.preview.deferred_library_thumbnail);

    // Case 4: ending a timed control-surface turn via `end_command_turn`
    // (e.g. clicking before the turn timer expires) flushes the deferred thumbnail.
    let turn_id = crate::edit_session::GestureId::next();
    let now = e.now();
    let deadline = now + std::time::Duration::from_secs(10);
    let scope = crate::app::shell::commands::types::TurnScope(
        crate::app::shell::commands::types::Source::Socket,
        crate::app::shell::commands::types::Param::Setting(
            crate::model::params::ParameterId::Contrast,
        ),
        None,
        e.core.document.load_id(),
        0,
    );
    e.core.automation.begin_turn(now, scope, turn_id);
    e.edit_gesture(turn_id, HoldKind::Timed { deadline }, None, |r| {
        r.contrast = 0.85
    });
    let drag4_id = e.preview.task.id();
    assert!(e.preview.deferred_library_thumbnail);
    land(&mut e, drag4_id, false);
    e.end_command_turn();
    let refresh4_id = e.preview.task.id();
    assert_ne!(
        refresh4_id, drag4_id,
        "end_command_turn flushes deferred thumbnail"
    );
    land(&mut e, refresh4_id, true);
    assert!(!e.preview.deferred_library_thumbnail);

    // Case 5: zooming in during a timed gesture after a deferred Fit render
    // landed hands the settled edit to Library when the gesture ends.
    e.core
        .library
        .as_mut()
        .unwrap()
        .cache
        .edited_requested
        .clear();
    let zoom_turn_id = crate::edit_session::GestureId::next();
    e.edit_gesture(zoom_turn_id, HoldKind::Timed { deadline }, None, |r| {
        r.contrast = 0.88
    });
    let drag_zoom_id = e.preview.task.id();
    assert!(e.preview.deferred_library_thumbnail);
    land(&mut e, drag_zoom_id, false);
    e.view.zoom.on = true;
    e.release_gesture(zoom_turn_id);
    assert!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .cache
            .edited_requested
            .contains_key(&photo),
        "ending a gesture after zooming in hands the deferred thumbnail to Library"
    );
    assert!(!e.preview.deferred_library_thumbnail);
    e.view.zoom.on = false;

    // Case 6: Escape cancelling a second drag that returned to its starting recipe
    // still flushes an earlier unsettled deferred thumbnail.
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.90);
    let drag6a_id = e.preview.task.id();
    land(&mut e, drag6a_id, false);
    e.release_gesture(g);
    let unsettled_refresh_id = e.preview.task.id();
    assert_ne!(unsettled_refresh_id, drag6a_id);
    // Start a second drag before the refresh lands, move, return to 0.90, and cancel.
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.92);
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.90);
    let drag6b_id = e.preview.task.id();
    land(&mut e, drag6b_id, false);
    assert!(!e.cancel_gesture_id(g));
    let refresh6_id = e.preview.task.id();
    assert_ne!(
        refresh6_id, drag6b_id,
        "cancel_gesture_id returning to starting recipe still flushes earlier deferred thumbnail"
    );
    land(&mut e, refresh6_id, true);
    assert!(!e.preview.deferred_library_thumbnail);

    // Case 6b: if a post-release refresh render requested a thumbnail
    // (`thumbnail_requested == Some(id)`) and lands with `thumbnail: None`
    // (simulating GPU `CachedHit::Lease`), `Event::Rendered` must NOT loop
    // by calling `schedule()` again; it hands the edit to Library and clears
    // `deferred_library_thumbnail`.
    e.core
        .library
        .as_mut()
        .unwrap()
        .cache
        .edited_requested
        .clear();
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.62);
    let drag6c_id = e.preview.task.id();
    land(&mut e, drag6c_id, false);
    e.release_gesture(g);
    let cached_hit_id = e.preview.task.id();
    assert_eq!(e.preview.thumbnail_requested, Some(cached_hit_id));
    land(&mut e, cached_hit_id, false);
    assert_eq!(
        e.preview.task.id(),
        cached_hit_id,
        "thumbnail: None on a thumbnail-requesting render must not loop via schedule()"
    );
    assert!(!e.preview.deferred_library_thumbnail);
    assert!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .cache
            .edited_requested
            .contains_key(&photo),
        "fallback hands the settled edit to Library when GPU cache hit omits thumbnail"
    );

    // Case 6c: with AI Denoise partial (`RenderedAi::Partial`), releasing a drag
    // and clicking (`on_pointer_button`) must not trigger a re-render loop; the
    // deferred debt remains armed until AI completes.
    let ai_image = Arc::clone(e.core.document.full().unwrap());
    let ai_source =
        develop::AiSource::recover((*ai_image).clone(), rawmakase_cancel::Cancel::NEVER)?;
    e.core.document.ai.begin_test_request(&ai_image);
    e.edit_gesture(g, HoldKind::Pointer, None, |r| {
        r.switch_ai_denoise(true);
        r.contrast = 0.68;
    });
    e.ai_denoise_update(crate::ai_denoise::Update {
        plain: Arc::downgrade(&ai_image),
        state: crate::ai_denoise::State::Partial(ai_source.clone()),
    });
    let partial_id = e.preview.task.id();
    assert!(e.preview.deferred_library_thumbnail);
    assert_eq!(e.preview.thumbnail_requested, None);
    land(&mut e, partial_id, false);
    e.release_gesture(g);
    assert_eq!(
        e.preview.task.id(),
        partial_id,
        "release during partial AI Denoise does not re-schedule a thumbnail render"
    );
    e.on_pointer_button();
    assert_eq!(
        e.preview.task.id(),
        partial_id,
        "clicking during partial AI Denoise does not trigger a render loop"
    );
    assert!(
        e.preview.deferred_library_thumbnail,
        "deferred debt stays armed while AI Denoise is partial"
    );
    // Completing AI Denoise schedules the final thumbnail-producing render.
    e.ai_denoise_update(crate::ai_denoise::Update {
        plain: Arc::downgrade(&ai_image),
        state: crate::ai_denoise::State::Ready(ai_source),
    });
    let ready_id = e.preview.task.id();
    assert_ne!(ready_id, partial_id);
    assert_eq!(e.preview.thumbnail_requested, Some(ready_id));
    land(&mut e, ready_id, true);
    assert!(!e.preview.deferred_library_thumbnail);
    e.edit_gesture(g, HoldKind::Pointer, None, |r| {
        r.switch_ai_denoise(false);
    });
    let ai_off_id = e.preview.task.id();
    land(&mut e, ai_off_id, false);
    e.release_gesture(g);
    let ai_off_refresh_id = e.preview.task.id();
    land(&mut e, ai_off_refresh_id, true);

    // Case 6d: if a release-time thumbnail render reports `Event::Failed`, it
    // must hand off to Library and clear `deferred_library_thumbnail` without
    // re-scheduling a retry loop.
    e.core
        .library
        .as_mut()
        .unwrap()
        .cache
        .edited_requested
        .clear();
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.54);
    let drag_fail_id = e.preview.task.id();
    land(&mut e, drag_fail_id, false);
    e.release_gesture(g);
    let fail_refresh_id = e.preview.task.id();
    assert_eq!(e.preview.thumbnail_requested, Some(fail_refresh_id));
    e.core
        .tx
        .send(Event::Failed {
            id: fail_refresh_id,
            task: worker::TaskKind::Render(worker::Pane::After),
            error: "simulated failure".into(),
        })
        .unwrap();
    e.events(&ctx);
    assert_eq!(
        e.preview.task.id(),
        fail_refresh_id,
        "failed release render must not re-schedule in a loop"
    );
    assert!(!e.preview.deferred_library_thumbnail);
    assert!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .cache
            .edited_requested
            .contains_key(&photo),
        "failed release render hands settled recipe to Library"
    );

    // Case 6e: leaving Before/After for the Library grid hands off a deferred
    // thumbnail via `left_develop` using the settled recipe.
    e.core
        .library
        .as_mut()
        .unwrap()
        .cache
        .edited_requested
        .clear();
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.58);
    let drag_ba_id = e.preview.task.id();
    land(&mut e, drag_ba_id, false);
    e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
    e.release_gesture(g);
    assert!(
        e.preview.deferred_library_thumbnail,
        "Before/After keeps deferred flag armed until leaving Develop"
    );
    e.core.module = crate::app::Module::Library;
    e.left_develop();
    assert!(!e.preview.deferred_library_thumbnail);
    assert!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .cache
            .edited_requested
            .contains_key(&photo),
        "leaving Before/After for Library grid hands settled edit to Library"
    );
    e.view.compare = crate::app::develop::before_after::Compare::Off;
    e.core.module = crate::app::Module::Develop;

    // Case 6f: Undo while holding a zoomed drag must not publish the undone edit
    // to Library before History restores the prior recipe.
    let prior_recipe = e.core.document.edit.recipe().clone();
    e.preview.library_thumbnail = Some(prior_recipe.clone());
    e.core
        .library
        .as_mut()
        .unwrap()
        .cache
        .edited_requested
        .clear();
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.77);
    let drag_undo_id = e.preview.task.id();
    land(&mut e, drag_undo_id, false);
    e.view.zoom.on = true;
    assert!(e.preview.deferred_library_thumbnail);
    assert!(e.command_history(false), "undo reverts the held drag");
    assert_eq!(e.core.document.edit.recipe(), &prior_recipe);
    assert!(
        !e.core
            .library
            .as_ref()
            .unwrap()
            .cache
            .edited_requested
            .contains_key(&photo),
        "undo returning to the already-thumbnailed recipe must not publish the undone edit"
    );
    assert!(!e.preview.deferred_library_thumbnail);
    e.view.zoom.on = false;

    // Case 7: switching to another catalog photo mid-gesture via the real
    // `develop_catalog_photo` path (which runs `ready_for_catalog` -> `flush()`
    // before `load_raw`) schedules Library's background edited-thumbnail render
    // for the departed photo before `clear_document` cancels Develop's render.
    e.core
        .library
        .as_mut()
        .unwrap()
        .cache
        .edited_requested
        .clear();
    e.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.95);
    let drag7_id = e.preview.task.id();
    assert!(e.preview.deferred_library_thumbnail);
    land(&mut e, drag7_id, false);
    assert!(
        !e.core
            .library
            .as_ref()
            .unwrap()
            .cache
            .edited_requested
            .contains_key(&photo),
        "departed photo should not yet have a background edited-thumbnail request"
    );
    e.develop_catalog_photo(photo_b);
    assert!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .cache
            .edited_requested
            .contains_key(&photo),
        "develop_catalog_photo mid-gesture requests Library edited thumbnail for departed photo"
    );

    // Case 8: releasing a slider and immediately navigating to another catalog photo
    // before the post-release refresh render lands also hands the thumbnail to Library.
    let (mut e2, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e2.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken2_tx, _taken2) = std::sync::mpsc::channel();
    let (_release2, release2) = std::sync::mpsc::channel();
    e2.core.renderer = worker::holding(taken2_tx, release2);
    let library2 = library::Library::load(&path, ctx.clone())?;
    e2.set_library(library2);
    e2.core.document.catalog_photo = Some(photo);
    e2.core.document.opened_at(photos.join("a.RAF"));
    e2.view.viewport = Vec2::new(40., 40.);
    e2.preview.library_thumbnail = Some(e2.core.document.edit.recipe().clone());
    e2.edit_gesture(g, HoldKind::Pointer, None, |r| r.contrast = 0.42);
    let drag8_id = e2.preview.task.id();
    land(&mut e2, drag8_id, false);
    e2.release_gesture(g);
    assert!(e2.preview.deferred_library_thumbnail);
    e2.develop_catalog_photo(photo_b);
    assert!(
        e2.core
            .library
            .as_ref()
            .unwrap()
            .cache
            .edited_requested
            .contains_key(&photo),
        "navigating immediately after release before refresh lands still updates departed photo thumbnail"
    );

    // Case 9: releasing a mask slider drag into `Overlay::Mask` on an HDR photo under
    // `CameraRaw` must NOT enter an infinite render loop via `flush_deferred_library_thumbnail`.
    let (mut e3, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    task::wait_for(
        vec![e3.core.renderer.stop()],
        std::time::Duration::from_secs(5),
    );
    let (taken3_tx, _taken3) = std::sync::mpsc::channel();
    let (_release3, release3) = std::sync::mpsc::channel();
    e3.core.renderer = worker::holding(taken3_tx, release3);
    let library3 = library::Library::load(&path, ctx.clone())?;
    e3.set_library(library3);
    e3.core.document.catalog_photo = Some(photo);
    e3.core.document.opened_at(photos.join("a.RAF"));
    e3.view.viewport = Vec2::new(40., 40.);
    e3.preview.library_thumbnail = Some(e3.core.document.edit.recipe().clone());
    e3.core.session.sdr_rendition = crate::model::hdr::SdrRenditionMode::CameraRaw;
    e3.view.set_tool(crate::app::develop::state::Tool::Mask);
    e3.change_edit(None, |r| {
        r.hdr.enabled = true;
        r.masks.push(crate::model::masks::MaskGroup::default());
    });
    e3.select_mask(Some(0), None);
    e3.view.masking.overlay_choice = Some(true);
    assert!(matches!(
        e3.overlay(),
        crate::app::worker::Overlay::Mask { .. }
    ));
    let mask_land_id = e3.preview.task.id();
    land(&mut e3, mask_land_id, false);
    assert_eq!(
        e3.preview.task.id(),
        mask_land_id,
        "landing an Overlay::Mask render with deferred thumbnail must not loop"
    );
    // Simulate dragging a mask slider (overlay temporarily suppressed) then releasing
    // (overlay restored before `release_gesture` calls `flush_deferred_library_thumbnail`).
    e3.view.masking.set_dragging_slider(true);
    assert_eq!(e3.overlay(), crate::app::worker::Overlay::None);
    e3.edit_gesture(g, HoldKind::Pointer, None, |r| {
        r.masks[0].adjust.exposure = 0.5;
    });
    let mask_drag_id = e3.preview.task.id();
    assert!(e3.preview.deferred_library_thumbnail);
    land(&mut e3, mask_drag_id, false);
    e3.view.masking.set_dragging_slider(false);
    assert!(matches!(
        e3.overlay(),
        crate::app::worker::Overlay::Mask { .. }
    ));
    e3.release_gesture(g);
    assert_eq!(
        e3.preview.task.id(),
        mask_drag_id,
        "releasing a mask slider into Overlay::Mask must not schedule a render loop"
    );
    assert!(
        e3.preview.deferred_library_thumbnail,
        "deferred thumbnail debt stays armed while Overlay::Mask overrides HDR SDR rendition"
    );
    // Clearing the mask overlay flushes the deferred thumbnail refresh cleanly.
    e3.view.masking.overlay_choice = Some(false);
    e3.flush_deferred_library_thumbnail();
    let cleared_id = e3.preview.task.id();
    assert_ne!(cleared_id, mask_drag_id);
    assert_eq!(e3.preview.thumbnail_requested, Some(cleared_id));
    land(&mut e3, cleared_id, true);
    assert!(!e3.preview.deferred_library_thumbnail);
    Ok(())
}
