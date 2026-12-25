//! Exporting several photos at once, each with its own edit, as Lightroom's Export
//! does with more than one photo selected.
//!
//! A batch is taken when Export is pressed: every photo's edit and metadata as the
//! catalog has them then ([`BatchPhoto`]), and no image. [`plan`] decides where
//! each file goes before anything renders; [`run`] then works out, renders and
//! writes the photos, a few at once on a computer with the CPUs for it
//! ([`Lanes`]), so a batch of any size holds only those photos' images.
use super::{Replace, assemble::Values, job};
use crate::export_settings::{Existing, ExportSettings, NameFields};
use crate::{
    edits::{self, EditRecord, Origin, PhotoRecord},
    model::recipe::Recipe,
    photo::Opened,
    raw_defaults::DevelopDefaults,
};
use anyhow::{Context, Result, bail};
use rawmakase_cancel::Cancel;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

/// One photo of a batch, as it was when Export was pressed.
#[derive(Clone, Debug)]
pub struct BatchPhoto {
    pub source: PathBuf,
    /// How the photo is named in a report: its file name, and a virtual copy's
    /// name after it.
    pub name: String,
    pub edit: Edit,
    pub values: Values,
    /// What its name is made from, as read when Export was chosen: the
    /// Export dialog's Example was made from the same.
    pub naming: NameFields,
    /// Its place among the photos chosen, and how many were chosen, for the
    /// sequence numbers: a photo left out keeps its number. `None` numbers it by
    /// its place in the batch.
    pub place: Option<(usize, usize)>,
    /// What the catalog knows of it beyond `values`; `None` for a photo
    /// outside the catalog, whose `values` are empty.
    pub catalog: Option<CatalogFacts>,
    /// Paired non-XMP sidecar files on disk (for example a paired camera JPEG)
    /// that must never be overwritten by `Destination::SameFolder` +
    /// `Existing::Overwrite`.
    pub sidecars: Vec<PathBuf>,
}

/// What the catalog knows of a batch photo beyond its [`Values`] (its
/// title, caption, keywords, rating and label).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogFacts {
    /// Its UUID: `None` until the catalog's next open for a photo an older
    /// release added while this one had it open.
    pub uuid: Option<rawmakase_model::ids::PhotoUuid>,
}

/// The edit a photo is exported with.
#[derive(Clone, Debug)]
pub enum Edit {
    /// As the catalog stores it, worked out when the photo's turn comes, as
    /// Develop would open it (`crate::edits`).
    Catalog(EditRecord),
    /// The open photo's edit as shown; `unsaved` when saving it failed. `file` is
    /// the photo's file when Export was pressed: a file replaced since is not
    /// exported with an edit made for another.
    Shown {
        recipe: Box<Recipe>,
        unsaved: bool,
        file: Option<crate::storage::Identity>,
    },
}

impl BatchPhoto {
    /// A photo of the batch from its catalog record and UUID, named from
    /// `naming`.
    pub fn from_record(
        record: PhotoRecord,
        uuid: Option<rawmakase_model::ids::PhotoUuid>,
        source: PathBuf,
        name: String,
        naming: NameFields,
    ) -> Self {
        Self {
            source,
            name,
            naming,
            place: None,
            catalog: Some(CatalogFacts { uuid }),
            sidecars: Vec::new(),
            edit: Edit::Catalog(record.edit),
            values: Values {
                descriptive: record.descriptive,
                keywords: record
                    .keywords
                    .into_iter()
                    .map(|k| crate::xmp::write::KeywordPath {
                        path: k.path,
                        exported: k.exported,
                    })
                    .collect(),
                rating: record.rating,
                label: record.label,
                // The caller's to give, as Remove Person Info says.
                faces: Vec::new(),
            },
        }
    }
}

/// How one photo's file is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    /// A name nothing had when the batch was planned.
    Create,
    /// Over a file that was there, as asked.
    Overwrite,
    /// Not at all: a file was there, and the answer was Skip.
    Skip,
}

/// Where one photo goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub target: PathBuf,
    pub write: Write,
    /// What its name has to say, such as a missing capture date.
    pub notes: Vec<String>,
    /// The name its settings give, before any "-2": what a name found taken while
    /// the batch runs is numbered from, so it becomes "a-3", not "a-2-2".
    base: PathBuf,
}

/// Where every photo of a batch goes, decided before anything renders.
#[derive(Clone, Debug)]
pub struct Plan {
    /// One for each photo, in order.
    pub entries: Vec<Planned>,
    /// What a file that appears while the batch runs gets: the answer the batch
    /// was given, or Skip when Ask had nothing to ask about.
    pub late: Existing,
    reserved: Reservations,
}

/// Why a batch could not be planned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unplanned {
    /// "Specific folder" with no folder chosen.
    NoFolder,
    /// Ask what to do: these files exist. Plan again with the answer.
    Conflicts(Vec<PathBuf>),
    /// The settings can't be exported as they are (the reason): a color space the
    /// format can't hold, or one only a later release knows.
    Settings(String),
}
impl std::fmt::Display for Unplanned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unplanned::NoFolder => f.write_str("Choose a folder to export to"),
            Unplanned::Conflicts(files) => write!(f, "{} files already exist", files.len()),
            Unplanned::Settings(reason) => f.write_str(reason),
        }
    }
}

/// The names taken in each destination folder, compared without case, so the
/// names chosen work on any volume. Conservative on a case-sensitive one, where it
/// can rename a file that did not need it.
#[derive(Clone, Debug, Default)]
struct Reservations {
    /// Names already in each folder when the batch was planned, folded, with the
    /// files' own names: more than one on a case-sensitive volume.
    on_disk: HashMap<PathBuf, HashMap<String, Vec<OsString>>>,
    /// Names given to earlier batches still queued, not yet on disk, by
    /// [`folder_key`]: a batch planned now can't see their files.
    queued: HashMap<String, HashMap<String, Vec<OsString>>>,
    /// Names given to the batch's own files.
    batch: HashMap<PathBuf, HashSet<String>>,
}
fn fold(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

/// A key that is the same for two spellings of one folder: symlinks, `.` and
/// `..` resolved through the nearest folder that exists, a relative path from
/// the working folder, and case and accent forms folded ([`fold_folder`]). Folding is conservative on a
/// case-sensitive volume, where `Web` and `web` are two folders: callers use it
/// only to keep exports apart, never as proof that a file exists.
pub fn folder_key(dir: &Path) -> String {
    use std::path::Component;
    let lexical = || {
        let mut out = PathBuf::new();
        for comp in dir.components() {
            match comp {
                Component::CurDir => {}
                Component::ParentDir if out.pop() => {}
                other => out.push(other.as_os_str()),
            }
        }
        fold_folder(&out)
    };
    // The nearest folder that exists, canonical, and the parts after it.
    let mut tail = Vec::new();
    let mut cur = dir;
    let base = loop {
        if let Ok(canon) = std::fs::canonicalize(cur) {
            break canon;
        }
        match cur.components().next_back() {
            Some(part @ (Component::Normal(_) | Component::ParentDir)) => tail.push(part),
            Some(Component::CurDir) => {}
            Some(Component::RootDir | Component::Prefix(_)) | None => return lexical(),
        }
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cur = parent,
            // A bare relative path, `out`, is the working folder's, as `./out` is.
            Some(_) => match std::fs::canonicalize(".") {
                Ok(cwd) => break cwd,
                Err(_) => return lexical(),
            },
            None => return lexical(),
        }
    };
    let mut out = base;
    for part in tail.into_iter().rev() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            part => {
                out.push(part.as_os_str());
                // `..` can lead back to a folder that exists, or a symlink.
                if let Ok(canon) = std::fs::canonicalize(&out) {
                    out = canon;
                }
            }
        }
    }
    fold_folder(&out)
}

/// `path` as [`folder_key`] compares it: composed (a volume can store either
/// form of an accent), then upper- and lower-cased, so every letter's cases
/// meet (`Σ`, `σ` and `ς`; lower-casing alone leaves `ς` apart). Folds more
/// than any volume does, which is the safe side for keeping exports apart.
fn fold_folder(path: &Path) -> String {
    use unicode_normalization::UnicodeNormalization;
    let composed: String = path.to_string_lossy().nfc().collect();
    composed.to_uppercase().to_lowercase()
}

impl Reservations {
    fn folder(&mut self, dir: &Path) -> &HashMap<String, Vec<OsString>> {
        self.on_disk.entry(dir.to_path_buf()).or_insert_with(|| {
            let mut names: HashMap<String, Vec<OsString>> = HashMap::new();
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                names
                    .entry(fold(&entry.file_name()))
                    .or_default()
                    .push(entry.file_name());
            }
            names
        })
    }
    /// The file already on disk in `path`'s folder under its name, as it is
    /// spelled there: the exact name when there is one, else the name in other case.
    fn existing_on_disk(&mut self, path: &Path) -> Option<PathBuf> {
        let name = path.file_name().unwrap_or_default();
        let dir = crate::storage::parent_dir(path);
        let found = self.folder(dir).get(&fold(name))?;
        let spelled = found.iter().find(|n| *n == name).or(found.first())?;
        Some(dir.join(spelled))
    }
    /// A name given to an earlier queued batch in `path`'s folder.
    fn existing_queued(&self, path: &Path) -> Option<PathBuf> {
        if self.queued.is_empty() {
            return None;
        }
        let name = path.file_name().unwrap_or_default();
        let dir = crate::storage::parent_dir(path);
        let found = self.queued.get(&folder_key(dir))?.get(&fold(name))?;
        let spelled = found.iter().find(|n| *n == name).or(found.first())?;
        Some(dir.join(spelled))
    }
    /// The file on disk, or given to an earlier queued batch, in `path`'s
    /// folder under its name.
    fn existing(&mut self, path: &Path) -> Option<PathBuf> {
        self.existing_on_disk(path)
            .or_else(|| self.existing_queued(path))
    }
    fn on_disk(&mut self, path: &Path) -> bool {
        self.existing(path).is_some()
    }
    fn add_queued(&mut self, path: &Path) {
        let name = path.file_name().unwrap_or_default();
        let dir = crate::storage::parent_dir(path);
        self.queued
            .entry(folder_key(dir))
            .or_default()
            .entry(fold(name))
            .or_default()
            .push(name.to_os_string());
    }
    fn in_batch(&self, path: &Path) -> bool {
        let name = fold(path.file_name().unwrap_or_default());
        self.batch
            .get(crate::storage::parent_dir(path))
            .is_some_and(|names| names.contains(&name))
    }
    fn reserve(&mut self, path: &Path) {
        let name = fold(path.file_name().unwrap_or_default());
        self.batch
            .entry(crate::storage::parent_dir(path).to_path_buf())
            .or_default()
            .insert(name);
    }
    /// A file found while the batch runs: no later photo takes its name.
    fn found(&mut self, path: &Path) {
        let name = path.file_name().unwrap_or_default();
        let dir = crate::storage::parent_dir(path).to_path_buf();
        self.folder(&dir);
        self.on_disk
            .entry(dir)
            .or_default()
            .entry(fold(name))
            .or_default()
            .push(name.to_os_string());
    }
    /// The first of `path`, "name-2", "name-3"… that is neither in the folder nor
    /// the batch's, reserved for the batch.
    fn unique(&mut self, path: &Path) -> PathBuf {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let extension = path.extension().map(|e| e.to_string_lossy());
        let named = |n: usize| {
            let mut name = OsString::from(if n == 1 {
                stem.to_string()
            } else {
                format!("{stem}-{n}")
            });
            if let Some(extension) = &extension {
                name.push(format!(".{extension}"));
            }
            path.with_file_name(name)
        };
        let free = (1..)
            .map(named)
            .find(|p| !self.in_batch(p) && !self.on_disk(p))
            .expect("an unused name");
        self.reserve(&free);
        free
    }
}

/// Where each of `photos` goes with `settings`. With Ask, files that already exist
/// are returned for the question unless `answer` is given; the answer applies to
/// all of them. A later photo never replaces an earlier one's file: it gets the
/// next unique name, as Use Unique Names does.
pub fn plan(
    photos: &[BatchPhoto],
    settings: &ExportSettings,
    places: &crate::export_settings::UserFolders,
    answer: Option<Existing>,
) -> Result<Plan, Unplanned> {
    plan_with_queued(photos, settings, places, answer, &[])
}

/// Like [`plan`], also treating `queued` output paths already assigned to
/// in-flight exports as existing so [`Existing::Ask`] prompts instead of
/// silently skipping when two queued exports target the same filename.
pub fn plan_with_queued(
    photos: &[BatchPhoto],
    settings: &ExportSettings,
    places: &crate::export_settings::UserFolders,
    answer: Option<Existing>,
    queued: &[PathBuf],
) -> Result<Plan, Unplanned> {
    // Nothing is planned, asked or rendered for settings no photo could export with.
    settings
        .check_output()
        .map_err(|e| Unplanned::Settings(format!("{e:#}")))?;
    // Numbered in the order the photos were chosen, so a photo that fails or is
    // skipped keeps its number and the others theirs.
    let total = photos.len();
    let (targets, notes): (Vec<PathBuf>, Vec<Vec<String>>) = photos
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let (index, total) = p.place.unwrap_or((index, total));
            settings.target_for(
                &p.source,
                &crate::export_settings::NameContext {
                    index,
                    total,
                    fields: &p.naming,
                },
                places,
            )
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(Unplanned::NoFolder)?
        .into_iter()
        .unzip();
    let mut reserved = Reservations::default();
    for path in queued {
        reserved.add_queued(path);
    }
    // Only asked about when nothing has answered yet; listed in the photos'
    // order, each once.
    let mut conflicts: Vec<PathBuf> = Vec::new();
    if settings.existing == Existing::Ask && answer.is_none_or(|a| a == Existing::Ask) {
        let mut listed = HashSet::new();
        for target in &targets {
            if let Some(existing) = reserved.existing(target)
                && listed.insert(existing.clone())
            {
                conflicts.push(existing);
            }
        }
    }
    let choice = match (settings.existing, answer) {
        (Existing::Ask, Some(answer)) if answer != Existing::Ask => answer,
        (Existing::Ask, _) if !conflicts.is_empty() => return Err(Unplanned::Conflicts(conflicts)),
        // Nothing to ask about: a file that appears later has no answer, so it is
        // not replaced.
        (Existing::Ask, _) => Existing::Skip,
        (existing, _) => existing,
    };
    let entries = targets
        .into_iter()
        .zip(notes)
        .map(|(target, notes)| {
            let base = target.clone();
            if reserved.in_batch(&target) {
                let target = reserved.unique(&target);
                return Planned {
                    target,
                    write: Write::Create,
                    notes,
                    base,
                };
            }
            if !reserved.on_disk(&target) {
                reserved.reserve(&target);
                return Planned {
                    target,
                    write: Write::Create,
                    notes,
                    base,
                };
            }
            match choice {
                // The file that is there, as it is spelled: not a second one beside
                // it in other case.
                // A name only queued for an earlier batch keeps this one's
                // spelling: on a case-sensitive volume it may be another folder's.
                Existing::Overwrite => {
                    let target = reserved.existing_on_disk(&target).unwrap_or(target);
                    reserved.reserve(&target);
                    Planned {
                        target,
                        write: Write::Overwrite,
                        notes,
                        base,
                    }
                }
                Existing::Unique => Planned {
                    target: reserved.unique(&target),
                    write: Write::Create,
                    notes,
                    base,
                },
                Existing::Skip | Existing::Ask => {
                    // When the conflict is only a target assigned to an earlier
                    // queued batch (not yet on disk), defer the skip to write
                    // time (`Write::Create` with `late = Existing::Skip`) so
                    // removing or cancelling the earlier batch still writes it.
                    let write = if reserved.existing_on_disk(&target).is_some() {
                        Write::Skip
                    } else {
                        reserved.reserve(&target);
                        Write::Create
                    };
                    Planned {
                        target,
                        write,
                        notes,
                        base,
                    }
                }
            }
        })
        .collect();
    Ok(Plan {
        entries,
        late: choice,
        reserved,
    })
}

/// What happened to one photo.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Written to `path`, with what the export has to say besides, and the
    /// file's width and height in pixels.
    Exported {
        path: PathBuf,
        notes: Vec<String>,
        size: (u32, u32),
    },
    Skipped(String),
    Failed(String),
    /// Stopped part-way by Cancel: nothing written.
    Cancelled,
    /// Cancelled before its turn.
    NotStarted,
}

/// A batch ready to run: its photos, where each goes, and the settings it shares.
/// Callback that resolves a photo's recipe into engine-ready extension filters.
#[derive(Clone)]
pub struct FilterResolver(
    pub Arc<dyn Fn(&Recipe) -> crate::develop::filters::ResolvedFilters + Send + Sync>,
);

impl std::fmt::Debug for FilterResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FilterResolver(..)")
    }
}

#[derive(Clone, Debug)]
pub struct Batch {
    pub photos: Vec<BatchPhoto>,
    pub plan: Plan,
    pub settings: ExportSettings,
    /// What a photo without an edit starts from, as when it is opened.
    pub defaults: Arc<DevelopDefaults>,
    /// The watermark chosen in the Export dialog.
    pub watermark: Option<crate::watermark::Watermark>,
    /// The saved watermarks a graphic one's image is read from.
    pub watermarks: crate::watermark::Watermarks,
    /// The demosaic each photo is decoded with.
    pub demosaic: crate::camera_data::Demosaic,
    /// Where each full-size decode is looked up first.
    pub cache: crate::decode_cache::DecodeCache,
    /// The imported lens profiles each photo is opened with.
    pub lenses: crate::photo::LensProfiles,
    /// The camera profiles a photo's stored edit resolves among.
    pub profiles: crate::camera_profiles::ProfileLibrary,
    /// Camera Look's fit cache, which a photo without color data is fitted
    /// through.
    pub fits: rawmakase_decode::camera_look::cache::FitCache,
    /// Where AI Denoise sources come from.
    pub ai: crate::ai_denoise::AiService,
    /// Where 2× AI Upscale bases come from.
    pub ai_upscale: rawmakase_decode::ai::upscale::UpscaleService,
    /// Where the program records the temporary files the batch writes, to
    /// delete those left as it ends.
    pub in_flight: super::InFlight,
    /// Optional resolver for extension filters attached to each photo's recipe.
    pub filter_resolver: Option<FilterResolver>,
}

/// How far a batch is: `done` photos of `total`, and how far the current one is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub fraction: f32,
}

/// Exports `batch` on `lanes`, reporting progress, and returns each photo's
/// outcome, in the photos' order. Each lane exports one photo at a time, taking
/// the next photo not started, on its own pool of threads at background
/// priority; a batch of fewer photos than lanes shares out the idle lanes'
/// threads. A [`Gate`] admits each photo's memory before its decode; a JPEG,
/// PNG or TIFF is read whole before that, so up to one such image per lane is
/// not counted. Cancel stops between
/// stages: a cancel observed before a file is committed discards it; a commit
/// already under way may finish, and that photo counts as exported.
///
/// Call it from a thread outside Rayon's pools. A Rayon thread waiting for its
/// lane's photo would take other jobs meanwhile.
pub fn run(
    batch: &Batch,
    lanes: Lanes,
    cancel: Cancel<'_>,
    progress: impl Fn(Progress) + Sync,
) -> Vec<Outcome> {
    run_each(batch, lanes, cancel, progress, |_, _| {})
}

/// [`run`], rendering SDR outputs through `backend` (shared across all lanes of the
/// batch so one compute device and pipeline cache serve every photo).
pub fn run_with_backend(
    batch: &Batch,
    lanes: Lanes,
    backend: &crate::develop::ExportBackend,
    cancel: Cancel<'_>,
    progress: impl Fn(Progress) + Sync,
) -> Vec<Outcome> {
    run_each_with_backend(batch, lanes, backend, cancel, progress, |_, _| {})
}

/// [`run`], also telling `each` every photo's outcome as soon as it has one,
/// with the photo's index: an exported file is in place by then. Photos run
/// side by side, so they come in the order they finish, from the lanes'
/// threads, and every one comes before `run_each` returns.
pub fn run_each(
    batch: &Batch,
    lanes: Lanes,
    cancel: Cancel<'_>,
    progress: impl Fn(Progress) + Sync,
    each: impl Fn(usize, &Outcome) + Sync,
) -> Vec<Outcome> {
    run_each_with_backend(
        batch,
        lanes,
        &crate::develop::ExportBackend::cpu_only(),
        cancel,
        progress,
        each,
    )
}

/// [`run_each`], rendering SDR outputs through `backend`.
pub fn run_each_with_backend(
    batch: &Batch,
    lanes: Lanes,
    backend: &crate::develop::ExportBackend,
    cancel: Cancel<'_>,
    progress: impl Fn(Progress) + Sync,
    each: impl Fn(usize, &Outcome) + Sync,
) -> Vec<Outcome> {
    let total = batch.photos.len();
    // A preset's image or font, read once: every photo gets the same watermark,
    // however long the batch runs. The Simple Copyright Watermark takes each
    // photo's own copyright, so it is made photo by photo.
    let preset = match &batch.watermark {
        Some(w) if w.name != crate::watermark::SIMPLE_COPYRIGHT => {
            Some(w.ready(&batch.watermarks).map_err(|e| format!("{e:#}")))
        }
        _ => None,
    };
    let shared = Shared {
        batch,
        backend,
        preset: preset.as_ref(),
        profiles: ProfileCache::default(),
        reserved: Mutex::new(batch.plan.reserved.clone()),
        sources: Originals::new(&batch.photos),
        gate: Gate::new(lanes.memory),
        cancel,
    };
    let tracker = Tracker::new(total, &progress);
    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(vec![None; total]);
    let under_way = lanes.photos.min(total);
    let threads = lanes.threads_for(under_way);
    let lane = || {
        // If the pool can't be built, the lane's photos run on the shared pool,
        // as exports did before they had pools of their own.
        let pool = crate::raw::background_pool(threads, "export").ok();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= total {
                break;
            }
            let outcome = if cancel.is_cancelled() {
                Outcome::NotStarted
            } else {
                let photo = || one(&shared, index, &tracker);
                match &pool {
                    Some(pool) => pool.install(photo),
                    None => photo(),
                }
            };
            each(index, &outcome);
            outcomes.lock().unwrap_or_else(PoisonError::into_inner)[index] = Some(outcome);
        }
    };
    std::thread::scope(|scope| {
        let lane = &lane;
        // A lane that can't be started leaves the others the photos.
        for _ in 1..under_way {
            let _ = std::thread::Builder::new()
                .name("export-lane".into())
                .spawn_scoped(scope, lane);
        }
        lane();
    });
    progress(Progress {
        done: total,
        total,
        fraction: 0.,
    });
    outcomes
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .map(|o| o.unwrap_or(Outcome::NotStarted))
        .collect()
}

/// What every photo of a running batch shares.
struct Shared<'a> {
    batch: &'a Batch,
    backend: &'a crate::develop::ExportBackend,
    preset: Option<&'a Result<crate::watermark::Ready, String>>,
    /// Installed camera profiles snapshotted per camera identity for the duration of
    /// this batch so lanes do not re-walk the profile library directories for every
    /// photo from the same camera.
    profiles: ProfileCache,
    /// The names taken, for a name chosen while the batch runs.
    reserved: Mutex<Reservations>,
    /// The batch's originals, resolved when the first file is replaced: no
    /// export replaces one.
    sources: Originals<'a>,
    gate: Gate,
    cancel: Cancel<'a>,
}

/// Every [`crate::camera_data::Metadata`] field inspected by
/// `ProfileLibrary::installed` for a RAW without an embedded DCP.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ProfileCacheKey {
    make: String,
    model: String,
    adobe_names: Vec<String>,
    lens_model: String,
    focal_35mm_bits: u32,
    cam_xyz_bits: [[u32; 3]; 3],
    dng_matrix_profile_signature: Option<String>,
}

impl ProfileCacheKey {
    fn of(m: &crate::camera_data::Metadata) -> Option<Self> {
        if m.is_rendered() || m.embedded_dcp.is_some() {
            return None;
        }
        let canon = |v: f32| {
            if v.is_nan() {
                f32::NAN.to_bits()
            } else if v == 0. {
                0.0f32.to_bits()
            } else {
                v.to_bits()
            }
        };
        Some(Self {
            make: m.make.clone(),
            model: m.model.clone(),
            adobe_names: m.adobe_names.clone(),
            lens_model: m.lens_model.clone(),
            focal_35mm_bits: canon(m.focal_35mm),
            cam_xyz_bits: m.cam_xyz.map(|row| row.map(canon)),
            dng_matrix_profile_signature: m.dng_matrix_profile_signature.clone(),
        })
    }
}

type ProfileList = Vec<Arc<crate::camera_profiles::CameraProfile>>;
type ProfileSlot = Arc<OnceLock<ProfileList>>;

/// Batch-scoped snapshot of installed camera profiles, keyed by [`ProfileCacheKey`].
/// Each distinct camera walks the profile directories at most once per batch even when
/// multiple export lanes start on photos from the same camera simultaneously.
#[derive(Default)]
struct ProfileCache {
    by_camera: Mutex<HashMap<ProfileCacheKey, ProfileSlot>>,
}

impl ProfileCache {
    /// The profiles of `library` installed for the camera of `m`.
    fn installed(
        &self,
        library: &crate::camera_profiles::ProfileLibrary,
        m: &crate::camera_data::Metadata,
    ) -> ProfileList {
        let Some(key) = ProfileCacheKey::of(m) else {
            return library.installed(m).0;
        };
        let slot = {
            let mut map = self
                .by_camera
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            map.entry(key)
                .or_insert_with(|| Arc::new(OnceLock::new()))
                .clone()
        };
        slot.get_or_init(|| library.installed(m).0).clone()
    }
}

/// Exports the batch's photo at `index`.
fn one(shared: &Shared<'_>, index: usize, tracker: &Tracker<'_, impl Fn(Progress)>) -> Outcome {
    let batch = shared.batch;
    let (photo, planned) = (&batch.photos[index], &batch.plan.entries[index]);
    tracker.start(index);
    let outcome = match planned.write {
        Write::Skip => Outcome::Skipped("a file with its name already exists".into()),
        // A panic fails its own photo; the others keep their outcomes.
        _ => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match shared.preset {
            Some(Err(reason)) => Outcome::Failed(reason.clone()),
            preset => {
                let preset = preset.and_then(|p| p.as_ref().ok());
                export(shared, photo, planned, preset, &|f| tracker.set(index, f))
            }
        }))
        .unwrap_or_else(|_| Outcome::Failed("the export failed unexpectedly".into())),
    };
    tracker.end(index);
    outcome
}

/// A batch's [`Progress`] from its photos under way: `done` counts the photos
/// finished, whatever their outcome, and `fraction` adds up how far each photo
/// under way is.
struct Tracker<'a, F> {
    total: usize,
    progress: &'a F,
    /// The photos finished, and how far each one under way is, by index.
    state: Mutex<(usize, Vec<(usize, f32)>)>,
}
impl<'a, F: Fn(Progress)> Tracker<'a, F> {
    fn new(total: usize, progress: &'a F) -> Self {
        Self {
            total,
            progress,
            state: Mutex::new((0, Vec::new())),
        }
    }
    fn start(&self, index: usize) {
        self.update(|(_, under_way)| under_way.push((index, 0.)));
    }
    fn set(&self, index: usize, fraction: f32) {
        self.update(|(_, under_way)| {
            if let Some(photo) = under_way.iter_mut().find(|(i, _)| *i == index) {
                photo.1 = fraction;
            }
        });
    }
    /// Counts the photo at `index` as done.
    fn end(&self, index: usize) {
        self.update(|(done, under_way)| {
            under_way.retain(|(i, _)| *i != index);
            *done += 1;
        });
    }
    /// Changes the state and reports it under the same lock, so a report never
    /// follows a newer one.
    fn update(&self, change: impl FnOnce(&mut (usize, Vec<(usize, f32)>))) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut state);
        (self.progress)(Progress {
            done: state.0,
            total: self.total,
            fraction: state.1.iter().map(|(_, f)| f).sum(),
        });
    }
}

/// Why a photo stopped, kept apart from failures until the end.
enum Stop {
    Cancelled,
    Skipped(String),
    Failed(anyhow::Error),
}
impl From<anyhow::Error> for Stop {
    fn from(e: anyhow::Error) -> Self {
        Stop::Failed(e)
    }
}

/// A photo's file once written: where, its notes and its width and height.
type Written = (PathBuf, Vec<String>, (u32, u32));

fn export(
    shared: &Shared<'_>,
    photo: &BatchPhoto,
    planned: &Planned,
    preset: Option<&crate::watermark::Ready>,
    progress: &impl Fn(f32),
) -> Outcome {
    let (batch, cancel) = (shared.batch, shared.cancel);
    let result = (|| -> Result<Written, Stop> {
        // The photo's memory stays counted until its file is in place.
        let target_format = crate::export_settings::Format::from_path(&planned.target)
            .unwrap_or(batch.settings.format);
        let (prepared, mut notes, _admitted) =
            render(shared, photo, target_format, preset, progress)?;
        let size = (prepared.rendered.width(), prepared.rendered.height());
        notes.extend(planned.notes.iter().cloned());
        if let Some(parent) = planned.target.parent() {
            std::fs::create_dir_all(parent).map_err(anyhow::Error::from)?;
        }
        let staged = super::stage_pixels(
            &planned.target,
            &prepared.rendered,
            &prepared.metadata,
            &prepared.options,
            &prepared.embed,
            Some(&batch.in_flight),
        )?;
        progress(0.95);
        notes.extend(staged.note.map(|n| n.to_string()));
        let (path, note) = commit(
            staged.file,
            &shared.sources,
            planned,
            batch.plan.late,
            &shared.reserved,
            cancel,
        )?;
        notes.extend(note);
        progress(1.);
        Ok((path, notes, size))
    })();
    match result {
        Ok((path, notes, size)) => Outcome::Exported { path, notes, size },
        Err(Stop::Skipped(reason)) => Outcome::Skipped(reason),
        // Whatever stopped it, a cancel seen is a cancel, not a failure.
        Err(_) if cancel.is_cancelled() => Outcome::Cancelled,
        Err(Stop::Cancelled) => Outcome::Cancelled,
        Err(Stop::Failed(e)) => Outcome::Failed(format!("{e:#}")),
    }
}

/// `photo` rendered with its edit, what the export has to say about it, and its
/// place in the memory budget, taken before it is decoded.
fn render<'a>(
    shared: &'a Shared<'_>,
    photo: &BatchPhoto,
    target_format: crate::export_settings::Format,
    preset: Option<&crate::watermark::Ready>,
    progress: &impl Fn(f32),
) -> Result<(job::Prepared, Vec<String>, Admitted<'a>)> {
    let (batch, cancel) = (shared.batch, shared.cancel);
    // The file as it is before it is decoded: AI Denoise's result must be of the same.
    let file = crate::storage::Identity::read(&photo.source).ok();
    let opened = crate::photo::open_source(&photo.source, &batch.lenses, cancel)
        .with_context(|| format!("{} can't be read", photo.source.display()))?;
    let (mut recipe, mut notes) = match &photo.edit {
        Edit::Catalog(record) => {
            let profiles = shared
                .profiles
                .installed(&batch.profiles, opened.metadata());
            let profiles = rawmakase_decode::camera_look::with_default(
                &photo.source,
                &batch.lenses,
                &batch.fits,
                opened.metadata(),
                profiles,
                cancel,
            );
            let resolved = edits::resolve(
                record,
                &photo.source,
                opened.metadata(),
                &profiles,
                &batch.defaults,
            )?;
            let notes = match resolved.origin {
                Origin::Lightroom => resolved
                    .warnings
                    .into_iter()
                    .map(|w| format!("Lightroom edit not fully rendered: {w}"))
                    .collect(),
                _ => resolved.warnings,
            };
            (resolved.recipe, notes)
        }
        Edit::Shown {
            recipe,
            unsaved,
            file,
        } => {
            if let Some(file) = file
                && !crate::storage::Identity::read(&photo.source)?.same_photo(file)
            {
                return Err(rawmakase_model::error::Changed::new(
                    "the photo's file changed since it was shown; open it again to export it",
                )
                .into());
            }
            (
                (**recipe).clone(),
                unsaved
                    .then(|| "exported using unsaved adjustments".to_string())
                    .into_iter()
                    .collect(),
            )
        }
    };
    cancel.check("Cancelled")?;
    let Some(admitted) = shared.gate.admit(memory(&opened, &recipe), cancel) else {
        return Err(rawmakase_cancel::Cancelled::new("Cancelled").into());
    };
    let image = Arc::new(match opened {
        Opened::Raw(raw) => {
            job::decode_full(raw, &photo.source, batch.demosaic, &batch.cache, cancel)?
        }
        // A JPEG, PNG or TIFF opens at full size: there is nothing to decode or cache.
        Opened::Rendered(image) => image,
    });
    // Upright's corrections, as Develop works them out once the photo is open.
    if let Some(issue) = crate::develop::upright::complete(&mut recipe, &image)
        && recipe.upright.mode == crate::model::transform::UprightMode::Guided
    {
        notes.push(issue.message().into());
    }
    let filters = Arc::new(match &batch.filter_resolver {
        Some(resolve) => (resolve.0)(&recipe),
        None => {
            anyhow::ensure!(
                !recipe.has_active_filters(),
                "Export requires a filter resolver for active extension filters"
            );
            crate::develop::filters::ResolvedFilters::none()
        }
    });
    let prepared = job::prepare_with_backend(
        &job::Photo {
            image,
            source: photo.source.clone(),
            recipe,
            values: photo.values.clone(),
            watermark: batch.watermark.clone().filter(|_| preset.is_none()),
            watermarks: batch.watermarks.clone(),
            demosaic: batch.demosaic,
            cache: Some(batch.cache.clone()),
            lenses: batch.lenses.clone(),
            ai: batch.ai.clone(),
            ai_upscale: batch.ai_upscale.clone(),
            file,
            filters,
        },
        preset,
        &batch.settings,
        shared.backend,
        Some(target_format),
        cancel,
        &|p| progress(p * 0.9),
    )?;
    notes.extend(prepared.notice.clone());
    notes.extend(prepared.sdr_fallback.as_deref().map(job::sdr_fallback_note));
    notes.extend(
        prepared
            .filter_notices
            .iter()
            .filter(|n| n.kind != crate::develop::filters::FilterNoticeKind::DisabledExtension)
            .map(|n| n.message.clone()),
    );
    Ok((prepared, notes, admitted))
}

/// Fixed working-set memory (tile buffers & ONNX session overhead) reserved alongside
/// the 4× pixel working set when an export runs AI Upscale.
const AI_UPSCALE_FIXED_BYTES: u64 = 256 << 20;

/// The memory an export of `opened` with `recipe` is counted as taking.
fn memory(opened: &Opened, recipe: &crate::model::recipe::Recipe) -> u64 {
    let (width, height) = match opened {
        Opened::Raw(raw) => {
            let m = &raw.metadata;
            (m.width.max(m.raw_width), m.height.max(m.raw_height))
        }
        Opened::Rendered(image) => (image.width, image.height),
    };
    let base = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(lanes::BYTES_PER_PIXEL);
    if recipe.as_rendered().ai_upscale.renders() {
        base.saturating_mul(4)
            .saturating_add(AI_UPSCALE_FIXED_BYTES)
    } else {
        base
    }
}

/// Puts a staged export in place, as `planned` says, unless Cancel came first.
/// A file that appeared at a name planned as new gets the batch's answer. None of
/// `sources` is ever replaced.
fn commit(
    mut staged: tempfile::NamedTempFile,
    sources: &Originals<'_>,
    planned: &Planned,
    late: Existing,
    reserved: &Mutex<Reservations>,
    cancel: Cancel<'_>,
) -> Result<(PathBuf, Option<String>), Stop> {
    // The last moment to stop: dropping the staged file leaves nothing behind.
    if cancel.is_cancelled() {
        return Err(Stop::Cancelled);
    }
    let mut target = planned.target.clone();
    if planned.write == Write::Overwrite {
        // The file as it is spelled now, should it have been renamed meanwhile; the
        // exact name first.
        let target = if exactly(&target) {
            target
        } else {
            spelled_otherwise(&target).unwrap_or(target)
        };
        overwrite(staged, &target, sources)?;
        return Ok((target, None));
    }
    loop {
        // A file under the name in other case is the same name here; an exact-name
        // check alone misses it on a case-sensitive volume.
        let found = if exactly(&target) {
            Some(target.clone())
        } else {
            spelled_otherwise(&target)
        };
        let appeared = match found {
            Some(existing) => existing,
            None => match crate::storage::persist_noclobber(staged, &target) {
                Ok(_) => {
                    crate::storage::sync_dir(crate::storage::parent_dir(&target))?;
                    return Ok((target, None));
                }
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    staged = e.file;
                    target.clone()
                }
                Err(e) => return Err(Stop::Failed(e.error.into())),
            },
        };
        // Only the reservations are locked, not the file operations.
        let renamed = {
            let mut reserved = reserved.lock().unwrap_or_else(PoisonError::into_inner);
            reserved.found(&appeared);
            (late == Existing::Unique).then(|| reserved.unique(&planned.base))
        };
        match (late, renamed) {
            (_, Some(renamed)) => target = renamed,
            (Existing::Overwrite, _) => {
                overwrite(staged, &appeared, sources)?;
                return Ok((
                    appeared,
                    Some("replaced a file that appeared during the export".into()),
                ));
            }
            _ => {
                return Err(Stop::Skipped(
                    "a file with its name appeared during the export".into(),
                ));
            }
        }
    }
}

/// Whether `path`'s folder has a file named exactly as `path` is, case included.
fn exactly(path: &Path) -> bool {
    let (Some(name), dir) = (path.file_name(), crate::storage::parent_dir(path)) else {
        return false;
    };
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name() == name)
}

/// The file in `path`'s folder whose name is `path`'s in other case, if any.
fn spelled_otherwise(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    let folded = fold(name);
    let dir = crate::storage::parent_dir(path);
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.file_name())
        .find(|other| other != name && fold(other) == folded)
        .map(|other| dir.join(other))
}

/// Folds a filename for paired-sidecar overwrite protection: NFKC-normalized
/// then lowered, uppered, lowered, and NFKC-normalized again, matching
/// `sidecar::caseless` (`paired_sidecars::caseless_name`) so NFC/NFD, NFKC,
/// and full Unicode case equivalents (`ẞ`/`ß`/`SS`, `Σ`/`σ`/`ς`) are
/// protected off the UI thread.
fn fold_sidecar_name(name: &std::ffi::OsStr) -> String {
    use unicode_normalization::UnicodeNormalization;
    let text: String = name.to_string_lossy().nfkc().collect();
    // Lower first, so `ẞ` becomes `ß` and then, through upper case, `ss`.
    text.to_lowercase()
        .to_uppercase()
        .to_lowercase()
        .nfkc()
        .collect()
}

/// The files a batch exports from, which it never replaces: a photo's own, and
/// another's, whose name a template can give a photo (a JPEG exported earlier
/// with the same template, say). Resolved once, as the first file is replaced.
struct Originals<'a> {
    photos: &'a [BatchPhoto],
    resolved: OnceLock<HashSet<PathBuf>>,
}
impl<'a> Originals<'a> {
    fn new(photos: &'a [BatchPhoto]) -> Self {
        Self {
            photos,
            resolved: OnceLock::new(),
        }
    }
    /// Whether `file`, which exists, is one of them.
    fn contains(&self, file: &Path) -> Result<bool> {
        let file = std::fs::canonicalize(file)?;
        let resolved = self.resolved.get_or_init(|| {
            // A source or paired sidecar that can't be found isn't a file that
            // could be replaced. On case-sensitive volumes, a paired sidecar
            // may live under a different stem/extension case or Unicode form
            // than `<master_stem>.<ext>` (e.g. `img_0001.CR3` + `IMG_0001.JPG`,
            // `Straße.CR3` + `STRAẞE.JPG` / `STRASSE.JPG`, or NFC master + NFD
            // JPEG), and `spelled_otherwise` may redirect a write to any `fold`
            // sibling; protect every entry matching either `fold` or
            // `fold_sidecar_name` in the sidecar's directory.
            type DirIndex = (HashMap<String, Vec<PathBuf>>, HashMap<String, Vec<PathBuf>>);
            let mut set = HashSet::new();
            let mut dir_entries: HashMap<PathBuf, DirIndex> = HashMap::new();
            for p in self.photos {
                if let Ok(c) = std::fs::canonicalize(&p.source) {
                    set.insert(c);
                }
                for sidecar in &p.sidecars {
                    if let Ok(c) = std::fs::canonicalize(sidecar) {
                        set.insert(c);
                    }
                    if let Some(name) = sidecar.file_name() {
                        let dir = crate::storage::parent_dir(sidecar).to_path_buf();
                        let simple = fold(name);
                        let caseless = fold_sidecar_name(name);
                        let (by_fold, by_caseless) =
                            dir_entries.entry(dir.clone()).or_insert_with(|| {
                                let mut by_fold: HashMap<String, Vec<PathBuf>> = HashMap::new();
                                let mut by_caseless: HashMap<String, Vec<PathBuf>> = HashMap::new();
                                if let Ok(entries) = std::fs::read_dir(&dir) {
                                    for entry in entries.flatten() {
                                        let entry_name = entry.file_name();
                                        let path = entry.path();
                                        by_fold
                                            .entry(fold(&entry_name))
                                            .or_default()
                                            .push(path.clone());
                                        by_caseless
                                            .entry(fold_sidecar_name(&entry_name))
                                            .or_default()
                                            .push(path);
                                    }
                                }
                                (by_fold, by_caseless)
                            });
                        for entry_path in by_fold
                            .get(&simple)
                            .into_iter()
                            .flatten()
                            .chain(by_caseless.get(&caseless).into_iter().flatten())
                        {
                            if let Ok(c) = std::fs::canonicalize(entry_path) {
                                set.insert(c);
                            }
                        }
                    }
                }
            }
            set
        });
        Ok(resolved.contains(&file))
    }
}

/// Replaces the file at `target` with `staged`, never one of `sources`.
fn overwrite(
    staged: tempfile::NamedTempFile,
    target: &Path,
    sources: &Originals<'_>,
) -> Result<()> {
    if target.exists() && sources.contains(target)? {
        bail!("Cannot overwrite source {}", target.display());
    }
    crate::storage::persist(staged, target, Replace::Overwrite)
}

mod lanes;
pub use lanes::Lanes;
use lanes::{Admitted, Gate};

#[cfg(test)]
mod tests;
