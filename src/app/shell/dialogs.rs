//! File chooser intent, uniform [`HostRequest`] dispatch, and the default
//! `rfd` host adapter.
//!
//! All native file/folder/save dialogs in `src/app/` go through
//! [`Editor::request_file_dialog`] and complete asynchronously via
//! [`Event::HostDialog`], so any frontend (`rfd`, `NSOpenPanel`, Win32,
//! Electron IPC) plugs in through [`DialogRunner`].
use crate::app::shell::host::{
    DialogId, DialogOrigin, DialogRunner, FileFilter, HostDialogResult, HostRequest,
};
use crate::app::{Editor, worker::Event};
use crate::catalog::{CatalogLocation, PhotoId};
use crate::import::ImportKind;
use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum FileDialog {
    MonitorProfile,
    LoadPreset,
    SavePreset,
    CameraProfile,
    /// LUTs expecting colors in this space (Import LUTs).
    Luts(crate::camera_profiles::LutSpace),
    LensProfile,
    ImportXmp,
    /// A folder to scan for profiles or presets, subfolders included.
    ImportFolder(ImportKind),
    /// Where decoded images are cached.
    DecodeCacheFolder,
    /// A program for Edit In: an application on macOS, a program elsewhere.
    ExternalEditor,
}

#[derive(Clone)]
pub(in crate::app) enum CatalogDialog {
    Create,
    Open,
    ImportLightroom,
    /// Another RAWmakase catalog's photos added to the open one.
    ImportCatalog,
    Folder(FolderAction),
}

pub(crate) use crate::app::shell::host::FolderAction;

/// Continuation carried across an asynchronous [`HostRequest`] file dialog
/// until its [`Event::HostDialog`] completion arrives.
pub(in crate::app) enum DialogPurpose {
    File(FileDialog),
    CatalogCreate,
    CatalogOpen,
    CatalogImportLightroomSource,
    CatalogImportLightroomDestination(PathBuf),
    CatalogImportLightroomHere,
    CatalogImportCatalog,
    CatalogFolder {
        action: FolderAction,
        current: CatalogLocation,
    },
    CatalogExport {
        catalog: CatalogLocation,
        request: Box<crate::app::library::CatalogExportRequest>,
    },
    FileOnDisk(PhotoId),
    ExportPresets {
        paths: Vec<PathBuf>,
        zip: bool,
    },
    Extension(crate::app::extensions::PathTarget),
    ExportFolder,
    WatermarkImage,
    ImportFolder {
        dialog: u64,
        pick: crate::app::file_ops::ImportPick,
    },
}

/// Tracks in-flight [`HostRequest`] dialogs by [`DialogId`].
#[derive(Default)]
pub(in crate::app) struct PendingDialogs {
    next_id: u64,
    pending: HashMap<DialogId, DialogPurpose>,
}

impl PendingDialogs {
    fn insert(&mut self, purpose: DialogPurpose) -> DialogId {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = DialogId(self.next_id);
        self.pending.insert(id, purpose);
        id
    }

    fn take(&mut self, id: DialogId) -> Option<DialogPurpose> {
        self.pending.remove(&id)
    }
}

/// File filter for RAWmakase catalogs.
pub(in crate::app) fn catalog_filter() -> FileFilter {
    FileFilter::new("RAWmakase catalog", &["rawmakase"])
}

/// Default desktop [`DialogRunner`] backed by `rfd::FileDialog` on a background
/// thread (the single `rfd` adapter in the codebase). A panic inside `rfd` is
/// caught and reported as [`HostDialogResult::Cancelled`] so busy flags never
/// strand.
pub(in crate::app) fn rfd_dialog_runner() -> DialogRunner {
    Arc::new(|request, _origin, complete| {
        std::thread::spawn(move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_rfd_dialog(request)))
                    .unwrap_or(HostDialogResult::Cancelled);
            complete(result);
        });
    })
}

fn run_rfd_dialog(request: HostRequest) -> HostDialogResult {
    match request {
        HostRequest::PickFile {
            title,
            directory,
            filters,
            multiple,
        } => {
            let mut dialog = rfd::FileDialog::new();
            if let Some(title) = title {
                dialog = dialog.set_title(title);
            }
            if let Some(directory) = directory {
                dialog = dialog.set_directory(directory);
            }
            for filter in &filters {
                let exts: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
                dialog = dialog.add_filter(&filter.name, &exts);
            }
            if multiple {
                match dialog.pick_files() {
                    Some(paths) => HostDialogResult::Picked(paths),
                    None => HostDialogResult::Cancelled,
                }
            } else {
                match dialog.pick_file() {
                    Some(path) => HostDialogResult::Picked(vec![path]),
                    None => HostDialogResult::Cancelled,
                }
            }
        }
        HostRequest::PickFolder { title, directory } => {
            crate::platform::network::prepare_filesystem_bridge();
            let mut dialog = rfd::FileDialog::new();
            if let Some(title) = title {
                dialog = dialog.set_title(title);
            }
            if let Some(directory) = directory {
                dialog = dialog.set_directory(directory);
            }
            match dialog.pick_folder() {
                Some(folder) => HostDialogResult::Picked(vec![folder]),
                None => HostDialogResult::Cancelled,
            }
        }
        HostRequest::SaveFile {
            title,
            directory,
            file_name,
            filters,
        } => {
            let mut dialog = rfd::FileDialog::new();
            if let Some(title) = title {
                dialog = dialog.set_title(title);
            }
            if let Some(directory) = directory {
                dialog = dialog.set_directory(directory);
            }
            if let Some(file_name) = file_name {
                dialog = dialog.set_file_name(file_name);
            }
            for filter in &filters {
                let exts: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
                dialog = dialog.add_filter(&filter.name, &exts);
            }
            match dialog.save_file() {
                Some(path) => HostDialogResult::Picked(vec![path]),
                None => HostDialogResult::Cancelled,
            }
        }
    }
}

impl Editor {
    /// Requests a native file/folder/save dialog from the host and delivers its
    /// result back as [`Event::HostDialog`].
    pub(in crate::app) fn request_file_dialog(
        &mut self,
        request: HostRequest,
        purpose: DialogPurpose,
        origin: DialogOrigin,
    ) -> DialogId {
        let id = self.pending_dialogs.insert(purpose);
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        self.core.run_dialog(
            request,
            origin,
            Box::new(move |result| {
                let _ = tx.send(Event::HostDialog { id, result });
                wake();
            }),
        );
        id
    }

    pub(in crate::app) fn dialog(
        &mut self,
        kind: FileDialog,
        origin: DialogOrigin,
        _ctx: &egui::Context,
    ) {
        if !self.core.activity.begin_dialog() {
            return;
        }
        let request = match kind {
            FileDialog::CameraProfile => import_files_request(ImportKind::CameraProfiles),
            FileDialog::Luts(space) => import_files_request(ImportKind::Luts(space)),
            FileDialog::LensProfile => import_files_request(ImportKind::LensProfiles),
            FileDialog::ImportXmp => import_files_request(ImportKind::Presets),
            FileDialog::DecodeCacheFolder | FileDialog::ImportFolder(_) => {
                HostRequest::PickFolder {
                    title: None,
                    directory: None,
                }
            }
            FileDialog::ExternalEditor => external_editor_request(),
            FileDialog::MonitorProfile => HostRequest::PickFile {
                title: None,
                directory: None,
                filters: vec![FileFilter::new("ICC profile", &["icc", "icm"])],
                multiple: false,
            },
            FileDialog::LoadPreset => HostRequest::PickFile {
                title: None,
                directory: None,
                filters: vec![FileFilter::new("RAWmakase preset", &["json"])],
                multiple: false,
            },
            FileDialog::SavePreset => HostRequest::SaveFile {
                title: None,
                directory: None,
                file_name: Some("preset.json".into()),
                filters: Vec::new(),
            },
        };
        self.request_file_dialog(request, DialogPurpose::File(kind), origin);
    }

    /// Dispatches the [`HostDialogResult`] for an earlier [`Self::request_file_dialog`].
    pub(in crate::app) fn handle_host_dialog(
        &mut self,
        id: DialogId,
        result: HostDialogResult,
        ctx: &egui::Context,
    ) {
        let Some(purpose) = self.pending_dialogs.take(id) else {
            return;
        };
        let mut paths = match result {
            HostDialogResult::Picked(paths) => paths,
            HostDialogResult::Cancelled => Vec::new(),
        };
        match purpose {
            DialogPurpose::File(kind) => {
                let event = if paths.is_empty() {
                    Event::DialogClosed
                } else {
                    match kind {
                        FileDialog::CameraProfile => {
                            Event::Import(ImportKind::CameraProfiles, paths)
                        }
                        FileDialog::Luts(space) => Event::Import(ImportKind::Luts(space), paths),
                        FileDialog::LensProfile => Event::Import(ImportKind::LensProfiles, paths),
                        FileDialog::ImportXmp => Event::Import(ImportKind::Presets, paths),
                        FileDialog::ImportFolder(import) => Event::Import(import, paths),
                        FileDialog::DecodeCacheFolder => Event::DecodeCacheFolder(paths.remove(0)),
                        FileDialog::ExternalEditor => Event::ExternalEditor(paths.remove(0)),
                        FileDialog::MonitorProfile => Event::Monitor(paths.remove(0)),
                        FileDialog::LoadPreset => Event::PresetLoad(paths.remove(0)),
                        FileDialog::SavePreset => Event::PresetSave(paths.remove(0)),
                    }
                };
                let _ = self.core.tx.send(event);
            }
            DialogPurpose::CatalogCreate => match paths.into_iter().next() {
                Some(path) => self.run_catalog_create(path, ctx),
                None => {
                    self.core.set_catalog_work(None);
                    self.core.activity.finish_dialog();
                }
            },
            DialogPurpose::CatalogOpen => match paths.into_iter().next() {
                Some(path) => self.run_catalog_open(path, ctx),
                None => {
                    self.core.set_catalog_work(None);
                    self.core.activity.finish_dialog();
                }
            },
            DialogPurpose::CatalogImportLightroomSource => match paths.into_iter().next() {
                Some(source) => {
                    let file_name = format!(
                        "{}.rawmakase",
                        source.file_stem().unwrap_or_default().to_string_lossy()
                    );
                    self.request_file_dialog(
                        HostRequest::SaveFile {
                            title: None,
                            directory: None,
                            file_name: Some(file_name),
                            filters: vec![catalog_filter()],
                        },
                        DialogPurpose::CatalogImportLightroomDestination(source),
                        DialogOrigin::MainWindow,
                    );
                }
                None => {
                    self.core.set_catalog_work(None);
                    self.core.activity.finish_dialog();
                }
            },
            DialogPurpose::CatalogImportLightroomDestination(source) => {
                match paths.into_iter().next() {
                    Some(destination) => {
                        self.run_catalog_import_lightroom(source, destination, ctx)
                    }
                    None => {
                        self.core.set_catalog_work(None);
                        self.core.activity.finish_dialog();
                    }
                }
            }
            DialogPurpose::CatalogImportLightroomHere => match paths.into_iter().next() {
                Some(source) => self.run_import_lightroom_here(source, ctx),
                None => {
                    self.core.set_catalog_work(None);
                    self.core.activity.finish_dialog();
                }
            },
            DialogPurpose::CatalogImportCatalog => {
                self.core.activity.finish_dialog();
                if let Some(source) = paths.into_iter().next() {
                    self.start_catalog_import(source, ctx);
                }
            }
            DialogPurpose::CatalogFolder { action, current } => match paths.into_iter().next() {
                Some(path) => self.run_catalog_folder_action(action, current, path, ctx),
                None => {
                    self.core.set_catalog_work(None);
                    self.core.activity.finish_dialog();
                }
            },
            DialogPurpose::CatalogExport { catalog, request } => match paths.into_iter().next() {
                Some(destination) => self.run_catalog_export(catalog, *request, destination),
                None => self.catalog_exported(Ok(None)),
            },
            DialogPurpose::FileOnDisk(photo) => {
                self.core.activity.finish_dialog();
                if let Some(file) = paths.into_iter().next() {
                    self.start_find_on_disk(photo, file);
                }
            }
            DialogPurpose::ExportPresets { paths: src, zip } => match paths.into_iter().next() {
                Some(to) => self.run_export_presets(src, to, zip, ctx),
                None => self.core.activity.finish_dialog(),
            },
            DialogPurpose::Extension(target) => {
                let chosen = paths.into_iter().next();
                self.extension_done(crate::app::extensions::Done::Chosen(target, chosen));
            }
            DialogPurpose::ExportFolder => {
                self.finish_export_folder_pick(paths.into_iter().next());
            }
            DialogPurpose::WatermarkImage => {
                self.finish_watermark_image_pick(id, paths.into_iter().next());
            }
            DialogPurpose::ImportFolder { dialog, pick } => {
                self.finish_import_folder_pick(dialog, pick, paths.into_iter().next());
            }
        }
    }
}

fn import_files_request(import: ImportKind) -> HostRequest {
    let (name, extensions) = import.filter();
    HostRequest::PickFile {
        title: None,
        directory: None,
        filters: vec![FileFilter::new(name, extensions)],
        multiple: true,
    }
}

/// Add Editor…'s chooser: on macOS an application bundle from Applications,
/// on Windows a program file, elsewhere any file.
fn external_editor_request() -> HostRequest {
    if cfg!(target_os = "macos") {
        HostRequest::PickFile {
            title: Some("Choose an External Editor".into()),
            directory: Some(PathBuf::from("/Applications")),
            filters: vec![FileFilter::new("Application", &["app"])],
            multiple: false,
        }
    } else if cfg!(windows) {
        HostRequest::PickFile {
            title: Some("Choose an External Editor".into()),
            directory: None,
            filters: vec![FileFilter::new("Program", &["exe"])],
            multiple: false,
        }
    } else {
        HostRequest::PickFile {
            title: Some("Choose an External Editor".into()),
            directory: None,
            filters: Vec::new(),
            multiple: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::file_ops::ImportPick;
    use crate::export_settings::Destination;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// Installs a deterministic synchronous [`DialogRunner`] that records every
    /// [`HostRequest`] and answers from `replies` in FIFO order.
    fn install_fake_dialogs(
        editor: &mut Editor,
        replies: impl IntoIterator<Item = HostDialogResult>,
    ) -> Arc<Mutex<Vec<HostRequest>>> {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let queue = Arc::new(Mutex::new(replies.into_iter().collect::<VecDeque<_>>()));
        let recorded = Arc::clone(&requests);
        editor
            .core
            .set_dialog_runner(Arc::new(move |request, _origin, complete| {
                recorded.lock().unwrap().push(request);
                let reply = queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(HostDialogResult::Cancelled);
                complete(reply);
            }));
        requests
    }

    fn test_editor() -> Editor {
        let ctx = egui::Context::default();
        Editor::with_context(&ctx, None, Default::default(), None)
    }

    #[test]
    fn file_dialog_cancel_clears_activity_and_issues_pick_file() {
        let mut editor = test_editor();
        let requests = install_fake_dialogs(&mut editor, [HostDialogResult::Cancelled]);
        let ctx = editor.context.clone();

        editor.dialog(
            FileDialog::MonitorProfile,
            DialogOrigin::PreferencesWindow,
            &ctx,
        );
        assert!(editor.core.activity.is_busy());
        editor.events(&ctx);

        assert!(!editor.core.activity.is_busy());
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(matches!(
            &requests[0],
            HostRequest::PickFile {
                multiple: false,
                filters,
                ..
            } if filters == &[FileFilter::new("ICC profile", &["icc", "icm"])]
        ));
    }

    #[test]
    fn import_lightroom_two_step_dialog_and_cancel_at_step_two() {
        let mut editor = test_editor();
        let requests = install_fake_dialogs(
            &mut editor,
            [
                HostDialogResult::Picked(vec![PathBuf::from("/tmp/MyCatalog.lrcat")]),
                HostDialogResult::Cancelled,
            ],
        );
        let ctx = editor.context.clone();

        editor.catalog_dialog(CatalogDialog::ImportLightroom, &ctx);
        assert!(editor.core.activity.is_busy());
        assert!(editor.core.catalog_work().is_none());

        // Step 1 completes and issues step 2 (`SaveFile`), which immediately replies `Cancelled`.
        editor.events(&ctx);

        assert!(!editor.core.activity.is_busy());
        assert!(editor.core.catalog_work().is_none());
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(matches!(
            &requests[0],
            HostRequest::PickFile {
                multiple: false,
                filters,
                ..
            } if filters == &[FileFilter::new("Lightroom catalog", &["lrcat"])]
        ));
        assert!(matches!(
            &requests[1],
            HostRequest::SaveFile {
                file_name: Some(name),
                filters,
                ..
            } if name == "MyCatalog.rawmakase" && filters == &[catalog_filter()]
        ));
    }

    #[test]
    fn export_folder_pick_and_cancel_go_through_host_dialog() {
        let mut editor = test_editor();
        let chosen = PathBuf::from("/tmp/rawmakase-export-out");
        let requests = install_fake_dialogs(
            &mut editor,
            [
                HostDialogResult::Picked(vec![chosen.clone()]),
                HostDialogResult::Cancelled,
            ],
        );
        let ctx = editor.context.clone();
        editor.exports.dialog = true;

        editor.choose_export_folder();
        assert!(editor.exports.picking);
        editor.events(&ctx);

        assert!(!editor.exports.picking);
        assert_eq!(editor.exports.draft.folder.as_ref(), Some(&chosen));
        assert_eq!(editor.exports.draft.destination, Destination::Folder);

        // Second call cancelled: clears picking without erasing earlier choice.
        editor.choose_export_folder();
        assert!(editor.exports.picking);
        editor.events(&ctx);
        assert!(!editor.exports.picking);
        assert_eq!(editor.exports.draft.folder.as_ref(), Some(&chosen));

        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(matches!(&requests[0], HostRequest::PickFolder { .. }));
    }

    #[test]
    fn import_folder_ignores_stale_dialog_id_after_reopen() {
        let (_dir, mut editor, _) = crate::app::testing::editor_with_catalog(&["a.RAF"]).unwrap();
        editor.request_import();
        assert!(editor.file_ops.import_open());

        // Capture the completion callback so we can close and reopen before answering.
        type DialogComplete = Box<dyn FnOnce(HostDialogResult) + Send>;
        let held: Arc<Mutex<Option<DialogComplete>>> = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&held);
        editor
            .core
            .set_dialog_runner(Arc::new(move |_request, _origin, complete| {
                *slot.lock().unwrap() = Some(complete);
            }));

        editor.choose_import_folder(ImportPick::Destination);
        // Close and reopen Import Photos while the first dialog is still open.
        editor.file_ops.close_import_for_test();
        editor.request_import();
        assert!(editor.file_ops.import_open());

        // Complete the stale dialog.
        let complete = held.lock().unwrap().take().unwrap();
        complete(HostDialogResult::Picked(vec![PathBuf::from(
            "/tmp/stale-dest",
        )]));
        let ctx = editor.context.clone();
        editor.events(&ctx);

        // The new Import Photos dialog must not adopt the stale folder.
        assert_ne!(
            editor.file_ops.import_settings_mut().destination.as_deref(),
            Some(std::path::Path::new("/tmp/stale-dest"))
        );
    }

    #[test]
    fn watermark_image_ignores_stale_dialog_id_after_reopen() {
        let mut editor = test_editor();
        let ctx = editor.context.clone();
        type DialogComplete = Box<dyn FnOnce(HostDialogResult) + Send>;
        let held: Arc<Mutex<Vec<DialogComplete>>> = Arc::new(Mutex::new(Vec::new()));
        let slot = Arc::clone(&held);
        editor
            .core
            .set_dialog_runner(Arc::new(move |_request, _origin, complete| {
                slot.lock().unwrap().push(complete);
            }));

        // Open Watermark Editor #1 and launch picker A.
        editor.open_watermark_editor_for_test();
        editor.choose_watermark_image();
        // Close and reopen Watermark Editor #2, then launch picker B.
        editor.open_watermark_editor_for_test();
        editor.choose_watermark_image();

        let mut completions = held.lock().unwrap();
        assert_eq!(completions.len(), 2);
        let complete_b = completions.pop().unwrap();
        let complete_a = completions.pop().unwrap();
        drop(completions);

        // Stale picker A finishes first: must be ignored and must not clear B's slot.
        complete_a(HostDialogResult::Picked(vec![PathBuf::from(
            "/tmp/stale-watermark.png",
        )]));
        editor.events(&ctx);
        assert_eq!(editor.watermark_editor_source_for_test(), None);

        // Current picker B finishes next: must be applied.
        let current = PathBuf::from("/tmp/current-watermark.png");
        complete_b(HostDialogResult::Picked(vec![current.clone()]));
        editor.events(&ctx);
        assert_eq!(
            editor.watermark_editor_source_for_test(),
            Some(current.as_path())
        );
    }
}
