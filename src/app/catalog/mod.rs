use crate::app::Editor;
use crate::app::Module;
use crate::app::catalog::folder_locations::{FolderQuestion, folder_added, reopened};
use crate::app::catalog::types::ReadyCatalog;
use crate::app::shell::dialogs::{CatalogDialog, FolderAction};
use crate::app::shell::host::Wake;
use crate::app::ui::widgets::confirm_modal;
use crate::app::worker::Event;
use crate::catalog::{CatalogLocation, PhotoId};
use eframe::egui;
use std::path::PathBuf;

/// What waits for the next catalog: the place the session left the Library in, to go back
/// to once the session's catalog opens, and photo(s)/folder(s) from outside the Library,
/// to open once its catalog is ready. Each is used up by the catalog that
/// arrives as the rules below say, not by whoever comes next.
#[derive(Default)]
pub(in crate::app) struct Waiting {
    restore: Option<Restore>,
    pending: Option<Vec<PathBuf>>,
}

/// The launch place waiting for the session's catalog, and whether recovery
/// from an unclean exit should clear the Library's default initial selection.
pub(in crate::app) struct Restore {
    pub(in crate::app) place: crate::app::CatalogPlace,
    pub(in crate::app) clear_selection: bool,
}

/// What to do with the pending open once a catalog arrives.
#[derive(Debug, PartialEq)]
pub(in crate::app) enum NextPhoto {
    /// Nothing was waiting.
    Nothing,
    /// Single path already in the catalog: open it in Develop.
    Open(PhotoId),
    /// One or more paths to route now that the catalog is ready.
    OpenPaths(Vec<PathBuf>),
}

impl Waiting {
    /// Waiting to go back to `place` once the session's catalog opens.
    pub(in crate::app) fn restoring(place: crate::app::CatalogPlace) -> Self {
        Self {
            restore: Some(Restore {
                place,
                clear_selection: false,
            }),
            pending: None,
        }
    }
    /// Waiting to open the session's catalog in Library Grid with no photo
    /// selected after the previous launch did not exit cleanly.
    pub(in crate::app) fn restoring_after_crash(place: crate::app::CatalogPlace) -> Self {
        Self {
            restore: Some(Restore {
                place,
                clear_selection: true,
            }),
            pending: None,
        }
    }
    /// `path` opens once the catalog opening now is ready.
    #[cfg(test)]
    pub(in crate::app) fn open_once_ready(&mut self, path: PathBuf) {
        self.open_once_ready_paths(vec![path]);
    }
    /// `paths` open once the catalog opening now is ready.
    pub(in crate::app) fn open_once_ready_paths(&mut self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.pending = Some(paths);
        }
    }
    /// Whether a photo or path waits for its catalog.
    #[cfg(test)]
    pub(in crate::app) fn photo_waits(&self) -> bool {
        self.pending.is_some()
    }
    /// Whether the place to go back to still waits.
    #[cfg(test)]
    pub(in crate::app) fn restores(&self) -> bool {
        self.restore.is_some()
    }
    /// For a catalog that opened (not one read again keeping the open photo): the place
    /// to go back to, once.
    pub(in crate::app) fn take_restore(&mut self) -> Option<Restore> {
        self.restore.take()
    }
    /// For the catalog that arrived: what the waiting paths need, `listed`
    /// saying where the catalog already has a photo's file.
    pub(in crate::app) fn next_photo(
        &mut self,
        listed: impl Fn(&std::path::Path) -> Option<PhotoId>,
    ) -> NextPhoto {
        let Some(paths) = self.pending.take() else {
            return NextPhoto::Nothing;
        };
        if paths.len() == 1
            && let Some(id) = listed(&paths[0])
        {
            return NextPhoto::Open(id);
        }
        NextPhoto::OpenPaths(paths)
    }
    /// A catalog operation failed: what waited for it no longer does; the place to
    /// go back to still waits for the next catalog.
    pub(in crate::app) fn failed(&mut self) {
        self.pending = None;
    }
}

/// After a synchronization, the photo open in Develop and where its file was found moved,
/// if it was; the catalog read again keeps it open there.
pub(in crate::app) type Follow = (PhotoId, Option<PathBuf>);

/// Whether the catalog read again after a synchronization keeps the photo open: it is the
/// one `follow` names, the catalog is the `same` one, and it lists the photo `listed_at`
/// where its file was found (anywhere, when it was not found moved).
pub(in crate::app) fn keeps_open_photo(
    follow: Option<&Follow>,
    open: Option<PhotoId>,
    same: bool,
    listed_at: impl Fn(PhotoId) -> Option<PathBuf>,
) -> bool {
    let Some((id, path)) = follow else {
        return false;
    };
    open == Some(*id)
        && same
        && listed_at(*id).is_some_and(|at| path.as_ref().is_none_or(|path| &at == path))
}

impl Editor {
    /// The catalog RAWmakase keeps in its data folder, beside the session:
    /// the one a first launch opens, and the setup view and an empty Library
    /// offer.
    pub(in crate::app) fn default_catalog(&self) -> PathBuf {
        self.core
            .session
            .file()
            .and_then(std::path::Path::parent)
            .map_or_else(crate::environment::data_dir, std::path::Path::to_path_buf)
            .join("Photos.rawmakase")
    }
    /// Whether no work in progress stops a catalog change and the open edit
    /// is saved; it is saved only when nothing is in progress. While photos are
    /// imported none is possible, which this says.
    pub(in crate::app) fn ready_for_catalog(&mut self) -> bool {
        if self.core.activity.is_importing() {
            self.core
                .messages
                .warn("Wait for the import to finish, or stop it, first");
            return false;
        }
        !self.core.activity.is_busy() && self.flush()
    }
    /// Whether no work in progress stops leaving the open photo and its edit is
    /// queued for background saving; an import doesn't stop it.
    fn ready_to_leave_photo(&mut self) -> bool {
        !self.core.activity.is_busy() && self.flush_for_navigation()
    }
    pub(in crate::app) fn load_catalog(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.open_catalog_file(path, false, ctx);
    }
    /// Opens the default catalog, making it first if there is none yet, so
    /// photos can be added without choosing where a catalog goes.
    pub(in crate::app) fn open_default_catalog(&mut self, ctx: &egui::Context) {
        self.open_catalog_file(self.default_catalog(), true, ctx);
    }
    /// Imports Lightroom catalog `source`, or one the user picks, into a new
    /// catalog beside the default one without asking where, and opens it.
    pub(in crate::app) fn import_lightroom_here(
        &mut self,
        source: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        if !self.ready_for_catalog() || !self.core.activity.begin_dialog() {
            return;
        }
        match source {
            Some(source) => self.run_import_lightroom_here(source, ctx),
            None => {
                self.request_file_dialog(
                    crate::app::shell::host::HostRequest::PickFile {
                        title: None,
                        directory: None,
                        filters: vec![crate::app::shell::host::FileFilter::new(
                            "Lightroom catalog",
                            &["lrcat"],
                        )],
                        multiple: false,
                    },
                    crate::app::shell::dialogs::DialogPurpose::CatalogImportLightroomHere,
                );
            }
        }
    }
    pub(in crate::app) fn run_import_lightroom_here(
        &mut self,
        source: PathBuf,
        _ctx: &egui::Context,
    ) {
        let place = self.default_catalog();
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let result = (|| -> anyhow::Result<CatalogLocation> {
                    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
                    // A name not taken yet: "Catalog", "Catalog 2"…
                    let destination = (1..)
                        .map(|n| match n {
                            1 => place.with_file_name(format!("{stem}.rawmakase")),
                            n => place.with_file_name(format!("{stem} {n}.rawmakase")),
                        })
                        .find(|p| !p.exists())
                        .expect("a free name");
                    let _ = tx.send(Event::CatalogWorking(format!(
                        "Importing {}…",
                        source.file_name().unwrap_or_default().to_string_lossy()
                    )));
                    wake();
                    Ok(CatalogLocation::File(
                        crate::catalog::lightroom::import_lightroom(
                            crate::catalog_environment::catalogs(),
                            &source,
                            &destination,
                        )?,
                    ))
                })();
                let event = match result {
                    Ok(location) => {
                        imported(reopened(&location, true, Default::default(), tx, &wake))
                    }
                    Err(e) => Event::CatalogReady(Err(format!("{e:#}"))),
                };
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }
    fn open_catalog_file(&mut self, path: PathBuf, create: bool, _ctx: &egui::Context) {
        if !self.ready_for_catalog() {
            return;
        }
        if !self.core.activity.begin_dialog() {
            return;
        }
        self.core.messages.note("Opening catalog…");
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let result = (|| -> anyhow::Result<_> {
                    if create && !path.exists() {
                        crate::catalog_environment::catalogs()
                            .create(&path)?
                            .add_default_smart_collections()?;
                    }
                    open_for_user(
                        &CatalogLocation::File(path),
                        &mut upgrade_progress(tx, &wake),
                    )
                })()
                .map(|opened| Box::new(ReadyCatalog::new(opened)))
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(Event::CatalogReady(result));
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }
    pub(in crate::app) fn begin_catalog_dialog(&mut self, kind: &CatalogDialog) -> bool {
        let relinking = matches!(
            kind,
            CatalogDialog::Folder(FolderAction::RelinkRoot(_) | FolderAction::RelinkFolder(..))
        );
        let ready = if relinking {
            if self.core.activity.is_importing() {
                self.core
                    .messages
                    .warn("Wait for the import to finish, or stop it, first");
                false
            } else {
                !self.core.activity.is_busy() && self.flush_open_only()
            }
        } else {
            self.ready_for_catalog()
        };
        if !ready {
            return false;
        }
        match kind {
            CatalogDialog::Folder(_) => self.core.activity.begin_folder_change(),
            _ => self.core.activity.begin_dialog(),
        }
    }
    pub(in crate::app) fn catalog_dialog(&mut self, kind: CatalogDialog, _ctx: &egui::Context) {
        if !self.begin_catalog_dialog(&kind) {
            return;
        }
        use crate::app::shell::dialogs::{DialogPurpose, catalog_filter};
        use crate::app::shell::host::{FileFilter, HostRequest};
        match kind {
            CatalogDialog::Create => {
                self.request_file_dialog(
                    HostRequest::SaveFile {
                        title: None,
                        directory: None,
                        file_name: Some("Photos.rawmakase".into()),
                        filters: vec![catalog_filter()],
                    },
                    DialogPurpose::CatalogCreate,
                );
            }
            CatalogDialog::Open => {
                self.request_file_dialog(
                    HostRequest::PickFile {
                        title: None,
                        directory: None,
                        filters: vec![catalog_filter()],
                        multiple: false,
                    },
                    DialogPurpose::CatalogOpen,
                );
            }
            CatalogDialog::ImportLightroom => {
                self.request_file_dialog(
                    HostRequest::PickFile {
                        title: None,
                        directory: None,
                        filters: vec![FileFilter::new("Lightroom catalog", &["lrcat"])],
                        multiple: false,
                    },
                    DialogPurpose::CatalogImportLightroomSource,
                );
            }
            CatalogDialog::ImportCatalog => {
                if self.core.library.is_none() {
                    self.core.activity.finish_dialog();
                    self.core.messages.fail("Open a catalog first");
                    return;
                }
                self.request_file_dialog(
                    HostRequest::PickFile {
                        title: Some("Import from Another Catalog".into()),
                        directory: None,
                        filters: vec![catalog_filter()],
                        multiple: false,
                    },
                    DialogPurpose::CatalogImportCatalog,
                );
            }
            CatalogDialog::Folder(action) => {
                let Some(library) = &self.core.library else {
                    self.core.activity.finish_dialog();
                    self.core.messages.fail("Open a catalog first");
                    return;
                };
                let current = library.session.catalog().location().clone();
                if matches!(action, FolderAction::Add) {
                    self.request_file_dialog(
                        HostRequest::PickFolder {
                            title: Some("Add photo folder".into()),
                            directory: None,
                        },
                        DialogPurpose::CatalogFolder { action, current },
                    );
                } else {
                    // Find Missing Folder resolves its starting directory off the UI
                    // thread so `prepare_filesystem_bridge` and `is_dir` on network
                    // mounts never block the window.
                    let action_ok = action.clone();
                    let current_ok = current.clone();
                    crate::app::task::spawn(
                        self.core.tx.clone(),
                        self.core.wake.clone(),
                        move |tx| {
                            crate::platform::network::prepare_filesystem_bridge();
                            let directory = crate::catalog_environment::catalogs()
                                .open(&current_ok)
                                .ok()
                                .and_then(|cat| suggestion(&cat, &action_ok));
                            let _ = tx.send(Event::CatalogFolderDirectory {
                                action: action_ok,
                                current: current_ok,
                                directory,
                            });
                        },
                        move |tx, _| {
                            let _ = tx.send(Event::CatalogFolderDirectory {
                                action,
                                current,
                                directory: None,
                            });
                        },
                    );
                }
            }
        }
    }

    pub(in crate::app) fn run_catalog_create(&mut self, path: PathBuf, _ctx: &egui::Context) {
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let result = (|| -> anyhow::Result<CatalogLocation> {
                    crate::catalog_environment::catalogs()
                        .create(&path)?
                        .add_default_smart_collections()?;
                    Ok(CatalogLocation::File(path))
                })();
                let event = match result {
                    Ok(location) => {
                        let _ = tx.send(Event::CatalogWorking(format!(
                            "Opening {}…",
                            location.name()
                        )));
                        wake();
                        reopened(&location, true, Default::default(), tx, &wake)
                    }
                    Err(e) => Event::CatalogReady(Err(format!("{e:#}"))),
                };
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }

    pub(in crate::app) fn run_catalog_open(&mut self, path: PathBuf, _ctx: &egui::Context) {
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let location = CatalogLocation::File(path);
                let _ = tx.send(Event::CatalogWorking(format!(
                    "Opening {}…",
                    location.name()
                )));
                wake();
                let event = reopened(&location, true, Default::default(), tx, &wake);
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }

    pub(in crate::app) fn run_catalog_import_lightroom(
        &mut self,
        source: PathBuf,
        destination: PathBuf,
        _ctx: &egui::Context,
    ) {
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let _ = tx.send(Event::CatalogWorking(format!(
                    "Importing {}…",
                    source.file_name().unwrap_or_default().to_string_lossy()
                )));
                wake();
                let result = crate::catalog::lightroom::import_lightroom(
                    crate::catalog_environment::catalogs(),
                    &source,
                    &destination,
                )
                .map(CatalogLocation::File);
                let event = match result {
                    Ok(location) => {
                        let _ = tx.send(Event::CatalogWorking(format!(
                            "Opening {}…",
                            location.name()
                        )));
                        wake();
                        imported(reopened(&location, true, Default::default(), tx, &wake))
                    }
                    Err(e) => Event::CatalogReady(Err(format!("{e:#}"))),
                };
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }

    pub(in crate::app) fn run_catalog_folder_action(
        &mut self,
        action: FolderAction,
        current: CatalogLocation,
        path: PathBuf,
        _ctx: &egui::Context,
    ) {
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        let relinks = matches!(
            action,
            FolderAction::RelinkRoot(_) | FolderAction::RelinkFolder(..)
        );
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let mut report = crate::catalog::SidecarReport::default();
                let mut conflicts = Vec::new();
                let result = (|| -> anyhow::Result<Option<CatalogLocation>> {
                    let mut cat = crate::catalog_environment::catalogs().open(&current)?;
                    let ask = |question| {
                        let _ = tx.send(Event::FolderQuestion(Box::new(question)));
                    };
                    match action {
                        FolderAction::Add => {
                            let added = cat.import_folder(
                                &path,
                                &crate::catalog_session::new_photo_defaults(),
                                &[],
                            )?;
                            if !added.ambiguous.is_empty() {
                                ask(FolderQuestion::Ambiguous {
                                    catalog: current,
                                    folder: path,
                                    open: added.ambiguous,
                                    chosen: Vec::new(),
                                });
                                return Ok(None);
                            }
                            report = added.report;
                            conflicts = added.conflicts;
                        }
                        FolderAction::RelinkRoot(root) => {
                            let overrides = cat.root_overrides(root)?;
                            if !overrides.is_empty() {
                                ask(FolderQuestion::Overrides {
                                    catalog: current,
                                    root,
                                    relative: String::new(),
                                    path,
                                    overrides,
                                });
                                return Ok(None);
                            }
                            cat.relink_root(root, &path)?
                        }
                        FolderAction::RelinkFolder(root, relative) => {
                            let overrides = cat.folder_overrides(root, &relative)?;
                            if !overrides.is_empty() {
                                ask(FolderQuestion::Overrides {
                                    catalog: current,
                                    root,
                                    relative,
                                    path,
                                    overrides,
                                });
                                return Ok(None);
                            }
                            cat.relink_folder_at(
                                root,
                                &relative,
                                &path,
                                crate::catalog::Overrides::Keep,
                            )?
                        }
                    }
                    Ok(Some(current))
                })();
                if let Ok(Some(location)) = &result {
                    let _ = tx.send(Event::CatalogWorking(format!(
                        "Opening {}…",
                        location.name()
                    )));
                    wake();
                }
                let event = match result {
                    Ok(Some(location)) => {
                        let change = folder_locations::FolderChange {
                            relinked: relinks,
                            report,
                            conflicts,
                        };
                        reopened(&location, false, change, tx, &wake)
                    }
                    Ok(None) => Event::DialogClosed,
                    Err(e) => Event::CatalogReady(Err(format!("{e:#}"))),
                };
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }
    /// Imports another RAWmakase catalog into the open one under the
    /// folder-change activity, so closing waits for it to finish.
    pub(in crate::app) fn start_catalog_import(&mut self, source: PathBuf, _ctx: &egui::Context) {
        let Some(current) = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            self.core.messages.warn("Open a catalog first");
            return;
        };
        if !self.ready_for_catalog() || !self.core.activity.begin_folder_change() {
            return;
        }
        let name = source
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.core
            .set_catalog_work(Some(format!("Importing {name}…")));
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let result = (|| -> anyhow::Result<_> {
                    crate::platform::network::prepare_filesystem_bridge();
                    crate::catalog_environment::catalogs()
                        .open(&current)?
                        .import_catalog(&source, || true)
                })();
                let event = match result {
                    Ok(Some(added)) => {
                        let _ = tx.send(Event::CatalogWorking(format!(
                            "Opening {}…",
                            current.name()
                        )));
                        wake();
                        let event = reopened(&current, false, Default::default(), tx, &wake);
                        catalog_imported(event, &name, &added)
                    }
                    Ok(None) => Event::DialogClosed,
                    Err(e) => Event::CatalogReady(Err(format!("{e:#}"))),
                };
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }
    /// What was dropped onto the window or passed on the command line:
    /// - a catalog file opens that catalog;
    /// - one or more folders add those folders to the Library (preserving
    ///   RAWmakase's folder-drop workflow);
    /// - a single photo already in the open catalog opens directly in Develop;
    /// - uncataloged photo file(s) open Import Photos in in-place `Add` mode
    ///   with `Include Subfolders` unchecked and only the selected file(s)
    ///   checked, never recursively scanning parent folders or subfolders.
    pub(in crate::app) fn dropped(&mut self, paths: Vec<PathBuf>) {
        self.open_paths(paths);
    }

    /// Routes external paths (CLI launch, file manager open, or drag-and-drop).
    pub(in crate::app) fn open_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if let Some(idx) = paths.iter().position(|p| {
            p.extension()
                .is_some_and(|e| e == "rawmakase" || e == "lrcat")
        }) {
            let mut rest = paths;
            let catalog = rest.remove(idx);
            let is_rawmakase = catalog.extension().is_some_and(|e| e == "rawmakase");
            let was_busy = self.core.activity.is_busy();
            self.open(catalog);
            if is_rawmakase && !rest.is_empty() {
                if was_busy {
                    self.core
                        .messages
                        .warn("Finish the current operation before opening another catalog");
                } else if self.core.activity.is_dialog() {
                    self.waiting.open_once_ready_paths(rest);
                }
            }
            return;
        }
        if self.core.library.is_none() {
            if self.core.activity.is_dialog() {
                self.waiting.open_once_ready_paths(paths);
            } else {
                let message = if paths.len() == 1 {
                    let name = paths[0].file_name().unwrap_or_default().to_string_lossy();
                    format!("Open or create a catalog to edit {name}")
                } else {
                    "Open or create a catalog to add photos".into()
                };
                self.core.messages.warn(message);
            }
            return;
        }
        // Normalize relative paths against the process working directory
        // (in-process, no network I/O) and drop redundant `.` segments so
        // `rawmakase a.ARW ./b.ARW` share one parent directory without calling
        // `canonicalize` on the UI thread.
        let cwd = std::env::current_dir().ok();
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .map(|p| {
                let joined = if p.is_relative()
                    && let Some(dir) = &cwd
                {
                    dir.join(p)
                } else {
                    p
                };
                joined
                    .components()
                    .filter(|c| !matches!(c, std::path::Component::CurDir))
                    .collect()
            })
            .collect();
        // Pure string check across the entire slice first: never call `is_dir`
        // on the UI thread if any photo file is present (avoids stalling on
        // slow SMB/GVfs mounts when a sidecar precedes a RAW file).
        let any_photo = paths.iter().any(|p| crate::storage::is_photo(p));
        if !any_photo {
            if paths.iter().all(|p| p.is_dir()) {
                if paths.len() == 1 {
                    self.add_folder_to_library(paths.into_iter().next().unwrap());
                } else {
                    self.add_folders_to_library(paths);
                }
            } else {
                self.core.messages.warn("No supported photo files to open");
            }
            return;
        }
        // Fast zero-I/O check: a single photo already at its exact path in the
        // open catalog opens straight into Develop.
        if paths.len() == 1
            && let Some(id) = self.exact_catalog_photo_at(&paths[0])
        {
            self.core.module = Module::Library;
            self.develop_catalog_photo(id);
            return;
        }
        let total = paths.len();
        let photo_files: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| crate::storage::is_photo(p))
            .collect();
        if self.core.activity.is_importing() && !self.ready_for_catalog() {
            return;
        }
        let skipped = total - photo_files.len();
        if skipped > 0 {
            self.core.messages.warn(
                "Only the dropped photo files were opened; drop folders separately to add whole folders",
            );
        }
        let open_single = (total == 1 && photo_files.len() == 1).then(|| photo_files[0].clone());
        self.request_import_for_files(photo_files, open_single);
    }

    /// Adds multiple dropped folders recursively and selects their combined
    /// scope in the Library.
    pub(in crate::app) fn add_folders_to_library(&mut self, paths: Vec<PathBuf>) {
        let mut folders: Vec<PathBuf> = Vec::new();
        for path in paths {
            let folder = path.canonicalize().unwrap_or(path);
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        if self.core.activity.is_importing() && !self.ready_for_catalog() {
            return;
        }
        self.core.module = Module::Library;
        let Some(current) = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            self.core
                .messages
                .warn("Open or create a catalog to add photos");
            return;
        };
        // A folder change: closing the window waits for it.
        if folders.is_empty()
            || !self.ready_for_catalog()
            || !self.core.activity.begin_folder_change()
        {
            return;
        }
        self.core
            .messages
            .note(format!("Adding {} folders to the Library…", folders.len()));
        let tx = self.core.tx.clone();
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let mut imported = Vec::new();
                let result = (|| -> anyhow::Result<_> {
                    let mut catalog = crate::catalog_environment::catalogs().open(&current)?;
                    let defaults = crate::catalog_session::new_photo_defaults();
                    let mut report = crate::catalog::SidecarReport::default();
                    let mut conflicts = Vec::new();
                    // Folders the catalog has twice over (Add Folder… asks
                    // which), and ones that failed: each folder is added on
                    // its own, so the others still are.
                    let mut skipped = Vec::new();
                    let mut failed = Vec::new();
                    for folder in &folders {
                        let name = folder
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        match catalog.import_folder(folder, &defaults, &[]) {
                            Ok(added) if !added.ambiguous.is_empty() => skipped.push(name),
                            Ok(added) => {
                                imported.push(folder.clone());
                                report.unreadable.extend(added.report.unreadable);
                                report.ignored.extend(added.report.ignored);
                                conflicts.extend(added.conflicts);
                            }
                            Err(e) => failed.push(format!("{name} ({e:#})")),
                        }
                    }
                    drop(catalog);
                    let mut ready =
                        ReadyCatalog::new(crate::catalog_session::CatalogSession::open(&current)?);
                    folder_added(&mut ready.messages, &report, &conflicts);
                    let mut not_added = Vec::new();
                    if !failed.is_empty() {
                        not_added.push(format!("Not added: {}", failed.join(", ")));
                    }
                    if !skipped.is_empty() {
                        not_added.push(format!(
                            "Not added, as they match more than one folder of the catalog \
                             (add each with Add Folder…): {}",
                            skipped.join(", ")
                        ));
                    }
                    if !not_added.is_empty() {
                        ready.messages.warn(not_added.join(". "));
                    }
                    Ok(ready)
                })()
                .map(Box::new)
                .map_err(|e| format!("{e:#}"));
                let source = result
                    .as_ref()
                    .map(|ready| {
                        crate::app::library::sidebar::added_folder_keys_of(
                            &ready.opened.session,
                            &imported,
                        )
                    })
                    .unwrap_or_default();
                let _ = tx.send(Event::FoldersAdded { result, source });
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }
    /// Opens a single external path (photo or folder).
    pub(in crate::app) fn add_to_library(&mut self, path: PathBuf) {
        self.open_paths(vec![path]);
    }
    /// Adds a single dropped folder to the catalog and selects it in the Library.
    pub(in crate::app) fn add_folder_to_library(&mut self, path: PathBuf) {
        let folder = path.canonicalize().unwrap_or(path);
        let name = folder
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if self.core.activity.is_importing() && !self.ready_for_catalog() {
            return;
        }
        self.core.module = Module::Library;
        let Some(current) = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            return;
        };
        if !self.ready_for_catalog() || !self.core.activity.begin_folder_change() {
            return;
        }
        self.core
            .messages
            .note(format!("Adding {name} to the Library…"));
        let tx = self.core.tx.clone();
        crate::app::task::spawn(
            tx,
            self.core.wake.clone(),
            move |tx| {
                let result = (|| -> anyhow::Result<_> {
                    let added = crate::catalog_environment::catalogs()
                        .open(&current)?
                        .import_folder(
                            &folder,
                            &crate::catalog_session::new_photo_defaults(),
                            &[],
                        )?;
                    anyhow::ensure!(
                        added.ambiguous.is_empty(),
                        "{} matches more than one folder of the catalog; add it with Add Folder…",
                        folder.display()
                    );
                    let mut ready =
                        ReadyCatalog::new(crate::catalog_session::CatalogSession::open(&current)?);
                    folder_added(&mut ready.messages, &added.report, &added.conflicts);
                    Ok(ready)
                })()
                .map(Box::new)
                .map_err(|e| format!("{e:#}"));
                let source = result
                    .as_ref()
                    .map(|ready| {
                        crate::app::library::sidebar::added_folder_keys_of(
                            &ready.opened.session,
                            &[folder],
                        )
                    })
                    .unwrap_or_default();
                let _ = tx.send(Event::FoldersAdded { result, source });
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }
    /// In-memory exact-path lookup with zero network I/O (prefers master over
    /// virtual copy). Normalizes Windows `\\?\` prefixes, separators, case,
    /// and macOS `/private/{var,tmp,etc}` lexically; on Windows, resolves a
    /// local 8.3 short path (`~` component, such as `RUNNER~1` in `%TEMP%`)
    /// only when the drive is local (`GetDriveTypeW`) and its filename already
    /// exists in the catalog.
    fn exact_catalog_photo_at(&self, path: &std::path::Path) -> Option<PhotoId> {
        let photos = self.core.library.as_ref()?.session.photos();
        let lookup = |candidate: &std::path::Path| {
            let target = lexical_path_key(candidate);
            if target.is_empty() {
                return None;
            }
            photos
                .iter()
                .filter(|p| {
                    !p.path.as_os_str().is_empty()
                        && (p.path == candidate || lexical_path_key(&p.path) == target)
                })
                .min_by_key(|p| p.master.is_some())
                .map(|p| p.id)
        };
        if let Some(id) = lookup(path) {
            return Some(id);
        }
        #[cfg(windows)]
        {
            let drive_letter = match path.components().next() {
                Some(std::path::Component::Prefix(p)) => match p.kind() {
                    std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) => {
                        Some(letter)
                    }
                    _ => None,
                },
                _ => None,
            };
            let has_short_component = path.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::Normal(s) if s.to_string_lossy().contains('~')
                )
            });
            if let Some(letter) = drive_letter
                && has_short_component
                && windows_drive_is_local(letter)
            {
                let same_name = path.file_name().is_some_and(|name| {
                    let want = name.to_string_lossy().to_lowercase();
                    photos.iter().any(|p| p.filename.to_lowercase() == want)
                });
                if same_name && let Ok(canon) = path.canonicalize() {
                    return lookup(&canon);
                }
            }
        }
        None
    }
    /// The catalog photo stored at `path`, if any: its master rather than
    /// a virtual copy.
    pub(in crate::app) fn catalog_photo_at(&self, path: &std::path::Path) -> Option<PhotoId> {
        self.core
            .library
            .as_ref()?
            .session
            .photos()
            .iter()
            // A location stored through a symlink spells the path differently;
            // only photos of the same name are looked up on disk.
            .filter(|p| {
                p.path == path
                    || (path.file_name() == Some(std::ffi::OsStr::new(&p.filename))
                        && p.path.canonicalize().is_ok_and(|real| real == path))
            })
            .min_by_key(|p| p.master.is_some())
            .map(|p| p.id)
    }
    /// Opens the pending paths waiting for the catalog once it is ready.
    pub(in crate::app) fn open_pending_photo(&mut self) {
        // Looked up against the catalog while `waiting` is out, and back before acting.
        let mut waiting = std::mem::take(&mut self.waiting);
        let next = waiting.next_photo(|path| self.exact_catalog_photo_at(path));
        self.waiting = waiting;
        match next {
            NextPhoto::Nothing => {}
            NextPhoto::Open(id) => self.develop_catalog_photo(id),
            NextPhoto::OpenPaths(paths) => self.open_paths(paths),
        }
    }
    pub(in crate::app) fn develop_catalog_photo(&mut self, id: PhotoId) {
        let Some(p) = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.photo(id))
            .cloned()
        else {
            return;
        };
        // Already open, e.g. in the Loupe: Develop shows it as it is.
        if self.core.document.catalog_photo == Some(id)
            && (self.core.document.full().is_some() || self.core.document.loading())
        {
            if let Some(l) = &mut self.core.library {
                l.make_active(id)
            }
            // Zoomed in past Fit meanwhile (the zoom is shared): Crop cannot stay open.
            let zoomed_out = self
                .fit_level()
                .or(self.view.last_fit)
                .is_some_and(|fit| self.view.zoom.level <= fit * (1. + 1e-3));
            if self.view.zoom.on
                && !zoomed_out
                && self.view.is(crate::app::develop::state::Tool::Crop)
            {
                self.view.set_tool(crate::app::develop::state::Tool::None);
            }
            if self.core.module == Module::Library
                && self.core.document.loading()
                && self.core.document.full().is_none()
            {
                self.pending_step = None;
                self.open_rollback = Some(crate::app::OpenRollback {
                    load_id: self.core.document.load_id(),
                    target: crate::app::RollbackTarget::Library,
                });
            }
            self.core.module = Module::Develop;
            return;
        }
        if !self.ready_to_leave_photo() {
            return;
        }
        let rollback_target = if self.core.module == Module::Library {
            Some(crate::app::RollbackTarget::Library)
        } else if let Some(rb) = self.open_rollback.as_ref()
            && rb.load_id == self.core.document.load_id()
            && self.core.document.loading()
        {
            Some(rb.target)
        } else if let Some(step) = self.pending_step.as_ref()
            && step.load_id == self.core.document.load_id()
            && self.core.document.loading()
        {
            Some(step.origin)
        } else if let Some(prev) = self.core.document.catalog_photo
            && prev != id
            && self.core.document.failed.is_none()
        {
            Some(crate::app::RollbackTarget::DevelopPhoto(prev))
        } else {
            None
        };
        if let Some(l) = &mut self.core.library {
            l.make_active(id)
        }
        let before_load = self.core.document.load_id();
        self.open_raw_prepared(p.path, Some(id));
        if self.core.document.load_id() != before_load
            && self.core.document.catalog_photo == Some(id)
            && self.core.document.loading()
            && let Some(target) = rollback_target
        {
            self.open_rollback = Some(crate::app::OpenRollback {
                load_id: self.core.document.load_id(),
                target,
            });
        }
    }
    /// Starts the open photo from its Lightroom settings `text`, converted as every
    /// photo's Lightroom edit is (`crate::edits`): the starting point, not an
    /// unsaved change.
    pub(in crate::app) fn apply_lightroom_edits(&mut self, text: &str) {
        let Some(m) = &self.core.document.metadata else {
            return;
        };
        let result = crate::edits::Start::Lightroom(
            text.to_owned(),
            self.core.document.lightroom_orientation,
        )
        .resolve(m, &self.core.document.profiles);
        match result {
            Ok(crate::edits::Resolved {
                recipe: r,
                warnings,
                ..
            }) => {
                self.core.document.edit.settle_start(r);
                // Short for the status bar; the full list shows on hover.
                self.core.document.lightroom_notice = if warnings.is_empty() {
                    "Lightroom edit applied".into()
                } else {
                    format!(
                        "Lightroom edit applied · {} settings not rendered yet\n\n{}",
                        warnings.len(),
                        warnings.join("\n")
                    )
                };
            }
            Err(e) => {
                // Lightroom's edit starts from Adobe Default, not the raw defaults.
                let mut recipe =
                    crate::model::recipe::Recipe::with_profiles(m, &self.core.document.profiles);
                crate::edits::orient(&mut recipe, m, self.core.document.lightroom_orientation);
                self.core.document.edit.settle_start(recipe);
                self.core.document.lightroom_notice =
                    format!("Lightroom settings not applied: {e:#}")
            }
        }
    }
}
impl Editor {
    /// Carries out a virtual copy command after saving the open edit, so a
    /// new copy starts from what is on screen. In Develop a new copy opens.
    pub(in crate::app) fn virtual_copy(&mut self, action: crate::app::library::CopyAction) {
        use crate::app::library::CopyAction;
        let result = match action {
            CopyAction::Remove(id) => {
                self.modal = Some(crate::app::Modal::RemoveCopy(id));
                return;
            }
            _ if self.core.activity.is_busy() => {
                self.core
                    .messages
                    .warn("Virtual copy not made: wait for the work in progress to finish.");
                return;
            }
            // Flushing says why the edit was not saved.
            _ if !self.flush() => {
                self.core
                    .messages
                    .fail("Virtual copy not made: unsaved changes could not be saved first.");
                return;
            }
            CopyAction::Create(id) => self.core.library.as_mut().map(|l| {
                l.create_virtual_copy(id)
                    .map(|made| made.listed.is_ok().then_some(made.value))
            }),
            CopyAction::SetMaster(id) => self
                .core
                .library
                .as_mut()
                .map(|l| l.set_copy_as_master(id).map(|_| None)),
        };
        let (Some(result), Some(library)) = (result, &mut self.core.library) else {
            return;
        };
        match result {
            Ok(open) => {
                self.core.messages.absorb(&mut library.messages);
                // A copy the Library could not list yet is not opened.
                if let Some(id) = open
                    && self.core.module == Module::Develop
                {
                    self.develop_catalog_photo(id);
                }
            }
            Err(e) => self
                .core
                .messages
                .fail(format!("Virtual copy failed: {e:#}")),
        }
    }
    /// Create Collection with Make new virtual copies: the open edit is
    /// saved first, as for Create Virtual Copy, so each copy starts from what
    /// is on screen; nothing is made when that save fails.
    pub(in crate::app) fn create_collection_of_copies(
        &mut self,
        asked: crate::app::library::NewCollection,
    ) {
        if self.core.activity.is_busy() {
            self.core
                .messages
                .warn("Collection not made: wait for the work in progress to finish.");
            return;
        }
        // Flushing says why the edit was not saved.
        if !self.flush() {
            self.core
                .messages
                .fail("Collection not made: unsaved changes could not be saved first.");
            return;
        }
        let Some(library) = &mut self.core.library else {
            return;
        };
        match library.create_collection(false, &asked.name, asked.parent, &asked.photos, true) {
            Ok(id) => {
                if asked.target {
                    library.set_target(Some(id));
                }
                library.select_collection(id);
            }
            Err(e) => library
                .messages
                .fail(format!("Collections not changed: {e:#}")),
        }
        self.core.messages.absorb(&mut library.messages);
    }
    /// Asks before removing a virtual copy, as Lightroom does; a copy shown
    /// in Develop gives way to its master.
    pub(in crate::app) fn remove_copy_window(&mut self, ctx: &egui::Context) {
        let Some(crate::app::Modal::RemoveCopy(id)) = self.modal else {
            return;
        };
        let Some(photo) = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.photo(id))
            .cloned()
        else {
            self.modal = None;
            return;
        };
        // Only a click or the focused button confirms: a stray Return must
        // never remove a copy.
        let Some(remove) = confirm_modal(
            ctx,
            "remove-virtual-copy",
            &format!("Remove “{}” of {}?", photo.copy_name, photo.filename),
            "Its edit, rating and keywords are removed from the catalog. \
             The photo file and its other copies are not affected.",
            false,
            &[("Cancel", false), ("Remove", true)],
            false,
        ) else {
            return;
        };
        self.modal = None;
        if remove {
            self.remove_virtual_copy(id);
        }
    }
    /// Asks before removing a folder from the catalog, as Lightroom does.
    pub(in crate::app) fn remove_folder_window(&mut self, ctx: &egui::Context) {
        let Some(crate::app::Modal::RemoveFolder(removal)) = &self.modal else {
            return;
        };
        let removal = removal.clone();
        let photos = match removal.photos {
            1 => "its photo".to_string(),
            n => format!("its {n} photos"),
        };
        let body = match removal.empty_root {
            None if removal.exported.is_some() => format!(
                "The folder, its subfolders and {photos} leave this catalog. The \
                 exported catalog keeps them with their edits, ratings, keywords \
                 and places in collections. The files stay on disk."
            ),
            Some(_) => "The root folder has nothing left in the catalog. Its folder stays on disk; add it again to bring it back.".to_string(),
            None => format!(
                "The folder, its subfolders and {photos} leave the catalog, with \
                 their edits, ratings, keywords and places in collections. The \
                 files stay on disk; add the folder again to bring them back \
                 without those."
            ),
        };
        // Only a click or the focused button confirms: a stray Return must
        // never remove a folder.
        let Some(remove) = confirm_modal(
            ctx,
            "remove-folder",
            &format!("Remove “{}” from the catalog?", removal.name),
            &body,
            false,
            &[("Cancel", false), ("Remove", true)],
            false,
        ) else {
            return;
        };
        self.modal = None;
        if remove {
            self.remove_folders(&removal);
        }
    }
    /// Removes a folder of the Folders panel from the catalog once confirmed;
    /// its files stay on disk.
    pub(in crate::app) fn remove_folders(&mut self, removal: &crate::app::library::FolderRemoval) {
        if !self.ready_for_catalog() {
            return;
        }
        let Some(library) = &mut self.core.library else {
            return;
        };
        // Confirmed after another catalog opened: its ids are not these.
        if library.session.catalog().location() != &removal.catalog {
            self.core.messages.warn(format!(
                "{} was not removed: another catalog is open now",
                removal.name
            ));
            return;
        }
        if let Some(root) = removal.empty_root {
            match library.remove_empty_root(root, &removal.name) {
                Ok(()) => self.core.messages.absorb(&mut library.messages),
                Err(e) => self.core.messages.fail(format!("Root not removed: {e:#}")),
            }
            return;
        }
        match library.remove_folders(&removal.folders, &removal.name, removal.exported.as_ref()) {
            // Removed, even if the catalog could not be read again: their ids
            // may be given to new photos, so nothing may keep them.
            Ok(removed) => {
                self.core.messages.absorb(&mut library.messages);
                for &id in &removed.value {
                    self.forget_preview_intent(id);
                    self.core.undo_log.forget_photo(id);
                }
                // The reference goes with them, even open as the document
                // too, where reloading it would keep it.
                self.forget_reference_photos(&removed.value);
                if self
                    .core
                    .document
                    .catalog_photo
                    .is_some_and(|id| removed.value.contains(&id))
                {
                    self.close_removed_document();
                }
            }
            Err(e) => self
                .core
                .messages
                .fail(format!("Folder not removed: {e:#}")),
        }
    }
    /// Closes the open photo, removed from the catalog or its unsaved change
    /// discarded, and shows the Library.
    pub(in crate::app) fn close_removed_document(&mut self) {
        self.close_document();
        self.core.module = Module::Library;
    }
    /// Closes the open photo, leaving no photo open: nothing may save into it, nor
    /// a load still under way bring it back, and its picture, preset previews,
    /// tools and selection go with it. Opening another photo instead goes through
    /// `load_raw`, whose new load supersedes this one's.
    pub(in crate::app) fn close_document(&mut self) {
        self.open_rollback = None;
        self.pending_step = None;
        self.selection.clear_document();
        self.ai_remove.clear_document();
        self.core.close_document_core();
        self.preview.clear_document();
        self.core
            .renderer
            .clear_pane(crate::app::worker::Pane::Magnifier);
        self.core
            .renderer
            .clear_pane(crate::app::worker::Pane::BeforeMagnifier);
        self.view.clear_document();
    }
    /// The photos the last Read Metadata from Files left as they were, and
    /// those it read in part, with why, until the user closes the list.
    pub(in crate::app) fn read_metadata_left_out_window(&mut self, ctx: &egui::Context) {
        let Some(crate::app::Modal::ReadMetadataLeftOut(left, partial)) = &self.modal else {
            return;
        };
        let photos = |n: usize| {
            if n == 1 {
                "1 photo".to_string()
            } else {
                format!("{n} photos")
            }
        };
        let title = if left.is_empty() {
            format!("{} read in part", photos(partial.len()))
        } else {
            let were = if left.len() == 1 { "wasn't" } else { "weren't" };
            format!("{} {were} read", photos(left.len()))
        };
        let mut detail = String::new();
        if !left.is_empty() {
            detail.push_str("Left as they were, with their edits and History:\n");
            detail.push_str(&left.join("\n"));
        }
        if !partial.is_empty() {
            if !detail.is_empty() {
                detail.push_str("\n\n");
            }
            detail.push_str("Read in part; what couldn't be read was left as it was:\n");
            detail.push_str(&partial.join("\n"));
        }
        if confirm_modal(
            ctx,
            "read-metadata-left-out",
            &title,
            &detail,
            false,
            &[("OK", ())],
            (),
        )
        .is_some()
        {
            self.modal = None;
        }
    }
    /// Asks before Read Metadata from Files, as Lightroom does: it replaces
    /// the catalog's values, edits included, and a photo's Develop edit where
    /// its file has develop settings.
    pub(in crate::app) fn read_metadata_window(&mut self, ctx: &egui::Context) {
        let Some(crate::app::Modal::ReadMetadata(ids)) = &self.modal else {
            return;
        };
        let ids = ids.clone();
        let n = ids.len();
        let title = if n == 1 {
            "Read metadata from the file?".to_string()
        } else {
            format!("Read metadata from {n} files?")
        };
        let Some(read) = confirm_modal(
            ctx,
            "read-metadata",
            &title,
            "Replaces title, caption, keywords and other metadata in the \
             catalog with the values in the files, including your edits. \
             Develop settings in a file replace the photo's edit and masks, \
             as a \"From Metadata\" step in its History. Fields the files \
             don't have are kept, except face hints from other apps: a file \
             without named faces clears them, and Undo doesn't bring them back. \
             Virtual copies are not read.",
            false,
            &[("Cancel", false), ("Read", true)],
            false,
        ) else {
            return;
        };
        self.modal = None;
        if read {
            self.read_metadata(&ids);
        }
    }
    /// Read Metadata from Files of `ids`, once the open photo's unsaved edit is
    /// saved: saved later, it would leave the photo out of the read as edited
    /// meanwhile.
    pub(in crate::app) fn read_metadata(&mut self, ids: &[PhotoId]) {
        if !self.ready_for_catalog() {
            return;
        }
        if !self.flush() {
            self.core
                .messages
                .fail("Metadata not read: unsaved changes could not be saved first.");
            return;
        }
        let libraries = self.core.libraries.clone();
        let defaults = self.core.raw_defaults().clone();
        let Some(library) = &mut self.core.library else {
            return;
        };
        library
            .read_metadata_from_files(ids, libraries, defaults)
            .ok();
        self.core.messages.absorb(&mut library.messages);
    }
    /// Removes virtual copy `id` once confirmed.
    pub(in crate::app) fn remove_virtual_copy(&mut self, id: PhotoId) {
        if self.core.activity.is_busy() || !self.flush() {
            return;
        }
        let Some(library) = &mut self.core.library else {
            return;
        };
        match library.remove_virtual_copy(id) {
            // Removed, even if the catalog could not be read again: its id may
            // be given to the next new photo, so nothing may keep it.
            Ok(removed) => {
                let master = removed.value;
                self.core.messages.absorb(&mut library.messages);
                self.forget_preview_intent(id);
                self.core.undo_log.forget_photo(id);
                // The reference, when it was this copy (or a pending rollback
                // target), goes with it.
                self.forget_reference_photos(&[id]);
                self.load_reference();
                if self.core.document.catalog_photo == Some(id) {
                    // Removed from Develop: show its master there instead.
                    if let Some(master) = master
                        && self.core.module == Module::Develop
                    {
                        self.develop_catalog_photo(master);
                    }
                    // Nothing may save into the removed copy, nor its load refill it.
                    if self.core.document.catalog_photo == Some(id) {
                        self.close_removed_document();
                    }
                }
            }
            Err(e) => self
                .core
                .messages
                .fail(format!("Virtual copy not removed: {e:#}")),
        }
    }
}
/// Where another computer has the root or folder of `action`, when that
/// path is on this computer too: the place Find Missing Folder starts.
fn suggestion(catalog: &crate::catalog::Catalog, action: &FolderAction) -> Option<PathBuf> {
    let (root, relative) = match action {
        FolderAction::Add => return None,
        FolderAction::RelinkRoot(id) => (*id, ""),
        FolderAction::RelinkFolder(root, relative) => (*root, relative.as_str()),
    };
    let locations = catalog
        .folder_locations()
        .ok()?
        .into_iter()
        .find(|r| r.root == root)?;
    // Each other computer's own rows, so a folder found there through its
    // root or a parent is suggested too.
    let mut by_computer: std::collections::BTreeMap<&str, Vec<(String, PathBuf)>> =
        Default::default();
    for (computer, at, path) in &locations.elsewhere {
        by_computer
            .entry(computer)
            .or_default()
            .push((at.clone(), path.clone()));
    }
    by_computer.values().find_map(|rows| {
        crate::catalog::locations::resolve_in(&locations.original, rows, relative, cfg!(windows))
            .filter(|path| path.is_dir())
    })
}

#[cfg(test)]
mod editor_tests;

pub(in crate::app) mod export_catalog;
#[cfg(test)]
pub(in crate::app) mod export_catalog_tests;
pub(crate) mod folder_locations;
pub(in crate::app) mod folder_sync;
#[cfg(test)]
mod import_catalog_tests;
pub(in crate::app) mod onboarding;
pub(crate) use rawmakase_app::app::catalog::types;

/// Opens the catalog the user chose (Open, New, the one opened last), then
/// deletes the backups earlier upgrades left beside it
/// ([`Catalog::remove_earlier_backups`](crate::catalog::Catalog::remove_earlier_backups)),
/// once it has opened. Reopening it after a folder change is not a new open:
/// the session that upgraded it may be the one going on.
pub(in crate::app) fn open_for_user(
    location: &CatalogLocation,
    progress: &mut dyn FnMut(crate::catalog::OpeningProgress),
) -> anyhow::Result<crate::catalog_session::Opened> {
    let opened = crate::catalog_session::CatalogSession::open_reporting(location, progress)?;
    opened.session.catalog().remove_earlier_backups();
    Ok(opened)
}

/// Says through `tx` how far upgrading a catalog of an earlier format as it opens
/// has got: it can take a while on a large catalog.
pub(in crate::app) fn upgrade_progress<'a>(
    tx: &'a std::sync::mpsc::Sender<Event>,
    wake: &'a Wake,
) -> impl FnMut(crate::catalog::OpeningProgress) + 'a {
    move |progress| {
        let _ = tx.send(Event::CatalogWorking(progress.to_string()));
        wake();
    }
}

/// Says on the Library's status line what Import from Another Catalog added from
/// catalog `name`, and what it left out and why.
fn catalog_imported(mut event: Event, name: &str, added: &crate::catalog::CatalogImport) -> Event {
    let Event::CatalogReady(Ok(ready)) = &mut event else {
        return event;
    };
    let photos = |n: usize| {
        if n == 1 {
            "1 photo".to_string()
        } else {
            format!("{n} photos")
        }
    };
    let mut said = format!("Imported {} from {name}.", photos(added.added));
    match added.present {
        0 => {}
        1 => said.push_str(" 1 photo was in this catalog already."),
        n => said.push_str(&format!(" {n} photos were in this catalog already.")),
    }
    let left: Vec<String> = [
        (&added.missing, "not found on this computer"),
        (
            &added.unplaced,
            "whose folder could not be placed in this catalog",
        ),
    ]
    .into_iter()
    .filter(|(files, _)| !files.is_empty())
    .map(|(files, why)| format!("{} {why}", photos(files.len())))
    .collect();
    if left.is_empty() {
        ready.messages.done(said);
    } else {
        let detail = added
            .missing
            .iter()
            .chain(&added.unplaced)
            .map(|f| f.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        ready
            .messages
            .warn_with_detail(format!("{said} Not imported: {}.", left.join(", ")), detail);
    }
    event
}
/// Whether Windows drive `letter` is a local fixed, removable, or RAM disk
/// rather than a mapped network share (`DRIVE_REMOTE`). `GetDriveTypeW`
/// queries the OS drive table without touching the network.
#[cfg(windows)]
fn windows_drive_is_local(letter: u8) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE,
    };
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: `root` is a valid NUL-terminated UTF-16 drive root string.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK)
}

/// Normalizes `path` purely lexically (no filesystem I/O) so exact-path
/// catalog lookups match across Windows `\\?\` verbatim prefixes, mixed path
/// separators, Windows case differences, and macOS `/private/{var,tmp,etc}`
/// root symlinks.
fn lexical_path_key(path: &std::path::Path) -> Vec<std::ffi::OsString> {
    let plain = crate::platform::volume::plain(path);
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut parts: Vec<std::path::Component<'_>> = plain
        .components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .collect();
    #[cfg(target_os = "macos")]
    if parts.len() >= 3
        && parts[0] == std::path::Component::RootDir
        && parts[1] == std::path::Component::Normal(std::ffi::OsStr::new("private"))
        && matches!(
            parts[2],
            std::path::Component::Normal(s) if s == "var" || s == "tmp" || s == "etc"
        )
    {
        parts.remove(1);
    }
    parts
        .into_iter()
        .map(|c| {
            #[cfg(windows)]
            {
                let text = match c {
                    std::path::Component::Prefix(p) => match p.kind() {
                        std::path::Prefix::UNC(server, share) => format!(
                            "\\\\{}\\{}",
                            server.to_string_lossy(),
                            share.to_string_lossy()
                        ),
                        _ => c.as_os_str().to_string_lossy().into_owned(),
                    },
                    _ => c.as_os_str().to_string_lossy().into_owned(),
                };
                std::ffi::OsString::from(text.to_lowercase())
            }
            #[cfg(not(windows))]
            {
                c.as_os_str().to_os_string()
            }
        })
        .collect()
}

/// A Lightroom catalog just imported and opened: says how many of its smart
/// collections have rules RAWmakase can't evaluate.
fn imported(mut event: Event) -> Event {
    if let Event::CatalogReady(Ok(ready)) = &mut event {
        ready.note_unsupported_smart = true;
    }
    event
}
