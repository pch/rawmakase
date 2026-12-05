//! Headless desktop core state and orchestration (`AppCore`).
//!
//! `AppCore` holds the non-drawing desktop state, workers, and shared core
//! operations independent of `egui`, `eframe`, `winit`, `rfd` and
//! window-platform code: `LibraryCore`, `Document`/`EditSession`, Develop edit
//! entry points, autosave/flush, core work/shutdown dispatch, core undo/command
//! handlers, host clock/schedule coordination, close guard, dialog runner,
//! keyboard bindings, extensions host runtime, environment services, and
//! CPU/GPU-lease background workers. Frontends (`Editor` in `rawmakase`, or a
//! future native macOS frontend) wrap `AppCore` and add view state, presentation
//! adapters, and modal/dialog workflows.
use crate::ai_denoise::Service as AiDenoiseService;
use crate::app::activity::Activity;
use crate::app::develop::ai_denoise_state::CachedLoad;
use crate::app::develop::autosave::Autosave;
use crate::app::develop::curve_histogram::CurveHistograms;
use crate::app::develop::document::Document;
use crate::app::develop::gestures::GestureLeases;
use crate::app::develop::hdr_histogram::HdrHistograms;
use crate::app::develop::hdr_preview::{self, HdrPreview};
use crate::app::develop::lensfun::Lensfun;
use crate::app::develop::model_installer::Installer as ModelInstaller;
use crate::app::develop::preview_coordinator::{PendingCoreDialogs, PreviewCoordinator};
use crate::app::develop::profile_download_state::Downloads as ProfileDownloads;
use crate::app::develop::settings_transfer_state::{Clipboard, Settings as TransferSettings};
use crate::app::develop::stand_in::StandIns;
use crate::app::develop::vectorscope::Vectorscopes;
use crate::app::extensions::host::Host as ExtensionsHost;
use crate::app::extensions::types::Told as ExtensionsTold;
use crate::app::library::editable_previews_worker::EditableBuilds;
use crate::app::library::preview_build_worker::PreviewBuilds;
use crate::app::looks::data::LookBrowser;
use crate::app::preferences::session::SessionState;
use crate::app::presets::bulk_import_state::ImportProgress;
use crate::app::presets::data::{Jobs as ProfileJobs, PresetBrowser, PresetView};
use crate::app::presets::menu_choices::MenuChoices;
use crate::app::presets::thumbnails::Thumbnails;
use crate::app::shell::automation::hub::Hub;
use crate::app::shell::chrome::Chrome;
use crate::app::shell::close::CloseGuard;
use crate::app::shell::commands::types::Automation;
use crate::app::shell::host::{
    DialogOrigin, DialogRunner, HostState, ScheduleAccumulator, TickSchedule, Wake,
};
use crate::app::shell::keymap::file::KeymapFile;
use crate::app::shell::lights_state::Lights;
use crate::app::shell::messages_state::Messages;
use crate::app::shell::undo_log::UndoLog;
use crate::app::shell::updates_state::Updates;
use crate::app::task::lifecycle::Stopping;
use crate::app::worker::editable_preview::Copies;
use crate::app::worker::{Event, Latest, Loader, NeighbourPrefetch, ReferenceJob, Renderer};
use crate::camera_profiles::LutSpace;
use crate::catalog::PhotoId;
use crate::develop::ExportBackend;
use crate::keyword_sets::KeywordSets;
use crate::libraries::Libraries;
use crate::platform::memory::Release;
use crate::raw_defaults::DevelopDefaults;
use crate::session::{Module, Tabbed, WorkspacePanels};
use crate::watermark::Watermarks;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    mpsc::{Receiver, Sender},
};
use std::time::{Duration, Instant};

/// UI-free desktop application core wrapped by `Editor`.
pub struct AppCore {
    /// Shared host wake callback handed to background workers.
    pub wake: Wake,
    /// Last host snapshot delivered to the tick loop.
    host: HostState,
    /// Active deterministic clock reading while inside a tick or frame pass.
    tick_now: Option<Instant>,
    /// Frame/timer wake requests accumulated during state mutations and
    /// drained at the end of a tick into [`TickSchedule`].
    schedule: ScheduleAccumulator,
    /// Host adapter presenting uniform file/folder/save dialogs.
    dialog_runner: DialogRunner,
    /// The window's close guard: Ask before quitting, pending-work confirmation,
    /// close-after-work, close-anyway and the shared quit deadline.
    pub close: CloseGuard,
    /// The user's `keymap.toml` and the chords in effect: the defaults in a
    /// test editor, which never reads the data folder.
    pub keymap: KeymapFile,
    /// What photos are opened, decoded and resolved with: the libraries and
    /// caches the environment configured, which the workers are given.
    pub libraries: Libraries,
    /// The saved watermarks and the fonts they draw with, made once, so the
    /// fonts are listed once.
    watermarks: Watermarks,
    /// The keyword sets the Library offers each catalog it opens.
    keyword_sets: KeywordSets,
    /// AI Denoise's queue, worker and cache, shared with exports.
    ai_denoise: AiDenoiseService,
    /// Develop's vectorscope, and its worker.
    pub vectorscope: Vectorscopes,
    /// The Reference View photo's scope, and its worker.
    pub reference_scope: Vectorscopes,
    /// Develop's HDR preview and its worker.
    pub hdr_preview: HdrPreview,
    /// Develop's HDR histogram and its worker.
    pub hdr_histogram: HdrHistograms,
    /// The Tone Curve panel's histogram of what the curves take in, and its worker.
    pub curve_histogram: CurveHistograms,
    /// The Presets panel's tiles in Grid view, and their worker.
    pub preset_thumbnails: Thumbnails,
    /// The Looks tab's tiles, kept apart from the presets' so each tab keeps its own.
    pub look_thumbnails: Thumbnails,
    /// The Presets browser data model (library, compatibility, favorites, layout, Amount).
    pub presets: PresetBrowser,
    /// The Looks browser data model (filter, view, hover, reveal, cached sections).
    pub looks: LookBrowser,
    /// The Profile menu's hidden groups and favourites.
    pub profile_menu: MenuChoices,
    /// Manage Profiles job state, kept across closing and reopening the dialog.
    pub profile_jobs: ProfileJobs,
    /// Whole-window chrome hiding (F): hides chrome without altering saved panel layout.
    pub chrome: Chrome,
    /// Mutually exclusive foreground activity (dialogs, folder changes, sync batches, file ops).
    pub activity: Activity,
    /// Stored Standard previews read for the photo opening and its neighbour.
    pub stand_ins: StandIns,
    /// Background catalog autosave worker.
    pub autosave: Autosave,
    /// Active Develop gesture holds (pointer drags, key holds, timed wheel/dial holds).
    pub gestures: GestureLeases,
    /// Shared automation queue and independently configured input adapters.
    pub controls: Hub,
    /// Command revision tracking, control-surface turn state and command output jobs.
    pub automation: Automation,
    /// Gives back to the system what the app's work freed, once it goes quiet.
    freed: Release,
    /// The headless GPU (or CPU reference) renderer that exports and preview
    /// builds share: one device and one budget of its memory, and a GPU failure
    /// that turns it off for the session turns it off for both. Creating it does
    /// no GPU work; the GPU starts with the first render.
    export_backend: Arc<ExportBackend>,
    /// Reads and writes editable previews' files: for the loader and the
    /// builds; tests stand in for it.
    copies: Copies,
    /// Preferences > Raw Defaults, ready to apply; shared with the loader and the
    /// Library's previews.
    raw_defaults: Arc<DevelopDefaults>,
    /// The profile library as unedited photos' previews were last built from
    /// (`ProfileLibrary::fingerprint` of the editor's libraries): read at start and after every
    /// profile import, rather than scanned for each preview.
    profile_library: String,
    /// Per-camera cache of installed Adobe camera profile paths so the Basic
    /// panel scans Adobe's profile folders at most once per `(make, model)`.
    adobe_profiles: HashMap<(String, String), Vec<PathBuf>>,
    /// The RAW the Loupe last started loading, so one that fails is not
    /// loaded again every frame.
    loupe_tried: Option<PhotoId>,
    /// What the status line and the top bar say.
    pub messages: Messages,
    /// Cmd+Z across Library and Develop.
    pub undo_log: UndoLog,
    /// What a running catalog import or open is doing.
    catalog_work: Option<String>,
    /// Develop photo loader worker.
    pub loader: Loader,
    /// Develop preview renderer worker.
    pub renderer: Renderer,
    /// Reference View photo loader worker.
    pub reference_loader: Latest<ReferenceJob>,
    /// The open photo's neighbour, decoded ahead once the first full-size render is done.
    pub neighbour_prefetch: NeighbourPrefetch,
    /// AI Denoise's model pack installer.
    pub ai_denoise_model: ModelInstaller,
    /// Loads finished AI Denoise results for the Library's Loupe.
    pub ai_loupe: Latest<CachedLoad>,
    /// Lensfun lens database manager.
    pub lensfun: Lensfun,
    /// Extensions runtime host: inert in a test editor.
    pub extensions: ExtensionsHost,
    /// What the extensions were last told of the editor.
    pub extensions_told: ExtensionsTold,
    /// App update checker and downloader.
    pub updates: Updates,
    /// Build Standard-Sized and 1:1 Previews worker queue.
    pub preview_builds: PreviewBuilds,
    /// Build Editable Previews worker queue.
    pub editable_builds: EditableBuilds,
    /// Develop Copy/Paste settings clipboard.
    pub clipboard: Option<Clipboard>,
    /// Settings of the photo open before this one, for Paste from Previous.
    pub previous_settings: Option<TransferSettings>,
    /// Community camera profile downloads.
    pub profile_download: ProfileDownloads,
    /// Lights Out mode state.
    pub lights: Lights,
    /// Import LUTs color space choice while the dialog is open.
    pub lut_import: Option<LutSpace>,
    /// Progress of a running profile or preset import.
    pub importing: Option<Arc<ImportProgress>>,
    /// The panels each module shows (Tab, Shift+Tab, F6–F8).
    pub panels: WorkspacePanels,
    /// What the last Tab or Shift+Tab hid, and in which module.
    pub tabbed: Option<(Module, Tabbed)>,
    /// The open Develop document, its EditSession, History, snapshots, and tasks.
    pub document: Document,
    /// Headless Develop preview coordinator, zoom, HDR display tracking, and latest surface.
    pub preview: PreviewCoordinator,
    /// In-flight core host dialogs keyed by `DialogId`.
    pub pending_dialogs: PendingCoreDialogs,
    /// The active workspace module: Library or Develop.
    pub module: Module,
    /// Headless catalog browsing state and workers (present while a catalog is open).
    pub library: Option<Box<crate::app::library::core::LibraryCore>>,
    /// Persisted session state, preferences, place, and crash-recovery lock.
    pub session: SessionState,
    /// Worker event channel sender shared across background tasks.
    pub tx: Sender<Event>,
    /// Worker event channel receiver drained by the event loop.
    pub rx: Receiver<Event>,
}

/// Construction parameters for [`AppCore::new`].
pub struct AppCoreInit {
    pub wake: Wake,
    pub now: Instant,
    pub dialog_runner: DialogRunner,
    pub confirm_quit: bool,
    pub libraries: Libraries,
    pub watermarks: Watermarks,
    pub keyword_sets: KeywordSets,
    pub ai_denoise: AiDenoiseService,
    pub ai_denoise_model: ModelInstaller,
    pub ai_loupe: Latest<CachedLoad>,
    pub lensfun: Lensfun,
    pub loader: Loader,
    pub renderer: Renderer,
    pub reference_loader: Latest<ReferenceJob>,
    pub updates: Updates,
    pub preview_builds: PreviewBuilds,
    pub export_backend: Arc<ExportBackend>,
    pub copies: Copies,
    pub stand_ins: StandIns,
    pub raw_defaults: Arc<DevelopDefaults>,
    pub profile_library: String,
    pub preset_list: bool,
    pub look_list: bool,
    pub profile_menu: MenuChoices,
    pub profile_download: ProfileDownloads,
    pub panels: WorkspacePanels,
    pub session: SessionState,
    pub tx: Sender<Event>,
    pub rx: Receiver<Event>,
}

/// Configuration for [`AppCore::bootstrap`], shared by `egui` (`Editor`) and
/// the native macOS frontend (`rawmakase-macos-ffi`) so LaunchGuard, cache
/// budgets, AI Denoise, workers, control socket, keymap, extensions, and update
/// state initialize identically.
pub struct BootstrapConfig {
    pub wake: Wake,
    pub now: Instant,
    pub dialog_runner: DialogRunner,
    pub session: crate::app::preferences::session::Session,
    pub session_file: Option<PathBuf>,
    pub backend: crate::app::worker::RenderBackend,
    pub libraries: Libraries,
    /// `Some(launch)` for a real desktop launch (starts `controls`, loads
    /// `keymap.toml`, starts `extensions`, expires old 1:1 previews, remembers
    /// drives, and records `updates.launched`). `None` for isolated tests.
    pub launch: Option<crate::updates::Launch>,
    /// Whether first-run onboarding is being shown by the frontend.
    pub onboarding_shown: bool,
}

/// Output of [`AppCore::bootstrap`], carrying the initialized [`AppCore`] and
/// launch-recovery facts the frontend uses to open the initial catalog or photo.
pub struct AppBootstrap {
    pub core: Box<AppCore>,
    pub session: crate::app::preferences::session::Session,
    pub recovered: bool,
    pub place: crate::app::preferences::session::CatalogPlace,
    pub skipped_last_photo: bool,
    pub skipped_restore: bool,
    pub last: Option<PathBuf>,
    pub first_catalog: bool,
}

impl AppCore {
    /// Builds an [`AppCore`] using the single authoritative desktop bootstrap
    /// shared across frontends.
    pub fn bootstrap(config: BootstrapConfig) -> AppBootstrap {
        use crate::app::preferences::session::{CatalogPlace, LaunchGuard};
        let BootstrapConfig {
            wake,
            now,
            dialog_runner,
            session,
            session_file,
            backend,
            libraries,
            launch,
            onboarding_shown,
        } = config;
        if launch.is_some() {
            crate::app::library::volumes_core::remember_drives_in(
                crate::environment::data_dir().join("drives.json"),
            );
        }
        let onboarding_done =
            session.onboarding_done || (session_file.is_some() && !onboarding_shown);
        let (guard, recovered) = session_file
            .as_deref()
            .map_or((None, false), LaunchGuard::enter);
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
        // Only a real desktop launch checks GitHub, not an isolated test.
        let updates = Updates::new(
            &session,
            (session_file.is_some() && launch.is_some()).then(|| wake.clone()),
        );
        let last = session
            .last_path
            .clone()
            .filter(|p| p.exists())
            .filter(|p| !recovered || p.extension().is_some_and(|e| e == "rawmakase"));
        // A first launch opens the default catalog. A catalog used before that
        // is missing now (an unplugged drive) is not replaced by it.
        let first_catalog = session.last_path.is_none() && session_file.is_some();
        let (tx, rx) = std::sync::mpsc::channel();
        let copy_groups = session.copy_groups();
        let decode_cache = libraries.decoded.clone();
        decode_cache.set_limit(u64::from(session.decoded_cache_size_gib()) << 30);
        crate::catalog_environment::previews()
            .set_thumbnail_budget(u64::from(session.thumbnail_cache_size_mib()) << 20);
        decode_cache.set_folder(session.decoded_cache_folder.as_deref());
        let ai_cache = libraries.ai_denoise.clone();
        ai_cache.set_folder(session.decoded_cache_folder.as_deref());
        let ai_denoise = AiDenoiseService::new(ai_cache, crate::environment::onnx_runtime());
        ai_denoise.set_neural_engine(session.ai_denoise_neural_engine);
        let ai_loupe =
            crate::app::develop::ai_denoise_state::cached_loader(tx.clone(), wake.clone());
        let (stored_tx, stored_wake) = (std::sync::Mutex::new(tx.clone()), wake.clone());
        ai_denoise.on_stored(Arc::new(move |path| {
            let _ = stored_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .send(Event::AiDenoiseStored(path.to_path_buf()));
            stored_wake();
        }));
        let lensfun = libraries.lensfun.clone();
        let profile_library = libraries.profiles.fingerprint();
        let loader = Loader::new(
            tx.clone(),
            wake.clone(),
            decode_cache.clone(),
            libraries.clone(),
        );
        let renderer = crate::app::worker::renderer_with_backend(tx.clone(), wake.clone(), backend);
        let reference_loader = crate::app::worker::reference_loader(
            tx.clone(),
            wake.clone(),
            decode_cache,
            libraries.clone(),
        );
        let standard_preview_size = session.standard_preview_size();
        let discard_one_to_one_after = session.discard_one_to_one_after();
        let export_backend = Arc::new(crate::environment::export_backend());
        let stand_in_tx = tx.clone();
        let stand_ins = StandIns::new(
            move |stand_in| {
                let _ = stand_in_tx.send(Event::StandIn(Box::new(stand_in)));
            },
            wake.clone(),
            crate::catalog_environment::previews().clone(),
        );
        let mut session_state = SessionState::new(
            &session,
            session_file,
            guard,
            place.clone(),
            onboarding_done,
            copy_groups.unwrap_or_default(),
            recovered,
        );
        let zoom = crate::app::view::zoom::Zoom::from_session(session.zoom_level);
        session_state.zoom_level = session.zoom_level.map(|_| zoom.level);
        let mut core = Box::new(Self::new(AppCoreInit {
            wake,
            now,
            dialog_runner,
            confirm_quit: session.confirm_quit,
            libraries: libraries.clone(),
            watermarks: crate::environment::watermarks(),
            keyword_sets: crate::environment::keyword_sets(),
            ai_denoise,
            ai_denoise_model: ModelInstaller::new(crate::environment::ai_denoise_model()),
            ai_loupe,
            lensfun: Lensfun::suggesting(!session.no_lensfun_suggestions, lensfun.clone()),
            loader,
            renderer,
            reference_loader,
            updates,
            preview_builds: PreviewBuilds::new(
                standard_preview_size,
                discard_one_to_one_after,
                export_backend.clone(),
            ),
            export_backend,
            copies: crate::app::worker::editable_preview::decoder(libraries),
            stand_ins,
            raw_defaults: Arc::new(
                DevelopDefaults::load(session.raw_defaults.clone()).with_lensfun(lensfun),
            ),
            profile_library,
            preset_list: session.preset_list,
            look_list: session.look_list,
            profile_menu: MenuChoices {
                hidden_groups: session.hidden_profile_groups.clone(),
                favorites: session.favorite_profiles.clone(),
            },
            profile_download: ProfileDownloads::with_dismissed(
                session.dismissed_community_profiles.clone(),
            ),
            panels: session.panels,
            session: session_state,
            tx,
            rx,
        }));
        if let Some(launch) = launch {
            core.controls = Hub::start(core.wake.clone());
            core.keymap = KeymapFile::load(KeymapFile::path_in_data_dir());
            if let Some(report) = core.keymap.report() {
                if core.keymap.editable() {
                    core.messages.warn(report);
                } else {
                    core.messages.fail(report);
                }
            }
            core.start_extensions_core();
            core.expire_previews_core();
            core.updates.launched(launch, &mut core.messages);
        }
        AppBootstrap {
            core,
            session,
            recovered,
            place,
            skipped_last_photo,
            skipped_restore,
            last,
            first_catalog,
        }
    }

    /// Starts the extension host on the user's data folder and syncs enabled
    /// extensions' dynamic commands into the keymap.
    pub fn start_extensions_core(&mut self) {
        self.extensions = ExtensionsHost::start(&crate::environment::data_dir(), self.wake.clone());
        self.sync_extension_commands_core();
        for error in self.extensions.take_errors() {
            self.messages.warn(format!("Extensions: {error}"));
        }
    }

    /// Synchronizes enabled extensions' dynamic commands into `self.keymap`.
    pub fn sync_extension_commands_core(&mut self) {
        if self.extensions_told.commands != self.extensions.revision() {
            self.extensions_told.commands = self.extensions.revision();
            self.keymap.set_dynamic(self.extensions.commands());
        }
    }

    /// Applies the session's "Automatically Discard 1:1 Previews" policy.
    pub fn expire_previews_core(&mut self) {
        use crate::app::library::preview_build_worker::Op;
        use crate::catalog::preview_cache::PreviewKind;
        let expire = self.preview_builds.discard_one_to_one_after.map(|days| {
            Op::Expire(
                PreviewKind::OneToOne,
                Duration::from_secs(u64::from(days) * 86_400),
            )
        });
        let wake = self.wake.clone();
        self.preview_builds.builder(&wake).replace_expiry(expire);
    }

    /// The default catalog path beside the active session file (or in the data
    /// folder).
    pub fn default_catalog(&self) -> PathBuf {
        self.session
            .file()
            .and_then(std::path::Path::parent)
            .map_or_else(crate::environment::data_dir, std::path::Path::to_path_buf)
            .join("Photos.rawmakase")
    }

    /// Builds an [`AppCore`] from already-resolved UI-free services and host hooks.
    pub fn new(init: AppCoreInit) -> Self {
        use crate::app::presets::thumbnails::Kind;
        let wake = init.wake;
        let presets = PresetBrowser::new(
            init.libraries.presets.load_favorites(),
            init.libraries.presets.load_layout(),
            if init.preset_list {
                PresetView::List
            } else {
                PresetView::Grid
            },
        );
        let looks = LookBrowser {
            view: if init.look_list {
                PresetView::List
            } else {
                PresetView::Grid
            },
            ..Default::default()
        };
        Self {
            vectorscope: Vectorscopes::new(wake.clone()),
            reference_scope: Vectorscopes::new(wake.clone()),
            hdr_preview: HdrPreview::new(wake.clone()),
            hdr_histogram: HdrHistograms::new(wake.clone()),
            curve_histogram: CurveHistograms::new(wake.clone()),
            preset_thumbnails: Thumbnails::new(wake.clone(), Kind::Preset),
            look_thumbnails: Thumbnails::new(wake.clone(), Kind::Look),
            presets,
            looks,
            profile_menu: init.profile_menu,
            profile_jobs: ProfileJobs::default(),
            chrome: Chrome::default(),
            activity: Activity::default(),
            wake,
            host: HostState::occluded(init.now),
            tick_now: None,
            schedule: ScheduleAccumulator::default(),
            dialog_runner: init.dialog_runner,
            close: CloseGuard::new(init.confirm_quit),
            keymap: KeymapFile::defaults(),
            libraries: init.libraries,
            watermarks: init.watermarks,
            keyword_sets: init.keyword_sets,
            ai_denoise: init.ai_denoise,
            stand_ins: init.stand_ins,
            autosave: Autosave::default(),
            gestures: GestureLeases::default(),
            controls: Hub::inactive(),
            automation: Automation::default(),
            freed: Release::default(),
            export_backend: init.export_backend,
            copies: init.copies,
            raw_defaults: init.raw_defaults,
            profile_library: init.profile_library,
            adobe_profiles: HashMap::new(),
            loupe_tried: None,
            messages: Messages::starting_with("Pick a photo in the Library to begin"),
            undo_log: UndoLog::default(),
            catalog_work: None,
            loader: init.loader,
            renderer: init.renderer,
            reference_loader: init.reference_loader,
            neighbour_prefetch: NeighbourPrefetch::default(),
            ai_denoise_model: init.ai_denoise_model,
            ai_loupe: init.ai_loupe,
            lensfun: init.lensfun,
            extensions: ExtensionsHost::inert(),
            extensions_told: ExtensionsTold::default(),
            updates: init.updates,
            preview_builds: init.preview_builds,
            editable_builds: EditableBuilds::default(),
            clipboard: None,
            previous_settings: None,
            profile_download: init.profile_download,
            lights: Lights::default(),
            lut_import: None,
            importing: None,
            panels: init.panels,
            tabbed: None,
            document: Document::with_undo_log(),
            preview: PreviewCoordinator::default(),
            pending_dialogs: PendingCoreDialogs::default(),
            module: Module::Develop,
            library: None,
            session: init.session,
            tx: init.tx,
            rx: init.rx,
        }
    }

    /// Active monotonic clock reading: `host.now` while inside a tick or frame
    /// pass, or [`Instant::now`] when called directly outside a tick.
    pub fn now(&self) -> Instant {
        self.tick_now.unwrap_or_else(Instant::now)
    }

    /// Enters a tick or frame pass with `host`, returning the previous active
    /// clock reading to restore in [`Self::end_tick`].
    pub fn begin_tick(&mut self, host: HostState) -> Option<Instant> {
        let prev_now = self.tick_now.replace(host.now);
        self.host = host;
        prev_now
    }

    /// Leaves a tick or frame pass, draining accumulated wake requests against
    /// `now` and restoring `prev_now`.
    pub fn end_tick(&mut self, prev_now: Option<Instant>, now: Instant) -> TickSchedule {
        let schedule = self.schedule.drain(now);
        self.tick_now = prev_now;
        schedule
    }

    /// Ask the host to schedule the next display frame (never spin synchronously).
    pub fn schedule_frame(&mut self) {
        self.schedule.request_frame();
    }

    /// Ask the host to wake no later than `at`.
    pub fn schedule_at(&mut self, at: Instant) {
        self.schedule.request_at(at);
    }

    /// Registers or extends timed gesture lease `id` until `deadline` and
    /// schedules a host wake at `deadline` atomically.
    pub fn hold_timed_gesture(&mut self, id: crate::edit_session::GestureId, deadline: Instant) {
        self.gestures.hold_until(id, deadline);
        self.schedule.request_at(deadline);
    }

    /// Clears all gesture leases and any active control-surface dial turn
    /// together (for document open/close or catalog switches).
    pub fn clear_gesture_holds(&mut self) {
        self.gestures.clear();
        self.automation.end_turn();
    }

    /// Ask the host to wake after `delay` from [`Self::now`].
    pub fn schedule_after(&mut self, delay: Duration) {
        let now = self.now();
        self.schedule.request_after(now, delay);
    }

    /// Ask the host to wake immediately: accumulates a next-frame request while
    /// inside a tick, and invokes [`Self::wake`] directly when called outside one.
    pub fn wake_now(&mut self) {
        self.schedule.request_frame();
        if self.tick_now.is_none() {
            (self.wake)();
        }
    }

    /// Ask the host to wake no later than `delay` from [`Self::now`].
    pub fn wake_after(&mut self, delay: Duration) {
        if delay.is_zero() {
            self.wake_now();
        } else {
            self.schedule_after(delay);
        }
    }

    /// Last host snapshot delivered to the tick loop.
    pub fn host(&self) -> HostState {
        self.host
    }

    /// Presents a host file/folder/save dialog via the configured runner.
    pub fn run_dialog(
        &self,
        request: crate::app::shell::host::HostRequest,
        origin: DialogOrigin,
        complete: Box<dyn FnOnce(crate::app::shell::host::HostDialogResult) + Send>,
    ) {
        (self.dialog_runner)(request, origin, complete);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_dialog_runner(&mut self, runner: DialogRunner) {
        self.dialog_runner = runner;
    }

    /// Polls freed-memory release at `now`, returning how long until the next check.
    pub fn poll_freed(&mut self, now: Instant) -> Option<Duration> {
        self.freed.poll_at(now)
    }

    /// Shared headless export / preview-build backend.
    pub fn export_backend(&self) -> &Arc<ExportBackend> {
        &self.export_backend
    }

    /// Editable-preview reader/writer handle.
    pub fn copies(&self) -> &Copies {
        &self.copies
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_copies_for_test(&mut self, copies: Copies) {
        self.copies = copies;
    }

    /// Keyword sets offered to each open catalog.
    pub fn keyword_sets(&self) -> &KeywordSets {
        &self.keyword_sets
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_keyword_sets_for_test(&mut self, sets: KeywordSets) {
        self.keyword_sets = sets;
    }

    /// Shared AI Denoise queue, worker and cache.
    pub fn ai_denoise(&self) -> &AiDenoiseService {
        &self.ai_denoise
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_ai_denoise_for_test(&mut self, service: AiDenoiseService) {
        self.ai_denoise = service;
    }

    /// Per-camera cache of installed Adobe camera profile paths.
    pub fn adobe_profiles_mut(&mut self) -> &mut HashMap<(String, String), Vec<PathBuf>> {
        &mut self.adobe_profiles
    }

    /// The RAW the Loupe last tried to load.
    pub fn loupe_tried(&self) -> Option<PhotoId> {
        self.loupe_tried
    }

    /// Records the RAW the Loupe last tried to load.
    pub fn set_loupe_tried(&mut self, id: Option<PhotoId>) {
        self.loupe_tried = id;
    }

    /// Status text of a running catalog import or open, if any.
    pub fn catalog_work(&self) -> Option<&str> {
        self.catalog_work.as_deref()
    }

    /// Updates the running catalog import/open status text.
    pub fn set_catalog_work(&mut self, work: Option<String>) {
        self.catalog_work = work;
    }

    /// The saved watermarks, the data folder's, and their fonts.
    pub fn watermarks(&self) -> Watermarks {
        self.watermarks.clone()
    }

    /// Active Preferences > Raw Defaults shared with the loader, Library
    /// previews, exports and sync batches.
    pub fn raw_defaults(&self) -> &Arc<DevelopDefaults> {
        &self.raw_defaults
    }

    /// Replaces the active Raw Defaults snapshot.
    pub fn set_raw_defaults(&mut self, defaults: Arc<DevelopDefaults>) {
        self.raw_defaults = defaults;
    }

    /// Cached fingerprint of `self.libraries.profiles` as previews were last
    /// built from it.
    pub fn profile_library(&self) -> &str {
        &self.profile_library
    }

    /// Recomputes and caches the fingerprint of `self.libraries.profiles` after
    /// profile imports, downloads or edits.
    pub fn refresh_profile_library(&mut self) -> &str {
        self.profile_library = self.libraries.profiles.fingerprint();
        &self.profile_library
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_profile_library_for_test(&mut self, fingerprint: String) {
        self.profile_library = fingerprint;
    }

    /// Sets whether Develop's edit vectorscope is currently shown; hiding
    /// cancels in-flight work and releases the worker's photo copy.
    pub fn set_vectorscope_shown(&mut self, shown: bool) {
        self.vectorscope.set_shown(shown);
    }

    /// Sets whether the Reference View vectorscope ghost is currently shown.
    pub fn set_reference_scope_shown(&mut self, shown: bool) {
        self.reference_scope.set_shown(shown);
    }

    /// Sets whether the Presets thumbnail grid is currently shown.
    pub fn set_preset_thumbnails_shown(&mut self, shown: bool) {
        self.preset_thumbnails.set_shown(shown);
    }

    /// Sets whether the Looks thumbnail grid is currently shown.
    pub fn set_look_thumbnails_shown(&mut self, shown: bool) {
        self.look_thumbnails.set_shown(shown);
    }

    /// Sets whether the Tone Curve input histogram is currently shown.
    pub fn set_curve_histogram_shown(&mut self, shown: bool) {
        self.curve_histogram.set_shown(shown);
    }

    /// Releases any HDR preview slot not marked active in `active` (keeping
    /// `Slot::Whole` pinned for Fit).
    pub fn sync_hdr_preview_slots(&mut self, active: [bool; hdr_preview::SLOTS]) {
        self.hdr_preview.sync_slots(active);
    }

    /// Stops both vectorscope workers during exit.
    pub fn stop_vectorscopes(&mut self) -> Vec<Stopping> {
        vec![self.vectorscope.stop(), self.reference_scope.stop()]
    }

    /// Stops both preset and look thumbnail workers during exit.
    pub fn stop_thumbnails(&mut self) -> Vec<Stopping> {
        vec![self.preset_thumbnails.stop(), self.look_thumbnails.stop()]
    }

    /// Stops the stand-in preview reader during exit.
    pub fn stop_stand_ins(&mut self) -> [Stopping; 2] {
        self.stand_ins.stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell::host::{HostState, noop_wake};
    use crate::app::worker::editable_preview::decoder;
    use std::sync::Arc;

    fn test_core(now: Instant) -> AppCore {
        let libraries = crate::environment::libraries();
        let ai_denoise = AiDenoiseService::new(
            libraries.ai_denoise.clone(),
            crate::environment::onnx_runtime(),
        );
        let export_backend = Arc::new(crate::environment::export_backend());
        let wake = noop_wake();
        let (tx, rx) = std::sync::mpsc::channel();
        let stand_ins = StandIns::new(
            |_| {},
            wake.clone(),
            crate::catalog_environment::previews().clone(),
        );
        let raw_defaults = Arc::new(
            DevelopDefaults::load(Default::default()).with_lensfun(libraries.lensfun.clone()),
        );
        let profile_library = libraries.profiles.fingerprint();
        let copies = decoder(libraries.clone());
        let loader = Loader::new(
            tx.clone(),
            wake.clone(),
            libraries.decoded.clone(),
            libraries.clone(),
        );
        let renderer = crate::app::worker::renderer_with_backend(
            tx.clone(),
            wake.clone(),
            crate::app::worker::RenderBackend::Cpu,
        );
        let reference_loader = crate::app::worker::reference_loader(
            tx.clone(),
            wake.clone(),
            libraries.decoded.clone(),
            libraries.clone(),
        );
        let ai_loupe =
            crate::app::develop::ai_denoise_state::cached_loader(tx.clone(), wake.clone());
        let lensfun = Lensfun::suggesting(true, libraries.lensfun.clone());
        let preview_builds = PreviewBuilds::new(
            crate::session::DEFAULT_STANDARD_SIZE,
            crate::session::DEFAULT_DISCARD_DAYS,
            export_backend.clone(),
        );
        let session = SessionState::new(
            &crate::app::preferences::session::Session::default(),
            None,
            None,
            Default::default(),
            true,
            Default::default(),
            false,
        );
        AppCore::new(AppCoreInit {
            wake,
            now,
            dialog_runner: Arc::new(|_, _, _| {}),
            confirm_quit: false,
            libraries,
            watermarks: crate::environment::watermarks(),
            keyword_sets: crate::environment::keyword_sets(),
            ai_denoise,
            ai_denoise_model: ModelInstaller::new(crate::environment::ai_denoise_model()),
            ai_loupe,
            lensfun,
            loader,
            renderer,
            reference_loader,
            updates: Updates::default(),
            preview_builds,
            export_backend,
            copies,
            stand_ins,
            raw_defaults,
            profile_library,
            preset_list: false,
            look_list: false,
            profile_menu: MenuChoices::default(),
            profile_download: ProfileDownloads::default(),
            panels: WorkspacePanels::default(),
            session,
            tx,
            rx,
        })
    }

    #[test]
    fn app_core_runs_tick_clock_and_schedule_without_egui() {
        let t0 = Instant::now();
        let mut core = test_core(t0);

        let t1 = t0 + Duration::from_secs(5);
        let prev = core.begin_tick(HostState::visible_at(t1));
        assert_eq!(core.now(), t1);

        core.schedule_after(Duration::from_millis(250));
        core.schedule_frame();
        let schedule = core.end_tick(prev, t1);

        assert!(schedule.immediate);
        assert_eq!(schedule.next_deadline, Some(Duration::from_millis(250)));

        // Draining again with no new requests yields an idle schedule.
        let t2 = t1 + Duration::from_secs(1);
        let prev2 = core.begin_tick(HostState::occluded(t2));
        let idle = core.end_tick(prev2, t2);
        assert!(!idle.immediate);
        assert_eq!(idle.next_deadline, None);
    }

    #[test]
    fn app_core_visibility_and_stop_workers_cleanly() {
        let mut core = test_core(Instant::now());
        core.set_vectorscope_shown(false);
        core.set_reference_scope_shown(false);
        core.set_preset_thumbnails_shown(false);
        core.set_look_thumbnails_shown(false);
        core.set_curve_histogram_shown(false);
        core.sync_hdr_preview_slots([false; hdr_preview::SLOTS]);
        assert_eq!(core.stop_vectorscopes().len(), 2);
        assert_eq!(core.stop_thumbnails().len(), 2);
        let _ = core.hdr_preview.stop();
        let _ = core.hdr_histogram.stop();
        let _ = core.curve_histogram.stop();
        let _ = core.stop_stand_ins();
    }
}
