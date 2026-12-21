//! Quitting, however it happens: the steps of docs/shutdown.md's exit sequence.
use crate::app::{Editor, develop::workflow::Flushed, task};
use std::time::{Duration, Instant};

pub(in crate::app) use crate::app::work_core::DEADLINE;
/// How long quitting then waits for the temporary files of cut-off exports to be
/// deleted: they are on the folder an export stalled on, which can stall this too.
const CLEANUP: Duration = Duration::from_millis(500);

impl Editor {
    /// Quit on macOS closes the window without a close request, so the close
    /// guard never sees it: the edit and the place in the catalog are saved here
    /// too. After a window close the guard has already flushed, and this finds
    /// nothing to do. Then the workers that write or hold the GPU are stopped and
    /// waited for, before eframe drops the device. A close the guard let through
    /// keeps the deadline it started with its save.
    pub(in crate::app) fn exit(&mut self) -> task::Waited {
        let until = self
            .core
            .close
            .take_deadline()
            .unwrap_or_else(|| Instant::now() + DEADLINE);
        self.exit_by(until)
    }
    /// The exit sequence, with `deadline` for all of it.
    #[cfg(test)]
    pub(in crate::app) fn exit_within(&mut self, deadline: Duration) -> task::Waited {
        self.exit_by(Instant::now() + deadline)
    }
    /// The exit sequence, done by `until`. The workers wind down while the edit saves.
    ///
    /// Hosts invoke this (or [`Self::exit`]) before tearing down the GPU device.
    pub(in crate::app) fn exit_by(&mut self, until: Instant) -> task::Waited {
        self.cancel_jobs();
        self.close_channels();
        let mut stopping = self.stop_workers(until);
        stopping.push(self.cache_gc.stop());
        // Commit any pending Library draft before capturing the final place: a
        // Copy Name edit can filter out the active photo and change selection.
        let drafts = if self.core.activity.holds_catalog_writes() {
            Some(Flushed::Late)
        } else if !self.commit_library_drafts() {
            Some(Flushed::Failed)
        } else {
            None
        };
        // Capture and start flushing the final place and zoom level before the
        // edit save so a stalled catalog cannot starve session persistence of
        // the shared shutdown deadline.
        self.remember_place(crate::app::shell::workspace::LayoutEdit::Settled);
        // A level chosen by a drag the quit cut short.
        self.remember_zoom_level();
        stopping.push(self.core.session.close());
        // Nothing but the terminal is left to say so in: the edit stays as autosave
        // last saved it.
        match drafts.unwrap_or_else(|| self.flush_by(until)) {
            Flushed::Saved => {}
            Flushed::Failed => eprintln!("{}", self.core.messages.line()),
            // Saved, with Auto Sync still writing: a save in flight is the other Late.
            Flushed::Late if self.auto_sync_busy() && !self.core.autosave.busy() => {
                eprintln!("Auto Sync's last steps were not written to the other photos");
            }
            Flushed::Late => eprintln!("Edits not saved: the catalog did not answer in time"),
        }
        // Only now: the save went through it.
        stopping.push(self.core.autosave.close());
        let waited = task::wait_for(stopping, until.saturating_duration_since(Instant::now()));
        // Whatever an extension's program left running (its stopper detached,
        // the deadline already past, a helper it started) is ended now; this
        // never blocks.
        self.core.extensions.kill_remaining();
        // Exports cut off at the deadline end with the process, which leaves their
        // temporary files behind.
        let removing = std::thread::Builder::new()
            .name("remove-unfinished".into())
            .spawn(self.exports.remove_unfinished())
            .ok();
        task::wait_for(vec![task::Stopping::new(removing)], CLEANUP);
        self.core.session.mark_clean_exit();
        waited
    }
    /// Every job in progress stops at its next check.
    fn cancel_jobs(&mut self) {
        self.core.cancel_core_jobs();
        if let Some(progress) = self.core.activity.batch() {
            progress.cancel();
        }
        if let Some(mut masks) = self.batch_masks.take() {
            masks.cancel(&mut self.core.extensions);
        }
        self.preview.task.invalidate();
        self.preview.before.task.invalidate();
        self.preview.reference.task.invalidate();
        self.preview.magnifier.task.invalidate();
        self.preview.before_magnifier.task.invalidate();
        self.reference.cancel_load();
        self.merge_hdr.cancel();
        self.merge_pano.close_dialog();
        self.merge_pano.cancel();
        self.file_ops.stop();
        self.cache_gc.cancel();
    }
    /// Drops the channel ends workers wait on, so none waits for the interface.
    fn close_channels(&mut self) {
        self.core.close_core_channels();
    }
}

#[cfg(test)]
#[path = "exit_editor_tests.rs"]
mod editor_tests;
