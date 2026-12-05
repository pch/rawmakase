//! Canonical production tick, work-table, close-guard, and bounded shutdown
//! drivers over the interim [`FrontendHost`] seam.
//!
//! Both `egui` (`Editor`) and native macOS (`HeadlessHost`) execute the exact
//! same ordered `WORK` table, two-tier tick sequence, control-socket drain,
//! close-guard evaluation, and `docs/shutdown.md` exit sequence. As Milestones
//! 2–4 promote the remaining frontend controllers into `crates/rawmakase-app`,
//! their [`FrontendHost`] hook methods are deleted until Milestone 4 removes
//! [`FrontendHost`] completely.
use crate::app::core::AppCore;
use crate::app::shell::automation::hub::{Msg, Waiting};
use crate::app::shell::close::{CloseDecision, CloseOutcome, PendingModal, QuitDecision};
use crate::app::shell::commands::reply::{Outcome, Reply, State};
use crate::app::shell::commands::types::{Command, Error, Operation, Result, Source, Until};
use crate::app::shell::commands_core::{CoreCommandOutcome, ViewCommandState};
use crate::app::shell::host::{HostState, TickSchedule};
use crate::app::shell::messages_state::Work;
use crate::app::shell::updates_state::{Download, Reply as UpdateReply};
use crate::app::task;
use crate::app::work_core::{
    AUTO_SYNC, DEADLINE, Flushed, Kind, SENDING, core_kind_has_stop, core_kind_pauses_checksums,
    core_kind_slows_previews,
};
use crate::session::Module;
use std::borrow::Cow;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What the close guard calls Merge to HDR while it runs.
pub(crate) const MERGE_HDR: &str = "Merge to HDR";
/// What the close guard calls Merge to Panorama while it runs.
pub(crate) const MERGE_PANO: &str = "Merge to Panorama";
/// How long quitting waits for temporary files of cut-off exports to be deleted.
const CLEANUP: Duration = Duration::from_millis(500);

/// One row in the single canonical [`WORK`] table.
#[derive(Clone, Copy, Debug)]
pub struct WorkRow {
    pub kind: Kind,
    pub core: bool,
    pub(crate) closing: Option<&'static str>,
    pub(crate) slows_previews: bool,
    pub(crate) pauses_checksums: bool,
    pub(crate) has_stop: bool,
}

const fn core_row(kind: Kind) -> WorkRow {
    WorkRow {
        kind,
        core: true,
        closing: None,
        slows_previews: core_kind_slows_previews(kind),
        pauses_checksums: core_kind_pauses_checksums(kind),
        has_stop: core_kind_has_stop(kind),
    }
}

const fn frontend_row(
    kind: Kind,
    closing: Option<&'static str>,
    slows_previews: bool,
    pauses_checksums: bool,
    has_stop: bool,
) -> WorkRow {
    WorkRow {
        kind,
        core: false,
        closing,
        slows_previews,
        pauses_checksums,
        has_stop,
    }
}

/// Every kind of background work in the canonical order closing names them,
/// the status line lists them, and quitting stops them (`docs/shutdown.md`).
pub const WORK: &[WorkRow] = &[
    core_row(Kind::Loader),
    core_row(Kind::Renderer),
    core_row(Kind::ReferenceLoader),
    core_row(Kind::HdrPreview),
    core_row(Kind::HdrHistogram),
    core_row(Kind::CurveHistogram),
    core_row(Kind::Vectorscope),
    core_row(Kind::PresetThumbnails),
    frontend_row(Kind::Export, Some("the export"), true, true, true),
    frontend_row(Kind::Sending, Some(SENDING), false, false, false),
    core_row(Kind::Batch),
    frontend_row(Kind::AutoSync, Some(AUTO_SYNC), false, false, true),
    core_row(Kind::FolderChange),
    core_row(Kind::FileChange),
    frontend_row(Kind::MergeHdr, Some(MERGE_HDR), true, true, true),
    frontend_row(Kind::MergePano, Some(MERGE_PANO), true, true, true),
    core_row(Kind::PreviewBuilds),
    core_row(Kind::EditableBuilds),
    core_row(Kind::StandIns),
    frontend_row(Kind::Selection, None, false, false, true),
    frontend_row(Kind::AiRemove, None, false, false, true),
    core_row(Kind::AiDenoise),
    core_row(Kind::AiLoupe),
    core_row(Kind::Auto),
    core_row(Kind::CameraLook),
    core_row(Kind::Upright),
    core_row(Kind::Straighten),
    core_row(Kind::Lensfun),
    core_row(Kind::MetadataReread),
    core_row(Kind::CatalogWork),
    core_row(Kind::Import),
    core_row(Kind::ProfileDownload),
    core_row(Kind::Outputs),
    core_row(Kind::Controls),
    core_row(Kind::Extensions),
    frontend_row(Kind::FolderSync, None, false, false, true),
    frontend_row(Kind::EditInWatch, None, false, false, true),
    core_row(Kind::LibraryPreviews),
    core_row(Kind::SidecarWrite),
    frontend_row(Kind::MapTiles, None, false, false, true),
];

/// Interim host trait bridging `AppCore` and frontends (`egui`'s `Editor` and
/// macOS's `HeadlessHost`) until Milestones 2–4 promote the remaining
/// controllers into `crates/rawmakase-app`.
pub trait FrontendHost {
    fn core(&mut self) -> &mut AppCore;
    fn core_ref(&self) -> &AppCore;

    // --- Frontend work rows (M2–M4) ---
    fn frontend_work_running(&self, _kind: Kind) -> bool {
        false
    }
    fn frontend_work_status(&self, _kind: Kind) -> Option<Work> {
        None
    }
    fn frontend_stop_work(&mut self, _kind: Kind, _deadline: Instant) -> Vec<task::Stopping> {
        Vec::new()
    }

    // --- Close-guard & exit hooks ---
    fn has_library_drafts(&self) -> bool {
        false
    }
    fn commit_library_drafts(&mut self) -> bool {
        true
    }
    fn discard_library_drafts(&mut self) {}
    fn commit_snapshot_rename(&mut self) {}
    fn finish_gesture(&mut self) {
        let core = self.core();
        core.finish_gesture_core();
        let _ = core.sync_undo_core();
    }
    fn auto_sync_busy(&self) -> bool {
        false
    }
    fn stop_file_ops(&mut self) {}
    fn cancel_frontend_close_work(&mut self, _waits_for: Option<&str>) {}
    fn cancel_frontend_jobs(&mut self) {
        self.core().preview.task.invalidate();
    }
    fn remember_place_and_zoom(&mut self) {
        let core = self.core();
        core.remember_place_core();
        let _ = core.save_session_core();
    }
    fn remove_unfinished_exports(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        None
    }

    // --- Control commands, extensions, and tick hooks ---
    /// Executes a command that [`AppCore::execute_core_operation`] did not
    /// handle directly. Default returns a structured `"unsupported_in_frontend"`
    /// error immediately so callers never time out waiting for an unpromoted
    /// controller (`egui`'s `Editor` overrides this).
    fn handle_frontend_command(&mut self, _command: Command, _source: Source) -> Result<Outcome> {
        Err(Error::new(
            "unsupported_in_frontend",
            "This command is not supported in this frontend yet",
        ))
    }
    fn handle_open_develop_photo(&mut self, photo: crate::catalog::PhotoId) -> Result<Outcome> {
        if self.core().open_catalog_photo_headless(photo) {
            Ok(Outcome::Empty)
        } else {
            Err(Error::new("not_ready", "Could not open photo in Develop"))
        }
    }
    fn handle_control_messages(&mut self, messages: Vec<Msg>) -> Result<Outcome> {
        let mut last = Outcome::Empty;
        for msg in messages {
            match msg {
                Msg::Command(cmd) => {
                    last = execute_driver_command(self, cmd, Source::Socket)?;
                }
                Msg::Request(_) | Msg::Legacy(_) => {
                    return Err(Error::new(
                        "unsupported_in_frontend",
                        "This control message is not supported in this frontend yet",
                    ));
                }
            }
        }
        Ok(last)
    }
    fn command_state(&mut self) -> State {
        self.core().command_state_core(ViewCommandState::default())
    }
    fn wait_condition_holds(&self, until: Until) -> bool {
        let core = self.core_ref();
        match until {
            Until::Loaded(id) => {
                let develop = core.module == Module::Develop && core.document.metadata.is_some();
                let photo = develop.then_some(core.document.catalog_photo).flatten();
                let loaded = develop && core.document.full().is_some() && !core.document.loading();
                let failed = core.preview.failed && core.document.catalog_photo == Some(id);
                photo.is_some_and(|p| p != id) || (loaded && photo == Some(id)) || failed
            }
            Until::Job(id) => core.automation.job_finished(id),
        }
    }
    fn extensions_frame_at(&mut self, now: Instant) {
        self.core().extensions_frame_headless_at(now);
    }
    fn drain_events(&mut self) {
        self.core().drain_and_handle_headless_events();
    }
    fn tick_ungated_after_events(&mut self, _host: HostState) {}
    fn tick_gestures(&mut self, host: HostState) {
        let _ = self.core().tick_gestures_core(host);
    }
    fn sync_undo(&mut self) {
        let _ = self.core().sync_undo_core();
    }
    fn run_auto_sync(&mut self) {}
    fn save_when_due_at(&mut self, now: Instant) {
        if self.core().autosave_core_at(now) {
            self.core().flush_headless();
        }
    }
    fn watch_sent_at(&mut self, _now: Instant) {}
    fn reconcile_view(&mut self) {}
    fn tick_visible_before_frame(&mut self) {
        let extra_slow = ui_work_slows_previews(self);
        let extra_checksums = ui_work_pauses_checksums(self);
        let core = self.core();
        core.poll_update_replies_core();
        core.tick_visible_core(true, extra_checksums, extra_slow);
    }
    fn tick_visible_after_frame(&mut self) {}
}

/// Bare headless host wrapping `&mut AppCore` with all default no-op hooks and
/// `"unsupported_in_frontend"` fallback for unpromoted M2–M4 commands.
pub struct HeadlessHost<'a>(pub &'a mut AppCore);

impl FrontendHost for HeadlessHost<'_> {
    fn core(&mut self) -> &mut AppCore {
        self.0
    }
    fn core_ref(&self) -> &AppCore {
        self.0
    }
}

fn row_running<H: FrontendHost + ?Sized>(host: &H, row: &WorkRow) -> bool {
    if row.core {
        host.core_ref().core_work_running(row.kind)
    } else {
        host.frontend_work_running(row.kind)
    }
}

/// The first work blocking window close in canonical [`WORK`] order.
pub fn closing_waits_for<H: FrontendHost + ?Sized>(host: &H) -> Option<Cow<'static, str>> {
    WORK.iter().find_map(|row| {
        if row.core {
            return host.core_ref().core_closing_label(row.kind);
        }
        if row.closing.is_none() || !row_running(host, row) {
            return None;
        }
        row.closing.map(Cow::Borrowed)
    })
}

/// Whether any non-core work row currently running slows Library edited previews.
pub fn ui_work_slows_previews<H: FrontendHost + ?Sized>(host: &H) -> bool {
    WORK.iter()
        .any(|row| !row.core && row.slows_previews && row_running(host, row))
}

/// Whether any non-core work row currently running pauses catalog checksum reads.
pub fn ui_work_pauses_checksums<H: FrontendHost + ?Sized>(host: &H) -> bool {
    WORK.iter()
        .any(|row| !row.core && row.pauses_checksums && row_running(host, row))
}

/// Whether any work row (core or frontend) pauses catalog checksum reads.
pub fn work_pauses_checksums<H: FrontendHost + ?Sized>(host: &H) -> bool {
    WORK.iter()
        .any(|row| row.pauses_checksums && row_running(host, row))
}

/// Running work items for the status line in canonical [`WORK`] order.
pub fn running_work<H: FrontendHost + ?Sized>(host: &H) -> Vec<Work> {
    WORK.iter()
        .filter_map(|row| {
            if row.core {
                host.core_ref().core_work_status(row.kind)
            } else {
                host.frontend_work_status(row.kind)
            }
        })
        .collect()
}

/// Stops every worker in canonical [`WORK`] order without waiting yet.
pub fn stop_workers<H: FrontendHost + ?Sized>(
    host: &mut H,
    deadline: Instant,
) -> Vec<task::Stopping> {
    let mut stopping = Vec::new();
    for row in WORK {
        if row.core {
            if row.has_stop {
                stopping.extend(host.core().stop_core_kind(row.kind, deadline));
            }
        } else if row.has_stop {
            stopping.extend(host.frontend_stop_work(row.kind, deadline));
        }
    }
    stopping
}

/// The kinds of work quitting stops, in canonical order (for stop-order tests).
pub fn stopped_kinds() -> Vec<Kind> {
    WORK.iter()
        .filter(|row| row.has_stop)
        .map(|row| row.kind)
        .collect()
}

/// Whether quitting now would cut off blocking work or lose an unsaved edit or draft.
pub fn quitting_would_cut_off_work<H: FrontendHost + ?Sized>(host: &H) -> bool {
    closing_waits_for(host).is_some()
        || host.core_ref().document.edit.save_state().needs_save()
        || host.has_library_drafts()
}

/// Flushes library drafts, snapshot rename, open gesture, and dirty edit up to `until`.
pub fn flush_by<H: FrontendHost + ?Sized>(host: &mut H, until: Instant) -> Flushed {
    if host.core_ref().activity.holds_catalog_writes() {
        return Flushed::Late;
    }
    if !host.commit_library_drafts() {
        return Flushed::Failed;
    }
    host.commit_snapshot_rename();
    host.finish_gesture();
    match host.core().flush_dirty_edit_by(until) {
        Flushed::Saved => {}
        other => return other,
    }
    if host.auto_sync_busy() {
        return Flushed::Late;
    }
    Flushed::Saved
}

/// Evaluates a host window-close or quit request through the close guard.
pub fn on_close_requested<H: FrontendHost + ?Sized>(host: &mut H, now: Instant) -> QuitDecision {
    match host.core().close.on_close_requested() {
        CloseDecision::AskQuit => QuitDecision::Defer(PendingModal::ConfirmQuit),
        CloseDecision::Evaluate { anyway } => {
            let until = now + DEADLINE;
            host.stop_file_ops();
            let outcome = if !anyway && closing_waits_for(host).is_some() {
                CloseOutcome::WaitingForWork
            } else if anyway && host.core_ref().activity.is_changing_files() {
                CloseOutcome::Ready
            } else {
                match flush_by(host, until) {
                    Flushed::Saved => CloseOutcome::Ready,
                    Flushed::Late => CloseOutcome::SaveLate,
                    Flushed::Failed => CloseOutcome::SaveFailed,
                }
            };
            host.core().close.evaluate_decision(outcome, until)
        }
    }
}

/// Records the user's answer to "Quit RAWmakase?".
pub fn answer_quit_prompt<H: FrontendHost + ?Sized>(
    host: &mut H,
    quit: bool,
) -> Option<QuitDecision> {
    host.core()
        .close
        .answer_quit(quit)
        .then_some(QuitDecision::ExitNow)
}

/// Cancels blocking work for "Close anyway" / "Cancel it and close" / "Stop sending and close".
pub fn close_anyway_from_pending_work<H: FrontendHost + ?Sized>(host: &mut H) -> QuitDecision {
    let waits_for = closing_waits_for(host);
    host.core().automation.cancel_outputs();
    host.cancel_frontend_close_work(waits_for.as_deref());
    if let Some(library) = &mut host.core().library {
        library.cancel_sidecar_save();
    }
    host.core().close.request_close_anyway();
    QuitDecision::ExitNow
}

/// Drops unsaved edits and library drafts for "Close without saving".
pub fn close_without_saving_from_pending_work<H: FrontendHost + ?Sized>(
    host: &mut H,
) -> QuitDecision {
    host.core().document.edit.forget_unsaved_changes();
    host.discard_library_drafts();
    host.core().close.close_without_saving();
    QuitDecision::ExitNow
}

/// Polls whether the close guard wants the host to close the window now.
pub fn poll_quit_decision<H: FrontendHost + ?Sized>(host: &mut H) -> Option<QuitDecision> {
    if host.core().close.take_host_close_request() {
        return Some(QuitDecision::ExitNow);
    }
    if host.core_ref().close.is_waiting_for_work()
        && closing_waits_for(host).is_none()
        && !host.core_ref().autosave.busy()
    {
        host.core().close.finish_waiting_for_work();
        return Some(QuitDecision::ExitNow);
    }
    None
}

/// Runs the bounded `docs/shutdown.md` exit sequence with the deadline carried
/// from the close guard (or `now + DEADLINE` on a direct quit).
pub fn exit<H: FrontendHost + ?Sized>(host: &mut H) -> task::Waited {
    let until = host
        .core()
        .close
        .take_deadline()
        .unwrap_or_else(|| Instant::now() + DEADLINE);
    exit_by(host, until)
}

/// Runs the complete `docs/shutdown.md` exit sequence bounded by `until`.
pub fn exit_by<H: FrontendHost + ?Sized>(host: &mut H, until: Instant) -> task::Waited {
    host.core().cancel_core_jobs();
    host.cancel_frontend_jobs();
    host.core().close_core_channels();
    let mut stopping = stop_workers(host, until);
    match flush_by(host, until) {
        Flushed::Saved => {}
        Flushed::Failed => eprintln!("{}", host.core_ref().messages.line()),
        Flushed::Late if host.auto_sync_busy() && !host.core_ref().autosave.busy() => {
            eprintln!("Auto Sync's last steps were not written to the other photos");
        }
        Flushed::Late => eprintln!("Edits not saved: the catalog did not answer in time"),
    }
    host.remember_place_and_zoom();
    stopping.push(host.core().autosave.close());
    let waited = task::wait_for(stopping, until.saturating_duration_since(Instant::now()));
    host.core().extensions.kill_remaining();
    if let Some(cleanup) = host.remove_unfinished_exports() {
        let removing = std::thread::Builder::new()
            .name("remove-unfinished".into())
            .spawn(cleanup)
            .ok();
        task::wait_for(vec![task::Stopping::new(removing)], CLEANUP);
    }
    host.core().session.mark_clean_exit();
    waited
}

/// Executes a command through core first, routing unhandled operations to
/// [`FrontendHost::handle_frontend_command`].
pub fn execute_driver_command<H: FrontendHost + ?Sized>(
    host: &mut H,
    command: Command,
    source: Source,
) -> Result<Outcome> {
    match host.core().execute_core_operation(command) {
        CoreCommandOutcome::Handled(res) => res,
        CoreCommandOutcome::HandledOpenDevelop(photo) => host.handle_open_develop_photo(photo),
        CoreCommandOutcome::Frontend(cmd) => host.handle_frontend_command(cmd, source),
    }
}

/// Drains up to 128 incoming control-socket/adapter messages from `Kind::Controls`
/// and answers pending `Wait` requests at `now`.
pub fn control_commands_at<H: FrontendHost + ?Sized>(host: &mut H, now: Instant) {
    let messages: Vec<_> = host.core().controls.rx.try_iter().take(128).collect();
    let full = messages.len() == 128;
    for message in messages {
        match message {
            Msg::Request(request) => {
                if !request.begin() {
                    continue;
                }
                if let Some(refused) = adapter_refused(host.core_ref(), request.adapter.as_deref())
                {
                    let _ = request.reply.send(Err(refused));
                    continue;
                }
                if let [
                    Msg::Command(Command {
                        operation: Operation::Wait(until, time),
                        ..
                    }),
                ] = request.messages[..]
                {
                    host.core().controls.waits.push(Waiting {
                        until,
                        adapter: request.adapter,
                        stop: request.stop,
                        reply: request.reply,
                        deadline: now + time,
                    });
                    continue;
                }
                let result = host.handle_control_messages(request.messages);
                let state = host.command_state();
                let _ = request.reply.send(result.map(|result| Reply {
                    state,
                    result,
                    status: "applied",
                }));
            }
            message => {
                if let Err(error) = host.handle_control_messages(vec![message]) {
                    host.core()
                        .messages
                        .warn(format!("Control surface: {}", error.message));
                }
            }
        }
    }
    if full {
        host.core().schedule_frame();
    }
    answer_waits_at(host, now);
}

fn adapter_refused(core: &AppCore, adapter: Option<&str>) -> Option<Error> {
    let adapter = adapter?;
    (!core.extensions.adapter_enabled(adapter)).then(|| {
        Error::new(
            "adapter_disabled",
            format!(
                "{adapter} is not an enabled control adapter; enable its extension in Preferences > Extensions"
            ),
        )
    })
}

fn answer_waits_at<H: FrontendHost + ?Sized>(host: &mut H, now: Instant) {
    let mut waiting = Vec::new();
    for wait in std::mem::take(&mut host.core().controls.waits) {
        if wait.stop.load(Ordering::SeqCst) {
            let _ = wait
                .reply
                .send(Err(Error::new("disabled", "External control is disabled")));
            continue;
        }
        if let Some(refused) = adapter_refused(host.core_ref(), wait.adapter.as_deref()) {
            let _ = wait.reply.send(Err(refused));
            continue;
        }
        let holds = host.wait_condition_holds(wait.until);
        if holds || now >= wait.deadline {
            let state = host.command_state();
            let _ = wait.reply.send(Ok(Reply {
                state,
                result: Outcome::Empty,
                status: if holds { "applied" } else { "timed_out" },
            }));
        } else {
            waiting.push(wait);
        }
    }
    if let Some(next) = waiting.iter().map(|w| w.deadline).min() {
        host.core().schedule_at(next);
    }
    host.core().controls.waits = waiting;
}

/// Runs the ungated tier of the canonical production tick (even while occluded
/// or minimized).
pub fn tick_ungated<H: FrontendHost + ?Sized>(host: &mut H, state: HostState) {
    control_commands_at(host, state.now);
    host.extensions_frame_at(state.now);
    host.drain_events();
    host.tick_ungated_after_events(state);
    host.tick_gestures(state);
    host.sync_undo();
    host.run_auto_sync();
    host.save_when_due_at(state.now);
    host.watch_sent_at(state.now);
    let extra_slow = ui_work_slows_previews(host);
    host.core().tick_ungated_maintenance(state.now, extra_slow);
    host.reconcile_view();
}

/// Runs one canonical two-tier production tick over `host`, returning the next
/// [`TickSchedule`].
pub fn tick<H: FrontendHost + ?Sized>(host: &mut H, state: HostState) -> TickSchedule {
    let prev_now = host.core().begin_tick(state);
    tick_ungated(host, state);
    if state.visible {
        host.tick_visible_before_frame();
        host.tick_visible_after_frame();
    }
    host.core().end_tick(prev_now, state.now)
}

impl AppCore {
    /// Polls replies from the background update checker/downloader and requests
    /// a close-without-asking when Restart to Update finishes staging.
    pub fn poll_update_replies_core(&mut self) {
        let updates = &mut self.updates;
        let Some(replies) = &updates.replies else {
            return;
        };
        let mut install = false;
        loop {
            let reply = match replies.try_recv() {
                Ok(reply) => reply,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    updates.checker_gone();
                    break;
                }
            };
            match reply {
                UpdateReply::Checked {
                    found,
                    installable,
                    manual,
                } => {
                    match &found {
                        Ok(Some(release)) => {
                            if updates.available.as_ref() != Some(release) {
                                updates.download_generation =
                                    updates.download_generation.wrapping_add(1);
                                updates.dismissed = false;
                                updates.download = Download::Idle;
                            }
                            updates.available = Some(release.clone());
                        }
                        Ok(None) => {
                            if updates.available.is_some() {
                                updates.download_generation =
                                    updates.download_generation.wrapping_add(1);
                                updates.download = Download::Idle;
                            }
                            updates.available = None;
                        }
                        Err(_) => {}
                    }
                    updates.unsupported = installable.err();
                    if manual {
                        updates.manual = Some(Some(found.map(|_| ())));
                    }
                }
                UpdateReply::Progress {
                    generation,
                    received,
                    total,
                } => {
                    if generation == updates.download_generation {
                        updates.download = Download::Downloading(received, total);
                    }
                }
                UpdateReply::Downloaded { generation, result } => {
                    if generation == updates.download_generation {
                        updates.download = match result {
                            Ok(()) => Download::Ready,
                            Err(e) => Download::Failed(e),
                        };
                    }
                }
                UpdateReply::Installing { result: Ok(()), .. } => install = true,
                UpdateReply::Installing {
                    generation,
                    result: Err(e),
                } => {
                    if generation == updates.download_generation {
                        updates.download = Download::Failed(e);
                    }
                }
            }
        }
        if install {
            self.close.confirm_for_restart();
            self.close.request_host_close();
        }
    }

    /// Pumps extension host deadlines, idle-stop timers, and lost deliveries
    /// headlessly (refusing unpromoted M2–M4 extension requests cleanly).
    pub fn extensions_frame_headless_at(&mut self, now: Instant) {
        use crate::app::extensions::host::{Answer, Outcome as ExtOutcome};
        let lost = self.extensions.take_lost_deliveries();
        for outcome in lost {
            if let ExtOutcome::Message { level, text } = outcome {
                use rawmakase_extensions::protocol::method::Level;
                match level {
                    Level::Info => self.messages.note(text),
                    Level::Warning => self.messages.warn(text),
                    Level::Error => self.messages.fail(text),
                }
            }
        }
        if !self.extensions.active() {
            return;
        }
        let mut host = std::mem::take(&mut self.extensions);
        let mut outcomes = Vec::new();
        let next = host.poll(
            now,
            &mut |_call| {
                Answer::Now(Err(rawmakase_extensions::protocol::RemoteError::new(
                    rawmakase_extensions::protocol::ErrorCode::Unavailable,
                    "unsupported_in_frontend",
                )))
            },
            &mut outcomes,
        );
        outcomes.extend(host.take_lost_deliveries());
        self.extensions = host;
        self.sync_extension_commands_core();
        for outcome in outcomes {
            if let ExtOutcome::Message { level, text } = outcome {
                use rawmakase_extensions::protocol::method::Level;
                match level {
                    Level::Info => self.messages.note(text),
                    Level::Warning => self.messages.warn(text),
                    Level::Error => self.messages.fail(text),
                }
            }
        }
        if let Some(next) = next {
            self.schedule_at(next);
        }
    }

    /// Records the active catalog place and zoom level into `self.session`.
    pub fn remember_place_core(&mut self) {
        use crate::app::preferences::session::CatalogPlace;
        let (place, layout) = if let Some(library) = &self.library {
            let develop = self.module == Module::Develop && self.document.catalog_photo.is_some();
            (
                CatalogPlace {
                    source: library.source_key(),
                    photo: if develop {
                        self.document.catalog_photo
                    } else {
                        library.selected()
                    },
                    module: if develop {
                        Module::Develop
                    } else {
                        Module::Library
                    },
                },
                Some(self.session.layout().clone()),
            )
        } else {
            (CatalogPlace::default(), None)
        };
        let _ = self.session.remember_place(place, layout, false);
        self.session.zoom_level = Some(self.preview.zoom.level);
    }

    /// Writes core-owned preferences and place to `session.json` when a session
    /// file is configured.
    pub fn save_session_core(&self) -> anyhow::Result<()> {
        let path = self
            .library
            .as_ref()
            .map(|l| {
                let crate::catalog::CatalogLocation::File(path) = l.session.catalog().location();
                path.clone()
            })
            .or_else(|| self.document.path.clone());
        self.session.write(
            crate::app::preferences::session::Session {
                panels: self.panels,
                no_update_checks: !self.updates.automatic,
                confirm_quit: self.close.confirm_quit(),
                skipped_version: self.updates.skipped.clone(),
                no_lensfun_suggestions: !self.lensfun.suggest,
                dismissed_community_profiles: self.profile_download.dismissed().clone(),
                hidden_profile_groups: self.profile_menu.hidden_groups.clone(),
                favorite_profiles: self.profile_menu.favorites.clone(),
                preset_list: self.presets.view == crate::app::presets::data::PresetView::List,
                look_list: self.looks.view == crate::app::presets::data::PresetView::List,
                raw_defaults: self.raw_defaults().settings().clone(),
                standard_preview_size: Some(self.preview_builds.standard_size),
                decoded_cache_size_gib: Some((self.libraries.decoded.limit() >> 30) as u32),
                thumbnail_cache_size_mib: Some(
                    (crate::catalog_environment::previews().thumbnail_budget() >> 20) as u32,
                ),
                decoded_cache_folder: self.libraries.decoded.folder(),
                one_to_one_discard_days: Some(
                    self.preview_builds.discard_one_to_one_after.unwrap_or(0),
                ),
                ai_denoise_neural_engine: self.ai_denoise().neural_engine(),
                ..Default::default()
            },
            path,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::core::BootstrapConfig;
    use crate::app::shell::commands::types::Action;
    use crate::app::shell::host::{HostDialogResult, noop_wake};
    use crate::app::worker::RenderBackend;
    use std::sync::Arc;

    fn test_bootstrapped_core(now: Instant) -> Box<AppCore> {
        AppCore::bootstrap(BootstrapConfig {
            wake: noop_wake(),
            now,
            dialog_runner: Arc::new(|_, _, done| done(HostDialogResult::Cancelled)),
            session: Default::default(),
            session_file: None,
            backend: RenderBackend::Cpu,
            libraries: Default::default(),
            launch: None,
            onboarding_shown: false,
        })
        .core
    }

    #[test]
    fn headless_host_refuses_unpromoted_frontend_commands_immediately() {
        let now = Instant::now();
        let mut core = test_bootstrapped_core(now);
        let mut host = HeadlessHost(&mut core);
        let err = execute_driver_command(
            &mut host,
            Command::new(Operation::Action(Action::Reset)),
            Source::Socket,
        )
        .unwrap_err();
        assert_eq!(err.code, "unsupported_in_frontend");
    }

    #[test]
    fn headless_close_guard_and_exit_by_flow_cleanly() {
        let now = Instant::now();
        let mut core = test_bootstrapped_core(now);
        core.close.set_confirm_quit(true);
        let mut host = HeadlessHost(&mut core);

        assert_eq!(
            on_close_requested(&mut host, now),
            QuitDecision::Defer(PendingModal::ConfirmQuit)
        );
        assert_eq!(answer_quit_prompt(&mut host, false), None);
        assert_eq!(
            on_close_requested(&mut host, now),
            QuitDecision::Defer(PendingModal::ConfirmQuit)
        );
        assert_eq!(
            answer_quit_prompt(&mut host, true),
            Some(QuitDecision::ExitNow)
        );
        assert_eq!(on_close_requested(&mut host, now), QuitDecision::Allow);

        // Blocking folder change defers close, then releases once finished.
        let mut core2 = test_bootstrapped_core(now);
        assert!(core2.activity.begin_folder_change());
        let mut host2 = HeadlessHost(&mut core2);
        assert!(quitting_would_cut_off_work(&host2));
        assert_eq!(
            on_close_requested(&mut host2, now),
            QuitDecision::Defer(PendingModal::PendingWork)
        );
        assert_eq!(poll_quit_decision(&mut host2), None);
        host2.core().activity.finish_dialog();
        assert_eq!(poll_quit_decision(&mut host2), Some(QuitDecision::ExitNow));
        let waited = exit_by(&mut host2, Instant::now() + Duration::from_secs(2));
        assert_eq!(waited.detached, 0);
    }

    #[test]
    fn headless_tick_drains_control_socket_and_returns_idle_schedule() {
        let now = Instant::now();
        let mut core = test_bootstrapped_core(now);
        let mut host = HeadlessHost(&mut core);
        let sched = tick(&mut host, HostState::visible_at(now));
        assert!(!sched.immediate);
        assert_eq!(sched.next_deadline, None);
    }
}
