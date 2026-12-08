# Headless binary, server mode and S3 output: plan

Status: Steps 1–4 and older-glibc Linux release packaging built (the
`rawmakase-cli` binary, older-glibc 2.34 Linux release archives, captured jobs,
server mode, S3 output). Step 5 (S3 in the desktop Export dialog) was skipped.
What can be done today is in [Headless rendering](headless.md).

## Goal

A binary without the desktop app's GUI code, `rawmakase-cli`, that renders photos
from the command line and as a server, reads imported camera and lens profiles, and
writes to local files or S3-compatible storage; later, S3 as an Export dialog
destination. It works on files: a photo and its edit in, rendered files out.

## Built

- **Standalone `rawmakase-cli` crate and binary** (`crates/rawmakase-cli`):
  carries `environment`, `preferences`, `render_command`, `commands`, and
  `thumbnail` with zero GUI/windowing dependencies (`eframe`, `egui`, `winit`,
  `rfd`, GUI `fastframe-*`) and zero `rawmakase-catalog` / SQLite
  dependencies, enforced by `scripts/deps-crates.txt` and
  `scripts/crate-closures.sh` and tested on a bare Linux runner in CI.
  Supports `render` (file-only, no `--catalog`), `render-batch`,
  `import-profiles`, `import-lens-profiles`, `lensfun`, `inspect`,
  `install-model` (installs AI Denoise's pack through `rawmakase-install`,
  verifying SHA-256 digests and receipts), and `thumbnail`. The desktop
  `rawmakase` binary re-exports these modules and keeps every command it has,
  injecting `catalog_edit` and `legacy_sidecar` callbacks for `render`. `wgpu`
  stays linked through `rawmakase-engine` as measured in
  [embedding-plan.md](embedding-plan.md#beside-the-headless-plan).
- AI Denoise's service and model pack are the `rawmakase-denoise` crate, given
  their model, runtime and cache folders and a `Cancel` by the caller.
- Watermark fonts no longer come through egui: `rawmakase-export` finds the
  system's default font and lists the installed-font folders itself. It
  bundles no font (Inter is in the crate for its tests only).
- `--quality` for JPEG output.
- **Older-glibc Linux release packaging** (`packaging/linux/build-cli-in-container.sh`,
  `packaging/linux/bundle_cli.py`, `packaging/linux/verify-cli.sh`,
  `.github/workflows/release.yml`, `.github/workflows/packaging.yml`):
  builds `rawmakase-cli` for Linux `x86_64` and `aarch64` inside
  `amazonlinux:2023` (glibc 2.34), bundles the pinned `libonnxruntime.so` and
  notices beside it, checks `ldd` and `objdump -T` (`GLIBC <= 2.34`,
  `GLIBCXX <= 3.4.29`, `CXXABI <= 1.3.13`), and runs `inspect`, CPU render,
  `install-model`, and an AI Denoise render inside a clean `amazonlinux:2023`
  container before publishing `rawmakase-cli-<version>-<arch>-linux.tar.gz`.
- **Captured jobs** (Step 2, `crates/rawmakase-cli/src/captured_job/`): a
  `RenderRequest` is captured once, before queueing, into an immutable
  `CapturedJob`: a private copy of the local file opened under an allowed root
  (checked against the opened handle's identity) or an S3 key and its ETag;
  the recipe, XMP and explicit profile by content; an `AssetSnapshot` of
  camera profiles (`ProfileSnapshot`), LCP lens profiles (`Profiles::fixed`,
  materialized), Lensfun (`Handle::Given`) and the server's raw defaults with
  their presets read by content, taken when the server starts; AI Denoise's
  model identity; the build; and the output. Execution reads only the job.
  `render_digest` hashes what decides the pixels, `job_digest` adds the
  destination and write policy.
- **Server mode** (Step 3, `crates/rawmakase-cli/src/server/`): `serve`
  (HTTP/1.1 on the standard library's sockets, one job per request, with a
  disconnect watcher that cancels a job whose client left, proved by
  `http_disconnect_cancels_the_running_job_and_frees_its_memory`) and
  `worker` (JSON lines on stdin, `{"cancel": id}` lines) share `JobServer`:
  admission with a queue limit, execution slots, per-job memory reservations
  under a hard limit (`memory.rs`), refusal of raster masks and generated
  patches before queueing, local inputs under `--allow-root` with symlinks
  refused (`safe_path.rs`), raw defaults from the configuration file only,
  and a SIGTERM drain ([shutdown](shutdown.md#headless-server)).
- **S3 output** (Step 4, `crates/rawmakase-s3`, `rusty-s3` over `ureq`):
  single `PUT` and multipart state machines, composite part checksums,
  `<Error>` in a 200 completion, abort on failure or cancel, `If-None-Match:
  *` no-clobber refused at capture for a profile that lacks it, lost
  responses resolved by `HEAD`, administrator profiles named by requests,
  "rendered" and "uploaded" reported apart, and `If-Match` source reads.

## Deferred

The order is the order they build on each other. A design review (Codex,
2026-11-14) found the constraints listed under each; they hold whoever builds
it. Steps 2–4 are built (above); their constraints stay here as the contract
the code keeps. Peak memory by megapixels was measured for SDR JPEG exports
(46–57 bytes per pixel); the HDR, gain-map and AI Denoise reservations are
allowances still to be measured.

Open points from the Steps 2–4 review:

- The camera profile snapshot parses every DCP when the server starts and
  keeps them resident, outside the job memory limit.
- `BuildIdentity.gpu` records the configuration's `gpu` flag, not whether a
  GPU was found, so a server that falls back to the CPU gives the same
  `render_digest` for slightly different pixels.
- Outputs are checked for symlinks by path and then written by path; the
  output roots must be writable only by the server (an `openat`-based write
  would close this).
- S3 uploads aren't retried on transient errors, and nothing has been run
  against real AWS S3 or MinIO yet (only the mock server).

### 1. Older-glibc Linux release packaging for `rawmakase-cli` (built)

Built in `packaging/linux/build-cli-in-container.sh`,
`packaging/linux/bundle_cli.py`, `packaging/linux/verify-cli.sh`,
`.github/workflows/release.yml` (`linux-cli`), and
`.github/workflows/packaging.yml` (`linux-cli`):

- Built for Linux x86_64 and aarch64 in `amazonlinux:2023` (glibc 2.34: Amazon
  Linux 2023 and Lambda). The pinned ONNX Runtime needs only glibc 2.27.
  `bundle_cli.py` checks `ldd` and `objdump -T` of `rawmakase-cli` and
  `libonnxruntime.so`, and `verify-cli.sh` runs a CPU render and an AI Denoise
  render in a clean `amazonlinux:2023` container. `packaging/RELEASING.md`
  documents the standalone `rawmakase-cli-<version>-<arch>-linux.tar.gz`
  archives and verification checks.

### 2. Captured jobs (built)

Needed only by a server that queues or caches. A request (paths, presets, options)
is resolved once, before queueing, into an immutable job: the source's identity,
the resolved recipe and its mask assets, the camera and lens profiles, Lensfun and
the raw-default presets by content, AI Denoise's model, the build and the output.
Execution uses only the job; a cache is keyed by its digest. Profiles, LCP lens
profiles (`LENS_PROFILES`, read by `photo::open`), Lensfun (`Handle::Installed`,
read by `Preset::apply`) and the presets raw defaults name are all read through
the snapshot the job captured.

### 3. Server mode (built)

- HTTP and JSON, or a stdin worker mode for queues, one job type for both.
- Raw defaults from the server's configuration, never a desktop session.
- A recipe whose raster masks need pixels it doesn't carry is refused before it is
  queued; carrying mask assets is a separate design.
- Memory is reserved per job from the photo's dimensions and its outputs (HDR and
  gain maps allocate further full-frame buffers; AI Denoise has its own worker),
  with hard limits, because an allocation failure aborts the process. Measure peak
  memory by megapixels and by the expensive cases first.
- Cancellation passes through decoding, rendering, AI Denoise and uploads.
  Disconnect cancellation is an acceptance test for the HTTP library
  (`tiny_http` reports no disconnect while a render runs).
- Local-path inputs open under allow-listed roots with symlinks refused, and the
  opened file's identity is what the job captures.
- SIGTERM drains within a deadline, recorded in [shutdown](shutdown.md).

### 4. S3 output (built)

The design constraints `rawmakase-s3` was built to (`rusty-s3`, BSD-2-Clause,
over the existing `ureq`):

- Single `PUT` and multipart as separate state machines. A multipart object's
  checksum is the composite of its parts', never compared with the file's
  SHA-256; `CompleteMultipartUpload` can report an error inside a 200; a failed
  upload is aborted.
- No-clobber as `If-None-Match: *` on the `PUT` or the completion, refused at
  configuration where a provider lacks it. A write whose response is lost is
  resolved with a `HEAD` before it is called failed or published.
- Credentials and endpoints are the administrator's profiles; a request names a
  profile. "Rendered" and "uploaded" are reported separately; a pending upload is
  not a finished export.
- Sources read with `If-Match` on their ETag, so one replaced mid-job fails as
  stale.

### 5. S3 in the Export dialog (skipped)

Skipped / not planned for the desktop app; headless S3 input and output live in
`rawmakase-cli` (`rawmakase-s3`). The original design notes stay below in case
an export-destination extension ever revisits it.

As the `export-destination` contribution the [extensions
plan](extensions-plan.md#designed-not-scheduled) holds back until a real extension
needs it.

- Uploads outlive the host's 30 s request deadline and 1 s quit grace (D10), so the
  contribution needs a long-running delivery of its own: the app owns the queue
  and the staged files until each upload is confirmed or discarded, captures each
  delivery's settings when the export starts, and keeps deliveries pending through
  an extension's crash, disabling or update. Quitting with uploads pending warns.
- `export.json` gains a destination reference that older releases read safely:
  `ExportSettings::load_from` deserialises the whole file and returns nothing on
  an unknown `Destination` variant, so today's releases would drop every export
  setting. Either a new field, or the `later_*` pattern that already preserves a
  later release's format, color space, naming and HDR choices, extended to the
  destination before any release writes one.
- Credentials live in the OS keychain, never in `export.json`, presets or the
  catalog.
