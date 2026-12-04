//! Headless background-work inventory, close-guard labels, and shutdown
//! orchestration on [`AppCore`].
use crate::app::core::AppCore;
use crate::app::library::previews::edits::Pace;
use crate::app::shell::messages_state::Work;
use crate::app::task;
use crate::session::Module;
use std::borrow::Cow;
use std::time::{Duration, Instant};

/// How long quitting waits for the edit to save and the stopped workers to end.
#[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
pub(in crate::app) const DEADLINE: Duration = Duration::from_secs(3);

/// A kind of work, for the [`crate::app::work`] table's stop order.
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
    MapTiles,
}

/// What the close guard calls a manual Save Metadata to Files batch.
pub(in crate::app) const SIDECAR_SAVE: &str = "saving metadata to files";
/// What the close guard calls an export or preview a control command started.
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

#[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
fn work(key: &'static str, text: &str) -> Work {
    Work {
        key,
        text: text.to_string(),
    }
}

#[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
impl AppCore {
    /// First headless core activity that closing waits for, if any.
    pub(in crate::app) fn core_closing_waits_for(&self) -> Option<Cow<'static, str>> {
        if let Some(batch) = self.activity.batch() {
            return Some(Cow::Owned(batch.name().to_string()));
        }
        if self.activity.is_changing_folder() {
            return Some(Cow::Borrowed(FOLDER_CHANGE));
        }
        if self.activity.is_changing_files() {
            return Some(Cow::Borrowed(FILE_CHANGE));
        }
        if self.automation.outputs_running() {
            return Some(Cow::Borrowed(OUTPUT));
        }
        if self
            .library
            .as_ref()
            .is_some_and(|l| l.sidecar_manual_running())
        {
            return Some(Cow::Borrowed(SIDECAR_SAVE));
        }
        None
    }

    /// Whether any core work is running that slows Library edited previews.
    pub(in crate::app) fn core_work_slows_previews(&self) -> bool {
        self.document.loading()
            || self.preview_builds.running()
            || self.ai_denoise().busy()
            || self.automation.outputs_running()
    }

    /// Whether any core work is running that pauses catalog checksum reads.
    pub(in crate::app) fn core_work_pauses_checksums(&self) -> bool {
        self.document.loading() || self.preview_builds.running() || self.editable_builds.running()
    }

    /// Preview rendering pace for the Library and editable-preview builds.
    pub(in crate::app) fn core_preview_pace(&self, extra_slow: bool) -> Pace {
        if self.module == Module::Library && !extra_slow && !self.core_work_slows_previews() {
            Pace::Full
        } else {
            Pace::Background
        }
    }

    /// Running core background work for a headless status line.
    pub(in crate::app) fn core_running_work(&self) -> Vec<Work> {
        let mut out = Vec::new();
        if self.document.auto.is_running() {
            out.push(work("auto", "Working out Auto settings…"));
        }
        if self.document.camera_look.is_running() {
            out.push(work(
                "camera look",
                "Fitting the camera's look to its JPEG preview…",
            ));
        }
        if self.document.upright.is_running() {
            out.push(work("upright", "Analysing for Upright…"));
        }
        if self.document.straighten.is_running() {
            out.push(work("straighten", "Looking for a horizon…"));
        }
        if let Some(job) = self.lensfun.running() {
            out.push(work("lensfun", job.running_text()));
        }
        if self.library.as_ref().is_some_and(|l| l.rereading()) {
            out.push(work("metadata", "Reading metadata from files…"));
        }
        if let Some(text) = self.catalog_work() {
            out.push(work("catalog", text));
        }
        if let Some(progress) = self.importing.as_ref() {
            out.push(work("import", &progress.text()));
        }
        if let Some(name) = self.profile_download.downloading() {
            out.push(work("profile download", &format!("Downloading {name}…")));
        }
        let ext = self.extensions.status();
        if !ext.is_empty() {
            out.push(work("extensions", &ext.join(" · ")));
        }
        if let Some((manual, done, total)) = self
            .library
            .as_ref()
            .and_then(|library| library.sidecar_progress())
            && !manual
            && total > 0
        {
            out.push(work(
                "sidecar",
                &format!("Writing XMP sidecars ({done} / {total})"),
            ));
        }
        out
    }

    /// Cancels all in-flight core jobs so they stop at their next check.
    pub(in crate::app) fn cancel_core_jobs(&mut self) {
        self.profile_download.cancel();
        self.document.invalidate_load();
        self.neighbour_prefetch.cancel();
        self.automation.cancel_outputs();
        self.extensions.cancel_requests();
    }

    /// Drops core channel ends that workers wait on.
    pub(in crate::app) fn close_core_channels(&mut self) {
        self.updates.close();
        self.controls.close_requests();
        self.extensions.close_channels();
    }

    /// Stops all background workers owned directly by [`AppCore`] in shutdown
    /// order and returns their join handles.
    pub(in crate::app) fn stop_core_workers(&mut self, until: Instant) -> Vec<task::Stopping> {
        let mut stopping = Vec::new();
        stopping.extend(self.loader.stop());
        stopping.push(self.renderer.stop());
        stopping.push(self.reference_loader.stop());
        stopping.push(self.hdr_preview.stop());
        stopping.push(self.hdr_histogram.stop());
        stopping.push(self.curve_histogram.stop());
        stopping.extend(self.stop_vectorscopes());
        stopping.extend(self.stop_thumbnails());
        stopping.push(task::Stopping::new(self.preview_builds.close()));
        stopping.push(task::Stopping::new(self.editable_builds.close()));
        stopping.extend(self.stop_stand_ins());
        stopping.push(task::Stopping::new(self.ai_denoise().stop()));
        stopping.extend(self.ai_denoise_model.stop());
        stopping.push(self.ai_loupe.stop());
        stopping.extend(self.lensfun.stop());
        stopping.extend(self.automation.stop_outputs());
        stopping.extend(self.controls.stop());
        stopping.extend(self.extensions.stop(until));
        if let Some(library) = self.library.as_mut() {
            stopping.extend(library.close_previews());
            stopping.push(library.close_sidecar_writer());
        }
        stopping
    }

    /// Complete headless exit sequence on [`AppCore`] bounded by `until`:
    /// cancels jobs, closes channels, stops workers, flushes any dirty edit
    /// through autosave, waits for workers, kills remaining extension helpers,
    /// and records clean exit.
    pub(in crate::app) fn exit_by(&mut self, until: Instant) -> task::Waited {
        self.cancel_core_jobs();
        self.close_core_channels();
        let mut stopping = self.stop_core_workers(until);
        self.flush_dirty_edit_by(until);
        stopping.push(self.autosave.close());
        let waited = task::wait_for(stopping, until.saturating_duration_since(Instant::now()));
        self.extensions.kill_remaining();
        self.session.mark_clean_exit();
        waited
    }

    /// Saves a dirty Develop document through the background autosave worker
    /// if one is pending, waiting up to `until`.
    pub(in crate::app) fn flush_dirty_edit_by(&mut self, until: Instant) {
        if self.activity.holds_catalog_writes() {
            return;
        }
        self.finish_gesture_core();
        if self.document.edit.save_state().needs_save() {
            if let Some(completion) = self.autosave.wait_until(until) {
                self.background_saved_core(completion);
            }
            if self.autosave.busy() {
                return;
            }
        }
        if let Some(Ok(job)) = self.start_save_core() {
            let ticket = job.edit.ticket;
            let submitted = self
                .autosave
                .submit(job, &self.wake)
                .or_else(|job| self.autosave.submit(*job, &self.wake));
            if submitted.is_err() {
                self.save_failed_core(ticket, "the autosave thread could not start".into());
                return;
            }
            if let Some(completion) = self.autosave.wait_until(until) {
                self.background_saved_core(completion);
            }
        }
    }
}
