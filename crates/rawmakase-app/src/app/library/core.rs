//! Headless catalog browsing state and workers, independent of `egui`.
use super::availability;
use super::descriptive;
use super::facets;
use super::filter;
use super::folder_selection;
use super::outbox;
use super::place::{self, Place};
use super::previews::edits;
use super::previews::source::{EditSource, PreviewAi, PreviewDefaults};
use super::refusal::{
    self, DevelopSource, Refusal, RenderedFrom, Unusable, availability_refusal, develop_refusal,
};
use super::requests::{DeleteKey, FileRequest};
use super::screen::{self, ScreenSlot};
use super::selection_state;
use super::sidecar_writer;
use super::smart;
use super::sort;
use super::textures::{self, PreviewSlot, SlotDemand};
use super::undo_commands;
use super::volumes_core as volumes;
use crate::app::formatting::plural;
use crate::app::preferences::display_profile::DisplayProfile;
use crate::catalog::{Catalog, FolderId, Photo, PhotoId, RootId};
use crate::catalog_session::{CatalogSession, Committed, Opened};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_LIBRARY_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// How the Library shows its photos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Grid,
    Loupe,
    Compare,
    Survey,
    /// Lightroom Classic's People view: the faces found, by person.
    People,
}

impl View {
    pub const ALL: [Self; 5] = [
        Self::Grid,
        Self::Loupe,
        Self::Compare,
        Self::Survey,
        Self::People,
    ];
}

/// What the preview cache holds for the active developed photo in the Library
/// Loupe, looked up once per photo, edit stamp and cache revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoupeStored {
    pub photo: PhotoId,
    pub path: PathBuf,
    pub available: bool,
    pub edit_stamp: u64,
    /// The edit's preview identity (`preview_build::preview_identity`), or empty
    /// when the edit could not be read.
    pub identity: String,
    /// Whether a current Standard preview is cached for `(path, identity)`.
    pub has_standard: bool,
    /// Pixel dimensions of the cached 1:1 preview when present, used to serve
    /// zoomed/magnified views and to compute Fit zoom accurately before any
    /// zoomed region is decoded.
    pub one_to_one_size: Option<[u32; 2]>,
    /// Whether the photo's edit enables HDR output (so an HDR display renders
    /// live instead of showing an SDR JPEG preview).
    pub hdr_enabled: bool,
    /// Whether the photo's edit requires live Develop rendering on any display
    /// (for example, a RAW edit that renders AI Denoise, which preview builds
    /// omit).
    pub requires_live: bool,
    /// Whether loading the stored Standard preview failed after lookup (evicted
    /// or corrupt), forcing live fallback for an online photo.
    pub standard_failed: bool,
    /// Whether loading the stored 1:1 preview failed after lookup (evicted or
    /// corrupt), forcing live fallback for an online photo.
    pub one_to_one_failed: bool,
    /// Whether this online developed photo should currently be drawn by the
    /// Loupe's own viewer rather than Develop's live viewport.
    pub use_stored: bool,
    /// The neighbor lookup inputs checked when computing [`Self::next`]:
    /// `(photo, path, edit_stamp, has_unsaved)`. Kept separately from `next` so
    /// a neighbor without a cached preview doesn't miss the cache every frame.
    pub next_checked: Option<(PhotoId, PathBuf, u64, bool)>,
    /// Whether an HDR display was active when [`Self::next`] was evaluated.
    pub next_hdr_display: bool,
    /// The next photo in the direction of travel, when it also has a current
    /// stored preview ready for background prefetch.
    pub next: Option<(PhotoId, PathBuf, String)>,
}

impl LoupeStored {
    /// Non-empty stored preview identity.
    pub fn identity(&self) -> Option<&str> {
        (!self.identity.is_empty()).then_some(self.identity.as_str())
    }
    /// Whether a cached preview is available to draw at Fit in the Loupe.
    fn can_show_fit(&self) -> bool {
        !self.identity.is_empty()
            && ((self.has_standard && !self.standard_failed)
                || (self.one_to_one_size.is_some() && !self.one_to_one_failed))
    }
    /// Whether a cached 1:1 preview is available to zoom or magnify in the Loupe.
    pub fn can_zoom_stored(&self) -> bool {
        !self.identity.is_empty() && self.one_to_one_size.is_some() && !self.one_to_one_failed
    }
    /// Whether an online developed photo can be served by the Loupe's own viewer
    /// without opening Develop's live pipeline.
    pub fn can_serve_online(&self, needs_one_to_one: bool, hdr_display: bool) -> bool {
        if self.requires_live || (self.hdr_enabled && hdr_display) {
            return false;
        }
        if needs_one_to_one {
            self.can_zoom_stored()
        } else {
            self.can_show_fit()
        }
    }
}

/// Signals accumulated by headless [`LibraryCore`] mutations for a frontend UI
/// adapter (`LibraryUi`) to drain before drawing.
#[derive(Default)]
pub struct LibraryUiSignals {
    pub sidebar_trees_dirty: bool,
    pub copy_names_clear: bool,
    pub fields_clear: bool,
    pub fields_reload: bool,
    pub compare_restored: bool,
    pub gpu_prune_previews: bool,
    pub gpu_prune_screen: bool,
    pub gpu_prune_zoom: bool,
    /// The defaults photos are developed with changed: Compare looks its
    /// photos' 1:1 previews up again.
    pub one_to_one_stale: bool,
    pub display_changed: Option<DisplayProfile>,
    pub renewed_files: Vec<PathBuf>,
    pub open_auto_stack: bool,
    pub open_save_quick: bool,
    /// Finding people let go of what it held (turned off, perhaps in another
    /// window): the face being named over the Loupe and the faces' cut-outs go.
    pub people_forgotten: bool,
    /// More photos are online: face cut-outs that couldn't be made are tried again.
    pub people_crops_retry: bool,
}

pub struct LibraryCore {
    pub instance_id: u64,
    /// The open catalog and the photos, folders and collections read from it.
    pub session: CatalogSession,
    /// The active photo and the photos selected with it.
    pub selection: selection_state::Selection,
    /// The external editors' names, for the photo menu's Edit In.
    pub external_editors: std::sync::Arc<[String]>,
    /// Active Library view mode (Grid, Loupe, Compare, or Survey).
    pub view: View,
    /// Whether the Auto-Stack modal is currently open in the frontend (pauses
    /// automatic import stacking while open).
    pub auto_stack_modal_open: bool,
    /// Grid columns last frame, for Up and Down.
    pub grid_columns: usize,
    /// Whole grid rows the view showed last frame, for Page Up and Page Down.
    pub grid_page_rows: usize,
    /// Scroll the grid to the active photo, after a key moved it.
    pub scroll_to_active: bool,
    /// Whether the folders missing on this computer were reported since the
    /// catalog opened.
    pub missing_noted: bool,
    pub volumes: volumes::Volumes,
    /// Last mount/root locality snapshot passed to `request_ahead` and its
    /// monotonic version, so `ahead_scan` revisits previously filtered photos
    /// whenever mount locality changes.
    ahead_locality: volumes::AheadLocality,
    ahead_locality_version: u64,
    /// The source and filter bar; `visible` is their result.
    pub filters: filter::Filters,
    /// The folders shown, as tree keys (none is All Photographs).
    pub selected_folders: folder_selection::FolderSelection,
    /// Show Photos in Subfolders: whether a folder shows its subfolders'
    /// photos too; see `show_subfolders`.
    pub subfolders_shown: bool,
    pub expanded: HashSet<String>,
    /// The text typed in Filter Folders, kept for this Library only.
    pub folder_filter: String,
    /// A folder row to scroll into view once it is drawn, by key.
    pub scroll_to_folder: Option<String>,
    /// Folders renamed or moved: each one's tree key there as planned, and
    /// its catalog folders by the keys that gave them, until the catalog is
    /// read again and names them as the disk does there.
    pub following: Vec<(String, Vec<(FolderId, String)>)>,
    /// The tree key of the folder New Folder Inside was last asked in,
    /// unfolded once the folder is made.
    pub new_folder_in: Option<String>,
    /// The sort order's keys from the catalog (see `Sort::keys`), kept until
    /// edits or sizes change them.
    pub sort_keys: Option<(sort::Sort, sort::Keys)>,
    /// Grid cells' photo info, read once per photo while expanded cells
    /// show it.
    pub cell_info: HashMap<PhotoId, Option<crate::metadata::PhotoInfo>>,
    /// Every photo's camera, lens and settings for the Metadata filter and
    /// the search, read once they are needed.
    pub facets: facets::Cache,
    /// Smart collections' members, as last taken from the session.
    pub smart: smart::Smart,
    /// Undoable Library changes queued until drained into `AppCore::undo_log`.
    pub changes: undo_commands::LibraryChanges,
    /// Counts changes to the photos shown, their order or their metadata,
    /// so the filmstrip notices a change made after it was drawn.
    pub shown_version: u64,
    /// Indices into `photos` of the ones shown, in display order.
    pub visible: Vec<usize>,
    pub availability: availability::Availability,
    pub wake: crate::app::shell::host::Wake,
    pub cache: textures::PreviewTextures,
    /// What the Library asked the editor to do, in order ([`outbox`]).
    pub outbox: outbox::Outbox,
    /// After a synchronization added photos, the status bar offers to show
    /// them.
    pub offer_previous_import: bool,
    /// Photos rendered at the size Compare and Survey show them.
    pub screen: screen::ScreenPreviews,
    /// Which way the Loupe last moved, so the photo after is prepared ahead.
    pub loupe_direction: i32,
    /// The folders' sort and direction while a collection with its own is
    /// shown; they come back when it is left. `None` when no collection is.
    pub folder_sort: Option<(sort::Sort, bool)>,
    /// Stack Camera Bursts for photos added: what was read of batches still
    /// to be stacked, until they can be.
    pub import_bursts: Option<crate::catalog_session::BurstsRead>,
    /// Times photo info read from files was saved, so views know to refresh.
    pub info_saves: u64,
    /// The hovered grid photo's info, for its tooltip.
    pub hover_info: Option<(PhotoId, Option<crate::metadata::PhotoInfo>)>,
    /// The active photo's info, as last read from the catalog.
    pub info: Option<(PhotoId, Option<crate::metadata::PhotoInfo>)>,
    /// A photo to keep in place in the grid after a re-sort, with its
    /// position before it.
    pub keep_in_place: Option<(PhotoId, usize)>,
    /// Positions in `visible` the grid drew last frame; all until it is drawn.
    pub grid_shown: std::ops::Range<usize>,
    /// External volumes attached at the last check, to notice one returning;
    /// None before the first check.
    pub attached: Option<HashSet<crate::platform::volume::Volume>>,
    pub messages: crate::app::shell::messages_state::Messages,
    /// Preview reads, and those below, are held off while a file operation
    /// holds the catalog: nothing starts them until it lets go.
    pub reads_suspended: bool,
    /// The background reads, the sidecar writer and Read Metadata are held off
    /// for as long, also once previews are read again
    /// ([`Self::resume_preview_reads`]).
    pub(crate) background_held: bool,
    /// What the preview cache holds for the active developed photo in the Loupe,
    /// as the editor works it out.
    pub loupe_stored: Option<LoupeStored>,
    /// Photos whose Develop edits are currently queued or retained on the
    /// background autosave worker (not yet persisted to SQLite), so
    /// [`Self::develops`] treats an online JPEG/PNG/TIFF with its first pending
    /// edit as developed immediately when opening Library Loupe.
    pub(crate) unsaved_edits: HashSet<PhotoId>,
    /// Background prober and bounded cache for Develop refusals (`raster::probe`
    /// and offline editable-preview checks), keeping filesystem I/O off the UI thread.
    refusal_probe: refusal::RefusalProbe,
    /// Monotonic revision bumped whenever editable-preview records or catalog
    /// photo lists change, discarding stale in-flight refusal probe results.
    editable_previews_revision: u64,
    /// Error reading editable-preview records during the last catalog refresh, if any.
    editable_previews_error: Option<String>,
    /// The editable previews the catalog records, by master photo, as read when
    /// the Library last filtered or was told of a build, discard or change.
    pub editable_previews: HashMap<PhotoId, crate::catalog::EditablePreview>,
    /// Read Metadata from Files while it reads.
    pub reread: Option<descriptive::Reread>,
    /// Read Metadata from Files finished since the editor last asked, with the
    /// photos whose stored develop edits changed (for preview refresh and
    /// reopening Develop).
    pub(crate) reread_finished: Option<Vec<PhotoId>>,
    /// The photos the last Read Metadata from Files left as they were, and
    /// those it read in part, "path: why", until the editor shows them.
    pub(crate) reread_left_out: (Vec<String>, Vec<String>),
    /// Background XMP sidecar writer for automatic sync and manual Save Metadata to Files.
    pub sidecar_writer: sidecar_writer::SidecarWriter,
    /// What photos without an edit are previewed with (see `set_defaults`).
    pub defaults: PreviewDefaults,
    /// Deferred invalidation signals for frontend UI adapters.
    pub ui_signals: LibraryUiSignals,
    /// Paths whose cached previews were rewritten or purged and whose prepared
    /// Develop stand-ins should be forgotten by [`crate::app::core::AppCore`].
    stand_in_renewed: Vec<PathBuf>,
    /// Finding people: the scan and grouping.
    pub people: super::people::People,
    /// Shared extension filter host for Library edited previews, badges, and usage counts.
    pub extension_filters: crate::app::extensions::filters::FilterHost,
    extension_filters_gen: u64,
    /// How HDR edits render Library previews and thumbnails.
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
    /// Cached per-photo extension filter badge (`(generation, photo_id -> Option<FilterNotice>)`).
    filter_badges_cache: std::cell::RefCell<(
        u64,
        HashMap<PhotoId, Option<crate::develop::filters::FilterNotice>>,
    )>,
    /// Cached per-extension photo usage counts (`extension_id -> count`), invalidated
    /// whenever catalog edits or photo lists change.
    filter_usage_counts_cache: std::cell::RefCell<Option<HashMap<String, usize>>>,
    /// Photos whose edits were written since the Library last read whether
    /// each is edited ([`Self::read_edits`]).
    /// Reading whether photos are edited failed and the failure is shown.
    edits_unreadable: bool,
    /// Cached built-in + custom color labels, keyed by `session.query_revision()`.
    labels_cache: std::cell::RefCell<Option<(u64, Vec<String>)>>,
    /// The first volume survey answered while the initial availability scan was
    /// still running: if any photo still lands offline when that scan ends,
    /// recheck once rather than restarting the in-flight scan immediately.
    pub(super) recheck_on_availability: bool,
    /// A folder location was just relinked or cleared: report how many photos
    /// are available once the asynchronous availability scan finishes.
    pub(super) report_relink_availability: bool,
    /// The user explicitly ran Find Missing Photos: report the full-catalog
    /// missing count (and switch to Offline Photographs when any are missing)
    /// once the scan finishes.
    pub(super) report_missing_check: bool,
    /// Last foreground Develop-load state passed to [`Self::sync_availability_pause`].
    document_loading: bool,
    /// Last heavy foreground-work flag (`Loader`, `ReferenceLoader`, exports,
    /// merges, preview/editable builds) passed to [`Self::sync_background_pause`].
    heavy_work_busy: bool,
    /// Last Preferences › Catalog › Pause checksums switch state passed to
    /// [`Self::sync_background_pause`].
    checksums_user_paused: bool,
    /// Whether the catalog's initial availability check has been started.
    /// Deferred on app launch until session source restoration finishes so the
    /// restored folder (not unfiltered All Photographs) is prioritized first.
    initial_check_started: bool,
    /// Photos the editor is about to write an edit to (Auto Sync's steps
    /// waiting or being written), as [`Self::set_edits_coming`] last gave them.
    edits_coming: HashSet<PhotoId>,
    /// Photos Auto Sync would write the open photo's next edit to, as
    /// [`Self::set_edits_linked`] last gave them.
    edits_linked: HashSet<PhotoId>,
}

/// Maximum visible photos scanned for startup priority directories before the
/// first Grid draw measures the viewport.
const INITIAL_PRIORITY_PHOTOS: usize = 40;
/// Maximum unique startup priority directories before the first Grid draw,
/// preventing All Photographs from queueing hundreds of remote folders at launch.
const INITIAL_PRIORITY_DIRS: usize = 16;

impl LibraryCore {
    pub fn new_inner(
        opened: Opened,
        waker: crate::app::shell::host::Wake,
        libraries: &crate::libraries::Libraries,
        prechecked_availability: Option<HashSet<PathBuf>>,
    ) -> Self {
        Self::new_with_check(opened, waker, libraries, prechecked_availability, true)
    }

    fn new_with_check(
        opened: Opened,
        waker: crate::app::shell::host::Wake,
        libraries: &crate::libraries::Libraries,
        prechecked_availability: Option<HashSet<PathBuf>>,
        start_check: bool,
    ) -> Self {
        let Opened {
            mut session,
            not_compacted,
            upgraded,
        } = opened;
        session.wake_with(waker.clone());
        session.set_lens_profiles(libraries.lenses.clone());
        let screen = screen::ScreenPreviews::new(waker.clone());
        screen.set_libraries(libraries);
        screen.set_ai_cache(&libraries.ai_denoise);
        screen.set_ai_upscale_cache(&libraries.ai_upscale);
        let cache = textures::PreviewTextures::new(waker.clone());
        cache.edit_tx.set_libraries(libraries.clone());
        cache.edit_tx.set_ai_cache(libraries.ai_denoise.clone());
        cache
            .edit_tx
            .set_ai_upscale_cache(libraries.ai_upscale.clone());
        let sidecar_writer = sidecar_writer::SidecarWriter::new(
            session.catalog().location().clone(),
            waker.clone(),
            libraries.clone(),
        );
        let mut s = Self {
            instance_id: NEXT_LIBRARY_INSTANCE.fetch_add(1, Ordering::Relaxed),
            session,
            selection: Default::default(),
            external_editors: std::sync::Arc::from(Vec::new()),
            view: View::Grid,
            auto_stack_modal_open: false,
            grid_columns: 1,
            grid_page_rows: 1,
            scroll_to_active: false,
            missing_noted: false,
            volumes: Default::default(),
            ahead_locality: Default::default(),
            ahead_locality_version: 0,
            filters: Default::default(),
            selected_folders: Default::default(),
            subfolders_shown: true,
            expanded: HashSet::new(),
            folder_filter: String::new(),
            scroll_to_folder: None,
            following: Vec::new(),
            new_folder_in: None,
            sort_keys: None,
            cell_info: HashMap::new(),
            facets: Default::default(),
            smart: Default::default(),
            changes: Default::default(),
            shown_version: 0,
            visible: Vec::new(),
            availability: Default::default(),
            wake: waker.clone(),
            cache,
            offer_previous_import: false,
            import_bursts: None,
            screen,
            defaults: Default::default(),
            loupe_direction: 1,
            folder_sort: None,
            info: None,
            info_saves: 0,
            hover_info: None,
            keep_in_place: None,
            grid_shown: 0..usize::MAX,
            attached: None,
            outbox: Default::default(),
            messages: Default::default(),
            reads_suspended: false,
            background_held: false,
            loupe_stored: None,
            unsaved_edits: HashSet::new(),
            refusal_probe: refusal::RefusalProbe::new(waker.clone()),
            editable_previews_revision: 0,
            editable_previews_error: None,
            editable_previews: HashMap::new(),
            reread: None,
            reread_finished: None,
            reread_left_out: Default::default(),
            sidecar_writer,
            ui_signals: Default::default(),
            stand_in_renewed: Vec::new(),
            people: Default::default(),
            extension_filters: crate::app::extensions::filters::FilterHost::new(),
            extension_filters_gen: 0,
            sdr_rendition: crate::model::hdr::SdrRenditionMode::HdrOff,
            filter_badges_cache: std::cell::RefCell::new((0, HashMap::new())),
            filter_usage_counts_cache: std::cell::RefCell::new(None),
            edits_unreadable: false,
            labels_cache: std::cell::RefCell::new(None),
            recheck_on_availability: false,
            report_relink_availability: false,
            report_missing_check: false,
            document_loading: false,
            heavy_work_busy: false,
            checksums_user_paused: false,
            initial_check_started: false,
            edits_coming: HashSet::new(),
            edits_linked: HashSet::new(),
        };
        s.reloaded();
        // Start with a selection, as Lightroom does, so the side panels are
        // filled and the active photo's folder is prioritized when checking.
        s.select(s.visible.first().map(|i| s.session.photos()[*i].id));
        if let Some(available) = prechecked_availability {
            s.initial_check_started = true;
            s.availability.set_available(available);
            s.cache.retry_failed();
            s.availability_known();
        } else if start_check {
            s.check_files();
        }
        if let Ok(pending) = s.session.pending_sidecar_count()
            && pending > 0
            && s.session.sidecar_settings().auto_write
        {
            s.sidecar_writer.nudge_auto();
        }
        if let Some(upgraded) = upgraded {
            s.messages.note(upgrade_note(&upgraded));
        }
        if let Some(e) = not_compacted {
            s.messages.warn(format!(
                "The catalog couldn't be made smaller: {e}. It is tried again the next time                  the catalog opens."
            ));
        }
        s
    }

    /// Builds a headless `LibraryCore` from a catalog opened on a worker thread,
    /// preserving any worker-produced status messages and flags, and starts its
    /// initial availability check immediately.
    pub fn from_ready(
        ready: crate::app::catalog::types::ReadyCatalog,
        wake: crate::app::shell::host::Wake,
        libraries: &crate::libraries::Libraries,
    ) -> Self {
        let mut s = Self::from_ready_deferred(ready, wake, libraries);
        s.start_initial_availability();
        s
    }

    /// Like [`Self::from_ready`], but defers the initial availability scan
    /// until [`Self::start_initial_availability`] is called after session
    /// source restoration or added-folder selection.
    pub(crate) fn from_ready_deferred(
        mut ready: crate::app::catalog::types::ReadyCatalog,
        wake: crate::app::shell::host::Wake,
        libraries: &crate::libraries::Libraries,
    ) -> Self {
        let mut s = Self::new_with_check(ready.opened, wake, libraries, None, false);
        s.report_relink_availability = ready.relinked;
        s.messages.absorb(&mut ready.messages);
        s.offer_previous_import = ready.offer_previous_import;
        if ready.note_unsupported_smart {
            s.note_unsupported_smart();
        }
        s
    }

    /// Carries an in-flight manual Find Missing Photos request across a
    /// same-catalog replacement (such as adding a folder or synchronizing) so
    /// [`Self::start_initial_availability`] restarts the full check on the new
    /// photo list.
    pub fn carry_missing_check(&mut self, previous: &Self) {
        if previous.report_missing_check {
            self.report_missing_check = true;
        }
    }

    /// Starts the catalog's initial availability check once, using the active
    /// restored source and selection for priority directories. Relinked
    /// catalogs and carried Find Missing Photos requests run a full scan;
    /// ordinary launches run a lazy scan that skips unvisited remote folders.
    pub fn start_initial_availability(&mut self) {
        if self.initial_check_started {
            return;
        }
        if self.report_relink_availability || self.report_missing_check {
            self.initial_check_started = true;
            self.recheck_on_availability = false;
            let waker = self.wake();
            let priority = self.priority_directories();
            self.availability.start_full(
                self.session.photos(),
                &priority,
                !self.report_missing_check,
                &waker,
            );
            self.cache.retry_failed();
            self.screen.retry_failed();
            self.filter();
        } else {
            self.check_files();
        }
    }

    pub fn view(&self) -> View {
        self.view
    }
    pub fn loupe_open(&self) -> bool {
        self.view == View::Loupe
    }
    pub fn compare_open(&self) -> bool {
        self.view == View::Compare
    }
    pub fn survey_open(&self) -> bool {
        self.view == View::Survey
    }
    /// Whether the People view shows.
    pub fn people_open(&self) -> bool {
        self.view == View::People
    }
    /// Whether rating, flag and label keys go to the active photo alone, as
    /// in the Loupe, Compare and Survey, rather than to every photo selected.
    pub fn edits_active_only(&self) -> bool {
        self.view != View::Grid
    }
    /// Headless switch to Grid view.
    pub fn show_grid_view(&mut self) {
        self.view = View::Grid;
    }
    /// Headless switch to Loupe view on the selected photo (or first visible).
    pub fn open_loupe_view(&mut self) {
        if self.selected_or_first().is_some() {
            self.view = View::Loupe;
            self.scroll_to_active = true;
        }
    }
    /// The active photo in the Loupe when it is one Develop would render (a RAW
    /// or an edited JPEG/PNG/TIFF/etc.), paired with whether its file is online.
    pub fn loupe_active_developed(&self) -> Option<(PhotoId, bool)> {
        if !self.loupe_open() {
            return None;
        }
        let photo = self.selection.active.and_then(|id| self.photo(id))?;
        self.develops(photo)
            .then(|| (photo.id, self.is_available(&photo.path)))
    }
    /// Records what the preview cache holds for the active developed photo in
    /// the Loupe.
    pub fn set_loupe_stored(&mut self, stored: Option<LoupeStored>) {
        self.loupe_stored = stored;
    }
    pub fn loupe_stored(&self) -> Option<&LoupeStored> {
        self.loupe_stored.as_ref()
    }
    pub fn loupe_stored_mut(&mut self) -> Option<&mut LoupeStored> {
        self.loupe_stored.as_mut()
    }
    /// Whether `id` has an unsaved edit still queued on the background autosave
    /// worker.
    pub fn has_unsaved_edit(&self, id: PhotoId) -> bool {
        self.unsaved_edits.contains(&id)
    }
    /// Drops the cached Loupe stored-preview lookup so the next frame queries
    /// the preview cache again.
    pub fn forget_loupe_stored(&mut self) {
        self.loupe_stored = None;
    }
    /// The photo the Loupe shows through Develop's pipeline: the active photo,
    /// when it is online and a RAW or an edited JPEG, TIFF or PNG, unless a
    /// current stored preview covers the current view (Fit with a Standard or
    /// 1:1 preview, or zoomed/magnified with a 1:1 preview). An unedited
    /// rendered file, which its defaults reproduce, and offline photos are shown
    /// by the Loupe's own, quicker preview instead.
    pub fn loupe_develops(&self) -> Option<PhotoId> {
        if !self.loupe_open() {
            return None;
        }
        let photo = self.selection.active.and_then(|id| self.photo(id))?;
        if !self.is_available(&photo.path) || !self.develops(photo) {
            return None;
        }
        if !self.unsaved_edits.contains(&photo.id)
            && self.loupe_stored.as_ref().is_some_and(|stored| {
                stored.photo == photo.id
                    && stored.path == photo.path
                    && stored.available
                    && stored.use_stored
            })
        {
            return None;
        }
        Some(photo.id)
    }
    /// Whether `photo` is shown developed: a RAW always, a JPEG, TIFF or PNG once
    /// it has an edit of its own.
    pub fn develops(&self, photo: &Photo) -> bool {
        crate::storage::is_raw(&photo.path)
            || self.unsaved_edits.contains(&photo.id)
            || self.session.catalog().has_edit(photo.id).unwrap_or(false)
    }
    /// Ends the preview workers at exit: the renders under way are cancelled and the
    /// results dropped, so none waits for the grid. They are then waited for.
    pub fn close_previews(&mut self) -> Vec<crate::app::task::Stopping> {
        let mut stopping = Vec::from(self.cache.close());
        stopping.extend(self.screen.close());
        stopping
    }
    /// Reads the catalog again and checks which files are online, for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn refresh(&mut self) -> Result<()> {
        self.reload()?;
        self.check_files();
        Ok(())
    }
    /// Unique parent directories of photos currently in view (with the active
    /// photo's folder first and capped before the first Grid draw), scanned
    /// first by [`availability::Availability`].
    pub(super) fn priority_directories(&self) -> Vec<PathBuf> {
        let photos = self.session.photos();
        let mut seen = HashSet::new();
        let mut dirs = Vec::new();
        if let Some(active) = self.selection.active
            && let Some(photo) = self.photo(active)
            && let Some(parent) = photo.path.parent()
            && seen.insert(parent)
        {
            dirs.push(parent.to_path_buf());
        }
        let unmeasured = self.grid_shown.end == usize::MAX;
        let (start, end, dir_cap) = if unmeasured {
            (
                0,
                self.visible.len().min(INITIAL_PRIORITY_PHOTOS),
                Some(INITIAL_PRIORITY_DIRS),
            )
        } else {
            let start = self.grid_shown.start.min(self.visible.len());
            let end = self.grid_shown.end.min(self.visible.len());
            (start, end, None)
        };
        for &idx in &self.visible[start..end] {
            if dir_cap.is_some_and(|cap| dirs.len() >= cap) {
                break;
            }
            if let Some(parent) = photos[idx].path.parent()
                && seen.insert(parent)
            {
                dirs.push(parent.to_path_buf());
            }
        }
        dirs
    }
    /// Checks which files are online again, after the catalog was read. Local
    /// folders are scanned eagerly; unvisited folders on mounted network
    /// volumes are deferred until visited or checked with
    /// [`Self::find_missing_photos`]. Preserves a full scan while a relink
    /// availability report or manual Find Missing Photos check is pending.
    pub fn check_files(&mut self) {
        self.initial_check_started = true;
        self.recheck_on_availability = false;
        let waker = self.wake();
        let priority = self.priority_directories();
        if self.report_relink_availability || self.report_missing_check {
            self.availability.start_full(
                self.session.photos(),
                &priority,
                !self.report_missing_check,
                &waker,
            );
        } else {
            self.availability
                .start_prioritized(self.session.photos(), &priority, &waker);
        }
        self.cache.retry_failed();
        self.screen.retry_failed();
        self.filter();
    }
    /// Starts an explicit full-catalog availability scan across every local and
    /// network folder, reporting the result and showing Offline Photographs
    /// when any photos are missing.
    pub fn find_missing_photos(&mut self) {
        if self.availability.is_full_check_running() {
            return;
        }
        self.initial_check_started = true;
        self.recheck_on_availability = false;
        self.report_missing_check = true;
        let waker = self.wake();
        let priority = self.priority_directories();
        self.availability
            .start_full(self.session.photos(), &priority, false, &waker);
    }
    /// Lazily schedules an incremental availability check for any currently
    /// visible directories that were skipped during a lazy remote scan. Waits
    /// while any availability scan is already active so at most one scan thread
    /// runs at a time and fast scrolling coalesces cleanly.
    pub(crate) fn ensure_visible_checked(&mut self) {
        if !self.initial_check_started
            || self.availability.is_all_checked()
            || self.availability.checking()
        {
            return;
        }
        let priority = self.priority_directories();
        let unchecked = self.availability.unchecked_dirs(&priority);
        if unchecked.is_empty() {
            return;
        }
        let waker = self.wake();
        self.availability
            .start_incremental(self.session.photos(), &unchecked, false, &waker);
    }
    /// After a change made through another connection that could not be
    /// shown by opening the catalog again: forgets the previews of the
    /// photos `removed` (new photos may have their ids) and of those
    /// `moved` to another file (renamed included), and reads the
    /// catalog again. If that fails too, no photo is shown, so none can be
    /// changed under an id that now names another; the catalog stays open,
    /// for an edit still to be saved. A Loupe whose photo was removed stays
    /// open on the photo after it, as Lightroom's does.
    pub fn reread_after(&mut self, removed: &[PhotoId], moved: &[PhotoId]) -> Result<()> {
        let gone = self.selection.active;
        let successor = self.loupe_successor(removed);
        for id in removed.iter().chain(moved) {
            self.cache.forget(*id);
            self.screen.forget(*id);
            self.filter_badges_cache.borrow_mut().1.remove(id);
        }
        *self.filter_usage_counts_cache.borrow_mut() = None;
        self.loupe_stored = None;
        self.ui_signals.gpu_prune_previews = true;
        self.ui_signals.gpu_prune_screen = true;
        let reread = self.reload_after_added();
        match &reread {
            // Moved and added photos are looked for where they are now.
            Ok(()) => {
                self.check_files();
                // Only when its photo is gone: one a failed operation may
                // have left is shown still.
                if let Some((id, direction)) = successor
                    && gone.is_some_and(|gone| self.photo(gone).is_none())
                    && self.position(id).is_some()
                {
                    self.select(Some(id));
                    self.loupe_direction = direction;
                    self.scroll_to_active = true;
                }
            }
            Err(_) => {
                // Neither photos nor folders: a folder removed may have
                // given its id to a new one.
                self.session.forget_lists();
                self.filters.folder_scope = None;
                self.selected_folders.clear();
                self.reloaded();
            }
        }
        reread
    }
    pub(super) fn listed_paths(&self) -> HashSet<PathBuf> {
        self.session
            .photos()
            .iter()
            .map(|p| p.path.clone())
            .collect()
    }
    /// Marks every path the catalog gained since `before` as online, without
    /// changing the availability of paths that were already listed (such as an
    /// offline master when a virtual copy is made of it).
    pub(super) fn mark_gained_available(&mut self, before: &HashSet<PathBuf>) {
        let gained: Vec<PathBuf> = (self.session.photos().iter())
            .filter(|p| !before.contains(&p.path))
            .map(|p| p.path.clone())
            .collect();
        if !gained.is_empty() {
            self.availability.added(gained);
        }
    }
    /// [`Self::reload`] after a change that may have added photos: those the
    /// catalog gained are online, as they were just added, while a check of
    /// what is under way runs.
    pub fn reload_after_added(&mut self) -> Result<()> {
        let before = self.listed_paths();
        self.session.reload()?;
        self.mark_gained_available(&before);
        self.reloaded();
        Ok(())
    }
    /// Reads the catalog again into the lists shown.
    pub fn reload(&mut self) -> Result<()> {
        self.session.reload()?;
        self.reloaded();
        Ok(())
    }
    /// Brings what the Library shows in step with a catalog just read.
    pub fn reloaded(&mut self) {
        self.cell_info.clear();
        self.filter_badges_cache.borrow_mut().1.clear();
        *self.filter_usage_counts_cache.borrow_mut() = None;
        self.forget_facets();
        self.sort_keys = None;
        self.shown_version += 1;
        if self.filters.previous_import {
            self.filters.members = self.session.previous_import().clone();
        }
        if let Some(id) = self.filters.collection {
            if self.session.collections().iter().any(|c| c.id == id) {
                self.filters.members = self.source_members(id);
            } else {
                self.filters.collection = None;
                self.filters.members.clear();
            }
        }
        for (to, folders) in std::mem::take(&mut self.following) {
            self.follow_catalog_names(&to, &folders);
        }
        // The folders shown as the catalog has them now: one may have
        // gained a catalog folder (photos moved into it) or subfolders.
        if let Some(scope) = self.current_scope(&self.selected_folders) {
            self.filters.folder_scope = Some(scope);
        }
        // Copy commands save a name being typed before they run, and so
        // does anything else that reads the catalog again.
        self.ui_signals.copy_names_clear = true;
        self.ui_signals.fields_clear = true;
        self.editable_previews_revision = self.editable_previews_revision.wrapping_add(1);
        self.refusal_probe.clear(self.editable_previews_revision);
        self.people_photos_changed();
        self.filter();
    }
    /// Shows `added`, photos an import just added, beside those shown: what the
    /// user is looking at, typing or has selected stays as it is, which
    /// [`Self::reload`] doesn't see to.
    pub fn photos_added(&mut self, added: &[PhotoId]) -> Result<()> {
        let mut listed = Ok(());
        self.resort_in_place(|library| listed = library.list_added(added));
        listed
    }
    /// [`Self::photos_added`], before the view is filtered again.
    fn list_added(&mut self, added: &[PhotoId]) -> Result<()> {
        // Those listed already keep what the online check found of them.
        let new: Vec<PhotoId> = (added.iter().copied())
            .filter(|id| self.photo(*id).is_none())
            .collect();
        self.session.add_photos(added)?;
        let paths = (new.iter())
            .filter_map(|id| self.photo(*id).map(|p| p.path.clone()))
            .collect();
        self.availability.added(paths);
        *self.filter_usage_counts_cache.borrow_mut() = None;
        self.forget_facets();
        self.sort_keys = None;
        if self.filters.previous_import {
            self.filters.members = self.session.previous_import().clone();
        }
        // A smart collection may take them in.
        if let Some(id) = self.filters.collection {
            self.filters.members = self.source_members(id);
        }
        if let Some(scope) = self.current_scope(&self.selected_folders) {
            self.filters.folder_scope = Some(scope);
        }
        self.people_photos_changed();
        Ok(())
    }
    /// Waits for the online check, for callers that report on it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn wait_for_availability(&mut self) {
        if self.availability.poll(true, self.session.photos()) {
            self.availability_known();
        }
    }
    /// Checks again which photos are online when an external volume comes
    /// back, so they show and their capture times are read.
    pub fn volumes_checked(
        &mut self,
        online: &HashMap<crate::platform::volume::Volume, volumes::VolumeState>,
    ) {
        // Nothing to compare with until the first check has answered.
        if online.is_empty() {
            return;
        }
        let attached: HashSet<_> = online
            .iter()
            .filter(|(_, (on, _))| *on)
            .map(|(volume, _)| volume.clone())
            .collect();
        // The first answer may come during or after the online check (the
        // sidebar starts the volume check). Avoid discarding and restarting an
        // in-flight scan (expensive over SMB); if any photo still lands offline
        // when it finishes, `availability_known` runs one follow-up check.
        let mut defer_recheck = false;
        let (returned, detached) = match &self.attached {
            Some(before) => (
                attached.iter().any(|volume| !before.contains(volume)),
                before.iter().any(|volume| !attached.contains(volume)),
            ),
            None => {
                if self.availability.is_replace_running() {
                    defer_recheck = true;
                    self.recheck_on_availability = true;
                    (false, false)
                } else {
                    (
                        self.availability.last_check_failed()
                            || self
                                .session
                                .photos()
                                .iter()
                                .any(|p| !self.is_available(&p.path)),
                        false,
                    )
                }
            }
        };
        self.attached = Some(attached);
        if returned || detached {
            self.recheck_on_availability = false;
            let waker = self.wake();
            let priority = self.priority_directories();
            if self.availability.is_full_check_running() {
                self.availability.start_full(
                    self.session.photos(),
                    &priority,
                    !self.report_missing_check,
                    &waker,
                );
            } else {
                self.availability
                    .start_prioritized(self.session.photos(), &priority, &waker);
            }
        }
        // Retry deferred offline sidecar writes independently of whether
        // another availability scan is needed, so a share that reconnected
        // mid-scan still flushes pending automatic XMP writes.
        if (returned || defer_recheck) && self.session.sidecar_settings().auto_write {
            self.sidecar_writer.retry_offline();
        }
    }
    /// Checks again, in the background, which photos are online when one
    /// counted offline turns out to be there, e.g. restored in place on a
    /// drive that stayed attached. Preserves any active full-catalog scan and
    /// avoids wiping previously verified remote directories.
    pub fn found(&mut self, path: &std::path::Path) {
        if !self.is_available(path) {
            self.availability.mark_available(path);
            let waker = self.wake();
            if self.availability.is_full_check_running()
                || self.report_missing_check
                || self.report_relink_availability
            {
                let mut priority = self.priority_directories();
                if let Some(parent) = path.parent() {
                    priority.insert(0, parent.to_path_buf());
                }
                self.availability.start_full(
                    self.session.photos(),
                    &priority,
                    !self.report_missing_check,
                    &waker,
                );
            } else if let Some(parent) = path.parent() {
                self.availability.start_incremental(
                    self.session.photos(),
                    &[parent.to_path_buf()],
                    true,
                    &waker,
                );
            } else {
                let priority = self.priority_directories();
                self.availability
                    .start_prioritized(self.session.photos(), &priority, &waker);
            }
        }
    }
    /// Asks for a repaint, for a background read with something to show.
    pub fn wake(&self) -> crate::catalog_session::Wake {
        self.wake.clone()
    }
    pub fn is_available(&self, path: &std::path::Path) -> bool {
        self.availability.is_available(path)
    }
    /// Why photo `id` can't be exported or built, if it can't, for work over many
    /// photos: [`availability_refusal`] from what the Library's background
    /// availability scan already knows, without touching the file system on the
    /// UI thread. A file that turns out to be missing or uneditable on disk fails
    /// as that photo's export or build, with the reason.
    pub fn export_refusal(&self, id: PhotoId) -> Option<Refusal> {
        let photo = self.photo(id)?;
        availability_refusal(self.is_available(&photo.path))
    }
    /// Whether Develop could open photo `id`, by what the Library last found
    /// online rather than by asking the file system: a file Develop can't read
    /// is found when it is opened.
    pub fn known_developable(&self, id: PhotoId) -> bool {
        self.photo(id).is_some_and(|p| self.is_available(&p.path))
    }
    /// Why Develop cannot open `photo`, for the Library to show: computed
    /// without blocking the UI thread on filesystem I/O. Online RAWs and
    /// offline photos without a usable editable preview answer immediately;
    /// non-RAW header probes (`raster::probe`) and offline editable-preview
    /// checks run on the background `refusal-probe` worker and wake the UI
    /// once complete.
    pub fn shown_refusal(&mut self, photo: &Photo) -> Option<Refusal> {
        let available = self.is_available(&photo.path);
        let key = (
            photo.id,
            photo.path.clone(),
            available,
            self.editable_previews_revision,
        );
        if available {
            if crate::storage::is_raw(&photo.path) {
                return None;
            }
            return self
                .refusal_probe
                .probe(key, refusal::ProbeInput::Raster(photo.path.clone()));
        }
        if let Some(why) = &self.editable_previews_error {
            return Some(Refusal::Copy(Unusable::Unreadable(why.clone())));
        }
        let Some(copy) = self.editable_preview(photo.id).cloned() else {
            return Some(Refusal::Offline);
        };
        if copy.out_of_date {
            return Some(Refusal::Copy(Unusable::OutOfDate));
        }
        let folder = self.session.catalog().editable_previews_folder();
        let Some(copy_file) = copy.path_in(&folder) else {
            return Some(Refusal::Copy(Unusable::OutOfDate));
        };
        self.refusal_probe.probe(
            key,
            refusal::ProbeInput::OfflineCopy {
                original: photo.path.clone(),
                copy_file,
            },
        )
    }
    /// Why Develop cannot open `photo` for the photo right-click menu, without
    /// blocking the UI thread on filesystem I/O. When `refresh` is true (as the
    /// menu opens), any cached probe for `photo` is invalidated so a replaced
    /// file is re-checked off the UI thread.
    pub fn menu_refusal(
        &mut self,
        photo: &Photo,
        available: bool,
        refresh: bool,
    ) -> Option<Refusal> {
        if refresh {
            self.refusal_probe.invalidate_photo(photo.id);
        }
        if let Some(refusal) = availability_refusal(available) {
            return Some(refusal);
        }
        if crate::storage::is_raw(&photo.path) {
            return None;
        }
        let key = (
            photo.id,
            photo.path.clone(),
            true,
            self.editable_previews_revision,
        );
        self.refusal_probe
            .probe(key, refusal::ProbeInput::Raster(photo.path.clone()))
    }
    /// Records a Develop refusal (or lack of one) discovered off the UI thread
    /// (for example by the Develop loader), populating the refusal cache.
    pub fn record_refusal(&mut self, photo: &Photo, available: bool, refusal: Option<Refusal>) {
        let key = (
            photo.id,
            photo.path.clone(),
            available,
            self.editable_previews_revision,
        );
        self.refusal_probe.record(key, refusal);
    }
    /// Catalog offline/editable-preview fallback metadata for `id`, read from
    /// the local catalog without touching the photo's original mount.
    pub fn load_fallback(&self, id: PhotoId) -> crate::app::worker::LoadFallback {
        use crate::app::worker::{EditablePreviewSource, LoadFallback, LoadFallbackKind};
        let catalog = self.session.catalog();
        let copy = match catalog.editable_preview(id) {
            Ok(Some(copy)) => copy,
            Ok(None) => return LoadFallback(LoadFallbackKind::OfflineRefusal),
            Err(e) => {
                return LoadFallback(LoadFallbackKind::UnusableCopy(Unusable::Unreadable(
                    format!("{e:#}"),
                )));
            }
        };
        if copy.out_of_date {
            return LoadFallback(LoadFallbackKind::UnusableCopy(Unusable::OutOfDate));
        }
        let folder = catalog.editable_previews_folder();
        match copy.path_in(&folder) {
            Some(file) => LoadFallback(LoadFallbackKind::EditablePreview(EditablePreviewSource {
                file,
                original: copy.original,
            })),
            None => LoadFallback(LoadFallbackKind::UnusableCopy(Unusable::OutOfDate)),
        }
    }
    /// O(1) in-memory refusal check for stepping past known-uneditable photos
    /// without touching the filesystem or SQLite, draining any completed
    /// off-UI-thread refusal probe answers first.
    pub fn cached_develop_refusal(&mut self, photo: &Photo) -> Option<Refusal> {
        self.refusal_probe.drain();
        let available = self.is_available(&photo.path);
        let key = (
            photo.id,
            photo.path.clone(),
            available,
            self.editable_previews_revision,
        );
        if !available {
            if let Some(why) = &self.editable_previews_error {
                return Some(Refusal::Copy(Unusable::Unreadable(why.clone())));
            }
            let Some(copy) = self.editable_preview(photo.id) else {
                return Some(Refusal::Offline);
            };
            if copy.out_of_date {
                return Some(Refusal::Copy(Unusable::OutOfDate));
            }
            let folder = self.session.catalog().editable_previews_folder();
            if copy.path_in(&folder).is_none() {
                return Some(Refusal::Copy(Unusable::OutOfDate));
            }
            return self.refusal_probe.cached_ref(&key).and_then(Clone::clone);
        }
        if crate::storage::is_raw(&photo.path) {
            return None;
        }
        self.refusal_probe.cached_ref(&key).and_then(Clone::clone)
    }
    /// What Develop opens `photo` from, given whether its file is `available`:
    /// its original, as [`develop_refusal`] allows; or, offline, its editable
    /// preview, only while nothing is at the original's path
    /// ([`Original::is_absent`](crate::edits::Original::is_absent)) and the
    /// catalog records the copy up to date with its file there
    /// ([`EditablePreview::usable`](crate::catalog::EditablePreview::usable)).
    /// Why not, if neither. The copy's contents are not read here: the loader
    /// opens it, and says why it can't.
    pub fn develop_from(
        &self,
        photo: &Photo,
        available: bool,
    ) -> Result<crate::app::worker::OpenedFrom, Refusal> {
        use crate::app::worker::{EditablePreviewSource, OpenedFrom};
        match develop_refusal(photo, available) {
            None => return Ok(OpenedFrom::Original),
            Some(Refusal::Offline) => {}
            Some(refusal) => return Err(refusal),
        }
        let catalog = self.session.catalog();
        let copy = match catalog.editable_preview(photo.id) {
            Ok(Some(copy)) => copy,
            Ok(None) => return Err(Refusal::Offline),
            Err(e) => return Err(Refusal::Copy(Unusable::Unreadable(format!("{e:#}")))),
        };
        if !crate::edits::Original::is_absent(&photo.path) {
            return Err(Refusal::Copy(Unusable::NotAbsent));
        }
        let folder = catalog.editable_previews_folder();
        let file = copy.usable(&folder, |path| {
            anyhow::ensure!(path.is_file(), "its file is missing");
            Ok(())
        });
        match file {
            Some(file) => Ok(OpenedFrom::EditablePreview(EditablePreviewSource {
                file,
                original: copy.original,
            })),
            None => Err(Refusal::Copy(Unusable::OutOfDate)),
        }
    }
    /// Photo `id`'s editable preview as the catalog recorded it when last read:
    /// its master's, which a virtual copy shares.
    pub fn editable_preview(&self, id: PhotoId) -> Option<&crate::catalog::EditablePreview> {
        let photo = self.photo(id)?;
        self.editable_previews
            .get(&photo.master.unwrap_or(photo.id))
    }
    /// Reads again which photos have an editable preview, after a build,
    /// discard or anything else that changed them; what the right panel says of
    /// the selected photo is worked out again.
    pub fn editable_previews_changed(&mut self) {
        self.editable_previews_revision = self.editable_previews_revision.wrapping_add(1);
        self.refusal_probe.clear(self.editable_previews_revision);
        // Unreadable, as none: opening such a photo says why.
        match self.session.catalog().editable_previews() {
            Ok(list) => {
                self.editable_previews_error = None;
                self.editable_previews = list.into_iter().map(|copy| (copy.master, copy)).collect();
            }
            Err(e) => {
                self.editable_previews_error = Some(format!("{e:#}"));
                self.editable_previews.clear();
            }
        }
        // Offline photos with an up-to-date copy: Develop's renders of them from
        // it are looked up under the copy's file. Its file isn't looked at here,
        // as this runs with every filter: the preview cache checks the stamp of
        // a file that is there, and finds nothing for one never rendered.
        let folder = self.session.catalog().editable_previews_folder();
        let copies = self
            .session
            .photos()
            .iter()
            .filter(|photo| !self.availability.is_available(&photo.path))
            .filter_map(|photo| {
                let copy = self
                    .editable_previews
                    .get(&photo.master.unwrap_or(photo.id))
                    .filter(|copy| !copy.out_of_date)?;
                Some((photo.id, copy.path_in(&folder)?))
            })
            .collect();
        self.cache.set_copies(copies);
    }
    /// Notes that photo `id`'s original is the file `now` names, as Develop
    /// read it opening the photo: a copy built from another file goes out of
    /// date. A failure to note it is not worth stopping for: the copy is
    /// still checked against the file whenever the file is there.
    pub fn note_original(&mut self, id: PhotoId, now: &crate::storage::Identity) {
        if let Some(photo) = self.photo(id) {
            self.cache.validate_stamp(
                photo.path.clone(),
                crate::catalog::preview_cache::Stamp {
                    size: now.size,
                    modified_ns: now.modified_ns,
                },
            );
        }
        let before = self.editable_preview(id).map(|copy| copy.out_of_date);
        if let Ok(after) = self.session.note_original(id, now)
            && after.map(|copy| copy.out_of_date) != before
        {
            self.editable_previews_changed();
        }
    }
    pub fn available_count(&self) -> usize {
        self.availability.count(self.session.photos())
    }
    /// Number of photos currently visible under the active source and filters.
    pub fn shown_count(&self) -> usize {
        self.visible.len()
    }
    /// Applies a text search query headlessly, enabling the filter bar.
    pub fn set_search_query(&mut self, query: String) {
        self.filters.query = query;
        self.filters.enabled = true;
        self.filter();
    }
    pub fn filter(&mut self) {
        self.editable_previews_changed();
        // Leaving the collections: the folders' order again.
        if self.filters.collection.is_none()
            && let Some((sort, reverse)) = self.folder_sort.take()
        {
            self.filters.sort = sort;
            self.filters.reverse = reverse;
        }
        self.follow_keyword_names();
        // What the order needs from the catalog, read once until it changes.
        let sort = self.filters.sort;
        // A custom order is read again each time: a drag or Undo changes it.
        if sort == sort::Sort::Custom || self.sort_keys.as_ref().is_none_or(|(of, _)| *of != sort) {
            let collection = self.filters.collection;
            // Keys that can't be read leave the photos alike, in capture order.
            let keys = sort.keys(self.session.catalog(), collection);
            self.sort_keys = Some((sort, keys.unwrap_or_default()));
        }

        if self.filters.needs_facets() {
            self.load_facets();
        }
        let keys = &self.sort_keys.as_ref().unwrap().1;
        self.shown_version += 1;
        // Filtering follows every change to the photos, so the count does too.
        self.availability.forget_count();
        self.visible = self.filters.visible(
            self.session.photos(),
            |path| self.availability.is_available(path),
            keys,
            self.facets(),
        );
        self.keep_shown_selected();
    }
    /// Applies `change` and filters again, keeping the selected photo where
    /// it was on screen: for a re-sort the user did not ask for, such as
    /// capture times or sizes read in the background.
    pub fn resort_in_place(&mut self, change: impl FnOnce(&mut Self)) {
        let anchor = self.selected().and_then(|id| {
            self.visible
                .iter()
                .position(|i| self.session.photos()[*i].id == id)
                .map(|at| (id, at))
        });
        // A selected photo scrolled out of view is no anchor: the view stays.
        let anchor = anchor.filter(|(_, at)| self.grid_shown.contains(at));
        change(self);
        self.filter();
        // Several batches before the grid is drawn again: the first position counts.
        if self.keep_in_place.is_none() {
            self.keep_in_place = anchor;
        }
    }
    pub fn photo(&self, id: PhotoId) -> Option<&Photo> {
        self.session.photo(id)
    }
    /// What photo `id` is developed from for Develop's Reference View, read
    /// from memory and the local catalog without touching the photo's file on
    /// disk. Availability, raster format probing, saved-edit identity
    /// verification and file-stamp checks run off the UI thread on the
    /// reference worker. Returns `None` for a photo no longer in the catalog.
    pub fn develop_source(
        &self,
        id: PhotoId,
        demosaic: crate::camera_data::Demosaic,
    ) -> Option<DevelopSource> {
        use std::hash::{Hash, Hasher};
        let photo = self.photo(id)?;
        let record = self.session.catalog().edit_record(id).ok();
        let defaults = self.defaults.clone();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        photo.path.hash(&mut h);
        if let Some(rec) = &record {
            true.hash(&mut h);
            rec.recipe.hash(&mut h);
            rec.export.hash(&mut h);
            rec.identity.hash(&mut h);
            rec.local.hash(&mut h);
            rec.lightroom.hash(&mut h);
            if rec.recipe.is_none() {
                rec.orientation.hash(&mut h);
            }
        } else {
            false.hash(&mut h);
        }
        EditSource::Defaults(defaults.clone(), None)
            .tag()
            .hash(&mut h);
        Some(DevelopSource {
            path: photo.path.clone(),
            record,
            defaults,
            tag: format!("{:016x}-{demosaic:?}", h.finish()),
        })
    }
    pub fn navigate(&self, id: PhotoId, delta: i32) -> Option<PhotoId> {
        place::navigate_visible(self.session.photos(), &self.visible, id, delta)
    }
    pub fn labels(&self) -> Vec<String> {
        let revision = self.session.query_revision();
        let mut cache = self.labels_cache.borrow_mut();
        if let Some((cached_rev, labels)) = cache.as_ref()
            && *cached_rev == revision
        {
            return labels.clone();
        }
        let mut labels: Vec<String> = super::undo_commands::LABELS
            .iter()
            .map(|s| (*s).into())
            .collect();
        let mut custom = std::collections::BTreeSet::new();
        for p in self.session.photos() {
            let label = p.label.as_str();
            if !label.is_empty() && !super::undo_commands::LABELS.contains(&label) {
                custom.insert(label);
            }
        }
        labels.extend(custom.into_iter().map(str::to_owned));
        *cache = Some((revision, labels.clone()));
        labels
    }
    /// Waits for the drives check the Folders panel started.
    #[cfg(any(test, feature = "test-support"))]
    pub fn wait_for_drives(&self) {
        self.volumes.wait();
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn show_unflagged(&mut self) {
        self.filters.flags = [0].into();
        self.filter();
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn select_range_to(&mut self, id: PhotoId) {
        self.click_mods(id, true, false);
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn shown(&self) -> Vec<PhotoId> {
        self.visible
            .iter()
            .map(|i| self.session.photos()[*i].id)
            .collect()
    }
    /// Edits of `ids` were written on another connection than the session's
    /// (autosave, Sync and its Undo, batch presets and Auto, an extension's
    /// proposal), whether or not each was: the one place the session hears of
    /// them, so smart collections see them. Autosave calls this alone; the
    /// others through [`Self::edits_changed`].
    pub fn edits_written(&mut self, ids: &[PhotoId]) {
        self.session.note_external_change(ids.iter().copied());
        self.note_edited(ids);
        let mut badges = self.filter_badges_cache.borrow_mut();
        for id in ids {
            badges.1.remove(id);
        }
        *self.filter_usage_counts_cache.borrow_mut() = None;
        if self.loupe_stored.as_ref().is_some_and(|s| {
            ids.contains(&s.photo)
                || s.next_checked
                    .as_ref()
                    .is_some_and(|(nid, ..)| ids.contains(nid))
        }) {
            self.loupe_stored = None;
        }
    }
    /// Edits of `ids` were saved: whether each is edited, for the filter bar's
    /// Edit attribute, is read again the next time the Library is drawn
    /// ([`Self::read_edits`]), so no filtering while Develop has a photo open
    /// takes it out from under the edit.
    pub fn note_edited(&mut self, ids: &[PhotoId]) {
        self.session.note_edited(ids);
        self.session.note_develop_sidecar_dirty();
    }
    /// Reads whether the photos [`Self::note_edited`] noted are edited;
    /// whether the Edit attribute shown has to filter again.
    pub fn read_edits(&mut self) -> bool {
        match self.session.refresh_edited() {
            Ok(changed) => {
                self.edits_unreadable = false;
                changed
                    && self.filters.enabled
                    && self.filters.edit != super::filter::EditStatus::All
            }
            // Kept to read again at the next draw; the failure shown once
            // until a read succeeds.
            Err(e) => {
                if !std::mem::replace(&mut self.edits_unreadable, true) {
                    self.messages
                        .fail(format!("Couldn't read which photos are edited: {e}"));
                }
                false
            }
        }
    }
    /// Edits written elsewhere (Sync, its Undo): their previews render again,
    /// the ones shown staying until the new ones come.
    pub fn edits_changed(&mut self, ids: impl IntoIterator<Item = PhotoId>) {
        let ids: Vec<PhotoId> = ids.into_iter().collect();
        self.edits_written(&ids);
        for id in ids {
            self.cache.renew_edited(id);
        }
        // Edit Time order reads when each photo was last edited.
        self.resort_in_place(|l| l.sort_keys = None);
    }
    /// The photos the editor is about to write an edit to, replacing the last.
    pub fn set_edits_coming(&mut self, ids: HashSet<PhotoId>) {
        self.edits_coming = ids;
    }
    /// The photos Auto Sync would write the open photo's next edit to,
    /// replacing the last.
    pub fn set_edits_linked(&mut self, ids: HashSet<PhotoId>) {
        self.edits_linked = ids;
    }
    /// Whether Auto Sync would write the open photo's next edit to the photo:
    /// the filmstrip marks it as linked to the open photo.
    pub fn edit_linked(&self, id: PhotoId) -> bool {
        self.edits_linked.contains(&id)
    }
    /// Whether Auto Sync would write the open photo's next edit anywhere: the
    /// filmstrip then marks the open photo as its source.
    pub fn edits_linked_any(&self) -> bool {
        !self.edits_linked.is_empty()
    }
    /// Whether any photo linked to the open one is still being written or
    /// waiting for its new preview: the open photo's card then shows the write
    /// going out.
    pub fn linked_updating(&self) -> bool {
        self.edits_linked.iter().any(|&id| self.edit_pending(id))
    }
    /// Whether the photo's thumbnail is about to change: an edit is about to
    /// be written to it, or was and its new preview is still on its way. The
    /// grid and filmstrip mark it.
    pub fn edit_pending(&self, id: PhotoId) -> bool {
        self.edits_coming.contains(&id) || self.cache.renewing(id)
    }
    /// Whether `id` is selected, shown or hidden by the filters.
    pub fn is_selected(&self, id: PhotoId) -> bool {
        self.selection.selected.contains(&id)
    }
    /// The selected photos in display order.
    pub fn selected_photos(&self) -> Vec<PhotoId> {
        self.selected_ids()
    }
    pub fn place(&self) -> Place {
        Place {
            filters: self.filters.clone(),
            folders: self.selected_folders.clone(),
            selection: self.selection.clone(),
        }
    }
    /// Returns to `place`, with the photos it had selected that are still
    /// there, and scrolls to its active photo.
    pub fn go_to_place(&mut self, place: &Place) {
        // The folders' order as it is now, whatever the place was shown in.
        let folders = self
            .folder_sort
            .unwrap_or((self.filters.sort, self.filters.reverse));
        self.filters = place.filters.clone();
        if self
            .filters
            .collection
            .is_some_and(|id| self.has_own_sort(id))
        {
            self.folder_sort = Some(folders);
        } else {
            self.folder_sort = None;
            (self.filters.sort, self.filters.reverse) = folders;
        }
        self.selected_folders = place.folders.clone();
        // The source as the catalog has it now, e.g. after a folder gained
        // subfolders since.
        if let Some(scope) = self.current_scope(&place.folders) {
            self.filters.folder_scope = Some(scope);
        }
        // An import may have added photos since.
        if self.filters.previous_import {
            self.filters.members = self.session.previous_import().clone();
        }
        if let Some(id) = self.filters.collection {
            // Deleted since: All Photographs, as when it is deleted.
            if self.session.collections().iter().any(|c| c.id == id) {
                self.filters.members = self.source_members(id);
            } else {
                self.filters.collection = None;
                self.filters.members.clear();
            }
        }
        self.selection = place.selection.clone();
        self.filter();
        self.ui_signals.compare_restored = true;
        self.scroll_to_active = true;
    }
    /// Read Metadata from Files is still applying what it read.
    pub fn rereading(&self) -> bool {
        self.reread.is_some()
    }
    /// Returns the photos whose stored develop edits changed if Read Metadata
    /// from Files finished since the last call, for the top bar, preview
    /// refresh, and reopening Develop.
    pub fn take_reread_finished(&mut self) -> Option<Vec<PhotoId>> {
        self.reread_finished.take()
    }
    /// The photos the last Read Metadata from Files left as they were, and
    /// those it read in part, "path: why", once: none when all were read.
    pub fn take_reread_left_out(&mut self) -> (Vec<String>, Vec<String>) {
        std::mem::take(&mut self.reread_left_out)
    }
    /// Asks the editor for `request`, as of the catalog shown now.
    pub fn ask(&mut self, request: outbox::Request) {
        let generation = self.session.generation();
        self.outbox.push(request, generation);
    }
    /// The oldest request not yet handed over, its photos checked again when the
    /// lists changed since it was made ([`outbox`]). One the change left with no
    /// photo is not handed over: it says so and the next comes instead.
    pub fn next_request(&mut self) -> Option<outbox::Request> {
        while let Some((request, generation)) = self.outbox.pop() {
            if generation == self.session.generation() {
                return Some(request);
            }
            if let Some(request) = request.revalidated(|id| self.photo(id).is_some()) {
                return Some(request);
            }
            self.messages
                .warn("The photos chosen are no longer in the catalog; nothing was done.");
        }
        None
    }
    /// Delete and Backspace: in a collection (the Quick Collection too),
    /// takes `ids` out of it, as one undoable step, as Lightroom does; in a
    /// collection set, a smart collection or a saved print, book, slideshow
    /// or web creation, nothing but a warning; elsewhere, asks to remove them
    /// from the catalog.
    pub fn delete_key(&mut self, ids: Vec<PhotoId>) {
        if ids.is_empty() {
            return;
        }
        if self.collection_removal().is_some() {
            self.remove_from_collection(ids);
        } else if let Some(id) = self.filters.collection {
            if self.is_set(id) {
                self.messages
                    .warn("Select a collection to take photos out of it");
            } else if self
                .session
                .collections()
                .iter()
                .any(|c| c.id == id && c.kind == crate::catalog::CollectionKind::Smart)
            {
                self.messages
                    .warn("A smart collection's photos are the ones its rules match");
            } else {
                self.messages.warn(
                    "Photos can’t be taken out of a saved print, book, slideshow or web gallery",
                );
            }
        } else {
            self.ask(outbox::Request::File(FileRequest::Delete(ids)));
        }
    }
    /// The thumbnail menu's label for taking photos out of the source shown:
    /// Remove from Quick Collection or Remove from Collection, as Lightroom
    /// Classic names them. `None` where no photo can be taken out by hand:
    /// a folder, All Photographs, a collection set, a smart collection, or a
    /// saved print, book, slideshow or web creation imported from Lightroom.
    pub fn collection_removal(&self) -> Option<&'static str> {
        if self.showing_quick() {
            return Some("Remove from Quick Collection");
        }
        let id = self.filters.collection?;
        self.session
            .collections()
            .iter()
            .any(|c| {
                c.id == id && c.kind == crate::catalog::CollectionKind::Collection && c.takes_photos
            })
            .then_some("Remove from Collection")
    }
    /// Remove from Collection, or Delete in a collection: takes `ids` out of
    /// the collection shown, as one undoable step. The photos stay in the
    /// catalog and in their other collections; a virtual copy comes out
    /// alone, its master and other copies staying in. Does nothing where
    /// [`Self::collection_removal`] offers nothing.
    pub fn remove_from_collection(&mut self, ids: Vec<PhotoId>) {
        let Some(id) = self.filters.collection else {
            return;
        };
        if ids.is_empty() || self.collection_removal().is_none() {
            return;
        }
        let (name, failed) = if self.showing_quick() {
            (
                "Quick Collection".to_string(),
                "Quick Collection not changed",
            )
        } else {
            let name = self
                .session
                .collections()
                .iter()
                .find(|c| c.id == id)
                .map_or_else(String::new, |c| c.name.clone());
            (format!("“{name}”"), "Collection not changed")
        };
        let summary = format!(
            "Removed from {name} · {}",
            plural(ids.len(), "photo", "photos")
        );
        if let Err(e) = self.record_collection(id, Vec::new(), ids, summary) {
            self.messages.fail(format!("{failed}: {e}"));
        }
    }
    /// The delete command a key ran, for `ids`. By default Delete and
    /// Backspace: alone, as [`Self::delete_key`]; with Option, Remove from
    /// Catalog, even in a collection; with ⌘⌥⇧, Move to Trash; with ⌘, Delete
    /// Rejected Photos (Ctrl for ⌘ off the Mac).
    pub fn delete_command(&mut self, command: DeleteKey, ids: Vec<PhotoId>) {
        match command {
            DeleteKey::Trash => self.request_trash(ids),
            DeleteKey::DeleteRejected => {
                self.ask(outbox::Request::File(FileRequest::DeleteRejected))
            }
            DeleteKey::Remove => self.request_removal(ids),
            DeleteKey::Delete => self.delete_key(ids),
        }
    }
    /// Rename Photo… or Rename Photos… for `ids` (F2, the thumbnail menu),
    /// for the editor to ask.
    pub fn request_rename(&mut self, ids: Vec<PhotoId>) {
        if !ids.is_empty() {
            self.ask(outbox::Request::File(FileRequest::Rename(ids)));
        }
    }
    /// Move to Trash for `ids` (⌘⌥⇧Delete, the thumbnail menu), whatever is
    /// shown.
    pub fn request_trash(&mut self, ids: Vec<PhotoId>) {
        if !ids.is_empty() {
            self.ask(outbox::Request::File(FileRequest::Trash(ids)));
        }
    }
    /// Collection `id`'s photos: a smart collection's as last worked out.
    pub fn members_of_collection(&self, id: crate::catalog::CollectionId) -> HashSet<PhotoId> {
        if self
            .session
            .collections()
            .iter()
            .any(|c| c.id == id && c.kind == crate::catalog::CollectionKind::Smart)
        {
            return self.smart_members_of(id);
        }
        self.session
            .collection_photos()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }
    /// The rejected photos of the source shown (its folders, collection,
    /// previous import or offline photos), whatever the filter bar shows:
    /// Delete Rejected Photos'.
    pub fn rejected_in_source(&self) -> Vec<PhotoId> {
        self.session
            .photos()
            .iter()
            .filter(|p| {
                p.flag == -1 && self.filters.source_holds(p, |path| self.is_available(path))
            })
            .map(|p| p.id)
            .collect()
    }
    /// Remove from Catalog for `ids` (⌥Delete, the thumbnail menu), whatever
    /// is shown.
    pub fn request_removal(&mut self, ids: Vec<PhotoId>) {
        if !ids.is_empty() {
            self.ask(outbox::Request::File(FileRequest::Remove(ids)));
        }
    }
    /// Moves `photos` into the folder of `root` at logical path `to`
    /// (dropped on it), for the editor to confirm; a drop where they all
    /// are already does nothing.
    pub fn request_move(&mut self, photos: Vec<PhotoId>, root: RootId, to: String, name: String) {
        let place = Some((root, to.clone()));
        let there = photos.iter().all(|id| {
            self.photo(*id)
                .is_some_and(|p| self.folder_place(p.folder) == place)
        });
        if !photos.is_empty() && !there {
            self.ask(outbox::Request::File(FileRequest::Move {
                photos,
                root,
                to,
                name,
            }));
        }
    }
    /// New Folder Inside… folder `parent` of `root` (catalog folder
    /// `folder`, if it is one), offering to move the selection into it.
    pub fn request_new_folder(
        &mut self,
        root: crate::catalog::RootId,
        parent: String,
        name: String,
        folder: Option<FolderId>,
    ) {
        let photos = self.selected_ids();
        let inside = !photos.is_empty()
            && photos
                .iter()
                .all(|id| self.photo(*id).is_some_and(|p| Some(p.folder) == folder));
        self.ask(outbox::Request::File(FileRequest::NewFolder {
            root,
            parent,
            name,
            photos,
            inside,
        }));
    }
    /// Notes that New Folder Inside asks for a folder in logical folder
    /// `parent` of `root`, to unfold it once the folder is made.
    pub fn new_folder_in(&mut self, root: crate::catalog::RootId, parent: &str) {
        self.new_folder_in = Some(match parent {
            "" => format!("root:{root}"),
            parent => format!("root:{root}/{parent}"),
        });
    }
    /// Follows a folder of `root` renamed or moved from logical path `from`
    /// to `to` in the tree: what was selected or unfolded in it still is.
    pub fn folder_renamed(
        &mut self,
        root: crate::catalog::RootId,
        from: &str,
        to_root: crate::catalog::RootId,
        to: &str,
    ) {
        let from = match from {
            "" => format!("root:{root}"),
            from => format!("root:{root}/{from}"),
        };
        let to = match to {
            "" => format!("root:{to_root}"),
            to => format!("root:{to_root}/{to}"),
        };
        // Named as planned now; as the disk spelled it there (composed, on
        // FAT, exFAT and SMB shares) once the catalog is read again.
        let folders = self
            .session
            .folders()
            .iter()
            .filter(|f| f.root == root)
            .filter_map(|f| {
                let key = folder_selection::tree_key(root, &f.relative);
                let rest = folder_selection::rekeyed(&key, &from)?;
                Some((f.id, format!("{to}{rest}")))
            })
            .collect();
        self.following.push((to.clone(), folders));
        self.selected_folders.rekey(&from, &to);
        self.expanded = std::mem::take(&mut self.expanded)
            .into_iter()
            .map(|key| match folder_selection::rekeyed(&key, &from) {
                Some(rest) => format!("{to}{rest}"),
                None => key,
            })
            .collect();
    }
    /// Names each selected or unfolded row in a folder renamed or moved to
    /// tree key `to` as the catalog names it now: a row is the folders below
    /// it, `folders` by the keys they were planned at, and takes the names
    /// one of them has now, as deep.
    fn follow_catalog_names(&mut self, to: &str, folders: &[(FolderId, String)]) {
        let now: HashMap<FolderId, String> = self
            .session
            .folders()
            .iter()
            .map(|f| (f.id, folder_selection::tree_key(f.root, &f.relative)))
            .collect();
        let named = |key: &str| {
            folder_selection::rekeyed(key, to)?;
            let at = folders.iter().find_map(|(id, planned)| {
                folder_selection::rekeyed(planned, key)?;
                now.get(id)
            })?;
            let depth = key.split('/').count();
            Some(at.split('/').take(depth).collect::<Vec<_>>().join("/"))
        };
        self.selected_folders.rename(named);
        self.expanded = std::mem::take(&mut self.expanded)
            .into_iter()
            .map(|key| named(&key).unwrap_or(key))
            .collect();
    }
    /// After the folder of `root` at logical path `logical` went to the
    /// Trash: a selection in it moves to the folder it was in, which the
    /// catalog read again shows.
    pub fn folder_trashed(&mut self, root: crate::catalog::RootId, logical: &str) {
        let key = format!("root:{root}/{logical}");
        let inside = self
            .selected_folders
            .keys()
            .iter()
            .any(|k| folder_selection::rekeyed(k, &key).is_some());
        if !inside {
            return;
        }
        let parent = match logical.rsplit_once('/') {
            Some((parent, _)) => format!("root:{root}/{parent}"),
            None => format!("root:{root}"),
        };
        self.selected_folders = folder_selection::FolderSelection::one(&parent);
        // Its folders as the catalog has them once read again; none until.
        self.filters.folder_scope = Some(HashSet::new());
    }
    /// Unfolds the folder New Folder Inside made a folder in, so the tree
    /// shows it.
    pub fn unfold_new_folder(&mut self) {
        if let Some(key) = self.new_folder_in.take() {
            self.expanded.insert(key);
        }
    }
    /// Chooses the folders with tree keys `keys` in the Folders panel, as
    /// Cmd-clicks do.
    #[cfg(any(test, feature = "test-support"))]
    pub fn select_folders_for_tests(&mut self, keys: &[&str]) {
        self.selected_folders.clear();
        for key in keys {
            self.selected_folders
                .click(key, folder_selection::Click::Toggle, &[]);
        }
        self.filters.folder_scope = self.folders_scope(&self.selected_folders);
    }
    /// The tree keys of the folders chosen in the Folders panel.
    #[cfg(any(test, feature = "test-support"))]
    pub fn selected_folder_keys(&self) -> Vec<String> {
        self.selected_folders.keys().to_vec()
    }
    /// Whether the folder tree shows the rows below tree key `key`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn is_unfolded(&self, key: &str) -> bool {
        self.expanded.contains(key)
    }
    /// Holds off the background reads (including new preview reads) while a
    /// file operation holds the catalog: the readers stop, Read Metadata from
    /// Files with them, what they read before is dropped when it comes back,
    /// and nothing starts them again until [`Self::resume_background_reads`].
    pub fn suspend_background_reads(&mut self) {
        self.reads_suspended = true;
        self.background_held = true;
        self.session.hold_smart(true);
        self.sidecar_writer.set_paused(true);
        self.cancel_reread();
        self.stop_background_reads();
        self.session.bump_generation();
    }
    /// Stops the session's background reads before a change that may give
    /// removed photos' ids to new ones, and drops what was read of batches
    /// whose bursts are to be stacked: read again after.
    pub fn stop_background_reads(&mut self) {
        self.import_bursts = None;
        self.stop_people_scan();
        self.session.stop_background_reads();
    }
    /// Background reads go on after a file operation let the catalog go:
    /// capture times, photo info and checksums, for what is still missing.
    pub fn resume_background_reads(&mut self) {
        self.reads_suspended = false;
        self.background_held = false;
        self.session.hold_smart(false);
        self.sidecar_writer.set_paused(false);
        if self.session.sidecar_settings().auto_write {
            self.sidecar_writer.nudge_auto();
        }
        self.people_todo_changed();
        self.start_capture_times();
        self.start_photo_info();
        self.start_import_stacks();
        self.start_checksums();
    }
    /// [`Self::wait_for_availability`] with every read held, so that the check
    /// settling starts no background reader that a test's file changes race.
    #[cfg(any(test, feature = "test-support"))]
    pub fn wait_for_availability_held(&mut self) {
        (self.reads_suspended, self.background_held) = (true, true);
        self.wait_for_availability();
        (self.reads_suspended, self.background_held) = (false, false);
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn background_held_for_tests(&self) -> bool {
        self.background_held
    }
    /// Previews are read again while the rest stays held: an import that has
    /// begun to copy only adds files, which no preview read can get in the way
    /// of, and its photos are culled meanwhile.
    pub fn resume_preview_reads(&mut self) {
        self.reads_suspended = false;
    }
    /// Shared pause gate for `file_ops` and Read Metadata from Files to wait
    /// off the UI thread for any in-flight sidecar write to finish.
    pub fn sidecar_pause_gate(&self) -> std::sync::Arc<sidecar_writer::PauseGate> {
        self.sidecar_writer.pause_gate()
    }
    /// Manually writes all catalog-owned metadata of the masters among `ids` to
    /// their XMP sidecars (Cmd+S / Ctrl+S or thumbnail menu).
    pub fn save_metadata_to_files(&mut self, ids: &[PhotoId]) {
        // The writer is paused for as long, and would show a save standing still.
        if self.background_held {
            self.messages
                .warn("Metadata can be saved to files once the import has finished");
            return;
        }
        let wanted: HashSet<PhotoId> = ids.iter().copied().collect();
        let masters: Vec<PhotoId> = self
            .session
            .photos()
            .iter()
            .filter(|p| wanted.contains(&p.id) && p.master.is_none())
            .map(|p| p.id)
            .collect();
        if masters.is_empty() {
            self.messages
                .warn("Virtual copies do not write XMP sidecars");
            return;
        }
        if let Err(why) = self.sidecar_writer.save_manual(masters) {
            self.messages.warn(why);
        }
    }
    pub fn cancel_sidecar_save(&mut self) {
        self.sidecar_writer.cancel_manual();
    }
    pub fn sidecar_writer_busy(&self) -> bool {
        self.sidecar_writer.busy()
    }
    pub fn sidecar_manual_running(&self) -> bool {
        self.sidecar_writer.manual_running()
    }
    pub fn sidecar_progress(&self) -> Option<(bool, usize, usize)> {
        self.sidecar_writer.progress()
    }
    pub fn sidecar_deferred_count(&self) -> usize {
        self.sidecar_writer.deferred_count()
    }
    pub fn set_sidecar_settings(
        &mut self,
        settings: crate::catalog::SidecarSettings,
    ) -> Result<()> {
        self.session.set_sidecar_settings(settings)?;
        if !settings.auto_write {
            self.sidecar_writer.clear_deferred();
        }
        Ok(())
    }
    pub fn retry_pending_sidecars(&mut self) {
        self.sidecar_writer.retry_all();
    }
    pub fn close_sidecar_writer(&mut self) -> crate::app::task::Stopping {
        self.sidecar_writer.stop()
    }
    pub fn poll_sidecar_writer(&mut self) {
        if self.session.take_sidecar_dirty() {
            if self.session.pending_sidecar_count().ok() == Some(0) {
                self.sidecar_writer.clear_deferred();
            }
            self.sidecar_writer.nudge_auto();
        }
        for event in self.sidecar_writer.poll() {
            match event {
                sidecar_writer::SidecarFinished::Manual(report) => {
                    let summary = report.manual_summary();
                    let details = report.details();
                    if report.has_problems() {
                        self.messages.warn_with_detail(summary, details);
                    } else if report.cancelled {
                        self.messages.note(summary);
                    } else {
                        self.messages.done(summary);
                    }
                }
                sidecar_writer::SidecarFinished::AutoFailed(report) => {
                    let n = report.failed.len();
                    let summary = format!(
                        "Could not write {} XMP {}",
                        n,
                        if n == 1 { "sidecar" } else { "sidecars" }
                    );
                    self.messages.warn_with_detail(summary, report.details());
                }
                sidecar_writer::SidecarFinished::Panicked(message) => {
                    self.messages.fail(message);
                }
            }
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn sidecar_writer_mut_for_tests(&mut self) -> &mut sidecar_writer::SidecarWriter {
        &mut self.sidecar_writer
    }
    /// The grid's latest request for the photo's edited thumbnail, if any.
    pub fn edited_ticket(&self, id: PhotoId) -> Option<u64> {
        self.cache.edited_ticket(id)
    }
    /// A built preview, as the photo's edited thumbnail (converted to the
    /// monitor profile first); the caller has checked it is still the photo's
    /// latest.
    pub fn show_built_preview(&mut self, id: PhotoId, image: &image::RgbImage) {
        self.cache.show_built(id, image);
    }
    /// What Synchronize Folder covers for the folder selected in the
    /// Folders panel, and its name; none for All Photographs, a collection
    /// or several folders.
    pub fn selected_sync_scope(&self) -> Option<(crate::catalog::folder_sync::SyncScope, String)> {
        use crate::catalog::folder_sync::SyncScope;
        let rest = self.selected_folders.single()?.strip_prefix("root:")?;
        let (root, relative) = rest.split_once('/').unwrap_or((rest, ""));
        let root = root.parse::<i64>().ok().map(RootId)?;
        if relative.is_empty() {
            let name = self
                .session
                .roots()
                .iter()
                .find(|(id, ..)| *id == root)
                .map(|(_, original, _)| {
                    std::path::Path::new(original)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_default();
            return Some((SyncScope::Root(root), name));
        }
        let folder = self
            .session
            .folders()
            .iter()
            .find(|f| f.root == root && f.relative.trim_end_matches('/') == relative)?;
        let name = relative.rsplit('/').next().unwrap_or(relative).to_string();
        Some((SyncScope::Folder(folder.id), name))
    }
    /// The root and logical path of catalog folder `id`, as the Library has it.
    pub fn folder_place(&self, id: FolderId) -> Option<(RootId, String)> {
        let folder = self.session.folders().iter().find(|f| f.id == id)?;
        Some((folder.root, folder.relative.clone()))
    }
    /// Creates a virtual copy of `id` and selects it. Made while a
    /// collection is shown, the copy joins it, as in Lightroom.
    pub fn create_virtual_copy(&mut self, id: PhotoId) -> Result<Committed<PhotoId>> {
        let before = self.listed_paths();
        let made = self
            .session
            .create_virtual_copy(id, self.filters.collection)?;
        if self.listed_after(&made.listed, &before, "Copy made") {
            self.show(made.value);
            if let Some(p) = self.photo(made.value) {
                self.messages
                    .done(format!("Created {} of {}", p.copy_name, p.filename));
            }
        }
        Ok(made)
    }
    pub fn set_copy_as_master(&mut self, id: PhotoId) -> Result<Committed<()>> {
        // What the background reads read of the masters before is dropped; read
        // again after.
        self.stop_background_reads();
        let before = self.listed_paths();
        let made = match self.session.set_copy_as_master(id) {
            Ok(made) => made,
            Err(e) => {
                self.start_background_reads();
                return Err(e);
            }
        };
        self.people_master_changed();
        if self.listed_after(&made.listed, &before, "Master changed") {
            self.show(id);
            if let Some(p) = self.photo(id) {
                self.messages
                    .done(format!("This copy is now the master of {}", p.filename));
            }
        }
        self.start_background_reads();
        Ok(made)
    }
    /// Brings what is shown in step after a change to the catalog, and says
    /// so when the catalog could not be read again after `done`. Returns
    /// whether it was.
    fn listed_after(&mut self, listed: &Result<()>, before: &HashSet<PathBuf>, done: &str) -> bool {
        match listed {
            Ok(()) => {
                self.mark_gained_available(before);
                self.reloaded();
                true
            }
            Err(e) => {
                self.messages.fail(format!(
                    "{done}, but the catalog could not be read again: {e:#}"
                ));
                false
            }
        }
    }
    /// Removes root `root`, named `name`, which has no folder left in the
    /// catalog; its folder stays on disk.
    pub fn remove_empty_root(&mut self, root: crate::catalog::RootId, name: &str) -> Result<()> {
        let before = self.listed_paths();
        let removed = self.session.remove_empty_root(root)?;
        let key = format!("root:{root}");
        if self
            .selected_folders
            .keys()
            .iter()
            .any(|k| folder_selection::rekeyed(k, &key).is_some())
        {
            self.selected_folders.clear();
            self.filters.folder_scope = None;
        }
        if self.listed_after(&removed.listed, &before, "Root removed") {
            match removed.value {
                true => self.messages.done(format!(
                    "Removed {name} from the catalog. Its folder is still on disk."
                )),
                false => self.messages.warn(format!(
                    "{name} was not removed: it has folders in the catalog again."
                )),
            }
        }
        Ok(())
    }
    /// Removes `folders` and their photos from the catalog, leaving the files;
    /// returns the photos removed. The Library shows All Photographs if it
    /// showed one of them. An error means nothing was removed. Folders
    /// `exported` are removed only while they are still what was exported.
    pub fn remove_folders(
        &mut self,
        folders: &HashSet<FolderId>,
        name: &str,
        exported: Option<&crate::catalog::ExportedFolders>,
    ) -> Result<Committed<Vec<PhotoId>>> {
        // Forgotten first: once removed, their ids can be reused, so their
        // previews must go even if removing or reading the catalog again
        // fails. Copies of these photos are kept with them. What was read of
        // batches to stack too: read again once they are gone.
        self.import_bursts = None;
        let going: Vec<PhotoId> = self
            .session
            .photos()
            .iter()
            .filter(|p| folders.contains(&p.folder))
            .map(|p| p.id)
            .collect();
        for photo in self.session.photos() {
            if going.contains(&photo.id) || photo.master.is_some_and(|m| going.contains(&m)) {
                self.cache.forget(photo.id);
                self.screen.forget(photo.id);
            }
        }
        // The folders chosen with their subfolders, shown or not: a folder
        // of folders shown alone has no photos of its own to tell.
        let shown_going = self
            .selected_folders
            .keys()
            .iter()
            .filter_map(|key| self.folder_ids(key, true))
            .flatten()
            .any(|f| folders.contains(&f));
        let before = self.listed_paths();
        let ids: Vec<FolderId> = folders.iter().copied().collect();
        let removed = match self.session.remove_folders(&ids, exported) {
            Ok(removed) => removed,
            Err(e) => {
                // Nothing removed: the reads it stopped go on.
                self.start_background_reads();
                return Err(e);
            }
        };
        if shown_going {
            self.selected_folders.clear();
            self.filters.folder_scope = None;
        }
        for id in &removed.value {
            self.selection.forget_photo(*id);
            self.filter_badges_cache.borrow_mut().1.remove(id);
        }
        *self.filter_usage_counts_cache.borrow_mut() = None;
        if self.listed_after(&removed.listed, &before, "Folder removed") {
            let n = removed.value.len();
            self.messages.done(format!(
                "Removed {name} and its {n} photo{} from the catalog. The files are still on disk.",
                if n == 1 { "" } else { "s" }
            ));
        } else {
            // The session dropped the removed photos from its lists anyway;
            // what is shown follows them before anything reads those lists.
            self.reloaded();
        }
        self.start_background_reads();
        Ok(removed)
    }
    /// Starts the background reads again for what is still missing, unless
    /// suspended: capture times, photo info, bursts to stack and checksums.
    pub fn start_background_reads(&mut self) {
        self.start_capture_times();
        self.start_photo_info();
        self.start_import_stacks();
        self.start_checksums();
    }
    /// Removes virtual copy `id`; returns its master, which is selected. An
    /// error means the copy is still there.
    pub fn remove_virtual_copy(&mut self, id: PhotoId) -> Result<Committed<Option<PhotoId>>> {
        let photo = self.photo(id).cloned();
        // Forgotten first: once the copy is removed its id can be reused, so its
        // previews must go even if reading the catalog again fails.
        self.cache.forget(id);
        self.screen.forget(id);
        self.filter_badges_cache.borrow_mut().1.remove(&id);
        *self.filter_usage_counts_cache.borrow_mut() = None;
        // What the background reads read before may hold the id: dropped, and read
        // again after.
        self.stop_background_reads();
        let before = self.listed_paths();
        let removed = match self.session.remove_virtual_copy(id) {
            Ok(removed) => removed,
            Err(e) => {
                self.start_background_reads();
                return Err(e);
            }
        };
        self.selection.forget_photo(id);
        let master = photo.as_ref().and_then(|p| p.master);
        if self.listed_after(&removed.listed, &before, "Copy removed") {
            if let Some(master) = master {
                self.show(master);
            }
            if let Some(p) = photo {
                self.messages
                    .done(format!("Removed {} of {}", p.copy_name, p.filename));
            }
        } else {
            // The session dropped the copy from its lists anyway; what is shown
            // follows them before anything reads those lists.
            self.reloaded();
        }
        self.start_background_reads();
        Ok(Committed {
            value: master,
            listed: removed.listed,
        })
    }
    /// Selects photo `id`, showing it: its stack expanded, and the filters
    /// and folder that hide it cleared.
    pub fn show(&mut self, id: PhotoId) {
        // A photo a collapsed stack hides shows once its stack is expanded.
        self.expand_stack_of(id);
        if !self
            .visible
            .iter()
            .any(|i| self.session.photos()[*i].id == id)
        {
            if !self.filters.members.contains(&id) {
                self.filters.collection = None;
                self.filters.previous_import = false;
            }
            // Filters turned off with Cmd+L hide nothing, and are kept.
            if self.filters.enabled {
                self.filters.clear_bar();
            }
            self.filter();
        }
        // Outside the folder shown, or no longer offline: All Photographs.
        if !self
            .visible
            .iter()
            .any(|i| self.session.photos()[*i].id == id)
        {
            self.filters.folder_scope = None;
            self.filters.collection = None;
            self.filters.previous_import = false;
            self.filters.only_missing = false;
            self.selected_folders.clear();
            self.filter();
        }
        self.select(Some(id));
    }
    /// Converts the Library's previews to the monitor profile `profile` from
    /// now on (none: sRGB as it is); the workspace sets it every frame.
    pub fn set_display(&mut self, profile: Option<std::path::PathBuf>) {
        let display = crate::app::preferences::display_profile::DisplayProfile::new(profile);
        self.ui_signals.display_changed = Some(display.clone());
        self.screen.set_display(display.clone());
        self.cache.set_display(display);
        self.ui_signals.gpu_prune_previews = true;
        self.ui_signals.gpu_prune_screen = true;
        self.ui_signals.gpu_prune_zoom = true;
    }
    /// Drains CPU-only completed preview worker channels (`cache` and `screen`)
    /// without running catalog/SQLite polls. Used by both [`Self::poll_previews`]
    /// and occluded/minimized ungated ticks so finished thumbnails, Develop
    /// edited previews, and screen previews clear foreground pause state even
    /// when no window frame is drawn. When `retry_deferred` is `true` and reads
    /// are not suspended, also retries thumbnails that overflowed `thumb_tx` on
    /// an earlier visible frame so an occluded grid drains to idle.
    pub(crate) fn poll_preview_workers(&mut self, retry_deferred: bool) {
        self.cache.poll();
        for (path, renew_thumb) in self.cache.take_invalidated_files() {
            self.refresh_in_memory_file(&path, renew_thumb);
        }
        if retry_deferred && !self.reads_suspended {
            self.cache.retry_deferred_thumbnails();
        }
        self.ui_signals.gpu_prune_previews = true;
        self.screen.poll();
        self.ui_signals.gpu_prune_screen = true;
        for e in self.screen.take_failures() {
            self.messages.warn(format!("Preview unavailable: {e}"));
        }
    }
    /// Drain in every workspace so the bounded worker never waits for the grid.
    pub fn poll_previews(&mut self) {
        if self.availability.poll(false, self.session.photos()) {
            self.availability_known();
        }
        self.refusal_probe.drain();
        self.poll_smart();
        self.poll_capture_times();
        self.poll_photo_info();
        self.poll_import_stacks();
        self.poll_checksums();
        self.poll_reread_batch();
        self.poll_sidecar_writer();
        self.poll_preview_workers(false);
    }

    /// Replaces `slot`'s demand directly (for retained-mode frontends and
    /// tests) and republishes the cross-consumer union.
    #[allow(dead_code)]
    pub fn set_preview_demand(&mut self, slot: PreviewSlot, demand: SlotDemand) {
        self.cache.set_slot_demand(slot, demand);
    }
    /// Clears `slot`'s thumbnail/edited-preview demand without disturbing any
    /// other consumer slot.
    #[allow(dead_code)]
    pub fn clear_preview_slot(&mut self, slot: PreviewSlot) {
        self.cache.clear_slot(slot);
    }
    /// Clears `slot`'s screen-preview demand without disturbing any other slot.
    #[allow(dead_code)]
    pub fn clear_screen_slot(&mut self, slot: ScreenSlot) {
        self.screen.clear_slot(slot);
    }
    /// At full pace, asks for the edited previews of photos just ahead of the
    /// grid's visible range, skipping photos on known remote/network mounts.
    pub fn request_ahead(&mut self) {
        if self.reads_suspended {
            return;
        }
        let locality = self.volumes.ahead_locality();
        if locality != self.ahead_locality {
            self.ahead_locality = locality;
            self.ahead_locality_version += 1;
        }
        let catalog = self.session.catalog();
        let filters = &self.extension_filters;
        let ahead_locality = &self.ahead_locality;
        let sdr_rendition = self.sdr_rendition;
        self.cache.request_ahead_with_filter(
            self.session.photos(),
            (self.shown_version, &self.visible),
            self.grid_shown.end,
            self.ahead_locality_version,
            |path| ahead_locality.allows_ahead(path),
            |id| {
                edit_source_with_filters(catalog, id, Some(filters))
                    .map(|s| s.with_sdr_rendition(sdr_rendition))
            },
        );
    }
    /// How fast edited previews are rendered from now on: at full pace while
    /// the Library is in front and nothing else renders.
    pub fn set_preview_pace(&mut self, pace: edits::Pace) {
        self.cache.set_pace(pace);
    }
    /// Updates the heavy-work and user-checksum-pause inputs for automatic
    /// background catalog readers (`capture_times`, `photo_info`,
    /// `import_stacks`, and `checksums`) and applies the effective pause state.
    pub fn sync_background_pause(&mut self, heavy_work: bool, checksums_user_paused: bool) {
        self.heavy_work_busy = heavy_work;
        if !heavy_work && self.document_loading {
            // `heavy_work` always covers `Kind::Loader` (`document.loading()`),
            // so when heavy work clears while occluded/minimized, clear stale
            // `document_loading` too so background readers and availability can
            // resume without waiting for the next visible draw pass.
            self.document_loading = false;
        }
        self.availability
            .set_paused(self.document_loading || self.cache.has_pending_thumbnails());
        self.checksums_user_paused = checksums_user_paused;
        self.apply_background_pause();
    }
    /// Whether any visible Library thumbnail, visible/Develop edited preview,
    /// visible stand-in preview, or visible screen preview is currently in
    /// flight.
    fn has_foreground_preview_work(&self) -> bool {
        self.cache.has_pending_thumbnails()
            || self.cache.has_pending_visible_edits()
            || self.screen.has_pending_visible()
    }
    fn apply_background_pause(&mut self) {
        let foreground =
            self.document_loading || self.heavy_work_busy || self.has_foreground_preview_work();
        self.session
            .set_background_pause_flags(foreground, self.checksums_user_paused);
    }
    /// Pauses or resumes remote directory availability scans and automatic
    /// background catalog readers based on whether a foreground photo load
    /// (`loading`), heavy work, or visible Library previews are currently
    /// pending, and lazily schedules incremental checks for any unchecked
    /// remote directories now in view.
    pub fn sync_availability_pause(&mut self, loading: bool) {
        self.document_loading = loading;
        let pause = loading || self.cache.has_pending_thumbnails();
        self.availability.set_paused(pause);
        self.apply_background_pause();
        self.ensure_visible_checked();
    }
    /// Queues the previews a shown photo needs under consumer `slot`; its edit
    /// comes from the catalog, and without one, should its file have no
    /// embedded preview to show, it is developed with the defaults.
    pub fn request_previews_in(&mut self, slot: PreviewSlot, photo: &Photo) {
        if self.reads_suspended {
            return;
        }
        let (catalog, defaults, filters, sdr_rendition) = (
            self.session.catalog(),
            &self.defaults,
            &self.extension_filters,
            self.sdr_rendition,
        );
        self.cache.request_in(
            slot,
            photo,
            || {
                edit_source_with_filters(catalog, photo.id, Some(filters))
                    .map(|s| s.with_sdr_rendition(sdr_rendition))
            },
            || EditSource::Defaults(defaults.clone(), photo.orientation),
        );
    }
    /// Replaces the edited-preview worker's queue with one nothing takes from:
    /// what is sent to it is read from the returned end.
    #[cfg(any(test, feature = "test-support"))]
    pub fn detach_edited_previews(&mut self) -> edits::Sent {
        let (queue, sent) = edits::EditQueue::detached();
        self.cache.edit_tx = queue;
        sent
    }
    /// Shows Develop's latest render as the photo's thumbnail and caches it
    /// under the edit it was rendered with, and what it shows of AI Denoise
    /// (`ai`), for the file `rendered` names (the one its pixels were decoded
    /// from); without one it is not cached. A render of the photo's editable
    /// preview is cached under the copy's file, never the original's, so the
    /// original's renders never find it.
    pub fn update_edited(
        &mut self,
        id: PhotoId,
        rendered: Option<RenderedFrom<'_>>,
        ai: PreviewAi,
        image: image::RgbImage,
        recipe: &crate::model::recipe::Recipe,
    ) {
        let resolved = recipe
            .has_filters()
            .then(|| self.extension_filters.resolve(recipe));
        self.update_edited_with_filters(id, rendered, ai, image, recipe, resolved);
    }
    /// Like [`Self::update_edited`], tagging the cached thumbnail with the exact
    /// [`crate::develop::filters::ResolvedFilters`] captured when the render ran
    /// rather than re-resolving against a possibly-reloaded filter registry.
    pub fn update_edited_with_filters(
        &mut self,
        id: PhotoId,
        rendered: Option<RenderedFrom<'_>>,
        ai: PreviewAi,
        image: image::RgbImage,
        recipe: &crate::model::recipe::Recipe,
        rendered_filters: Option<std::sync::Arc<crate::develop::filters::ResolvedFilters>>,
    ) {
        let Some(original) = self.photo(id).map(|p| p.path.clone()) else {
            return;
        };
        let (path, stamp) = match rendered {
            None => (original, None),
            Some(RenderedFrom::Original(file)) => (original, Some(file.stamp())),
            Some(RenderedFrom::Copy(copy, file)) => (copy.to_path_buf(), Some(file.stamp())),
        };
        let source = EditSource::saved_with_resolved(recipe.clone(), rendered_filters)
            .with_sdr_rendition(self.sdr_rendition);
        self.cache.store_edited(id, path, stamp, &source, ai, image);
        self.filter_badges_cache.borrow_mut().1.remove(&id);
        *self.filter_usage_counts_cache.borrow_mut() = None;
    }
    /// Renders photo `id` with the edit `recipe` as its thumbnail, the one shown
    /// staying until it comes: for an edit Develop shows but renders no
    /// thumbnail of, as with the Crop tool open. Not kept in the preview cache
    /// until rendered; the latest request for the photo wins.
    pub fn render_edited(&mut self, id: PhotoId, recipe: &crate::model::recipe::Recipe) {
        let Some(photo) = self.photo(id).cloned() else {
            return;
        };
        self.cache.render_edited(
            &photo,
            EditSource::saved_with_filters(recipe.clone(), Some(&self.extension_filters))
                .with_sdr_rendition(self.sdr_rendition),
        );
        self.filter_badges_cache.borrow_mut().1.remove(&id);
        *self.filter_usage_counts_cache.borrow_mut() = None;
    }
    /// Current HDR-to-SDR rendition mode used for Library previews and thumbnails.
    pub fn sdr_rendition(&self) -> crate::model::hdr::SdrRenditionMode {
        self.sdr_rendition
    }
    /// Sets the HDR-to-SDR rendition mode for Library previews and thumbnails,
    /// invalidating only HDR edits (leaving ordinary SDR edits cached).
    pub fn set_sdr_rendition(&mut self, mode: crate::model::hdr::SdrRenditionMode) {
        if self.sdr_rendition == mode {
            return;
        }
        self.sdr_rendition = mode;
        self.defaults.sdr_rendition = mode;
        // Inspect only photos actually tracked in the bounded in-memory preview
        // and screen caches rather than scanning the entire catalog on the UI
        // thread (empty caches on catalog open cost O(1)). Confirmed-unedited
        // photos only need checking when raw defaults may enable HDR.
        let defaults_hdr = super::previews::source::defaults_may_enable_hdr(&self.defaults.develop);
        let mut tracked: std::collections::HashSet<PhotoId> = self
            .cache
            .tracked_edit_ids(defaults_hdr)
            .into_iter()
            .collect();
        tracked.extend(self.screen.tracked_ids());
        let mut invalidated = false;
        for id in tracked {
            let is_hdr = match self.session.catalog().preview_edit(id) {
                Ok(crate::catalog::PreviewEdit::Saved(Ok(recipe))) => {
                    recipe.as_rendered().hdr.is_active()
                }
                Ok(crate::catalog::PreviewEdit::Lightroom(text, _)) => {
                    super::previews::source::lightroom_has_hdr(&text)
                }
                Ok(crate::catalog::PreviewEdit::None) => defaults_hdr,
                _ => false,
            };
            if is_hdr {
                self.cache.invalidate_edited(id);
                self.screen.forget(id);
                invalidated = true;
            }
        }
        if invalidated {
            self.ui_signals.gpu_prune_screen = true;
        }
        self.loupe_stored = None;
        self.ui_signals.one_to_one_stale = true;
    }
    /// Attaches the app's shared extension filter host and refreshes affected previews
    /// whenever the filter host generation changes (install, enable/disable, dev reload).
    pub fn set_extension_filters(&mut self, filters: crate::app::extensions::filters::FilterHost) {
        self.extension_filters = filters;
        self.extension_filters_gen = self.extension_filters.generation();
        self.filter_badges_cache.borrow_mut().1.clear();
    }
    /// Refreshes edited Library previews and badges for photos using extension filters
    /// whenever the extension filter host generation advances.
    pub fn sync_extension_filters(&mut self) {
        let current = self.extension_filters.generation();
        if current == self.extension_filters_gen {
            return;
        }
        self.extension_filters_gen = current;
        self.filter_badges_cache.borrow_mut().1.clear();
        let candidates = self
            .session
            .catalog()
            .filter_candidate_photos()
            .unwrap_or_default();
        let affected: Vec<PhotoId> = candidates
            .into_iter()
            .filter_map(|id| {
                let edit = self.session.catalog().preview_edit(id).ok()?;
                match edit {
                    crate::catalog::PreviewEdit::Saved(Ok(recipe)) if recipe.has_filters() => {
                        Some(id)
                    }
                    _ => None,
                }
            })
            .collect();
        if !affected.is_empty() {
            for id in affected {
                self.cache.ask_again(id);
                self.screen.forget(id);
            }
            self.ui_signals.gpu_prune_screen = true;
            self.loupe_stored = None;
            self.ui_signals.one_to_one_stale = true;
        }
    }
    /// Returns the cached highest-severity extension filter badge for `id`, if any.
    pub fn filter_badge_for(&self, id: PhotoId) -> Option<crate::develop::filters::FilterNotice> {
        let generation = self.extension_filters.generation();
        let mut cache = self.filter_badges_cache.borrow_mut();
        if cache.0 != generation {
            cache.0 = generation;
            cache.1.clear();
        }
        if let Some(cached) = cache.1.get(&id) {
            return cached.clone();
        }
        let badge = match self.session.catalog().preview_edit(id) {
            Ok(crate::catalog::PreviewEdit::Saved(Ok(recipe))) if recipe.has_filters() => {
                self.extension_filters.badge_for_recipe(&recipe)
            }
            _ => None,
        };
        cache.1.insert(id, badge.clone());
        badge
    }
    /// Counts how many photos in the open catalog reference any filter from `extension_id`.
    /// Cached across UI frames and invalidated whenever catalog edits or photo lists change.
    pub fn extension_filter_photo_count(&self, extension_id: &str) -> usize {
        let mut cache = self.filter_usage_counts_cache.borrow_mut();
        let counts = cache.get_or_insert_with(|| {
            let mut map: HashMap<String, usize> = HashMap::new();
            let mut seen_on_photo = std::collections::HashSet::new();
            let candidates = self
                .session
                .catalog()
                .filter_candidate_photos()
                .unwrap_or_default();
            for id in candidates {
                if let Ok(crate::catalog::PreviewEdit::Saved(Ok(recipe))) =
                    self.session.catalog().preview_edit(id)
                {
                    if !recipe.has_filters() {
                        continue;
                    }
                    seen_on_photo.clear();
                    for f in &recipe.filters {
                        seen_on_photo.insert(f.extension_id.clone());
                    }
                    for m in &recipe.masks {
                        for f in &m.filters {
                            seen_on_photo.insert(f.extension_id.clone());
                        }
                    }
                    for ext in seen_on_photo.drain() {
                        *map.entry(ext).or_insert(0) += 1;
                    }
                }
            }
            map
        });
        counts.get(extension_id).copied().unwrap_or(0)
    }
    /// An AI Denoise result was stored for the file at `path`: its photos' edited
    /// previews are asked for again, so one shown plain shows the result. What is
    /// shown stays until the new preview arrives.
    pub fn ai_result_stored(&mut self, path: &std::path::Path) {
        let ids: Vec<PhotoId> = self
            .session
            .photos()
            .iter()
            .filter(|p| p.path == path)
            .map(|p| p.id)
            .collect();
        for id in ids {
            self.cache.ask_again(id);
            self.screen.forget(id);
        }
        self.loupe_stored = None;
        self.ui_signals.gpu_prune_screen = true;
    }
    pub(crate) fn take_stand_in_renewed(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.stand_in_renewed)
    }
    /// The file at `path` was saved again by another program: its photos'
    /// thumbnails and previews are made again from it, those shown staying
    /// until the new ones come, as a file saved with another program's
    /// compression can take a while to decode.
    #[cfg(any(test, feature = "test-support"))]
    pub fn file_rewritten(&mut self, path: &std::path::Path) {
        self.cache.invalidate_file(path.to_path_buf());
        self.refresh_in_memory_file(path, true);
    }
    /// Marks `path` as rewritten by another program (`Edit In`), with its live
    /// stamp when the stamp changed: thumbnails bypass the cache immediately
    /// and stale rows are purged off the UI thread before signalling
    /// separate-connection readers (Loupe, Compare, magnifier, edited
    /// previews) to re-read.
    pub fn file_rewritten_at(
        &mut self,
        path: &std::path::Path,
        live: Option<crate::catalog::preview_cache::Stamp>,
    ) {
        self.stand_in_renewed.push(path.to_path_buf());
        self.cache.renew_file(path);
        for id in self
            .session
            .photos()
            .iter()
            .filter(|p| p.path == path)
            .map(|p| p.id)
            .collect::<Vec<_>>()
        {
            self.refusal_probe.invalidate_photo(id);
        }
        self.cache.invalidate_rewritten(path.to_path_buf(), live);
    }
    fn refresh_in_memory_file(&mut self, path: &std::path::Path, renew_thumb: bool) {
        if renew_thumb {
            self.cache.renew_file(path);
        }
        self.stand_in_renewed.push(path.to_path_buf());
        self.ui_signals.renewed_files.push(path.to_path_buf());
        let ids: Vec<PhotoId> = self
            .session
            .photos()
            .iter()
            .filter(|p| p.path == path)
            .map(|p| p.id)
            .collect();
        for id in ids {
            self.refusal_probe.invalidate_photo(id);
            self.cache.ask_again(id);
            self.screen.forget(id);
        }
        self.loupe_stored = None;
        self.ui_signals.gpu_prune_screen = true;
        self.ui_signals.gpu_prune_zoom = true;
    }
    /// The selected photo, or else the first one shown in the current
    /// folder or filter (which then becomes selected), as Lightroom does
    /// when switching to Develop.
    pub fn selected_or_first(&mut self) -> Option<PhotoId> {
        if self.selection.active.is_none() {
            self.select(self.visible.first().map(|i| self.session.photos()[*i].id));
        }
        self.selection.active
    }
    /// Previews photos without an edit with `defaults` from now on; the ones
    /// shown with the previous defaults are made again.
    pub fn set_defaults(&mut self, defaults: PreviewDefaults) {
        self.set_defaults_preserving(defaults, None);
    }

    /// A manual import may leave the current Develop recipe unchanged. Its
    /// existing render remains valid; other unedited photos still invalidate.
    pub fn set_defaults_preserving(
        &mut self,
        mut defaults: PreviewDefaults,
        current: Option<PhotoId>,
    ) {
        defaults.sdr_rendition = self.sdr_rendition;
        self.defaults = defaults;
        self.screen.clear();
        self.cache.defaults_changed();
        // Develop's renders of photos without an edit: back to the embedded
        // preview until Develop shows one with the new defaults.
        let unedited: Vec<PhotoId> = self
            .cache
            .edited_ids()
            .filter(|id| Some(*id) != current && edit_source(self.session.catalog(), *id).is_none())
            .collect();
        for id in unedited {
            self.cache.forget(id);
        }
        self.loupe_stored = None;
        self.ui_signals.gpu_prune_previews = true;
        self.ui_signals.gpu_prune_screen = true;
        self.ui_signals.one_to_one_stale = true;
    }
    /// Whether the photo's thumbnail already shows its edit (crop included).
    pub fn has_edited_thumbnail(&self, id: PhotoId) -> bool {
        self.cache.has_edited(id)
    }
    pub fn preview_progress_active(&self) -> bool {
        self.cache.progress_active() || self.availability.checking_progress().is_some()
    }
}

/// What the Library says after the catalog it opened was upgraded.
fn upgrade_note(upgraded: &crate::catalog::Upgraded) -> String {
    let mut note = format!(
        "This catalog was upgraded for this release. A copy of it as it was is at {}; \
         older releases of RAWmakase open that copy, not the catalog.",
        upgraded.backup.display()
    );
    if let Some(earlier) = upgraded.earlier_backups_note() {
        note.push(' ');
        note.push_str(&earlier);
    }
    if upgraded.unreadable > 0 {
        note.push_str(&format!(
            " {} stored edits could not be read and were left as they were.",
            upgraded.unreadable
        ));
    }
    if let Some(error) = &upgraded.vacuum_error {
        note.push_str(&format!(
            " The disk space it no longer needs could not be given back ({error})."
        ));
    }
    note
}
/// The edit a photo's previews are rendered with: its RAWmakase recipe, or
/// else its Lightroom settings.
pub fn edit_source(catalog: &Catalog, id: PhotoId) -> Option<EditSource> {
    EditSource::of(catalog.preview_edit(id).ok()?)
}
/// Like [`edit_source`], capturing resolved extension filters when present.
pub fn edit_source_with_filters(
    catalog: &Catalog,
    id: PhotoId,
    filters: Option<&crate::app::extensions::filters::FilterHost>,
) -> Option<EditSource> {
    EditSource::of_with_filters(catalog.preview_edit(id).ok()?, filters)
}

#[cfg(test)]
mod priority_tests {
    use super::*;

    #[test]
    fn unmeasured_priority_directories_caps_initial_count_and_puts_active_folder_first()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        for i in 0..24 {
            let folder = photos.join(format!("f{i:02}"));
            std::fs::create_dir_all(&folder)?;
            std::fs::write(folder.join("img.ARW"), b"raw")?;
        }
        let catalog_path = dir.path().join("catalog.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;
        let opened = crate::catalog_session::CatalogSession::open(
            &crate::catalog::CatalogLocation::File(catalog_path),
        )?;
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        let mut library = LibraryCore::from_ready_deferred(
            ready,
            crate::app::shell::host::noop_wake(),
            &Default::default(),
        );
        // Pick the last folder's photo as active while `grid_shown` is still unmeasured.
        let last_photo = library
            .session
            .photos()
            .iter()
            .find(|p| p.path.parent().is_some_and(|d| d.ends_with("f23")))
            .expect("f23 photo")
            .clone();
        library.select(Some(last_photo.id));
        let dirs = library.priority_directories();
        assert_eq!(
            dirs.len(),
            INITIAL_PRIORITY_DIRS,
            "unmeasured grid_shown must cap initial priority folders"
        );
        assert_eq!(
            dirs.first().map(PathBuf::as_path),
            last_photo.path.parent(),
            "active photo's folder must lead priority directories"
        );
        Ok(())
    }

    #[test]
    fn ensure_visible_checked_coalesces_while_checking_and_advances_after_completion()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos_dir = dir.path().join("photos");
        let dir_a = photos_dir.join("a");
        let dir_b = photos_dir.join("b");
        std::fs::create_dir_all(&dir_a)?;
        std::fs::create_dir_all(&dir_b)?;
        std::fs::write(dir_a.join("a.ARW"), b"raw")?;
        std::fs::write(dir_b.join("b.ARW"), b"raw")?;
        let catalog_path = dir.path().join("catalog.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos_dir)?;
        let opened = crate::catalog_session::CatalogSession::open(
            &crate::catalog::CatalogLocation::File(catalog_path),
        )?;
        let mut library = LibraryCore::from_ready(
            crate::app::catalog::types::ReadyCatalog::new(opened),
            crate::app::shell::host::noop_wake(),
            &Default::default(),
        );
        library.wait_for_availability();

        let stored_a = library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == "a.ARW")
            .unwrap()
            .path
            .clone();
        let stored_b = library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == "b.ARW")
            .unwrap()
            .path
            .clone();
        let parent_a = stored_a.parent().unwrap().to_path_buf();
        let parent_b = stored_b.parent().unwrap().to_path_buf();

        // Simulate a partial lazy state where neither `a` nor `b` is checked yet.
        library.availability = availability::Availability::default();
        // Start an incremental scan for `a` only, paused so it stays in flight.
        library.availability.set_paused(true);
        let wake = library.wake();
        library
            .availability
            .start_incremental(library.session.photos(), &[parent_a], false, &wake);
        assert!(library.availability.checking());
        assert!(!library.availability.is_replace_running());

        // Scrolling/focusing `b` while `a` is scanning must NOT cancel `a` or
        // spawn a second concurrent scan thread.
        let root_id = library.session.roots()[0].0;
        library.click_folder_for_tests(&format!("root:{root_id}/b"));
        library.sync_availability_pause(false);
        assert!(library.availability.checking());

        // First volume survey arriving during an incremental scan must not
        // latch `recheck_on_availability` onto an incremental scan.
        let mut online = HashMap::new();
        online.insert(
            crate::platform::volume::Volume {
                name: "NAS".into(),
                mount: Some(PathBuf::from("/Volumes/NAS")),
                id: None,
            },
            (true, None),
        );
        library.volumes_checked(&online);
        assert!(!library.recheck_on_availability);

        // Once the first incremental scan finishes, `availability_known()`
        // automatically starts the sequential incremental scan for visible `b`.
        library.wait_for_availability();
        assert!(
            library.availability.checking(),
            "finishing one incremental scan must start the next unchecked visible folder"
        );
        library.wait_for_availability();
        assert!(!library.availability.checking());
        assert!(library.availability.unchecked_dirs(&[parent_b]).is_empty());
        Ok(())
    }

    #[test]
    fn pending_visible_thumbnails_pause_checksums_and_capture_times() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder)?;
        let raw_path = crate::environment::preview_reads::fixture::dng(&folder);
        let _ = raw_path;
        let catalog_path = dir.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&catalog_path)?;
        catalog.add_folder(&folder)?;
        let opened = CatalogSession::open(&crate::catalog::CatalogLocation::File(catalog_path))?;
        let mut library = LibraryCore::from_ready(
            crate::app::catalog::types::ReadyCatalog::new(opened),
            crate::app::shell::host::noop_wake(),
            &Default::default(),
        );
        library.wait_for_availability_held();

        let stored = library.session.photos()[0].path.clone();
        // Simulate a visible embedded thumbnail request in flight.
        library.cache.pending.insert(stored.clone());
        library.sync_availability_pause(false);

        library.start_checksums();
        library.start_capture_times();
        assert!(library.session.reading_checksums());
        assert!(library.session.reading_capture_times());
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(
            library.session.poll_checksums().saved.is_empty(),
            "checksums must stay paused while visible thumbnails are pending"
        );
        assert!(
            library.session.poll_capture_times().saved.times.is_empty(),
            "capture-date backfill must stay paused while visible thumbnails are pending"
        );
        assert!(
            library.session.reading_checksums() && library.session.reading_capture_times(),
            "both readers must remain blocked while visible thumbnails are pending"
        );

        // Once visible thumbnails clear, both readers resume and finish.
        library.cache.pending.remove(&stored);
        library.sync_availability_pause(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while library.session.reading_checksums() || library.session.reading_capture_times() {
            assert!(
                std::time::Instant::now() < deadline,
                "readers did not resume"
            );
            library.poll_checksums();
            library.poll_capture_times();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(library.session.checksum_count(), (1, 1));
        assert!(
            library
                .session
                .catalog()
                .photos_to_read_exif_capture()?
                .is_empty(),
            "capture-date backfill must finish once visible thumbnails clear"
        );
        Ok(())
    }

    #[test]
    fn visible_edits_pause_background_readers_while_offscreen_and_ahead_do_not() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder)?;
        let _ = crate::environment::preview_reads::fixture::dng(&folder);
        let catalog_path = dir.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&catalog_path)?;
        catalog.add_folder(&folder)?;
        let opened = CatalogSession::open(&crate::catalog::CatalogLocation::File(catalog_path))?;
        let mut library = LibraryCore::from_ready(
            crate::app::catalog::types::ReadyCatalog::new(opened),
            crate::app::shell::host::noop_wake(),
            &Default::default(),
        );
        library.wait_for_availability_held();

        // Detach edited previews so queued edit jobs stay in flight deterministically.
        let _sent = library.detach_edited_previews();
        let photo = library.session.photos()[0].clone();
        let recipe = crate::model::recipe::Recipe::default();

        // 1. An off-screen `ahead` render must NOT pause background readers.
        library.cache.set_pace(edits::Pace::Full);
        library.cache.begin_slot(PreviewSlot::Grid);
        library.cache.commit_slot(PreviewSlot::Grid, 0);
        let photos = library.session.photos().to_vec();
        library.cache.request_ahead(&photos, (1, &[0]), 0, |_| {
            Some(EditSource::saved(recipe.clone()))
        });
        assert_eq!(library.cache.ahead.len(), 1);
        assert!(
            !library.cache.has_pending_visible_edits(),
            "off-screen ahead render must not count as foreground preview work"
        );

        // 2. Promoting that in-flight `ahead` render into view DOES pause them.
        library.cache.begin_slot(PreviewSlot::Grid);
        library
            .cache
            .request_edited_in(PreviewSlot::Grid, &photo, || {
                Some(EditSource::saved(recipe.clone()))
            });
        library.cache.commit_slot(PreviewSlot::Grid, 1);
        assert!(
            library.cache.has_pending_visible_edits(),
            "promoted ahead render scrolled into view must pause background readers"
        );
        library.sync_availability_pause(false);

        library.start_checksums();
        std::thread::sleep(std::time::Duration::from_millis(120));
        assert!(
            library.session.poll_checksums().saved.is_empty(),
            "checksums must stay paused while a visible edited preview is in flight"
        );

        // 3. Scrolling `photo` out of view clears foreground preview pressure even
        // while the old off-screen edit job is still in flight.
        library.cache.clear_slot(PreviewSlot::Grid);
        assert!(!library.cache.has_pending_visible_edits());
        library.sync_availability_pause(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while library.session.reading_checksums() {
            assert!(
                std::time::Instant::now() < deadline,
                "checksums did not resume"
            );
            library.poll_checksums();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(library.session.checksum_count(), (1, 1));
        Ok(())
    }
}
