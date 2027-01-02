//! AI Upscale's service: one bounded queue and one worker thread shared by Develop,
//! export, `rawmakase-core`, and the CLI, owning the loaded `SPAN_X2` ONNX session
//! and streaming tile outputs straight into the cycle-free 2× [`CameraImage`] and
//! banded `flate2` f16 disk cache ([`UpscaleCache`]).
//!
//! Shutdown follows `docs/shutdown.md`: [`Service::stop`] raises the stop flag and
//! the active run's cancel flag and returns the worker [`std::thread::JoinHandle`]
//! so callers enforce bounded shutdown deadlines; `Drop` never joins.
#![forbid(unsafe_code)]

pub mod pack;

use anyhow::{Result, anyhow};
use rawmakase_cancel::{Cancel, Cancelled};
use rawmakase_decode::ai::cache::BeyondHalfPrecision;
use rawmakase_decode::ai::upscale::{
    UpscaleBase, UpscaleUnsupported, assemble, check_limits, prepare_input,
};
use rawmakase_decode::ai::upscale_cache::UpscaleCache;
use rawmakase_decode::decode_cache::{decode_version, source_key};
use rawmakase_engine::develop::AiSource;
use rawmakase_inference::upscale::{Grid, TileModel, run_tiles};
use rawmakase_inference::{InferenceError, Provider, SPAN_X2, Upscaler};
use rawmakase_model::camera_data::CameraImage;
use rawmakase_model::error::{Changed, Invalid, MissingModel};
use rawmakase_model::storage;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};

/// Updates sent to Develop for the photo it requested.
pub struct Update {
    /// The 1× plain image the request was made for; stale updates for another
    /// photo or replacement decode are dropped by the receiver.
    pub plain: std::sync::Weak<CameraImage>,
    pub state: State,
}

/// Develop state for one AI Upscale request (`Ready`-only delivery: no `Partial`).
#[derive(Clone)]
pub enum State {
    Queued,
    Running(f32),
    Ready(AiSource),
    Failed(String),
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Queued => f.write_str("Queued"),
            Self::Running(p) => write!(f, "Running({p:.2})"),
            Self::Ready(_) => f.write_str("Ready"),
            Self::Failed(why) => write!(f, "Failed({why})"),
        }
    }
}

pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;
pub type Stored = Arc<dyn Fn(&Path) + Send + Sync>;

type LoadFn =
    dyn Fn(&Path, Provider) -> Result<Box<dyn TileModel + Send>, InferenceError> + Send + Sync;

/// Loads the `SPAN_X2` model on a given provider and names any custom model variant
/// for cache keying.
#[derive(Clone)]
pub struct Loader {
    load: Arc<LoadFn>,
    names: Arc<[(Provider, Option<String>)]>,
}

impl Loader {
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

    fn name(&self, provider: Provider) -> Option<&str> {
        self.names
            .iter()
            .find(|(p, _)| *p == provider)
            .and_then(|(_, name)| name.as_deref())
    }

    pub fn onnx_runtime(runtime: Vec<PathBuf>) -> Self {
        Self::new(
            move |dir: &Path, provider: Provider| load_model(&runtime, dir, provider),
            |_| None,
        )
    }
}

fn every_provider() -> [Provider; 5] {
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

/// Preferred hardware provider for AI Upscale: CoreML MLProgram GPU on Apple Silicon
/// (81.7 ms/tile, verified FP32 parity with CPU), CPU elsewhere.
pub fn preferred_provider() -> Provider {
    if cfg!(target_vendor = "apple") {
        Provider::CoreML
    } else {
        Provider::Cpu
    }
}

/// One Develop request.
pub struct Request {
    pub path: PathBuf,
    pub file: storage::Identity,
    pub plain: Arc<CameraImage>,
    pub wanted: Arc<AtomicBool>,
    pub sink: Sink,
}

/// Pre-decode cache lookup key for `id` on `provider` under `cache`'s build scope.
pub fn key(cache: &UpscaleCache, id: &storage::Identity, provider: Provider) -> String {
    key_named(cache, id, provider, None)
}

fn key_named(
    cache: &UpscaleCache,
    id: &storage::Identity,
    provider: Provider,
    model: Option<&str>,
) -> String {
    let custom = model.map(|m| format!("-{m}")).unwrap_or_default();
    source_key(
        id,
        format_args!(
            "{}-d{}-a{}-{}{custom}",
            SPAN_X2.model.sha256,
            decode_version(),
            SPAN_X2.version,
            provider.name()
        ),
        cache.build(),
    )
}

/// Library preview tag identifying the installed AI Upscale model & adapter version.
pub fn model_tag() -> String {
    format!(
        "upscale-{}-a{}",
        &SPAN_X2.model.sha256[..16],
        SPAN_X2.version
    )
}

/// Whether `key` belongs to the current AI Upscale model, decode version, and adapter
/// version for `build` (used by startup cache GC).
pub fn is_current_cache_key(key: &str, build: &str) -> bool {
    let providers = [Provider::Cpu, Provider::CoreML, Provider::WebGpu];
    providers.iter().any(|&provider| {
        key.ends_with(&format!(
            "-{}-d{}-a{}-{}-{build}",
            SPAN_X2.model.sha256,
            decode_version(),
            SPAN_X2.version,
            provider.name()
        ))
    })
}

/// Returns the cache key of a finished AI Upscale entry for `file` on any supported
/// provider if present in `cache` (computable pre-decode for Library previews).
pub fn finished(cache: &UpscaleCache, file: &storage::Identity) -> Option<String> {
    finished_with(cache, |provider| key(cache, file, provider))
}

fn finished_with(cache: &UpscaleCache, key: impl Fn(Provider) -> String) -> Option<String> {
    let providers: &[Provider] = if cfg!(target_vendor = "apple") {
        &[Provider::CoreML, Provider::Cpu]
    } else {
        &[Provider::WebGpu, Provider::Cpu]
    };
    providers
        .iter()
        .map(|&p| key(p))
        .find(|k| cache.contains(k))
}

/// Why a photo whose file changed since it was decoded gets no result.
pub const CHANGED_SINCE_OPENED: &str =
    "The photo's file changed since it was opened; open it again to use AI Upscale.";

fn deliver(sink: &Sink, update: Update) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink(update)));
}

#[derive(Clone, Debug)]
struct Failure {
    kind: FailureKind,
    message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureKind {
    Changed,
    MissingModel,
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

    fn cancelled(why: &'static str) -> Self {
        Self {
            kind: FailureKind::Cancelled(why),
            message: why.into(),
        }
    }

    fn of(e: &anyhow::Error) -> Self {
        let kind = e
            .chain()
            .find_map(|c| {
                if let Some(c) = c.downcast_ref::<Cancelled>() {
                    Some(FailureKind::Cancelled(c.message()))
                } else if let Some(u) = c.downcast_ref::<UpscaleUnsupported>() {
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
            FailureKind::Unsupported(why) | FailureKind::Cancelled(why) => why.into(),
            _ => format!("{e:#}"),
        };
        Self { kind, message }
    }

    fn into_error(self) -> anyhow::Error {
        match self.kind {
            FailureKind::Changed => anyhow::Error::new(Changed::new(self.message)),
            FailureKind::MissingModel => anyhow::Error::new(MissingModel::new(self.message)),
            FailureKind::Invalid => anyhow::Error::new(Invalid::new(self.message)),
            FailureKind::Unsupported(why) => anyhow::Error::new(UpscaleUnsupported(why)),
            FailureKind::Cancelled(why) => anyhow::Error::new(Cancelled::new(why)),
            FailureKind::Other => anyhow!("{}", self.message),
        }
    }
}

fn threads() -> usize {
    rawmakase_inference::runtime::default_threads()
        .saturating_sub(2)
        .max(2)
}

fn load_model(
    runtime: &[PathBuf],
    dir: &Path,
    provider: Provider,
) -> Result<Box<dyn TileModel + Send>, InferenceError> {
    Upscaler::load_with(
        dir,
        &rawmakase_inference::LoadOptions {
            runtime: runtime.to_vec(),
            threads: Some(threads()),
            provider: Some(provider),
        },
    )
    .map(|u| Box::new(u) as Box<dyn TileModel + Send>)
}

/// Bounded queue limit so bursty requests cannot grow unboundedly.
const MAX_QUEUED: usize = 32;

struct Waiter {
    plain: std::sync::Weak<CameraImage>,
    wanted: Arc<AtomicBool>,
    sink: Sink,
    /// Serializes per-waiter sink calls and becomes `true` once the worker
    /// delivers any `Running`, `Ready`, or `Failed` update so a trailing
    /// `State::Queued` can never arrive out of order.
    gate: Arc<Mutex<bool>>,
}

type BlockingResult = Result<Arc<CameraImage>, Failure>;

struct BlockingWaiter {
    done: Arc<(Mutex<Option<BlockingResult>>, Condvar)>,
    wanted: Arc<AtomicBool>,
}

struct ClearOnDrop<'a> {
    shared: &'a Shared,
    wanted: Arc<AtomicBool>,
}
impl Drop for ClearOnDrop<'_> {
    fn drop(&mut self) {
        self.wanted.store(false, Ordering::Relaxed);
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.pending.retain(|j| j.has_active_waiters());
    }
}

fn deliver_queued(gate: &Mutex<bool>, sink: &Sink, plain: std::sync::Weak<CameraImage>) {
    let progressed = gate.lock().unwrap_or_else(|e| e.into_inner());
    if !*progressed {
        deliver(
            sink,
            Update {
                plain,
                state: State::Queued,
            },
        );
    }
}

fn deliver_worker(gate: &Mutex<bool>, sink: &Sink, update: Update) {
    let mut progressed = gate.lock().unwrap_or_else(|e| e.into_inner());
    *progressed = true;
    deliver(sink, update);
}

struct Job {
    key: String,
    path: PathBuf,
    file: storage::Identity,
    plain: Arc<CameraImage>,
    provider: Provider,
    waiters: Vec<Waiter>,
    blocking: Vec<BlockingWaiter>,
}

fn any_active(waiters: &[Waiter], blocking: &[BlockingWaiter]) -> bool {
    blocking.iter().any(|b| b.wanted.load(Ordering::Relaxed))
        || waiters
            .iter()
            .any(|w| w.wanted.load(Ordering::Relaxed) && w.plain.upgrade().is_some())
}

impl Job {
    fn has_active_waiters(&self) -> bool {
        any_active(&self.waiters, &self.blocking)
    }
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Job>,
    in_flight: HashMap<String, InFlight>,
    working: bool,
    stopped: bool,
    unload: bool,
    active_cancel: Option<Arc<AtomicBool>>,
    /// Set if the GPU's provider (CoreML or WebGPU) failed in this session.
    gpu_disabled: bool,
}

#[derive(Default)]
struct InFlight {
    waiters: Vec<Waiter>,
    blocking: Vec<BlockingWaiter>,
}

impl InFlight {
    fn has_active_waiters(&self) -> bool {
        any_active(&self.waiters, &self.blocking)
    }
}

struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
    cache: UpscaleCache,
    stored: Mutex<Option<Stored>>,
    model: Mutex<Option<PathBuf>>,
    provider: Provider,
    loader: Loader,
}

/// Background AI Upscale service shared across Develop, export, `rawmakase-core` and CLI.
#[derive(Clone)]
pub struct Service {
    shared: Arc<Shared>,
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl Service {
    /// The app's service, on WebGPU where the user installed its plugin
    /// ([`rawmakase_inference::webgpu_offered`]), else on the [`preferred_provider`].
    pub fn new(cache: UpscaleCache, runtime: Vec<PathBuf>) -> Self {
        let provider = if rawmakase_inference::webgpu_offered(&runtime) {
            Provider::WebGpu
        } else {
            preferred_provider()
        };
        Self::on(cache, provider, runtime)
    }

    pub fn on(cache: UpscaleCache, provider: Provider, runtime: Vec<PathBuf>) -> Self {
        Self::with(cache, provider, Loader::onnx_runtime(runtime))
    }

    pub fn with(cache: UpscaleCache, provider: Provider, loader: Loader) -> Self {
        Self {
            shared: Arc::new(Shared {
                queue: Mutex::default(),
                changed: Condvar::new(),
                cache,
                stored: Mutex::new(None),
                model: Mutex::new(None),
                provider,
                loader,
            }),
            thread: Arc::default(),
        }
    }

    /// Sets the installed model pack folder (`None` if not installed).
    pub fn set_model(&self, dir: Option<PathBuf>) {
        *self.shared.model.lock().unwrap_or_else(|e| e.into_inner()) = dir;
    }

    /// Registers a callback invoked with the photo's path after a result is stored in
    /// the disk cache (used to trigger Library preview refreshes).
    pub fn set_on_stored(&self, cb: Option<Stored>) {
        *self.shared.stored.lock().unwrap_or_else(|e| e.into_inner()) = cb;
    }

    pub fn cache(&self) -> &UpscaleCache {
        &self.shared.cache
    }

    pub fn busy(&self) -> bool {
        let q = self.queue();
        q.working || !q.pending.is_empty()
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.shared.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn effective_provider(&self, q: &Queue) -> Provider {
        if q.gpu_disabled {
            Provider::Cpu
        } else if SPAN_X2.providers.contains(&self.shared.provider) {
            self.shared.provider
        } else {
            Provider::Cpu
        }
    }

    fn job_key(&self, id: &storage::Identity, provider: Provider) -> String {
        key_named(
            &self.shared.cache,
            id,
            provider,
            self.shared.loader.name(provider),
        )
    }

    fn load_cached(
        &self,
        file: &storage::Identity,
        plain: &CameraImage,
    ) -> Option<Arc<CameraImage>> {
        let key = finished_with(&self.shared.cache, |p| self.job_key(file, p))?;
        let pixels = self.shared.cache.load_for(&key, plain)?;
        assemble(plain, pixels).ok()
    }

    fn ensure_worker(&self) {
        // Lock order is always `self.thread` -> `self.shared.queue` so `stop()`
        // and `ensure_worker()` cannot race or deadlock.
        let mut handle = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if handle.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        if let Some(finished) = handle.take() {
            let _ = finished.join();
        }
        if self.queue().stopped {
            return;
        }
        let shared = Arc::clone(&self.shared);
        match std::thread::Builder::new()
            .name("rawmakase-ai-upscale".into())
            .spawn(move || worker_loop(shared))
        {
            Ok(join) => *handle = Some(join),
            Err(err) => {
                let failure = Failure::other(&format!("Could not start AI Upscale worker: {err}"));
                let drained: Vec<Job> = {
                    let mut q = self.queue();
                    q.working = false;
                    q.pending.drain(..).collect()
                };
                drop(handle);
                for job in drained {
                    fail_waiters(&job.waiters, &job.blocking, &failure);
                }
            }
        }
    }

    /// Submits a non-blocking Develop request. Disk-cache loads run on the worker
    /// thread after verifying file identity so the UI thread never blocks on
    /// multi-GB decompression. Delivers `State::Failed` immediately on reduced or
    /// oversized input, or when the service is stopping.
    pub fn request(&self, req: Request) {
        let plain_weak = Arc::downgrade(&req.plain);
        if req.plain.fast {
            deliver(
                &req.sink,
                Update {
                    plain: plain_weak,
                    state: State::Failed("AI Upscale requires a full-size decode".into()),
                },
            );
            return;
        }
        if let Err(e) = check_limits(req.plain.width, req.plain.height) {
            deliver(
                &req.sink,
                Update {
                    plain: plain_weak,
                    state: State::Failed(Failure::of(&e).message),
                },
            );
            return;
        }

        let mut q = self.queue();
        if q.stopped {
            deliver(
                &req.sink,
                Update {
                    plain: plain_weak,
                    state: State::Failed("AI Upscale service is stopping".into()),
                },
            );
            return;
        }
        q.pending.retain(Job::has_active_waiters);
        let provider = self.effective_provider(&q);
        let k = self.job_key(&req.file, provider);
        let gate = Arc::new(Mutex::new(false));
        let waiter = Waiter {
            plain: plain_weak.clone(),
            wanted: req.wanted,
            sink: req.sink.clone(),
            gate: Arc::clone(&gate),
        };

        let active_cancelled = q.unload
            || q.active_cancel
                .as_ref()
                .is_some_and(|f| f.load(Ordering::Relaxed));
        if !active_cancelled && let Some(in_flight) = q.in_flight.get_mut(&k) {
            in_flight.waiters.push(waiter);
            return;
        }
        if let Some(existing) = q.pending.iter_mut().find(|j| j.key == k) {
            existing.waiters.push(waiter);
            drop(q);
            deliver_queued(&gate, &req.sink, plain_weak);
            return;
        }
        if q.pending.len() >= MAX_QUEUED {
            drop(q);
            deliver(
                &req.sink,
                Update {
                    plain: plain_weak,
                    state: State::Failed("AI Upscale queue is full".into()),
                },
            );
            return;
        }
        // Interactive Develop requests jump ahead of background/batch jobs; they only
        // wait behind an already-running job (`q.working`).
        let queued = q.working;
        let sink = req.sink;
        q.pending.push_front(Job {
            key: k,
            path: req.path,
            file: req.file,
            plain: req.plain,
            provider,
            waiters: vec![waiter],
            blocking: Vec::new(),
        });
        drop(q);
        // Deliver `State::Queued` serialized through `gate` before waking the worker
        // so direct sink consumers never observe `Queued` after `Running`/`Ready`/`Failed`.
        if queued {
            deliver_queued(&gate, &sink, plain_weak);
        }
        self.shared.changed.notify_one();
        self.ensure_worker();
    }

    /// Unloads the cached ONNX session before model files are removed on disk,
    /// cancelling any active tile and waiting up to 5 s for the worker to drop
    /// the session.
    pub fn unload(&self) {
        self.set_model(None);
        let alive = self
            .thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|t| !t.is_finished());
        if !alive {
            return;
        }
        let mut q = self.queue();
        q.unload = true;
        if let Some(flag) = &q.active_cancel {
            flag.store(true, Ordering::Relaxed);
        }
        self.shared.changed.notify_all();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while q.unload && !q.stopped {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            q = self
                .shared
                .changed
                .wait_timeout(q, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Whether [`Self::stop`] has been called on this service.
    pub fn is_stopped(&self) -> bool {
        self.queue().stopped
    }

    fn stop_queue(&self) {
        let drained: Vec<Job> = {
            let mut q = self.queue();
            q.stopped = true;
            if let Some(flag) = &q.active_cancel {
                flag.store(true, Ordering::Relaxed);
            }
            let drained = q.pending.drain(..).collect();
            self.shared.changed.notify_all();
            drained
        };
        let cancelled = Failure::cancelled("AI Upscale stopped");
        for job in drained {
            fail_waiters(&job.waiters, &job.blocking, &cancelled);
        }
    }

    /// Signals the worker to stop and cancels any running tile immediately, returning
    /// the join handle so callers enforce bounded shutdown deadlines. Never blocks.
    pub fn stop(&self) -> Option<std::thread::JoinHandle<()>> {
        // Lock `self.thread` before `self.shared.queue` so `ensure_worker` cannot
        // spawn a worker after `stop()` has taken the handle.
        let mut handle = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        self.stop_queue();
        handle.take()
    }

    /// Stops the service and polls for worker exit until `deadline` passes without an
    /// unbounded join. Returns `true` once the worker has finished.
    pub fn stop_within(&self, deadline: std::time::Duration) -> bool {
        let mut guard = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        self.stop_queue();
        let Some(handle) = guard.as_ref() else {
            return true;
        };
        let end = std::time::Instant::now() + deadline;
        while !handle.is_finished() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if handle.is_finished() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
            true
        } else {
            false
        }
    }
}

fn verify_file_identity(path: &Path, file: &storage::Identity) -> Result<()> {
    // Synthetic unit-test paths without a backing file skip this check only when
    // `file.size == 0 && file.prefix_hash.is_empty()`.
    if file.size == 0 && file.prefix_hash.is_empty() {
        return Ok(());
    }
    let current = storage::Identity::read(path).map_err(|_| Changed::new(CHANGED_SINCE_OPENED))?;
    if current != *file {
        return Err(anyhow::Error::new(Changed::new(CHANGED_SINCE_OPENED)));
    }
    Ok(())
}

impl UpscaleBase for Service {
    fn get(
        &self,
        path: &Path,
        file: &storage::Identity,
        plain: &Arc<CameraImage>,
        cancel: Cancel<'_>,
    ) -> Result<Arc<CameraImage>> {
        cancel.check("AI Upscale cancelled")?;
        if plain.fast {
            anyhow::bail!("AI Upscale requires a full-size decode");
        }
        check_limits(plain.width, plain.height)?;
        verify_file_identity(path, file)?;
        if let Some(img) = self.load_cached(file, plain) {
            verify_file_identity(path, file)?;
            return Ok(img);
        }

        let done = Arc::new((Mutex::new(None), Condvar::new()));
        let wanted = Arc::new(AtomicBool::new(true));
        let _clear = ClearOnDrop {
            shared: &self.shared,
            wanted: Arc::clone(&wanted),
        };
        {
            let mut q = self.queue();
            if q.stopped {
                return Err(anyhow::Error::new(Cancelled::new("AI Upscale stopped")));
            }
            q.pending.retain(|j| j.has_active_waiters());
            let provider = self.effective_provider(&q);
            let k = self.job_key(file, provider);
            let bw = BlockingWaiter {
                done: Arc::clone(&done),
                wanted: Arc::clone(&wanted),
            };
            let active_cancelled = q.unload
                || q.active_cancel
                    .as_ref()
                    .is_some_and(|f| f.load(Ordering::Relaxed));
            if !active_cancelled && let Some(in_flight) = q.in_flight.get_mut(&k) {
                in_flight.blocking.push(bw);
            } else if let Some(existing) = q.pending.iter_mut().find(|j| j.key == k) {
                existing.blocking.push(bw);
            } else {
                if q.pending.len() >= MAX_QUEUED {
                    return Err(anyhow!("AI Upscale queue is full"));
                }
                q.pending.push_back(Job {
                    key: k,
                    path: path.to_path_buf(),
                    file: file.clone(),
                    plain: Arc::clone(plain),
                    provider,
                    waiters: Vec::new(),
                    blocking: vec![bw],
                });
                self.shared.changed.notify_one();
            }
        }
        self.ensure_worker();

        let (lock, cv) = &*done;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(result) = guard.take() {
                return result.map_err(Failure::into_error);
            }
            if cancel.is_cancelled() {
                return Err(anyhow::Error::new(Cancelled::new("AI Upscale cancelled")));
            }
            let (g, _) = cv
                .wait_timeout(guard, std::time::Duration::from_millis(25))
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
    }
}

fn fail_waiters(waiters: &[Waiter], blocking: &[BlockingWaiter], failure: &Failure) {
    if !matches!(failure.kind, FailureKind::Cancelled(_)) {
        for w in waiters {
            if w.wanted.load(Ordering::Relaxed) {
                deliver_worker(
                    &w.gate,
                    &w.sink,
                    Update {
                        plain: w.plain.clone(),
                        state: State::Failed(failure.message.clone()),
                    },
                );
            }
        }
    }
    for b in blocking {
        let (lock, cv) = &*b.done;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(failure.clone()));
        cv.notify_all();
    }
}

fn succeed_waiters(waiters: &[Waiter], blocking: &[BlockingWaiter], img: &Arc<CameraImage>) {
    let source = AiSource::upscale(Arc::clone(img));
    for w in waiters {
        if w.wanted.load(Ordering::Relaxed) {
            deliver_worker(
                &w.gate,
                &w.sink,
                Update {
                    plain: w.plain.clone(),
                    state: State::Ready(source.clone()),
                },
            );
        }
    }
    for b in blocking {
        let (lock, cv) = &*b.done;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(Arc::clone(img)));
        cv.notify_all();
    }
}

struct LoadedModel {
    dir: PathBuf,
    provider: Provider,
    model: Box<dyn TileModel + Send>,
}

fn worker_loop(shared: Arc<Shared>) {
    let mut loaded: Option<LoadedModel> = None;

    loop {
        let job = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.stopped {
                    q.working = false;
                    q.unload = false;
                    shared.changed.notify_all();
                    return;
                }
                if q.unload {
                    // Without the queue: a WebGPU model may wait for AI Denoise's turn on
                    // the GPU, and the app asks `busy` meanwhile.
                    drop(q);
                    loaded = None;
                    q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                    q.unload = false;
                    shared.changed.notify_all();
                    continue;
                }
                if let Some(job) = q.pending.pop_front() {
                    if !job.has_active_waiters() {
                        continue;
                    }
                    let cancel_flag = Arc::new(AtomicBool::new(false));
                    q.working = true;
                    q.active_cancel = Some(Arc::clone(&cancel_flag));
                    q.in_flight.insert(
                        job.key.clone(),
                        InFlight {
                            waiters: job.waiters,
                            blocking: job.blocking,
                        },
                    );
                    break (
                        job.key,
                        job.path,
                        job.file,
                        job.plain,
                        job.provider,
                        cancel_flag,
                    );
                }
                q.working = false;
                q.active_cancel = None;
                q = shared.changed.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };

        let (mut active_key, path, file, plain, initial_provider, cancel_flag) = job;
        let run_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_one(
                &shared,
                &mut loaded,
                &mut active_key,
                &path,
                &file,
                &plain,
                initial_provider,
                &cancel_flag,
            )
        }));
        let outcome: Result<Arc<CameraImage>, Failure> = match run_result {
            Ok(Ok(img)) => Ok(img),
            Ok(Err(e)) => Err(Failure::of(&e)),
            Err(_) => {
                loaded = None;
                Err(Failure::other("AI Upscale worker panicked"))
            }
        };

        let model_missing = shared
            .model
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none();
        let (waiters, blocking, outcome) = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.active_cancel = None;
            q.working = !q.pending.is_empty();
            // Any cancellation caused by `unload()` (removing the model mid-run,
            // whether before or during `run_tiles`) maps to `MissingModel` so active
            // waiters fail cleanly rather than stranding or reporting `Cancelled`.
            let outcome = match outcome {
                Err(f)
                    if matches!(f.kind, FailureKind::Cancelled(_))
                        && !q.stopped
                        && (q.unload || model_missing) =>
                {
                    Err(Failure {
                        kind: FailureKind::MissingModel,
                        message: "AI Upscale model was removed".into(),
                    })
                }
                other => other,
            };
            let (w, b) = match q.in_flight.remove(&active_key) {
                Some(in_flight) => (in_flight.waiters, in_flight.blocking),
                None => (Vec::new(), Vec::new()),
            };
            (w, b, outcome)
        };

        match outcome {
            Ok(img) => succeed_waiters(&waiters, &blocking, &img),
            Err(failure) => fail_waiters(&waiters, &blocking, &failure),
        }
    }
}

/// Disables the GPU for the rest of this service's lifetime, re-keying the active
/// `in_flight` entry and migrating all queued `pending` jobs to `Provider::Cpu`
/// (merging duplicates so deduplication and progress delivery stay intact).
fn disable_gpu(shared: &Shared, active_key: &mut String, file: &storage::Identity) {
    let cpu_name = shared.loader.name(Provider::Cpu);
    let new_key = key_named(&shared.cache, file, Provider::Cpu, cpu_name);
    let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
    q.gpu_disabled = true;
    if new_key != *active_key {
        if let Some(old) = q.in_flight.remove(active_key.as_str()) {
            let target = q.in_flight.entry(new_key.clone()).or_default();
            target.waiters.extend(old.waiters);
            target.blocking.extend(old.blocking);
        }
        *active_key = new_key;
    }
    let old_pending = std::mem::take(&mut q.pending);
    let mut migrated: VecDeque<Job> = VecDeque::with_capacity(old_pending.len());
    for mut job in old_pending {
        let cpu_key = key_named(&shared.cache, &job.file, Provider::Cpu, cpu_name);
        if let Some(in_flight) = q.in_flight.get_mut(&cpu_key) {
            in_flight.waiters.extend(job.waiters);
            in_flight.blocking.extend(job.blocking);
            continue;
        }
        if let Some(existing) = migrated.iter_mut().find(|j| j.key == cpu_key) {
            existing.waiters.extend(job.waiters);
            existing.blocking.extend(job.blocking);
            continue;
        }
        job.provider = Provider::Cpu;
        job.key = cpu_key;
        migrated.push_back(job);
    }
    q.pending = migrated;
}

#[allow(clippy::too_many_arguments)]
fn run_one(
    shared: &Arc<Shared>,
    loaded: &mut Option<LoadedModel>,
    active_key: &mut String,
    path: &Path,
    file: &storage::Identity,
    plain: &Arc<CameraImage>,
    initial_provider: Provider,
    cancel_flag: &Arc<AtomicBool>,
) -> Result<Arc<CameraImage>> {
    let cancel = Cancel::new(cancel_flag);
    cancel.check("AI Upscale cancelled")?;

    verify_file_identity(path, file)?;

    // Check disk cache across supported providers on the worker thread before
    // preparing inputs or loading ONNX Runtime.
    if let Some(cached_key) = finished_with(&shared.cache, |p| {
        key_named(&shared.cache, file, p, shared.loader.name(p))
    }) && let Some(pixels) = shared.cache.load_for(&cached_key, plain)
    {
        verify_file_identity(path, file)?;
        return assemble(plain, pixels);
    }

    let model_dir = shared
        .model
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| {
            anyhow::Error::new(MissingModel::new(
                "AI Upscale model is not installed. Download it from the Detail panel or run `rawmakase install-model ai-upscale`.",
            ))
        })?;

    // Emit initial `Running(0.0)` so Develop switches from "Waiting for another
    // photo…" as soon as input preparation and model loading start.
    {
        let sinks: Vec<_> = {
            let q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.in_flight
                .get(active_key.as_str())
                .map(|f| {
                    f.waiters
                        .iter()
                        .map(|w| {
                            (
                                w.plain.clone(),
                                Arc::clone(&w.wanted),
                                Arc::clone(&w.gate),
                                w.sink.clone(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        for (w_plain, wanted, gate, sink) in sinks {
            if wanted.load(Ordering::Relaxed) {
                deliver_worker(
                    &gate,
                    &sink,
                    Update {
                        plain: w_plain,
                        state: State::Running(0.0),
                    },
                );
            }
        }
    }

    // Prepare domain-accurate [0, 1] input once across any provider retry.
    let prepared = prepare_input(plain, cancel)?;
    let grid = Grid::new(prepared.width, prepared.height);
    let (out_w, out_h) = grid.output_size();

    let mut provider = if shared
        .queue
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .gpu_disabled
    {
        Provider::Cpu
    } else {
        initial_provider
    };

    loop {
        cancel.check("AI Upscale cancelled")?;
        if let Some(pixels) = shared.cache.load_for(active_key, plain) {
            verify_file_identity(path, file)?;
            return assemble(plain, pixels);
        }
        let need_reload = loaded
            .as_ref()
            .is_none_or(|m| m.dir != model_dir || m.provider != provider);
        if need_reload {
            *loaded = None;
            match (shared.loader.load)(&model_dir, provider) {
                Ok(model) => {
                    *loaded = Some(LoadedModel {
                        dir: model_dir.clone(),
                        provider,
                        model,
                    });
                }
                // One that failed while the job was being cancelled (the model removed,
                // the app quitting) says nothing of the GPU.
                Err(_) if cancel.is_cancelled() => {
                    return Err(anyhow::Error::new(Cancelled::new("AI Upscale cancelled")));
                }
                Err(e) if provider != Provider::Cpu => {
                    if provider == Provider::WebGpu {
                        eprintln!("AI Upscale runs on the CPU, not WebGPU: {e}");
                    }
                    disable_gpu(shared, active_key, file);
                    provider = Provider::Cpu;
                    continue;
                }
                Err(InferenceError::ModelInvalid(msg)) => {
                    return Err(anyhow::Error::new(MissingModel::new(msg)));
                }
                Err(InferenceError::RuntimeUnavailable(msg)) => {
                    return Err(anyhow::Error::new(Invalid::new(msg)));
                }
                Err(InferenceError::Cancelled) => {
                    return Err(anyhow::Error::new(Cancelled::new("AI Upscale cancelled")));
                }
                Err(e) => return Err(anyhow!("{e}")),
            }
        }

        let model = &mut loaded.as_mut().expect("loaded above").model;
        let mut out_pixels = vec![[0f32; 3]; out_w * out_h];
        let transform = prepared.transform;
        let result = run_tiles(
            &prepared.pixels,
            &grid,
            model.as_mut(),
            cancel,
            |done, total, core| {
                for dy in 0..core.out_height() {
                    let row = (core.out_y() + dy) * out_w + core.out_x();
                    for dx in 0..core.out_width() {
                        out_pixels[row + dx] = transform.invert_pixel(core.pixel(dx, dy));
                    }
                }
                let progress = done as f32 / total.max(1) as f32;
                let (still_wanted, sinks) = {
                    let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                    match q.in_flight.get(active_key.as_str()) {
                        Some(f) if f.has_active_waiters() => (
                            true,
                            f.waiters
                                .iter()
                                .map(|w| {
                                    (
                                        w.plain.clone(),
                                        Arc::clone(&w.wanted),
                                        Arc::clone(&w.gate),
                                        w.sink.clone(),
                                    )
                                })
                                .collect::<Vec<_>>(),
                        ),
                        _ => {
                            // Remove the dead `in_flight` entry and raise `cancel_flag`
                            // under the same queue lock so any caller arriving while
                            // this run unwinds enqueues a fresh job instead of attaching
                            // to an already-aborted entry.
                            cancel_flag.store(true, Ordering::Relaxed);
                            q.in_flight.remove(active_key.as_str());
                            (false, Vec::new())
                        }
                    }
                };
                if !still_wanted {
                    return;
                }
                for (w_plain, wanted, gate, sink) in sinks {
                    if wanted.load(Ordering::Relaxed) {
                        deliver_worker(
                            &gate,
                            &sink,
                            Update {
                                plain: w_plain,
                                state: State::Running(progress),
                            },
                        );
                    }
                }
            },
        );

        match result {
            Ok(()) => {
                if cancel.is_cancelled() {
                    return Err(anyhow::Error::new(Cancelled::new("AI Upscale cancelled")));
                }
                // Re-verify the source file did not change while tiles ran before
                // persisting to cache or publishing the result.
                verify_file_identity(path, file)?;
                // Store into banded disk cache: data-range / finiteness errors fail
                // the job, while non-fatal I/O errors (ENOSPC, unplugged cache drive)
                // log and still return the valid in-memory result.
                let cached = match shared.cache.store(
                    active_key,
                    plain.width,
                    plain.height,
                    plain.metadata.is_rendered(),
                    &out_pixels,
                ) {
                    Ok(()) => shared.cache.limit() > 0 && shared.cache.contains(active_key),
                    Err(e) if e.is::<BeyondHalfPrecision>() => return Err(e),
                    Err(e) => {
                        eprintln!("Could not cache AI Upscale result: {e:#}");
                        false
                    }
                };
                let assembled = assemble(plain, out_pixels)?;
                // Re-verify the source file did not change or vanish during disk
                // cache compression/I/O before firing `on_stored` or returning.
                verify_file_identity(path, file)?;
                if cached
                    && let Some(cb) = shared
                        .stored
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone()
                {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(path)));
                }
                return Ok(assembled);
            }
            Err(InferenceError::Cancelled) => {
                return Err(anyhow::Error::new(Cancelled::new("AI Upscale cancelled")));
            }
            // Non-finite tile output on the GPU, or any error of WebGPU's (a lost device,
            // too little memory): disable the GPU session-wide, migrate pending/in-flight
            // jobs, and fall back to CPU automatically.
            Err(e)
                if provider == Provider::WebGpu
                    || provider == Provider::CoreML
                        && matches!(e, InferenceError::OutputInvalid(_)) =>
            {
                if provider == Provider::WebGpu {
                    eprintln!("AI Upscale runs on the CPU, not WebGPU: {e}");
                }
                *loaded = None;
                disable_gpu(shared, active_key, file);
                provider = Provider::Cpu;
                continue;
            }
            Err(e) => return Err(anyhow!("{e}")),
        }
    }
}

/// Stand-in 2× mock loader and model directory for offline unit/integration tests.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Deterministic nearest-neighbor 2× mock `TileModel` (repeats each pixel into 2×2).
    pub struct MockUpscaler {
        pub runs: Arc<AtomicUsize>,
        pub poison_provider: Option<Provider>,
        pub provider: Provider,
    }

    impl TileModel for MockUpscaler {
        fn run(&mut self, input: &[f32], cancel: Cancel<'_>) -> Result<Vec<f32>, InferenceError> {
            if cancel.is_cancelled() {
                return Err(InferenceError::Cancelled);
            }
            self.runs.fetch_add(1, Ordering::Relaxed);
            let s = SPAN_X2.tile;
            let o = SPAN_X2.scale * s;
            let mut out = vec![0f32; 3 * o * o];
            if self.poison_provider == Some(self.provider) {
                out[0] = f32::NAN;
                return Ok(out);
            }
            for c in 0..3 {
                for y in 0..s {
                    for x in 0..s {
                        let v = input[(c * s + y) * s + x];
                        for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                            out[(c * o + 2 * y + dy) * o + 2 * x + dx] = v;
                        }
                    }
                }
            }
            Ok(out)
        }
    }

    /// Returns a [`Loader`] backed by [`MockUpscaler`] and its tile-run counter.
    pub fn mock_loader(poison_provider: Option<Provider>) -> (Loader, Arc<AtomicUsize>) {
        let runs = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&runs);
        let loader = Loader::new(
            move |_, provider| {
                Ok(Box::new(MockUpscaler {
                    runs: Arc::clone(&counter),
                    poison_provider,
                    provider,
                }) as Box<dyn TileModel + Send>)
            },
            |_| Some("mock".into()),
        );
        (loader, runs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_model::camera_data::{Metadata, Source};
    use std::sync::atomic::Ordering;

    fn sample_plain(w: u32, h: u32, source: Source) -> Arc<CameraImage> {
        let mut im = CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels: vec![[0.25, 0.35, 0.45]; (w * h) as usize].into(),
            metadata: Metadata {
                width: w,
                height: h,
                raw_width: w,
                raw_height: h,
                crop_width: w,
                crop_height: h,
                wb: [1.8, 1.0, 1.5],
                daylight_wb: [1.8, 1.0, 1.5],
                source,
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.0,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        im.pixels.share();
        let twin = im.clone();
        let _ = im.recovered.set(Arc::new(twin));
        Arc::new(im)
    }

    fn blank_id() -> storage::Identity {
        storage::Identity {
            size: 0,
            modified_ns: 0,
            prefix_hash: String::new(),
        }
    }

    #[test]
    fn service_upscales_caches_and_falls_back_from_a_poisoned_gpu_to_cpu() {
        falls_back_to_the_cpu(Provider::CoreML);
        falls_back_to_the_cpu(Provider::WebGpu);
    }

    /// WebGPU's plugin is the user's own: one that doesn't load leaves the CPU's result.
    #[test]
    fn webgpu_that_does_not_load_gives_way_to_the_cpu() {
        let dir = tempfile::tempdir().unwrap();
        let cache = UpscaleCache::new(dir.path().join("cache"), 1 << 28, "test");
        let (mock, runs) = test_support::mock_loader(None);
        let loader = Loader::new(
            move |dir, provider| match provider {
                Provider::WebGpu => Err(InferenceError::Failed("no GPU".into())),
                other => (mock.load)(dir, other),
            },
            |_| None,
        );
        let service = Service::with(cache, Provider::WebGpu, loader);
        service.set_model(Some(dir.path().to_path_buf()));
        let plain = sample_plain(16, 12, Source::Raw);
        let id = blank_id();
        service
            .get(Path::new("photo.dng"), &id, &plain, Cancel::NEVER)
            .unwrap();
        assert_eq!(runs.load(Ordering::Relaxed), 1);
        assert!(
            service
                .cache()
                .contains(&key(service.cache(), &id, Provider::Cpu))
        );
        assert!(service.stop_within(std::time::Duration::from_secs(2)));
    }

    fn falls_back_to_the_cpu(provider: Provider) {
        let dir = tempfile::tempdir().unwrap();
        let cache = UpscaleCache::new(dir.path().join("cache"), 1 << 28, "test");
        let (loader, runs) = test_support::mock_loader(Some(provider));
        let service = Service::with(cache, provider, loader);
        service.set_model(Some(dir.path().to_path_buf()));

        let plain = sample_plain(16, 12, Source::Raw);
        let id = blank_id();
        let img = service
            .get(Path::new("photo.dng"), &id, &plain, Cancel::NEVER)
            .unwrap();
        assert_eq!((img.width, img.height), (32, 24));
        // 1 poisoned GPU tile + 1 clean CPU tile = 2 runs.
        assert_eq!(runs.load(Ordering::Relaxed), 2);
        // Second request hits disk cache with zero inference runs.
        let cached = service
            .get(Path::new("photo.dng"), &id, &plain, Cancel::NEVER)
            .unwrap();
        assert_eq!((cached.width, cached.height), (32, 24));
        assert_eq!(runs.load(Ordering::Relaxed), 2);

        if let Some(h) = service.stop() {
            h.join().unwrap();
        }
    }

    #[test]
    fn missing_model_and_oversized_photo_fail_cleanly_and_clear_busy() {
        let dir = tempfile::tempdir().unwrap();
        let cache = UpscaleCache::new(dir.path().join("cache"), 1 << 28, "test");
        let (loader, _) = test_support::mock_loader(None);
        let service = Service::with(cache, Provider::Cpu, loader);
        // No model dir configured: fails with MissingModel and clears busy.
        let plain = sample_plain(8, 8, Source::Rendered);
        let Err(err) = service.get(Path::new("a.jpg"), &blank_id(), &plain, Cancel::NEVER) else {
            panic!("expected missing model error");
        };
        assert!(err.is::<MissingModel>(), "{err:#}");
        assert!(!service.busy());

        if let Some(h) = service.stop() {
            h.join().unwrap();
        }
    }

    #[test]
    fn key_and_gc_predicate_match_current_model() {
        let cache = UpscaleCache::none();
        let id = storage::Identity {
            size: 123,
            modified_ns: 456,
            prefix_hash: "abc".into(),
        };
        for provider in SPAN_X2.providers {
            let k = key(&cache, &id, *provider);
            assert!(is_current_cache_key(&k, cache.build()), "{k}");
        }
        assert!(!is_current_cache_key("stale-key", cache.build()));
    }

    #[test]
    fn cache_write_io_error_is_non_fatal_and_changed_file_rejects_cache_hit() {
        let dir = tempfile::tempdir().unwrap();
        // Blocking file where the cache directory should be created triggers an I/O error.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, b"not a directory").unwrap();
        let cache = UpscaleCache::new(blocked.join("sub"), 1 << 28, "test");
        let (loader, _) = test_support::mock_loader(None);
        let service = Service::with(cache, Provider::Cpu, loader);
        service.set_model(Some(dir.path().to_path_buf()));

        let photo = dir.path().join("photo.jpg");
        std::fs::write(&photo, b"v1").unwrap();
        let id1 = storage::Identity::read(&photo).unwrap();
        let plain = sample_plain(8, 8, Source::Rendered);
        // Unwritable cache still returns the valid 2× image.
        let out = service.get(&photo, &id1, &plain, Cancel::NEVER).unwrap();
        assert_eq!((out.width, out.height), (16, 16));
        assert!(service.stop_within(std::time::Duration::from_secs(2)));

        // Writable cache populates entry, then modifying the file on disk rejects
        // the stale cache hit with `Changed`.
        let cache2 = UpscaleCache::new(dir.path().join("ok-cache"), 1 << 28, "test");
        let (loader2, _) = test_support::mock_loader(None);
        let service2 = Service::with(cache2, Provider::Cpu, loader2);
        service2.set_model(Some(dir.path().to_path_buf()));
        let _ = service2.get(&photo, &id1, &plain, Cancel::NEVER).unwrap();
        std::fs::write(&photo, b"v2-modified-longer").unwrap();
        let Err(err) = service2.get(&photo, &id1, &plain, Cancel::NEVER) else {
            panic!("expected Changed error after file modification");
        };
        assert!(err.is::<Changed>(), "{err:#}");
        assert!(service2.stop_within(std::time::Duration::from_secs(2)));
    }

    #[test]
    fn coreml_fallback_migrates_queued_pending_jobs_to_cpu() {
        let dir = tempfile::tempdir().unwrap();
        let cache = UpscaleCache::new(dir.path().join("cache"), 1 << 28, "test");
        let (loader, runs) = test_support::mock_loader(Some(Provider::CoreML));
        let service = Service::with(cache, Provider::CoreML, loader);
        service.set_model(Some(dir.path().to_path_buf()));

        let plain_a = sample_plain(16, 12, Source::Raw);
        let plain_b = sample_plain(16, 12, Source::Raw);
        let id_a = storage::Identity {
            size: 0,
            modified_ns: 1,
            prefix_hash: String::new(),
        };
        let id_b = storage::Identity {
            size: 0,
            modified_ns: 2,
            prefix_hash: String::new(),
        };

        // Enqueue both under CoreML before the worker finishes job A: job A hits
        // poisoned CoreML (1 CoreML + 1 CPU = 2 runs), migrates job B to CPU, and
        // job B runs ONLY on CPU (1 run, total = 3 instead of 4).
        let (tx, rx) = std::sync::mpsc::channel();
        let wanted = Arc::new(AtomicBool::new(true));
        for (plain, id) in [(&plain_a, &id_a), (&plain_b, &id_b)] {
            let tx = tx.clone();
            service.request(Request {
                path: PathBuf::from("photo.dng"),
                file: id.clone(),
                plain: Arc::clone(plain),
                wanted: Arc::clone(&wanted),
                sink: Arc::new(move |u| {
                    if matches!(u.state, State::Ready(_) | State::Failed(_)) {
                        let _ = tx.send(u);
                    }
                }),
            });
        }
        let mut ready = 0;
        for _ in 0..2 {
            let u = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("result");
            assert!(matches!(u.state, State::Ready(_)));
            ready += 1;
        }
        assert_eq!(ready, 2);
        assert_eq!(runs.load(Ordering::Relaxed), 3);
        assert!(service.stop_within(std::time::Duration::from_secs(2)));
    }

    #[test]
    fn cancelled_blocking_get_releases_pending_image_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let cache = UpscaleCache::new(dir.path().join("cache"), 1 << 20, "test");
        let model_dir = dir.path().join("model");
        std::fs::create_dir_all(&model_dir).unwrap();

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let entered_tx = Arc::new(Mutex::new(Some(entered_tx)));

        struct BlockingModel {
            entered: Arc<Mutex<Option<std::sync::mpsc::Sender<()>>>>,
            release: Arc<Mutex<std::sync::mpsc::Receiver<()>>>,
        }
        impl TileModel for BlockingModel {
            fn run(
                &mut self,
                input: &[f32],
                cancel: Cancel<'_>,
            ) -> Result<Vec<f32>, InferenceError> {
                if let Some(tx) = self.entered.lock().unwrap().take() {
                    let _ = tx.send(());
                    let _ = self
                        .release
                        .lock()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(5));
                }
                let mut m = test_support::MockUpscaler {
                    runs: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                    poison_provider: None,
                    provider: Provider::Cpu,
                };
                m.run(input, cancel)
            }
        }

        let loader = Loader::new(
            move |_, _| {
                Ok(Box::new(BlockingModel {
                    entered: Arc::clone(&entered_tx),
                    release: Arc::clone(&release_rx),
                }) as Box<dyn TileModel + Send>)
            },
            |_| Some("blocking-mock".into()),
        );
        let service = Service::with(cache, Provider::Cpu, loader);
        service.set_model(Some(model_dir));

        let file_a = dir.path().join("a.png");
        let file_b = dir.path().join("b.png");
        std::fs::write(&file_a, b"a").unwrap();
        std::fs::write(&file_b, b"b").unwrap();
        let id_a = storage::Identity::read(&file_a).unwrap();
        let id_b = storage::Identity::read(&file_b).unwrap();
        let plain_a = sample_plain(4, 4, Source::Raw);
        let plain_b = sample_plain(4, 4, Source::Raw);

        // Occupy the worker with photo A.
        let svc_a = service.clone();
        let t_a = std::thread::spawn(move || {
            let _ = svc_a.get(&file_a, &id_a, &plain_a, Cancel::NEVER);
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("worker running A");

        // Queue photo B on a thread, then cancel it while A is still running.
        let cancel_b = Arc::new(AtomicBool::new(false));
        let weak_b = Arc::downgrade(&plain_b);
        let svc_b = service.clone();
        let cancel_b_c = Arc::clone(&cancel_b);
        let t_b = std::thread::spawn(move || {
            let res = svc_b.get(&file_b, &id_b, &plain_b, Cancel::new(&cancel_b_c));
            assert!(res.is_err());
            // Dropping `plain_b` after `get` returns must leave zero strong refs
            // inside `Service` even while A is still blocked!
            drop(plain_b);
            assert!(
                weak_b.upgrade().is_none(),
                "cancelled pending job must release plain image before get() returns"
            );
        });

        // Wait briefly until B is queued, then cancel B while A stays blocked.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while service.queue().pending.is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cancel_b.store(true, Ordering::Relaxed);
        t_b.join().unwrap();

        let _ = release_tx.send(());
        t_a.join().unwrap();
        assert!(service.stop_within(std::time::Duration::from_secs(2)));
    }

    #[test]
    fn queued_gate_never_delivers_queued_after_worker_progress() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_c = Arc::clone(&events);
        let sink: Sink = Arc::new(move |u| {
            let tag = match u.state {
                State::Queued => "queued",
                State::Running(_) => "running",
                State::Ready(_) => "ready",
                State::Failed(_) => "failed",
            };
            events_c.lock().unwrap().push(tag);
        });
        let plain = sample_plain(2, 2, Source::Raw);
        let gate = Arc::new(Mutex::new(false));
        deliver_worker(
            &gate,
            &sink,
            Update {
                plain: Arc::downgrade(&plain),
                state: State::Running(0.0),
            },
        );
        deliver_queued(&gate, &sink, Arc::downgrade(&plain));
        assert_eq!(*events.lock().unwrap(), vec!["running"]);
    }
}
