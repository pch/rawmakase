# Headless rendering

Status: Current. How to render photos without the desktop app's window: on a
server, in a container or from a script.

`rawmakase-cli` is the standalone headless binary (built with zero GUI/windowing
dependencies and zero SQLite/`rawmakase-catalog` dependencies) for developing
photo files without opening a window or catalog. The desktop `rawmakase` binary
exposes the same file commands alongside `--catalog` and catalog management.
Neither needs a display server (X11 or Wayland) or a GPU: exports render on the
CPU pipeline by default, which is the engine's reference. For a running desktop
app driven by scripts instead, see [Automation](automation.md).

```sh
rawmakase-cli render photo.ARW out.jpg --xmp preset.xmp --max-edge 2400 --quality 85
```

Commands in `rawmakase-cli`:

- `render` and `render-batch` — develop one photo (or a JSON batch of XMP
  sidecar/preset jobs over one photo) from files only (`--recipe`, `--sidecar`,
  `--xmp`, or raw defaults; no `--catalog`). `--sidecar` (and `render-batch`
  `sidecar` jobs) skips unsupported spots, masks or settings with stderr
  warnings by default; pass `--strict` to refuse them.
- `import-profiles` and `import-lens-profiles` — import DCPs, look XMPs,
  `.cube`/HaldCLUT LUTs, and Adobe `.lcp` lens profiles.
- `lensfun` (`status`, `install`, `update`, `remove`) — manage Lensfun's
  community lens database.
- `install-model` (`[ai-denoise|ai-upscale]`, `--status`, `--from <DIR>`) — download
  or import AI Denoise's or AI Upscale's pinned model pack through
  `rawmakase-install`, verifying SHA-256 digests and the `verified.txt` receipt.
- `inspect` — print decoder metadata and matching camera profiles without
  developing the photo; pass `--json` for a single machine-readable JSON object
  on stdout that also includes EXIF capture time, GPS location, and camera
  burst sequence marks.
- `thumbnail` — write an upright thumbnail from an embedded preview or rendered
  image without developing.
- `serve` and `worker` — render jobs sent as JSON over HTTP, or as JSON lines
  on stdin, writing to local folders or S3 ([Server mode](#server-mode)).

See the [command line](../README.md#command-line) for every edit source and
option, and [XMP presets](xmp-presets.md) for what a preset carries.

## What a server needs

- **The binary.** Download the prebuilt Linux `rawmakase-cli` tarball
  (`rawmakase-cli-<version>-x86_64-linux.tar.gz` or
  `rawmakase-cli-<version>-aarch64-linux.tar.gz`, containing `rawmakase-cli`,
  `libonnxruntime.so` for AI Denoise, and their notices — zero GUI or SQLite
  dependencies), or build from source (`cargo build --release -p
  rawmakase-cli`). Keep `libonnxruntime.so` beside `rawmakase-cli` (a symlink
  to `rawmakase-cli` works; `rawmakase-cli` resolves its real path when looking
  for the runtime). For `--catalog` commands, use the desktop `rawmakase`
  tarball (`rawmakase-<version>-<arch>-linux.tar.gz`, DEB or RPM) instead; in
  that tarball `usr/bin/rawmakase` is a launcher for `usr/lib/rawmakase/rawmakase`.
- **A new enough system.** The prebuilt `rawmakase-cli` Linux archives target
  **glibc 2.34 or newer**: Amazon Linux 2023 and AWS Lambda, RHEL 9 / Rocky 9 /
  AlmaLinux 9, Ubuntu 22.04+, Debian 12+, and Fedora 35+. The desktop
  `rawmakase` Linux build needs glibc 2.39 or newer (Ubuntu 24.04+, Debian 13+,
  Fedora 43+).
- **Memory.** A full-size render of a 24–60 MP RAW needs several gigabytes;
  `--max-edge` reduces the render, not the decode.
- **No GPU, no display server, no desktop session.**

## Folders

| What | Where on Linux | Moved by |
| --- | --- | --- |
| Profiles, lens profiles, Lensfun, presets, preferences (raw defaults) | `$XDG_DATA_HOME/rawmakase` (default `~/.local/share/rawmakase`) | `RAWMAKASE_DATA_DIR` |
| AI Denoise and AI Upscale models (`models/`) and an ONNX Runtime the app downloaded (`runtime/`) | `$XDG_DATA_HOME/rawmakase` | Not `RAWMAKASE_DATA_DIR`: this computer's own data folder only |
| Caches (decoded photos, AI Denoise results, AI Upscale results, Camera Look fits) | `$XDG_CACHE_HOME/rawmakase` (default `~/.cache/rawmakase`) | `RAWMAKASE_CACHE_DIR` |

Set `RAWMAKASE_DATA_DIR` and `RAWMAKASE_CACHE_DIR` explicitly in a container,
and make the cache folder writable. A render that starts from no saved edit
uses the raw defaults chosen in Preferences; with no preferences in the data
folder, the defaults a fresh install has. Pass `--recipe` or `--sidecar` for a
render that depends on nothing saved.

## Camera profiles

No Adobe profiles are bundled. A photo without an imported profile renders with
RAWmakase Color, and a preset that names a profile not imported is refused
(`Missing or unsupported enhanced profile`). Import them once, when the image
is built:

```sh
export RAWMAKASE_DATA_DIR=/opt/rawmakase/data
rawmakase import-profiles /path/to/profiles/        # DCPs, look XMPs, .cube and HaldCLUT .png LUTs
rawmakase import-lens-profiles /path/to/lcp/        # Adobe .lcp lens profiles
rawmakase lensfun install                           # Lensfun's community lens database
```

Import only profiles you are licensed to use, and don't publish an image that
contains Adobe's.

Two kinds of XMP file look alike:

- A **develop preset** (sliders, curves, and optionally a `crs:Look` naming a
  profile) goes to `render --xmp`.
- A **look profile** (an XMP with an embedded `RGBTable` or `LookTable`) is a
  profile: import it with `import-profiles`. Passed to `--xmp`, it is refused
  with `Unsupported preset settings: RGBTable`.

## AI Denoise and AI Upscale

An edit with AI Denoise or AI Upscale on needs its model, else the render fails
(`AI Denoise is on but its model is not installed` / `AI Upscale is on but its
model is not installed`). Install them from the command line (or from a
pre-downloaded folder with `--from`):

```sh
rawmakase-cli install-model              # AI Denoise (default)
rawmakase-cli install-model ai-upscale   # AI Upscale (SPAN 2x)
rawmakase-cli install-model --status
rawmakase-cli install-model ai-upscale --status
```

The command verifies every pinned file's size and SHA-256 and writes the
`verified.txt` receipt into `$XDG_DATA_HOME/rawmakase/models` (or copies from a
local machine's `~/.local/share/rawmakase/models` folder, receipts included).
Set `RAWMAKASE_ORT_LIB` or place `libonnxruntime.so` beside the binary so AI
Denoise and AI Upscale can load ONNX Runtime.

## Server mode

`rawmakase-cli serve` renders jobs sent over HTTP; `rawmakase-cli worker`
renders the same jobs read as JSON lines from stdin, for a queue consumer that
pipes work in (read reports from stdout while writing jobs, as stdin applies
backpressure once stdout is not drained). Both take the same options and configuration file:

```sh
rawmakase-cli serve --config /etc/rawmakase/server.toml --listen 127.0.0.1:8484
rawmakase-cli worker --allow-root /srv/photos --allow-output-root /srv/exports < jobs.jsonl
```

A job names a source, an edit and a destination:

```json
{
  "id": "order-1182",
  "source": {"kind": "local", "path": "2026/IMG_0412.CR3"},
  "destination": {"kind": "s3", "profile": "exports", "key": "renders/IMG_0412.jpg"},
  "xmp": {"path": "presets/portrait.xmp"},
  "max_edge": 2400,
  "quality": 85
}
```

- **Sources and destinations.** Only two kinds are supported: `local` files
  and configured `s3` storage profiles — arbitrary HTTP/HTTPS URLs are not
  accepted. A local path opens only under an `--allow-root` folder (outputs
  under an `--allow-output-root` folder): `..` is refused, and so is a symlink
  anywhere below the root, even one that points inside it, and (on Unix) an
  input with more than one hard link. Make the output roots writable only by
  the server's user: the server refuses symlinks as it creates folders, but
  cannot stop another user who can write there from swapping a folder between
  its check and its write. An S3 source or destination names one of the
  administrator's profiles and a key (for example,
  `{"kind": "s3", "profile": "originals", "key": "2026/IMG_0412.CR3"}`, plus an
  optional `"etag"` on a source to verify before queueing); endpoints and
  credentials never appear in a job.
- **The edit.** `recipe` (a RAWmakase recipe or preset as JSON), `sidecar` (a
  photo's own Lightroom/Camera Raw XMP sidecar, read under photo-settings rules
  over Adobe Default regardless of path or `photoshop:SidecarForExtension`;
  conflicts with `recipe`), `xmp` (a develop preset layered on top) and
  `profile` (a `.dcp` or look `.xmp`) are given inline or by a path under an
  allowed root, then `exposure`, `auto_wb` and `auto`, as `render` layers them.
  Without `recipe` or `sidecar` a photo starts from the raw defaults in the
  server's configuration, never from a desktop's preferences. A recipe with an
  AI mask (Select Subject, Sky) or a generated retouch patch is refused before
  it is queued: a job carries no mask pixels.
- **The output.** `max_edge`, `color_space`, `quality`, `jxl_quality`,
  `size_limit`, `hdr_export` (`pq`, `hlg`, `linear` or `gain-map`) and
  `hdr_gamut`; the format follows the destination's extension. An existing
  output is never replaced unless the job says `"overwrite": true`.

Every request is captured once, before it is queued: the local file is
opened and copied, an S3 source's ETag is read, the recipe, sidecar, XMP and
profile are read by content, and the camera profiles, lens profiles, Lensfun
and raw defaults are those the server read when it started. The job renders from
that and nothing else, so a file or profile changed later never changes a
queued job. The job's `render_digest` names everything that decides its
pixels (and `job_digest` adds the destination), for a cache or deduplication
in front of the server. A local source is named by the SHA-256 of its
content and its extension, so the same file under another name or with a
new modification time has the same digest.

`POST /v1/jobs` answers when the job has ended, with a report that keeps the
render and the upload apart: `"rendered": {"completed": true, ...}` with the
size and SHA-256 of the file, then `"upload"`: `local_written`, `uploaded`
(with the object's ETag and checksum), `failed`, or `ambiguous` when S3's
answer was lost and a `HEAD` could not confirm the write. A job is
`completed` only once its output is in place. `GET /v1/health` reports the
queue and memory. A client that closes its connection cancels its job; keep
the connection open (don't half-close it) until the answer arrives. A job is
posted as `Content-Type: application/json`; without `auth_token_env`, the
request must also name a loopback `Host` (`localhost`, `127.0.0.1` or
`[::1]`), so a web page can't post jobs through the browser. With a token,
the token is checked before the body is read. Each connection has 30 seconds
to send its whole request, and connections beyond the queue size and a few
spare are answered `503` at once.

The configuration file:

```toml
listen = "127.0.0.1:8484"        # loopback unless auth_token_env is set
auth_token_env = "RAWMAKASE_SERVER_TOKEN"  # clients send Authorization: Bearer <token>
workers = 2                      # jobs rendering at once
max_queue = 16                   # jobs admitted at once; more get 503 queue_full
max_memory_mib = 8192            # hard limit for all jobs together
drain_seconds = 30               # how long SIGTERM lets jobs finish
staging_dir = "/var/tmp/rawmakase"
data_dirs = ["/opt/rawmakase/data"]   # camera and lens profiles, Lensfun
input_roots = ["/srv/photos"]
output_roots = ["/srv/exports"]
# ai_denoise_model = "..."     # optional: the model folder install-model wrote
# ai_upscale_model = "..."     # optional: the AI Upscale model folder install-model ai-upscale wrote

[raw_defaults]
master = { kind = "adobe" }

[s3_profiles.exports]
endpoint = "https://s3.us-east-1.amazonaws.com"
bucket = "my-exports"
region = "us-east-1"
path_style = false
if_none_match = true             # false: no-clobber jobs are refused
access_key_id_env = "EXPORTS_ACCESS_KEY_ID"
secret_access_key_env = "EXPORTS_SECRET_ACCESS_KEY"
```

### Memory

Each job reserves an estimate of its peak memory before it decodes: 32 MiB,
plus 64 bytes per pixel of a RAW (48 of a JPEG, PNG or TIFF), plus per output
pixel 8 bytes for an 8-bit file, 16 for a 16-bit TIFF, 36 for an HDR master
and 52 for a gain map, plus 512 MiB and 40 bytes per pixel with AI Denoise.
When AI Upscale is active, the output dimensions double (`2×` width and height),
the develop working-set pixels scale by `4×` (including infrared dust buffers),
and 256 MiB is added for tile buffers and ONNX session overhead.
The RAW figure is the batch export's measured 46–57 bytes per pixel with
room to spare; the HDR, gain-map and AI Denoise figures are allowances, not
yet measured. A job whose estimate exceeds `max_memory_mib` is refused
before it is queued (`memory_limit_exceeded`, HTTP 507); others wait their
turn, in order, until their estimate fits beside the jobs running. An S3
source's size is estimated from its length and corrected from its header
once downloaded, before decoding.

### Shutdown

SIGTERM or Ctrl-C stops admitting jobs (`draining`, HTTP 503), lets admitted
jobs finish within `drain_seconds`, cancels the rest, and exits; a second
signal exits at once. See [shutdown](shutdown.md#headless-server).

## S3 sources and outputs

`serve` and `worker` upload outputs to S3-compatible storage themselves
(single `PUT` below 8 MiB, multipart above, aborted if it fails or is
cancelled), and read S3 sources with `If-Match` on the ETag captured with
the job, so an object replaced mid-job fails as stale rather than rendering
the wrong photo. No-clobber writes send `If-None-Match: *`; a profile whose
provider doesn't enforce it says `if_none_match = false`, and no-clobber jobs
for it are refused.

When S3's answer is lost, the server looks the object up with `HEAD` and
reports `uploaded` only if it carries this job's identity, size and
checksum. If the whole upload was sent but the object isn't there yet, the
job reports `ambiguous`: S3 may still be committing it, so the server doesn't
abort it, and its parts stay until the bucket's lifecycle rule removes
incomplete multipart uploads. Give the bucket such a rule. Uploads aren't
retried; a transient S3 error fails the job. Each transfer may take up to
two minutes plus one second per 256 KiB.

`render` writes local files only. Copy them with a tool built for it, such
as `rclone` or the AWS CLI:

```sh
rawmakase render "$in" /tmp/out.jpg --xmp look.xmp --max-edge 2400 --overwrite
rclone copyto /tmp/out.jpg "remote:bucket/renders/$(basename "$in" .ARW).jpg"
```

## A container

```dockerfile
FROM amazonlinux:2023
ARG VERSION
RUN dnf install -y --setopt=install_weak_deps=False tar gzip && dnf clean all
ADD rawmakase-cli-${VERSION}-x86_64-linux.tar.gz /opt/
RUN ln -s /opt/rawmakase-cli-${VERSION}-x86_64-linux/rawmakase-cli /usr/local/bin/rawmakase-cli
ENV RAWMAKASE_DATA_DIR=/opt/rawmakase/data \
    RAWMAKASE_CACHE_DIR=/tmp/rawmakase-cache
COPY profiles/ /tmp/profiles/
RUN rawmakase-cli import-profiles /tmp/profiles && rm -rf /tmp/profiles
```

Each render is its own process, so a queue worker runs one command per photo;
starting the process costs little next to developing a RAW. `render-batch`
develops a photo once for several presets or sizes.

## Limits

- Server mode reads camera and lens profiles, Lensfun and its raw defaults
  once, when it starts: restart it after importing profiles.
- A job carries no mask pixels: recipes with AI masks or generated retouch
  patches are refused.
- The HTTP server has no TLS: keep it on loopback or behind a proxy that
  terminates TLS.
- Remote sources come only from configured S3 profiles (no arbitrary HTTP/HTTPS
  URLs).
- The desktop Export dialog writes local files only (S3 is server-mode only).
- Prebuilt `rawmakase-cli` release archives are published for Linux (`x86_64`
  and `aarch64`, glibc 2.34+); on macOS and Windows, build `rawmakase-cli` from
  source with `cargo build --release -p rawmakase-cli`.

Design notes and open review items are tracked in the
[headless plan](headless-plan.md).
