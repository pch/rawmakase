#!/bin/sh
# Builds the Rust side for macOS and the iOS simulator (and, with --device, an
# iPhone or iPad), generates the binding's Swift from it, and puts the static
# libraries and the C header in build/RawmakaseFFI.xcframework, which
# Package.swift names.
#
#     scripts/build.sh [--device] [--debug]
set -eu
cd "$(dirname "$0")/.."

targets="aarch64-apple-darwin aarch64-apple-ios-sim"
profile=release
for arg in "$@"; do
    case "$arg" in
    --device) targets="$targets aarch64-apple-ios" ;;
    --debug) profile=debug ;;
    *) echo "usage: $0 [--device] [--debug]" >&2; exit 2 ;;
    esac
done
flag=$([ "$profile" = release ] && echo --release || true)
target_dir=${CARGO_TARGET_DIR:-target}

for target in $targets; do
    cargo build --locked --lib $flag --target "$target"
done

# The Swift and the C header, read from the library macOS built.
rm -rf build/generated build/headers build/RawmakaseFFI.xcframework
cargo run --locked --features bindgen --bin uniffi-bindgen -- generate \
    --library "$target_dir/aarch64-apple-darwin/$profile/librawmakase_swift.a" \
    --language swift --out-dir build/generated
mkdir -p Sources/RawmakaseBinding build/headers
mv build/generated/rawmakase_swift.swift Sources/RawmakaseBinding/
mv build/generated/rawmakase_swiftFFI.h build/headers/
mv build/generated/rawmakase_swiftFFI.modulemap build/headers/module.modulemap

set --
for target in $targets; do
    set -- "$@" -library "$target_dir/$target/$profile/librawmakase_swift.a" -headers build/headers
done
xcodebuild -create-xcframework "$@" -output build/RawmakaseFFI.xcframework
