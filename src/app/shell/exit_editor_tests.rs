//! Editor tests of `exit`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;

#[test]
fn quitting_saves_an_edit_still_waiting_for_autosave() -> anyhow::Result<()> {
    // Quit on macOS (Cmd-Q) closes the window without a close request, so only the
    // exit hook sees it; the close guard's flush never runs.
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let path = d.path().join("photos/a.RAF");
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.opened_at(path.clone());
    let before = e.core.document.edit.recipe().clone();
    e.core.document.edit.setup_mut().exposure = 0.7;
    e.commit_edit(before, None);
    assert!(e.core.document.edit.save_state().needs_save());
    eframe::App::on_exit(&mut e, None);
    assert!(!e.core.document.edit.save_state().needs_save());
    let library = e.core.library.as_ref().unwrap();
    let saved = library.session.catalog().load_edit(ids[0], &path)?.unwrap();
    assert_eq!(saved.recipe.exposure, 0.7);
    Ok(())
}

/// An editor showing a catalog photo with an edit not saved yet, on a catalog whose
/// saves stall, as on a network share that stopped answering.
fn editor_with_a_stalled_catalog() -> anyhow::Result<(tempfile::TempDir, Editor)> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.opened_at(d.path().join("photos/a.RAF"));
    e.core.autosave = crate::app::develop::autosave::Autosave::stalled();
    let before = e.core.document.edit.recipe().clone();
    e.core.document.edit.setup_mut().exposure = 0.7;
    e.commit_edit(before, None);
    Ok((d, e))
}

#[test]
fn an_editor_quitting_leaves_another_tests_export_in_place() -> anyhow::Result<()> {
    // Tests share one process: an editor's exit sequence deleting every export
    // still being written failed a parallel test's export (missing file).
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("export.tif");
    let image = crate::rendered::Rendered {
        width: 2,
        height: 2,
        pixels: vec![[0.5; 3]; 4],
    };
    let staged = crate::export::stage(
        &path,
        &image,
        &Default::default(),
        &Default::default(),
        &Default::default(),
    )?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.exit_within(std::time::Duration::from_secs(3));
    crate::storage::persist(staged.file, &path, crate::export::Replace::NoClobber)?;
    assert!(path.exists());
    Ok(())
}

#[test]
fn quitting_gives_up_on_a_save_the_catalog_does_not_answer() -> anyhow::Result<()> {
    let (_d, mut e) = editor_with_a_stalled_catalog()?;
    let started = std::time::Instant::now();
    e.exit_within(std::time::Duration::from_millis(100));
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
    assert!(e.core.document.edit.save_state().needs_save());
    Ok(())
}

#[test]
fn closing_while_the_catalog_does_not_answer_keeps_the_window_open() -> anyhow::Result<()> {
    let (_d, mut e) = editor_with_a_stalled_catalog()?;
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(close_request(), |ui| e.pending_work(ui.ctx()));
    output.textures_delta.clear();
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(e.core.close.is_confirming_work());
    assert!(e.core.autosave.busy(), "the save goes on");
    // Closes once the save is done, without asking again.
    assert!(e.core.close.is_waiting_for_work());
    assert!(e.core.close.deadline().is_none());
    assert!(e.core.document.edit.save_state().needs_save());
    Ok(())
}

#[test]
fn closing_during_a_folder_change_waits_for_it_then_closes() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    assert!(e.core.activity.begin_folder_change());
    assert!(e.quitting_would_cut_off_work());
    let commands = |e: &mut Editor, input| {
        let mut output = ctx.run_ui(input, |ui| e.pending_work(ui.ctx()));
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone()
    };
    assert!(commands(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose));
    assert!(e.core.close.is_confirming_work());
    // Still running: the window stays open and asks nothing more.
    assert!(!commands(&mut e, Default::default()).contains(&egui::ViewportCommand::Close));
    // Once the catalog opens again, the close goes ahead.
    e.core.activity.finish_dialog();
    assert!(commands(&mut e, Default::default()).contains(&egui::ViewportCommand::Close));
    assert!(!e.core.close.is_confirming_work());
}

#[test]
fn closing_anyway_does_not_wait_for_a_folder_change() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    assert!(e.core.activity.begin_folder_change());
    // Close anyway, as the question offers: the next close goes ahead.
    e.core.close.request_close_anyway();
    let mut output = ctx.run_ui(close_request(), |ui| e.pending_work(ui.ctx()));
    output.textures_delta.clear();
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(e.core.close.deadline().is_some());
    assert!(!e.core.close.is_close_anyway(), "for that close only");
}

/// With Ask before quitting on, a close is refused until it is answered: Cancel
/// (or Escape) keeps the window open and saves or stops nothing, and the next
/// close asks again; once answered Quit, the close goes ahead as before.
#[test]
fn ask_before_quitting_holds_the_close_until_answered() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            confirm_quit: true,
            ..Default::default()
        },
        None,
    );
    let commands = |e: &mut Editor, input| {
        let mut output = ctx.run_ui(input, |ui| e.pending_work(ui.ctx()));
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone()
    };
    let asked = commands(&mut e, close_request());
    assert!(asked.contains(&egui::ViewportCommand::CancelClose));
    assert!(e.core.close.is_asking_to_quit());
    assert!(
        e.core.close.deadline().is_none(),
        "nothing is stopped or saved yet"
    );
    let mut escape = egui::RawInput::default();
    escape.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    });
    assert!(!commands(&mut e, escape).contains(&egui::ViewportCommand::Close));
    assert!(!e.core.close.is_asking_to_quit(), "Escape cancels");
    assert!(commands(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose));
    assert!(
        e.core.close.is_asking_to_quit(),
        "the next close asks again"
    );
    // Answered Quit: the close it sends goes through the guard.
    assert!(e.core.close.answer_quit(true));
    assert!(!commands(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose));
    assert!(e.core.close.deadline().is_some());
}

/// The question is modal: the workspace's own keys (Escape restoring hidden
/// panels, for one) wait while it is open.
#[test]
fn the_quit_question_is_modal() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    assert!(!e.workspace_modal());
    e.core.close.set_confirm_quit(true);
    assert_eq!(
        e.core.close.on_close_requested(),
        crate::app::shell::close::CloseDecision::AskQuit
    );
    assert!(e.workspace_modal());
}

/// Without Ask before quitting, the default, a close goes ahead at once.
#[test]
fn quitting_asks_nothing_by_default() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    assert!(!e.core.close.confirm_quit());
    let mut output = ctx.run_ui(close_request(), |ui| e.pending_work(ui.ctx()));
    output.textures_delta.clear();
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!e.core.close.is_asking_to_quit());
    assert!(e.core.close.deadline().is_some());
}

/// Quit answered, then Keep editing in the pending work's window: the next
/// close asks again.
#[test]
fn keep_editing_after_quit_asks_again_next_time() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            confirm_quit: true,
            ..Default::default()
        },
        None,
    );
    assert!(e.core.activity.begin_folder_change());
    assert!(e.core.close.answer_quit(true));
    let mut output = ctx.run_ui(close_request(), |ui| e.pending_work(ui.ctx()));
    output.textures_delta.clear();
    assert!(
        e.core.close.is_confirming_work(),
        "the folder change holds the close"
    );
    e.keep_editing();
    e.core.activity.finish_dialog();
    let mut output = ctx.run_ui(close_request(), |ui| e.pending_work(ui.ctx()));
    output.textures_delta.clear();
    assert!(e.core.close.is_asking_to_quit());
}

/// The input of a frame in which the window is asked to close.
fn close_request() -> egui::RawInput {
    let mut input = egui::RawInput::default();
    input.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            events: vec![egui::ViewportEvent::Close],
            ..Default::default()
        },
    );
    input
}

#[test]
fn quitting_waits_for_every_worker_it_stops() -> anyhow::Result<()> {
    let (_d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let waited = e.exit_within(std::time::Duration::from_secs(20));
    assert_eq!(waited.detached, 0);
    assert!(waited.finished > 0);
    Ok(())
}

/// The edit's first save fails after an earlier one succeeded: a quit from the Dock
/// must reach the close guard, which keeps the window open and the edit unsaved.
#[test]
fn a_quit_with_an_edit_whose_next_save_fails_keeps_the_window_open() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"identity fixture")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let l = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let id = l.session.photos()[0].id;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(l);
    editor.core.document.catalog_photo = Some(id);
    editor.core.document.opened_at(photo.clone());
    editor.core.document.edit.save_state_mut().mark_changed();
    assert!(editor.flush());
    assert!(!editor.quitting_would_cut_off_work());
    // A copy shown keeps its saved name as the draft: nothing to save. A name
    // being typed is saved by the guard too.
    let mut library = editor.library_host().unwrap();
    let copy = library.create_virtual_copy(id)?.value;
    let saved_name = library.photo(copy).unwrap().copy_name.clone();
    library.set_copy_name_draft(copy, &saved_name);
    assert!(!editor.quitting_would_cut_off_work());
    editor
        .library_host()
        .unwrap()
        .set_copy_name_draft(copy, "B&W");
    assert!(editor.quitting_would_cut_off_work());
    editor.library_host().unwrap().discard_drafts();
    // The catalog stops taking edits; the next change is not saved yet.
    editor
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .db_for_tests()
        .execute_batch(
            "CREATE TRIGGER no_edits BEFORE UPDATE OF recipe ON photos
             BEGIN SELECT RAISE(ABORT, 'read-only'); END;",
        )?;
    editor.core.document.edit.change(None, |r| r.exposure = 1.);
    assert!(editor.quitting_would_cut_off_work());
    // The close the Dock's quit turns into: the guard tries to save, fails, and asks.
    let mut output = ctx.run_ui(close_request(), |ui| editor.pending_work(ui.ctx()));
    output.textures_delta.clear();
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(editor.core.close.is_confirming_work());
    assert!(editor.core.document.edit.save_state().needs_save());
    let saved = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .load_edit(id, &photo)?
        .unwrap();
    assert_eq!(saved.recipe.exposure, 0.);
    Ok(())
}

#[test]
fn catalog_folder_dialog_holds_the_close_guard() -> anyhow::Result<()> {
    use crate::app::shell::dialogs::{CatalogDialog, FolderAction};
    let (_d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    assert!(e.begin_catalog_dialog(&CatalogDialog::Folder(FolderAction::Add)));
    assert!(
        e.quitting_would_cut_off_work(),
        "CatalogDialog::Folder must hold the close guard"
    );
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(close_request(), |ui| e.pending_work(ui.ctx()));
    output.textures_delta.clear();
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::CancelClose)
    );
    e.core.activity.finish_dialog();
    assert!(!e.quitting_would_cut_off_work());
    Ok(())
}

#[test]
fn close_without_saving_clears_close_after_work() -> anyhow::Result<()> {
    use egui_kittest::kittest::Queryable;
    let (_d, mut e) = editor_with_a_stalled_catalog()?;
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(close_request(), |ui| e.pending_work(ui.ctx()));
    output.textures_delta.clear();
    assert!(e.core.close.is_confirming_work());
    assert!(e.core.close.is_waiting_for_work());
    assert!(e.core.autosave.busy());
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, e: &mut Editor| {
            e.pending_work(ui.ctx());
        },
        e,
    );
    harness.run();
    harness.get_by_label("Close without saving").click();
    harness.run();
    assert!(!harness.state().core.close.is_confirming_work());
    assert!(
        !harness.state().core.close.is_waiting_for_work(),
        "Close without saving must clear waiting_for_work"
    );
    Ok(())
}

#[test]
fn cancel_jobs_invalidates_magnifier_task() {
    use std::sync::atomic::Ordering;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let (_id, cancel) = e.preview.magnifier.task.start();
    let (_before_id, before_cancel) = e.preview.before_magnifier.task.start();
    assert!(!cancel.load(Ordering::Relaxed));
    assert!(!before_cancel.load(Ordering::Relaxed));
    e.cancel_jobs();
    assert!(
        cancel.load(Ordering::Relaxed),
        "cancel_jobs must invalidate preview.magnifier.task"
    );
    assert!(
        before_cancel.load(Ordering::Relaxed),
        "cancel_jobs must invalidate preview.before_magnifier.task"
    );
}

/// Helper running one frame of [`Editor::pending_work`] and returning its root
/// viewport commands.
fn run_pending_work(e: &mut Editor, input: egui::RawInput) -> Vec<egui::ViewportCommand> {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(input, |ui| e.pending_work(ui.ctx()));
    output.textures_delta.clear();
    output.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .clone()
}

/// Ask before quitting answered Quit survives WaitingForWork and auto-close:
/// once the blocking work ends, the re-requested close proceeds without asking
/// "Quit RAWmakase?" a second time.
#[test]
fn ask_before_quitting_survives_waiting_for_work_and_auto_closes() {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            confirm_quit: true,
            ..Default::default()
        },
        None,
    );
    assert!(e.core.activity.begin_folder_change());

    // First close asks "Quit RAWmakase?".
    assert!(
        run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(e.core.close.is_asking_to_quit());
    assert!(!e.core.close.is_confirming_work());

    // Answering Quit sends Close and records quit_answered.
    assert!(e.core.close.answer_quit(true));
    assert!(e.core.close.quit_answered());

    // Next close sees the running folder change and waits for it.
    assert!(
        run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(e.core.close.is_confirming_work());
    assert!(e.core.close.is_waiting_for_work());
    assert!(e.core.close.quit_answered());

    // Once the folder change finishes, pending_work automatically sends Close.
    e.core.activity.finish_dialog();
    assert!(run_pending_work(&mut e, Default::default()).contains(&egui::ViewportCommand::Close));
    assert!(!e.core.close.is_confirming_work());
    assert!(!e.core.close.is_waiting_for_work());
    assert!(e.core.close.quit_answered());

    // That re-requested close goes straight through without prompting again.
    let commands = run_pending_work(&mut e, close_request());
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!e.core.close.is_asking_to_quit());
    assert!(e.core.close.deadline().is_some());
}

/// Restart to Update sets `quit_answered` so Ask before quitting does not prompt,
/// both when closing immediately and when waiting for pending work to finish,
/// while Keep editing still resets the answer so a later close asks again.
#[test]
fn restart_to_update_skips_ask_before_quitting_across_idle_and_waiting_for_work() {
    // Case 1: idle close proceeds immediately without asking.
    {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session {
                confirm_quit: true,
                ..Default::default()
            },
            None,
        );
        e.core.close.confirm_for_restart();
        let commands = run_pending_work(&mut e, close_request());
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(!e.core.close.is_asking_to_quit());
        assert!(e.core.close.deadline().is_some());
    }

    // Case 2: waiting for work preserves the Restart-to-Update answer until done.
    {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session {
                confirm_quit: true,
                ..Default::default()
            },
            None,
        );
        assert!(e.core.activity.begin_folder_change());
        e.core.close.confirm_for_restart();
        assert!(
            run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
        );
        assert!(e.core.close.is_waiting_for_work());
        assert!(!e.core.close.is_asking_to_quit());

        e.core.activity.finish_dialog();
        assert!(
            run_pending_work(&mut e, Default::default()).contains(&egui::ViewportCommand::Close)
        );
        let commands = run_pending_work(&mut e, close_request());
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(e.core.close.deadline().is_some());
    }

    // Case 3: Keep editing cancels the Restart-to-Update close and resets quit_answered.
    {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session {
                confirm_quit: true,
                ..Default::default()
            },
            None,
        );
        assert!(e.core.activity.begin_folder_change());
        e.core.close.confirm_for_restart();
        assert!(
            run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
        );
        e.keep_editing();
        e.core.activity.finish_dialog();
        assert!(
            run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
        );
        assert!(e.core.close.is_asking_to_quit());
    }
}

/// With Ask before quitting enabled and a stalled autosave, Close without saving
/// clears the waiting state, preserves the quit answer, and lets the follow-up
/// close proceed without asking "Quit RAWmakase?" again.
#[test]
fn stalled_autosave_close_without_saving_preserves_quit_answer() -> anyhow::Result<()> {
    use egui_kittest::kittest::Queryable;
    let (_d, mut e) = editor_with_a_stalled_catalog()?;
    e.core.close.set_confirm_quit(true);

    assert!(
        run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(e.core.close.is_asking_to_quit());
    assert!(e.core.close.answer_quit(true));

    assert!(
        run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(e.core.close.is_confirming_work());
    assert!(e.core.close.is_waiting_for_work());
    assert!(e.core.autosave.busy());

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, e: &mut Editor| {
            e.pending_work(ui.ctx());
        },
        e,
    );
    harness.run();
    harness.get_by_label("Close without saving").click();
    harness.run();
    let e = harness.state_mut();
    assert!(!e.core.close.is_confirming_work());
    assert!(!e.core.close.is_waiting_for_work());
    assert!(e.core.close.quit_answered());
    assert!(!e.core.document.edit.save_state().needs_save());

    // The re-requested close skips both Ask before quitting and the stalled save.
    let commands = run_pending_work(e, close_request());
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!e.core.close.is_asking_to_quit());
    assert!(e.core.close.deadline().is_some());
    Ok(())
}

/// A failed save enters SaveFailed (not WaitingForWork): subsequent idle frames
/// never auto-close, and Close without saving lets the follow-up close proceed
/// without re-asking "Quit RAWmakase?".
#[test]
fn save_failed_never_auto_closes_and_close_without_saving_proceeds() -> anyhow::Result<()> {
    use egui_kittest::kittest::Queryable;
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let photo = d.path().join("photos/a.RAF");
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.opened_at(photo);
    e.core.close.set_confirm_quit(true);
    e.core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .db_for_tests()
        .execute_batch(
            "CREATE TRIGGER fail_edits BEFORE UPDATE OF recipe ON photos
             BEGIN SELECT RAISE(ABORT, 'read-only'); END;",
        )?;
    e.core.document.edit.change(None, |r| r.exposure = 1.);

    // Ask before quitting, then answer Quit.
    assert!(
        run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(e.core.close.answer_quit(true));

    // Close fails to save -> SaveFailed (confirming_work without waiting_for_work).
    assert!(
        run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(e.core.close.is_confirming_work());
    assert!(!e.core.close.is_waiting_for_work());

    // Idle frames do not auto-close while SaveFailed is showing.
    assert!(!run_pending_work(&mut e, Default::default()).contains(&egui::ViewportCommand::Close));
    assert!(e.core.close.is_confirming_work());

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, e: &mut Editor| {
            e.pending_work(ui.ctx());
        },
        e,
    );
    harness.run();
    harness.get_by_label("Close without saving").click();
    harness.run();
    let e = harness.state_mut();
    assert!(!e.core.close.is_confirming_work());
    assert!(e.core.close.quit_answered());

    let commands = run_pending_work(e, close_request());
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(e.core.close.deadline().is_some());
    Ok(())
}

/// Clicking "Close anyway" in the pending-work window arms the one-shot override,
/// hides the dialog, and lets the next close proceed without waiting for the
/// folder change.
#[test]
fn close_anyway_button_arms_one_shot_override_and_closes() {
    use egui_kittest::kittest::Queryable;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    assert!(e.core.activity.begin_folder_change());
    assert!(
        run_pending_work(&mut e, close_request()).contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(e.core.close.is_confirming_work());
    assert!(e.core.close.is_waiting_for_work());

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, e: &mut Editor| {
            e.pending_work(ui.ctx());
        },
        e,
    );
    harness.run();
    harness.get_by_label("Close anyway").click();
    harness.run();
    let e = harness.state_mut();
    assert!(!e.core.close.is_confirming_work());
    assert!(!e.core.close.is_waiting_for_work());
    assert!(e.core.close.is_close_anyway());

    let commands = run_pending_work(e, close_request());
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!e.core.close.is_close_anyway());
    assert!(e.core.close.deadline().is_some());
}

/// Verifies the macOS `terminate:` and `Editor::exit` deadline contracts:
/// - `quitting_would_cut_off_work() || confirm_quit` determines whether a Dock
///   quit or logout must route through the close guard.
/// - A close-guard-approved close records a deadline that `exit()` consumes once.
/// - A direct `on_exit` (no prior close-guard approval) runs with a fresh deadline.
#[test]
fn macos_terminate_routing_and_exit_deadline_contract() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let photo = d.path().join("photos/a.RAF");
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.opened_at(photo);

    // Table of conditions that force macOS `terminate:` through the close guard.
    assert!(!e.quitting_would_cut_off_work() && !e.core.close.confirm_quit());

    e.core.close.set_confirm_quit(true);
    assert!(e.quitting_would_cut_off_work() || e.core.close.confirm_quit());
    e.core.close.set_confirm_quit(false);
    assert!(!(e.quitting_would_cut_off_work() || e.core.close.confirm_quit()));

    assert!(e.core.activity.begin_folder_change());
    assert!(e.quitting_would_cut_off_work());
    e.core.activity.finish_dialog();
    assert!(!e.quitting_would_cut_off_work());

    // Close-guard-approved close stores a deadline that exit() consumes.
    let commands = run_pending_work(&mut e, close_request());
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(e.core.close.deadline().is_some());
    let _ = e.exit();
    assert!(
        e.core.close.deadline().is_none(),
        "exit() must consume the close guard's recorded deadline"
    );

    // Direct exit without a recorded deadline still runs cleanly.
    let (_d2, mut e2, _) = editor_with_catalog(&["b.RAF"])?;
    assert!(e2.core.close.deadline().is_none());
    let waited = e2.exit();
    assert_eq!(waited.detached, 0);
    assert!(e2.core.close.deadline().is_none());
    Ok(())
}

/// Table-driven verification of every editor-level guard predicate across all
/// six `CloseGuard` phases (`Idle`, `AskingQuit`, `WaitingForWork`,
/// `SaveFailed`, `CloseAnyway`, `Closing`).
#[test]
fn close_guard_phases_control_modals_menus_and_report_issue() {
    use crate::app::shell::close::{CloseDecision, CloseOutcome};
    use crate::platform::menu::Action;

    #[derive(Clone, Copy)]
    struct Expected {
        workspace_modal: bool,
        report_issue_opens: bool,
        menu_report_issue: bool,
        menu_preferences: bool,
        close_active: bool,
    }

    #[derive(Clone, Copy)]
    struct Case {
        name: &'static str,
        enter: fn(&mut Editor),
        expected: Expected,
    }

    let cases: &[Case] = &[
        Case {
            name: "Idle",
            enter: |_| {},
            expected: Expected {
                workspace_modal: false,
                report_issue_opens: true,
                menu_report_issue: true,
                menu_preferences: true,
                close_active: false,
            },
        },
        Case {
            name: "AskingQuit",
            enter: |e| {
                e.core.close.set_confirm_quit(true);
                assert_eq!(e.core.close.on_close_requested(), CloseDecision::AskQuit);
            },
            expected: Expected {
                workspace_modal: true,
                report_issue_opens: true,
                menu_report_issue: false,
                menu_preferences: false,
                close_active: true,
            },
        },
        Case {
            name: "WaitingForWork",
            enter: |e| {
                let _ = e.core.close.finish_close_evaluation(
                    CloseOutcome::WaitingForWork,
                    std::time::Instant::now(),
                );
            },
            expected: Expected {
                workspace_modal: false,
                report_issue_opens: false,
                menu_report_issue: false,
                menu_preferences: false,
                close_active: true,
            },
        },
        Case {
            name: "SaveFailed",
            enter: |e| {
                let _ = e
                    .core
                    .close
                    .finish_close_evaluation(CloseOutcome::SaveFailed, std::time::Instant::now());
            },
            expected: Expected {
                workspace_modal: false,
                report_issue_opens: false,
                menu_report_issue: false,
                menu_preferences: false,
                close_active: true,
            },
        },
        Case {
            name: "CloseAnyway",
            enter: |e| {
                e.core.close.request_close_anyway();
            },
            expected: Expected {
                workspace_modal: false,
                report_issue_opens: true,
                menu_report_issue: true,
                menu_preferences: true,
                close_active: true,
            },
        },
        Case {
            name: "Closing",
            enter: |e| {
                let _ = e
                    .core
                    .close
                    .finish_close_evaluation(CloseOutcome::Ready, std::time::Instant::now());
            },
            expected: Expected {
                workspace_modal: false,
                report_issue_opens: true,
                menu_report_issue: true,
                menu_preferences: true,
                close_active: true,
            },
        },
    ];

    for case in cases {
        let name = case.name;
        let exp = case.expected;
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        (case.enter)(&mut e);

        assert_eq!(e.workspace_modal(), exp.workspace_modal, "{name}: modal");
        assert_eq!(
            e.menu_state(Action::ReportIssue, &ctx).0,
            exp.menu_report_issue,
            "{name}: menu ReportIssue"
        );
        assert_eq!(
            e.menu_state(Action::Preferences, &ctx).0,
            exp.menu_preferences,
            "{name}: menu Preferences"
        );
        assert_eq!(e.core.close.is_active(), exp.close_active, "{name}: active");

        e.open_report_issue();
        assert_eq!(
            e.report_issue.is_open(),
            exp.report_issue_opens,
            "{name}: open_report_issue"
        );
    }
}

#[test]
fn host_quit_api_drives_close_guard_without_viewport_commands() -> anyhow::Result<()> {
    use crate::app::shell::close::{PendingModal, QuitDecision};

    let (_d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let now = std::time::Instant::now();

    // Ask before quitting defers with ConfirmQuit, then answering Quit returns ExitNow.
    e.core.close.set_confirm_quit(true);
    assert_eq!(
        e.on_quit_requested(now),
        QuitDecision::Defer(PendingModal::ConfirmQuit)
    );
    assert_eq!(
        e.core.close.pending_modal(),
        Some(PendingModal::ConfirmQuit)
    );
    assert_eq!(e.answer_quit_prompt(false), None);
    assert_eq!(e.core.close.pending_modal(), None);

    assert_eq!(
        e.on_close_requested(now),
        QuitDecision::Defer(PendingModal::ConfirmQuit)
    );
    assert_eq!(e.answer_quit_prompt(true), Some(QuitDecision::ExitNow));

    // Pending work defers with PendingWork; finishing work causes poll_quit_decision -> ExitNow.
    assert!(e.core.activity.begin_folder_change());
    assert_eq!(
        e.on_close_requested(now),
        QuitDecision::Defer(PendingModal::PendingWork)
    );
    assert_eq!(e.poll_quit_decision(), None);
    e.core.activity.finish_dialog();
    assert_eq!(e.poll_quit_decision(), Some(QuitDecision::ExitNow));

    // Next close proceeds with Allow and records the shared exit deadline.
    assert_eq!(e.on_close_requested(now), QuitDecision::Allow);
    let until = e
        .core
        .close
        .take_deadline()
        .expect("deadline recorded on Allow");
    let waited = e.exit_by(until);
    assert_eq!(waited.detached, 0);
    Ok(())
}

#[test]
fn host_quit_api_close_anyway_and_restart_to_update() {
    use crate::app::shell::close::{PendingModal, QuitDecision};

    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    let now = std::time::Instant::now();

    // Close anyway cancels work and allows the following close without re-prompting.
    e.core.close.set_confirm_quit(true);
    assert!(e.core.activity.begin_folder_change());
    assert_eq!(
        e.on_close_requested(now),
        QuitDecision::Defer(PendingModal::ConfirmQuit)
    );
    assert_eq!(e.answer_quit_prompt(true), Some(QuitDecision::ExitNow));
    assert_eq!(
        e.on_close_requested(now),
        QuitDecision::Defer(PendingModal::PendingWork)
    );
    assert_eq!(e.close_anyway_from_pending_work(), QuitDecision::ExitNow);
    assert_eq!(e.on_close_requested(now), QuitDecision::Allow);

    // Core-initiated Restart to Update triggers ExitNow on poll and skips AskQuit.
    let mut e2 = Editor::with_context(&ctx, None, Default::default(), None);
    e2.core.close.set_confirm_quit(true);
    e2.core.close.confirm_for_restart();
    e2.core.close.request_host_close();
    assert_eq!(e2.poll_quit_decision(), Some(QuitDecision::ExitNow));
    assert_eq!(e2.poll_quit_decision(), None);
    assert_eq!(e2.on_close_requested(now), QuitDecision::Allow);
}

#[test]
fn quitting_with_a_pending_copy_name_draft_saves_the_post_filter_selection() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let session = d.path().join("session.json");
    e.core.session.set_file(Some(session.clone()));
    e.core.module = Module::Library;
    let copy_a = e.library_host().unwrap().create_virtual_copy(ids[0])?.value;
    let copy_b = e.library_host().unwrap().create_virtual_copy(ids[0])?.value;
    {
        let mut library = e.library_host().unwrap();
        library.session.rename_copy(copy_a, "keep alpha")?;
        library.session.rename_copy(copy_b, "keep beta")?;
        library.filters.query = "keep".into();
        library.filter();
        library.select(Some(copy_a));
        library.select_all();
        library.type_copy_name_for_tests(copy_a, "other");
    }
    e.exit_within(std::time::Duration::from_secs(5));
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(&session)?)?;
    assert_eq!(saved.selected_photo, Some(copy_b));
    Ok(())
}

#[test]
fn startup_cache_gc_runs_in_background_and_joins_on_exit() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let libraries = crate::libraries::Libraries::new(
        &[],
        Some((
            dir.path(),
            crate::libraries::CacheLimits::default(),
            crate::decode_cache::RELEASE_BUILD,
        )),
    );
    std::fs::create_dir_all(libraries.decoded.dir())?;
    std::fs::create_dir_all(libraries.ai_denoise.dir())?;
    std::fs::create_dir_all(libraries.fits.dir().unwrap())?;
    let stale_decoded = libraries.decoded.dir().join("stale.decoded");
    let stale_ai = libraries.ai_denoise.dir().join("stale.aidenoise");
    let stale_fit = libraries
        .fits
        .dir()
        .unwrap()
        .join("00000000000000000000000000000001.json");
    std::fs::write(&stale_decoded, b"corrupt")?;
    std::fs::write(&stale_ai, b"corrupt")?;
    std::fs::write(&stale_fit, b"{not json")?;

    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    editor.cache_gc =
        crate::app::CacheGc::start(libraries, crate::ai_denoise::is_current_cache_key);
    // Wait briefly so the tiny temp directory finishes before exit joins it.
    let waited = editor.exit_within(std::time::Duration::from_secs(5));
    assert_eq!(waited.detached, 0);
    assert!(
        editor.cache_gc.thread.is_none(),
        "exit must take and join the cache GC handle"
    );
    // `exit_within` cancels immediately, so re-running once uncancelled verifies
    // the background pass itself cleans all three caches cleanly.
    let dir2 = tempfile::tempdir()?;
    let libraries2 = crate::libraries::Libraries::new(
        &[],
        Some((
            dir2.path(),
            crate::libraries::CacheLimits::default(),
            crate::decode_cache::RELEASE_BUILD,
        )),
    );
    std::fs::create_dir_all(libraries2.decoded.dir())?;
    std::fs::create_dir_all(libraries2.ai_denoise.dir())?;
    std::fs::create_dir_all(libraries2.fits.dir().unwrap())?;
    let bad_decoded = libraries2.decoded.dir().join("stale.decoded");
    let bad_ai = libraries2.ai_denoise.dir().join("stale.aidenoise");
    let bad_fit = libraries2
        .fits
        .dir()
        .unwrap()
        .join("00000000000000000000000000000001.json");
    std::fs::write(&bad_decoded, b"corrupt")?;
    std::fs::write(&bad_ai, b"corrupt")?;
    std::fs::write(&bad_fit, b"{not json")?;
    let mut gc = crate::app::CacheGc::start(libraries2, crate::ai_denoise::is_current_cache_key);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while (bad_decoded.exists() || bad_ai.exists() || bad_fit.exists())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!bad_decoded.exists() && !bad_ai.exists() && !bad_fit.exists());
    let waited = crate::app::task::wait_for(vec![gc.stop()], std::time::Duration::from_secs(5));
    assert_eq!(waited.detached, 0);
    Ok(())
}
