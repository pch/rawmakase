//! Server mode: `rawmakase-cli serve` (HTTP and JSON) and `rawmakase-cli
//! worker` (JSON lines on stdin and stdout).
//!
//! Both front ends hand each [`RenderRequest`] to one [`JobServer`], which
//! captures it into a [`CapturedJob`](crate::captured_job::CapturedJob) before queueing and runs it with
//! [`execute_job`]. The server's admission, in order:
//!
//! 1. A draining server refuses the request (`draining`, HTTP 503).
//! 2. At most [`ServerConfig::max_queue`] jobs are admitted at once, captured,
//!    waiting or running; one more is refused (`queue_full`, HTTP 503).
//! 3. The request is captured ([`capture_job`]); a refusal is reported before
//!    the job is queued (unsafe path, uncarried mask pixels, a job larger than
//!    the memory limit, ...).
//! 4. The job waits for one of [`ServerConfig::workers`] execution slots, then
//!    reserves its memory estimate under the hard limit
//!    ([`crate::memory::MemoryLimiter`]) while it decodes and renders.
//!
//! Every admitted job has its own cancel flag. A front end sets it when its
//! client goes away (an HTTP disconnect, a worker-mode `cancel` line); the
//! server sets every flag when a drain runs out of time
//! ([`JobServer::shutdown`]). See `docs/shutdown.md` for the shutdown order.
pub mod command;
pub mod config;
pub mod http;
pub mod worker;

#[cfg(test)]
mod tests;

use crate::captured_job::{
    AssetSnapshot, BuildIdentity, CaptureContext, ExecutionEnv, JobReport, JobStatus,
    RenderOutcome, RenderRequest, S3ProfileRegistry, UploadOutcome, capture_job, execute_job,
};
use crate::memory::{MemoryLimiter, MemorySnapshot};
use crate::safe_path::AllowedRoots;
use rawmakase_cancel::Cancel;
use rawmakase_inference::Provider;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long a drain that ran out of time waits for cancelled jobs to stop.
/// Every stage polls its cancel flag at least once per band or chunk, so a
/// cancelled job ends well within it.
pub const CANCEL_GRACE: Duration = Duration::from_secs(10);

/// Maximum size of a single JSON request payload (HTTP body or worker line):
/// room for a recipe, an XMP and an inline profile.
pub(super) const MAX_BODY_BYTES: usize = 48 * 1024 * 1024;

/// What a [`JobServer`] is built from: everything a job can use, fixed for
/// the server's lifetime.
pub struct ServerConfig {
    /// Folders local inputs (photos, recipes, XMPs, profiles) open under.
    pub input_roots: AllowedRoots,
    /// Folders local outputs are written under.
    pub output_roots: AllowedRoots,
    /// The administrator's S3 profiles, by name.
    pub s3: Arc<S3ProfileRegistry>,
    /// Camera and lens profiles, Lensfun and raw defaults, read once at start.
    pub assets: Arc<AssetSnapshot>,
    /// This build's identity, part of every job's digest.
    pub build: BuildIdentity,
    /// Where sources are copied and outputs staged before publishing.
    pub staging_dir: PathBuf,
    /// The installed AI Denoise model, if any.
    pub ai_denoise_model: Option<PathBuf>,
    /// The ONNX Runtime provider recorded in an AI Denoise job's identity.
    pub ai_denoise_provider: Provider,
    /// The installed AI Upscale model, if any.
    pub ai_upscale_model: Option<PathBuf>,
    /// The ONNX Runtime provider recorded in an AI Upscale job's identity.
    pub ai_upscale_provider: Provider,
    /// The hard memory limit and its waiters.
    pub memory: MemoryLimiter,
    /// Jobs admitted at once: captured, waiting or running.
    pub max_queue: usize,
    /// Jobs executing at once.
    pub workers: usize,
    /// Renderer, caches and AI Denoise for execution.
    pub env: ExecutionEnv,
}

/// A [`JobServer`]'s live counts, for `GET /v1/health`.
#[derive(Clone, Debug, Serialize)]
pub struct ServerStatus {
    /// Whether the server refuses new jobs while it drains.
    pub draining: bool,
    /// Jobs admitted: captured, waiting or running.
    pub admitted: usize,
    /// Jobs holding an execution slot.
    pub running: usize,
    /// The memory limiter's reservations.
    #[serde(serialize_with = "memory_json")]
    pub memory: MemorySnapshot,
}

fn memory_json<S: serde::Serializer>(m: &MemorySnapshot, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let mut st = s.serialize_struct("Memory", 4)?;
    st.serialize_field("limit_bytes", &m.limit_bytes)?;
    st.serialize_field("used_bytes", &m.used_bytes)?;
    st.serialize_field("active_jobs", &m.active_jobs)?;
    st.serialize_field("waiting_jobs", &m.waiting_jobs)?;
    st.end()
}

/// Captures, queues and runs render jobs for both server front ends.
#[derive(Clone)]
pub struct JobServer {
    inner: Arc<Inner>,
}

struct Inner {
    config: ServerConfig,
    state: Mutex<State>,
    /// Signalled whenever a job leaves or a slot frees.
    changed: Condvar,
}

#[derive(Default)]
struct State {
    draining: bool,
    running: usize,
    next_ticket: u64,
    /// Every admitted job's cancel flag, by ticket.
    admitted: HashMap<u64, Arc<AtomicBool>>,
}

/// One admitted job's place in the server. Dropping it (after the front end
/// has written the job's report) frees the place, so a drain waits for the
/// report to be delivered, not only for the render.
pub struct Admission {
    server: JobServer,
    ticket: u64,
    cancel: Arc<AtomicBool>,
}

impl Admission {
    /// The flag that cancels this job; a front end sets it when its client
    /// goes away.
    pub fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.cancel
    }

    /// Captures `request` and, unless refused, runs it to its report. A panic
    /// inside capture or execution is reported as a failed render; the job's
    /// memory reservation and execution slot are released either way.
    pub fn run(&self, request: &RenderRequest) -> JobReport {
        let cancel = Cancel::new(&self.cancel);
        let inner = &self.server.inner;
        let config = &inner.config;
        let id = request.id.clone();
        let ctx = CaptureContext {
            input_roots: &config.input_roots,
            output_roots: &config.output_roots,
            s3: &config.s3,
            assets: Arc::clone(&config.assets),
            build: config.build.clone(),
            memory: &config.memory,
            ai_denoise_model_dir: config.ai_denoise_model.as_deref(),
            ai_denoise_provider: config.ai_denoise_provider,
            ai_upscale_model_dir: config.ai_upscale_model.as_deref(),
            ai_upscale_provider: config.ai_upscale_provider,
            staging_dir: &config.staging_dir,
        };
        let captured = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            capture_job(request, &ctx, cancel)
        })) {
            Ok(Ok(job)) => job,
            Ok(Err(e)) => return JobReport::rejected(id, &e),
            Err(_) => {
                return refused(
                    id,
                    JobStatus::Rejected,
                    "capture_failed",
                    "capture panicked",
                );
            }
        };
        let Some(_slot) = self.server.slot(cancel) else {
            return cancelled_report(id, "Job cancelled while waiting for a worker");
        };
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute_job(&captured, &config.env, cancel)
        })) {
            Ok(report) => report,
            Err(_) => {
                let mut report = refused(
                    id,
                    JobStatus::RenderFailed,
                    "render_failed",
                    "render panicked",
                );
                report.job_digest = Some(captured.job_digest.clone());
                report.render_digest = Some(captured.render_digest.clone());
                report
            }
        }
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        let inner = &self.server.inner;
        inner.lock().admitted.remove(&self.ticket);
        inner.changed.notify_all();
    }
}

/// An execution slot held while a job runs.
struct Slot {
    server: JobServer,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let inner = &self.server.inner;
        let mut state = inner.lock();
        state.running = state.running.saturating_sub(1);
        drop(state);
        inner.changed.notify_all();
    }
}

impl JobServer {
    /// A server running jobs with `config`.
    pub fn new(config: ServerConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                config,
                state: Mutex::new(State::default()),
                changed: Condvar::new(),
            }),
        }
    }

    /// Admits one job, or refuses it with the report to send: `draining`
    /// once [`Self::begin_drain`] has run, `queue_full` while
    /// [`ServerConfig::max_queue`] jobs are admitted.
    #[expect(clippy::result_large_err, reason = "the refusal is the report sent")]
    pub fn admit(&self, id: Option<String>) -> Result<Admission, JobReport> {
        let mut state = self.inner.lock();
        if state.draining {
            return Err(refused(
                id,
                JobStatus::Rejected,
                "draining",
                "server is shutting down and accepts no new jobs",
            ));
        }
        if state.admitted.len() >= self.inner.config.max_queue {
            return Err(refused(
                id,
                JobStatus::Rejected,
                "queue_full",
                &format!(
                    "server already has {} jobs admitted",
                    self.inner.config.max_queue
                ),
            ));
        }
        let ticket = state.next_ticket;
        state.next_ticket += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        state.admitted.insert(ticket, Arc::clone(&cancel));
        Ok(Admission {
            server: self.clone(),
            ticket,
            cancel,
        })
    }

    /// Waits for an execution slot; `None` once `cancel` is set.
    fn slot(&self, cancel: Cancel<'_>) -> Option<Slot> {
        let mut state = self.inner.lock();
        loop {
            if cancel.is_cancelled() {
                return None;
            }
            if state.running < self.inner.config.workers.max(1) {
                state.running += 1;
                return Some(Slot {
                    server: self.clone(),
                });
            }
            state = self
                .inner
                .changed
                .wait_timeout(state, Duration::from_millis(25))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Jobs admitted at once.
    pub fn max_queue(&self) -> usize {
        self.inner.config.max_queue
    }

    /// Live counts for health checks.
    pub fn status(&self) -> ServerStatus {
        let state = self.inner.lock();
        ServerStatus {
            draining: state.draining,
            admitted: state.admitted.len(),
            running: state.running,
            memory: self.inner.config.memory.snapshot(),
        }
    }

    /// Stops admitting jobs; admitted ones keep running.
    pub fn begin_drain(&self) {
        self.inner.lock().draining = true;
        self.inner.changed.notify_all();
    }

    /// Sets every admitted job's cancel flag.
    pub fn cancel_all(&self) {
        for flag in self.inner.lock().admitted.values() {
            flag.store(true, Ordering::Relaxed);
        }
        self.inner.config.memory.notify_all();
        self.inner.changed.notify_all();
    }

    /// Waits until no job is admitted, or `deadline` passes; whether none is.
    pub fn wait_idle(&self, deadline: Instant) -> bool {
        let mut state = self.inner.lock();
        loop {
            if state.admitted.is_empty() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .inner
                .changed
                .wait_timeout(state, (deadline - now).min(Duration::from_millis(100)))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Drains: stops admitting, lets admitted jobs finish within `drain`,
    /// then cancels the rest and waits up to [`CANCEL_GRACE`] for them to
    /// stop. Returns how the drain ended.
    pub fn shutdown(&self, drain: Duration) -> DrainOutcome {
        self.begin_drain();
        if self.wait_idle(Instant::now() + drain) {
            return DrainOutcome::Drained;
        }
        self.cancel_all();
        if self.wait_idle(Instant::now() + CANCEL_GRACE) {
            DrainOutcome::Cancelled
        } else {
            DrainOutcome::TimedOut {
                remaining: self.inner.lock().admitted.len(),
            }
        }
    }

    /// Stops the AI Denoise worker, waiting at most `deadline` for it.
    pub fn stop_ai_denoise(&self, deadline: Duration) {
        if let Some(service) = &self.inner.config.env.ai_denoise {
            service.stop_within(deadline);
        }
    }

    /// Stops the AI Upscale worker, waiting at most `deadline` for it.
    pub fn stop_ai_upscale(&self, deadline: Duration) {
        if let Some(service) = &self.inner.config.env.ai_upscale {
            service.stop_within(deadline);
        }
    }
}

/// How [`JobServer::shutdown`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrainOutcome {
    /// Every admitted job finished within the drain deadline.
    Drained,
    /// Jobs left at the deadline were cancelled and stopped.
    Cancelled,
    /// Cancelled jobs still had not stopped after [`CANCEL_GRACE`].
    TimedOut {
        /// Jobs still admitted.
        remaining: usize,
    },
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A report for a job refused or failed outside capture and execution.
fn refused(id: Option<String>, status: JobStatus, code: &str, message: &str) -> JobReport {
    JobReport {
        id,
        status,
        job_digest: None,
        render_digest: None,
        rendered: RenderOutcome::default(),
        upload: UploadOutcome::NotAttempted,
        error_code: Some(code.to_string()),
        error: Some(message.to_string()),
    }
}

fn cancelled_report(id: Option<String>, message: &str) -> JobReport {
    JobReport {
        upload: UploadOutcome::Cancelled,
        ..refused(id, JobStatus::Cancelled, "cancelled", message)
    }
}

/// A report for a request that could not be read as a [`RenderRequest`].
pub fn bad_request(message: &str) -> JobReport {
    refused(None, JobStatus::Rejected, "invalid_request", message)
}
