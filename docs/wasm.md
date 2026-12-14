# WebAssembly (`rawmakase-wasm`)

Status: Current. How to build and embed RAWmakase's single-threaded browser
WebAssembly RAW and Lightroom XMP engine (`crates/rawmakase-wasm`).

`rawmakase-wasm` compiles the core RAW decoder (`rawmakase-raw`,
`rawmakase-decode`), Lightroom XMP preset importer (`rawmakase-interop`), and
Develop pipeline (`rawmakase-engine`) to `wasm32-unknown-unknown`. It runs
inside a standard ES-module Web Worker with **no** `SharedArrayBuffer` and
**no** `Cross-Origin-Opener-Policy` / `Cross-Origin-Embedder-Policy` headers.

## Prerequisites

- Rust stable with the WebAssembly target:
  ```sh
  rustup target add wasm32-unknown-unknown
  ```
- `wasm-bindgen-cli` matching the `wasm-bindgen` version in `Cargo.lock`:
  ```sh
  cargo install wasm-bindgen-cli
  ```
- Optional (recommended for production bundles): `wasm-opt` (from Binaryen),
  `brotli`, and `gzip`.

## Building the web bundle

```sh
./scripts/build-wasm.sh [output-dir]
```

By default this builds `crates/rawmakase-wasm` with the `wasm-release` profile
(opt-level `3`, `+simd128`, LTO, panic `abort`, WebGPU enabled with automatic CPU fallback)
and writes the bundle into `target/wasm-pkg/` (or the path passed as
`output-dir`):

- `rawmakase_wasm.js` — `wasm-bindgen --target web` ES-module loader
- `rawmakase_wasm_bg.wasm` — compiled WebAssembly module (~9.2 MiB uncompressed)
- `rawmakase_wasm_bg.wasm.br` / `.gz` and `rawmakase_wasm.js.br` / `.gz` —
  precompressed static sidecars (~3.7 MiB Brotli / ~4.1 MiB Gzip for `.wasm`)
- `VERSION` — `<git-short-sha>-<sha256-12>` fingerprint over the `.wasm` + `.js`
  pair so static hosts can cache-bust both files in lockstep

Serve the `.wasm` file with `Content-Type: application/wasm` (and
`Content-Encoding: br` / `gzip` + `Vary: accept-encoding` when serving the
precompressed sidecars).

## `WasmEditor` JavaScript API

Instantiate `WasmEditor` inside a Web Worker after initializing the ES module:

```js
import init, { WasmEditor } from './rawmakase_wasm.js'

await init({ module_or_path: './rawmakase_wasm_bg.wasm' })
const editor = new WasmEditor()
const gpu = JSON.parse(await editor.init_gpu())
const catalog = JSON.parse(editor.list_looks())
```

All structured payloads are JSON strings; rendered pixels and JPEG exports are
returned as `Uint8Array` / `JsValue` frame objects.

| Method | Description |
| --- | --- |
| `init_gpu()` *(async)* | Probes WebGPU via `wgpu` (`webgpu` feature) and falls back cleanly to the CPU renderer if unavailable. Returns `{ backend, adapter, fallbackReason }`. |
| `list_looks()` | Returns `{ looks, builtinPresets }` (Base + the 20 built-in Fuji-ish looks and built-in presets). |
| `open_photo(bytes, filename, maxPreviewEdge)` | Decodes a RAW or rendered photo (`Uint8Array`) locally, drops any prior photo first to limit peak 32-bit linear memory, and returns EXIF/camera metadata, matching profiles, and initial `EditState`. |
| `set_look(lookId, amount, recordHistory)` | Switches the active look/profile or adjusts Look Amount (`0.0..=2.0`). Dragging with `recordHistory = false` followed by `true` records a single undo step. |
| `apply_xmp_preset(xmpText, amount)` | Imports a Lightroom `.xmp` preset, returns `{ name, skipped, profileFallback, amount, supportsAmount, state }`. |
| `apply_builtin_preset(presetId, amount)` | Applies one of RAWmakase's built-in presets. |
| `set_preset_amount(amount, recordHistory)` | Scales the active preset (`0.0..=2.0`) when supported. |
| `set_params(patchJson)` | Applies an incremental Develop parameter patch (WB, Basic, Tone Curve, HSL, Color Grading, Presence, Grain, Vignette, Auto WB/Tone) with drag-coalesced history. |
| `undo()` / `redo()` / `reset()` | Navigates the edit history stack or resets edits to RAW defaults. |
| `render_preview(maxEdge)` *(async)* | Renders the current edit via WebGPU (or CPU fallback), returning `{ width, height, rgba, histogram, engine, renderMs }`. |
| `render_original(maxEdge)` *(async)* | Renders the unedited baseline via WebGPU (or CPU fallback) for before/after comparison. |
| `export_jpeg(quality, maxEdge)` | Encodes the current edited image to JPEG bytes (`Uint8Array`). |

## Rendering backends

- **WebGPU (primary):** Enabled by default via the `webgpu` feature on
  `rawmakase-engine` and `rawmakase-wasm`. Uses `wgpu`'s browser WebGPU backend
  when `navigator.gpu` exposes a usable adapter.
- **CPU fallback:** Automatically used if WebGPU is absent, blocked, or fails
  to initialize. Both paths run the same color pipeline and histogram readout
  (Melissa RGB for the R/G/B channels and Rec. 709 luma of the displayed sRGB
  frame).

## Formats, limits and exclusions

- **Supported inputs:** Camera RAW formats decoded by `rawmakase-raw` (`.dng`,
  `.arw`, `.cr3`, `.cr2`, `.raf`, `.nef`, `.nrw`, `.orf`, `.rw2`, `.pef`,
  `.srw`, and others) plus JPEG, PNG, WebP, and AVIF, and Lightroom `.xmp` presets.
- **Input size guard:** `open_photo` rejects inputs larger than **150 MiB**
  before decoding to protect 32-bit WASM linear memory.
- **Excluded in WASM:** HEIC/HEIF decoding (requires native `libheif`), AI
  Denoise / ONNX Runtime models, catalog SQLite storage, and local filesystem
  profile discovery (`lcp::Profiles::none()`).

## Checking and testing

Native unit tests exercise the `Session` state machine (including DNG decode,
XMP preset scaling, drag undo/redo, HEIC rejection, and the 150 MiB guard)
without needing a browser:

```sh
cargo clippy --locked --all-targets -p rawmakase-wasm -- -D warnings
cargo test --locked --lib -p rawmakase-wasm
cargo clippy --locked --target wasm32-unknown-unknown -p rawmakase-wasm -- -D warnings
```
