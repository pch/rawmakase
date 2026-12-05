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
use crate::app::library::refusal::Refusal;
use crate::app::shell::host::{DialogId, DialogOrigin, FileFilter, HostDialogResult, HostRequest};
use crate::app::shell::messages_state::Topic;
use crate::app::shell::undo_core::UndoStepOutcome;
use crate::app::task::Task;
use crate::app::view::zoom::Zoom;
use crate::app::worker::{
    Event, LoadJob, LoadedHeader, OpenedFrom, Overlay, Pane, PreviewSurface, RenderJob,
    RenderStage, TaskKind,
};
use crate::catalog::{CatalogLocation, PhotoId};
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
    pub(crate) crop: Option<[f32; 4]>,
    pub(crate) straighten: Option<f32>,
    pub(crate) region_straighten: Option<f32>,
    pub histogram: Histogram,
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
            crop: None,
            straighten: None,
            region_straighten: None,
            histogram: Histogram::EMPTY,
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

impl PreviewCoordinator {
    /// Clears document-specific render state and drops leased GPU textures so
    /// pooled slots return promptly to the compute renderer.
    pub fn clear_document(&mut self) {
        self.task.invalidate();
        self.overtaken.clear();
        self.shown = 0;
        self.last_view = None;
        self.last_region = None;
        self.last_hdr = None;
        self.mode = TextureMode::Whole;
        self.region_frame = [1, 1];
        self.crop = None;
        self.straighten = None;
        self.region_straighten = None;
        self.histogram = Histogram::EMPTY;
        self.status.clear();
        self.failed = false;
        self.whole_surface = None;
        self.region_surface = None;
        self.embedded = None;
        self.surface_revision = self.surface_revision.wrapping_add(1);
    }

    pub(crate) fn start(&mut self, let_finish: bool, pending: Pending) -> (u64, Arc<AtomicBool>) {
        if let_finish && self.task.is_running() {
            let old = std::mem::replace(&mut self.pending, pending);
            self.overtaken.push_back((self.task.id(), old));
            self.task.supersede()
        } else {
            self.overtaken.clear();
            self.pending = pending;
            self.task.start()
        }
    }

    pub(crate) fn replaced(&mut self, id: u64) {
        self.overtaken.retain(|(queued, _)| *queued != id);
    }

    pub(crate) fn request(&self, id: u64) -> Option<Pending> {
        if id <= self.shown {
            return None;
        }
        if id == self.task.id() {
            Some(self.pending.clone())
        } else {
            self.overtaken
                .iter()
                .find(|(queued, _)| *queued == id)
                .map(|(_, pending)| pending.clone())
        }
    }

    pub(crate) fn showing(&mut self, id: u64) {
        self.shown = id;
        self.overtaken.retain(|(queued, _)| *queued > id);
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

    /// Opens an existing catalog (or creates it if `create` is true) on a
    /// background worker, delivering [`Event::CatalogReady`].
    pub fn open_catalog_headless(&mut self, path: PathBuf, create: bool) {
        if !self.flush_headless() || !self.activity.begin_dialog() {
            return;
        }
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.set_catalog_work(Some(format!(
            "Opening {}…",
            path.file_name().unwrap_or_default().to_string_lossy()
        )));
        crate::app::task::spawn(
            tx,
            wake.clone(),
            move |tx| {
                let result = (|| -> anyhow::Result<ReadyCatalog> {
                    let location = CatalogLocation::File(path.clone());
                    if create && !path.exists() {
                        crate::catalog_environment::catalogs()
                            .create(&path)?
                            .add_default_smart_collections()?;
                    }
                    let opened = crate::catalog_session::CatalogSession::open(&location)?;
                    Ok(ReadyCatalog::new(opened))
                })();
                let event = match result {
                    Ok(ready) => Event::CatalogReady(Ok(Box::new(ready))),
                    Err(e) => Event::CatalogReady(Err(format!("{e:#}"))),
                };
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }

    /// Creates a new catalog at `path` on a background worker and opens it.
    pub fn create_catalog_headless(&mut self, path: PathBuf) {
        if !self.flush_headless() || !self.activity.begin_dialog() {
            return;
        }
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.set_catalog_work(Some(format!(
            "Creating {}…",
            path.file_name().unwrap_or_default().to_string_lossy()
        )));
        crate::app::task::spawn(
            tx,
            wake,
            move |tx| {
                let result = (|| -> anyhow::Result<ReadyCatalog> {
                    crate::catalog_environment::catalogs()
                        .create(&path)?
                        .add_default_smart_collections()?;
                    let location = CatalogLocation::File(path);
                    let opened = crate::catalog_session::CatalogSession::open(&location)?;
                    Ok(ReadyCatalog::new(opened))
                })();
                let event = match result {
                    Ok(ready) => Event::CatalogReady(Ok(Box::new(ready))),
                    Err(e) => Event::CatalogReady(Err(format!("{e:#}"))),
                };
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }

    /// Imports `folder` into the open catalog under `FolderChange` activity so
    /// the close guard waits for it cleanly.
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
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.set_catalog_work(Some(format!(
            "Adding {}…",
            folder.file_name().unwrap_or_default().to_string_lossy()
        )));
        crate::app::task::spawn(
            tx,
            wake,
            move |tx| {
                let result = (|| -> anyhow::Result<ReadyCatalog> {
                    let mut cat = crate::catalog_environment::catalogs().open(&current)?;
                    let _ = cat.import_folder(
                        &folder,
                        &crate::catalog_session::new_photo_defaults(),
                        &[],
                    )?;
                    drop(cat);
                    let opened = crate::catalog_session::CatalogSession::open(&current)?;
                    Ok(ReadyCatalog::new(opened))
                })();
                let event = match result {
                    Ok(ready) => Event::CatalogReady(Ok(Box::new(ready))),
                    Err(e) => Event::CatalogReady(Err(format!("{e:#}"))),
                };
                let _ = tx.send(event);
            },
            |tx, error| {
                let _ = tx.send(Event::CatalogReady(Err(error)));
            },
        );
    }

    /// Synchronously flushes any dirty Develop edit in a headless frontend.
    pub fn flush_headless(&mut self) -> bool {
        if self.activity.holds_catalog_writes() {
            return false;
        }
        if let Some(completion) = self.autosave.wait() {
            self.background_saved_core(completion);
        }
        self.finish_gesture_core();
        let job = match self.start_save_core() {
            None => return true,
            Some(Err(())) => return false,
            Some(Ok(job)) => job,
        };
        let (to, edit) = (&job.to, &job.edit);
        let Some(l) = &mut self.library else {
            return false;
        };
        let saved = l
            .session
            .save_edit(
                to.photo,
                crate::edits::Original {
                    path: &to.raw,
                    recorded: to.recorded.as_ref(),
                },
                &to.source,
                &edit.recipe,
                &job.export,
                edit.history_update(),
            )
            .map(|()| l.session.catalog().location().clone())
            .map_err(|e| e.to_string());
        let result = saved.as_ref().map(|_| ()).map_err(Clone::clone);
        self.document.edit.finish_save(edit.ticket, result);
        match saved {
            Ok(p) => {
                self.saved_to_core(&p);
                true
            }
            Err(e) => {
                self.messages
                    .fail_on(Topic::Save, format!("Edits not saved: {e}"));
                false
            }
        }
    }

    /// Opens catalog photo `id` in Develop headlessly and switches `self.module`
    /// to [`Module::Develop`].
    pub fn open_catalog_photo_headless(&mut self, id: PhotoId) -> bool {
        let Some(path) = self
            .library
            .as_ref()
            .and_then(|l| l.photo(id))
            .map(|p| p.path.clone())
        else {
            return false;
        };
        if let Some(l) = self.library.as_mut() {
            l.select(Some(id));
        }
        if self.load_raw_headless(path, Some(id)) {
            self.module = Module::Develop;
            true
        } else {
            false
        }
    }

    /// Starts loading `path` into `self.document` headlessly without `egui`.
    pub fn load_raw_headless(&mut self, path: PathBuf, photo: Option<PhotoId>) -> bool {
        if self.activity.is_busy() {
            return false;
        }
        if !self.flush_headless() {
            return false;
        }
        let from = match photo {
            Some(id) if !path.is_file() => {
                let chosen = self
                    .library
                    .as_ref()
                    .and_then(|l| l.photo(id).map(|p| (l, p)))
                    .filter(|(_, p)| p.path == path)
                    .map(|(l, p)| l.develop_from(p, false));
                match chosen {
                    Some(Ok(from)) => from,
                    Some(Err(refusal @ Refusal::Copy(_))) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        self.messages
                            .warn(format!("{name} can't be opened: {}", refusal.detail()));
                        return false;
                    }
                    _ => OpenedFrom::Original,
                }
            }
            _ => OpenedFrom::Original,
        };
        let ahead = photo.and_then(|id| {
            let library = self.library.as_ref()?;
            let next = library.navigate(id, 1).filter(|n| *n != id)?;
            let p = library.photo(next)?;
            p.path.is_file().then(|| p.path.clone())
        });
        self.neighbour_prefetch.open(ahead, self.session.demosaic);
        self.clear_gesture_holds();
        let (id, cancel) = self.document.open(photo);
        self.preview.clear_document();
        self.presets.clear_document();
        self.looks.clear_document();
        self.messages.settle(Topic::Load);
        self.messages.settle(Topic::Render);
        let text = if from.editable_preview().is_some() {
            "Reading editable preview…"
        } else if crate::storage::is_raw(&path) {
            "Reading RAW…"
        } else {
            "Reading photo…"
        };
        self.messages.note(text);
        self.loader.submit(LoadJob {
            id,
            path,
            from,
            copies: self.copies().clone(),
            cancel,
            defaults: self.raw_defaults().clone(),
            demosaic: self.session.demosaic,
        });
        true
    }

    /// Updates viewport logical/pixel size for headless Develop rendering and
    /// schedules a re-render if an image is open and fit edge grew.
    pub fn set_viewport_size_headless(&mut self, width: f32, height: f32) {
        let next = [width.max(1.0), height.max(1.0)];
        if (self.preview.viewport_size[0] - next[0]).abs() < 1.0
            && (self.preview.viewport_size[1] - next[1]).abs() < 1.0
        {
            return;
        }
        self.preview.viewport_size = next;
        if self.module == Module::Develop && self.document.full().is_some() {
            self.schedule_headless(false);
        }
    }

    /// Updates tracked display HDR headroom and potential headroom (`docs/hdr.md`).
    /// Re-schedules rendering when the HDR master becomes due/undue or headroom
    /// shifts by at least a tenth of a stop.
    pub fn set_hdr_display_headless(&mut self, current: f32, potential: f32) {
        self.preview.hdr_headroom = current.max(1.0);
        self.preview.hdr_potential = potential.max(1.0);
        if self.module != Module::Develop || self.document.full().is_none() {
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
        let mut recipe = self.document.edit.recipe().clone();
        if !recipe.panels.all_on() {
            recipe = recipe.as_rendered().into_owned();
        }
        let geometry = Geometry::new(&image, &recipe, 0);
        let max_edge = (self.preview.viewport_size[0]
            .max(self.preview.viewport_size[1])
            .ceil() as u32)
            .clamp(256, 4096);
        let region = None;
        self.preview.last_region = region;
        self.preview.last_fit_edge = max_edge;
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
        let (id, cancel) = self.preview.start(
            let_finish,
            Pending {
                full_size: !image.fast,
                recipe: Some(recipe.clone()),
                mode: TextureMode::Whole,
                frame: [geometry.width, geometry.height],
                crop: geometry.crop(),
                ai: RenderedAi::None,
                alt_view: false,
            },
        );
        let thumbnail = self.library.is_some() && self.document.catalog_photo.is_some();
        let replaced = self.renderer.submit(RenderJob {
            pane: Pane::After,
            max_edge,
            cancel,
            id,
            image,
            recipe,
            region,
            monitor: self.preview.monitor_profile.clone(),
            clipping: Default::default(),
            navigator: false,
            thumbnail,
            samples: false,
            scope: false,
            overlay: Overlay::None,
            ai: None,
            hdr,
            measure_crop: None,
        });
        if let Some(replaced) = replaced {
            self.preview.replaced(replaced);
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
                stage,
                status,
                ..
            } => {
                let Some(request) = self.preview.request(id) else {
                    return;
                };
                self.preview.showing(id);
                let region = matches!(request.mode, TextureMode::Region(_));
                if !region && !request.alt_view {
                    self.preview.histogram = *histogram;
                }
                if region {
                    self.preview.region_surface = Some(preview);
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
                }
            }
            Event::Failed {
                id,
                task: TaskKind::Load,
                error,
            } if id == self.document.load_id() => {
                self.document.failed = Some(error.clone());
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

    fn handle_headless_header(&mut self, header: LoadedHeader) {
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
        let _ = Orientation::of(self.document.edit.recipe());
        self.remember_place_core();
        let _ = self.save_session_core();
    }
}
