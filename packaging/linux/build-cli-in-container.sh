#!/usr/bin/env bash
# Build `rawmakase-cli` inside a clean glibc 2.34 container (Amazon Linux 2023)
# so the release binary runs on Amazon Linux 2023, AWS Lambda, RHEL 9, Ubuntu
# 22.04+, Debian 12+ and newer distributions without any GUI or SQLite packages.
#
#   bash packaging/linux/build-cli-in-container.sh SOURCE_DIR TARGET_DIR RUST_TOOLCHAIN [IMAGE]
#
# SOURCE_DIR is mounted read-only at /src; TARGET_DIR is mounted read-write at
# /target (and holds the built target/release/rawmakase-cli). Pass CARGO_HOME
# as an environment variable to reuse a cargo cache across runs.
set -euo pipefail

if [ "$#" -lt 3 ] || [ "$#" -gt 4 ]; then
  echo "usage: $0 SOURCE_DIR TARGET_DIR RUST_TOOLCHAIN [IMAGE]" >&2
  exit 2
fi

source_dir=$(cd "$1" && pwd)
mkdir -p "$2"
target_dir=$(cd "$2" && pwd)
toolchain="$3"
image="${4:-amazonlinux:2023}"

docker_args=(
  --rm
  -v "$source_dir:/src:ro"
  -v "$target_dir:/target"
  -e "RUST_TOOLCHAIN=$toolchain"
  -e "CARGO_TERM_COLOR=${CARGO_TERM_COLOR:-always}"
)

if [ -n "${CARGO_HOME:-}" ]; then
  mkdir -p "$CARGO_HOME"
  cargo_home=$(cd "$CARGO_HOME" && pwd)
  docker_args+=(-v "$cargo_home:/cargo-home" -e "CARGO_HOME=/cargo-home")
fi

# Match the host user on Linux so files created in TARGET_DIR (and CARGO_HOME)
# stay writable by the caller, while letting dnf install the compiler as root.
host_uid=$(id -u)
host_gid=$(id -g)
docker_args+=(-e "HOST_UID=$host_uid" -e "HOST_GID=$host_gid")

docker run "${docker_args[@]}" "$image" bash -euo pipefail -c '
  fix_ownership() {
    chown -R "$HOST_UID:$HOST_GID" /target 2>/dev/null || true
    if [ -d /cargo-home ]; then
      chown -R "$HOST_UID:$HOST_GID" /cargo-home 2>/dev/null || true
    fi
  }
  trap fix_ownership EXIT

  dnf install -y --setopt=install_weak_deps=False gcc binutils tar gzip
  export RUSTUP_HOME=/tmp/rustup
  export CARGO_HOME="${CARGO_HOME:-/tmp/cargo}"
  curl --proto "=https" --tlsv1.2 --fail --silent --show-error --retry 3 \
    https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain "$RUST_TOOLCHAIN"
  export PATH="$CARGO_HOME/bin:$PATH"
  rustc --version
  cargo --version
  ldd --version | sed -n "1,2p"
  cargo build --release --locked --manifest-path /src/Cargo.toml --target-dir /target -p rawmakase-cli
'
