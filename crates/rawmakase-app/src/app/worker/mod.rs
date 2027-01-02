use crate::model::recipe::Recipe;
use crate::{
    camera_data::{CameraImage, Metadata},
    export_settings::ExportOptions,
};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool, mpsc::Sender},
};

/// A loaded header can be installed as a unit before pixel development finishes.
pub struct LoadedHeader {
    pub id: u64,
    pub path: PathBuf,
    /// What the photo was opened from: its original, or its editable preview.
    pub from: OpenedFrom,
    /// The file as read before it was opened: what the header, and every image
    /// of this load, are of. For a photo opened from its editable preview, the
    /// original's identity the catalog recorded for the copy.
    pub file: Option<crate::storage::Identity>,
    pub metadata: Metadata,
    pub recipe: Recipe,
    pub export: ExportOptions,
    pub status: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind {
    Load,
    Render(Pane),
}

pub use crate::app::develop::auto_kind::AutoKind;
pub enum Event {
    /// A file dialog or background work of Preferences > Extensions.
    Extensions(Box<crate::app::extensions::types::Done>),
    /// Merge to HDR's merge, or its import, reported back.
    MergeHdr(Box<crate::app::merge_hdr::types::Done>),
    /// Merge to Panorama's solve, stitch or import reported back.
    MergePano(Box<crate::app::merge_pano::types::Done>),
    /// Edit In's import of a TIFF reported back.
    EditIn(Box<crate::app::edit_in::types::Added>),
    /// Files sent to an editor may have changed: the system said so, or the
    /// slow look found it.
    EditInChanged(Vec<PathBuf>),
    /// Files sent to an editor whose folder can't be watched.
    EditInUnwatched(Vec<PathBuf>),
    /// Edit In's look at the files sent to an editor came back.
    EditInLooked(Box<crate::app::edit_in::types::Looked>),
    /// Edit In's editor was started, or could not be.
    EditInLaunched(Box<crate::app::edit_in::types::Launched>),
    /// A verified camera profile was installed into the library, or why not.
    ProfileDownloaded {
        id: u64,
        result: Result<PathBuf, String>,
    },
    DialogClosed,
    /// The system report's probe answered, or stopped (see `app::shell::report_issue`).
    SystemProbed {
        generation: u64,
        system: Box<crate::diagnostics::System>,
    },
    /// A Subject or Background selection finished (or failed).
    Selection(Box<crate::app::develop::tools::subject_mask::types::Done>),
    /// An extension's mask request has its input rendered, ready to send.
    MaskPrepared(Box<crate::app::extensions::mask_generator::Prepared>),
    /// An AI Remove request's region, rendered into its buffers, or why it
    /// couldn't be.
    RetouchPrepared(Box<crate::app::extensions::retouch_generator::Prepared>),
    /// An AI Remove request ended: its patch kept, or why not.
    AiRemoved(Box<crate::app::develop::tools::ai_remove_types::Done>),
    /// News of AI Denoise for a photo Develop asked for (`app::develop::ai_denoise`).
    AiDenoise(Box<crate::ai_denoise::Update>),
    /// An AI Denoise result was stored for the photo at this path, by any job.
    AiDenoiseStored(std::path::PathBuf),
    /// News of AI Upscale for a photo Develop asked for (`app::develop::ai_upscale`).
    AiUpscale(u64, Box<crate::ai_upscale::Update>),
    /// An AI Upscale result was stored for the photo at this path, by any job.
    AiUpscaleStored(std::path::PathBuf),
    /// AI Denoise's model finished installing, or why not.
    ModelInstalled(Result<(), crate::model_install::InstallError>),
    ModelRemoved(Result<(), String>),
    /// AI Upscale's model finished installing, or why not.
    UpscaleModelInstalled(Result<(), crate::model_install::InstallError>),
    UpscaleModelRemoved(Result<(), String>),
    /// AI Film Dust Removal's model pack finished installing or removing.
    FilmDustModelInstalled(Result<(), crate::model_install::InstallError>),
    FilmDustModelRemoved(Result<(), String>),
    /// Depth Range's model pack finished installing or removing.
    DepthModelInstalled(Result<(), crate::model_install::InstallError>),
    DepthModelRemoved(Result<(), String>),
    /// The face models finding people runs finished installing, or why not.
    FaceModelInstalled(Result<(), crate::model_install::InstallError>),
    /// A Lensfun database job finished (`app::develop::lensfun`).
    Lensfun {
        generation: u64,
        job: crate::app::develop::lensfun::Job,
        result: Result<crate::app::develop::lensfun::Done, crate::app::develop::lensfun::Failure>,
    },
    /// A catalog import or open is under way, as a status line.
    CatalogWorking(String),
    CatalogReady(Result<Box<crate::app::catalog::types::ReadyCatalog>, String>),
    /// Source keys resolved by the import worker travel with its result.
    FoldersAdded {
        result: Result<Box<crate::app::catalog::types::ReadyCatalog>, String>,
        source: Vec<String>,
    },
    /// A Synchronize Folder scan finished, or failed.
    FolderSyncScanned(Box<crate::app::catalog::types::Scanned>),
    /// Applying a synchronization finished: the catalog opened again.
    FolderSyncApplied(Result<Box<crate::app::catalog::types::Synced>, String>),
    /// A folder change waiting for the user's answer.
    FolderQuestion(Box<crate::app::catalog::types::FolderQuestion>),
    /// Export as Catalog finished: what it wrote, nothing when the user
    /// chose no file, or why it failed.
    CatalogExported(Box<Result<Option<crate::app::catalog::types::Exported>, String>>),
    /// What export file names need from the photos' files, for the read
    /// `request` (see `app::export::naming::read`).
    NamesRead {
        request: u64,
        read: Result<crate::app::export::naming::read::Reads, String>,
    },
    /// Rename Photo(s)' photos in the order they are numbered in, for the
    /// catalog they were read from.
    /// The cancel flag it was read with tells it from a later one.
    RenameOrdered(
        crate::catalog::CatalogLocation,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        Box<Result<crate::catalog::file_ops::RenameOrder, String>>,
    ),
    /// A plan of the rename dialog's names (see `app::file_ops::rename`).
    RenamePlanned(Box<crate::app::file_ops::types::RenamePlanned>),
    /// A file operation was planned (see `app::file_ops`): the plan, with
    /// Delete's Move to Trash and Delete Permanently… beside it.
    FileOpPlanned(Box<Result<crate::app::file_ops::types::Planned, String>>),
    /// Import Photos' attached drives, for dialog `.0` (see
    /// `app::file_ops::import`).
    ImportVolumes(u64, Vec<crate::app::file_ops::types::Drive>),
    /// What Import Photos' scan of its source found next, as it reads it.
    ImportFound(Box<crate::app::file_ops::types::FoundSome>),
    /// Import Photos' scan of its source finished, or failed.
    ImportScanned(Box<crate::app::file_ops::types::Scanned>),
    /// One of the scan's photos' thumbnails.
    ImportThumbnail(Box<crate::app::file_ops::types::Thumbnail>),
    /// A plan of Import Photos' choices (Copy mode).
    ImportPlanned(Box<crate::app::file_ops::types::ImportPlanned>),
    /// A plan of Import Photos' choices (Add mode).
    AddImportPlanned(Box<crate::app::file_ops::types::AddImportPlanned>),
    /// Import Photos' Copy run `.0` ended, its thread's report of it.
    ImportDone(
        u64,
        Box<Result<crate::catalog::file_ops::ImportOutcome, String>>,
    ),
    /// Import Photos' Add run `.0` ended, its thread's report of it.
    AddImportDone(u64, Box<Result<crate::catalog::AddImportOutcome, String>>),
    /// A file operation's run ended, its thread's report of it.
    FileOpDone(
        crate::catalog::file_ops::BatchId,
        Box<Result<crate::catalog::file_ops::Outcome, String>>,
    ),
    /// A catalog's unfinished file operations were recovered; `None` when
    /// another window holds them, or they can't run there.
    FileOpsRecovered(
        crate::catalog::CatalogLocation,
        Box<Result<Option<crate::catalog::file_ops::Recovery>, String>>,
    ),
    /// The user's choice for an unfinished file operation was carried out.
    FileOpResolved(
        crate::catalog::CatalogLocation,
        crate::catalog::file_ops::OperationId,
        Box<Result<crate::catalog::file_ops::ItemOutcome, String>>,
    ),
    /// Outcome of a uniform [`crate::app::shell::host::HostRequest`] file dialog.
    HostDialog {
        id: crate::app::shell::host::DialogId,
        result: crate::app::shell::host::HostDialogResult,
    },
    /// Starting directory resolved off the UI thread for Find Missing Folder.
    CatalogFolderDirectory {
        action: crate::app::shell::host::FolderAction,
        current: crate::catalog::CatalogLocation,
        directory: Option<PathBuf>,
    },
    Monitor(PathBuf),
    /// The folder chosen for decoded images.
    DecodeCacheFolder(PathBuf),
    /// The program chosen with Preferences' Add Editor….
    ExternalEditor(PathBuf),
    /// Files and folders chosen to import profiles or presets from.
    Import(crate::import::ImportKind, Vec<PathBuf>),
    Imported(Box<crate::import::Summary>),
    /// A Manage Profiles change, or listing, finished.
    ProfilesManaged(Box<crate::app::presets::data::Managed>),
    /// Compatible camera profiles listed for Preferences > Raw Defaults.
    RawDefaultProfiles(Box<crate::app::preferences::raw_defaults_data::ListedCameraProfiles>),
    /// A Sync Settings finished.
    Synced(Box<crate::app::library::undo_commands::SyncResult>),
    Profiles {
        id: u64,
        profiles: Vec<Arc<crate::camera_profiles::CameraProfile>>,
        errors: Vec<String>,
        groups: crate::camera_profiles::Groups,
        /// Listed again after Adobe profiles were imported, which changes what
        /// the defaults of the Library's photos without an edit resolve to.
        imported: bool,
    },
    PresetLoad(PathBuf),
    /// Point Color's dropper sample for the photo loaded as `id`, taken with
    /// `sampled`: a swatch's `source`, or what to say instead.
    PointColorSample {
        id: u64,
        /// The sampling task's generation; a later sample or a put-away dropper
        /// supersedes it.
        generation: u64,
        /// The mask the swatch is for, or `None` for the photo's own list.
        mask: Option<crate::model::masks::MaskId>,
        sampled: Box<Recipe>,
        result: Result<[f32; 3], String>,
    },
    /// The Targeted Adjustment Tool's sample for the photo loaded as `id`, taken
    /// with `sampled` where a drag started, or what to say instead.
    TargetedSample {
        id: u64,
        /// The sampling task's generation; a later drag supersedes it.
        generation: u64,
        sampled: Box<Recipe>,
        result: Result<crate::develop::targeted::TargetSample, String>,
    },
    /// The photo loaded as `id` healed of its dust for a range sample (or the healing
    /// failed or was cancelled): a sample taken now finds it.
    InfraredHealed {
        id: u64,
        /// The healing task's generation; a later threshold's supersedes it.
        generation: u64,
    },
    /// AI Film Dust Removal finished detecting dust on the photo loaded as `id`.
    FilmDustDetected {
        id: u64,
        generation: u64,
        result: Result<crate::app::develop::film_dust::Detected, String>,
    },
    /// AI Film Dust Removal finished healing the photo loaded as `id` off the UI thread.
    FilmDustHealed {
        id: u64,
        generation: u64,
        error: Option<String>,
    },
    /// Monocular depth estimation finished for the photo loaded as `id`.
    DepthGenerated {
        id: u64,
        generation: u64,
        result: Result<crate::app::develop::depth_mask::Generated, String>,
    },
    /// An Auto estimate for the photo loaded as `id`; for the Negative panel's, whether
    /// the crop seems to hold part of the film holder.
    Auto {
        id: u64,
        kind: AutoKind,
        result: Result<Box<Recipe>, String>,
        holder_in_crop: bool,
    },
    /// Upright's corrections for the photo loaded as `id`, analysed from `analysed`.
    Upright {
        id: u64,
        generation: u64,
        analysed: Box<Recipe>,
        result: Result<Vec<[f32; 9]>, String>,
    },
    /// Camera Look (fitted) for the photo loaded as `id`, fitted while its profile
    /// was `profile`, or why none was.
    CameraLook {
        id: u64,
        generation: u64,
        profile: Option<Arc<crate::camera_profiles::CameraProfile>>,
        result: Result<Box<crate::camera_profiles::CameraProfile>, String>,
    },
    /// The embedded JPEG of the photo loaded as `id`, or why there is none.
    CameraThumbnail {
        id: u64,
        generation: u64,
        result: Result<crate::camera_look::CameraPreview, String>,
    },
    /// The Crop panel's Auto straighten angle for the photo loaded as `id`, analysed
    /// from `analysed`; None when the photo has nothing to level by.
    Straighten {
        id: u64,
        generation: u64,
        analysed: Box<Recipe>,
        result: Result<Option<f32>, String>,
    },
    /// The setup assistant's scan for cameras, profiles and presets.
    OnboardingScanned {
        generation: u64,
        found: Box<crate::app::catalog::types::OnboardingFound>,
    },
    XmpLibrary {
        scan: u64,
        library: Arc<crate::presets::Library>,
    },
    PresetScanFailed {
        scan: u64,
        error: String,
    },
    PresetSave(PathBuf),
    /// Export in Manage Presets, done: what to tell the user.
    PresetsExported(Result<String, String>),
    Header(Box<LoadedHeader>),
    Embedded {
        id: u64,
        image: image::RgbImage,
    },
    /// A stored Standard preview, read for a load or a neighbour.
    StandIn(Box<crate::app::develop::stand_in::StandIn>),
    Ready {
        id: u64,
        full: Arc<CameraImage>,
        /// The file as it was before `full` was decoded from it (`None` for a photo
        /// opened ahead of time): what AI Denoise's result must be made from.
        file: Option<crate::storage::Identity>,
        status: String,
    },
    Rendered {
        id: u64,
        pane: Pane,
        preview: PreviewSurface,
        histogram: Box<crate::rendered::Histogram>,
        /// A reduced copy for the library, without overlays, when the job asked for one.
        thumbnail: Option<image::RgbImage>,
        /// The shown pixels without overlays or monitor profile, when the job asked.
        samples: Option<image::RgbImage>,
        /// The whole photo for the vectorscope, when the job asked and this is a
        /// render of the whole photo.
        scope: Option<ScopeFrame>,
        stage: RenderStage,
        status: String,
        filter_notices: Vec<crate::develop::filters::FilterNotice>,
    },
    /// The whole photo's histogram, for a render that showed a 100% region, and
    /// its frame for the vectorscope when the job asked.
    Histogram {
        id: u64,
        histogram: Box<crate::rendered::Histogram>,
        scope: Option<ScopeFrame>,
    },
    Failed {
        id: u64,
        task: TaskKind,
        error: String,
    },
    /// Opening a photo was refused on the loader worker (offline, unusable
    /// editable preview, or an unsupported raster format such as CMYK).
    LoadRefused {
        id: u64,
        refusal: crate::app::library::refusal::Refusal,
    },
    /// A photo of an export batch has its outcome, its file in place if it
    /// was exported; before its batch's `BatchExported`.
    PhotoExported {
        ticket: u64,
        index: usize,
        outcome: crate::export::batch::Outcome,
    },
    /// A batch of the export queue finished: each photo's outcome, in order.
    BatchExported {
        ticket: u64,
        outcomes: Vec<crate::export::batch::Outcome>,
    },
    /// Develop's Reference View photo, developed (half-size, then full),
    /// unchanged, refused, or failed.
    Reference {
        ticket: u64,
        outcome: ReferenceOutcome,
    },
}
pub struct LoadJob {
    pub id: u64,
    /// Absolute catalog orientation for camera previews shown before the first render.
    pub preview_orientation: Option<crate::model::orientation::Orientation>,
    /// The photo's original, which an editable preview stands in for.
    pub path: PathBuf,
    /// What to open: the original, or its editable preview while the original
    /// is absent.
    pub from: OpenedFrom,
    /// Catalog-level offline/editable-preview fallback evaluated on the loader
    /// worker when opening `path` so the UI thread never blocks on `stat`.
    pub fallback: LoadFallback,
    /// Opens an editable preview's file.
    pub copies: editable_preview::Copies,
    pub cancel: Arc<AtomicBool>,
    /// What the photo starts from when it has no edit.
    pub defaults: Arc<crate::raw_defaults::DevelopDefaults>,
    /// The demosaic of the full-size decode and of its decode-cache key.
    pub demosaic: crate::camera_data::Demosaic,
}
/// Catalog fallback evaluated on the loader thread when `path` cannot be
/// opened as its original, keeping all filesystem checks off the UI thread.
#[derive(Default)]
pub struct LoadFallback(pub(crate) LoadFallbackKind);

impl LoadFallback {
    /// Whether this fallback carries an up-to-date editable-preview candidate.
    pub fn has_editable_preview(&self) -> bool {
        matches!(self.0, LoadFallbackKind::EditablePreview(_))
    }
}

#[derive(Default)]
pub(crate) enum LoadFallbackKind {
    /// Not a catalog photo: open `path` directly.
    #[default]
    None,
    /// A catalog photo with no recorded editable preview: an absent original
    /// reports [`Refusal::Offline`](crate::app::library::refusal::Refusal::Offline).
    OfflineRefusal,
    /// A catalog photo with an up-to-date editable preview recorded in the
    /// catalog; opened on the loader thread only while the original is
    /// genuinely absent and `source.file.is_file()`.
    EditablePreview(EditablePreviewSource),
    /// A catalog photo whose recorded editable preview cannot stand in (e.g.
    /// out of date or unreadable catalog row), reported if the original is
    /// absent.
    UnusableCopy(crate::app::library::refusal::Unusable),
}
/// What a photo in Develop was opened from, which belongs to the document, not
/// to its pixels: only the loader sets it, from what the Library chose
/// ([`crate::app::library::core::LibraryCore::develop_from`]).
///
/// An editable preview is a reduced image, but unlike the half-size decode,
/// which a full-size decode replaces, it is final: nothing is decoded after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum OpenedFrom {
    #[default]
    Original,
    EditablePreview(EditablePreviewSource),
}
impl OpenedFrom {
    /// What Develop calls a photo opened from its editable preview.
    pub const EDITABLE_PREVIEW: &'static str = "Editable Preview";
    /// What that means, on hover.
    pub const EDITABLE_PREVIEW_DETAIL: &'static str = "Editing its editable preview: the original is offline. Edits are saved for the original and render from it once it is back and the photo is opened again. AI masks, AI Denoise, AI Upscale, Fit Camera Look and Export need the original.";
    /// The editable preview opened, if it was one.
    pub fn editable_preview(&self) -> Option<&EditablePreviewSource> {
        match self {
            Self::Original => None,
            Self::EditablePreview(source) => Some(source),
        }
    }
}
/// A photo's editable preview, as the catalog recorded it when the Library
/// chose to open the photo from it. The file's name is made from `original`
/// when the row is recorded (`catalog::editable_previews`), so the file is a
/// copy of that original for as long as it is there.
#[derive(Clone, Debug, PartialEq)]
pub struct EditablePreviewSource {
    /// The copy's file.
    pub file: PathBuf,
    /// The original's identity when the copy was built: what the photo's edit
    /// is loaded and saved against while the original is absent.
    pub original: crate::storage::Identity,
}
/// A photo to develop into the decode cache ahead of time, so opening it next
/// skips decoding. It has its own cancel flag: the photo on screen finishing
/// must not stop it, moving to another photo must.
pub struct Prefetch {
    pub path: PathBuf,
    pub cancel: Arc<AtomicBool>,
    pub demosaic: crate::camera_data::Demosaic,
}
/// The open photo's neighbour, to develop ahead of time ([`Loader::prefetch`]).
/// Its inputs are captured as the photo starts opening and held here until the
/// photo's first full-size render is done; then the job is handed over, once.
/// Opening another photo, or quitting, cancels it wherever it is by then:
/// waiting here, in the loader's mailbox, or decoding.
#[derive(Default)]
pub struct NeighbourPrefetch {
    /// Shared with the job made for the photo now open.
    cancel: Arc<AtomicBool>,
    waiting: Option<Prefetch>,
}
impl NeighbourPrefetch {
    /// A photo starts opening: the prefetch made for the last one is cancelled,
    /// and `neighbour` (this photo's, when it has one) waits for this photo's
    /// first full-size render, to be decoded with `demosaic`.
    pub fn open(&mut self, neighbour: Option<PathBuf>, demosaic: crate::camera_data::Demosaic) {
        self.cancel();
        self.waiting = neighbour.map(|path| Prefetch {
            path,
            cancel: self.cancel.clone(),
            demosaic,
        });
    }
    /// The job to start now that the open photo's first full-size render is
    /// done: `None` when it has been taken, was cancelled, or the photo has no
    /// neighbour.
    pub fn take(&mut self) -> Option<Prefetch> {
        self.waiting.take()
    }
    /// Cancels the open photo's prefetch, waiting or handed over.
    pub fn cancel(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.cancel = Default::default();
        self.waiting = None;
    }
    /// The neighbour still waiting for the open photo's first full-size render.
    #[cfg(any(test, feature = "test-support"))]
    pub fn waiting(&self) -> Option<&std::path::Path> {
        self.waiting.as_ref().map(|job| job.path.as_path())
    }
}
fn send(tx: &Sender<Event>, wake: &crate::app::shell::host::Wake, event: Event) {
    let _ = tx.send(event);
    wake();
}

/// Starts the preview renderer forwarding [`renderer::RenderEvent`] into `tx`.
pub fn renderer_with_backend(
    tx: Sender<Event>,
    wake: crate::app::shell::host::Wake,
    backend: RenderBackend,
) -> Renderer {
    renderer::start(
        move |event| {
            let mapped = match event {
                renderer::RenderEvent::Rendered {
                    id,
                    pane,
                    preview,
                    histogram,
                    thumbnail,
                    samples,
                    scope,
                    stage,
                    status,
                    filter_notices,
                } => Event::Rendered {
                    id,
                    pane,
                    preview,
                    histogram,
                    thumbnail,
                    samples,
                    scope,
                    stage,
                    status,
                    filter_notices,
                },
                renderer::RenderEvent::Histogram {
                    id,
                    histogram,
                    scope,
                } => Event::Histogram {
                    id,
                    histogram,
                    scope,
                },
                renderer::RenderEvent::Failed { id, pane, error } => Event::Failed {
                    id,
                    task: TaskKind::Render(pane),
                    error,
                },
            };
            send(&tx, &wake, mapped);
        },
        backend,
    )
}

pub mod editable_preview;
pub mod latest;
mod loader;
#[cfg(any(test, feature = "test-support"))]
pub use loader::cmyk_profile;
mod reference;
pub mod renderer;
pub use latest::Latest;
pub use latest::panic_message;
pub use loader::Loader;
pub use reference::{ReferenceImage, ReferenceJob, ReferenceOutcome, Resolution, reference_loader};
#[cfg(any(test, feature = "test-support"))]
pub use renderer::holding;
pub use renderer::{
    GpuHdrLease, HdrJob, Overlay, Pane, PreviewSurface, RenderJob, RenderStage, Renderer,
    ScopeFrame,
};
pub use renderer::{RenderBackend, SharedGpuDevice};

#[cfg(test)]
mod neighbour_prefetch_tests {
    use super::NeighbourPrefetch;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;

    #[test]
    fn the_neighbour_is_handed_over_once() {
        let mut ahead = NeighbourPrefetch::default();
        assert!(ahead.take().is_none(), "nothing before a photo opens");
        ahead.open(Some(PathBuf::from("b.arw")), Default::default());
        assert_eq!(ahead.waiting(), Some(Path::new("b.arw")));
        let job = ahead.take().expect("the neighbour, at the first render");
        assert_eq!(job.path, Path::new("b.arw"));
        assert!(!job.cancel.load(Ordering::Relaxed));
        assert!(ahead.take().is_none(), "later renders start nothing");
    }

    /// Stale work: the job of a photo moved past must not decode, whether the
    /// loader has it by then or not.
    #[test]
    fn opening_another_photo_cancels_the_last_one_s_neighbour() {
        let mut ahead = NeighbourPrefetch::default();
        ahead.open(Some(PathBuf::from("b.arw")), Default::default());
        let handed_over = ahead.take().unwrap();
        ahead.open(Some(PathBuf::from("c.arw")), Default::default());
        assert!(handed_over.cancel.load(Ordering::Relaxed));
        // Moved on again before this photo's first render: it never starts.
        ahead.open(None, Default::default());
        assert!(ahead.take().is_none());
        // The job made next has a flag of its own.
        ahead.open(Some(PathBuf::from("d.arw")), Default::default());
        let next = ahead.take().unwrap();
        assert!(!next.cancel.load(Ordering::Relaxed));
        assert_eq!(next.path, Path::new("d.arw"));
    }

    #[test]
    fn cancelling_stops_it_waiting_or_handed_over() {
        let mut ahead = NeighbourPrefetch::default();
        ahead.open(Some(PathBuf::from("b.arw")), Default::default());
        ahead.cancel();
        assert!(ahead.take().is_none());
        ahead.open(Some(PathBuf::from("b.arw")), Default::default());
        let job = ahead.take().unwrap();
        ahead.cancel();
        assert!(job.cancel.load(Ordering::Relaxed));
    }
}
