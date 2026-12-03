//! AI Denoise, with the `ai-denoise` feature: its service, which a context
//! makes and an app owns, and the export of an edit that has it on.
use crate::{Context, Error, ErrorKind, Result};
use rawmakase_denoise::{Service, pack};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// AI Denoise's service: one worker thread that runs the model, one photo at a
/// time, made by [`Context::ai_denoise`] and owned by the app, which stops it
/// with a deadline ([`AiDenoise::stop`]). An export of an edit with AI Denoise
/// on is given one ([`ExportRequest::set_ai_denoise`](crate::ExportRequest::set_ai_denoise)),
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

/// The service, the model's folder and the context that made it, stopped
/// once the last handle goes.
struct Owner {
    service: Service,
    /// The pack's folder in the context's local data folder; none without one.
    model: Option<PathBuf>,
    context: Context,
}

// The service's state is behind its own locks and its worker is a thread of
// its own, so a panic caught while a handle is in use leaves nothing
// half-changed for the next call. Without these, the service's loader and
// source callbacks (`Arc<dyn Fn + Send + Sync>`, which aren't unwind-safe)
// would take `UnwindSafe` away from an `ExportRequest` when the `ai-denoise`
// feature is on, and break an app's `catch_unwind` that compiles without it.
impl std::panic::UnwindSafe for Owner {}
impl std::panic::RefUnwindSafe for Owner {}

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
    /// the first of the ONNX Runtime libraries the context was given that
    /// loads (`ContextBuilder::onnx_runtimes`). Each is a worker of its own, so an
    /// app makes one and keeps it; making it starts nothing.
    pub fn ai_denoise(&self) -> AiDenoise {
        let model = self.local_data_dir().map(pack::dir);
        let service = Service::new(
            self.libraries().ai_denoise.clone(),
            self.onnx_runtimes().to_vec(),
        );
        AiDenoise {
            owner: Arc::new(Owner {
                service,
                model,
                context: self.clone(),
            }),
        }
    }
}

impl AiDenoise {
    /// Whether AI Denoise's model pack is installed in the context's local
    /// data folder, every file checked when it was installed.
    pub fn is_installed(&self) -> bool {
        self.owner
            .model
            .as_deref()
            .is_some_and(pack::is_installed_in)
    }

    /// Whether the app chose the Neural Engine ([`AiDenoise::set_neural_engine`]),
    /// off until it does, as the desktop's Preferences > Performance is. Whether
    /// the model runs there also depends on the device
    /// ([`AiDenoise::neural_engine_available`]) and on its not having been given
    /// up ([`AiDenoise::neural_engine_failure`]).
    pub fn neural_engine(&self) -> bool {
        self.owner.service.neural_engine()
    }

    /// Chooses the Neural Engine, or not, for AI Denoise's runs from now on. Where
    /// the device has one ([`AiDenoise::neural_engine_available`]) the model runs
    /// there, converted for it, in half precision, its results kept apart from
    /// the others', with no ONNX Runtime library needed; elsewhere it runs on the
    /// GPU or the CPU. If the Neural Engine fails to load or run the model, this
    /// service gives it up and runs the model on CoreML's GPU instead, through the
    /// context's ONNX Runtime library, and says why
    /// ([`AiDenoise::neural_engine_failure`]); choosing it again tries it again,
    /// unless a load of it never finished, which no service tries again until the
    /// app restarts. Requests made before keep the processor they were made for.
    pub fn set_neural_engine(&self, on: bool) {
        self.owner.service.set_neural_engine(on);
    }

    /// Why the Neural Engine, chosen, runs none of this service's exports: its
    /// model failed here (until it is chosen again), or a load of it never
    /// finished in this process (until the app restarts). `None` while it runs,
    /// and while it isn't chosen.
    pub fn neural_engine_failure(&self) -> Option<String> {
        self.owner.service.neural_engine_failure()
    }

    /// Whether this device can run AI Denoise on the Neural Engine: Apple
    /// Silicon (a Mac's, an iPad's, an iPhone's) on macOS 14, iOS 17 or iPadOS
    /// 17 or later, and not the iOS simulator.
    pub fn neural_engine_available() -> bool {
        rawmakase_denoise::neural_engine_offered()
    }

    /// Stops the worker for good: the run in progress is cancelled, and the
    /// call returns once the worker has ended or `deadline` has passed,
    /// whichever is first, without joining it. Whether the worker ended,
    /// asked again until it has. An export given this service afterwards is
    /// refused (`ErrorKind::Other`, saying it was stopped); one running as it
    /// stops is cancelled.
    pub fn stop(&self, deadline: Duration) -> bool {
        self.owner.service.stop_within(deadline)
    }

    /// The service, for an export by `ctx` of an edit with AI Denoise on.
    /// Refused before anything is decoded: as [`ErrorKind::Invalid`] when it
    /// is another context's or its context was given no local data folder, or
    /// no ONNX Runtime library and the model wouldn't run on the Neural Engine,
    /// as `Other` once stopped, and as
    /// [`Missing::Model`](crate::Missing::Model) when the model isn't
    /// installed where the context keeps it. Libraries given none of which
    /// loads are found out when the model loads, and are `Invalid` as well.
    pub(crate) fn ready(&self, ctx: &Context) -> Result<Service> {
        let owner = &self.owner;
        let refused = |kind, message: &str| Err(Error::new(kind, message));
        if !owner.context.is(ctx) {
            return refused(
                ErrorKind::Invalid,
                "This AI Denoise service is another context's: make one with the photo's",
            );
        }
        if owner.service.is_stopped() {
            return refused(
                ErrorKind::Other,
                "This AI Denoise service was stopped: make another to export with",
            );
        }
        // The context's to give: `ContextBuilder::local_data_dir` and
        // `onnx_runtimes`.
        if owner.model.is_none() {
            return refused(
                ErrorKind::Invalid,
                "AI Denoise needs a local data folder to find its model in, and none was given",
            );
        }
        // The Neural Engine needs no runtime while it can run: not where the device
        // has none, nor once it has failed or stalled.
        if ctx.onnx_runtimes().is_empty() && !owner.service.runs_on_neural_engine() {
            // A reason only while the Neural Engine is chosen: the service's to say.
            if let Some(why) = owner.service.neural_engine_failure() {
                return Err(Error::new(
                    ErrorKind::Invalid,
                    format!(
                        "AI Denoise gave up the Neural Engine ({why}) and needs an ONNX \
                         Runtime library to run elsewhere, and none was given"
                    ),
                ));
            }
            return refused(
                ErrorKind::Invalid,
                "AI Denoise needs an ONNX Runtime library, and none was given",
            );
        }
        if !self.is_installed() {
            return Err(Error::of(
                rawmakase_model::error::MissingModel::new(
                    "AI Denoise is on but its model is not installed",
                )
                .into(),
            ));
        }
        let service = owner.service.clone();
        service.set_model(owner.model.clone());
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
