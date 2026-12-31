//! Editor tests of `session`: the whole editor driven through its frames.
use crate::app::*;

#[test]
fn session_preferences_use_the_injected_store() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.json");
    let ctx = egui::Context::default();
    // Not a first launch, which would open the default catalog beside the
    // session on a task of its own, and record it if it opened in time.
    let session = crate::app::preferences::session::Session {
        last_path: Some(dir.path().join("earlier.ARW")),
        ..Default::default()
    };
    let mut editor = Editor::with_context(&ctx, None, session, Some(path.clone()));
    editor.core.document.opened_at(dir.path().join("photo.ARW"));
    editor
        .core
        .tx
        .send(Event::Monitor(dir.path().join("display.icc")))
        .unwrap();
    editor.events(&ctx);
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(saved.last_path, editor.core.document.path);
    assert_eq!(saved.monitor, Some(dir.path().join("display.icc")));
    assert_eq!(
        editor.view.monitor,
        crate::app::preferences::monitor::MonitorProfile::Custom(dir.path().join("display.icc"))
    );
    Ok(())
}

/// Pinned panels are gone: a session saved with some still opens, the rest of it
/// kept.
#[test]
fn a_session_with_pinned_panels_still_opens() {
    let saved: crate::app::preferences::session::Session = serde_json::from_str(
        r#"{"pinned": ["Histogram", "Navigator"], "solo": ["develop-right"]}"#,
    )
    .expect("an older session");
    assert!(saved.solo.contains("develop-right"));
}

/// A frame with the window maximized or not, at `time`: the session's value
/// afterwards, and whether the frame asked to maximize the window.
fn window_frame(
    e: &mut Editor,
    ctx: &egui::Context,
    time: f64,
    maximized: bool,
    minimized: bool,
) -> (bool, bool) {
    let mut input = egui::RawInput {
        time: Some(time),
        ..Default::default()
    };
    input.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            maximized: Some(maximized),
            minimized: Some(minimized),
            ..Default::default()
        },
    );
    let mut output = ctx.run_ui(input, |ui| e.remember_maximized(ui.ctx()));
    output.textures_delta.clear();
    e.core.session.flush();
    let asked = output.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .contains(&egui::ViewportCommand::Maximized(true));
    let saved: crate::app::preferences::session::Session = e
        .core
        .session
        .file()
        .and_then(|file| std::fs::read(file).ok())
        .map_or_else(Default::default, |json| {
            serde_json::from_slice(&json).unwrap()
        });
    (saved.maximized, asked)
}

#[test]
fn the_window_reopens_maximized_as_it_was_left() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        Some(dir.path().join("session.json")),
    );
    assert_eq!(window_frame(&mut e, &ctx, 0., true, false), (true, false));
    // Minimized from maximized, Windows reports it not maximized.
    assert_eq!(window_frame(&mut e, &ctx, 1., false, true), (true, false));
    assert_eq!(window_frame(&mut e, &ctx, 2., true, false), (true, false));
    // Restored to its size.
    assert_eq!(window_frame(&mut e, &ctx, 3., false, false), (false, false));
    Ok(())
}

#[test]
fn a_window_reopened_maximized_keeps_that_until_the_window_manager_maximizes_it()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("session.json");
    let session = || crate::app::preferences::session::Session {
        maximized: true,
        ..Default::default()
    };
    crate::storage::atomic_json(&file, &session())?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, session(), Some(file.clone()));
    // An X11 window manager maximizes the window only once it is shown: the first
    // frame asks again, and the frames before it is maximized don't count.
    assert_eq!(window_frame(&mut e, &ctx, 0., false, false), (true, true));
    assert_eq!(window_frame(&mut e, &ctx, 0.5, false, false), (true, false));
    assert_eq!(window_frame(&mut e, &ctx, 1., true, false), (true, false));
    assert_eq!(
        window_frame(&mut e, &ctx, 1.5, false, false),
        (false, false)
    );

    // One that never maximizes it: after a while, the window is saved as it is.
    crate::storage::atomic_json(&file, &session())?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, session(), Some(file.clone()));
    assert_eq!(window_frame(&mut e, &ctx, 0., false, false), (true, true));
    assert_eq!(window_frame(&mut e, &ctx, 1.9, false, false), (true, false));
    assert_eq!(
        window_frame(&mut e, &ctx, 2.1, false, false),
        (false, false)
    );

    // Maximized already (Windows, Wayland), or started minimized: nothing to ask.
    for minimized in [false, true] {
        crate::storage::atomic_json(&file, &session())?;
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(&ctx, None, session(), Some(file.clone()));
        assert_eq!(
            window_frame(&mut e, &ctx, 0., true, minimized),
            (true, false)
        );
        assert_eq!(window_frame(&mut e, &ctx, 0.1, true, false), (true, false));
    }
    Ok(())
}

/// What the session file says, as last written.
fn saved(path: &std::path::Path) -> crate::app::preferences::session::Session {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// The path saved is the catalog open, else the photo open, else the one the session
/// was opened with.
#[test]
fn the_session_saves_the_catalog_then_the_photo_then_the_path_it_opened_with() -> anyhow::Result<()>
{
    let (d, mut e, _) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
    let session = d.path().join("session.json");
    e.core.session.set_file(Some(session.clone()));
    let fallback = d.path().join("before.rawmakase");
    e.core.session.set_fallback_path(Some(fallback.clone()));
    e.core.document.opened_at(d.path().join("photos/a.RAF"));
    e.save_session()?;
    assert_eq!(
        saved(&session).last_path,
        Some(d.path().join("test.rawmakase"))
    );
    e.core.library = None;
    e.save_session()?;
    assert_eq!(
        saved(&session).last_path,
        Some(d.path().join("photos/a.RAF"))
    );
    e.core.document = Default::default();
    e.save_session()?;
    assert_eq!(saved(&session).last_path, Some(fallback));
    Ok(())
}

/// A setting another part of the app keeps reaches the file with the next write, and
/// fields a newer release wrote survive every write.
#[test]
fn every_write_holds_the_other_owners_settings_and_the_unknown_fields() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.json");
    std::fs::write(&path, r#"{"a_newer_field": {"kept": true}}"#)?;
    let loaded: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(&path)?)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, loaded, Some(path.clone()));
    e.core.updates.automatic = false;
    e.save_session()?;
    e.core.session.auto_advance = !e.core.session.auto_advance;
    e.save_session()?;
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(json["a_newer_field"]["kept"], true);
    assert_eq!(json["no_update_checks"], true);
    assert_eq!(saved(&path).auto_advance, e.core.session.auto_advance);
    Ok(())
}

/// A write that fails says so, and the setting changed stays changed for the next one.
#[test]
fn a_failed_write_is_an_error_and_keeps_the_setting() {
    let dir = tempfile::tempdir().unwrap();
    // A file where the session's folder would be: the write cannot make it.
    std::fs::write(dir.path().join("blocked"), b"").unwrap();
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        Some(dir.path().join("blocked/session.json")),
    );
    e.core.session.collapsed.insert("Tone Curve".into());
    assert!(e.save_session().is_err());
    assert!(e.core.session.collapsed.contains("Tone Curve"));
}

/// Confirming Copy Settings saves its groups even when they are the ones already kept.
#[test]
fn confirming_copy_settings_saves_its_groups_even_unchanged() -> anyhow::Result<()> {
    use crate::app::develop::settings_transfer::{CopyChoice, Transfer};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.json");
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        Some(path.clone()),
    );
    e.open_copy_dialog(Transfer::Copy);
    assert!(!path.exists());
    e.close_copy_dialog(CopyChoice::Confirm);
    assert!(path.exists());
    Ok(())
}

/// Drains editor events until the catalog and any pending external-file scan
/// finish settling.
fn settle_catalog(editor: &mut Editor, ctx: &egui::Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while (editor.core.activity.is_busy() || editor.file_ops.import_scanning())
        && std::time::Instant::now() < deadline
    {
        editor.events(ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    editor.events(ctx);
    assert!(
        !editor.core.activity.is_busy() && !editor.file_ops.import_scanning(),
        "catalog did not settle"
    );
}

/// A catalog on disk with two photos inside `photos/trip`, returning the catalog
/// path, both photo ids and the subfolder's source key.
fn two_photo_catalog(
    dir: &tempfile::TempDir,
) -> anyhow::Result<(PathBuf, [PhotoId; 2], [PathBuf; 2], String)> {
    let trip = dir.path().join("photos/trip");
    std::fs::create_dir_all(&trip)?;
    let a_path = trip.join("a.RAF");
    let b_path = trip.join("b.RAF");
    std::fs::write(&a_path, b"fixture a")?;
    std::fs::write(&b_path, b"fixture b")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&trip)?;
    let opened = crate::app::library::Library::load(&catalog, egui::Context::default())?;
    let photos = opened.session.photos();
    let a = photos.iter().find(|p| p.filename == "a.RAF").unwrap().id;
    let b = photos.iter().find(|p| p.filename == "b.RAF").unwrap().id;
    let folder_key = format!("root:{}", opened.session.roots()[0].0.0);
    Ok((catalog, [a, b], [a_path, b_path], folder_key))
}

/// A clean shutdown restores the last view (Loupe or Develop) and selected photo
/// on the next launch without any crash notice.
#[test]
fn a_clean_shutdown_restores_loupe_and_develop_normally() -> anyhow::Result<()> {
    use crate::app::preferences::session::{LibraryLayout, Session};
    for develop in [false, true] {
        let dir = tempfile::tempdir()?;
        let (catalog, [_, b], _, folder_key) = two_photo_catalog(&dir)?;
        let session_file = dir.path().join("session.json");
        let saved_state = Session {
            last_path: Some(catalog),
            library_source: folder_key,
            selected_photo: Some(b),
            develop,
            library_layout: LibraryLayout {
                view: if develop { "grid" } else { "loupe" }.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut first = Editor::with_context(&ctx, None, saved_state, Some(session_file.clone()));
        settle_catalog(&mut first, &ctx);
        first.exit_within(std::time::Duration::from_secs(5));
        drop(first);

        let relaunched_session = saved(&session_file);
        let mut second = Editor::with_context(&ctx, None, relaunched_session, Some(session_file));
        settle_catalog(&mut second, &ctx);
        assert!(
            !second.core.messages.has_entry_with("did not close cleanly"),
            "clean exit must not trigger crash notice"
        );
        if develop {
            assert_eq!(second.core.module, Module::Develop);
            assert_eq!(second.core.document.catalog_photo, Some(b));
        } else {
            assert_eq!(second.core.module, Module::Library);
            let library = second.core.library.as_ref().unwrap();
            assert!(library.loupe_open());
            assert_eq!(library.selected(), Some(b));
        }
        second.exit_within(std::time::Duration::from_secs(5));
    }
    Ok(())
}

/// After an unclean exit (crash in Loupe, Compare or Develop), the next launch
/// opens the catalog in Library Grid with no photo selected, preserves the
/// folder source, layout settings and preferences, shows a brief notice, and
/// returns to normal restore once that recovered session exits cleanly.
#[test]
fn an_unclean_exit_opens_in_grid_without_selection_and_recovers_after_clean_exit()
-> anyhow::Result<()> {
    use crate::app::preferences::session::{LibraryLayout, Session};
    use crate::app::shell::workspace::LayoutEdit;

    for (develop, view) in [(false, "loupe"), (false, "compare"), (true, "grid")] {
        let dir = tempfile::tempdir()?;
        let (catalog, [a, b], _, folder_key) = two_photo_catalog(&dir)?;
        let session_file = dir.path().join("session.json");
        let crashed_session = Session {
            last_path: Some(catalog.clone()),
            library_source: folder_key.clone(),
            selected_photo: Some(b),
            develop,
            auto_advance: true,
            theme: Some("nord.toml".into()),
            theme_chosen: true,
            decoded_cache_size_gib: Some(16),
            library_layout: LibraryLayout {
                view: view.into(),
                sort: "file_name".into(),
                reverse: true,
                ..Default::default()
            },
            ..Default::default()
        };
        crate::storage::atomic_json(&session_file, &crashed_session)?;

        // Launch 1 starts and dies without calling exit().
        let ctx = egui::Context::default();
        let first = Editor::with_context(&ctx, None, crashed_session, Some(session_file.clone()));
        drop(first);

        // Launch 2 detects the unclean exit and guards session restore.
        let mut second =
            Editor::with_context(&ctx, None, saved(&session_file), Some(session_file.clone()));
        settle_catalog(&mut second, &ctx);
        assert_eq!(second.core.module, Module::Library);
        assert!(second.core.document.catalog_photo.is_none());
        let library = second.library_host_ref().unwrap();
        assert!(!library.loupe_open());
        assert_eq!(library.layout().view, "grid");
        assert_eq!(library.selected(), None);
        assert_eq!(library.source_key(), folder_key);
        assert_eq!(library.layout().sort, "file_name");
        assert!(library.layout().reverse);
        assert!(second.core.session.auto_advance);
        assert_eq!(second.core.libraries.decoded.limit(), 16 << 30);
        assert!(
            second.core.messages.has_entry_with("did not close cleanly"),
            "expected recovery warning for develop={develop}, view={view}"
        );
        let persisted = saved(&session_file);
        assert_eq!(persisted.last_path.as_ref(), Some(&catalog));
        assert_eq!(persisted.selected_photo, None);
        assert!(!persisted.develop);
        assert_eq!(persisted.library_layout.view, "grid");
        assert!(persisted.auto_advance);
        assert_eq!(persisted.theme.as_deref(), Some("nord.toml"));
        assert_eq!(persisted.decoded_cache_size_gib, Some(16));

        // User picks a photo in Loupe and exits cleanly: Launch 3 restores normally.
        let mut library = second.library_host().unwrap();
        library.select(Some(a));
        library.open_loupe();
        second.remember_place(LayoutEdit::Settled);
        second.exit_within(std::time::Duration::from_secs(5));
        drop(second);

        let mut third =
            Editor::with_context(&ctx, None, saved(&session_file), Some(session_file.clone()));
        settle_catalog(&mut third, &ctx);
        assert!(!third.core.messages.has_entry_with("did not close cleanly"));
        let library = third.core.library.as_ref().unwrap();
        assert!(library.loupe_open());
        assert_eq!(library.selected(), Some(a));
        third.exit_within(std::time::Duration::from_secs(5));
    }
    Ok(())
}

/// If a recovered session also crashes before a clean shutdown, the next launch
/// still guards session restore.
#[test]
fn a_second_crash_during_recovery_still_guards_the_next_launch() -> anyhow::Result<()> {
    use crate::app::preferences::session::{LibraryLayout, Session};
    use crate::app::shell::workspace::LayoutEdit;

    let dir = tempfile::tempdir()?;
    let (catalog, [_, b], _, _) = two_photo_catalog(&dir)?;
    let session_file = dir.path().join("session.json");
    let session = Session {
        last_path: Some(catalog),
        selected_photo: Some(b),
        library_layout: LibraryLayout {
            view: "loupe".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    crate::storage::atomic_json(&session_file, &session)?;

    let ctx = egui::Context::default();
    let first = Editor::with_context(&ctx, None, session, Some(session_file.clone()));
    drop(first);

    // Recovered session opens Loupe again, then also crashes without exit().
    let mut second =
        Editor::with_context(&ctx, None, saved(&session_file), Some(session_file.clone()));
    settle_catalog(&mut second, &ctx);
    let mut library = second.library_host().unwrap();
    library.select(Some(b));
    library.open_loupe();
    second.remember_place(LayoutEdit::Settled);
    second.core.session.flush();
    drop(second);

    let mut third =
        Editor::with_context(&ctx, None, saved(&session_file), Some(session_file.clone()));
    settle_catalog(&mut third, &ctx);
    assert!(third.core.messages.has_entry_with("did not close cleanly"));
    let library = third.core.library.as_ref().unwrap();
    assert!(!library.loupe_open());
    assert_eq!(library.selected(), None);
    third.exit_within(std::time::Duration::from_secs(5));
    Ok(())
}

/// A second instance started while the first is still running does not mistake
/// it for a crash, and exiting the second instance does not clear the first's
/// launch guard.
#[test]
fn a_concurrent_instance_does_not_trigger_or_clear_crash_recovery() -> anyhow::Result<()> {
    use crate::app::preferences::session::{LibraryLayout, Session};

    let dir = tempfile::tempdir()?;
    let (catalog, [_, b], _, _) = two_photo_catalog(&dir)?;
    let session_file = dir.path().join("session.json");
    let loupe_session = || Session {
        last_path: Some(catalog.clone()),
        selected_photo: Some(b),
        library_layout: LibraryLayout {
            view: "loupe".into(),
            ..Default::default()
        },
        ..Default::default()
    };

    let ctx = egui::Context::default();
    let first = Editor::with_context(&ctx, None, loupe_session(), Some(session_file.clone()));

    let mut second = Editor::with_context(&ctx, None, loupe_session(), Some(session_file.clone()));
    settle_catalog(&mut second, &ctx);
    assert!(!second.core.messages.has_entry_with("did not close cleanly"));
    assert!(second.core.library.as_ref().unwrap().loupe_open());
    assert_eq!(second.core.library.as_ref().unwrap().selected(), Some(b));
    second.exit_within(std::time::Duration::from_secs(5));
    drop(second);

    // First instance now crashes: Launch 3 must still detect the crash.
    drop(first);
    let mut third = Editor::with_context(&ctx, None, loupe_session(), Some(session_file));
    settle_catalog(&mut third, &ctx);
    assert!(third.core.messages.has_entry_with("did not close cleanly"));
    assert!(!third.core.library.as_ref().unwrap().loupe_open());
    assert_eq!(third.core.library.as_ref().unwrap().selected(), None);
    third.exit_within(std::time::Duration::from_secs(5));
    Ok(())
}

/// An unclean exit when nothing was selected or open in Loupe/Develop still
/// clears the Library's default selection, without showing a misleading notice.
#[test]
fn an_unclean_exit_without_saved_photo_or_view_clears_selection_silently() -> anyhow::Result<()> {
    use crate::app::preferences::session::{LibraryLayout, Session};

    let dir = tempfile::tempdir()?;
    let (catalog, _, _, _) = two_photo_catalog(&dir)?;
    let session_file = dir.path().join("session.json");
    let grid_session = || Session {
        last_path: Some(catalog.clone()),
        selected_photo: None,
        develop: false,
        library_layout: LibraryLayout {
            view: "grid".into(),
            ..Default::default()
        },
        ..Default::default()
    };

    let ctx = egui::Context::default();
    let first = Editor::with_context(&ctx, None, grid_session(), Some(session_file.clone()));
    drop(first);

    let mut second = Editor::with_context(&ctx, None, grid_session(), Some(session_file));
    settle_catalog(&mut second, &ctx);
    assert_eq!(second.core.module, Module::Library);
    assert_eq!(second.core.library.as_ref().unwrap().selected(), None);
    assert!(!second.core.messages.has_entry_with("did not close cleanly"));
    second.exit_within(std::time::Duration::from_secs(5));
    Ok(())
}

/// Passing an explicit photo on the command line after a crash still opens the
/// requested photo instead of the crashed one, without a contradictory Grid notice.
#[test]
fn an_explicit_cli_photo_still_opens_after_an_unclean_exit() -> anyhow::Result<()> {
    use crate::app::preferences::session::{LibraryLayout, Session};

    let dir = tempfile::tempdir()?;
    let (catalog, [a, b], [_, b_path], _) = two_photo_catalog(&dir)?;
    let session_file = dir.path().join("session.json");
    let crashed = || Session {
        last_path: Some(catalog.clone()),
        selected_photo: Some(a),
        develop: true,
        library_layout: LibraryLayout {
            view: "loupe".into(),
            ..Default::default()
        },
        ..Default::default()
    };

    let ctx = egui::Context::default();
    let first = Editor::with_context(&ctx, None, crashed(), Some(session_file.clone()));
    drop(first);

    let mut second = Editor::with_context(&ctx, Some(b_path), crashed(), Some(session_file));
    settle_catalog(&mut second, &ctx);
    assert_eq!(second.core.module, Module::Develop);
    assert_eq!(second.core.document.catalog_photo, Some(b));
    assert!(!second.core.messages.has_entry_with("did not close cleanly"));
    second.exit_within(std::time::Duration::from_secs(5));
    Ok(())
}

/// After an unclean exit whose `last_path` named a standalone photo (no catalog),
/// recovery skips it, clears it from `session.json` so it does not return on the
/// next clean launch, and words the notice without claiming Grid view opened.
#[test]
fn an_unclean_exit_with_a_standalone_last_photo_clears_it_and_adjusts_notice() -> anyhow::Result<()>
{
    use crate::app::preferences::session::Session;

    let dir = tempfile::tempdir()?;
    let photo = dir.path().join("bad.RAF");
    std::fs::write(&photo, b"fixture")?;
    let session_file = dir.path().join("session.json");
    let crashed = Session {
        last_path: Some(photo),
        auto_advance: true,
        ..Default::default()
    };
    crate::storage::atomic_json(&session_file, &crashed)?;

    let ctx = egui::Context::default();
    let first = Editor::with_context(&ctx, None, crashed, Some(session_file.clone()));
    drop(first);

    let mut second =
        Editor::with_context(&ctx, None, saved(&session_file), Some(session_file.clone()));
    assert!(second.core.library.is_none());
    assert!(
        second
            .core
            .messages
            .has_entry("RAWmakase did not close cleanly: skipped restoring the last photo")
    );
    let persisted = saved(&session_file);
    assert_eq!(persisted.last_path, None);
    assert!(persisted.auto_advance);

    second.exit_within(std::time::Duration::from_secs(5));
    drop(second);

    // Even after saving again before/during clean exit, the standalone photo does not come back.
    assert_eq!(saved(&session_file).last_path, None);
    Ok(())
}

/// A histogram hidden from its menu stays hidden at the next launch; shown, as
/// it is by default, it writes nothing.
#[test]
fn a_hidden_histogram_stays_hidden_between_launches() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.json");
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), Some(path.clone()));
    assert!(e.view.histogram_shown);
    e.save_session()?;
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert!(json.get("histogram_hidden").is_none());
    e.view.histogram_shown = false;
    e.save_session()?;
    let reopened = Editor::with_context(&ctx, None, saved(&path), Some(path.clone()));
    assert!(!reopened.view.histogram_shown);
    Ok(())
}

/// Slider Keys stays on across restarts once turned on; off, as it is by
/// default, writes nothing.
#[test]
fn slider_keys_state_persists_between_launches() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.json");
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), Some(path.clone()));
    assert!(!e.view.slider_keys.on);
    e.save_session()?;
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert!(json.get("slider_keys").is_none());
    e.toggle_slider_keys();
    assert!(e.view.slider_keys.on);
    let reopened = Editor::with_context(&ctx, None, saved(&path), Some(path.clone()));
    assert!(reopened.view.slider_keys.on);
    e.toggle_slider_keys();
    assert!(!e.view.slider_keys.on);
    let reopened_off = Editor::with_context(&ctx, None, saved(&path), Some(path.clone()));
    assert!(!reopened_off.view.slider_keys.on);
    Ok(())
}

/// Match lens profile in Before/After stays on across launches once enabled;
/// off by default, it writes nothing to `session.json`.
#[test]
fn before_match_lens_profile_persists_between_launches() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.json");
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), Some(path.clone()));
    assert!(!e.view.before_match_lens_profile);
    e.save_session()?;
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert!(json.get("before_match_lens_profile").is_none());
    e.toggle_before_match_lens_profile();
    assert!(e.view.before_match_lens_profile);
    let reopened = Editor::with_context(&ctx, None, saved(&path), Some(path.clone()));
    assert!(reopened.view.before_match_lens_profile);
    e.toggle_before_match_lens_profile();
    assert!(!e.view.before_match_lens_profile);
    let reopened_off = Editor::with_context(&ctx, None, saved(&path), Some(path.clone()));
    assert!(!reopened_off.view.before_match_lens_profile);

    // A failed save reports an error through the messages channel.
    let bad = dir.path().join("unwritable");
    std::fs::create_dir(&bad)?;
    e.core.session.set_file(Some(bad));
    e.toggle_before_match_lens_profile();
    assert!(e.view.before_match_lens_profile);
    assert!(
        e.core
            .messages
            .has_entry_with("Match lens profile not saved")
    );
    Ok(())
}

/// `remember_place` runs inside `draw` and must not perform synchronous file
/// writes or fsyncs on the UI thread; rapid updates coalesce and flush on exit
/// (#1649).
#[test]
fn remember_place_debounces_session_writes_off_the_ui_thread() -> anyhow::Result<()> {
    use crate::app::shell::workspace::LayoutEdit;
    let (d, mut e, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let session = d.path().join("session.json");
    e.core.session.set_file(Some(session.clone()));

    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    e.remember_place(LayoutEdit::Settled);
    assert!(
        !session.exists(),
        "remember_place must not write session.json synchronously on the UI thread"
    );

    e.core.library.as_mut().unwrap().select(Some(ids[1]));
    e.remember_place(LayoutEdit::Settled);
    e.exit_within(std::time::Duration::from_secs(5));
    assert_eq!(saved(&session).selected_photo, Some(ids[1]));
    Ok(())
}

#[cfg(unix)]
const SIGTERM_EDITOR_SESSION_ENV: &str = "RAWMAKASE_SIGTERM_EDITOR_SESSION";
#[cfg(unix)]
const SIGTERM_EDITOR_TARGET_PHOTO_ENV: &str = "RAWMAKASE_SIGTERM_EDITOR_TARGET_PHOTO";

/// Child-process entry point for [`sigterm_exits_cleanly_and_restores_develop_on_next_launch`];
/// inert unless `RAWMAKASE_SIGTERM_EDITOR_SESSION` is set.
#[cfg(unix)]
#[test]
fn sigterm_editor_helper() -> anyhow::Result<()> {
    use crate::app::shell::workspace::LayoutEdit;
    use std::io::Write;
    use std::sync::mpsc;
    use std::time::Duration;

    let Ok(session_path) = std::env::var(SIGTERM_EDITOR_SESSION_ENV) else {
        return Ok(());
    };
    let target_id = PhotoId(
        std::env::var(SIGTERM_EDITOR_TARGET_PHOTO_ENV)
            .expect("target photo id")
            .parse()
            .expect("valid photo id"),
    );
    let session_file = PathBuf::from(session_path);
    let loaded = saved(&session_file);

    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, loaded, Some(session_file.clone()));
    settle_catalog(&mut editor, &ctx);
    assert_eq!(editor.core.module, Module::Library);
    assert!(
        !std::fs::read(crate::app::preferences::session::LaunchGuard::path_for(
            &session_file
        ))?
        .is_empty(),
        "running editor must hold active session.lock marker"
    );

    // Move to photo `target_id` in Develop (leaving only a debounced session
    // write pending) and make an unsaved Develop edit so SIGTERM must flush
    // both `session.json` and the catalog edit in `on_exit`.
    let target_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(target_id)
        .expect("target photo in catalog")
        .path
        .clone();
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(target_id);
    editor.core.document.opened_at(target_path);
    editor.remember_place(LayoutEdit::Settled);
    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.7;
    editor.commit_edit(before, None);
    assert!(editor.core.document.edit.save_state().needs_save());

    // SAFETY: `SIG_DFL` is a standard disposition.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
    }
    let (tx, rx) = mpsc::channel();
    let mut watcher = crate::window_platform::quit::TerminationWatcher::install(move || {
        let _ = tx.send(());
    });
    let mut out = std::io::stdout().lock();
    writeln!(out, "EDITOR_SIGTERM_HELPER:ready")?;
    out.flush()?;

    rx.recv_timeout(Duration::from_secs(10))
        .expect("watcher must wake on SIGTERM");
    assert!(crate::window_platform::quit::termination_requested());
    eframe::App::on_exit(&mut editor, None);
    assert_eq!(watcher.stop(), Some(libc::SIGTERM));
    Ok(())
}

/// A desktop session ended by `SIGTERM` (even with "Ask before quitting" enabled)
/// runs `on_exit`, flushes pending `session.json` updates and dirty Develop edits,
/// clears `session.lock`, and restores Develop on the next launch without a crash
/// warning (#1706).
#[cfg(unix)]
#[test]
fn sigterm_exits_cleanly_and_restores_develop_on_next_launch() -> anyhow::Result<()> {
    use crate::app::preferences::session::{LaunchGuard, Session};
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir()?;
    let (catalog, [a, b], [_, b_path], folder_key) = two_photo_catalog(&dir)?;
    let session_file = dir.path().join("session.json");
    // Start in Library Grid on photo `a`; the child transitions to photo `b` in
    // Develop and applies a dirty edit right before SIGTERM.
    let initial = Session {
        last_path: Some(catalog.clone()),
        library_source: folder_key,
        selected_photo: Some(a),
        develop: false,
        confirm_quit: true,
        ..Default::default()
    };
    crate::storage::atomic_json(&session_file, &initial)?;

    let exe = std::env::current_exe()?;
    let mut child = Command::new(exe)
        .arg("--exact")
        .arg("app::preferences::session_editor_tests::sigterm_editor_helper")
        .arg("--nocapture")
        .env(SIGTERM_EDITOR_SESSION_ENV, &session_file)
        .env(SIGTERM_EDITOR_TARGET_PHOTO_ENV, b.0.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        assert!(n > 0, "editor helper exited before ready");
        if line.trim() == "EDITOR_SIGTERM_HELPER:ready" {
            break;
        }
    }

    // SAFETY: `child.id()` is the live child process we just spawned.
    assert_eq!(
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("editor helper did not exit after SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "editor helper failed: {status:?}");
    assert!(
        std::fs::read(LaunchGuard::path_for(&session_file))?.is_empty(),
        "SIGTERM exit must clear session.lock"
    );

    let persisted = saved(&session_file);
    assert!(persisted.develop, "SIGTERM must flush new Develop module");
    assert_eq!(
        persisted.selected_photo,
        Some(b),
        "SIGTERM must flush newly selected Develop photo"
    );
    let reopened_catalog = crate::catalog::Catalog::open(&catalog)?;
    let saved_edit = reopened_catalog
        .load_edit(b, &b_path)?
        .expect("SIGTERM must flush dirty Develop edit to catalog");
    assert_eq!(saved_edit.recipe.exposure, 0.7);

    let ctx = egui::Context::default();
    let mut relaunched = Editor::with_context(&ctx, None, persisted, Some(session_file));
    settle_catalog(&mut relaunched, &ctx);
    assert!(
        !relaunched
            .core
            .messages
            .has_entry_with("did not close cleanly"),
        "relaunch after SIGTERM must not report an unclean exit"
    );
    assert_eq!(relaunched.core.module, Module::Develop);
    assert_eq!(relaunched.core.document.catalog_photo, Some(b));
    relaunched.exit_within(Duration::from_secs(5));
    Ok(())
}

#[cfg(test)]
mod compatibility_tests {
    use crate::app::Editor;
    use crate::app::preferences::session::Session;
    use crate::model::settings_groups::{GroupInclusion, SettingGroup};
    use serde::Deserialize;
    use serde_json::json;

    /// `Session` as v0.4.10, the last release before AI Denoise, read it: strictly,
    /// so a value it cannot read drops the whole session and resets every
    /// preference. The panels and raw defaults it read leniently are left out.
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct SessionV0_4_10 {
        last_path: Option<std::path::PathBuf>,
        monitor: Option<std::path::PathBuf>,
        #[serde(default)]
        monitor_srgb: bool,
        #[serde(default)]
        maximized: bool,
        #[serde(default)]
        collapsed: std::collections::BTreeSet<String>,
        #[serde(default)]
        solo: std::collections::BTreeSet<String>,
        #[serde(default)]
        onboarding_done: bool,
        #[serde(default)]
        library_source: String,
        #[serde(default)]
        selected_photo: Option<i64>,
        #[serde(default)]
        develop: bool,
        #[serde(default)]
        demosaic: DemosaicV0_4_10,
        #[serde(default)]
        no_update_checks: bool,
        #[serde(default)]
        skipped_version: Option<String>,
        #[serde(default)]
        theme: Option<String>,
        #[serde(default)]
        theme_chosen: bool,
        #[serde(default)]
        auto_advance: bool,
        #[serde(default)]
        no_auto_black_white_mix: bool,
        #[serde(default)]
        no_lensfun_suggestions: bool,
        #[serde(default)]
        pause_checksums: bool,
        #[serde(default)]
        library_layout: LibraryLayoutV0_4_10,
        #[serde(default)]
        copy_groups: Option<Vec<GroupV0_4_10>>,
        #[serde(default)]
        crop_guides: CropGuideLayoutV0_4_10,
        #[serde(default)]
        crop_aspect: String,
        #[serde(default)]
        standard_preview_size: Option<u32>,
        #[serde(default)]
        decoded_cache_size_gib: Option<u32>,
        #[serde(default)]
        decoded_cache_folder: Option<std::path::PathBuf>,
        #[serde(default)]
        one_to_one_discard_days: Option<u32>,
    }
    #[derive(Default, Deserialize)]
    enum DemosaicV0_4_10 {
        #[default]
        #[serde(alias = "Libraw")]
        Rawmakase,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    #[allow(dead_code)]
    struct LibraryLayoutV0_4_10 {
        view: String,
        sort: String,
        reverse: bool,
        cell_style: String,
        thumb_size: Option<f32>,
        query: String,
        flags: Vec<i32>,
        rating: Option<i32>,
        rating_op: String,
        labels: Vec<String>,
        kind: String,
        filters_off: bool,
        subfolders_hidden: bool,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    #[allow(dead_code)]
    struct CropGuideLayoutV0_4_10 {
        guide: String,
        orientation: u32,
        show: String,
    }
    /// The one field v0.3.0 to v0.4.7 read that later releases retired, as they
    /// read it.
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct PinnedV0_4_7 {
        #[serde(default)]
        pinned: std::collections::BTreeSet<String>,
    }
    /// v0.4.10's setting groups; any other name fails its whole session.
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code)]
    enum GroupV0_4_10 {
        WhiteBalance,
        Exposure,
        Contrast,
        Highlights,
        Shadows,
        Whites,
        Blacks,
        Texture,
        Clarity,
        Dehaze,
        Vibrance,
        Saturation,
        TreatmentAndProfile,
        ToneCurve,
        ColorAdjustments,
        BlackWhiteMix,
        ColorGrading,
        Sharpening,
        LuminanceNoiseReduction,
        ColorNoiseReduction,
        LensProfileCorrections,
        ChromaticAberration,
        LensVignetting,
        UprightMode,
        UprightTransforms,
        TransformAdjustments,
        PostCropVignetting,
        Grain,
        ProcessVersion,
        Calibration,
        SpotRemoval,
        Crop,
        Masking,
    }

    /// A session as a later release might write it: fields this release does not
    /// know, beside ones it does.
    fn later_release_session() -> serde_json::Value {
        json!({
            "last_path": null,
            "monitor": null,
            "onboarding_done": true,
            "auto_advance": true,
            "theme": "nord.toml",
            "copy_groups": ["exposure", "some_later_group"],
            "copy_ai_denoise": true,
            "decoded_cache_size_gib": 16,
            "a_later_preference": {"nested": [1, 2, 3], "on": true},
            "another_later_flag": "kept as written",
        })
    }

    /// Loads `session` into an editor, saves it again, and returns what was saved.
    fn saved_through_the_editor(session: serde_json::Value) -> serde_json::Value {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::write(&path, serde_json::to_vec(&session).unwrap()).unwrap();
        let session: Session = crate::storage::read_json_or_default(&path);
        let mut e = Editor::with_context(&eframe::egui::Context::default(), None, session, None);
        e.core.session.set_file(Some(path.clone()));
        e.save_session().unwrap();
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
    }

    /// Fields a later release wrote survive this one loading and saving the session,
    /// so going back to that release keeps its preferences.
    #[test]
    fn fields_this_release_does_not_know_survive_a_save() {
        let saved = saved_through_the_editor(later_release_session());
        assert_eq!(
            saved["a_later_preference"],
            json!({"nested": [1, 2, 3], "on": true})
        );
        assert_eq!(saved["another_later_flag"], "kept as written");
        // Known fields are still this release's.
        assert_eq!(saved["onboarding_done"], true);
        assert_eq!(saved["theme"], "nord.toml");
        assert_eq!(saved["decoded_cache_size_gib"], 16);
    }

    /// A field that does not read as this release expects resets alone: the rest of
    /// the session, and the fields it does not know, are kept.
    #[test]
    fn a_malformed_field_resets_only_itself() {
        let mut session = later_release_session();
        let fields = session.as_object_mut().unwrap();
        fields.insert("maximized".into(), json!("yes"));
        fields.insert("collapsed".into(), json!(7));
        fields.insert("library_layout".into(), json!([1, 2]));
        fields.insert("library_source".into(), json!({"folder": 1}));
        fields.insert("selected_photo".into(), json!("photo"));
        fields.insert("demosaic".into(), json!("Amaze"));
        fields.insert("copy_groups".into(), json!(3));
        fields.insert("copy_ai_denoise".into(), json!("no"));
        fields.insert("crop_guides".into(), json!(false));
        fields.insert("standard_preview_size".into(), json!(-1));
        fields.insert("decoded_cache_folder".into(), json!(42));
        fields.insert("last_path".into(), json!(["not", "a", "path"]));
        let read: Session = serde_json::from_value(session.clone()).unwrap();
        assert!(read.onboarding_done && read.auto_advance);
        assert_eq!(read.theme.as_deref(), Some("nord.toml"));
        assert_eq!(read.decoded_cache_size_gib(), 16);
        assert!(!read.maximized && read.collapsed.is_empty());
        assert_eq!(read.library_layout, Default::default());
        assert_eq!(read.copy_groups(), None);
        assert_eq!(read.last_path, None);
        assert_eq!(read.decoded_cache_folder, None);

        let saved = saved_through_the_editor(session);
        assert_eq!(saved["onboarding_done"], true);
        assert_eq!(saved["another_later_flag"], "kept as written");
        serde_json::from_value::<SessionV0_4_10>(saved).unwrap();
    }

    /// What this release saves stays readable by v0.4.10, which drops a whole session
    /// it cannot read: AI Denoise's group stays out of `copy_groups`, and fields from
    /// a later release are ones it skips.
    #[test]
    fn a_saved_session_stays_readable_by_the_release_before_ai_denoise() {
        for ai_denoise in [GroupInclusion::Included, GroupInclusion::Excluded] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("session.json");
            std::fs::write(&path, serde_json::to_vec(&later_release_session()).unwrap()).unwrap();
            let session: Session = crate::storage::read_json_or_default(&path);
            let mut e =
                Editor::with_context(&eframe::egui::Context::default(), None, session, None);
            e.core.session.set_file(Some(path.clone()));
            e.core
                .session
                .copy_groups
                .set(SettingGroup::AiDenoise, ai_denoise);
            e.core
                .session
                .copy_groups
                .set(SettingGroup::AiUpscale, ai_denoise);
            e.core
                .session
                .copy_groups
                .set(SettingGroup::ColorNoiseReduction, GroupInclusion::Included);
            e.core.session.maximized = true;
            e.core.session.auto_advance = true;
            e.save_session().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let old: SessionV0_4_10 = serde_json::from_slice(&bytes).unwrap();
            assert!(old.maximized && old.auto_advance && old.onboarding_done);
            assert!(old.copy_groups.is_some_and(|g| !g.is_empty()));
            // And this release reads it back as it was.
            let back: Session = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(back.copy_groups(), Some(e.core.session.copy_groups.clone()));
        }
    }

    /// The Negative Conversion group, which no release before this one knows, never
    /// enters `copy_groups`: v0.4.10 reads the session strictly and would reset every
    /// preference over it, and the lenient releases after it would skip it anyway. It
    /// is saved apart, in `copy_negative`, a field older releases skip (and since
    /// v0.5.0 keep), so they lose at most that one checkbox. Synchronize's groups are
    /// written whole: every release that reads `sync_groups` skips names it doesn't
    /// know.
    #[test]
    fn a_saved_session_with_negative_conversion_stays_readable_by_older_releases() {
        for negative in [GroupInclusion::Included, GroupInclusion::Excluded] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("session.json");
            std::fs::write(&path, serde_json::to_vec(&later_release_session()).unwrap()).unwrap();
            let session: Session = crate::storage::read_json_or_default(&path);
            let mut e =
                Editor::with_context(&eframe::egui::Context::default(), None, session, None);
            e.core.session.set_file(Some(path.clone()));
            e.core
                .session
                .copy_groups
                .set(SettingGroup::NegativeConversion, negative);
            e.core
                .session
                .copy_groups
                .set(SettingGroup::Exposure, GroupInclusion::Included);
            let mut sync = crate::model::settings_groups::GroupSelection::none();
            sync.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
            sync.set(SettingGroup::Exposure, GroupInclusion::Included);
            e.core.session.sync_groups = Some(sync.clone());
            if negative == GroupInclusion::Included {
                e.core.session.expanded.insert("Negative".into());
            }
            e.core.session.maximized = true;
            e.save_session().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert!(
                !json["copy_groups"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|g| g == "negative_conversion"),
                "{json}"
            );
            assert_eq!(json["copy_negative"], negative == GroupInclusion::Included);
            assert_eq!(
                json.get("expanded").is_some(),
                negative == GroupInclusion::Included
            );
            let old: SessionV0_4_10 = serde_json::from_slice(&bytes).unwrap();
            assert!(old.maximized && old.onboarding_done);
            assert!(
                old.copy_groups
                    .is_some_and(|g| g.iter().any(|g| matches!(g, GroupV0_4_10::Exposure)))
            );
            // This release reads it back as it was, Synchronize's groups and expanded too.
            let back: Session = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(back.copy_groups(), Some(e.core.session.copy_groups.clone()));
            assert_eq!(back.sync_groups, Some(sync));
            assert_eq!(back.expanded, e.core.session.expanded);
        }
    }

    /// Sync Scope's masks left out are saved beside its groups, not in their
    /// list, which every release reads as groups; and read back with them.
    #[test]
    fn the_masks_sync_scope_leaves_out_are_saved_beside_its_groups() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut e = Editor::with_context(
            &eframe::egui::Context::default(),
            None,
            Session::default(),
            None,
        );
        e.core.session.set_file(Some(path.clone()));
        let mut scope = crate::model::settings_groups::GroupSelection::none();
        scope.set(SettingGroup::Masking, GroupInclusion::Included);
        scope.masks_mut().set("Sky", false);
        e.core.session.sync_groups = Some(scope.clone());
        e.save_session().unwrap();
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["sync_groups"], serde_json::json!(["masking"]));
        assert_eq!(json["sync_masks_left_out"], serde_json::json!(["Sky"]));
        let back: Session = crate::storage::read_json_or_default(&path);
        let e = Editor::with_context(&eframe::egui::Context::default(), None, back, None);
        assert_eq!(e.core.session.sync_groups, Some(scope));
    }

    /// A session from before Sync had a scope of its own, with Auto Sync on,
    /// keeps syncing Copy's groups, as it did: nothing Copy left out starts
    /// going to the other photos. With Auto Sync off, Sync Scope starts from
    /// its own default.
    #[test]
    fn an_older_session_with_auto_sync_on_syncs_copys_groups() {
        for auto_sync in [true, false] {
            let mut copy = crate::model::settings_groups::GroupSelection::none();
            copy.set(SettingGroup::Exposure, GroupInclusion::Included);
            let session = Session {
                copy_groups: Some(copy),
                auto_sync,
                sync_groups: None,
                ..Default::default()
            };
            let e = Editor::with_context(&eframe::egui::Context::default(), None, session, None);
            let scope = e.sync_groups();
            assert_eq!(
                scope.contains(SettingGroup::WhiteBalance),
                !auto_sync,
                "auto sync {auto_sync}"
            );
            if auto_sync {
                assert_eq!(scope, e.core.session.copy_groups);
            }
        }
    }

    /// Pinned panels, retired in v0.4.8, are still read strictly by v0.3.0 to v0.4.7:
    /// kept when they read as those releases expect, dropped when they do not.
    #[test]
    fn a_retired_field_is_kept_only_as_older_releases_read_it() {
        let mut session = later_release_session();
        session["pinned"] = json!(["Histogram", "Navigator"]);
        let saved = saved_through_the_editor(session.clone());
        assert_eq!(saved["pinned"], json!(["Histogram", "Navigator"]));
        serde_json::from_value::<PinnedV0_4_7>(saved).unwrap();
        for malformed in [json!(7), json!([1, 2]), json!(null), json!({"a": "b"})] {
            session["pinned"] = malformed;
            let saved = saved_through_the_editor(session.clone());
            assert!(saved.get("pinned").is_none(), "{saved}");
            assert_eq!(saved["another_later_flag"], "kept as written");
            serde_json::from_value::<PinnedV0_4_7>(saved).unwrap();
        }
    }

    /// General's Slow edits: no reduced previews by default and then not written, kept
    /// once turned on.
    #[test]
    fn the_reduced_previews_preference_persists() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session.json");
        let ctx = eframe::egui::Context::default();
        let mut e = Editor::with_context(&ctx, None, Session::default(), Some(path.clone()));
        assert!(!e.core.session.draft_previews);
        e.save_session()?;
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert!(json.get("draft_previews").is_none());
        e.set_draft_previews(true);
        assert!(!e.core.messages.has_entry_with("Slow edits not saved"));
        let back: Session = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert!(back.draft_previews);
        let e = Editor::with_context(&ctx, None, back, None);
        assert!(e.core.session.draft_previews);

        // A file where the session's folder would be: the choice holds for now, and the
        // failure to save it is said.
        std::fs::write(dir.path().join("blocked"), b"")?;
        let blocked = dir.path().join("blocked/session.json");
        let mut e = Editor::with_context(&ctx, None, Session::default(), Some(blocked));
        e.set_draft_previews(true);
        assert!(e.core.session.draft_previews);
        assert!(e.core.messages.has_entry_with("Slow edits not saved: "));
        Ok(())
    }

    /// The SDR rendition preference defaults to `HDR-off` (omitted from `session.json`),
    /// persists `Camera Raw`, tolerates unknown values from later releases, and notifies
    /// the open library so HDR thumbnails invalidate while SDR thumbnails stay cached.
    #[test]
    fn sdr_rendition_preference_persists_and_invalidates_only_hdr_library_cache()
    -> anyhow::Result<()> {
        use crate::model::hdr::SdrRenditionMode;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session.json");
        let ctx = eframe::egui::Context::default();
        let mut e = Editor::with_context(&ctx, None, Session::default(), Some(path.clone()));
        assert_eq!(e.core.session.sdr_rendition, SdrRenditionMode::HdrOff);
        e.save_session()?;
        let default_json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert!(default_json.get("sdr_rendition").is_none());

        e.set_sdr_rendition(SdrRenditionMode::CameraRaw);
        assert_eq!(e.core.session.sdr_rendition, SdrRenditionMode::CameraRaw);
        let cr_json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(cr_json["sdr_rendition"], "CameraRaw");

        let back: Session = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(back.sdr_rendition, SdrRenditionMode::CameraRaw);

        // Unknown future value falls back to default rather than discarding the session.
        let future: Session = serde_json::from_str(r#"{"sdr_rendition": "future-mode"}"#)?;
        assert_eq!(future.sdr_rendition, SdrRenditionMode::HdrOff);

        // LibraryCore::set_sdr_rendition invalidates cached previews for HDR photos only,
        // clears Develop's library_thumbnail guard, and does not mark uncached HDR photos renewing.
        let (_d, mut e, ids) =
            crate::app::testing::editor_with_catalog(&["sdr.RAF", "hdr.RAF", "uncached_hdr.RAF"])?;
        let [sdr_id, hdr_id, uncached_hdr_id] = [ids[0], ids[1], ids[2]];
        let photo_path = |e: &Editor, id| {
            e.core
                .library
                .as_ref()
                .unwrap()
                .session
                .photos()
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .path
                .clone()
        };
        let sdr_path = photo_path(&e, sdr_id);
        let hdr_path = photo_path(&e, hdr_id);
        let uncached_hdr_path = photo_path(&e, uncached_hdr_id);
        let sdr_recipe = crate::model::recipe::Recipe {
            exposure: 0.3,
            ..Default::default()
        };
        let mut hdr_recipe = sdr_recipe.clone();
        hdr_recipe.hdr.enabled = true;
        {
            let lib = e.core.library.as_mut().unwrap();
            for (id, p, r, cached) in [
                (sdr_id, &sdr_path, &sdr_recipe, true),
                (hdr_id, &hdr_path, &hdr_recipe, true),
                (uncached_hdr_id, &uncached_hdr_path, &hdr_recipe, false),
            ] {
                lib.session.save_edit(
                    id,
                    p,
                    &crate::storage::Identity::read(p)?,
                    r,
                    &Default::default(),
                    crate::catalog::HistoryUpdate::Keep,
                )?;
                if cached {
                    lib.cache.edited_requested.insert(id, 1);
                }
            }
        }
        e.preview.library_thumbnail = Some(hdr_recipe);
        e.set_sdr_rendition(SdrRenditionMode::CameraRaw);
        assert!(
            e.preview.library_thumbnail.is_none(),
            "set_sdr_rendition must clear Develop's library_thumbnail guard"
        );
        let lib = e.core.library.as_ref().unwrap();
        assert_eq!(lib.sdr_rendition(), SdrRenditionMode::CameraRaw);
        assert!(
            lib.cache.edited_requested.contains_key(&sdr_id),
            "ordinary SDR thumbnail must stay cached"
        );
        assert!(
            !lib.cache.edited_requested.contains_key(&hdr_id),
            "HDR thumbnail must be invalidated when sdr_rendition changes"
        );
        assert!(
            !lib.edit_pending(hdr_id) && !lib.edit_pending(uncached_hdr_id),
            "photos without a rendered edited preview must not be marked renewing"
        );
        Ok(())
    }

    /// General's HDR highlights: not held to the display's peak by default and then not
    /// written, kept once chosen.
    #[test]
    fn the_hdr_display_limit_preference_persists() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session.json");
        let ctx = eframe::egui::Context::default();
        let mut e = Editor::with_context(&ctx, None, Session::default(), Some(path.clone()));
        assert!(!e.core.session.hdr_limit_to_display);
        e.save_session()?;
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert!(json.get("hdr_limit_to_display").is_none());
        e.set_hdr_limit_to_display(true);
        assert!(!e.core.messages.has_entry_with("HDR highlights not saved"));
        let back: Session = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert!(back.hdr_limit_to_display);
        let e = Editor::with_context(&ctx, None, back, None);
        assert!(e.core.session.hdr_limit_to_display);

        // A file where the session's folder would be: the choice holds for now, and the
        // failure to save it is said.
        std::fs::write(dir.path().join("blocked"), b"")?;
        let blocked = dir.path().join("blocked/session.json");
        let mut e = Editor::with_context(&ctx, None, Session::default(), Some(blocked));
        e.set_hdr_limit_to_display(true);
        assert!(e.core.session.hdr_limit_to_display);
        assert!(e.core.messages.has_entry_with("HDR highlights not saved: "));
        Ok(())
    }
}
