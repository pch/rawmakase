//! AI Denoise, with the `ai-denoise` feature: its service, which a context
//! makes and an app owns, and the export of an edit that has it on.
use crate::{Context, Error, Result};
use rawmakase_denoise::{Service, pack};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// AI Denoise's service: one worker thread that runs the model, one photo at a
/// time, made by [`Context::ai_denoise`] and owned by the app, which stops it
/// with a deadline ([`AiDenoise::stop`]). An export of an edit with AI Denoise
/// on is given one ([`ExportRequest::ai_denoise`](crate::ExportRequest::ai_denoise)),
/// and every export given the same service loads the model once and shares
/// its results.
///
/// Clones share the service. The worker starts when the first result is asked
/// for, and ends when the service is stopped or the last clone is dropped;
/// dropping waits for nothing. `Send` and `Sync`.
#[derive(Clone)]
pub struct AiDenoise {
    owner: Arc<Owner>,
}

/// The service and the model's folder, stopped once the last handle goes.
struct Owner {
    service: Service,
    model: PathBuf,
}

impl Drop for Owner {
    fn drop(&mut self) {
        // Asks the worker to end, and waits for nothing: a run stops within
        // one of its cancel polls.
        drop(self.service.stop());
    }
}

impl Context {
    /// A new AI Denoise service of this context's: its results are kept in
    /// the context's cache, its model is looked for in the local data
    /// folder's `models` (`ContextBuilder::local_data_dir`), and it runs on
    /// the ONNX Runtime library the context was given
    /// (`ContextBuilder::onnx_runtime`). Each is a worker of its own, so an
    /// app makes one and keeps it; making it starts nothing.
    pub fn ai_denoise(&self) -> AiDenoise {
        let model = self.local_data_dir().map(pack::dir).unwrap_or_default();
        let service = Service::new(
            self.libraries().ai_denoise.clone(),
            self.onnx_runtime().map(Path::to_path_buf),
        );
        AiDenoise {
            owner: Arc::new(Owner { service, model }),
        }
    }
}

impl AiDenoise {
    /// Whether AI Denoise's model pack is installed in the context's local
    /// data folder, every file checked when it was installed.
    pub fn is_installed(&self) -> bool {
        !self.owner.model.as_os_str().is_empty() && pack::is_installed_in(&self.owner.model)
    }

    /// Stops the worker for good: the run in progress is cancelled, and the
    /// call returns once the worker has ended or `deadline` has passed,
    /// whichever is first, without joining it. Whether the worker ended. An
    /// export given this service afterwards fails as cancelled.
    pub fn stop(&self, deadline: Duration) -> bool {
        self.owner.service.stop_within(deadline)
    }

    /// The service, for an export of an edit with AI Denoise on: with the
    /// model in place, or [`Missing::Model`](crate::Missing::Model) without
    /// it.
    pub(crate) fn ready(&self) -> Result<Service> {
        if !self.is_installed() {
            return Err(Error::of(
                rawmakase_model::error::MissingModel::new(
                    "AI Denoise is on but its model is not installed",
                )
                .into(),
            ));
        }
        let service = self.owner.service.clone();
        service.set_model(Some(self.owner.model.clone()));
        Ok(service)
    }
}

impl std::fmt::Debug for AiDenoise {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiDenoise")
            .field("model", &self.owner.model)
            .finish_non_exhaustive()
    }
}

impl PartialEq for AiDenoise {
    /// The same service.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.owner, &other.owner)
    }
}
