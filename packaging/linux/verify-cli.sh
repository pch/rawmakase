#!/usr/bin/env bash
# Verify a standalone `rawmakase-cli` Linux tarball inside a clean older-glibc
# container (Amazon Linux 2023, glibc 2.34) with no build tools installed.
#
#   docker run --rm \
#     -v "$PWD/dist/upload:/archives:ro" \
#     -v "$PWD/packaging:/checks:ro" \
#     -v "$PWD/tests/corpus/charts/synthetic-d65.dng:/fixtures/synthetic-d65.dng:ro" \
#     amazonlinux:2023 \
#     bash /checks/linux/verify-cli.sh /archives/rawmakase-cli-0.12.0-x86_64-linux.tar.gz 0.12.0
#
# Optional 3rd argument: `--skip-ai-denoise` (skips the network model download
# and AI Denoise render); or `--model-dir /path` to install the model pack from
# a pre-downloaded local folder instead of Hugging Face.
set -euo pipefail

if [ "$#" -lt 1 ]; then
  echo "usage: $0 ARCHIVE [EXPECTED_VERSION] [--skip-ai-denoise | --model-dir DIR]" >&2
  exit 2
fi

archive="$1"
shift
expected_version=""
if [ "$#" -gt 0 ]; then
  case "$1" in
    --*) ;;
    *)
      expected_version="$1"
      shift
      ;;
  esac
fi

run_ai_denoise=true
model_dir=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --skip-ai-denoise)
      run_ai_denoise=false
      shift
      ;;
    --model-dir)
      if [ "$#" -lt 2 ]; then
        echo "--model-dir requires a directory path" >&2
        exit 2
      fi
      model_dir="$2"
      shift 2
      ;;
    *)
      echo "unknown option: $1" >&2
      exit 2
      ;;
  esac
done

# amazonlinux:2023 base images omit `tar` and `gzip` until installed, keeping
# the runtime check free of compilers or GUI libraries.
if ! command -v tar >/dev/null 2>&1 || ! command -v gzip >/dev/null 2>&1; then
  dnf install -y --setopt=install_weak_deps=False tar gzip
fi

work=$(mktemp -d /tmp/rawmakase-cli-verify.XXXXXX)
trap 'rm -rf "$work"' EXIT

tar -xzf "$archive" -C "$work"

# Expect a single top-level directory containing rawmakase-cli, libonnxruntime.so
# and the license notices.
shopt -s nullglob
entries=("$work"/*)
shopt -u nullglob
if [ "${#entries[@]}" -ne 1 ] || [ ! -d "${entries[0]}" ]; then
  echo "expected one top-level folder in $archive, found: ${entries[*]}" >&2
  exit 1
fi
root="${entries[0]}"

bin="$root/rawmakase-cli"
ort="$root/libonnxruntime.so"

test -x "$bin"
test -f "$ort"
test -f "$root/LICENSE"
test -f "$root/licenses/Adobe-DNG-SDK.txt"
test -f "$root/licenses/Compact-ICC-Profiles-CC0.txt"
test -f "$root/licenses/Lensfun-database-CC-BY-SA-3.0.txt"
test -f "$root/licenses/onnxruntime-LICENSE"
test -f "$root/licenses/onnxruntime-ThirdPartyNotices.txt"

unset LD_LIBRARY_PATH RAWMAKASE_ORT_LIB RAWMAKASE_DATA_DIR RAWMAKASE_CACHE_DIR

bin_ldd=$(ldd "$bin")
case "$bin_ldd" in
  *"not found"*)
    printf '%s\n' "$bin_ldd" >&2
    exit 1
    ;;
esac
ort_ldd=$(ldd "$ort")
case "$ort_ldd" in
  *"not found"*)
    printf '%s\n' "$ort_ldd" >&2
    exit 1
    ;;
esac

reported=$("$bin" --version)
echo "version: $reported"
if [ -n "$expected_version" ]; then
  actual=$(printf '%s\n' "$reported" | awk '{print $2}')
  if [ "$actual" != "$expected_version" ]; then
    echo "expected rawmakase-cli $expected_version, got $reported" >&2
    exit 1
  fi
fi

# Run against isolated XDG folders so nothing touches /root or host paths.
export XDG_DATA_HOME="$work/data"
export XDG_CACHE_HOME="$work/cache"
export XDG_CONFIG_HOME="$work/config"
mkdir -p "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_CONFIG_HOME"

fixture="/fixtures/synthetic-d65.dng"
if [ ! -f "$fixture" ]; then
  echo "missing synthetic DNG fixture at $fixture" >&2
  exit 1
fi

# 1. Inspect and standard CPU render (no display server, no GPU).
"$bin" inspect "$fixture" > "$work/inspect.txt"
grep -q '"Synthetic Chart"' "$work/inspect.txt"

"$bin" render "$fixture" "$work/cpu.jpg" --max-edge 256 --quality 85 --overwrite
test -s "$work/cpu.jpg"
# Verify JPEG SOI header (0xFF 0xD8).
soi=$(od -An -tx1 -N2 "$work/cpu.jpg" | tr -d ' \n')
if [ "$soi" != "ffd8" ]; then
  echo "cpu.jpg is not a JPEG (header: $soi)" >&2
  exit 1
fi

# 2. AI Denoise render using the bundled libonnxruntime.so beside rawmakase-cli.
if [ "$run_ai_denoise" = true ]; then
  if [ -n "$model_dir" ]; then
    "$bin" install-model --from "$model_dir"
  else
    "$bin" install-model
  fi
  "$bin" install-model --status

  cat > "$work/ai-denoise.json" <<'JSON'
{
  "schema": 13,
  "pipeline": 13,
  "recipe": {
    "ai_denoise": {
      "enabled": true,
      "amount": 0.5
    }
  }
}
JSON

  # Must discover libonnxruntime.so automatically beside rawmakase-cli without
  # RAWMAKASE_ORT_LIB or LD_LIBRARY_PATH.
  "$bin" render "$fixture" "$work/ai.jpg" \
    --recipe "$work/ai-denoise.json" \
    --max-edge 256 --quality 85 --overwrite
  test -s "$work/ai.jpg"
  ai_soi=$(od -An -tx1 -N2 "$work/ai.jpg" | tr -d ' \n')
  if [ "$ai_soi" != "ffd8" ]; then
    echo "ai.jpg is not a JPEG (header: $ai_soi)" >&2
    exit 1
  fi
  # AI Denoise caches its denoised output under $XDG_CACHE_HOME/rawmakase/ai-denoise;
  # confirm the model actually ran rather than being bypassed.
  shopt -s nullglob
  cache_files=("$XDG_CACHE_HOME/rawmakase/ai-denoise"/*)
  shopt -u nullglob
  if [ "${#cache_files[@]}" -lt 1 ]; then
    echo "AI Denoise render produced no cache entry under $XDG_CACHE_HOME/rawmakase/ai-denoise" >&2
    exit 1
  fi
  os_name=$(grep '^PRETTY_NAME=' /etc/os-release 2>/dev/null || uname -a)
  echo "AI Denoise verified on $os_name"
fi

echo "rawmakase-cli verification passed"
