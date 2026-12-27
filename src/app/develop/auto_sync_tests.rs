//! Auto Sync driven as a person would: edits of the open photo in Develop, the key,
//! Auto, Undo, the Sync Scope popover and the filmstrip bar's buttons.
use crate::app::develop::settings_transfer::{CopyChoice, Transfer, TransferButtons};
use crate::app::testing::{FocusedButton, labelled, panel_frame, press_and_release};
use crate::app::{Editor, Modal, Module};
use crate::catalog::PhotoId;
use crate::model::recipe::Recipe;
use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

type Photo = (PhotoId, PathBuf);

/// A catalog of `count` small PNGs, each brighter than the one before, its Library
/// and its photos in name order.
fn library_of(
    ctx: &egui::Context,
    count: usize,
) -> anyhow::Result<(tempfile::TempDir, crate::app::library::Library, Vec<Photo>)> {
    let d = tempfile::tempdir()?;
    let folder = d.path().join("photos");
    std::fs::create_dir(&folder)?;
    for i in 0..count {
        let level = 0.25 + 0.6 * i as f32 / count.max(2) as f32;
        image::RgbImage::from_fn(48, 32, |x, y| {
            let v = level * (0.3 + 0.7 * x as f32 / 47.);
            image::Rgb([
                (255. * v) as u8,
                (230. * v) as u8,
                (200. * v * (0.5 + y as f32 / 64.)) as u8,
            ])
        })
        .save(folder.join(format!("{i:03}.png")))?;
    }
    let path = d.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&folder)?;
    let library = crate::app::library::Library::load(&path, ctx.clone())?;
    let mut photos: Vec<Photo> = library
        .session
        .photos()
        .iter()
        .map(|p| (p.id, p.path.clone()))
        .collect();
    photos.sort_by(|a, b| a.1.cmp(&b.1));
    Ok((d, library, photos))
}

fn library(
    ctx: &egui::Context,
) -> anyhow::Result<(tempfile::TempDir, crate::app::library::Library, Vec<Photo>)> {
    library_of(ctx, 3)
}

/// An editor on a catalog of `count` photos, in Develop with nothing open yet.
fn editor_of(count: usize) -> anyhow::Result<(tempfile::TempDir, Editor, Vec<Photo>)> {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let (d, library, photos) = library_of(&ctx, count)?;
    e.set_library(library);
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    Ok((d, e, photos))
}

fn editor() -> anyhow::Result<(tempfile::TempDir, Editor, Vec<Photo>)> {
    editor_of(3)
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

fn open(e: &mut Editor, photo: &Photo) {
    e.open_raw(photo.1.clone(), Some(photo.0));
    wait(e, "the photo to open", |e| {
        !e.core.document.loading() && e.core.document.full().is_some_and(|im| !im.fast)
    });
}

/// An edit of the open photo as a panel makes it, then a frame of the window, which
/// records it as a History step and starts Auto Sync's batch.
fn edit(e: &mut Editor, change: impl FnOnce(&mut Recipe)) {
    e.change_edit(None, change);
    panel_frame(e, Vec::new(), FocusedButton::No);
}

/// Runs frames until Auto Sync has written every step.
fn settle(e: &mut Editor) {
    let until = Instant::now() + Duration::from_secs(60);
    while e.auto_sync_busy() {
        assert!(Instant::now() < until, "Auto Sync never finished");
        e.run_auto_sync();
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Holds each Auto Sync batch until the returned sender lets one go.
fn hold_batches(e: &mut Editor) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel();
    e.auto_sync.gate = Some(Arc::new(Mutex::new(rx)));
    tx
}

fn finish_batch(e: &mut Editor) {
    wait(e, "the batch", |e| !e.core.activity.is_syncing());
}

fn saved(e: &Editor, photo: &Photo) -> Recipe {
    saved_id(e, photo.0, &photo.1)
}

fn saved_id(e: &Editor, id: PhotoId, path: &std::path::Path) -> Recipe {
    let library = e.core.library.as_ref().unwrap();
    let edit = library.session.catalog().load_edit(id, path);
    edit.unwrap().map(|e| e.recipe).unwrap_or_default()
}

fn select(e: &mut Editor, from: &Photo, to: &Photo) {
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(from.0));
    library.select_range_to(to.0);
}

/// Photo `a` open, with `b`, whose own Contrast is +30, and `c` selected with it.
fn three_selected() -> anyhow::Result<(tempfile::TempDir, Editor, Vec<Photo>)> {
    let (d, mut e, photos) = editor()?;
    open(&mut e, &photos[1]);
    edit(&mut e, |r| r.contrast = 0.3);
    assert!(e.flush(), "{}", e.core.messages.line());
    open(&mut e, &photos[0]);
    select(&mut e, &photos[0], &photos[2]);
    assert_eq!(e.sync_target_count(), 2);
    Ok((d, e, photos))
}

/// [`three_selected`] with Auto Sync on, taking Exposure and Grain.
fn auto_syncing() -> anyhow::Result<(tempfile::TempDir, Editor, Vec<Photo>)> {
    let (d, mut e, photos) = three_selected()?;
    let mut chosen = GroupSelection::none();
    chosen.set(SettingGroup::Exposure, GroupInclusion::Included);
    chosen.set(SettingGroup::Grain, GroupInclusion::Included);
    e.core.session.sync_groups = Some(chosen);
    e.core.session.auto_sync = true;
    Ok((d, e, photos))
}

fn undo_entries(e: &Editor) -> usize {
    e.core.undo_log.len().0
}

#[test]
fn with_auto_sync_off_an_edit_changes_only_the_open_photo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    assert!(!e.core.session.auto_sync);
    edit(&mut e, |r| r.exposure = 0.5);
    assert_eq!(e.auto_sync.started, 0);
    assert!(!e.auto_sync_busy() && !e.core.activity.is_syncing());
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.);
    Ok(())
}

/// The key turns Auto Sync on; an Exposure change goes to the other selected photos,
/// which keep their own Contrast; a change in a group outside the sync scope
/// stays on the open photo.
#[test]
fn auto_sync_takes_the_changed_groups_of_the_scope() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    // A scope of Exposure and Grain only: what Auto Sync takes after.
    let mut chosen = GroupSelection::none();
    chosen.set(SettingGroup::Exposure, GroupInclusion::Included);
    chosen.set(SettingGroup::Grain, GroupInclusion::Included);
    e.set_sync_groups(chosen.clone());
    // Choosing the scope writes nothing.
    assert!(!e.core.activity.is_syncing() && !e.auto_sync_busy());

    let keys = egui::Modifiers::COMMAND | egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    crate::app::testing::press(&mut e, egui::Key::A, keys);
    assert!(e.core.session.auto_sync);

    edit(&mut e, |r| r.exposure = 0.5);
    // A fast batch started at the top of `draw` can finish before `draw`'s
    // trailing `run_auto_sync`, so check `started` rather than `auto_sync_busy`.
    assert_eq!(e.auto_sync.started, 1, "{}", e.core.messages.line());
    settle(&mut e);
    for target in &photos[1..] {
        assert_eq!(saved(&e, target).exposure, 0.5);
    }
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);
    assert_eq!(saved(&e, &photos[2]).contrast, 0.);

    // Contrast is not in the scope.
    edit(&mut e, |r| r.contrast = -0.2);
    assert_eq!(e.auto_sync.started, 1);
    assert!(!e.auto_sync_busy());
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);

    // Off again, by the key, an edit stays on the open photo.
    crate::app::testing::press(&mut e, egui::Key::A, keys);
    assert!(!e.core.session.auto_sync);
    edit(&mut e, |r| r.exposure = 1.);
    assert_eq!(e.auto_sync.started, 1);
    assert!(!e.auto_sync_busy());
    assert_eq!(saved(&e, &photos[1]).exposure, 0.5);
    Ok(())
}

/// The sync scope is Sync's own: it starts from Sync's default, not from what
/// Copy chose, and Copy choosing again leaves it as it was.
#[test]
fn the_sync_scope_is_apart_from_copys_groups() -> anyhow::Result<()> {
    let (_d, mut e, _photos) = three_selected()?;
    e.core.session.copy_groups = GroupSelection::all();
    assert_eq!(e.sync_groups(), GroupSelection::sync_default());
    assert!(!e.sync_groups().contains(SettingGroup::Crop));

    let mut chosen = GroupSelection::none();
    chosen.set(SettingGroup::Exposure, GroupInclusion::Included);
    e.set_sync_groups(chosen.clone());
    e.open_copy_dialog(Transfer::Copy);
    if let Some(Modal::CopySettings(dialog)) = &mut e.modal {
        dialog.groups = GroupSelection::none();
    }
    e.close_copy_dialog(CopyChoice::Confirm);
    assert_eq!(e.sync_groups(), chosen);
    Ok(())
}

/// With nothing in the scope, Auto Sync can't be turned on, says why, and
/// turns off when the last setting leaves the scope.
#[test]
fn auto_sync_needs_something_in_the_scope() -> anyhow::Result<()> {
    let (_d, mut e, _photos) = three_selected()?;
    e.set_sync_groups(GroupSelection::none());
    e.toggle_auto_sync();
    assert!(!e.core.session.auto_sync);
    assert!(e.core.messages.line().contains("Sync Scope"));

    e.set_sync_groups(GroupSelection::sync_default());
    e.toggle_auto_sync();
    assert!(e.core.session.auto_sync);
    e.set_sync_groups(GroupSelection::none());
    assert!(!e.core.session.auto_sync);
    Ok(())
}

/// While Auto Sync is on and has photos to write, the other selected photos are
/// linked to the open one in the filmstrip; off, in the Library or with the
/// open photo alone, nothing is linked.
#[test]
fn armed_auto_sync_links_the_other_selected_photos() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let linked = |e: &Editor| -> Vec<bool> {
        let library = e.core.library.as_ref().unwrap();
        photos.iter().map(|p| library.edit_linked(p.0)).collect()
    };
    e.mark_edits_coming();
    assert_eq!(linked(&e), [false, true, true]);

    e.toggle_auto_sync();
    e.mark_edits_coming();
    assert_eq!(linked(&e), [false, false, false]);
    e.toggle_auto_sync();

    e.core.module = Module::Library;
    e.mark_edits_coming();
    assert_eq!(linked(&e), [false, false, false]);
    e.core.module = Module::Develop;

    e.core.library.as_mut().unwrap().select(Some(photos[0].0));
    e.mark_edits_coming();
    assert_eq!(linked(&e), [false, false, false]);

    Ok(())
}

/// One Undo takes back the open photo's step and what Auto Sync wrote with it;
/// one Redo makes both again.
#[test]
fn one_undo_takes_back_the_step_on_every_photo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let before = undo_entries(&e);
    edit(&mut e, |r| r.exposure = 0.5);
    settle(&mut e);
    assert_eq!(undo_entries(&e), before + 1, "one command for the step");
    let exposures = |e: &Editor| {
        (
            e.core.document.edit.recipe().exposure,
            saved(e, &photos[1]).exposure,
            saved(e, &photos[2]).exposure,
        )
    };
    assert_eq!(exposures(&e), (0.5, 0.5, 0.5));
    e.undo();
    assert_eq!(exposures(&e), (0., 0., 0.));
    // Their own Contrast is back as it was too, untouched.
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);
    e.redo();
    assert_eq!(exposures(&e), (0.5, 0.5, 0.5));
    // An Undo made while the batch still runs waits for it, and takes both back.
    let release = hold_batches(&mut e);
    edit(&mut e, |r| r.exposure = 1.);
    assert!(e.auto_sync_busy());
    release.send(())?;
    e.undo();
    assert_eq!(exposures(&e), (0.5, 0.5, 0.5));
    Ok(())
}

/// [`auto_syncing`] with Masking in the scope too, and the open photo's
/// masks "Vignette" and "Glow" written to the other photos.
fn syncing_two_masks() -> anyhow::Result<(tempfile::TempDir, Editor, Vec<Photo>)> {
    let (d, mut e, photos) = auto_syncing()?;
    let mut chosen = e.sync_groups();
    chosen.set(SettingGroup::Masking, GroupInclusion::Included);
    e.set_sync_groups(chosen);
    let named = |name: &str| crate::model::masks::MaskGroup {
        name: name.into(),
        ..shot_masks()[0].clone()
    };
    edit(&mut e, |r| r.masks = vec![named("Vignette"), named("Glow")]);
    settle(&mut e);
    for target in &photos[1..] {
        assert_eq!(mask_names(&saved(&e, target)), ["Vignette", "Glow"]);
    }
    Ok((d, e, photos))
}

fn mask_names(recipe: &Recipe) -> Vec<String> {
    crate::model::masks::display_names(&recipe.masks)
}

/// A frame of the delete prompt alone, as the window draws it, its controls
/// for the test to find.
fn delete_prompt_frame(e: &mut Editor, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    let ctx = e.context.clone();
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200., 800.),
            )),
            events,
            ..Default::default()
        },
        |ui| e.delete_synced_mask_window(ui.ctx()),
    );
    output.textures_delta.clear();
    output.platform_output.accesskit_update.expect("accesskit")
}

/// Answers the delete prompt with the button labelled `answer`.
fn answer_delete_prompt(e: &mut Editor, answer: &str) {
    // The modal is placed in its first frame; its buttons are where the
    // second finds them.
    delete_prompt_frame(e, Vec::new());
    let tree = delete_prompt_frame(e, Vec::new());
    let button = labelled(&tree, answer).unwrap_or_else(|| panic!("no {answer} button"));
    let [down, up] = press_and_release(crate::app::testing::centre(button));
    delete_prompt_frame(e, down);
    delete_prompt_frame(e, up);
    // The step the answer made: recorded, and taken by Auto Sync.
    panel_frame(e, Vec::new(), FocusedButton::No);
    settle(e);
}

/// Deleting a mask Auto Sync carries asks first. Delete from All takes it off
/// every photo; Only This Photo leaves theirs; Cancel deletes nothing.
#[test]
fn deleting_a_synced_mask_asks_whether_the_other_photos_delete_it_too() -> anyhow::Result<()> {
    let (_d, mut e, photos) = syncing_two_masks()?;
    e.ask_to_delete_mask(0);
    let Some(Modal::DeleteSyncedMask(_)) = &e.modal else {
        panic!("no prompt");
    };
    delete_prompt_frame(&mut e, Vec::new());
    let tree = delete_prompt_frame(&mut e, Vec::new());
    let labels: Vec<&str> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
    assert!(
        labels.contains(&"Delete “Vignette” from the other 2 photos too?"),
        "the prompt names the mask and the photos: {labels:?}"
    );
    // Nothing goes until the user answers.
    assert_eq!(
        mask_names(e.core.document.edit.recipe()),
        ["Vignette", "Glow"]
    );

    answer_delete_prompt(&mut e, "Cancel");
    assert!(e.modal.is_none());
    assert_eq!(
        mask_names(e.core.document.edit.recipe()),
        ["Vignette", "Glow"]
    );

    e.ask_to_delete_mask(0);
    answer_delete_prompt(&mut e, "Delete from All");
    assert_eq!(mask_names(e.core.document.edit.recipe()), ["Glow"]);
    for target in &photos[1..] {
        assert_eq!(mask_names(&saved(&e, target)), ["Glow"]);
    }
    assert!(
        e.core
            .messages
            .line()
            .contains("Vignette deleted from 2 photos"),
        "{}",
        e.core.messages.line()
    );

    e.ask_to_delete_mask(0);
    answer_delete_prompt(&mut e, "Only This Photo");
    assert!(e.core.document.edit.recipe().masks.is_empty());
    for target in &photos[1..] {
        assert_eq!(mask_names(&saved(&e, target)), ["Glow"]);
    }
    Ok(())
}

/// A mask picked with clicks never goes to the other photos, so deleting it
/// asks nothing and deletes it here alone.
#[test]
fn deleting_a_mask_that_stays_on_its_photo_asks_nothing() -> anyhow::Result<()> {
    let (_d, mut e, photos) = syncing_two_masks()?;
    let dog = shot_masks()[3].clone();
    edit(&mut e, |r| r.masks.push(dog));
    settle(&mut e);
    e.ask_to_delete_mask(2);
    assert!(e.modal.is_none(), "no prompt");
    assert_eq!(
        mask_names(e.core.document.edit.recipe()),
        ["Vignette", "Glow"]
    );
    settle(&mut e);
    for target in &photos[1..] {
        assert_eq!(mask_names(&saved(&e, target)), ["Vignette", "Glow"]);
    }
    Ok(())
}

/// Removing a mask's last part deletes the mask: that asks first too, and
/// nothing goes until the user answers.
#[test]
fn removing_a_synced_masks_last_part_asks_as_delete_does() -> anyhow::Result<()> {
    let (_d, mut e, photos) = syncing_two_masks()?;
    e.remove_component(0, 0);
    let Some(Modal::DeleteSyncedMask(_)) = &e.modal else {
        panic!("no prompt");
    };
    assert_eq!(
        mask_names(e.core.document.edit.recipe()),
        ["Vignette", "Glow"]
    );
    answer_delete_prompt(&mut e, "Delete from All");
    for target in &photos[1..] {
        assert_eq!(mask_names(&saved(&e, target)), ["Glow"]);
    }
    Ok(())
}

/// A mask outside the sync scope, or deleted with Auto Sync off, is deleted
/// at once: the other photos have nothing to lose.
#[test]
fn deleting_a_mask_auto_sync_leaves_alone_asks_nothing() -> anyhow::Result<()> {
    let (_d, mut e, photos) = syncing_two_masks()?;
    let mut chosen = e.sync_groups();
    chosen.masks_mut().set("Vignette", false);
    e.set_sync_groups(chosen);
    e.ask_to_delete_mask(0);
    assert!(e.modal.is_none());
    assert_eq!(mask_names(e.core.document.edit.recipe()), ["Glow"]);
    panel_frame(&mut e, Vec::new(), FocusedButton::No);
    settle(&mut e);
    assert_eq!(mask_names(&saved(&e, &photos[1])), ["Vignette", "Glow"]);

    e.core.session.auto_sync = false;
    e.ask_to_delete_mask(0);
    assert!(e.modal.is_none());
    assert!(e.core.document.edit.recipe().masks.is_empty());
    Ok(())
}

/// A mask Auto Sync adds to the other photos is said in the status line: it
/// changes them in a way their sliders don't show.
#[test]
fn a_mask_auto_sync_adds_is_said() -> anyhow::Result<()> {
    let (_d, e, _photos) = syncing_two_masks()?;
    let line = e.core.messages.line();
    assert!(line.contains("Vignette added to 2 photos"), "{line}");
    Ok(())
}

/// Copies `exposure` and `contrast` from the open photo, with Copy choosing
/// both, and sets the open photo back to none of them.
fn copy_exposure_and_contrast(e: &mut Editor, exposure: f32, contrast: f32) {
    edit(e, |r| {
        r.exposure = exposure;
        r.contrast = contrast;
    });
    let mut groups = GroupSelection::none();
    groups.set(SettingGroup::Exposure, GroupInclusion::Included);
    groups.set(SettingGroup::Contrast, GroupInclusion::Included);
    e.copy_settings(groups);
    edit(e, |r| {
        r.exposure = 0.;
        r.contrast = 0.;
    });
}

/// In Develop, Paste writes every selected photo: the open one as a History
/// step, the others as a batch, and one Undo takes all of it back.
#[test]
fn paste_writes_every_selected_photo_as_one_undo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    copy_exposure_and_contrast(&mut e, 0.5, -0.2);
    let before = undo_entries(&e);
    e.paste_settings();
    finish_batch(&mut e);
    let pasted = |e: &Editor| {
        (
            e.core.document.edit.recipe().exposure,
            saved(e, &photos[1]).exposure,
            saved(e, &photos[2]).exposure,
        )
    };
    assert_eq!(pasted(&e), (0.5, 0.5, 0.5), "{}", e.core.messages.line());
    assert_eq!(saved(&e, &photos[1]).contrast, -0.2);
    assert_eq!(undo_entries(&e), before + 1, "one command for the Paste");
    e.undo();
    assert_eq!(pasted(&e), (0., 0., 0.));
    assert_eq!(
        saved(&e, &photos[1]).contrast,
        0.3,
        "its own Contrast is back"
    );
    e.redo();
    assert_eq!(pasted(&e), (0.5, 0.5, 0.5));
    Ok(())
}

/// Paste while the open photo is still loading, before it can take its
/// share, waits with a note: the others aren't pasted to without it.
#[test]
fn paste_before_the_open_photo_loads_pastes_to_none() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    copy_exposure_and_contrast(&mut e, 0.5, -0.2);
    e.core.document.reset(Some(photos[0].0));
    e.paste_settings();
    finish_batch(&mut e);
    let line = e.core.messages.line();
    assert!(line.contains("Paste waits for the photo to open"), "{line}");
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.);
    Ok(())
}

/// With Auto Sync on, Paste still carries everything Copy chose to the other
/// photos, not only the groups of the sync scope, and Auto Sync sends nothing
/// of its own for the Paste's step.
#[test]
fn paste_with_auto_sync_on_is_not_filtered_by_the_scope() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    copy_exposure_and_contrast(&mut e, 0.5, -0.2);
    // A scope of Grain alone, then Auto Sync on.
    let mut grain = GroupSelection::none();
    grain.set(SettingGroup::Grain, GroupInclusion::Included);
    e.set_sync_groups(grain);
    e.toggle_auto_sync();
    let started = e.auto_sync.started;
    e.paste_settings();
    finish_batch(&mut e);
    settle(&mut e);
    assert_eq!(e.auto_sync.started, started, "Auto Sync took no part");
    for target in &photos[1..] {
        assert_eq!(saved(&e, target).exposure, 0.5);
        assert_eq!(saved(&e, target).contrast, -0.2);
    }
    Ok(())
}

/// The open photo alone is pasted to as before: a History step, no batch.
#[test]
fn paste_with_nothing_else_selected_changes_only_the_open_photo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    copy_exposure_and_contrast(&mut e, 0.5, -0.2);
    e.core.library.as_mut().unwrap().select(Some(photos[0].0));
    assert_eq!(e.paste_target_count(), 1);
    e.paste_settings();
    assert!(!e.core.activity.is_syncing());
    assert_eq!(e.core.document.edit.recipe().exposure, 0.5);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    Ok(())
}

/// In the Library, Paste writes every selected photo as one batch and one Undo,
/// the active one included.
#[test]
fn the_library_pastes_to_the_selection() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    copy_exposure_and_contrast(&mut e, 0.5, -0.2);
    assert!(e.flush());
    e.core.module = Module::Library;
    select(&mut e, &photos[1], &photos[2]);
    assert_eq!(e.paste_target_count(), 2);
    let before = undo_entries(&e);
    e.paste_settings();
    finish_batch(&mut e);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.5);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.5);
    assert_eq!(saved(&e, &photos[0]).exposure, 0., "not selected");
    assert_eq!(undo_entries(&e), before + 1);
    e.undo();
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.);
    Ok(())
}

/// While a batch writes the other photos, nothing is disabled, no window opens and
/// no message is shown; editing goes on.
#[test]
fn a_batch_runs_without_blocking_the_window() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let release = hold_batches(&mut e);
    let messages = e.core.messages.entry_count();
    edit(&mut e, |r| r.exposure = 0.5);
    assert!(e.auto_sync_busy());
    assert!(!e.core.activity.is_busy(), "the window is not disabled");
    assert!(e.modal.is_none());
    edit(&mut e, |r| r.contrast = 0.4);
    assert_eq!(e.core.document.edit.recipe().contrast, 0.4);
    assert_eq!(
        e.core.messages.entry_count(),
        messages,
        "{}",
        e.core.messages.line()
    );
    release.send(())?;
    settle(&mut e);
    assert_eq!(
        e.core.messages.entry_count(),
        messages,
        "{}",
        e.core.messages.line()
    );
    assert_eq!(saved(&e, &photos[2]).exposure, 0.5);
    Ok(())
}

/// Quick steps made while a batch runs go together in the next one, in order: the
/// other photos end with the last value, and each Undo takes back a batch's steps.
#[test]
fn quick_steps_are_joined_into_the_next_batch() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let release = hold_batches(&mut e);
    for step in 1..=10 {
        edit(&mut e, |r| r.exposure = step as f32 / 10.);
    }
    assert_eq!(
        e.auto_sync.started, 1,
        "one batch runs, the rest wait for it"
    );
    release.send(())?;
    release.send(())?;
    settle(&mut e);
    assert_eq!(e.auto_sync.started, 2);
    assert_eq!(saved(&e, &photos[1]).exposure, 1.);
    assert_eq!(saved(&e, &photos[2]).exposure, 1.);
    // The second batch carried steps 2 to 10.
    e.undo();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.1);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.1);
    e.undo();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.);
    Ok(())
}

/// A mask's rename made while a batch runs goes in a batch of its own, not
/// joined to the steps either side: what it does on a target turns on the
/// masks that target has.
#[test]
fn a_rename_while_a_batch_runs_goes_on_its_own() -> anyhow::Result<()> {
    let (_d, mut e, photos) = syncing_two_masks()?;
    let release = hold_batches(&mut e);
    edit(&mut e, |r| r.exposure = 0.1);
    edit(&mut e, |r| r.exposure = 0.2);
    e.rename_mask(0, "Halo");
    edit(&mut e, |r| r.exposure = 0.3);
    assert_eq!(e.auto_sync.waiting.len(), 3, "0.2, the rename, 0.3");
    for _ in 0..4 {
        release.send(())?;
    }
    settle(&mut e);
    for target in &photos[1..] {
        assert_eq!(mask_names(&saved(&e, target)), ["Halo", "Glow"]);
        assert_eq!(saved(&e, target).exposure, 0.3);
    }
    Ok(())
}

/// A step goes to the photos selected when it was made, even when the selection
/// changes while it waits.
#[test]
fn a_step_goes_to_the_photos_selected_when_it_was_made() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let release = hold_batches(&mut e);
    edit(&mut e, |r| r.exposure = 0.3);
    // Now only `b` with the open photo.
    select(&mut e, &photos[0], &photos[1]);
    edit(&mut e, |r| r.exposure = 0.6);
    release.send(())?;
    release.send(())?;
    settle(&mut e);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.6);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.3);
    Ok(())
}

/// Opening another photo waits until the steps before are written, so a photo
/// they went to opens with them.
#[test]
fn leaving_the_photo_writes_the_waiting_steps_first() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let release = hold_batches(&mut e);
    edit(&mut e, |r| r.exposure = 0.7);
    release.send(())?;
    e.auto_sync.gate = None;
    open(&mut e, &photos[2]);
    assert_eq!(e.core.document.edit.recipe().exposure, 0.7);
    assert!(!e.auto_sync_busy());
    // In the Library too: what was waiting goes.
    select(&mut e, &photos[2], &photos[1]);
    e.core.library.as_mut().unwrap().make_active(photos[2].0);
    edit(&mut e, |r| r.exposure = -0.4);
    e.core.module = Module::Library;
    settle(&mut e);
    assert_eq!(saved(&e, &photos[1]).exposure, -0.4);
    Ok(())
}

/// Auto and Auto White Balance are measured on each photo, as in Lightroom, rather
/// than copied from the open photo; one Undo takes back all of them.
#[test]
fn auto_is_measured_on_each_photo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let auto = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    crate::app::testing::press(&mut e, egui::Key::U, auto);
    wait(&mut e, "Auto", |e| !e.core.document.auto.is_running());
    panel_frame(&mut e, Vec::new(), FocusedButton::No);
    settle(&mut e);
    let own = e.core.document.edit.recipe().exposure;
    let (b, c) = (
        saved(&e, &photos[1]).exposure,
        saved(&e, &photos[2]).exposure,
    );
    assert!(own != 0. && b != 0. && c != 0., "{own} {b} {c}");
    // Brighter photos need less: each has its own.
    assert!(own > b && b > c, "{own} {b} {c}");
    // Of each photo's Auto only the groups Synchronize chose are taken: Contrast is
    // not one, so `b` keeps its own.
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);
    e.undo();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);

    // Auto White Balance goes nowhere while White Balance is not chosen.
    e.start_auto(crate::app::worker::AutoKind::WhiteBalance);
    wait(&mut e, "Auto White Balance", |e| {
        !e.core.document.auto.is_running()
    });
    panel_frame(&mut e, Vec::new(), FocusedButton::No);
    assert_eq!(e.auto_sync.started, 1);
    assert!(!e.auto_sync_busy());
    assert!(saved(&e, &photos[1]).auto_white_balance.is_none());
    e.undo();
    let mut chosen = e.sync_groups();
    chosen.set(SettingGroup::WhiteBalance, GroupInclusion::Included);
    e.core.session.sync_groups = Some(chosen);

    // Auto White Balance from the White Balance menu's Auto.
    e.start_auto(crate::app::worker::AutoKind::WhiteBalance);
    wait(&mut e, "Auto White Balance", |e| {
        !e.core.document.auto.is_running()
    });
    panel_frame(&mut e, Vec::new(), FocusedButton::No);
    settle(&mut e);
    assert_eq!(
        saved(&e, &photos[1]).auto_white_balance.is_some(),
        e.core.document.edit.recipe().auto_white_balance.is_some()
    );
    assert_eq!(saved(&e, &photos[1]).exposure, 0., "only the white balance");
    Ok(())
}

/// Auto for one slider (a Shift-double-click) is measured on each photo, as Auto
/// is, and each takes only that slider, though Synchronize chose the others too.
/// The rest of each photo's settings stay exactly as they were: an AI Remove
/// patch keeps its place among the spots.
#[test]
fn auto_for_one_slider_is_measured_on_each_photo_and_takes_only_it() -> anyhow::Result<()> {
    use crate::model::retouch::{RetouchMode, RetouchOp, RetouchPatch, RetouchShape};
    let (_d, mut e, photos) = auto_syncing()?;
    let samples: Vec<f32> = (0..4 * 3 * 3).map(|i| i as f32 * 0.01).collect();
    let patch = crate::storage::patches::encode(4, 3, &samples)?;
    let patch = RetouchPatch {
        id: crate::storage::mask_assets::register(patch)?,
        width: 4,
        height: 3,
        rect: [0.45, 0.45, 0.55, 0.55],
        generator: "test/remove".into(),
        model: "test".into(),
        ai_denoise: false,
        summary: None,
    };
    let spot = |mode, patch| RetouchOp {
        mode,
        shape: RetouchShape::Spot {
            center: [0.5, 0.5],
            radius: 0.05,
        },
        feather: 0.5,
        opacity: 1.,
        offset: [0.; 2],
        patch,
    };
    open(&mut e, &photos[1]);
    edit(&mut e, |r| {
        r.retouch = vec![
            spot(RetouchMode::Generate, Some(patch.clone())),
            spot(RetouchMode::Heal, None),
        ]
    });
    assert!(e.flush(), "{}", e.core.messages.line());
    open(&mut e, &photos[0]);
    select(&mut e, &photos[0], &photos[2]);
    let b_before = saved(&e, &photos[1]);
    assert_eq!(b_before.retouch.len(), 2, "the spots were saved");
    let mut chosen = e.sync_groups();
    for group in [
        SettingGroup::Contrast,
        SettingGroup::Whites,
        SettingGroup::Vibrance,
    ] {
        chosen.set(group, GroupInclusion::Included);
    }
    e.core.session.sync_groups = Some(chosen);
    let exposure =
        crate::app::develop::auto::AutoSlider::new(crate::model::params::ParameterId::Exposure)
            .expect("Auto sets Exposure");
    e.start_auto(crate::app::worker::AutoKind::Slider(exposure));
    wait(&mut e, "Auto Exposure", |e| {
        !e.core.document.auto.is_running()
    });
    panel_frame(&mut e, Vec::new(), FocusedButton::No);
    settle(&mut e);
    let own = e.core.document.edit.recipe().clone();
    let b = saved(&e, &photos[1]);
    let c = saved(&e, &photos[2]);
    assert!(own.exposure > b.exposure && b.exposure > c.exposure && c.exposure != 0.);
    for r in [&own, &b, &c] {
        assert_eq!((r.whites, r.vibrance), (0., 0.), "only Exposure");
    }
    assert_eq!((own.contrast, b.contrast, c.contrast), (0., 0.3, 0.));
    assert_eq!(
        b,
        Recipe {
            exposure: b.exposure,
            ..b_before
        },
        "Exposure alone"
    );
    e.undo();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    Ok(())
}

/// The Negative panel's Auto is measured on each photo through its own conversion,
/// as Auto is: a roll's frames share their film and base, not their levels. The
/// conversion turned on goes to the others as it is.
#[test]
fn negative_auto_is_measured_on_each_photo() -> anyhow::Result<()> {
    use crate::model::negative::{FilmType, NegativeConversion};
    let (_d, mut e, photos) = auto_syncing()?;
    let mut chosen = e.sync_groups();
    chosen.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
    e.core.session.sync_groups = Some(chosen);
    let unlevelled = NegativeConversion::new(FilmType::BlackWhite);
    edit(&mut e, |r| r.negative = Some(unlevelled.clone()));
    settle(&mut e);
    assert_eq!(saved(&e, &photos[1]).negative, Some(unlevelled.clone()));
    e.start_auto(crate::app::worker::AutoKind::Negative);
    wait(&mut e, "Auto", |e| !e.core.document.auto.is_running());
    panel_frame(&mut e, Vec::new(), FocusedButton::No);
    settle(&mut e);
    let own = e.core.document.edit.recipe().negative.clone().unwrap();
    let (b, c) = (
        saved(&e, &photos[1]).negative.unwrap(),
        saved(&e, &photos[2]).negative.unwrap(),
    );
    for n in [&own, &b, &c] {
        assert_ne!(
            (n.dmin, n.dmax),
            (unlevelled.dmin, unlevelled.dmax),
            "{n:?}"
        );
        assert_eq!((n.film, n.base), (unlevelled.film, unlevelled.base));
    }
    assert!(
        b.dmax != own.dmax && c.dmax != b.dmax,
        "{own:?} {b:?} {c:?}"
    );
    // Only the conversion: `b` keeps its own Contrast.
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);
    e.undo();
    assert_eq!(
        e.core.document.edit.recipe().negative,
        Some(unlevelled.clone())
    );
    assert_eq!(saved(&e, &photos[1]).negative, Some(unlevelled));
    Ok(())
}

/// An editor in Develop on a catalog of an ordinary negative scan (`000.png`) and a
/// scan SilverFast declares linear (`001.tif`), both selected, with Auto Sync on
/// taking Negative Conversion, and the photo `open` (0 or 1) open.
fn ordinary_and_linear_scans(
    open_photo: usize,
) -> anyhow::Result<(tempfile::TempDir, Editor, Vec<Photo>)> {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let d = tempfile::tempdir()?;
    let folder = d.path().join("photos");
    std::fs::create_dir(&folder)?;
    crate::app::testing::negative_scan_png(&folder.join("000.png"), 0.2, 1.4)?;
    crate::app::testing::linear_scan_tif(&folder.join("001.tif"), 0.2, 1.4)?;
    let path = d.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&folder)?;
    let library = crate::app::library::Library::load(&path, ctx)?;
    let mut photos: Vec<Photo> = library
        .session
        .photos()
        .iter()
        .map(|p| (p.id, p.path.clone()))
        .collect();
    photos.sort_by(|a, b| a.1.cmp(&b.1));
    e.set_library(library);
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    open(&mut e, &photos[open_photo]);
    select(&mut e, &photos[open_photo], &photos[1 - open_photo]);
    let mut chosen = GroupSelection::none();
    chosen.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
    e.core.session.sync_groups = Some(chosen);
    e.core.session.auto_sync = true;
    Ok((d, e, photos))
}

/// The metadata the photo at `path` opens with.
fn opened(path: &std::path::Path) -> crate::camera_data::Metadata {
    crate::photo::open_source(
        path,
        &crate::photo::LensProfiles::none(),
        rawmakase_cancel::Cancel::NEVER,
    )
    .unwrap()
    .metadata()
    .clone()
}

/// Auto Sync between an ordinary scan and a scan SilverFast declares linear moves a
/// conversion in the light it was measured in. Levels measured on the ordinary one go
/// to the linear one as they are, as of its current decode, not taken for an earlier
/// release's and carried; Auto measured on each frame levels the linear one on its
/// own decode. Levels in an earlier release's decode of the linear scan are carried
/// on it before they go to the ordinary one.
#[test]
fn auto_sync_moves_a_conversion_between_ordinary_and_linear_scans_in_its_light()
-> anyhow::Result<()> {
    use crate::model::negative::{FilmType, NegativeConversion, ScanDecode};
    let measured = NegativeConversion::from_levels(FilmType::Colour, [0.4; 3], [1.4; 3]);
    // From the ordinary scan: the copying branch, then the measuring one.
    let (_d, mut e, photos) = ordinary_and_linear_scans(0)?;
    let linear = opened(&photos[1].1);
    assert!(linear.linear_scan);
    edit(&mut e, |r| r.negative = Some(measured.clone()));
    settle(&mut e);
    assert_eq!(
        saved(&e, &photos[1]).negative,
        Some(NegativeConversion {
            decode: ScanDecode::Current,
            ..measured.clone()
        })
    );
    e.start_auto(crate::app::worker::AutoKind::Negative);
    wait(&mut e, "Auto", |e| !e.core.document.auto.is_running());
    panel_frame(&mut e, Vec::new(), FocusedButton::No);
    settle(&mut e);
    let levelled = saved(&e, &photos[1]);
    let crate::photo::Opened::Rendered(image) = crate::photo::open_source(
        &photos[1].1,
        &crate::photo::LensProfiles::none(),
        rawmakase_cancel::Cancel::NEVER,
    )?
    else {
        panic!("a TIFF opens rendered");
    };
    let own = crate::develop::auto_negative(&image, &levelled, rawmakase_cancel::Cancel::NEVER)?;
    assert_eq!(levelled.negative, Some(own.conversion));
    assert_eq!(levelled.negative.unwrap().decode, ScanDecode::Current);
    // From the linear scan, levels in its earlier decode.
    let (_d, mut e, photos) = ordinary_and_linear_scans(1)?;
    edit(&mut e, |r| r.negative = Some(measured.clone()));
    settle(&mut e);
    assert_eq!(
        saved(&e, &photos[0]).negative,
        Some(measured.for_photo(&linear))
    );
    Ok(())
}

/// Color clicked in the Negative panel over RAWmakase Color, with Auto Sync taking
/// White Balance, Treatment & Profile and Negative Conversion: the step goes to the
/// other photos as the conversion and the profile, never as a white balance, and the
/// open photo keeps its own exactly. (Temp and Tint read back through RAWmakase
/// Standard came a few thousandths off, so the step took White Balance and replaced
/// the other photos' own.) The open photo is a camera's raw as far as the edit goes;
/// the others are rendered files, so the step's groups are what show it; raws taking
/// the step are [`a_colour_conversion_syncs_to_raws_keeping_their_white_balance`].
#[test]
fn a_colour_conversion_over_rawmakase_color_syncs_no_white_balance() -> anyhow::Result<()> {
    use crate::camera_profiles::open;
    let (_d, mut e, photos) = auto_syncing()?;
    let mut chosen = GroupSelection::none();
    for group in [
        SettingGroup::WhiteBalance,
        SettingGroup::TreatmentAndProfile,
        SettingGroup::NegativeConversion,
    ] {
        chosen.set(group, GroupInclusion::Included);
    }
    e.core.session.sync_groups = Some(chosen);
    let m = crate::camera_data::Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[0.9, -0.3, -0.1], [-0.4, 1.2, 0.2], [-0.1, 0.2, 0.6]],
        source: crate::camera_data::Source::Raw,
        ..e.core.document.metadata.clone().unwrap()
    };
    e.core.document.metadata = Some(m.clone());
    let color = Arc::new(open::color(&m).unwrap());
    edit(&mut e, |r| {
        r.choose_profile(Some(color.clone()), Some(&m));
        r.temperature = 4300.;
        r.tint = 12.;
        r.update_wb(&m);
    });
    settle(&mut e);
    let before = e.core.document.edit.recipe().clone();
    let other = saved(&e, &photos[1]);
    click_negative_colour(&mut e);
    let queued = e
        .auto_sync
        .waiting
        .back()
        .expect("the step waits for its batch");
    assert!(
        !queued.change.groups.contains(SettingGroup::WhiteBalance),
        "{:?}",
        queued.change.groups
    );
    assert!(
        queued
            .change
            .groups
            .contains(SettingGroup::NegativeConversion)
    );
    assert!(
        queued
            .change
            .groups
            .contains(SettingGroup::TreatmentAndProfile)
    );
    let after = e.core.document.edit.recipe().clone();
    assert!(after.negative.is_some());
    assert_eq!(after.profile.as_ref().unwrap().name, open::STANDARD);
    assert_eq!(
        (
            after.wb,
            after.temperature,
            after.tint,
            after.camera_exposure
        ),
        (
            before.wb,
            before.temperature,
            before.tint,
            before.camera_exposure
        )
    );
    // The batch writes the others; a rendered file keeps its own white balance and
    // conversion from a raw's step whatever its groups.
    settle(&mut e);
    let synced = saved(&e, &photos[1]);
    assert_eq!(
        (synced.wb, synced.temperature, synced.tint),
        (other.wb, other.temperature, other.tint)
    );
    Ok(())
}

/// Clicks Color in the Negative panel, with only that panel open at the bottom of
/// Develop so its switch is drawn, and takes the step for Auto Sync as the window's
/// frame takes it, before its batch starts.
fn click_negative_colour(e: &mut Editor) {
    use crate::app::testing::{click, controls_frame};
    let ctx = e.context.clone();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    ctx.data_mut(|d| {
        let collapsed = d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
            crate::app::ui::widgets::collapsed_sections_id(),
        );
        for title in [
            "Basic",
            "Tone Curve",
            "Color Mixer",
            "Color Grading",
            "Detail",
            "Lens Corrections",
            "Transform",
            "Effects",
            "Calibration",
        ] {
            collapsed.insert(title.into());
        }
        d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
            crate::app::ui::widgets::expanded_sections_id(),
        )
        .insert("Negative".into());
    });
    let shown = controls_frame(&ctx, e, vec![]);
    let colour = shown
        .nodes
        .iter()
        .map(|(_, n)| n)
        .filter(|n| n.label() == Some("Color") && n.bounds().is_some())
        .max_by(|a, b| a.bounds().unwrap().y0.total_cmp(&b.bounds().unwrap().y0))
        .cloned()
        .expect("the Negative panel's Color");
    click(&ctx, e, &colour);
    e.sync_undo();
}

/// Color clicked in the Negative panel over RAWmakase Color goes to other raws of the
/// camera with Auto Sync taking White Balance, Treatment & Profile and Negative
/// Conversion: each takes the conversion and its own Color's Standard, and keeps its
/// own white balance and baseline exposure exactly. (Treatment & Profile used to reset
/// each one's baseline and read its gains back through Standard.) A frame converted
/// before, already on RAWmakase Standard, keeps its own Standard, white balance and
/// baseline too.
#[test]
fn a_colour_conversion_syncs_to_raws_keeping_their_white_balance() -> anyhow::Result<()> {
    use crate::camera_profiles::open;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let d = tempfile::tempdir()?;
    let folder = d.path().join("photos");
    std::fs::create_dir(&folder)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    for name in ["a.dng", "b.dng", "c.dng"] {
        std::fs::copy(&chart, folder.join(name))?;
    }
    let path = d.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&folder)?;
    let library = crate::app::library::Library::load(&path, ctx)?;
    let mut photos: Vec<Photo> = library
        .session
        .photos()
        .iter()
        .map(|p| (p.id, p.path.clone()))
        .collect();
    photos.sort_by(|a, b| a.1.cmp(&b.1));
    e.set_library(library);
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    // Each with RAWmakase Color; `b` with a white balance and a baseline of its own,
    // and `c` converted before, so on its own Standard, with its own as well.
    let color =
        |e: &Editor| Arc::new(open::color(e.core.document.metadata.as_ref().unwrap()).unwrap());
    for (photo, own) in [
        (&photos[1], Some((6500., -8.))),
        (&photos[2], Some((5200., 4.))),
        (&photos[0], None),
    ] {
        open(&mut e, photo);
        let m = e.core.document.metadata.clone().unwrap();
        assert!(!m.is_rendered());
        let color = color(&e);
        let converted = photo.0 == photos[2].0;
        edit(&mut e, |r| {
            r.choose_profile(Some(color.clone()), Some(&m));
            let (temperature, tint) = own.unwrap_or((4300., 12.));
            r.temperature = temperature;
            r.tint = tint;
            r.update_wb(&m);
            if own.is_some() {
                r.camera_exposure += 0.3;
            }
            if converted {
                r.set_negative_film(Some(crate::model::negative::FilmType::Colour));
            }
        });
        assert!(e.flush(), "{}", e.core.messages.line());
    }
    let other = saved(&e, &photos[1]);
    let converted = saved(&e, &photos[2]);
    assert_eq!(converted.profile.as_ref().unwrap().name, open::STANDARD);
    select(&mut e, &photos[0], &photos[2]);
    let mut chosen = GroupSelection::none();
    for group in [
        SettingGroup::WhiteBalance,
        SettingGroup::TreatmentAndProfile,
        SettingGroup::NegativeConversion,
    ] {
        chosen.set(group, GroupInclusion::Included);
    }
    e.core.session.sync_groups = Some(chosen);
    e.core.session.auto_sync = true;
    click_negative_colour(&mut e);
    assert_eq!(
        e.core.document.edit.recipe().profile.as_ref().unwrap().name,
        open::STANDARD
    );
    settle(&mut e);
    let synced = saved(&e, &photos[1]);
    assert_eq!(synced.negative, e.core.document.edit.recipe().negative);
    let own_standard = open::standard_of(other.profile.as_deref().unwrap());
    assert_eq!(synced.profile.as_deref(), own_standard.as_ref());
    assert_eq!(
        (
            synced.wb,
            synced.temperature,
            synced.tint,
            synced.camera_exposure
        ),
        (
            other.wb,
            other.temperature,
            other.tint,
            other.camera_exposure
        )
    );
    let kept = saved(&e, &photos[2]);
    assert_eq!(kept.negative, converted.negative);
    assert_eq!(
        (
            &kept.profile,
            kept.wb,
            kept.temperature,
            kept.tint,
            kept.camera_exposure
        ),
        (
            &converted.profile,
            converted.wb,
            converted.temperature,
            converted.tint,
            converted.camera_exposure
        )
    );
    Ok(())
}

/// A step recorded in the frame the photo is left in (a drag still held, an edit
/// just made) goes to the other photos before the save returns.
#[test]
fn leaving_the_photo_writes_the_step_of_the_same_frame() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    e.change_edit(None, |r| r.exposure = 0.4);
    assert!(e.flush(), "{}", e.core.messages.line());
    assert!(!e.auto_sync_busy());
    assert_eq!(saved(&e, &photos[1]).exposure, 0.4);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.4);
    Ok(())
}

/// Undo pressed in the frame of an edit takes back that edit on every photo: it is
/// recorded and written first, never written after it was undone.
#[test]
fn undo_in_the_frame_of_an_edit_takes_it_back_on_every_photo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    e.change_edit(None, |r| r.exposure = 0.4);
    e.undo();
    settle(&mut e);
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.);
    e.redo();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.4);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.4);
    Ok(())
}

/// A step Auto Sync does not take, between steps it does, keeps an Undo of its own:
/// it is never joined into theirs.
#[test]
fn a_step_not_synced_keeps_its_own_undo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let release = hold_batches(&mut e);
    edit(&mut e, |r| r.exposure = 0.1);
    edit(&mut e, |r| r.exposure = 0.2);
    // Contrast is not in the scope.
    edit(&mut e, |r| r.contrast = 0.5);
    edit(&mut e, |r| r.exposure = 0.3);
    for _ in 0..3 {
        release.send(())?;
    }
    settle(&mut e);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.3);
    e.undo();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.2);
    assert_eq!(e.core.document.edit.recipe().contrast, 0.5);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.2);
    e.undo();
    assert_eq!(e.core.document.edit.recipe().contrast, 0.);
    assert_eq!(e.core.document.edit.recipe().exposure, 0.2);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.2);
    Ok(())
}

/// When the photo the step was made on is removed, Undo still takes back what Auto
/// Sync wrote to the others.
#[test]
fn removing_the_source_photo_keeps_the_others_undo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    edit(&mut e, |r| r.exposure = 0.5);
    settle(&mut e);
    e.core.undo_log.forget_photo(photos[0].0);
    e.undo();
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    assert_eq!(saved(&e, &photos[2]).exposure, 0.);
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);
    Ok(())
}

/// Closing waits for Auto Sync as for any batch; a save that can't wait for it
/// long enough is refused, not taken as done.
#[test]
fn closing_and_leaving_wait_for_auto_sync() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let release = hold_batches(&mut e);
    edit(&mut e, |r| r.exposure = 0.5);
    assert_eq!(
        e.closing_waits_for().as_deref(),
        Some(crate::app::work::AUTO_SYNC)
    );
    assert!(e.quitting_would_cut_off_work());
    assert!(!e.flush(), "the batch is still held");
    assert!(
        e.core
            .messages
            .line()
            .contains("Auto Sync is still writing"),
        "{}",
        e.core.messages.line()
    );
    release.send(())?;
    settle(&mut e);
    assert_eq!(e.closing_waits_for(), None);
    assert!(e.flush());
    assert_eq!(saved(&e, &photos[1]).exposure, 0.5);
    Ok(())
}

#[test]
fn with_one_photo_selected_auto_sync_does_nothing() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    e.core.library.as_mut().unwrap().select(Some(photos[0].0));
    edit(&mut e, |r| r.exposure = 0.5);
    assert_eq!(e.auto_sync.started, 0);
    assert!(!e.auto_sync_busy());
    assert_eq!(saved(&e, &photos[1]).exposure, 0.);
    Ok(())
}

/// A History click moves within the open photo's own History and is not synced.
#[test]
fn a_history_click_is_not_synced() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    edit(&mut e, |r| r.exposure = 0.5);
    settle(&mut e);
    let ctx = e.context.clone();
    crate::app::testing::in_edit_frame(&ctx, &mut e, |e| {
        e.core
            .document
            .edit
            .jump(e.core.document.edit.history().start());
    });
    panel_frame(&mut e, Vec::new(), FocusedButton::No);
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
    assert_eq!(e.auto_sync.started, 1);
    assert!(!e.auto_sync_busy());
    assert_eq!(saved(&e, &photos[1]).exposure, 0.5);
    Ok(())
}

/// A virtual copy is a photo of its own; a photo whose file is gone is left as it
/// was, and said quietly.
#[test]
fn copies_are_targets_and_a_missing_file_is_skipped() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let copy = e
        .core
        .library
        .as_mut()
        .unwrap()
        .create_virtual_copy(photos[1].0)?
        .value;
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(photos[0].0));
    library.select_range_to(photos[2].0);
    // Listed after its master, the copy is in the range.
    assert!(library.is_selected(copy));
    std::fs::remove_file(&photos[2].1)?;
    edit(&mut e, |r| r.exposure = 0.5);
    settle(&mut e);
    assert_eq!(saved(&e, &photos[1]).exposure, 0.5);
    assert_eq!(saved_id(&e, copy, &photos[1].1).exposure, 0.5);
    assert!(
        e.core
            .messages
            .line()
            .starts_with("Auto Sync: 002.png not changed"),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

/// A slider step with 200 photos selected costs the frame little: the batch runs
/// apart from it.
#[test]
fn a_step_with_many_photos_selected_does_not_hold_the_frame() -> anyhow::Result<()> {
    let (_d, mut e, photos) = editor_of(200)?;
    open(&mut e, &photos[0]);
    select(&mut e, &photos[0], &photos[199]);
    e.core.library.as_mut().unwrap().make_active(photos[0].0);
    e.core.session.auto_sync = true;
    let frame = Instant::now();
    edit(&mut e, |r| r.exposure = 0.5);
    let frame = frame.elapsed();
    let batch = Instant::now();
    settle(&mut e);
    let batch = batch.elapsed();
    eprintln!("200 photos: the step's frame {frame:?}, the batch {batch:?}");
    assert!(frame < Duration::from_millis(500), "{frame:?}");
    assert_eq!(saved(&e, &photos[199]).exposure, 0.5);
    Ok(())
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

fn click(e: &mut Editor, label: &str) {
    let tree = window(e, Vec::new());
    let node = labelled(&tree, label).unwrap_or_else(|| panic!("no {label}"));
    let [down, up] = press_and_release(crate::app::testing::centre(node));
    window(e, down);
    window(e, up);
}

/// Copy… and Paste; Sync writes the scope to the other selected photos at
/// once, with nothing to open first; the switch beside it turns Auto Sync
/// on and off and writes nothing by itself; the arrow opens Sync Scope,
/// which only sets the scope.
#[test]
fn the_filmstrip_bar_copies_pastes_syncs_and_turns_auto_sync() -> anyhow::Result<()> {
    let (_d, mut e, photos) = editor()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    open(&mut e, &photos[0]);
    e.core.library.as_mut().unwrap().select(Some(photos[0].0));
    let tree = window(&mut e, Vec::new());
    let disabled = |tree: &egui::accesskit::TreeUpdate, label: &str| {
        labelled(tree, label)
            .unwrap_or_else(|| panic!("no {label}"))
            .is_disabled()
    };
    // Nothing copied, and no other photo selected.
    assert!(!disabled(&tree, "Copy…"));
    assert!(disabled(&tree, "Paste"));
    assert!(disabled(&tree, "Sync"));
    let switch = labelled(&tree, "Auto Sync").expect("Auto Sync's switch");
    assert_eq!(switch.role(), egui::accesskit::Role::CheckBox);
    assert!(!disabled(&tree, "Sync Scope"));

    click(&mut e, "Copy…");
    assert!(matches!(&e.modal, Some(Modal::CopySettings(d)) if d.purpose == Transfer::Copy));
    e.close_copy_dialog(CopyChoice::Confirm);
    let tree = window(&mut e, Vec::new());
    assert!(!disabled(&tree, "Paste"));

    let library = e.core.library.as_mut().unwrap();
    library.select_range_to(photos[1].0);
    // Their labels stay as they are whatever is selected.
    let tree = window(&mut e, Vec::new());
    assert!(!disabled(&tree, "Paste"));
    assert!(!disabled(&tree, "Sync"));
    // On, it writes nothing until an edit is made.
    click(&mut e, "Auto Sync");
    assert!(e.core.session.auto_sync);
    assert!(!e.core.activity.is_syncing() && !e.auto_sync_busy() && e.modal.is_none());
    let tree = window(&mut e, Vec::new());
    let switch = labelled(&tree, "Auto Sync").expect("Auto Sync's switch");
    assert_eq!(switch.toggled(), Some(egui::accesskit::Toggled::True));

    // Sync writes at once, with Auto Sync on too, and stays as it is once
    // written: syncing again is still a click.
    click(&mut e, "Sync");
    assert!(e.core.activity.is_syncing() && e.modal.is_none() && !e.sync_scope.open);
    finish_batch(&mut e);
    let tree = window(&mut e, Vec::new());
    assert!(!disabled(&tree, "Sync"));

    // The arrow opens the popover, without a backdrop's modal, and with no
    // Sync Now of its own: Sync is beside the arrow.
    click(&mut e, "Sync Scope");
    assert!(e.sync_scope.open && e.modal.is_none());
    let tree = window(&mut e, Vec::new());
    assert!(labelled(&tree, "Sync Now").is_none());
    assert!(labelled(&tree, "White Clipping").is_some());
    click(&mut e, "Auto Sync");
    assert!(!e.core.session.auto_sync);
    Ok(())
}

/// Auto Sync sends only the edits made while it is on; Sync, with it on,
/// still brings a photo selected afterwards in line with the open one.
#[test]
fn with_auto_sync_on_sync_catches_up_a_photo_selected_later() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    e.core.session.auto_sync = true;
    window(&mut e, Vec::new());
    assert!(!e.auto_sync_busy() && !e.core.activity.is_syncing());
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);
    click(&mut e, "Sync");
    finish_batch(&mut e);
    assert_eq!(saved(&e, &photos[1]).contrast, 0.);
    Ok(())
}

/// The Auto Sync switch's label turns it too, and sits on the switch's
/// middle; the popover is joined to Sync's split button: its left edge on
/// the button's, its bottom on the button's top.
#[test]
fn the_switch_label_turns_auto_sync_and_the_popover_joins_its_button() -> anyhow::Result<()> {
    let (_d, mut e, _photos) = three_selected()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    let tree = window(&mut e, Vec::new());
    let switch = labelled(&tree, "Auto Sync")
        .and_then(|n| n.bounds())
        .expect("Auto Sync's switch");
    let label = egui::pos2(
        switch.x1 as f32 + 20.,
        ((switch.y0 + switch.y1) / 2.) as f32,
    );
    let [down, up] = press_and_release(label);
    window(&mut e, down);
    window(&mut e, up);
    assert!(e.core.session.auto_sync);

    click(&mut e, "Sync Scope");
    window(&mut e, Vec::new());
    let tree = window(&mut e, Vec::new());
    let sync = labelled(&tree, "Sync")
        .and_then(|n| n.bounds())
        .expect("Sync");
    let popover = e
        .context
        .memory(|m| m.area_rect(crate::app::develop::sync_scope::popover_id()))
        .expect("shown");
    let stroke = e.context.global_style().visuals.window_stroke().width;
    assert!(
        (popover.left() - sync.x0 as f32).abs() < 0.5,
        "{popover:?} {sync:?}"
    );
    assert!(
        (popover.bottom() - (sync.y0 as f32 + stroke)).abs() < 0.5,
        "{popover:?} {sync:?}"
    );
    Ok(())
}

/// The popover keeps a change to the scope as it is made, with nothing
/// written; a click outside closes it and keeps the change. With nothing
/// else selected, Sync is off.
#[test]
fn the_scope_popover_keeps_changes_and_closes_outside() -> anyhow::Result<()> {
    let (_d, mut e, photos) = editor()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    open(&mut e, &photos[0]);
    e.core.library.as_mut().unwrap().select(Some(photos[0].0));
    click(&mut e, "Sync Scope");
    assert!(e.sync_scope.open);
    let tree = window(&mut e, Vec::new());
    assert!(labelled(&tree, "Sync").expect("Sync").is_disabled());

    // Named apart from the inspector's Whites slider.
    assert!(e.sync_groups().contains(SettingGroup::Whites));
    click(&mut e, "White Clipping");
    assert!(!e.sync_groups().contains(SettingGroup::Whites));
    assert_eq!(e.core.session.sync_groups, Some(e.sync_groups()));
    assert!(e.sync_scope.open);
    assert!(!e.core.activity.is_syncing() && !e.auto_sync_busy());

    // Beside it, over the photo.
    let popover = e
        .context
        .memory(|m| m.area_rect(crate::app::develop::sync_scope::popover_id()))
        .expect("shown");
    let [down, up] = press_and_release(egui::pos2(popover.right() + 40., popover.center().y));
    window(&mut e, down);
    window(&mut e, up);
    assert!(!e.sync_scope.open);
    assert!(!e.sync_groups().contains(SettingGroup::Whites));
    Ok(())
}

/// The node of the popover's checkbox named `label`, not the inspector's
/// panel of that name.
fn scope_checkbox<'a>(
    tree: &'a egui::accesskit::TreeUpdate,
    label: &str,
) -> Option<&'a egui::accesskit::Node> {
    tree.nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label() == Some(label) && n.role() == egui::accesskit::Role::CheckBox)
}

/// A panel's checkbox checks or clears all of its settings, and its row says
/// what it leaves out; Default goes back to what Sync starts with, and is off
/// while the scope is that; Check None clears it all.
#[test]
fn the_scope_checks_whole_panels_and_goes_back_to_the_default() -> anyhow::Result<()> {
    let (_d, mut e, _photos) = three_selected()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    e.open_sync_scope();
    window(&mut e, Vec::new());
    let tree = window(&mut e, Vec::new());
    assert!(labelled(&tree, "Default").expect("Default").is_disabled());

    let basic = scope_checkbox(&tree, "Basic").expect("Basic's checkbox");
    let [down, up] = press_and_release(crate::app::testing::centre(basic));
    window(&mut e, down);
    window(&mut e, up);
    let basic: Vec<SettingGroup> = SettingGroup::PANELS[0].groups().collect();
    assert!(basic.iter().all(|g| !e.sync_groups().contains(*g)));
    assert!(e.sync_groups().contains(SettingGroup::ToneCurve));
    assert!(e.sync_scope.open);

    let tree = window(&mut e, Vec::new());
    assert!(!labelled(&tree, "Default").expect("Default").is_disabled());
    click(&mut e, "Default");
    assert_eq!(e.sync_groups(), GroupSelection::sync_default());
    click(&mut e, "Check None");
    assert!(e.sync_groups().is_empty());
    Ok(())
}

/// In a window too short for the list it scrolls, and stays in the window,
/// with the Library's Sync Now below it; a setting's checkbox sits under its
/// panel's, indented.
#[test]
fn the_scope_scrolls_and_keeps_sync_now_in_view() -> anyhow::Result<()> {
    let (_d, mut e, _photos) = three_selected()?;
    e.core.module = Module::Library;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    e.open_sync_scope();
    let short = |e: &mut Editor| {
        let ctx = e.context.clone();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400., 520.),
                )),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    };
    short(&mut e);
    let tree = short(&mut e);
    let bounds = |label: &str| {
        let node = labelled(&tree, label).unwrap_or_else(|| panic!("no {label}"));
        node.bounds().expect("drawn")
    };
    let now = bounds("Sync Now");
    assert!(now.y1 <= 520., "Sync Now ends at {}", now.y1);
    let popover = e
        .context
        .memory(|m| m.area_rect(crate::app::develop::sync_scope::popover_id()))
        .expect("shown");
    assert!(popover.top() >= 0., "{popover:?}");
    let panel = scope_checkbox(&tree, "Basic")
        .and_then(|n| n.bounds())
        .expect("Basic");
    let setting = scope_checkbox(&tree, "Treatment & Profile")
        .and_then(|n| n.bounds())
        .expect("Treatment & Profile");
    assert!(setting.x0 > panel.x1, "{panel:?} {setting:?}");
    assert!(setting.y0 >= panel.y1, "{panel:?} {setting:?}");
    Ok(())
}

/// With Develop's filmstrip hidden, Sync Scope opens in the middle of the
/// window, with Sync Now of its own, which writes the other selected photos.
#[test]
fn with_the_filmstrip_hidden_the_scope_opens_in_the_middle_with_sync_now() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    e.change_panels(crate::app::shell::panels::PanelChange::Toggle(
        crate::app::shell::panels::WorkspacePanel::Filmstrip,
    ));
    assert!(!e.panel_shown(crate::app::shell::panels::WorkspacePanel::Filmstrip));
    e.open_sync_scope();
    window(&mut e, Vec::new());
    let tree = window(&mut e, Vec::new());
    assert!(labelled(&tree, "Sync").is_none(), "the bar is hidden");
    let popover = e
        .context
        .memory(|m| m.area_rect(crate::app::develop::sync_scope::popover_id()))
        .expect("shown");
    let middle = egui::pos2(700., 450.);
    assert!(
        (popover.center() - middle).length() < 1.,
        "{popover:?} is not in the middle"
    );
    assert_eq!(saved(&e, &photos[1]).contrast, 0.3);
    click(&mut e, "Sync Now");
    finish_batch(&mut e);
    assert_eq!(saved(&e, &photos[1]).contrast, 0.);
    Ok(())
}

/// What the bar shows `width` points wide: whether the captions show, and Copy's
/// width, when it shows.
fn bar_at(
    library: &mut crate::app::library::Library,
    current: Option<PhotoId>,
    ctx: &egui::Context,
    width: f32,
) -> (bool, Option<f32>) {
    let buttons = TransferButtons {
        can_copy: true,
        can_paste: true,
        paste_targets: 1,
        auto_sync: false,
        sync_targets: 0,
        sync_blocked: Some("Select other photos to sync to"),
        scope_open: false,
        syncing: false,
    };
    let mut tree = None;
    // The bar measures its parts as it draws them; the second frame shows them.
    for _ in 0..3 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 200.),
                )),
                ..Default::default()
            },
            |ui| {
                library.filmstrip_panel(
                    ui,
                    current,
                    crate::app::library::Module::Develop,
                    Some(buttons),
                );
            },
        );
        output.textures_delta.clear();
        tree = output.platform_output.accesskit_update;
    }
    let tree = tree.expect("accessibility is on");
    let captions = labelled(&tree, "All Photographs").is_some();
    let copy = labelled(&tree, "Copy…").map(|n| {
        let b = n.bounds().expect("placed");
        (b.x1 - b.x0) as f32
    });
    (captions, copy)
}

/// Short of room the bar drops its captions first, then shows the buttons as icons,
/// still named, and leaves them out only when even those don't fit (showing
/// whichever captions still fit without pushing metadata controls past the edge).
#[test]
fn a_narrow_bar_drops_the_captions_then_the_labels() -> anyhow::Result<()> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (_d, mut library, photos) = library(&ctx)?;
    library.select(Some(photos[0].0));
    let mut stages = Vec::new();
    let mut width = 1400.;
    while width >= 300. {
        let (captions, copy) = bar_at(&mut library, Some(photos[0].0), &ctx, width);
        let stage = match (captions, copy) {
            (true, Some(w)) if w > 40. => 0,
            (false, Some(w)) if w > 40. => 1,
            (false, Some(_)) => 2,
            (_, None) => 3,
            other => panic!("at {width} pt: {other:?}"),
        };
        if stages.last() != Some(&stage) {
            stages.push(stage);
        }
        width -= 10.;
    }
    assert_eq!(stages, [0, 1, 2, 3]);
    Ok(())
}

/// The filmstrip's bar in Develop with Copy, Paste, Sync and the Auto Sync
/// switch: Auto Sync off; on and writing; with nothing else selected, Sync
/// off; narrow without captions; and narrow with icons, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_filmstrip_bar_buttons() {
    for (name, width, auto_sync, syncing, targets) in [
        ("filmstrip-bar-sync", 1200., false, false, 2),
        ("filmstrip-bar-auto-sync", 1200., true, true, 2),
        ("filmstrip-bar-alone", 1200., false, false, 0),
        ("filmstrip-bar-no-captions", 660., true, false, 2),
        ("filmstrip-bar-icons", 520., false, false, 2),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(width, 150.),
            |e, ctx| {
                let (d, mut library, photos) = library(ctx).unwrap();
                // The catalog outlives the shot's editor.
                std::mem::forget(d);
                library.select(Some(photos[0].0));
                library.select_range_to(photos[2].0);
                // Flagged and rated in full, to show the line clears them.
                library
                    .session
                    .set_ratings(&[(photos[1].0, 5, 1, String::new())])
                    .unwrap();
                e.set_library(library);
                e.core.document.catalog_photo = Some(photos[0].0);
                e.core.module = Module::Develop;
            },
            move |e, ctx| {
                let buttons = TransferButtons {
                    can_copy: true,
                    can_paste: false,
                    paste_targets: 3,
                    auto_sync,
                    sync_targets: targets,
                    sync_blocked: (targets == 0).then_some("Select other photos to sync to"),
                    scope_open: false,
                    syncing,
                };
                let current = e.core.document.catalog_photo;
                let mut library = e.library_host().unwrap();
                if buttons.auto_sync && buttons.sync_targets > 0 {
                    let others = library.selected_photos().into_iter().skip(1).collect();
                    library.set_edits_linked(others);
                }
                crate::app::ui::shots::panel(ctx, width - 20., |ui| {
                    ui.set_height(130.);
                    library.filmstrip_panel(
                        ui,
                        current,
                        crate::app::library::Module::Develop,
                        Some(buttons),
                    );
                });
            },
        );
    }
}

/// The Sync Scope popover above the filmstrip bar, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): with photos to sync to and Auto Sync on; with
/// none; with an empty scope; with nothing to open above, in the middle of
/// the window with Sync Now, and with Sync Now off and why; in a short window, its list
/// scrolling; with a shared look that keeps White Balance and Exposure per
/// photo, in a tall window and a short one; everything checked; from the
/// Library's Sync Settings…, with no Auto Sync; and with the open photo's
/// masks under Masking, one left out, one picked with clicks that stays on
/// its photo and a long name, and with Masking off.
#[test]
fn shots_of_the_sync_scope_popover() {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Masks,
        MasksOff,
        Armed,
        Alone,
        Empty,
        Short,
        Library,
        Centred,
        CentredAlone,
        Look,
        ShortLook,
        All,
    }
    for (name, size, state) in [
        ("sync-scope-armed", egui::vec2(1100., 820.), State::Armed),
        ("sync-scope-alone", egui::vec2(1100., 820.), State::Alone),
        ("sync-scope-empty", egui::vec2(1100., 820.), State::Empty),
        ("sync-scope-short", egui::vec2(1100., 480.), State::Short),
        (
            "sync-scope-centred",
            egui::vec2(1100., 820.),
            State::Centred,
        ),
        (
            "sync-scope-centred-alone",
            egui::vec2(1100., 820.),
            State::CentredAlone,
        ),
        (
            "sync-scope-library",
            egui::vec2(1100., 820.),
            State::Library,
        ),
        ("sync-scope-look", egui::vec2(1100., 820.), State::Look),
        (
            "sync-scope-short-look",
            egui::vec2(1100., 480.),
            State::ShortLook,
        ),
        ("sync-scope-all", egui::vec2(1100., 820.), State::All),
        ("sync-scope-masks", egui::vec2(1100., 900.), State::Masks),
        (
            "sync-scope-masks-off",
            egui::vec2(1100., 900.),
            State::MasksOff,
        ),
    ] {
        crate::app::ui::shots::shot(
            name,
            size,
            move |e, ctx| {
                let (d, mut library, photos) = library(ctx).unwrap();
                // The catalog outlives the shot's editor.
                std::mem::forget(d);
                library.select(Some(photos[0].0));
                if !matches!(state, State::Alone | State::CentredAlone) {
                    library.select_range_to(photos[2].0);
                }
                e.set_library(library);
                e.core.document.catalog_photo = Some(photos[0].0);
                e.core.document.metadata = Some(Default::default());
                e.core.module = if state == State::Library {
                    Module::Library
                } else {
                    Module::Develop
                };
                e.core.session.auto_sync = state == State::Armed;
                let mut look = GroupSelection::sync_default();
                look.set(SettingGroup::WhiteBalance, GroupInclusion::Excluded);
                look.set(SettingGroup::Exposure, GroupInclusion::Excluded);
                match state {
                    State::Empty => e.core.session.sync_groups = Some(GroupSelection::none()),
                    State::Look | State::ShortLook => e.core.session.sync_groups = Some(look),
                    State::All => e.core.session.sync_groups = Some(GroupSelection::all()),
                    _ => {}
                }
                if matches!(state, State::Masks | State::MasksOff) {
                    e.core.document.edit.setup_mut().masks = shot_masks();
                    let mut scope = GroupSelection::sync_default();
                    if state == State::Masks {
                        scope.set(SettingGroup::Masking, GroupInclusion::Included);
                        scope.masks_mut().set("Sky", false);
                    }
                    e.core.session.sync_groups = Some(scope);
                }
                e.open_sync_scope();
            },
            move |e, ctx| {
                if matches!(state, State::Centred | State::CentredAlone) {
                    // The filmstrip hidden: nothing to open above.
                } else if state == State::Library {
                    // The Library's Sync Settings… at the foot of its right panel.
                    let right = ctx.content_rect().right();
                    let bottom = ctx.content_rect().bottom();
                    e.sync_scope_anchor(egui::Rect::from_min_max(
                        egui::pos2(right - 140., bottom - 34.),
                        egui::pos2(right - 12., bottom - 10.),
                    ));
                } else {
                    let buttons = TransferButtons {
                        can_copy: true,
                        can_paste: true,
                        paste_targets: e.paste_target_count(),
                        auto_sync: e.core.session.auto_sync,
                        sync_targets: e.sync_target_count(),
                        sync_blocked: e.sync_now_blocked(e.sync_target_count(), &e.sync_groups()),
                        scope_open: true,
                        syncing: false,
                    };
                    let current = e.core.document.catalog_photo;
                    let mut anchor = None;
                    let mut library = e.library_host().unwrap();
                    egui::Area::new(egui::Id::new("shot-bar"))
                        .fixed_pos(egui::pos2(0., ctx.content_rect().bottom() - 140.))
                        .show(ctx, |ui| {
                            egui::Frame::central_panel(ui.style()).show(ui, |ui| {
                                ui.set_width(ctx.content_rect().width() - 20.);
                                ui.set_height(130.);
                                anchor = library
                                    .filmstrip_panel(
                                        ui,
                                        current,
                                        crate::app::library::Module::Develop,
                                        Some(buttons),
                                    )
                                    .scope_anchor;
                            });
                        });
                    if let Some(anchor) = anchor {
                        e.sync_scope_anchor(anchor);
                    }
                }
                e.sync_scope_window(ctx);
            },
        );
    }
}

/// The prompt for deleting a mask Auto Sync carries, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): to several photos, to one, and of a long name.
#[test]
fn shots_of_the_synced_mask_delete_prompt() {
    for (shot, name, photos) in [
        ("delete-synced-mask", "Vignette", 4),
        ("delete-synced-mask-one", "Radial Gradient 2", 1),
        (
            "delete-synced-mask-long",
            "Face and hands of the woman on the left, warmer",
            12,
        ),
    ] {
        crate::app::ui::shots::shot(
            shot,
            egui::Vec2::new(720., 360.),
            |e, _| {
                e.onboarding.visible = false;
                e.modal = Some(Modal::DeleteSyncedMask(
                    crate::app::develop::tools::mask_tool::SyncedMaskDeletion::for_shot(
                        name, photos,
                    ),
                ));
            },
            |e, ctx| e.delete_synced_mask_window(ctx),
        );
    }
}

/// Masks of every kind the Sync Scope's rows show: two named by their kind,
/// a long name, a Sky, an Object (which stays on its photo) and one saved
/// unnamed by an earlier release.
pub(in crate::app) fn shot_masks() -> Vec<crate::model::masks::MaskGroup> {
    use crate::model::masks::{
        BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_OBJECT, FEATURE_SKY, MaskComponent,
        MaskGroup, MaskShape,
    };
    let radial = MaskShape::Radial {
        center: [0.5; 2],
        radii: [0.4, 0.3],
        angle: 0.,
        feather: 0.6,
    };
    let raster = |feature: &str| {
        MaskShape::Bitmap(BitmapMask {
            id: format!("sha256:{}", "ab".repeat(32)),
            width: 8,
            height: 8,
            sampling: BITMAP_SAMPLING,
            source: Some(BitmapSource {
                feature: feature.into(),
                model: String::new(),
                input: String::new(),
            }),
        })
    };
    let mask = |name: &str, shape: MaskShape| MaskGroup {
        name: name.into(),
        components: vec![MaskComponent::new(shape)],
        ..Default::default()
    };
    vec![
        mask("Radial Gradient", radial.clone()),
        mask(
            "Face and hands of the woman on the left, warmer",
            MaskShape::Brush {
                strokes: Vec::new(),
            },
        ),
        mask("Sky", raster(FEATURE_SKY)),
        mask("Dog", raster(FEATURE_OBJECT)),
        mask(
            "",
            MaskShape::Linear {
                from: [0.5, 0.],
                to: [0.5, 0.4],
            },
        ),
        mask("Radial Gradient 2", radial),
    ]
}

/// The Library with settings copied and two photos selected: Paste and
/// Sync Settings… at the foot of its right panel, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]); and nothing copied, Paste off.
#[test]
fn shots_of_the_library_paste_and_sync_buttons() {
    for (name, copied) in [
        ("library-paste-to-selection", true),
        ("library-paste-nothing-copied", false),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(1200., 760.),
            move |e, ctx| {
                let (d, mut library, photos) = library(ctx).unwrap();
                // The catalog outlives the shot's editor.
                std::mem::forget(d);
                library.select(Some(photos[1].0));
                library.select_range_to(photos[2].0);
                e.set_library(library);
                e.core.module = Module::Library;
                e.onboarding.visible = false;
                if copied {
                    e.core.clipboard = Some(crate::app::develop::settings_transfer::Clipboard {
                        settings: crate::app::develop::settings_transfer::Settings {
                            recipe: Recipe::default(),
                            metadata: Default::default(),
                        },
                        groups: GroupSelection::default(),
                    });
                }
            },
            |e, ctx| {
                let mut ui = egui::Ui::new(
                    ctx.clone(),
                    egui::Id::new("library-paste-shot"),
                    egui::UiBuilder::new()
                        .layer_id(egui::LayerId::background())
                        .max_rect(ctx.content_rect()),
                );
                e.draw(&mut ui);
            },
        );
    }
}

/// Auto Sync steps queued while Read Metadata from Files is reading settle
/// before the reread commits, so a reread of the open photo doesn't abort,
/// and a photo Auto Sync edits meanwhile keeps that edit and is listed.
#[test]
fn auto_sync_waiting_during_reread_settles_before_sidecar_develop_commits() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let (a, b) = (&photos[0], &photos[1]);

    // Case 1: Read Metadata from Files targets B (`open_has_develop == false`)
    // while A is edited in Develop with Auto Sync on.
    let sidecar_b = b.1.with_file_name("001.png.xmp");
    std::fs::write(
        &sidecar_b,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:HasSettings="True" crs:Exposure2012="+1.50"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    e.core.library.as_mut().unwrap().read_metadata_from_files(
        &[b.0],
        Default::default(),
        Default::default(),
    )?;
    // Edit A while reread is active without drawing yet: Auto Sync queues a
    // Waiting batch targeting B that `auto_sync_held()` holds until reread
    // hands off to `flush()`.
    e.change_edit(None, |r| r.exposure = -0.5);
    e.sync_undo();
    assert!(!e.auto_sync.waiting.is_empty());
    assert!(e.core.library.as_ref().unwrap().rereading());

    let ctx = e.context.clone();
    let deadline = Instant::now() + Duration::from_secs(30);
    while e.core.library.as_ref().unwrap().rereading() || e.auto_sync_busy() {
        assert!(Instant::now() < deadline, "reread/auto-sync did not finish");
        ctx.run_ui(egui::RawInput::default(), |ui| {
            e.draw(ui);
        })
        .textures_delta
        .clear();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Auto Sync edited B while its file was read: B keeps that edit (-0.5),
    // with no step of the read's, and is listed.
    {
        let cat = e.core.library.as_ref().unwrap().session.catalog();
        assert_eq!(cat.load_edit(b.0, &b.1)?.unwrap().recipe.exposure, -0.5);
        let history = cat.load_history(b.0).readable()?;
        assert!(
            history
                .as_ref()
                .is_none_or(|h| h.steps.iter().all(|s| s.name != "From Metadata")),
            "{history:?}"
        );
    }
    let Some(crate::app::Modal::ReadMetadataLeftOut(lines, _)) = e.modal.take() else {
        panic!("B is not listed");
    };
    assert_eq!(
        lines,
        [format!(
            "{}: edited while its file was read; read it again",
            b.1.display()
        )]
    );

    // Case 2: Read Metadata from Files targets the open photo A
    // (`open_has_develop == true`) while Auto Sync has a waiting batch.
    e.core.module = Module::Develop;
    select(&mut e, a, &photos[2]);
    let sidecar_a = a.1.with_file_name("000.png.xmp");
    std::fs::write(
        &sidecar_a,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:HasSettings="True" crs:Exposure2012="+1.25"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    e.core.library.as_mut().unwrap().read_metadata_from_files(
        &[a.0],
        Default::default(),
        Default::default(),
    )?;
    e.change_edit(None, |r| r.exposure = -0.25);
    e.sync_undo();
    assert!(!e.auto_sync.waiting.is_empty());
    assert!(e.core.library.as_ref().unwrap().rereading());

    let deadline = Instant::now() + Duration::from_secs(30);
    while e.core.library.as_ref().unwrap().rereading() || e.auto_sync_busy() {
        assert!(Instant::now() < deadline, "second reread did not finish");
        ctx.run_ui(egui::RawInput::default(), |ui| {
            e.draw(ui);
        })
        .textures_delta
        .clear();
        std::thread::sleep(Duration::from_millis(5));
    }
    // A was edited while its file was read: it keeps that edit, synced to B,
    // and is listed.
    wait(&mut e, "A to reopen", |e| {
        e.core.document.full().is_some() && e.core.document.pending_lightroom.is_none()
    });
    assert_eq!(e.core.document.edit.recipe().exposure, -0.25);
    {
        let cat = e.core.library.as_ref().unwrap().session.catalog();
        assert_eq!(cat.load_edit(a.0, &a.1)?.unwrap().recipe.exposure, -0.25);
        assert_eq!(cat.load_edit(b.0, &b.1)?.unwrap().recipe.exposure, -0.25);
    }
    assert!(matches!(
        e.modal.take(),
        Some(crate::app::Modal::ReadMetadataLeftOut(lines, _)) if lines.len() == 1
    ));
    Ok(())
}

/// A synced photo's thumbnail keeps showing its last edit until the new one is
/// rendered, rather than going back to the file's own picture between the two.
#[test]
fn a_synced_thumbnail_keeps_its_edit_until_the_new_one_comes() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let c = photos[2].0;
    let old = image::RgbImage::from_pixel(8, 8, image::Rgb([10, 20, 30]));
    e.core
        .library
        .as_mut()
        .unwrap()
        .cache
        .insert_edited(c, &old);
    edit(&mut e, |r| r.exposure = 0.5);
    settle(&mut e);
    e.mark_edits_coming();
    assert_eq!(saved(&e, &photos[2]).exposure, 0.5);
    let library = e.core.library.as_ref().unwrap();
    assert!(library.cache.has_edited(c), "the old edit stays shown");
    assert!(library.edit_pending(c), "marked as on its way");
    // The new render replaces it and takes the mark away.
    let new = image::RgbImage::from_pixel(8, 8, image::Rgb([90, 90, 90]));
    e.core
        .library
        .as_mut()
        .unwrap()
        .cache
        .insert_edited(c, &new);
    assert!(!e.core.library.as_ref().unwrap().edit_pending(c));
    Ok(())
}

/// The photos a step waits to be written to show it, from the step until their
/// new thumbnail is in; the open photo never does.
#[test]
fn photos_auto_sync_has_yet_to_write_are_marked() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let release = hold_batches(&mut e);
    edit(&mut e, |r| r.exposure = 0.5);
    e.run_auto_sync();
    e.mark_edits_coming();
    let pending = |e: &Editor, p: &Photo| e.core.library.as_ref().unwrap().edit_pending(p.0);
    assert!(pending(&e, &photos[1]) && pending(&e, &photos[2]));
    assert!(!pending(&e, &photos[0]));
    release.send(())?;
    settle(&mut e);
    e.mark_edits_coming();
    // Written; their thumbnails are still on their way.
    assert!(pending(&e, &photos[1]) && pending(&e, &photos[2]));
    let new = image::RgbImage::from_pixel(8, 8, image::Rgb([90, 90, 90]));
    for p in &photos[1..] {
        e.core
            .library
            .as_mut()
            .unwrap()
            .cache
            .insert_edited(p.0, &new);
    }
    assert!(!pending(&e, &photos[1]) && !pending(&e, &photos[2]));
    Ok(())
}

static STANDARD_BUILT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn counting_render(
    item: &crate::app::library::preview_build_worker::Item,
    _: &crate::develop::ExportBackend,
    _: rawmakase_cancel::Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    STANDARD_BUILT.lock().unwrap().push(item.path.clone());
    Ok(image::RgbImage::from_pixel(16, 8, image::Rgb([1, 2, 3])))
}

/// The photos Auto Sync wrote get a Standard preview of their edit when the
/// open photo is left, as the open photo does, so the magnifier shows their
/// edit; none is built for each step while the photo is still being edited.
#[test]
fn leaving_the_photo_builds_the_synced_photos_standard_previews() -> anyhow::Result<()> {
    let (d, mut e, photos) = auto_syncing()?;
    let cache = d.path().join("previews.sqlite3");
    e.core.preview_builds = crate::app::library::preview_build_worker::PreviewBuilds::for_tests(
        crate::catalog::preview_cache::Previews::new(cache),
        counting_render,
    );
    let built = |p: &Photo| {
        STANDARD_BUILT
            .lock()
            .unwrap()
            .iter()
            .filter(|b| **b == p.1)
            .count()
    };
    let idle = |e: &Editor| {
        e.core
            .preview_builds
            .builder
            .as_ref()
            .is_none_or(|builder| builder.idle())
    };
    e.core.stand_ins.in_develop();
    edit(&mut e, |r| r.exposure = 0.5);
    settle(&mut e);
    edit(&mut e, |r| r.exposure = 0.7);
    settle(&mut e);
    wait(&mut e, "the worker", idle);
    assert_eq!(built(&photos[2]), 0, "nothing built while editing");
    // Develop moves on to b: a, and c, which Auto Sync wrote, are built.
    e.core.stand_ins.in_develop();
    open(&mut e, &photos[1]);
    let ctx = e.context.clone();
    let until = Instant::now() + Duration::from_secs(20);
    while built(&photos[0]) < 1 || built(&photos[2]) < 1 || !idle(&e) {
        assert!(
            Instant::now() < until,
            "the Standard previews were never built"
        );
        e.autosave(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(built(&photos[2]), 1);
    // Left again with nothing synced since: nothing more for c.
    e.core.stand_ins.in_develop();
    open(&mut e, &photos[0]);
    wait(&mut e, "the worker", idle);
    assert_eq!(built(&photos[2]), 1);
    Ok(())
}

/// The grid and filmstrip while Auto Sync writes three of the selected photos:
/// marked, darker with a spinner; the open photo and the one not selected as
/// ever. For `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_thumbnails_waiting_for_auto_sync() {
    let size = egui::vec2(1200., 760.);
    crate::app::ui::shots::shot(
        "auto-sync-pending-thumbnails",
        size,
        |e, ctx| {
            let (d, mut library, photos) = library_of(ctx, 6).unwrap();
            std::mem::forget(d);
            for (n, photo) in photos.iter().enumerate() {
                let hue = n as f32 / 6.;
                let image = image::RgbImage::from_fn(360, 240, |x, y| {
                    let t = x as f32 / 359.;
                    let s = y as f32 / 239.;
                    let r = 0.35 + 0.5 * (hue * 6.3 + t * 2.).sin().abs();
                    let g = 0.3 + 0.5 * (1. - s) * (0.6 + 0.4 * t);
                    let b = 0.25 + 0.6 * s * (1. - hue);
                    image::Rgb([(255. * r) as u8, (255. * g) as u8, (255. * b) as u8])
                });
                library.cache.insert_thumb(photo.1.clone(), &image);
            }
            library.select(Some(photos[0].0));
            library.select_range_to(photos[3].0);
            library.make_active(photos[0].0);
            library.set_edits_coming(photos[1..4].iter().map(|p| p.0).collect());
            e.set_library(library);
            e.core.document.catalog_photo = Some(photos[0].0);
            e.core.module = Module::Library;
        },
        move |e, ctx| {
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            egui::Area::new(egui::Id::new("shot-library"))
                .fixed_pos(egui::Pos2::ZERO)
                .show(ctx, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(window), |ui| {
                        e.library_host().unwrap().library_filmstrip(ui);
                        e.library_view(ui, true);
                    });
                });
        },
    );
}

/// The filmstrip's sync lines in Develop, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): at rest, the open photo as Auto Sync's source
/// and four linked photos; and writing, two of them still being written.
#[test]
fn shots_of_the_filmstrip_sync_lines() {
    let size = egui::vec2(1100., 150.);
    for (name, writing) in [
        ("auto-sync-filmstrip-lines", false),
        ("auto-sync-filmstrip-lines-writing", true),
    ] {
        crate::app::ui::shots::shot(
            name,
            size,
            |e, ctx| {
                let (d, mut library, photos) = library_of(ctx, 6).unwrap();
                std::mem::forget(d);
                for (n, photo) in photos.iter().enumerate() {
                    let hue = n as f32 / 6.;
                    let image = image::RgbImage::from_fn(360, 240, |x, y| {
                        let t = x as f32 / 359.;
                        let s = y as f32 / 239.;
                        let r = 0.35 + 0.5 * (hue * 6.3 + t * 2.).sin().abs();
                        let g = 0.3 + 0.5 * (1. - s) * (0.6 + 0.4 * t);
                        let b = 0.25 + 0.6 * s * (1. - hue);
                        image::Rgb([(255. * r) as u8, (255. * g) as u8, (255. * b) as u8])
                    });
                    library.cache.insert_thumb(photo.1.clone(), &image);
                }
                library.select(Some(photos[0].0));
                library.select_range_to(photos[4].0);
                library.make_active(photos[0].0);
                if writing {
                    library.set_edits_coming(photos[3..5].iter().map(|p| p.0).collect());
                }
                library.set_edits_linked(photos[1..5].iter().map(|p| p.0).collect());
                e.set_library(library);
                e.core.document.catalog_photo = Some(photos[0].0);
                e.core.module = Module::Develop;
            },
            move |e, ctx| {
                let current = e.core.document.catalog_photo;
                let mut library = e.library_host().unwrap();
                library.sync_textures(ctx);
                crate::app::ui::shots::panel(ctx, size.x - 20., |ui| {
                    ui.set_height(130.);
                    library.filmstrip_panel(
                        ui,
                        current,
                        crate::app::library::Module::Develop,
                        None,
                    );
                });
            },
        );
    }
}

/// A batch run on the selection (a Sync, a preset, Auto Settings) marks its
/// photos as Auto Sync's do, and its marks go when it ends, however it ends:
/// a cancelled one writes nothing, so nothing is left marked.
#[test]
fn a_running_batch_marks_its_photos_until_it_ends() -> anyhow::Result<()> {
    let (_d, mut e, photos) = three_selected()?;
    let ids: Vec<PhotoId> = photos[1..].iter().map(|p| p.0).collect();
    let progress = crate::app::library::sync::BatchProgress::new("Sync", 2).with_photos(ids);
    assert!(e.core.activity.begin_sync(Arc::new(progress)));
    e.mark_edits_coming();
    let pending = |e: &Editor, p: &Photo| e.core.library.as_ref().unwrap().edit_pending(p.0);
    assert!(pending(&e, &photos[1]) && pending(&e, &photos[2]));
    assert!(!pending(&e, &photos[0]));
    // Cancelled: `synced` ends the batch without writing anything.
    e.core.activity.finish_sync();
    e.mark_edits_coming();
    assert!(!pending(&e, &photos[1]) && !pending(&e, &photos[2]));
    Ok(())
}

fn escape() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Escape closes Sync Scope first, as it would a menu: the tool open under
/// it and Lights Out keep it for the next Escape.
#[test]
fn escape_closes_the_scope_before_a_tool_or_the_lights() -> anyhow::Result<()> {
    use crate::app::develop::state::Tool;
    use crate::app::shell::lights::Lights;
    let (_d, mut e, _photos) = three_selected()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    e.view.set_tool(Tool::Crop);
    e.open_sync_scope();
    window(&mut e, Vec::new());
    window(&mut e, vec![escape()]);
    assert!(!e.sync_scope.open);
    assert!(e.view.is(Tool::Crop), "Crop stays open");
    window(&mut e, vec![escape()]);
    assert!(!e.view.is(Tool::Crop));

    e.core.lights = Lights::Off;
    e.open_sync_scope();
    window(&mut e, Vec::new());
    window(&mut e, vec![escape()]);
    assert!(!e.sync_scope.open);
    assert_eq!(e.core.lights, Lights::Off, "the lights stay out");
    Ok(())
}

/// A panel with some of its settings checked says so to a screen reader: its
/// checkbox is mixed, not unchecked.
#[test]
fn a_partly_checked_panel_reads_as_mixed() -> anyhow::Result<()> {
    use egui::accesskit::Toggled;
    let (_d, mut e, _photos) = three_selected()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    e.open_sync_scope();
    window(&mut e, Vec::new());
    let tree = window(&mut e, Vec::new());
    let basic = scope_checkbox(&tree, "Basic").expect("Basic's checkbox");
    assert_eq!(basic.toggled(), Some(Toggled::True));
    click(&mut e, "White Clipping");
    let tree = window(&mut e, Vec::new());
    let basic = scope_checkbox(&tree, "Basic").expect("Basic's checkbox");
    assert_eq!(basic.toggled(), Some(Toggled::Mixed));
    Ok(())
}

/// A window opened over Sync Scope closes it, as it would a menu, so
/// Escape goes to the window and nothing is left open behind it.
#[test]
fn a_window_opened_over_the_scope_closes_it() -> anyhow::Result<()> {
    let (_d, mut e, _photos) = three_selected()?;
    e.context.enable_accesskit();
    e.context.all_styles_mut(|s| s.animation_time = 0.);
    e.open_sync_scope();
    window(&mut e, Vec::new());
    assert!(e.sync_scope.open);
    e.preferences.open = true;
    window(&mut e, Vec::new());
    assert!(!e.sync_scope.open);
    window(&mut e, vec![escape()]);
    assert!(!e.preferences.open);
    assert!(!e.sync_scope.open);
    Ok(())
}

/// Auto Sync must wait for any queued background autosave on a target photo
/// before reading and writing that target, so neither write overwrites the
/// other.
#[test]
fn auto_sync_waits_for_queued_autosave_on_target_photo() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let ctx = e.context.clone();
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    e.core.autosave = crate::app::develop::autosave::Autosave::gated(gate.clone());

    // Edit photo 0's contrast with Auto Sync off, then move to photo 1 while
    // photo 0's autosave is held at the gate.
    e.core.session.auto_sync = false;
    edit(&mut e, |r| r.contrast = 0.25);
    open(&mut e, &photos[1]);
    assert!(e.core.autosave.busy());

    // Turn Auto Sync on (with photos 0, 1, 2 still selected) and edit photo 1's
    // exposure: Auto Sync must hold its batch targeting photo 0 until photo 0's
    // queued contrast autosave commits.
    e.core.session.auto_sync = true;
    edit(&mut e, |r| r.exposure = 0.7);
    e.run_auto_sync();
    assert!(
        e.auto_sync.running.is_none(),
        "Auto Sync must wait while target photo 0 has a queued autosave"
    );

    // Release the autosave gate and settle both autosave and Auto Sync.
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while (e.core.autosave.busy() || e.auto_sync_busy()) && Instant::now() < deadline {
        e.autosave(&ctx);
        e.run_auto_sync();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!e.core.autosave.busy());
    assert!(!e.auto_sync_busy());

    let saved = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .load_edit(photos[0].0, &photos[0].1)?
        .expect("photo 0 saved");
    assert_eq!(
        saved.recipe.contrast, 0.25,
        "photo 0's own queued edit survived"
    );
    assert_eq!(
        saved.recipe.exposure, 0.7,
        "Auto Sync's exposure change survived"
    );
    Ok(())
}

/// A target photo with a retained failed autosave must be skipped by Auto Sync
/// (with a note, preserving its retained edit) instead of holding Auto Sync
/// and blocking photo navigation indefinitely.
#[test]
fn auto_sync_skips_target_with_failed_autosave_without_blocking_navigation() -> anyhow::Result<()> {
    let (_d, mut e, photos) = auto_syncing()?;
    let ctx = e.context.clone();
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    e.core.autosave = crate::app::develop::autosave::Autosave::gated(gate.clone());

    // Edit photo 0 with Auto Sync off, move to photo 1 while photo 0's save is
    // gated, then replace photo 0 on disk and release the gate so photo 0's
    // background save fails and is retained.
    e.core.session.auto_sync = false;
    edit(&mut e, |r| r.contrast = 0.25);
    open(&mut e, &photos[1]);
    std::fs::write(&photos[0].1, b"replaced photo 0 on disk")?;
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while e.core.autosave.busy() && Instant::now() < deadline {
        e.autosave(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(e.core.autosave.has_failed());

    // Turn Auto Sync on (photos 0, 1, 2 selected), edit photo 1, and move to
    // photo 2: Auto Sync skips photo 0 with a note, writes photo 2, and does
    // not block navigation.
    e.core.session.auto_sync = true;
    edit(&mut e, |r| r.exposure = 0.7);
    assert!(
        e.settle_auto_sync(),
        "failed autosave on Auto Sync target must not block settling"
    );
    assert!(
        e.core
            .messages
            .line()
            .contains("000.png not changed: its earlier edit is not saved yet"),
        "expected note for skipped target, got: {}",
        e.core.messages.line()
    );
    assert_eq!(saved(&e, &photos[2]).exposure, 0.7);
    assert!(
        e.core.unsaved_autosave_for(photos[0].0).is_some(),
        "photo 0's retained failed edit stays intact"
    );

    // Also verify navigation directly settles a waiting batch whose only
    // target has a retained failed save (all targets skipped).
    select(&mut e, &photos[0], &photos[1]);
    edit(&mut e, |r| r.exposure = 0.9);
    e.develop_catalog_photo(photos[2].0);
    assert_eq!(
        e.core.document.catalog_photo,
        Some(photos[2].0),
        "failed autosave on Auto Sync target must not block navigation"
    );
    assert!(
        e.core.unsaved_autosave_for(photos[0].0).is_some(),
        "photo 0's retained failed edit stays intact after all-target skip"
    );
    Ok(())
}

#[test]
fn control_delete_mask_component_does_not_auto_sync_other_photos() -> anyhow::Result<()> {
    use crate::app::shell::commands::{Command, Operation, Target};
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};

    let (_d, mut e, photos) = editor_of(2)?;
    let two_part_mask = || MaskGroup {
        name: "Grad".into(),
        components: vec![
            MaskComponent::new(MaskShape::Linear {
                from: [0.0, 0.0],
                to: [0.5, 0.5],
            }),
            MaskComponent::new(MaskShape::Linear {
                from: [1.0, 0.0],
                to: [0.5, 0.5],
            }),
        ],
        ..Default::default()
    };
    open(&mut e, &photos[1]);
    edit(&mut e, |r| r.masks.push(two_part_mask()));
    assert!(e.flush(), "{}", e.core.messages.line());

    open(&mut e, &photos[0]);
    edit(&mut e, |r| r.masks.push(two_part_mask()));
    assert!(e.flush(), "{}", e.core.messages.line());

    select(&mut e, &photos[0], &photos[1]);
    let mut chosen = GroupSelection::none();
    chosen.set(SettingGroup::Masking, GroupInclusion::Included);
    e.core.session.sync_groups = Some(chosen);
    e.core.session.auto_sync = true;

    let ctx = e.context.clone();
    let state = e.command_state();
    e.execute_command(
        Command {
            operation: Operation::DeleteMask { component: Some(1) },
            target: Target {
                photo_id: state.photo_id,
                generation: Some(state.generation),
                revision: Some(state.revision),
                mask: Some(0),
            },
        },
        &ctx,
    )
    .unwrap();
    settle(&mut e);

    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    assert!(e.modal.is_none());
    assert_eq!(e.auto_sync.started, 0);
    assert_eq!(
        saved(&e, &photos[1]).masks[0].components.len(),
        2,
        "other selected photo must not lose its component via Auto Sync"
    );

    // Undo still restores the deleted component on the open photo.
    e.undo();
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 2);
    Ok(())
}
