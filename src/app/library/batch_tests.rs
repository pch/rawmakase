//! Batch edits from the Library, driven as a person would: the keys and Quick
//! Develop start them on the selection, and each photo ends up as Develop would have
//! made it.
use crate::app::library::sync::{BatchChange, BatchProgress};
use crate::app::{Editor, Modal, Module};
use crate::catalog::PhotoId;
use eframe::egui;
use rawmakase_cancel::Cancel;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A gradient scene of `level` brightness, tinted, with stripes falling 3° to the
/// right for Upright to level, as a PNG.
fn scene(path: &Path, level: f32) {
    let (s, c) = 3f32.to_radians().sin_cos();
    image::RgbImage::from_fn(240, 160, |x, y| {
        let (fx, fy) = (x as f32 - 120., y as f32 - 80.);
        let stripe = if ((-s * fx + c * fy) / 28.).rem_euclid(2.) < 1. {
            1.
        } else {
            0.55
        };
        let v = level * stripe * (0.1 + 0.9 * x as f32 / 239.);
        image::Rgb([
            (255. * v).min(255.) as u8,
            (215. * v).min(255.) as u8,
            (170. * v).min(255.) as u8,
        ])
    })
    .save(path)
    .unwrap();
}

/// A catalog photo and its file.
type Photo = (PhotoId, PathBuf);

/// An editor on a catalog of scenes, `(name, level)`, in the Library.
fn editor_with_scenes(
    scenes: &[(&str, f32)],
) -> anyhow::Result<(tempfile::TempDir, Editor, Vec<Photo>)> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    for (name, level) in scenes {
        scene(&photos.join(name), *level);
    }
    let path = d.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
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
    let library = crate::app::library::Library::load(&path, ctx)?;
    let ids = scenes
        .iter()
        .map(|(name, _)| {
            let p = library
                .session
                .photos()
                .iter()
                .find(|p| p.filename == *name);
            let p = p.unwrap();
            (p.id, p.path.clone())
        })
        .collect();
    e.set_library(library);
    e.core.module = Module::Library;
    e.onboarding.visible = false;
    Ok((d, e, ids))
}

/// Runs the editor's events until `done`, or fails after a minute.
fn wait(e: &mut Editor, what: &str, done: impl Fn(&Editor) -> bool) {
    let ctx = e.context.clone();
    let until = Instant::now() + Duration::from_secs(60);
    while !done(e) {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        e.events(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Opens `photo` in Develop and waits until it is decoded in full and analysed.
fn open(e: &mut Editor, photo: &Photo) {
    e.open_raw(photo.1.clone(), Some(photo.0));
    wait(e, "the photo to open", settled);
}

/// The open photo decoded in full, with nothing still to land on its edit.
fn settled(e: &Editor) -> bool {
    let d = &e.core.document;
    !e.core.document.loading()
        && d.full().is_some_and(|im| !im.fast)
        && d.pending_lightroom.is_none()
        && !d.auto.is_running()
        && !d.upright.is_running()
        && !d.straighten.is_running()
        && !d.edit.recipe().upright.needs_analysis()
        && !d.edit.recipe().straighten_pending()
}

/// Selects the photos from the first of `ids` to the last, the last one active.
fn select(e: &mut Editor, ids: &[PhotoId]) {
    let library = e.core.library.as_mut().unwrap();
    library.select(ids.first().copied());
    if let Some(last) = ids.last().filter(|_| ids.len() > 1) {
        library.select_range_to(*last);
    }
    assert_eq!(library.selected_photos().len(), ids.len());
}

/// Waits for the running batch to report back.
fn finish_batch(e: &mut Editor) {
    wait(e, "the batch", |e| !e.core.activity.is_syncing());
}

fn saved(e: &Editor, photo: &Photo) -> Option<crate::model::recipe::Recipe> {
    let library = e.core.library.as_ref().unwrap();
    let edit = library
        .session
        .catalog()
        .load_edit(photo.0, &photo.1)
        .unwrap();
    edit.map(|e| e.recipe)
}

/// A key pressed in a frame of the whole window.
fn press(e: &mut Editor, key: egui::Key, modifiers: egui::Modifiers) {
    let ctx = e.context.clone();
    let input = egui::RawInput {
        events: vec![
            egui::Event::ModifiersChanged(modifiers),
            egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            },
            // Released, so the next press is not taken for a held key.
            egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: false,
                repeat: false,
                modifiers,
            },
        ],
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| e.draw(ui));
    output.textures_delta.clear();
}

fn preset(name: &str, attrs: &str) -> crate::xmp::Preset {
    let text = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Name="{name}" {attrs}/></rdf:RDF></x:xmpmeta>"#
    );
    crate::xmp::parse(Path::new(&format!("{name}.xmp")), &text).unwrap()
}

/// Shift+Cmd+U in the Library is Auto Settings on every selected photo, the active
/// one included; plain U still unflags, Develop's key stays the open photo's, and
/// the automation command still needs Develop.
#[test]
fn library_auto_settings_key_applies_to_the_whole_selection() -> anyhow::Result<()> {
    let (_d, mut e, photos) =
        editor_with_scenes(&[("a.png", 0.3), ("b.png", 0.6), ("c.png", 0.9)])?;
    let ids: Vec<_> = photos.iter().map(|p| p.0).collect();
    let auto = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    // Nothing selected: nothing to apply to.
    e.core.library.as_mut().unwrap().select(None);
    assert_eq!(e.batch_target_count(), 0);
    press(&mut e, egui::Key::U, auto);
    assert!(!e.core.activity.is_busy());
    // A single photo is a selection too.
    select(&mut e, &ids[..1]);
    assert_eq!(e.batch_target_count(), 1);
    // Two of three, the active one included.
    select(&mut e, &ids[..2]);
    assert_eq!(e.batch_targets().len(), 2);
    press(&mut e, egui::Key::U, auto);
    let progress = e.core.activity.batch().expect("a batch runs");
    assert_eq!(progress.name(), "Auto Settings");
    assert_eq!(progress.counts().1, 2);
    // A second press while it runs starts nothing.
    press(&mut e, egui::Key::U, auto);
    finish_batch(&mut e);
    assert!(saved(&e, &photos[0]).is_some() && saved(&e, &photos[1]).is_some());
    assert!(saved(&e, &photos[2]).is_none());
    assert!(
        e.core
            .messages
            .line()
            .starts_with("Auto Settings: 2 photos changed"),
        "{}",
        e.core.messages.line()
    );
    // Plain U unflags the selection, as before.
    select(&mut e, &ids[2..]);
    e.core
        .library
        .as_mut()
        .unwrap()
        .edit_selection(crate::app::library::photo_metadata::Edit::Flag(1), false)?;
    press(&mut e, egui::Key::U, egui::Modifiers::NONE);
    assert!(!e.core.activity.is_busy());
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(
        library.photo(ids[2]).unwrap().flag,
        0,
        "{}",
        e.core.messages.line()
    );
    // Behind a dialog, the key does nothing.
    e.modal = Some(Modal::RemoveCopy(ids[2]));
    press(&mut e, egui::Key::U, auto);
    assert!(!e.core.activity.is_busy());
    e.modal = None;
    // The automation command keeps its meaning: Auto on the photo open in Develop.
    let ctx = e.context.clone();
    let refused = e.execute_command(
        crate::app::shell::commands::Command::new(crate::app::shell::commands::Operation::Action(
            crate::app::shell::commands::Action::AutoTone,
        )),
        &ctx,
    );
    assert!(refused.is_err());
    assert!(!e.core.activity.is_busy());
    Ok(())
}

/// Cmd+] and Cmd+[ in the Library turn every selected photo a quarter turn, as
/// the Crop panel's buttons turn the open one: one batch, one Undo.
#[test]
fn library_rotate_keys_turn_the_whole_selection_in_one_step() -> anyhow::Result<()> {
    let (_d, mut e, photos) =
        editor_with_scenes(&[("a.png", 0.3), ("b.png", 0.6), ("c.png", 0.9)])?;
    let ids: Vec<_> = photos.iter().map(|p| p.0).collect();
    select(&mut e, &ids[..2]);
    press(&mut e, egui::Key::CloseBracket, egui::Modifiers::COMMAND);
    assert_eq!(
        e.core.activity.batch().expect("a batch runs").name(),
        "Rotate Right"
    );
    finish_batch(&mut e);
    for photo in &photos[..2] {
        let r = saved(&e, photo).expect("saved");
        assert_eq!((r.rotation, r.crop), (1, [0., 0., 1., 1.]), "{photo:?}");
    }
    assert!(saved(&e, &photos[2]).is_none());
    let history = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .load_history(ids[0])
        .readable()
        .unwrap()
        .unwrap();
    let step = history.steps.last().unwrap();
    assert_eq!((step.name.as_str(), step.value.as_str()), ("Crop", ""));
    assert!(
        e.core
            .messages
            .line()
            .starts_with("Rotate Right: 2 photos changed"),
        "{}",
        e.core.messages.line()
    );
    // One Undo turns both back.
    e.undo();
    assert!(photos.iter().all(|p| saved(&e, p).is_none()));
    // Rotate Left turns the other way.
    press(&mut e, egui::Key::OpenBracket, egui::Modifiers::COMMAND);
    finish_batch(&mut e);
    assert_eq!(saved(&e, &photos[0]).unwrap().rotation, 3);
    Ok(())
}

/// Quick Develop's Auto Settings and Saved Preset start the same batch, on the
/// selection, with the preset read when it starts.
#[test]
fn quick_develop_requests_apply_to_the_selection() -> anyhow::Result<()> {
    let (_d, mut e, photos) = editor_with_scenes(&[("a.png", 0.3), ("b.png", 0.6)])?;
    let ids: Vec<_> = photos.iter().map(|p| p.0).collect();
    e.core.presets.library = Arc::new(crate::presets::Library {
        presets: vec![preset("Bright", r#"crs:Exposure2012="+0.50""#)],
        errors: Vec::new(),
    });
    select(&mut e, &ids);
    e.quick_develop_request(super::QuickRequest::Preset(0));
    assert_eq!(
        e.core.activity.batch().unwrap().name(),
        "Apply Preset: Bright"
    );
    // The library changing while it runs does not change what it applies.
    e.core.presets.library = Arc::new(crate::presets::Library::default());
    finish_batch(&mut e);
    for photo in &photos {
        assert_eq!(saved(&e, photo).unwrap().exposure, 0.5);
    }
    let library = e.core.library.as_ref().unwrap();
    let history = library
        .session
        .catalog()
        .load_history(ids[0])
        .readable()
        .unwrap()
        .unwrap();
    let step = history.steps.last().unwrap();
    assert_eq!(
        (step.name.as_str(), step.value.as_str()),
        ("Preset", "Bright")
    );
    // One Undo reverts both.
    e.undo();
    assert!(photos.iter().all(|p| saved(&e, p).is_none()));
    assert!(
        e.core.messages.line().contains("Apply Preset: Bright"),
        "{}",
        e.core.messages.line()
    );
    e.quick_develop_request(super::QuickRequest::AutoSettings);
    assert_eq!(e.core.activity.batch().unwrap().name(), "Auto Settings");
    finish_batch(&mut e);
    Ok(())
}

/// Each photo gets what Develop's Auto gives it: a copy of the open photo ends up
/// with exactly the open photo's Auto, the others with their own.
#[test]
fn batch_auto_settings_matches_develops_auto() -> anyhow::Result<()> {
    let (_d, mut e, photos) =
        editor_with_scenes(&[("a.png", 0.45), ("b.png", 0.45), ("c.png", 0.9)])?;
    open(&mut e, &photos[0]);
    e.start_auto(crate::app::worker::AutoKind::Settings);
    wait(&mut e, "Auto", |e| !e.core.document.auto.is_running());
    let develop = e.core.document.edit.recipe().clone();
    assert_ne!(develop.exposure, 0.);
    e.core.module = Module::Library;
    select(&mut e, &[photos[1].0, photos[2].0]);
    e.start_batch(BatchChange::AutoSettings);
    finish_batch(&mut e);
    assert_eq!(saved(&e, &photos[1]).unwrap(), develop);
    assert_ne!(saved(&e, &photos[2]).unwrap().exposure, develop.exposure);
    Ok(())
}

/// A preset applied to a selection gives each photo what a click in Develop's
/// Presets panel gives it: sparse settings, explicit zeros, a profile this photo
/// lacks, Auto Settings, Auto white balance, Auto black & white and Upright.
#[test]
fn batch_preset_matches_the_preset_clicked_in_develop() -> anyhow::Result<()> {
    let presets = [
        preset("Sparse", r#"crs:Exposure2012="+0.50""#),
        preset("Zeros", r#"crs:Contrast2012="0" crs:Shadows2012="0""#),
        preset(
            "Missing Profile",
            r#"crs:CameraProfile="Adobe Standard" crs:Clarity2012="20""#,
        ),
        preset("Auto", r#"crs:AutoTone="True""#),
        preset("Auto WB", r#"crs:WhiteBalance="Auto""#),
        preset(
            "Auto BW",
            r#"crs:ConvertToGrayscale="True" crs:AutoGrayscaleMix="True""#,
        ),
        preset("Level", r#"crs:PerspectiveUpright="3""#),
        preset("Switched Off", r#"crs:Sharpness="90""#),
    ];
    let names: Vec<String> = (0..presets.len())
        .flat_map(|i| [format!("d{i}.png"), format!("b{i}.png")])
        .collect();
    let scenes: Vec<(&str, f32)> = names.iter().map(|n| (n.as_str(), 0.6)).collect();
    let (_d, mut e, photos) = editor_with_scenes(&scenes)?;
    e.core.presets.library = Arc::new(crate::presets::Library {
        presets: presets.to_vec(),
        errors: Vec::new(),
    });
    // Both photos of each pair start from the same edit, which a preset's zeros
    // must replace and whose Detail panel is off.
    let m = crate::photo::open_source(
        &photos[0].1,
        &crate::photo::LensProfiles::none(),
        Cancel::NEVER,
    )?
    .metadata()
    .clone();
    let mut start = crate::model::recipe::Recipe::with_profiles(&m, &[]);
    start.contrast = 0.3;
    start.shadows = 0.2;
    start.panels.set(
        crate::model::panels::Panel::Detail,
        crate::model::panels::PanelState::Off,
    );
    {
        let library = e.core.library.as_mut().unwrap();
        for (id, path) in &photos {
            library.session.save_edit(
                *id,
                path,
                &crate::storage::Identity::read(path)?,
                &start,
                &Default::default(),
                crate::catalog::HistoryUpdate::Keep,
            )?;
        }
    }
    for (i, pair) in photos.chunks(2).enumerate() {
        let (develop_photo, batch_photo) = (&pair[0], &pair[1]);
        // A click in Develop, as a frame of the window makes it.
        open(&mut e, develop_photo);
        e.apply_preset(i)?;
        wait(&mut e, "the preset's analysis", settled);
        let develop = e.core.document.edit.recipe().clone();
        assert_ne!(develop, start, "{}", presets[i].name);
        // The same preset on the other photo, from the Library.
        e.core.module = Module::Library;
        select(&mut e, &[batch_photo.0]);
        e.quick_develop_request(super::QuickRequest::Preset(i));
        finish_batch(&mut e);
        assert_eq!(
            saved(&e, batch_photo).unwrap(),
            develop,
            "{}: {}",
            presets[i].name,
            e.core.messages.line()
        );
    }
    Ok(())
}

/// The open photo can be one of the photos changed: it is saved first, opens again
/// with what the batch wrote, and stays as it was when the batch is cancelled.
#[test]
fn the_open_photo_is_saved_first_and_opens_again() -> anyhow::Result<()> {
    let (_d, mut e, photos) = editor_with_scenes(&[("a.png", 0.3), ("b.png", 0.8)])?;
    let ids: Vec<_> = photos.iter().map(|p| p.0).collect();
    open(&mut e, &photos[0]);
    e.change_edit(None, |r| {
        r.effects.clarity = 0.4;
    });
    assert!(e.core.document.edit.save_state().needs_save());
    e.core.module = Module::Library;
    select(&mut e, &ids);
    // Cancelled: nothing changes, and the open photo keeps its edit, now saved.
    e.start_batch(BatchChange::AutoSettings);
    assert!(!e.core.document.edit.save_state().needs_save());
    assert_eq!(saved(&e, &photos[0]).unwrap().effects.clarity, 0.4);
    assert!(e.core.activity.batch().unwrap().cancel());
    finish_batch(&mut e);
    assert!(
        e.core.messages.line().contains("cancelled"),
        "{}",
        e.core.messages.line()
    );
    assert_eq!(saved(&e, &photos[0]).unwrap().exposure, 0.);
    assert!(saved(&e, &photos[1]).is_none());
    assert!(!e.core.document.loading());
    assert_eq!(e.core.document.edit.recipe().effects.clarity, 0.4);
    // Applied: the open photo opens again with Auto, its clarity kept.
    e.start_batch(BatchChange::AutoSettings);
    finish_batch(&mut e);
    assert!(e.core.document.loading(), "the open photo opens again");
    wait(&mut e, "the photo to open again", settled);
    let written = saved(&e, &photos[0]).unwrap();
    assert_ne!(written.exposure, 0.);
    assert_eq!(written.effects.clarity, 0.4);
    assert_eq!(*e.core.document.edit.recipe(), written);
    Ok(())
}

/// An open edit that can't be saved holds the batch back: nothing starts.
#[test]
fn an_open_edit_that_cannot_be_saved_holds_the_batch() -> anyhow::Result<()> {
    let (_d, mut e, photos) = editor_with_scenes(&[("a.png", 0.3), ("b.png", 0.8)])?;
    select(&mut e, &[photos[0].0, photos[1].0]);
    // An edit of a photo no longer in the catalog: saving it fails.
    e.core.document.catalog_photo = Some(PhotoId(9999));
    e.core.document.opened_at(photos[0].1.clone());
    e.core.document.edit.setup_mut().exposure = 0.3;
    e.core.document.edit.save_state_mut().mark_changed();
    e.start_batch(BatchChange::AutoSettings);
    assert!(!e.core.activity.is_busy());
    assert!(photos.iter().all(|p| saved(&e, p).is_none()));
    Ok(())
}

/// The progress window's Cancel ends nothing by itself: the batch stays running
/// until its worker reports back, and once it saves Cancel is refused.
#[test]
fn cancel_waits_for_the_worker() {
    let mut activity = crate::app::activity::Activity::default();
    let progress = Arc::new(BatchProgress::new("Auto Settings", 3));
    assert!(activity.begin_sync(progress.clone()));
    assert!(progress.cancel());
    assert!(activity.is_syncing() && activity.holds_catalog_writes());
    assert_eq!(
        activity.batch().unwrap().stage(),
        crate::app::library::sync::BatchStage::Cancelling
    );
    activity.finish_sync();
    assert!(!activity.is_busy());
}

/// While Auto or Auto Straighten is still to land on the open photo, a batch that
/// would change it waits: the photo opens again after the batch, and what landed
/// meanwhile would be lost.
#[test]
fn a_batch_waits_for_auto_or_straighten_on_the_open_photo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = editor_with_scenes(&[("a.png", 0.3), ("b.png", 0.8)])?;
    select(&mut e, &[photos[0].0, photos[1].0]);
    e.core.document.catalog_photo = Some(photos[0].0);
    assert_eq!(e.batch_target_count(), 2);
    let _straighten = e.core.document.straighten.start();
    assert_eq!(e.batch_target_count(), 0);
    e.start_batch(BatchChange::AutoSettings);
    assert!(!e.core.activity.is_busy());
    e.core.document.straighten = Default::default();
    let _auto = e.core.document.auto.start();
    assert_eq!(e.batch_target_count(), 0);
    e.core.document.auto = Default::default();
    // Not selected, the open photo holds nothing back.
    select(&mut e, &[photos[1].0]);
    let _straighten = e.core.document.straighten.start();
    assert_eq!(e.batch_target_count(), 1);
    Ok(())
}

/// A catalog of black & white negatives, `(name, thin, dense, converted)`, the
/// converted ones sharing the conversion synced from one frame: its folder, the
/// catalog file and the photos, in the order given.
fn negatives_catalog(
    frames: &[(&str, f32, f32, bool)],
) -> anyhow::Result<(tempfile::TempDir, PathBuf, Vec<Photo>)> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    for (name, thin, dense, _) in frames {
        match name.ends_with(".tif") {
            true => crate::app::testing::linear_scan_tif(&photos.join(name), *thin, *dense)?,
            false => crate::app::testing::negative_scan_png(&photos.join(name), *thin, *dense)?,
        }
    }
    let path = d.path().join("test.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    let all = catalog.photos()?;
    let mut ids = Vec::new();
    for (name, _, _, converted) in frames {
        let p = all.iter().find(|p| p.filename == *name).unwrap();
        if *converted {
            crate::app::testing::save_conversion(
                &mut catalog,
                p.id,
                &p.path,
                crate::app::testing::synced_conversion(),
            )?;
        }
        ids.push((p.id, p.path.clone()));
    }
    Ok((d, path, ids))
}

/// An editor on [`negatives_catalog`]'s catalog, in the Library. Accessibility is
/// on, so Quick Develop's buttons can be found.
fn editor_with_negatives(
    frames: &[(&str, f32, f32, bool)],
) -> anyhow::Result<(tempfile::TempDir, Editor, Vec<Photo>)> {
    let (d, path, ids) = negatives_catalog(frames)?;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.set_library(crate::app::library::Library::load(&path, ctx)?);
    e.core.module = Module::Library;
    e.onboarding.visible = false;
    Ok((d, e, ids))
}

/// A frame of the whole window given `events`, and its accessibility tree.
fn window(e: &mut Editor, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400., 900.),
            )),
            events,
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}

/// Quick Develop's Auto Negative Levels, whether it can be clicked; clicked when
/// `click`.
fn negative_levels_button(e: &mut Editor, click: bool) -> bool {
    use crate::app::testing::{centre, labelled, press_and_release};
    // The panels take their size on the first frame.
    window(e, Vec::new());
    let tree = window(e, Vec::new());
    let button = labelled(&tree, super::NEGATIVE_LEVELS).expect("Quick Develop's button");
    let enabled = !button.is_disabled();
    if click {
        let [down, up] = press_and_release(centre(button));
        window(e, down);
        window(e, up);
    }
    enabled
}

fn history_steps(e: &Editor, photo: &Photo) -> Vec<(String, String)> {
    let library = e.core.library.as_ref().unwrap();
    let history = library.session.catalog().load_history(photo.0).readable();
    history
        .unwrap()
        .map(|h| h.steps.into_iter().map(|s| (s.name, s.value)).collect())
        .unwrap_or_default()
}

/// A roll converted from one frame, selected in the Library: Quick Develop's Auto
/// Negative Levels gives each converted frame its own levels, as the Negative
/// panel's Auto would, with one History step each; a flat frame is named in the
/// status line and left as it was, a photo without a conversion is left alone (and
/// not counted), and one Undo takes the batch back. With nothing selected, the button
/// is disabled.
#[test]
fn quick_develops_auto_negative_levels_levels_each_converted_frame() -> anyhow::Result<()> {
    let (_d, mut e, photos) = editor_with_negatives(&[
        ("a.png", 0.1, 0.8, true),
        ("b.png", 0.4, 1.8, true),
        ("flat.png", 0.6, 0.6, true),
        ("plain.png", 0.3, 1.4, false),
    ])?;
    let ids: Vec<_> = photos.iter().map(|p| p.0).collect();
    e.core.library.as_mut().unwrap().select(None);
    assert!(!negative_levels_button(&mut e, true));
    assert!(!e.core.activity.is_busy());
    select(&mut e, &ids);
    let undo = e.core.undo_log.len().0;
    assert!(negative_levels_button(&mut e, true));
    let progress = e.core.activity.batch().expect("a batch runs");
    assert_eq!(progress.name(), "Auto Negative Levels");
    // Only the converted frames are measured.
    assert_eq!(progress.counts().1, 3);
    finish_batch(&mut e);
    let line = e.core.messages.line().to_owned();
    assert!(
        line.starts_with("Auto Negative Levels: 2 photos changed")
            && line.contains("flat.png not changed: The frame is too flat"),
        "{line}"
    );
    let shared = crate::app::testing::synced_conversion();
    let mut levels = Vec::new();
    for photo in &photos[..2] {
        let n = saved(&e, photo).unwrap().negative.unwrap();
        assert_eq!((n.film, n.base), (shared.film, shared.base));
        assert_ne!((n.dmin, n.dmax), (shared.dmin, shared.dmax));
        levels.push((n.dmin, n.dmax));
        assert_eq!(
            history_steps(&e, photo),
            [("Negative".to_owned(), "Auto".to_owned())]
        );
    }
    assert_ne!(levels[0], levels[1]);
    assert_eq!(
        saved(&e, &photos[2]).unwrap().negative,
        Some(shared.clone())
    );
    assert!(saved(&e, &photos[3]).is_none());
    assert!(history_steps(&e, &photos[2]).is_empty() && history_steps(&e, &photos[3]).is_empty());
    // One Undo for the batch.
    assert_eq!(e.core.undo_log.len().0, undo + 1);
    e.undo();
    for photo in &photos[..2] {
        assert_eq!(saved(&e, photo).unwrap().negative, Some(shared.clone()));
    }
    Ok(())
}

/// Auto Negative Levels on a scan SilverFast declares linear whose conversion an
/// earlier release saved, its base picked in that release's decode: the frame is
/// levelled as Develop's Auto levels it, on the linear decode with the base carried
/// into it, and saved as of that decode.
#[test]
fn auto_negative_levels_carries_a_linear_scans_earlier_conversion() -> anyhow::Result<()> {
    use crate::model::negative::ScanDecode;
    let (_d, mut e, photos) =
        editor_with_negatives(&[("a.png", 0.1, 0.8, true), ("scan.tif", 0.2, 1.4, true)])?;
    let ids: Vec<PhotoId> = photos.iter().map(|p| p.0).collect();
    select(&mut e, &ids);
    assert!(negative_levels_button(&mut e, true));
    finish_batch(&mut e);
    let shared = crate::app::testing::synced_conversion();
    let opened = crate::photo::open_source(
        &photos[1].1,
        &crate::photo::LensProfiles::none(),
        rawmakase_cancel::Cancel::NEVER,
    )?;
    let crate::photo::Opened::Rendered(image) = opened else {
        panic!("a TIFF opens rendered");
    };
    assert!(image.metadata.linear_scan);
    let levelled = saved(&e, &photos[1]).unwrap();
    let want = crate::develop::auto_negative(&image, &levelled, rawmakase_cancel::Cancel::NEVER)?
        .conversion;
    let got = levelled.negative.unwrap();
    assert_eq!(got.decode, ScanDecode::Current);
    assert_eq!(got.base, shared.for_photo(&image.metadata).base);
    assert_eq!(got, want);
    // The ordinary frame is levelled as before, in its own decode.
    let ordinary = saved(&e, &photos[0]).unwrap().negative.unwrap();
    assert_eq!(
        (ordinary.base, ordinary.decode),
        (shared.base, ScanDecode::Earlier)
    );
    Ok(())
}

/// With no selected photo converted, Auto Negative Levels starts nothing and the
/// status line says why.
#[test]
fn auto_negative_levels_without_a_converted_photo_says_why() -> anyhow::Result<()> {
    let (_d, mut e, photos) =
        editor_with_negatives(&[("a.png", 0.1, 0.8, false), ("b.png", 0.4, 1.8, false)])?;
    select(&mut e, &[photos[0].0, photos[1].0]);
    assert!(negative_levels_button(&mut e, true));
    assert!(!e.core.activity.is_busy());
    let line = e.core.messages.line();
    assert!(
        line.contains("none of the selected photos has a negative conversion"),
        "{line}"
    );
    assert!(photos.iter().all(|p| saved(&e, p).is_none()));
    Ok(())
}

/// The open photo's conversion, not saved yet, counts: it is saved first, levelled
/// with the others, and opens again with its levels.
#[test]
fn auto_negative_levels_saves_the_open_photo_first() -> anyhow::Result<()> {
    let (_d, mut e, photos) =
        editor_with_negatives(&[("a.png", 0.1, 0.8, false), ("b.png", 0.4, 1.8, true)])?;
    open(&mut e, &photos[0]);
    e.change_edit(None, |r| {
        r.negative = Some(crate::app::testing::synced_conversion());
    });
    assert!(e.core.document.edit.save_state().needs_save());
    e.core.module = Module::Library;
    select(&mut e, &[photos[0].0, photos[1].0]);
    e.quick_develop_request(super::QuickRequest::NegativeLevels);
    assert_eq!(e.core.activity.batch().expect("a batch runs").counts().1, 2);
    finish_batch(&mut e);
    assert!(
        e.core
            .messages
            .line()
            .starts_with("Auto Negative Levels: 2 photos changed"),
        "{}",
        e.core.messages.line()
    );
    wait(&mut e, "the photo to open again", settled);
    let written = saved(&e, &photos[0]).unwrap();
    let shared = crate::app::testing::synced_conversion();
    assert_ne!(
        written.negative.as_ref().map(|n| (n.dmin, n.dmax)),
        Some((shared.dmin, shared.dmax))
    );
    assert_eq!(*e.core.document.edit.recipe(), written);
    Ok(())
}

/// Quick Develop with Auto Negative Levels under Auto Settings, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): with a roll selected, with
/// nothing selected (disabled), and after a click on photos none of which has a
/// conversion, the status line saying why.
#[test]
fn shots_of_quick_develops_auto_negative_levels() -> anyhow::Result<()> {
    let (_d, catalog, photos) = negatives_catalog(&[
        ("roll-01.png", 0.1, 0.8, true),
        ("roll-02.png", 0.4, 1.8, true),
        ("roll-03.png", 0.3, 1.4, true),
        ("digital-01.png", 0.3, 1.4, false),
        ("digital-02.png", 0.2, 1.2, false),
    ])?;
    let window = |e: &mut Editor, ctx: &egui::Context| {
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::new("quick-develop-shot"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::background())
                .max_rect(ctx.content_rect()),
        );
        e.draw(&mut ui);
    };
    for (name, selected, click) in [
        ("quick-develop-negative-levels", &photos[..3], false),
        (
            "quick-develop-negative-levels-disabled",
            &photos[..0],
            false,
        ),
        (
            "quick-develop-negative-levels-none-converted",
            &photos[3..],
            true,
        ),
    ] {
        let ids: Vec<PhotoId> = selected.iter().map(|p| p.0).collect();
        crate::app::ui::shots::shot(
            name,
            egui::vec2(1200., 760.),
            |e, ctx| {
                let library =
                    crate::app::library::Library::load(&catalog, ctx.clone()).expect("the catalog");
                e.set_library(library);
                e.core.module = Module::Library;
                e.onboarding.visible = false;
                if ids.is_empty() {
                    e.core.library.as_mut().unwrap().select(None);
                } else {
                    select(e, &ids);
                }
                if click {
                    e.quick_develop_request(super::QuickRequest::NegativeLevels);
                }
            },
            window,
        );
    }
    Ok(())
}
