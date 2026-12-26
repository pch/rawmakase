//! Import Photos… (#806) in the app: copying photos from a card or any
//! folder into the library, as Lightroom Classic's Import (Copy) does.
//! `catalog::file_ops::import` owns the plan, the run and its recovery;
//! this is the dialog, its reads of the source ([`scan`]) and the run's
//! task.
//!
//! The dialog holds nothing while it is open. Its source is scanned on a
//! worker (a newer scan, or closing, cancels it, and an older scan's
//! results are dropped by their generation), then what it would do is
//! planned on a worker as its choices change, one plan at a time, the
//! latest input next, as Rename Photos plans. Import runs the plan shown
//! for exactly what is chosen: the open edit is saved first (a failed save
//! stops here, holding nothing), then `Activity::ChangingFiles` is taken until
//! the run begins: it decides first what a crash left, which can move or
//! remove photos, and plans again. From then on the photos are copied in the
//! background (`Activity::set_importing`): each is shown as soon as the catalog has it,
//! to be culled and edited while the rest is copied. Only what would change
//! the folders and files the run counts on waits: other file operations,
//! folder changes and opening another catalog.
//! The run plans again under the operation lock: should that plan differ
//! (another import took its Import #, a name was taken meanwhile), nothing
//! is done and the dialog comes back with the new names to confirm. When
//! the run ends, fails, panics or is stopped, the catalog is let go. Previous
//! Import is shown once, with the first photo; after that the Library stays
//! wherever the user goes.
//!
//! The choices are kept for the next import (`import-copy.json`) once
//! Import is asked for.
use super::State;
use super::types::{
    AddImportPlanned, Drive, Found, FoundSome, ImportPlanned, Pick, ScanSummary, Scanned, Thumbnail,
};
use crate::app::Editor;
use crate::app::export::naming::editor::{NameEditor, Outcome as EditorOutcome};
use crate::app::export::naming::menu::{self, Choice as NamingChoice};
use crate::app::export::naming::presets::{Library, Preset};
use crate::app::shell::dialogs::DialogPurpose;
use crate::app::shell::host::HostRequest;
use crate::app::ui::design::{self, Tone, button, inset, radius, size, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::widgets::{self, plural, pretty_path};
use crate::catalog::file_ops::{
    self, DateFolders, Duplicate, ExtensionCase, ImportMetadata, ImportOutcome, ImportPlan,
    ImportRequest, ImportSource, ImportStep, Organize, Outcome, Recovery,
};
use crate::catalog::{
    AddImportFile, AddImportOutcome, AddImportPlan, AddImportRequest, CatalogLocation, Choice,
    NewPhotoDefaults, PhotoId,
};
use crate::export_settings::{Decimal, NameContext, NameTemplate};
use eframe::egui::{self, Vec2};
use rawmakase_cancel::Cancel;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod stalls;

use rawmakase_app::app::file_ops::import::scan;
use rawmakase_app::app::file_ops::import::settings;
pub(in crate::app) use scan::FileReader;
pub(in crate::app) use settings::{ImportCopySettings, ImportMode};
pub(super) use stalls::Stopped;
use stalls::{Copying, NO_ANSWER, Reads, lock};

/// Tells each dialog, scan, plan and run of Import Photos from every other.
static TASKS: AtomicU64 = AtomicU64::new(1);
fn next_task() -> u64 {
    TASKS.fetch_add(1, Ordering::Relaxed)
}

/// One photo the scan found.
struct Row {
    path: PathBuf,
    /// Full scan metadata (`Some` when fully read; `None` for top-level
    /// siblings listed via `read_dir` in `selected_only` mode without reading
    /// their bytes on disk).
    source: Option<ImportSource>,
    /// Paired non-XMP sidecar paths discovered beside this photo in its folder
    /// (for example RAW+JPEG), carried for both `Found::Photo` and
    /// `Found::Listed`.
    paired_sidecars: Vec<PathBuf>,
    /// Master photo id if this exact path is already in the catalog.
    in_catalog: Option<PhotoId>,
    /// Suspected duplicate against the catalog (or full-scan Copy-mode
    /// `InImport`).
    duplicate: Option<Duplicate>,
    checked: bool,
}

/// When a scan last got further.
struct Pace {
    read: usize,
    since: Instant,
}

impl Pace {
    fn new() -> Self {
        Self {
            read: 0,
            since: Instant::now(),
        }
    }

    /// How long the scan, with `read` photos read by now, hasn't got
    /// further, once that is longer than [`NO_ANSWER`].
    fn stalled(&mut self, read: usize) -> Option<Duration> {
        if read != self.read {
            *self = Self {
                read,
                ..Self::new()
            };
        }
        Some(self.since.elapsed()).filter(|waited| *waited >= NO_ANSWER)
    }
}

/// Where the source's scan is.
enum Scan {
    /// No source yet.
    None,
    Reading {
        cancel: Arc<AtomicBool>,
        progress: scan::Progress,
        pace: Pace,
    },
    Done,
    Failed(String),
}

/// Import Photos…, open. Holds nothing.
pub(super) struct Importing {
    id: u64,
    catalog: CatalogLocation,
    settings: ImportCopySettings,
    /// Preferences' defaults for photos added, read as the dialog opened.
    defaults: NewPhotoDefaults,
    /// The region's decimal separator, read as the dialog opened.
    decimal: Decimal,
    /// The attached drives, once listed.
    drives: Option<Vec<Drive>>,
    /// The latest scan of `settings.source`: results and thumbnails of any
    /// other are dropped.
    generation: u64,
    scan: Scan,
    /// The photos found so far, in path order: the scan adds them as it
    /// reads them, and their suspected duplicates once it is done.
    rows: Vec<Row>,
    /// How long the scan's photos took to read.
    reads: Arc<Mutex<Reads>>,
    /// How many of the files the scan listed it has answered for: the
    /// others are shown by name until they are read.
    answered: usize,
    /// Files and folders the scan couldn't read, with why.
    unreadable: Vec<(PathBuf, String)>,
    /// The thumbnails read, by photo file: one can come in before the
    /// scan has read its photo.
    textures: HashMap<PathBuf, egui::TextureHandle>,
    /// Stops the thumbnails being read, through `stopped` alone.
    thumbnails: Arc<AtomicBool>,
    stopped: Stopped,
    reader: FileReader,
    /// The imported lens profiles `reader` reads with.
    lenses: crate::photo::LensProfiles,
    /// The Filename Template Editor, over the dialog.
    editor: Option<NameEditor>,
    saved: Library,
    /// Answers to where the destination is in the catalog.
    choices: Vec<Choice>,
    planned: Option<Planned>,
    /// The plans under way, one for each destination still looked at: its
    /// request, what it is of and when it was asked for.
    planning: Vec<(u64, Inputs, Instant)>,
    /// The catalog plans read, between plans.
    catalog_reader: Option<crate::catalog::Catalog>,
    /// The run found a plan other than the one shown, which is shown now.
    changed: bool,
    /// A host folder chooser is open for the source or destination.
    picking: bool,
    /// The source is the folder last imported from, not one chosen here: a
    /// card found among the drives takes its place.
    remembered_source: bool,
    /// When opened from multi-folder external file open/drop, holds all parent
    /// folders being browsed (empty for normal single-folder mode).
    extra_folders: Vec<PathBuf>,
    /// When opened for explicit files from the file manager/CLI/drop, only
    /// these files are read on disk while top-level siblings are listed via
    /// `read_dir` without opening their file bytes.
    selected_only: Option<Vec<PathBuf>>,
    /// Paths to keep checked across a rescan (for example when switching
    /// Add → Copy or toggling Include Subfolders after opening explicit files).
    preserve_checked: Option<HashSet<PathBuf>>,
    /// Opened from an external file open / drop rather than Import Photos…:
    /// committing preserves the user's previously saved source & subfolders.
    opened_for_files: bool,
    /// When a single file was opened from the file manager / CLI / drop: if
    /// already in the catalog (via symlink), opens it straight in Develop; if
    /// the user imports only that single file in Add mode, opens it in Develop.
    open_single_in_develop: Option<PathBuf>,
    /// Latest in-place Add plan.
    add_planned: Option<AddPlanned>,
    /// In-flight in-place Add plan request.
    add_planning: Option<(u64, AddInputs, Instant)>,
    /// Cancellation token for on-demand metadata reads of newly checked
    /// `Found::Listed` siblings.
    listed_reads: Arc<AtomicBool>,
    /// Paths of `Found::Listed` siblings currently being read on a worker.
    reading_listed: HashSet<PathBuf>,
}

/// What an in-place Add plan is made from.
#[derive(Clone, Debug, PartialEq)]
struct AddInputs {
    scan: u64,
    root_folder: Option<PathBuf>,
    checked: Vec<usize>,
    apply: ImportMetadata,
    skip_duplicates: bool,
    choices: Vec<Choice>,
}

struct AddPlanned {
    inputs: AddInputs,
    plan: Result<AddImportPlan, String>,
    again: Option<Instant>,
}

/// What a Copy plan is made from: the scan, the photos checked in it (by their
/// place in it), and where and how they go.
#[derive(Clone, Debug, PartialEq)]
struct Inputs {
    scan: u64,
    source: PathBuf,
    checked: Vec<usize>,
    destination: PathBuf,
    subfolder: String,
    organize: Organize,
    naming: Option<NameTemplate>,
    shoot_name: String,
    extensions: ExtensionCase,
    apply: ImportMetadata,
    skip_duplicates: bool,
    choices: Vec<Choice>,
}

struct Planned {
    inputs: Inputs,
    plan: Result<ImportPlan, String>,
    /// When to plan the same choices again: `None` for a plan that can run, or
    /// that waits for an answer here.
    again: Option<Instant>,
}

/// How often choices that can't be imported are planned again, at most: what
/// stops them can be put right outside the dialog (the destination's folder
/// made again, its drive attached, room made on it). A plan that takes long
/// waits [`SHOW_SHARE`] times as long.
const PLAN_AGAIN: Duration = Duration::from_secs(1);

/// When `plan`, which took `took`, is to be made again ([`Planned::again`]):
/// also one that can run but leaves photos out that aren't duplicates.
fn plan_again(plan: &ImportPlan, now: Instant, took: Duration) -> Option<Instant> {
    let left_out = |p: &file_ops::PlannedPhoto| p.destination.is_none() && p.duplicate.is_none();
    let stopped = !plan.can_run() || plan.photos.iter().any(left_out);
    (stopped && plan.ambiguous.is_none()).then(|| now + PLAN_AGAIN.max(took * SHOW_SHARE))
}

/// In-place Add import running on a worker.
pub(super) struct RunningAddImport {
    run: u64,
    catalog: CatalogLocation,
    cancel: Arc<AtomicBool>,
    photos: usize,
    open_single_in_develop: Option<PathBuf>,
}

impl RunningAddImport {
    pub(super) fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Import Photos (Copy) running, with its dialog for a plan to confirm again.
pub(super) struct RunningImport {
    dialog: Box<Importing>,
    inputs: Inputs,
    run: u64,
    cancel: Arc<AtomicBool>,
    photos: usize,
    /// What the run told of and [`Editor::poll_import`] hasn't taken yet.
    told: Arc<Mutex<Told>>,
    /// The photos decided, of `photos`.
    decided: usize,
    /// Previous Import was shown for this run.
    shown: bool,
    /// When photos may next be shown.
    next: Instant,
    /// How long the copies' reads of the source took.
    copies: Arc<Mutex<Reads>>,
}

/// What a run told of ([`ImportStep`]), summed up until it is taken.
#[derive(Default)]
struct Told {
    recovered: Option<Recovery>,
    began: bool,
    added: Vec<PhotoId>,
    decided: usize,
}

impl Told {
    fn add(&mut self, step: ImportStep) {
        match step {
            ImportStep::Recovered(recovery) => self.recovered = Some(recovery),
            ImportStep::Began => self.began = true,
            ImportStep::Decided { added, photos } => {
                self.added.extend(added);
                self.decided += photos;
            }
            // Timed where it is told ([`Copying`]).
            ImportStep::Reading(_) => {}
        }
    }
}

/// How often the photos an import adds are shown, at most. Each time takes
/// longer in a larger catalog, so it also waits [`SHOW_SHARE`] times what the
/// last one took.
const SHOW_EVERY: Duration = Duration::from_millis(500);
const SHOW_SHARE: u32 = 20;

impl Row {
    /// Whether it can be imported in `mode`: already-cataloged exact paths are
    /// never re-added in Add mode, and suspected duplicates are greyed out
    /// while Don't Import Suspected Duplicates is on.
    fn importable(&self, mode: ImportMode, skip_duplicates: bool) -> bool {
        if mode == ImportMode::Add {
            if self.in_catalog.is_some() {
                return false;
            }
            // In Add mode, selection-dependent `Duplicate::InImport` is derived
            // from the active Add plan (`add_current`) rather than stored on
            // the row, so unchecking an earlier match restores the remaining
            // photo.
            return !(skip_duplicates && self.duplicate.is_some_and(|d| d != Duplicate::InImport));
        }
        !(skip_duplicates && self.duplicate.is_some())
    }
    /// Known size on disk (companions and paired sidecars included), when scanned.
    fn size_bytes(&self) -> Option<u64> {
        self.source.as_ref().map(ImportSource::bytes)
    }
    /// Whether this row carries a paired JPEG sidecar (from either a full scan
    /// or a lightweight directory listing).
    fn has_jpeg_sidecar(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(ImportSource::has_jpeg_sidecar)
            || self.paired_sidecars.iter().any(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(crate::catalog::paired_sidecars::is_jpeg_ext)
            })
    }
}

/// Deepest common ancestor directory of `folders`, if all share one.
fn common_ancestor(folders: &[PathBuf]) -> Option<PathBuf> {
    let first = folders.first()?;
    let mut prefix: Vec<_> = first.components().collect();
    for folder in &folders[1..] {
        let comps: Vec<_> = folder.components().collect();
        let common = prefix
            .iter()
            .zip(&comps)
            .take_while(|(a, b)| a == b)
            .count();
        prefix.truncate(common);
        if prefix.is_empty() {
            return None;
        }
    }
    Some(prefix.into_iter().collect())
}

impl Importing {
    /// All folders currently scanned by this dialog.
    fn source_folders(&self) -> Vec<PathBuf> {
        if !self.extra_folders.is_empty() {
            self.extra_folders.clone()
        } else {
            self.settings.source.iter().cloned().collect()
        }
    }

    /// Source root for Copy mode (`ByOriginalFolders`).
    fn copy_source_root(&self) -> Option<PathBuf> {
        if self.extra_folders.is_empty() {
            self.settings.source.clone()
        } else {
            common_ancestor(&self.extra_folders).or_else(|| self.extra_folders.first().cloned())
        }
    }

    /// Paths of every currently checked row, for preserving selection across a
    /// rescan.
    fn checked_paths(&self) -> HashSet<PathBuf> {
        self.rows
            .iter()
            .filter(|r| r.checked)
            .map(|r| r.path.clone())
            .collect()
    }

    /// Whether any row was only listed via `read_dir` without reading its full
    /// `ImportSource` on disk.
    fn has_unscanned_rows(&self) -> bool {
        self.rows.iter().any(|r| r.source.is_none())
    }

    /// What is chosen now for Copy mode, when there is anything to plan: a scan
    /// read, a destination, a photo checked that can be imported, keywords that
    /// read.
    fn inputs(&self) -> Option<Inputs> {
        if self.settings.mode != ImportMode::Copy || !matches!(self.scan, Scan::Done) {
            return None;
        }
        let s = &self.settings;
        let checked: Vec<usize> = (self.rows.iter().enumerate())
            .filter(|(_, r)| r.checked && r.importable(ImportMode::Copy, s.skip_duplicates))
            .map(|(i, _)| i)
            .collect();
        if checked.is_empty() || checked.iter().any(|&i| self.rows[i].source.is_none()) {
            return None;
        }
        let keywords = crate::app::library::parse_keywords(&s.keywords).ok()?;
        Some(Inputs {
            scan: self.generation,
            source: self.copy_source_root()?,
            checked,
            destination: s.destination.clone()?,
            subfolder: match s.into_subfolder {
                true => s.subfolder.trim().to_string(),
                false => String::new(),
            },
            organize: s.organize.clone(),
            naming: s.rename.then(|| s.naming.name_template()),
            shoot_name: s.shoot_name.trim().to_string(),
            extensions: s.extensions,
            apply: ImportMetadata {
                creator: s.creator.trim().to_string(),
                copyright: s.copyright.trim().to_string(),
                keywords,
            },
            skip_duplicates: s.skip_duplicates,
            choices: self.choices.clone(),
        })
    }

    /// What is chosen now for Add mode, when there is anything to plan: a scan
    /// read, a photo checked that can be added, keywords that read.
    fn add_inputs(&self) -> Option<AddInputs> {
        if self.settings.mode != ImportMode::Add || !matches!(self.scan, Scan::Done) {
            return None;
        }
        let s = &self.settings;
        let checked: Vec<usize> = (self.rows.iter().enumerate())
            .filter(|(_, r)| r.checked && r.importable(ImportMode::Add, s.skip_duplicates))
            .map(|(i, _)| i)
            .collect();
        if checked.is_empty() {
            return None;
        }
        // Wait until any newly checked `Found::Listed` sibling finishes
        // reading its metadata on the worker so duplicate checks compare real
        // capture times instead of falling back to `(name, size)`.
        if checked.iter().any(|&i| self.rows[i].source.is_none()) {
            return None;
        }
        let keywords = crate::app::library::parse_keywords(&s.keywords).ok()?;
        let root_folder = if self.extra_folders.is_empty() {
            s.source.clone()
        } else {
            None
        };
        Some(AddInputs {
            scan: self.generation,
            root_folder,
            checked,
            apply: ImportMetadata {
                creator: s.creator.trim().to_string(),
                copyright: s.copyright.trim().to_string(),
                keywords,
            },
            skip_duplicates: s.skip_duplicates,
            choices: self.choices.clone(),
        })
    }

    /// The engine's Copy request for `inputs`: the photos checked.
    fn request(&self, inputs: &Inputs) -> ImportRequest {
        ImportRequest {
            sources: (inputs.checked.iter())
                .filter_map(|&i| self.rows[i].source.clone())
                .collect(),
            source: inputs.source.clone(),
            destination: inputs.destination.clone(),
            subfolder: inputs.subfolder.clone(),
            organize: inputs.organize.clone(),
            naming: inputs.naming.clone(),
            shoot_name: inputs.shoot_name.clone(),
            extensions: inputs.extensions,
            choices: inputs.choices.clone(),
            defaults: self.defaults.clone(),
            apply: inputs.apply.clone(),
            skip_duplicates: inputs.skip_duplicates,
        }
    }

    /// The catalog's Add request for `inputs`: the photos checked.
    fn add_request(&self, inputs: &AddInputs) -> AddImportRequest {
        AddImportRequest {
            files: (inputs.checked.iter())
                .map(|&i| {
                    let row = &self.rows[i];
                    let paired_sidecars: Vec<String> = row
                        .paired_sidecars
                        .iter()
                        .filter_map(|p| p.extension().and_then(|e| e.to_str()).map(str::to_string))
                        .collect();
                    AddImportFile {
                        path: row.path.clone(),
                        captured: row.source.as_ref().and_then(|s| s.captured.clone()),
                        size: row.source.as_ref().map(|s| s.file.identity.size),
                        identity: row.source.as_ref().map(|s| s.file.identity.clone()),
                        paired_sidecars,
                    }
                })
                .collect(),
            root_folder: inputs.root_folder.clone(),
            choices: inputs.choices.clone(),
            defaults: self.defaults.clone(),
            apply: inputs.apply.clone(),
            skip_duplicates: inputs.skip_duplicates,
        }
    }

    /// Marks the photos `plan` takes for suspected duplicates that the scan
    /// didn't (the catalog gained them since, by another import): greyed
    /// out as the scan's are while Don't Import Suspected Duplicates is on.
    fn mark_duplicates(&mut self, plan: &ImportPlan) {
        for photo in &plan.photos {
            if let Some(found) = photo.duplicate
                && let Some(row) = self
                    .rows
                    .iter_mut()
                    .find(|r| r.duplicate.is_none() && r.path == photo.source)
            {
                row.duplicate = Some(found);
            }
        }
    }

    /// Marks catalog-derived suspected duplicates and already-in-catalog
    /// photos found during Add planning. Selection-dependent
    /// `Duplicate::InImport` is derived live from [`Self::add_current`] so
    /// grid cells, preview, and footer always share one source of truth.
    fn mark_add_duplicates(&mut self, plan: &AddImportPlan) {
        for photo in &plan.photos {
            if let Some(row) = self.rows.iter_mut().find(|r| r.path == photo.source) {
                match photo.duplicate {
                    Some(Duplicate::InImport) | None => {}
                    Some(found)
                        if row.duplicate.is_none()
                            || row.duplicate == Some(Duplicate::InImport) =>
                    {
                        row.duplicate = Some(found);
                    }
                    Some(_) => {}
                }
                if photo.already_in_catalog && row.in_catalog.is_none() {
                    row.in_catalog = Some(PhotoId(0));
                    row.checked = false;
                }
            }
        }
    }

    /// The Copy plan of what is chosen now, once it is in.
    fn current(&self) -> Option<&Planned> {
        let inputs = self.inputs()?;
        self.planned.as_ref().filter(|p| p.inputs == inputs)
    }

    /// The Copy plan Import would run: in, for what is chosen, and runnable.
    fn runnable(&self) -> Option<&ImportPlan> {
        self.current()
            .and_then(|p| p.plan.as_ref().ok())
            .filter(|p| p.can_run())
    }

    /// The Add plan of what is chosen now, once it is in.
    fn add_current(&self) -> Option<&AddPlanned> {
        let inputs = self.add_inputs()?;
        self.add_planned.as_ref().filter(|p| p.inputs == inputs)
    }

    /// The Add plan Import would run: in, for what is chosen, and runnable.
    fn add_runnable(&self) -> Option<&AddImportPlan> {
        self.add_current()
            .and_then(|p| p.plan.as_ref().ok())
            .filter(|p| p.can_run())
    }

    /// Whether the Import button can run in the active mode.
    fn can_import(&self) -> bool {
        match self.settings.mode {
            ImportMode::Copy => self.runnable().is_some(),
            ImportMode::Add => self.add_runnable().is_some(),
        }
    }

    /// Scans `source_folders()` (cancelling a scan under way), forgetting
    /// what the last one found.
    fn rescan(
        &mut self,
        events: &std::sync::mpsc::Sender<crate::app::worker::Event>,
        wake: &crate::app::shell::host::Wake,
    ) {
        self.stop_reads();
        self.rows.clear();
        self.answered = 0;
        self.reads = Arc::default();
        self.unreadable.clear();
        self.textures.clear();
        self.planned = None;
        self.add_planned = None;
        self.add_planning = None;
        self.changed = false;
        self.choices.clear();
        self.generation = next_task();
        let folders = self.source_folders();
        if folders.is_empty() {
            self.scan = Scan::None;
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = scan::Progress::default();
        self.scan = Scan::Reading {
            cancel: cancel.clone(),
            progress: progress.clone(),
            pace: Pace::new(),
        };
        scan::start(
            scan::Source {
                generation: self.generation,
                folders,
                subfolders: self.settings.subfolders,
                treat_jpeg_separate: self.defaults.treat_jpeg_separate(),
                selected_only: self.selected_only.clone(),
                catalog: self.catalog.clone(),
                reader: stalls::timed(
                    self.reader.clone(),
                    self.lenses.clone(),
                    progress.listed.clone(),
                    self.stopped.clone(),
                    &self.reads,
                ),
                cancel,
                thumbnails: self.thumbnails.clone(),
                progress,
            },
            events.clone(),
            wake.clone(),
        );
    }

    /// Reads the thumbnails the rows lack.
    fn read_thumbnails(
        &mut self,
        events: &std::sync::mpsc::Sender<crate::app::worker::Event>,
        wake: &crate::app::shell::host::Wake,
    ) {
        self.stopped.stop(&mut self.thumbnails);
        let missing: Vec<PathBuf> = (self.rows.iter())
            .filter(|r| r.source.is_some() || r.checked)
            .map(|r| &r.path)
            .filter(|path| !self.textures.contains_key(*path))
            .cloned()
            .collect();
        if !missing.is_empty() {
            scan::thumbnails(
                self.generation,
                missing,
                self.thumbnails.clone(),
                events.clone(),
                wake.clone(),
            );
        }
    }

    /// Requests thumbnails for specific paths (for example, a sibling checked
    /// in Add mode).
    fn request_thumbnails(
        &self,
        paths: Vec<PathBuf>,
        events: &std::sync::mpsc::Sender<crate::app::worker::Event>,
        wake: &crate::app::shell::host::Wake,
    ) {
        let missing: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !self.textures.contains_key(p))
            .collect();
        if !missing.is_empty() {
            scan::thumbnails(
                self.generation,
                missing,
                self.thumbnails.clone(),
                events.clone(),
                wake.clone(),
            );
        }
    }

    /// Starts off-UI-thread metadata reads for any checked `Found::Listed`
    /// siblings that don't have full `ImportSource` yet.
    fn read_checked_listed(
        &mut self,
        events: &std::sync::mpsc::Sender<crate::app::worker::Event>,
        wake: &crate::app::shell::host::Wake,
    ) {
        if self.settings.mode != ImportMode::Add || !matches!(self.scan, Scan::Done) {
            return;
        }
        let skip = self.settings.skip_duplicates;
        let missing: Vec<(PathBuf, Vec<PathBuf>)> = (self.rows.iter())
            .filter(|r| {
                r.checked
                    && r.source.is_none()
                    && r.importable(ImportMode::Add, skip)
                    && !self.reading_listed.contains(&r.path)
            })
            .map(|r| (r.path.clone(), r.paired_sidecars.clone()))
            .collect();
        if missing.is_empty() {
            return;
        }
        for (p, _) in &missing {
            self.reading_listed.insert(p.clone());
        }
        scan::read_listed(
            self.generation,
            missing,
            self.reader.clone(),
            self.listed_reads.clone(),
            events.clone(),
            wake.clone(),
        );
    }

    /// Whether any checked importable row in Add mode is still waiting for its
    /// on-demand metadata read.
    fn has_checked_unscanned(&self) -> bool {
        if self.settings.mode != ImportMode::Add || !matches!(self.scan, Scan::Done) {
            return false;
        }
        let skip = self.settings.skip_duplicates;
        self.rows
            .iter()
            .any(|r| r.checked && r.source.is_none() && r.importable(ImportMode::Add, skip))
    }

    /// The photo files listed and not read yet.
    fn waiting(&self) -> &[PathBuf] {
        match &self.scan {
            Scan::Reading { progress, .. } => progress
                .listed
                .get()
                .and_then(|listed| listed.get(self.answered..))
                .unwrap_or_default(),
            _ => &[],
        }
    }

    /// How far the scan under way is, and whether its source stopped
    /// answering.
    fn reading(&mut self) -> Option<(String, bool)> {
        let source = (self.settings.source.as_deref()).map(|s| match drive_name(self, s) {
            Some(drive) => drive.to_string(),
            // Its name alone: the line is short, and From above has its path.
            None => s.file_name().map_or_else(
                || pretty_path(s),
                |name| name.to_string_lossy().into_owned(),
            ),
        });
        let Scan::Reading { progress, pace, .. } = &mut self.scan else {
            return None;
        };
        let read = progress.read.load(Ordering::Relaxed);
        // Once every photo is read, it is the catalog that is asked for
        // duplicates.
        let all_read = progress.listed.get().is_some_and(|l| read >= l.len());
        if let Some(waited) = pace.stalled(read).filter(|_| !all_read) {
            let source = source.unwrap_or_else(|| "The source".to_string());
            let waited = waited.as_secs();
            let at = match lock(&self.reads).stuck_on(Instant::now()) {
                Some((photo, _)) => format!(", at {photo}"),
                None => String::new(),
            };
            return Some((
                format!("{source} hasn't answered for {waited} s{at}…"),
                true,
            ));
        }
        let line = match progress.listed.get().map_or(0, Vec::len) {
            0 => "Looking for photos…".to_string(),
            found => format!("Reading {} of {found} photos…", (read + 1).min(found)),
        };
        Some((line, false))
    }

    /// Whether the source is a camera's card, or its photo folder or one in
    /// it. Another folder beside that one isn't: a drive can hold both.
    fn on_card(&self) -> bool {
        self.settings.source.as_deref().is_some_and(|source| {
            (self.drives.iter().flatten())
                .filter_map(|drive| Some((&drive.mount, drive.card.as_deref()?)))
                .any(|(mount, card)| source == mount || source.starts_with(card))
        })
    }

    /// That the card the photos are on may be faulty. Nothing of a source
    /// that isn't a card: a network share can be slow for many reasons.
    fn card_warning(&self) -> Option<String> {
        self.on_card()
            .then(|| lock(&self.reads).warning())
            .flatten()
    }

    /// Stops the scan and the thumbnails being read.
    fn stop_reads(&mut self) {
        if let Scan::Reading { cancel, .. } = &self.scan {
            cancel.store(true, Ordering::Relaxed);
        }
        self.stopped.stop(&mut self.thumbnails);
        self.stopped.stop(&mut self.listed_reads);
        self.reading_listed.clear();
    }

    /// The checked photos' count and total known bytes (companions included),
    /// plus whether every checked photo has a known size.
    fn checked(&self) -> (usize, u64, bool) {
        let mode = self.settings.mode;
        let skip = self.settings.skip_duplicates;
        let rows = (self.rows.iter()).filter(|r| r.checked && r.importable(mode, skip));
        rows.fold((0, 0, true), |(n, bytes, all_sized), r| {
            match r.size_bytes() {
                Some(size) => (n + 1, bytes + size, all_sized),
                None => (n + 1, bytes, false),
            }
        })
    }

    /// The first checked photo named by `template`, for the editor's
    /// Example, with Import # as the plan has it.
    fn example(&self, template: &NameTemplate) -> (String, Vec<String>) {
        let Some(row) = self
            .rows
            .iter()
            .find(|r| r.checked && r.source.is_some())
            .or_else(|| self.rows.iter().find(|r| r.source.is_some()))
        else {
            return Default::default();
        };
        let Some(source) = row.source.as_ref() else {
            return Default::default();
        };
        let path = &source.file.path;
        let number = self
            .planned
            .as_ref()
            .and_then(|p| p.plan.as_ref().ok())
            .map_or(1, |p| p.number);
        let fields = crate::export_settings::NameFields {
            captured: source.date().map(str::to_string),
            original_name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
            import_number: Some(number),
            shoot_name: Some(self.settings.shoot_name.trim().to_string()),
            ..source.fields.clone()
        };
        // As the plan counts them: the photos imported.
        let total = self.checked().0.max(1);
        let at = NameContext {
            index: 0,
            total,
            fields: &fields,
        };
        let (stem, notes) = template.stem(path, &at);
        let name = match path.extension() {
            Some(extension) => {
                let extension = extension.to_string_lossy();
                let extension = match self.settings.extensions {
                    ExtensionCase::LeaveAsIs => extension.into_owned(),
                    ExtensionCase::Lowercase => extension.to_lowercase(),
                    ExtensionCase::Uppercase => extension.to_uppercase(),
                };
                format!("{stem}.{extension}")
            }
            None => stem,
        };
        (name, notes)
    }

    /// File Renaming's Sample: the first photo checked (else the first)
    /// named as Import would name it; `None` without photos.
    fn rename_sample(&self) -> Option<(String, Vec<String>)> {
        (!self.rows.is_empty()).then(|| self.example(&self.settings.naming.name_template()))
    }
}

impl Drop for Importing {
    /// Reads nobody can take any more stop.
    fn drop(&mut self) {
        self.stop_reads();
    }
}

impl Editor {
    /// Library ▸ Import Photos… (⌘⇧I): opens the dialog for the catalog
    /// shown. Its drives are listed on a worker, and a camera's card among
    /// them, else the folder last imported from, is scanned.
    pub(in crate::app) fn request_import(&mut self) {
        if self.core.activity.is_busy() || !matches!(self.file_ops.state, State::Idle) {
            self.core.messages.warn("Finish what is running first");
            return;
        }
        let Some(catalog) = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            self.core
                .messages
                .warn("Open or create a catalog to import photos");
            return;
        };
        let settings = self.remembered_import();
        let mut dialog = Importing {
            id: next_task(),
            catalog,
            settings,
            defaults: self.import_defaults(),
            decimal: Decimal(crate::platform::locale::decimal_separator()),
            drives: None,
            generation: next_task(),
            scan: Scan::None,
            rows: Vec::new(),
            answered: 0,
            reads: Arc::default(),
            unreadable: Vec::new(),
            textures: HashMap::new(),
            thumbnails: Arc::default(),
            stopped: self.file_ops.stopped.clone(),
            reader: self.import_reader(),
            lenses: self.core.libraries.lenses.clone(),
            editor: None,
            saved: Library::load(),
            choices: Vec::new(),
            planned: None,
            planning: Vec::new(),
            catalog_reader: None,
            changed: false,
            picking: false,
            remembered_source: true,
            extra_folders: Vec::new(),
            selected_only: None,
            preserve_checked: None,
            opened_for_files: false,
            open_single_in_develop: None,
            add_planned: None,
            add_planning: None,
            listed_reads: Arc::default(),
            reading_listed: HashSet::new(),
        };
        // The folder last imported from is scanned at once: listing the
        // drives can wait on a stalled network mount.
        if dialog.settings.source.is_some() {
            dialog.rescan(&self.core.tx, &self.core.wake);
        }
        // Tests choose their sources: this computer's drives are no part of them.
        #[cfg(test)]
        let attached = Vec::new;
        #[cfg(not(test))]
        let attached = crate::platform::volume::attached;
        scan::list_volumes(
            dialog.id,
            attached,
            self.core.tx.clone(),
            self.core.wake.clone(),
        );
        self.file_ops.state = State::Importing(Box::new(dialog));
    }

    /// Opens Import Photos in in-place Add mode for explicit `files` opened
    /// from the file manager, CLI, or drag-and-drop: `Include Subfolders` is
    /// forced unchecked, subfolders are never scanned, and only `files` start
    /// checked (siblings in their parent folder(s) are shown dimmed and
    /// unchecked without reading their file bytes).
    pub(in crate::app) fn request_import_for_files(
        &mut self,
        files: Vec<PathBuf>,
        open_single_in_develop: Option<PathBuf>,
    ) {
        if files.is_empty() {
            return;
        }
        if self.core.activity.is_busy() || !matches!(self.file_ops.state, State::Idle) {
            self.core.messages.warn("Finish what is running first");
            return;
        }
        let Some(catalog) = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            self.core
                .messages
                .warn("Open or create a catalog to import photos");
            return;
        };
        let mut folders: Vec<PathBuf> = Vec::new();
        for file in &files {
            let parent = crate::storage::parent_dir(file).to_path_buf();
            if !folders.contains(&parent) {
                folders.push(parent);
            }
        }
        let mut settings = self.remembered_import();
        settings.mode = ImportMode::Add;
        settings.subfolders = false;
        settings.source = folders.first().cloned();
        let extra_folders = if folders.len() > 1 {
            folders
        } else {
            Vec::new()
        };
        let mut dialog = Importing {
            id: next_task(),
            catalog,
            settings,
            defaults: self.import_defaults(),
            decimal: Decimal(crate::platform::locale::decimal_separator()),
            drives: None,
            generation: next_task(),
            scan: Scan::None,
            rows: Vec::new(),
            answered: 0,
            reads: Arc::default(),
            unreadable: Vec::new(),
            textures: HashMap::new(),
            thumbnails: Arc::default(),
            stopped: self.file_ops.stopped.clone(),
            reader: self.import_reader(),
            lenses: self.core.libraries.lenses.clone(),
            editor: None,
            saved: Library::load(),
            choices: Vec::new(),
            planned: None,
            planning: Vec::new(),
            catalog_reader: None,
            changed: false,
            picking: false,
            remembered_source: false,
            extra_folders,
            selected_only: Some(files),
            preserve_checked: None,
            opened_for_files: true,
            open_single_in_develop,
            add_planned: None,
            add_planning: None,
            listed_reads: Arc::default(),
            reading_listed: HashSet::new(),
        };
        dialog.rescan(&self.core.tx, &self.core.wake);
        #[cfg(test)]
        let attached = Vec::new;
        #[cfg(not(test))]
        let attached = crate::platform::volume::attached;
        scan::list_volumes(
            dialog.id,
            attached,
            self.core.tx.clone(),
            self.core.wake.clone(),
        );
        self.file_ops.state = State::Importing(Box::new(dialog));
    }

    /// The attached drives were listed: a camera's card among them is the
    /// source, unless one was chosen meanwhile, in place of the folder last
    /// imported from.
    pub(in crate::app) fn import_drives(&mut self, dialog: u64, drives: Vec<Drive>) {
        let (events, wake) = (self.core.tx.clone(), self.core.wake.clone());
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        if d.id != dialog || d.drives.is_some() {
            return;
        }
        let card = drives.iter().find_map(|d| d.card.clone());
        d.drives = Some(drives);
        if let Some(card) = card
            && d.remembered_source
            && d.settings.source.as_ref() != Some(&card)
        {
            d.settings.source = Some(card);
            d.rescan(&events, &wake);
        }
    }

    /// The scan of the source shown found more: its photos are listed as it
    /// reads them. What an earlier scan found is dropped.
    pub(in crate::app) fn import_found(&mut self, found: FoundSome) {
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        if found.generation != d.generation {
            return;
        }
        // On-demand metadata read for a newly checked `Found::Listed` sibling
        // after the initial scan finished.
        if matches!(d.scan, Scan::Done) {
            let mut updated = false;
            for f in found.found {
                match f {
                    Found::Photo(mut source) => {
                        source.fields.decimal = d.decimal;
                        let path = source.file.path.clone();
                        d.reading_listed.remove(&path);
                        d.unreadable.retain(|(p, _)| p != &path);
                        if let Some(row) = d.rows.iter_mut().find(|r| r.path == path) {
                            row.paired_sidecars =
                                source.sidecars.iter().map(|s| s.path.clone()).collect();
                            row.source = Some(*source);
                            updated = true;
                        }
                    }
                    Found::Unreadable { path, why } => {
                        d.reading_listed.remove(&path);
                        if let Some(row) = d.rows.iter_mut().find(|r| r.path == path)
                            && row.source.is_none()
                        {
                            row.checked = false;
                            updated = true;
                        }
                        if let Some((_, prev)) = d.unreadable.iter_mut().find(|(p, _)| p == &path) {
                            *prev = why;
                        } else {
                            d.unreadable.push((path, why));
                        }
                    }
                    Found::Listed(..) => {}
                }
            }
            if updated {
                self.plan_import();
            }
            return;
        }
        if !matches!(d.scan, Scan::Reading { .. }) {
            return;
        }
        for f in found.found {
            if let Scan::Reading { progress, .. } = &d.scan
                && let Some(listed) = progress.listed.get()
                && let Ok(at) = listed.binary_search_by(|p| p.as_path().cmp(scan::path_of(&f)))
            {
                d.answered = at + 1;
            }
            match f {
                Found::Photo(mut source) => {
                    // The region's number format, as Rename Photos names
                    // with it.
                    source.fields.decimal = d.decimal;
                    let path = source.file.path.clone();
                    let paired_sidecars: Vec<PathBuf> =
                        source.sidecars.iter().map(|s| s.path.clone()).collect();
                    let checked = match (&d.selected_only, &d.preserve_checked) {
                        (Some(_), _) => true,
                        (None, Some(set)) => {
                            set.contains(&path) || paired_sidecars.iter().any(|s| set.contains(s))
                        }
                        (None, None) => true,
                    };
                    d.rows.push(Row {
                        path,
                        source: Some(*source),
                        paired_sidecars,
                        in_catalog: None,
                        duplicate: None,
                        checked,
                    });
                }
                Found::Listed(path, paired_sidecars) => {
                    d.rows.push(Row {
                        path,
                        source: None,
                        paired_sidecars,
                        in_catalog: None,
                        duplicate: None,
                        checked: false,
                    });
                }
                Found::Unreadable { path, why } => d.unreadable.push((path, why)),
            }
        }
    }

    /// The source was scanned: its photos' suspected duplicates and exact-path
    /// catalog membership are marked, and the choices planned. A scan of an
    /// earlier source is dropped; one that failed lists nothing.
    pub(in crate::app) fn import_scanned(&mut self, scanned: Scanned) {
        let catalog = match &self.file_ops.state {
            State::Importing(d) => d.catalog.clone(),
            _ => return,
        };
        if !self.showing_catalog(&catalog) {
            self.file_ops.state = State::Idle;
            return;
        }
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        if scanned.generation != d.generation || !matches!(d.scan, Scan::Reading { .. }) {
            return;
        }
        match scanned.result {
            Ok(ScanSummary {
                duplicates,
                in_catalog,
                all_directories,
            }) => {
                // Pure folder drops whose directory names happen to carry a
                // photo extension (for example `trip.dng`) are detected off
                // the UI thread by the scan worker and handed off to Add Photo
                // Folder so they behave identically to every other folder drop.
                if all_directories
                    && let Some(dirs) = d.selected_only.take()
                    && !dirs.is_empty()
                {
                    self.file_ops.state = State::Idle;
                    if dirs.len() == 1 {
                        self.add_folder_to_library(dirs.into_iter().next().unwrap());
                    } else {
                        self.add_folders_to_library(dirs);
                    }
                    return;
                }
                // If a single file was opened from outside the Library and
                // turns out (e.g. through a symlink) to already be in the
                // catalog, preserve RAWmakase's direct-to-Develop behavior.
                // Only run on the initial `selected_only` Add scan and look up
                // the opened path directly (populated by `summarize_catalog`
                // for both exact paths and symlink targets) so later rescans
                // can never jump to an unrelated cataloged sibling.
                if d.selected_only.is_some()
                    && d.settings.mode == ImportMode::Add
                    && let Some(opened) = &d.open_single_in_develop
                    && let Some(&photo_id) = in_catalog.get(opened)
                {
                    self.file_ops.state = State::Idle;
                    self.develop_catalog_photo(photo_id);
                    return;
                }
                // If a direct file symlink resolved to a target outside the
                // initially guessed source folder, record its real folder so a
                // later rescan (e.g. toggling Include Subfolders) doesn't lose
                // the resolved target photo.
                if d.selected_only.is_some() {
                    let known_folders = d.source_folders();
                    let mut extra: Vec<PathBuf> = Vec::new();
                    for row in &d.rows {
                        if row.checked {
                            let parent = crate::storage::parent_dir(&row.path).to_path_buf();
                            if !known_folders.contains(&parent) && !extra.contains(&parent) {
                                extra.push(parent);
                            }
                        }
                    }
                    if !extra.is_empty() {
                        if d.rows.iter().all(|r| r.checked)
                            && d.extra_folders.is_empty()
                            && extra.len() == 1
                        {
                            d.settings.source = Some(extra.remove(0));
                        } else {
                            if d.extra_folders.is_empty()
                                && let Some(src) = d.settings.source.clone()
                            {
                                d.extra_folders.push(src);
                            }
                            for dir in extra {
                                if !d.extra_folders.contains(&dir) {
                                    d.extra_folders.push(dir);
                                }
                            }
                        }
                    }
                }
                let mut dup_iter = duplicates.into_iter();
                let is_add = d.settings.mode == ImportMode::Add;
                for row in &mut d.rows {
                    if row.source.is_some() {
                        match dup_iter.next().flatten() {
                            Some(Duplicate::InImport) if is_add => {}
                            other => row.duplicate = other,
                        }
                    }
                    if let Some(&id) = in_catalog.get(&row.path) {
                        row.in_catalog = Some(id);
                        if is_add {
                            row.checked = false;
                        }
                    }
                }
                if d.selected_only.is_some() && d.open_single_in_develop.is_some() {
                    d.open_single_in_develop = d
                        .rows
                        .iter()
                        .find(|r| r.source.is_some() && r.in_catalog.is_none())
                        .map(|r| r.path.clone());
                }
                d.preserve_checked = None;
                d.unreadable.sort_by(|a, b| a.0.cmp(&b.0));
                d.scan = Scan::Done;
            }
            Err(why) => {
                d.stopped.stop(&mut d.thumbnails);
                d.textures.clear();
                d.rows.clear();
                d.unreadable.clear();
                d.preserve_checked = None;
                d.scan = Scan::Failed(why);
            }
        }
        self.plan_import();
    }

    /// A thumbnail came in for the scan shown.
    pub(in crate::app) fn import_thumbnail(&mut self, thumbnail: Thumbnail) {
        let ctx = self.context.clone();
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        // One read before a failed scan stopped them has nothing to show.
        if thumbnail.generation != d.generation || matches!(d.scan, Scan::Failed(_)) {
            return;
        }
        if let Some(mut image) = thumbnail.image
            && let Some(pixels) = image.take_pixels()
        {
            let name = format!(
                "import-thumbnail-{}-{}",
                d.generation,
                thumbnail.path.display()
            );
            let color_image = egui::ColorImage::from_rgb(image.usize_size(), &pixels);
            let texture = ctx.load_texture(name, color_image, egui::TextureOptions::LINEAR);
            d.textures.insert(thumbnail.path, texture);
        }
    }

    /// Plans what the dialog's choices are now on a worker, dispatching by
    /// Copy vs Add mode.
    fn plan_import(&mut self) {
        let mode = match &self.file_ops.state {
            State::Importing(d) => d.settings.mode,
            _ => return,
        };
        match mode {
            ImportMode::Copy => self.plan_copy_import(),
            ImportMode::Add => self.plan_add_import(),
        }
    }

    fn plan_copy_import(&mut self) {
        let now = self.now();
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        let Some(inputs) = d.inputs() else {
            return;
        };
        // A destination is looked at once at a time, also when another was
        // chosen in between. Another doesn't wait for it: a share that hangs
        // can take minutes to answer.
        let mut under_way = d.planning.iter();
        if under_way.any(|(_, i, _)| i.destination == inputs.destination) {
            return;
        }
        let elsewhere = d.picking || d.editor.is_some();
        if let Some(planned) = d.current() {
            match planned.again {
                // Looked at again once the window over the dialog is closed.
                Some(_) if elsewhere => return,
                Some(at) if at <= now => {}
                Some(at) => {
                    self.schedule_at(at);
                    return;
                }
                None => return,
            }
        }
        let request = next_task();
        d.planning.push((request, inputs.clone(), now));
        #[cfg(test)]
        if self.file_ops.hold_plans {
            return;
        }
        let (dialog, location) = (d.id, d.catalog.clone());
        let import = d.request(&inputs);
        let reader = d.catalog_reader.take();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let catalog = match reader {
                    Some(catalog) => Ok(catalog),
                    None => crate::catalog_environment::catalogs()
                        .open(&location)
                        .map_err(|e| format!("{e:#}")),
                };
                let done = match catalog {
                    Ok(catalog) => ImportPlanned {
                        dialog,
                        request,
                        plan: file_ops::plan_import(&catalog, &import).map_err(|e| e.to_string()),
                        reader: Some(catalog),
                    },
                    Err(e) => ImportPlanned {
                        dialog,
                        request,
                        plan: Err(e),
                        reader: None,
                    },
                };
                let _ = tx.send(crate::app::worker::Event::ImportPlanned(Box::new(done)));
            },
            move |tx, message| {
                let failed = ImportPlanned {
                    dialog,
                    request,
                    plan: Err(message),
                    reader: None,
                };
                let _ = tx.send(crate::app::worker::Event::ImportPlanned(Box::new(failed)));
            },
        );
    }

    fn plan_add_import(&mut self) {
        let now = self.now();
        let (events, wake) = (self.core.tx.clone(), self.core.wake.clone());
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        if d.has_checked_unscanned() {
            d.read_checked_listed(&events, &wake);
            return;
        }
        let Some(inputs) = d.add_inputs() else {
            return;
        };
        if d.add_planning.is_some() {
            return;
        }
        let elsewhere = d.picking || d.editor.is_some();
        if let Some(planned) = d.add_current() {
            match planned.again {
                Some(_) if elsewhere => return,
                Some(at) if at <= now => {}
                Some(at) => {
                    self.schedule_at(at);
                    return;
                }
                None => return,
            }
        }
        let request = next_task();
        d.add_planning = Some((request, inputs.clone(), now));
        #[cfg(test)]
        if self.file_ops.hold_plans {
            return;
        }
        let (dialog, location) = (d.id, d.catalog.clone());
        let add_request = d.add_request(&inputs);
        let reader = d.catalog_reader.take();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let catalog = match reader {
                    Some(catalog) => Ok(catalog),
                    None => crate::catalog_environment::catalogs()
                        .open(&location)
                        .map_err(|e| format!("{e:#}")),
                };
                let done = match catalog {
                    Ok(catalog) => AddImportPlanned {
                        dialog,
                        request,
                        plan: catalog
                            .plan_add_import(&add_request)
                            .map_err(|e| format!("{e:#}")),
                        reader: Some(catalog),
                    },
                    Err(e) => AddImportPlanned {
                        dialog,
                        request,
                        plan: Err(e),
                        reader: None,
                    },
                };
                let _ = tx.send(crate::app::worker::Event::AddImportPlanned(Box::new(done)));
            },
            move |tx, message| {
                let failed = AddImportPlanned {
                    dialog,
                    request,
                    plan: Err(message),
                    reader: None,
                };
                let _ = tx.send(crate::app::worker::Event::AddImportPlanned(Box::new(
                    failed,
                )));
            },
        );
    }

    /// An in-place Add plan came back from its worker.
    pub(in crate::app) fn add_import_planned(&mut self, done: AddImportPlanned) {
        let now = self.now();
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        if d.id != done.dialog {
            return;
        }
        let Some((req_id, inputs, asked)) = d.add_planning.take() else {
            return;
        };
        if req_id != done.request {
            d.add_planning = Some((req_id, inputs, asked));
            return;
        }
        d.catalog_reader = done.reader;
        if let Ok(plan) = &done.plan
            && inputs.scan == d.generation
        {
            d.mark_add_duplicates(plan);
        }
        let took = now.saturating_duration_since(asked);
        let again = done.plan.as_ref().ok().and_then(|plan| {
            let left_out = |p: &crate::catalog::PlannedAddPhoto| {
                !p.will_add && !p.already_in_catalog && p.duplicate.is_none()
            };
            let stopped = !plan.can_run() || plan.photos.iter().any(left_out);
            (stopped && plan.ambiguous.is_none() && plan.photos.iter().any(left_out))
                .then(|| now + PLAN_AGAIN.max(took * SHOW_SHARE))
        });
        d.add_planned = Some(AddPlanned {
            inputs,
            again,
            plan: done.plan,
        });
        self.plan_import();
    }

    /// A plan of the dialog's choices came back: it is shown, unless the
    /// dialog it was for is gone; what was chosen meanwhile is planned next.
    pub(in crate::app) fn import_planned(&mut self, done: ImportPlanned) {
        let now = self.now();
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        if d.id != done.dialog {
            return;
        }
        let Some(at) = (d.planning.iter()).position(|(request, ..)| *request == done.request)
        else {
            return;
        };
        let (_, inputs, asked) = d.planning.swap_remove(at);
        d.catalog_reader = done.reader;
        // A plan of an earlier scan says nothing of this one's photos.
        if let Ok(plan) = &done.plan
            && inputs.scan == d.generation
        {
            d.mark_duplicates(plan);
        }
        // One of a destination no longer chosen doesn't take the place of the
        // plan shown.
        if d.settings.destination.as_ref() == Some(&inputs.destination) {
            let took = now.saturating_duration_since(asked);
            d.planned = Some(Planned {
                inputs,
                // Not after an error: the catalog can't be read, or planning
                // panicked, which the crash log has each time.
                again: (done.plan.as_ref().ok()).and_then(|plan| plan_again(plan, now, took)),
                plan: done.plan,
            });
        }
        self.plan_import();
    }

    /// Import: runs the plan shown for what is chosen, once the open edit is
    /// saved, holding the catalog until the run is over.
    fn run_import(&mut self) {
        let mode = match &self.file_ops.state {
            State::Importing(d) => d.settings.mode,
            _ => return,
        };
        match mode {
            ImportMode::Copy => self.run_copy_import(),
            ImportMode::Add => self.run_add_import(),
        }
    }

    fn run_copy_import(&mut self) {
        let State::Importing(mut d) = std::mem::take(&mut self.file_ops.state) else {
            return;
        };
        let (Some(inputs), Some(plan)) = (d.inputs(), d.runnable().cloned()) else {
            self.file_ops.state = State::Importing(d);
            return;
        };
        if !self.showing_catalog(&d.catalog) {
            return;
        }
        if self.core.activity.is_busy() {
            self.core.messages.warn("Finish what is running first");
            self.file_ops.state = State::Importing(d);
            return;
        }
        // Saved first, with nothing processed in between: a failed save
        // stops here, and the dialog stays.
        if !self.flush() {
            self.core
                .messages
                .fail("The open photo's edit could not be saved; nothing was imported");
            self.file_ops.state = State::Importing(d);
            return;
        }
        if !self.core.activity.begin_file_change() {
            self.file_ops.state = State::Importing(d);
            return;
        }
        // Plans in flight come back while the run holds the dialog and are
        // dropped: forgotten now, or a dialog shown again would wait on them.
        d.planning.clear();
        d.add_planning = None;
        let pause_gate = self.core.library.as_ref().map(|l| l.sidecar_pause_gate());
        if let Some(library) = &mut self.core.library {
            library.suspend_background_reads();
        }
        if let Err(e) = self.remember_import(&d.settings, d.opened_for_files) {
            self.core.messages.warn(format!(
                "Import Photos' choices not kept for next time: {e}"
            ));
        }
        // The card is read for the copies alone now.
        d.stopped.stop(&mut d.thumbnails);
        let stopped = d.stopped.clone();
        let request = d.request(&inputs);
        let run = next_task();
        #[cfg(test)]
        let cancel = Arc::new(AtomicBool::new(self.file_ops.stop_first));
        #[cfg(not(test))]
        let cancel: Arc<AtomicBool> = Default::default();
        let photos = plan
            .photos
            .iter()
            .filter(|p| p.destination.is_some())
            .count();
        let location = d.catalog.clone();
        let told = Arc::new(Mutex::new(Told::default()));
        let copies = Arc::new(Mutex::new(lock(&d.reads).of_run(Instant::now())));
        self.file_ops.state = State::ImportRunning(Box::new(RunningImport {
            dialog: d,
            inputs,
            run,
            cancel: cancel.clone(),
            photos,
            told: told.clone(),
            decided: 0,
            shown: false,
            next: self.now(),
            copies: copies.clone(),
        }));
        let trash = self.file_ops.trash.clone();
        #[cfg(test)]
        let panics = self.file_ops.import_panics;
        #[cfg(test)]
        let (hold, mut held) = (self.file_ops.import_hold.clone(), 0);
        #[cfg(test)]
        let reading = self.file_ops.import_reading.clone();
        let wake = self.core.wake.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                #[cfg(test)]
                assert!(!panics, "the import's worker panicked");
                let mut copying = Copying::new(copies, stopped);
                let done = super::wait_for_sidecar_idle(pause_gate.as_deref())
                    .and_then(|()| {
                        crate::catalog_environment::catalogs()
                            .open(&location)
                            .map_err(|e| format!("{e:#}"))
                    })
                    .and_then(|mut catalog| {
                        file_ops::execute_import(
                            &mut catalog,
                            &request,
                            &plan,
                            &*trash,
                            Cancel::new(&cancel),
                            &mut |step| {
                                #[cfg(test)]
                                if let ImportStep::Decided { photos, .. } = &step {
                                    held += photos;
                                }
                                let step = match step {
                                    ImportStep::Reading(file) => {
                                        #[cfg(test)]
                                        let read = file.clone();
                                        copying.reading(file);
                                        #[cfg(test)]
                                        if let (Some(reading), Some(file)) = (&reading, &read) {
                                            reading(file);
                                        }
                                        return;
                                    }
                                    step => step,
                                };
                                lock(&told).add(step);
                                wake();
                                #[cfg(test)]
                                if let Some(hold) = &hold {
                                    hold(held);
                                }
                            },
                        )
                        .map_err(|e| e.to_string())
                    });
                let _ = tx.send(crate::app::worker::Event::ImportDone(run, Box::new(done)));
            },
            move |tx, message| {
                let _ = tx.send(crate::app::worker::Event::ImportDone(
                    run,
                    Box::new(Err(message)),
                ));
            },
        );
    }

    /// Takes what a running import told of since the last time: lets go of the
    /// foreground once it copies, and shows the photos it added.
    pub(in crate::app) fn poll_import(&mut self) {
        let State::ImportRunning(running) = &mut self.file_ops.state else {
            return;
        };
        let told = running.told.clone();
        let (recovered, began) = {
            let mut told = lock(&told);
            (
                std::mem::take(&mut told.recovered),
                std::mem::take(&mut told.began),
            )
        };
        if let Some(recovery) = recovered {
            self.apply_recovery(recovery);
        }
        if began {
            self.core.activity.finish_file_change();
            self.core.activity.set_importing(true);
            if let Some(library) = &mut self.core.library {
                library.resume_preview_reads();
            }
            self.reopen_after_files();
            self.core.schedule_frame();
        }
        let now = self.now();
        let State::ImportRunning(running) = &mut self.file_ops.state else {
            return;
        };
        if now < running.next {
            let next = running.next;
            self.schedule_at(next);
            return;
        }
        let (added, decided) = {
            let mut told = lock(&told);
            (
                std::mem::take(&mut told.added),
                std::mem::take(&mut told.decided),
            )
        };
        running.decided += decided;
        if added.is_empty() {
            return;
        }
        let first = !std::mem::replace(&mut running.shown, true);
        let started = Instant::now();
        self.show_imported(&added, first);
        let pause = SHOW_EVERY.max(started.elapsed() * SHOW_SHARE);
        if let State::ImportRunning(running) = &mut self.file_ops.state {
            running.next = now + pause;
        }
    }

    /// Shows `added` in the Library, and Previous Import when they are the
    /// `first`. A catalog that can't be read for them is read again whole.
    fn show_imported(&mut self, added: &[PhotoId], first: bool) {
        let Some(library) = &mut self.core.library else {
            return;
        };
        if library.photos_added(added).is_err() {
            self.reread_all();
        }
        if first && let Some(library) = &mut self.core.library {
            library.show_previous_import();
        }
    }

    /// Brings the app in step with what was decided before an import began.
    fn apply_recovery(&mut self, recovery: Recovery) {
        self.apply_file_outcome(&Outcome {
            items: recovery.finished,
            stopped: None,
        });
    }

    /// Reads the catalog again whole, with what is being typed in the Library
    /// saved first, and kept when it can't be.
    fn reread_all(&mut self) {
        self.commit_library_drafts();
        // Recovery comes first, and failing partway it may have moved or removed
        // photos.
        if !self.core.activity.is_importing() {
            self.reread_after_files(&[], &[]);
            return;
        }
        let reread = self.library_host().map(|mut l| l.reread_after_added());
        if let Some(Err(e)) = reread {
            self.core.messages.fail(format!(
                "Done, but the catalog could not be read again: {e:#}"
            ));
        }
    }

    /// The run ended, failed or its thread stopped: the catalog is let go,
    /// what it added is shown, with what was left and why; or the plan made
    /// under the lock differed, and the dialog shows it.
    pub(in crate::app) fn import_done(&mut self, run: u64, done: Result<ImportOutcome, String>) {
        let State::ImportRunning(running) = std::mem::take(&mut self.file_ops.state) else {
            return;
        };
        if running.run != run {
            self.file_ops.state = State::ImportRunning(running);
            return;
        }
        let RunningImport {
            mut dialog,
            inputs,
            shown,
            told,
            cancel,
            copies,
            ..
        } = *running;
        if !self.showing_catalog(&dialog.catalog) {
            self.release_files();
            return;
        }
        let recovered = lock(&told).recovered.take();
        if let Some(recovery) = recovered {
            self.apply_recovery(recovery);
        }
        let mut added = None;
        let (imported, skipped, stopped) = match done {
            Ok(ImportOutcome::Changed(plan)) => {
                self.release_files();
                // Not over a window opened meanwhile, nor after Stop.
                if cancel.load(Ordering::Relaxed) {
                    self.core
                        .messages
                        .warn("Import stopped; nothing was imported");
                    return;
                }
                if self.workspace_modal() || self.core.activity.is_busy() {
                    self.core.messages.warn(
                        "Nothing was imported: the names changed since they were shown. Open \
                         Import Photos again to check them",
                    );
                    return;
                }
                self.core.messages.warn(
                    "The names changed since they were shown (another import, or a file \
                     added there); check them and Import again",
                );
                dialog.mark_duplicates(&plan);
                dialog.planned = Some(Planned {
                    inputs,
                    again: plan_again(&plan, self.now(), Duration::ZERO),
                    plan: Ok(*plan),
                });
                dialog.changed = true;
                dialog.read_thumbnails(&self.core.tx, &self.core.wake);
                self.file_ops.state = State::Importing(dialog);
                return;
            }
            Ok(ImportOutcome::Ran {
                imported,
                skipped,
                outcome,
                ..
            }) => {
                let count = imported.len();
                added = Some(imported);
                (count, skipped, outcome.stopped)
            }
            // Begun, its result unknown: the catalog read again says what
            // it added.
            Ok(ImportOutcome::Unread { error, .. }) => {
                drop(dialog);
                // First, so that the message left says why it stopped.
                self.reread_all();
                self.core.messages.fail(format!(
                    "The import stopped, and what it added couldn't be read: {error}. \
                     Check Previous Import; the catalog finishes the rest when it next \
                     changes files."
                ));
                // Once only, as the first photo shown does.
                if !shown && let Some(library) = &mut self.core.library {
                    library.show_previous_import();
                }
                self.release_files();
                return;
            }
            Err(e) => (0, Vec::new(), Some(e)),
        };
        let on_card = dialog.on_card();
        let stalled = on_card.then(|| {
            let reads = lock(&copies);
            reads.summary().zip(reads.warning())
        });
        let stalled = stalled.flatten();
        drop(dialog);
        // Before the message, which a catalog that can't be read would replace.
        match added {
            Some(added) => {
                self.show_imported(&added, !shown && imported > 0);
                // Their faces are offered for naming once found, when that is on.
                if let Some(library) = &mut self.core.library {
                    library.people_imported(&added);
                }
            }
            // Whatever the run said, the catalog says what it added.
            None => self.reread_all(),
        }
        let destination = inputs.destination.file_name().map_or_else(
            || pretty_path(&inputs.destination),
            |n| n.to_string_lossy().into_owned(),
        );
        let mut text = format!(
            "Imported {} into {destination}",
            plural(imported, "photo", "photos")
        );
        if let Some((first, why)) = skipped.first() {
            let name = first.file_name().unwrap_or_default().to_string_lossy();
            text.push_str(&format!(
                " · {} not imported: {name}, {why}",
                plural(skipped.len(), "photo", "photos")
            ));
        }
        if let Some(stopped) = &stopped {
            text.push_str(&format!(" · stopped: {stopped}"));
        }
        let mut detail: Vec<String> = (skipped.iter())
            .map(|(path, why)| format!("Not imported {}: {why}", path.display()))
            .collect();
        if let Some((short, long)) = &stalled {
            text.push_str(&format!(" · {short}"));
            detail.push(long.clone());
        }
        let detail = detail.join("\n");
        if stopped.is_some() || (imported == 0 && !skipped.is_empty()) {
            self.core.messages.fail_with_detail(text, detail);
        } else if stalled.is_some() || !skipped.is_empty() {
            self.core.messages.warn_with_detail(text, detail);
        } else {
            self.core.messages.done(text);
        }
        self.release_files();
    }

    /// Runs an in-place Add import on a worker, saving the open edit first and
    /// holding the catalog until the add transaction completes.
    fn run_add_import(&mut self) {
        let State::Importing(mut d) = std::mem::take(&mut self.file_ops.state) else {
            return;
        };
        let (Some(inputs), Some(plan)) = (d.add_inputs(), d.add_runnable().cloned()) else {
            self.file_ops.state = State::Importing(d);
            return;
        };
        if !self.showing_catalog(&d.catalog) {
            return;
        }
        if self.core.activity.is_busy() {
            self.core.messages.warn("Finish what is running first");
            self.file_ops.state = State::Importing(d);
            return;
        }
        if !self.flush() {
            self.core
                .messages
                .fail("The open photo's edit could not be saved; nothing was imported");
            self.file_ops.state = State::Importing(d);
            return;
        }
        if !self.core.activity.begin_file_change() {
            self.file_ops.state = State::Importing(d);
            return;
        }
        d.planning.clear();
        d.add_planning = None;
        let pause_gate = self.core.library.as_ref().map(|l| l.sidecar_pause_gate());
        if let Some(library) = &mut self.core.library {
            library.suspend_background_reads();
        }
        if let Err(e) = self.remember_import(&d.settings, d.opened_for_files) {
            self.core.messages.warn(format!(
                "Import Photos' choices not kept for next time: {e}"
            ));
        }
        d.stopped.stop(&mut d.thumbnails);
        let request = d.add_request(&inputs);
        let run = next_task();
        #[cfg(test)]
        let cancel = Arc::new(AtomicBool::new(self.file_ops.stop_first));
        #[cfg(not(test))]
        let cancel: Arc<AtomicBool> = Default::default();
        let photos = plan.add_count();
        let location = d.catalog.clone();
        let open_single_in_develop = d
            .open_single_in_develop
            .as_ref()
            .filter(|target| {
                request.files.len() == 1
                    && plan.photos.len() == 1
                    && plan.photos[0].will_add
                    && plan.photos[0].source == **target
            })
            .cloned();
        drop(d);
        self.file_ops.state = State::AddImportRunning(Box::new(RunningAddImport {
            run,
            catalog: location.clone(),
            cancel: cancel.clone(),
            photos,
            open_single_in_develop,
        }));
        #[cfg(test)]
        let panics = self.file_ops.import_panics;
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                #[cfg(test)]
                assert!(!panics, "the import's worker panicked");
                let done = super::wait_for_sidecar_idle(pause_gate.as_deref())
                    .and_then(|()| {
                        crate::catalog_environment::catalogs()
                            .open(&location)
                            .map_err(|e| format!("{e:#}"))
                    })
                    .and_then(|mut catalog| {
                        catalog
                            .execute_add_import(&request, Cancel::new(&cancel))
                            .map_err(|e| format!("{e:#}"))
                    });
                let _ = tx.send(crate::app::worker::Event::AddImportDone(
                    run,
                    Box::new(done),
                ));
            },
            move |tx, message| {
                let _ = tx.send(crate::app::worker::Event::AddImportDone(
                    run,
                    Box::new(Err(message)),
                ));
            },
        );
    }

    /// The in-place Add import ended, failed, or its worker panicked.
    pub(in crate::app) fn add_import_done(
        &mut self,
        run: u64,
        done: Result<AddImportOutcome, String>,
    ) {
        let State::AddImportRunning(running) = std::mem::take(&mut self.file_ops.state) else {
            return;
        };
        if running.run != run {
            self.file_ops.state = State::AddImportRunning(running);
            return;
        }
        let RunningAddImport {
            catalog,
            photos: requested,
            open_single_in_develop,
            ..
        } = *running;
        if !self.showing_catalog(&catalog) {
            self.release_files();
            return;
        }
        match done {
            Ok(outcome) => {
                let count = outcome.added.len();
                let attached = outcome.sidecars_attached.len();
                let open_id = (open_single_in_develop.is_some()
                    && requested == 1
                    && count == 1
                    && outcome.skipped.is_empty())
                .then(|| outcome.added[0]);
                if count > 0 {
                    if open_id.is_none() {
                        self.core.module = crate::app::Module::Library;
                        if let Some(mut library) = self.library_host() {
                            library.show_grid();
                        }
                    }
                    if attached > 0 {
                        // Refresh the whole session so pre-existing masters
                        // whose sidecars were attached also update immediately.
                        self.reread_all();
                        if open_id.is_none()
                            && let Some(library) = &mut self.core.library
                        {
                            library.show_previous_import();
                        }
                    } else {
                        self.show_imported(&outcome.added, open_id.is_none());
                    }
                    // Their faces are offered for naming once found, when that is on.
                    if let Some(library) = &mut self.core.library {
                        library.people_imported(&outcome.added);
                    }
                } else if attached > 0 {
                    self.reread_all();
                }
                let mut text = if outcome.stopped {
                    "Import stopped; nothing was added".to_string()
                } else if count == 0 && attached > 0 {
                    format!(
                        "Paired {} with existing raw {}",
                        plural(attached, "JPEG", "JPEGs"),
                        if attached == 1 { "photo" } else { "photos" }
                    )
                } else {
                    let mut base =
                        format!("Added {} to the catalog", plural(count, "photo", "photos"));
                    if attached > 0 {
                        base.push_str(&format!(" · paired {}", plural(attached, "JPEG", "JPEGs")));
                    }
                    base
                };
                if let Some((first, why)) = outcome.skipped.first() {
                    let name = first.file_name().unwrap_or_default().to_string_lossy();
                    text.push_str(&format!(
                        " · {} not added: {name}, {why}",
                        plural(outcome.skipped.len(), "photo", "photos")
                    ));
                }
                let mut detail: Vec<String> = outcome
                    .skipped
                    .iter()
                    .map(|(path, why)| format!("Not added {}: {why}", path.display()))
                    .collect();
                for (path, why) in &outcome.report.unreadable {
                    detail.push(format!("Sidecar not read {}: {why}", path.display()));
                }
                let detail = detail.join("\n");
                if outcome.stopped {
                    self.core.messages.warn(text);
                } else if count == 0 && attached == 0 && !outcome.skipped.is_empty() {
                    self.core.messages.fail_with_detail(text, detail);
                } else if !outcome.skipped.is_empty() || !outcome.report.unreadable.is_empty() {
                    self.core.messages.warn_with_detail(text, detail);
                } else {
                    self.core.messages.done(text);
                }
                self.release_files();
                if let Some(id) = open_id {
                    self.develop_catalog_photo(id);
                }
            }
            Err(e) => {
                self.reread_all();
                self.core.messages.fail(format!("Import failed: {e}"));
                self.release_files();
            }
        }
    }

    /// The Filename Template Editor over Import Photos, offering Import #
    /// too; Done makes its template the dialog's.
    fn import_editor_window(&mut self, ctx: &egui::Context) {
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        let Some(parsed) = d.editor.as_ref().map(NameEditor::parsed) else {
            return;
        };
        let example = match &parsed {
            Ok(template) => {
                let mut naming = d.settings.naming.clone();
                naming.choose_tokens(&template.to_lightroom());
                d.example(&naming.name_template())
            }
            Err(_) => Default::default(),
        };
        let Some(editor) = d.editor.as_mut() else {
            return;
        };
        match editor.show(ctx, &example, &mut d.saved) {
            EditorOutcome::Open => {}
            EditorOutcome::Done(template) => {
                d.settings.naming.choose_tokens(&template.to_lightroom());
                d.settings.rename = true;
                d.editor = None;
            }
            EditorOutcome::Cancel => d.editor = None,
        }
    }

    /// Import Photos: the source and its photos, where and how they go,
    /// what that comes to, and Import.
    pub(super) fn import_window(&mut self, ctx: &egui::Context) {
        let (events, wake) = (self.core.tx.clone(), self.core.wake.clone());
        let (State::Importing(d), Some(library)) = (&mut self.file_ops.state, &self.core.library)
        else {
            return;
        };
        if library.session.catalog().location() != &d.catalog {
            self.file_ops.state = State::Idle;
            return;
        }
        let palette = crate::app::ui::theme::palette(ctx);
        let mut shown = Shown::default();
        let response = egui::Modal::new(egui::Id::new("import-photos"))
            .frame(widgets::modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| draw(ui, d, &palette, &mut shown));
        let mut rescan = false;
        if let Some(source) = shown.source.take() {
            d.settings.source = Some(source);
            d.remembered_source = false;
            d.extra_folders.clear();
            d.selected_only = None;
            d.preserve_checked = None;
            d.opened_for_files = false;
            d.open_single_in_develop = None;
            rescan = true;
        }
        if shown.mode_changed {
            d.choices.clear();
            d.changed = false;
            if d.settings.mode == ImportMode::Copy {
                d.open_single_in_develop = None;
                // Switching Add -> Copy when siblings were only listed via
                // read_dir (or a `selected_only` scan is still running) needs
                // full `ImportSource` metadata; rescan preserving checked rows.
                // When the scan is already done with full metadata on every
                // row, keep the rows as-is and just exit `selected_only`.
                if d.has_unscanned_rows()
                    || (d.selected_only.is_some() && matches!(d.scan, Scan::Reading { .. }))
                {
                    d.preserve_checked = Some(if d.rows.is_empty() {
                        d.selected_only
                            .as_ref()
                            .map(|s| s.iter().cloned().collect())
                            .unwrap_or_default()
                    } else {
                        d.checked_paths()
                    });
                    d.selected_only = None;
                    rescan = true;
                } else {
                    d.selected_only = None;
                }
            }
        }
        if shown.subfolders_changed {
            d.open_single_in_develop = None;
            if d.selected_only.is_some() {
                d.preserve_checked = Some(if d.rows.is_empty() {
                    d.selected_only
                        .as_ref()
                        .map(|s| s.iter().cloned().collect())
                        .unwrap_or_default()
                } else {
                    d.checked_paths()
                });
                d.selected_only = None;
            }
            rescan = true;
        }
        if rescan {
            d.rescan(&events, &wake);
        } else {
            if !shown.need_thumbnails.is_empty() {
                d.request_thumbnails(shown.need_thumbnails, &events, &wake);
            }
            if d.has_checked_unscanned() {
                d.read_checked_listed(&events, &wake);
            }
        }
        if shown.edit {
            let template = d.settings.naming.name_template();
            let tokens = (d.settings.naming.tokens.clone())
                .unwrap_or_else(|| template.naming.tokens().to_string());
            let preset = Preset::of(
                template.naming,
                d.settings.naming.tokens.as_deref(),
                &d.saved,
            );
            d.editor = Some(NameEditor::new(&tokens, preset).with_import_tokens());
        }
        if shown.changed_choice {
            d.changed = false;
        }
        // Escape closes one window at a time: the editor keeps it.
        let close = d.editor.is_none() && !shown.edit && response.should_close();
        if shown.cancel || close {
            self.file_ops.state = State::Idle;
            return;
        }
        if shown.choose_source {
            self.choose_import_folder(Pick::Source);
        }
        if shown.choose_destination {
            self.choose_import_folder(Pick::Destination);
        }
        self.import_editor_window(ctx);
        if shown.import {
            self.run_import();
            return;
        }
        self.plan_import();
    }

    /// Opens the host folder chooser for Import Photos' source or destination.
    pub(in crate::app) fn choose_import_folder(&mut self, pick: Pick) {
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        if d.picking {
            return;
        }
        d.picking = true;
        let dialog = d.id;
        let directory = match pick {
            Pick::Source => d.settings.source.clone(),
            Pick::Destination => d.settings.destination.clone(),
        };
        let title = match pick {
            Pick::Source => "Import photos from",
            Pick::Destination => "Import photos into",
        };
        self.request_file_dialog(
            HostRequest::PickFolder {
                title: Some(title.into()),
                directory,
            },
            DialogPurpose::ImportFolder { dialog, pick },
        );
    }

    /// Applies a host folder chooser result to the matching Import Photos dialog.
    pub(in crate::app) fn finish_import_folder_pick(
        &mut self,
        dialog: u64,
        pick: Pick,
        folder: Option<PathBuf>,
    ) {
        let (events, wake) = (self.core.tx.clone(), self.core.wake.clone());
        let State::Importing(d) = &mut self.file_ops.state else {
            return;
        };
        if d.id != dialog {
            return;
        }
        d.picking = false;
        let Some(folder) = folder else {
            return;
        };
        match pick {
            Pick::Source => {
                d.settings.source = Some(folder);
                d.remembered_source = false;
                d.extra_folders.clear();
                d.selected_only = None;
                d.preserve_checked = None;
                d.opened_for_files = false;
                d.open_single_in_develop = None;
                d.rescan(&events, &wake);
            }
            Pick::Destination => {
                d.settings.destination = Some(folder);
                d.choices.clear();
                d.changed = false;
            }
        }
    }

    /// Chooses `folder` as the source, as the host folder chooser would.
    #[cfg(test)]
    pub(in crate::app) fn import_source(&mut self, folder: &Path) {
        let dialog = self.file_ops.importing().id;
        self.finish_import_folder_pick(dialog, Pick::Source, Some(folder.to_path_buf()));
    }
}

/// What a frame of the dialog asked for.
#[derive(Default)]
struct Shown {
    choose_source: bool,
    choose_destination: bool,
    /// An attached drive picked as the source.
    source: Option<PathBuf>,
    mode_changed: bool,
    subfolders_changed: bool,
    /// Paths whose thumbnails should be loaded on demand (e.g. a sibling
    /// checked in Add mode).
    need_thumbnails: Vec<PathBuf>,
    edit: bool,
    /// A choice changed that the plan shown since the run doesn't follow.
    changed_choice: bool,
    import: bool,
    cancel: bool,
}

/// The settings column's width.
const SETTINGS_WIDTH: f32 = 300.;
/// The height of the dialog's controls: drop-downs, fields and buttons, so a
/// row of them lines up.
const FIELD: f32 = widgets::DROPDOWN_HEIGHT;
/// The width of a Choose… button beside a field.
const CHOOSE_WIDTH: f32 = 84.;
/// The height of Where They Go, under the photos.
const PREVIEW_HEIGHT: f32 = 150.;

/// A section's caption in the settings column, as the sidebars' captions are.
fn caption(ui: &mut egui::Ui, palette: &crate::app::ui::theme::Palette, text: &str) {
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(text::SMALL)
            .color(palette.tone(Tone::MUTED)),
    );
}

/// The space and hairline between two sections of the settings column.
fn section_gap(ui: &mut egui::Ui, palette: &crate::app::ui::theme::Palette) {
    ui.add_space(space::L);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), space::HAIR),
        egui::Sense::hover(),
    );
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        egui::Stroke::new(1., palette.tone(Tone::RAISED)),
    );
    ui.add_space(space::L);
}

/// A line of small text in `color`.
fn note(ui: &mut egui::Ui, text: impl Into<String>, color: egui::Color32) -> egui::Response {
    ui.add(egui::Label::new(egui::RichText::new(text).size(text::LABEL).color(color)).wrap())
}

/// A label above a control as wide as the column, as Develop stacks its
/// drop-downs: every label and control starts at the column's left edge.
fn field<R>(
    ui: &mut egui::Ui,
    palette: &crate::app::ui::theme::Palette,
    label: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.add_space(space::S);
    ui.label(
        egui::RichText::new(label)
            .size(text::SMALL)
            .color(palette.tone(Tone::SECONDARY)),
    );
    ui.add_space(space::XXS);
    // In a scope: a drop-down restyles the ui it is drawn in, which would
    // otherwise restyle everything after it in the column.
    ui.scope(add).inner
}

/// A one-line text field as wide as the space left and as tall as a
/// drop-down, called `name` for screen readers.
fn text_field(ui: &mut egui::Ui, value: &mut String, name: &str, hint: &str) -> egui::Response {
    widgets::named(
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(ui.available_width())
                .min_size(Vec2::new(0., FIELD))
                .vertical_align(egui::Align::Center)
                .margin(design::margin(space::M, space::XS)),
        ),
        name,
    )
}

/// A button as tall as a drop-down.
fn field_button(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    ui.add(egui::Button::new(text).min_size(Vec2::new(width, FIELD)))
}

/// A read-only box showing `text` (a path), cut short with an ellipsis when
/// it doesn't fit, with the whole of it on hover.
fn path_box(
    ui: &mut egui::Ui,
    palette: &crate::app::ui::theme::Palette,
    text: &str,
    placeholder: bool,
    width: f32,
) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, FIELD), egui::Sense::hover());
    ui.painter().rect(
        rect,
        radius::CONTROL,
        palette.tone(Tone::FIELD),
        egui::Stroke::new(1., palette.tone(Tone::RAISED)),
        egui::StrokeKind::Inside,
    );
    let color = palette.tone(if placeholder { Tone::FAINT } else { Tone::TEXT });
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(egui::FontId::proportional(text::BODY), color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 2. * space::M);
    let galley = ui.painter().layout_job(job);
    let at = egui::pos2(
        rect.left() + space::M,
        rect.center().y - galley.size().y / 2.,
    );
    ui.painter().galley(at, galley, color);
    if !placeholder {
        response.on_hover_text(text);
    }
}

/// The dialog's contents: the source and its photos on the left, in a well,
/// with where they go under them; the settings in a column on the right; the
/// totals and buttons along the bottom.
fn draw(
    ui: &mut egui::Ui,
    d: &mut Importing,
    palette: &crate::app::ui::theme::Palette,
    shown: &mut Shown,
) {
    let screen = ui.ctx().content_rect();
    let width = (screen.width() - 2. * space::HUGE - 2. * inset::DIALOG).clamp(760., 1120.);
    let body = (screen.height() - 2. * space::HUGE - 200.).clamp(380., 640.);
    ui.set_width(width);
    crate::app::ui::widgets::name_dialog(ui, "Import Photos");
    // Top bar: title on the left, Copy | Add mode switcher, and target summary
    // aligned on one row (matching Lightroom Classic's Import header).
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Import Photos")
                .size(text::TITLE)
                .color(palette.tone(Tone::STRONG)),
        );
        ui.add_space(space::XL);
        if widgets::segmented(
            ui,
            &mut d.settings.mode,
            &[(ImportMode::Copy, "Copy"), (ImportMode::Add, "Add")],
            132.,
        ) {
            shown.mode_changed = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let target = match d.settings.mode {
                ImportMode::Add => format!(
                    "To {} · add in place without moving files",
                    d.catalog.name()
                ),
                ImportMode::Copy => "Copy photos to a new location and add to catalog".into(),
            };
            ui.label(
                egui::RichText::new(target)
                    .size(text::LABEL)
                    .color(palette.tone(Tone::MUTED)),
            );
        });
    });
    ui.add_space(space::XL);
    let photos_width = width - SETTINGS_WIDTH - space::XXL;
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(photos_width, body),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(photos_width);
                ui.set_height(body);
                source_section(ui, d, palette, shown);
                if let Some(warning) = d.card_warning() {
                    ui.add_space(space::S);
                    note(ui, warning, palette.warning());
                }
                ui.add_space(space::M);
                let well = ui.available_height() - PREVIEW_HEIGHT - space::L;
                photos_section(ui, d, palette, shown, well);
                ui.add_space(space::L);
                ui.allocate_ui_with_layout(
                    Vec2::new(photos_width, ui.available_height()),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| preview_section(ui, d, palette, shown),
                );
            },
        );
        ui.add_space(space::XXL);
        ui.allocate_ui_with_layout(
            Vec2::new(SETTINGS_WIDTH, body),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(SETTINGS_WIDTH);
                ui.set_height(body);
                egui::ScrollArea::vertical()
                    .id_salt("import-settings")
                    .max_height(body)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Clear of the scroll bar, which floats over the column.
                        ui.set_width(SETTINGS_WIDTH - space::L);
                        settings_section(ui, d, palette, shown);
                    });
            },
        );
    });
    ui.add_space(space::XL);
    let (rule, _) = ui.allocate_exact_size(Vec2::new(width, space::HAIR), egui::Sense::hover());
    ui.painter().hline(
        rule.x_range(),
        rule.center().y,
        egui::Stroke::new(1., palette.tone(Tone::RAISED)),
    );
    ui.add_space(space::L);
    footer(ui, d, palette, shown);
}

/// What the source menu shows for the current source: multi-folder summary when
/// opened from files across several folders, else the card/drive or folder path.
fn current_source_label(d: &Importing) -> Option<String> {
    if d.extra_folders.len() > 1 {
        let names: Vec<String> = d
            .extra_folders
            .iter()
            .take(3)
            .map(|p| {
                p.file_name()
                    .map_or_else(|| pretty_path(p), |n| n.to_string_lossy().into_owned())
            })
            .collect();
        let more = d.extra_folders.len().saturating_sub(names.len());
        let list = if more > 0 {
            format!("{}, +{more}", names.join(", "))
        } else {
            names.join(", ")
        };
        return Some(format!("{} folders ({list})", d.extra_folders.len()));
    }
    d.settings.source.as_deref().map(|s| source_label(d, s))
}

/// What the source menu shows for `source`: the card's or drive's name when
/// it is one, else the folder.
fn source_label(d: &Importing, source: &Path) -> String {
    drive_name(d, source).map_or_else(|| pretty_path(source), str::to_string)
}

/// The name of the card or drive `source` is, when it is one.
fn drive_name<'d>(d: &'d Importing, source: &Path) -> Option<&'d str> {
    (d.drives.iter().flatten())
        .find(|drive| drive.card.as_deref().unwrap_or(&drive.mount) == source)
        .map(|drive| drive.name.as_str())
}

fn source_section(
    ui: &mut egui::Ui,
    d: &mut Importing,
    palette: &crate::app::ui::theme::Palette,
    shown: &mut Shown,
) {
    field(ui, palette, "From", |ui| {
        ui.horizontal(|ui| {
            let current = current_source_label(d);
            let menu_width = ui.available_width() - CHOOSE_WIDTH - ui.spacing().item_spacing.x;
            // In a scope, so Choose… beside it keeps a button's look, as
            // Destination's does.
            ui.scope(|ui| {
                crate::app::ui::widgets::named_menu(
                    widgets::dropdown(ui, "import-source")
                        .width(menu_width)
                        .selected_text(current.unwrap_or_else(|| "Choose a card or folder".into()))
                        .show_ui(ui, |ui| {
                            match &d.drives {
                                None => {
                                    ui.label("Looking for cards and drives…");
                                }
                                Some(drives) if drives.is_empty() => {
                                    ui.label("No card or drive attached");
                                }
                                Some(drives) => {
                                    for drive in drives {
                                        let folder =
                                            drive.card.clone().unwrap_or(drive.mount.clone());
                                        let on = d.extra_folders.is_empty()
                                            && d.settings.source.as_ref() == Some(&folder);
                                        if ui.selectable_label(on, &drive.name).clicked() {
                                            shown.source = Some(folder);
                                        }
                                    }
                                }
                            }
                            ui.separator();
                            if ui.selectable_label(false, "Other Folder…").clicked() {
                                shown.choose_source = true;
                            }
                        }),
                    "From",
                );
            });
            if field_button(ui, "Choose…", CHOOSE_WIDTH).clicked() {
                shown.choose_source = true;
            }
        });
    });
    ui.add_space(space::S);
    // The source's options on the left, the photos' count and Check All on
    // the right, over the well they apply to.
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut d.settings.subfolders, "Include Subfolders")
            .changed()
        {
            shown.subfolders_changed = true;
        }
        if (!d.rows.is_empty() || !d.waiting().is_empty())
            && let Some((line, stalled)) = d.reading()
        {
            // The photos found are in the well below.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if stalled {
                    note(ui, line, palette.warning()).on_hover_text(NO_ANSWER_TIP);
                } else {
                    note(ui, line, palette.tone(Tone::LABEL));
                }
            });
            return;
        }
        if !matches!(d.scan, Scan::Done) || d.rows.is_empty() {
            return;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mode = d.settings.mode;
            let skip = d.settings.skip_duplicates;
            if ui.small_button("Uncheck All").clicked() {
                d.rows.iter_mut().for_each(|r| r.checked = false);
            }
            if ui.small_button("Check All").clicked() {
                for r in &mut d.rows {
                    if r.importable(mode, skip) {
                        if !r.checked && !d.textures.contains_key(&r.path) {
                            shown.need_thumbnails.push(r.path.clone());
                        }
                        r.checked = true;
                    }
                }
            }
            let (count, bytes, all_sized) = d.checked();
            let mut line = format!(
                "{count} of {} checked",
                plural(d.rows.len(), "photo", "photos")
            );
            // Nothing checked has no size; the formatter would round it up.
            if count > 0 && all_sized && bytes > 0 {
                line.push_str(&format!(" · {}", super::size(bytes)));
            }
            note(ui, line, palette.tone(Tone::LABEL));
        });
    });
}

/// The photos found, as thumbnails in a recessed well `height` tall, or what
/// the well is waiting for.
fn photos_section(
    ui: &mut egui::Ui,
    d: &mut Importing,
    palette: &crate::app::ui::theme::Palette,
    shown: &mut Shown,
    height: f32,
) {
    egui::Frame::new()
        .fill(palette.tone(Tone::WELL))
        .corner_radius(radius::CARD)
        .inner_margin(design::margin_same(space::M))
        .show(ui, |ui| {
            let inner = Vec2::new(ui.available_width(), height - 2. * space::M);
            ui.set_min_size(inner);
            ui.set_max_size(inner);
            if matches!(d.scan, Scan::Reading { .. }) {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
            let message = match &d.scan {
                Scan::None => Some((
                    "Choose a card or folder to import from.".to_string(),
                    palette.tone(Tone::MUTED),
                )),
                Scan::Reading { .. } if !d.rows.is_empty() || !d.waiting().is_empty() => None,
                Scan::Reading { .. } => d.reading().map(|(line, stalled)| {
                    let color = match stalled {
                        true => palette.warning(),
                        false => palette.tone(Tone::MUTED),
                    };
                    (line, color)
                }),
                Scan::Failed(why) => Some((why.clone(), palette.warning())),
                Scan::Done if d.rows.is_empty() && d.unreadable.is_empty() => {
                    Some(("No photos here.".to_string(), palette.tone(Tone::MUTED)))
                }
                Scan::Done => None,
            };
            if let Some((text, color)) = message {
                // An empty well says what it waits for, in its middle.
                ui.vertical_centered(|ui| {
                    ui.add_space((inner.y / 2. - space::XXXL).max(0.));
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::splat(space::XXL), egui::Sense::hover());
                    icons::paint_at(
                        ui.painter(),
                        Icon::FolderPlus,
                        rect.center(),
                        space::XXL,
                        palette.tone(Tone::FAINT),
                    );
                    ui.add_space(space::M);
                    note(ui, text, color);
                    if matches!(d.scan, Scan::None) {
                        ui.add_space(space::M);
                        if field_button(ui, "Choose Folder…", 0.).clicked() {
                            shown.choose_source = true;
                        }
                    }
                });
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("import-grid")
                .max_height(inner.y)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(space::L, space::L);
                    ui.horizontal_wrapped(|ui| {
                        let mode = d.settings.mode;
                        let skip = d.settings.skip_duplicates;
                        let add_in_import: HashSet<PathBuf> = if mode == ImportMode::Add && skip {
                            d.add_current()
                                .and_then(|p| p.plan.as_ref().ok())
                                .map(|plan| {
                                    plan.photos
                                        .iter()
                                        .filter(|p| p.duplicate == Some(Duplicate::InImport))
                                        .map(|p| p.source.clone())
                                        .collect()
                                })
                                .unwrap_or_default()
                        } else {
                            HashSet::new()
                        };
                        for row in &mut d.rows {
                            let texture = d.textures.get(&row.path);
                            let add_dup_twice = add_in_import.contains(&row.path);
                            if cell(ui, palette, row, texture, mode, skip, add_dup_twice)
                                && texture.is_none()
                            {
                                shown.need_thumbnails.push(row.path.clone());
                            }
                        }
                        for path in d.waiting() {
                            waiting_cell(ui, palette, path, d.textures.get(path));
                        }
                    });
                    for (path, why) in &d.unreadable {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        note(ui, format!("{name}: {why}"), palette.warning());
                    }
                });
        });
}

/// What to do when the source stops answering. The operating system holds the
/// reads, so nothing here can end them sooner.
const NO_ANSWER_TIP: &str = "The system is waiting for the card or its reader. It usually goes \
    on by itself. If it doesn't, close this window, eject the card and insert it again.";

/// A grid cell's thumbnail edge, in points.
const CELL_EDGE: f32 = 112.;

/// A grid cell's room, every cell the same size so that the grid's rows line
/// up: the thumbnail's square and the two caption lines below it.
fn cell_room(ui: &mut egui::Ui) -> (egui::Rect, egui::Rect) {
    let lines = size::ROW * 2.;
    let (cell, _) = ui.allocate_exact_size(
        Vec2::new(CELL_EDGE, CELL_EDGE + space::XS + lines),
        egui::Sense::hover(),
    );
    let thumb = egui::Rect::from_min_size(cell.min, Vec2::splat(CELL_EDGE));
    let below = egui::Rect::from_min_size(
        egui::pos2(cell.left(), thumb.bottom() + space::XS),
        Vec2::new(CELL_EDGE, lines),
    );
    (thumb, below)
}

/// Draws `texture`, when it is read, in a cell's square `thumb`.
fn paint_thumbnail(
    ui: &egui::Ui,
    palette: &crate::app::ui::theme::Palette,
    thumb: egui::Rect,
    texture: Option<&egui::TextureHandle>,
    dimmed: bool,
) {
    ui.painter()
        .rect_filled(thumb, radius::CONTROL, palette.tone(Tone::DEEP));
    let Some(texture) = texture else {
        return;
    };
    let size = texture.size_vec2();
    let scale = (CELL_EDGE / size.x.max(size.y).max(1.)).min(1.);
    let image = egui::Rect::from_center_size(thumb.center(), size * scale);
    let tint = match dimmed {
        true => egui::Color32::from_white_alpha(70),
        false => egui::Color32::WHITE,
    };
    ui.painter().image(
        texture.id(),
        image,
        egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
        tint,
    );
}

/// The caption's place in a cell, `below` its thumbnail: inside the cell,
/// which already holds its room in the grid. Its text is cut short rather
/// than wrapped.
fn cell_caption(ui: &mut egui::Ui, below: egui::Rect) -> egui::Ui {
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(below)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    ui.spacing_mut().item_spacing = Vec2::new(space::XS, 0.);
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    ui
}

/// A photo found and not read yet: its name, without a checkbox, and its
/// thumbnail should that be in first.
fn waiting_cell(
    ui: &mut egui::Ui,
    palette: &crate::app::ui::theme::Palette,
    path: &Path,
    texture: Option<&egui::TextureHandle>,
) {
    let (thumb, below) = cell_room(ui);
    paint_thumbnail(ui, palette, thumb, texture, true);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let text = egui::RichText::new(&*name)
        .size(text::SMALL)
        .color(palette.tone(Tone::FAINT));
    cell_caption(ui, below).label(text);
}

/// A photo's thumbnail and checkbox, with what marks it: in Add mode an
/// already-cataloged exact path is greyed out with no checkbox; a suspected
/// duplicate is greyed out with no checkbox while `skip_duplicates`, as in
/// Lightroom. Returns `true` when the photo was just checked by the user.
fn cell(
    ui: &mut egui::Ui,
    palette: &crate::app::ui::theme::Palette,
    row: &mut Row,
    texture: Option<&egui::TextureHandle>,
    mode: ImportMode,
    skip_duplicates: bool,
    add_dup_twice: bool,
) -> bool {
    let was_checked = row.checked;
    let (thumb, below) = cell_room(ui);
    let response = ui.interact(thumb, ui.id().with(&row.path), egui::Sense::click());
    let importable = row.importable(mode, skip_duplicates);
    let dimmed = !importable || !row.checked;
    paint_thumbnail(ui, palette, thumb, texture, dimmed);
    if importable && response.hovered() {
        ui.painter().rect_stroke(
            thumb,
            radius::CONTROL,
            egui::Stroke::new(1., palette.tone(Tone::OUTLINE_STRONG)),
            egui::StrokeKind::Inside,
        );
    }
    if response.clicked() && importable {
        row.checked = !row.checked;
    }
    let base_name = row.path.file_name().unwrap_or_default().to_string_lossy();
    let name = if row.has_jpeg_sidecar() {
        format!("{base_name}+JPEG")
    } else {
        base_name.into_owned()
    };
    let mut ui = cell_caption(ui, below);
    let text = |t: &str, tone: Tone| {
        egui::RichText::new(t)
            .size(text::SMALL)
            .color(palette.tone(tone))
    };
    let in_catalog = mode == ImportMode::Add && row.in_catalog.is_some();
    let undated_copy =
        mode == ImportMode::Copy && row.source.as_ref().is_some_and(|s| s.captured.is_none());
    let mark = if in_catalog {
        Some("Already in catalog")
    } else if !importable {
        Some(match row.duplicate {
            Some(Duplicate::InImport) => "Suspected duplicate (twice here)",
            _ => "Suspected duplicate",
        })
    } else if add_dup_twice {
        Some("Suspected duplicate (twice here)")
    } else if undated_copy {
        Some("Dated by its file")
    } else {
        None
    };
    ui.allocate_ui(Vec2::new(CELL_EDGE, size::ROW), |ui| {
        if importable {
            let label_tone = if row.checked { Tone::SOFT } else { Tone::MUTED };
            ui.checkbox(&mut row.checked, text(&name, label_tone))
                .on_hover_text(&name);
        } else {
            ui.label(text(&name, Tone::DISABLED)).on_hover_text(&name);
        }
    });
    if let Some(mark) = mark {
        let label = ui.label(text(mark, Tone::FAINT));
        if in_catalog {
            label.on_hover_text("This file is already in the catalog at this path.");
        } else if undated_copy && importable {
            label.on_hover_text(
                "It has no capture time: its file's modification date files and names it",
            );
        }
    }
    !was_checked && row.checked
}

/// Destination, File Handling, File Renaming and Apply During Import, as
/// Lightroom's Import has them. In Add mode, Destination and File Renaming are
/// hidden because files stay where they are.
fn settings_section(
    ui: &mut egui::Ui,
    d: &mut Importing,
    palette: &crate::app::ui::theme::Palette,
    shown: &mut Shown,
) {
    let before = (d.settings.clone(), d.choices.clone());
    let full = ui.available_width();
    let is_copy = d.settings.mode == ImportMode::Copy;
    if is_copy {
        caption(ui, palette, "Destination");
        field(ui, palette, "To", |ui| {
            ui.horizontal(|ui| {
                let (to, placeholder) = match d.settings.destination.as_deref() {
                    Some(path) => (pretty_path(path), false),
                    None => ("No folder chosen".to_string(), true),
                };
                let width = full - CHOOSE_WIDTH - ui.spacing().item_spacing.x;
                path_box(ui, palette, &to, placeholder, width);
                if field_button(ui, "Choose…", CHOOSE_WIDTH).clicked() {
                    shown.choose_destination = true;
                }
            });
        });
        ui.add_space(space::M);
        ui.checkbox(&mut d.settings.into_subfolder, "Into Subfolder");
        if d.settings.into_subfolder {
            ui.add_space(space::XS);
            text_field(
                ui,
                &mut d.settings.subfolder,
                "Subfolder name",
                "Subfolder name",
            );
        }
        let shown_organize = |o: &Organize| match o {
            Organize::ByOriginalFolders => "By original folders",
            Organize::ByDate(_) => "By date",
            Organize::IntoOneFolder => "Into one folder",
        };
        let date = match &d.settings.organize {
            Organize::ByDate(format) => *format,
            _ => DateFolders::YearThenDate,
        };
        field(ui, palette, "Organize", |ui| {
            crate::app::ui::widgets::named_menu(
                widgets::dropdown(ui, "import-organize")
                    .width(full)
                    .selected_text(shown_organize(&d.settings.organize))
                    .show_ui(ui, |ui| {
                        for o in [
                            Organize::ByOriginalFolders,
                            Organize::ByDate(date),
                            Organize::IntoOneFolder,
                        ] {
                            let on = std::mem::discriminant(&o)
                                == std::mem::discriminant(&d.settings.organize);
                            if ui.selectable_label(on, shown_organize(&o)).clicked() && !on {
                                d.settings.organize = o;
                            }
                        }
                    }),
                "Organize",
            );
        });
        if let Organize::ByDate(format) = &mut d.settings.organize {
            let today = today();
            field(ui, palette, "Date Format", |ui| {
                crate::app::ui::widgets::named_menu(
                    widgets::dropdown(ui, "import-date-format")
                        .width(full)
                        .selected_text(format.label(&today))
                        .show_ui(ui, |ui| {
                            for (i, group) in DateFolders::GROUPS.iter().enumerate() {
                                if i > 0 {
                                    ui.separator();
                                }
                                for &f in *group {
                                    ui.selectable_value(format, f, f.label(&today));
                                }
                            }
                        }),
                    "Date Format",
                );
            });
        }
        section_gap(ui, palette);
    }
    caption(ui, palette, "File Handling");
    ui.add_space(space::S);
    ui.checkbox(
        &mut d.settings.skip_duplicates,
        "Don't Import Suspected Duplicates",
    )
    .on_hover_text(
        "Photos already in the catalog (by their original name, capture time and size) \
         are greyed out and not imported",
    );
    if !is_copy {
        ui.add_space(space::XS);
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "Photos are added at their current paths. Files already in the catalog at the \
                     same path are always skipped.",
                )
                .size(text::SMALL)
                .color(palette.tone(Tone::FAINT)),
            )
            .wrap(),
        );
    }

    if is_copy {
        section_gap(ui, palette);
        caption(ui, palette, "File Renaming");
        ui.add_space(space::S);
        ui.checkbox(&mut d.settings.rename, "Rename Files");
        if d.settings.rename {
            field(ui, palette, "Template", |ui| {
                let s = &mut d.settings.naming;
                let combo = widgets::dropdown(ui, "import-naming").width(full);
                match menu::combo(
                    ui,
                    combo,
                    "Template",
                    s.naming,
                    s.tokens.as_deref(),
                    &d.saved,
                    true,
                ) {
                    Some(NamingChoice::Preset(naming)) => s.choose_naming(naming),
                    Some(NamingChoice::Tokens(tokens)) => s.choose_tokens(&tokens),
                    Some(NamingChoice::Edit) => shown.edit = true,
                    None => {}
                }
            });
            let template = d.settings.naming.name_template();
            if template.uses_text() {
                field(ui, palette, "Custom Text", |ui| {
                    text_field(ui, &mut d.settings.naming.custom_text, "Custom Text", "")
                });
            }
            if template.uses_shoot() {
                field(ui, palette, "Shoot Name", |ui| {
                    text_field(ui, &mut d.settings.shoot_name, "Shoot Name", "")
                });
            }
            // Start Number and Extensions share a row: both are short.
            let half = (full - ui.spacing().item_spacing.x) / 2.;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(half, FIELD * 2.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(half);
                        field(ui, palette, "Start Number", |ui| {
                            ui.add_enabled_ui(template.uses_sequence(), |ui| {
                                widgets::named(
                                    ui.add_sized(
                                        Vec2::new(half, FIELD),
                                        egui::DragValue::new(&mut d.settings.naming.start_number)
                                            .range(0..=999_999),
                                    ),
                                    "Start Number",
                                )
                            })
                        });
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(half, FIELD * 2.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(half);
                        field(ui, palette, "Extensions", |ui| {
                            let shown_case = |c: ExtensionCase| match c {
                                ExtensionCase::Lowercase => "Lowercase",
                                ExtensionCase::Uppercase => "Uppercase",
                                ExtensionCase::LeaveAsIs => "Leave as-is",
                            };
                            crate::app::ui::widgets::named_menu(
                                widgets::dropdown(ui, "import-extensions")
                                    .width(half)
                                    .selected_text(shown_case(d.settings.extensions))
                                    .show_ui(ui, |ui| {
                                        for c in [
                                            ExtensionCase::Lowercase,
                                            ExtensionCase::Uppercase,
                                            ExtensionCase::LeaveAsIs,
                                        ] {
                                            ui.selectable_value(
                                                &mut d.settings.extensions,
                                                c,
                                                shown_case(c),
                                            );
                                        }
                                    }),
                                "Extensions",
                            );
                        });
                    },
                );
            });
            if let Some((sample, _)) = d.rename_sample() {
                ui.add_space(space::S);
                note(ui, format!("Sample: {sample}"), palette.tone(Tone::MUTED));
            }
        }
    }

    section_gap(ui, palette);
    caption(ui, palette, "Apply During Import");
    field(ui, palette, "Creator", |ui| {
        text_field(ui, &mut d.settings.creator, "Creator", "")
    });
    field(ui, palette, "Copyright", |ui| {
        text_field(ui, &mut d.settings.copyright, "Copyright", "")
    });
    field(ui, palette, "Keywords", |ui| {
        text_field(ui, &mut d.settings.keywords, "Keywords", "Comma-separated")
    });
    if let Err(e) = crate::app::library::parse_keywords(&d.settings.keywords) {
        ui.add_space(space::XS);
        note(ui, format!("{e:#}"), palette.warning());
    }
    ui.add_space(space::S);
    ui.add(
        egui::Label::new(
            egui::RichText::new(
                "A Creator or Copyright typed here replaces the camera's and the sidecar's; \
                 keywords are added to the photos' own.",
            )
            .size(text::SMALL)
            .color(palette.tone(Tone::FAINT)),
        )
        .wrap(),
    );
    ui.add_space(space::M);
    if (d.settings.clone(), d.choices.clone()) != before {
        shown.changed_choice = true;
    }
}

/// Today, as the catalog keeps a time: the date Lightroom's Date Format
/// menu shows its formats with.
fn today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    match crate::platform::clock::local_time(now) {
        Some([y, m, d, ..]) => format!("{y:04}-{m:02}-{d:02}T00:00:00.000"),
        None => "2026-11-19T00:00:00.000".into(),
    }
}

/// Where each photo goes (Copy mode) or how it is added in place (Add mode).
fn preview_section(
    ui: &mut egui::Ui,
    d: &mut Importing,
    palette: &crate::app::ui::theme::Palette,
    shown: &mut Shown,
) {
    if d.settings.mode == ImportMode::Add {
        add_preview_section(ui, d, palette, shown);
        return;
    }
    caption(ui, palette, "Where They Go");
    ui.add_space(space::XS);
    if !matches!(d.scan, Scan::Done) || d.rows.is_empty() {
        return;
    }
    if d.settings.destination.is_none() {
        note(
            ui,
            "Choose a destination to see where each photo goes.",
            palette.tone(Tone::MUTED),
        );
        return;
    }
    let skip = d.settings.skip_duplicates;
    if !d
        .rows
        .iter()
        .any(|r| r.checked && r.importable(ImportMode::Copy, skip))
    {
        let all_duplicates =
            !d.rows.is_empty() && d.rows.iter().all(|r| !r.importable(ImportMode::Copy, skip));
        let text = match all_duplicates {
            true => {
                "Every photo here is a suspected duplicate: turn off Don't Import Suspected \
                     Duplicates to import them anyway."
            }
            false => "Check the photos to import.",
        };
        note(ui, text, palette.tone(Tone::MUTED));
        return;
    }
    if crate::app::library::parse_keywords(&d.settings.keywords).is_err() {
        note(
            ui,
            "Correct the keywords to see where the photos go.",
            palette.warning(),
        );
        return;
    }
    let Some(planned) = d.current() else {
        note(
            ui,
            "Checking where the photos go…",
            palette.tone(Tone::MUTED),
        );
        return;
    };
    let plan = match &planned.plan {
        Ok(plan) => plan,
        Err(e) => {
            note(
                ui,
                format!("Nothing can be imported: {e}"),
                palette.warning(),
            );
            return;
        }
    };
    if d.changed {
        note(
            ui,
            "These names changed since they were shown: check them, then Import again.",
            palette.warning(),
        );
    }
    if let Some(refused) = &plan.refused {
        note(
            ui,
            format!("Nothing can be imported there: {refused}"),
            palette.warning(),
        );
    }
    if let Some(ambiguity) = plan.ambiguous.clone() {
        let shown_dirs: Vec<String> = ambiguity
            .directories
            .iter()
            .take(3)
            .map(|p| pretty_path(p))
            .collect();
        note(
            ui,
            format!(
                "{} matches more than one folder of the catalog on this computer. Choose the one these photos belong to:",
                shown_dirs.join(", ")
            ),
            palette.warning(),
        );
        ui.horizontal_wrapped(|ui| {
            for option in &ambiguity.options {
                let label = if option.relative.is_empty() {
                    format!("Root {} ({})", option.root, pretty_path(&option.path))
                } else {
                    format!("{} in root {}", option.relative, option.root)
                };
                if ui.button(label).clicked() {
                    d.choices.push(Choice {
                        options: ambiguity.options.clone(),
                        chosen: option.clone(),
                    });
                    shown.changed_choice = true;
                }
            }
        });
        return;
    }
    let destination = d.settings.destination.clone().unwrap_or_default();
    let shown_path = |path: &Path| {
        path.strip_prefix(&destination)
            .map_or_else(|_| pretty_path(path), |p| p.display().to_string())
    };
    egui::ScrollArea::vertical()
        .id_salt("import-preview")
        .max_height((ui.available_height() - FIELD).max(0.))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for photo in &plan.photos {
                let name = photo
                    .source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                ui.horizontal(|ui| {
                    note(ui, name.to_string(), palette.tone(Tone::SECONDARY));
                    note(ui, "→", palette.tone(Tone::DISABLED));
                    match (&photo.destination, &photo.skipped) {
                        (Some(to), _) => note(ui, shown_path(to), palette.tone(Tone::TEXT)),
                        (None, Some(why)) => {
                            note(ui, format!("not imported: {why}"), palette.warning())
                        }
                        (None, None) => note(ui, "not imported", palette.warning()),
                    }
                });
            }
        });
    if !plan.folders.is_empty() {
        let folders: Vec<String> = plan.folders.iter().take(4).map(|f| shown_path(f)).collect();
        let more = plan.folders.len().saturating_sub(folders.len());
        let mut text = format!("New folders: {}", folders.join(", "));
        if more > 0 {
            text.push_str(&format!(" and {more} more"));
        }
        note(ui, text, palette.tone(Tone::MUTED));
    }
}

/// Preview section for in-place Add mode: shows catalog placement, any
/// ambiguity choices, conflicts, or why Import is disabled.
fn add_preview_section(
    ui: &mut egui::Ui,
    d: &mut Importing,
    palette: &crate::app::ui::theme::Palette,
    shown: &mut Shown,
) {
    caption(ui, palette, "In Catalog");
    ui.add_space(space::XS);
    if !matches!(d.scan, Scan::Done) || d.rows.is_empty() {
        return;
    }
    let skip = d.settings.skip_duplicates;
    if !d
        .rows
        .iter()
        .any(|r| r.checked && r.importable(ImportMode::Add, skip))
    {
        let all_in_catalog = !d.rows.is_empty() && d.rows.iter().all(|r| r.in_catalog.is_some());
        let all_blocked =
            !d.rows.is_empty() && d.rows.iter().all(|r| !r.importable(ImportMode::Add, skip));
        let text = if all_in_catalog {
            "Every photo here is already in the catalog."
        } else if all_blocked {
            "Every remaining photo is a suspected duplicate: turn off Don't Import Suspected \
             Duplicates to add them anyway."
        } else {
            "Check the photos to add to the catalog."
        };
        note(ui, text, palette.tone(Tone::MUTED));
        return;
    }
    if crate::app::library::parse_keywords(&d.settings.keywords).is_err() {
        note(ui, "Correct the keywords to continue.", palette.warning());
        return;
    }
    let Some(planned) = d.add_current() else {
        note(ui, "Checking catalog folders…", palette.tone(Tone::MUTED));
        return;
    };
    let plan = match &planned.plan {
        Ok(plan) => plan,
        Err(e) => {
            note(ui, format!("Nothing can be added: {e}"), palette.warning());
            return;
        }
    };
    if let Some(refused) = &plan.refused {
        note(
            ui,
            format!("Nothing can be added: {refused}"),
            palette.warning(),
        );
    }
    if let Some(ambiguity) = plan.ambiguous.clone() {
        let shown_dirs: Vec<String> = ambiguity
            .directories
            .iter()
            .take(3)
            .map(|p| pretty_path(p))
            .collect();
        note(
            ui,
            format!(
                "{} matches more than one folder of the catalog on this computer. Choose the one these photos belong to:",
                shown_dirs.join(", ")
            ),
            palette.warning(),
        );
        ui.horizontal_wrapped(|ui| {
            for option in &ambiguity.options {
                let label = if option.relative.is_empty() {
                    format!("Root {} ({})", option.root, pretty_path(&option.path))
                } else {
                    format!("{} in root {}", option.relative, option.root)
                };
                if ui.button(label).clicked() {
                    d.choices.push(Choice {
                        options: ambiguity.options.clone(),
                        chosen: option.clone(),
                    });
                    shown.changed_choice = true;
                }
            }
        });
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("import-add-preview")
        .max_height((ui.available_height() - FIELD).max(0.))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for photo in &plan.photos {
                let name = photo
                    .source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let folder = photo.source.parent().map(pretty_path).unwrap_or_default();
                ui.horizontal(|ui| {
                    note(ui, name.to_string(), palette.tone(Tone::SECONDARY));
                    note(ui, "·", palette.tone(Tone::DISABLED));
                    if photo.will_add {
                        note(ui, format!("stays in {folder}"), palette.tone(Tone::TEXT));
                    } else if let Some(why) = &photo.skipped {
                        note(ui, format!("not added: {why}"), palette.warning());
                    } else {
                        note(ui, "not added", palette.warning());
                    }
                });
            }
        });
    if !plan.new_roots.is_empty() {
        let roots: Vec<String> = plan
            .new_roots
            .iter()
            .take(3)
            .map(|r| pretty_path(r))
            .collect();
        let more = plan.new_roots.len().saturating_sub(roots.len());
        let label = if plan.new_roots.len() == 1 {
            "New catalog folder"
        } else {
            "New catalog folders"
        };
        let mut text = format!("{label}: {}", roots.join(", "));
        if more > 0 {
            text.push_str(&format!(" and {more} more"));
        }
        note(ui, text, palette.tone(Tone::MUTED));
    }
}

/// The totals and what an import does on the left; Cancel and Import on the
/// right, as Export has them.
fn footer(
    ui: &mut egui::Ui,
    d: &mut Importing,
    palette: &crate::app::ui::theme::Palette,
    shown: &mut Shown,
) {
    let can_import = d.can_import();
    let is_add = d.settings.mode == ImportMode::Add;
    let totals = if is_add {
        d.add_current()
            .and_then(|p| p.plan.as_ref().ok())
            .map(|plan| {
                let photos = plan.add_count();
                let (bytes, all_sized) = plan.photos.iter().filter(|p| p.will_add).fold(
                    (0u64, true),
                    |(sum, all), p| match d
                        .rows
                        .iter()
                        .find(|r| r.path == p.source)
                        .and_then(Row::size_bytes)
                    {
                        Some(size) => (sum + size, all),
                        None => (sum, false),
                    },
                );
                let mut line = format!("{} · added in place", plural(photos, "photo", "photos"));
                if photos > 0 && all_sized && bytes > 0 {
                    line.push_str(&format!(" · {}", super::size(bytes)));
                }
                (line, false)
            })
    } else {
        let plan = d.current().and_then(|p| p.plan.as_ref().ok());
        plan.map(|plan| {
            let photos = plan
                .photos
                .iter()
                .filter(|p| p.destination.is_some())
                .count();
            let mut line = format!(
                "{} · {} · {} free there",
                plural(photos, "photo", "photos"),
                super::size(plan.bytes),
                super::size(plan.available)
            );
            let short = plan.refused.is_none() && plan.bytes > plan.available;
            if short {
                line.push_str(" · not enough space");
            }
            (line, short)
        })
    };
    let subtitle = if is_add {
        "The photos stay in their current folders; nothing is copied, moved, or renamed."
    } else {
        "The photos are copied and checked; the originals stay where they are. \
         You can cull and edit each one as soon as it is copied."
    };
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().button_padding = button::DIALOG;
            if ui
                .add_enabled_ui(can_import, |ui| widgets::primary_button(ui, "Import"))
                .inner
                .clicked()
            {
                shown.import = true;
            }
            if ui
                .add(egui::Button::new("Cancel").min_size(Vec2::new(CHOOSE_WIDTH, 30.)))
                .clicked()
            {
                shown.cancel = true;
            }
            ui.add_space(space::L);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                if let Some((line, short)) = totals {
                    let color = if short {
                        palette.warning()
                    } else {
                        palette.tone(Tone::TEXT)
                    };
                    note(ui, line, color);
                }
                note(ui, subtitle, palette.tone(Tone::FAINT));
            });
        });
    });
}

impl Editor {
    /// Import Photos' choices from the last import.
    fn remembered_import(&self) -> ImportCopySettings {
        #[cfg(test)]
        return self.file_ops.import_settings.clone();
        #[cfg(not(test))]
        ImportCopySettings::load()
    }
    /// Keeps Import Photos' choices for the next one: what is imported now
    /// doesn't depend on it, so a failure is only said. When opened for
    /// explicit external files, preserves the previously saved source folder
    /// and subfolder preference so opening a file on a network share does not
    /// make a later `Import Photos…` scan that share.
    fn remember_import(
        &mut self,
        settings: &ImportCopySettings,
        opened_for_files: bool,
    ) -> Result<(), String> {
        let mut to_save = settings.clone();
        if opened_for_files {
            let previous = self.remembered_import();
            to_save.source = previous.source;
            to_save.subfolders = previous.subfolders;
        }
        #[cfg(test)]
        {
            self.file_ops.import_settings = to_save;
            Ok(())
        }
        #[cfg(not(test))]
        to_save.save().map_err(|e| format!("{e:#}"))
    }
    /// What photos imported get of Preferences, as Add Folder gives them;
    /// the catalog's opener reads their files.
    fn import_defaults(&self) -> NewPhotoDefaults {
        #[cfg(test)]
        return NewPhotoDefaults::default();
        #[cfg(not(test))]
        crate::catalog_session::new_photo_defaults()
    }
    /// What reads the scan's files for their names and capture times.
    fn import_reader(&self) -> FileReader {
        #[cfg(test)]
        if let Some(reader) = &self.file_ops.import_reader {
            return reader.clone();
        }
        scan::file_reader(self.core.libraries.lenses.clone())
    }

    /// The top bar's text while an import runs; `None` when none does.
    pub(super) fn import_progress(&self) -> Option<(String, bool)> {
        match &self.file_ops.state {
            State::ImportRunning(r) => {
                let stopping = r.cancel.load(Ordering::Relaxed);
                let text = if stopping {
                    "Stopping after the photo under way…".to_string()
                } else {
                    // The photos shown and the count go together.
                    let waiting = match lock(&r.copies).stuck_on(Instant::now()) {
                        Some((photo, waited)) => {
                            format!(" · waiting {} s for {photo}", waited.as_secs())
                        }
                        None => "…".to_string(),
                    };
                    format!(
                        "Importing {} of {}{waiting}",
                        (r.decided + 1).min(r.photos),
                        plural(r.photos, "photo", "photos")
                    )
                };
                Some((text, !stopping))
            }
            State::AddImportRunning(r) => {
                let stopping = r.cancel.load(Ordering::Relaxed);
                let text = if stopping {
                    "Stopping import…".to_string()
                } else {
                    format!(
                        "Adding {} to the catalog…",
                        plural(r.photos, "photo", "photos")
                    )
                };
                Some((text, !stopping))
            }
            _ => None,
        }
    }
}

impl RunningImport {
    pub(super) fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// For tests: the dialog driven as the user would drive it.
#[cfg(test)]
impl super::FileOps {
    fn importing(&mut self) -> &mut Importing {
        match &mut self.state {
            State::Importing(d) => d,
            _ => panic!("Import Photos isn't open"),
        }
    }
    /// The source is the card of a drive attached.
    pub(in crate::app) fn import_from_card(&mut self) {
        let d = self.importing();
        let card = d.settings.source.clone().unwrap();
        d.drives = Some(vec![Drive {
            name: "Card".into(),
            mount: card.parent().unwrap().to_path_buf(),
            card: Some(card),
        }]);
    }
    pub(in crate::app) fn import_open(&self) -> bool {
        matches!(self.state, State::Importing(_))
    }
    pub(in crate::app) fn import_run(&self) -> Option<u64> {
        match &self.state {
            State::ImportRunning(running) => Some(running.run),
            State::AddImportRunning(running) => Some(running.run),
            _ => None,
        }
    }
    pub(in crate::app) fn import_running(&self) -> bool {
        matches!(
            self.state,
            State::ImportRunning(_) | State::AddImportRunning(_)
        )
    }
    pub(in crate::app) fn close_import_for_test(&mut self) {
        self.state = State::Idle;
    }
    /// Chooses `folder` as the destination.
    pub(in crate::app) fn import_destination(&mut self, folder: &Path) {
        let d = self.importing();
        d.settings.destination = Some(folder.to_path_buf());
        d.choices.clear();
    }
    pub(in crate::app) fn import_settings_mut(&mut self) -> &mut ImportCopySettings {
        &mut self.importing().settings
    }
    pub(in crate::app) fn import_mode(&mut self) -> ImportMode {
        self.importing().settings.mode
    }
    /// Checks or unchecks the photo named `name`.
    pub(in crate::app) fn import_check(&mut self, name: &str, checked: bool) {
        let d = self.importing();
        let row = (d.rows.iter_mut())
            .find(|r| r.path.file_name() == Some(std::ffi::OsStr::new(name)))
            .expect("no such photo");
        row.checked = checked;
    }
    /// Checks or unchecks the photo at `path`.
    pub(in crate::app) fn import_check_path(&mut self, path: &Path, checked: bool) {
        let d = self.importing();
        let row = (d.rows.iter_mut())
            .find(|r| r.path == path)
            .expect("no such photo path");
        row.checked = checked;
    }
    /// The photos listed, by name: checked to be imported (not greyed
    /// out), suspected duplicate, dated.
    pub(in crate::app) fn import_rows(&mut self) -> Vec<(String, bool, bool, bool)> {
        let d = self.importing();
        let mode = d.settings.mode;
        let skip = d.settings.skip_duplicates;
        (d.rows.iter())
            .map(|r| {
                let name = r.path.file_name().unwrap().to_string_lossy();
                (
                    name.into_owned(),
                    r.checked && r.importable(mode, skip),
                    r.duplicate.is_some(),
                    r.source.as_ref().is_some_and(|s| s.captured.is_some()),
                )
            })
            .collect()
    }
    /// The photos listed in Add mode: (name, checked & importable, already_in_catalog, has_source).
    pub(in crate::app) fn import_add_rows(&mut self) -> Vec<(String, bool, bool, bool)> {
        let d = self.importing();
        let mode = d.settings.mode;
        let skip = d.settings.skip_duplicates;
        (d.rows.iter())
            .map(|r| {
                let name = r.path.file_name().unwrap().to_string_lossy();
                (
                    name.into_owned(),
                    r.checked && r.importable(mode, skip),
                    r.in_catalog.is_some(),
                    r.source.is_some(),
                )
            })
            .collect()
    }
    /// The photos shown with a thumbnail, by name.
    /// The names of the photos listed and not read yet.
    pub(in crate::app) fn import_waiting(&mut self) -> Vec<String> {
        (self.importing().waiting().iter())
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }
    pub(in crate::app) fn import_thumbnails(&mut self) -> Vec<String> {
        let d = self.importing();
        (d.rows.iter())
            .filter(|r| d.textures.contains_key(&r.path))
            .map(|r| r.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }
    pub(in crate::app) fn import_unreadable(&mut self) -> Vec<(PathBuf, String)> {
        self.importing().unreadable.clone()
    }
    /// The engine's Copy request for what is chosen now.
    pub(in crate::app) fn import_request(&mut self) -> Option<ImportRequest> {
        let d = self.importing();
        Some(d.request(&d.inputs()?))
    }
    /// The Copy plan shown for what is chosen now, once it is in.
    pub(in crate::app) fn import_plan(&mut self) -> Option<anyhow::Result<ImportPlan>> {
        let plan = self.importing().current()?.plan.clone();
        Some(plan.map_err(anyhow::Error::msg))
    }
    /// The Add plan shown for what is chosen now, once it is in.
    pub(in crate::app) fn import_add_plan(&mut self) -> Option<anyhow::Result<AddImportPlan>> {
        let plan = self.importing().add_current()?.plan.clone();
        Some(plan.map_err(anyhow::Error::msg))
    }
    pub(in crate::app) fn import_changed(&mut self) -> bool {
        self.importing().changed
    }
    pub(in crate::app) fn import_scanning(&self) -> bool {
        matches!(&self.state, State::Importing(d) if matches!(d.scan, Scan::Reading { .. }))
            || matches!(&self.state, State::Importing(d) if !d.planning.is_empty() || d.add_planning.is_some() || d.has_checked_unscanned())
    }
    /// How many plans are under way.
    pub(in crate::app) fn import_plans_under_way(&mut self) -> usize {
        self.importing().planning.len()
    }
    pub(in crate::app) fn import_generation(&mut self) -> u64 {
        self.importing().generation
    }
}

#[cfg(test)]
impl Editor {
    /// Import, as its button asks for it.
    pub(in crate::app) fn press_import(&mut self) {
        self.run_import();
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    /// A drop-down restyles the `ui` it is drawn in (its height, padding and
    /// widget looks); a field keeps that to its own control, so the
    /// checkboxes and text fields after it in the column keep the default
    /// look.
    #[test]
    fn a_fields_drop_down_leaves_the_column_style_alone() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let palette = crate::app::ui::theme::palette(ui.ctx());
            let before = ui.style().clone();
            field(ui, &palette, "Organize", |ui| {
                widgets::dropdown(ui, "test-drop-down")
                    .selected_text("By date")
                    .show_ui(ui, |_| {});
            });
            assert_eq!(*ui.style(), before);
        });
        output.textures_delta.clear();
    }

    /// Pins key Import Photos layout and Add-mode UI invariants via AccessKit:
    /// the header title and Copy/Add mode switcher share a vertical midpoint,
    /// Add mode hides Destination and File Renaming while keeping File Handling
    /// and Apply During Import, and Import is disabled when every photo is
    /// already in the catalog.
    #[test]
    fn add_mode_header_aligns_and_hides_copy_only_controls() {
        use crate::app::testing::centre;
        use egui::accesskit::Role;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("archive");
        std::fs::create_dir_all(&archive).unwrap();
        let photo = archive.join("root_a.ARW");
        std::fs::write(&photo, b"raw fixture").unwrap();
        let catalog_path = dir.path().join("photos.rawmakase");
        crate::catalog::Catalog::create(&catalog_path)
            .unwrap()
            .add_folder(&archive)
            .unwrap();

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.);
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        let library = crate::app::library::Library::load(&catalog_path, ctx.clone()).unwrap();
        let existing_id = library.session.photos()[0].id;
        e.set_library(library);
        e.onboarding.visible = false;
        e.file_ops.import_settings.mode = ImportMode::Add;
        e.file_ops.import_settings.source = Some(archive);
        e.file_ops.import_settings.subfolders = false;
        e.request_import();
        {
            let State::Importing(d) = &mut e.file_ops.state else {
                panic!("not open");
            };
            d.stop_reads();
            d.scan = Scan::Done;
            d.rows = vec![Row {
                path: photo,
                source: None,
                paired_sidecars: Vec::new(),
                in_catalog: Some(existing_id),
                duplicate: None,
                checked: false,
            }];
        }

        let mut update = None;
        for _ in 0..4 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 820.),
                    )),
                    ..Default::default()
                },
                |ui| e.import_window(ui.ctx()),
            );
            output.textures_delta.clear();
            update = output.platform_output.accesskit_update;
        }
        let tree = update.expect("accesskit tree");
        let find = |label: &str| {
            tree.nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| n.label() == Some(label) || n.value() == Some(label))
                .cloned()
        };
        let title = find("Import Photos").expect("Import Photos title");
        let copy_btn = find("Copy").expect("Copy segment");
        let add_btn = find("Add").expect("Add segment");
        assert!(
            (centre(&title).y - centre(&copy_btn).y).abs() <= 2.5,
            "title y={} vs Copy y={}",
            centre(&title).y,
            centre(&copy_btn).y
        );
        assert!(
            (centre(&copy_btn).y - centre(&add_btn).y).abs() <= 1.0,
            "Copy y={} vs Add y={}",
            centre(&copy_btn).y,
            centre(&add_btn).y
        );
        // Copy-only sections are hidden in Add mode.
        assert!(find("Into Subfolder").is_none());
        assert!(find("Rename Files").is_none());
        // Add-mode sections are present.
        assert!(find("Don't Import Suspected Duplicates").is_some());
        assert!(find("Creator").is_some());
        assert!(find("Keywords").is_some());
        // Every photo is already in catalog -> Import button is disabled.
        let import_btn = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == Role::Button && n.label() == Some("Import"))
            .expect("Import button");
        assert!(import_btn.is_disabled());
    }
}

/// Import Photos while it reads a card and once it has, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): before any photo is
/// read, partway with the photos read so far and their thumbnails, and
/// done with suspected duplicates marked.
#[cfg(test)]
mod shots_tests {
    use super::*;
    use crate::app::ui::shots::shot;

    /// The scan's read of `photo` waiting for 12 s, after an earlier one;
    /// `over` once it was answered.
    fn stall(d: &Importing, photo: &Path, over: bool) {
        let mut reads = lock(&d.reads);
        let now = Instant::now();
        let ago = |s| now - Duration::from_secs(s);
        for (read, from, until) in [("a", 90, 90), ("L1051512.DNG", 80, 26)] {
            let read = photo.with_file_name(read);
            reads.began(&read, ago(from));
            reads.ended(&read, ago(until), true);
        }
        reads.began(photo, ago(12));
        if over {
            reads.ended(photo, now, true);
        }
    }

    /// Only a card is said to be faulty, from a folder on it too, and until
    /// another source is read.
    #[test]
    fn a_card_that_stalled_may_be_faulty_and_another_source_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let (_catalog, mut e, _) = crate::app::testing::editor_with_catalog(&[]).unwrap();
        let ctx = e.context.clone();
        reading(&mut e, &ctx, dir.path(), 5, "faulty");
        let (tx, wake) = (e.core.tx.clone(), e.core.wake.clone());
        let d = e.file_ops.importing();
        let warning = d.card_warning().unwrap();
        assert!(
            warning.starts_with(
                "This card stopped answering 2 times, for up to 54 s at or near L1051512.DNG."
            ),
            "{warning}"
        );
        d.settings.source = Some(dir.path().join("DCIM/105LEICA"));
        assert!(d.card_warning().is_some());
        d.settings.source = Some(dir.path().join("photos"));
        assert_eq!(d.card_warning(), None);
        // The card itself, chosen as a folder.
        d.settings.source = Some(dir.path().to_path_buf());
        assert!(d.card_warning().is_some());
        d.settings.source = Some(dir.path().join("DCIM"));
        d.rescan(&tx, &wake);
        assert_eq!(d.card_warning(), None);
    }

    /// What `progress` and the first `shown` of twelve photos (the last
    /// two suspected duplicates, once `done`) put on screen.
    fn reading(e: &mut Editor, ctx: &egui::Context, dir: &Path, shown: usize, state: &str) {
        let done = matches!(state, "done" | "faulty");
        let card = dir.join("DCIM/105LEICA");
        std::fs::create_dir_all(&card).unwrap();
        let photos = dir.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        std::fs::write(photos.join("home.DNG"), b"fixture").unwrap();
        let catalog = dir.join("photos.rawmakase");
        crate::catalog::Catalog::create(&catalog)
            .unwrap()
            .add_folder(&photos)
            .unwrap();
        let library = crate::app::library::Library::load(&catalog, ctx.clone()).unwrap();
        e.set_library(library);
        e.onboarding.visible = false;
        e.file_ops.import_settings.source = Some(dir.join("DCIM"));
        e.request_import();
        let State::Importing(d) = &mut e.file_ops.state else {
            panic!("not open");
        };
        let progress = scan::Progress::default();
        if state != "looking" {
            let names = (0..12).map(|i| card.join(format!("L10515{:02}.DNG", 11 + i)));
            let _ = progress.listed.set(names.collect());
        }
        progress.read.store(shown, Ordering::Relaxed);
        d.scan = match done {
            true => Scan::Done,
            false => Scan::Reading {
                cancel: Arc::new(AtomicBool::new(false)),
                progress,
                pace: Pace {
                    read: shown,
                    since: match state {
                        "stalled" => Instant::now() - Duration::from_secs(12),
                        _ => Instant::now(),
                    },
                },
            },
        };
        d.answered = shown;
        if matches!(state, "stalled" | "faulty") {
            d.drives = Some(vec![Drive {
                name: "LEICA Q2".into(),
                mount: dir.to_path_buf(),
                card: Some(dir.join("DCIM")),
            }]);
            stall(d, &card.join("L1051516.DNG"), state == "faulty");
        }
        for i in 0..shown {
            let path = card.join(format!("L10515{:02}.DNG", 11 + i));
            std::fs::write(&path, b"a card's photo").unwrap();
            let file = file_ops::scan_file(&path).unwrap();
            let captured = Some(format!("2026-11-09T22:{:02}:00.000", 10 + i));
            d.rows.push(Row {
                path: path.clone(),
                source: Some(ImportSource {
                    file,
                    companions: Vec::new(),
                    sidecars: Vec::new(),
                    captured: captured.clone(),
                    modified: captured.clone(),
                    fields: crate::export_settings::NameFields {
                        captured,
                        ..Default::default()
                    },
                }),
                paired_sidecars: Vec::new(),
                in_catalog: None,
                duplicate: (done && i >= 10).then_some(Duplicate::InCatalog),
                checked: true,
            });
            // A thumbnail in the card's shape, lighter by its place.
            let shade = 60 + (i as u8) * 12;
            let image =
                egui::ColorImage::new([240, 160], vec![egui::Color32::from_gray(shade); 240 * 160]);
            let texture =
                ctx.load_texture(format!("shot-{i}"), image, egui::TextureOptions::LINEAR);
            d.textures.insert(path, texture);
        }
    }

    #[test]
    fn shots_of_import_photos_reading_a_card() {
        if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
            return;
        }
        for (name, shown, state) in [
            ("import-looking", 0, "looking"),
            ("import-reading-none-yet", 0, "reading"),
            ("import-reading-partway", 5, "reading"),
            ("import-reading-no-answer", 5, "stalled"),
            ("import-read", 12, "done"),
            ("import-read-faulty-card", 12, "faulty"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().to_path_buf();
            shot(
                name,
                egui::Vec2::new(1200., 820.),
                move |e, ctx| reading(e, ctx, &path, shown, state),
                |e, ctx| e.import_window(ctx),
            );
        }
    }

    fn setup_add_shot(e: &mut Editor, ctx: &egui::Context, dir: &Path, kind: &str) {
        let archive = dir.join("NAS_Archive");
        std::fs::create_dir_all(&archive).unwrap();
        let photos = dir.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        std::fs::write(photos.join("home.DNG"), b"fixture").unwrap();
        let catalog = dir.join("Photos.rawmakase");
        crate::catalog::Catalog::create(&catalog)
            .unwrap()
            .add_folder(&photos)
            .unwrap();
        let library = crate::app::library::Library::load(&catalog, ctx.clone()).unwrap();
        e.set_library(library);
        e.onboarding.visible = false;
        e.file_ops.import_settings.mode = ImportMode::Add;
        e.file_ops.import_settings.subfolders = false;
        e.file_ops.import_settings.source = (kind != "empty").then(|| archive.clone());
        e.request_import();
        let State::Importing(d) = &mut e.file_ops.state else {
            panic!("not open");
        };
        d.stop_reads();
        if kind == "empty" {
            d.scan = Scan::None;
            return;
        }
        d.scan = Scan::Done;
        let files = [
            "DSC04101.ARW",
            "DSC04102.ARW",
            "DSC04103.ARW",
            "DSC04104.ARW",
            "DSC04105.ARW",
            "DSC04106.ARW",
        ];
        for (i, fname) in files.iter().enumerate() {
            let p = archive.join(fname);
            std::fs::write(&p, b"fixture raw payload").unwrap();
            let file = file_ops::scan_file(&p).unwrap();
            let checked = match kind {
                "file-manager" => i == 0,
                "all-in-catalog" => false,
                _ => i < 4,
            };
            let in_catalog = match kind {
                "all-in-catalog" => Some(PhotoId(i as i64 + 1)),
                "file-manager" => (i == 5).then_some(PhotoId(99)),
                _ => (i == 4).then_some(PhotoId(50)),
            };
            let duplicate = (kind == "typical" && i == 5).then_some(Duplicate::InCatalog);
            let scanned = kind != "file-manager" || i == 0;
            d.rows.push(Row {
                path: p.clone(),
                source: scanned.then(|| ImportSource {
                    file,
                    companions: Vec::new(),
                    sidecars: Vec::new(),
                    captured: Some(format!("2026-11-09T18:{:02}:00.000", 10 + i)),
                    modified: Some(format!("2026-11-09T18:{:02}:00.000", 10 + i)),
                    fields: Default::default(),
                }),
                paired_sidecars: Vec::new(),
                in_catalog,
                duplicate,
                checked: checked && in_catalog.is_none(),
            });
            if scanned {
                let shade = 75 + (i as u8) * 16;
                let image = egui::ColorImage::new(
                    [240, 160],
                    vec![egui::Color32::from_gray(shade); 240 * 160],
                );
                let texture =
                    ctx.load_texture(format!("add-shot-{i}"), image, egui::TextureOptions::LINEAR);
                d.textures.insert(p, texture);
            }
        }
        if kind == "typical" {
            d.settings.creator = "Jane Doe".into();
            d.settings.copyright = "© 2026 Jane Doe".into();
            d.settings.keywords = "Archive, Places > Kyoto".into();
        }
        if kind == "error" {
            d.settings.keywords = "Places > ".into();
            return;
        }
        if let Some(inputs) = d.add_inputs() {
            let plan = AddImportPlan {
                photos: inputs
                    .checked
                    .iter()
                    .map(|&idx| crate::catalog::PlannedAddPhoto {
                        source: d.rows[idx].path.clone(),
                        will_add: true,
                        already_in_catalog: false,
                        duplicate: None,
                        skipped: None,
                    })
                    .collect(),
                refused: None,
                ambiguous: None,
                new_roots: vec![archive],
            };
            d.add_planned = Some(AddPlanned {
                inputs,
                plan: Ok(plan),
                again: None,
            });
        }
    }

    #[test]
    fn shots_of_import_photos_add_mode() {
        if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
            return;
        }
        for (name, kind) in [
            ("import-add-empty", "empty"),
            ("import-add-typical", "typical"),
            ("import-add-from-file-manager", "file-manager"),
            ("import-add-all-in-catalog", "all-in-catalog"),
            ("import-add-error", "error"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().to_path_buf();
            shot(
                name,
                egui::Vec2::new(1200., 820.),
                move |e, ctx| setup_add_shot(e, ctx, &path, kind),
                |e, ctx| e.import_window(ctx),
            );
        }
    }
}

#[cfg(test)]
mod pace_tests {
    use super::*;

    #[test]
    fn a_scan_is_stalled_only_after_a_while_without_another_photo() {
        let mut pace = Pace::new();
        assert_eq!(pace.stalled(0), None);
        pace.since = Instant::now() - NO_ANSWER * 3;
        let waited = pace.stalled(0).expect("no photo was read for long");
        assert_eq!(waited.as_secs(), NO_ANSWER.as_secs() * 3);
        assert_eq!(pace.stalled(1), None, "it went on");
        assert_eq!(pace.stalled(1), None, "and has only just read one");
    }
}
