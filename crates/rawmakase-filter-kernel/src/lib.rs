//! Pure CPU WASM filter sandbox, parameter packer, deterministic resampler, and
//! canonical content digest for RAWmakase extension filters.
//!
//! Deliberately isolated from `rawmakase-cancel`, `rawmakase-model`,
//! `rawmakase-engine`, `naga`, and `wgpu` so both `rawmakase-filter-runtime` and
//! `cargo-rawmakase` can share it without pulling rendering or GPU crates into
//! extension author tooling.
pub mod digest;
pub mod params;
pub mod resample;
pub mod sandbox;

pub use digest::{FILTER_INTERFACE_VERSION, compute_content_digest};
pub use params::{
    CURVE_LUT_LEN, PackedParams, evaluate_monotonic_curve, pack_params, validate_migrated_params,
    wgsl_params_struct,
};
pub use resample::{downsample_mask, downsample_rgba, eff_div_and_reach, upsample_rgba};
pub use sandbox::{
    DEFAULT_TILE_SIZE, FILTER_ABI_VERSION, FilterCtx, KernelFault, KernelPass,
    MAX_MIGRATE_JSON_BYTES, MAX_WORKER_SLOTS, MIGRATE_MEMORY_LIMIT_BYTES, TILE_MEMORY_LIMIT_BYTES,
    TiledApplyArgs, WasmFilterKernel, compute_halo,
};
