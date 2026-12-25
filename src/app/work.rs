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

pub(in crate::app) use crate::app::work_core::{
    AUTO_SYNC, FILE_CHANGE, FOLDER_CHANGE, Kind, OUTPUT, SENDING, SIDECAR_SAVE,
};

/// One kind of work and its policy. Core-owned rows delegate their `running`,
/// `status`, `closing` and `stop` behavior directly to [`rawmakase_app::app::core::AppCore`]
/// (`work_core.rs`) so there is one authoritative owner; UI-only rows supply
/// frontend hooks here.
struct Row {
    /// Which kind of work this is, for the stop-order test and core dispatch.
    kind: Kind,
    /// Whether this row's `running`/`closing`/`status`/`stop` are owned by
    /// `AppCore` (`work_core.rs`).
    core: bool,
    /// Whether it is under way, for UI-only rows (`core == false`).
    running: Option<fn(&Editor) -> bool>,
    /// Closing waits for it while it runs, for UI-only rows (`core == false`).
    closing: Option<&'static str>,
    /// Its entry in the status line while it runs, for UI-only rows (`core == false`).
    status: Option<fn(&Editor) -> Option<Work>>,
    /// The Library's edited previews go to the background while it runs.
    slows_previews: bool,
    /// The checksum reader pauses while it runs.
    pauses_checksums: bool,
    /// Whether this row has a stop step at exit (used by the stop-order test).
    has_stop: bool,
    /// Its step of the exit sequence, for UI-only rows (`core == false`).
    stop: Option<fn(&mut Editor, Instant) -> Vec<task::Stopping>>,
}

const fn core_row(kind: Kind) -> Row {
    Row {
        kind,
        core: true,
        running: None,
        closing: None,
        status: None,
        slows_previews: crate::app::work_core::core_kind_slows_previews(kind),
        pauses_checksums: crate::app::work_core::core_kind_pauses_checksums(kind),
        has_stop: crate::app::work_core::core_kind_has_stop(kind),
        stop: None,
    }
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
    core_row(Kind::Loader),
    // The Develop toolbar's spinner, shared with the loader.
    core_row(Kind::Renderer),
    // Reference View's own pane.
    core_row(Kind::ReferenceLoader),
    // Develop's HDR preview, on a worker of its own.
    core_row(Kind::HdrPreview),
    // Develop's HDR histogram, on a worker of its own.
    core_row(Kind::HdrHistogram),
    // The Tone Curve panel's histogram, on a worker of its own.
    core_row(Kind::CurveHistogram),
    // Develop's vectorscope and its Reference View ghost, each on a worker of its own.
    core_row(Kind::Vectorscope),
    // The Presets and Looks tabs' tiles, each on a worker of its own.
    core_row(Kind::PresetThumbnails),
    // Its progress in the bar. Queued exports count, not only the one running.
    Row {
        kind: Kind::Export,
        core: false,
        running: Some(|e| e.exporting()),
        closing: Some("the export"),
        status: None,
        slows_previews: true,
        pauses_checksums: true,
        has_stop: true,
        stop: Some(|e, _| vec![task::Stopping::new(e.exports.close())]),
    },
    // Its progress and Stop in the top bar. Quitting would cut off what a
    // destination still sends, so closing waits; the extension host ends the
    // programs at exit.
    Row {
        kind: Kind::Sending,
        core: false,
        running: Some(|e| e.delivering()),
        closing: Some(SENDING),
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        has_stop: false,
        stop: None,
    },
    // Its window, with its progress and Cancel.
    core_row(Kind::Batch),
    // The spinner beside Auto Sync's switch. Closing waits until every step is
    // written; the batch writing is joined under the deadline.
    Row {
        kind: Kind::AutoSync,
        core: false,
        running: Some(|e| e.auto_sync_busy()),
        closing: Some(AUTO_SYNC),
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        has_stop: true,
        stop: Some(|e, _| e.stop_auto_sync()),
    },
    // Its dialog, until the catalog has opened again.
    core_row(Kind::FolderChange),
    // Its progress in the bar, from planning and confirming to the outcome.
    core_row(Kind::FileChange),
    // Its progress and Cancel in the bar, from Merge until its DNG waits to
    // be added; once the import has begun, the folder change it holds is
    // what closing waits for. Quitting cancels it, and a cancel publishes
    // nothing.
    Row {
        kind: Kind::MergeHdr,
        core: false,
        running: Some(|e| e.merge_hdr.running()),
        closing: Some(crate::app::merge_hdr::MERGE_HDR),
        status: None,
        slows_previews: true,
        pauses_checksums: true,
        has_stop: true,
        stop: Some(|e, _| e.merge_hdr.stop()),
    },
    // As Merge to HDR's, from Merge until its DNG waits to be added. Its
    // window's solve isn't running work: closing the window, or quitting,
    // cancels it, and quitting waits for its thread.
    Row {
        kind: Kind::MergePano,
        core: false,
        running: Some(|e| e.merge_pano.running()),
        closing: Some(crate::app::merge_pano::MERGE_PANO),
        status: None,
        slows_previews: true,
        pauses_checksums: true,
        has_stop: true,
        stop: Some(|e, _| e.merge_pano.stop()),
    },
    // Its progress in the bar; a finished build's report is not running.
    core_row(Kind::PreviewBuilds),
    // Its progress and Cancel in the bar; a finished build's report is not
    // running. Quitting cancels it: the originals are still there to build
    // from again. It goes at the edited previews' pace without slowing them,
    // sharing the cores with their renders at the same priority. Measured on
    // macOS, a 640 px render on 17 threads beside a 17-thread build was still
    // faster than one on two threads with no build (#1351).
    core_row(Kind::EditableBuilds),
    // Stand-ins replace a preview where it shows.
    core_row(Kind::StandIns),
    // Its tile (Subject, Sky, an extension's mask generator), and the status
    // line while a request is in flight, until its reply, error, cancel, the
    // program's crash or hang, disabling or a new photo ends it.
    Row {
        kind: Kind::Selection,
        core: false,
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
        has_stop: true,
        stop: Some(|e, _| e.selection.stop()),
    },
    // Experimental AI Remove: the shape's card on the photo and the Remove
    // drawer, and the status line while a request is in flight.
    Row {
        kind: Kind::AiRemove,
        core: false,
        running: None,
        closing: None,
        status: Some(|e| e.ai_remove.working().map(|text| work("ai-remove", &text))),
        slows_previews: false,
        pauses_checksums: false,
        has_stop: true,
        stop: Some(|e, _| e.ai_remove.stop()),
    },
    // Detail's AI Denoise status line; its model installer is stopped with it.
    core_row(Kind::AiDenoise),
    // The Loupe's load of a finished AI Denoise result.
    core_row(Kind::AiLoupe),
    // Detail's AI Upscale status line; its model installer is stopped with it.
    core_row(Kind::AiUpscale),
    // The Loupe's load of a finished AI Upscale result.
    core_row(Kind::AiUpscaleLoupe),
    core_row(Kind::Auto),
    core_row(Kind::CameraLook),
    core_row(Kind::Upright),
    core_row(Kind::Straighten),
    core_row(Kind::Lensfun),
    core_row(Kind::MetadataReread),
    core_row(Kind::CatalogWork),
    core_row(Kind::Import),
    // A library operation: shown wherever the user is, not only in its offer.
    core_row(Kind::ProfileDownload),
    // An output a command started reports to the command; counts while running
    // and not cancelled.
    core_row(Kind::Outputs),
    // The MIDI listeners and the control socket.
    core_row(Kind::Controls),
    // Extensions' programs.
    core_row(Kind::Extensions),
    // Its own progress in the folder's row.
    Row {
        kind: Kind::FolderSync,
        core: false,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        has_stop: true,
        stop: Some(|e, _| e.stop_folder_sync().into_iter().collect()),
    },
    // Following Edit In's files: nothing shows, and it costs nothing while
    // they rest; its thread drops the system watcher and ends.
    Row {
        kind: Kind::EditInWatch,
        core: false,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        has_stop: true,
        stop: Some(|e, _| vec![task::Stopping::new(e.edit_in.stop_watching())]),
    },
    // Their own spinner and "Preparing previews…"/"Rendering …".
    core_row(Kind::LibraryPreviews),
    // Background XMP sidecar writing and manual Save Metadata to Files.
    core_row(Kind::SidecarWrite),
    // Finding people: its own progress in the top bar, with Stop. Closing doesn't
    // wait: a photo not scanned is scanned next time. Its threads end after the step
    // they are on, dropping what is still asked of them: the scan after its photo,
    // grouping after its step, the People view's faces after the one being cut out;
    // the face models' download is cancelled, to resume next time.
    Row {
        kind: Kind::FindPeople,
        core: false,
        running: Some(|e| e.core.library.as_ref().is_some_and(|l| l.finding_people())),
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        has_stop: true,
        stop: Some(|e, _| {
            let mut stopping = e.core.faces_model.stop();
            stopping.extend(
                e.library_host()
                    .map(|mut library| library.close_people())
                    .unwrap_or_default(),
            );
            stopping
        }),
    },
    // Map tiles are fetched only while the map shows; no status or spinner.
    Row {
        kind: Kind::MapTiles,
        core: false,
        running: None,
        closing: None,
        status: None,
        slows_previews: false,
        pauses_checksums: false,
        has_stop: true,
        stop: Some(|e, _| {
            e.library_host()
                .map(|mut library| library.close_map())
                .unwrap_or_default()
        }),
    },
];

fn running(e: &Editor, row: &Row) -> bool {
    if row.core {
        e.core.core_work_running(row.kind)
    } else {
        row.running.is_some_and(|running| running(e))
    }
}

impl Editor {
    /// The work closing waits for, as the close guard names it: closing would cut
    /// it off, and nothing can be saved in its place.
    pub(in crate::app) fn closing_waits_for(&self) -> Option<Cow<'static, str>> {
        WORK.iter().find_map(|row| {
            if row.core {
                return self.core.core_closing_label(row.kind);
            }
            if row.closing.is_none() || !running(self, row) {
                return None;
            }
            row.closing.map(Cow::Borrowed)
        })
    }
    /// Whether any UI-only work row (Export, Merge to HDR, Merge to Panorama)
    /// is running that slows Library edited previews.
    pub(in crate::app) fn ui_work_slows_previews(&self) -> bool {
        WORK.iter()
            .any(|row| !row.core && row.slows_previews && running(self, row))
    }
    /// What the user started that is still running and has no place of its own
    /// that says so, in the table's order.
    pub(in crate::app) fn running_work(&self) -> Vec<Work> {
        WORK.iter()
            .filter_map(|row| {
                if row.core {
                    self.core.core_work_status(row.kind)
                } else {
                    row.status.and_then(|status| status(self))
                }
            })
            .collect()
    }
    /// Whether heavier file reading runs, which the background catalog readers
    /// (checksums and backfill) pause for.
    pub(in crate::app) fn work_pauses_checksums(&self) -> bool {
        self.reference.loading()
            || WORK
                .iter()
                .any(|row| row.pauses_checksums && running(self, row))
    }
    /// The workers the exit sequence waits for, asked to stop in the table's
    /// order, whether or not they are running (stopping cancelled some already);
    /// none is waited for here.
    pub(in crate::app) fn stop_workers(&mut self, deadline: Instant) -> Vec<task::Stopping> {
        let mut stopping = Vec::new();
        for row in WORK {
            if row.core {
                if row.has_stop {
                    stopping.extend(self.core.stop_core_kind(row.kind, deadline));
                }
            } else if let Some(stop) = row.stop {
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
        .filter(|row| row.has_stop)
        .map(|row| row.kind)
        .collect()
}

#[cfg(test)]
#[path = "work_editor_tests.rs"]
mod editor_tests;
