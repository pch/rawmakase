//! Window-free progress and cancellation state shared by batch-edit workers
//! (`library::sync`) and [`crate::app::activity::Activity`].
use crate::catalog::PhotoId;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const SAVING: u8 = 2;

/// Where a batch is, as its window shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchStage {
    Preparing,
    Cancelling,
    Saving,
}

/// How far a batch has got, shared by its worker and the window that shows it, and
/// its Cancel. Cancel is taken until the batch starts saving: from then on the
/// outcome is whatever the save gives. Either way the batch ends only when its
/// worker reports back (`Event::Synced`).
#[derive(Debug)]
pub struct BatchProgress {
    name: String,
    total: usize,
    done: AtomicUsize,
    current: Mutex<String>,
    state: AtomicU8,
    /// Set with a cancel, for decodes and Auto to stop mid-photo.
    pub stop: AtomicBool,
    started: std::time::Instant,
    /// The photos the batch writes, which the grid and filmstrip mark while it
    /// runs ([`Self::with_photos`]).
    photos: Vec<PhotoId>,
    /// Cancels once this many photos are prepared, for tests to cancel at a known
    /// point.
    #[cfg(any(test, feature = "test-support"))]
    cancel_after: Option<usize>,
}

impl BatchProgress {
    pub fn new(name: impl Into<String>, total: usize) -> Self {
        Self {
            name: name.into(),
            total,
            done: AtomicUsize::new(0),
            current: Mutex::new(String::new()),
            state: AtomicU8::new(RUNNING),
            stop: AtomicBool::new(false),
            started: std::time::Instant::now(),
            photos: Vec::new(),
            #[cfg(any(test, feature = "test-support"))]
            cancel_after: None,
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn cancelling_after(mut self, prepared: usize) -> Self {
        self.cancel_after = Some(prepared);
        self
    }
    /// The batch writes `photos`: the grid and filmstrip mark them until it
    /// ends and their new thumbnails are in.
    pub fn with_photos(mut self, photos: Vec<PhotoId>) -> Self {
        self.photos = photos;
        self
    }
    /// The photos the batch writes, as [`Self::with_photos`] gave them.
    pub fn photos(&self) -> &[PhotoId] {
        &self.photos
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Photos prepared, of how many, and the one being prepared.
    pub fn counts(&self) -> (usize, usize, String) {
        let current = self.current.lock().map(|c| c.clone()).unwrap_or_default();
        (self.done.load(Ordering::Relaxed), self.total, current)
    }
    pub fn stage(&self) -> BatchStage {
        match self.state.load(Ordering::Acquire) {
            CANCELLED => BatchStage::Cancelling,
            SAVING => BatchStage::Saving,
            _ => BatchStage::Preparing,
        }
    }
    pub fn elapsed(&self) -> std::time::Duration {
        self.started.elapsed()
    }
    /// Asks the batch to stop and discard what it prepared; false once it has
    /// started saving, when it can no longer be.
    pub fn cancel(&self) -> bool {
        let cancelled = self
            .state
            .compare_exchange(RUNNING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if cancelled {
            self.stop.store(true, Ordering::Relaxed);
        }
        cancelled || self.state.load(Ordering::Acquire) == CANCELLED
    }
    pub fn cancelled(&self) -> bool {
        self.state.load(Ordering::Acquire) == CANCELLED
    }
    pub(super) fn serial(&self) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        {
            self.cancel_after.is_some()
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            false
        }
    }
    /// From now on Cancel is refused; false if it came first.
    pub fn begin_saving(&self) -> bool {
        self.state
            .compare_exchange(RUNNING, SAVING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub fn preparing(&self, name: &str) {
        if let Ok(mut current) = self.current.lock() {
            current.clear();
            current.push_str(name);
        }
    }
    pub fn prepared(&self) {
        let _done = self.done.fetch_add(1, Ordering::Relaxed) + 1;
        #[cfg(any(test, feature = "test-support"))]
        if self.cancel_after == Some(_done) {
            self.cancel();
        }
    }
}
