#!/usr/bin/env bash
# Builds librawmakase_macos_ffi.a on demand for SwiftPM (`macos/Package.swift`)
# and stages it at `macos/.build-rust/librawmakase_macos_ffi.a`.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PROFILE="debug"
TARGET=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --debug)
            PROFILE="debug"
            shift
            ;;
        --release)
            PROFILE="release"
            shift
            ;;
        --target)
            TARGET="${2:?--target requires a Rust target triple}"
            shift 2
            ;;
        *)
            echo "usage: $0 [--debug|--release] [--target <triple>]" >&2
            exit 2
            ;;
    esac
done

export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-15.0}"

CARGO_ARGS=(rustc --locked -p rawmakase-macos-ffi --lib --crate-type=staticlib)
if [ "$PROFILE" = "release" ]; then
    CARGO_ARGS+=(--release)
else
    CARGO_ARGS+=(--features test-probes)
fi
if [ -n "$TARGET" ]; then
    CARGO_ARGS+=(--target "$TARGET")
fi

(cd "$ROOT" && cargo "${CARGO_ARGS[@]}")

if [ -n "$TARGET" ]; then
    LIB_SRC="$ROOT/target/$TARGET/$PROFILE/librawmakase_macos_ffi.a"
else
    LIB_SRC="$ROOT/target/$PROFILE/librawmakase_macos_ffi.a"
fi

if [ ! -f "$LIB_SRC" ]; then
    echo "Expected static archive not found at $LIB_SRC" >&2
    exit 1
fi

OUT_DIR="$ROOT/macos/.build-rust"
mkdir -p "$OUT_DIR"
cp -f "$LIB_SRC" "$OUT_DIR/librawmakase_macos_ffi.a"
echo "Staged $OUT_DIR/librawmakase_macos_ffi.a"
