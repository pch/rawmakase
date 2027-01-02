//! Headless background-work inventory, close-guard labels, edit flush, and
//! shutdown orchestration on [`AppCore`].
use crate::app::core::AppCore;
use crate::app::library::previews::edits::Pace;
use crate::app::shell::messages_state::Work;
use crate::app::task;
use crate::session::Module;
use std::borrow::Cow;
use std::time::{Duration, Instant};

/// How long quitting waits for the edit to save and the stopped workers to end.
/// The preview renderer can wait up to 10 s for one GPU submission, but a quit
/// that hangs is worse than a render cut off; the loaders and exports write
/// through temporary files.
pub const DEADLINE: Duration = Duration::from_secs(3);

/// How saving the open edit before closing ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flushed {
    Saved,
    /// Not saved: the error is in `AppCore::messages`.
    Failed,
    /// Still being saved (or catalog writes were held) when time ran out.
    Late,
}

/// Outcome of a headless [`AppCore::exit_by`] call: worker join accounting and
/// whether any dirty edit finished saving before the deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitOutcome {
    pub waited: task::Waited,
    pub flushed: Flushed,
}

/// A kind of work, for the `work` table's stop order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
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
    AiUpscale,
    AiUpscaleLoupe,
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

/// Core-owned kinds of work in their canonical close/status/stop order.
pub const CORE_KINDS: &[Kind] = &[
    Kind::Loader,
    Kind::Renderer,
    Kind::ReferenceLoader,
    Kind::HdrPreview,
    Kind::HdrHistogram,
    Kind::CurveHistogram,
    Kind::Vectorscope,
    Kind::PresetThumbnails,
    Kind::Batch,
    Kind::FolderChange,
    Kind::FileChange,
    Kind::PreviewBuilds,
    Kind::EditableBuilds,
    Kind::StandIns,
    Kind::AiDenoise,
    Kind::AiLoupe,
    Kind::AiUpscale,
    Kind::AiUpscaleLoupe,
    Kind::Auto,
    Kind::CameraLook,
    Kind::Upright,
    Kind::Straighten,
    Kind::Lensfun,
    Kind::MetadataReread,
    Kind::CatalogWork,
    Kind::Import,
    Kind::ProfileDownload,
    Kind::Outputs,
    Kind::Controls,
    Kind::Extensions,
    Kind::LibraryPreviews,
    Kind::SidecarWrite,
];

/// Whether core-owned work `kind` slows Library edited previews while running.
pub const fn core_kind_slows_previews(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Loader | Kind::PreviewBuilds | Kind::AiDenoise | Kind::AiUpscale | Kind::Outputs
    )
}

/// Whether core-owned work `kind` pauses catalog checksum reads while running.
pub const fn core_kind_pauses_checksums(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Loader | Kind::PreviewBuilds | Kind::EditableBuilds
    )
}

/// Whether core-owned work `kind` has a worker stopped at exit.
pub const fn core_kind_has_stop(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Loader
            | Kind::Renderer
            | Kind::ReferenceLoader
            | Kind::HdrPreview
            | Kind::HdrHistogram
            | Kind::CurveHistogram
            | Kind::Vectorscope
            | Kind::PresetThumbnails
            | Kind::PreviewBuilds
            | Kind::EditableBuilds
            | Kind::StandIns
            | Kind::AiDenoise
            | Kind::AiLoupe
            | Kind::AiUpscale
            | Kind::AiUpscaleLoupe
            | Kind::Lensfun
            | Kind::Outputs
            | Kind::Controls
            | Kind::Extensions
            | Kind::LibraryPreviews
            | Kind::SidecarWrite
    )
}

/// What the close guard calls a manual Save Metadata to Files batch.
pub const SIDECAR_SAVE: &str = "saving metadata to files";
/// What the close guard calls an export or preview a control command started.
pub const OUTPUT: &str = "the output the control socket asked for";
/// What the close guard calls a folder change.
pub const FOLDER_CHANGE: &str = "the folder change";
/// What the close guard calls a file operation.
pub const FILE_CHANGE: &str = "the file operation";
/// What the close guard calls Send To's deliveries still sending files to an
/// export destination.
pub const SENDING: &str = "the files being sent";
/// What the close guard calls Auto Sync writing the other selected photos.
pub const AUTO_SYNC: &str = "Auto Sync";

fn work(key: &'static str, text: &str) -> Work {
    Work {
        key,
        text: text.to_string(),
    }
}

impl AppCore {
    /// Whether core-owned work `kind` is currently running.
    pub fn core_work_running(&self, kind: Kind) -> bool {
        match kind {
            Kind::Loader => self.document.loading(),
            Kind::Batch => self.activity.batch().is_some(),
            Kind::FolderChange => self.activity.is_changing_folder(),
            Kind::FileChange => self.activity.is_changing_files() || self.activity.is_importing(),
            Kind::PreviewBuilds => self.preview_builds.running(),
            Kind::EditableBuilds => self.editable_builds.running(),
            Kind::AiDenoise => self.ai_denoise().busy(),
            Kind::AiUpscale => self.ai_upscale().busy(),
            Kind::Outputs => self.automation.outputs_running(),
            Kind::SidecarWrite => self
                .library
                .as_ref()
                .is_some_and(|l| l.sidecar_writer_busy()),
            _ => false,
        }
    }

    /// Status-line entry for core-owned work `kind`, if running and shown in
    /// the status line.
    pub fn core_work_status(&self, kind: Kind) -> Option<Work> {
        match kind {
            Kind::Auto => self
                .document
                .auto
                .is_running()
                .then(|| work("auto", "Working out Auto settings…")),
            Kind::CameraLook => self.document.camera_look.is_running().then(|| {
                work(
                    "camera look",
                    "Fitting the camera's look to its JPEG preview…",
                )
            }),
            Kind::Upright => self
                .document
                .upright
                .is_running()
                .then(|| work("upright", "Analysing for Upright…")),
            Kind::Straighten => self
                .document
                .straighten
                .is_running()
                .then(|| work("straighten", "Looking for a horizon…")),
            Kind::Lensfun => self
                .lensfun
                .running()
                .map(|job| work("lensfun", job.running_text())),
            Kind::MetadataReread => self.library.as_ref().and_then(|l| {
                if l.reread_is_ready() {
                    Some(work("metadata", "Saving metadata read from files…"))
                } else {
                    l.rereading()
                        .then(|| work("metadata", "Reading metadata from files…"))
                }
            }),
            Kind::CatalogWork => self.catalog_work().map(|text| work("catalog", text)),
            Kind::Import => self
                .importing
                .as_ref()
                .map(|progress| work("import", &progress.text())),
            Kind::ProfileDownload => self
                .profile_download
                .downloading()
                .map(|name| work("profile download", &format!("Downloading {name}…"))),
            Kind::Extensions => {
                let entries = self.extensions.status();
                (!entries.is_empty()).then(|| work("extensions", &entries.join(" · ")))
            }
            Kind::SidecarWrite => {
                let (manual, done, total) = self.library.as_ref()?.sidecar_progress()?;
                // Manual batches draw their own top-bar progress with Stop.
                if manual || total == 0 {
                    return None;
                }
                Some(work(
                    "sidecar",
                    &format!("Writing XMP sidecars ({done} / {total})"),
                ))
            }
            _ => None,
        }
    }

    /// Stops the worker(s) owned directly by [`AppCore`] for `kind`, returning
    /// their join handles.
    pub fn stop_core_kind(&mut self, kind: Kind, deadline: Instant) -> Vec<task::Stopping> {
        match kind {
            Kind::Loader => Vec::from(self.loader.stop()),
            Kind::Renderer => vec![self.renderer.stop()],
            Kind::ReferenceLoader => vec![self.reference_loader.stop()],
            Kind::HdrPreview => vec![self.hdr_preview.stop()],
            Kind::HdrHistogram => vec![self.hdr_histogram.stop()],
            Kind::CurveHistogram => vec![self.curve_histogram.stop()],
            Kind::Vectorscope => self.stop_vectorscopes(),
            Kind::PresetThumbnails => self.stop_thumbnails(),
            Kind::PreviewBuilds => vec![task::Stopping::new(self.preview_builds.close())],
            Kind::EditableBuilds => vec![task::Stopping::new(self.editable_builds.close())],
            Kind::StandIns => Vec::from(self.stop_stand_ins()),
            Kind::AiDenoise => {
                let mut stopping = vec![task::Stopping::new(self.ai_denoise().stop())];
                stopping.extend(self.ai_denoise_model.stop());
                stopping.extend(self.film_dust_model.stop());
                stopping.extend(self.depth_model.stop());
                stopping
            }
            Kind::AiLoupe => vec![self.ai_loupe.stop()],
            Kind::AiUpscale => {
                let mut stopping = vec![task::Stopping::new(self.ai_upscale().stop())];
                stopping.extend(self.ai_upscale_model.stop());
                stopping
            }
            Kind::AiUpscaleLoupe => vec![self.ai_upscale_loupe.stop()],
            Kind::Lensfun => self.lensfun.stop(),
            Kind::Outputs => self.automation.stop_outputs(),
            Kind::Controls => self.controls.stop(),
            Kind::Extensions => self.extensions.stop(deadline),
            Kind::LibraryPreviews => self
                .library
                .as_mut()
                .map(|library| library.close_previews())
                .unwrap_or_default(),
            Kind::SidecarWrite => self
                .library
                .as_mut()
                .map(|library| vec![library.close_sidecar_writer()])
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Close-guard label for core-owned work `kind` if it is running and blocks
    /// closing.
    pub fn core_closing_label(&self, kind: Kind) -> Option<Cow<'static, str>> {
        if !self.core_work_running(kind) {
            return None;
        }
        match kind {
            Kind::Batch => self
                .activity
                .batch()
                .map(|b| Cow::Owned(b.name().to_string())),
            Kind::FolderChange => Some(Cow::Borrowed(FOLDER_CHANGE)),
            Kind::FileChange => Some(Cow::Borrowed(FILE_CHANGE)),
            Kind::Outputs => Some(Cow::Borrowed(OUTPUT)),
            Kind::SidecarWrite => self
                .library
                .as_ref()
                .is_some_and(|l| l.sidecar_manual_running())
                .then_some(Cow::Borrowed(SIDECAR_SAVE)),
            _ => None,
        }
    }

    /// First headless core activity that closing waits for, if any.
    pub fn core_closing_waits_for(&self) -> Option<Cow<'static, str>> {
        CORE_KINDS
            .iter()
            .find_map(|&kind| self.core_closing_label(kind))
    }

    /// Whether any core work is running that slows Library edited previews.
    pub fn core_work_slows_previews(&self) -> bool {
        CORE_KINDS
            .iter()
            .any(|&kind| core_kind_slows_previews(kind) && self.core_work_running(kind))
    }

    /// Whether any core work is running that pauses catalog checksum reads.
    pub fn core_work_pauses_checksums(&self) -> bool {
        CORE_KINDS
            .iter()
            .any(|&kind| core_kind_pauses_checksums(kind) && self.core_work_running(kind))
    }

    /// Preview rendering pace for the Library and editable-preview builds.
    pub fn core_preview_pace(&self, extra_slow: bool) -> Pace {
        if self.module == Module::Library && !extra_slow && !self.core_work_slows_previews() {
            Pace::Full
        } else {
            Pace::Background
        }
    }

    /// Running core background work for a headless status line, in canonical
    /// [`CORE_KINDS`] order.
    pub fn core_running_work(&self) -> Vec<Work> {
        CORE_KINDS
            .iter()
            .filter_map(|&kind| self.core_work_status(kind))
            .collect()
    }

    /// Cancels all in-flight core jobs so they stop at their next check.
    pub fn cancel_core_jobs(&mut self) {
        self.profile_download.cancel();
        self.document.invalidate_load();
        self.document.film_dust_detect.invalidate();
        self.document.film_dust_heal.invalidate();
        self.document.depth_generate.invalidate();
        self.neighbour_prefetch.cancel();
        self.automation.cancel_outputs();
        self.extensions.cancel_requests();
    }

    /// Drops core channel ends that workers wait on.
    pub fn close_core_channels(&mut self) {
        self.updates.close();
        self.controls.close_requests();
        self.extensions.close_channels();
    }

    /// Stops all background workers owned directly by [`AppCore`] in canonical
    /// [`CORE_KINDS`] shutdown order and returns their join handles.
    pub fn stop_core_workers(&mut self, until: Instant) -> Vec<task::Stopping> {
        let mut stopping = Vec::new();
        for &kind in CORE_KINDS {
            stopping.extend(self.stop_core_kind(kind, until));
        }
        stopping
    }

    /// Complete headless exit sequence on [`AppCore`] bounded by `until`:
    /// cancels jobs, closes channels, stops workers, flushes any dirty edit
    /// through autosave, waits for workers, kills remaining extension helpers,
    /// and records clean exit.
    pub fn exit_by(&mut self, until: Instant) -> ExitOutcome {
        self.cancel_core_jobs();
        self.close_core_channels();
        let mut stopping = self.stop_core_workers(until);
        stopping.push(self.session.close());
        let flushed = self.flush_dirty_edit_by(until);
        stopping.push(self.autosave.close());
        let waited = task::wait_for(stopping, until.saturating_duration_since(Instant::now()));
        self.extensions.kill_remaining();
        self.session.mark_clean_exit();
        ExitOutcome { waited, flushed }
    }

    /// Saves any dirty Develop document and drains all queued or failed
    /// background autosaves through the autosave worker, waiting up to `until`.
    ///
    /// Returns [`Flushed::Saved`] only when nothing remains unsaved,
    /// [`Flushed::Late`] if catalog writes are held or autosave is still busy
    /// at `until`, and [`Flushed::Failed`] if saving failed.
    pub fn flush_dirty_edit_by(&mut self, until: Instant) -> Flushed {
        if self.activity.holds_catalog_writes() {
            return Flushed::Late;
        }
        self.finish_gesture_core();
        self.poll_autosave_core();
        let open_needs_save =
            self.save_target_core().is_some() && self.document.edit.save_state().needs_save();
        if !open_needs_save && !self.autosave.busy() && !self.autosave.has_failed() {
            return Flushed::Saved;
        }
        if Instant::now() >= until {
            return Flushed::Late;
        }
        // If an already-in-flight save fails for the first time while draining,
        // retry it once within the original `until` deadline (matching pre-queue
        // behavior), without retrying a job that already failed its retry here.
        let open_already_in_flight = matches!(
            *self.document.edit.save_state(),
            rawmakase_editing::save_state::SaveState::Saving {
                ticket,
                changed: None,
            } if self.autosave.has_in_flight_ticket(ticket)
        );
        let mut submitted_open = !open_already_in_flight;
        if !self.enqueue_open_save() {
            return Flushed::Failed;
        }
        let mut retried_departed = std::collections::HashSet::new();
        let (mut failed_submitted, _, timed_out) =
            self.submit_failed_autosaves_except(&mut retried_departed, until);
        if timed_out {
            return Flushed::Late;
        }
        loop {
            while self.autosave.busy() {
                match self.autosave.wait_until(until) {
                    Some(finished) => self.background_saved_core(finished),
                    None => return Flushed::Late,
                }
            }
            let open_unsaved =
                self.save_target_core().is_some() && self.document.edit.save_state().needs_save();
            let mut resubmitted = false;
            if Instant::now() < until {
                if open_unsaved && !submitted_open {
                    submitted_open = true;
                    if !self.enqueue_open_save() {
                        return Flushed::Failed;
                    }
                    resubmitted = true;
                }
                if self.autosave.has_failed() && failed_submitted {
                    let (ok, any, timed_out) =
                        self.submit_failed_autosaves_except(&mut retried_departed, until);
                    if timed_out {
                        return Flushed::Late;
                    }
                    if !ok {
                        failed_submitted = false;
                    }
                    if any {
                        resubmitted = true;
                    }
                }
            }
            if !resubmitted {
                if !failed_submitted || open_unsaved || self.autosave.has_failed() {
                    return Flushed::Failed;
                }
                return Flushed::Saved;
            }
        }
    }
}
