//! Finding the faces in photos, in the background: a thread of its own loads the
//! models once and reads each photo's embedded preview (the Library's thumbnail
//! source, never a demosaic), a batch at a time. Each photo's file is read before
//! and after: one that changed meanwhile, or can't be read now (offline, no
//! permission), keeps nothing and is tried again later.
use crate::catalog::{FaceScan, FoundFace, PhotoId};
use crate::storage::Identity;
use rawmakase_cancel::Cancel;
use rawmakase_faces::{FaceFinder, RgbImage};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Photos scanned between two writes of the catalog.
const BATCH: usize = 32;
/// The long edge of the preview faces are found in: the smallest embedded preview
/// reaching it, so a face is aligned from more pixels than the detector sees.
const EDGE: u32 = 1600;

/// The threads the models run on: about half the performance cores of a recent
/// Mac, at most four, so the app stays responsive while photos are scanned.
pub(super) fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(2, usize::from)
        .div_ceil(3)
        .clamp(1, 4)
}

/// What the thread says.
pub(super) enum Read {
    /// Photos scanned: what each file showed, with the file as it was read.
    Scanned(Vec<FaceScan>),
    /// Photos that couldn't be read now; tried again when their files may be back.
    Skipped(Vec<PhotoId>),
    /// The models could not be loaded: nothing is scanned.
    Failed(String),
}

/// A scan under way. Dropping it stops the thread after the photo it is on.
pub(super) struct Scan {
    rx: Receiver<Read>,
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Photos to scan, and those done.
    pub(super) total: usize,
    pub(super) done: usize,
    /// The session's structural generation it started at: photos moved or removed
    /// since, what it reads may be of other photos.
    pub(super) generation: u64,
}

impl Scan {
    /// Scans `photos` with `models`, calling `wake` after each batch.
    pub(super) fn start(
        photos: Vec<(PhotoId, PathBuf)>,
        models: super::Models,
        generation: u64,
        wake: crate::catalog_session::Wake,
    ) -> Self {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let total = photos.len();
        let thread = crate::raw::spawn_background(move || {
            let options = load_options();
            let model = models.key();
            let loaded = match &models {
                super::Models::Pack(dir) => FaceFinder::load_with(dir, &options),
                super::Models::Custom(files) => FaceFinder::load_files(files, &options),
            };
            let mut finder = match loaded {
                Ok(finder) => finder,
                Err(e) => {
                    let _ = tx.send(Read::Failed(e.to_string()));
                    wake();
                    return;
                }
            };
            for batch in photos.chunks(BATCH) {
                let mut scanned = Vec::new();
                let mut skipped = Vec::new();
                for (photo, path) in batch {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    match scan(&mut finder, &model, *photo, path, Cancel::new(&stop)) {
                        Ok(Some(read)) => scanned.push(read),
                        Ok(None) => skipped.push(*photo),
                        // The models fail on photos: what was read is kept, the
                        // rest waits for Try Again, never recorded as without faces.
                        Err(why) => {
                            let _ = tx.send(Read::Scanned(scanned));
                            let _ = tx.send(Read::Skipped(skipped));
                            let _ = tx.send(Read::Failed(why));
                            wake();
                            return;
                        }
                    }
                }
                if tx.send(Read::Scanned(scanned)).is_err()
                    || tx.send(Read::Skipped(skipped)).is_err()
                {
                    return;
                }
                wake();
            }
        });
        Self {
            rx,
            cancel,
            thread: Some(thread),
            total,
            done: 0,
            generation,
        }
    }

    /// A scan that has read `reads` and ended, for the tests.
    #[cfg(test)]
    pub(super) fn finished(reads: Vec<Read>, generation: u64) -> Self {
        let (tx, rx) = channel();
        for read in reads {
            let _ = tx.send(read);
        }
        Self {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            thread: None,
            total: 1,
            done: 0,
            generation,
        }
    }

    /// What was read since the last call, and whether the thread is done (finished,
    /// failed, stopped or gone after a panic).
    pub(super) fn poll(&mut self) -> (Vec<Read>, bool) {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(read) => {
                    match &read {
                        Read::Scanned(s) => self.done += s.len(),
                        Read::Skipped(s) => self.done += s.len(),
                        Read::Failed(_) => {}
                    }
                    out.push(read);
                }
                Err(TryRecvError::Empty) => return (out, false),
                Err(TryRecvError::Disconnected) => return (out, true),
            }
        }
    }

    /// Asks the thread to stop after the photo it is on.
    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Stops it and hands its thread over, to wait for at exit.
    pub(super) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.cancel();
        self.thread.take()
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The runtime the app bundles, or the one installed beside the models, on
/// [`threads`] of the CPU.
fn load_options() -> rawmakase_inference::LoadOptions {
    let runtime = rawmakase_model_install::runtime_dir();
    rawmakase_inference::LoadOptions {
        runtime_library: rawmakase_inference::runtime::runtime_file_names()
            .iter()
            .map(|name| runtime.join(name))
            .find(|path| path.is_file()),
        threads: Some(threads()),
        provider: Some(rawmakase_inference::Provider::Cpu),
        ..Default::default()
    }
}

/// What finds the faces in an image: the models, or a stand-in in the tests.
trait Finds {
    fn find(
        &mut self,
        image: &RgbImage<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<rawmakase_faces::Face>, rawmakase_inference::InferenceError>;
}

impl Finds for FaceFinder {
    fn find(
        &mut self,
        image: &RgbImage<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<rawmakase_faces::Face>, rawmakase_inference::InferenceError> {
        FaceFinder::find(self, image, cancel)
    }
}

/// The faces `finder`, the models keyed `model`, finds in the file at `path`: `None`
/// when it can't be read now, changed while it was read, or the scan was stopped. A
/// file whose preview can't be decoded has no faces, so it isn't read again until it
/// changes. The models failing or panicking is an error, why: the scan stops rather
/// than record photos as without faces.
fn scan(
    finder: &mut impl Finds,
    model: &str,
    photo: PhotoId,
    path: &Path,
    cancel: Cancel<'_>,
) -> Result<Option<FaceScan>, String> {
    if !crate::catalog_session::background::can_read(path) {
        return Ok(None);
    }
    let Ok(before) = Identity::read(path) else {
        return Ok(None);
    };
    // Upright, as the Library shows it: faces are kept in that frame. No preview to
    // read is no face.
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Ok(image) = crate::app::library::thumbnail_of(path, EDGE) else {
            return Ok((Vec::new(), (0, 0)));
        };
        let size = image.dimensions();
        let Ok(view) = RgbImage::new(
            image.width() as usize,
            image.height() as usize,
            image.as_raw(),
        ) else {
            return Ok((Vec::new(), size));
        };
        finder.find(&view, cancel).map(|faces| (faces, size))
    }))
    .map_err(|_| "the models stopped unexpectedly".to_string())?;
    let (faces, size) = match found {
        Ok(found) => found,
        Err(rawmakase_inference::InferenceError::Cancelled) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let Ok(after) = Identity::read(path) else {
        return Ok(None);
    };
    if after != before {
        return Ok(None);
    }
    Ok(Some(FaceScan {
        photo,
        model: model.to_string(),
        identity: before,
        size,
        orientation: crate::exif::orientation(path).unwrap_or(1),
        faces: faces
            .into_iter()
            .map(|f| FoundFace {
                bbox: f.bbox,
                score: f.score,
                pixels: f.pixels,
                landmarks: f.landmarks,
                embedding: f.embedding,
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Models that answer with something they shouldn't, as one's own files may.
    struct Broken;
    impl Finds for Broken {
        fn find(
            &mut self,
            _: &RgbImage<'_>,
            _: Cancel<'_>,
        ) -> Result<Vec<rawmakase_faces::Face>, rawmakase_inference::InferenceError> {
            Err(rawmakase_inference::InferenceError::OutputInvalid(
                "the embedder answered with shape [1, 3]".into(),
            ))
        }
    }

    /// Models that fail on a photo stop the scan with why, rather than record the
    /// photo as scanned without faces, which would never be scanned again.
    #[test]
    fn models_failing_on_a_photo_say_why_rather_than_find_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        image::RgbImage::from_pixel(64, 48, image::Rgb([120, 90, 60]))
            .save(&path)
            .unwrap();
        let stop = AtomicBool::new(false);
        let read = scan(&mut Broken, "m", PhotoId(1), &path, Cancel::new(&stop));
        assert!(
            read.as_ref().is_err_and(|why| why.contains("[1, 3]")),
            "{:?}",
            read.map(|r| r.is_some())
        );
    }
}
