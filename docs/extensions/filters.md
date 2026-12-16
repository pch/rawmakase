# Extension filters

Status: Current (`api = 5`, recipe schema `19`, catalog format `8`).

An extension can declare one or more **`[[filter]]`** contributions in
`rawmakase-extension.toml` ([manifest reference](manifest.md#filter)). Filters
run non-destructively inside RAWmakase's own renderer—on the GPU via WGSL for
interactive preview and GPU export, and on the CPU via zero-import WebAssembly
(`wasm32-unknown-unknown`) for reference CPU export, CPU preview, headless
rendering, and GPU fallback.

Extensions that declare only `[[filter]]` entries need no `[program]` executable
and package as platform-independent `<id>-<version>-any.rmext` archives.

## Stages and color contract

Every filter declares one `stage`:

- **`display`** — runs after per-pixel Develop and built-in local adjustments,
  before sharpening, mask noise reduction, vignette, and built-in grain.
- **`finish`** — runs after built-in detail, vignette, and grain, before output
  encoding, monitor LUT, Melissa RGB histogram/clipping overlays, crop, and
  export resizing.

Both stages receive and return **unclipped linear Rec. 2020 D65 RGBA `f32`**
(`1.0` = diffuse white; negative out-of-gamut values and HDR values `> 1.0` are
preserved; `src.a == 1.0`, `dst.a` ignored). Both CPU and GPU feed identical
unclipped linear Rec. 2020 values into `display` filters regardless of the
target export color space (sRGB, Adobe RGB, or ProPhoto).

**HDR edits.** An HDR edit renders both an HDR master and an SDR rendition
(used for SDR preview, SDR export, and ISO 21496-1 gain-map bases). Filters
declaring `hdr = false` (the default) are skipped in **both** renders whenever
the source edit has HDR active, keeping gain-map bases and masters consistent.

## Scopes and masked filters

A filter declares `scope`:

- `"global"` (default) — offered in Develop's **Filters** section.
- `"mask"` — offered in each mask group's **Filters** subsection inside the
  Masking panel.
- `"both"` — offered in both places.

Masked filters are stored directly on `MaskGroup::filters`, inherit the mask's
coverage, `amount` (`0..=2`), `hidden` flag, and `Panel::Masks`, and transfer
with `SettingGroup::Masking` for parametric masks. Range masks always evaluate
against the pre-filter render, so circular feedback is impossible.

`mask-blend` controls how a masked filter blends with the mask:

- `"auto"` — the host composites `mix(src, dst, clamp(mask * min(ctx.mask_amount, 1.0), 0.0, 1.0))`
  after the filter's final pass. Default for single-pass `point` filters.
- `"kernel"` — the filter reads `sample_mask(dx, dy)` (WGSL) / `mask` (WASM)
  and `ctx.mask_amount` directly and owns its own mask-normalized convolution
  and compositing, preventing cross-boundary color bleeding on spatial filters.
  Required to be explicitly declared whenever a masked filter has any spatial
  pass (`reach > 0`).

## Multi-pass DAG, downsampling and edge clamping

A filter either uses single-pass shorthand (`kind = "point" | "neighbourhood"`,
optional `reach`) or declares 1 to 8 ordered `[[filter.pass]]` steps forming an
acyclic DAG over up to 4 named RGBA `f32` intermediate `buffers` plus reserved
`"src"` and `"dst"` (written by the final pass):

- Pass `kind`: `"point"` (`reach == 0`), `"horizontal"` / `"vertical"`
  (`1 <= reach <= 32`), or `"neighbourhood"` (`1 <= reach <= 16`).
- `scale-div`: `1`, `2`, `4`, `8`, or `16`. The host downsamples inputs with an
  exact in-bounds box average (never padding odd edges with white or black) and
  upsamples with pixel-center bilinear interpolation identically on CPU and GPU.
- Total DAG-propagated effective full-resolution reach is capped at `280` pixels
  per axis (providing up to `256` pixels of spatial radius plus `24` pixels of
  headroom for bilinear upsampling margins, such as `23 px` from `scale-div = 16`
  to `1`).
- **Boundary semantics:** samples outside `[0, buf_size - 1]` are clamped to the
  nearest edge pixel for both color and mask buffers.

## Kernel ABI and SDK helpers

Every `[[filter]]` requires **both** `gpu` (`.wgsl`, ≤ 1 MiB) and `cpu`
(`.wasm`, ≤ 16 MiB).

### `FilterCtx`

Both WGSL (`@group(0) @binding(0) var<uniform> ctx: FilterCtx`) and Rust
(`rawmakase_extension::filter::FilterCtx`, 80 bytes `#[repr(C)]`) expose:

| Field | Type | Meaning |
| --- | --- | --- |
| `origin` | `vec2<u32>` / `[u32; 2]` | Top-left pixel coordinate of this pass buffer at its grid scale |
| `buf_size` | `vec2<u32>` / `[u32; 2]` | Pass buffer width and height |
| `full_size` | `vec2<u32>` / `[u32; 2]` | Full photo dimensions at this pass's grid scale |
| `photo_size` | `vec2<u32>` / `[u32; 2]` | Original full-resolution photo dimensions |
| `scale` | `f32` | `render_scale / eff_div` |
| `render_scale` | `f32` | `1.0` at 100% / export, `< 1.0` at Fit |
| `nominal_scale` | `f32` | `1.0 / scale_div` |
| `reach_x`, `reach_y` | `u32` | Active clamped reach for this pass at the current render scale |
| `seed` | `u32` | Deterministic per-instance seed |
| `is_hdr` | `u32` | `1` in HDR master render, `0` in SDR |
| `is_masked` | `u32` | `1` inside a mask group, `0` for global |
| `mask_amount` | `f32` | Mask Amount (`0.0..=2.0`, `1.0` for global) |
| `pass_index`, `filter_index` | `u32` | Pass index and active-stage filter index |

### Parameter layout (std430)

`[[filter.param]]` declarations pack in manifest order into a shared std430
buffer (`@binding(1) var<storage, read> p: Params` in WGSL, `params_ptr` in
WASM):

- `slider`, `number`, `angle` → `f32` (4-byte aligned)
- `toggle`, `choice`, `segmented` → `u32` (`0`/`1` or 0-based option index, 4-byte aligned)
- `color` → `vec4<f32>` (`[r, g, b, 1.0]`, **16-byte aligned** — in Rust `#[repr(C)]`, add explicit padding before `[f32; 4]` or use a 16-byte-aligned wrapper struct)
- `curve` → `array<f32, 256>` (monotone cubic Hermite LUT evaluated by the host, 4-byte aligned; max 4 curves per filter)

Avoid WGSL reserved keywords (such as `smooth` or `filter`) as parameter `id`s;
kebab-case `id`s map to `snake_case` field names.

### Shared math and color helpers

`rawmakase_extension::filter` (Rust, builds on `wasm32-unknown-unknown` with
zero non-std dependencies) and the host-prepended WGSL preamble expose matching
helpers:

- `rec2020_to_oklab`, `oklab_to_rec2020`, `rec2020_to_srgb`, `srgb_to_rec2020`, `rec2020_luminance`
- `srgb_encode`, `srgb_decode` (signed/extended for negative and HDR values)
- `hash_u32(x, y, seed)`, `value_noise(x, y, seed)`
- `gaussian_weight(d, sigma)`, `sample_curve(lut, x)`
- WGSL bounded samplers: `sample_in0(dx, dy)`, `sample_in1(dx, dy)`, `sample_in2(dx, dy)`, `sample_mask(dx, dy)`
- Rust `export_filter!(Params, run_pass)` macro exporting `rawmakase_filter_abi`, `alloc`, `dealloc`, and `apply_pass`.

### Optional `migrate_params`

When `params-version` increases, a WASM module may export:
`migrate_params(from_version: u32, json_ptr: u32, json_len: u32, out_ptr: u32, out_cap: u32) -> i32`.
The host runs it in a 4 MiB, zero-import, fueled sandbox and atomically
validates the returned JSON object against the manifest; on any failure the
saved recipe is left untouched and the filter is marked Failed.

## Safety, hardening and fallback

- **WGSL (`naga`):** Author shaders cannot declare user globals, bindings,
  entry points, atomics, or barriers. The host injects an invocation-wide
  `var<private> _rm_iters` / `_rm_aborted` counter into every loop across entry
  and helper functions (`256` iterations for `point`, `512` for
  `horizontal`/`vertical`, `2048` for `neighbourhood`) and checks output RGB
  channels with IEEE-754 `bitcast<u32>` exponent masks. Any fault discards the
  GPU frame, disables that filter digest on GPU for the session, and re-renders
  on CPU WASM.
- **WASM (`wasmtime`):** Zero host imports allowed, deterministic `wasm_simd`
  with `wasm_relaxed_simd` disabled, Cranelift NaN canonicalization, per-tile
  fuel caps, 64 MiB per-worker memory cap, epoch cancellation (`< 15 ms`), and
  host finiteness verification.

## Combining a `[program]` and `[[filter]]` in one extension

An extension can ship both a native `[program]` (for example, `[[mask-generator]]`
or `[[command]]`) and one or more `[[filter]]` entries in the same
`rawmakase-extension.toml` and `.rmext` package (`<id>-<version>-<target>.rmext`).
`cargo rawmakase build` builds the native binary with `cargo build --release --bins`
and builds the `cdylib` filter crate(s) with `--lib --target wasm32-unknown-unknown`.

Two Cargo layouts are supported:

1. **Single package** (one `Cargo.toml` with both `[[bin]]` and `[lib] crate-type = ["cdylib"]`):
   Put native-only dependencies (`ort`, `image`, etc.) under a target-gated table
   so they are not compiled for `wasm32-unknown-unknown`:

   ```toml
   [lib]
   crate-type = ["cdylib"]

   [dependencies]
   rawmakase-extension = "0.12"

   [target.'cfg(not(target_arch = "wasm32"))'.dependencies]
   ort = "..."
   image = "..."
   ```

   `rawmakase_extension::export_filter!` automatically gates its `extern "C"`
   exports behind `#[cfg(target_arch = "wasm32")]`, so `src/lib.rs` stays
   unit-testable on the host with `cargo test` without needing
   `#![cfg(target_arch = "wasm32")]`.

2. **Cargo workspace** (recommended when `[program]` uses a `build.rs` or when
   shipping multiple filters):
   Declare `[workspace] members = ["program", "filter"]` in the root `Cargo.toml`.
   `cargo rawmakase build` discovers each `cdylib` workspace member, builds it for
   `wasm32-unknown-unknown`, and copies emitted `.wasm` files matching each
   filter's `cpu` filename or snake_case `id`.

## Author workflow and reference examples

```sh
cargo rawmakase new my-grain --id dev.me.my-grain --template filter
cd my-grain
cargo rawmakase build
cargo rawmakase test
cargo rawmakase package
```

`cargo rawmakase test` runs CPU WASM determinism and contract checks directly
and delegates WGSL AST validation and GPU-vs-CPU parity to
`rawmakase extensions test-filter <dir>` (pass `--cpu-only` when no GPU or
`rawmakase` binary is available).

Three complete, test-verified reference extensions live under
`extensions/example/filters/`:

- `portrait-skin/` — masked 4-pass `scale-div = 2` Oklab skin smoothing, even-tone, and hue shift (`mask-blend = "kernel"`, zero cross-boundary bleed).
- `film-halation/` — global 4-pass `scale-div = 4` red-orange highlight halation (`color` parameter with std430 alignment, HDR-capable).
- `analog-grain/` — `finish`-stage deterministic silver-halide grain with `toggle` and `curve` LUT parameters (`scope = "both"`, `mask-blend = "auto"`).
