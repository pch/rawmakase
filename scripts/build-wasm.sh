#!/usr/bin/env bash
# Builds crates/rawmakase-wasm for browsers (single-threaded wasm32-unknown-unknown,
# WebGPU enabled with automatic CPU fallback) and runs wasm-bindgen (--target web).
#
# Usage:
#   scripts/build-wasm.sh [output-dir]
#
# Requirements:
#   - rustup target add wasm32-unknown-unknown
#   - cargo install --locked wasm-bindgen-cli --version 0.2.129
#   - wasm-opt (optional; runs -Oz when available on PATH)
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-$REPO_ROOT/target/wasm-pkg}"

cd "$REPO_ROOT"

if ! command -v wasm-bindgen >/dev/null 2>&1; then
  echo "error: wasm-bindgen not found on PATH." >&2
  echo "Install with: cargo install --locked wasm-bindgen-cli --version 0.2.129" >&2
  exit 1
fi

echo "==> Building rawmakase-wasm (wasm-release, wasm32-unknown-unknown +simd128, webgpu + cpu fallback)..."
RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+simd128" \
  cargo build --target wasm32-unknown-unknown --profile wasm-release -p rawmakase-wasm

WASM_IN="$REPO_ROOT/target/wasm32-unknown-unknown/wasm-release/rawmakase_wasm.wasm"
mkdir -p "$OUT_DIR"

echo "==> Running wasm-bindgen (--target web) -> $OUT_DIR"
wasm-bindgen \
  --target web \
  --out-dir "$OUT_DIR" \
  --out-name rawmakase_wasm \
  "$WASM_IN"

WASM_OUT="$OUT_DIR/rawmakase_wasm_bg.wasm"
JS_OUT="$OUT_DIR/rawmakase_wasm.js"
if command -v wasm-opt >/dev/null 2>&1; then
  echo "==> Optimizing with wasm-opt -O3 --enable-simd..."
  wasm-opt -O3 --enable-simd "$WASM_OUT" -o "$WASM_OUT"
fi

# Emit precompressed .gz and .br sidecars for static file servers (Rails/Rack/CDN)
if command -v gzip >/dev/null 2>&1; then
  gzip -9 -k -f "$WASM_OUT" "$JS_OUT"
fi
if command -v brotli >/dev/null 2>&1; then
  brotli -9 -k -f "$WASM_OUT" "$JS_OUT"
fi

# Write provenance + content fingerprint so hosts cache-bust JS and WASM in lockstep
GIT_SHA="$(git -C "$REPO_ROOT" rev-parse --short=12 HEAD 2>/dev/null || echo unknown)"
if command -v sha256sum >/dev/null 2>&1; then
  BUNDLE_HASH="$(cat "$WASM_OUT" "$JS_OUT" | sha256sum | awk '{print substr($1, 1, 12)}')"
else
  BUNDLE_HASH="$(cat "$WASM_OUT" "$JS_OUT" | shasum -a 256 | awk '{print substr($1, 1, 12)}')"
fi
printf "%s-%s\n" "$GIT_SHA" "$BUNDLE_HASH" > "$OUT_DIR/VERSION"

echo "==> Bundle sizes (VERSION: $(cat "$OUT_DIR/VERSION")):"
ls -lh "$WASM_OUT"
if [ -f "$WASM_OUT.gz" ]; then
  GZ_BYTES=$(wc -c < "$WASM_OUT.gz")
  printf "    gzip -9:   %d bytes (%.2f MiB)\n" "$GZ_BYTES" "$(awk "BEGIN {print $GZ_BYTES / 1048576}")"
fi
if [ -f "$WASM_OUT.br" ]; then
  BR_BYTES=$(wc -c < "$WASM_OUT.br")
  printf "    brotli -9: %d bytes (%.2f MiB)\n" "$BR_BYTES" "$(awk "BEGIN {print $BR_BYTES / 1048576}")"
fi
echo "==> Done: $OUT_DIR"
