//! Desktop composition and presentation, built on the crate's domain APIs.
//!
//! `Editor` coordinates the workspace; `state` separates the document, preview,
//! viewport and preset browser. `workflow` starts operations, `events` accepts
//! worker results, and `workspace` composes each frame. Task cancellation, history,
//! foreground activity and save policy have their own modules.
//!
//! File formats, persistence and pixel processing belong in the domain modules.
//! See `docs/code-map.md` for panel, library and worker implementation locations.
use crate::app::ui::design::{Tone, button, space, text};
use crate::app::worker::Event;
use crate::catalog::{CatalogLocation, PhotoId};
#[cfg(test)]
pub(in crate::app) use crate::edit_session::save_state;
#[cfg(test)]
use crate::model::recipe::Recipe;
use eframe::egui::{self, Vec2};
use std::{path::PathBuf, sync::mpsc};

pub(crate) struct Editor {
    /// UI-free desktop core state and infrastructure.
    pub(in crate::app) core: Box<core::AppCore>,
    #[cfg(target_os = "macos")]
    native_menu: bool,
    /// The key map's commands chosen from the menu, run by the next frame's
    /// keys ([`crate::app::shell::frame_keys::FrameKeys::choose`]).
    #[cfg(any(target_os = "macos", test))]
    menu_commands: Vec<&'static str>,
    /// Menu items chosen after a key map command's, for the frames after its
    /// ([`Editor::menu_actions`]).
    #[cfg(any(target_os = "macos", test))]
    menu_later: Vec<crate::platform::menu::Action>,
    view: Box<ViewState>,
    preview: Box<PreviewState>,
    context: egui::Context,
    /// Continuations for in-flight [`crate::app::shell::host::HostRequest`] dialogs.
    pending_dialogs: crate::app::shell::dialogs::PendingDialogs,
    /// What waits for the next catalog: the launch place, a photo from outside.
    waiting: crate::app::catalog::Waiting,
    /// `egui`-side Library UI state paired with `self.core.library`.
    library_ui: Option<Box<crate::app::library::LibraryUi>>,
    /// Develop's Reference View.
    reference: crate::app::develop::reference::ReferenceView,
    /// Tracks which immediate-mode egui panels/views drew during the current
    /// frame so hidden views trigger explicit visibility transitions on `AppCore`.
    egui_views: EguiFrameViews,
    /// GPU texture cache synced with `self.core.preset_thumbnails`.
    preset_thumbnail_textures: crate::app::presets::thumbnail_textures::ThumbnailTextures,
    /// GPU texture cache synced with `self.core.look_thumbnails`.
    look_thumbnail_textures: crate::app::presets::thumbnail_textures::ThumbnailTextures,
    /// `egui-wgpu` presentation adapter mapping GPU texture leases and CPU HDR
    /// frames to native `egui::TextureId`s.
    presentation: crate::app::shell::presentation::Presentation,
    /// Reads the window's display's HDR headroom.
    headroom: crate::app::shell::display::HeadroomReader,
    #[cfg(target_os = "linux")]
    tablet: Option<crate::window_platform::tablet::Tablet>,
    /// Auto Sync's steps waiting to go to the other selected photos, and its batch.
    auto_sync: crate::app::develop::auto_sync::AutoSync,
    /// The Sync Scope popover.
    sync_scope: crate::app::develop::sync_scope::SyncScope,
    /// The open photo's History steps the running batch joins into one Undo
    /// with what it writes: a Paste's step, made before the batch pastes the
    /// other selected photos.
    batch_joins: Vec<u64>,
    /// UI-thread half of automatic AI mask generation for the running Sync/Paste
    /// batch, forwarding `mask.generate` requests to the extension host.
    batch_masks: Option<crate::app::library::sync::BatchMaskHost>,
    /// The Point Curve menu's saved curves and its Save window.
    curves: crate::app::develop::panels::curve_menu::CurveMenu,
    /// Manage Profiles, while it is open.
    profile_manager: Option<crate::app::presets::profile_manager::ProfileManager>,
    /// Reopening it maximized, until the window manager has done so.
    restoring_maximized: crate::app::shell::workspace::RestoreMaximized,
    onboarding: crate::app::catalog::onboarding::Onboarding,
    preferences: preferences::Preferences,
    /// Report an Issue…: its dialog and the system probe.
    report_issue: crate::app::shell::report_issue::ReportIssue,
    themes: crate::app::ui::theme::Themes,
    ui_scale: UiScale,
    exports: export::Exports,
    /// The window's main area this frame (grid, photo or setup), which files
    /// dragged over the window are dropped into.
    drop_area: Option<egui::Rect>,
    /// Transient `egui` layout/popover state for `self.core.messages`.
    messages_ui: crate::app::shell::messages::MessagesUi,
    /// Preferences > General's Map, as typed.
    map: crate::app::library::map::Settings,
    /// The dialog blocking the editor, if one is open.
    modal: Option<Modal>,
    /// Select Subject and Select Background: the running selection, the selection
    /// model's install and what the drawer asks.
    selection: crate::app::develop::tools::subject_mask::Selection,
    /// Experimental AI Remove's request, one at a time.
    ai_remove: crate::app::develop::tools::ai_remove::AiRemove,
    /// Synchronize Folder: the scan under way or the plan waiting for review.
    folder_sync: crate::app::catalog::folder_sync::FolderSync,
    /// The file operation under way, from its plan to its outcome.
    file_ops: file_ops::FileOps,
    /// Merge to HDR's window, its merge and the DNG on its way into the catalog.
    merge_hdr: merge_hdr::MergeHdr,
    /// Merge to Panorama's window, its solve, its stitch and the DNG on its
    /// way into the catalog.
    merge_pano: merge_pano::MergePano,
    /// Edit In: the external editors, and the files on their way to them.
    edit_in: edit_in::EditIn,
    /// Preferences > Extensions.
    extension_page: crate::app::extensions::Page,
    /// A command collecting its viewer input on the photo.
    command_input: Option<crate::app::extensions::command_input::Collecting>,
    /// Runs on a proposal's worker before its work, for a test to hold it
    /// there or make it panic.
    #[cfg(test)]
    proposal_hook: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Runs on a read's worker before its work, as `proposal_hook` does.
    #[cfg(test)]
    read_hook: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Runs on a source report's worker once its files are read, right
    /// before it passes its write gate, as `proposal_hook` does.
    #[cfg(test)]
    report_hook: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Rollback target for a photo opened into Develop: if the loader refuses
    /// it off the UI thread (offline, unusable copy, or unsupported raster
    /// format), Develop either returns to the Library or restores the previous
    /// open Develop photo with the refusal warning.
    open_rollback: Option<OpenRollback>,
    /// Active arrow-key step in Develop waiting on an off-UI-thread load check;
    /// if the candidate is refused, stepping advances to the next photo or
    /// restores the origin photo when no editable photos follow.
    pending_step: Option<PendingStep>,
    /// Photos left while their background autosave was still in flight,
    /// waiting for the catalog write to settle before refreshing Standard
    /// previews.
    pub(in crate::app) deferred_left_photos: std::collections::HashMap<
        (crate::catalog::CatalogLocation, crate::catalog::PhotoId),
        DeferredLeftPhoto,
    >,
    /// Reference View load was deferred because the reference photo had a
    /// background autosave in flight; re-triggered once that save finishes.
    pub(in crate::app) deferred_reference: bool,
    /// One-shot background startup garbage collection for the decode, AI
    /// Denoise and Camera Look disk caches.
    pub(in crate::app) cache_gc: CacheGc,
    /// A test editor's own empty models folder, kept for the editor's life and
    /// handed to `core.ai_denoise_model`, so a test neither sees nor changes this
    /// computer's installed model.
    #[cfg(test)]
    test_models: Option<tempfile::TempDir>,
}
/// One-shot background startup cache garbage collector, cancelled and joined
/// under the shared exit deadline.
#[derive(Default)]
pub(in crate::app) struct CacheGc {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl CacheGc {
    pub(in crate::app) fn start(
        libraries: crate::libraries::Libraries,
        ai_key_is_current: fn(&str, &str) -> bool,
    ) -> Self {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&cancel);
        let thread = std::thread::Builder::new()
            .name("cache-gc".into())
            .spawn(move || {
                crate::raw::lower_thread_priority();
                libraries.collect_cache_garbage_with(
                    Some(ai_key_is_current),
                    Some(crate::ai_upscale::is_current_cache_key),
                    rawmakase_cancel::Cancel::new(&flag),
                );
            })
            .ok();
        Self { cancel, thread }
    }
    pub(in crate::app) fn cancel(&self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    pub(in crate::app) fn stop(&mut self) -> task::Stopping {
        self.cancel();
        task::Stopping::new(self.thread.take())
    }
}
impl Drop for CacheGc {
    fn drop(&mut self) {
        self.cancel();
    }
}
/// Where to return if a photo being opened into Develop is refused off the UI
/// thread before it finishes loading.
pub(in crate::app) struct OpenRollback {
    pub(in crate::app) load_id: u64,
    pub(in crate::app) target: RollbackTarget,
}
/// Rollback destination for [`OpenRollback`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum RollbackTarget {
    /// Opened from Library into Develop: close the refused document and return
    /// to the Library.
    Library,
    /// Opened another photo while in Develop (for example from the filmstrip
    /// or metadata auto-advance): reopen the previous Develop photo unless the
    /// user already switched to the Library.
    DevelopPhoto(crate::catalog::PhotoId),
}
/// State of an interactive Develop arrow-key step (`Editor::navigate`) whose
/// candidate photo is being verified asynchronously by the loader worker.
pub(in crate::app) struct PendingStep {
    pub(in crate::app) origin: RollbackTarget,
    pub(in crate::app) direction: i32,
    pub(in crate::app) current: crate::catalog::PhotoId,
    pub(in crate::app) load_id: u64,
    pub(in crate::app) first_refusal: Option<(String, crate::app::library::Refusal)>,
    /// A Shift step's change to the selection, followed to the photo the step
    /// settles on.
    pub(in crate::app) shift: Option<ShiftStep>,
}
/// Departed-photo preview refresh held until the photo's in-flight background
/// autosave finishes writing to the catalog.
pub(in crate::app) struct DeferredLeftPhoto {
    pub(in crate::app) opened_identity: Option<String>,
    pub(in crate::app) develop: bool,
}
/// What a Shift step in Develop did to the selection, so that a refused photo
/// moves the range on, or the step going back puts the selection back.
#[derive(Clone)]
pub(in crate::app) struct ShiftStep {
    /// Where the range starts.
    pub(in crate::app) anchor: crate::catalog::PhotoId,
    /// The selection before the step.
    pub(in crate::app) before: rawmakase_app::app::library::selection_state::Selection,
    /// The selection the step made: while it is still the selection, nothing
    /// else has chosen the photos since.
    pub(in crate::app) after: rawmakase_app::app::library::selection_state::Selection,
}
/// Immediate-mode `egui` frame bookkeeping: records which Develop views and
/// panels actually rendered during `Editor::draw` so hidden views trigger
/// explicit `set_*_shown(false)` / `end_*` transitions rather than relying on
/// CPU-side frame sweeps inside [`core::AppCore`].
#[derive(Default)]
pub(in crate::app) struct EguiFrameViews {
    pub(in crate::app) peek: bool,
    pub(in crate::app) before_peek: bool,
    pub(in crate::app) histogram: bool,
    pub(in crate::app) detail: bool,
    pub(in crate::app) mask_panel: bool,
    pub(in crate::app) mask_adjustments: bool,
    /// Chosen before either the drawer or the canvas draws the list.
    pub(in crate::app) floating_masks: bool,
    pub(in crate::app) mask_overlay: bool,
    pub(in crate::app) vectorscope: bool,
    pub(in crate::app) reference_scope: bool,
    pub(in crate::app) preset_thumbnails: bool,
    pub(in crate::app) look_thumbnails: bool,
    pub(in crate::app) look_menu: bool,
    pub(in crate::app) curve_histogram: bool,
    pub(in crate::app) hdr_slots: [bool; crate::app::develop::hdr_preview::SLOTS],
}

impl Editor {
    /// The user's Desktop and Pictures folders as they are now, for an export
    /// to `destination`: asked at each use, so a folder moved while the app
    /// runs (a OneDrive backup, an edited user-dirs.dirs) is followed, and
    /// only for those two destinations, so the Export dialog's every frame
    /// asks the system nothing otherwise.
    pub(crate) fn user_folders(
        destination: crate::export_settings::Destination,
    ) -> crate::export_settings::UserFolders {
        use crate::export_settings::Destination::{Desktop, Folder, Pictures, SameFolder};
        match destination {
            Desktop | Pictures => crate::environment::user_folders(),
            SameFolder | Folder => Default::default(),
        }
    }
    /// The saved watermarks, the data folder's, and their fonts.
    pub(in crate::app) fn watermarks(&self) -> crate::watermark::Watermarks {
        self.core.watermarks()
    }
    /// Ensures `self.library_ui` matches `self.core.library` (resetting when
    /// the catalog closes or a new catalog opens) and drains deferred UI
    /// invalidation signals from [`library::LibraryCore`].
    pub(in crate::app) fn sync_library_ui(&mut self) {
        let Some((instance_id, wake)) = self
            .core
            .library
            .as_ref()
            .map(|core| (core.instance_id, core.wake.clone()))
        else {
            self.library_ui = None;
            return;
        };
        let needs_new = self
            .library_ui
            .as_ref()
            .is_none_or(|ui| ui.instance_id != instance_id);
        if needs_new {
            self.library_ui = Some(Box::new(library::LibraryUi::new(
                instance_id,
                wake,
                &self.core.libraries,
                self.core.keyword_sets(),
            )));
        }
        if let (Some(core), Some(ui)) = (
            self.core.library.as_deref_mut(),
            self.library_ui.as_deref_mut(),
        ) {
            ui.sync(core);
        }
    }
    /// Returns a combined mutable view of `self.core.library` and
    /// `self.library_ui`, synchronizing deferred signals first.
    pub(in crate::app) fn library_host(&mut self) -> Option<library::LibraryView<'_>> {
        self.sync_library_ui();
        let core = self.core.library.as_deref_mut()?;
        let ui = self.library_ui.as_deref_mut()?;
        Some(library::LibraryHost { core, ui })
    }
    /// Returns a combined read-only view of `self.core.library` and
    /// `self.library_ui` when both are initialized and match.
    pub(in crate::app) fn library_host_ref(
        &self,
    ) -> Option<library::LibraryHost<&library::LibraryCore, &library::LibraryUi>> {
        let core = self.core.library.as_deref()?;
        let ui = self
            .library_ui
            .as_deref()
            .filter(|ui| ui.instance_id == core.instance_id)?;
        Some(library::LibraryHost { core, ui })
    }
    /// Installs a standalone test `Library` (core + UI) onto `Editor`.
    #[cfg(test)]
    pub(in crate::app) fn set_library(&mut self, library: library::Library) {
        self.core.library = Some(library.core);
        self.library_ui = Some(library.ui);
        self.sync_library_ui();
    }
    /// Removes the combined `Library` (core + UI) from `Editor`, for tests.
    #[cfg(test)]
    pub(in crate::app) fn take_library(&mut self) -> Option<library::Library> {
        self.sync_library_ui();
        Some(library::LibraryHost {
            core: self.core.library.take()?,
            ui: self.library_ui.take()?,
        })
    }
}
impl Editor {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        paths: Vec<PathBuf>,
        session: crate::app::preferences::session::Session,
        launch: crate::updates::Launch,
        libraries: crate::libraries::Libraries,
    ) -> Self {
        // The desktop's hinting and antialiasing, read once (a D-Bus call on
        // Linux) and applied to the fonts here and to the visuals below.
        let text = fastframe_text::detect();
        if let Some(render_state) = &cc.wgpu_render_state {
            survive_surface_errors(&render_state.device);
        }
        install_fonts(&cc.egui_ctx, &text);
        crate::app::ui::icons::install(&cc.egui_ctx);
        library::remember_drives_in(crate::environment::data_dir().join("drives.json"));
        let render_backend = match &cc.wgpu_render_state {
            Some(state) => {
                // On macOS Metal, open a second `wgpu::Device` + `MTLCommandQueue` on the
                // same `MTLDevice` so the Develop preview worker does not contend on
                // `egui-wgpu`'s device locks (`snatchable_lock` / `command_indices`) or
                // queue behind 120 Hz full-window UI presents, while still sharing presented
                // `MTLTexture`s zero-copy (`Presentation`).
                #[cfg(target_os = "macos")]
                let dedicated = (state.adapter.get_info().backend == wgpu::Backend::Metal)
                    .then(|| {
                        crate::develop::gpu::request_compute_device(
                            &state.adapter,
                            "RAWmakase preview compute",
                        )
                        .ok()
                    })
                    .flatten();
                #[cfg(not(target_os = "macos"))]
                let dedicated: Option<(wgpu::Device, wgpu::Queue)> = None;
                match dedicated {
                    Some((device, queue)) => {
                        worker::RenderBackend::GpuShared(Box::new(worker::SharedGpuDevice {
                            device,
                            queue,
                            adapter: state.adapter.get_info(),
                            shared_with_surface: false,
                        }))
                    }
                    None => worker::RenderBackend::GpuShared(Box::new(worker::SharedGpuDevice {
                        device: state.device.clone(),
                        queue: state.queue.clone(),
                        adapter: state.adapter.get_info(),
                        shared_with_surface: true,
                    })),
                }
            }
            None => worker::RenderBackend::GpuDedicated {
                present_leases: false,
            },
        };
        let mut editor = Self::with_backend(
            &cc.egui_ctx,
            paths,
            session,
            Some(crate::environment::data_dir().join("session.json")),
            render_backend,
            cc.wgpu_render_state.clone(),
            libraries,
        );
        #[cfg(target_os = "linux")]
        {
            editor.tablet = crate::window_platform::tablet::Tablet::from_window(cc);
        }
        editor.core.controls = crate::app::shell::automation::Hub::start(editor.core.wake.clone());
        editor.core.keymap = crate::app::shell::keymap::file::KeymapFile::load(
            crate::app::shell::keymap::file::KeymapFile::path_in_data_dir(),
        );
        // A file that isn't used at all stays said until dismissed; skipped
        // entries are a warning.
        if let Some(report) = editor.core.keymap.report() {
            if editor.core.keymap.editable() {
                editor.core.messages.warn(report);
            } else {
                editor.core.messages.fail(report);
            }
        }
        editor.start_extensions(&cc.egui_ctx);
        // 1:1 previews left unused past the chosen time go, as in Lightroom.
        editor.expire_previews();
        // Clean up stale, corrupt, expired and orphaned disk-cache entries once
        // at launch in the background.
        editor.cache_gc = CacheGc::start(
            editor.core.libraries.clone(),
            crate::ai_denoise::is_current_cache_key,
        );
        editor
            .core
            .updates
            .launched(launch, &mut editor.core.messages);
        cc.egui_ctx
            .all_styles_mut(|style| text.apply_to_visuals(&mut style.visuals));
        editor.themes.text = text;
        editor.themes.start();
        // The desktop's text size (Omarchy's, GNOME's Large Text) zooms the
        // interface when Interface Scale is Auto, now and when it changes. The
        // whole interface zooms rather than only its fonts, so panels sized
        // for their labels grow with them.
        editor.ui_scale.start_following_desktop(&cc.egui_ctx);
        editor
    }
    #[cfg(test)]
    fn with_context(
        ctx: &egui::Context,
        path: Option<PathBuf>,
        session: crate::app::preferences::session::Session,
        session_file: Option<PathBuf>,
    ) -> Self {
        Self::with_context_paths(ctx, path.into_iter().collect(), session, session_file)
    }
    #[cfg(test)]
    fn with_context_paths(
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        session: crate::app::preferences::session::Session,
        session_file: Option<PathBuf>,
    ) -> Self {
        let mut editor = Self::with_backend(
            ctx,
            paths,
            session,
            session_file,
            worker::RenderBackend::Cpu,
            None,
            crate::environment::libraries(),
        );
        // The models folder is this computer's own and never moves with
        // RAWMAKASE_DATA_DIR (on macOS, nor with XDG_DATA_HOME), so a test editor
        // gets an empty one of its own instead.
        let models = tempfile::tempdir().expect("a temporary models folder");
        editor.core.ai_denoise_model =
            crate::app::develop::model_installer::Installer::new(models.path().to_path_buf());
        editor.core.ai_upscale_model =
            crate::app::develop::model_installer::Installer::upscale(models.path().join("upscale"));
        editor.core.film_dust_model = crate::app::develop::model_installer::Installer::film_dust(
            models.path().join("film-dust"),
        );
        editor.core.faces_model =
            crate::app::develop::model_installer::Installer::faces(models.path().join("faces"));
        editor.test_models = Some(models);
        editor
    }
    fn with_backend(
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        session: crate::app::preferences::session::Session,
        session_file: Option<PathBuf>,
        backend: worker::RenderBackend,
        render_state: Option<eframe::egui_wgpu::RenderState>,
        libraries: crate::libraries::Libraries,
    ) -> Self {
        crate::app::ui::theme::apply(
            ctx,
            crate::app::ui::theme::Palette::DEFAULT,
            &fastframe_text::TextRendering::platform_default(),
        );
        // Cmd/Ctrl + and − zoom the photo, not the whole interface.
        ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
            o.input_options.line_scroll_speed = 80.0;
        });
        crate::app::ui::widgets::seed_sections(
            ctx,
            &session.collapsed,
            &session.expanded,
            &session.solo,
        );
        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = Vec2::new(space::M, space::S);
            style.spacing.button_padding = button::PADDING;
            style.spacing.indent = space::XL;
            style.text_styles.insert(
                egui::TextStyle::Body,
                egui::FontId::proportional(text::BODY),
            );
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::proportional(text::BODY),
            );
            style.text_styles.insert(
                egui::TextStyle::Small,
                egui::FontId::proportional(text::SMALL),
            );
        });
        // Only a real session (not an isolated test) shows first-run setup.
        // Shown on a first launch only to bring over Lightroom's catalog,
        // profiles and presets, when there are some; otherwise first-run
        // setup is done, and the empty Library says how to add photos.
        let show_onboarding = !session.onboarding_done
            && session_file.is_some()
            && crate::app::catalog::onboarding::lightroom_here();
        let onboarding_done =
            session.onboarding_done || (session_file.is_some() && !show_onboarding);
        let (guard, recovered) = session_file.as_deref().map_or(
            (None, false),
            crate::app::preferences::session::LaunchGuard::enter,
        );
        let mut place = CatalogPlace::of(&session);
        let skipped_last_photo = recovered
            && session
                .last_path
                .as_ref()
                .is_some_and(|p| p.extension().is_none_or(|e| e != "rawmakase"));
        let skipped_restore = recovered && (session.has_photo_or_view() || skipped_last_photo);
        if recovered {
            place.photo = None;
            place.module = Module::Library;
        }
        let wake: crate::app::shell::host::Wake = {
            let ctx = ctx.clone();
            std::sync::Arc::new(move || ctx.request_repaint())
        };
        // Only a real session checks GitHub, not an isolated test.
        let updates = crate::app::shell::updates::Updates::new(
            &session,
            session_file.is_some().then(|| wake.clone()),
        );
        let gpu = render_state.as_ref().map(|render_state| {
            let (format, color_space) = render_state.surface_format();
            crate::diagnostics::Gpu::from_adapter(
                &render_state.adapter.get_info(),
                crate::diagnostics::surface(format, color_space),
            )
        });
        let report_issue = crate::app::shell::report_issue::ReportIssue::new(gpu);
        let last = session
            .last_path
            .clone()
            .filter(|p| p.exists())
            .filter(|p| !recovered || p.extension().is_some_and(|e| e == "rawmakase"));
        // A first launch opens the default catalog. A catalog used before that
        // is missing now (an unplugged drive) is not replaced by it.
        let first_catalog = session.last_path.is_none() && session_file.is_some();
        let (tx, rx) = mpsc::channel();
        let copy_groups = session.copy_groups();
        // The caches of what photos are opened with, with the limits and folder
        // the session chose.
        let decode_cache = libraries.decoded.clone();
        decode_cache.set_limit(u64::from(session.decoded_cache_size_gib()) << 30);
        crate::catalog_environment::previews()
            .set_thumbnail_budget(u64::from(session.thumbnail_cache_size_mib()) << 20);
        decode_cache.set_folder(session.decoded_cache_folder.as_deref());
        let ai_cache = libraries.ai_denoise.clone();
        ai_cache.set_folder(session.decoded_cache_folder.as_deref());
        let ai_upscale_cache = libraries.ai_upscale.clone();
        ai_upscale_cache.set_folder(session.decoded_cache_folder.as_deref());
        let onnx_runtime = crate::environment::onnx_runtime();
        let ai_denoise = crate::ai_denoise::Service::new(ai_cache, onnx_runtime.clone());
        ai_denoise.set_neural_engine(session.ai_denoise_neural_engine);
        let ai_loupe = crate::app::develop::ai_denoise::cached_loader(tx.clone(), wake.clone());
        let (stored_tx, stored_wake) = (std::sync::Mutex::new(tx.clone()), wake.clone());
        ai_denoise.on_stored(std::sync::Arc::new(move |path| {
            let _ = stored_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .send(worker::Event::AiDenoiseStored(path.to_path_buf()));
            stored_wake();
        }));
        let ai_upscale = crate::ai_upscale::Service::new(ai_upscale_cache, onnx_runtime.clone());
        let ai_upscale_loupe =
            crate::app::develop::ai_upscale::cached_loader(tx.clone(), wake.clone());
        let (upscale_tx, upscale_wake) = (std::sync::Mutex::new(tx.clone()), wake.clone());
        ai_upscale.set_on_stored(Some(std::sync::Arc::new(move |path: &std::path::Path| {
            let _ = upscale_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .send(worker::Event::AiUpscaleStored(path.to_path_buf()));
            upscale_wake();
        })));
        let lensfun = libraries.lensfun.clone();
        let profile_library = libraries.profiles.fingerprint();
        let loader = worker::Loader::new(
            tx.clone(),
            wake.clone(),
            decode_cache.clone(),
            libraries.clone(),
        );
        let decoupled_device = matches!(
            &backend,
            worker::RenderBackend::GpuShared(shared) if !shared.shared_with_surface
        );
        let renderer = worker::renderer_with_backend(tx.clone(), wake.clone(), backend);
        let reference_loader =
            worker::reference_loader(tx.clone(), wake.clone(), decode_cache, libraries.clone());
        let standard_preview_size = session.standard_preview_size();
        let discard_one_to_one_after = session.discard_one_to_one_after();
        let mut ui_scale = UiScale::new(session.interface_scale(), 1.0);
        ui_scale.apply_initial(ctx);
        let export_backend = std::sync::Arc::new(crate::environment::export_backend());
        let stand_in_tx = tx.clone();
        let stand_ins = crate::app::develop::stand_in::StandIns::new(
            move |stand_in| {
                let _ = stand_in_tx.send(Event::StandIn(Box::new(stand_in)));
            },
            wake.clone(),
            crate::catalog_environment::previews().clone(),
        );
        let mut session_state = crate::app::preferences::session::SessionState::new(
            &session,
            session_file,
            guard,
            place.clone(),
            onboarding_done,
            copy_groups.unwrap_or_default(),
            recovered,
        );
        let zoom = crate::app::view::navigator::Zoom::from_session(session.zoom_level);
        // The level as read, so a saved level out of reach or unreadable is
        // written again only once the zoom changes.
        session_state.zoom_level = session.zoom_level.map(|_| zoom.level);
        let core = Box::new(core::AppCore::new(core::AppCoreInit {
            wake: wake.clone(),
            now: std::time::Instant::now(),
            dialog_runner: crate::app::shell::dialogs::rfd_dialog_runner(),
            confirm_quit: session.confirm_quit,
            libraries: libraries.clone(),
            watermarks: crate::environment::watermarks(),
            keyword_sets: crate::environment::keyword_sets(),
            ai_denoise,
            ai_denoise_model: crate::app::develop::model_installer::Installer::new(
                crate::environment::ai_denoise_model(),
            ),
            ai_upscale,
            ai_upscale_model: crate::app::develop::model_installer::Installer::upscale(
                crate::environment::ai_upscale_model(),
            ),
            faces_model: crate::app::develop::model_installer::Installer::faces(
                crate::app::library::people::models_dir(),
            ),
            onnx_runtime,
            ai_loupe,
            ai_upscale_loupe,
            lensfun: crate::app::develop::lensfun::Lensfun::suggesting(
                !session.no_lensfun_suggestions,
                lensfun.clone(),
            ),
            loader,
            renderer,
            reference_loader,
            updates,
            preview_builds: crate::app::library::preview_build::PreviewBuilds::new(
                standard_preview_size,
                discard_one_to_one_after,
                export_backend.clone(),
            ),
            export_backend,
            copies: crate::app::worker::editable_preview::decoder(libraries),
            stand_ins,
            raw_defaults: std::sync::Arc::new(
                crate::raw_defaults::DevelopDefaults::load(session.raw_defaults.clone())
                    .with_lensfun(lensfun),
            ),
            profile_library,
            preset_list: session.preset_list,
            look_list: session.look_list,
            profile_menu: crate::app::presets::profile_manager::MenuChoices {
                hidden_groups: session.hidden_profile_groups.clone(),
                favorites: session.favorite_profiles.clone(),
            },
            profile_download: crate::app::develop::profile_download::Downloads::with_dismissed(
                session.dismissed_community_profiles.clone(),
            ),
            panels: session.panels,
            session: session_state,
            tx,
            rx,
        }));
        let mut app = Self {
            core,
            #[cfg(target_os = "macos")]
            native_menu: false,
            #[cfg(any(target_os = "macos", test))]
            menu_commands: Vec::new(),
            #[cfg(any(target_os = "macos", test))]
            menu_later: Vec::new(),
            view: Box::new(ViewState {
                monitor: crate::app::preferences::monitor::MonitorProfile::from_session(
                    session.monitor,
                    session.monitor_srgb,
                ),
                backdrop: crate::app::view::backdrop::Backdrop::from_key(
                    session.backdrop.as_deref(),
                ),
                zoom,
                // The level the view last drew at, so the first frame doesn't
                // take the restored level for a change and render again.
                zoom_key: (zoom.on, zoom.level),
                magnifier: crate::app::view::magnifier::Magnifier::from_session(
                    &session.magnifier_modes,
                ),
                minimap: crate::app::view::minimap::Minimap::in_corner(
                    crate::app::view::minimap::Corner::from_key(session.minimap_corner.as_deref()),
                ),
                crop_guides: crate::app::develop::tools::crop_tool::guides_from_session(
                    &session.crop_guides,
                ),
                histogram_shown: !session.histogram_hidden,
                before_match_lens_profile: session.before_match_lens_profile,
                slider_keys: crate::app::develop::panels::slider_keys::SliderKeys::new(
                    session.slider_keys,
                ),
                vectorscope: crate::app::develop::vectorscope_editor::view_from_session(
                    &session.vectorscope,
                ),
                chosen_aspect: crate::edit_session::crop::aspect_from_key(&session.crop_aspect)
                    .unwrap_or(crate::edit_session::crop::ORIGINAL),
                remember_aspect: session.crop_remember_aspect,
                ..Default::default()
            }),
            preview: Default::default(),
            context: ctx.clone(),
            pending_dialogs: Default::default(),
            library_ui: None,
            reference: Default::default(),
            open_rollback: None,
            pending_step: None,
            deferred_left_photos: Default::default(),
            deferred_reference: false,
            egui_views: Default::default(),
            preset_thumbnail_textures:
                crate::app::presets::thumbnail_textures::ThumbnailTextures::new(
                    crate::app::presets::thumbnails::Kind::Preset,
                ),
            look_thumbnail_textures:
                crate::app::presets::thumbnail_textures::ThumbnailTextures::new(
                    crate::app::presets::thumbnails::Kind::Look,
                ),
            presentation: crate::app::shell::presentation::Presentation::new(
                render_state,
                decoupled_device,
            ),
            headroom: Default::default(),
            #[cfg(target_os = "linux")]
            tablet: None,
            auto_sync: Default::default(),
            sync_scope: Default::default(),
            batch_joins: Vec::new(),
            batch_masks: None,
            curves: Default::default(),
            profile_manager: None,
            restoring_maximized: if session.maximized {
                crate::app::shell::workspace::RestoreMaximized::Pending
            } else {
                crate::app::shell::workspace::RestoreMaximized::Done
            },
            onboarding: crate::app::catalog::onboarding::Onboarding::new(show_onboarding),
            preferences: Default::default(),
            report_issue,
            themes: crate::app::ui::theme::Themes::new(
                wake,
                // Sessions from before `theme_chosen` saved only a palette.
                (session.theme_chosen || session.theme.is_some()).then(|| session.theme.clone()),
                fastframe_text::TextRendering::platform_default(),
            ),
            ui_scale,
            exports: crate::app::export::Exports::with_batch_subfolders(
                !session.no_export_batch_subfolders,
            ),
            waiting: if recovered {
                crate::app::catalog::Waiting::restoring_after_crash(place)
            } else {
                crate::app::catalog::Waiting::restoring(place)
            },
            drop_area: None,
            messages_ui: Default::default(),
            map: crate::app::library::map::Settings::of(
                session.map,
                session.map_tiles.as_deref(),
                session.map_credit.as_deref(),
            ),
            modal: None,
            selection: Default::default(),
            ai_remove: Default::default(),
            folder_sync: Default::default(),
            file_ops: Default::default(),
            merge_hdr: Default::default(),
            merge_pano: Default::default(),
            edit_in: edit_in::EditIn::new(
                session.external_editors.clone(),
                session.edit_in_color_space.as_deref(),
            ),
            extension_page: Default::default(),
            command_input: None,
            #[cfg(test)]
            proposal_hook: None,
            #[cfg(test)]
            read_hook: None,
            #[cfg(test)]
            report_hook: None,
            cache_gc: CacheGc::default(),
            #[cfg(test)]
            test_models: None,
        };
        app.view.last_scheduled_view = (app.render_modes(), app.overlay());
        app.reload_presets(ctx);
        if skipped_last_photo {
            let _ = app.save_session();
        }
        let cli_catalog = paths
            .iter()
            .position(|p| p.extension().is_some_and(|e| e == "rawmakase"));
        let opening_cli_photo = !paths.is_empty() && cli_catalog.is_none();
        let opening_catalog = cli_catalog.is_some() || last.is_some() || first_catalog;
        if skipped_restore && !opening_cli_photo {
            app.core.messages.warn(if opening_catalog {
                "RAWmakase did not close cleanly: opened in Grid view without restoring the last photo"
            } else {
                "RAWmakase did not close cleanly: skipped restoring the last photo"
            });
        }
        // A catalog passed on the command line opens instead of the last one;
        // photo(s) passed there open against the last (or passed) catalog.
        if let Some(idx) = cli_catalog {
            let mut rest = paths;
            let catalog = rest.remove(idx);
            app.open(catalog);
            if !rest.is_empty() {
                app.open_paths(rest);
            }
        } else {
            if let Some(last) = last {
                app.open(last);
            } else if first_catalog {
                app.open_default_catalog(ctx);
            }
            if !paths.is_empty() {
                app.open_paths(paths);
            }
        }
        app
    }
    fn session_snapshot(&self) -> (crate::app::preferences::session::Session, Option<PathBuf>) {
        (
            crate::app::preferences::session::Session {
                monitor: self.view.monitor.session_path(),
                monitor_srgb: self.view.monitor.session_srgb(),
                panels: self.core.panels,
                no_update_checks: !self.core.updates.automatic,
                confirm_quit: self.core.close.confirm_quit(),
                map: self.map.to_session().0,
                map_tiles: self.map.to_session().1,
                map_credit: self.map.to_session().2,
                skipped_version: self.core.updates.skipped.clone(),
                theme: self.themes.chosen().flatten(),
                theme_chosen: self.themes.chosen().is_some(),
                interface_scale: self.ui_scale.choice().to_session(),
                no_lensfun_suggestions: !self.core.lensfun.suggest,
                dismissed_community_profiles: self.core.profile_download.dismissed().clone(),
                hidden_profile_groups: self.core.profile_menu.hidden_groups.clone(),
                favorite_profiles: self.core.profile_menu.favorites.clone(),
                preset_list: self.core.presets.view == crate::app::presets::PresetView::List,
                look_list: self.core.looks.view == crate::app::presets::PresetView::List,
                backdrop: self.view.backdrop.key().map(str::to_owned),
                minimap_corner: Some(self.view.minimap.corner.key().into()),
                magnifier_modes: self.view.magnifier.to_session(),
                crop_guides: crate::app::develop::tools::crop_tool::guides_to_session(
                    self.view.crop_guides,
                ),
                histogram_hidden: !self.view.histogram_shown,
                before_match_lens_profile: self.view.before_match_lens_profile,
                slider_keys: self.view.slider_keys.on,
                vectorscope: crate::app::develop::vectorscope_editor::view_to_session(
                    self.view.vectorscope,
                ),
                // A value no preset has is saved as Original's key.
                crop_aspect: crate::edit_session::crop::aspect_key(self.view.chosen_aspect)
                    .unwrap_or("original")
                    .into(),
                crop_remember_aspect: self.view.remember_aspect,
                raw_defaults: self.core.raw_defaults().settings().clone(),
                standard_preview_size: Some(self.core.preview_builds.standard_size.to_session()),
                decoded_cache_size_gib: Some((self.core.libraries.decoded.limit() >> 30) as u32),
                thumbnail_cache_size_mib: Some(
                    (crate::catalog_environment::previews().thumbnail_budget() >> 20) as u32,
                ),
                decoded_cache_folder: self.core.libraries.decoded.folder(),
                one_to_one_discard_days: Some(
                    self.core
                        .preview_builds
                        .discard_one_to_one_after
                        .unwrap_or(0),
                ),
                external_editors: self.edit_in.editors().to_vec(),
                edit_in_color_space: Some(self.edit_in.space_name()),
                ai_denoise_neural_engine: self.core.ai_denoise().neural_engine(),
                no_export_batch_subfolders: !self.exports.batch_subfolders(),
                ..Default::default()
            },
            self.session_path(),
        )
    }
    // A caller may disable preference persistence, e.g. in an isolated UI test.
    fn save_session(&self) -> anyhow::Result<()> {
        let (owned, path) = self.session_snapshot();
        self.core.session.write(owned, path)
    }
    /// Schedules a debounced session write on the background session-writer
    /// thread so draw-time updates never block the UI thread on file I/O or
    /// fsync.
    pub(in crate::app) fn save_session_deferred(&self) {
        let (owned, path) = self.session_snapshot();
        self.core.session.schedule_write(owned, path);
    }
    /// The Library folder, selected photo and module, as saved in the session.
    fn current_place(&self) -> CatalogPlace {
        let Some(library) = &self.core.library else {
            return CatalogPlace::default();
        };
        let develop =
            self.core.module == Module::Develop && self.core.document.catalog_photo.is_some();
        CatalogPlace {
            source: library.source_key(),
            photo: if develop {
                self.core.document.catalog_photo
            } else {
                library.selected()
            },
            module: if develop {
                Module::Develop
            } else {
                Module::Library
            },
        }
    }
    fn session_path(&self) -> Option<PathBuf> {
        self.core
            .library
            .as_ref()
            .map(|l| {
                // session.json names a file catalog by its path, as before.
                let CatalogLocation::File(path) = l.session.catalog().location();
                path.clone()
            })
            .or_else(|| self.core.document.path.clone())
    }
}
use crate::app::preferences::session::CatalogPlace;
/// The dialog that blocks the editor, one at a time, kept in `Editor::modal`.
/// Dialogs owned by a subsystem (Preferences, Export, Shortcuts, onboarding,
/// Save Curve) keep their state there instead.
enum Modal {
    /// Copy, Synchronize or New Preset settings, and the groups being chosen.
    CopySettings(crate::app::develop::settings_transfer::CopyDialog),
    /// A preset made here being renamed.
    RenamePreset(crate::app::presets::user_presets::PresetRename),
    /// Manage Presets: the groups' order, hidden presets, deleting and importing.
    ManagePresets(crate::app::presets::manager::PresetManager),
    /// The virtual copy waiting for the user to confirm its removal.
    RemoveCopy(PhotoId),
    /// A mask Auto Sync carries, waiting for the user to say whether the
    /// other photos delete it too.
    DeleteSyncedMask(crate::app::develop::tools::mask_tool::SyncedMaskDeletion),
    /// The folder waiting for the user to confirm its removal from the catalog.
    RemoveFolder(library::FolderRemoval),
    /// What Export as Catalog wrote, and what it could not carry.
    CatalogExported(Box<crate::app::catalog::export_catalog::Exported>),
    /// Photos waiting for the user to confirm Read Metadata from Files.
    ReadMetadata(Vec<PhotoId>),
    /// The photos Read Metadata from Files left as they were, and those it
    /// read in part, "path: why".
    ReadMetadataLeftOut(Vec<String>, Vec<String>),
    /// A folder change waiting for the user's answer.
    FolderQuestion(crate::app::catalog::folder_locations::FolderQuestion),
    /// Find on Disk's review, held while the user decides whether to discard
    /// the open photo's unsaved change for it.
    DiscardForFind(Box<crate::app::catalog::folder_sync::Review>),
}
impl eframe::App for Editor {
    /// What shows where no panel paints, e.g. behind the Library grid: the
    /// theme's darkest grey rather than eframe's near-black.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // eframe gives no context here; the palette last applied to it.
        self.themes
            .applied()
            .tone(Tone::DEEP)
            .to_normalized_gamma_f32()
    }
    /// Runs before every `ui`, and alone while the window is occluded or
    /// minimized: macOS stops drawing a window behind other apps, and eframe
    /// then calls only this. Control requests and the work they wait on go on.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let host = crate::app::shell::workspace::host_state_from_ctx(ctx, false);
        let schedule = self.tick(host);
        self.presentation.flush_retired();
        crate::app::shell::workspace::apply_tick_schedule(ctx, schedule);
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        crate::window_platform::titlebar::configure(frame, ui.ctx());
        // AppKit moves the traffic lights back during layout passes.
        fastframe_titlebar::align_traffic_lights(
            frame,
            ui.ctx(),
            crate::app::shell::workspace::BAR_HEIGHT,
        );
        #[cfg(windows)]
        crate::window_platform::taskbar_icon(frame);
        // Windows announces display changes, so the window reads its display
        // again only then and wakes for it (#1126).
        #[cfg(windows)]
        crate::window_platform::display::changes::watch({
            let ctx = ui.ctx().clone();
            move || ctx.request_repaint()
        });
        let display_changes_announced = crate::window_platform::display::changes_announced();
        self.headroom.focus(ui.ctx().input(|i| i.focused));
        self.view.hdr_display =
            crate::app::shell::display::HdrDisplay::of(frame, &mut self.headroom);
        self.presentation
            .set_render_state(frame.wgpu_render_state());
        self.presentation.flush_retired();
        self.view.hdr_shown = false;
        self.draw(ui);
        // Prune GPU/egui texture caches against the core workers' retained buffers.
        self.presentation.sweep_hdr(&self.core.hdr_preview);
        self.preset_thumbnail_textures
            .prune(&self.core.preset_thumbnails);
        self.look_thumbnail_textures
            .prune(&self.core.look_thumbnails);
        self.follow_hdr_display();
        if self.view.monitor.follows_system() {
            if self
                .view
                .system_display
                .update_at(frame, self.core.host().now)
            {
                self.schedule();
            }
            // Recheck for a newly assigned profile while nothing else repaints,
            // where Windows doesn't announce one.
            if cfg!(windows) && !display_changes_announced {
                ui.ctx()
                    .request_repaint_after(crate::window_platform::display::RECHECK);
            }
        }
        // The display's headroom follows its brightness, and nothing repaints an idle
        // window when it moves: read it again while an HDR photo is due. A Wayland
        // display that turns HDR on wakes no window either, so on Linux also while an
        // HDR edit waits for one. On Windows and Hyprland a float surface's whole window
        // follows SDR white changes (`HeadroomReader`); a move repaints the window, and
        // on Windows the watcher wakes it for those changes unless it can't watch them.
        let polled = !display_changes_announced;
        let linear_float = self
            .presentation
            .render_state()
            .is_some_and(|s| s.target_color_space == wgpu::SurfaceColorSpace::ExtendedSrgbLinear);
        let windows_float = cfg!(windows) && linear_float;
        let hyprland_float = crate::window_platform::display::hyprland_session() && linear_float;
        if (self.view.hdr_shown && polled)
            || (windows_float && polled)
            || hyprland_float
            || (cfg!(target_os = "linux") && self.hdr_awaits_display())
        {
            ui.ctx()
                .request_repaint_after(self.headroom.recheck_after());
        }
        crate::app::shell::display::paint(
            ui,
            frame,
            self.view.monitor.device_rgb(),
            self.view.hdr_shown,
        );
    }
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(target_os = "linux")]
        if let Some(tablet) = &mut self.tablet {
            tablet.add_input(ctx, raw_input);
        }
        crate::app::shell::workspace::clipboard_shortcut_keys(ctx, raw_input);
        self.slider_key_input(ctx, raw_input);
        #[cfg(target_os = "macos")]
        crate::window_platform::titlebar::refresh_window_state(ctx, raw_input);
    }
    // fastframe-titlebar turns on eframe's glow feature, which adds the context.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        #[cfg(target_os = "linux")]
        drop(self.tablet.take());
        #[cfg(target_os = "macos")]
        if self.native_menu {
            crate::window_platform::menu::clear();
        }
        self.exit();
    }
}
/// The largest PNG stored in an ICO directory. RAWmakase's Windows icon is a
/// set of PNG images, and the window wants the 256×256 one.
#[cfg(windows)]
pub(crate) fn largest_png_in_ico(ico: &[u8]) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes(ico[4..6].try_into().ok()?) as usize;
    let mut best: Option<(u32, &[u8])> = None;
    for index in 0..count {
        let entry = ico.get(6 + index * 16..6 + (index + 1) * 16)?;
        let width = match entry[0] {
            0 => 256,
            width => u32::from(width),
        };
        let size = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let bytes = ico.get(offset..offset.checked_add(size)?)?;
        if bytes.starts_with(b"\x89PNG") && best.is_none_or(|(chosen, _)| width > chosen) {
            best = Some((width, bytes));
        }
    }
    best.map(|(_, bytes)| bytes)
}

fn window_icon() -> egui::IconData {
    #[cfg(windows)]
    if let Some(icon) = windows_window_icon() {
        return icon;
    }
    egui::IconData::default()
}

#[cfg(windows)]
fn windows_window_icon() -> Option<egui::IconData> {
    let png = largest_png_in_ico(include_bytes!("../../packaging/windows/rawmakase.ico"))?;
    let image = image::load_from_memory(png).ok()?.into_rgba8();
    let (width, height) = (image.width(), image.height());
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

/// Runs the desktop app, opening photos with `libraries`. A panic that ends it
/// is an error, and every panic is recorded in the crash log; see
/// [`crash_log`](shell::crash_log).
pub fn run(
    paths: Vec<PathBuf>,
    launch: crate::updates::Launch,
    libraries: crate::libraries::Libraries,
) -> anyhow::Result<()> {
    crate::app::shell::crash_log::install();
    crate::app::shell::crash_log::run_catching(|| run_window(paths, launch, libraries))
}

fn run_window(
    paths: Vec<PathBuf>,
    launch: crate::updates::Launch,
    libraries: crate::libraries::Libraries,
) -> anyhow::Result<()> {
    let session = crate::app::preferences::session::load_session();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RAWmakase")
            // An empty icon keeps the macOS bundle's and Linux desktop entry's
            // icon; otherwise eframe replaces it with egui's logo while running.
            // On Windows that empty value leaves the title bar blank, so the
            // window gets the same artwork embedded in the executable.
            .with_icon(window_icon())
            .with_inner_size([1440., 960.])
            .with_min_inner_size([900., 650.])
            // On Windows egui-winit applies the inner size after creating the
            // window. Resizing an already maximized window can leave it at that
            // size with its maximized flag still set (#553). Let the first
            // frame maximize it after sizing instead. X11 also needs that
            // request because its window manager waits for the window to show.
            .with_maximized(!cfg!(windows) && session.maximized)
            // On macOS the workspace bar is the title bar, under the traffic
            // lights; elsewhere the window keeps its decorations.
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        // fastframe-titlebar turns on eframe's glow renderer too; previews
        // share the UI's wgpu device.
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: wgpu_options(),
        // egui's dithering hides the rounding to 8 bits. A surface of half floats rounds far
        // more finely and would show the noise itself, its black a mix of 0 and values above it.
        dithering: !presents_floats(),
        ..Default::default()
    };
    // eframe::run_native, with window events passing through SurfaceGate.
    use winit::platform::run_on_demand::EventLoopExtRunOnDemand as _;
    if log::set_logger(&EframeErrors).is_ok() {
        log::set_max_level(log::LevelFilter::Error);
    }
    let mut event_loop = winit::event_loop::EventLoop::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut signals = crate::window_platform::quit::TerminationWatcher::install(move || {
        let _ = proxy.send_event(eframe::UserEvent::RequestRepaint {
            viewport_id: egui::ViewportId::ROOT,
            when: std::time::Instant::now(),
            cumulative_pass_nr: 0,
        });
    });
    let mut app = SurfaceGate {
        inner: eframe::create_native(
            "RAWmakase",
            options,
            Box::new(move |cc| {
                // The event loop has built the app menu by now.
                crate::window_platform::quit::through_close_guard(cc);
                #[allow(unused_mut)]
                let mut editor = Editor::new(cc, paths, session, launch, libraries);
                #[cfg(target_os = "macos")]
                {
                    let ctx = cc.egui_ctx.clone();
                    editor.native_menu =
                        crate::window_platform::menu::install(move || ctx.request_repaint());
                    editor.update_native_menu(&cc.egui_ctx);
                }
                Ok(Box::new(editor))
            }),
            &event_loop,
        ),
        exiting: false,
    };
    let run_result = event_loop.run_app_on_demand(&mut app);
    signals.stop();
    run_result?;
    match EframeErrors::take() {
        Some(error) => Err(anyhow::anyhow!(error)),
        None => Ok(()),
    }
}
/// Why eframe gave up, e.g. on a GPU it could not start. `run_native` returned
/// that error; on our own event loop eframe only logs it. wgpu calls most driver
/// failures "Parent device is lost" and only logs the call that failed (#768).
struct EframeErrors;
static EFRAME_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static DRIVER_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
impl EframeErrors {
    fn take() -> Option<String> {
        let error = EFRAME_ERROR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()?;
        let driver = DRIVER_ERROR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        Some(match driver {
            Some(driver) => format!("{error}\n\n{driver}"),
            None => error,
        })
    }
}
impl log::Log for EframeErrors {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Error
            && (metadata.target().starts_with("eframe")
                || metadata.target().starts_with("wgpu_hal"))
    }
    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        if record.target().starts_with("wgpu_hal") {
            *DRIVER_ERROR
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(record.args().to_string());
        } else if let Some(error) = record
            .args()
            .to_string()
            .strip_prefix("Exiting because of error: ")
        {
            *EFRAME_ERROR
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error.into());
        }
    }
    fn flush(&self) {}
}
/// Whether eframe reconfigures the window's surface for `event`.
fn reconfigures_surface(event: &winit::event::WindowEvent) -> bool {
    use winit::event::WindowEvent;
    matches!(
        event,
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
    )
}
/// Holds previews' GPU work while eframe reconfigures the window's surface
/// (see `develop::gpu::reconfiguring_surface`) and forwards Unix termination
/// signals into an orderly event-loop exit (`on_exit`).
struct SurfaceGate<'a> {
    inner: eframe::EframeWinitApplication<'a>,
    exiting: bool,
}
impl SurfaceGate<'_> {
    /// Asks winit to exit the event loop once a Unix termination signal has
    /// been received, running `eframe::App::on_exit` cleanly even when the
    /// window is idle, minimized or occluded.
    fn exit_if_terminated(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) -> bool {
        if crate::window_platform::quit::termination_requested() {
            if !self.exiting {
                self.exiting = true;
                event_loop.exit();
            }
            return true;
        }
        false
    }
}
impl winit::application::ApplicationHandler<eframe::UserEvent> for SurfaceGate<'_> {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.exit_if_terminated(event_loop) {
            return;
        }
        self.inner.resumed(event_loop);
        self.exit_if_terminated(event_loop);
    }
    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: winit::event::WindowEvent,
    ) {
        if self.exit_if_terminated(event_loop) {
            return;
        }
        let _held = reconfigures_surface(&event).then(crate::develop::gpu::reconfiguring_surface);
        self.inner.window_event(event_loop, window_id, event);
        #[cfg(target_os = "macos")]
        crate::window_platform::display::prepare_again();
    }
    fn new_events(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        cause: winit::event::StartCause,
    ) {
        if self.exit_if_terminated(event_loop) {
            return;
        }
        self.inner.new_events(event_loop, cause);
    }
    fn user_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        event: eframe::UserEvent,
    ) {
        if self.exit_if_terminated(event_loop) {
            return;
        }
        self.inner.user_event(event_loop, event);
    }
    fn device_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        device_id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        if self.exit_if_terminated(event_loop) {
            return;
        }
        self.inner.device_event(event_loop, device_id, event);
    }
    fn about_to_wait(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.exit_if_terminated(event_loop) {
            return;
        }
        self.inner.about_to_wait(event_loop);
    }
    fn suspended(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.exit_if_terminated(event_loop) {
            return;
        }
        self.inner.suspended(event_loop);
    }
    fn exiting(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        self.inner.exiting(event_loop);
    }
    fn memory_warning(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        self.inner.memory_warning(event_loop);
    }
}
/// Whether the window's surface is to hold 16-bit floats, where the GPU offers them, for
/// light above SDR white: always on macOS, and elsewhere where a display can show it when the
/// window opens.
fn float_surface() -> bool {
    #[cfg(target_os = "linux")]
    let shows_light = crate::window_platform::display::wayland::any_output_has_headroom();
    #[cfg(windows)]
    let shows_light = crate::window_platform::display::any_display_supports_hdr();
    #[cfg(not(any(target_os = "linux", windows)))]
    let shows_light = cfg!(target_os = "macos");
    shows_light
}
/// Whether the window presents those floats, as far as it can be told when it opens, which is
/// when egui takes its dithering: on Windows a display with HDR off gets the surface's 8-bit
/// format (`present_sdr`). HDR switched on or off later leaves the dithering as it was, and
/// beside a display with HDR on, one with it off goes without.
fn presents_floats() -> bool {
    #[cfg(windows)]
    let on = crate::window_platform::display::any_display_has_hdr_on();
    #[cfg(not(windows))]
    let on = true;
    on && float_surface()
}
/// The UI's wgpu device also renders previews (see `develop::gpu`): prefer the
/// discrete GPU (egui's default, unless `WGPU_POWER_PREF` says otherwise) and ask
/// for the storage limits full-resolution regions need. On Linux the window's GPU
/// is the one the system lists first; see `display_adapter`.
fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    let mut options = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
        let gpu = crate::environment::gpu_options();
        setup.instance_descriptor.backends = gpu.backends;
        setup.instance_descriptor.backend_options = gpu.backend_options.clone();
        setup.instance_descriptor.flags = gpu.flags;
        setup.power_preference = gpu.power_preference;
        #[cfg(target_os = "linux")]
        {
            setup.native_adapter_selector = Some(std::sync::Arc::new(|adapters, surface| {
                let usable: Vec<_> = adapters
                    .iter()
                    .filter(|adapter| surface.is_none_or(|s| adapter.is_surface_supported(s)))
                    .collect();
                let infos: Vec<_> = usable.iter().map(|adapter| adapter.get_info()).collect();
                let listed: Vec<_> = infos
                    .iter()
                    .map(|info| (info.name.as_str(), info.device_type))
                    .collect();
                let name = std::env::var("WGPU_ADAPTER_NAME").ok();
                display_adapter(&listed, wgpu::PowerPreference::from_env(), name.as_deref())
                    .map(|i| usable[i].clone())
                    .ok_or_else(|| "No graphics adapter can draw the window".to_owned())
            }));
        }
        let default = setup.device_descriptor.clone();
        setup.device_descriptor = std::sync::Arc::new(move |adapter| {
            let mut descriptor = default(adapter);
            if adapter.get_info().backend != wgpu::Backend::Gl {
                descriptor.required_limits = crate::develop::gpu::required_limits(adapter);
            }
            descriptor
        });
    }
    // On macOS the window surface holds 16-bit floats where the GPU offers them, so
    // an HDR photo can be shown above SDR white (`window_platform::display::Layer`); egui
    // keeps writing sRGB-encoded values, which the layer reads as extended sRGB.
    #[cfg(target_os = "macos")]
    {
        options.surface_format_selector = Some(std::sync::Arc::new(|formats| {
            formats
                .contains(&wgpu::TextureFormat::Rgba16Float)
                .then_some(wgpu::TextureFormat::Rgba16Float)
        }));
    }
    // On Linux the same, where an output shows HDR when the window opens: the surface
    // is presented as linear extended sRGB (Wayland has no gamma-encoded extended
    // sRGB), which Mesa's Vulkan WSI declares to the compositor; egui-wgpu decodes its
    // gamma-encoded output to linear when presenting, so `1.0` stays SDR white. An SDR
    // display keeps the 8-bit surface, with no extra pass or compositor conversion.
    #[cfg(target_os = "linux")]
    {
        options.surface_format_selector = Some(std::sync::Arc::new(|formats| {
            (formats.contains(&wgpu::TextureFormat::Rgba16Float) && float_surface())
                .then_some(wgpu::TextureFormat::Rgba16Float)
        }));
        options.linear_float_surface = true;
    }
    // On Windows the same, where a display can show HDR when the window opens, its
    // switch on or not: the surface is scRGB (linear extended sRGB, 1.0 at 80 cd/m²
    // with HDR on), and egui-wgpu's last pass puts SDR white where Windows shows it
    // (`HeadroomReader`). While the window's display has HDR off, the surface
    // presents through its 8-bit format instead, and switches back when HDR is
    // turned on. A PC with no HDR display keeps the 8-bit surface.
    #[cfg(windows)]
    {
        options.surface_format_selector = Some(std::sync::Arc::new(|formats| {
            (formats.contains(&wgpu::TextureFormat::Rgba16Float) && float_surface())
                .then_some(wgpu::TextureFormat::Rgba16Float)
        }));
        options.linear_float_surface = true;
    }
    // A surface whose configuration failed reports `Validation` until it is
    // configured again; the default would skip frames until the next resize.
    let default = options.on_surface_status.clone();
    options.on_surface_status = std::sync::Arc::new(move |status| match status {
        wgpu::CurrentSurfaceTexture::Validation => {
            eframe::egui_wgpu::SurfaceErrorAction::Reconfigure
        }
        _ => default(status),
    });
    options
}

/// Which of the adapters able to draw the window, in the system's order, the UI
/// uses. Ranking a discrete GPU first breaks hybrid laptops whose discrete GPU only
/// renders for the one driving the display: NVIDIA's driver claims it can present
/// to the window, then fails to configure the surface (#375). The system's order
/// already puts the display's GPU first (Mesa's device-select layer), or the
/// discrete one under `prime-run` or `DRI_PRIME=1`. `preference` and `name` come
/// from `WGPU_POWER_PREF` and `WGPU_ADAPTER_NAME`; software rendering comes last.
#[cfg(target_os = "linux")]
fn display_adapter(
    adapters: &[(&str, wgpu::DeviceType)],
    preference: Option<wgpu::PowerPreference>,
    name: Option<&str>,
) -> Option<usize> {
    use wgpu::{DeviceType, PowerPreference};
    if let Some(name) = name.map(str::to_lowercase) {
        let named = adapters
            .iter()
            .position(|(adapter, _)| adapter.to_lowercase().contains(&name));
        if named.is_some() {
            return named;
        }
    }
    let rank = |device_type| match (device_type, preference) {
        (DeviceType::DiscreteGpu, Some(PowerPreference::LowPower)) => 1,
        (DeviceType::IntegratedGpu, Some(PowerPreference::HighPerformance)) => 1,
        (DeviceType::DiscreteGpu | DeviceType::IntegratedGpu, _) => 0,
        (DeviceType::Other, _) => 2,
        (DeviceType::VirtualGpu, _) => 3,
        (DeviceType::Cpu, _) => 4,
    };
    // The first of the best-ranked, keeping the system's order.
    (0..adapters.len()).min_by_key(|&i| rank(adapters[i].1))
}

/// wgpu panics on uncaptured errors by default. Reconfiguring the window's
/// surface can fail transiently, for example when a tiling compositor resizes
/// the window while the GPU is busy ("Failed to wait for GPU to come idle"),
/// and the next frame configures it again. Other errors are still bugs.
fn survive_surface_errors(device: &wgpu::Device) {
    device.on_uncaptured_error(std::sync::Arc::new(|error| {
        if error.to_string().contains("In Surface::") {
            eprintln!("Ignoring window surface error: {error}");
        } else {
            panic!("wgpu error: {error}");
        }
    }));
}
#[cfg(test)]
mod accessibility_audit_tests;
pub(crate) mod catalog;
pub(in crate::app) use rawmakase_app::app::core;
pub(crate) mod develop;
mod edit_in;
mod export;
mod extensions;
mod file_ops;
pub(crate) mod library;
mod looks;
mod merge_hdr;
mod merge_pano;
pub(crate) mod preferences;
mod presets;
mod shell;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod ui;
mod view;
mod work;
pub(in crate::app) use rawmakase_app::app::work_core;
#[cfg(test)]
mod work_policy_tests;
pub(crate) use rawmakase_app::app::worker;

use crate::app::develop::state::{PreviewState, ViewState};
use crate::edit_session::history;
use library::Module;

use rawmakase_app::app::formatting;
use rawmakase_app::app::image_buffer;
use rawmakase_app::app::task;

#[cfg(test)]
use rawmakase_app::app::activity;

mod events;

/// Interface zoom policy: either following the desktop's text scale (`Auto`)
/// or holding a fixed percentage chosen in Preferences > Display.
///
/// Under Wayland, `fastframe-text`'s watch thread stores the latest desktop
/// text scale in `desktop` and requests a repaint; the UI thread applies the
/// effective factor in [`Self::sync`], so desktop updates never overwrite a
/// fixed user choice and switching back to `Auto` immediately picks up the
/// live desktop text scale.
pub(in crate::app) struct UiScale {
    choice: crate::session::InterfaceScale,
    desktop: std::sync::Arc<std::sync::atomic::AtomicU32>,
    applied: Option<f32>,
    observed_zoom: Option<f32>,
    skipped_frame: Option<u64>,
}

impl UiScale {
    fn new(choice: crate::session::InterfaceScale, desktop: f32) -> Self {
        Self {
            choice,
            desktop: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(
                sanitize_desktop_scale(desktop).to_bits(),
            )),
            applied: None,
            observed_zoom: None,
            skipped_frame: None,
        }
    }

    pub(in crate::app) fn choice(&self) -> crate::session::InterfaceScale {
        self.choice
    }

    pub(in crate::app) fn desktop_scale(&self) -> f32 {
        f32::from_bits(self.desktop.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Applies the initial zoom factor before the first pass runs.
    ///
    /// Setting `options.zoom_factor` directly before pass 0 avoids egui's
    /// deferred `new_zoom_factor` path, which otherwise rescales the default
    /// `10_000 × 10_000` placeholder `content_rect` over the real window size
    /// on Frame 0.
    fn apply_initial(&mut self, ctx: &egui::Context) {
        let wanted = self.choice.factor(self.desktop_scale());
        self.applied = Some(wanted);
        ctx.options_mut(|o| o.zoom_factor = wanted);
    }

    pub(in crate::app) fn choose(
        &mut self,
        choice: crate::session::InterfaceScale,
        ctx: &egui::Context,
    ) {
        self.choice = choice;
        self.sync(ctx);
    }

    pub(in crate::app) fn sync(&mut self, ctx: &egui::Context) {
        let wanted = self.choice.factor(self.desktop_scale());
        if self
            .applied
            .is_none_or(|a| (a - wanted).abs() > f32::EPSILON)
        {
            self.applied = Some(wanted);
            ctx.set_zoom_factor(wanted);
        }
    }

    /// Records the active pass's `zoom_factor` and reports whether `frame` is a
    /// zoom-transition frame.
    ///
    /// On a transition frame (including every subsequent pass after
    /// `request_discard` inside the same `run_ui` frame), `egui-winit` computed
    /// `ViewportInfo::monitor_size` with the previous zoom factor before
    /// `Context::begin_pass` applied the new one, so callers should wait one
    /// repaint for refreshed monitor dimensions rather than multiplying the old
    /// `monitor_size` by the new `pixels_per_point`.
    pub(in crate::app) fn zoom_changed(&mut self, zoom: f32, frame: u64) -> bool {
        if self
            .observed_zoom
            .is_some_and(|prev| (prev - zoom).abs() > f32::EPSILON)
        {
            self.observed_zoom = Some(zoom);
            self.skipped_frame = Some(frame);
            return true;
        }
        self.observed_zoom = Some(zoom);
        self.skipped_frame == Some(frame)
    }

    #[cfg(test)]
    pub(in crate::app) fn set_desktop_scale(&self, scale: f32) {
        self.desktop.store(
            sanitize_desktop_scale(scale).to_bits(),
            std::sync::atomic::Ordering::Release,
        );
    }

    /// Reads the desktop's text size through the portal under Wayland (1
    /// elsewhere), applies the initial zoom factor before Frame 0, and follows
    /// live changes on `fastframe-text`'s watch thread, which lives as long as
    /// the process.
    fn start_following_desktop(&mut self, ctx: &egui::Context) {
        let initial = fastframe_text::text_scale();
        self.desktop.store(
            sanitize_desktop_scale(initial).to_bits(),
            std::sync::atomic::Ordering::Release,
        );
        self.apply_initial(ctx);
        let desktop = std::sync::Arc::clone(&self.desktop);
        let watched = ctx.clone();
        match fastframe_text::watch::watch_text_scale(initial, move |scale| {
            desktop.store(
                sanitize_desktop_scale(scale).to_bits(),
                std::sync::atomic::Ordering::Release,
            );
            watched.request_repaint();
        }) {
            Ok(()) | Err(fastframe_text::watch::WatchError::Unsupported) => {}
            Err(error) => eprintln!("RAWmakase: not following the desktop's text size: {error}"),
        }
    }
}

fn sanitize_desktop_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0. {
        scale
    } else {
        1.
    }
}

/// The face the interface draws with. macOS and Windows use their own
/// interface face (San Francisco, Segoe UI). Linux keeps the bundled Inter:
/// fontconfig's `system-ui` is often a metric-compatible fallback, such as
/// Omarchy's Liberation Sans, which looks soft under the desktop's slight
/// hinting where Inter stays sharp.
#[cfg(all(unix, not(target_os = "macos")))]
const INTERFACE_FACE: fastframe_fonts::Primary = fastframe_fonts::Primary::Inter;
#[cfg(not(all(unix, not(target_os = "macos"))))]
const INTERFACE_FACE: fastframe_fonts::Primary = fastframe_fonts::Primary::System;

/// The interface face ([`INTERFACE_FACE`]), with installed fallbacks for other
/// scripts, rendered as the desktop renders text.
fn install_fonts(ctx: &egui::Context, text: &fastframe_text::TextRendering) {
    let mut fonts = fastframe_fonts::FontSetup::default()
        .primary(INTERFACE_FACE)
        // Monospace roles draw with the interface face at regular weight. With
        // Inter its figures are tabular, so changing values keep their width.
        .monospace(fastframe_fonts::Monospace::Inter)
        .definitions();
    text.apply_to(&mut fonts);
    ctx.set_fonts(fonts);
}
