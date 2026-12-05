//! UI-free Develop preview coordinator, render scheduling, HDR display
//! tracking, and headless Catalog/Develop orchestration on [`AppCore`].
//!
//! Native frontends (macOS AppKit/Metal) drive Develop directly through
//! [`AppCore`]'s [`PreviewCoordinator`] without duplicating staged open,
//! superseding render queues, neighbour prefetch, or HDR headroom matching.
use crate::app::catalog::types::ReadyCatalog;
use crate::app::core::AppCore;
use crate::app::develop::document::{
    EditOrigin, Orientation, Pending, RenderView, RenderedAi, TextureMode,
};
use crate::app::develop::gestures::HoldKind;
use crate::app::driver::{self, HeadlessHost};
use crate::app::shell::host::{
    DialogId, DialogOrigin, FileFilter, HostDialogResult, HostRequest, Wake,
};
use crate::app::shell::messages_state::{Messages, Topic};
use crate::app::shell::undo_core::UndoStepOutcome;
use crate::app::task::Task;
use crate::app::view::zoom::Zoom;
use crate::app::worker::{
    Event, LoadedHeader, Overlay, Pane, PreviewSurface, RenderJob, RenderStage, TaskKind,
};
use crate::catalog::{CatalogLocation, Conflict, PhotoId};
use crate::develop::Geometry;
use crate::edit_session::{GestureId, Opening, Stored, history::Step};
use crate::export_settings::ExportOptions;
use crate::model::recipe::Recipe;
use crate::rendered::Histogram;
use crate::session::Module;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Opens a catalog for interactive use, reporting upgrade progress and removing
/// earlier backups once open.
pub fn open_for_user(
    location: &CatalogLocation,
    progress: &mut dyn FnMut(crate::catalog::OpeningProgress),
) -> anyhow::Result<crate::catalog_session::Opened> {
    let opened = crate::catalog_session::CatalogSession::open_reporting(location, progress)?;
    opened.session.catalog().remove_earlier_backups();
    Ok(opened)
}

/// Reports catalog format-upgrade progress through `tx` and wakes the UI.
pub fn upgrade_progress<'a>(
    tx: &'a std::sync::mpsc::Sender<Event>,
    wake: &'a Wake,
) -> impl FnMut(crate::catalog::OpeningProgress) + 'a {
    move |progress| {
        let _ = tx.send(Event::CatalogWorking(progress.to_string()));
        wake();
    }
}

/// Reports what adding a folder skipped on the status line: unreadable sidecars
/// and folders linked elsewhere on this computer.
pub fn folder_added(
    messages: &mut Messages,
    report: &crate::catalog::SidecarReport,
    conflicts: &[Conflict],
) {
    let mut summary: Vec<String> = report.summary().into_iter().collect();
    let mut detail = report.details();
    if let Some(first) = conflicts.first() {
        summary.push(if conflicts.len() == 1 {
            first.message()
        } else {
            format!(
                "{} folders not added: they are linked elsewhere on this computer",
                conflicts.len()
            )
        });
        for conflict in conflicts {
            if !detail.is_empty() {
                detail.push('\n');
            }
            detail.push_str(&conflict.message());
        }
    }
    if !summary.is_empty() {
        messages.warn_with_detail(format!("Folder added · {}", summary.join(" · ")), detail);
    }
}

/// Headless dialog continuations owned by [`AppCore`] for core catalog/folder
/// file-picker flows.
#[derive(Clone, Debug)]
pub enum CoreDialogPurpose {
    CatalogCreate,
    CatalogOpen,
    CatalogAddFolder(CatalogLocation),
}

/// Tracks in-flight headless [`HostRequest`] dialogs by [`DialogId`].
#[derive(Default)]
pub struct PendingCoreDialogs {
    next_id: u64,
    pending: HashMap<DialogId, CoreDialogPurpose>,
}

impl PendingCoreDialogs {
    pub(crate) fn insert(&mut self, purpose: CoreDialogPurpose) -> DialogId {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = DialogId(self.next_id);
        self.pending.insert(id, purpose);
        id
    }

    pub(crate) fn take(&mut self, id: DialogId) -> Option<CoreDialogPurpose> {
        self.pending.remove(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// UI-free Develop preview state and render scheduler.
pub struct PreviewCoordinator {
    pub task: Task,
    pub(crate) pending: Pending,
    pub(crate) overtaken: VecDeque<(u64, Pending)>,
    pub(crate) shown: u64,
    pub(crate) last_view: Option<RenderView>,
    pub(crate) last_fit_edge: u32,
    pub(crate) last_region: Option<[u32; 4]>,
    pub(crate) last_hdr: Option<f32>,
    pub(crate) mode: TextureMode,
    pub(crate) region_frame: [u32; 2],
    pub frame_size: [u32; 2],
    pub region_rect: Option<[u32; 4]>,
    pub(crate) crop: Option<[f32; 4]>,
    pub(crate) straighten: Option<f32>,
    pub(crate) region_straighten: Option<f32>,
    pub histogram: Histogram,
    pub histogram_revision: u64,
    pub scope_frame: Option<crate::app::develop::vectorscope::Frame>,
    pub vectorscope_shown: bool,
    pub vectorscope_revision: u64,
    last_vectorscope_attempt: u64,
    pub curve_histogram_shown: bool,
    hdr_histogram_settled: bool,
    curve_histogram_settled: bool,
    /// Transient Point Color "Visualize Range" swatch index (view-only: never
    /// written into `Document::edit` or catalog thumbnails).
    pub visualized_point_color: Option<usize>,
    /// Transient clipping overlay (shadow/highlight warnings, toggled via `J`).
    pub clipping: crate::rendered::ClipOverlay,
    /// Transient Before-only comparison view (toggled via `\`).
    pub before_only: bool,
    pub status: String,
    pub failed: bool,
    pub zoom: Zoom,
    pub viewport_size: [f32; 2],
    /// Current display EDR headroom (1.0 = SDR; > 1.0 = extended range).
    pub hdr_headroom: f32,
    /// Potential display EDR headroom (> 1.05 indicates an HDR-capable display).
    pub hdr_potential: f32,
    /// View-only "Preview for SDR display" toggle (`docs/hdr.md`).
    pub sdr_preview: bool,
    /// Optional custom monitor ICC profile path.
    pub monitor_profile: Option<PathBuf>,
    /// Latest whole-photo rendered preview surface (`GpuLease`, `CpuRgb8`, or `ReadbackRgba8`).
    pub whole_surface: Option<PreviewSurface>,
    /// Latest 100% region rendered preview surface.
    pub region_surface: Option<PreviewSurface>,
    /// Camera embedded JPEG shown while the RAW decodes.
    pub embedded: Option<image::RgbImage>,
    /// Monotonic counter incremented whenever the displayed surface changes.
    pub surface_revision: u64,
}

impl Default for PreviewCoordinator {
    fn default() -> Self {
        Self {
            task: Task::default(),
            pending: Pending::default(),
            overtaken: VecDeque::new(),
            shown: 0,
            last_view: None,
            last_fit_edge: 0,
            last_region: None,
            last_hdr: None,
            mode: TextureMode::Whole,
            region_frame: [1, 1],
            frame_size: [1, 1],
            region_rect: None,
            crop: None,
            straighten: None,
            region_straighten: None,
            histogram: Histogram::EMPTY,
            histogram_revision: 0,
            scope_frame: None,
            vectorscope_shown: false,
            vectorscope_revision: 0,
            last_vectorscope_attempt: 0,
            curve_histogram_shown: false,
            hdr_histogram_settled: false,
            curve_histogram_settled: false,
            visualized_point_color: None,
            clipping: crate::rendered::ClipOverlay::NONE,
            before_only: false,
            status: String::new(),
            failed: false,
            zoom: Zoom::default(),
            viewport_size: [1280.0, 840.0],
            hdr_headroom: 1.0,
            hdr_potential: 1.0,
            sdr_preview: false,
            monitor_profile: None,
            whole_surface: None,
            region_surface: None,
            embedded: None,
            surface_revision: 0,
        }
    }
}

/// Starts a preview render on a `(task, pending, overtaken)` queue, cancelling
/// any running job unless `let_finish` lets an edit of the same view land on
/// the way. Shared by both the `egui` `PreviewState` and [`PreviewCoordinator`].
pub fn render_queue_start(
    task: &mut Task,
    pending: &mut Pending,
    overtaken: &mut VecDeque<(u64, Pending)>,
    let_finish: bool,
    next: Pending,
) -> (u64, Arc<AtomicBool>) {
    if let_finish && task.is_running() {
        let earlier = std::mem::replace(pending, next);
        overtaken.push_back((task.id(), earlier));
        task.supersede()
    } else {
        *pending = next;
        overtaken.clear();
        task.start()
    }
}

/// Forgets render `id`, which the renderer replaced before taking it.
pub fn render_queue_replaced(overtaken: &mut VecDeque<(u64, Pending)>, id: u64) {
    overtaken.retain(|(queued, _)| *queued != id);
}

/// Returns the [`Pending`] request for render `id` if its result should still
/// be shown: the latest render's, or an earlier superseded render not older
/// than `shown` (allowing progressive `Fast` -> `Final` updates for `id == shown`).
pub fn render_queue_request(
    task: &Task,
    pending: &Pending,
    overtaken: &VecDeque<(u64, Pending)>,
    shown: u64,
    id: u64,
) -> Option<Pending> {
    if !task.counts(id) || id < shown {
        None
    } else if id == task.id() {
        Some(pending.clone())
    } else {
        overtaken
            .iter()
            .find(|(queued, _)| *queued == id)
            .map(|(_, p)| p.clone())
    }
}

/// Records that render `id`'s result is now shown, dropping older superseded
/// renders while keeping `id` itself so a later stage of the same render lands.
pub fn render_queue_showing(overtaken: &mut VecDeque<(u64, Pending)>, shown: &mut u64, id: u64) {
    *shown = id;
    overtaken.retain(|(queued, _)| *queued >= id);
}

impl PreviewCoordinator {
    /// Clears document-specific render state and drops leased GPU textures so
    /// pooled slots return promptly to the compute renderer.
    pub fn clear_document(&mut self) {
        self.task.invalidate();
        self.pending = Pending::default();
        self.overtaken.clear();
        self.shown = 0;
        self.last_view = None;
        self.last_region = None;
        self.last_hdr = None;
        self.mode = TextureMode::Whole;
        self.region_frame = [1, 1];
        self.frame_size = [1, 1];
        self.region_rect = None;
        self.crop = None;
        self.straighten = None;
        self.region_straighten = None;
        self.histogram = Histogram::EMPTY;
        self.histogram_revision = self.histogram_revision.wrapping_add(1);
        self.scope_frame = None;
        self.last_vectorscope_attempt = 0;
        self.vectorscope_revision = self.vectorscope_revision.wrapping_add(1);
        self.visualized_point_color = None;
        self.before_only = false;
        self.status.clear();
        self.failed = false;
        self.whole_surface = None;
        self.region_surface = None;
        self.embedded = None;
        self.surface_revision = self.surface_revision.wrapping_add(1);
    }

    pub(crate) fn start(&mut self, let_finish: bool, pending: Pending) -> (u64, Arc<AtomicBool>) {
        render_queue_start(
            &mut self.task,
            &mut self.pending,
            &mut self.overtaken,
            let_finish,
            pending,
        )
    }

    pub(crate) fn replaced(&mut self, id: u64) {
        render_queue_replaced(&mut self.overtaken, id);
    }

    pub(crate) fn request(&self, id: u64) -> Option<Pending> {
        render_queue_request(&self.task, &self.pending, &self.overtaken, self.shown, id)
    }

    pub(crate) fn showing(&mut self, id: u64) {
        render_queue_showing(&mut self.overtaken, &mut self.shown, id);
    }

    /// Whether the HDR master preview is currently due for `recipe` on the
    /// tracked display (`docs/hdr.md`).
    pub fn hdr_headroom_due(&self, recipe: &Recipe) -> Option<f32> {
        if !recipe.hdr.enabled
            || self.sdr_preview
            || self.monitor_profile.is_some()
            || self.hdr_potential <= 1.05
        {
            return None;
        }
        Some(self.hdr_headroom.max(1.0))
    }
}

impl AppCore {
    /// Requests a core-owned host file/folder/save dialog with caller-supplied
    /// [`DialogOrigin`].
    pub fn request_core_dialog(
        &mut self,
        request: HostRequest,
        purpose: CoreDialogPurpose,
        origin: DialogOrigin,
    ) -> DialogId {
        let id = self.pending_dialogs.insert(purpose);
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.run_dialog(
            request,
            origin,
            Box::new(move |result| {
                let _ = tx.send(Event::HostDialog { id, result });
                wake();
            }),
        );
        id
    }

    /// Prompts the user for a catalog file to open.
    pub fn prompt_open_catalog(&mut self, origin: DialogOrigin) {
        if !self.flush_headless() || !self.activity.begin_dialog() {
            return;
        }
        self.request_core_dialog(
            HostRequest::PickFile {
                title: Some("Open Catalog".into()),
                directory: None,
                filters: vec![FileFilter::new("RAWmakase catalog", &["rawmakase"])],
                multiple: false,
            },
            CoreDialogPurpose::CatalogOpen,
            origin,
        );
    }

    /// Prompts the user for where to create a new catalog file.
    pub fn prompt_create_catalog(&mut self, origin: DialogOrigin) {
        if !self.flush_headless() || !self.activity.begin_dialog() {
            return;
        }
        self.request_core_dialog(
            HostRequest::SaveFile {
                title: Some("New Catalog".into()),
                directory: None,
                file_name: Some("Photos.rawmakase".into()),
                filters: vec![FileFilter::new("RAWmakase catalog", &["rawmakase"])],
            },
            CoreDialogPurpose::CatalogCreate,
            origin,
        );
    }

    /// Prompts the user for a folder to add to the open catalog.
    pub fn prompt_add_folder(&mut self, origin: DialogOrigin) {
        let Some(current) = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            self.messages.fail("Open a catalog first");
            return;
        };
        if !self.flush_headless() || !self.activity.begin_dialog() {
            return;
        }
        self.request_core_dialog(
            HostRequest::PickFolder {
                title: Some("Add photo folder".into()),
                directory: None,
            },
            CoreDialogPurpose::CatalogAddFolder(current),
            origin,
        );
    }

    /// Spawns the shared background worker that opens (or creates if `create`)
    /// a catalog file and delivers [`Event::CatalogReady`]. Callers are
    /// responsible for flushing and beginning dialog activity first.
    pub fn spawn_open_catalog_file(&mut self, path: PathBuf, create: bool) {
        self.messages.note("Opening catalog…");
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        crate::app::task::spawn(
            tx,
            self.wake.clone(),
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

    /// Spawns the shared background worker that imports `folders` into
    /// `current` with full ambiguity, conflict, and sidecar reporting,
    /// delivering [`Event::FoldersAdded`]. Callers are responsible for
    /// flushing and beginning folder-change activity first.
    pub fn spawn_add_folders(&mut self, current: CatalogLocation, folders: Vec<PathBuf>) {
        let note = format!("Adding {} folders to the Library…", folders.len());
        self.spawn_add_folders_inner(current, folders, note, "(add each with Add Folder…)");
    }

    fn spawn_add_folders_inner(
        &mut self,
        current: CatalogLocation,
        folders: Vec<PathBuf>,
        note: String,
        ambiguous_hint: &'static str,
    ) {
        self.messages.note(note);
        let tx = self.tx.clone();
        crate::app::task::spawn(
            tx,
            self.wake.clone(),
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
                             {ambiguous_hint}: {}",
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
                        crate::app::library::sidebar_core::added_folder_keys_of(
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

    /// Opens an existing catalog (or creates it if `create` is true) on a
    /// background worker, delivering [`Event::CatalogReady`].
    pub fn open_catalog_headless(&mut self, path: PathBuf, create: bool) {
        if !self.flush_headless() || !self.activity.begin_dialog() {
            return;
        }
        self.set_catalog_work(Some(format!(
            "Opening {}…",
            path.file_name().unwrap_or_default().to_string_lossy()
        )));
        self.spawn_open_catalog_file(path, create);
    }

    /// Creates a new catalog at `path` on a background worker and opens it.
    pub fn create_catalog_headless(&mut self, path: PathBuf) {
        if !self.flush_headless() || !self.activity.begin_dialog() {
            return;
        }
        self.set_catalog_work(Some(format!(
            "Creating {}…",
            path.file_name().unwrap_or_default().to_string_lossy()
        )));
        self.spawn_open_catalog_file(path, true);
    }

    /// Imports `folder` into the open catalog under `FolderChange` activity so
    /// the close guard waits for it cleanly, delivering [`Event::FoldersAdded`].
    pub fn add_folder_headless(&mut self, folder: PathBuf) {
        let Some(current) = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            self.messages.fail("Open a catalog first");
            return;
        };
        if !self.flush_headless() || !self.activity.begin_folder_change() {
            return;
        }
        let name = folder
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let label = format!("Adding {name}…");
        self.set_catalog_work(Some(label.clone()));
        self.spawn_add_folders_inner(
            current,
            vec![folder],
            label,
            "(resolve the duplicate folder link in the catalog first)",
        );
    }

    /// The photo next to `id` in the current direction of travel.
    pub fn neighbour_of_core(&self, id: PhotoId) -> Option<PhotoId> {
        let library = self.library.as_ref()?;
        let step = match self.document.catalog_photo {
            Some(previous) if previous != id && library.navigate(previous, -1) == Some(id) => -1,
            _ => 1,
        };
        library.navigate(id, step).filter(|n| *n != id)
    }

    /// The photo file to decode ahead of time while `id` is shown.
    pub fn prefetch_neighbour_core(&self, id: PhotoId) -> Option<PathBuf> {
        let photo = self.library.as_ref()?.photo(self.neighbour_of_core(id)?)?;
        photo.path.is_file().then(|| photo.path.clone())
    }

    /// Synchronously flushes any dirty Develop edit through [`driver::flush`].
    pub fn flush_headless(&mut self) -> bool {
        driver::flush(&mut HeadlessHost(self))
    }

    /// Opens catalog photo `id` in Develop headlessly and switches `self.module`
    /// to [`Module::Develop`]. Mirrors `egui`'s `develop_catalog_photo`: checks
    /// `develop_from` before switching so missing/offline photos without an
    /// editable preview warn and remain in Library instead of stranding the
    /// user on a blank Develop stage.
    pub fn open_catalog_photo_headless(&mut self, id: PhotoId) -> bool {
        let Some(photo) = self.library.as_ref().and_then(|l| l.photo(id)).cloned() else {
            return false;
        };
        let exists = photo.path.is_file();
        if exists && let Some(l) = self.library.as_mut() {
            l.found(&photo.path);
        }
        if let Some(Err(refusal)) = self
            .library
            .as_ref()
            .map(|l| l.develop_from(&photo, exists))
        {
            self.messages.warn(format!(
                "{} can't be opened: {}",
                photo.filename,
                refusal.detail()
            ));
            return false;
        }
        if self.document.catalog_photo == Some(id)
            && (self.document.full().is_some() || self.document.loading())
        {
            if let Some(l) = self.library.as_mut() {
                l.make_active(id);
            }
            self.module = Module::Develop;
            return true;
        }
        if self.load_raw_headless(photo.path, Some(id)) {
            if let Some(l) = self.library.as_mut() {
                l.make_active(id);
            }
            self.module = Module::Develop;
            true
        } else {
            false
        }
    }

    /// Starts loading `path` into `self.document` through [`driver::load_raw`].
    pub fn load_raw_headless(&mut self, path: PathBuf, photo: Option<PhotoId>) -> bool {
        driver::load_raw(&mut HeadlessHost(self), path, photo)
    }

    /// Whether the shared Develop / Library Loupe Metal viewport is currently active.
    pub fn is_loupe_viewport_active(&self) -> bool {
        self.module == Module::Develop
            || (self.module == Module::Library
                && self.library.as_ref().is_some_and(|l| l.loupe_open()))
    }

    /// The photo `step` photos from `id` in the filmstrip that Develop can
    /// open, passing over photos it cannot (offline without an editable
    /// preview, unsupported HDR/animated/CMYK). With none in that direction,
    /// returns the first neighbour so opening it reports why it can't be opened.
    pub fn develop_step_core(&self, id: PhotoId, step: i32) -> Option<PhotoId> {
        let library = self.library.as_ref()?;
        let first = library.navigate(id, step)?;
        let mut at = first;
        loop {
            let photo = library.photo(at)?;
            let online = photo.path.is_file();
            if at == id
                || ((online || library.editable_preview(at).is_some())
                    && library.develop_from(photo, online).is_ok())
            {
                return Some(at);
            }
            match library.navigate(at, step) {
                Some(next) if next != at => at = next,
                _ => return Some(first),
            }
        }
    }

    /// Steps to the next/previous openable photo in Develop without moving the
    /// Library selection unless the photo load actually starts.
    pub fn navigate_develop_headless(&mut self, step: i32) -> bool {
        let Some(id) = self.document.catalog_photo else {
            return false;
        };
        let Some(next) = self.develop_step_core(id, step) else {
            return false;
        };
        self.open_catalog_photo_headless(next)
    }

    /// Sets transient Point Color "Visualize Range" view state without
    /// modifying `Document::edit`, History, dirty state, or catalog thumbnails.
    pub fn set_visualized_point_color_headless(&mut self, index: Option<usize>) {
        let valid = index.filter(|&i| i < self.document.edit.recipe().point_colors.len());
        if self.preview.visualized_point_color == valid {
            return;
        }
        self.preview.visualized_point_color = valid;
        if self.is_loupe_viewport_active() && self.document.full().is_some() {
            self.schedule_headless(false);
        }
    }

    /// Updates viewport logical/pixel size for headless Develop / Library Loupe
    /// rendering and schedules a re-render if an image is open.
    pub fn set_viewport_size_headless(&mut self, width: f32, height: f32) {
        let next = [width.max(1.0), height.max(1.0)];
        if (self.preview.viewport_size[0] - next[0]).abs() < 1.0
            && (self.preview.viewport_size[1] - next[1]).abs() < 1.0
        {
            return;
        }
        self.preview.viewport_size = next;
        if self.is_loupe_viewport_active() && self.document.full().is_some() {
            self.schedule_headless(false);
        }
    }

    /// Updates tracked display HDR headroom and potential headroom (`docs/hdr.md`).
    /// Re-schedules rendering when the HDR master becomes due/undue or headroom
    /// shifts by at least a tenth of a stop.
    pub fn set_hdr_display_headless(&mut self, current: f32, potential: f32) {
        self.preview.hdr_headroom = current.max(1.0);
        self.preview.hdr_potential = potential.max(1.0);
        if !self.is_loupe_viewport_active() || self.document.full().is_none() {
            return;
        }
        let next_hdr = self.preview.hdr_headroom_due(self.document.edit.recipe());
        let changed = match (self.preview.last_hdr, next_hdr) {
            (None, None) => false,
            (Some(prev), Some(curr)) => (curr.log2() - prev.log2()).abs() >= 0.1,
            _ => true,
        };
        if changed {
            self.schedule_headless(false);
        }
    }

    /// Schedules a headless Develop render (`Pane::After`) using `self.preview`.
    pub fn schedule_headless(&mut self, is_edit: bool) {
        let Some(image) = self.document.full().cloned() else {
            return;
        };
        let mut recipe = if self.preview.before_only {
            let before = self.document.before.clone().unwrap_or_else(|| {
                self.photo_defaults_core()
                    .map(|d| d.recipe)
                    .unwrap_or_default()
            });
            crate::edit_session::before_after::framed_like(before, self.document.edit.recipe())
        } else {
            self.document.edit.recipe().clone()
        };
        if !recipe.panels.all_on() {
            recipe = recipe.as_rendered().into_owned();
        }
        // Apply transient Point Color Visualize Range ONLY to the cloned render
        // recipe — never to Document::edit — and suppress thumbnail updates
        // while visualizing so catalog thumbnails never capture the matte.
        let visualizing_point_color = if !self.preview.before_only
            && let Some(idx) = self.preview.visualized_point_color
            && let Some(sw) = recipe.point_colors.get_mut(idx)
        {
            sw.view = crate::model::point_color::SwatchView::VisualizeRange;
            true
        } else {
            false
        };
        let geometry = Geometry::new(&image, &recipe, 0);
        self.preview.frame_size = [geometry.width, geometry.height];
        let fit_edge = crate::develop::quality::fit_edge(
            geometry.width,
            geometry.height,
            [
                self.preview.viewport_size[0].ceil() as u32,
                self.preview.viewport_size[1].ceil() as u32,
            ],
        );
        let max_edge = if self.preview.zoom.on && self.preview.zoom.level < 1.0 {
            ((geometry.width.max(geometry.height) as f32 * self.preview.zoom.level).round() as u32)
                .clamp(256, 4096)
        } else {
            fit_edge.clamp(256, 4096)
        };
        // Only render a 1:1 region once a whole-photo base exists so the
        // viewport always has a fitted base layer underneath.
        let region = if self.preview.whole_surface.is_some() {
            self.preview.zoom.render_region(
                self.preview.viewport_size,
                geometry.width,
                geometry.height,
                self.preview.last_region,
            )
        } else {
            None
        };
        if region.is_none() {
            self.preview.region_surface = None;
            self.preview.region_rect = None;
        }
        self.preview.last_region = region;
        self.preview.last_fit_edge = max_edge;
        self.request_ai_denoise_core(&image, &geometry, region);
        let ai = self.shown_ai_source_core(&image, &recipe.ai_denoise);
        let rendered_ai = match &ai {
            None => RenderedAi::None,
            Some(_) if self.document.ai.complete => RenderedAi::Complete,
            Some(_) => RenderedAi::Partial,
        };
        let view = RenderView {
            image: Arc::downgrade(&image),
            path: self.document.path.clone(),
            photo: self.document.catalog_photo,
            region,
            max_edge,
        };
        let let_finish = is_edit
            && self
                .preview
                .last_view
                .as_ref()
                .is_some_and(|v| v.same(&view));
        self.preview.last_view = Some(view);
        let hdr = self.preview.hdr_headroom_due(&recipe);
        self.preview.last_hdr = hdr;
        let mode = match region {
            Some(r) => TextureMode::Region(r),
            None => TextureMode::Whole,
        };
        let alt_view = visualizing_point_color || self.preview.before_only;
        let (id, cancel) = self.preview.start(
            let_finish,
            Pending {
                full_size: !image.fast,
                recipe: Some(recipe.clone()),
                mode,
                frame: [geometry.width, geometry.height],
                crop: geometry.crop(),
                ai: rendered_ai,
                alt_view,
            },
        );
        let thumbnail = !alt_view
            && !self.preview.clipping.any()
            && region.is_none()
            && self.library.is_some()
            && self.document.catalog_photo.is_some();
        let replaced = self.renderer.submit(RenderJob {
            pane: Pane::After,
            max_edge,
            cancel,
            id,
            image: image.clone(),
            recipe: recipe.clone(),
            region,
            monitor: self.preview.monitor_profile.clone(),
            clipping: self.preview.clipping,
            navigator: false,
            thumbnail,
            samples: false,
            scope: self.preview.vectorscope_shown,
            overlay: Overlay::None,
            ai: ai.clone(),
            hdr,
            measure_crop: None,
        });
        if let Some(replaced) = replaced {
            self.preview.replaced(replaced);
        }
        // Keep HDR histogram and Tone Curve input histogram workers in sync.
        if recipe.hdr.enabled && !self.preview.sdr_preview && recipe.checked().is_ok() {
            let key = crate::app::develop::hdr_histogram::Key::new(&image, &recipe, ai.as_ref());
            self.hdr_histogram.request(key, image.clone());
            self.preview.hdr_histogram_settled = false;
        } else {
            self.hdr_histogram.release();
            self.preview.hdr_histogram_settled = false;
        }
        if self.preview.curve_histogram_shown {
            let key = crate::app::develop::curve_histogram::Key::new(&image, &recipe, ai.as_ref());
            let _ = self.curve_histogram.shown(key, image);
            self.preview.curve_histogram_settled = false;
        }
    }

    /// Sets explicit Develop zoom (`0.0` = Fit, `1.0` = 100%, `2.0` = 200%, etc.).
    pub fn set_zoom_headless(&mut self, level: f32) {
        let vp = self.preview.viewport_size;
        let frame = [
            self.preview.frame_size[0].max(1) as f32,
            self.preview.frame_size[1].max(1) as f32,
        ];
        let fit = (vp[0] / frame[0]).min(vp[1] / frame[1]);
        self.preview.zoom.set_transient(level, fit);
        if !self.preview.zoom.on || self.preview.zoom.level < 1.0 {
            self.preview.region_surface = None;
            self.preview.region_rect = None;
            self.preview.last_region = None;
        }
        self.preview.surface_revision = self.preview.surface_revision.wrapping_add(1);
        if self.is_loupe_viewport_active() && self.document.full().is_some() {
            self.schedule_headless(false);
        }
    }

    /// Toggles between Fit and the remembered zoom level (default 100%).
    /// When `anchor_norm` (viewport-normalized `[0..1, 0..1]` top-left origin)
    /// is provided, anchors on the exact photo pixel via [`Zoom::toggle_at`],
    /// accounting for letterboxing around the fitted photo rectangle.
    pub fn toggle_zoom_headless(&mut self, anchor_norm: Option<[f32; 2]>) {
        if self.preview.zoom.on {
            self.preview.zoom.fit();
            self.preview.region_surface = None;
            self.preview.region_rect = None;
            self.preview.last_region = None;
        } else if let Some([ax, ay]) = anchor_norm {
            let vp = self.preview.viewport_size;
            let area = crate::app::image_buffer::Rect2::from_min_size([0.0, 0.0], vp);
            let frame = [
                self.preview.frame_size[0].max(1) as f32,
                self.preview.frame_size[1].max(1) as f32,
            ];
            let rect = self.preview.zoom.photo_rect(area, frame, 1.0);
            let pos = [
                (ax.clamp(0.0, 1.0) * vp[0]).clamp(rect.min[0], rect.max[0]),
                (ay.clamp(0.0, 1.0) * vp[1]).clamp(rect.min[1], rect.max[1]),
            ];
            self.preview.zoom.toggle_at(pos, rect, area, frame, 1.0);
        } else {
            self.preview.zoom.on = true;
            self.preview.zoom.pan = [0.5, 0.5];
        }
        self.preview.surface_revision = self.preview.surface_revision.wrapping_add(1);
        if self.is_loupe_viewport_active() && self.document.full().is_some() {
            self.schedule_headless(false);
        }
    }

    /// Steps zoom in (`up == true`) or out (`up == false`) using `Zoom::stepped`.
    pub fn step_zoom_headless(&mut self, up: bool) {
        let vp = self.preview.viewport_size;
        let frame = [
            self.preview.frame_size[0].max(1) as f32,
            self.preview.frame_size[1].max(1) as f32,
        ];
        let fit = (vp[0] / frame[0]).min(vp[1] / frame[1]).max(1e-4);
        let current = if self.preview.zoom.on {
            self.preview.zoom.level
        } else {
            fit
        };
        let next = crate::app::view::zoom::stepped(current, fit, up);
        self.set_zoom_headless(next);
    }

    /// Pans the zoomed photo by `(dx_px, dy_px)` screen pixels.
    pub fn pan_zoom_headless(&mut self, dx_px: f32, dy_px: f32) {
        if !self.preview.zoom.on {
            return;
        }
        let frame_w = (self.preview.frame_size[0].max(1) as f32) * self.preview.zoom.level;
        let frame_h = (self.preview.frame_size[1].max(1) as f32) * self.preview.zoom.level;
        if frame_w > 1.0 {
            self.preview.zoom.pan[0] = (self.preview.zoom.pan[0] - dx_px / frame_w).clamp(0.0, 1.0);
        }
        if frame_h > 1.0 {
            self.preview.zoom.pan[1] = (self.preview.zoom.pan[1] - dy_px / frame_h).clamp(0.0, 1.0);
        }
        self.preview.surface_revision = self.preview.surface_revision.wrapping_add(1);
        if self.is_loupe_viewport_active() && self.document.full().is_some() {
            let next_region = self.preview.zoom.render_region(
                self.preview.viewport_size,
                self.preview.frame_size[0].max(1),
                self.preview.frame_size[1].max(1),
                self.preview.last_region,
            );
            if next_region != self.preview.last_region {
                self.schedule_headless(false);
            }
        }
    }

    /// Toggles shadow and highlight clipping overlays together (`J`), matching
    /// `egui`'s `Clipping::toggle_both`.
    pub fn toggle_clipping_headless(&mut self) {
        let next = !self.preview.clipping.any();
        self.preview.clipping.shadows = next;
        self.preview.clipping.highlights = next;
        if self.module == Module::Develop && self.document.full().is_some() {
            self.schedule_headless(false);
        }
    }

    /// Toggles Before-only full-frame comparison (`\`).
    pub fn toggle_before_headless(&mut self) {
        self.preview.before_only = !self.preview.before_only;
        if self.module == Module::Develop && self.document.full().is_some() {
            self.schedule_headless(false);
        }
    }

    /// Sets whether the Develop vectorscope card is shown, cancelling its worker
    /// and releasing its frame when hidden.
    pub fn set_vectorscope_shown_headless(&mut self, shown: bool) {
        if self.preview.vectorscope_shown == shown {
            return;
        }
        self.preview.vectorscope_shown = shown;
        self.vectorscope.set_shown(shown);
        if !shown {
            self.preview.scope_frame = None;
        } else if self.module == Module::Develop && self.document.full().is_some() {
            self.schedule_headless(false);
        }
        self.preview.vectorscope_revision = self.preview.vectorscope_revision.wrapping_add(1);
    }

    /// Sets whether the Tone Curve panel's input histogram is shown, cancelling
    /// its worker when hidden.
    pub fn set_curve_histogram_shown_headless(&mut self, shown: bool) {
        if self.preview.curve_histogram_shown == shown {
            return;
        }
        self.preview.curve_histogram_shown = shown;
        self.curve_histogram.set_shown(shown);
        if shown && let Some(image) = self.document.full().cloned() {
            let recipe = self.document.edit.recipe().clone();
            let ai = self.shown_ai_source_core(&image, &recipe.ai_denoise);
            let key = crate::app::develop::curve_histogram::Key::new(&image, &recipe, ai.as_ref());
            let _ = self.curve_histogram.shown(key, image);
        }
        self.preview.histogram_revision = self.preview.histogram_revision.wrapping_add(1);
    }

    /// Sets whether Presets preview thumbnails are shown (`false` cancels worker).
    pub fn set_preset_thumbnails_shown_headless(&mut self, shown: bool) {
        self.preset_thumbnails.set_shown(shown);
    }

    /// Sets whether Looks preview thumbnails are shown (`false` cancels worker).
    pub fn set_look_thumbnails_shown_headless(&mut self, shown: bool) {
        self.look_thumbnails.set_shown(shown);
    }

    /// Polls background scope workers (HDR histogram, curve input histogram,
    /// vectorscope) and pending B&W treatment conversions for headless frontends.
    pub fn poll_headless_scopes(&mut self) {
        let _ = self.finish_pending_treatment_headless();
        if self.module != Module::Develop {
            return;
        }
        let Some(image) = self.document.full().cloned() else {
            return;
        };
        let recipe = self.document.edit.recipe().clone();
        let ai = self.shown_ai_source_core(&image, &recipe.ai_denoise);
        if recipe.hdr.enabled && !self.preview.sdr_preview && !self.preview.hdr_histogram_settled {
            let key = crate::app::develop::hdr_histogram::Key::new(&image, &recipe, ai.as_ref());
            if let crate::app::develop::hdr_histogram::Shown::Current(_) =
                self.hdr_histogram.shown(&key)
            {
                self.preview.hdr_histogram_settled = true;
                self.preview.histogram_revision = self.preview.histogram_revision.wrapping_add(1);
            }
        }
        if self.preview.curve_histogram_shown && !self.preview.curve_histogram_settled {
            let key = crate::app::develop::curve_histogram::Key::new(&image, &recipe, ai.as_ref());
            let _ = self.curve_histogram.shown(key.clone(), image.clone());
            if self.curve_histogram.is_current(&key) {
                self.preview.curve_histogram_settled = true;
                self.preview.histogram_revision = self.preview.histogram_revision.wrapping_add(1);
            }
        }
        if self.preview.vectorscope_shown {
            let key = match &self.preview.scope_frame {
                Some(frame) => crate::app::develop::vectorscope::Key::of_frame(frame),
                None => crate::app::develop::vectorscope::Key::new(&image, &recipe, ai.as_ref()),
            };
            if let Some(measured) = self.vectorscope.shown(Some((key, image)))
                && measured.attempt() != self.preview.last_vectorscope_attempt
            {
                self.preview.last_vectorscope_attempt = measured.attempt();
                self.preview.vectorscope_revision =
                    self.preview.vectorscope_revision.wrapping_add(1);
            }
        }
    }

    /// Sets a named Develop parameter directly (discrete step) and schedules a render.
    pub fn set_develop_param_headless(
        &mut self,
        param: crate::app::shell::commands::types::Param,
        value: f32,
        step: Option<Step>,
    ) -> bool {
        let Some(metadata) = self.document.metadata.clone() else {
            return false;
        };
        let (changed, _) = self.change_edit_core(step, |r| {
            let _ = crate::app::develop::ops::apply_param(
                r,
                param,
                Some(value),
                0,
                None,
                0,
                Some(&metadata),
            );
        });
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    /// Updates a Develop parameter inside an interactive pointer/key/timed gesture lease.
    pub fn update_develop_gesture_headless(
        &mut self,
        gesture: GestureId,
        hold: HoldKind,
        param: crate::app::shell::commands::types::Param,
        value: f32,
        step: Option<Step>,
    ) -> bool {
        let Some(metadata) = self.document.metadata.clone() else {
            return false;
        };
        let (changed, _) = self.edit_gesture_core(gesture, hold, step, |r| {
            let _ = crate::app::develop::ops::apply_param(
                r,
                param,
                Some(value),
                0,
                None,
                0,
                Some(&metadata),
            );
        });
        if changed {
            self.schedule_headless(true);
        }
        changed
    }

    /// Performs Undo or Redo headlessly and schedules a Develop render if applied.
    pub fn undo_or_redo_headless(&mut self, redo: bool) -> bool {
        self.finish_gesture_core();
        if self.activity.holds_catalog_writes() {
            return false;
        }
        let applied = match self.step_undo_core(redo) {
            UndoStepOutcome::Applied => {
                if self.module == Module::Develop && self.document.full().is_some() {
                    self.schedule_headless(false);
                }
                true
            }
            UndoStepOutcome::NeedsDevelopPhoto(photo) => self.open_catalog_photo_headless(photo),
            UndoStepOutcome::Nothing | UndoStepOutcome::NeedsFrontend => false,
        };
        self.sync_command_revision();
        applied
    }

    /// Drains and handles all worker [`Event`]s for a headless/native frontend
    /// (catalog opens, host dialog completions, staged RAW opens, renders, failures).
    pub fn drain_and_handle_headless_events(&mut self) {
        let events = self.drain_core_events();
        for event in events {
            self.handle_headless_event(event);
        }
        self.poll_headless_scopes();
    }

    fn handle_headless_event(&mut self, event: Event) {
        match event {
            Event::HostDialog { id, result } => self.handle_core_host_dialog(id, result),
            Event::CatalogReady(result) => {
                self.set_catalog_work(None);
                self.activity.finish_dialog();
                match result {
                    Ok(ready) => {
                        let library = self.install_ready_catalog(*ready);
                        self.replace_library_core(library);
                        self.preview.clear_document();
                        if let Some(lib) = &self.library
                            && lib.session.photos().is_empty()
                        {
                            self.messages
                                .note("Catalog ready. Add a folder of photos to begin.");
                        }
                        self.remember_place_core();
                        let _ = self.save_session_core();
                    }
                    Err(e) => {
                        self.messages.fail(format!("Catalog operation failed: {e}"));
                    }
                }
            }
            Event::FoldersAdded { result, source } => {
                self.set_catalog_work(None);
                self.activity.finish_dialog();
                match result {
                    Ok(ready) => {
                        let mut library = self.install_ready_catalog(*ready);
                        library.show_added_folders(&source);
                        self.replace_library_core(library);
                        self.preview.clear_document();
                        self.remember_place_core();
                        let _ = self.save_session_core();
                    }
                    Err(e) => {
                        self.messages.fail(format!("Adding folder failed: {e}"));
                    }
                }
            }
            Event::Header(header) if header.id == self.document.load_id() => {
                self.handle_headless_header(*header);
            }
            Event::Profiles {
                id,
                profiles,
                errors,
                groups,
                ..
            } if id == self.document.load_id() => {
                self.document.profiles = profiles;
                self.document.profile_errors = errors;
                self.document.profile_groups = groups;
                if let Some(text) = self.document.pending_lightroom.take()
                    && let Some(metadata) = &self.document.metadata
                {
                    match crate::edits::Start::Lightroom(text)
                        .resolve(metadata, &self.document.profiles)
                    {
                        Ok(crate::edits::Resolved {
                            recipe, warnings, ..
                        }) => {
                            self.document.edit.settle_start(recipe);
                            self.document.lightroom_notice = if warnings.is_empty() {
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
                            self.document.edit.settle_start(Recipe::with_profiles(
                                metadata,
                                &self.document.profiles,
                            ));
                            self.document.lightroom_notice =
                                format!("Lightroom edit could not be read: {e:#}");
                        }
                    }
                }
                if self.document.full().is_some() {
                    self.schedule_headless(false);
                }
                let _ = self.refresh_preset_support_core();
            }
            Event::XmpLibrary { scan, library } => {
                if self.presets.is_latest(scan) {
                    self.presets.library = library;
                    self.presets.scanned = true;
                    let _ = self.refresh_preset_support_core();
                }
            }
            Event::PresetScanFailed { scan, error } => {
                if self.presets.is_latest(scan) {
                    self.presets.scanned = true;
                    self.messages.fail(format!("Presets not read: {error}"));
                }
            }
            Event::Auto {
                id, kind, result, ..
            } if id == self.document.load_id() => {
                self.apply_auto_ready_headless(kind, result);
            }
            Event::Upright {
                id,
                generation,
                analysed,
                result,
            } if id == self.document.load_id() => {
                if self.apply_upright_ready_core(generation, &analysed, result) {
                    self.schedule_headless(false);
                }
            }
            Event::AiDenoise(update) => {
                if self.ai_denoise_update_core(*update) {
                    self.schedule_headless(false);
                }
            }
            Event::AiDenoiseStored(path) => {
                if self.ai_result_stored_core(&path) {
                    self.schedule_headless(false);
                }
            }
            Event::Embedded { id, image } if id == self.document.load_id() => {
                if self.preview.whole_surface.is_none() {
                    self.preview.embedded = Some(image);
                    self.preview.status = "Camera preview • developing RAW…".into();
                    self.preview.surface_revision = self.preview.surface_revision.wrapping_add(1);
                }
            }
            Event::Ready {
                id,
                full,
                file,
                status,
            } if id == self.document.load_id() => {
                self.document.set_image(full);
                self.document.image_file = file;
                self.document.finish_load(id);
                if !self.document.edit.save_state().is_protected() {
                    self.messages.note(status);
                }
                self.schedule_headless(false);
            }
            Event::Rendered {
                id,
                pane: Pane::After,
                preview,
                histogram,
                thumbnail,
                scope,
                stage,
                status,
                ..
            } => {
                let Some(request) = self.preview.request(id) else {
                    return;
                };
                self.preview.showing(id);
                let region_rect = match request.mode {
                    TextureMode::Region(r) => Some(r),
                    TextureMode::Whole => None,
                };
                let region = region_rect.is_some();
                if !region && !request.alt_view {
                    self.preview.histogram = *histogram;
                    self.preview.histogram_revision =
                        self.preview.histogram_revision.wrapping_add(1);
                }
                if let Some(scope_pixels) = scope
                    && !request.alt_view
                    && let Some(image) = self.document.full()
                    && let Some(recipe) = &request.recipe
                {
                    self.preview.scope_frame = Some(crate::app::develop::vectorscope::Frame::new(
                        image,
                        recipe.clone(),
                        scope_pixels,
                    ));
                }
                if region {
                    self.preview.region_surface = Some(preview);
                    self.preview.region_rect = region_rect;
                } else {
                    self.preview.whole_surface = Some(preview);
                    self.preview.embedded = None;
                }
                self.preview.failed = false;
                self.preview.mode = request.mode;
                self.preview.region_frame = request.frame;
                let straighten = request.recipe.as_ref().map(|r| r.straighten);
                if region {
                    self.preview.region_straighten = straighten;
                } else {
                    self.preview.crop = Some(request.crop);
                    self.preview.straighten = straighten;
                }
                if stage != RenderStage::Draft {
                    if request.full_size
                        && let Some(job) = self.neighbour_prefetch.take()
                    {
                        self.loader.prefetch(job);
                    }
                    self.preview.task.finish(id);
                    if id == self.preview.task.id()
                        && let Some(small) = thumbnail
                        && let (Some(library), Some(photo_id)) =
                            (&mut self.library, self.document.catalog_photo)
                    {
                        let rendered = self.document.image_file.as_ref().map(|file| {
                            match self.document.from.editable_preview() {
                                Some(copy) => crate::app::library::refusal::RenderedFrom::Copy(
                                    &copy.file, file,
                                ),
                                None => crate::app::library::refusal::RenderedFrom::Original(file),
                            }
                        });
                        library.update_edited(
                            photo_id,
                            rendered,
                            crate::app::library::previews::source::PreviewAi::Off,
                            small,
                            self.document.edit.recipe(),
                        );
                    }
                }
                self.preview.status = status;
                self.preview.surface_revision = self.preview.surface_revision.wrapping_add(1);
                self.messages.settle(Topic::Render);
            }
            Event::Histogram { id, histogram, .. } => {
                if let Some(request) = self.preview.request(id)
                    && !request.alt_view
                {
                    self.preview.histogram = *histogram;
                    self.preview.histogram_revision =
                        self.preview.histogram_revision.wrapping_add(1);
                }
            }
            Event::Failed {
                id,
                task: TaskKind::Load,
                error,
            } if id == self.document.load_id() => {
                self.document.failed = Some(error.clone());
                self.preview.status = format!("Could not open photo: {error}");
                self.messages.fail_on(Topic::Load, error);
                self.document.finish_load(id);
                self.preview.embedded = None;
                self.preview.surface_revision = self.preview.surface_revision.wrapping_add(1);
            }
            Event::Failed {
                id,
                task: TaskKind::Render(Pane::After),
                error,
            } if id == self.preview.task.id() => {
                self.preview.status = format!("Render failed: {error}");
                self.messages.fail_on(Topic::Render, error);
                self.preview.failed = true;
                if self.preview.pending.full_size
                    && let Some(job) = self.neighbour_prefetch.take()
                {
                    self.loader.prefetch(job);
                }
                self.preview.task.finish(id);
                self.preview.surface_revision = self.preview.surface_revision.wrapping_add(1);
            }
            Event::Lensfun {
                generation,
                job,
                result,
            } => {
                if let Some((level, said)) = self.lensfun.finished(generation, job, result) {
                    self.messages.say(level, said);
                }
            }
            Event::ModelInstalled(result) => {
                self.ai_denoise_model.finished(&result);
            }
            Event::ModelRemoved(_) => {
                self.ai_denoise_model.removed();
            }
            _ => {}
        }
    }

    fn handle_core_host_dialog(&mut self, id: DialogId, result: HostDialogResult) {
        let Some(purpose) = self.pending_dialogs.take(id) else {
            return;
        };
        let path = match result {
            HostDialogResult::Picked(mut paths) if !paths.is_empty() => Some(paths.remove(0)),
            _ => None,
        };
        match (purpose, path) {
            (CoreDialogPurpose::CatalogOpen, Some(path)) => {
                self.activity.finish_dialog();
                self.open_catalog_headless(path, false);
            }
            (CoreDialogPurpose::CatalogCreate, Some(path)) => {
                self.activity.finish_dialog();
                self.create_catalog_headless(path);
            }
            (CoreDialogPurpose::CatalogAddFolder(_), Some(folder)) => {
                self.activity.finish_dialog();
                self.add_folder_headless(folder);
            }
            (_, None) => {
                self.set_catalog_work(None);
                self.activity.finish_dialog();
            }
        }
    }

    /// Applies a loaded photo header to `self.document` and `self.library`.
    /// Shared by both `egui` (`Editor::header_ready`) and headless/native
    /// frontends so catalog edit/history/snapshot loading has one owner.
    pub fn apply_header_core(&mut self, header: LoadedHeader) {
        let LoadedHeader {
            path: p,
            from,
            file,
            metadata: m,
            recipe: r,
            export: ex,
            status,
            ..
        } = header;
        // Opened from its original, the Library learns which file it is now: a
        // copy built from another file goes out of date.
        if from.editable_preview().is_none()
            && let (Some(l), Some(photo), Some(now)) =
                (&mut self.library, self.document.catalog_photo, &file)
        {
            l.note_original(photo, now);
        }
        self.document.file = file;
        self.document.from = from;
        self.document.metadata = Some(m);
        self.messages.settle(Topic::Save);
        self.messages.note(status);
        self.document.export = ex;
        let opening = if let (Some(l), Some(photo)) = (&self.library, self.document.catalog_photo) {
            self.document.lightroom_history = l
                .session
                .catalog()
                .lightroom_history(photo)
                .unwrap_or_default();
            self.document.snapshots.list = l.session.catalog().snapshots(photo).unwrap_or_default();
            // The edit as the catalog stores it, read once: the Lightroom settings
            // applied below are the ones read with it.
            let start = l
                .session
                .catalog()
                .edit_record(photo)
                .map_err(|e| anyhow::anyhow!("{e:#}"))
                .and_then(|r| {
                    crate::edits::Start::capture(
                        &r,
                        self.document.original(&p),
                        self.raw_defaults().clone(),
                    )
                });
            match start {
                Ok(crate::edits::Start::Saved(saved)) => {
                    self.document.origin = EditOrigin::Saved;
                    self.document.export = saved.export;
                    Opening {
                        recipe: saved.recipe,
                        stored: Stored::Edit(l.session.catalog().load_history(photo)),
                    }
                }
                Ok(start) => {
                    // No RAWmakase edit yet: start from the Lightroom edit, as
                    // Lightroom shows it, once camera profiles are known. Without
                    // one, the raw defaults the photo opened with stay.
                    self.document.pending_lightroom = match start {
                        crate::edits::Start::Lightroom(text) => Some(text),
                        _ => None,
                    };
                    if self.document.pending_lightroom.is_some() {
                        self.document.origin = EditOrigin::Lightroom;
                    }
                    self.document.export = ExportOptions::default();
                    Opening {
                        recipe: r,
                        stored: Stored::Nothing,
                    }
                }
                Err(e) => {
                    // Unreadable is not unedited: it must not follow the defaults.
                    self.document.origin = EditOrigin::Saved;
                    Opening {
                        recipe: r,
                        stored: Stored::Unreadable(e.to_string()),
                    }
                }
            }
        } else {
            Opening {
                recipe: r,
                stored: Stored::Nothing,
            }
        };
        self.document.lightroom_notice = self.document.edit.open(opening).unwrap_or_default();
        self.document.path = Some(p);
    }

    fn handle_headless_header(&mut self, header: LoadedHeader) {
        self.apply_header_core(header);
        let _ = Orientation::of(self.document.edit.recipe());
        self.remember_place_core();
        let _ = self.save_session_core();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_queue_accepts_final_stage_after_fast_stage_for_same_id() {
        let mut preview = PreviewCoordinator::default();
        let (id1, _) = preview.start(false, Pending::default());
        assert!(preview.request(id1).is_some());

        // Fast stage lands and is shown for id1.
        preview.showing(id1);

        // Final stage for the SAME render id1 must still be accepted, not rejected as stale.
        assert!(
            preview.request(id1).is_some(),
            "Final stage for the currently shown render id must not be dropped"
        );

        // Supersede id1 with id2 while id1 is running (edit of same view).
        let (id2, _) = preview.start(true, Pending::default());
        assert_ne!(id1, id2);
        // Both id1 (same as shown) and id2 (current) are valid until id2 lands.
        assert!(preview.request(id1).is_some());
        assert!(preview.request(id2).is_some());

        // Once id2 is shown, older id1 must be rejected and evicted from overtaken.
        preview.showing(id2);
        assert!(preview.request(id1).is_none());
        assert!(preview.request(id2).is_some());

        // After document clear, stale ids are rejected by task.counts(id).
        preview.clear_document();
        assert!(preview.request(id2).is_none());
    }

    #[test]
    fn open_catalog_photo_headless_refuses_missing_photo_and_stays_in_library() {
        let dir = tempfile::tempdir().unwrap();
        let photos_dir = dir.path().join("photos");
        std::fs::create_dir_all(&photos_dir).unwrap();
        let photo_path = photos_dir.join("missing_test.png");
        image::RgbImage::from_pixel(32, 24, image::Rgb([120, 140, 180]))
            .save(&photo_path)
            .unwrap();

        let catalog_path = dir.path().join("test.rawmakase");
        let mut catalog = crate::catalog_environment::catalogs()
            .create(&catalog_path)
            .unwrap();
        catalog
            .import_folder(
                &photos_dir,
                &crate::catalog_session::new_photo_defaults(),
                &[],
            )
            .unwrap();
        let photo_id = catalog.photos().unwrap()[0].id;
        drop(catalog);

        // Delete the original file so opening it must be refused via `develop_from`.
        std::fs::remove_file(&photo_path).unwrap();

        let mut boot = AppCore::bootstrap(crate::app::core::BootstrapConfig {
            wake: Arc::new(|| {}),
            now: std::time::Instant::now(),
            dialog_runner: Arc::new(|_, _, done| done(HostDialogResult::Cancelled)),
            session: crate::app::preferences::session::Session::default(),
            session_file: None,
            backend: crate::app::worker::RenderBackend::Cpu,
            libraries: crate::libraries::Libraries::default(),
            launch: None,
            onboarding_shown: false,
        });
        let session =
            crate::catalog_session::CatalogSession::open(&CatalogLocation::File(catalog_path))
                .unwrap();
        let library = boot.core.install_ready_catalog(ReadyCatalog::new(session));
        boot.core.replace_library_core(library);
        boot.core.module = Module::Library;

        assert!(
            !boot.core.open_catalog_photo_headless(photo_id),
            "missing catalog photo without an editable preview must refuse Develop"
        );
        assert_eq!(
            boot.core.module,
            Module::Library,
            "refusing a missing photo must keep the user in Library"
        );
        assert!(
            boot.core.messages.line().contains("can't be opened"),
            "warning must explain why the photo could not be opened, got: {:?}",
            boot.core.messages.line()
        );
    }

    #[test]
    fn open_catalog_photo_headless_opens_existing_dng_and_renders() {
        let dng_src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus/charts/synthetic-d65.dng");
        assert!(dng_src.is_file(), "synthetic DNG fixture must exist");

        let dir = tempfile::tempdir().unwrap();
        let photos_dir = dir.path().join("photos");
        std::fs::create_dir_all(&photos_dir).unwrap();
        let dng_dst = photos_dir.join("synthetic-d65.dng");
        std::fs::copy(&dng_src, &dng_dst).unwrap();

        let catalog_path = dir.path().join("dng.rawmakase");
        let mut catalog = crate::catalog_environment::catalogs()
            .create(&catalog_path)
            .unwrap();
        catalog
            .import_folder(
                &photos_dir,
                &crate::catalog_session::new_photo_defaults(),
                &[],
            )
            .unwrap();
        let photo_id = catalog.photos().unwrap()[0].id;
        drop(catalog);

        let mut boot = AppCore::bootstrap(crate::app::core::BootstrapConfig {
            wake: Arc::new(|| {}),
            now: std::time::Instant::now(),
            dialog_runner: Arc::new(|_, _, done| done(HostDialogResult::Cancelled)),
            session: crate::app::preferences::session::Session::default(),
            session_file: None,
            backend: crate::app::worker::RenderBackend::Cpu,
            libraries: crate::libraries::Libraries::default(),
            launch: None,
            onboarding_shown: false,
        });
        let session =
            crate::catalog_session::CatalogSession::open(&CatalogLocation::File(catalog_path))
                .unwrap();
        let library = boot.core.install_ready_catalog(ReadyCatalog::new(session));
        boot.core.replace_library_core(library);
        boot.core.module = Module::Library;

        assert!(boot.core.open_catalog_photo_headless(photo_id));
        assert_eq!(boot.core.module, Module::Develop);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            boot.core.drain_and_handle_headless_events();
            if boot.core.document.full().is_some() && boot.core.preview.whole_surface.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(
            boot.core.document.failed.is_none(),
            "synthetic DNG must not fail to load: {:?}",
            boot.core.document.failed
        );
        assert!(
            boot.core.document.full().is_some(),
            "synthetic DNG must finish decoding"
        );
        assert!(
            boot.core.preview.whole_surface.is_some(),
            "synthetic DNG must produce a rendered preview surface"
        );
    }
}
