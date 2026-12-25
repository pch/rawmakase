//! AI Upscale, with the `ai-upscale` feature: its service, which a context makes
//! and an app owns, and the export of an edit that has it on.
use crate::{Context, Error, ErrorKind, Result};
use rawmakase_upscale::{Service, pack};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// AI Upscale's service: one worker thread that runs the 2× upscaler, one photo at a
/// time, made by [`Context::ai_upscale`] and owned by the app, which stops it with a
/// deadline ([`AiUpscale::stop`]). An export of an edit with AI Upscale on is given
/// one ([`ExportRequest::set_ai_upscale`](crate::ExportRequest::set_ai_upscale)), and
/// every export given the same service loads the model once and shares its results.
///
/// Clones share the service. Dropping waits for nothing. `Send` and `Sync`.
#[derive(Clone)]
pub struct AiUpscale {
    owner: Arc<Owner>,
}

struct Owner {
    service: Service,
    model: Option<PathBuf>,
    context: Context,
}

impl std::panic::UnwindSafe for Owner {}
impl std::panic::RefUnwindSafe for Owner {}

impl Drop for Owner {
    fn drop(&mut self) {
        drop(self.service.stop());
    }
}

impl Context {
    /// A new AI Upscale service of this context's: results are kept in the context's
    /// cache, its model is looked for in the local data folder's `models`
    /// (`ContextBuilder::local_data_dir`), and it runs on the first of the ONNX
    /// Runtime libraries the context was given that loads
    /// (`ContextBuilder::onnx_runtimes`). Making it starts nothing.
    pub fn ai_upscale(&self) -> AiUpscale {
        let model = self.local_data_dir().map(pack::dir);
        let service = Service::new(
            self.libraries().ai_upscale.clone(),
            self.onnx_runtimes().to_vec(),
        );
        AiUpscale {
            owner: Arc::new(Owner {
                service,
                model,
                context: self.clone(),
            }),
        }
    }
}

impl AiUpscale {
    /// Whether AI Upscale's model pack is installed in the context's local data folder.
    pub fn is_installed(&self) -> bool {
        self.owner
            .model
            .as_deref()
            .is_some_and(pack::is_installed_in)
    }

    /// Stops the worker for good without an unbounded join: returns `true` once the
    /// worker has ended or `false` if `deadline` passed first.
    pub fn stop(&self, deadline: Duration) -> bool {
        self.owner.service.stop_within(deadline)
    }

    pub(crate) fn ready(&self, ctx: &Context) -> Result<Service> {
        let owner = &self.owner;
        let refused = |kind, message: &str| Err(Error::new(kind, message));
        if !owner.context.is(ctx) {
            return refused(
                ErrorKind::Invalid,
                "This AI Upscale service is another context's: make one with the photo's",
            );
        }
        if owner.service.is_stopped() {
            return refused(
                ErrorKind::Other,
                "This AI Upscale service was stopped: make another to export with",
            );
        }
        if owner.model.is_none() {
            return refused(
                ErrorKind::Invalid,
                "AI Upscale needs a local data folder to find its model in, and none was given",
            );
        }
        if ctx.onnx_runtimes().is_empty() {
            return refused(
                ErrorKind::Invalid,
                "AI Upscale needs an ONNX Runtime library, and none was given",
            );
        }
        if !self.is_installed() {
            return Err(Error::of(
                rawmakase_model::error::MissingModel::new(
                    "AI Upscale is on but its model is not installed",
                )
                .into(),
            ));
        }
        let service = owner.service.clone();
        service.set_model(owner.model.clone());
        Ok(service)
    }
}

impl std::fmt::Debug for AiUpscale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiUpscale")
            .field("model", &self.owner.model)
            .finish_non_exhaustive()
    }
}

impl PartialEq for AiUpscale {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.owner, &other.owner)
    }
}
