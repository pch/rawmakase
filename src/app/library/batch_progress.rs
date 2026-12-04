//! Window-free progress and cancellation state shared by batch-edit workers
//! (`library::sync`) and [`crate::app::activity::Activity`].
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const SAVING: u8 = 2;

/// Where a batch is, as its window shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchStage {
    Preparing,
    Cancelling,
    Saving,
}

/// How far a batch has got, shared by its worker and the window that shows it, and
/// its Cancel. Cancel is taken until the batch starts saving: from then on the
/// outcome is whatever the save gives. Either way the batch ends only when its
/// worker reports back (`Event::Synced`).
#[derive(Debug)]
pub(crate) struct BatchProgress {
    name: String,
    total: usize,
    done: AtomicUsize,
    current: Mutex<String>,
    state: AtomicU8,
    /// Set with a cancel, for decodes and Auto to stop mid-photo.
    pub(super) stop: AtomicBool,
    started: std::time::Instant,
    /// Cancels once this many photos are prepared, for tests to cancel at a known
    /// point.
    #[cfg(test)]
    cancel_after: Option<usize>,
}

impl BatchProgress {
    pub(crate) fn new(name: impl Into<String>, total: usize) -> Self {
        Self {
            name: name.into(),
            total,
            done: AtomicUsize::new(0),
            current: Mutex::new(String::new()),
            state: AtomicU8::new(RUNNING),
            stop: AtomicBool::new(false),
            started: std::time::Instant::now(),
            #[cfg(test)]
            cancel_after: None,
        }
    }
    #[cfg(test)]
    pub(crate) fn cancelling_after(mut self, prepared: usize) -> Self {
        self.cancel_after = Some(prepared);
        self
    }
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    /// Photos prepared, of how many, and the one being prepared.
    pub(crate) fn counts(&self) -> (usize, usize, String) {
        let current = self.current.lock().map(|c| c.clone()).unwrap_or_default();
        (self.done.load(Ordering::Relaxed), self.total, current)
    }
    pub(crate) fn stage(&self) -> BatchStage {
        match self.state.load(Ordering::Acquire) {
            CANCELLED => BatchStage::Cancelling,
            SAVING => BatchStage::Saving,
            _ => BatchStage::Preparing,
        }
    }
    pub(crate) fn elapsed(&self) -> std::time::Duration {
        self.started.elapsed()
    }
    /// Asks the batch to stop and discard what it prepared; false once it has
    /// started saving, when it can no longer be.
    pub(crate) fn cancel(&self) -> bool {
        let cancelled = self
            .state
            .compare_exchange(RUNNING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if cancelled {
            self.stop.store(true, Ordering::Relaxed);
        }
        cancelled || self.state.load(Ordering::Acquire) == CANCELLED
    }
    pub(super) fn cancelled(&self) -> bool {
        self.state.load(Ordering::Acquire) == CANCELLED
    }
    /// From now on Cancel is refused; false if it came first.
    pub(super) fn begin_saving(&self) -> bool {
        self.state
            .compare_exchange(RUNNING, SAVING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub(super) fn preparing(&self, name: &str) {
        if let Ok(mut current) = self.current.lock() {
            current.clear();
            current.push_str(name);
        }
    }
    pub(super) fn prepared(&self) {
        let _done = self.done.fetch_add(1, Ordering::Relaxed) + 1;
        #[cfg(test)]
        if self.cancel_after == Some(_done) {
            self.cancel();
        }
    }
}
