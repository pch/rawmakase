//! AI Denoise's service: one queue and one worker thread for every caller (Develop,
//! export and the CLI), the model loaded once, and the results' disk cache
//! (docs/rendering-quality.md#ai-denoise), with the model pack it runs
//! ([`pack`]). The app re-exports it as `rawmakase::ai_denoise`, and knows
//! nothing of the app: the desktop editor's side (the open photo's result, the
//! Library's Loupe) is the app's `app/develop/ai_denoise.rs`; the command line's
//! is the library's `AiDenoise`, one service for a whole command, which an
//! export asks as an [`AiBase`]; the `rawmakase denoise` development command
//! is the binary's (`src/denoise_command.rs`), over [`Service::on`] and
//! [`Service::entry`]. Export reaches it as a
//! [`rawmakase_decode::ai::denoise::AiBase`]; Develop asks for a photo with
//! [`Service::request`] and receives its progress, a partial result after the tiles
//! covering the 100% view, and the final result as [`Update`]s.
//!
//! A job's inputs are captured once, as its [`key`]: the file's identity, the model's
//! digest, the adapter version, the provider, the model the loader runs there (the
//! Neural Engine's converted one, or an app's own) and the build, which name its cache
//! entry too. A request for a key already queued or running waits for that job. Shutdown
//! follows docs/shutdown.md: [`Service::stop`] raises the stop flag and the running
//! run's cancel flag (ONNX Runtime terminates the run within one poll), and hands back
//! the thread for the caller's deadline; the thread owns its ONNX session.
#![forbid(unsafe_code)]
// The paths the service was written with when it was a module of the app, which
// re-exports these crates' modules at its root.
use rawmakase_decode::ai::cache as ai_cache;
use rawmakase_decode::photo;
use rawmakase_engine::develop;
use rawmakase_model::{camera_data, storage};

use crate::camera_data::CameraImage;
use crate::develop::AiSource;
use anyhow::{Result, anyhow};
use rawmakase_cancel::{Cancel, Cancelled};
use rawmakase_decode::ai::cache::{AiCache, AiEntry};
use rawmakase_decode::ai::denoise::{AiBase, ModelOutput, PackedBayer, Unsupported, assemble};
use rawmakase_inference::denoise::{GainReference, Grid, Output, TileModel, fit_gain, run};
use rawmakase_inference::{InferenceError, Provider, RAWNIND};
use rawmakase_model::error::{Changed, Invalid, MissingModel};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

/// What Develop hears about the photo it asked for.
pub struct Update {
    /// The plain image the request was made for: an update for another image (the photo
    /// was replaced, or another one opened) is dropped by the receiver.
    pub plain: std::sync::Weak<CameraImage>,
    pub state: State,
}
#[derive(Clone)]
pub enum State {
    /// Waiting for another job.
    Queued,
    /// Running: the share of tiles done.
    Running(f32),
    /// The tiles covering the 100% view are done: the rest is the plain image.
    Partial(AiSource),
    Ready(AiSource),
    /// Why there is no result (an unsupported sensor, no model, a failed run).
    Failed(String),
}
impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Queued => f.write_str("Queued"),
            Self::Running(p) => write!(f, "Running({p:.2})"),
            Self::Partial(_) => f.write_str("Partial"),
            Self::Ready(_) => f.write_str("Ready"),
            Self::Failed(why) => write!(f, "Failed({why})"),
        }
    }
}

/// Where Develop's updates go.
pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;
/// Told the path of a photo whose result was just stored.
pub type Stored = Arc<dyn Fn(&Path) + Send + Sync>;
/// Opens a photo's mosaic for the model (the RAW decoders in the app, a stand-in in tests).
pub type Source = Arc<dyn Fn(&Path, Cancel<'_>) -> Result<PackedBayer> + Send + Sync>;
/// Loads the model on a provider, or says why it can't (no runtime that loads is
/// the service's configuration at fault, not the model), and names the model it
/// loads on each: a result's cache key is named for it, so results of different
/// models never stand in for each other. The app's is [`Loader::onnx_runtime`];
/// an app that runs a model of its own, or a stand-in in tests, makes one with
/// [`Loader::new`].
#[derive(Clone)]
pub struct Loader {
    load: Arc<LoadFn>,
    /// The model's name on each provider, asked once ([`Loader::new`]).
    names: Arc<[(Provider, Option<String>)]>,
}

type LoadFn =
    dyn Fn(&Path, Provider) -> Result<Box<dyn TileModel + Send>, InferenceError> + Send + Sync;

impl Loader {
    /// A loader that loads with `load` and names the model it loads on each
    /// provider with `name`, asked once for each, here. `None` is the installed
    /// ONNX model, which every key names already; a loader that loads anything
    /// else on a provider (another conversion of RAWNIND) names it there, as
    /// [`Loader::onnx_runtime`] names the Neural Engine's converted model, so its
    /// results and others' are never taken for each other.
    pub fn new(
        load: impl Fn(&Path, Provider) -> Result<Box<dyn TileModel + Send>, InferenceError>
        + Send
        + Sync
        + 'static,
        name: impl Fn(Provider) -> Option<String>,
    ) -> Self {
        Self {
            load: Arc::new(load),
            names: every_provider().map(|p| (p, name(p))).into(),
        }
    }

    /// The name of the model it loads on `provider`; `None` for the installed one.
    fn name(&self, provider: Provider) -> Option<&str> {
        self.names
            .iter()
            .find(|(p, _)| *p == provider)
            .and_then(|(_, name)| name.as_deref())
    }

    /// The app's: the installed ONNX model on the first of the ONNX Runtime
    /// libraries `runtime` that loads, and on the Neural Engine the model
    /// converted for it, through Core ML.
    pub fn onnx_runtime(runtime: Vec<PathBuf>) -> Self {
        Self::new(
            move |dir: &Path, provider: Provider| load_model(&runtime, dir, provider),
            converted_model,
        )
    }
}

/// The name [`Loader::onnx_runtime`] gives the model it loads on `provider`: the
/// converted model's on the Neural Engine, the installed model's (none) elsewhere.
fn converted_model(provider: Provider) -> Option<String> {
    match provider {
        #[cfg(target_vendor = "apple")]
        Provider::NeuralEngine => Some(rawmakase_inference::neural_engine::tag().to_owned()),
        _ => None,
    }
}

/// Every provider a loader may be asked for.
fn every_provider() -> [Provider; 5] {
    // A provider added to the runtime is added here: the match fails to build until it is.
    match Provider::Cpu {
        Provider::Cpu
        | Provider::Cuda
        | Provider::CoreML
        | Provider::NeuralEngine
        | Provider::WebGpu => {}
    }
    [
        Provider::Cpu,
        Provider::Cuda,
        Provider::CoreML,
        Provider::NeuralEngine,
        Provider::WebGpu,
    ]
}

/// One Develop request: the photo, its plain image, the 100% region shown (sensor
/// pixels) and whether Develop still wants it (cleared when the switch goes off or the
/// photo closes: a queued job is then dropped; a running one finishes and stores).
pub struct Request {
    pub path: PathBuf,
    /// The file as it was before `plain` was decoded from it: a file changed since is
    /// refused, never denoised into another file's image.
    pub file: crate::storage::Identity,
    pub plain: Arc<CameraImage>,
    pub region: Option<[u32; 4]>,
    pub wanted: Arc<AtomicBool>,
    pub sink: Sink,
}

/// The cache key of the file whose identity is `id`, run on `provider` by the
/// app's loader ([`Loader::onnx_runtime`]), in `cache`, whose build it names:
/// everything the result depends on, captured once.
pub fn key(cache: &AiCache, id: &crate::storage::Identity, provider: Provider) -> String {
    key_named(cache, id, provider, converted_model(provider).as_deref())
}

/// [`key`] of a result of the model `model` names ([`Loader::new`]): a model other
/// than the installed ONNX one, as the Neural Engine runs one converted from
/// RAWNIND, names its results too.
fn key_named(
    cache: &AiCache,
    id: &crate::storage::Identity,
    provider: Provider,
    model: Option<&str>,
) -> String {
    let converted = model.map(|m| format!("-{m}")).unwrap_or_default();
    rawmakase_decode::decode_cache::source_key(
        id,
        format_args!(
            "{}-a{}-{}{converted}",
            RAWNIND.model.sha256,
            RAWNIND.version,
            provider.name()
        ),
        cache.build(),
    )
}

/// The installed model, as a Library preview made from its result names it: a result
/// of another model makes another preview.
pub fn model_tag() -> String {
    format!("{}-a{}", &RAWNIND.model.sha256[..16], RAWNIND.version)
}

/// Whether `key` belongs to the currently installed AI Denoise model pack,
/// assembly version and (on Apple platforms) Neural Engine conversion tag for
/// cache scope `build`. Used by startup garbage collection to prune entries
/// from older models, assembly versions or Neural Engine conversions.
pub fn is_current_cache_key(key: &str, build: &str) -> bool {
    providers_here().iter().any(|&provider| {
        let converted = converted_model(provider)
            .map(|m| format!("-{m}"))
            .unwrap_or_default();
        key.ends_with(&format!(
            "-{}-a{}-{}{converted}-{build}",
            RAWNIND.model.sha256,
            RAWNIND.version,
            provider.name(),
        ))
    })
}

/// The key of a finished result of the installed model for the file `file` names, run
/// on any provider, when `cache` has one: what a Library preview of the photo shows.
pub fn finished(cache: &AiCache, file: &crate::storage::Identity) -> Option<String> {
    finished_with(cache, |provider| key(cache, file, provider))
}

/// The providers this system may have results of: the Neural Engine runs on Apple
/// platforms alone, and WebGPU is not offered there.
fn providers_here() -> &'static [Provider] {
    if cfg!(target_vendor = "apple") {
        &[
            Provider::Cpu,
            Provider::Cuda,
            Provider::CoreML,
            Provider::NeuralEngine,
        ]
    } else {
        &[
            Provider::Cpu,
            Provider::Cuda,
            Provider::CoreML,
            Provider::WebGpu,
        ]
    }
}

/// The first of the keys `key` gives each provider whose result `cache` has.
fn finished_with(cache: &AiCache, key: impl Fn(Provider) -> String) -> Option<String> {
    providers_here()
        .iter()
        .map(|provider| key(*provider))
        .find(|key| cache.contains(key))
}

/// `sink`, handed a result (partial or final) only while the file at `path` is still
/// `identity`, else told why not. Called by the worker, so the file is read there.
fn checked(sink: Sink, path: PathBuf, identity: crate::storage::Identity) -> Sink {
    Arc::new(move |update: Update| {
        let result = matches!(update.state, State::Partial(_) | State::Ready(_));
        if result && crate::storage::Identity::read(&path).ok().as_ref() != Some(&identity) {
            sink(Update {
                plain: update.plain,
                state: State::Failed(CHANGED_SINCE_OPENED.into()),
            });
        } else {
            sink(update);
        }
    })
}

/// Why a job ends when its run, or the worker, panicked.
const STOPPED_UNEXPECTEDLY: &str = "AI Denoise stopped unexpectedly";

/// Hands `update` to `sink`; a sink that panics loses its update, and nothing else.
fn deliver(sink: &Sink, update: Update) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink(update)));
}

/// Why a photo whose file changed since it was decoded gets no result.
pub const CHANGED_SINCE_OPENED: &str =
    "The photo's file changed since it was opened; open it again to use AI Denoise.";

/// A file changed under a job, as its typed cause.
fn changed(why: &str) -> anyhow::Error {
    anyhow::Error::new(Changed::new(why))
}

/// Why a job has no result, kept for every waiter of its key: its message, as
/// Develop shows it, and its kind, so the error an export is handed is of the
/// kind the run's was (a file changed, no model, a sensor AI Denoise doesn't
/// read, a cancelled run) and not only its text.
#[derive(Clone, Debug)]
struct Failure {
    kind: FailureKind,
    message: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureKind {
    Changed,
    MissingModel,
    /// No ONNX Runtime it was given loads.
    Invalid,
    Unsupported(&'static str),
    Cancelled(&'static str),
    Other,
}
impl Failure {
    fn other(why: &str) -> Self {
        Self {
            kind: FailureKind::Other,
            message: why.into(),
        }
    }
    /// A run's error: its kind from the first typed cause in its chain, and
    /// its message as it prints with its causes (an unsupported sensor's
    /// reason alone).
    fn of(e: &anyhow::Error) -> Self {
        let kind = e
            .chain()
            .find_map(|c| {
                if let Some(c) = c.downcast_ref::<Cancelled>() {
                    Some(FailureKind::Cancelled(c.message()))
                } else if let Some(u) = c.downcast_ref::<Unsupported>() {
                    Some(FailureKind::Unsupported(u.0))
                } else if c.is::<Changed>() {
                    Some(FailureKind::Changed)
                } else if c.is::<MissingModel>() {
                    Some(FailureKind::MissingModel)
                } else if c.is::<Invalid>() {
                    Some(FailureKind::Invalid)
                } else {
                    None
                }
            })
            .unwrap_or(FailureKind::Other);
        let message = match kind {
            FailureKind::Unsupported(why) => why.to_string(),
            _ => format!("{e:#}"),
        };
        Self { kind, message }
    }
    /// The error a waiter returns: the same kind, saying the same.
    fn error(&self) -> anyhow::Error {
        let message = self.message.clone();
        match self.kind {
            FailureKind::Changed => anyhow::Error::new(Changed::new(message)),
            FailureKind::MissingModel => anyhow::Error::new(MissingModel::new(message)),
            FailureKind::Invalid => anyhow::Error::new(Invalid::new(message)),
            FailureKind::Unsupported(why) => anyhow::Error::new(Unsupported(why)),
            FailureKind::Cancelled(why) => anyhow::Error::new(Cancelled::new(why)),
            FailureKind::Other => anyhow::anyhow!("{message}"),
        }
    }
}

/// A request's inputs, captured once when it is made: the file's identity, the provider
/// and the key they make. The job runs only on that file (checked when it starts and
/// when it ends) and stores its result under that key.
#[derive(Clone)]
struct Keyed {
    key: String,
    provider: Provider,
    identity: crate::storage::Identity,
}

struct Job {
    key: String,
    provider: Provider,
    identity: crate::storage::Identity,
    path: PathBuf,
    region: Option<[u32; 4]>,
    /// Develop's requests for this job: each gets the updates while it wants them.
    /// Export's are counted in [`Queue::waiting`].
    develop: Vec<(Arc<CameraImage>, Arc<AtomicBool>, Sink)>,
    /// Why the Neural Engine, chosen, doesn't run this job (it failed, or a load of it
    /// stalled): told with the job's own failure, should it fail too.
    after_neural_engine: Option<String>,
}

/// How a job ended, for the waiters of its key.
#[derive(Clone)]
enum Outcome {
    Done(Arc<AiEntry>),
    Failed(Failure),
    /// Retried under another key, on the provider named (the GPU after the Neural Engine
    /// failed, the CPU after the GPU did).
    Moved(String, Provider),
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Job>,
    /// The running job's key and its cancel flag.
    running: Option<(String, Arc<AtomicBool>)>,
    /// The worker has a job, from taking it until its result is handed over (which
    /// goes on after `running` is cleared).
    working: bool,
    /// Develop requests for the running job (both those moved from the popped
    /// job and those that joined it), so [`Service::worker_lost`] notifies all
    /// of them if the worker panics outside `run()`.
    joined: Vec<(Arc<CameraImage>, Arc<AtomicBool>, Sink)>,
    outcomes: HashMap<String, Outcome>,
    /// Export waiters per key, each counted while its [`Waiting`] lives: a queued
    /// job runs for them (see [`exported`]), and a finished result is kept in
    /// memory only for them.
    waiting: HashMap<String, usize>,
    /// The GPU produced a non-finite value: not used again in this session.
    gpu_off: bool,
    /// Why the Neural Engine was given up: its model would not load, or produced a
    /// non-finite value. Not used again by this service until it is chosen again.
    neural_engine_failed: Option<String>,
    /// The worker is to drop its loaded models (the model is being removed).
    unload: bool,
    /// A worker thread serves the queue. Cleared by a worker leaving it, under the
    /// same lock as it takes the last of the queue, so a job queued after has a new
    /// worker started for it rather than wait for one that is gone.
    served: bool,
    stopped: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
    cache: AiCache,
    /// Told the photo's path each time a result is stored, whoever asked for it.
    stored: Mutex<Option<Stored>>,
    /// The installed model's folder, `None` when it is not installed.
    model: Mutex<Option<PathBuf>>,
    /// Whether the Neural Engine is chosen: by naming it ([`Service::on`]) or by the
    /// user ([`Service::set_neural_engine`]).
    neural_engine: AtomicBool,
    provider: Provider,
    source: Source,
    loader: Loader,
}

/// Clears [`Queue::working`] once a job is finished with, also when finishing panics.
struct Working<'a>(&'a Service);
impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.queue().working = false;
    }
}

/// The service; clones share it.
#[derive(Clone)]
pub struct Service {
    shared: Arc<Shared>,
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

/// The provider AI Denoise asks for: on Apple Silicon (a Mac's, an iPad's or an
/// iPhone's) the Neural Engine, where the user chose it ([`Service::set_neural_engine`];
/// [`Service::new`] waits for that choice, while [`Service::on`] given this provider
/// has made it),
/// docs/rendering-quality.md#ai-denoise-on-the-neural-engine), otherwise CoreML's GPU
/// (measured equal to the CPU, docs/rendering-quality.md#ai-denoise); the CPU elsewhere,
/// the iOS simulator among them, which runs on a Mac's CPU and has no Neural Engine.
pub fn preferred_provider() -> Provider {
    if cfg!(all(
        target_vendor = "apple",
        target_arch = "aarch64",
        not(target_abi = "sim")
    )) {
        Provider::NeuralEngine
    } else {
        Provider::Cpu
    }
}

/// Whether the app offers the Neural Engine for AI Denoise: on Apple Silicon, where it's
/// [`preferred_provider`].
pub fn neural_engine_offered() -> bool {
    preferred_provider() == Provider::NeuralEngine && neural_engine_supported()
}

/// Whether this computer has a Neural Engine to run the model on: Apple Silicon.
fn neural_engine_supported() -> bool {
    #[cfg(target_vendor = "apple")]
    {
        rawmakase_inference::neural_engine::supported()
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        false
    }
}

/// Whether a load of the Neural Engine's model has outlasted its limit in this process.
fn neural_engine_stalled() -> bool {
    #[cfg(target_vendor = "apple")]
    {
        rawmakase_inference::neural_engine::stalled()
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        false
    }
}

/// Why a photo opened as a rendered file gets no AI Denoise.
const RAW_ONLY: &str = "AI Denoise works on RAW files only.";

/// Opens the RAW at `path` and packs its mosaic, as the service's jobs read it.
/// Whether a photo is a RAW is the opening's to say, not its name's: the service
/// refuses a photo opened as a rendered file before it reads anything
/// ([`Service::request`], [`AiBase::get`]).
pub fn open_mosaic(path: &Path, cancel: Cancel<'_>) -> Result<PackedBayer> {
    // The mosaic is the sensor's alone: which imported lens profile fits the
    // photo changes nothing in it, so none are read.
    crate::photo::open(path, &crate::photo::LensProfiles::none())?.packed_bayer(cancel)
}

/// ONNX Runtime threads: fewer than rendering's, so a running job leaves the UI and
/// renders room.
fn threads() -> usize {
    rawmakase_inference::runtime::default_threads()
        .saturating_sub(2)
        .max(2)
}

/// Loads the model in `dir` on `provider`: on the Neural Engine its converted model,
/// through Core ML; on the others the ONNX model, on the first of the ONNX Runtime
/// libraries `runtime` that loads (without one, the load fails naming each, with
/// why).
fn load_model(
    runtime: &[PathBuf],
    dir: &Path,
    provider: Provider,
) -> Result<Box<dyn TileModel + Send>, InferenceError> {
    #[cfg(target_vendor = "apple")]
    if provider == Provider::NeuralEngine {
        return rawmakase_inference::neural_engine::NeuralDenoiser::load(dir)
            .map(|d| Box::new(d) as Box<dyn TileModel + Send>);
    }
    rawmakase_inference::Denoiser::load_with(
        dir,
        &rawmakase_inference::LoadOptions {
            runtime: runtime.to_vec(),
            threads: Some(threads()),
            provider: Some(provider),
        },
    )
    .map(|d| Box::new(d) as Box<dyn TileModel + Send>)
}

#[cfg(test)]
mod ensure_worker_hook {
    use std::cell::RefCell;

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        pub(super) static BEFORE_THREAD_LOCK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }
}

impl Service {
    /// The app's service: the RAW decoders, the first of the ONNX Runtime
    /// libraries `runtime` that loads (which the program found, in the order to
    /// try them; without one, a job fails saying so) and `cache`, on WebGPU where
    /// the user installed its plugin ([`rawmakase_inference::webgpu_offered`]), else
    /// on the [`preferred_provider`]. Where that is the Neural Engine, it runs there
    /// once the user chooses it ([`Service::set_neural_engine`]) and on CoreML's GPU
    /// until then.
    pub fn new(cache: AiCache, runtime: Vec<PathBuf>) -> Self {
        let provider = if rawmakase_inference::webgpu_offered(&runtime) {
            Provider::WebGpu
        } else {
            preferred_provider()
        };
        let service = Self::on(cache, provider, runtime);
        service.set_neural_engine(false);
        service
    }
    /// A service on `provider`. Unlike [`Service::new`], which waits for the user to
    /// choose the Neural Engine, naming it here chooses it: the model runs there
    /// where the computer has one ([`neural_engine_offered`]), with no call to
    /// [`Service::set_neural_engine`].
    /// For an app that runs AI Denoise where it chooses, and the `rawmakase
    /// denoise` development command, which compares providers.
    pub fn on(cache: AiCache, provider: Provider, runtime: Vec<PathBuf>) -> Self {
        Self::with(
            cache,
            provider,
            Arc::new(open_mosaic),
            Loader::onnx_runtime(runtime),
        )
    }
    /// [`Service::on`] with the photos' mosaics read by `source` and the model
    /// loaded, and named, by `loader`.
    pub fn with(cache: AiCache, provider: Provider, source: Source, loader: Loader) -> Self {
        Self {
            shared: Arc::new(Shared {
                queue: Mutex::default(),
                changed: Condvar::new(),
                cache,
                stored: Mutex::new(None),
                model: Mutex::new(None),
                neural_engine: AtomicBool::new(provider == Provider::NeuralEngine),
                provider,
                source,
                loader,
            }),
            thread: Arc::default(),
        }
    }
    /// The installed model's folder, or `None`: jobs then fail with the reason.
    pub fn set_model(&self, dir: Option<PathBuf>) {
        *self.shared.model.lock().unwrap_or_else(|e| e.into_inner()) = dir;
    }
    /// Whether AI Denoise runs on the Neural Engine where the service would: chosen
    /// by naming it ([`Service::on`]), or the user's choice (Preferences >
    /// Performance) for [`Service::new`]'s. Off, it runs on CoreML's GPU there. Turning it
    /// on tries the Neural Engine again after it failed in this session, unless a load of
    /// it never finished (`rawmakase_inference::neural_engine::stalled`, a module built on
    /// Apple platforms only, so not linked here: the compiler service stays stuck until the
    /// computer restarts). Requests made before keep the provider they were made with.
    pub fn neural_engine(&self) -> bool {
        self.shared.neural_engine.load(Ordering::Relaxed)
    }
    /// See [`Service::neural_engine`].
    pub fn set_neural_engine(&self, on: bool) {
        let mut queue = self.queue();
        self.shared.neural_engine.store(on, Ordering::Relaxed);
        if on {
            queue.neural_engine_failed = None;
        }
    }
    pub fn cache(&self) -> &AiCache {
        &self.shared.cache
    }
    /// Whether a job is queued, running or handing over its result. A running job
    /// finishes even once nobody wants it, so this outlasts the photo it was asked for.
    pub fn busy(&self) -> bool {
        let queue = self.queue();
        queue.working || !queue.pending.is_empty()
    }
    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.shared.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The provider a new request runs on: the service's, unless it was switched off in
    /// this session (or, for the Neural Engine, the user hasn't chosen it).
    fn provider(&self, queue: &Queue) -> Provider {
        self.usable(queue, self.shared.provider)
    }
    /// `provider`, or the next one down (Neural Engine, then CoreML's GPU, then the
    /// CPU) while it is switched off.
    fn usable(&self, queue: &Queue, provider: Provider) -> Provider {
        match provider {
            Provider::NeuralEngine
                if queue.neural_engine_failed.is_some() || !self.neural_engine_ready() =>
            {
                self.usable(queue, Provider::CoreML)
            }
            Provider::Cpu | Provider::NeuralEngine => provider,
            Provider::Cuda | Provider::CoreML | Provider::WebGpu if queue.gpu_off => Provider::Cpu,
            Provider::Cuda | Provider::CoreML | Provider::WebGpu => provider,
        }
    }
    /// The cache key of the file `id` names run on `provider` by this service's loader.
    fn key(&self, id: &crate::storage::Identity, provider: Provider) -> String {
        key_named(
            self.cache(),
            id,
            provider,
            self.shared.loader.name(provider),
        )
    }
    /// [`finished`] for this service's loader: the key of a finished result of its
    /// models for the file `file` names, run on any provider.
    pub fn finished(&self, file: &crate::storage::Identity) -> Option<String> {
        finished_with(self.cache(), |provider| self.key(file, provider))
    }
    /// Why the Neural Engine, chosen, runs none of this service's requests: its model
    /// failed here (until it is chosen again, [`Service::set_neural_engine`]), or a load
    /// of it never finished in this process (until the app restarts).
    pub fn neural_engine_failure(&self) -> Option<String> {
        self.given_up(&self.queue())
    }
    /// Why this service's requests don't run on the Neural Engine though it is chosen:
    /// its model failed here, or a load of it never finished in this process.
    fn given_up(&self, queue: &Queue) -> Option<String> {
        if self.shared.provider != Provider::NeuralEngine || !self.neural_engine() {
            return None;
        }
        queue.neural_engine_failed.clone().or_else(|| {
            neural_engine_stalled().then(|| {
                "a load of its model never finished; it is tried again once the app restarts"
                    .to_string()
            })
        })
    }
    /// Why a job made now on `provider` isn't on the chosen Neural Engine
    /// ([`Service::given_up`]); `None` for a job on the Neural Engine itself.
    fn reason_off_the_neural_engine(&self, queue: &Queue, provider: Provider) -> Option<String> {
        (provider != Provider::NeuralEngine)
            .then(|| self.given_up(queue))
            .flatten()
    }
    /// Whether a request made now would run on the Neural Engine: it is the service's
    /// provider, chosen, on a computer that has one, not given up by this service, and
    /// no load of it stalled in this process.
    pub fn runs_on_neural_engine(&self) -> bool {
        let queue = self.queue();
        self.provider(&queue) == Provider::NeuralEngine
    }
    fn neural_engine_ready(&self) -> bool {
        self.shared.neural_engine.load(Ordering::Relaxed)
            && neural_engine_supported()
            && !neural_engine_stalled()
    }
    /// The inputs of a request for the file `identity`, captured once, with the
    /// provider in use. Nothing is read from the file: the worker checks it before and
    /// after the job. Returns the queue locked.
    fn keyed(
        &self,
        identity: crate::storage::Identity,
    ) -> Result<(Keyed, std::sync::MutexGuard<'_, Queue>)> {
        let queue = self.queue();
        ensure_running(&queue)?;
        let provider = self.provider(&queue);
        let key = self.key(&identity, provider);
        Ok((
            Keyed {
                key,
                provider,
                identity,
            },
            queue,
        ))
    }
    /// Starts the worker if it is not running. When the thread cannot be started, every
    /// queued job fails with the reason: nothing would ever run them.
    fn ensure_worker(&self) {
        {
            let queue = self.queue();
            if queue.served || queue.stopped {
                return;
            }
        }
        #[cfg(test)]
        if let Some(hook) = ensure_worker_hook::BEFORE_THREAD_LOCK.with(|h| h.borrow_mut().take()) {
            hook();
        }
        // Acquire `thread` before `queue` (matching the rest of the service,
        // which never acquires `thread` while holding `queue`) so `stop()`
        // cannot observe `thread == None` and return before this call spawns.
        let mut thread = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut queue = self.queue();
            if queue.served || queue.stopped {
                return;
            }
            queue.served = true;
        }
        let service = self.clone();
        match std::thread::Builder::new()
            .name("ai-denoise".into())
            .spawn(move || {
                let lived = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    service.work();
                }));
                if lived.is_err() {
                    service.worker_lost();
                } else {
                    service.queue().served = false;
                }
            }) {
            // A worker that left the queue may still be ending: it is let go, as it
            // runs nothing more.
            Ok(handle) => *thread = Some(handle),
            Err(e) => {
                *thread = None;
                drop(thread);
                self.queue().served = false;
                self.fail_pending(&format!("AI Denoise could not start: {e}"));
            }
        }
    }
    /// Fails every queued job with `why`: Develop is told, export's waiters woken.
    fn fail_pending(&self, why: &str) {
        let jobs: Vec<Job> = {
            let mut queue = self.queue();
            let jobs: Vec<Job> = queue.pending.drain(..).collect();
            for job in &jobs {
                queue
                    .outcomes
                    .insert(job.key.clone(), Outcome::Failed(Failure::other(why)));
            }
            jobs
        };
        self.shared.changed.notify_all();
        for job in jobs {
            for (plain, wanted, sink) in job.develop {
                if wanted.load(Ordering::Relaxed) {
                    deliver(
                        &sink,
                        Update {
                            plain: Arc::downgrade(&plain),
                            state: State::Failed(why.into()),
                        },
                    );
                }
            }
        }
    }
    /// The worker thread died outside a job's own guard: the job it held and every
    /// queued one fail, so no Develop request or export waits for a worker that is
    /// gone. The next request starts a new worker.
    fn worker_lost(&self) {
        // The queue is left in one step: a request after it starts a new worker.
        let (joined, jobs) = {
            let mut queue = self.queue();
            if let Some((key, _)) = queue.running.take() {
                queue
                    .outcomes
                    .entry(key)
                    .or_insert_with(|| Outcome::Failed(Failure::other(STOPPED_UNEXPECTEDLY)));
            }
            let jobs: Vec<Job> = queue.pending.drain(..).collect();
            for job in &jobs {
                queue.outcomes.insert(
                    job.key.clone(),
                    Outcome::Failed(Failure::other(STOPPED_UNEXPECTEDLY)),
                );
            }
            queue.working = false;
            queue.served = false;
            queue.unload = false;
            (std::mem::take(&mut queue.joined), jobs)
        };
        self.shared.changed.notify_all();
        let develop = jobs.into_iter().flat_map(|job| job.develop);
        for (plain, wanted, sink) in joined.into_iter().chain(develop) {
            if wanted.load(Ordering::Relaxed) {
                deliver(
                    &sink,
                    Update {
                        plain: Arc::downgrade(&plain),
                        state: State::Failed(STOPPED_UNEXPECTEDLY.into()),
                    },
                );
            }
        }
    }
    /// Tells `stored` the path of each photo whose result is stored from now on, so
    /// previews shown without one can show it.
    pub fn on_stored(&self, stored: Stored) {
        *self.shared.stored.lock().unwrap_or_else(|e| e.into_inner()) = Some(stored);
    }
    /// Asks for `request`'s photo in Develop. Its updates follow on its sink; a result
    /// already cached arrives without running anything. A photo opened as a rendered
    /// file is refused at once, whatever its file holds.
    pub fn request(&self, request: Request) {
        let Request {
            path,
            file,
            plain,
            region,
            wanted,
            sink,
        } = request;
        if plain.metadata.is_rendered() {
            sink(Update {
                plain: Arc::downgrade(&plain),
                state: State::Failed(RAW_ONLY.into()),
            });
            return;
        }
        if self.queue().stopped {
            return;
        }
        let (
            Keyed {
                key,
                provider,
                identity,
            },
            mut queue,
        ) = match self.keyed(file) {
            Ok(keyed) => keyed,
            // Only refused when quitting.
            Err(_) => return,
        };
        let running = queue.running.as_ref().is_some_and(|(k, _)| *k == key);
        if running || queue.pending.iter().any(|j| j.key == key) {
            // Joined to a job of the same file that may run under another path (a
            // hard link): its results come only while this request's own file is
            // still the one it asked for.
            let entry = (plain.clone(), wanted, checked(sink.clone(), path, identity));
            if running {
                queue.joined.push(entry);
                return;
            }
            let job = queue
                .pending
                .iter_mut()
                .find(|j| j.key == key)
                .expect("found");
            job.develop.push(entry);
            // The photo on screen goes first, with its region.
            job.region = region.or(job.region);
            if let Some(i) = queue.pending.iter().position(|j| j.key == key) {
                let job = queue.pending.remove(i).expect("found");
                queue.pending.push_front(job);
            }
        } else {
            let after_neural_engine = self.reason_off_the_neural_engine(&queue, provider);
            queue.pending.push_front(Job {
                key,
                provider,
                identity,
                path,
                region,
                develop: vec![(plain.clone(), wanted, sink.clone())],
                after_neural_engine,
            });
        }
        let running = queue.running.is_some();
        drop(queue);
        if running {
            sink(Update {
                plain: Arc::downgrade(&plain),
                state: State::Queued,
            });
        }
        self.shared.changed.notify_all();
        self.ensure_worker();
    }

    /// The worker: one job at a time until stopped.
    fn work(&self) {
        let mut models: HashMap<(PathBuf, Provider), Box<dyn TileModel + Send>> = HashMap::new();
        loop {
            let job = {
                let mut queue = self.queue();
                loop {
                    if queue.stopped {
                        return;
                    }
                    if queue.unload {
                        // Without the queue: a WebGPU model may wait for AI Upscale's
                        // turn on the GPU, and the app asks `busy` meanwhile.
                        drop(queue);
                        models.clear();
                        queue = self.queue();
                        queue.unload = false;
                        self.shared.changed.notify_all();
                        continue;
                    }
                    // A job nobody wants any more goes: no Develop request wants it,
                    // and no export waits for it (one cancelled has left).
                    let Queue {
                        pending,
                        waiting,
                        outcomes,
                        ..
                    } = &mut *queue;
                    pending.retain_mut(|job| {
                        job.develop
                            .retain(|(_, wanted, _)| wanted.load(Ordering::Relaxed));
                        !job.develop.is_empty() || exported(waiting, outcomes, &job.key)
                    });
                    if let Some(mut job) = queue.pending.pop_front() {
                        let cancel = Arc::new(AtomicBool::new(false));
                        queue.running = Some((job.key.clone(), cancel));
                        queue.working = true;
                        queue.joined.append(&mut job.develop);
                        break job;
                    }
                    queue = self
                        .shared
                        .changed
                        .wait(queue)
                        .unwrap_or_else(|e| e.into_inner());
                }
            };
            let cancel = self
                .queue()
                .running
                .as_ref()
                .map(|(_, c)| c.clone())
                .unwrap_or_default();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.run(&job, Cancel::new(&cancel), &mut models)
            }))
            .unwrap_or_else(|_| Err(anyhow!(STOPPED_UNEXPECTEDLY)));
            let _working = Working(self);
            // A provider given up is not used again: its model's memory goes before the
            // next provider needs its own.
            if result.as_ref().is_err_and(|e| e.is::<AcceleratorFailed>()) {
                models.retain(|(_, provider), _| *provider != job.provider);
            }
            self.finish(job, result);
        }
    }

    /// Develop's requests for the running job, `job`'s own and those that joined it.
    fn listeners(&self, job: &Job) -> Vec<(Arc<CameraImage>, Sink)> {
        let queue = self.queue();
        job.develop
            .iter()
            .chain(&queue.joined)
            .filter(|(_, wanted, _)| wanted.load(Ordering::Relaxed))
            .map(|(plain, _, sink)| (plain.clone(), sink.clone()))
            .collect()
    }
    fn tell(&self, job: &Job, state: impl Fn(&Arc<CameraImage>) -> Option<State>) {
        for (plain, sink) in self.listeners(job) {
            if let Some(state) = state(&plain) {
                sink(Update {
                    plain: Arc::downgrade(&plain),
                    state,
                });
            }
        }
    }

    /// Runs `job`: from the cache, or the model over every tile.
    fn run(
        &self,
        job: &Job,
        cancel: Cancel<'_>,
        models: &mut HashMap<(PathBuf, Provider), Box<dyn TileModel + Send>>,
    ) -> Result<Outcome> {
        // The file it was asked for, from the cache too.
        if crate::storage::Identity::read(&job.path).ok().as_ref() != Some(&job.identity) {
            return Err(changed(
                "The photo's file changed since AI Denoise was asked for it.",
            ));
        }
        if let Some(entry) = self.shared.cache.load(&job.key) {
            // Checked again: the file may have been replaced during a slow read.
            if crate::storage::Identity::read(&job.path).ok().as_ref() != Some(&job.identity) {
                return Err(changed(
                    "The photo's file changed since AI Denoise was asked for it.",
                ));
            }
            return Ok(Outcome::Done(Arc::new(entry)));
        }
        let model_dir = self
            .shared
            .model
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                anyhow::Error::new(MissingModel::new("The AI Denoise model is not installed."))
            })?;
        self.tell(job, |_| Some(State::Running(0.)));
        let packed = (self.shared.source)(&job.path, cancel)?;
        let layout = packed.layout;
        let model = match models.entry((model_dir.clone(), job.provider)) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let model = (self.shared.loader.load)(&model_dir, job.provider).map_err(|why| {
                    // The Neural Engine's model is converted for it: the GPU runs the
                    // installed one instead. A load that failed while the job was being
                    // cancelled (the model removed, the app quitting) says nothing of the
                    // Neural Engine. WebGPU's plugin is the user's own and may find no
                    // GPU: the CPU runs the model instead.
                    if matches!(job.provider, Provider::NeuralEngine | Provider::WebGpu)
                        && !cancel.is_cancelled()
                    {
                        anyhow::Error::new(AcceleratorFailed(format!(
                            "its model could not be loaded: {why}"
                        )))
                    } else if let InferenceError::RuntimeUnavailable(_) = why {
                        // The runtimes the service was given, none of which
                        // loads: its configuration, as giving none is.
                        anyhow::Error::new(Invalid::new(why.to_string()))
                    } else {
                        anyhow!("The AI Denoise model could not be loaded: {why}")
                    }
                })?;
                e.insert(model)
            }
        };
        let grid = Grid::new(layout.packed_width, layout.packed_height).with_origin(layout.pad);
        let region = job.region.map(|[x, y, w, h]| {
            let [ax, ay] = layout.pad;
            let x0 = (x as usize + ax) / 2;
            let y0 = (y as usize + ay) / 2;
            [
                x0,
                y0,
                (w as usize).div_ceil(2).max(1),
                (h as usize).div_ceil(2).max(1),
            ]
        });
        let (tiles, first) = grid.order(region);
        let total = tiles.len();
        let mut out = Output::new(&grid);
        let reference = GainReference {
            width: layout.packed_width,
            height: layout.packed_height,
            rgb: &packed.reference,
            clipped: &packed.clipped,
        };
        let planes = rawmakase_inference::denoise::Planes {
            width: layout.packed_width,
            height: layout.packed_height,
            data: &packed.planes,
        };
        let mut last = 0usize;
        run(
            planes,
            &grid,
            &tiles,
            model.as_mut(),
            &mut out,
            cancel,
            |done, out| {
                if first > 0 && done == first && done < total {
                    // The 100% view's tiles: one partial result, at a provisional gain.
                    if let Ok(gain) = fit_gain(out, &reference) {
                        let done_mask: Vec<bool> = (0..layout.packed_height)
                            .flat_map(|y| (0..layout.packed_width).map(move |x| (x, y)))
                            .map(|(x, y)| out.is_done(x, y))
                            .collect();
                        let mut rgb: Vec<f32> = out.data.iter().map(|v| v * gain).collect();
                        rawmakase_inference::denoise::correct_dark(&mut rgb, &reference);
                        self.tell(job, |plain| {
                            let image = assemble(
                                &ModelOutput {
                                    layout,
                                    rgb: &rgb,
                                    done: Some(&done_mask),
                                    clipped: &packed.clipped,
                                },
                                plain,
                                cancel,
                            )
                            .ok()?;
                            AiSource::recover(image, cancel).ok().map(State::Partial)
                        });
                    }
                }
                // Progress at most every 5%.
                if done * 20 / total != last * 20 / total {
                    last = done;
                    self.tell(job, |_| Some(State::Running(done as f32 / total as f32)));
                }
            },
        )
        .map_err(|e| match e {
            InferenceError::Cancelled => {
                anyhow::Error::new(Cancelled::new("AI Denoise was cancelled"))
            }
            _ if cancel.is_cancelled() => {
                anyhow::Error::new(Cancelled::new("AI Denoise was cancelled"))
            }
            InferenceError::OutputInvalid(why) if job.provider != Provider::Cpu => {
                anyhow::Error::new(AcceleratorFailed(why))
            }
            // Any error of Core ML's on the Neural Engine: the GPU runs the installed model.
            // Any error of WebGPU's (a lost device, too little memory): the CPU does.
            e if matches!(job.provider, Provider::NeuralEngine | Provider::WebGpu) => {
                anyhow::Error::new(AcceleratorFailed(e.to_string()))
            }
            e => anyhow!("AI Denoise failed: {e}"),
        })?;
        let gain = fit_gain(&out, &reference).map_err(|why| anyhow!("AI Denoise failed: {why}"))?;
        let mut rgb = out.data;
        for v in &mut rgb {
            *v *= gain;
        }
        rawmakase_inference::denoise::correct_dark(&mut rgb, &reference);
        // Rejected when the file or the model changed during the run.
        let now = crate::storage::Identity::read(&job.path).ok();
        if now.as_ref() != Some(&job.identity) {
            return Err(changed("The photo's file changed while AI Denoise ran."));
        }
        if self
            .shared
            .model
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            != Some(&model_dir)
            || !model_dir.join(RAWNIND.model.name).is_file()
        {
            return Err(anyhow::Error::new(MissingModel::new(
                "The AI Denoise model was removed while it ran.",
            )));
        }
        let entry = AiEntry {
            layout,
            gain,
            rgb,
            clipped: packed.clipped,
        };
        // A result that cannot be stored at half precision is not one.
        match self.shared.cache.store(&job.key, &entry) {
            Ok(()) => {
                let stored = self
                    .shared
                    .stored
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(stored) = stored {
                    stored(&job.path);
                }
            }
            Err(e) if e.is::<crate::ai_cache::BeyondHalfPrecision>() => return Err(e),
            Err(e) => eprintln!("Could not cache the AI Denoise result: {e:#}"),
        }
        Ok(Outcome::Done(Arc::new(entry)))
    }

    /// Ends `job`: Develop gets its result, export's waiters are woken.
    fn finish(&self, job: Job, result: Result<Outcome>) {
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(e) if e.downcast_ref::<AcceleratorFailed>().is_some() => {
                // Retried on the next provider down under its key; the one that failed
                // is not used again.
                let mut queue = self.queue();
                // The reason alone: what the sentinel wraps, not its own wording.
                let why = e
                    .downcast_ref::<AcceleratorFailed>()
                    .map_or_else(|| format!("{e:#}"), |failed| failed.0.clone());
                if job.provider == Provider::NeuralEngine {
                    queue.neural_engine_failed = Some(why);
                } else {
                    if job.provider == Provider::WebGpu {
                        eprintln!("AI Denoise runs on the CPU, not WebGPU: {why}");
                    }
                    queue.gpu_off = true;
                }
                let after_neural_engine = queue.neural_engine_failed.clone();
                // Compute all redirected keys (which invoke `Loader::name`)
                // before mutating `running`, `joined`, or `pending`, so a panic
                // leaves every job and listener in `queue` for `worker_lost`.
                let next = self.usable(&queue, job.provider);
                let moved = self.key(&job.identity, next);
                let moved_pending: Vec<Option<(String, Provider)>> = queue
                    .pending
                    .iter()
                    .map(|j| {
                        let next = self.usable(&queue, j.provider);
                        (next != j.provider).then(|| (self.key(&j.identity, next), next))
                    })
                    .collect();
                let joined = std::mem::take(&mut queue.joined);
                queue.running = None;
                queue
                    .outcomes
                    .insert(job.key.clone(), Outcome::Moved(moved.clone(), next));
                // Clear any stale failure or prior redirect on the fallback key so
                // waiters following `Outcome::Moved` wait for this retried job.
                if matches!(
                    queue.outcomes.get(&moved),
                    Some(Outcome::Failed(_) | Outcome::Moved(..))
                ) {
                    queue.outcomes.remove(&moved);
                }
                let mut develop = job.develop;
                develop.extend(joined);
                let carried = match job.provider {
                    Provider::NeuralEngine => after_neural_engine.clone(),
                    _ => job.after_neural_engine.clone(),
                };
                // Queued jobs on a provider now off move too, under their new keys (their
                // waiters follow), merged where two now name the same result.
                let pending: Vec<Job> = queue.pending.drain(..).collect();
                queue.pending.push_front(Job {
                    key: moved,
                    provider: next,
                    develop,
                    after_neural_engine: carried,
                    ..job
                });
                for (mut job, redirect) in pending.into_iter().zip(moved_pending) {
                    if let Some((moved, next)) = redirect {
                        queue
                            .outcomes
                            .insert(job.key.clone(), Outcome::Moved(moved.clone(), next));
                        if matches!(
                            queue.outcomes.get(&moved),
                            Some(Outcome::Failed(_) | Outcome::Moved(..))
                        ) {
                            queue.outcomes.remove(&moved);
                        }
                        if job.provider == Provider::NeuralEngine {
                            job.after_neural_engine = after_neural_engine.clone();
                        }
                        job.key = moved;
                        job.provider = next;
                    }
                    if let Some(same) = queue.pending.iter_mut().find(|j| j.key == job.key) {
                        same.develop.extend(job.develop);
                        same.region = same.region.or(job.region);
                        // Merged into a job that didn't come off the Neural Engine, it
                        // still says why it did.
                        same.after_neural_engine =
                            same.after_neural_engine.take().or(job.after_neural_engine);
                    } else {
                        queue.pending.push_back(job);
                    }
                }
                drop(queue);
                self.shared.changed.notify_all();
                return;
            }
            // A job moved off the Neural Engine says why it was, with why it failed here.
            Err(e) => Outcome::Failed(Failure::of(&match &job.after_neural_engine {
                Some(why) => e.context(format!("The Neural Engine was given up ({why})")),
                None => e,
            })),
        };
        // The job ends here, in one step: every request accepted for it so far gets its
        // outcome below; a request after this starts a job of its own (a cache hit).
        let (cancelled, joined) = {
            let mut queue = self.queue();
            let cancelled = queue.stopped
                || queue
                    .running
                    .as_ref()
                    .is_some_and(|(_, c)| c.load(Ordering::Relaxed));
            let joined = std::mem::take(&mut queue.joined);
            queue.running = None;
            // A result is kept in memory only while exports wait for it (the cache
            // keeps it otherwise); failures are small. Only waiters on the key itself
            // count: one on a key moved here may be cancelled before it follows, and
            // nothing would then let go of the result. It finds it in the cache.
            let waited = queue.waiting.get(&job.key).is_some_and(|n| *n > 0);
            if waited || !matches!(outcome, Outcome::Done(_)) {
                queue.outcomes.insert(job.key.clone(), outcome.clone());
            }
            (cancelled, joined)
        };
        self.shared.changed.notify_all();
        let listeners: Vec<(Arc<CameraImage>, Sink)> = job
            .develop
            .iter()
            .chain(&joined)
            .filter(|(_, wanted, _)| wanted.load(Ordering::Relaxed))
            .map(|(plain, _, sink)| (plain.clone(), sink.clone()))
            .collect();
        // Each listener's result is made and handed over on its own: a panic there
        // fails that listener alone, never the jobs queued behind this one.
        let tell = |state: &dyn Fn(&Arc<CameraImage>) -> State| {
            for (plain, sink) in &listeners {
                let state = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| state(plain)))
                    .unwrap_or_else(|_| State::Failed(STOPPED_UNEXPECTEDLY.into()));
                deliver(
                    sink,
                    Update {
                        plain: Arc::downgrade(plain),
                        state,
                    },
                );
            }
        };
        match &outcome {
            Outcome::Done(entry) => tell(&|plain| {
                let image = assemble(
                    &ModelOutput {
                        layout: entry.layout,
                        rgb: &entry.rgb,
                        done: None,
                        clipped: &entry.clipped,
                    },
                    plain,
                    Cancel::NEVER,
                );
                match image.and_then(|i| AiSource::recover(i, Cancel::NEVER)) {
                    Ok(source) => State::Ready(source),
                    Err(e) => State::Failed(format!("{e:#}")),
                }
            }),
            Outcome::Failed(why) if !cancelled => tell(&|_| State::Failed(why.message.clone())),
            _ => {}
        }
    }

    /// Lets go of the model before it is removed: no job uses it from now on, the
    /// running one is cancelled, and the worker drops its ONNX sessions between jobs.
    /// Waits for that up to five seconds (a run stops within one cancel poll).
    pub fn unload(&self) {
        self.set_model(None);
        let alive = self
            .thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|t| !t.is_finished());
        let mut queue = self.queue();
        if !alive || !queue.served {
            return;
        }
        queue.unload = true;
        if let Some((_, cancel)) = &queue.running {
            cancel.store(true, Ordering::Relaxed);
        }
        self.shared.changed.notify_all();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while queue.unload && queue.served && !queue.stopped && std::time::Instant::now() < until {
            queue = self
                .shared
                .changed
                .wait_timeout(queue, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    /// Stops the worker for good: the stop flag and the running run's cancel flag are
    /// raised, and its thread is handed back for the caller's deadline (the
    /// app's shared one). Never joined here. A caller that waits here instead
    /// uses [`Service::stop_within`], which leaves the thread in place.
    pub fn stop(&self) -> Option<std::thread::JoinHandle<()>> {
        self.signal_stop();
        self.thread.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Raises the stop flag and the running run's cancel flag, and drops the
    /// queued jobs: what [`Service::stop`] and [`Service::stop_within`] do
    /// before they hand back or wait.
    fn signal_stop(&self) {
        {
            let mut queue = self.queue();
            queue.stopped = true;
            if let Some((_, cancel)) = &queue.running {
                cancel.store(true, Ordering::Relaxed);
            }
            queue.pending.clear();
        }
        self.shared.changed.notify_all();
    }

    /// The result entry for `path`, computed if need be, for a caller that blocks
    /// (export, and the development command, which measures it): coalesced with a
    /// queued or running job of the same key.
    pub fn entry(
        &self,
        path: &Path,
        file: &crate::storage::Identity,
        cancel: Cancel<'_>,
    ) -> Result<Arc<AiEntry>> {
        // Read without the queue's lock: a stalled drive must not hold up quitting.
        if crate::storage::Identity::read(path)? != *file {
            return Err(changed(CHANGED_SINCE_OPENED));
        }
        let (keyed, queue) = self.keyed(file.clone())?;
        drop(queue);
        // Read without the queue's lock; the file checked again after a slow read.
        if let Some(entry) = self.shared.cache.load(&keyed.key) {
            if crate::storage::Identity::read(path).ok().as_ref() != Some(&keyed.identity) {
                return Err(changed(CHANGED_SINCE_OPENED));
            }
            return Ok(Arc::new(entry));
        }
        let mut queue = self.queue();
        ensure_running(&queue)?;
        // A provider switched off meanwhile: the next one's key, for the same file.
        let provider = self.provider(&queue);
        let keyed = if provider == keyed.provider {
            keyed
        } else {
            Keyed {
                key: self.key(&keyed.identity, provider),
                provider,
                identity: keyed.identity,
            }
        };
        let mut key = keyed.key.clone();
        let mut provider = keyed.provider;
        // A failure of an earlier attempt is not this one's, nor a move away from a
        // provider that is in use again (the Neural Engine turned on again).
        if matches!(
            queue.outcomes.get(&key),
            Some(Outcome::Failed(_) | Outcome::Moved(..))
        ) {
            queue.outcomes.remove(&key);
        }
        let mut waiting = Waiting::new(self, &mut queue, key.clone());
        let after_neural_engine = self.reason_off_the_neural_engine(&queue, keyed.provider);
        let job = |key: &str| Job {
            key: key.to_string(),
            provider: keyed.provider,
            identity: keyed.identity.clone(),
            path: path.to_path_buf(),
            region: None,
            develop: Vec::new(),
            after_neural_engine: after_neural_engine.clone(),
        };
        let running = queue.running.as_ref().is_some_and(|(k, _)| *k == key);
        if !running && !queue.pending.iter().any(|j| j.key == key) {
            queue.pending.push_back(job(&key));
        }
        drop(queue);
        self.shared.changed.notify_all();
        self.ensure_worker();
        let mut queue = self.queue();
        loop {
            ensure_running(&queue)?;
            if cancel.is_cancelled() {
                return Err(rawmakase_cancel::Cancelled::new("Export cancelled").into());
            }
            match queue.outcomes.get(&key).cloned() {
                Some(Outcome::Done(entry)) => {
                    waiting.leave(&mut queue);
                    return Ok(entry);
                }
                Some(Outcome::Failed(why)) => return Err(why.error()),
                Some(Outcome::Moved(next, on)) => {
                    waiting.leave(&mut queue);
                    key = next;
                    provider = on;
                    waiting = Waiting::new(self, &mut queue, key.clone());
                }
                None => {
                    // Not in memory (kept only while waited for, and this waiter came
                    // after): the cache has it, or it runs again.
                    let known = queue.running.as_ref().is_some_and(|(k, _)| *k == key)
                        || queue.pending.iter().any(|j| j.key == key);
                    if !known {
                        drop(queue);
                        if let Some(entry) = self.shared.cache.load(&key) {
                            if crate::storage::Identity::read(path).ok().as_ref()
                                != Some(&keyed.identity)
                            {
                                return Err(changed(CHANGED_SINCE_OPENED));
                            }
                            return Ok(Arc::new(entry));
                        }
                        queue = self.queue();
                        ensure_running(&queue)?;
                        let known = queue.running.as_ref().is_some_and(|(k, _)| *k == key)
                            || queue.pending.iter().any(|j| j.key == key)
                            || queue.outcomes.contains_key(&key);
                        if !known {
                            let mut retry = job(&key);
                            retry.provider = provider;
                            queue.pending.push_back(retry);
                            drop(queue);
                            self.shared.changed.notify_all();
                            self.ensure_worker();
                            queue = self.queue();
                        }
                        continue;
                    }
                }
            }
            queue = self
                .shared
                .changed
                .wait_timeout(queue, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

/// One export waiting for `key`: counted while it waits, so the finished result is kept
/// in memory until the last waiter has it.
struct Waiting<'a> {
    service: &'a Service,
    key: Option<String>,
}
impl<'a> Waiting<'a> {
    fn new(service: &'a Service, queue: &mut Queue, key: String) -> Self {
        *queue.waiting.entry(key.clone()).or_default() += 1;
        Self {
            service,
            key: Some(key),
        }
    }
    fn leave(&mut self, queue: &mut Queue) {
        let Some(key) = self.key.take() else {
            return;
        };
        let left = queue.waiting.get_mut(&key).map_or(0, |n| {
            *n = n.saturating_sub(1);
            *n
        });
        if left == 0 {
            queue.waiting.remove(&key);
            if matches!(queue.outcomes.get(&key), Some(Outcome::Done(_))) {
                queue.outcomes.remove(&key);
            }
        }
    }
}
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.key.is_some() {
            let service = self.service;
            let mut queue = service.queue();
            self.leave(&mut queue);
        }
    }
}

/// Whether an export still waits for `key`'s result: one waiting on the key itself,
/// or on a key moved to it (the Neural Engine's retried on the GPU, the GPU's on the
/// CPU, or both in turn) and not yet following it, which it does at its next look.
fn exported(
    waiting: &HashMap<String, usize>,
    outcomes: &HashMap<String, Outcome>,
    key: &str,
) -> bool {
    waiting
        .iter()
        .any(|(on, n)| *n > 0 && moves_to(outcomes, on, key))
}

/// Whether `from` is `key`, or was moved to it, in as many steps as there are
/// providers to fall back to.
fn moves_to(outcomes: &HashMap<String, Outcome>, from: &str, key: &str) -> bool {
    let mut at = from;
    for _ in 0..4 {
        if at == key {
            return true;
        }
        match outcomes.get(at) {
            Some(Outcome::Moved(to, _)) => at = to,
            _ => return false,
        }
    }
    false
}

fn ensure_running(queue: &Queue) -> Result<()> {
    if queue.stopped {
        return Err(Cancelled::new("AI Denoise was stopped").into());
    }
    Ok(())
}

/// A non-finite value from an accelerated provider, or the Neural Engine's model not
/// loading: the attempt is discarded and rerun on the next provider down.
#[derive(Debug)]
struct AcceleratorFailed(String);
impl std::fmt::Display for AcceleratorFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the accelerator produced no valid result: {}", self.0)
    }
}
impl std::error::Error for AcceleratorFailed {}

impl AiBase for Service {
    fn get(
        &self,
        path: &Path,
        file: &crate::storage::Identity,
        plain: &Arc<CameraImage>,
        cancel: Cancel<'_>,
    ) -> Result<Arc<CameraImage>> {
        // The photo as opened says whether it is a RAW, not the file's name.
        if plain.metadata.is_rendered() {
            return Err(anyhow::Error::new(Unsupported(RAW_ONLY)));
        }
        let entry = self.entry(path, file, cancel)?;
        assemble(
            &ModelOutput {
                layout: entry.layout,
                rgb: &entry.rgb,
                done: None,
                clipped: &entry.clipped,
            },
            plain,
            cancel,
        )
        .map(Arc::new)
    }
}
impl Service {
    /// Stops the worker as [`Service::stop`] does, then waits, keeping its
    /// thread where every caller sees it, until it has finished or `deadline`
    /// passes, without joining it: a run stalled on a network share must not hold
    /// up a command's exit. Whether it finished.
    pub fn stop_within(&self, deadline: Duration) -> bool {
        self.signal_stop();
        // The handle stays where every caller sees it, so two stopping at
        // once, or one after another, are each told whether it has ended.
        let finished = || {
            self.thread
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_none_or(std::thread::JoinHandle::is_finished)
        };
        let until = std::time::Instant::now() + deadline;
        while !finished() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        finished()
    }

    /// Whether [`Service::stop`] was called: a stopped service runs nothing
    /// more, and every request to it is refused.
    pub fn is_stopped(&self) -> bool {
        self.queue().stopped
    }
}

pub mod pack;

/// The stand-in model and service, for this crate's tests and the app's.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod tests;
