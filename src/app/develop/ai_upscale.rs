//! AI Upscale orchestration on `Editor` (state and cached-result loader live in
//! [`super::ai_upscale_state`]).
pub(crate) use super::ai_upscale_state::CachedLoad;
pub(in crate::app) use super::ai_upscale_state::{OFFLINE_FOR_AI_UPSCALE, cached_loader};
use crate::ai_upscale::{CHANGED_SINCE_OPENED, Request, State, Update, finished};
use crate::camera_data::CameraImage;
use crate::model::recipe::Recipe;
use rawmakase_decode::ai::upscale_cache::UpscaleCache;
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// Monotonic id for Develop AI Upscale requests (`0` is reserved for Library
/// Loupe's cached-result loader).
static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

impl crate::app::Editor {
    /// Whether the photo currently shown in Develop (After or a visible Before
    /// pane) needs the 2× AI Upscale result.
    fn photo_needs_ai_upscale(&self, image: &CameraImage) -> bool {
        let after = self
            .core
            .document
            .edit
            .recipe()
            .resolved(&image.metadata)
            .ai_upscale
            .renders();
        if after {
            return true;
        }
        self.view.compare.shows_before()
            && self
                .before_settings_rendered()
                .resolved(&image.metadata)
                .ai_upscale
                .renders()
    }

    /// Asks for the open photo's 2× AI Upscale result when its edit (or a
    /// visible Before recipe) renders AI Upscale and the full-size image is
    /// decoded; withdraws the request when it no longer does.
    pub(in crate::app) fn request_ai_upscale(&mut self, image: &Arc<CameraImage>) {
        let renders = self.photo_needs_ai_upscale(image);
        // An offline editable preview is a reduced proxy: never upscale it or
        // write it to the disk cache under the offline original's identity.
        if !renders || self.core.document.opened_from_copy() {
            self.core.document.ai_upscale.release();
            return;
        }
        if !self.core.document.ai_upscale.needs_request(image) {
            return;
        }
        if let Err(err) = rawmakase_decode::ai::upscale::check_limits(image.width, image.height) {
            self.core.document.ai_upscale.failed = true;
            self.core.document.ai_upscale.status = Some(State::Failed(err.to_string()));
            return;
        }
        let Some(path) = self.core.document.path.clone() else {
            return;
        };
        let Some(file) = self.core.document.image_file.clone() else {
            self.core.document.ai_upscale.status = Some(State::Failed(CHANGED_SINCE_OPENED.into()));
            return;
        };
        // The Library's Loupe shows a finished result from the disk cache and
        // never runs inference.
        if self.core.module == crate::app::library::Module::Library {
            self.load_finished_ai_upscale(image, &file);
            return;
        }
        let model = self.core.ai_upscale_model.path();
        if model.is_none() {
            self.core.document.ai_upscale.status = Some(State::Failed(
                "Install the AI Upscale model to use it.".into(),
            ));
            return;
        }
        self.core.ai_upscale().set_model(model);
        let wanted = Arc::new(AtomicBool::new(true));
        let request_id = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
        self.core.document.ai_upscale.requested =
            Some((Arc::downgrade(image), wanted.clone(), request_id));
        self.core.document.ai_upscale.status = Some(State::Queued);
        let (tx, wake) = (Mutex::new(self.core.tx.clone()), self.core.wake.clone());
        self.core.ai_upscale().request(Request {
            path,
            file,
            plain: image.clone(),
            wanted,
            sink: Arc::new(move |update| {
                let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(
                    crate::app::worker::Event::AiUpscale(request_id, Box::new(update)),
                );
                wake();
            }),
        });
    }

    /// For the Library's Loupe: loads a finished 2× AI Upscale result from disk
    /// cache off the UI thread without running inference.
    fn load_finished_ai_upscale(
        &mut self,
        image: &Arc<CameraImage>,
        file: &crate::storage::Identity,
    ) {
        let looked = self.core.document.ai_upscale.looked_up.as_ref();
        if looked.is_some_and(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(image))) {
            return;
        }
        self.core.document.ai_upscale.looked_up = Some(Arc::downgrade(image));
        let Some(key) = finished(self.ai_upscale_cache(), file) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(earlier) = self
            .core
            .document
            .ai_upscale
            .loading
            .replace(cancel.clone())
        {
            earlier.store(true, Ordering::Relaxed);
        }
        self.core.ai_upscale_loupe.submit(CachedLoad {
            cache: self.ai_upscale_cache().clone(),
            key,
            plain: image.clone(),
            cancel,
        });
    }

    /// A 2× AI Upscale result was stored for `path`: refresh Library previews
    /// and re-check the Loupe if it is showing the photo plain.
    pub(in crate::app) fn ai_upscale_result_stored(&mut self, path: &Path) {
        if let Some(library) = &mut self.core.library {
            library.ai_result_stored(path);
        }
        if self.core.module == crate::app::library::Module::Library
            && self.core.document.path.as_deref() == Some(path)
            && !self.core.document.ai_upscale.complete
        {
            self.core.document.ai_upscale.looked_up = None;
            self.schedule();
        }
    }

    /// The active AI source (AI Denoise or 2× AI Upscale) for `image` under
    /// `recipe`, obeying Loupe's finished-only rule.
    pub(in crate::app) fn shown_ai_source_for(
        &self,
        image: &Arc<CameraImage>,
        recipe: &Recipe,
    ) -> Option<crate::develop::AiSource> {
        let rendered = recipe.resolved(&image.metadata);
        if rendered.ai_upscale.renders() {
            return self
                .core
                .document
                .ai_source_for(image, recipe)
                .filter(|ai| ai.is_upscale() && ai.fits(image));
        }
        self.shown_ai_source(image, &rendered.ai_denoise)
    }

    /// The effective decoded image for UI/viewport geometry and dust-heal
    /// lookups under `recipe`: the ready 2× `CameraImage` when `recipe` renders
    /// AI Upscale and it is ready, otherwise 1× `document.full()`.
    ///
    /// Background worker jobs still receive 1× `document.full()` + `ai: Option<AiSource>`
    /// so photo identity (`Weak::ptr_eq`) and 1× `auto_ca::prime` stay intact.
    pub(in crate::app) fn effective_image_for(&self, recipe: &Recipe) -> Option<Arc<CameraImage>> {
        let plain = self.core.document.full()?;
        if let Some(ai) = self.shown_ai_source_for(plain, recipe)
            && ai.fits_upscale(plain)
        {
            return Some(ai.image().clone());
        }
        Some(plain.clone())
    }

    /// The effective decoded image for Reference View geometry under `recipe`:
    /// returns the captured 2× AI Upscale image when `image` is the open
    /// document and its 2× result fits `image`, otherwise `image` unchanged.
    pub(in crate::app) fn reference_effective_image(
        &self,
        image: &Arc<CameraImage>,
        recipe: &Recipe,
    ) -> Arc<CameraImage> {
        match self.core.document.ai_source_for(image, recipe) {
            Some(ai) if ai.fits_upscale(image) => ai.image().clone(),
            _ => image.clone(),
        }
    }

    /// Asks the installer to download AI Upscale's model pack.
    pub(in crate::app) fn install_upscale_model(&mut self) {
        self.core.wake_now();
        let (tx, wake) = (self.core.tx.clone(), self.core.wake.clone());
        self.core.ai_upscale_model.install(None, tx, wake);
    }

    /// AI Upscale's installer finished: the photo shown asks for its result.
    pub(in crate::app) fn upscale_model_installed(
        &mut self,
        result: Result<(), crate::model_install::InstallError>,
    ) {
        match result {
            Ok(()) => {
                self.core.messages.done("AI Upscale model installed");
                self.core.document.ai_upscale = Default::default();
                self.schedule();
            }
            Err(why) => self
                .core
                .messages
                .fail(format!("AI Upscale model not installed: {why}")),
        }
    }

    /// Removes AI Upscale's model: the service unloads it off the UI thread
    /// before files are deleted, and the open photo resets its upscale state.
    pub(in crate::app) fn remove_ai_upscale_model(&mut self) {
        let service = self.core.ai_upscale().clone();
        self.core.ai_upscale_model.remove(
            move || service.unload(),
            self.core.tx.clone(),
            self.core.wake.clone(),
        );
        self.core.document.ai_upscale = Default::default();
        self.schedule();
    }

    /// The AI Upscale service handle for exports, configured with the installed
    /// model folder (or none, so exports fail closed with the reason).
    pub(in crate::app) fn ai_upscale_service(
        &self,
    ) -> rawmakase_decode::ai::upscale::UpscaleService {
        self.core
            .ai_upscale()
            .set_model(self.core.ai_upscale_model.path());
        rawmakase_decode::ai::upscale::UpscaleService(Arc::new(self.core.ai_upscale().clone()))
    }

    /// The AI Upscale disk cache, which follows the decode cache's folder.
    pub(in crate::app) fn ai_upscale_cache(&self) -> &UpscaleCache {
        self.core.ai_upscale().cache()
    }

    /// An update from the AI Upscale service: applied when it belongs to the
    /// open photo and active request (`request_id == 0` for Loupe's cached-result
    /// loader), and triggers a re-render when `State::Ready` arrives.
    pub(in crate::app) fn ai_upscale_update(&mut self, request_id: u64, update: Update) {
        let current = self
            .core
            .document
            .full()
            .is_some_and(|image| std::ptr::eq(update.plain.as_ptr(), Arc::as_ptr(image)));
        if !current {
            return;
        }
        if request_id == 0 {
            if !matches!(update.state, State::Ready(_))
                || self.core.document.ai_upscale.loading.is_none()
            {
                return;
            }
        } else if !self
            .core
            .document
            .ai_upscale
            .requested
            .as_ref()
            .is_some_and(|(_, _, id)| *id == request_id)
        {
            return;
        }
        if self.core.document.ai_upscale.complete && !matches!(update.state, State::Ready(_)) {
            return;
        }
        if matches!(update.state, State::Queued)
            && matches!(
                self.core.document.ai_upscale.status,
                Some(State::Running(_))
            )
        {
            return;
        }
        let shown = matches!(update.state, State::Ready(_));
        if let State::Ready(source) = &update.state {
            self.core.document.ai_upscale.source = Some(source.clone());
            self.core.document.ai_upscale.complete = true;
            self.core.document.ai_upscale.failed = false;
            self.core.document.ai_upscale.requested = None;
            if let Some(cancel) = self.core.document.ai_upscale.loading.take() {
                cancel.store(true, Ordering::Relaxed);
            }
        } else if matches!(update.state, State::Failed(_)) {
            self.core.document.ai_upscale.failed = true;
            self.core.document.ai_upscale.requested = None;
        }
        self.core.document.ai_upscale.status = Some(update.state);
        if shown
            && self
                .core
                .document
                .full()
                .is_some_and(|im| self.photo_needs_ai_upscale(im))
        {
            self.schedule();
        }
    }
}

#[cfg(test)]
#[path = "ai_upscale_tests.rs"]
mod tests;
