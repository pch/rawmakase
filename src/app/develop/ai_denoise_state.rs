//! AI Denoise in the desktop editor: the open photo's request and result, shown in
//! Develop and (a finished result only) in the Library's Loupe, and the Loupe's
//! loader of finished results. The service itself is [`crate::ai_denoise`].
use crate::ai_denoise::{State, Update};
use crate::camera_data::CameraImage;
use crate::develop::AiSource;
use rawmakase_cancel::Cancel;
use rawmakase_decode::ai::cache::AiCache;
use rawmakase_decode::ai::denoise::{ModelOutput, assemble};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// A finished result the Library's Loupe shows: `key`'s entry in `cache`, assembled
/// over `plain`, the image it was found for.
pub(crate) struct CachedLoad {
    pub(super) cache: AiCache,
    pub(super) key: String,
    pub(super) plain: Arc<CameraImage>,
    /// Set once the photo is left or another load replaces this one.
    pub(super) cancel: Arc<AtomicBool>,
}

/// The worker that loads the Loupe's finished results, one at a time, the latest
/// first: a load asked for meanwhile replaces the one waiting. It hands each result
/// over as Develop's final result is (`Event::AiDenoise`), and stops between loads at
/// exit; a cancelled load stops between its stages and sends nothing.
pub(in crate::app) fn cached_loader(
    tx: std::sync::mpsc::Sender<crate::app::worker::Event>,
    wake: crate::app::shell::host::Wake,
) -> crate::app::worker::Latest<CachedLoad> {
    crate::app::worker::Latest::new(move |job: CachedLoad| {
        let cancelled = || job.cancel.load(Ordering::Relaxed);
        if cancelled() {
            return;
        }
        let Some(entry) = job.cache.load(&job.key) else {
            return;
        };
        if cancelled() {
            return;
        }
        let output = ModelOutput {
            layout: entry.layout,
            rgb: &entry.rgb,
            done: None,
            clipped: &entry.clipped,
        };
        let source = assemble(&output, &job.plain, Cancel::new(&job.cancel))
            .and_then(|image| AiSource::recover(image, Cancel::new(&job.cancel)));
        if let Ok(source) = source
            && !cancelled()
        {
            let _ = tx.send(crate::app::worker::Event::AiDenoise(Box::new(Update {
                plain: Arc::downgrade(&job.plain),
                state: State::Ready(source),
            })));
            wake();
        }
    })
}

/// AI Denoise for the open photo's decoded image: the request in flight, the latest
/// result (partial or final) and what the Detail panel says. Replaced with the image, and
/// dropping it tells the service the photo is no longer wanted.
#[derive(Default)]
pub(crate) struct Photo {
    /// The image asked for and whether it is still wanted.
    pub(super) requested: Option<(std::sync::Weak<CameraImage>, Arc<AtomicBool>)>,
    pub(super) source: Option<AiSource>,
    /// `source` is the final result, not a partial one.
    pub(super) complete: bool,
    /// The last request failed: not asked again for this image (a reinstalled model
    /// or a reopened photo asks again).
    pub(super) failed: bool,
    pub(super) status: Option<State>,
    /// The image the Library's Loupe looked for a finished result for, found or not:
    /// not looked for again until one is stored.
    pub(super) looked_up: Option<std::sync::Weak<CameraImage>>,
    /// Cancels the Loupe's load of a finished result, once the photo is left.
    pub(super) loading: Option<Arc<AtomicBool>>,
}
impl Drop for Photo {
    fn drop(&mut self) {
        self.release();
    }
}
impl Photo {
    /// The latest result.
    pub(crate) fn source(&self) -> Option<&AiSource> {
        self.source.as_ref()
    }
    /// Whether [`source`](Self::source) is the final result, not a partial one.
    pub(crate) fn is_complete(&self) -> bool {
        self.complete
    }
    /// What happened last: running, ready, or why there is none.
    pub(crate) fn status(&self) -> Option<&State> {
        self.status.as_ref()
    }
    /// Tells the service a queued request is no longer wanted. A result already
    /// received is kept, so switching back on shows it at once.
    pub(super) fn release(&mut self) {
        if let Some((_, wanted)) = self.requested.take() {
            wanted.store(false, Ordering::Relaxed);
        }
        // A load given up before it was shown is looked for again next time.
        if let Some(cancel) = self.loading.take() {
            cancel.store(true, Ordering::Relaxed);
            self.looked_up = None;
        }
    }
    /// Whether `image` should be asked for: not a draft, not asked for already, and
    /// without a final result or a failure. A partial result switched off before the
    /// final one arrived asks again (the job finished and stored: a cache hit).
    pub(super) fn needs_request(&self, image: &Arc<CameraImage>) -> bool {
        !image.fast && !self.asked_for(image) && !self.complete && !self.failed
    }
    pub(super) fn asked_for(&self, image: &Arc<CameraImage>) -> bool {
        self.requested
            .as_ref()
            .is_some_and(|(asked, _)| std::ptr::eq(asked.as_ptr(), Arc::as_ptr(image)))
    }
    #[cfg(test)]
    pub(in crate::app) fn begin_test_request(&mut self, image: &Arc<CameraImage>) {
        self.requested = Some((Arc::downgrade(image), Arc::new(AtomicBool::new(true))));
    }
}

/// Why AI Denoise is off for a photo opened from its editable preview: it
/// needs the RAW's sensor data, which the copy doesn't keep.
pub(in crate::app) const CONNECT_FOR_AI_DENOISE: &str = "Connect the original to use AI Denoise";

