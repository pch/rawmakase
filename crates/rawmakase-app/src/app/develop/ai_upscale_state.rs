//! AI Upscale in the desktop editor: the open photo's request and result, shown in
//! Develop and (a finished result only) in the Library's Loupe, and the Loupe's
//! loader of finished results. The service itself is [`crate::ai_upscale`].
use crate::ai_upscale::{State, Update};
use crate::camera_data::CameraImage;
use crate::develop::AiSource;
use rawmakase_decode::ai::upscale::assemble;
use rawmakase_decode::ai::upscale_cache::UpscaleCache;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// A finished 2× AI Upscale result the Library's Loupe shows: `key`'s entry in
/// `cache`, verified against `plain`, the 1× image it was made for.
pub struct CachedLoad {
    pub cache: UpscaleCache,
    pub key: String,
    pub plain: Arc<CameraImage>,
    /// Set once the photo is left or another load replaces this one.
    pub cancel: Arc<AtomicBool>,
}

/// The worker that loads the Loupe's finished 2× AI Upscale results, one at a
/// time, the latest first. It delivers each finished result as `Event::AiUpscale`
/// and stops between loads at exit.
pub fn cached_loader(
    tx: std::sync::mpsc::Sender<crate::app::worker::Event>,
    wake: crate::app::shell::host::Wake,
) -> crate::app::worker::Latest<CachedLoad> {
    crate::app::worker::Latest::new(move |job: CachedLoad| {
        let cancelled = || job.cancel.load(Ordering::Relaxed);
        if cancelled() {
            return;
        }
        let Some(pixels) = job.cache.load_for(&job.key, &job.plain) else {
            return;
        };
        if cancelled() {
            return;
        }
        let Ok(image) = assemble(&job.plain, pixels) else {
            return;
        };
        if cancelled() {
            return;
        }
        let source = AiSource::upscale(image);
        let _ = tx.send(crate::app::worker::Event::AiUpscale(
            0,
            Box::new(Update {
                plain: Arc::downgrade(&job.plain),
                state: State::Ready(source),
            }),
        ));
        wake();
    })
}

/// AI Upscale state for the open photo's decoded image: the request in flight,
/// the finished 2× result (Ready-only), and what the Detail panel says. Replaced
/// with the image; dropping it tells the service the photo is no longer wanted.
#[derive(Default)]
pub struct Photo {
    /// The 1× image asked for, whether it is still wanted, and its monotonic
    /// request id so late updates from a released request are discarded.
    pub requested: Option<(std::sync::Weak<CameraImage>, Arc<AtomicBool>, u64)>,
    /// The finished 2× `AiSource::Upscale`, once ready.
    pub source: Option<AiSource>,
    /// `source` is ready.
    pub complete: bool,
    /// The last request failed: not asked again for this image (a reinstalled model
    /// or a reopened photo asks again).
    pub failed: bool,
    pub status: Option<State>,
    /// The image the Library's Loupe looked for a finished result for, found or not:
    /// not looked for again until one is stored.
    pub looked_up: Option<std::sync::Weak<CameraImage>>,
    /// Cancels the Loupe's load of a finished result, once the photo is left.
    pub loading: Option<Arc<AtomicBool>>,
}

impl Drop for Photo {
    fn drop(&mut self) {
        self.release();
    }
}

impl Photo {
    /// The finished 2× result, once ready.
    pub fn source(&self) -> Option<&AiSource> {
        self.source.as_ref()
    }
    /// Whether the finished 2× result is ready.
    pub fn is_complete(&self) -> bool {
        self.complete
    }
    /// What happened last: queued, running, ready, or why there is none.
    pub fn status(&self) -> Option<&State> {
        self.status.as_ref()
    }
    /// Tells the service a queued request is no longer wanted. A finished result
    /// already received is kept so switching back on shows it at once.
    pub fn release(&mut self) {
        if let Some((_, wanted, _)) = self.requested.take() {
            wanted.store(false, Ordering::Relaxed);
        }
        if let Some(cancel) = self.loading.take() {
            cancel.store(true, Ordering::Relaxed);
            self.looked_up = None;
        }
    }
    /// Whether `image` should be asked for: not a draft, not asked for already, and
    /// without a finished result or a failure.
    pub fn needs_request(&self, image: &Arc<CameraImage>) -> bool {
        !image.fast && !self.asked_for(image) && !self.complete && !self.failed
    }
    pub fn asked_for(&self, image: &Arc<CameraImage>) -> bool {
        self.requested
            .as_ref()
            .is_some_and(|(asked, _, _)| std::ptr::eq(asked.as_ptr(), Arc::as_ptr(image)))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn begin_test_request(&mut self, image: &Arc<CameraImage>) {
        self.requested = Some((Arc::downgrade(image), Arc::new(AtomicBool::new(true)), 1));
    }
}

/// Shown in the Detail panel when the open photo was loaded from an offline
/// editable preview: AI Upscale never runs on a reduced proxy.
pub const OFFLINE_FOR_AI_UPSCALE: &str = "Connect the original to use AI Upscale";
