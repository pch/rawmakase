//! Which originals are online. Listing every folder can take seconds on a
//! network share, so the Library opens without waiting and treats photos as
//! online until it is known.
use crate::app::shell::host::Wake;
use crate::catalog::Photo;
use std::{
    cell::Cell,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
};

#[derive(Default)]
pub struct Availability {
    /// The check still running, if any.
    checking: Option<Receiver<HashSet<PathBuf>>>,
    available: HashSet<PathBuf>,
    /// How many photos are online, kept from `count` until the answer or the
    /// photos change: the sidebar shows it every frame.
    counted: Cell<Option<usize>>,
}
impl Availability {
    /// Finds out which of `photos` are online, in the background. Until the
    /// answer is in, every photo counts as online.
    pub fn start(&mut self, photos: &[Photo], wake: &Wake) {
        let (tx, rx) = channel();
        let photos = photos.to_vec();
        let wake = wake.clone();
        std::thread::spawn(move || {
            if tx.send(super::thumbnails::available_paths(&photos)).is_ok() {
                wake();
            }
        });
        self.checking = Some(rx);
        self.forget_count();
    }
    /// Takes the result of the check once it is there (or waits for it).
    /// Returns whether the answer arrived, so the caller can filter again.
    pub fn poll(&mut self, wait: bool, photos: &[Photo]) -> bool {
        let Some(rx) = &self.checking else {
            return false;
        };
        let result = if wait {
            rx.recv().map_err(|_| TryRecvError::Disconnected)
        } else {
            rx.try_recv()
        };
        match result {
            Ok(available) => self.available = available,
            Err(TryRecvError::Empty) => return false,
            // The check failed: claim nothing is offline.
            Err(TryRecvError::Disconnected) => {
                self.available = photos.iter().map(|p| p.path.clone()).collect()
            }
        }
        self.checking = None;
        self.forget_count();
        true
    }
    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }
    pub fn is_available(&self, path: &Path) -> bool {
        self.checking.is_some() || self.available.contains(path)
    }
    /// How many of `photos` are online. Kept until `forget_count`, which the
    /// Library calls whenever its photos change.
    pub fn count(&self, photos: &[Photo]) -> usize {
        if let Some(n) = self.counted.get() {
            return n;
        }
        let n = photos.iter().filter(|p| self.is_available(&p.path)).count();
        self.counted.set(Some(n));
        n
    }
    pub fn forget_count(&self) {
        self.counted.set(None);
    }
    /// Installs an availability set already computed off the UI thread.
    pub fn set_available(&mut self, available: HashSet<PathBuf>) {
        self.checking = None;
        self.available = available;
        self.forget_count();
    }
    /// Queues `available` as an already-completed background check so the next
    /// non-blocking [`Self::poll`] receives it deterministically.
    #[cfg(any(test, feature = "test-support"))]
    pub fn queue_result_for_tests(&mut self, available: HashSet<PathBuf>) {
        let (tx, rx) = channel();
        let _ = tx.send(available);
        self.checking = Some(rx);
        self.forget_count();
    }
}
