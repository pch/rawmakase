//! Import from Another Catalog in the app: what the status line says once it ran,
//! and the Catalog menu's row.
use crate::app::Event;
use crate::app::catalog::types::ReadyCatalog;
use crate::app::library::Library;
use crate::catalog::{Catalog, CatalogImport};
use eframe::egui;

/// A Library on a catalog with one photo, in `dir`.
fn library(dir: &std::path::Path) -> anyhow::Result<Box<crate::app::library::LibraryCore>> {
    let photos = dir.join("photos");
    std::fs::create_dir_all(&photos)?;
    std::fs::write(photos.join("home.ARW"), b"identity fixture")?;
    let path = dir.join("photos.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;
    Ok(Library::load(&path, egui::Context::default())?.core)
}

/// A ReadyCatalog on a catalog with one photo, in `dir`.
fn ready_catalog(dir: &std::path::Path) -> anyhow::Result<Box<ReadyCatalog>> {
    let photos = dir.join("photos");
    std::fs::create_dir_all(&photos)?;
    std::fs::write(photos.join("home.ARW"), b"identity fixture")?;
    let path = dir.join("photos.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;
    Ok(Box::new(ReadyCatalog::new(
        crate::catalog_session::CatalogSession::open(&path.into())?,
    )))
}

/// The Library's status line after `imported` was reported.
fn said(imported: &CatalogImport) -> anyhow::Result<(String, Option<String>)> {
    let dir = tempfile::tempdir()?;
    let event = super::catalog_imported(
        Event::CatalogReady(Ok(ready_catalog(dir.path())?)),
        "Trip",
        imported,
    );
    let Event::CatalogReady(Ok(ready)) = event else {
        panic!("not a ready catalog");
    };
    Ok((
        ready.messages.line().to_string(),
        ready.messages.detail().map(str::to_string),
    ))
}

#[test]
fn the_status_line_says_what_was_imported() -> anyhow::Result<()> {
    let (line, detail) = said(&CatalogImport {
        added: 12,
        present: 3,
        ..Default::default()
    })?;
    assert_eq!(
        line,
        "Imported 12 photos from Trip. 3 photos were in this catalog already."
    );
    assert_eq!(detail, None);
    Ok(())
}

#[test]
fn the_status_line_names_the_photos_left_out_and_why() -> anyhow::Result<()> {
    let (line, detail) = said(&CatalogImport {
        added: 1,
        missing: vec!["/Volumes/Card/a.ARW".into()],
        unplaced: vec!["/elsewhere/b.ARW".into(), "/elsewhere/c.ARW".into()],
        ..Default::default()
    })?;
    assert_eq!(
        line,
        "Imported 1 photo from Trip. Not imported: 1 photo not found on this computer, \
         2 photos whose folder could not be placed in this catalog."
    );
    assert_eq!(
        detail.as_deref(),
        Some("/Volumes/Card/a.ARW\n/elsewhere/b.ARW\n/elsewhere/c.ARW")
    );
    Ok(())
}

#[test]
fn importing_a_catalog_holds_the_close_guard_until_done() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let trip_photos = root.join("trip");
    std::fs::create_dir_all(&trip_photos)?;
    std::fs::write(trip_photos.join("t1.ARW"), b"trip fixture")?;
    let trip = root.join("Trip.rawmakase");
    Catalog::create(&trip)?.add_folder(&trip_photos)?;

    let ctx = egui::Context::default();
    let mut editor = crate::app::Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.library = Some(library(&root)?);

    editor.start_catalog_import(trip, &ctx);

    assert!(editor.core.activity.is_changing_folder());
    assert!(editor.closing_waits_for().is_some());
    assert!(
        editor
            .core
            .catalog_work()
            .is_some_and(|w| w.contains("Trip"))
    );

    crate::app::testing::settle_catalog(&mut editor, &ctx);

    assert!(!editor.core.activity.is_busy());
    assert_eq!(editor.closing_waits_for(), None);
    assert_eq!(editor.core.catalog_work(), None);
    assert_eq!(
        editor.core.library.as_ref().unwrap().session.photos().len(),
        2
    );
    assert_eq!(editor.core.messages.line(), "Imported 1 photo from Trip.");
    Ok(())
}

/// The Catalog menu with Import from Another Catalog… under Import from Lightroom,
/// for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]). The menu opens on a
/// click, which a shot can't make, so it is drawn on a panel.
#[test]
fn shots_of_import_from_catalog_in_the_catalog_menu() {
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    crate::app::ui::shots::shot(
        "import-from-catalog-menu",
        egui::Vec2::new(300., 380.),
        move |e, _ctx| {
            e.core.library = Some(library(&path).unwrap());
            e.onboarding.visible = false;
        },
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 268., |ui| e.catalog_menu(ui, ctx));
        },
    );
}

#[test]
fn shots_of_find_missing_photos_in_the_catalog_menu() {
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dir_busy = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let path_busy = dir_busy.path().to_path_buf();
    crate::app::ui::shots::shot(
        "find-missing-photos-menu",
        egui::Vec2::new(300., 380.),
        move |e, _ctx| {
            let mut lib = library(&path).unwrap();
            lib.wait_for_availability();
            e.core.library = Some(lib);
            e.onboarding.visible = false;
        },
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 268., |ui| e.catalog_menu(ui, ctx));
        },
    );
    crate::app::ui::shots::shot(
        "find-missing-photos-menu-checking",
        egui::Vec2::new(300., 380.),
        move |e, _ctx| {
            let mut lib = library(&path_busy).unwrap();
            lib.wait_for_availability();
            lib.availability.queue_result_for_tests(Default::default());
            e.core.library = Some(lib);
            e.onboarding.visible = false;
        },
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 268., |ui| e.catalog_menu(ui, ctx));
        },
    );
}
