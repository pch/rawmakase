# `rawmakase-wasm`

Single-threaded WebAssembly (`wasm32-unknown-unknown`) bindings for running the
RAWmakase RAW decoder, Lightroom XMP preset importer, and Develop pipeline
(WebGPU with automatic CPU fallback) inside a browser Web Worker.

See [docs/wasm.md](../../docs/wasm.md) for the full guide, `WasmEditor` JS API,
format/size limits, and hosting notes.

## Quick start

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli

# Build optimized WASM + JS loader + .br/.gz sidecars + VERSION
./scripts/build-wasm.sh target/wasm-pkg

# Run native unit tests and native + wasm32 clippy checks
cargo test --locked --lib -p rawmakase-wasm
cargo clippy --locked --all-targets -p rawmakase-wasm -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown -p rawmakase-wasm -- -D warnings
```
