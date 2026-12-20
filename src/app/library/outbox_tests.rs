use super::outbox::{Outbox, Request};
use super::*;
use crate::app::library::cell::PhotoAction;
use crate::app::testing::editor_with_catalog;
use crate::app::{Editor, Modal};

/// Chooses `action` in photo `id`'s thumbnail menu, as the grid does.
fn choose(e: &mut Editor, id: PhotoId, action: PhotoAction) {
    let ctx = e.context.clone();
    let mut library = e.library_host().unwrap();
    let photo = library.photo(id).unwrap().clone();
    library.photo_action(&ctx, &photo, action, true, Module::Library);
}

/// What the editor does with the Library's requests at the end of a frame.
fn carry_out(e: &mut Editor) {
    let ctx = e.context.clone();
    e.library_requests(&ctx);
}

#[test]
fn a_request_equal_to_the_last_one_queued_is_queued_once() {
    let mut outbox = Outbox::default();
    let find = |id| Request::Find(PhotoId(id));
    outbox.push(find(1), 0);
    outbox.push(find(1), 0);
    assert_eq!(outbox.len(), 1);
    // Different requests, and the first again after another, are all kept.
    outbox.push(find(2), 0);
    outbox.push(find(1), 0);
    assert_eq!(outbox.len(), 3);
    let order: Vec<_> = std::iter::from_fn(|| outbox.pop())
        .map(|(r, _)| r)
        .collect();
    assert_eq!(order, [find(1), find(2), find(1)]);
}

/// A dialog asked for after another in the same frame does not replace it. The
/// slots handed the Library's requests over by kind, Remove Copy before Read
/// Metadata, so Read's dialog replaced the one asked for first.
#[test]
fn a_second_dialog_asked_for_in_a_frame_leaves_the_first_open() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    choose(
        &mut e,
        ids[1],
        PhotoAction::Copy(CopyAction::Remove(ids[1])),
    );
    choose(&mut e, ids[0], PhotoAction::ReadMetadata);
    carry_out(&mut e);
    assert!(matches!(e.modal, Some(Modal::RemoveCopy(id)) if id == ids[1]));
    assert!(
        e.core
            .messages
            .line()
            .contains("Finish what the open window asks"),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

/// A file operation asked for after a dialog opened in the same frame is refused
/// too: its window would open over the dialog.
#[test]
fn a_file_operation_asked_for_after_a_dialog_is_refused() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    choose(&mut e, ids[0], PhotoAction::ReadMetadata);
    choose(&mut e, ids[0], PhotoAction::Rename);
    carry_out(&mut e);
    assert!(matches!(e.modal, Some(Modal::ReadMetadata(_))));
    assert!(!e.file_ops.dialog_open());
    assert!(
        e.core
            .messages
            .line()
            .contains("Finish what the open window asks")
    );
    Ok(())
}

/// A window open that is not one of the editor's dialogs (here Keyboard Shortcuts)
/// keeps a dialog from opening over it too.
#[test]
fn a_dialog_is_not_opened_over_another_window() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.view.shortcuts = true;
    choose(&mut e, ids[0], PhotoAction::ReadMetadata);
    carry_out(&mut e);
    assert!(e.modal.is_none());
    assert!(
        e.core
            .messages
            .line()
            .contains("Finish what the open window asks")
    );
    Ok(())
}

/// Requests are handed over in the order they were made, each when its turn comes:
/// one made before the lists changed names only the photos still listed, and one
/// whose photos are all gone is not handed over.
#[test]
fn a_request_made_before_the_lists_changed_names_only_photos_still_listed() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let mut library = e.library_host().unwrap();
    let copy = library.create_virtual_copy(ids[0])?.value;
    library.ask(Request::Read(vec![ids[0], copy]));
    library.ask(Request::Find(copy));
    library.ask(Request::Find(ids[1]));
    library.remove_virtual_copy(copy)?;
    assert_eq!(library.next_request(), Some(Request::Read(vec![ids[0]])));
    // The Find of the copy is gone, and says so; the next one comes instead.
    assert_eq!(library.next_request(), Some(Request::Find(ids[1])));
    assert!(library.messages.line().contains("no longer in the catalog"));
    assert_eq!(library.next_request(), None);
    Ok(())
}

/// Making a virtual copy changes the lists but leaves every photo there: a request
/// made before it keeps all its photos.
#[test]
fn a_request_made_before_a_copy_was_made_keeps_its_photos() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let mut library = e.library_host().unwrap();
    library.ask(Request::Read(ids.clone()));
    let before = library.session.generation();
    library.create_virtual_copy(ids[0])?;
    assert_ne!(library.session.generation(), before);
    assert_eq!(library.next_request(), Some(Request::Read(ids)));
    Ok(())
}

/// New Folder Inside offers to move the selection along; with the selection gone it
/// still makes the folder, offering nothing.
#[test]
fn a_new_folder_whose_photos_are_gone_is_still_asked_for() {
    let request = Request::File(FileRequest::NewFolder {
        root: crate::catalog::RootId(1),
        parent: String::new(),
        name: "New".into(),
        photos: vec![PhotoId(7)],
        inside: true,
    });
    assert_eq!(
        request.revalidated(|_| false),
        Some(Request::File(FileRequest::NewFolder {
            root: crate::catalog::RootId(1),
            parent: String::new(),
            name: "New".into(),
            photos: Vec::new(),
            inside: false,
        }))
    );
}

/// A virtual copy asked for while other work holds the catalog is not made, and the
/// message says why; the slots dropped it without a word.
#[test]
fn a_virtual_copy_refused_while_work_is_in_progress_says_why() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    assert!(e.core.activity.begin_dialog());
    choose(
        &mut e,
        ids[0],
        PhotoAction::Copy(CopyAction::Create(ids[0])),
    );
    carry_out(&mut e);
    assert_eq!(e.core.library.as_ref().unwrap().session.photos().len(), 1);
    assert!(
        e.core.messages.line().contains("Virtual copy not made"),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

/// Find on Disk while a file dialog is already open is not started, and says so.
#[test]
fn find_on_disk_while_a_file_dialog_is_open_says_why() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    assert!(e.core.activity.begin_dialog());
    choose(&mut e, ids[0], PhotoAction::FindOnDisk);
    carry_out(&mut e);
    assert!(
        e.core.messages.line().contains("Find on Disk waits"),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

/// Develop's filmstrip, like Lightroom's, offers Photo Merge for one of several
/// selected photos and merges them all, though its other entries act on the
/// photo alone. It was only ever offered in the Library's grid.
#[test]
fn the_filmstrip_merges_the_selection_its_photo_is_in() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ctx = e.context.clone();
    let mut library = e.library_host().unwrap();
    library.make_active(ids[0]);
    library.select_range_to(ids[1]);
    // As the filmstrip does outside the grid: its menus act on the photo alone.
    let whole_selection = false;
    use crate::app::library::cell::MenuTarget;
    assert_eq!(
        library.menu_target(ids[1], whole_selection),
        MenuTarget::PhotoInSelection
    );
    assert!(MenuTarget::PhotoInSelection.merges() && MenuTarget::PhotoInSelection.single());
    assert!(!library.menu_target(ids[2], whole_selection).merges());
    let photo = library.photo(ids[1]).unwrap().clone();
    library.photo_action(
        &ctx,
        &photo,
        PhotoAction::MergeHdr,
        whole_selection,
        Module::Develop,
    );
    carry_out(&mut e);
    assert_eq!(
        e.merge_hdr.dialog_photos(),
        Some(&ids[..2]),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

/// Export… in a grid photo's menu opens the Export dialog for the selection
/// the photo is in, as Ctrl+Shift+E does (#1228).
#[test]
fn export_in_the_grid_menu_exports_the_selection() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let mut library = e.library_host().unwrap();
    library.make_active(ids[0]);
    library.select_range_to(ids[1]);
    choose(&mut e, ids[1], PhotoAction::Export { previous: false });
    carry_out(&mut e);
    assert_eq!(
        e.export_dialog_photos().as_deref(),
        Some(&ids[..2]),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

/// In Develop's filmstrip, Export… on a photo of a Cmd-clicked selection exports
/// the whole selection, as in Lightroom; it exported the photo alone. A photo
/// outside the selection is exported alone.
#[test]
fn export_in_the_filmstrip_menu_exports_the_selection_its_photo_is_in() -> anyhow::Result<()> {
    // Photo 0 open, 1 and 2 Cmd-clicked in the filmstrip; the menu of 0, 2, then 3.
    for (clicked, exported) in [(0, 0..3), (2, 0..3), (3, 3..4)] {
        let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
        e.core.module = crate::app::Module::Develop;
        let ctx = e.context.clone();
        let mut library = e.library_host().unwrap();
        library.make_active(ids[0]);
        for id in [ids[1], ids[2]] {
            assert!(library.develop_select(id, Some(ids[0]), eframe::egui::Modifiers::COMMAND));
        }
        let photo = library.photo(ids[clicked]).unwrap().clone();
        // As the filmstrip does outside the grid.
        let whole_selection = false;
        library.photo_action(
            &ctx,
            &photo,
            PhotoAction::Export { previous: false },
            whole_selection,
            Module::Develop,
        );
        carry_out(&mut e);
        assert_eq!(
            e.export_dialog_photos().as_deref(),
            Some(&ids[exported]),
            "photo {clicked}: {}",
            e.core.messages.line()
        );
    }
    Ok(())
}

/// Develop's Export… and Cmd+Shift+E export the filmstrip's selection when the
/// open photo is in it, and the open photo alone when nothing else is selected.
#[test]
fn export_in_develop_exports_the_filmstrip_selection() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    e.core.module = crate::app::Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    let mut library = e.library_host().unwrap();
    library.make_active(ids[0]);
    e.open_export_dialog();
    assert_eq!(e.export_dialog_photos().as_deref(), Some(&ids[..1]));
    let mut library = e.library_host().unwrap();
    assert!(library.develop_select(ids[2], Some(ids[0]), eframe::egui::Modifiers::COMMAND));
    e.open_export_dialog();
    assert_eq!(
        e.export_dialog_photos().as_deref(),
        Some(&[ids[0], ids[2]][..]),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

/// Export… from a menu while another window is open waits, as other dialogs do.
#[test]
fn export_from_a_menu_is_not_opened_over_another_window() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.view.shortcuts = true;
    choose(&mut e, ids[0], PhotoAction::Export { previous: false });
    carry_out(&mut e);
    assert_eq!(e.export_dialog_photos(), None);
    assert!(
        e.core
            .messages
            .line()
            .contains("Finish what the open window asks")
    );
    Ok(())
}

/// Move to Trash… and Remove from Catalog… in the filmstrip's menu act on the
/// selection the photo is in, outside the grid too (Develop and the Loupe); a
/// photo outside the selection goes alone (#1694).
#[test]
fn trash_and_remove_in_the_filmstrip_menu_act_on_the_selection_its_photo_is_in()
-> anyhow::Result<()> {
    // Develop: photo 0 open, 1 and 2 Cmd-clicked in the filmstrip; menu on 0, 2, then 3.
    for (clicked, expected) in [(0, 0..3), (2, 0..3), (3, 3..4)] {
        let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
        e.core.module = crate::app::Module::Develop;
        let ctx = e.context.clone();
        let mut library = e.library_host().unwrap();
        library.make_active(ids[0]);
        for id in [ids[1], ids[2]] {
            assert!(library.develop_select(id, Some(ids[0]), eframe::egui::Modifiers::COMMAND));
        }
        let photo = library.photo(ids[clicked]).unwrap().clone();
        // As the filmstrip does outside the grid.
        library.photo_action(&ctx, &photo, PhotoAction::Trash, false, Module::Develop);
        assert_eq!(
            library.next_request(),
            Some(Request::File(FileRequest::Trash(ids[expected].to_vec()))),
            "Develop Trash on photo {clicked}"
        );
    }
    // Entering Develop while the Library's view is still Compare must still
    // act on the whole filmstrip selection.
    {
        let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
        let ctx = e.context.clone();
        {
            let mut library = e.library_host().unwrap();
            library.make_active(ids[0]);
            library.select_range_to(ids[1]);
            library.open_compare();
            assert!(library.compare_open());
        }
        e.core.module = crate::app::Module::Develop;
        let mut library = e.library_host().unwrap();
        // ids[0] and ids[1] are already selected from Compare; Cmd-click ids[2]
        // to grow the selection to all three.
        assert!(library.develop_select(ids[2], Some(ids[0]), eframe::egui::Modifiers::COMMAND));
        let photo = library.photo(ids[2]).unwrap().clone();
        library.photo_action(&ctx, &photo, PhotoAction::Trash, false, Module::Develop);
        assert_eq!(
            library.next_request(),
            Some(Request::File(FileRequest::Trash(ids[0..3].to_vec()))),
            "Develop Trash after Compare must still use the selection"
        );
        library.photo_action(&ctx, &photo, PhotoAction::Remove, false, Module::Develop);
        assert_eq!(
            library.next_request(),
            Some(Request::File(FileRequest::Remove(ids[0..3].to_vec()))),
            "Develop Remove after Compare must still use the selection"
        );
    }
    // Loupe: Remove from Catalog… on a selected photo takes the whole
    // selection; on an unselected photo takes that photo alone.
    for (clicked, expected) in [(0, 0..2), (1, 0..2), (2, 2..3)] {
        let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
        let ctx = e.context.clone();
        let mut library = e.library_host().unwrap();
        library.make_active(ids[0]);
        library.select_range_to(ids[1]);
        library.open_loupe();
        let photo = library.photo(ids[clicked]).unwrap().clone();
        library.photo_action(&ctx, &photo, PhotoAction::Remove, false, Module::Library);
        assert_eq!(
            library.next_request(),
            Some(Request::File(FileRequest::Remove(ids[expected].to_vec()))),
            "Loupe Remove on photo {clicked}"
        );
    }
    // Compare: Select and Candidate are both in `selection.selected`, so Trash
    // and Remove from the filmstrip menu act only on the right-clicked photo.
    {
        let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
        let ctx = e.context.clone();
        let mut library = e.library_host().unwrap();
        library.make_active(ids[0]);
        library.select_range_to(ids[1]);
        library.make_active(ids[0]);
        library.open_compare();
        let candidate = library.photo(ids[1]).unwrap().clone();
        library.photo_action(&ctx, &candidate, PhotoAction::Trash, false, Module::Library);
        assert_eq!(
            library.next_request(),
            Some(Request::File(FileRequest::Trash(vec![ids[1]]))),
            "Compare Trash must not take Select with Candidate"
        );
        library.photo_action(
            &ctx,
            &candidate,
            PhotoAction::Remove,
            false,
            Module::Library,
        );
        assert_eq!(
            library.next_request(),
            Some(Request::File(FileRequest::Remove(vec![ids[1]]))),
            "Compare Remove must not take Select with Candidate"
        );
    }
    Ok(())
}
