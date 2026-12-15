//! Reading something from many photos' files in the background, a batch at a
//! time, for the catalog: capture times, camera settings. Dropping the
//! reader stops it.
use crate::catalog::PhotoId;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError, channel},
    },
};

/// Called after each batch is read, so whoever shows it polls (a window
/// asks for a repaint).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Photos read between two updates of the catalog.
const BATCH: usize = 32;

pub struct Reader<T> {
    rx: Receiver<Vec<(PhotoId, T)>>,
    cancel: Arc<AtomicBool>,
}
impl<T: Send + 'static> Reader<T> {
    /// Reads `photos` with `read` on a thread of its own.
    pub fn start(
        photos: Vec<(PhotoId, PathBuf)>,
        wake: Wake,
        read: impl Fn(&Path) -> T + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        crate::raw::spawn_background(move || {
            for batch in photos.chunks(BATCH) {
                if cancelled.load(Ordering::Relaxed) {
                    return;
                }
                let read = batch.iter().map(|(id, path)| (*id, read(path))).collect();
                if tx.send(read).is_err() {
                    return;
                }
                wake();
            }
        });
        Self { rx, cancel }
    }
    /// [`Self::start`], reading each batch's photos on up to `workers` threads,
    /// for a `read` that is mostly work of its own rather than the disk's. The
    /// photos still arrive in order; one whose read panicked never does. A
    /// dropped reader starts no more reads, and `read` is lent its cancel.
    pub(crate) fn start_parallel(
        photos: Vec<(PhotoId, PathBuf)>,
        wake: Wake,
        workers: usize,
        read: impl Fn(PhotoId, &Path, rawmakase_cancel::Cancel<'_>) -> T + Send + Sync + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        crate::raw::spawn_background(move || {
            for batch in photos.chunks(BATCH) {
                if cancelled.load(Ordering::Relaxed) {
                    return;
                }
                let slots: Vec<std::sync::Mutex<Option<T>>> =
                    batch.iter().map(|_| std::sync::Mutex::new(None)).collect();
                let next = std::sync::atomic::AtomicUsize::new(0);
                std::thread::scope(|scope| {
                    for _ in 0..workers.clamp(1, batch.len()) {
                        scope.spawn(|| {
                            loop {
                                if cancelled.load(Ordering::Relaxed) {
                                    break;
                                }
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                let Some((id, path)) = batch.get(i) else {
                                    break;
                                };
                                // A read that panics loses its own photo, not
                                // its batch's.
                                let value =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        read(*id, path, rawmakase_cancel::Cancel::new(&cancelled))
                                    }));
                                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = value.ok();
                            }
                        });
                    }
                });
                let read = batch
                    .iter()
                    .zip(slots)
                    .filter_map(|((id, _), slot)| {
                        Some((*id, slot.into_inner().unwrap_or_else(|e| e.into_inner())?))
                    })
                    .collect();
                if tx.send(read).is_err() {
                    return;
                }
                wake();
            }
        });
        Self { rx, cancel }
    }
    /// The batches read since the last call, and whether reading is done.
    pub fn poll(&self) -> (Vec<(PhotoId, T)>, bool) {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(batch) => out.extend(batch),
                Err(TryRecvError::Empty) => return (out, false),
                Err(TryRecvError::Disconnected) => return (out, true),
            }
        }
    }
}
impl<T> Drop for Reader<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file whose read panics is the only one missing: the others of its
    /// batch, and the batches after it, still arrive.
    #[test]
    fn a_read_that_panics_loses_only_its_own_photo() {
        let photos: Vec<_> = (0..70)
            .map(|n| (PhotoId(n), PathBuf::from(format!("{n}.nef"))))
            .collect();
        let reader = Reader::start_parallel(photos, Arc::new(|| {}), 4, |_, path, _| {
            assert_ne!(path, Path::new("5.nef"), "unreadable");
            path.to_path_buf()
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut got = Vec::new();
        loop {
            let (batch, done) = reader.poll();
            got.extend(batch.into_iter().map(|(id, _)| id.0));
            if done {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "reading did not end");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let expected: Vec<i64> = (0..70).filter(|n| *n != 5).collect();
        assert_eq!(got, expected);
    }

    /// Dropping the reader stops it at the next photo, not the next batch, and
    /// a read under way is told.
    #[test]
    fn a_dropped_reader_stops_within_its_batch() {
        use std::sync::{Mutex, mpsc};
        let photos: Vec<_> = (0..BATCH as i64)
            .map(|n| (PhotoId(n), PathBuf::from(format!("{n}.nef"))))
            .collect();
        let (started_tx, started) = mpsc::channel();
        let (go, go_rx) = mpsc::channel::<()>();
        let (calls_tx, calls) = mpsc::channel();
        let (started_tx, go_rx, calls_tx) = (
            Mutex::new(started_tx),
            Mutex::new(go_rx),
            Mutex::new(calls_tx),
        );
        let reader = Reader::start_parallel(photos, Arc::new(|| {}), 1, move |_, path, cancel| {
            let _ = started_tx.lock().unwrap().send(());
            let _ = go_rx.lock().unwrap().recv();
            let _ = calls_tx.lock().unwrap().send(cancel.is_cancelled());
            path.to_path_buf()
        });
        started.recv().unwrap();
        drop(reader);
        drop(go);
        // The read closure, and with it the sender, goes when the thread ends.
        let told: Vec<bool> = calls.iter().collect();
        assert_eq!(told, [true]);
    }
}
