//! AI Denoise orchestration on `Editor` (state and cached-result loader live in
//! [`super::ai_denoise_state`]).
pub(crate) use super::ai_denoise_state::CachedLoad;
#[cfg(test)]
pub(crate) use super::ai_denoise_state::Photo;
pub(in crate::app) use super::ai_denoise_state::{CONNECT_FOR_AI_DENOISE, cached_loader};
use crate::ai_denoise::{CHANGED_SINCE_OPENED, Request, State, Update, finished};
use crate::camera_data::CameraImage;
#[cfg(test)]
use crate::develop::AiSource;
use rawmakase_decode::ai::cache::AiCache;
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

impl crate::app::Editor {
    /// Asks for the open photo's AI Denoise result when its edit renders AI Denoise and
    /// the full-size image is decoded; withdraws the request when it no longer does.
    /// `region` is the 100% view (in the render's pixels of `geometry`): its tiles run
    /// first.
    pub(in crate::app) fn request_ai_denoise(
        &mut self,
        image: &Arc<CameraImage>,
        geometry: &crate::develop::Geometry,
        region: Option<[u32; 4]>,
    ) {
        let renders = self.core.document.edit.recipe().ai_denoise.renders();
        // An editable preview has no sensor data to denoise: the photo shows
        // plain, and the Detail panel says why. The setting stays as saved.
        if !renders || self.core.document.opened_from_copy() {
            self.core.document.ai.release();
            return;
        }
        if !self.core.document.ai.needs_request(image) {
            return;
        }
        let Some(path) = self.core.document.path.clone() else {
            return;
        };
        // Without the file's identity from before decoding, nothing proves the result
        // would be of the same file: refused, as a changed file is.
        let Some(file) = self.core.document.image_file.clone() else {
            self.core.document.ai.status = Some(State::Failed(CHANGED_SINCE_OPENED.into()));
            return;
        };
        // The Library's Loupe shows a finished result, as its previews do, and never
        // runs the model: without one, the photo shows plain.
        if self.core.module == crate::app::library::Module::Library {
            self.load_finished_ai(image, &file);
            return;
        }
        let model = self.core.ai_denoise_model.path();
        if model.is_none() {
            self.core.document.ai.status = Some(State::Failed(
                "Install the AI Denoise model to use it.".into(),
            ));
            return;
        }
        self.core.ai_denoise().set_model(model);
        let source_region = region.map(|[x, y, w, h]| {
            let (gw, gh) = (geometry.width.max(1) as f32, geometry.height.max(1) as f32);
            let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)]
                .map(|(u, v)| geometry.source(u as f32 / gw, v as f32 / gh));
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for [cx, cy] in corners {
                (x0, y0, x1, y1) = (x0.min(cx), y0.min(cy), x1.max(cx), y1.max(cy));
            }
            let clamp = |v: f32, max: u32| v.clamp(0., max as f32) as u32;
            let (x0, y0) = (clamp(x0, image.width), clamp(y0, image.height));
            let (x1, y1) = (clamp(x1, image.width), clamp(y1, image.height));
            [x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)]
        });
        let wanted = Arc::new(AtomicBool::new(true));
        self.core.document.ai.requested = Some((Arc::downgrade(image), wanted.clone()));
        self.core.document.ai.status = Some(State::Queued);
        let (tx, wake) = (Mutex::new(self.core.tx.clone()), self.core.wake.clone());
        self.core.ai_denoise().request(Request {
            path,
            file,
            plain: image.clone(),
            region: source_region,
            wanted,
            sink: Arc::new(move |update| {
                let _ = tx
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .send(crate::app::worker::Event::AiDenoise(Box::new(update)));
                wake();
            }),
        });
    }
    /// For the Library's Loupe: a finished result in the cache for the file `file`
    /// names (of any provider), loaded and assembled over `image` off the UI thread,
    /// and handed over as Develop's final result is. Never runs the model; without a
    /// result the photo stays plain. Looked for once per image, until one is stored.
    fn load_finished_ai(&mut self, image: &Arc<CameraImage>, file: &crate::storage::Identity) {
        let looked = self.core.document.ai.looked_up.as_ref();
        if looked.is_some_and(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(image))) {
            return;
        }
        self.core.document.ai.looked_up = Some(Arc::downgrade(image));
        let Some(key) = finished(self.ai_denoise_cache(), file) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(earlier) = self.core.document.ai.loading.replace(cancel.clone()) {
            earlier.store(true, Ordering::Relaxed);
        }
        self.core.ai_loupe.submit(CachedLoad {
            cache: self.ai_denoise_cache().clone(),
            key,
            plain: image.clone(),
            cancel,
        });
    }
    /// A result was stored for the file at `path`: the Library's Loupe showing it
    /// plain looks again.
    pub(in crate::app) fn ai_result_stored(&mut self, path: &Path) {
        if let Some(library) = &mut self.core.library {
            library.ai_result_stored(path);
        }
        if self.core.module == crate::app::library::Module::Library
            && self.core.document.path.as_deref() == Some(path)
            && !self.core.document.ai.complete
        {
            self.core.document.ai.looked_up = None;
            self.schedule();
        }
    }
    /// The AI Denoise source a render of `image` with `setting` shows: Develop's latest
    /// result, partial or final; the Library's Loupe only a final one.
    pub(in crate::app) fn shown_ai_source(
        &self,
        image: &Arc<CameraImage>,
        setting: &crate::model::ai_denoise::AiDenoise,
    ) -> Option<crate::develop::AiSource> {
        self.core.document.ai_source(image, setting).filter(|_| {
            self.core.module != crate::app::library::Module::Library
                || self.core.document.ai.complete
        })
    }
    /// Removes AI Denoise's model: the service lets go of it first, off the UI thread,
    /// and the photo shown asks again (and is told to install it) when next rendered.
    pub(in crate::app) fn remove_ai_denoise_model(&mut self) {
        let service = self.core.ai_denoise().clone();
        self.core.ai_denoise_model.remove(
            move || service.unload(),
            self.core.tx.clone(),
            self.core.wake.clone(),
        );
        self.core.document.ai = Default::default();
        self.schedule();
    }
    /// The service as exports reach it, with the installed model (or none, when every
    /// photo with AI Denoise on fails with the reason).
    pub(in crate::app) fn ai_service(&self) -> rawmakase_decode::ai::denoise::AiService {
        self.core
            .ai_denoise()
            .set_model(self.core.ai_denoise_model.path());
        rawmakase_decode::ai::denoise::AiService(Arc::new(self.core.ai_denoise().clone()))
    }
    /// The results' disk cache, which follows the decode cache's folder.
    pub(in crate::app) fn ai_denoise_cache(&self) -> &AiCache {
        self.core.ai_denoise().cache()
    }
    /// An update from the service: kept when it is for the image on screen, which is
    /// rendered again with a new result.
    pub(in crate::app) fn ai_denoise_update(&mut self, update: Update) {
        let current = self
            .core
            .document
            .full()
            .is_some_and(|image| std::ptr::eq(update.plain.as_ptr(), Arc::as_ptr(image)));
        if !current {
            return;
        }
        if self.core.document.ai.requested.is_none() && self.core.document.ai.loading.is_none() {
            return;
        }
        // Once a final result has arrived, ignore non-Ready updates (late partials,
        // progress, or failures from a racing run) so complete and status stay intact.
        if self.core.document.ai.complete && !matches!(update.state, State::Ready(_)) {
            return;
        }
        let shown = matches!(update.state, State::Partial(_) | State::Ready(_));
        if let State::Partial(source) | State::Ready(source) = &update.state {
            self.core.document.ai.source = Some(source.clone());
        }
        match &update.state {
            State::Ready(_) => {
                self.core.document.ai.complete = true;
                self.core.document.ai.failed = false;
                self.core.document.ai.requested = None;
                if let Some(cancel) = self.core.document.ai.loading.take() {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            State::Failed(_) => {
                self.core.document.ai.failed = true;
                self.core.document.ai.requested = None;
            }
            _ => {}
        }
        // A partial result is not shown once the final one will not come: the photo
        // renders plain, as without a result.
        let dropped = matches!(update.state, State::Failed(_))
            && !self.core.document.ai.complete
            && self.core.document.ai.source.take().is_some();
        self.core.document.ai.status = Some(update.state);
        if (shown || dropped) && self.core.document.edit.recipe().ai_denoise.renders() {
            self.schedule();
        }
    }
}

#[cfg(test)]
use crate::session::ai_denoise_cache_for as user_cache;

#[cfg(test)]
#[path = "ai_denoise_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ai_denoise_editor_tests.rs"]
mod editor_tests;
