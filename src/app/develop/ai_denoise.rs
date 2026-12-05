//! AI Denoise orchestration on `Editor` (state and cached-result loader live in
//! [`super::ai_denoise_state`]).
pub(in crate::app) use super::ai_denoise_state::CONNECT_FOR_AI_DENOISE;
#[cfg(test)]
pub(crate) use super::ai_denoise_state::Photo;
use crate::ai_denoise::Update;
#[cfg(test)]
use crate::ai_denoise::{Request, State};
use crate::camera_data::CameraImage;
#[cfg(test)]
use crate::develop::AiSource;
use rawmakase_decode::ai::cache::AiCache;
use std::path::Path;
use std::sync::Arc;
#[cfg(test)]
use std::sync::{
    Mutex,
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
        self.core.request_ai_denoise_core(image, geometry, region);
    }
    /// A result was stored for the file at `path`: the Library's Loupe showing it
    /// plain looks again.
    pub(in crate::app) fn ai_result_stored(&mut self, path: &Path) {
        if self.core.ai_result_stored_core(path) {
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
        self.core.shown_ai_source_core(image, setting)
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
        if self.core.ai_denoise_update_core(update) {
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
