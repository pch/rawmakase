//! WebAssembly + WebGPU browser engine for RAWmakase.
//!
//! [`session::Session`] implements the pure-Rust stateful photo editor over
//! `rawmakase-decode`, `rawmakase-engine`, `rawmakase-interop`, and
//! `rawmakase-model`, testable natively with `cargo test`. On
//! `wasm32-unknown-unknown`, the `wasm` module exposes `WasmEditor` via
//! `wasm-bindgen` for a browser Web Worker host with optional WebGPU
//! acceleration and automatic fallback to the reference CPU renderer.
#![forbid(unsafe_code)]

pub mod params;
pub mod session;
#[cfg(target_arch = "wasm32")]
mod wasm;
