//! The kinds of work the app runs, in one ordered table, each with its whole
//! policy: whether closing waits for it, whether the status line lists it,
//! whether it slows the Library's edited previews or pauses the checksum
//! reader, and its step of the exit sequence. Each reads the state that owns
//! the work (a `Task`, `Activity`, a queue, a service); none keeps a busy flag of
//! its own. The views of what is running (`Editor::closing_waits_for`,
//! `running_work`, `preview_pace`, the checksum pause and `stop_workers`) are
//! read from it, in its order: closing names the first that blocks it, the
//! status line lists them in order, and the exit sequence stops them in order.
//!
//! Changing a row's policy (AI Denoise blocking close, say) changes what the
//! app does: it is a change of behaviour of its own, not a refactor.
use crate::app::shell::messages::Work;
use crate::app::{Editor, task};
use std::borrow::Cow;
use std::time::Instant;

/// A kind of work, for the table's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Kind {
    Loader,
    Renderer,
    ReferenceLoader,
    HdrPreview,
    HdrHistogram,
    CurveHistogram,
    Vectorscope,
    PresetThumbnails,
    Export,
    Sending,
    Batch,
    AutoSync,
    FolderChange,
    FileChange,
    MergeHdr,
    MergePano,
    PreviewBuilds,
    EditableBuilds,
    StandIns,
    Selection,
    AiRemove,
    AiDenoise,
    AiLoupe,
    Auto,
    CameraLook,
    Upright,
    Straighten,
    Lensfun,
    MetadataReread,
    CatalogWork,
    Import,
    ProfileDownload,
    Outputs,
    Controls,
    Extensions,
    FolderSync,
    EditInWatch,
    LibraryPreviews,
    SidecarWrite,
    FindPeople,
    MapTiles,
}

/// What the close guard calls work that closing waits for.
#[derive(Clone, Copy)]
enum Label {
    Fixed(&'static str),
    /// The batch edit's own name: Sync Settings, Auto Settings or a preset's.
    Batch,
    /// Only waits while an explicit manual Save Metadata to Files batch runs.
    ManualSidecarSave,
}

/// What the close guard calls a manual Save Metadata to Files batch.
pub(in crate::app) const SIDECAR_SAVE: &str = "saving metadata to files";

/// What the close guard calls an export or preview a control command started.
/// `pending_work` matches on these names to offer what can be done instead.
pub(in crate::app) const OUTPUT: &str = "the output the control socket asked for";
/// What the close guard calls a folder change.
pub(in crate::app) const FOLDER_CHANGE: &str = "the folder change";
/// What the close guard calls a file operation.
pub(in crate::app) const FILE_CHANGE: &str = "the file operation";
/// What the close guard calls Send To's deliveries still sending files to an
/// export destination.
pub(in crate::app) const SENDING: &str = "the files being sent";
/// What the close guard calls Auto Sync writing the other selected photos.
pub(in crate::app) const AUTO_SYNC: &str = "Auto Sync";

/// One kind of work and its policy.
struct Row {
    /// Which kind of work this is, for the stop-order test.
    #[cfg_attr(not(test), expect(dead_code, reason = "read by the stop-order test"))]
    kind: Kind,
    /// Whether it is under way, read from the state that owns it; for the rows
    /// closing, preview pace or the checksum pause read.
    running: Option<fn(&Editor) -> bool>,
    /// Closing waits for it while it runs, naming it so.
    closing: Option<Label>,
    /// Its entry in the status line while it runs.
    status: Option<fn(&Editor) -> Option<Work>>,
    /// The Library's edited previews go to the background while it runs.
    slows_previews: bool,
    /// The checksum reader pauses while it runs.
    pauses_checksums: bool,
    /// Its step of the exit sequence: asked to stop by the absolute deadline
    /// the whole exit shares, to be waited for.
    stop: Option<fn(&mut Editor, Instant) -> Vec<task::Stopping>>,
}

fn work(key: &'static str, text: &str) -> Work {
    Work {
        key,
        text: text.to_string(),
    }
}

/// Every kind of work, in the order closing names them, the status line lists
/// them and quitting stops them. Where a row has no status-line entry, its
/// comment says where its progress shows instead.
const WORK: &[Row] = &[
    // Shows on the photo (its badge) and the Develop toolbar's spinner.
    Row {
        kind: Kind::Loader,
        running: Some(|e| e.document.loading()),
        closing: None,
        status: None,
        slows_previews: true,
        pauses_checksums: true,
        stop: Some(|e, _| Vec::from(e.loader.stop())),
    },
    // The Develop toolbar's spinner, shared with the loader.
    Row {
        kind: Kind::Renderer,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![e.renderer.stop()]),
    },
    // Reference View's own pane.
    Row {
        kind: Kind::ReferenceLoader,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![e.reference_loader.stop()]),
    },
    // Develop's HDR preview, on a worker of its own.
    Row {
        kind: Kind::HdrPreview,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![e.hdr_preview.stop()]),
    },
    // Develop's HDR histogram, on a worker of its own.
    Row {
        kind: Kind::HdrHistogram,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![e.hdr_histogram.stop()]),
    },
    // The Tone Curve panel's histogram, on a worker of its own.
    Row {
        kind: Kind::CurveHistogram,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![e.curve_histogram.stop()]),
    },
    // Develop's vectorscope and its Reference View ghost, each on a worker of its
    // own.
    Row {
        kind: Kind::Vectorscope,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![e.vectorscope.stop(), e.reference_scope.stop()]),
    },
    // The Presets and Looks tabs' tiles, each on a worker of its own; they show as
    // they land.
    Row {
        kind: Kind::PresetThumbnails,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![e.preset_thumbnails.stop(), e.look_thumbnails.stop()]),
    },
    // Its progress in the bar. Queued exports count, not only the one running.
    Row {
        kind: Kind::Export,
        running: Some(|e| e.exporting()),
        closing: Some(Label::Fixed("the export")),
        status: None,
        slows_previews: true,
        pauses_checksums: true,
        stop: Some(|e, _| vec![task::Stopping::new(e.exports.close())]),
    },
    // Its progress and Stop in the top bar. Quitting would cut off what a
    // destination still sends, so closing waits; the extension host ends the
    // programs at exit.
    Row {
        kind: Kind::Sending,
        running: Some(|e| e.delivering()),
        closing: Some(Label::Fixed(SENDING)),
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    // Its window, with its progress and Cancel.
    Row {
        kind: Kind::Batch,
        running: Some(|e| e.activity.batch().is_some()),
        closing: Some(Label::Batch),
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    // The spinner beside Auto Sync's switch. Closing waits until every step is
    // written; the batch writing is joined under the deadline.
    Row {
        kind: Kind::AutoSync,
        running: Some(|e| e.auto_sync_busy()),
        closing: Some(Label::Fixed(AUTO_SYNC)),
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| e.stop_auto_sync()),
    },
    // Its dialog, until the catalog has opened again.
    Row {
        kind: Kind::FolderChange,
        running: Some(|e| e.activity.is_changing_folder()),
        closing: Some(Label::Fixed(FOLDER_CHANGE)),
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    // Its progress in the bar, from planning and confirming to the outcome.
    Row {
        kind: Kind::FileChange,
        running: Some(|e| e.activity.is_changing_files()),
        closing: Some(Label::Fixed(FILE_CHANGE)),
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    // Its progress and Cancel in the bar, from Merge until its DNG waits to
    // be added; once the import has begun, the folder change it holds is
    // what closing waits for. Quitting cancels it, and a cancel publishes
    // nothing.
    Row {
        kind: Kind::MergeHdr,
        running: Some(|e| e.merge_hdr.running()),
        closing: Some(Label::Fixed(crate::app::merge_hdr::MERGE_HDR)),
        status: None,
        slows_previews: true,
        pauses_checksums: true,
        stop: Some(|e, _| e.merge_hdr.stop()),
    },
    // As Merge to HDR's, from Merge until its DNG waits to be added. Its
    // window's solve isn't running work: closing the window, or quitting,
    // cancels it, and quitting waits for its thread.
    Row {
        kind: Kind::MergePano,
        running: Some(|e| e.merge_pano.running()),
        closing: Some(Label::Fixed(crate::app::merge_pano::MERGE_PANO)),
        status: None,
        slows_previews: true,
        pauses_checksums: true,
        stop: Some(|e, _| e.merge_pano.stop()),
    },
    // Its progress in the bar; a finished build's report is not running.
    Row {
        kind: Kind::PreviewBuilds,
        running: Some(|e| e.preview_builds.running()),
        closing: None,
        status: None,
        slows_previews: true,
        pauses_checksums: true,
        stop: Some(|e, _| vec![task::Stopping::new(e.preview_builds.close())]),
    },
    // Its progress and Cancel in the bar; a finished build's report is not
    // running. Quitting cancels it: the originals are still there to build
    // from again. It goes at the edited previews' pace without slowing them,
    // sharing the cores with their renders at the same priority. Measured on
    // macOS, a 640 px render on 17 threads beside a 17-thread build was still
    // faster than one on two threads with no build (#1351).
    Row {
        kind: Kind::EditableBuilds,
        running: Some(|e| e.editable_builds.running()),
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: true,
        stop: Some(|e, _| vec![task::Stopping::new(e.editable_builds.close())]),
    },
    // Stand-ins replace a preview where it shows.
    Row {
        kind: Kind::StandIns,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| Vec::from(e.stand_ins.stop())),
    },
    // Its tile (Subject, Sky, an extension's mask generator), and the status
    // line while a request is in flight, until its reply, error, cancel, the
    // program's crash or hang, disabling or a new photo ends it. Subject's and
    // Sky's model installers and the upgrade thread are stopped with it; an
    // extension's request is cancelled by `Kind::Extensions`.
    Row {
        kind: Kind::Selection,
        running: None,
        closing: None,
        status: Some(|e| {
            e.selection.running().map(|request| {
                work(
                    "selection",
                    &format!("Finding the {}…", request.generator.name().to_lowercase()),
                )
            })
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| e.selection.stop()),
    },
    // Experimental AI Remove: the shape's card on the photo and the Remove
    // drawer, and the status line while a request is in flight, until its
    // answer, error, Cancel, the program's crash or hang, disabling, the
    // deadline or a new photo ends it. Its worker thread is stopped here; the
    // request itself is cancelled by `Kind::Extensions`.
    Row {
        kind: Kind::AiRemove,
        running: None,
        closing: None,
        status: Some(|e| e.ai_remove.working().map(|text| work("ai-remove", &text))),
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| e.ai_remove.stop()),
    },
    // Detail's AI Denoise status line; its model installer is stopped with it.
    Row {
        kind: Kind::AiDenoise,
        running: Some(|e| e.ai_denoise.busy()),
        closing: None,
        status: None,
        slows_previews: true,
        pauses_checksums: false,
        stop: Some(|e, _| {
            let mut stopping = vec![task::Stopping::new(e.ai_denoise.stop())];
            stopping.extend(e.ai_denoise_model.stop());
            stopping
        }),
    },
    // The Loupe's load of a finished AI Denoise result. Nothing shows while it
    // runs: the photo stays plain until the result arrives.
    Row {
        kind: Kind::AiLoupe,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![e.ai_loupe.stop()]),
    },
    Row {
        kind: Kind::Auto,
        running: None,
        closing: None,
        status: Some(|e| {
            e.document
                .auto
                .is_running()
                .then(|| work("auto", "Working out Auto settings…"))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    Row {
        kind: Kind::CameraLook,
        running: None,
        closing: None,
        status: Some(|e| {
            e.document.camera_look.is_running().then(|| {
                work(
                    "camera look",
                    "Fitting the camera's look to its JPEG preview…",
                )
            })
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    Row {
        kind: Kind::Upright,
        running: None,
        closing: None,
        status: Some(|e| {
            e.document
                .upright
                .is_running()
                .then(|| work("upright", "Analysing for Upright…"))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    Row {
        kind: Kind::Straighten,
        running: None,
        closing: None,
        status: Some(|e| {
            e.document
                .straighten
                .is_running()
                .then(|| work("straighten", "Looking for a horizon…"))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    Row {
        kind: Kind::Lensfun,
        running: None,
        closing: None,
        status: Some(|e| {
            e.lensfun
                .running()
                .map(|job| work("lensfun", job.running_text()))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| e.lensfun.stop()),
    },
    Row {
        kind: Kind::MetadataReread,
        running: None,
        closing: None,
        status: Some(|e| {
            e.library
                .as_ref()
                .is_some_and(|l| l.rereading())
                .then(|| work("metadata", "Reading metadata from files…"))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    Row {
        kind: Kind::CatalogWork,
        running: None,
        closing: None,
        status: Some(|e| e.catalog_work.as_deref().map(|text| work("catalog", text))),
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    Row {
        kind: Kind::Import,
        running: None,
        closing: None,
        status: Some(|e| {
            e.importing
                .as_ref()
                .map(|progress| work("import", &progress.text()))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    // A library operation: shown wherever the user is, not only in its offer.
    Row {
        kind: Kind::ProfileDownload,
        running: None,
        closing: None,
        status: Some(|e| {
            e.profile_download
                .downloading()
                .map(|name| work("profile download", &format!("Downloading {name}…")))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: None,
    },
    // An output a command started reports to the command; counts while running
    // and not cancelled.
    Row {
        kind: Kind::Outputs,
        running: Some(|e| e.automation.outputs_running()),
        closing: Some(Label::Fixed(OUTPUT)),
        status: None,
        slows_previews: true,
        pauses_checksums: false,
        stop: Some(|e, _| e.automation.stop_outputs()),
    },
    // The MIDI listeners and the control socket (their requests close earlier,
    // with the other channels).
    Row {
        kind: Kind::Controls,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| e.controls.stop()),
    },
    // Extensions' programs: a program's own `status`, or the command it runs.
    // Their requests were cancelled and their channels closed earlier; each
    // program gets until shortly before the deadline to exit, and the exit
    // hook ends whatever is left of its process group or job afterwards.
    Row {
        kind: Kind::Extensions,
        running: None,
        closing: None,
        status: Some(|e| {
            let entries = e.extensions.status();
            (!entries.is_empty()).then(|| work("extensions", &entries.join(" · ")))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, deadline| e.extensions.stop(deadline)),
    },
    // Its own progress in the folder's row.
    Row {
        kind: Kind::FolderSync,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| e.stop_folder_sync().into_iter().collect()),
    },
    // Following Edit In's files: nothing shows, and it costs nothing while
    // they rest; its thread drops the system watcher and ends.
    Row {
        kind: Kind::EditInWatch,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| vec![task::Stopping::new(e.edit_in.stop_watching())]),
    },
    // Their own spinner and "Preparing previews…"/"Rendering …", beside Auto
    // Advance in the Library and in Develop's status row.
    Row {
        kind: Kind::LibraryPreviews,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| {
            e.library
                .as_mut()
                .map(|library| library.close_previews())
                .unwrap_or_default()
        }),
    },
    // Background XMP sidecar writing and manual Save Metadata to Files.
    // Closing waits only while an explicit manual batch runs; automatic writes
    // stay persisted in `sidecar_pending` and resume on next open if cut off.
    Row {
        kind: Kind::SidecarWrite,
        running: Some(|e| e.library.as_ref().is_some_and(|l| l.sidecar_writer_busy())),
        closing: Some(Label::ManualSidecarSave),
        status: Some(|e| {
            let (manual, done, total) = e.library.as_ref()?.sidecar_progress()?;
            // Manual batches draw their own top-bar progress with Stop.
            if manual || total == 0 {
                return None;
            }
            Some(work(
                "sidecar",
                &format!("Writing XMP sidecars ({done} / {total})"),
            ))
        }),
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| {
            e.library
                .as_mut()
                .map(|library| vec![library.close_sidecar_writer()])
                .unwrap_or_default()
        }),
    },
    // Finding people: its own progress in the top bar, with Stop. Closing doesn't
    // wait: a photo not scanned is scanned next time. Its threads end after the step
    // they are on, dropping what is still asked of them: the scan after its photo,
    // grouping after its step, the People view's faces after the one being cut out;
    // the face models' download is cancelled, to resume next time.
    Row {
        kind: Kind::FindPeople,
        running: Some(|e| e.library.as_ref().is_some_and(|l| l.finding_people())),
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| {
            let mut stopping = e.faces_model.stop();
            stopping.extend(
                e.library
                    .as_mut()
                    .map(|library| library.close_people())
                    .unwrap_or_default(),
            );
            stopping
        }),
    },
    // Map tiles are fetched only while the map shows; no status or spinner.
    Row {
        kind: Kind::MapTiles,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        stop: Some(|e, _| {
            e.library
                .as_mut()
                .map(|library| library.close_map())
                .unwrap_or_default()
        }),
    },
];

fn running(e: &Editor, row: &Row) -> bool {
    row.running.is_some_and(|running| running(e))
}

impl Editor {
    /// The work closing waits for, as the close guard names it: closing would cut
    /// it off, and nothing can be saved in its place.
    pub(in crate::app) fn closing_waits_for(&self) -> Option<Cow<'static, str>> {
        WORK.iter()
            .filter(|row| row.closing.is_some() && running(self, row))
            .find_map(|row| match row.closing? {
                Label::Fixed(text) => Some(text.into()),
                Label::Batch => self.activity.batch().map(|b| b.name().to_string().into()),
                Label::ManualSidecarSave => self
                    .library
                    .as_ref()
                    .is_some_and(|l| l.sidecar_manual_running())
                    .then(|| SIDECAR_SAVE.into()),
            })
    }
    /// What the user started that is still running and has no place of its own
    /// that says so, in the table's order.
    pub(in crate::app) fn running_work(&self) -> Vec<Work> {
        WORK.iter()
            .filter_map(|row| row.status.and_then(|status| status(self)))
            .collect()
    }
    /// Whether work that renders or reads photos runs, which edited previews
    /// make way for.
    pub(in crate::app) fn work_slows_previews(&self) -> bool {
        WORK.iter()
            .any(|row| row.slows_previews && running(self, row))
    }
    /// Whether heavier file reading runs, which the checksum reader pauses for.
    pub(in crate::app) fn work_pauses_checksums(&self) -> bool {
        WORK.iter()
            .any(|row| row.pauses_checksums && running(self, row))
    }
    /// The workers the exit sequence waits for, asked to stop in the table's
    /// order, whether or not they are running (stopping cancelled some already);
    /// none is waited for here.
    pub(in crate::app) fn stop_workers(&mut self, deadline: Instant) -> Vec<task::Stopping> {
        let mut stopping = Vec::new();
        for row in WORK {
            if let Some(stop) = row.stop {
                stopping.extend(stop(self, deadline));
            }
        }
        stopping
    }
}

/// The kinds of work quitting stops, in order.
#[cfg(test)]
pub(in crate::app) fn stopped() -> Vec<Kind> {
    WORK.iter()
        .filter(|row| row.stop.is_some())
        .map(|row| row.kind)
        .collect()
}

#[cfg(test)]
#[path = "work_editor_tests.rs"]
mod editor_tests;
