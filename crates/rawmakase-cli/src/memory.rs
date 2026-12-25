//! Per-job memory estimation and hard-limit reservation for headless server mode.
//!
//! # Reservation Model
//!
//! Server mode enforces a hard memory ceiling (`--max-memory-mib`) so concurrent
//! renders cannot OOM-abort the process:
//!
//! - **Fixed per-job overhead:** `32 MiB` (metadata, profiles, encoder staging).
//! - **Decoded source + pipeline buffers (`src_px = width * height`):**
//!   - RAW decode + highlight recovery + working buffers: `64 B/px` (measured
//!     46–57 B/px peak across 24–66 MP exports in `rawmakase-export`'s `Lanes`).
//!   - Rendered source (JPEG/PNG/TIFF/etc.): `48 B/px`.
//! - **Output buffers (`out_px`, reduced when `long_edge` shrinks dimensions):**
//!   - SDR 8-bit (JPEG, PNG, JPEG XL): `8 B/px`.
//!   - SDR 16-bit TIFF: `16 B/px`.
//!   - HDR master (PQ, HLG, Linear): `36 B/px` (full-frame `f32x3` master +
//!     encoded output buffer + encoder staging).
//!   - HDR Gain Map: `52 B/px` (full-frame `f32x3` HDR master + `f32x3` SDR
//!     base + linear conversion buffers + 8-bit gain map).
//! - **AI Denoise (when enabled):** `512 MiB` fixed worker/ONNX Runtime & tile
//!   overhead plus `40 B/px * src_px` (`PackedBayer` + assembled denoised RGB +
//!   highlight recovery).
//! - **Infrared Dust Removal (when the edit turns it on, for a rendered source or a
//!   RAW):** `24 B/px * src_px` (the scan's `u16` infrared plane, the healed `f32x3`
//!   copy of the photo, and the dust mask's working planes).
//!
//! Unlike desktop `Lanes::Gate` (which lets a single oversized photo run alone),
//! [`MemoryLimiter`] enforces a **hard limit**: a job whose required reservation
//! exceeds the configured limit is rejected immediately with
//! [`ReserveError::ExceedsHardLimit`].
use rawmakase_cancel::Cancel;
use rawmakase_interop::export_settings::Format;
use rawmakase_model::color::hdr_output::HdrOutput;
use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// Fixed baseline memory overhead per job (32 MiB).
pub const BASE_JOB_OVERHEAD_BYTES: u64 = 32 << 20;
/// Decoded RAW + highlight recovery + pipeline working buffers per source pixel.
pub const RAW_BYTES_PER_PIXEL: u64 = 64;
/// Decoded rendered image + pipeline working buffers per source pixel.
pub const RENDERED_BYTES_PER_PIXEL: u64 = 48;
/// Additional output buffer bytes per output pixel for 8-bit SDR formats.
pub const SDR_8BIT_OUTPUT_BPP: u64 = 8;
/// Additional output buffer bytes per output pixel for 16-bit TIFF.
pub const SDR_16BIT_OUTPUT_BPP: u64 = 16;
/// Additional output buffer bytes per output pixel for HDR (PQ / HLG / Linear).
pub const HDR_OUTPUT_BPP: u64 = 36;
/// Additional output buffer bytes per output pixel for Gain Map HDR.
pub const GAIN_MAP_OUTPUT_BPP: u64 = 52;
/// Fixed ONNX Runtime session + tile buffer overhead when AI Denoise is active.
pub const AI_DENOISE_FIXED_BYTES: u64 = 512 << 20;
/// Additional full-frame AI Denoise buffers per source pixel.
pub const AI_DENOISE_BYTES_PER_PIXEL: u64 = 40;
/// Fixed ONNX Runtime session + tile buffer overhead when AI Upscale is active.
pub const AI_UPSCALE_FIXED_BYTES: u64 = 256 << 20;
/// Additional full-frame Infrared Dust Removal buffers per source pixel: the
/// scan's infrared plane (2), the healed photo beside the decoded one (12), and
/// the dust mask's film, level and distance planes while it is found (10).
pub const INFRARED_DUST_BYTES_PER_PIXEL: u64 = 24;

/// Inputs used to estimate a job's peak memory reservation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MemoryEstimateInput {
    /// Photo width in pixels.
    pub width: u32,
    /// Photo height in pixels.
    pub height: u32,
    /// Whether the source is a RAW mosaic (vs rendered raster).
    pub is_raw: bool,
    /// Optional resized long edge in pixels.
    pub long_edge: Option<u32>,
    /// Target export container format.
    pub format: Format,
    /// Optional HDR output encoding.
    pub hdr: Option<HdrOutput>,
    /// Whether AI Denoise renders for this recipe.
    pub ai_denoise: bool,
    /// Whether 2× AI Upscale renders for this recipe.
    pub ai_upscale: bool,
    /// Whether the recipe turns on Infrared Dust Removal, which heals a film scan
    /// (a rendered file, or a scanner's linear DNG) from its infrared plane.
    /// Counted whether or not the file has a plane, which only decoding finds
    /// out for certain.
    pub infrared_dust: bool,
}

/// Estimates peak memory in bytes for a single job from its photo dimensions
/// and outputs.
pub fn estimate_job_bytes(input: &MemoryEstimateInput) -> u64 {
    let src_w = u64::from(input.width.max(1));
    let src_h = u64::from(input.height.max(1));
    let src_px = src_w.saturating_mul(src_h);
    let (dev_w, dev_h) = if input.ai_upscale {
        (src_w.saturating_mul(2), src_h.saturating_mul(2))
    } else {
        (src_w, src_h)
    };
    let dev_px = dev_w.saturating_mul(dev_h);
    let out_px = output_pixels(dev_w, dev_h, input.long_edge);

    let decode_bpp = if input.is_raw {
        RAW_BYTES_PER_PIXEL
    } else {
        RENDERED_BYTES_PER_PIXEL
    };
    let output_bpp = match input.hdr {
        Some(hdr) if hdr.gain_map => GAIN_MAP_OUTPUT_BPP,
        Some(_) => HDR_OUTPUT_BPP,
        None => match input.format {
            Format::Tiff => SDR_16BIT_OUTPUT_BPP,
            Format::Jpeg | Format::Png | Format::Jxl => SDR_8BIT_OUTPUT_BPP,
        },
    };

    let mut total = BASE_JOB_OVERHEAD_BYTES
        .saturating_add(dev_px.saturating_mul(decode_bpp))
        .saturating_add(out_px.saturating_mul(output_bpp));
    if input.ai_denoise {
        total = total
            .saturating_add(AI_DENOISE_FIXED_BYTES)
            .saturating_add(src_px.saturating_mul(AI_DENOISE_BYTES_PER_PIXEL));
    }
    if input.ai_upscale {
        total = total.saturating_add(AI_UPSCALE_FIXED_BYTES);
    }
    if input.infrared_dust {
        total = total.saturating_add(dev_px.saturating_mul(INFRARED_DUST_BYTES_PER_PIXEL));
    }
    total
}

/// Provisional memory reservation for an S3 source before its header is
/// downloaded and exact dimensions are known.
///
/// Upgraded to the exact [`estimate_job_bytes`] reservation once the photo
/// header is opened and before full-size decoding allocates pixel buffers.
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
pub fn estimate_provisional_s3_bytes(
    content_length: Option<u64>,
    is_raw: bool,
    long_edge: Option<u32>,
    format: Format,
    hdr: Option<HdrOutput>,
    ai_denoise: bool,
    ai_upscale: bool,
    infrared_dust: bool,
) -> u64 {
    // Compressed RAWs average ~1–2 bytes/pixel; fall back to 24 MP when
    // Content-Length is absent.
    let est_pixels = content_length
        .unwrap_or(24_000_000)
        .clamp(1_000_000, 150_000_000);
    let side = (est_pixels as f64).sqrt().ceil() as u32;
    estimate_job_bytes(&MemoryEstimateInput {
        width: side,
        height: side,
        is_raw,
        long_edge,
        format,
        hdr,
        ai_denoise,
        ai_upscale,
        infrared_dust,
    })
}

fn output_pixels(src_w: u64, src_h: u64, long_edge: Option<u32>) -> u64 {
    let src_long = src_w.max(src_h).max(1);
    match long_edge.map(u64::from) {
        Some(edge) if edge > 0 && edge < src_long => {
            let out_w = (src_w.saturating_mul(edge)).div_ceil(src_long).max(1);
            let out_h = (src_h.saturating_mul(edge)).div_ceil(src_long).max(1);
            out_w.saturating_mul(out_h)
        }
        _ => src_w.saturating_mul(src_h),
    }
}

/// Failure to reserve memory from a [`MemoryLimiter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReserveError {
    /// A single job's required reservation exceeds the configured hard limit.
    ExceedsHardLimit {
        /// Bytes required by the job.
        required: u64,
        /// Configured hard limit in bytes.
        limit: u64,
    },
    /// Too many jobs are already waiting for memory capacity.
    QueueFull {
        /// Maximum number of waiting jobs allowed.
        max_waiting: usize,
    },
    /// Caller cancelled while waiting for memory to become available.
    Cancelled,
}

impl fmt::Display for ReserveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExceedsHardLimit { required, limit } => write!(
                f,
                "job requires {:.1} MiB, exceeding hard memory limit of {:.1} MiB",
                *required as f64 / (1024.0 * 1024.0),
                *limit as f64 / (1024.0 * 1024.0)
            ),
            Self::QueueFull { max_waiting } => {
                write!(
                    f,
                    "server memory wait queue is full ({max_waiting} waiting)"
                )
            }
            Self::Cancelled => f.write_str("memory reservation cancelled"),
        }
    }
}

impl std::error::Error for ReserveError {}

/// Hard-limit FIFO memory admission gate shared across concurrent server jobs.
#[derive(Clone)]
pub struct MemoryLimiter {
    inner: Arc<LimiterInner>,
}

struct LimiterInner {
    hard_limit: u64,
    max_waiting: usize,
    state: Mutex<LimiterState>,
    changed: Condvar,
}

#[derive(Default)]
struct LimiterState {
    used: u64,
    active_jobs: usize,
    waiting: VecDeque<u64>,
    next_ticket: u64,
}

/// Snapshot of live [`MemoryLimiter`] metrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemorySnapshot {
    /// Hard memory limit in bytes.
    pub limit_bytes: u64,
    /// Currently reserved bytes.
    pub used_bytes: u64,
    /// Number of active reservations.
    pub active_jobs: usize,
    /// Number of jobs currently waiting in the FIFO queue.
    pub waiting_jobs: usize,
}

/// RAII memory reservation guard; releases its bytes on drop (including on
/// error, cancellation, or panic unwinding).
pub struct MemoryReservation {
    limiter: Arc<LimiterInner>,
    bytes: u64,
}

impl MemoryReservation {
    /// Bytes currently reserved by this guard.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Adjusts this reservation to `new_bytes` (after learning an S3 source's
    /// exact dimensions, or that pre-decode raw defaults turn AI Denoise on).
    /// A shrink releases the excess at once. A growth first gives back
    /// everything this guard holds and then queues for `new_bytes` like a new
    /// reservation, so two growing jobs can never each hold memory while
    /// waiting for the other's (hold-and-wait); callers must therefore only
    /// grow a reservation before allocating decoded image buffers. On failure
    /// the guard holds nothing.
    pub fn adjust(&mut self, new_bytes: u64, cancel: Cancel<'_>) -> Result<(), ReserveError> {
        if new_bytes <= self.bytes {
            let release = self.bytes - new_bytes;
            if release > 0 {
                let mut state = self.limiter.lock();
                state.used = state.used.saturating_sub(release);
                self.bytes = new_bytes;
                drop(state);
                self.limiter.changed.notify_all();
            }
            return Ok(());
        }
        {
            let mut state = self.limiter.lock();
            state.used = state.used.saturating_sub(self.bytes);
            self.bytes = 0;
        }
        self.limiter.changed.notify_all();
        self.limiter.acquire(new_bytes, cancel)?;
        self.bytes = new_bytes;
        Ok(())
    }
}

impl Drop for MemoryReservation {
    fn drop(&mut self) {
        let mut state = self.limiter.lock();
        state.used = state.used.saturating_sub(self.bytes);
        state.active_jobs = state.active_jobs.saturating_sub(1);
        drop(state);
        self.limiter.changed.notify_all();
    }
}

impl MemoryLimiter {
    /// Creates a limiter enforcing `hard_limit_bytes` with at most
    /// `max_waiting` queued waiters.
    pub fn new(hard_limit_bytes: u64, max_waiting: usize) -> Self {
        Self {
            inner: Arc::new(LimiterInner {
                hard_limit: hard_limit_bytes.max(1),
                max_waiting,
                state: Mutex::new(LimiterState::default()),
                changed: Condvar::new(),
            }),
        }
    }

    /// Configured hard memory limit in bytes.
    pub fn hard_limit(&self) -> u64 {
        self.inner.hard_limit
    }

    /// Live snapshot of reserved bytes and queue depth.
    pub fn snapshot(&self) -> MemorySnapshot {
        let state = self.inner.lock();
        MemorySnapshot {
            limit_bytes: self.inner.hard_limit,
            used_bytes: state.used,
            active_jobs: state.active_jobs,
            waiting_jobs: state.waiting.len(),
        }
    }

    /// Checks whether `bytes` can ever fit within the hard limit without
    /// acquiring a reservation (used before queueing).
    pub fn check_fits_limit(&self, bytes: u64) -> Result<(), ReserveError> {
        if bytes > self.inner.hard_limit {
            Err(ReserveError::ExceedsHardLimit {
                required: bytes,
                limit: self.inner.hard_limit,
            })
        } else {
            Ok(())
        }
    }

    /// Reserves `bytes`, waiting in FIFO order until sufficient headroom is
    /// free, or returning immediately if `bytes` exceeds the hard limit or the
    /// wait queue is full.
    pub fn reserve(
        &self,
        bytes: u64,
        cancel: Cancel<'_>,
    ) -> Result<MemoryReservation, ReserveError> {
        self.inner.acquire(bytes, cancel)?;
        self.inner.lock().active_jobs += 1;
        Ok(MemoryReservation {
            limiter: Arc::clone(&self.inner),
            bytes,
        })
    }

    /// Wakes all waiting reservations (called when server shutdown begins).
    pub fn notify_all(&self) {
        self.inner.changed.notify_all();
    }
}

impl LimiterInner {
    fn lock(&self) -> std::sync::MutexGuard<'_, LimiterState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds `bytes` to the used total once they fit, in FIFO order behind
    /// earlier waiters. Waits are woken by releases and re-checked every
    /// 25 ms for cancellation, so a cancelled waiter leaves promptly.
    fn acquire(&self, bytes: u64, cancel: Cancel<'_>) -> Result<(), ReserveError> {
        if bytes > self.hard_limit {
            return Err(ReserveError::ExceedsHardLimit {
                required: bytes,
                limit: self.hard_limit,
            });
        }
        if cancel.is_cancelled() {
            return Err(ReserveError::Cancelled);
        }
        let mut state = self.lock();
        if state.waiting.is_empty() && state.used.saturating_add(bytes) <= self.hard_limit {
            state.used = state.used.saturating_add(bytes);
            return Ok(());
        }
        if state.waiting.len() >= self.max_waiting {
            return Err(ReserveError::QueueFull {
                max_waiting: self.max_waiting,
            });
        }
        let ticket = state.next_ticket;
        state.next_ticket = state.next_ticket.wrapping_add(1);
        state.waiting.push_back(ticket);
        loop {
            let is_front = state.waiting.front() == Some(&ticket);
            if is_front && state.used.saturating_add(bytes) <= self.hard_limit {
                state.waiting.pop_front();
                state.used = state.used.saturating_add(bytes);
                drop(state);
                // The next waiter may fit in what is left.
                self.changed.notify_all();
                return Ok(());
            }
            if cancel.is_cancelled() {
                state.waiting.retain(|t| *t != ticket);
                drop(state);
                self.changed.notify_all();
                return Err(ReserveError::Cancelled);
            }
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(25))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::Instant;

    const MIB: u64 = 1 << 20;

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn estimates_grow_with_pixels_and_with_expensive_outputs() {
        let base = MemoryEstimateInput {
            width: 6000,
            height: 4000,
            is_raw: true,
            long_edge: None,
            format: Format::Jpeg,
            hdr: None,
            ai_denoise: false,
            ai_upscale: false,
            infrared_dust: false,
        };
        let jpeg = estimate_job_bytes(&base);
        assert_eq!(
            jpeg,
            BASE_JOB_OVERHEAD_BYTES + 24_000_000 * (RAW_BYTES_PER_PIXEL + SDR_8BIT_OUTPUT_BPP)
        );
        let small = estimate_job_bytes(&MemoryEstimateInput {
            long_edge: Some(600),
            ..base
        });
        assert!(small < jpeg);
        let hdr = HdrOutput {
            gain_map: false,
            ..HdrOutput::default()
        };
        let pq = estimate_job_bytes(&MemoryEstimateInput {
            format: Format::Tiff,
            hdr: Some(hdr),
            ..base
        });
        let gain_map = estimate_job_bytes(&MemoryEstimateInput {
            hdr: Some(HdrOutput {
                gain_map: true,
                ..hdr
            }),
            ..base
        });
        let ai = estimate_job_bytes(&MemoryEstimateInput {
            ai_denoise: true,
            ..base
        });
        assert!(jpeg < pq && pq < gain_map);
        assert_eq!(
            ai - jpeg,
            AI_DENOISE_FIXED_BYTES + 24_000_000 * AI_DENOISE_BYTES_PER_PIXEL
        );
    }

    /// Infrared Dust Removal reserves the scan's plane, its healed copy and its
    /// mask, for a rendered scan and for a RAW (a scanner's DNG) alike.
    #[test]
    fn infrared_dust_removal_reserves_for_a_scan() {
        let scan = MemoryEstimateInput {
            width: 6000,
            height: 4000,
            is_raw: false,
            long_edge: None,
            format: Format::Tiff,
            hdr: None,
            ai_denoise: false,
            ai_upscale: false,
            infrared_dust: false,
        };
        let off = estimate_job_bytes(&scan);
        let on = estimate_job_bytes(&MemoryEstimateInput {
            infrared_dust: true,
            ..scan
        });
        assert_eq!(on - off, 24_000_000 * INFRARED_DUST_BYTES_PER_PIXEL);
        // A scanner's DNG is a RAW with a plane, and is healed the same way.
        let raw = MemoryEstimateInput {
            is_raw: true,
            ..scan
        };
        assert_eq!(
            estimate_job_bytes(&MemoryEstimateInput {
                infrared_dust: true,
                ..raw
            }) - estimate_job_bytes(&raw),
            24_000_000 * INFRARED_DUST_BYTES_PER_PIXEL
        );
    }

    #[test]
    fn ai_upscale_quadruples_develop_and_output_pixels_and_adds_fixed_overhead() {
        let base = MemoryEstimateInput {
            width: 6000,
            height: 4000,
            is_raw: true,
            long_edge: None,
            format: Format::Jpeg,
            hdr: None,
            ai_denoise: false,
            ai_upscale: false,
            infrared_dust: false,
        };
        let up = estimate_job_bytes(&MemoryEstimateInput {
            ai_upscale: true,
            ..base
        });
        assert_eq!(
            up,
            BASE_JOB_OVERHEAD_BYTES
                + AI_UPSCALE_FIXED_BYTES
                + 96_000_000 * (RAW_BYTES_PER_PIXEL + SDR_8BIT_OUTPUT_BPP)
        );
        // A long edge of 8000 is above 1× 6000 but shrinks 2× 12000×8000 to 8000×5334.
        let resized = estimate_job_bytes(&MemoryEstimateInput {
            ai_upscale: true,
            long_edge: Some(8000),
            ..base
        });
        assert!(resized < up);
    }

    #[test]
    fn refuses_a_job_larger_than_the_limit_at_once() {
        let limiter = MemoryLimiter::new(100 * MIB, 4);
        assert_eq!(
            limiter.reserve(101 * MIB, Cancel::NEVER).err(),
            Some(ReserveError::ExceedsHardLimit {
                required: 101 * MIB,
                limit: 100 * MIB
            })
        );
        assert_eq!(limiter.snapshot().used_bytes, 0);
    }

    #[test]
    fn reservations_wait_in_order_and_are_released_on_drop() {
        let limiter = MemoryLimiter::new(100 * MIB, 4);
        let first = limiter.reserve(60 * MIB, Cancel::NEVER).unwrap();
        let (tx, rx) = mpsc::channel();
        let waiting = {
            let limiter = limiter.clone();
            std::thread::spawn(move || {
                let r = limiter.reserve(60 * MIB, Cancel::NEVER).unwrap();
                tx.send(()).unwrap();
                drop(r);
            })
        };
        wait_until("the second job waits", || {
            limiter.snapshot().waiting_jobs == 1
        });
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        // A small job does not overtake the waiting one.
        let limiter2 = limiter.clone();
        let small = std::thread::spawn(move || {
            limiter2.reserve(10 * MIB, Cancel::NEVER).map(|r| r.bytes())
        });
        wait_until("the small job queues behind", || {
            limiter.snapshot().waiting_jobs == 2
        });
        drop(first);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        waiting.join().unwrap();
        assert_eq!(small.join().unwrap(), Ok(10 * MIB));
        let s = limiter.snapshot();
        assert_eq!((s.used_bytes, s.active_jobs, s.waiting_jobs), (0, 0, 0));
    }

    #[test]
    fn a_full_wait_queue_refuses_and_a_cancelled_waiter_leaves() {
        let limiter = MemoryLimiter::new(100 * MIB, 1);
        let held = limiter.reserve(100 * MIB, Cancel::NEVER).unwrap();
        let flag = Arc::new(AtomicBool::new(false));
        let waiter = {
            let limiter = limiter.clone();
            let flag = Arc::clone(&flag);
            std::thread::spawn(move || limiter.reserve(MIB, Cancel::new(&flag)).err())
        };
        wait_until("one job waits", || limiter.snapshot().waiting_jobs == 1);
        assert_eq!(
            limiter.reserve(MIB, Cancel::NEVER).err(),
            Some(ReserveError::QueueFull { max_waiting: 1 })
        );
        flag.store(true, Ordering::SeqCst);
        assert_eq!(waiter.join().unwrap(), Some(ReserveError::Cancelled));
        assert_eq!(limiter.snapshot().waiting_jobs, 0);
        drop(held);
        assert_eq!(limiter.snapshot().used_bytes, 0);
    }

    #[test]
    fn a_reservation_is_released_when_its_job_panics() {
        let limiter = MemoryLimiter::new(100 * MIB, 4);
        let l = limiter.clone();
        let result = std::thread::spawn(move || {
            let _r = l.reserve(50 * MIB, Cancel::NEVER).unwrap();
            panic!("render panicked");
        })
        .join();
        assert!(result.is_err());
        let s = limiter.snapshot();
        assert_eq!((s.used_bytes, s.active_jobs), (0, 0));
    }

    #[test]
    fn two_growing_jobs_do_not_deadlock() {
        // Each holds 40 of 100 MiB and grows to 70: holding while waiting for
        // the other's would deadlock; giving back first lets one through.
        let limiter = MemoryLimiter::new(100 * MIB, 4);
        let mut a = limiter.reserve(40 * MIB, Cancel::NEVER).unwrap();
        let mut b = limiter.reserve(40 * MIB, Cancel::NEVER).unwrap();
        let t = std::thread::spawn(move || {
            b.adjust(70 * MIB, Cancel::NEVER).unwrap();
            std::thread::sleep(Duration::from_millis(20));
            drop(b);
        });
        a.adjust(70 * MIB, Cancel::NEVER).unwrap();
        drop(a);
        t.join().unwrap();
        assert_eq!(limiter.snapshot().used_bytes, 0);
    }

    #[test]
    fn shrinking_releases_at_once_and_growing_past_the_limit_is_refused() {
        let limiter = MemoryLimiter::new(100 * MIB, 4);
        let mut r = limiter.reserve(80 * MIB, Cancel::NEVER).unwrap();
        r.adjust(30 * MIB, Cancel::NEVER).unwrap();
        assert_eq!(limiter.snapshot().used_bytes, 30 * MIB);
        assert!(matches!(
            r.adjust(200 * MIB, Cancel::NEVER),
            Err(ReserveError::ExceedsHardLimit { .. })
        ));
        assert_eq!(r.bytes(), 0);
        drop(r);
        let s = limiter.snapshot();
        assert_eq!((s.used_bytes, s.active_jobs), (0, 0));
    }
}
