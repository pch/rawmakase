use super::*;
use crate::app::Module;
use crate::app::export::naming::editor as name_editor;
use crate::app::export::naming::presets::Preset;
use crate::catalog::PhotoId;
use crate::export_settings::NameContext;
use crate::export_settings::{Destination, Format};
use name_read::{FileFields, Status};
use std::sync::{Arc, Mutex};

mod s3;

/// An editor on a catalog of two copies of the synthetic chart DNG and a JPEG.
fn editor() -> anyhow::Result<(tempfile::TempDir, Editor, Vec<PhotoId>, egui::Context)> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    for name in ["a.dng", "b.dng"] {
        std::fs::copy(&chart, photos.join(name))?;
    }
    image::RgbImage::new(8, 8).save(photos.join("c.jpg"))?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.set_raw_defaults(Arc::new(
        crate::raw_defaults::DevelopDefaults::with_presets(Default::default(), |_| None),
    ));
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let ids = library.session.photos().iter().map(|p| p.id).collect();
    e.set_library(library);
    e.core.module = Module::Library;
    Ok((dir, e, ids, ctx))
}
/// Small TIFFs in `folder`.
fn settings(folder: &std::path::Path) -> ExportSettings {
    ExportSettings {
        destination: Destination::Folder,
        folder: Some(folder.to_path_buf()),
        format: Format::Tiff,
        resize: true,
        fit: crate::export_settings::Fit::long_edge(96),
        ..Default::default()
    }
}
/// Exports `scope` as the dialog's Export button does, short of saving the
/// settings as the last export's.
fn export(e: &mut Editor, scope: Scope, settings: ExportSettings) -> anyhow::Result<()> {
    let batch = e.batch_photos(&scope, false, true)?;
    let filter_host = e.core.extensions.filters.snapshot();
    e.plan_export(
        Pending {
            batch,
            settings,
            watermark: None,
            left_out: scope.left_out,
            conflicts: Vec::new(),
            filter_preflight: None,
            filter_host,
            group: None,
        },
        None,
    );
    Ok(())
}
/// Takes the editor's events until every export has finished.
fn wait(e: &mut Editor, ctx: &egui::Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !e.exports.queued.is_empty() {
        assert!(std::time::Instant::now() < deadline, "export not finished");
        e.events(ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
fn listing(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn export_acts_on_the_selection_and_reports_what_it_left_out() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(ids[0]));
    library.select_range_to(ids[2]);
    // The second RAW goes offline; the JPEG is exported like the first.
    let offline = library.photo(ids[1]).unwrap().path.clone();
    std::fs::remove_file(&offline)?;
    library.check_files();
    library.wait_for_availability();
    let scope = e.export_scope().expect("photos to export");
    assert_eq!(
        scope
            .photos
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["a.dng", "c.jpg"]
    );
    assert_eq!(scope.left_out.len(), 1, "{:?}", scope.left_out);
    assert_eq!(scope.left_out[0].0, "b.dng");
    let out = dir.path().join("out");
    export(&mut e, scope.clone(), settings(&out))?;
    wait(&mut e, &ctx);
    assert_eq!(listing(&out), ["a.tif", "c.tif"]);
    assert_eq!(e.core.messages.line(), "Exported 2 of 3 · 1 not exported");
    // Kept in the top bar until dismissed: the offline RAW, and why.
    let failed = "Exported 2 of 3 · 1 not exported";
    let detail = e.core.messages.entry_detail(failed).expect("the failure");
    assert!(detail.contains("b.dng: "), "{detail}");
    assert!(detail.contains("can't be exported"), "{detail}");

    // Again into the same folder: Ask asks once for both files.
    export(&mut e, scope, settings(&out))?;
    let pending = e.exports.pending.take().expect("the question");
    assert_eq!(pending.conflicts, [out.join("a.tif"), out.join("c.tif")]);
    e.plan_export(pending, Some(Existing::Unique));
    wait(&mut e, &ctx);
    assert_eq!(listing(&out), ["a-2.tif", "a.tif", "c-2.tif", "c.tif"]);
    // A later export never hides an earlier failure: it stays until dismissed.
    assert!(e.core.messages.has_entry(failed));
    Ok(())
}

/// Choosing what to export uses the Library's known availability instead of
/// calling `stat` (`path.is_file()`) synchronously on the UI thread for each
/// selected photo; a file that disappeared since the last availability scan
/// fails off the UI thread during export rather than freezing the UI.
#[test]
fn export_scope_uses_known_availability_without_stat_on_ui_thread() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    library.wait_for_availability();
    library.select(Some(ids[0]));
    library.select_range_to(ids[2]);
    let missing = library.photo(ids[1]).unwrap().path.clone();
    // Remove the file on disk without refreshing availability: a synchronous
    // UI-thread `is_file()` would notice immediately, whereas using cached
    // availability performs zero filesystem syscalls on the UI thread.
    std::fs::remove_file(&missing)?;
    let scope = e.export_scope().expect("photos to export");
    assert_eq!(
        scope
            .photos
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["a.dng", "b.dng", "c.jpg"],
        "export_scope must not call synchronous path.is_file() on the UI thread"
    );
    assert!(scope.left_out.is_empty(), "{:?}", scope.left_out);
    // Exporting that scope fails only the missing photo on the export worker.
    let out = dir.path().join("out");
    export(&mut e, scope, settings(&out))?;
    wait(&mut e, &ctx);
    assert_eq!(listing(&out), ["a.tif", "c.tif"]);
    let failed = "Exported 2 of 3 · 1 not exported";
    assert_eq!(e.core.messages.line(), failed);
    let detail = e.core.messages.entry_detail(failed).expect("the failure");
    assert!(detail.contains("b.dng: "), "{detail}");
    assert!(detail.contains("can't be read"), "{detail}");
    // Once background availability discovers it is offline, export_scope leaves
    // it out up front without touching the filesystem on the UI thread.
    let library = e.core.library.as_mut().unwrap();
    library.check_files();
    library.wait_for_availability();
    let scope = e.export_scope().expect("online photos to export");
    assert_eq!(
        scope
            .photos
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["a.dng", "c.jpg"]
    );
    assert_eq!(scope.left_out, vec![("b.dng".into(), "Offline".into())]);
    Ok(())
}

#[test]
fn an_open_photo_whose_edit_isnt_final_holds_back_only_its_own_export() -> anyhow::Result<()> {
    let (_dir, mut e, ids, _ctx) = editor()?;
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    // Open in Develop, its Lightroom edit still to be applied.
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.opened_at(path);
    e.core.document.metadata = Some(Default::default());
    e.core
        .document
        .set_image(Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: 1,
            height: 1,
            pixels: vec![[0.1; 3]].into(),
            metadata: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
    e.core.document.pending_lightroom = Some("s = {}".into());
    e.core.module = Module::Develop;
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(ids[0]));
    assert!(e.export_scope().is_none());
    assert!(
        e.core
            .messages
            .line()
            .starts_with("Export waits for the open photo"),
        "{}",
        e.core.messages.line()
    );
    // A Library selection without it goes ahead.
    e.core.module = Module::Library;
    e.core.library.as_mut().unwrap().select(Some(ids[1]));
    let scope = e.export_scope().expect("the other photo");
    assert_eq!(scope.photos.len(), 1);
    assert!(!scope.photos[0].open);
    // Once final, the open photo is exported as shown.
    e.core.document.pending_lightroom = None;
    e.core.module = Module::Develop;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let scope = e.export_scope().expect("the open photo");
    assert!(scope.photos[0].open);
    let batch = e.batch_photos(&scope, true, true)?;
    assert!(matches!(&batch[0].edit, Edit::Shown { unsaved: true, .. }));
    // Its file gone offline since it was opened: said before the dialog once
    // availability knows, as it is decoded again from the file.
    std::fs::remove_file(e.core.document.path.clone().unwrap())?;
    let library = e.core.library.as_mut().unwrap();
    library.check_files();
    library.wait_for_availability();
    assert!(e.export_scope().is_none());
    assert!(
        e.core.messages.line().contains("can't be exported"),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

#[test]
fn a_photo_opened_without_a_catalog_is_exported_only_while_its_file_is_there() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a.dng");
    std::fs::copy(
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng"),
        &path,
    )?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.document.opened_at(path.clone());
    e.core.document.metadata = Some(Default::default());
    e.core
        .document
        .set_image(Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: 1,
            height: 1,
            pixels: vec![[0.1; 3]].into(),
            metadata: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
    let scope = e.export_scope().expect("the open photo");
    assert!(scope.photos[0].open && scope.photos[0].id.is_none());
    std::fs::remove_file(&path)?;
    assert!(e.export_scope().is_none());
    assert!(
        e.core.messages.line().contains("Offline"),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

#[test]
fn show_in_finder_opens_one_window_for_each_folder_exported_to() {
    let exported: Vec<PathBuf> = ["/a/1.jpg", "/a/2.jpg", "/b/3.jpg", "/a/4.jpg"]
        .iter()
        .map(PathBuf::from)
        .collect();
    assert_eq!(
        to_show(&exported),
        [PathBuf::from("/a/1.jpg"), PathBuf::from("/b/3.jpg")]
    );
    // However many folders, a handful of windows.
    let many: Vec<PathBuf> = (0..20)
        .map(|i| PathBuf::from(format!("/{i}/x.jpg")))
        .collect();
    assert_eq!(to_show(&many).len(), 5);
    assert_eq!(folders(&many), 20);
}

/// Choosing what to export reads no file: a JPEG Develop can't edit is chosen,
/// and fails as its export, with the reason.
#[test]
fn a_cmyk_jpeg_is_exported_and_fails_with_why() -> anyhow::Result<()> {
    use image::ImageEncoder;
    let (dir, mut e, ids, ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    let jpeg = library.photo(ids[2]).unwrap().path.clone();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&jpeg)?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    library.select(Some(ids[2]));
    let scope = e.export_scope().expect("photos to export");
    assert_eq!(scope.photos.len(), 1);
    assert!(scope.left_out.is_empty(), "{:?}", scope.left_out);
    let out = dir.path().join("out");
    export(&mut e, scope, settings(&out))?;
    wait(&mut e, &ctx);
    assert!(listing(&out).is_empty());
    let detail = e
        .core
        .messages
        .entry_detail("Exported 0 of 1 · 1 not exported")
        .expect("the failure");
    assert!(
        detail.contains("c.jpg: ") && detail.contains("CMYK"),
        "{detail}"
    );
    Ok(())
}

/// Return is the Export button, as in Lightroom, but not while the Edit
/// Watermark window, opened from the dialog, is on top of it.
#[test]
fn return_exports_from_the_dialog() -> anyhow::Result<()> {
    let (_dir, mut e, ids, ctx) = editor()?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let return_key = |e: &mut Editor| {
        let key = |pressed| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [vec![key(true), key(false)], vec![]] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| e.export_windows(ui.ctx()),
            );
            output.textures_delta.clear();
        }
    };
    // No folder chosen: what Export says, and nothing is exported or saved.
    let open = |e: &mut Editor| {
        e.exports.scope = e.export_scope().expect("a photo to export");
        e.exports.draft = ExportSettings {
            destination: Destination::Folder,
            folder: None,
            ..Default::default()
        };
        e.exports.dialog = true;
        e.core.messages.clear_line();
    };
    open(&mut e);
    e.exports.watermark_editor = Some(super::watermark_editor::WatermarkEditor::new(
        Default::default(),
        e.watermarks(),
        &ctx,
    ));
    return_key(&mut e);
    assert_eq!(e.core.messages.line(), "");
    assert!(e.exports.dialog);
    e.exports.watermark_editor = None;
    open(&mut e);
    return_key(&mut e);
    assert_eq!(e.core.messages.line(), "Choose a folder to export to");
    assert!(e.exports.dialog);
    // ProPhoto RGB in a JPEG: said, and the dialog stays open with nothing queued.
    open(&mut e);
    e.exports.draft.folder = Some(_dir.path().join("out"));
    e.exports
        .draft
        .choose_color_space(crate::color::OutputSpace::ProPhoto);
    return_key(&mut e);
    assert!(
        e.core.messages.line().contains("ProPhoto RGB"),
        "{}",
        e.core.messages.line()
    );
    assert!(e.exports.dialog && e.exports.queued.is_empty());
    Ok(())
}

/// Export with Previous exports in the saved color space, and refuses one its
/// format can't hold or a later release saved, before anything renders.
#[test]
fn export_with_previous_keeps_its_colour_space_or_refuses_it() -> anyhow::Result<()> {
    use crate::color::OutputSpace;
    let (dir, mut e, ids, ctx) = editor()?;
    e.exports.unsaved_settings = true;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let out = dir.path().join("out");
    let mut jpeg = settings(&out);
    jpeg.choose_format(Format::Jpeg);
    jpeg.choose_color_space(OutputSpace::ProPhoto);
    e.export_previous(Some(jpeg));
    assert!(e.exports.queued.is_empty());
    assert!(
        e.core.messages.line().contains("ProPhoto RGB"),
        "{}",
        e.core.messages.line()
    );
    let file = dir.path().join("export.json");
    std::fs::write(&file, r#"{"color_space":"DisplayP3","format":"Tiff"}"#)?;
    let mut later = ExportSettings::load_from(&file).unwrap();
    (later.destination, later.folder) = (Destination::Folder, Some(out.clone()));
    e.core.messages.clear_line();
    e.export_previous(Some(later));
    assert!(e.exports.queued.is_empty());
    assert!(
        e.core.messages.line().contains("later version"),
        "{}",
        e.core.messages.line()
    );
    assert!(listing(&out).is_empty());
    let mut adobe = settings(&out);
    adobe.choose_color_space(OutputSpace::AdobeRgb);
    e.export_previous(Some(adobe));
    // The batch captured its settings: a choice made in the dialog meanwhile
    // doesn't change it.
    e.exports.draft.choose_color_space(OutputSpace::Srgb);
    wait(&mut e, &ctx);
    let exported = out.join("a.tif");
    let facts = crate::exif::colour_facts(&exported).unwrap();
    assert_eq!(
        (facts.color_space, facts.interop_index.as_deref()),
        (Some(0xffff), Some("R03"))
    );
    Ok(())
}

/// One frame of the export windows, with `events` as input.
fn frame(e: &mut Editor, ctx: &egui::Context, events: Vec<egui::Event>) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| e.export_windows(ui.ctx()),
    );
    output.textures_delta.clear();
}
/// `key`, pressed and released, then a frame without input.
fn press(e: &mut Editor, ctx: &egui::Context, key: egui::Key) {
    let event = |pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(e, ctx, vec![event(true), event(false)]);
    frame(e, ctx, vec![]);
}
/// Return, pressed and released, then a frame without input.
fn press_return(e: &mut Editor, ctx: &egui::Context) {
    press(e, ctx, egui::Key::Enter);
}
/// Takes the editor's events until `done`.
fn until(e: &mut Editor, ctx: &egui::Context, done: impl Fn(&Editor) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !done(e) {
        assert!(std::time::Instant::now() < deadline, "never happened");
        e.events(ctx);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
/// A reader that names every camera "Sony ILCE-7RM6", once `gate` lets each
/// photo through, counting the photos read.
fn gated_reader() -> (
    name_read::Reader,
    std::sync::mpsc::Sender<()>,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = count.clone();
    let reader: name_read::Reader = Arc::new(move |_photo: &name_read::ToRead| {
        let _ = gate.lock().unwrap().recv();
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(FileFields {
            camera: crate::export_settings::CameraNames::Read {
                make: Some("Sony".into()),
                model: Some("ILCE-7RM6".into()),
            },
            ..Default::default()
        })
    });
    (reader, open, count)
}
/// The Export dialog for the selection, with `settings`.
fn open_dialog(e: &mut Editor, settings: ExportSettings) {
    e.exports.read.cancel();
    e.exports.scope = e.export_scope().expect("photos to export");
    e.exports.draft = settings;
    e.exports.dialog = true;
    e.exports.unsaved_settings = true;
}
const MODEL: &str = "{{com.adobe.model}}-{{image_name}}";

/// The Example and the files are named from what the catalog had when Export
/// was chosen, typing still in the Library included; a change to the catalog
/// afterwards (a backfilled capture time, a title) changes neither.
#[test]
fn names_come_from_the_catalog_as_it_was_when_export_was_chosen() -> anyhow::Result<()> {
    let (dir, mut e, ids, _ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    library.session.catalog_mut_for_tests().set_text(
        &ids[..1],
        crate::metadata::TextField::Title,
        "Harbour",
    )?;
    let copy = {
        let mut library = e.library_host().unwrap();
        let copy = library.create_virtual_copy(ids[0])?.value;
        library.select(Some(copy));
        // Typed, not saved yet.
        library.set_copy_name_draft(copy, "Night");
        copy
    };
    let _ = copy;
    let scope = e.export_scope().expect("the copy");
    let fields = &scope.photos[0].fields;
    assert_eq!(
        (fields.title.as_deref(), fields.copy_name.as_str()),
        (Some("Harbour"), "Night")
    );
    assert_eq!(fields.captured, None);
    // The catalog changes after the dialog opened.
    let catalog = e
        .core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests();
    catalog.set_text(&[copy], crate::metadata::TextField::Title, "Later")?;
    catalog.fill_capture_times(&[(copy, "2026-04-24T18:43:24.000".into())])?;
    let mut s = settings(&dir.path().join("out"));
    s.choose_tokens("{{com.adobe.title}} {{copy_name}} {{date_YYYY}}");
    let example = s
        .file_name_for(
            &scope.photos[0].source,
            &crate::export_settings::NameContext {
                index: 0,
                total: 1,
                fields: &scope.photos[0].fields,
            },
        )
        .0;
    assert_eq!(example, "Harbour Night.tif");
    let batch = e.batch_photos(&scope, false, true)?;
    let plan = batch::plan(&batch, &s, &Default::default(), None).unwrap();
    assert_eq!(
        plan.entries[0].target.file_name().unwrap(),
        "Harbour Night.tif"
    );
    assert_eq!(plan.entries[0].notes, ["no capture date"]);
    Ok(())
}

/// A template that needs the camera's model reads it once, when it first
/// needs it; Export (and Return) wait for it; a result of another read is
/// dropped; the files are named from what was read.
#[test]
fn the_dialog_reads_the_camera_names_once_a_template_needs_them() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let (reader, open, read) = gated_reader();
    e.exports.read.set_reader(reader);
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let out = dir.path().join("out");
    open_dialog(&mut e, settings(&out));
    // Filename needs nothing from the file.
    frame(&mut e, &ctx, vec![]);
    assert_eq!(e.exports.read.status(), Status::Idle);
    // The editor's template needs the model: read now, once.
    e.exports.draft.choose_tokens(MODEL);
    frame(&mut e, &ctx, vec![]);
    frame(&mut e, &ctx, vec![]);
    assert_eq!(
        e.exports.read.status(),
        Status::Reading { done: 0, total: 1 }
    );
    press_return(&mut e, &ctx);
    assert!(
        e.exports.dialog && e.exports.queued.is_empty(),
        "Return waits"
    );
    // A read of an earlier scope is dropped.
    e.names_read(0, Ok(vec![Ok(FileFields::default())]));
    assert!(matches!(e.exports.read.status(), Status::Reading { .. }));
    open.send(())?;
    until(&mut e, &ctx, |e| e.exports.read.status() == Status::Ready);
    frame(&mut e, &ctx, vec![]);
    assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 1);
    press_return(&mut e, &ctx);
    assert!(!e.exports.dialog);
    wait(&mut e, &ctx);
    assert_eq!(listing(&out), ["ILCE-7RM6-a.tif"]);
    Ok(())
}

/// Cancel stops the read; its late completion changes nothing, and the next
/// dialog reads again.
#[test]
fn cancelling_the_dialog_drops_its_read() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let (reader, open, _read) = gated_reader();
    e.exports.read.set_reader(reader);
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let mut s = settings(&dir.path().join("out"));
    s.choose_tokens(MODEL);
    open_dialog(&mut e, s.clone());
    frame(&mut e, &ctx, vec![]);
    assert!(matches!(e.exports.read.status(), Status::Reading { .. }));
    let escape = |pressed| egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut e, &ctx, vec![escape(true), escape(false)]);
    frame(&mut e, &ctx, vec![]);
    assert!(!e.exports.dialog);
    assert_eq!(e.exports.read.status(), Status::Idle);
    // The cancelled worker stops without a result; any that came is dropped.
    open.send(())?;
    e.names_read(1, Ok(vec![Ok(FileFields::default())]));
    assert_eq!(e.exports.read.status(), Status::Idle);
    open_dialog(&mut e, s);
    frame(&mut e, &ctx, vec![]);
    open.send(())?;
    until(&mut e, &ctx, |e| e.exports.read.status() == Status::Ready);
    assert!(matches!(
        e.exports.scope.photos[0].fields.camera,
        crate::export_settings::CameraNames::Read { .. }
    ));
    Ok(())
}

/// A reader that panics: the read fails, nothing stays busy, and Export says
/// it goes on without the names' fields; the files then say what they lack.
#[test]
fn a_failed_read_is_said_and_exports_without_it() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    e.exports.read.set_reader(Arc::new(
        |_: &name_read::ToRead| -> Result<FileFields, String> { panic!("disk gone") },
    ));
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let out = dir.path().join("out");
    let mut s = settings(&out);
    s.choose_tokens(MODEL);
    // Export with Previous waits, then opens the dialog to say so.
    e.exports.unsaved_settings = true;
    e.export_previous(Some(s));
    assert!(e.exports.waiting.is_some() && e.export_modal());
    until(&mut e, &ctx, |e| e.exports.dialog);
    assert!(e.exports.waiting.is_none());
    match e.exports.read.status() {
        Status::Failed(why) => assert!(why.contains("disk gone"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(
        e.core.messages.line().contains("could not be read"),
        "{}",
        e.core.messages.line()
    );
    press_return(&mut e, &ctx);
    wait(&mut e, &ctx);
    // As Lightroom: the text around a value it lacks stays.
    assert_eq!(listing(&out), ["-a.tif"]);
    let detail = e
        .core
        .messages
        .entry_detail("Exported 1 of 1 · 1 with notes")
        .expect("the notes");
    assert!(
        detail.contains("a.dng: the camera's make and model were not read"),
        "{detail}"
    );
    Ok(())
}

/// Export with Previous with a template that needs the files waits for them in
/// a window that can cancel, then exports; one that needs nothing exports at
/// once.
#[test]
fn export_with_previous_waits_for_what_its_names_need() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let (reader, open, _read) = gated_reader();
    e.exports.read.set_reader(reader);
    e.exports.unsaved_settings = true;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let out = dir.path().join("out");
    let mut s = settings(&out);
    s.choose_tokens(MODEL);
    e.export_previous(Some(s.clone()));
    assert!(e.exports.waiting.is_some() && e.exports.queued.is_empty());
    // Cancel in the window.
    frame(&mut e, &ctx, vec![]);
    let escape = |pressed| egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut e, &ctx, vec![escape(true), escape(false)]);
    assert!(e.exports.waiting.is_none() && !e.export_modal());
    assert_eq!(e.core.messages.line(), "Export cancelled");
    open.send(())?;
    // Again, to the end.
    e.export_previous(Some(s));
    open.send(())?;
    wait_for_queue(&mut e, &ctx);
    assert_eq!(listing(&out), ["ILCE-7RM6-a.tif"]);
    // Nothing to read: at once.
    e.export_previous(Some(settings(&dir.path().join("plain"))));
    assert!(e.exports.waiting.is_none() && !e.exports.queued.is_empty());
    wait(&mut e, &ctx);
    assert_eq!(listing(&dir.path().join("plain")), ["a.tif"]);
    Ok(())
}
/// Takes events until an export was queued and has finished.
fn wait_for_queue(e: &mut Editor, ctx: &egui::Context) {
    until(e, ctx, |e| !e.exports.queued.is_empty());
    wait(e, ctx);
}

/// A photo opened without a catalog has its capture time in its file only:
/// Date - Filename waits for it, which a catalog photo doesn't.
#[test]
fn a_photo_without_a_catalog_reads_its_date_from_its_file() -> anyhow::Result<()> {
    let (_dir, mut e, ids, _ctx) = editor()?;
    let date = ExportSettings {
        naming: Some(crate::export_settings::Naming::DateFilename),
        ..Default::default()
    };
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    e.exports.scope = e.export_scope().unwrap();
    assert!(!e.names_wait(&date.name_template()));
    let mut model = ExportSettings::default();
    model.choose_tokens(MODEL);
    e.exports
        .read
        .set_reader(Arc::new(|_: &name_read::ToRead| Ok(FileFields::default())));
    assert!(
        e.names_wait(&model.name_template()),
        "a catalog photo's model"
    );
    e.exports.read.cancel();
    // Standalone.
    e.exports.scope.photos[0].id = None;
    assert!(e.names_wait(&date.name_template()));
    e.exports.read.cancel();
    // What its file gives goes in its fields.
    let mut fields = crate::export_settings::NameFields::default();
    name_read::fill(
        &mut fields,
        FileFields {
            captured: Some("2026-04-24T18:43:24.000".into()),
            info: Some(crate::metadata::PhotoInfo {
                iso: Some(100.),
                ..Default::default()
            }),
            ..Default::default()
        },
        true,
    );
    assert_eq!(fields.captured.as_deref(), Some("2026-04-24T18:43:24.000"));
    assert_eq!(fields.info.iso, Some(100.));
    Ok(())
}

/// The real reader: a DNG's make and model from its EXIF, the maker spelled
/// as RAWmakase spells it; a file with none has none.
#[test]
fn the_reader_takes_the_files_own_names() -> anyhow::Result<()> {
    let (dir, e, ids, _ctx) = editor()?;
    let dng = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let (make, model) = crate::exif::camera_names(&dng).unwrap_or_default();
    let read = name_read::read_path(&dng, true).unwrap();
    // Its info as the catalog reads it, dimensions included.
    assert!(
        read.info.as_ref().is_some_and(|i| i.dimensions.is_some()),
        "{read:?}"
    );
    assert_eq!(
        read.camera,
        crate::export_settings::CameraNames::Read {
            make: Some(crate::raw::maker_name(&make)).filter(|m| !m.is_empty()),
            model: Some(model).filter(|m| !m.is_empty()),
        }
    );
    let text = dir.path().join("note.txt");
    std::fs::write(&text, "not a photo")?;
    assert_eq!(
        name_read::read_path(&text, false).unwrap().camera,
        crate::export_settings::CameraNames::Read {
            make: None,
            model: None
        }
    );
    // A file gone is an error, not a photo without names.
    std::fs::remove_file(&text)?;
    assert!(name_read::read_path(&text, false).is_err());
    Ok(())
}

/// An X3F, which RAWmakase doesn't decode, names its export from its
/// preview's EXIF, else its property list; opened without a catalog, it
/// gets its photo info too, not "can't be read" (#671).
#[test]
fn an_x3f_names_its_export_from_its_exif_or_property_list() -> anyhow::Result<()> {
    use crate::exif::{CameraExif, Field, tag};
    use crate::export::exif::{Container, camera_raw, x3f_with_properties};
    let dir = tempfile::tempdir()?;
    let quattro = dir.path().join("SDIM4388.X3F");
    let camera = CameraExif {
        main: vec![
            Field::ascii(tag::MAKE, "SIGMA"),
            Field::ascii(tag::MODEL, "sd Quattro"),
        ],
        ..Default::default()
    };
    std::fs::write(&quattro, camera_raw(Container::X3f, camera))?;
    let sd10 = dir.path().join("RAW_SIGMA_SD10.X3F");
    std::fs::write(
        &sd10,
        x3f_with_properties(&[("CAMMANUF", "SIGMA"), ("CAMMODEL", "SIGMA SD10")]),
    )?;
    for (path, model, camera) in [
        (&quattro, "sd Quattro", "SIGMA sd Quattro"),
        (&sd10, "SIGMA SD10", "SIGMA SD10"),
    ] {
        let read = name_read::read_path(path, true).unwrap();
        assert_eq!(
            read.camera,
            crate::export_settings::CameraNames::Read {
                make: Some("Sigma".into()),
                model: Some(model.into()),
            },
            "{model}"
        );
        assert_eq!(read.info.and_then(|i| i.camera).as_deref(), Some(camera));
    }
    Ok(())
}

/// A file's own title, caption, copyright and creator: its sidecar's XMP
/// first, then its EXIF's Image Description, Copyright (the photographer's
/// part) and Artist (several people as Lightroom names them); they fill
/// only what the catalog has none of, a cleared caption staying empty.
#[test]
fn a_files_own_descriptive_text_names_what_the_catalog_lacks() -> anyhow::Result<()> {
    use crate::exif::{CameraExif, Field, tag};
    use crate::export::exif::{Container, camera_raw};
    let dir = tempfile::tempdir()?;
    let x3f = dir.path().join("SDIM0001.X3F");
    let mut copyright = b"Ann Example\0Ed Itor\0".to_vec();
    let camera = CameraExif {
        main: vec![
            Field::ascii(tag::MAKE, "SIGMA"),
            Field::ascii(tag::MODEL, "sd Quattro"),
            Field::ascii(tag::IMAGE_DESCRIPTION, "From EXIF"),
            Field::ascii(tag::ARTIST, "A One; B Two"),
            Field {
                tag: tag::COPYRIGHT,
                kind: 2,
                count: copyright.len() as u32,
                bytes: std::mem::take(&mut copyright),
            },
        ],
        exif: vec![Field::short(tag::FOCAL_LENGTH_IN_35MM, 39)],
        ..Default::default()
    };
    std::fs::write(&x3f, camera_raw(Container::X3f, camera))?;
    std::fs::write(
        dir.path().join("SDIM0001.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" dc:title="Harbour"/>
        </rdf:RDF></x:xmpmeta>"#,
    )?;
    let read = name_read::read_path(&x3f, false).unwrap();
    assert_eq!(
        read.descriptive,
        name_read::FileText {
            title: Some("Harbour".into()),
            caption: Some("From EXIF".into()),
            copyright: Some("Ann Example".into()),
            creator: Some("A One, B Two".into()),
            artist: Some("A One".into()),
        }
    );
    // A RAW container's EXIF, read for what only the file says.
    assert_eq!(read.facts.focal_35mm, Some(39));
    let mut fields = NameFields {
        caption: Some(String::new()),
        creator: Some("Catalog Person".into()),
        ..Default::default()
    };
    name_read::fill(&mut fields, read, false);
    assert_eq!(fields.title.as_deref(), Some("Harbour"));
    assert_eq!(fields.caption.as_deref(), Some(""), "cleared stays cleared");
    assert_eq!(fields.copyright.as_deref(), Some("Ann Example"));
    assert_eq!(fields.creator.as_deref(), Some("Catalog Person"));
    Ok(())
}

/// What only a file says names its photo: its software (EXIF), and its
/// IPTC headline and place names (its sidecar's XMP), as Lightroom writes
/// them; a file that says none of them names nothing by them.
#[test]
fn a_files_software_and_place_names_name_its_photo() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let tif = dir.path().join("a.tif");
    // A little-endian TIFF whose one directory holds Software.
    let software = b"ProbeSoft 1.2\0";
    let mut t = b"II*\0\x08\0\0\0\x01\0".to_vec();
    t.extend(0x0131u16.to_le_bytes());
    t.extend(2u16.to_le_bytes());
    t.extend((software.len() as u32).to_le_bytes());
    t.extend(26u32.to_le_bytes());
    t.extend([0; 4]);
    t.extend(software);
    std::fs::write(&tif, t)?;
    std::fs::write(
        dir.path().join("a.tif.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
          xmlns:Iptc4xmpCore="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"
          photoshop:Headline="Probe Headline" photoshop:City="Probe City"
          photoshop:State="Probe State" photoshop:Country="Probe Country"
          Iptc4xmpCore:Location="Probe Place"/>
        </rdf:RDF></x:xmpmeta>"#,
    )?;
    let read = name_read::read_path(&tif, false).unwrap();
    let mut fields = NameFields::default();
    name_read::fill(&mut fields, read, false);
    let template = crate::export_settings::TokenTemplate::parse(
        "{{com.adobe.software}}|{{com.adobe.headline}}|{{com.adobe.city}}|{{com.adobe.state}}|{{com.adobe.country}}|{{com.adobe.location}}",
    );
    let at = NameContext {
        index: 0,
        total: 1,
        fields: &fields,
    };
    assert_eq!(
        template.stem(&tif, &at, "", 1).0,
        "ProbeSoft 1.2-Probe Headline-Probe City-Probe State-Probe Country-Probe Place"
    );
    let bare = dir.path().join("b.txt");
    std::fs::write(&bare, "not a photo")?;
    let read = name_read::read_path(&bare, false).unwrap();
    assert_eq!(read.facts, Default::default());
    Ok(())
}

/// A title only the photo's sidecar has names its export: the Example waits
/// for the file, then has it.
#[test]
fn a_title_only_the_file_has_names_the_export() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let source = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    std::fs::write(
        source.with_extension("xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" dc:title="Harbour"/>
        </rdf:RDF></x:xmpmeta>"#,
    )?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let mut s = settings(&dir.path().join("out"));
    s.choose_tokens("{{com.adobe.title}}");
    open_dialog(&mut e, s);
    frame(&mut e, &ctx, vec![]);
    assert!(matches!(e.exports.read.status(), Status::Reading { .. }));
    until(&mut e, &ctx, |e| e.exports.read.status() == Status::Ready);
    let photo = &e.exports.scope.photos[0];
    let at = NameContext {
        index: 0,
        total: 1,
        fields: &photo.fields,
    };
    assert_eq!(
        e.exports.draft.file_name_for(&photo.source, &at).0,
        "Harbour.tif"
    );
    Ok(())
}

/// Return belongs to the Filename Template Editor while it is open over the
/// dialog: it is Done, keeping the template, and nothing is exported. With a
/// mistake in the template it does nothing, and never types a line break.
#[test]
fn return_in_the_template_editor_is_done_and_does_not_export() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    open_dialog(&mut e, settings(&dir.path().join("out")));
    let mut wrong = name_editor::NameEditor::new(MODEL, Preset::Custom);
    wrong.text.push('{');
    let typed = wrong.text.clone();
    e.exports.name_editor = Some(wrong);
    // Typing in the text, as when Return is pressed in the app.
    frame(&mut e, &ctx, vec![]);
    ctx.memory_mut(|m| m.request_focus(name_editor::text_id()));
    frame(&mut e, &ctx, vec![]);
    assert!(ctx.memory(|m| m.has_focus(name_editor::text_id())));
    press_return(&mut e, &ctx);
    assert_eq!(
        e.exports.name_editor.as_ref().map(|n| &n.text),
        Some(&typed)
    );
    assert_eq!(e.exports.draft.custom_tokens(), None);
    e.exports.name_editor = Some(name_editor::NameEditor::new(MODEL, Preset::Custom));
    press_return(&mut e, &ctx);
    assert!(e.exports.name_editor.is_none());
    assert_eq!(e.exports.draft.custom_tokens(), Some(MODEL));
    assert!(e.exports.dialog && e.exports.queued.is_empty());
    Ok(())
}

/// A line break never gets into the template: pasted or typed, it is
/// dropped before the text takes it, so what is typed next lands at the
/// cursor.
#[test]
fn line_breaks_never_get_into_the_template() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    open_dialog(&mut e, settings(&dir.path().join("out")));
    let mut typing = name_editor::NameEditor::new("abcd", Preset::Custom);
    typing.text = "abcd".into();
    e.exports.name_editor = Some(typing);
    frame(&mut e, &ctx, vec![]);
    ctx.memory_mut(|m| m.request_focus(name_editor::text_id()));
    frame(&mut e, &ctx, vec![]);
    let mut state = egui::TextEdit::load_state(&ctx, name_editor::text_id()).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(2),
        )));
    state.store(&ctx, name_editor::text_id());
    frame(&mut e, &ctx, vec![egui::Event::Paste("X\r\nY\n".into())]);
    frame(&mut e, &ctx, vec![egui::Event::Text("Z".into())]);
    frame(&mut e, &ctx, vec![egui::Event::Text("V\nW".into())]);
    frame(&mut e, &ctx, vec![egui::Event::Text("U".into())]);
    assert_eq!(
        e.exports.name_editor.as_ref().map(|n| n.text.as_str()),
        Some("abXYZVWUcd")
    );
    // An input method's text, while composed and once committed.
    let mut state = egui::TextEdit::load_state(&ctx, name_editor::text_id()).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(2),
        )));
    state.store(&ctx, name_editor::text_id());
    let composed = |e: &Editor| e.exports.name_editor.as_ref().map(|n| n.text.clone());
    frame(
        &mut e,
        &ctx,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "日\n本".into(),
            active_range_chars: Some(2..3),
        })],
    );
    assert_eq!(composed(&e).as_deref(), Some("ab日本XYZVWUcd"));
    frame(
        &mut e,
        &ctx,
        vec![egui::Event::Ime(egui::ImeEvent::Commit("日\r\n本".into()))],
    );
    assert_eq!(composed(&e).as_deref(), Some("ab日本XYZVWUcd"));
    Ok(())
}

/// Escape closes one window at a time: the Filename Template Editor first,
/// dropping its template, also while its text is being typed in, and then
/// the dialog.
#[test]
fn escape_closes_the_template_editor_then_the_dialog() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    open_dialog(&mut e, settings(&dir.path().join("out")));
    frame(&mut e, &ctx, vec![]);
    e.exports.name_editor = Some(name_editor::NameEditor::new(MODEL, Preset::Custom));
    frame(&mut e, &ctx, vec![]);
    ctx.memory_mut(|m| m.request_focus(name_editor::text_id()));
    frame(&mut e, &ctx, vec![]);
    assert!(ctx.memory(|m| m.has_focus(name_editor::text_id())));
    press(&mut e, &ctx, egui::Key::Escape);
    assert!(e.exports.name_editor.is_none());
    assert!(e.exports.dialog);
    assert_eq!(e.exports.draft.custom_tokens(), None);
    press(&mut e, &ctx, egui::Key::Escape);
    assert!(!e.exports.dialog);
    // Escape as the editor opens from the dialog never closes the dialog
    // under it.
    open_dialog(&mut e, settings(&dir.path().join("out")));
    frame(&mut e, &ctx, vec![]);
    e.exports.name_editor = Some(name_editor::NameEditor::new(MODEL, Preset::Custom));
    press(&mut e, &ctx, egui::Key::Escape);
    assert!(e.exports.dialog);
    press(&mut e, &ctx, egui::Key::Escape);
    assert!(e.exports.name_editor.is_none());
    assert!(e.exports.dialog && e.exports.queued.is_empty());
    Ok(())
}

/// A file that can't be read fails the read (Export says it goes on without
/// it); what the others gave is used.
#[test]
fn a_file_that_cant_be_read_fails_the_read_and_keeps_the_others() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    e.exports
        .read
        .set_reader(Arc::new(|photo: &name_read::ToRead| {
            if photo.path.ends_with("b.dng") {
                return Err("b.dng can't be read".into());
            }
            Ok(FileFields {
                camera: crate::export_settings::CameraNames::Read {
                    make: None,
                    model: Some("X100".into()),
                },
                ..Default::default()
            })
        }));
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(ids[0]));
    library.select_range_to(ids[1]);
    let mut s = settings(&dir.path().join("out"));
    s.choose_tokens(MODEL);
    open_dialog(&mut e, s);
    frame(&mut e, &ctx, vec![]);
    until(&mut e, &ctx, |e| {
        matches!(e.exports.read.status(), Status::Failed(_))
    });
    assert_eq!(
        e.exports.read.status(),
        Status::Failed("b.dng can't be read".into())
    );
    let fields: Vec<_> = e
        .exports
        .scope
        .photos
        .iter()
        .map(|p| p.fields.camera.clone())
        .collect();
    assert_eq!(
        fields,
        [
            crate::export_settings::CameraNames::Read {
                make: None,
                model: Some("X100".into())
            },
            crate::export_settings::CameraNames::NotRead,
        ]
    );
    press_return(&mut e, &ctx);
    wait(&mut e, &ctx);
    assert_eq!(listing(&dir.path().join("out")), ["-b.tif", "X100-a.tif"]);
    Ok(())
}

/// The editor's Preset menu: Save Current Settings as New Preset… asks a
/// name and saves the template under it, which Rename To then lists and
/// shows; Update Preset gives it the template as edited; Delete preset…
/// asks, deletes it, and leaves the template as it was, a preset of none.
/// What the dialog chose keeps its tokens whatever happens to the preset.
#[test]
fn templates_are_saved_updated_and_deleted_from_the_editor() -> anyhow::Result<()> {
    use crate::app::export::naming::presets::{Action, Library};
    use crate::export_settings::SavedTemplates;
    let (dir, mut e, ids, ctx) = editor()?;
    let file = dir.path().join("filename_templates.json");
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    open_dialog(&mut e, settings(&dir.path().join("out")));
    e.exports.saved = Library(SavedTemplates::load_from(&file));
    e.exports.name_editor = Some(name_editor::NameEditor::new(MODEL, Preset::Custom));
    frame(&mut e, &ctx, vec![]);
    frame(&mut e, &ctx, vec![]);
    let act = |e: &mut Editor, action| {
        let editor = e.exports.name_editor.as_mut().unwrap();
        let tokens = editor.parsed().ok().map(|t| t.to_lightroom());
        editor
            .presets
            .act(action, tokens.as_deref(), &mut e.exports.saved);
    };
    act(&mut e, Action::New);
    frame(&mut e, &ctx, vec![]);
    frame(&mut e, &ctx, vec![]);
    // The name is typed over "Untitled Preset"; Return creates it, and
    // leaves the editor open.
    frame(&mut e, &ctx, vec![egui::Event::Text("Cameras".into())]);
    press_return(&mut e, &ctx);
    let saved = SavedTemplates::load_from(&file).map_err(anyhow::Error::msg)?;
    assert_eq!(
        saved.get("Cameras").map(|t| t.tokens).as_deref(),
        Some(MODEL)
    );
    let editor = e.exports.name_editor.as_ref().expect("still open");
    assert_eq!(editor.presets.preset(), &Preset::Saved("Cameras".into()));
    // Edited, then updated.
    e.exports
        .name_editor
        .as_mut()
        .unwrap()
        .text
        .push_str("-{Hour}");
    act(&mut e, Action::Update);
    let edited = format!("{MODEL}-{{{{date_Hour}}}}");
    let saved = SavedTemplates::load_from(&file).map_err(anyhow::Error::msg)?;
    assert_eq!(saved.get("Cameras").map(|t| t.tokens), Some(edited.clone()));
    // Done: Rename To shows it by its name.
    press_return(&mut e, &ctx);
    assert!(e.exports.name_editor.is_none());
    assert_eq!(e.exports.draft.custom_tokens(), Some(edited.as_str()));
    let shown = Preset::of(
        e.exports.draft.naming(),
        e.exports.draft.custom_tokens(),
        &e.exports.saved,
    );
    assert_eq!(shown, Preset::Saved("Cameras".into()));
    // Deleted from the editor opened on it: the dialog keeps the tokens.
    e.exports.name_editor = Some(name_editor::NameEditor::new(&edited, shown));
    frame(&mut e, &ctx, vec![]);
    frame(&mut e, &ctx, vec![]);
    act(&mut e, Action::Delete);
    frame(&mut e, &ctx, vec![]);
    frame(&mut e, &ctx, vec![]);
    press_return(&mut e, &ctx);
    let editor = e.exports.name_editor.as_ref().expect("still open");
    assert_eq!(editor.presets.preset(), &Preset::Custom);
    let saved = SavedTemplates::load_from(&file).map_err(anyhow::Error::msg)?;
    assert!(saved.list().is_empty());
    assert_eq!(e.exports.draft.custom_tokens(), Some(edited.as_str()));
    Ok(())
}

/// Escape drops the Preset menu's question first, saving nothing, then the
/// editor, then the dialog.
#[test]
fn escape_closes_the_presets_question_then_the_editor() -> anyhow::Result<()> {
    use crate::app::export::naming::presets::{Action, Library};
    use crate::export_settings::SavedTemplates;
    let (dir, mut e, ids, ctx) = editor()?;
    let file = dir.path().join("filename_templates.json");
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    open_dialog(&mut e, settings(&dir.path().join("out")));
    e.exports.saved = Library(SavedTemplates::load_from(&file));
    e.exports.name_editor = Some(name_editor::NameEditor::new(MODEL, Preset::Custom));
    frame(&mut e, &ctx, vec![]);
    frame(&mut e, &ctx, vec![]);
    let editor = e.exports.name_editor.as_mut().unwrap();
    editor
        .presets
        .act(Action::New, Some(MODEL), &mut e.exports.saved);
    frame(&mut e, &ctx, vec![]);
    frame(&mut e, &ctx, vec![]);
    press(&mut e, &ctx, egui::Key::Escape);
    let editor = e.exports.name_editor.as_ref().expect("the editor stays");
    assert!(!editor.presets.asking());
    assert!(!file.exists());
    press(&mut e, &ctx, egui::Key::Escape);
    assert!(e.exports.name_editor.is_none());
    assert!(e.exports.dialog);
    Ok(())
}

/// The Metadata section is as tall whichever Include is chosen, so the sections below
/// it don't move as the choice changes.
#[test]
fn the_export_sections_keep_their_height_whatever_metadata_is_included() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let mut height = |include| {
        e.exports.draft.include = include;
        let mut height = 0.;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            egui::Area::new(egui::Id::new("sections"))
                .fixed_pos(egui::Pos2::ZERO)
                .show(ui.ctx(), |ui| {
                    ui.set_width(668.);
                    let fields = Default::default();
                    let at = NameContext {
                        index: 0,
                        total: 1,
                        fields: &fields,
                    };
                    e.export_sections(ui, std::path::Path::new(""), &at, None);
                    height = ui.min_rect().height();
                });
        });
        output.textures_delta.clear();
        height
    };
    let custom = height(crate::export_settings::Include::Custom);
    for include in crate::export_settings::Include::ALL {
        assert_eq!(height(include), custom, "{include:?}");
    }
}

/// Export and the windows it opens, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): the dialog as it opens, all its sections at
/// once with a TIFF's HDR rows and a watermark on, the watermark editor's
/// text options and the Filename Template Editor.
#[test]
fn shots_of_export() {
    fn draft(e: &mut Editor) {
        e.exports.draft = ExportSettings {
            destination: Destination::Folder,
            folder: Some("/Users/someone/Pictures/Exports".into()),
            format: Format::Tiff,
            watermark: true,
            ..Default::default()
        };
        e.exports.draft.choose_hdr(Some(Default::default()));
    }
    crate::app::ui::shots::shot(
        "export-dialog",
        egui::vec2(960., 760.),
        |e, _| {
            draft(e);
            e.exports.dialog = true;
        },
        |e, ctx| e.export_windows(ctx),
    );
    // The presets' pane: listed, one active and modified with two checked,
    // an unchecked tab active while another is checked, and Save As naming.
    let folder = tempfile::tempdir().unwrap();
    let presets = folder.path().join("Export Presets");
    for (name, mode) in [
        ("export-presets", "dirty-batch"),
        ("export-presets-excluded", "excluded"),
        ("export-presets-none", "none"),
        ("export-presets-add", "adding"),
    ] {
        let presets = presets.clone();
        crate::app::ui::shots::shot(
            name,
            egui::vec2(960., 760.),
            move |e, _| {
                draft(e);
                e.exports.presets.open(presets.clone());
                for preset in [
                    "Full size TIFF",
                    "Web 2048",
                    "A contact sheet for the client, small",
                ] {
                    e.exports
                        .presets
                        .save(preset, &e.exports.draft.clone())
                        .unwrap();
                }
                match mode {
                    "dirty-batch" => {
                        e.exports
                            .presets
                            .switch_to(
                                presets::TabId::Preset("Web 2048".into()),
                                &mut e.exports.draft,
                            )
                            .unwrap();
                        e.exports.draft.quality = 82;
                        e.exports.presets.ticked = [
                            presets::TabId::Preset("Full size TIFF".into()),
                            presets::TabId::Preset("Web 2048".into()),
                        ]
                        .into();
                    }
                    "excluded" => {
                        e.exports.presets.ticked =
                            [presets::TabId::Preset("Full size TIFF".into())].into();
                    }
                    "none" => e.exports.presets.ticked.clear(),
                    "adding" => {
                        e.exports
                            .presets
                            .switch_to(
                                presets::TabId::Preset("Web 2048".into()),
                                &mut e.exports.draft,
                            )
                            .unwrap();
                        e.exports.presets.naming = Some("Instagram".into());
                    }
                    _ => {}
                }
                e.exports.dialog = true;
            },
            |e, ctx| e.export_windows(ctx),
        );
    }
    crate::app::ui::shots::shot(
        "export-sections",
        egui::vec2(700., 1280.),
        |e, _| draft(e),
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 668., |ui| {
                let fields = Default::default();
                let at = NameContext {
                    index: 0,
                    total: 1,
                    fields: &fields,
                };
                e.export_sections(ui, std::path::Path::new(""), &at, None);
            });
        },
    );
    // A JPEG's File Settings, the size limit off and on.
    for (name, limit_size) in [
        ("export-jpeg-quality", false),
        ("export-jpeg-size-limit", true),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(700., 1100.),
            |e, _| {
                e.exports.draft = ExportSettings {
                    limit_size,
                    ..Default::default()
                };
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 668., |ui| {
                    let fields = Default::default();
                    let at = NameContext {
                        index: 0,
                        total: 1,
                        fields: &fields,
                    };
                    e.export_sections(ui, std::path::Path::new(""), &at, None);
                });
            },
        );
    }
    crate::app::ui::shots::shot(
        "export-watermark-editor",
        egui::vec2(900., 760.),
        |e, ctx| {
            draft(e);
            e.exports.dialog = true;
            e.exports.watermark_editor = Some(super::watermark_editor::WatermarkEditor::new(
                Default::default(),
                e.watermarks(),
                ctx,
            ));
        },
        |e, ctx| e.export_windows(ctx),
    );
    crate::app::ui::shots::shot(
        "export-filename-template-editor",
        egui::vec2(900., 760.),
        |e, _| {
            draft(e);
            e.exports.dialog = true;
            e.exports.name_editor = Some(name_editor::NameEditor::new(MODEL, Preset::Custom));
        },
        |e, ctx| e.export_windows(ctx),
    );
    // Send To: a destination chosen, one that can't take files now, and one
    // whose extension is gone.
    let offered = [
        crate::app::extensions::Destination {
            key: "dev.jane.gallery/web".into(),
            name: "Web Gallery".into(),
            unavailable: None,
            options: Vec::new(),
        },
        crate::app::extensions::Destination {
            key: "dev.jane.lab/print".into(),
            name: "Print Lab".into(),
            unavailable: Some("Print Lab stopped working".into()),
            options: Vec::new(),
        },
    ];
    for (name, chosen) in [
        ("export-send-to", Some("dev.jane.gallery/web")),
        ("export-send-to-unavailable", Some("dev.jane.lab/print")),
        ("export-send-to-missing", Some("dev.jane.gone/web")),
        ("export-send-to-nowhere", None),
    ] {
        let mut send_to = chosen.map(str::to_string);
        crate::app::ui::shots::shot(
            name,
            egui::vec2(700., 120.),
            |_, _| {},
            |_, ctx| {
                crate::app::ui::shots::panel(ctx, 668., |ui| {
                    ui.horizontal(|ui| {
                        crate::app::ui::widgets::form_row(ui, "After Export", |ui| {
                            ui.label("Do Nothing");
                        });
                    });
                    super::dialog::send_to_row(ui, &mut send_to, &offered);
                });
            },
        );
    }
}

#[test]
fn shots_of_sdr_rendition_export() {
    use crate::color::hdr_output::{HdrGamut, HdrOutput};
    use crate::model::hdr::SdrRenditionMode;
    let later = ExportSettings::from_value(serde_json::json!({
        "sdr_rendition": "FutureMode"
    }))
    .unwrap();
    let cases: [(&str, SdrRenditionMode, ExportSettings); 6] = [
        (
            "export-sdr-rendition-pref",
            SdrRenditionMode::HdrOff,
            ExportSettings::default(),
        ),
        (
            "export-sdr-rendition-pref-camera-raw",
            SdrRenditionMode::CameraRaw,
            ExportSettings::default(),
        ),
        (
            "export-sdr-rendition-camera-raw",
            SdrRenditionMode::HdrOff,
            ExportSettings {
                sdr_rendition: Some(SdrRenditionMode::CameraRaw),
                ..Default::default()
            },
        ),
        (
            "export-sdr-rendition-gain-map",
            SdrRenditionMode::HdrOff,
            ExportSettings {
                format: Format::Jpeg,
                hdr: Some(HdrOutput {
                    gamut: HdrGamut::Rec709,
                    gain_map: true,
                    ..Default::default()
                }),
                sdr_rendition: Some(SdrRenditionMode::CameraRaw),
                ..Default::default()
            },
        ),
        (
            "export-sdr-rendition-hdr-pixels",
            SdrRenditionMode::CameraRaw,
            ExportSettings {
                format: Format::Tiff,
                hdr: Some(HdrOutput::default()),
                ..Default::default()
            },
        ),
        (
            "export-sdr-rendition-later",
            SdrRenditionMode::HdrOff,
            later,
        ),
    ];
    for (name, pref, settings) in cases {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(612., 1280.),
            move |e, _| {
                e.core.session.sdr_rendition = pref;
                e.exports.draft = settings;
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 580., |ui| {
                    let fields = Default::default();
                    let at = NameContext {
                        index: 0,
                        total: 1,
                        fields: &fields,
                    };
                    e.export_sections(ui, std::path::Path::new(""), &at, None);
                });
            },
        );
    }
}

#[test]
fn sdr_rendition_dropdown_aligns_with_color_space() {
    const PANE_WIDTH: f32 = 580.;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.exports.draft = ExportSettings::default();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(PANE_WIDTH, 1280.),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let fields = Default::default();
            let at = NameContext {
                index: 0,
                total: 1,
                fields: &fields,
            };
            editor.export_sections(ui, std::path::Path::new(""), &at, None);
        });
    });
    out.textures_delta.clear();
    let update = out.platform_output.accesskit_update.expect("accesskit");
    let find = |label: &str| {
        update
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(label))
                    .then(|| node.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("node {label:?} not found"))
    };
    let space = find("Color Space");
    let rendition = find("SDR Rendition");
    assert!(
        (space.x0 - rendition.x0).abs() < 1.0,
        "left edges should align: space={}, rendition={}",
        space.x0,
        rendition.x0
    );
    assert!(
        ((space.x1 - space.x0) - (rendition.x1 - rendition.x0)).abs() < 1.0,
        "dropdown widths should match: space={}, rendition={}",
        space.x1 - space.x0,
        rendition.x1 - rendition.x0
    );
    assert!(
        ((space.y1 - space.y0) - (rendition.y1 - rendition.y0)).abs() < 1.0,
        "dropdown heights should match: space={}, rendition={}",
        space.y1 - space.y0,
        rendition.y1 - rendition.y0
    );
    assert!(
        rendition.y0 > space.y1,
        "SDR Rendition should sit below Color Space"
    );
}

#[test]
fn shots_of_output_sharpening() {
    use crate::export_settings::{OutputSharpening, SharpenAmount, SharpenMedia};
    let cases: [(&str, ExportSettings); 5] = [
        ("export-sharpen-off", ExportSettings::default()),
        (
            "export-sharpen-screen",
            ExportSettings {
                resize: true,
                fit: crate::export_settings::Fit::long_edge(2048),
                output_sharpening: OutputSharpening {
                    enabled: true,
                    media: SharpenMedia::Screen,
                    amount: SharpenAmount::Standard,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
        (
            "export-sharpen-print",
            ExportSettings {
                ppi: 300,
                output_sharpening: OutputSharpening {
                    enabled: true,
                    media: SharpenMedia::MattePaper,
                    amount: SharpenAmount::High,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
        (
            "export-sharpen-custom",
            ExportSettings {
                resize: true,
                fit: crate::export_settings::Fit::long_edge(2048),
                output_sharpening: OutputSharpening {
                    enabled: true,
                    media: SharpenMedia::Custom,
                    custom_amount: 60.0,
                    custom_radius: 0.6,
                    custom_threshold: 2.0,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
        (
            "export-sharpen-hdr",
            ExportSettings {
                format: Format::Tiff,
                hdr: Some(Default::default()),
                output_sharpening: OutputSharpening {
                    enabled: true,
                    media: SharpenMedia::Screen,
                    amount: SharpenAmount::Standard,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
    ];
    for (name, settings) in cases {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(612., 1280.),
            move |e, _| {
                e.exports.draft = settings;
            },
            |e, ctx| {
                // Match the real Export dialog's settings-pane width (~580 px inside
                // the 880 px modal after the 220 px presets rail and scrollbar).
                crate::app::ui::shots::panel(ctx, 580., |ui| {
                    let fields = Default::default();
                    let at = NameContext {
                        index: 0,
                        total: 1,
                        fields: &fields,
                    };
                    e.export_sections(ui, std::path::Path::new(""), &at, None);
                });
            },
        );
    }
}

#[test]
fn output_sharpening_controls_share_row_alignment() {
    use crate::export_settings::{OutputSharpening, SharpenMedia};
    // Use the real Export dialog's settings-pane width (~580 px) so any
    // horizontal overflow is caught deterministically.
    const PANE_WIDTH: f32 = 580.;
    let bounds_for = |settings: ExportSettings, label: &str| {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.exports.draft = settings;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(PANE_WIDTH, 1280.),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let fields = Default::default();
                let at = NameContext {
                    index: 0,
                    total: 1,
                    fields: &fields,
                };
                editor.export_sections(ui, std::path::Path::new(""), &at, None);
            });
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("accesskit");
        update
            .nodes
            .into_iter()
            .find_map(|(_, node)| {
                (node.label() == Some(label))
                    .then(|| node.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("node {label:?} not found"))
    };

    // Screen mode: media and amount dropdowns share one horizontal row.
    let screen = ExportSettings {
        output_sharpening: OutputSharpening {
            enabled: true,
            media: SharpenMedia::Screen,
            ..Default::default()
        },
        ..Default::default()
    };
    let media = bounds_for(screen.clone(), "Sharpen For");
    let amount = bounds_for(screen, "Sharpening Amount");
    let media_mid = (media.y0 + media.y1) * 0.5;
    let amount_mid = (amount.y0 + amount.y1) * 0.5;
    assert!(
        (media_mid - amount_mid).abs() < 2.0,
        "media ({media_mid}) and amount ({amount_mid}) should align on one row"
    );
    assert!(
        media.x1 < amount.x0,
        "amount should sit to the right of media"
    );
    assert!(
        amount.x1 <= PANE_WIDTH as f64,
        "amount right edge ({}) must fit inside the {PANE_WIDTH}px settings pane",
        amount.x1
    );

    // Custom mode: Amount, Radius, and Threshold share one horizontal row in order.
    let custom = ExportSettings {
        output_sharpening: OutputSharpening {
            enabled: true,
            media: SharpenMedia::Custom,
            ..Default::default()
        },
        ..Default::default()
    };
    let c_amt = bounds_for(custom.clone(), "Custom Sharpening Amount");
    let c_rad = bounds_for(custom.clone(), "Custom Sharpening Radius");
    let c_thr = bounds_for(custom, "Custom Sharpening Threshold");
    let mid = |b: egui::accesskit::Rect| (b.y0 + b.y1) * 0.5;
    assert!((mid(c_amt) - mid(c_rad)).abs() < 2.0);
    assert!((mid(c_rad) - mid(c_thr)).abs() < 2.0);
    assert!(c_amt.x1 < c_rad.x0 && c_rad.x1 < c_thr.x0);
    assert!(
        c_thr.x1 <= PANE_WIDTH as f64,
        "threshold right edge ({}) must fit inside the {PANE_WIDTH}px settings pane",
        c_thr.x1
    );
}

/// Image Sizing in each state people meet, at the real settings-pane width.
#[test]
fn shots_of_image_sizing() {
    use crate::export_settings::{Fit, FitMode, ResolutionUnit, SizeUnit};
    let with = |fit: Fit| ExportSettings {
        resize: true,
        fit,
        ..Default::default()
    };
    let later = ExportSettings::from_value(serde_json::json!({
        "resize": true, "long_edge": 2048, "fit": {"mode": "Fill", "over": 2048}
    }))
    .unwrap();
    let cases: [(&str, ExportSettings); 8] = [
        ("export-size-off", ExportSettings::default()),
        ("export-size-long-edge", with(Fit::long_edge(2048))),
        (
            "export-size-dimensions",
            with(Fit {
                mode: FitMode::Dimensions,
                width: 1080.,
                height: 1350.,
                ..Fit::default()
            }),
        ),
        (
            "export-size-print-cm",
            ExportSettings {
                ppi: 300,
                resolution_unit: ResolutionUnit::PerCentimeter,
                ..with(Fit {
                    mode: FitMode::WidthHeight,
                    unit: SizeUnit::Centimeters,
                    width: 29.7,
                    height: 21.,
                    ..Fit::default()
                })
            },
        ),
        (
            "export-size-megapixels",
            with(Fit {
                mode: FitMode::Megapixels,
                megapixels: 12.,
                ..Fit::default()
            }),
        ),
        (
            "export-size-percentage",
            with(Fit {
                mode: FitMode::Percentage,
                percent: 50.,
                ..Fit::default()
            }),
        ),
        (
            "export-size-too-big",
            ExportSettings {
                ppi: 600,
                ..with(Fit {
                    mode: FitMode::LongEdge,
                    unit: SizeUnit::Inches,
                    long_edge: 60.,
                    ..Fit::default()
                })
            },
        ),
        ("export-size-later", later),
    ];
    for (name, settings) in cases {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(612., 900.),
            move |e, _| {
                e.exports.draft = settings;
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 580., |ui| {
                    let fields = Default::default();
                    let at = NameContext {
                        index: 0,
                        total: 1,
                        fields: &fields,
                    };
                    e.export_sections(ui, std::path::Path::new(""), &at, None);
                });
            },
        );
    }
}

/// Bounds of the AccessKit node labelled `label` in the Export dialog's
/// settings, drawn `width` wide with `settings`.
fn export_node_bounds(settings: ExportSettings, width: f32, label: &str) -> egui::accesskit::Rect {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.exports.draft = settings;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, 1280.),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let fields = Default::default();
            let at = NameContext {
                index: 0,
                total: 1,
                fields: &fields,
            };
            editor.export_sections(ui, std::path::Path::new(""), &at, None);
        });
    });
    out.textures_delta.clear();
    let update = out.platform_output.accesskit_update.expect("accesskit");
    update
        .nodes
        .into_iter()
        .find_map(|(_, node)| {
            (node.label() == Some(label))
                .then(|| node.bounds())
                .flatten()
        })
        .unwrap_or_else(|| panic!("node {label:?} not found"))
}

/// Drawing Image Sizing never changes what it shows: round 3 of review found
/// 1 ppi shown per cm as 0, clamped to 1 and written back as 3 ppi.
#[test]
fn drawing_resolution_in_another_unit_keeps_the_resolution() {
    use crate::export_settings::{Fit, ResolutionUnit, SizeUnit};
    for (ppi, unit) in [
        (1, ResolutionUnit::PerCentimeter),
        (2, ResolutionUnit::PerCentimeter),
        (240, ResolutionUnit::PerCentimeter),
        (10_000, ResolutionUnit::PerCentimeter),
        (1, ResolutionUnit::PerInch),
    ] {
        let settings = ExportSettings {
            resize: true,
            ppi,
            resolution_unit: unit,
            fit: Fit {
                unit: SizeUnit::Inches,
                long_edge: 10.,
                ..Fit::default()
            },
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.exports.draft = settings.clone();
        for _ in 0..3 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let fields = Default::default();
                    let at = NameContext {
                        index: 0,
                        total: 1,
                        fields: &fields,
                    };
                    editor.export_sections(ui, std::path::Path::new(""), &at, None);
                });
            });
            out.textures_delta.clear();
        }
        assert_eq!(editor.exports.draft.ppi, ppi, "{unit:?}");
        assert_eq!(editor.exports.draft.fit, settings.fit, "{unit:?}");
    }
}

#[test]
fn image_sizing_controls_share_rows_and_fit_the_pane() {
    use crate::export_settings::{Fit, FitMode, SizeUnit};
    const PANE_WIDTH: f32 = 580.;
    let mid = |b: egui::accesskit::Rect| (b.y0 + b.y1) * 0.5;
    let dimensions = ExportSettings {
        resize: true,
        fit: Fit {
            mode: FitMode::Dimensions,
            unit: SizeUnit::Centimeters,
            width: 29.7,
            height: 21.,
            ..Fit::default()
        },
        ..Default::default()
    };
    let at = |label| export_node_bounds(dimensions.clone(), PANE_WIDTH, label);
    let (mode, w, h, unit) = (
        at("Resize to Fit"),
        at("Width"),
        at("Height"),
        at("Size Unit"),
    );
    // The size sits on its own row under the mode, its fields and unit in order.
    assert!(mid(w) > mode.y1, "size row below the mode");
    assert!((mid(w) - mid(h)).abs() < 2. && (mid(h) - mid(unit)).abs() < 2.);
    assert!(w.x1 < h.x0 && h.x1 < unit.x0);
    assert!(unit.x1 <= PANE_WIDTH as f64, "unit ends at {}", unit.x1);
    let (res, res_unit) = (at("Resolution"), at("Resolution Unit"));
    // The size row starts at the form's column, only its "W" before the field.
    assert!(
        w.x0 > res.x0 && w.x0 - res.x0 < 40.,
        "{} vs {}",
        w.x0,
        res.x0
    );
    assert!((mid(res) - mid(res_unit)).abs() < 2.);
    assert!(res_unit.x1 <= PANE_WIDTH as f64);
    // Fields as tall as the menus beside them.
    assert!(((w.y1 - w.y0) - (unit.y1 - unit.y0)).abs() < 2.);
}

/// The Send To row with a web gallery's options under it, as the Export
/// dialog draws them, for `RAWMAKASE_UI_SHOTS`.
#[test]
fn shots_of_send_to_options() {
    let manifest = rawmakase_extensions::Manifest::parse(
        r#"
[extension]
id = "dev.jane.gallery"
name = "Gallery"
version = "1.0.0"
rawmakase = ">=0.1"
api = 4
[program]
path = "bin/gallery"
[[export-destination]]
id = "web"
name = "Web Gallery"
[[export-destination.option]]
id = "title"
name = "Title"
help = "Empty: the folder's name"
control = "text"
default = ""
[[export-destination.option]]
id = "author"
name = "Author"
control = "text"
default = ""
[[export-destination.option]]
id = "layout"
name = "Layout"
control = { segmented = ["Grid", "Rows", "Masonry"] }
default = "Grid"
[[export-destination.option]]
id = "columns"
name = "Columns"
control = { number = [1, 6] }
default = 3
visible-when = { setting = "layout", equals = "Grid" }
[[export-destination.option]]
id = "theme"
name = "Theme"
control = { choice = ["Light", "Dark"] }
default = "Light"
[[export-destination.option]]
id = "captions"
name = "Captions"
control = "toggle"
default = true
"#,
    )
    .unwrap();
    let declared = &manifest.export_destinations[0];
    let destination = crate::app::extensions::Destination {
        key: "dev.jane.gallery/web".into(),
        name: declared.name.clone(),
        unavailable: None,
        options: declared.options.clone(),
    };
    let offered = [destination.clone()];
    crate::app::ui::shots::shot(
        "export-send-to-options",
        egui::vec2(700., 330.),
        |e, _| {
            e.exports.draft.send_to = Some(destination.key.clone());
            e.exports.draft.send_to_options.insert(
                destination.key.clone(),
                [("title".to_string(), serde_json::json!("Ola & Tomek"))].into(),
            );
        },
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 668., |ui| {
                super::dialog::send_to_row(ui, &mut e.exports.draft.send_to, &offered);
                e.send_to_options(ui, &destination);
            });
        },
    );
}

/// The test-only export destinations' program, when this binary is started
/// as it; a test that does nothing otherwise.
const DESTINATIONS: &str = "RAWMAKASE_EXAMPLE_DESTINATIONS";

#[test]
fn destinations_program() {
    if std::env::var_os(DESTINATIONS).is_none() {
        return;
    }
    let code = i32::from(rawmakase_example::destinations::extension().run().is_err());
    std::process::exit(code);
}

/// Loads the test-only `dev.rawmakase.destinations` extension from a
/// developer folder in `dir`, its program this test binary started again.
fn load_destinations(e: &mut Editor, dir: &std::path::Path) {
    use rawmakase_extensions::session::Launch;
    let folder = dir.join("destinations");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(
        folder.join(rawmakase_extensions::protocol::manifest::FILE),
        include_str!("../../../extensions/example/destinations/rawmakase-extension.toml"),
    )
    .unwrap();
    let data = dir.join("data");
    rawmakase_extensions::store::Store::new(&data)
        .add_developer(&folder)
        .unwrap();
    let program = Launch {
        program: std::env::current_exe().expect("the test binary"),
        args: [
            "app::export::tests::destinations_program",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ]
        .map(Into::into)
        .to_vec(),
        dir: std::path::PathBuf::new(),
        env: vec![(DESTINATIONS.into(), "1".into())],
        log: std::path::PathBuf::new(),
    };
    e.core.extensions = crate::app::extensions::Host::start_for_tests(
        &data,
        program,
        std::time::Duration::from_secs(30),
    );
}

/// Polls the extensions, and takes the editor's events, until the top bar
/// says something that starts with `start`; that line.
fn said(e: &mut Editor, ctx: &egui::Context, start: &str) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        e.events(ctx);
        let (outcomes, _) = e.extensions_poll(std::time::Instant::now());
        e.extension_outcomes(outcomes);
        if e.core.messages.line().starts_with(start) {
            return e.core.messages.line().to_string();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "waiting for {start:?}; the line says {:?}",
            e.core.messages.line()
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn send_to_sends_each_file_as_it_is_written_and_says_how_each_went() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    load_destinations(&mut e, dir.path());
    let offered: Vec<_> = e
        .core
        .extensions
        .export_destinations()
        .into_iter()
        .map(|d| (d.key, d.name, d.unavailable, d.options.len()))
        .collect();
    assert_eq!(
        offered,
        [
            (
                "dev.rawmakase.destinations/index".into(),
                "Index File".into(),
                None,
                1
            ),
            (
                "dev.rawmakase.destinations/closed".into(),
                "Closed Lab".into(),
                None,
                0
            ),
        ]
    );
    // A virtual copy of the first photo, with a UUID of its own.
    let library = e.core.library.as_mut().unwrap();
    let copy = library.create_virtual_copy(ids[0])?.value;
    let uuids = library
        .session
        .catalog()
        .photo_uuids(&[ids[0], copy])?
        .into_iter()
        .map(|u| u.expect("a UUID").to_string())
        .collect::<Vec<_>>();
    assert_ne!(uuids[0], uuids[1]);
    let out = dir.path().join("out");
    let scope = e.export_scope_of(vec![ids[0], copy]).expect("photos");
    let mut chosen = settings(&out);
    chosen.send_to = Some("dev.rawmakase.destinations/index".into());
    // The heading typed under Send To goes with the files.
    chosen.send_to_options.insert(
        "dev.rawmakase.destinations/index".into(),
        [("heading".to_string(), serde_json::json!("Our Wedding"))].into(),
    );
    export(&mut e, scope, chosen.clone())?;
    wait(&mut e, &ctx);
    let line = said(&mut e, &ctx, "Exported 2 of 2 · Sent");
    assert_eq!(line, "Exported 2 of 2 · Sent 2 files to Index File");
    // The destination's message, where its result is, and what it gave
    // each file, when opened.
    let index = out.join(rawmakase_example::destinations::INDEX);
    let detail = e.core.messages.entry_detail(&line).expect("the result");
    let lines: Vec<&str> = detail.lines().collect();
    assert_eq!(
        lines[..2],
        ["Indexed Our Wedding", &index.display().to_string()]
    );
    assert_eq!(lines.len(), 4, "{detail}");
    // In export order, each with its size as written and its own UUID.
    let text = std::fs::read_to_string(&index)?;
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows[0], "Our Wedding");
    assert!(
        rows[1].ends_with(&format!(" unlabelled {}", uuids[0])),
        "{text}"
    );
    assert!(
        rows[2].ends_with(&format!(" unlabelled {}", uuids[1])),
        "{text}"
    );
    let (w, h) = image::image_dimensions(out.join(rows[1].split(' ').next().unwrap()))?;
    assert!(rows[1].contains(&format!(" {w} x {h} ")), "{text}");

    // A file the destination fails is named with why; the others went.
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests()
        .set_metadata(copy, 0, 0, "Red")?;
    chosen.existing = Existing::Unique;
    let scope = e.export_scope_of(vec![ids[0], copy]).expect("photos");
    export(&mut e, scope.clone(), chosen.clone())?;
    wait(&mut e, &ctx);
    let line = said(&mut e, &ctx, "Exported 2 of 2 · Sent 1 of");
    assert_eq!(line, "Exported 2 of 2 · Sent 1 of 2 files to Index File");
    let detail = e.core.messages.entry_detail(&line).expect("why");
    assert!(detail.contains(": red photos aren't indexed"), "{detail}");

    // A destination that refuses leaves the export as it was, and says so.
    chosen.send_to = Some("dev.rawmakase.destinations/closed".into());
    export(&mut e, scope, chosen)?;
    wait(&mut e, &ctx);
    said(&mut e, &ctx, "Exported 2 of 2");
    let refused = "Not sent to Closed Lab: the lab is closed today";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !e.core.messages.has_entry_with(refused) {
        assert!(
            std::time::Instant::now() < deadline,
            "{}",
            e.core.messages.line()
        );
        let (outcomes, _) = e.extensions_poll(std::time::Instant::now());
        e.extension_outcomes(outcomes);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(listing(&out).len(), 7);
    Ok(())
}

#[test]
fn send_to_a_destination_that_is_not_installed_still_exports() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let out = dir.path().join("out");
    let scope = e.export_scope_of(vec![ids[2]]).expect("a photo");
    let mut chosen = settings(&out);
    chosen.send_to = Some("dev.jane.gallery/web".into());
    export(&mut e, scope, chosen)?;
    wait(&mut e, &ctx);
    assert_eq!(listing(&out), ["c.tif"]);
    assert!(
        e.core
            .messages
            .has_entry("Not sent: dev.jane.gallery isn't installed")
    );
    assert_eq!(e.core.messages.line(), "Exported c.tif");
    Ok(())
}

/// A batch photo with `values`, in the catalog with `uuid` unless
/// `outside`.
fn batch_photo(values: Values, uuid: Option<&str>, outside: bool) -> BatchPhoto {
    BatchPhoto {
        source: "a.dng".into(),
        name: "a.dng".into(),
        edit: Edit::Catalog(Default::default()),
        values,
        naming: NameFields {
            captured: Some("2026:05:04 10:21:33".into()),
            ..Default::default()
        },
        place: None,
        catalog: (!outside).then(|| crate::export::batch::CatalogFacts {
            uuid: uuid.map(|u| crate::catalog::PhotoUuid::parse(u).unwrap()),
        }),
        sidecars: Vec::new(),
    }
}

#[test]
fn a_file_carries_its_photos_uuid_and_catalog_facts_or_neither() {
    use crate::app::extensions::destinations::FileFacts;
    use crate::metadata::{LangAlt, Value};
    let path = std::path::Path::new(if cfg!(windows) {
        "C:\\out\\a.jpg"
    } else {
        "/out/a.jpg"
    });
    let values = Values {
        faces: Vec::new(),
        descriptive: crate::metadata::Descriptive {
            title: Some(Value::Set(LangAlt::new("Vows"))),
            caption: Some(Value::Cleared),
            ..Default::default()
        },
        keywords: vec![crate::xmp::write::KeywordPath {
            path: vec!["People".into(), "Anna".into()],
            exported: vec![false, true],
        }],
        rating: 4,
        label: "Yellow".into(),
    };
    let uuid = "0b7c3f9e-5d1a-4c2b-9f00-1a2b3c4d5e6f";
    let file = FileFacts::of(&batch_photo(values.clone(), Some(uuid), false), true).file(
        "3",
        1,
        path,
        (300, 200),
    );
    file.validate().unwrap();
    assert_eq!(
        (file.delivery.as_str(), file.index, file.name.as_str()),
        ("3", 1, "a.jpg")
    );
    assert_eq!(file.photo_uuid.as_deref(), Some(uuid));
    assert_eq!(file.captured.as_deref(), Some("2026-05-04T10:21:33"));
    let catalog = file.catalog.unwrap();
    assert_eq!(catalog.title.as_deref(), Some("Vows"));
    assert_eq!(catalog.caption, None);
    assert_eq!(catalog.keywords, ["Anna"]);
    assert_eq!(
        (catalog.label.as_deref(), catalog.rating),
        (Some("yellow"), 4)
    );
    // Metadata without the descriptive fields, as Copyright Only: the label
    // and rating stay.
    let bare = FileFacts::of(&batch_photo(values.clone(), Some(uuid), false), false)
        .file("3", 1, path, (300, 200))
        .catalog
        .unwrap();
    assert_eq!(
        (bare.title, bare.keywords.len(), bare.label.as_deref()),
        (None, 0, Some("yellow"))
    );
    // No UUID yet: the field is left out, and the rest goes.
    let file = FileFacts::of(&batch_photo(values.clone(), None, false), true).file(
        "3",
        1,
        path,
        (300, 200),
    );
    let json = serde_json::to_value(&file).unwrap();
    assert!(json.get("photo_uuid").is_none() && json.get("catalog").is_some());
    // Outside the catalog: neither.
    let file = FileFacts::of(&batch_photo(values, None, true), true).file("3", 1, path, (300, 200));
    assert_eq!((file.photo_uuid, file.catalog), (None, None));
    assert_eq!(file.captured.as_deref(), Some("2026-05-04T10:21:33"));
}

#[test]
fn a_capture_time_is_sent_in_one_form_or_not_at_all() {
    use crate::app::extensions::destinations::capture_time;
    for (kept, sent) in [
        ("2026-05-04 10:21:33.000", Some("2026-05-04T10:21:33")),
        ("2026:05:04 10:21:33", Some("2026-05-04T10:21:33")),
        ("2026-04-24T18:43:24.000", Some("2026-04-24T18:43:24")),
        ("2026-05-04", None),
        ("May 4, 2026 10:21:33", None),
        ("", None),
    ] {
        assert_eq!(capture_time(kept).as_deref(), sent, "{kept}");
    }
}

/// Polls the extensions until delivery `delivery`'s `step` is answered;
/// whether it went.
fn answered(
    e: &mut Editor,
    delivery: &str,
    step: crate::app::extensions::destinations::Step,
) -> Result<(), rawmakase_extensions::protocol::RemoteError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let (outcomes, _) = e.extensions_poll(std::time::Instant::now());
        let found = outcomes.iter().find_map(|outcome| match outcome {
            crate::app::extensions::Outcome::Delivery {
                delivery: d,
                step: s,
                result,
            } if d == delivery && *s == step => Some(result.clone().map(drop)),
            _ => None,
        });
        // The editor takes them as it would, driving the delivery on.
        e.extension_outcomes(outcomes);
        if let Some(result) = found {
            return result;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no answer to {step:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn a_file_goes_to_the_destination_before_the_export_ends_and_is_held_until_then() {
    use crate::app::extensions::destinations::Step;
    let (dir, mut e, ids, ctx) = editor().unwrap();
    load_destinations(&mut e, dir.path());
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut chosen = settings(&out);
    chosen.send_to = Some("dev.rawmakase.destinations/index".into());
    let photos = [
        batch_photo(Values::default(), None, true),
        batch_photo(Values::default(), None, true),
    ];
    let targets = [out.join("a.tif"), out.join("b.tif")];
    let id = e.begin_delivery(&photos, &targets, &chosen).expect("begun");
    answered(&mut e, &id, Step::Begin).unwrap();
    // The first photo written: its file goes now, the batch still running.
    std::fs::write(&targets[0], b"a").unwrap();
    let written = Outcome::Exported {
        path: targets[0].clone(),
        notes: Vec::new(),
        size: (4, 3),
    };
    e.delivery_photo(&id, 0, &written);
    answered(&mut e, &id, Step::File(0)).unwrap();
    // Its files and the one still planned are held from a later export.
    assert_eq!(e.delivery_holds([targets[1].as_path()]), Some("Index File"));
    // In a folder not made yet, spelled in other case too: a case-insensitive
    // volume makes the two one folder once the first export creates it.
    let later = dir.path().join("later");
    let planned = [later.join("Web/a.tif"), later.join("Web/b.tif")];
    e.begin_delivery(&photos, &planned, &chosen).expect("begun");
    assert_eq!(
        e.delivery_holds([later.join("web/b.tif").as_path()]),
        Some("Index File")
    );
    assert_eq!(
        e.delivery_holds([later.join("gone/../web/b.tif").as_path()]),
        Some("Index File")
    );
    let sigma = [later.join("\u{3a3}/a.tif")];
    e.begin_delivery(&photos[..1], &sigma, &chosen)
        .expect("begun");
    assert_eq!(
        e.delivery_holds([later.join("\u{3c2}/a.tif").as_path()]),
        Some("Index File")
    );
    // A real export set to overwrite the held file names its copy apart,
    // though its settings say Overwrite, and the held bytes stay.
    let mut over = settings(&out);
    over.existing = Existing::Overwrite;
    let scope = e.export_scope_of(vec![ids[0]]).expect("a photo");
    export(&mut e, scope, over).unwrap();
    assert!(
        e.core.messages.line().contains("are kept"),
        "{}",
        e.core.messages.line()
    );
    wait(&mut e, &ctx);
    assert_eq!(std::fs::read(&targets[0]).unwrap(), b"a");
    assert!(out.join("a-2.tif").is_file(), "{:?}", listing(&out));
    // Skip never replaces a file, so it keeps its choice: beside a new file
    // the delivery holds the folder of, the file there is skipped, not
    // copied under a new name.
    let mut skip = settings(&out);
    skip.existing = Existing::Skip;
    let scope = e.export_scope_of(vec![ids[0], ids[1]]).expect("photos");
    export(&mut e, scope, skip).unwrap();
    wait(&mut e, &ctx);
    assert!(!out.join("a-3.tif").exists(), "{:?}", listing(&out));
    assert_eq!(std::fs::read(&targets[0]).unwrap(), b"a");
    e.delivery_exported(&id, "Exported 1 of 2".into(), false);
    answered(&mut e, &id, Step::End).unwrap();
}

#[test]
fn a_delivery_between_its_requests_ends_when_its_extension_is_disabled() {
    use crate::app::extensions::destinations::Step;
    let (dir, mut e, _, ctx) = editor().unwrap();
    load_destinations(&mut e, dir.path());
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut chosen = settings(&out);
    chosen.send_to = Some("dev.rawmakase.destinations/index".into());
    let photos = [batch_photo(Values::default(), None, true)];
    let target = out.join("a.tif");
    let id = e
        .begin_delivery(&photos, std::slice::from_ref(&target), &chosen)
        .expect("begun");
    answered(&mut e, &id, Step::Begin).unwrap();
    // Waiting for its export, nothing in flight: disabling ends it all the
    // same, and its file is no longer held.
    drop(
        e.core
            .extensions
            .set_enabled("dev.rawmakase.destinations", false),
    );
    e.extensions_frame(&ctx);
    assert!(e.delivery_holds([target.as_path()]).is_none());
    assert!(
        e.core.messages.line().contains("Index File"),
        "{}",
        e.core.messages.line()
    );
}

/// An export removed from the queue while its delivery waits its turn
/// behind another to the same extension: the delivery is forgotten, and
/// nothing of it goes to the program.
#[test]
fn a_delivery_waiting_its_turn_is_forgotten_when_its_export_is_removed() {
    use crate::app::extensions::destinations::Step;
    let (dir, mut e, _, _) = editor().unwrap();
    load_destinations(&mut e, dir.path());
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut chosen = settings(&out);
    chosen.send_to = Some("dev.rawmakase.destinations/index".into());
    let photos = [batch_photo(Values::default(), None, true)];
    let first = e
        .begin_delivery(&photos, &[out.join("a.tif")], &chosen)
        .expect("begun");
    let second = e
        .begin_delivery(&photos, &[out.join("b.tif")], &chosen)
        .expect("waiting its turn");
    answered(&mut e, &first, Step::Begin).unwrap();
    e.delivery_removed(&second);
    assert!(!e.exports.deliveries.contains_key(&second));
    e.delivery_exported(&first, "Exported 0 of 1".into(), false);
    answered(&mut e, &first, Step::End).unwrap();
    assert!(e.exports.deliveries.is_empty());
}

/// The close guard while a delivery is sending: it names the files being
/// sent and offers to stop them and close.
#[test]
fn shots_of_closing_while_sending() {
    crate::app::ui::shots::shot(
        "closing-while-sending",
        egui::vec2(520., 260.),
        |e, _| {
            e.onboarding.visible = false;
            e.open_delivery_for_tests("Web Gallery");
            let _ = e.core.close.finish_close_evaluation(
                crate::app::shell::close::CloseOutcome::WaitingForWork,
                std::time::Instant::now(),
            );
        },
        |e, ctx| e.pending_work(ctx),
    );
}
/// Closing waits while a delivery is sending, after its export is over, and
/// Stop sending and close ends every delivery, the one waiting its turn too.
#[test]
fn closing_waits_for_the_files_being_sent() {
    use crate::app::extensions::destinations::Step;
    let (dir, mut e, _, _) = editor().unwrap();
    load_destinations(&mut e, dir.path());
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut chosen = settings(&out);
    chosen.send_to = Some("dev.rawmakase.destinations/index".into());
    let photos = [batch_photo(Values::default(), None, true)];
    assert_eq!(e.closing_waits_for(), None);
    let first = e
        .begin_delivery(&photos, &[out.join("a.tif")], &chosen)
        .expect("begun");
    let second = e
        .begin_delivery(&photos, &[out.join("b.tif")], &chosen)
        .expect("waiting its turn");
    answered(&mut e, &first, Step::Begin).unwrap();
    e.delivery_exported(&first, "Exported 0 of 1".into(), false);
    assert!(!e.exporting());
    assert_eq!(
        e.closing_waits_for().as_deref(),
        Some(crate::app::work::SENDING)
    );
    e.stop_all_deliveries();
    assert_eq!(e.closing_waits_for(), None);
    assert!(!e.exports.deliveries.contains_key(&second));
    assert!(!e.core.extensions.working("dev.rawmakase.destinations"));
}

/// A request answered, then another failed, in one poll: the host has
/// already closed the delivery when the answer drives it on, and the failure
/// right behind it says why it ended. It isn't called stopped.
#[test]
fn a_delivery_the_host_ended_says_why_not_that_it_stopped() {
    use crate::app::extensions::Outcome as Told;
    use crate::app::extensions::destinations::Step;
    use rawmakase_extensions::protocol::{ErrorCode, RemoteError};
    let (dir, mut e, _, _) = editor().unwrap();
    load_destinations(&mut e, dir.path());
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let mut chosen = settings(&out);
    chosen.send_to = Some("dev.rawmakase.destinations/index".into());
    let photos = [batch_photo(Values::default(), None, true)];
    let target = out.join("a.tif");
    let id = e
        .begin_delivery(&photos, std::slice::from_ref(&target), &chosen)
        .expect("begun");
    answered(&mut e, &id, Step::Begin).unwrap();
    std::fs::write(&target, b"a").unwrap();
    let written = Outcome::Exported {
        path: target.clone(),
        notes: Vec::new(),
        size: (4, 3),
    };
    e.delivery_photo(&id, 0, &written);
    e.delivery_exported(&id, "Exported 1 of 1".into(), false);
    // The host closes it, as it does when a request of it fails.
    drop(e.core.extensions.stop_work("dev.rawmakase.destinations"));
    e.extension_outcomes(vec![
        Told::Delivery {
            delivery: id.clone(),
            step: Step::File(0),
            result: Ok(None),
        },
        Told::Delivery {
            delivery: id.clone(),
            step: Step::End,
            result: Err(RemoteError::new(
                ErrorCode::Unavailable,
                "the service is down",
            )),
        },
    ]);
    assert!(
        e.core.messages.line().contains("the service is down"),
        "{}",
        e.core.messages.line()
    );
    assert!(e.delivery_holds([target.as_path()]).is_none());
}

#[test]
fn stop_on_the_extensions_page_ends_a_delivery_between_its_requests() {
    use crate::app::extensions::destinations::{FileFacts, Step};
    use rawmakase_extensions::protocol::ErrorCode;
    use rawmakase_extensions::protocol::method::ExportBegin;
    let (dir, mut e, _, _) = editor().unwrap();
    load_destinations(&mut e, dir.path());
    let begin = ExportBegin {
        delivery: "1".into(),
        destination: String::new(),
        folder: Some(dir.path().to_path_buf()),
        count: 1,
        options: serde_json::Map::new(),
    };
    let (to, begin) = e
        .core
        .extensions
        .prepare_delivery("dev.rawmakase.destinations/index", begin, None)
        .unwrap();
    assert_eq!(to.name, "Index File");
    e.core
        .extensions
        .begin_delivery(&to, begin.clone())
        .unwrap();
    answered(&mut e, "1", Step::Begin).unwrap();
    // Begun and waiting for its export: nothing in flight, still under way.
    let id = "dev.rawmakase.destinations";
    assert!(e.core.extensions.working(id));
    assert!(
        e.core.extensions.status().is_empty(),
        "the top bar shows it"
    );
    assert!(e.core.extensions.stop_work(id).is_empty());
    assert!(!e.core.extensions.working(id));
    // Nothing more goes once it is stopped.
    let file = dir.path().join("a.jpg");
    std::fs::write(&file, b"").unwrap();
    let sent = FileFacts::default().file("1", 0, &file, (1, 1));
    assert_eq!(
        e.core.extensions.send_file(&to, sent).unwrap_err().code,
        ErrorCode::Cancelled
    );
    // The program was told and forgot it: the same delivery begins again,
    // which it refuses for one it still holds.
    e.core.extensions.begin_delivery(&to, begin).unwrap();
    answered(&mut e, "1", Step::Begin).unwrap();
}

#[test]
fn a_destinations_options_are_their_defaults_until_chosen_and_while_they_fit() {
    use rawmakase_extensions::protocol::manifest::{Setting, SettingControl};
    let option = |id: &str, control: SettingControl, default: serde_json::Value| Setting {
        id: id.into(),
        name: None,
        help: None,
        control,
        default,
        step: None,
        unit: None,
        visible_when: None,
    };
    let options = [
        option("title", SettingControl::Text, "".into()),
        option(
            "layout",
            SettingControl::Choice(vec!["Grid".into(), "Rows".into()]),
            "Grid".into(),
        ),
        option("captions", SettingControl::Toggle, false.into()),
    ];
    let values = crate::app::extensions::option_values(&options, None);
    assert_eq!(
        serde_json::Value::Object(values),
        serde_json::json!({"title": "", "layout": "Grid", "captions": false})
    );
    // A value the extension's options no longer take is its default again,
    // and one for an option it no longer has is left out.
    let chosen = [
        ("title".to_string(), serde_json::json!("Wedding")),
        ("layout".to_string(), serde_json::json!("Masonry")),
        ("gone".to_string(), serde_json::json!(1)),
    ]
    .into();
    let values = crate::app::extensions::option_values(&options, Some(&chosen));
    assert_eq!(
        serde_json::Value::Object(values),
        serde_json::json!({"title": "Wedding", "layout": "Grid", "captions": false})
    );
    // The settings keep only what differs from the default.
    let mut settings = ExportSettings::default();
    let key = "dev.jane.gallery/web";
    super::dialog::choose_option(&mut settings, key, &options[2], true.into());
    assert_eq!(settings.send_to_options[key]["captions"], true);
    super::dialog::choose_option(&mut settings, key, &options[2], false.into());
    assert!(settings.send_to_options.is_empty());
    // A number control gives `3.0` for a manifest's `3`: still the default.
    let mut columns = option(
        "columns",
        SettingControl::Number([1., 6.]),
        serde_json::json!(3),
    );
    super::dialog::choose_option(&mut settings, key, &columns, serde_json::json!(4.0));
    assert_eq!(settings.send_to_options[key]["columns"], 4.0);
    super::dialog::choose_option(&mut settings, key, &columns, serde_json::json!(3.0));
    assert!(settings.send_to_options.is_empty());
    // And an option shown when it is `4` shows for the control's `4.0`.
    columns.id = "rows".into();
    columns.visible_when = Some(rawmakase_extensions::protocol::manifest::SettingCondition {
        setting: "columns".into(),
        equals: serde_json::json!(4),
    });
    let values = [("columns".to_string(), serde_json::json!(4.0))]
        .into_iter()
        .collect();
    assert!(crate::app::extensions::setting_shown(
        &options, &values, &columns
    ));
}

/// The export queue, started with the first export, renders through the editor's
/// backend, the one preview builds render through
/// (`preview_build::tests::builds_and_exports_render_through_one_backend`).
#[test]
fn the_export_queue_renders_through_the_editors_backend() -> anyhow::Result<()> {
    let (_dir, mut e, _, _) = editor()?;
    let before = Arc::strong_count(e.core.export_backend());
    e.export_queue();
    // The queue and its worker each hold a clone; a backend of their own would not
    // count here.
    assert!(Arc::strong_count(e.core.export_backend()) > before);
    Ok(())
}

/// Presets are files of the dialog's settings: saved, listed by name,
/// read back, and removed; a name a file can't have is refused.
#[test]
fn export_presets_save_list_and_remove_the_settings_shown() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut presets = presets::ExportPresets::default();
    presets.open(dir.path().join("Export Presets"));
    assert!(presets.names.is_empty());
    let web = settings(&dir.path().join("web"));
    presets.save_as("Web", &web)?;
    presets.save_as("archive", &settings(&dir.path().join("full")))?;
    assert_eq!(presets.names, ["archive", "Web"]);
    assert_eq!(presets.active, presets::TabId::Preset("archive".into()));
    assert_eq!(
        presets.ticked,
        [presets::TabId::Preset("archive".into())].into()
    );
    assert_eq!(presets.load("Web").and_then(|s| s.folder), web.folder);
    let mut dummy = ExportSettings::default();
    presets.remove("archive", &mut dummy)?;
    assert_eq!(presets.names, ["Web"]);
    assert_eq!(presets.active, presets::TabId::Custom);
    assert_eq!(presets.ticked, [presets::TabId::Custom].into());
    // Listed whatever its extension's case, and read, updated and removed
    // as that file; a file Add couldn't have named (`..` would export to the
    // folder's parent) and a folder are not listed.
    let folder = dir.path().join("Export Presets");
    std::fs::rename(folder.join("Web.json"), folder.join("Web.JSON"))?;
    std::fs::copy(folder.join("Web.JSON"), folder.join("...json"))?;
    std::fs::create_dir(folder.join("Folder.json"))?;
    presets.open(folder.clone());
    assert_eq!(presets.names, ["Web"]);
    assert_eq!(presets.load("Web").and_then(|s| s.folder), web.folder);
    presets.save("Web", &settings(&dir.path().join("elsewhere")))?;
    assert_eq!(listing(&folder), ["...json", "Folder.json", "Web.JSON"]);
    assert_eq!(
        presets.load("Web").and_then(|s| s.folder),
        Some(dir.path().join("elsewhere"))
    );
    presets.remove("Web", &mut dummy)?;
    assert_eq!(listing(&folder), ["...json", "Folder.json"]);
    assert!(presets.names.is_empty());
    assert_eq!(presets::valid_name("  Web 2048 "), Ok("Web 2048"));
    for bad in [
        "", "  ", ".hidden", "end.", "a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b",
        "a|b", "a\tb", "CON", "nul", "com1", "LPT9", "aux.web",
    ] {
        assert!(presets::valid_name(bad).is_err(), "{bad:?}");
    }
    assert!(presets::valid_name(&"a".repeat(121)).is_err());
    assert!(presets::valid_name(&"a".repeat(120)).is_ok());
    // Characters, not bytes.
    assert!(presets::valid_name(&"猫".repeat(60)).is_ok());
    Ok(())
}

/// Checked presets sharing a folder write into subfolders named after them
/// when `batch_subfolders` is on, or directly to that folder when off;
/// presets targeting different folders never add an extra subfolder; one that
/// asks about existing files holds the rest until it is answered.
#[test]
fn ticked_presets_export_the_photos_once_with_each() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    e.exports.unsaved_settings = true;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let out = dir.path().join("out");
    let (full, web) = (out.join("Full"), out.join("Web"));
    e.exports.presets.open(dir.path().join("Export Presets"));
    e.exports.presets.save("Full", &settings(&out))?;
    e.exports.presets.save(
        "Web",
        &ExportSettings {
            format: Format::Jpeg,
            ..settings(&out)
        },
    )?;
    let tick_both = |e: &mut Editor| {
        e.exports.scope = e.export_scope().expect("a photo to export");
        e.exports.presets.ticked = [
            presets::TabId::Preset("Full".into()),
            presets::TabId::Preset("Web".into()),
        ]
        .into();
    };
    tick_both(&mut e);
    e.export_ticked().map_err(anyhow::Error::msg)?;
    wait(&mut e, &ctx);
    assert_eq!(listing(&out), ["Full", "Web"]);
    assert_eq!(listing(&full), ["a.tif"]);
    assert_eq!(listing(&web), ["a.jpg"]);

    // With `batch_subfolders` off, both write directly to `out` (different extensions),
    // and reopening the dialog preserves that preference.
    e.exports.presets.batch_subfolders = false;
    e.exports.presets.open(dir.path().join("Export Presets"));
    assert!(!e.exports.presets.batch_subfolders);
    tick_both(&mut e);
    e.export_ticked().map_err(anyhow::Error::msg)?;
    wait(&mut e, &ctx);
    assert_eq!(listing(&out), ["Full", "Web", "a.jpg", "a.tif"]);
    e.exports.presets.batch_subfolders = true;

    // Presets with distinct folders never get an extra subfolder.
    let distinct = dir.path().join("distinct");
    e.exports.presets.save("Full", &settings(&distinct))?;
    e.exports.presets.save(
        "Web",
        &ExportSettings {
            format: Format::Jpeg,
            subfolder: true,
            ..settings(&distinct)
        },
    )?;
    tick_both(&mut e);
    e.export_ticked().map_err(anyhow::Error::msg)?;
    wait(&mut e, &ctx);
    assert_eq!(listing(&distinct), ["Exported", "a.tif"]);
    assert_eq!(listing(&distinct.join("Exported")), ["a.jpg"]);

    // Again: Full asks about a.tif, and Web waits for the answer.
    let web_distinct = distinct.join("Exported");
    std::fs::remove_file(web_distinct.join("a.jpg"))?;
    tick_both(&mut e);
    e.export_ticked().map_err(anyhow::Error::msg)?;
    assert!(e.exports.pending.is_some());
    e.export_later();
    assert_eq!(e.exports.presets.later.len(), 1);
    let pending = e.exports.pending.take().expect("Full's question");
    e.plan_export(pending, Some(Existing::Skip));
    e.export_later();
    wait(&mut e, &ctx);
    assert_eq!(listing(&web_distinct), ["a.jpg"]);

    // A preset without a folder: nothing is exported.
    e.exports.presets.save(
        "Nowhere",
        &ExportSettings {
            destination: Destination::Folder,
            folder: None,
            ..settings(&distinct)
        },
    )?;
    std::fs::remove_file(web_distinct.join("a.jpg"))?;
    tick_both(&mut e);
    e.exports
        .presets
        .ticked
        .insert(presets::TabId::Preset("Nowhere".into()));
    assert_eq!(
        e.export_ticked(),
        Err("Export preset “Nowhere” has no folder to export to".to_string())
    );
    assert!(listing(&web_distinct).is_empty() && e.exports.queued.is_empty());
    assert!(e.exports.pending.is_none() && e.exports.presets.later.is_empty());
    Ok(())
}

/// Editing a checked preset exports its live settings without overwriting the
/// saved preset on disk, and a single checked preset writes directly to its
/// configured folder without adding an extra subfolder.
#[test]
fn editing_a_ticked_preset_exports_the_live_settings_without_overwriting_disk() -> anyhow::Result<()>
{
    let (dir, mut e, ids, ctx) = editor()?;
    e.exports.unsaved_settings = true;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let saved_out = dir.path().join("saved");
    let live_out = dir.path().join("live");
    e.exports.presets.open(dir.path().join("Export Presets"));
    e.exports.presets.save("TIFF", &settings(&saved_out))?;
    e.exports
        .presets
        .switch_to(presets::TabId::Preset("TIFF".into()), &mut e.exports.draft)
        .map_err(anyhow::Error::msg)?;
    e.exports.draft.format = Format::Jpeg;
    e.exports.draft.folder = Some(live_out.clone());
    assert!(e.exports.presets.is_dirty("TIFF", &e.exports.draft));

    // Single checked preset: exports live edits directly into `live_out`.
    e.exports.scope = e.export_scope().expect("a photo to export");
    e.exports.presets.ticked = [presets::TabId::Preset("TIFF".into())].into();
    e.export_ticked().map_err(anyhow::Error::msg)?;
    wait(&mut e, &ctx);
    assert_eq!(listing(&live_out), ["a.jpg"]);
    assert!(!saved_out.exists());
    assert_eq!(
        e.exports.presets.load("TIFF").map(|s| s.format),
        Some(Format::Tiff)
    );

    // Multiple checked presets while another tab is active: the inactive
    // dirty preset still exports its live edits, each in its own subfolder.
    let batch_out = dir.path().join("batch");
    e.exports.draft.folder = Some(batch_out.clone());
    e.exports.presets.save(
        "Web",
        &ExportSettings {
            format: Format::Png,
            ..settings(&batch_out)
        },
    )?;
    e.exports
        .presets
        .switch_to(presets::TabId::Custom, &mut e.exports.draft)
        .map_err(anyhow::Error::msg)?;
    assert!(e.exports.presets.is_dirty("TIFF", &e.exports.draft));
    e.exports.scope = e.export_scope().expect("a photo to export");
    e.exports.presets.ticked = [
        presets::TabId::Preset("TIFF".into()),
        presets::TabId::Preset("Web".into()),
    ]
    .into();
    e.export_ticked().map_err(anyhow::Error::msg)?;
    wait(&mut e, &ctx);
    assert_eq!(listing(&batch_out.join("TIFF")), ["a.jpg"]);
    assert_eq!(listing(&batch_out.join("Web")), ["a.png"]);
    Ok(())
}

/// An Update that fails may have replaced the file before the folder failed to
/// sync: Revert and the modified dot then go by what the file holds, not by the
/// settings it had before.
#[cfg(unix)]
#[test]
fn a_failed_update_compares_with_the_file_as_it_is() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("Export Presets");
    let mut presets = presets::ExportPresets::default();
    presets.open(folder.clone());
    let saved = settings(&dir.path().join("tiff"));
    presets.save("TIFF", &saved)?;
    let mut draft = saved.clone();
    presets
        .switch_to(presets::TabId::Preset("TIFF".into()), &mut draft)
        .map_err(anyhow::Error::msg)?;
    let edited = ExportSettings {
        quality: 55,
        ..saved.clone()
    };
    // Writable and searchable but not readable: the file can be replaced,
    // but the folder can't be opened to sync it.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o300))?;
    let readable = std::fs::read_dir(&folder).is_ok();
    let result = presets.save("TIFF", &edited);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))?;
    if readable {
        // Running as root: permissions don't stop it.
        return Ok(());
    }
    assert!(result.is_err());
    let on_disk = ExportSettings::load_from(&folder.join("TIFF.json"));
    assert_eq!(
        on_disk.is_some_and(|s| s == edited),
        !presets.is_dirty("TIFF", &edited)
    );
    draft = edited.clone();
    assert!(presets.revert("TIFF", &mut draft));
    assert_eq!(
        Some(draft),
        ExportSettings::load_from(&folder.join("TIFF.json"))
    );
    Ok(())
}

/// An Update that fails with nothing readable in the preset's place keeps the
/// tab modified, so Update can be tried again once the file is free.
#[test]
fn a_failed_update_with_no_readable_file_stays_modified() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("Export Presets");
    let mut presets = presets::ExportPresets::default();
    presets.open(folder.clone());
    let saved = settings(&dir.path().join("tiff"));
    presets.save("TIFF", &saved)?;
    let mut draft = saved.clone();
    presets
        .switch_to(presets::TabId::Preset("TIFF".into()), &mut draft)
        .map_err(anyhow::Error::msg)?;
    draft.quality = 55;
    std::fs::remove_file(folder.join("TIFF.json"))?;
    std::fs::create_dir(folder.join("TIFF.json"))?;
    assert!(presets.save("TIFF", &draft).is_err());
    assert!(presets.is_dirty("TIFF", &draft));
    std::fs::remove_dir(folder.join("TIFF.json"))?;
    presets.save("TIFF", &draft)?;
    assert!(!presets.is_dirty("TIFF", &draft));
    Ok(())
}

/// On a case-sensitive volume `web.json` can be a second entry, a hard link, to
/// `Web.json`'s file: renaming `Web` to `web` would leave both, so it is refused.
#[cfg(unix)]
#[test]
fn a_case_only_rename_onto_a_hard_link_is_refused() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("Export Presets");
    let mut presets = presets::ExportPresets::default();
    presets.open(folder.clone());
    presets.save("Web", &settings(&dir.path().join("web")))?;
    assert!(!presets.rename_conflicts("Web", "web"));
    if std::fs::hard_link(folder.join("Web.json"), folder.join("web.json")).is_err() {
        // A case-insensitive volume: `web.json` is `Web.json`.
        return Ok(());
    }
    assert!(presets.rename_conflicts("Web", "web"));
    Ok(())
}

/// Duplicating a preset that isn't the active tab still switches away from
/// the active one: the Send To text typed there is kept, as on any switch.
#[test]
fn duplicating_an_inactive_preset_keeps_send_to_text_being_typed() -> anyhow::Result<()> {
    let (dir, mut e, _, _ctx) = editor()?;
    load_destinations(&mut e, dir.path());
    let index = "dev.rawmakase.destinations/index";
    e.exports.presets.open(dir.path().join("Export Presets"));
    e.exports
        .presets
        .save("Web", &settings(&dir.path().join("web")))?;
    e.exports.draft = ExportSettings {
        send_to: Some(index.into()),
        ..settings(&dir.path().join("custom"))
    };
    e.exports
        .option_form()
        .type_draft(index, "heading", "Our Wedding");
    e.duplicate_export_preset("Web");
    assert_eq!(
        e.exports.presets.active,
        presets::TabId::Preset("Web Copy".into())
    );
    e.switch_export_tab(presets::TabId::Custom);
    assert_eq!(
        e.exports.draft.send_to_options[index].get("heading"),
        Some(&serde_json::json!("Our Wedding"))
    );
    Ok(())
}

/// Duplicate skips a copy name a file in the folder already has, whatever the
/// case of its extension, even one added since the list was read.
#[test]
fn duplicate_skips_a_copy_name_added_on_disk() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("Export Presets");
    let mut presets = presets::ExportPresets::default();
    presets.open(folder.clone());
    let web = settings(&dir.path().join("web"));
    presets.save("Web", &web)?;
    web.save_to(&folder.join("Web Copy.JSON"))?;
    let mut draft = web.clone();
    let copy = presets
        .duplicate("Web", &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(copy, "Web Copy 2");
    Ok(())
}

/// Switching tabs preserves unsaved edits per tab, Revert restores the saved
/// preset from disk, and Save As from Custom transfers Custom's check mark.
#[test]
fn switching_tabs_preserves_unsaved_edits_and_revert_restores_disk() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut presets = presets::ExportPresets::default();
    presets.open(dir.path().join("Export Presets"));
    let tiff_saved = settings(&dir.path().join("tiff"));
    presets.save("TIFF", &tiff_saved)?;

    let mut draft = ExportSettings {
        quality: 77,
        ..settings(&dir.path().join("custom"))
    };
    assert_eq!(presets.ticked, [presets::TabId::Custom].into());

    // Single-export mode: switching Custom -> TIFF moves the tick to TIFF.
    presets
        .switch_to(presets::TabId::Preset("TIFF".into()), &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(draft, tiff_saved);
    assert_eq!(
        presets.ticked,
        [presets::TabId::Preset("TIFF".into())].into()
    );
    assert!(!presets.is_dirty("TIFF", &draft));
    draft.quality = 55;
    assert!(presets.is_dirty("TIFF", &draft));

    // Batch mode (2 ticked): switching tabs preserves both ticks.
    presets.ticked.insert(presets::TabId::Custom);
    presets
        .switch_to(presets::TabId::Custom, &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(draft.quality, 77);
    assert!(presets.is_dirty("TIFF", &draft));
    assert_eq!(presets.ticked.len(), 2);

    // Switch back to TIFF: unsaved edit is still there, Revert restores disk.
    presets
        .switch_to(presets::TabId::Preset("TIFF".into()), &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(draft.quality, 55);
    assert!(presets.revert("TIFF", &mut draft));
    assert_eq!(draft, tiff_saved);
    assert!(!presets.is_dirty("TIFF", &draft));

    // Save As from Custom moves Custom's tick to the newly saved preset
    // and keeps Custom's live settings stashed.
    presets
        .switch_to(presets::TabId::Custom, &mut draft)
        .map_err(anyhow::Error::msg)?;
    presets.save_as("My Export", &draft)?;
    assert_eq!(presets.active, presets::TabId::Preset("My Export".into()));
    assert!(!presets.ticked.contains(&presets::TabId::Custom));
    assert!(
        presets
            .ticked
            .contains(&presets::TabId::Preset("My Export".into()))
    );
    assert_eq!(
        presets
            .live_settings(&presets::TabId::Custom, &draft)
            .map(|s| s.quality),
        Some(77)
    );

    // Renaming a dirty, checked, active preset preserves its unsaved edits,
    // check mark, and active state.
    draft.quality = 61;
    assert!(presets.is_dirty("My Export", &draft));
    presets.rename("My Export", "Client Web")?;
    assert_eq!(presets.active, presets::TabId::Preset("Client Web".into()));
    assert!(
        presets
            .ticked
            .contains(&presets::TabId::Preset("Client Web".into()))
    );
    assert!(presets.is_dirty("Client Web", &draft));
    assert_eq!(presets.load("Client Web").map(|s| s.quality), Some(77));
    assert!(presets.load("My Export").is_none());

    // Duplicating a preset copies its live settings under a unique Copy name
    // and activates the copy.
    let copy1 = presets
        .duplicate("Client Web", &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(copy1, "Client Web Copy");
    assert_eq!(presets.active, presets::TabId::Preset(copy1.clone()));
    assert_eq!(draft.quality, 61);
    assert_eq!(presets.load(&copy1).map(|s| s.quality), Some(61));
    let copy2 = presets
        .duplicate("Client Web", &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(copy2, "Client Web Copy 2");

    // Duplicating a preset at the 240-byte UTF-8 limit truncates by bytes as
    // well as characters so the copy name stays valid and terminates.
    let unicode_name = "猫".repeat(80);
    assert!(presets::valid_name(&unicode_name).is_ok());
    presets.save(&unicode_name, &draft)?;
    let unicode_copy = presets
        .duplicate(&unicode_name, &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert!(presets::valid_name(&unicode_copy).is_ok());
    assert!(unicode_copy.len() <= 240);

    // Creating a new preset with `save_as` while a modified saved preset is
    // active preserves the outgoing preset's unsaved live edits.
    let mut presets = presets::ExportPresets::default();
    presets.open(dir.path().join("SaveAs Presets"));
    let mut draft = ExportSettings {
        quality: 77,
        ..settings(&dir.path().join("a"))
    };
    presets.save_as("A", &draft)?;
    draft.quality = 55;
    assert!(presets.is_dirty("A", &draft));
    presets.save_as("B", &draft)?;
    assert_eq!(presets.active, presets::TabId::Preset("B".into()));
    assert!(presets.is_dirty("A", &draft));
    presets
        .switch_to(presets::TabId::Preset("A".into()), &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(draft.quality, 55);

    // Deleting the active preset restores Custom's saved draft instead of
    // leaving the deleted preset's settings in Custom.
    let mut presets = presets::ExportPresets::default();
    presets.open(dir.path().join("Delete Presets"));
    let custom_folder = dir.path().join("custom");
    let preset_folder = dir.path().join("preset-a");
    let mut draft = settings(&custom_folder);
    presets.save("A", &settings(&preset_folder))?;
    presets
        .switch_to(presets::TabId::Preset("A".into()), &mut draft)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(draft.folder, Some(preset_folder));
    presets.remove("A", &mut draft)?;
    assert_eq!(presets.active, presets::TabId::Custom);
    assert_eq!(draft.folder, Some(custom_folder));

    // Folder-sharing detection checks every selected photo's folder and
    // resolves filesystem aliases (symlinks / relative segments).
    let folder_a = dir.path().join("src-a");
    let folder_b = dir.path().join("src-b");
    std::fs::create_dir_all(&folder_a)?;
    std::fs::create_dir_all(&folder_b)?;
    let mut presets = presets::ExportPresets::default();
    presets.open(dir.path().join("Share Presets"));
    presets.save(
        "Beside",
        &ExportSettings {
            destination: Destination::SameFolder,
            folder: None,
            ..Default::default()
        },
    )?;
    presets.save("ToB", &settings(&folder_b))?;
    presets.ticked = [
        presets::TabId::Preset("Beside".into()),
        presets::TabId::Preset("ToB".into()),
    ]
    .into();
    let photo_a = folder_a.join("one.dng");
    let photo_b = folder_b.join("two.dng");
    assert!(!presets.shares_folder([photo_a.as_path()], &draft));
    assert!(presets.shares_folder([photo_a.as_path(), photo_b.as_path()], &draft));

    // Cross-photo overlap: tab A writes `/src-a/Exported/one.dng` beside its
    // original while tab B writes `/src-a/one.dng` into subfolder `Exported`.
    let nested = folder_a.join("Exported");
    std::fs::create_dir_all(&nested)?;
    presets.save(
        "BesideSub",
        &ExportSettings {
            destination: Destination::SameFolder,
            folder: None,
            subfolder: true,
            subfolder_name: "Exported".into(),
            ..Default::default()
        },
    )?;
    presets.ticked = [
        presets::TabId::Preset("Beside".into()),
        presets::TabId::Preset("BesideSub".into()),
    ]
    .into();
    let photo_nested = nested.join("one.dng");
    assert!(presets.shares_folder([photo_a.as_path(), photo_nested.as_path()], &draft));

    #[cfg(unix)]
    {
        let alias = dir.path().join("src-b-link");
        std::os::unix::fs::symlink(&folder_b, &alias)?;
        presets.save("ToAlias", &settings(&alias))?;
        presets.ticked = [
            presets::TabId::Preset("ToB".into()),
            presets::TabId::Preset("ToAlias".into()),
        ]
        .into();
        assert!(presets.shares_folder([photo_a.as_path()], &draft));

        // Nonexistent segment followed by `..` landing on a symlink still
        // resolves to the symlink target.
        presets.save(
            "ViaMissingParent",
            &ExportSettings {
                subfolder: true,
                subfolder_name: "missing/../src-b-link".into(),
                ..settings(dir.path())
            },
        )?;
        presets.ticked = [
            presets::TabId::Preset("ToB".into()),
            presets::TabId::Preset("ViaMissingParent".into()),
        ]
        .into();
        assert!(presets.shares_folder([photo_a.as_path()], &draft));
    }

    // Bare relative and `./`-prefixed relative nonexistent destinations resolve
    // to the same folder.
    presets.save(
        "BareRel",
        &settings(std::path::Path::new("nonexistent-export-rel")),
    )?;
    presets.save(
        "DotRel",
        &settings(std::path::Path::new("./nonexistent-export-rel")),
    )?;
    presets.ticked = [
        presets::TabId::Preset("BareRel".into()),
        presets::TabId::Preset("DotRel".into()),
    ]
    .into();
    assert!(presets.shares_folder([photo_a.as_path()], &draft));

    // Nonexistent destinations differing only in case are treated as shared so
    // case-insensitive volumes still separate their outputs.
    presets.save(
        "SubUpper",
        &ExportSettings {
            subfolder: true,
            subfolder_name: "Web".into(),
            ..settings(&folder_a)
        },
    )?;
    presets.save(
        "SubLower",
        &ExportSettings {
            subfolder: true,
            subfolder_name: "web".into(),
            ..settings(&folder_a)
        },
    )?;
    presets.ticked = [
        presets::TabId::Preset("SubUpper".into()),
        presets::TabId::Preset("SubLower".into()),
    ]
    .into();
    assert!(presets.shares_folder([photo_a.as_path()], &draft));
    Ok(())
}

/// A checked tab's watermark is checked before a batch starts: one not
/// saved, and a graphic one whose image has gone, each stop it.
#[test]
fn a_watermark_that_cant_be_drawn_is_found_before_a_batch() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let marks = crate::watermark::Watermarks::in_data_dir(dir.path());
    let marks_dir = marks.dir().expect("a watermarks folder");
    std::fs::create_dir_all(marks_dir)?;
    let logo = crate::watermark::Watermark {
        name: "Logo".into(),
        style: crate::watermark::Style::Graphic,
        image: Some("logo.png".into()),
        ..Default::default()
    };
    std::fs::write(marks_dir.join("Logo.json"), serde_json::to_string(&logo)?)?;
    let with = |name: &str| ExportSettings {
        watermark: true,
        watermark_name: name.into(),
        ..Default::default()
    };
    assert_eq!(
        presets::watermark_problem(&ExportSettings::default(), &marks),
        None
    );
    assert_eq!(
        presets::watermark_problem(&with("Nobody's"), &marks).as_deref(),
        Some("watermark not found: Nobody's")
    );
    assert_eq!(
        presets::watermark_problem(&with("Logo"), &marks).as_deref(),
        Some("watermark image not found: Logo")
    );
    std::fs::create_dir_all(marks_dir.join("images"))?;
    std::fs::write(marks_dir.join("images/logo.png"), b"")?;
    assert_eq!(presets::watermark_problem(&with("Logo"), &marks), None);
    Ok(())
}

/// Regression tests for review findings: disambiguated Custom tab label,
/// missing watermark validation before batch start, case-only rename conflict
/// protection, unreadable-dir rename preservation, and `Existing::Ask` between
/// two checked tabs sharing an empty folder with batch subfolders off.
#[test]
fn export_presets_handle_custom_label_watermarks_renames_and_same_folder_ask() -> anyhow::Result<()>
{
    let (dir, mut e, ids, ctx) = editor()?;
    e.exports.unsaved_settings = true;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    let preset_dir = dir.path().join("Export Presets");
    e.exports.presets.open(preset_dir.clone());

    // Built-in Custom tab disambiguates its label when a preset is named Custom.
    assert_eq!(
        e.exports.presets.tab_label(&presets::TabId::Custom),
        "Custom"
    );
    let out = dir.path().join("out");
    e.exports.presets.save("Custom", &settings(&out))?;
    assert_eq!(
        e.exports.presets.tab_label(&presets::TabId::Custom),
        "Custom (Unsaved)"
    );
    assert_eq!(
        e.exports
            .presets
            .tab_label(&presets::TabId::Preset("Custom".into())),
        "Custom"
    );

    // Missing watermark on a checked tab rejects the whole batch before
    // starting any other checked tab.
    e.exports.presets.save("Valid", &settings(&out))?;
    e.exports.draft = ExportSettings {
        watermark: true,
        watermark_name: "No Such Watermark".into(),
        ..settings(&out)
    };
    e.exports.scope = e.export_scope().expect("a photo to export");
    e.exports.presets.ticked = [
        presets::TabId::Custom,
        presets::TabId::Preset("Valid".into()),
    ]
    .into();
    let err = e
        .export_ticked()
        .expect_err("missing watermark should reject the batch");
    assert!(err.contains("No Such Watermark"), "got: {err}");
    assert!(
        e.exports.queued.is_empty()
            && e.exports.pending.is_none()
            && e.exports.presets.later.is_empty()
    );

    // Two checked JPEG presets targeting the same empty folder with batch
    // subfolders off and `Existing::Ask`: the first queues `a.jpg` and the
    // second immediately asks about the collision instead of silently skipping.
    let same = dir.path().join("same-jpg");
    let jpg = ExportSettings {
        format: Format::Jpeg,
        existing: Existing::Ask,
        ..settings(&same)
    };
    e.exports.presets.save("First", &jpg)?;
    e.exports.presets.save("Second", &jpg)?;
    e.exports.presets.batch_subfolders = false;
    e.exports.presets.ticked = [
        presets::TabId::Preset("First".into()),
        presets::TabId::Preset("Second".into()),
    ]
    .into();
    e.exports.scope = e.export_scope().expect("a photo to export");
    e.export_ticked().map_err(anyhow::Error::msg)?;
    assert_eq!(e.exports.queued.len(), 1);
    let pending = e
        .exports
        .pending
        .take()
        .expect("second tab should immediately ask about the queued collision");
    e.plan_export(pending, Some(Existing::Unique));
    wait(&mut e, &ctx);
    assert_eq!(listing(&same), ["a-2.jpg", "a.jpg"]);

    // Case-only rename must not overwrite a distinct preset file on a
    // case-sensitive filesystem.
    let upper = preset_dir.join("CaseTest.json");
    let lower = preset_dir.join("casetest.json");
    settings(&dir.path().join("upper")).save_to(&upper)?;
    settings(&dir.path().join("lower")).save_to(&lower)?;
    let case_sensitive = std::fs::symlink_metadata(&upper)
        .ok()
        .zip(std::fs::symlink_metadata(&lower).ok())
        .is_some_and(|(a, b)| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                a.ino() != b.ino()
            }
            #[cfg(not(unix))]
            {
                let _ = (a, b);
                false
            }
        });
    if case_sensitive {
        e.exports.presets.open(preset_dir.clone());
        assert!(e.exports.presets.rename_conflicts("CaseTest", "casetest"));
        assert!(e.exports.presets.rename("CaseTest", "casetest").is_err());
        assert_eq!(
            ExportSettings::load_from(&lower).and_then(|s| s.folder),
            Some(dir.path().join("lower"))
        );
        // Nor one whose extension differs in case, which the list would show
        // as the renamed preset afterwards.
        std::fs::rename(&lower, preset_dir.join("casetest.JSON"))?;
        e.exports.presets.open(preset_dir);
        assert!(e.exports.presets.rename_conflicts("CaseTest", "casetest"));
        assert!(e.exports.presets.rename("CaseTest", "casetest").is_err());
        assert!(upper.exists());
    }

    // Rename succeeds even if the preset directory is not readable (mode 0300)
    // and preserves in-memory list and tab state instead of clearing them.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = dir.path().join("Locked Presets");
        let mut p = presets::ExportPresets::default();
        p.open(locked.clone());
        let mut draft = settings(&out);
        p.save("Alpha", &draft)?;
        p.switch_to(presets::TabId::Preset("Alpha".into()), &mut draft)
            .map_err(anyhow::Error::msg)?;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o300))?;
        let readable = std::fs::read_dir(&locked).is_ok();
        let renamed = if !readable {
            let res = p.rename("Alpha", "Beta");
            assert!(res.is_ok(), "rename should succeed under 0300: {res:?}");
            assert_eq!(p.active, presets::TabId::Preset("Beta".into()));
            assert!(p.names.iter().any(|n| n == "Beta"));
            assert!(p.ticked.contains(&presets::TabId::Preset("Beta".into())));
            true
        } else {
            false
        };
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700))?;
        let _ = readable || renamed;
    }

    // Saving an inactive `Custom` tab while a saved preset has unsaved edits
    // preserves the active preset's edits and transfers `Custom`'s check mark.
    {
        let mut p = presets::ExportPresets::default();
        p.open(dir.path().join("Inactive Custom Presets"));
        let custom_out = dir.path().join("custom-out");
        let web_out = dir.path().join("web-out");
        let web_edited_out = dir.path().join("web-edited-out");
        let mut draft = settings(&custom_out);
        p.save("Web", &settings(&web_out))?;
        p.switch_to(presets::TabId::Preset("Web".into()), &mut draft)
            .map_err(anyhow::Error::msg)?;
        draft.folder = Some(web_edited_out.clone());
        p.ticked = [presets::TabId::Custom, presets::TabId::Preset("Web".into())].into();
        let custom_live = p
            .live_settings(&presets::TabId::Custom, &draft)
            .expect("stashed Custom settings");
        p.save_as_from(
            &presets::TabId::Custom,
            "SavedCustom",
            &custom_live,
            &mut draft,
        )?;
        assert_eq!(p.active, presets::TabId::Preset("SavedCustom".into()));
        assert_eq!(draft.folder, Some(custom_out));
        assert!(
            p.ticked
                .contains(&presets::TabId::Preset("SavedCustom".into()))
        );
        assert!(!p.ticked.contains(&presets::TabId::Custom));
        assert_eq!(
            p.live_settings(&presets::TabId::Preset("Web".into()), &draft)
                .and_then(|s| s.folder),
            Some(web_edited_out)
        );
    }

    // The footer showed the checked folders as distinct; a symlink pointed
    // at the other folder since must not add subfolders without asking.
    #[cfg(unix)]
    {
        let (first, second) = (dir.path().join("first"), dir.path().join("second"));
        std::fs::create_dir_all(&first)?;
        std::fs::create_dir_all(&second)?;
        let link = dir.path().join("moving-link");
        std::os::unix::fs::symlink(&second, &link)?;
        e.exports.presets.open(dir.path().join("Link Presets"));
        e.exports.presets.batch_subfolders = true;
        e.exports.presets.save("ToFirst", &settings(&first))?;
        e.exports.presets.save("ToLink", &settings(&link))?;
        e.exports.presets.ticked = [
            presets::TabId::Preset("ToFirst".into()),
            presets::TabId::Preset("ToLink".into()),
        ]
        .into();
        e.exports.scope = e.export_scope().expect("a photo to export");
        let photos = e.exports.scope.photos.clone();
        assert!(
            !e.exports
                .presets
                .shares_folder_cached(&photos, &e.exports.draft)
        );
        std::fs::remove_file(&link)?;
        std::os::unix::fs::symlink(&first, &link)?;
        let err = e
            .export_ticked()
            .expect_err("a changed answer should be shown first");
        assert!(err.contains("folders have changed"), "got: {err}");
        assert!(e.exports.queued.is_empty() && e.exports.presets.later.is_empty());
        // Now shown, it holds; exporting again goes ahead.
        assert!(
            e.exports
                .presets
                .shares_folder_cached(&photos, &e.exports.draft)
        );
        e.export_ticked().map_err(anyhow::Error::msg)?;
        wait(&mut e, &ctx);
        assert_eq!(listing(&first), ["ToFirst", "ToLink"]);
    }
    Ok(())
}

/// A note is the catalog's only: no export writes it, whatever the format
/// and with every metadata option on, while the caption beside it goes in.
#[test]
fn no_export_writes_the_note() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    library.edit_descriptive(
        &ids[..1],
        crate::catalog_session::DescriptiveEdit::Fields {
            texts: vec![
                (crate::metadata::TextField::Title, "Harbour title".into()),
                (
                    crate::metadata::TextField::Caption,
                    "Harbour caption".into(),
                ),
            ],
            note: Some("Private note 7731".into()),
        },
    )?;
    library.select(Some(ids[0]));
    let scope = e.export_scope().expect("a photo to export");
    for format in Format::ALL {
        let out = dir.path().join(format!("{format:?}"));
        let settings = ExportSettings {
            format,
            include: crate::export_settings::Include::All,
            ..settings(&out)
        };
        export(&mut e, scope.clone(), settings)?;
        wait(&mut e, &ctx);
        let [file] = &listing(&out)[..] else {
            panic!("{format:?}: {:?}", listing(&out));
        };
        let bytes = std::fs::read(out.join(file))?;
        let has = |text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
        assert!(!has("Private note 7731"), "{format:?}");
        assert!(!has("7731"), "{format:?}");
        assert!(has("Harbour caption"), "{format:?} writes metadata");
    }
    Ok(())
}

/// Remove Person Info leaves people's keywords out of what an export writes, and
/// keeps the others; off, they go too.
#[test]
fn remove_person_info_leaves_peoples_keywords_out() -> anyhow::Result<()> {
    let (_dir, mut e, ids, _ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    let catalog = library.session.catalog_mut_for_tests();
    catalog.add_keywords(&[ids[0]], &[vec!["Trip".into()]])?;
    catalog.set_finds_people(true)?;
    let saved = catalog.save_face_scans(&[crate::catalog::FaceScan {
        photo: ids[0],
        model: "m".into(),
        identity: crate::storage::Identity {
            size: 1,
            modified_ns: 1,
            prefix_hash: "0".into(),
        },
        size: (800, 600),
        orientation: Some(1),
        faces: vec![crate::catalog::FoundFace {
            bbox: [0.1, 0.1, 0.2, 0.2],
            score: 1.,
            pixels: 100.,
            landmarks: [[0.; 2]; 5],
            embedding: vec![1., 0.],
        }],
    }])?;
    catalog.name_faces(&saved.added, "Ann")?;
    library.select(Some(ids[0]));
    let scope = e.export_scope().expect("the photo");
    let names = |batch: &[BatchPhoto]| -> Vec<String> {
        batch[0]
            .values
            .keywords
            .iter()
            .map(|k| k.path.join("|"))
            .collect()
    };
    assert_eq!(names(&e.batch_photos(&scope, false, true)?), ["Trip"]);
    let mut kept = names(&e.batch_photos(&scope, false, false)?);
    kept.sort();
    assert_eq!(kept, ["People|Ann", "Trip"]);
    // Nor in the file's name: a Keywords token leaves Ann out too.
    let mut named = settings(&_dir.path().join("out"));
    named.choose_tokens("{{com.adobe.keywords}}");
    let mut at = |remove_person: bool| {
        named.remove_person = remove_person;
        named
            .file_name_for(
                &scope.photos[0].source,
                &crate::export_settings::NameContext {
                    index: 0,
                    total: 1,
                    fields: &scope.photos[0].fields,
                },
            )
            .0
    };
    assert_eq!(at(true), "Trip.tif");
    assert_eq!(at(false), "Ann, Trip.tif");
    // A person whose keyword has a comma of its own ("Smith, Ann", as a file's
    // keywords may have it) is left out whole, and a keyword "Smith" is kept.
    {
        let catalog = e
            .core
            .library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests();
        catalog.db_for_tests().execute(
            "UPDATE keywords SET name = 'Smith, Ann' WHERE name = 'Ann'",
            [],
        )?;
        catalog.add_keywords(&[ids[0]], &[vec!["Smith".into()]])?;
    }
    let commas = e.export_scope().expect("the photo");
    named.remove_person = true;
    let name = named
        .file_name_for(
            &commas.photos[0].source,
            &crate::export_settings::NameContext {
                index: 0,
                total: 1,
                fields: &commas.photos[0].fields,
            },
        )
        .0;
    assert_eq!(name, "Smith, Trip.tif");
    // Her keyword stays on the photo once all face data is deleted, and stays out.
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests()
        .delete_face_data()?;
    assert_eq!(
        names(&e.batch_photos(&scope, false, true)?),
        ["Smith", "Trip"]
    );
    Ok(())
}

/// A keyword that names a person only once the Export dialog is open (a face named in
/// another window, say) stays out of the file's name with Remove Person Info, as it
/// stays out of its metadata: the names' keywords are those of the catalog when Export
/// is pressed.
#[test]
fn remove_person_info_leaves_out_a_person_named_after_export_was_chosen() -> anyhow::Result<()> {
    let (dir, mut e, ids, _ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    let catalog = library.session.catalog_mut_for_tests();
    catalog.add_keywords(
        &[ids[0]],
        &[vec!["Trip".into()], vec!["People".into(), "Ann".into()]],
    )?;
    catalog.set_finds_people(true)?;
    library.select(Some(ids[0]));
    let scope = e.export_scope().expect("the photo");
    // Ann is no one yet: the Example names the file by her keyword.
    assert_eq!(
        scope.photos[0].fields.keywords_without_people.as_deref(),
        Some("Ann, Trip")
    );
    // Another connection names a face Ann, by the photo's keyword.
    let mut other = crate::catalog::Catalog::open(dir.path().join("test.rawmakase"))?;
    let saved = other.save_face_scans(&[crate::catalog::FaceScan {
        photo: ids[0],
        model: "m".into(),
        identity: crate::storage::Identity {
            size: 1,
            modified_ns: 1,
            prefix_hash: "0".into(),
        },
        size: (800, 600),
        orientation: Some(1),
        faces: vec![crate::catalog::FoundFace {
            bbox: [0.1, 0.1, 0.2, 0.2],
            score: 1.,
            pixels: 100.,
            landmarks: [[0.; 2]; 5],
            embedding: vec![1., 0.],
        }],
    }])?;
    other.name_faces(&saved.added, "Ann")?;
    let batch = e.batch_photos(&scope, false, true)?;
    let mut named = settings(&dir.path().join("out"));
    named.choose_tokens("{{com.adobe.keywords}}");
    named.remove_person = true;
    let name = named
        .file_name_for(
            &batch[0].source,
            &crate::export_settings::NameContext {
                index: 0,
                total: 1,
                fields: &batch[0].naming,
            },
        )
        .0;
    assert_eq!(name, "Trip.tif");
    // Without Remove Person Info the names are as the Example showed them.
    let kept = e.batch_photos(&scope, false, false)?;
    assert_eq!(kept[0].naming.keywords, "Ann, Trip");
    Ok(())
}

/// Remove Person Info leaves a person's name out of the file written, also where it is a
/// parent of another of the photo's keywords (People > Zelda Quokka > Birthday): that
/// keyword is written alone, without the names down to the person's.
#[test]
fn remove_person_info_leaves_a_person_out_of_keywords_under_them() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    let catalog = library.session.catalog_mut_for_tests();
    catalog.set_finds_people(true)?;
    let saved = catalog.save_face_scans(&[crate::catalog::FaceScan {
        photo: ids[2],
        model: rawmakase_faces::FACES.key(),
        identity: crate::storage::Identity {
            size: 1,
            modified_ns: 1,
            prefix_hash: "0".into(),
        },
        size: (8, 8),
        orientation: Some(1),
        faces: vec![crate::catalog::FoundFace {
            bbox: [0.1, 0.1, 0.5, 0.5],
            score: 1.,
            pixels: 100.,
            landmarks: [[0.; 2]; 5],
            embedding: vec![1., 0.],
        }],
    }])?;
    catalog.name_faces(&saved.added, "Zelda Quokka")?;
    catalog.add_keywords(
        &[ids[2]],
        &[
            vec!["People".into(), "Zelda Quokka".into(), "Birthday".into()],
            vec!["Trip".into()],
        ],
    )?;
    library.select(Some(ids[2]));
    let scope = e.export_scope().expect("the photo");
    let out = dir.path().join("out");
    export(&mut e, scope, settings(&out))?;
    wait(&mut e, &ctx);
    let written = String::from_utf8_lossy(&std::fs::read(out.join("c.tif"))?).into_owned();
    assert!(written.contains("Birthday"), "no keywords written");
    assert!(written.contains("Trip"));
    assert!(!written.contains("Quokka"), "the person's name is written");
    Ok(())
}

/// With Remove Person Info off, the people named in a photo go with it as face regions;
/// on, neither they nor their keywords do.
#[test]
fn people_named_in_a_photo_go_as_face_regions_unless_removed() -> anyhow::Result<()> {
    let (_dir, mut e, ids, _ctx) = editor()?;
    let library = e.core.library.as_mut().unwrap();
    let catalog = library.session.catalog_mut_for_tests();
    catalog.set_finds_people(true)?;
    let saved = catalog.save_face_scans(&[crate::catalog::FaceScan {
        photo: ids[0],
        model: rawmakase_faces::FACES.key(),
        identity: crate::storage::Identity {
            size: 1,
            modified_ns: 1,
            prefix_hash: "0".into(),
        },
        size: (1500, 1000),
        orientation: Some(1),
        faces: vec![crate::catalog::FoundFace {
            bbox: [0.1, 0.2, 0.2, 0.3],
            score: 1.,
            pixels: 100.,
            landmarks: [[0.; 2]; 5],
            embedding: vec![1., 0.],
        }],
    }])?;
    catalog.name_faces(&saved.added, "Ann")?;
    library.select(Some(ids[0]));
    let scope = e.export_scope().expect("the photo");
    let kept = e.batch_photos(&scope, false, false)?;
    assert_eq!(
        kept[0].values.faces,
        [crate::export::assemble::NamedFace {
            name: "Ann".into(),
            bbox: [0.1, 0.2, 0.2, 0.3],
            found: Some((1500, 1000)),
        }]
    );
    assert!(
        e.batch_photos(&scope, false, true)?[0]
            .values
            .faces
            .is_empty()
    );
    // Faces that can't be read stop the export, rather than leave its regions out.
    e.core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .db_for_tests()
        .execute_batch("ALTER TABLE face_scans RENAME TO face_scans_gone")?;
    assert!(e.batch_photos(&scope, false, false).is_err());
    Ok(())
}

/// Multi-tab checked export with a missing extension filter prompts once for
/// the whole batch: Cancel aborts every checked tab without re-opening the
/// preflight modal, and Export Without Filters proceeds across all checked
/// tabs without prompting a second time.
#[test]
fn multi_tab_export_with_missing_filter_prompts_once_and_cancels_all() -> anyhow::Result<()> {
    let (dir, mut e, ids, ctx) = editor()?;
    e.exports.unsaved_settings = true;
    let photo = ids[0];
    let photo_path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(photo)
        .unwrap()
        .path
        .clone();
    let mut recipe = crate::model::recipe::Recipe::default();
    recipe.filters.push(crate::model::filters::FilterInstance {
        instance_id: "f-missing".into(),
        extension_id: "dev.missing.ext".into(),
        filter_id: "grain".into(),
        enabled: true,
        stage: crate::model::filters::FilterStage::Finish,
        params_version: 1,
        seed: 1,
        params: Default::default(),
    });
    let identity = crate::storage::Identity::read(&photo_path)?;
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests()
        .save_edit(
            photo,
            &photo_path,
            &identity,
            &recipe,
            &crate::export_settings::ExportOptions::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
    e.core.library.as_mut().unwrap().select(Some(photo));

    let out = dir.path().join("multi-filter-out");
    e.exports.presets.open(dir.path().join("Export Presets"));
    e.exports.presets.save("Full", &settings(&out))?;
    e.exports.presets.save(
        "Web",
        &ExportSettings {
            format: Format::Jpeg,
            ..settings(&out)
        },
    )?;

    let tick_both = |e: &mut Editor| {
        e.exports.scope = e.export_scope().expect("the photo");
        e.exports.presets.ticked = [
            presets::TabId::Preset("Full".into()),
            presets::TabId::Preset("Web".into()),
        ]
        .into();
    };

    // Cancel aborts both checked tabs; export_later must not re-open the modal.
    tick_both(&mut e);
    e.export_ticked().map_err(anyhow::Error::msg)?;
    assert!(
        e.exports
            .pending
            .as_ref()
            .and_then(|p| p.filter_preflight.as_ref())
            .is_some(),
        "first checked tab pauses on filter preflight"
    );
    assert_eq!(e.exports.presets.later.len(), 1);
    e.resolve_filter_preflight(false);
    e.export_later();
    assert!(
        e.exports.pending.is_none(),
        "Cancel must not re-open filter preflight for remaining checked tabs"
    );
    assert!(e.exports.presets.later.is_empty());
    assert!(e.exports.queued.is_empty());
    assert!(!out.exists());

    // Export Without Filters confirms once and runs both tabs without a second modal.
    tick_both(&mut e);
    e.export_ticked().map_err(anyhow::Error::msg)?;
    assert!(
        e.exports
            .pending
            .as_ref()
            .and_then(|p| p.filter_preflight.as_ref())
            .is_some()
    );
    assert_eq!(e.exports.presets.later.len(), 1);
    e.resolve_filter_preflight(true);
    e.export_later();
    assert!(
        e.exports.pending.is_none(),
        "second checked tab must not prompt for the same filter preflight again"
    );
    assert!(e.exports.presets.later.is_empty());
    wait(&mut e, &ctx);
    assert_eq!(listing(&out), ["Full", "Web"]);
    assert_eq!(listing(&out.join("Full")), ["a.tif"]);
    assert_eq!(listing(&out.join("Web")), ["a.jpg"]);
    Ok(())
}
