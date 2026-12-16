//! Zero-import `wasmtime` sandbox and tiled multi-pass CPU executor for extension filters.
//!
//! Uses Phase 0's locked configuration:
//! - `signals_based_traps(false)` + `memory_guard_size(0)` (zero signal-handler collisions)
//! - `wasm_simd(true)` + `wasm_relaxed_simd(false)` + `cranelift_nan_canonicalization(true)`
//! - `consume_fuel(true)` (`(pw * ph * (4_000 + taps * 400)).max(10_000_000)`)
//! - `epoch_interruption(true)` wired to a plain `Arc<AtomicBool>` cancel probe (`< 2 ms`)
//! - `64 MiB` linear memory cap per worker tile slot (`4 MiB` for `migrate_params`)
//! - `tile_size = 256` with direct-into-strip writes and a bounded `<= 16` worker-slot pool
//!   so peak extra RSS stays `< 200 MiB` on 60 MP 4-buffer exports across any core count.
use crate::resample::{downsample_mask, downsample_rgba, eff_div_and_reach, upsample_rgba};
use anyhow::{Result, bail, ensure};
use bytemuck::{Pod, Zeroable};
use rawmakase_extension_protocol::manifest::{FilterPassKind, MaskBlend};
use rayon::prelude::*;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;
use wasmtime::{
    Config, Engine, Instance, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
    UpdateDeadline,
};

/// Required value returned by exported `rawmakase_filter_abi()`.
pub const FILTER_ABI_VERSION: u32 = 1;
/// Linear memory cap per CPU worker tile instance (64 MiB).
pub const TILE_MEMORY_LIMIT_BYTES: usize = 64 << 20;
/// Linear memory cap for `migrate_params` sandbox calls (4 MiB).
pub const MIGRATE_MEMORY_LIMIT_BYTES: usize = 4 << 20;
/// Maximum WebAssembly table elements allowed per sandbox store (blocks table OOM).
pub const MAX_TABLE_ELEMENTS: usize = 16_384;
/// Maximum output buffer size for `migrate_params` JSON output (64 KiB).
pub const MAX_MIGRATE_JSON_BYTES: usize = 64 * 1024;
/// Default CPU tile core width/height calibrated in Phase 0 for `< 200 MiB` extra RSS.
pub const DEFAULT_TILE_SIZE: usize = 256;
/// Maximum concurrent WASM worker slots per compiled kernel (caps RSS on 32–64 core CPUs).
pub const MAX_WORKER_SLOTS: usize = 16;

/// Immutable pass context passed to WASM `apply_pass` (and mirrored identically in WGSL).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct FilterCtx {
    /// Top-left coordinate of this pass buffer at this pass's grid scale.
    pub origin: [u32; 2],
    /// Dimensions of this pass buffer `(pw, ph)`.
    pub buf_size: [u32; 2],
    /// Full output image dimensions at this pass's grid scale.
    pub full_size: [u32; 2],
    /// Full output image dimensions at base scale (`scale_div = 1`).
    pub photo_size: [u32; 2],
    /// Effective scale of this pass (`render_scale / eff_div`).
    pub scale: f32,
    /// Render scale relative to full photo (`1.0` at 100% / export).
    pub render_scale: f32,
    /// Declared nominal pass scale (`1.0 / scale_div`).
    pub nominal_scale: f32,
    /// Active clamped horizontal reach at this pass's scale (`0` for point/vertical).
    pub reach_x: u32,
    /// Active clamped vertical reach at this pass's scale (`0` for point/horizontal).
    pub reach_y: u32,
    /// Deterministic per-instance seed.
    pub seed: u32,
    /// `1` when rendering an HDR master, `0` for SDR.
    pub is_hdr: u32,
    /// `1` when running attached to a mask group, `0` when global.
    pub is_masked: u32,
    /// Owning mask group's Amount (`0.0..=2.0`, `1.0` for global).
    pub mask_amount: f32,
    /// 0-based index of this pass within the filter's DAG.
    pub pass_index: u32,
    /// 0-based index of this filter within the stage (used for GPU fault bits).
    pub filter_index: u32,
    /// Padding to 16-byte struct alignment.
    pub _pad: u32,
}

/// One pass of a compiled filter's execution graph.
#[derive(Clone, Debug)]
pub struct KernelPass {
    /// Spatial access pattern of this pass.
    pub kind: FilterPassKind,
    /// Declared neighbourhood reach at this pass's scale.
    pub reach: u32,
    /// Declared scale divisor (`1`, `2`, `4`, or `8`).
    pub scale_div: u32,
    /// Input buffer indices: `0` = `"src"`, `1..=4` = named intermediate buffers.
    pub inputs: Vec<usize>,
    /// Output buffer index: `1..=4` = named intermediate, `usize::MAX` = `"dst"`.
    pub output: usize,
}

/// Runtime failure from executing a CPU WASM filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KernelFault {
    /// Stopped promptly because the caller's cancel flag became `true`.
    Cancelled,
    /// WASM trap, out-of-fuel, out-of-memory, or non-zero return code.
    TrapOrFuel(String),
    /// Filter produced a NaN or infinite RGB value in its final `"dst"` output.
    NonFinite,
}

/// Arguments for [`WasmFilterKernel::apply_tiled`].
pub struct TiledApplyArgs<'a> {
    /// Pass DAG for this filter.
    pub passes: &'a [KernelPass],
    /// Number of named intermediate buffers (`0..=4`).
    pub num_buffers: usize,
    /// std430-packed parameters buffer.
    pub params_bytes: &'a [u8],
    /// Input RGBA `f32` buffer (`width * height * 4`, linear Rec. 2020 D65).
    pub src: &'a [f32],
    /// Optional single-channel `f32` mask buffer (`width * height`, `0..=1`).
    pub mask: Option<&'a [f32]>,
    /// Input/output buffer width in pixels.
    pub width: usize,
    /// Input/output buffer height in pixels.
    pub height: usize,
    /// Top-left origin of this region inside the full output image.
    pub origin: [u32; 2],
    /// Full output image dimensions.
    pub full_size: [u32; 2],
    /// Full photo dimensions.
    pub photo_size: [u32; 2],
    /// Render scale relative to full photo (`1.0` at 100% / export).
    pub render_scale: f32,
    /// Per-instance deterministic seed.
    pub seed: u32,
    /// Whether rendering an HDR master.
    pub is_hdr: bool,
    /// Owning mask group's Amount (`0.0..=2.0`, `1.0` when global).
    pub mask_amount: f32,
    /// How masked output blends with `"src"`.
    pub mask_blend: MaskBlend,
    /// Index of this filter within its stage.
    pub filter_index: u32,
    /// Tile core size (defaults to [`DEFAULT_TILE_SIZE`] = 256).
    pub tile_size: usize,
    /// Plain cancel flag checked via epoch interruption (`< 2 ms` latency).
    pub cancel: Arc<AtomicBool>,
}

type ApplyPassFn = TypedFunc<(u32, u32, u32, u32, u32, u32, u32, u32), i32>;
type PassBuf = (Vec<f32>, usize, usize, u32);

struct StoreState {
    limits: StoreLimits,
    cancel: Arc<AtomicBool>,
}

struct WorkerSlot {
    store: Store<StoreState>,
    memory: Memory,
    alloc: TypedFunc<(u32, u32), u32>,
    dealloc: TypedFunc<(u32, u32, u32), ()>,
    apply_pass: ApplyPassFn,
    ctx_ptr: u32,
    params_ptr: u32,
    params_cap: u32,
    buf_ptrs: [u32; 4],
    buf_caps: [u32; 4],
    mask_ptr: u32,
    mask_cap: u32,
}

impl WorkerSlot {
    fn new(engine: &Engine, module: &Module) -> Result<Self> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(TILE_MEMORY_LIMIT_BYTES)
            .memories(1)
            .tables(1)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let state = StoreState {
            limits,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let mut store = Store::new(engine, state);
        store.limiter(|s| &mut s.limits);
        store.epoch_deadline_callback(|cx| {
            if cx.data().cancel.load(Ordering::Relaxed) {
                Err(wasmtime::Error::msg("cancelled"))
            } else {
                Ok(UpdateDeadline::Continue(1))
            }
        });
        store
            .set_fuel(10_000_000)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        store.set_epoch_deadline(1);
        let inst = Instance::new(&mut store, module, &[]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let memory = inst
            .get_memory(&mut store, "memory")
            .ok_or_else(|| anyhow::anyhow!("missing exported `memory`"))?;
        let alloc = inst
            .get_typed_func(&mut store, "alloc")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let dealloc = inst
            .get_typed_func(&mut store, "dealloc")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let apply_pass = inst
            .get_typed_func(&mut store, "apply_pass")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let ctx_ptr = alloc
            .call(&mut store, (std::mem::size_of::<FilterCtx>() as u32, 16))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(ctx_ptr != 0, "guest alloc failed for FilterCtx");
        Ok(Self {
            store,
            memory,
            alloc,
            dealloc,
            apply_pass,
            ctx_ptr,
            params_ptr: 0,
            params_cap: 0,
            buf_ptrs: [0; 4],
            buf_caps: [0; 4],
            mask_ptr: 0,
            mask_cap: 0,
        })
    }

    /// Frees any cached guest buffers that are smaller than the upcoming pass's
    /// required sizes before allocating larger ones, preventing transient
    /// two-generation memory spikes inside the 64 MiB WASM linear memory limit.
    fn free_undersized_bufs(&mut self, buf_bytes: u32, mask_bytes: Option<u32>) -> Result<()> {
        let buf_bytes = buf_bytes.max(16);
        for idx in 0..self.buf_ptrs.len() {
            if self.buf_ptrs[idx] != 0 && self.buf_caps[idx] < buf_bytes {
                let ptr = self.buf_ptrs[idx];
                let cap = self.buf_caps[idx];
                self.buf_ptrs[idx] = 0;
                self.buf_caps[idx] = 0;
                self.dealloc
                    .call(&mut self.store, (ptr, cap, 16))
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
        }
        if let Some(mb) = mask_bytes {
            let mb = mb.max(4);
            if self.mask_ptr != 0 && self.mask_cap < mb {
                let ptr = self.mask_ptr;
                let cap = self.mask_cap;
                self.mask_ptr = 0;
                self.mask_cap = 0;
                self.dealloc
                    .call(&mut self.store, (ptr, cap, 16))
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
        }
        Ok(())
    }

    fn ensure_buf(&mut self, idx: usize, bytes: u32) -> Result<u32> {
        let bytes = bytes.max(16);
        if self.buf_caps[idx] < bytes {
            if self.buf_ptrs[idx] != 0 {
                self.dealloc
                    .call(
                        &mut self.store,
                        (self.buf_ptrs[idx], self.buf_caps[idx], 16),
                    )
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            let ptr = self
                .alloc
                .call(&mut self.store, (bytes, 16))
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            ensure!(ptr != 0, "guest alloc failed for buffer {idx} ({bytes} B)");
            self.buf_ptrs[idx] = ptr;
            self.buf_caps[idx] = bytes;
        }
        Ok(self.buf_ptrs[idx])
    }

    fn ensure_params(&mut self, bytes: u32) -> Result<u32> {
        let bytes = bytes.max(16);
        if self.params_cap < bytes {
            if self.params_ptr != 0 {
                self.dealloc
                    .call(&mut self.store, (self.params_ptr, self.params_cap, 16))
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            let ptr = self
                .alloc
                .call(&mut self.store, (bytes, 16))
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            ensure!(ptr != 0, "guest alloc failed for params");
            self.params_ptr = ptr;
            self.params_cap = bytes;
        }
        Ok(self.params_ptr)
    }

    fn ensure_mask(&mut self, bytes: u32) -> Result<u32> {
        let bytes = bytes.max(4);
        if self.mask_cap < bytes {
            if self.mask_ptr != 0 {
                self.dealloc
                    .call(&mut self.store, (self.mask_ptr, self.mask_cap, 16))
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            let ptr = self
                .alloc
                .call(&mut self.store, (bytes, 16))
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            ensure!(ptr != 0, "guest alloc failed for mask");
            self.mask_ptr = ptr;
            self.mask_cap = bytes;
        }
        Ok(self.mask_ptr)
    }
}

/// Bounded pool of reusable [`WorkerSlot`]s capped at [`MAX_WORKER_SLOTS`].
struct SlotPool {
    state: Mutex<SlotPoolState>,
    cvar: Condvar,
}

struct SlotPoolState {
    idle: Vec<WorkerSlot>,
    created: usize,
    in_use: usize,
    max_slots: usize,
}

impl SlotPool {
    fn new(max_slots: usize) -> Self {
        Self {
            state: Mutex::new(SlotPoolState {
                idle: Vec::new(),
                created: 0,
                in_use: 0,
                max_slots: max_slots.max(1),
            }),
            cvar: Condvar::new(),
        }
    }

    fn acquire<'a>(
        &'a self,
        engine: &Engine,
        module: &Module,
        concurrency_cap: usize,
        cancel: &AtomicBool,
    ) -> Result<SlotGuard<'a>, KernelFault> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let cap = concurrency_cap.clamp(1, guard.max_slots);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(KernelFault::Cancelled);
            }
            if guard.in_use < cap {
                if let Some(slot) = guard.idle.pop() {
                    guard.in_use += 1;
                    return Ok(SlotGuard {
                        pool: self,
                        slot: Some(slot),
                        keep: false,
                    });
                }
                if guard.created < guard.max_slots {
                    guard.created += 1;
                    guard.in_use += 1;
                    drop(guard);
                    // Release both `created` and `in_use` if `WorkerSlot::new`
                    // returns `Err` or unwinds on panic.
                    struct ReservationGuard<'a> {
                        pool: &'a SlotPool,
                        armed: bool,
                    }
                    impl Drop for ReservationGuard<'_> {
                        fn drop(&mut self) {
                            if self.armed {
                                let mut g =
                                    self.pool.state.lock().unwrap_or_else(|e| e.into_inner());
                                g.created = g.created.saturating_sub(1);
                                g.in_use = g.in_use.saturating_sub(1);
                                self.pool.cvar.notify_all();
                            }
                        }
                    }
                    let mut reservation = ReservationGuard {
                        pool: self,
                        armed: true,
                    };
                    let slot = WorkerSlot::new(engine, module)
                        .map_err(|e| KernelFault::TrapOrFuel(format!("worker init failed: {e}")))?;
                    reservation.armed = false;
                    return Ok(SlotGuard {
                        pool: self,
                        slot: Some(slot),
                        keep: false,
                    });
                }
            }
            let (g, _) = self
                .cvar
                .wait_timeout(guard, Duration::from_millis(5))
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
    }

    fn release(&self, slot: Option<WorkerSlot>) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.in_use = guard.in_use.saturating_sub(1);
        if let Some(s) = slot {
            guard.idle.push(s);
        } else {
            // Slot was poisoned by a trap/OOM/cancel/panic: drop it so a fresh
            // clean instance will be created on next use.
            guard.created = guard.created.saturating_sub(1);
        }
        self.cvar.notify_all();
    }
}

/// RAII lease for an acquired [`WorkerSlot`]. Defaults to discarding the slot
/// (`keep = false`) so any error, cancellation, or panic unwind automatically
/// decrements `in_use`/`created` and notifies waiters. Call [`SlotGuard::keep`]
/// only after the tile succeeds cleanly.
struct SlotGuard<'a> {
    pool: &'a SlotPool,
    slot: Option<WorkerSlot>,
    keep: bool,
}

impl SlotGuard<'_> {
    fn slot_mut(&mut self) -> &mut WorkerSlot {
        self.slot.as_mut().expect("slot guard still holds slot")
    }

    fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        if self.keep
            && let Some(mut slot) = self.slot.take()
        {
            slot.store.data_mut().cancel = Arc::new(AtomicBool::new(false));
            self.pool.release(Some(slot));
        } else {
            // Drop any poisoned slot before releasing its counter so guest
            // memory is freed immediately.
            let _ = self.slot.take();
            self.pool.release(None);
        }
    }
}

/// Compiled, validated, zero-import CPU WASM filter kernel.
pub struct WasmFilterKernel {
    engine: Engine,
    module: Module,
    has_migrate_params: bool,
    pool: SlotPool,
}

impl WasmFilterKernel {
    /// Compiles and validates a `.wasm` filter kernel, verifying zero imports and
    /// required ABI v1 exports.
    pub fn compile(wasm_bytes: &[u8]) -> Result<Self> {
        let mut config = Config::new();
        config
            .wasm_simd(true)
            .wasm_relaxed_simd(false)
            .cranelift_nan_canonicalization(true)
            .consume_fuel(true)
            .epoch_interruption(true)
            .signals_based_traps(false)
            .memory_guard_size(0);

        let engine = Engine::new(&config).map_err(|e| anyhow::anyhow!("wasmtime engine: {e}"))?;
        let module =
            Module::new(&engine, wasm_bytes).map_err(|e| anyhow::anyhow!("wasm compile: {e}"))?;
        ensure!(
            module.imports().next().is_none(),
            "WASM filter module must declare zero host imports"
        );

        // Smoke-check ABI v1 and required exports in an isolated 4 MiB store.
        let limits = StoreLimitsBuilder::new()
            .memory_size(MIGRATE_MEMORY_LIMIT_BYTES)
            .memories(1)
            .tables(1)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let mut store = Store::new(&engine, limits);
        store.limiter(|l| l);
        store.epoch_deadline_callback(|_| Ok(UpdateDeadline::Continue(1)));
        store
            .set_fuel(1_000_000)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        store.set_epoch_deadline(1);
        let inst = Instance::new(&mut store, &module, &[]).map_err(|e| anyhow::anyhow!("{e}"))?;
        let abi: TypedFunc<(), u32> = inst
            .get_typed_func(&mut store, "rawmakase_filter_abi")
            .map_err(|e| anyhow::anyhow!("missing `rawmakase_filter_abi`: {e}"))?;
        let version = abi
            .call(&mut store, ())
            .map_err(|e| anyhow::anyhow!("calling `rawmakase_filter_abi`: {e}"))?;
        ensure!(
            version == FILTER_ABI_VERSION,
            "unsupported filter WASM ABI version {version} (expected {FILTER_ABI_VERSION})"
        );
        ensure!(
            inst.get_memory(&mut store, "memory").is_some(),
            "missing exported `memory`"
        );
        let _: TypedFunc<(u32, u32), u32> = inst
            .get_typed_func(&mut store, "alloc")
            .map_err(|e| anyhow::anyhow!("missing `alloc`: {e}"))?;
        let _: TypedFunc<(u32, u32, u32), ()> = inst
            .get_typed_func(&mut store, "dealloc")
            .map_err(|e| anyhow::anyhow!("missing `dealloc`: {e}"))?;
        let _: ApplyPassFn = inst
            .get_typed_func(&mut store, "apply_pass")
            .map_err(|e| anyhow::anyhow!("missing `apply_pass`: {e}"))?;
        let has_migrate_params = inst
            .get_typed_func::<(u32, u32, u32, u32, u32), i32>(&mut store, "migrate_params")
            .is_ok();

        let max_slots = rayon::current_num_threads().clamp(1, MAX_WORKER_SLOTS);
        Ok(Self {
            engine,
            module,
            has_migrate_params,
            pool: SlotPool::new(max_slots),
        })
    }

    /// Whether this WASM module exports `migrate_params`.
    pub fn has_migrate_params(&self) -> bool {
        self.has_migrate_params
    }

    /// Runs `migrate_params(from_version, json_ptr, json_len, out_ptr, out_cap)` in an
    /// isolated 4 MiB, tightly fueled zero-import sandbox and parses the returned JSON object.
    pub fn run_migrate_params(
        &self,
        from_version: u32,
        saved_params: &BTreeMap<String, Value>,
    ) -> Result<BTreeMap<String, Value>> {
        ensure!(
            self.has_migrate_params,
            "WASM filter does not export `migrate_params`"
        );
        let input_json = serde_json::to_vec(saved_params)?;
        ensure!(
            input_json.len() <= MAX_MIGRATE_JSON_BYTES,
            "input params exceed {MAX_MIGRATE_JSON_BYTES} bytes"
        );

        let limits = StoreLimitsBuilder::new()
            .memory_size(MIGRATE_MEMORY_LIMIT_BYTES)
            .memories(1)
            .tables(1)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let mut store = Store::new(&self.engine, limits);
        store.limiter(|l| l);
        store.epoch_deadline_callback(|_| Ok(UpdateDeadline::Continue(1)));
        store
            .set_fuel(5_000_000)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        store.set_epoch_deadline(1);

        let inst = Instance::new(&mut store, &self.module, &[])
            .map_err(|e| anyhow::anyhow!("migrate instantiate: {e}"))?;
        let memory = inst
            .get_memory(&mut store, "memory")
            .ok_or_else(|| anyhow::anyhow!("missing memory"))?;
        let alloc: TypedFunc<(u32, u32), u32> = inst
            .get_typed_func(&mut store, "alloc")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let migrate: TypedFunc<(u32, u32, u32, u32, u32), i32> = inst
            .get_typed_func(&mut store, "migrate_params")
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let in_ptr = alloc
            .call(&mut store, (input_json.len().max(1) as u32, 1))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let out_cap = MAX_MIGRATE_JSON_BYTES as u32;
        let out_ptr = alloc
            .call(&mut store, (out_cap, 1))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(in_ptr != 0 && out_ptr != 0, "migrate guest alloc failed");

        memory
            .write(&mut store, in_ptr as usize, &input_json)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let written = migrate
            .call(
                &mut store,
                (
                    from_version,
                    in_ptr,
                    input_json.len() as u32,
                    out_ptr,
                    out_cap,
                ),
            )
            .map_err(|e| anyhow::anyhow!("migrate_params trapped: {e}"))?;
        ensure!(
            written >= 0 && (written as usize) <= MAX_MIGRATE_JSON_BYTES,
            "migrate_params returned invalid length {written}"
        );
        let mut out_bytes = vec![0u8; written as usize];
        memory
            .read(&store, out_ptr as usize, &mut out_bytes)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let parsed: Value = serde_json::from_slice(&out_bytes)
            .map_err(|e| anyhow::anyhow!("migrate_params produced invalid JSON: {e}"))?;
        let Value::Object(map) = parsed else {
            bail!("migrate_params must return a JSON object");
        };
        Ok(map.into_iter().collect())
    }

    /// Executes this filter's pass DAG across Rayon tiles with phase-locked alignment
    /// snapping, direct-into-strip writes, host finite checking, and epoch cancellation.
    pub fn apply_tiled(&self, args: TiledApplyArgs<'_>) -> Result<Vec<f32>, KernelFault> {
        let w = args.width;
        let h = args.height;
        if w == 0 || h == 0 {
            return Ok(Vec::new());
        }
        let (halo_x, halo_y, align) = compute_halo(args.passes, args.render_scale);
        // For large halos (> 128 px, up to 280 px), halve the core tile edge so
        // haloed interior tiles stay <= 704x704 (~7.56 MiB/buf) and leave >30 MiB
        // of headroom inside the 64 MiB WASM linear-memory limit even for 3-input
        // masked composite passes.
        let tile_size = if halo_x.max(halo_y) > 128 {
            args.tile_size.clamp(64, 128)
        } else {
            args.tile_size.max(64)
        };
        let mut dst = vec![0.0f32; w * h * 4];

        // Lightweight epoch watcher: keeps ticking engine epoch every ~1 ms once `cancel`
        // flips until all tiles exit, so late-entering tiles cannot miss a one-shot tick;
        // each store's `epoch_deadline_callback` inspects only its own cancel flag so
        // unrelated concurrent renders on the same `Engine` are never disturbed.
        struct WatcherGuard {
            done: Arc<AtomicBool>,
            handle: Option<thread::JoinHandle<()>>,
        }
        impl Drop for WatcherGuard {
            fn drop(&mut self) {
                self.done.store(true, Ordering::Release);
                if let Some(handle) = self.handle.take() {
                    let _ = handle.join();
                }
            }
        }
        let done = Arc::new(AtomicBool::new(false));
        let done_bg = done.clone();
        let cancel_bg = args.cancel.clone();
        let engine_bg = self.engine.clone();
        let _watcher = WatcherGuard {
            done,
            handle: Some(thread::spawn(move || {
                while !done_bg.load(Ordering::Acquire) {
                    if cancel_bg.load(Ordering::Relaxed) {
                        engine_bg.increment_epoch();
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            })),
        };

        let row_floats = w * 4;
        let strip_floats = tile_size * row_floats;
        let tiles_x = w.div_ceil(tile_size);

        let faulted = AtomicBool::new(false);
        let first_fault: Mutex<Option<KernelFault>> = Mutex::new(None);

        let origin_x = args.origin[0] as usize;
        let origin_y = args.origin[1] as usize;

        dst.par_chunks_mut(strip_floats)
            .enumerate()
            .for_each(|(ty, strip)| {
                let oy = ty * tile_size;
                let oh = strip.len() / row_floats;
                let tiles: Vec<Option<(usize, usize, Vec<f32>)>> = (0..tiles_x)
                    .into_par_iter()
                    .map(|tx| {
                        if args.cancel.load(Ordering::Relaxed) {
                            record_fault(&first_fault, &faulted, KernelFault::Cancelled);
                            return None;
                        }
                        if faulted.load(Ordering::Relaxed) {
                            return None;
                        }
                        let ox = tx * tile_size;
                        let ow = (ox + tile_size).min(w) - ox;

                        // Phase-locked alignment snapping in full-output coordinates so
                        // coarse grid cells `(gx, gy)` line up identically with full renders.
                        let abs_ox = origin_x + ox;
                        let abs_oy = origin_y + oy;
                        let abs_left = abs_ox.saturating_sub(halo_x) & !(align - 1);
                        let abs_top = abs_oy.saturating_sub(halo_y) & !(align - 1);
                        let left = abs_left.saturating_sub(origin_x);
                        let top = abs_top.saturating_sub(origin_y);
                        // Snap right/bottom to `align` relative to `left`/`top`, clamped to `(w, h)`.
                        let right =
                            (left + (ox + ow + halo_x - left).div_ceil(align) * align).min(w);
                        let bottom =
                            (top + (oy + oh + halo_y - top).div_ceil(align) * align).min(h);
                        let tw = right - left;
                        let th = bottom - top;

                        let concurrency_cap = if halo_x.max(halo_y) > 128 {
                            4
                        } else {
                            MAX_WORKER_SLOTS
                        };
                        match self.run_tile(
                            &args,
                            left,
                            top,
                            tw,
                            th,
                            ox - left,
                            oy - top,
                            ow,
                            oh,
                            concurrency_cap,
                        ) {
                            Ok(core) => Some((ox, ow, core)),
                            Err(f) => {
                                record_fault(&first_fault, &faulted, f);
                                None
                            }
                        }
                    })
                    .collect();

                for (ox, ow, core) in tiles.into_iter().flatten() {
                    for y in 0..oh {
                        let s_off = y * ow * 4;
                        let d_off = y * row_floats + ox * 4;
                        strip[d_off..d_off + ow * 4].copy_from_slice(&core[s_off..s_off + ow * 4]);
                    }
                }
            });

        drop(_watcher);

        if let Some(f) = first_fault.into_inner().unwrap_or_else(|e| e.into_inner()) {
            return Err(f);
        }
        if args.cancel.load(Ordering::Relaxed) {
            return Err(KernelFault::Cancelled);
        }
        Ok(dst)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_tile(
        &self,
        args: &TiledApplyArgs<'_>,
        left: usize,
        top: usize,
        tw: usize,
        th: usize,
        crop_x: usize,
        crop_y: usize,
        ow: usize,
        oh: usize,
        concurrency_cap: usize,
    ) -> Result<Vec<f32>, KernelFault> {
        if args.cancel.load(Ordering::Relaxed) {
            return Err(KernelFault::Cancelled);
        }
        // Acquire a concurrency-capped worker slot BEFORE allocating host
        // `tile_src`/`tile_mask` buffers so blocked Rayon threads never pin
        // hundreds of MiB of idle haloed tile copies on high-core CPUs.
        let mut slot_guard =
            self.pool
                .acquire(&self.engine, &self.module, concurrency_cap, &args.cancel)?;
        if args.cancel.load(Ordering::Relaxed) {
            return Err(KernelFault::Cancelled);
        }

        let mut tile_src = vec![0.0f32; tw * th * 4];
        for y in 0..th {
            let s_off = ((top + y) * args.width + left) * 4;
            let d_off = y * tw * 4;
            tile_src[d_off..d_off + tw * 4].copy_from_slice(&args.src[s_off..s_off + tw * 4]);
        }
        let tile_mask = args.mask.map(|m| {
            let mut tm = vec![0.0f32; tw * th];
            for y in 0..th {
                let s_off = (top + y) * args.width + left;
                let d_off = y * tw;
                tm[d_off..d_off + tw].copy_from_slice(&m[s_off..s_off + tw]);
            }
            tm
        });

        let mut bufs: Vec<Option<PassBuf>> = vec![None; args.num_buffers.max(4) + 1];
        bufs[0] = Some((tile_src, tw, th, 1));

        let slot = slot_guard.slot_mut();
        let map_guest_err = |e: anyhow::Error| {
            if args.cancel.load(Ordering::Relaxed) {
                KernelFault::Cancelled
            } else {
                KernelFault::TrapOrFuel(e.to_string())
            }
        };
        slot.store.data_mut().cancel = args.cancel.clone();
        slot.store
            .set_fuel(10_000_000)
            .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;
        slot.store.set_epoch_deadline(1);
        let params_ptr = slot
            .ensure_params(args.params_bytes.len() as u32)
            .map_err(map_guest_err)?;
        slot.memory
            .write(&mut slot.store, params_ptr as usize, args.params_bytes)
            .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;

        let mut final_buf = Vec::new();
        let abs_left = args.origin[0] as usize + left;
        let abs_top = args.origin[1] as usize + top;

        for (pass_idx, pass) in args.passes.iter().enumerate() {
            if args.cancel.load(Ordering::Relaxed) {
                return Err(KernelFault::Cancelled);
            }
            // Replenish allocator fuel before every pass so a heavy prior pass never
            // starves guest `dealloc`/`alloc` during buffer resizing.
            slot.store
                .set_fuel(10_000_000)
                .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;
            slot.store.set_epoch_deadline(1);
            let (eff_div, active_reach) =
                eff_div_and_reach(pass.scale_div, pass.reach, args.render_scale);
            let pw = tw.div_ceil(eff_div as usize);
            let ph = th.div_ceil(eff_div as usize);
            let p_bytes = (pw * ph * 4 * 4) as u32;
            let mask_bytes = tile_mask.as_ref().map(|_| (pw * ph * 4) as u32);
            slot.free_undersized_bufs(p_bytes, mask_bytes)
                .map_err(map_guest_err)?;

            let mut in_ptrs = [0u32; 3];
            for (k, &buf_id) in pass.inputs.iter().enumerate() {
                let (bdata, bw, bh, bdiv) = bufs
                    .get(buf_id)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| KernelFault::TrapOrFuel("missing input buffer".into()))?;
                let resampled: std::borrow::Cow<'_, [f32]> = if *bdiv == eff_div {
                    std::borrow::Cow::Borrowed(bdata.as_slice())
                } else if eff_div > *bdiv {
                    let ratio = (eff_div / *bdiv) as usize;
                    let (ds, _, _) = downsample_rgba(bdata, *bw, *bh, ratio);
                    std::borrow::Cow::Owned(ds)
                } else {
                    let ratio = (*bdiv / eff_div) as usize;
                    std::borrow::Cow::Owned(upsample_rgba(bdata, *bw, *bh, pw, ph, ratio))
                };
                let ptr = slot.ensure_buf(k, p_bytes).map_err(map_guest_err)?;
                slot.memory
                    .write(
                        &mut slot.store,
                        ptr as usize,
                        bytemuck::cast_slice(&resampled),
                    )
                    .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;
                in_ptrs[k] = ptr;
            }
            let out_ptr = slot.ensure_buf(3, p_bytes).map_err(map_guest_err)?;
            // Zero-initialize the guest output buffer before every pass so a filter
            // returning success after a partial write can never leak pixels from a
            // previous tile or photo.
            let out_start = out_ptr as usize;
            let out_end = out_start
                .checked_add(p_bytes as usize)
                .ok_or_else(|| KernelFault::TrapOrFuel("output buffer offset overflow".into()))?;
            let mem = slot.memory.data_mut(&mut slot.store);
            let out_slice = mem
                .get_mut(out_start..out_end)
                .ok_or_else(|| KernelFault::TrapOrFuel("output buffer out of bounds".into()))?;
            out_slice.fill(0);

            let mask_ptr = if let Some(ref tm) = tile_mask {
                let m_bytes = (pw * ph * 4) as u32;
                let ptr = slot.ensure_mask(m_bytes).map_err(map_guest_err)?;
                if eff_div == 1 {
                    slot.memory
                        .write(&mut slot.store, ptr as usize, bytemuck::cast_slice(tm))
                        .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;
                } else {
                    let (dm, _, _) = downsample_mask(tm, tw, th, eff_div as usize);
                    slot.memory
                        .write(&mut slot.store, ptr as usize, bytemuck::cast_slice(&dm))
                        .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;
                }
                ptr
            } else {
                0
            };

            let (rx, ry) = match pass.kind {
                FilterPassKind::Point => (0, 0),
                FilterPassKind::Horizontal => (active_reach, 0),
                FilterPassKind::Vertical => (0, active_reach),
                FilterPassKind::Neighbourhood => (active_reach, active_reach),
            };
            let ctx = FilterCtx {
                origin: [
                    (abs_left / eff_div as usize) as u32,
                    (abs_top / eff_div as usize) as u32,
                ],
                buf_size: [pw as u32, ph as u32],
                full_size: [
                    args.full_size[0].div_ceil(eff_div),
                    args.full_size[1].div_ceil(eff_div),
                ],
                photo_size: args.photo_size,
                scale: args.render_scale / eff_div as f32,
                render_scale: args.render_scale,
                nominal_scale: 1.0 / pass.scale_div as f32,
                reach_x: rx,
                reach_y: ry,
                seed: args.seed,
                is_hdr: u32::from(args.is_hdr),
                is_masked: u32::from(tile_mask.is_some()),
                mask_amount: args.mask_amount,
                pass_index: pass_idx as u32,
                filter_index: args.filter_index,
                _pad: 0,
            };
            slot.memory
                .write(
                    &mut slot.store,
                    slot.ctx_ptr as usize,
                    bytemuck::bytes_of(&ctx),
                )
                .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;

            let taps = match pass.kind {
                FilterPassKind::Point => 1u64,
                FilterPassKind::Horizontal | FilterPassKind::Vertical => {
                    (2 * active_reach + 1) as u64
                }
                FilterPassKind::Neighbourhood => {
                    let d = (2 * active_reach + 1) as u64;
                    d * d
                }
            };
            let fuel = (pw as u64 * ph as u64 * (4_000 + taps * 400)).max(10_000_000);
            slot.store
                .set_fuel(fuel)
                .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;
            slot.store.set_epoch_deadline(1);
            if args.cancel.load(Ordering::Relaxed) {
                return Err(KernelFault::Cancelled);
            }

            let rc = slot.apply_pass.call(
                &mut slot.store,
                (
                    pass_idx as u32,
                    slot.ctx_ptr,
                    params_ptr,
                    in_ptrs[0],
                    in_ptrs[1],
                    in_ptrs[2],
                    mask_ptr,
                    out_ptr,
                ),
            );
            let rc = match rc {
                Ok(v) => v,
                Err(e) => {
                    if args.cancel.load(Ordering::Relaxed) {
                        return Err(KernelFault::Cancelled);
                    }
                    return Err(KernelFault::TrapOrFuel(format!("WASM trap: {e}")));
                }
            };
            if rc != 0 {
                return Err(KernelFault::TrapOrFuel(format!(
                    "pass {pass_idx} returned error code {rc}"
                )));
            }

            let mut out_host = vec![0.0f32; pw * ph * 4];
            slot.memory
                .read(
                    &slot.store,
                    out_ptr as usize,
                    bytemuck::cast_slice_mut(&mut out_host),
                )
                .map_err(|e| KernelFault::TrapOrFuel(e.to_string()))?;

            if pass.output == usize::MAX {
                if eff_div > 1 {
                    final_buf = upsample_rgba(&out_host, pw, ph, tw, th, eff_div as usize);
                } else {
                    final_buf = out_host;
                }
            } else {
                bufs[pass.output] = Some((out_host, pw, ph, eff_div));
            }
        }

        // Crop core, verify finite RGB, and apply host `auto` mask blend if requested.
        let tile_src = &bufs[0].as_ref().unwrap().0;
        let mut core = vec![0.0f32; ow * oh * 4];
        let auto_blend = args.mask_blend == MaskBlend::Auto && tile_mask.is_some();
        let amount_clamped = args.mask_amount.clamp(0.0, 1.0);
        for y in 0..oh {
            let row_in_tile = (crop_y + y) * tw + crop_x;
            for x in 0..ow {
                let ti = (row_in_tile + x) * 4;
                let oi = (y * ow + x) * 4;
                let (mut r, mut g, mut b) = (final_buf[ti], final_buf[ti + 1], final_buf[ti + 2]);
                if !r.is_finite() || !g.is_finite() || !b.is_finite() {
                    return Err(KernelFault::NonFinite);
                }
                if auto_blend {
                    let m = (tile_mask.as_ref().unwrap()[row_in_tile + x] * amount_clamped)
                        .clamp(0.0, 1.0);
                    let blend = |s: f32, d: f32| {
                        if m == 0.0 {
                            s
                        } else if m == 1.0 {
                            d
                        } else {
                            s * (1.0 - m) + d * m
                        }
                    };
                    r = blend(tile_src[ti], r);
                    g = blend(tile_src[ti + 1], g);
                    b = blend(tile_src[ti + 2], b);
                    if !r.is_finite() || !g.is_finite() || !b.is_finite() {
                        return Err(KernelFault::NonFinite);
                    }
                }
                core[oi] = r;
                core[oi + 1] = g;
                core[oi + 2] = b;
                core[oi + 3] = 1.0;
            }
        }
        // Tile succeeded cleanly: keep the healthy slot in the pool on drop.
        slot_guard.keep();
        Ok(core)
    }
}

fn record_fault(slot: &Mutex<Option<KernelFault>>, flag: &AtomicBool, fault: KernelFault) {
    let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(fault);
    }
    flag.store(true, Ordering::Relaxed);
}

/// Computes `(halo_x, halo_y, align)` for a filter's pass DAG at `render_scale`.
pub fn compute_halo(passes: &[KernelPass], render_scale: f32) -> (usize, usize, usize) {
    let mut dep_rx: BTreeMap<usize, u32> = BTreeMap::from([(0, 0)]);
    let mut dep_ry: BTreeMap<usize, u32> = BTreeMap::from([(0, 0)]);
    let mut div_map: BTreeMap<usize, u32> = BTreeMap::from([(0, 1)]);
    let mut align = 1u32;

    for pass in passes {
        let (eff_div, active_reach) = eff_div_and_reach(pass.scale_div, pass.reach, render_scale);
        align = align.max(eff_div);
        let mut in_rx = 0u32;
        let mut in_ry = 0u32;
        for &inp in &pass.inputs {
            let rx = dep_rx.get(&inp).copied().unwrap_or(0);
            let ry = dep_ry.get(&inp).copied().unwrap_or(0);
            let src_div = div_map.get(&inp).copied().unwrap_or(1);
            let up_margin = if eff_div < src_div {
                src_div + (src_div / 2) - eff_div
            } else {
                0
            };
            in_rx = in_rx.max(rx.saturating_add(up_margin));
            in_ry = in_ry.max(ry.saturating_add(up_margin));
        }
        let full_r = active_reach.saturating_mul(eff_div);
        let (add_x, add_y) = match pass.kind {
            FilterPassKind::Point => (0, 0),
            FilterPassKind::Horizontal => (full_r, 0),
            FilterPassKind::Vertical => (0, full_r),
            FilterPassKind::Neighbourhood => (full_r, full_r),
        };
        dep_rx.insert(pass.output, in_rx.saturating_add(add_x));
        dep_ry.insert(pass.output, in_ry.saturating_add(add_y));
        div_map.insert(pass.output, eff_div);
    }

    let mut fx = dep_rx.get(&usize::MAX).copied().unwrap_or(0);
    let mut fy = dep_ry.get(&usize::MAX).copied().unwrap_or(0);
    if let Some(&dst_div) = div_map.get(&usize::MAX)
        && dst_div > 1
    {
        let final_up = dst_div + (dst_div / 2) - 1;
        fx = fx.saturating_add(final_up);
        fy = fy.saturating_add(final_up);
    }
    (fx as usize, fy as usize, align as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_pool_acquire_returns_cancelled_while_waiting_for_busy_slot() {
        let engine = Engine::default();
        let module = Module::new(&engine, b"\0asm\x01\0\0\0").unwrap();
        let pool = Arc::new(SlotPool::new(1));
        // Reserve the single slot directly so `acquire` blocks deterministically
        // without needing a long-running WASM loop.
        {
            let mut g = pool.state.lock().unwrap();
            g.created = 1;
            g.in_use = 1;
        }
        let cancel_b = Arc::new(AtomicBool::new(false));
        let pool_t = pool.clone();
        let cb = cancel_b.clone();
        let handle = thread::spawn(move || {
            let res = pool_t.acquire(&engine, &module, 1, &cb);
            res.err()
        });
        thread::sleep(Duration::from_millis(10));
        cancel_b.store(true, Ordering::Relaxed);
        assert_eq!(handle.join().unwrap(), Some(KernelFault::Cancelled));
        // The first render's reservation remains intact.
        let g = pool.state.lock().unwrap();
        assert_eq!(g.in_use, 1);
    }
}
