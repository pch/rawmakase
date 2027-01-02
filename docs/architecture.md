# Architecture

Status: Current. How RAWmakase is divided, which way dependencies point, how work
moves between threads, and the rules and contracts every change keeps. For
file-by-file navigation, runtime flows, storage locations and feature entry points,
see the [code map](code-map.md); for the words used here, the
[glossary](glossary.md). Feature details live in each module's `//!` docs.

## Crates and dependency direction

RAWmakase is a Cargo workspace. The app crate (`src/`) is the desktop editor and
the command line; everything it composes is a crate below it, and dependencies
point only down:

```mermaid
flowchart TD
    app["rawmakase (egui UI, desktop CLI)"]
    appcore["rawmakase-app (headless desktop core)"]
    cli["rawmakase-cli (headless CLI)"]
    core["rawmakase-core (the library)"]
    export[rawmakase-export]
    decode[rawmakase-decode]
    catalog[rawmakase-catalog]
    engine[rawmakase-engine]
    interop[rawmakase-interop]
    editing[rawmakase-editing]
    model[rawmakase-model]
    raw[rawmakase-raw]
    tiff[rawmakase-tiff]
    cancel[rawmakase-cancel]
    pack[rawmakase-pack]
    s3[rawmakase-s3]
    fs[rawmakase-fs]
    protocol[rawmakase-protocol]
    ctl[rawmakase-ctl]
    mcp[rawmakase-mcp]
    remote[rawmakase-remote]
    inference[rawmakase-inference]
    selection[rawmakase-selection]
    dust[rawmakase-dust]
    depth[rawmakase-depth]
    faces[rawmakase-faces]
    install[rawmakase-install]
    denoise[rawmakase-denoise]
    aimasks[rawmakase-ai-masks]
    exthost[rawmakase-extensions]
    extprotocol[rawmakase-extension-protocol]
    filterkernel[rawmakase-filter-kernel]
    filterrt[rawmakase-filter-runtime]
    sdk[rawmakase-extension]
    cargoext[cargo-rawmakase]
    midi[rawmakase-midi]
    s3ext[rawmakase-s3-upload]
    hdrmerge[rawmakase-hdr-merge]
    pano[rawmakase-pano]

    app --> appcore & cli & ctl
    app -->|render, render-batch| core
    appcore --> export & decode & catalog & engine & interop & model & editing
    appcore --> denoise & dust & depth & faces & fs & exthost & hdrmerge & pack & pano & cli
    cli --> core & export & decode & denoise & engine & fs & inference & install & interop & model & pack & protocol & s3
    s3 --> cancel
    core --> export & editing
    core --> engine
    core --> decode
    core -.->|ai-denoise| denoise
    denoise --> decode & inference
    export --> decode & engine & interop
    hdrmerge --> decode & interop & model & cancel
    pano --> decode & interop & model & cancel & hdrmerge & engine
    decode --> engine & raw
    catalog --> interop & fs & cancel
    engine --> model & cancel
    interop --> model
    editing --> interop & model
    model --> tiff
    raw --> tiff & cancel
    ctl --> protocol
    mcp --> ctl
    remote --> selection
    selection --> inference
    dust --> inference
    depth --> inference & pack & cancel
    faces --> inference & pack
    inference --> cancel & pack
    install --> model & pack
    aimasks --> sdk & remote & install & protocol
    exthost --> extprotocol & fs
    filterkernel --> extprotocol
    filterrt --> filterkernel & engine & model & cancel & extprotocol
    sdk --> extprotocol
    midi --> sdk
    s3ext --> sdk & s3
    cargoext --> exthost & protocol & filterkernel
```

(Edges implied by others are left out: every crate above the model also depends
on it directly. The app doesn't link `rawmakase-mcp`: `rawmakase mcp` runs its
program, installed beside the app, and `scripts/crate-closures.sh` keeps it
out of the app's tree. Nor does it link `rawmakase-ai-masks`, the selection
models or the remote client: the AI masks extension's program, installed beside
the app, runs them, and `scripts/deps-crates.txt` keeps them out. Nor does it
link `rawmakase-s3-upload`, whose program sends exports to a bucket.)

| Crate | Owns | Builds without |
| --- | --- | --- |
| `rawmakase-model` | What an edit is, as values: the recipe and its settings, camera and lens profiles, color primitives, DNG hints, output buffers, file identity and storage helpers given their folders; whether a photo matches the filter bar or a smart collection's rules, and Lightroom's rule text (`collection_rules`, over a plain `Entry` the catalog session builds) | The RAW decoders, the renderer, wgpu, the GUI, the control protocol (where the desktop keeps its data is the app's `environment`) |
| `rawmakase-interop` | The file formats and presets over the model: XMP (including non-destructive, diff-aware sidecar writing and XML merging in `xmp::sidecar`), Lightroom's Develop settings, presets, raw defaults, EXIF and JPEG, export settings, which edit a photo develops with (`edits`), and importing profiles and presets from the files a user chooses into the libraries a caller names (`import`) | The same |
| `rawmakase-editing` | Editing a photo apart from any window (re-exported as `edit_session`): the edit session, its bounded History (named steps, one per gesture, saved with the edit), its gesture coalescing (`GestureId`, `edit_gesture`, `finish_gesture`) and save state, and the operations that keep them consistent: opening a stored edit with its protections, the two-phase save and what it does to the stored History, autosave's readiness, the settings set as a whole as a step, Clear History, and what was analysed stored without one; the identity of each mask while the photo is edited (`mask_id`, `mask_index`), which History keeps with every state and no saved format holds; and what the tools do with a pointer, a key or a command, one module per tool (`before_after`, `color_grading`, `crop`, `crop_guides`, `red_eye`, `retouch`, `straighten`) with `steps` for how `[`, `]` and the wheel step a size or feather, in plain types | The RAW decoders, the renderer, the catalog, inference, wgpu, the GUI |
| `rawmakase-catalog` | The SQLite catalog, Lightroom catalog import, file operations, and the stored edit records `edits` resolves | The same |
| `rawmakase-engine` | The renderer (`develop`): the CPU pipeline, which is the reference, the GPU preview port, and the headless GPU export core (`ExportBackend`, whose devices and buffers stay inside the crate; a caller gives only how its device is opened, `develop::gpu::Options`) | The RAW decoders, the catalog, the GUI |
| `rawmakase-raw` | RAWmakase's own RAW decoders ([RAW decoding](raw-decoding.md)) | Everything but `rawmakase-tiff` and `rawmakase-cancel` |
| `rawmakase-tiff` | The bounded TIFF reader DNGs and RAW containers use; no RAW knowledge | Everything |
| `rawmakase-fs` | What moving a user's file needs of the file system, policy-free: exclusive renames, file ids, exact listings, name comparison, containment, volume facts and a copy's steps, one file per system, with the unsafe system calls the model used to hold. The catalog's file operations and the app's Trash use it | Every other workspace crate; the value, file-format, rendering, decoding and export crates never reach it |
| `rawmakase-core` | The library other apps link ([guide](embedding.md), [plan](embedding-plan.md)): a `Context` built from values, which makes the libraries and caches, the operations on a photo (open, decode, edit, render, on the GPU with a `gpu-*` feature, and export with the `export` feature, running AI Denoise with `ai-denoise` through a service the context makes and the app owns), and one `Error` whose `ErrorKind` comes from the crates' typed causes | Every crate under it (none depends on it), the app crate (whose command line is written over it, and whose desktop never uses it), the GUI, the extension host, the selection models |
| `rawmakase-app` | The headless desktop core and window-free desktop services: `AppCore` (`&mut` state, `LibraryCore`, `Document`/`EditSession`, Develop edit entry points, worker/task orchestration, event dispatch, undo/command core, work/shutdown table, two-tier `tick(HostState) -> TickSchedule`, extensions host runtime, finding people's scan and grouping, and CPU/GPU-lease preview workers) plus window-free OS and catalog services (`platform`, `session`, `catalog_environment`, `catalog_session`, `merge_hdr`, `merge_pano`, `diagnostics`, `updates`, and `build_info::VERSION` propagated from the root desktop package). Designed to be driven directly by any desktop frontend (`egui` on Linux/Windows/macOS or a future native macOS frontend) without FFI/IPC boilerplate inside the crate | `egui`, `eframe`, `winit`, `rfd`, `emath`, `ecolor`, GUI `fastframe-*` crates (`fastframe-update` stays allowed), `wayland-*`, `objc2-app-kit`, bundled extension binaries, selection models, remote worker, and C imaging libraries |
| `rawmakase-cli` | The standalone headless CLI binary (`rawmakase-cli`) and shared headless CLI library (`environment`, `preferences`, `render_command`, `commands`, `thumbnail`): `render`, `render-batch`, `import-profiles`, `import-lens-profiles`, `lensfun`, `inspect`, `install-model` and `thumbnail` on photo files without opening a catalog or window. Re-exported by the desktop crate, which adds `--catalog` and legacy sidecar callbacks. Server mode is the binary's alone: `captured_job` (a request captured once into an immutable job and its digests, and the job's execution), `memory` (per-job reservations under a hard limit), `safe_path` (local inputs under allow-listed roots, symlinks refused) and `server` (`serve` over HTTP, `worker` over stdin, admission and drain); S3 profiles and policy are its, the protocol `rawmakase-s3`'s | The desktop app crates (`rawmakase`, `rawmakase-app`), the GUI/windowing stack (`eframe`, `egui`, `winit`, `rfd`, GUI `fastframe-*`), `rawmakase-catalog` (SQLite), `rawmakase-editing`, extensions, selection models, merge tools and C imaging libraries (keeps `wgpu` linked through the engine) |
| `rawmakase-s3` | A policy-free S3 client over `rusty-s3` and `ureq`: a profile's endpoint, bucket and credentials; single `PUT` and multipart uploads as separate state machines (composite part checksums, the `<Error>` a 200 can carry, abort on failure or cancel), `If-None-Match: *` no-clobber refused where a profile lacks it, a lost response resolved by `HEAD`, and `If-Match` source reads | Everything but `rawmakase-cancel` |
| `rawmakase-cancel` | `Cancel`, the borrowed request to stop long-running work, which its owner's flag sets: every crate that does such work takes one, and owners keep their flags. Work that stops returns its `Cancelled`, so a caller tells a cancelled job from a failed one by type | Everything |
| `rawmakase-pack` | `PinnedFile`, a file a release pins by size and SHA-256 and where it is fetched from, the receipt that says a folder's copies were checked, and whether a folder holds a pack: shared by the installer, which must not reach ONNX Runtime, and by what runs the models (inference, the selection models, AI Denoise, the AI masks extension), which must not reach the edit model | Everything |
| `rawmakase-decode` | Opening and decoding photos: the only crate that reaches `rawmakase-raw`; what a file says of itself without being developed (its info and capture time, `file_info`); color management, demosaicing, rendered files (JPEG … HEIF), the full-size decode and its cache, opening editable previews and their record's format, AI Denoise's packing and assembly, Camera Look fitting, and the handles made from the data and cache folders, which the app and the library's `Context` both hold (`libraries`) | C imaging libraries, image encoders, the catalog, export, the GUI |
| `rawmakase-hdr-merge` | Merge to HDR ([Merge to HDR](hdr-merge.md)): checking a bracket, decoding its frames through `rawmakase-decode` (`Raw::develop_frame`), aligning them to the reference frame (Auto Align), deghosting, measuring their exposure ratios and noise, the noise-weighted merge, and the DNG writer, a linear raw image of half-precision samples with the camera's color, levels, EXIF, maker note, XMP and preview, in a TIFF writer of its own (`rawmakase-tiff` stays the bounded reader); `write_dng` publishes it beside the sources without replacing a file | The catalog, export, the app, the GUI, inference and the extension crates |
| `rawmakase-pano` | Photo Merge › Panorama ([Panorama](panorama.md)): each RAW decoded at half size through `rawmakase-decode` (`Raw::develop_frame_half`) to a small upright proxy, scale-invariant features found and matched, each pair checked against one homography by RANSAC, photos taken from one place (a burst, a bracket's exposures) grouped, one rotation per place and the lens (focal length, radial distortion) solved by bundle adjustment, the horizon straightened and the projection and canvas chosen; each place's exposure gain; and the stitch, the canvas rendered a band at a time on the GPU (wgpu, a device opened as the caller's `develop::gpu::Options` say) or the CPU, the frames blended along narrow seams, from a scratch file of the decoded frames, into Merge to HDR's banded DNG writer (`encoded_bands`, with `camera_facts`), HDR places merged by its `merge_light` | The catalog, export, file operations, AI Denoise, inference, the app, the GUI and the extension crates |
| `rawmakase-export` | Developing and writing exports (through `rawmakase-engine`'s opaque `ExportBackend`), with their watermarks (system default and installed fonts loaded without egui), and writing editable previews | The app, the GUI, a window, or direct `wgpu` types |
| `rawmakase-inference` | The lazily loaded ONNX Runtime, opened from the first of the paths its caller lists that loads and recorded, so a second one is refused with the reason (finding them is each program's: the app's `environment`, the AI masks extension and the remote worker, over its `runtime_candidates` and `dirs_beside`, which read nothing), the provider choice and the session helpers every model shares, `InferenceError`, and AI Denoise's model (its files named as `rawmakase-pack`'s `PinnedFile`): its contract, tiler and gain fit, packed mosaic in, denoised camera RGB out; on Apple platforms its Neural Engine form, run through Core ML by the converted-model loader (`core_ml`) that Sky's GPU form shares | Every workspace crate but `rawmakase-cancel` and `rawmakase-pack` |
| `rawmakase-selection` | The selection models (Subject, Background and Sky): their pinned contracts, the image and coverage mappings, automatic selection, edge refinement and their sessions, run through inference's runtime, and on Apple platforms Sky's network converted for Core ML, run through inference's converted-model loader: pixels in, coverage out. Each network's input and answer are values too (`networks`), which the sessions feed and read through, so an app that runs a network its own way hands its answer back and gets the same coverage. The AI masks extension's program runs them; the app never links them | Everything but inference and the pack record |
| `rawmakase-dust` | AI Film Dust Removal: the pinned `gradusnikov/film-dust` `v0.7.0` (`r26-dual-v7`, 3-channel RGB + monochrome) model pack, linear scanner/camera RGB and intensity preprocessing, tiled ONNX session through `rawmakase-inference`, and mask-aware blocked contrast filter emitting sparse candidates. Saved dust maps render in `rawmakase-engine` without this crate or ONNX Runtime | Everything but `rawmakase-inference`, `rawmakase-pack` and `rawmakase-cancel` |
| `rawmakase-depth` | Depth Range masks: the pinned `onnx-community/depth-anything-v2-small-ONNX` (Depth Anything V2 Small, Apache-2.0) model pack, aspect-preserving multiple-of-14 preprocessing, ONNX session through `rawmakase-inference`, and disparity-to-16-bit normalized near-to-far depth map conversion. Saved depth maps render in `rawmakase-engine` without this crate or ONNX Runtime | Everything but `rawmakase-inference`, `rawmakase-pack` and `rawmakase-cancel` |
| `rawmakase-faces` | Finding people in photos ([People](people.md)): the face models' pinned contracts (YuNet to find faces and their landmarks, SFace to tell them apart) and their pack (its files and folder), the detector's input and its answer read back as faces, alignment to the embedder's template, embeddings as unit vectors, the two sessions run through inference's runtime, and grouping faces into people (incremental density clustering and suggestions for named people, pure and deterministic): pixels in, faces out; faces in, groups and suggestions out. Where faces are stored, when photos are scanned and installing its pack are its callers' | Everything but inference, the pack record and the cancellation token |
| `rawmakase-denoise` | AI Denoise's service, shared by the app and the command line (re-exported as `rawmakase::ai_denoise`): the queue, the worker and its ONNX session, job keys, the finished-result lookup, `AiBase` for export, and which files its model pack holds and where (`pack`); installing it is the app's. Its callers pass the cache, the model's folder, the runtime libraries to try and the cancel in | The app, the catalog, export, the installer, an HTTP client, the selection models and the GUI; it reaches wgpu only through the renderer, whose `AiSource` it hands on |
| `rawmakase-install` | What RAWmakase downloads on request, checked and put in a folder its caller names. `models`: installing a model pack, a folder and its files (`rawmakase-pack`'s records), downloaded resumably or copied from a folder, each checked against its size and SHA-256, the receipt that makes a pack installed (whose format and reading are `rawmakase-pack`'s), and the lock across instances; which packs exist, and their folders, are its callers'. `lensfun`: installing, updating and removing Lensfun's lens database, over HTTPS alone (Lensfun publishes no digest), within the archive's limits, published as a version folder and an atomic manifest, under a lock that gives up after five minutes | Everything but the model and `rawmakase-pack` |
| `rawmakase-remote` | The optional worker binary that runs the same selection models on another computer, and the AI masks extension's client for it, over a bounded TCP protocol | Everything but the selection models and inference |
| `rawmakase-protocol` | What the app and its control clients agree on: protocol version, `control.json` endpoint, data folder | Everything |
| `rawmakase-ctl` (`tools/`) | The control client, used by `rawmakase control`, the MCP program and the standalone `rawmakase-ctl` | The app |
| `rawmakase-ai-masks` (`extensions/ai-masks`) | The bundled AI masks extension: its manifest (the `subject`, `object` and `sky` mask generators, the first and last of which claim the provenance masks saved before it record, and `remove-models`) and its program `rawmakase-ai-masks`, which runs the selection models here (through the ONNX Runtime the app bundles) or on the remote worker, and installs their packs in the local data folder's `models`, where the app always installed them, beside AI Denoise's | Every photo, edit, catalog, renderer, decoder or GUI crate, and the extension host |
| `rawmakase-midi` (`extensions/midi`) | The bundled MIDI extension: its manifest and its program `rawmakase-midi`, which finds MIDI devices and turns their input into device operations ([Live application control](#live-application-control)) | Every workspace crate but the SDK and the extension protocol |
| `rawmakase-s3-upload` (`extensions/s3`) | The bundled S3 extension: its manifest (four targets' settings, each with an export destination, `bucket` to `bucket-4`) and its program `rawmakase-s3-upload`, which uploads an export's files in the background as they are written | Every workspace crate but the SDK, the extension protocol, `rawmakase-s3` and `rawmakase-cancel` |
| `rawmakase-mcp` (`extensions/mcp`) | The bundled MCP extension: its manifest and its program `rawmakase-mcp`, an MCP server that is a client of the control protocol, which `rawmakase mcp` runs | Every workspace crate but `rawmakase-protocol` and `rawmakase-ctl` |
| `rawmakase-extension-protocol` | What the app and extensions agree on ([extensions](extensions/overview.md)): the manifest and its schema, the protocol's messages, error codes and bounded line framing, host-drawn controls | Every other workspace crate |
| `rawmakase-extension` | The SDK extension programs are written with: the channel, the run loop, handler traits, receiving and mapping the buffers the app passes (`shm`), a mock host for tests that passes them as the app does | Everything but the extension protocol |
| `rawmakase-extensions` | The extension host: manifests, `.rmext` packages, installation from a file or GitHub, which installed extensions are official (`github::OFFICIAL`: a listed id from its listed repository), the unofficial (community) extensions directory (`registry`: ETag-cached HTTPS fetch, offline fallback, compatibility checks and id-bound install), `extensions.json`, the interface secret settings are kept behind (`secrets`), bundled discovery, starting programs in a process group or job object, sessions with deadlines and bounded queues, request buffers in shared memory with their leases and handle passing (`shm`), and running an externally launched adapter's program in place of its launcher (`external`) | Any photo, edit, catalog, renderer, decoder or GUI crate |
| `rawmakase-filter-kernel` | Pure CPU WASM filter execution (`wasmtime` zero-import sandbox, fuel + epoch cancellation via plain atomic flag, `64 MiB` tile cap), deterministic resampling, std430 parameter packing + monotonic curve LUT evaluation, and canonical SHA-256 `content_digest` | `rawmakase-cancel`, `rawmakase-model`, `rawmakase-engine`, `naga`, `wgpu`, GUI, catalog, decoder, inference |
| `rawmakase-filter-runtime` | Sole translation boundary between `rawmakase-extension-protocol` / `rawmakase-filter-kernel` and `rawmakase-engine`'s filter interfaces: `naga` WGSL AST validation + `var<private> _rm_iters` loop-termination hardening + `bitcast<u32>` NaN/Inf guard, `FilterRegistry`, `resolve_filters()`, and per-digest GPU session disables | Catalog, decoder, export, CLI, GUI, inference |
| `cargo-rawmakase` (`tools/`) | The extension author's tool: `new`, `build`, `package`, `test`, `release`, `dev` (reuses `rawmakase-filter-kernel` for WASM contract checks and delegates WGSL/GPU parity to `rawmakase extensions test-filter`) | `rawmakase-cancel`, `rawmakase-model`, `rawmakase-engine`, `naga`, `wgpu`, GUI, catalog, decoder, inference |

The extension crates know no photo, edit or catalog: what an extension's
requests mean to the editor (applying a proposal, a device's operation) is the
app's, so the host can be shared by the app, `rawmakase extensions` and
`cargo rawmakase`, and an extension builds without anything of the app's.
`scripts/deps-crates.txt` and `scripts/crate-closures.sh` hold them to that.
`extensions/example` (`rawmakase-example`) is a test-only extension built with
the SDK alone, as a third party would build one; the app's tests run it and it
is never bundled.

Inside the app, `app::extensions` owns extensions at run time: which are
loaded (bundled, installed, developer folders), when each program runs (a
`with-app` one after the first frame, an `on-demand` one at its first request,
stopped after 5 minutes idle), its crashes (three in a row make it Failed until
Retry, for this session), its commands, settings and panels, and what its
requests mean to the editor. It is the only caller of the host's sessions in
the app: `Editor::new` starts it and a test editor's stays inert. A program's
reads and proposals are answered through the editor on the UI thread, one
poll per frame; what opens photos' files (a read or a proposal of photos not
open in Develop, a command's target among them) runs on a worker and is
answered when it finishes. A read of a photo not open gives the settings
Develop would open it with (`library::sync::starting_recipe`: its saved edit,
else its Lightroom edit or the raw defaults). A proposal belongs to one of the
app's `command.run` requests
and is admitted only while that request is in flight, checked immediately
before it is applied. Its target token names the catalog's location and
structural generation and, per photo, the file's identity and the catalog's
fingerprint (`Catalog::photo_fingerprint`); the open photo is checked against
Develop's live state and, alone in the proposal, changed through its edit path
as one History step. Photos not open are changed on a worker, as the running
batch, through the batch edit's path (`library::sync::apply_proposal`) and one
`Catalog::change_edits_if`, which compares each fingerprint and asks whether
the proposal is still admitted inside the write transaction; the program is
answered when the worker finishes, and a proposal with the open photo among
others saves it first and sends it to the worker too, so it is one Undo. The
catalog owns the fingerprint and the conditional write; the app owns what a
token holds. Every persisted change goes through the host
crate's `State::update`, so a write failure leaves this session's state as it
was. Quitting follows [the shutdown contract](shutdown.md).

An extension's photo source (`app::extensions::sources`) reports files in a
scope the host issues per source and open catalog; the catalog owns placing
and writing them (`Catalog::import_files`, Add Folder's steps), and the
editor owns when: under the folder-change activity, on a worker that passes
the report's write gate first, with the Library read again in place
afterwards so Develop's photo and edit stay. A source's photos are ordinary
catalog rows; nothing depends on the extension once they are added.

An extension's mask generator (`app::extensions::mask_generator`), Select
Subject's, Sky's and Background's among them (the bundled AI masks
extension's), runs through one request state machine
(`develop::tools::subject_mask`), which owns the busy state, the guards (load,
task generation, the masks' structure and content) and the one History step;
the extension side owns the tiles, the provenance lookup and the requests.
Saved masks, their rasters and their labels stay the core's: a Subject, Sky or
Background mask renders, and is labelled from its provenance, whether the AI
masks extension is enabled, disabled or missing.
Neither direction does pixel work on the UI thread: the selection worker
renders the input into the request's shared memory before it is sent, and
copies the coverage out and registers the raster after the reply, and only
then does the UI thread apply it. A request captures its extension's
lifecycle count (`Host::mask_lifecycle`, moved on whenever the host ends the
extension's program: disabled, uninstalled, loaded again, crashed, hung), and
is void in any phase once it has moved: busy clears at once, the worker's job
is cancelled, and nothing it produces applies. A mask result is not a proposal and has no
target token; edits made while it runs that change neither the masks'
structure nor the content (sliders, names) survive it. Aiming collects
clicks and a box with `app::extensions::viewer_input`, as do commands that
take viewer input (`app::extensions::command_input`), whose input is sent with
the target read at the same moment.

Experimental AI Remove is the same shape for retouch generators
(`[[retouch-generator]]`, `api = 3`): `develop::tools::ai_remove` owns the one
request, its busy state, its guard and its one History step ("AI Remove"), and
`app::extensions::retouch_generator` owns the requests and their buffers. A
request captures the photo's load, the decoded image, the recipe, the AI Denoise
source and the extension's lifecycle count once; on its own worker thread the
engine's `develop::retouch::rendition` renders the region around the painted
area through a fixed 8-bit rendition it captures with its inverse, and after the
reply inverts the answer into a patch of linear camera RGB registered unsaved in
the asset store. The result applies only if the guard re-read then still holds
(the load, file, catalog photo, decoded image, AI Denoise source, noise
reduction, and `subject_mask`'s content digest of spots, red eye and their panel
switches); otherwise it is dropped and never asked again, since each request is a
paid call. A spot is appended, so other edits made meanwhile survive. The patch is
the core's: it renders, and is saved, whether the extension is there or not. The
user is asked once per extension, kept in `extensions.json`, before a generator
that declares `uploads = true` is sent anything.

An extension's secret settings (`control = "secret"`) are kept in the system's
credential store (`platform::credentials`, behind the host crate's `SecretStore`),
never in `extensions.json`, which records only which are set. `app::extensions::secrets`
reads and writes them on a thread of its own, since a store may wait for the user to
unlock it, and sends loaded values to the program in `hello` and
`setting-changed`; the page, errors, logs and diagnostics never see them.

No value, catalog or rendering crate can reach `rawmakase-inference`,
`rawmakase-selection` or `rawmakase-dust`, and the app never reaches the
selection models or the remote client, so saved masks and dust maps render
without any inference installed and a photo with AI Denoise renders from a
result handed to it. The app crate re-exports these crates' modules at its root
(`crate::model`, `crate::xmp`, `crate::catalog`, `crate::develop`…), so paths read
the same on either side; parsing, persistence and rendering never import the
desktop UI. Inside the app crate, `scripts/deps.py` checks the same direction
between top-level modules (see [boundaries](#boundaries-to-preserve)).

### `rawmakase-core` vs. `rawmakase-app` (the headless desktop core)

`crates/rawmakase-core` remains the narrow third-party embedding library
([embedding plan](embedding-plan.md)): value-configured, synchronous, and
focused on opening, decoding, editing, rendering and exporting photos.
`crates/rawmakase-app` is a **parallel headless desktop core** built over the
same workspace crates below `app` — not a replacement for `rawmakase-core`. It
owns desktop workflow orchestration that third-party embedders do not share:
catalogs, 4-lane preview rendering, staged photo opens, extensions, and the
local control socket.

The layering above the workspace domain crates is:

1. **Catalog-free headless layer** (`crates/rawmakase-cli`, zero GUI, zero
   `rawmakase-catalog`, zero `rawmakase-app`): `environment`, `preferences`,
   `thumbnail`, `commands`, and `render_command` (with catalog/sidecar lookups
   passed in by the desktop binary), plus `denoise_command` in the root crate.
2. **Headless desktop core and window-free services** (`crates/rawmakase-app`,
   zero GUI, zero windowing/Wayland/AppKit):
   - **Window-free services** re-exported by the root crate for both desktop
     frontends and desktop CLI subcommands: `platform` (`clock`, `credentials`,
     `locale`, `memory`, `menu`, `network`, `open_with`, `reveal`, `trash`,
     `volume`, `web`), `session`, `catalog_environment`, `catalog_session`,
     `merge_hdr`, `merge_pano`, `diagnostics`, `updates`, and `build_info`
     (`build.rs` propagates the root desktop release version into
     `build_info::VERSION` / `SOFTWARE` so XMP `CreatorTool`, extension
     compatibility checks, User-Agent strings, diagnostics, crash logs and
     updates report the desktop release rather than the crate's `0.1.0`, pinned
     by `tests::app_core_reports_this_release` in `src/lib.rs`).
   - **Headless `AppCore` state, workers, and shared core orchestration**
     (`app/core.rs`, wrapped by `Editor { core: AppCore, ... }` in the `egui`
     frontend):
     - `LibraryCore` (`app/library/core.rs` and its 19 headless library modules,
       including `sync.rs`, selection, filtering, facets, smart collections,
       stacks, import stacks, quick collections, availability, sidecar writer,
       preview/editable-preview builders, map tiles, finding people (`people`:
       the scan, grouping and the undo log's `PeopleCommand`), and per-consumer demand
       slots `PreviewSlot` / `ScreenSlot` with zero `egui::Context`);
     - `Document` / `EditSession` (`app/develop/document.rs`), Develop edit
       entry points (`app/develop/editing_core.rs`), gesture leases
       (`app/develop/gestures.rs`), and shared parameter helpers
       (`app/develop/ops.rs`);
     - core worker event intake, autosave/flush, and safe document/catalog
       transitions (`app/events_core.rs`, delegated to by `Editor::events`,
       `Editor::autosave_at`, `Editor::flush_by`, and `Editor::close_document`),
       cross-module undo log and shared core undo application
       (`app/shell/undo_log.rs`, `app/shell/undo_core.rs`, delegated to by
       `Editor::step`), command/automation payload types, hub and shared core
       command operations (`app/shell/commands/types.rs`,
       `app/shell/commands_core.rs`, `app/shell/automation/hub.rs`, delegated
       to by `Editor` for target checks, metadata, search, Library navigation,
       and photo target resolution), core work status/close/stop dispatch and
       bounded edit flush (`app/work_core.rs`, delegated to by every core row
       of `src/app/work.rs` and by `src/app/shell/exit.rs`), and headless
       two-tier `AppCore::tick(HostState) -> TickOutcome` orchestration
       (`app/tick.rs`, returning unhandled frontend events alongside the next
       `TickSchedule`, with `tick_ungated_maintenance` shared with
       `Editor::tick_ungated`);
     - host clock/scheduling and `Wake` routing (`shell::host`), close guard
       (`shell::close`), dialog intents and `DialogRunner` trait, keymap,
       chrome/lights/messages/updates state, foreground activity, environment
       services, preset/look/profile-menu data and bulk import progress,
       community profile downloads, settings transfer state, the full
       extensions host runtime (`extensions::{host, destinations, devices,
       mask_generator, retouch_generator, secrets, types}`), background workers
       (`worker::{mod, loader, renderer, reference, latest, editable_preview}`,
       `task::{mod, lifecycle}`, `autosave`, `vectorscope`, `hdr_preview`,
       `hdr_histogram`, `curve_histogram`, `stand_in`, `lensfun`,
       `model_installer`, `ai_denoise_state`, `subject_mask::worker`,
       `presets::thumbnails`, `edit_in::watch`, `export::naming::read`,
       `file_ops::import::scan`), and plain CPU-buffer/geometry value types
       (`image_buffer`, `view::{zoom, backdrop_choice}`, `display_profile`,
       `overlay_scene`).
     - Interactive modal/dialog workflows and frontend-driven coordinators
       (opening a photo, export queue/dialog, Import Photos, file operations,
       Merge to HDR/Panorama, Auto Sync, Synchronize Folder, Edit In, masks and
       AI Remove panels, and `egui` presentation/view state) remain on `Editor`
       in the frontend crate while calling into `AppCore` and its workers.
   - **Automated boundary and API guardrails:**
     - `scripts/deps-crates.txt` and `scripts/crate-closures.sh` verify that
       `rawmakase-app` never gains `egui`, `eframe`, `winit`, `rfd`, `emath`,
       `ecolor`, GUI `fastframe-*` (`fastframe-update` stays allowed),
       `wayland-*`, `objc2-app-kit`, bundled extensions, selection models, or C
       imaging libraries, and that no lower crate depends on `rawmakase-app`.
     - `scripts/deps.py check` (`check_app_crate`) scans every `.rs` file in
       `crates/rawmakase-app/src/` (production and test code) to reject GUI
       crates, `window_platform`, `rawmakase_core`, `rawmakase_cli::{render_command,commands}`,
       and `session.rs` reaching catalog/editing crates, and enforces top-level
       module layering, cycle freedom, and transitive closure rules inside
       `crates/rawmakase-app/src/` via `scripts/deps-app-allowed.txt` and
       `scripts/deps-app-closures.txt`.
     - `scripts/public-api.py` checks `crates/rawmakase-app/public-api.txt`
       (root module listing, total public item budget, and zero forbidden GUI
       or windowing types in the public API).
3. **Desktop binary and `egui` UI frontend** (root crate `rawmakase`):
   - Cargo feature `default = ["egui"]`: building `rawmakase` with
     `--no-default-features` compiles the desktop CLI (catalog, merge,
     extensions, control, render) with zero GUI or windowing crates (enforced by
     `scripts/crate-closures.sh` and CI). Launching without a subcommand in a
     `--no-default-features` build returns a clear error instead of starting a
     GUI.
   - Under `#[cfg(feature = "egui")]`: `egui`/`eframe` panels, dialogs,
     viewport and Library drawing (`LibraryUi` / `LibraryHost`), thin
     input/texture/painter adapters (`shell::frame_keys`, `shell::presentation`,
     `library::texture_cache`, `presets::thumbnail_textures`,
     `develop::tools::live_brush_textures`, `develop::tools::overlay::paint_scene`),
     `Editor` UI adapters, and `window_platform` (including Linux display-server
     / Wayland detection `wayland_in`, passed into `diagnostics::System::probe_with_display`).

## Module ownership

| Module | Owns | Main extension points |
| --- | --- | --- |
| `camera_data` | A RAW's metadata, the demosaic and decode choices and the decoded camera-space image, as values with no native code; `Pixels` is the one owner of how an image's pixels are held, a buffer of its own or one shared with the image recovered from it; a film scan's infrared plane beside the pixels (`InfraredPlane`, which decode reads), in a slot (`InfraredSlot`) whose derived state, the dust analysis and healed image, the engine alone types and fills | `camera_data.rs`, `camera_data/pixels.rs` |
| `raw` | RAW files: reading metadata, decoding into `camera_data` images, oriented embedded thumbnails, with RAWmakase's own decoders (`crates/rawmakase-raw`, see [RAW decoding](raw-decoding.md)) | RAW decoding |
| `color_management` | The profile each export color space embeds (`output_profile`: sRGB's, and the CC0 Adobe RGB and ProPhoto profiles) and the transform of 8-bit sRGB to a monitor profile, in pure Rust (moxcms reads the profiles) | `color_management.rs` |
| `photo` | Opening a photo, by two entry points that differ in one rule. `open_source` is the desktop's: it sends a RAW to `raw` and a JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL to `raster` as `source` says, a RAW by its extension unless its content is a JPEG or a PNG (`rawmakase_raw::is_rendered`), so a JPEG saved under a RAW's name opens, thumbnails and develops as a JPEG. One exception is `open_source`'s: a TIFF under a name listed neither way (an Olympus ORI, a Sinarback STI), which the Library never lists from a folder (an imported Lightroom catalog's rows may have such names), opens as a RAW when the RAW decoders read it; `source`, and so thumbnails and photo info, still call it rendered. `open_by_content` is the embedding library's: it also asks the RAW decoders about a `.tif` with a mark of a RAW saved as a TIFF (`rawmakase_raw::may_be_raw_tiff`: Canon EOS-1D, Kodak DCS, Phase One and Leaf backs, a DNG) and a `.jpg` with Broadcom's raw block after it (`rawmakase_raw::is_raspberry_pi_raw`), and opens them as their RAWs. The desktop still opens those as the rendered files they are named, as its Library, thumbnails, starting settings and catalog rows have them; that difference is temporary, until the desktop moves to the library's rule with a catalog pass. That move also has to settle the desktop Library's finished-result previews, which open the file as a RAW (`develop_with_ai`) whatever the desktop opened it as: a result the library stored for a raw `.tif` the desktop shows rendered would be shown in its grid preview. AI Denoise goes by the photo as either opening opened it, not by its name: it refuses a photo opened as a rendered file (`Metadata::is_rendered`) before it reads anything. Rules about names (sidecars, companions, collections, export overwrite checks, which files a folder lists) stay with the extension (`storage::is_raw`). A RAW's decoder facts from `raw`, then the camera's lens tables, a DNG's profile and hints, and the imported lens profiles that fit | `photo.rs` |
| `raster` | Opening a JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL: decoded upright and converted from its embedded ICC profile or CICP color (or, for a scan SilverFast declares linear, as linear light: `linear_scan`) to 8-bit sRGB for previews, or to linear ProPhoto f32 for Develop (pure Rust: `image`, `jxl-oxide`, `rav1d` without assembly, `moxcms`; a HEIC's pixels come from the system's ImageIO on macOS, Windows Imaging Component on Windows, and elsewhere the system's libheif, opened at run time; without it a HEIC is listed and decoding says what to install) | `raster.rs`, `raster/` |
| `demosaic` | RAWmakase's own Bayer and X-Trans demosaicing of the unpacked sensor data | `demosaic.rs` |
| `dng`, `tiff` | A DNG's rendering hints (embedded profile, baseline exposure, crop, opcodes) and the bounded TIFF reader behind them (`crates/rawmakase-tiff`, a leaf crate with no RAW knowledge, re-exported as `model::tiff`) | `dng.rs`, `rawmakase-tiff/src/lib.rs` |
| `decode` | A photo's full-size image, made one way for Develop, prefetch, Reference View and export: the cache's copy, else a decode with highlights recovered and stored, as a `DecodePolicy` asks | `decode.rs` |
| `editable_preview` | Opening an editable preview ([docs/editable-previews.md](editable-previews.md)) as the photo again (the record's facts, a reduced decode of the original's size, highlights not recovered twice), and its record's format; export writes them. The DNG reader itself is unchanged; which photos have a copy is `catalog::editable_previews`', and the app reaches both through `app::worker::editable_preview` | `editable_preview/` |
| `decode_cache` | Disk cache of developed camera images, keyed by file identity, decode output version (`raw::developed()` + `DECODE_VERSION`), demosaic setting and build scope (`"release"` in release builds, `"dev-<exe>"` in debug builds); the app shares one live size limit and folder across Develop, prefetch, Reference View, export and preview builds, persisted in its session, and runs startup background garbage collection across the decode, AI Denoise and Camera Look caches | `decode_cache.rs` |
| `rawmakase_decode::ai::denoise` | AI Denoise's side of decoding, with no model knowledge: the visible mosaic packed as the model takes it (`PackedBayer`, RGGB; X-Trans rebuilt as RGGB by `Raw::packed_bayer`), the camera image assembled from the model's output (`assemble`), and `AiBase`, the trait export and the app ask for a photo's complete AI source through (`AiService`; `Refusing` for callers without one) | decode's `ai/denoise.rs` |
| `ai_cache` | Disk cache of AI Denoise results: its own subfolder, extension and size cap (10 GB by default) over the decode cache's trim, purge and relocation (`decode_cache::Namespace`); half-precision payload with the gain applied, checked finite when stored and loaded | decode's `ai/cache.rs` |
| `rawmakase_decode::ai::upscale` | AI Upscale's side of decoding: domain-accurate transforms (green-anchored `Metadata` white balance + reversible pedestal-shifted HDR log companding for RAWs, `rendered_from_scene`/`scene_from_rendered` for rendered files), memory bounds (`MAX_INPUT_PIXELS = 65_000_000`, `MAX_OUTPUT_EDGE = 32_768`), cycle-free `Pixels::Shared` twin 2× `CameraImage` assembly (`assemble`), and `UpscaleBase` (`UpscaleService`; `RefusingUpscale`) | decode's `ai/upscale.rs` |
| `ai_upscale_cache` | Disk cache of 2× AI Upscale results (`ai-upscale` / `.aiupscale`, 10 GiB default cap over `decode_cache::Namespace`): streaming 256-row banded `flate2` f16 RGB payload with pre-decode filename lookup key and header `(source_width, source_height, is_rendered)` verification | decode's `ai/upscale_cache.rs` |
| `camera_profiles` | DCP parsing and validation, camera transforms, RAWmakase's own profiles, profile library and camera matching, the community profile catalogue (`data/camera-profiles`: parsing, validation, matching, byte and identity verification, and its generator) and the Standard and Color built over its downloaded files, `.cube` and HaldCLUT `.png` LUTs imported as look profiles, fitted camera looks as profiles (built only; fitting is `camera_look`'s), the built-in Fuji-ish film looks and the fixed-white base they go over, DNG temperature/tint | `dcp.rs`, `library.rs`, `catalogue.rs`, `community.rs`, `open.rs`, `cube_look.rs`, `hald.rs`, `fitted.rs`, `film_looks.rs`, `reference.rs` |
| `camera_look` | Fitting Camera Look (fitted) to a RAW's embedded JPEG: preview choice, pairing with the photo's render, solvers and acceptance on held-out tiles, and the default fit of photos without color data through its fit cache. In `rawmakase-decode`, as it opens RAWs and decodes their previews; the model only builds and checks what it finds, and the catalog, `xmp` and presets never fit (the app and export pass the default in with the photo's profiles) | `camera_look/` |
| `optics` | The lens correction model the renderer evaluates (vignetting, distortion and lateral CA as radial functions), Adobe lens profiles (LCP) as data (an imported profile matched by its entries' identities, its entries read from its file the first time a photo uses it: the one file read here), and Lensfun calibrations as data with their evaluation for a photo; depends only on `xml` | `mod.rs`, `lcp.rs`, `lensfun.rs` |
| `lens` | Readers that fill the `optics` model: imported Adobe LCPs, Lensfun's database (read, matched, installed) and lateral CA measurement, plus profile selection; an edit's Lensfun lens carries its calibration (which a catalog stores once and names by content id), so rendering never reads the database. The tables cameras embed in their RAWs are read next to the RAW containers, by the decode crate's `raw::lens` | `lcp.rs`, `lensfun/`, `auto_ca.rs`, `choice.rs` |
| `rendered` | Developed pixels as values: an output image, its histogram, vectorscope and clipping overlay, which the renderer produces and export and watermarks use; depends on nothing | `rendered.rs` |
| `model` | What an edit is, as values shared by the renderer, the catalog and file formats: the `Recipe` with its validation (`ValidRecipe`), saved versions and migration, panel switches, and the settings it is made of: Effects, Heal and Clone, Red Eye, Point Color, masks, Transform with Upright, white balance from metadata, the image space positions are kept in and its long-edge units (`image_frame.rs`), the sliders as parameters, the rules an edit follows, the setting groups Copy Settings, Sync and presets use, and Camera Raw's keys for the sliders (`camera_raw.rs`). Depends on camera profiles, lenses and optics, never on rendering | `recipe.rs`, `valid.rs`, `saved_format.rs`, `panels.rs`, `operators.rs`, `effects.rs`, `masks.rs`, `transform.rs` |
| `develop` | Rendering a recipe: geometry, color processing (a scanned negative's conversion first, `negative.rs`), the scene tone stage, curves, effects, local adjustments, detail rendering and the GPU port | `pipeline/`, `scene_tone/`, `quality/`, `geometry.rs`, `gpu/`, `negative.rs` |
| `xmp` | Namespace-aware Adobe settings parsing and application to recipes. Settings that ask for Auto measure the photo through the model's `PhotoMeasures` (`model::measures`), which `develop::Measures` provides, and packets take the crop as rendered from the caller, so XMP needs no rendering code | `parse.rs`, `apply.rs` |
| `raw_defaults` | Lightroom's Raw Defaults: the master and per-camera choices and a photo's starting settings. Above `presets`, whose library it reads | `raw_defaults.rs` |
| `presets` | Native JSON recipe presets, installed XMP collections, favorites and preset import, and a preset's application to one photo, which Develop and the Library's batch share | `native.rs`, `library.rs`, `photo.rs` |
| `storage` | RAW identity checks, the camera profiles and calibrations catalogs store once (`recipe_assets`: content ids, the source stored text is read through, the shared cache), which files are photos and the rendered formats' facts (`RasterFormat`: extensions, MIME types, names; the codecs are `raster`'s and `export`'s), application paths and atomic JSON writes. The file system primitives moving a user's files needs are `rawmakase-fs`'s. Saved-recipe versions are `model::saved_format`, the session schema and read-only helpers are `session` (with desktop runtime state in `app::preferences::session`), and legacy sidecar import is `catalog::legacy_sidecar` | `identity.rs`, `files.rs`, `formats.rs` |
| `export_settings` | Export choices as values: the Export dialog's settings, Rename Photos' remembered choices (`RenameSettings`), the user's saved file-name templates (`SavedTemplates`), a photo's saved `ExportOptions`, and the naming templates (`NameTemplate`: Lightroom's presets and Filename Template Editor templates, `TokenTemplate`) exports and renames name files by, from the `NameFields` taken once per export | `export_settings.rs`, `export_settings/fit.rs`, `export_settings/tokens.rs`, `export_settings/rename.rs`, `export_settings/saved.rs` |
| `export` | JPEG, 16-bit TIFF, PNG and JPEG XL encoding, HDR TIFF and JPEG XL, gain-map JPEGs, selected EXIF with the color space's ColorSpace and interoperability index, ICC embedding of the pixels' color space (taken from the `ExportImage`, never from a second setting), the sRGB conversion of watermark colors, atomic output publication; and writing editable previews' linear DNGs and their record ([docs/editable-previews.md](editable-previews.md)), which `editable_preview` opens | `mod.rs`, `metadata.rs`, `editable_preview/` |
| `ids` | Typed catalog row ids (`PhotoId`, `FolderId`, `RootId`, `CollectionId`), stored and serialized as their integers, and `PhotoUuid`, a photo's own UUID, stored as text, which only the catalog stores; a leaf, so edit resolution and export use them below the catalog | `ids.rs` |
| `metadata` | Photo metadata as values: descriptive fields (title, caption, copyright, creator, capture, location), keywords and camera settings; depends on nothing else | `metadata.rs` |
| `edits` | Which edit a photo develops with (saved, Lightroom or raw defaults), shared by Develop, Library previews, Sync and Export: `resolve` at once, or a `Start` chosen once and resolved later; callers keep their own error and warning policies; and `Original`, the rule for when an editable preview's recorded identity stands in for a photo's file (only while nothing is at its path), which `EditRecord::saved` and `Catalog::prepare_edit` apply to saves and clears alike. The catalog only reads the stored records. In `rawmakase-interop`, so export resolves edits without the catalog | `edits.rs` |
| `catalog` | RAWmakase SQLite database, opened with what the program gives as one value it keeps (`Opener`: this computer, the folders file operations protect, the legacy edits' folder and the file readers; the app's is `catalog_environment::catalogs`), schema, photo/folder/collection models, collections and sets with their photos, positions, sort options, the Library's sort orders (`sort`: capture order, each order's keys, ties, missing values and direction, and folder stacks regrouped where their top sorts; the one owner of the order the grid shows: `photos`, `Sort::keys`, `Sort::sort`, then `stacked` in All Photographs and folders), smart collections' rules, the keywords' Lightroom synonyms and the target collection (`collections`, the one owner of those rows, the Quick Collection's reserved name and collection id allocation), edits, relinking, the default Creator and Copyright of photos added from folders (below the camera's own, which the app's reader finds, as the catalog can't reach the RAW decoders), XMP sidecar reading, naming, transactional per-field pending queue (`sidecar_pending`) and atomic writing (`sidecar`), Synchronize Folder's and Find on Disk's engine (`folder_sync`: scan, matching, apply, family digest; named apart from `app/library/sync.rs`, which is Sync Settings) and disposable preview cache | `schema.sql`, `models.rs`, `mod.rs`, `collections.rs`, `sidecar.rs`, `sort.rs`, `folder_sync.rs`, `preview_cache.rs` |
| `catalog::editable_previews` | Which master photos have an editable preview ([docs/editable-previews.md](editable-previews.md)): the original's identity it was built from, the one place that identity is kept; the file's name in the catalog's copies folder (`<catalog name>.rawmakase-editable-previews` beside it), which recording makes from that identity, so a row and its file can't disagree; its format; and whether it is out of date, which relinks, cleared locations, Synchronize and Find on Disk mark as Develop does. The row is the master's and virtual copies share it; Set Copy as Master moves it, removal drops it through `ON DELETE CASCADE`, and Export as Catalog carries the files of the photos it keeps. A row an older release's promotion left on a virtual copy is not looked for: that family has no copy. It records files and never decodes them; files no row names are listed for whoever deletes them | `editable_previews.rs` |
| `catalog::db` | The catalog's one connection boundary: an opaque `Db` with checked reads, `snapshot` for consistent reads, `write` as the only way to write, and `with_lightroom` / `with_catalog` for import; statements are `Sql` (portable) or `SqliteSql` (attached catalogs), shape-checked at compile time; values go through the catalog's own `ToValue`/`FromRow` (`catalog::value`) | `mod.rs`, `sql.rs` |
| `catalog::lightroom` | Read-only Lightroom snapshot import | `mod.rs`, `history.rs` |
| `catalog::file_ops` | The one owner of changing where a photo or folder is or what it is named, on disk and in the catalog (#370, #556): planning against a snapshot, the refusals, destination conflicts, names, which companion files go with a photo (by `catalog::sidecar`'s candidate rule), the journal, the operation lock, execution and recovery. Names photos from `interop::export_settings::NameTemplate`, the one owner of naming templates. Reaches the file system through its `Disk` seam over `rawmakase-fs`, the Trash through a `Trash` the app passes in | `plan.rs`, `execute.rs`, `recover.rs`, `journal.rs`, `rename.rs`, `tree.rs` |
| `catalog_session` | The open catalog and the lists read from it, with no window (`crates/rawmakase-app`, re-exported at root): opening it, reading it again, writes that must keep those lists in step (ratings, descriptive metadata, collections, virtual copies and their names, stacks), behind private fields: the lists and catalog are read through accessors, and the writes that change no list (edits, History, snapshots, camera sequences) are methods of their own, the background reads that fill in capture times and photo info for photos added from folders, the throttled checksum reader, whose results a structural generation guards, its photos as `collection_rules::Entry` values (`entries.rs`), and the query revision: a counter every session write moves, and edits written on other connections move through `note_external_change`, which only `LibraryCore::edits_written` calls (autosave directly; Sync and its Undo, batch presets and Auto, and extension proposals through `LibraryCore::edits_changed`), so smart collection membership worked out earlier is known to be stale; members are worked out by a background job for a revision and local day (`smart.rs`), and a result for an older one is dropped. Writes by other processes are seen once the catalog is read again. Reading a file's info and capture time is `rawmakase-decode`'s `file_info`, which the backfill calls; `app::library` decides which photos are online and shows the lists | `crates/rawmakase-app/src/catalog_session/` |
| `lr_develop` | Best-effort conversion of Lightroom's serialized Develop settings into a recipe, through XMP; below the catalog, so edit resolution can use it | `lr_develop.rs` |
| `app` | Desktop core (`crates/rawmakase-app/src/app/`, `AppCore`, `LibraryCore`, `Document`, workers, two-tier `tick`) and `egui` UI frontend (`src/app/`, `Editor`, panels, dialogs, presentation adapters, behind `#[cfg(feature = "egui")]`) | Components described below |
| `platform` | Window-free OS services (`crates/rawmakase-app`, re-exported at root): the system's credential store extensions' secret settings are kept in (`credentials.rs`, through `keyring-core`), the Linux GVFS filesystem bridge, drives, the file manager, the browser, the program a file is opened in for Edit In (`open_with.rs`), the system Trash file operations get (`trash::SystemTrash`, failing closed, and whether a drive has one; no policy), local dates/locale/memory (`clock`, `locale`, `memory`), and menu action/key-equivalent data (`menu.rs`). Zero GUI or windowing dependencies | `crates/rawmakase-app/src/platform/` |
| `window_platform` | Window-bound OS adapters (`src/window_platform/`, behind `#[cfg(feature = "egui")]`): display color management and HDR headroom (`display.rs`, macOS surface tagging/EDR, Windows profile/DXGI, Wayland color management), Linux display-server / Wayland detection (`wayland_in` / `linux_display_server`), macOS AppKit menu transport (`menu.rs`), macOS quit/close-guard wiring and Unix termination-signal watcher (`quit.rs`), macOS title-bar drag/double-click handling (`titlebar.rs`), and the Windows taskbar icon | `mod.rs`, `display.rs`, `menu.rs`, `quit.rs`, `titlebar.rs` |
| `session` | Persisted `session.json` schema, lenient deserialization, panel/layout data types, preview/cache bounds, and read-only preference helpers (`user_caches`, `user_raw_defaults`, `user_raw_default_choices`, `user_ai_denoise_cache`) in `crates/rawmakase-app` (re-exported at root) shared by the desktop app and CLI subcommands without depending on `app`, `catalog`, or any GUI crate | `crates/rawmakase-app/src/session.rs` |
| `catalog_environment` | Catalog-layer environment handles (`crates/rawmakase-app`, re-exported at root) shared by the desktop app and catalog CLI subcommands: opening catalogs on this computer (`catalogs`) and opening the shared Library preview cache (`previews`). Kept apart from `environment` so catalog-free headless modules never reach `rawmakase-catalog` | `crates/rawmakase-app/src/catalog_environment.rs` |
| `diagnostics` | The system report a bug report asks for (Report an Issue…, `rawmakase system-info`), in `crates/rawmakase-app` (re-exported at root): this build, the system probed once per process (`System::probe_with_display`, taking an optional display-server field from `window_platform`) and what the window knew, as plain snapshots, with no path, user, file, catalog or profile name | `crates/rawmakase-app/src/diagnostics.rs` |
| `updates` | Release checks and self-update through `fastframe-update` (`crates/rawmakase-app`, re-exported at root); the notice itself is in `app` | `crates/rawmakase-app/src/updates.rs` |
| `ai_denoise` | AI Denoise's service (`crates/rawmakase-denoise`), shared by the desktop app and the command line: the queue, the worker and its ONNX session, job keys, the finished-result lookup, `AiBase` for export; the library's `AiDenoise` wraps it for `render` and `render-batch`. No egui and no `app`: the open photo's result and the Loupe's loader are `app::develop::ai_denoise`'s, and the app passes the user's cache, the model's folder and the runtime's library in | `lib.rs`, `pack.rs` |
| `ai_upscale` | AI Upscale's service (`crates/rawmakase-upscale`), shared by the desktop app and the command line: parallel to `ai_denoise`, with its own queue, worker, pre-decode cache keys, `UpscaleBase` for export, and `rawmakase-core::AiUpscale` wrapper | `lib.rs`, `pack.rs` |
| `denoise_command` | `rawmakase denoise`, the development command: AI Denoise on one photo, timed and measured (the process's memory through `ps`, Develop's renders while Amount moves), over `ai_denoise::Service`'s public API | `denoise_command.rs` |
| `model_install` | Installing a model pack (`crates/rawmakase-install`): the app installs AI Denoise's (`ai_denoise::pack`, which files it holds and its folder) on the editor's thread, from the panel. Select Subject's and Sky's are the AI masks extension's | `lib.rs` |
| `lensfun_install` | Lensfun's installer, `rawmakase-install`'s `lensfun`, re-exported: downloading, checking, publishing and removing the database on request (never bundled, never fetched unasked); reading it is `lens::lensfun::installed`'s, the panels and the job thread are `app`'s, the `lensfun` command the binary's | `crates/rawmakase-install/src/lensfun.rs` |
| `render_command` | `rawmakase render` and `render-batch`, written over the library (`rawmakase-core`, re-exported as `library`) as an app outside the repository would write them: the context made from the desktop's folders, caches, AI Denoise and GPU (`context`), the edit sources `render` layers, its warnings and refusals, `render-batch`'s jobs; on the crates, only what the library doesn't do: a catalog's or legacy sidecar's edit (supplied via callbacks on `Desktop` by the desktop binary so `render_command` stays free of `rawmakase-catalog`, and handed across in RAWmakase's saved recipe form) and the developer's outputs (`--tap`, `--hdr`, `--fast`). The binary passes in how the context is made (for `--gpu` or not, the one input that decides where a command renders), the raw defaults, optional catalog/sidecar loaders, the cancel and where to print; it never reaches `app` or `catalog`, and only it and the binary reach `library` | `mod.rs` |
| `merge_command` | `rawmakase merge-hdr` as a library function: the bracket merged by `rawmakase-hdr-merge` and its DNG published by `merge_hdr` beside the first RAW or at `--output`, never over a file, and with `--catalog` added (and stacked). The binary passes in the cancel Ctrl-C sets, the raw defaults and where to print; it never reaches `app` | `merge_command.rs` |
| `pano_command` | `rawmakase merge-pano` as a library function: the panorama solved and its geometry printed, then stitched and published by `merge_pano`, beside the first RAW or at `--output`, never over a file (`--solve-only` writes nothing); with `--catalog` added (and stacked) by `merge_command::add`. The binary passes in the cancel Ctrl-C sets, the raw defaults and where to print; it never reaches `app` | `pano_command.rs` |
| `merge_pano` | Publishing a panorama for the command line and the Library: the photos read and solved, the solve stitched by `rawmakase-pano` and the DNG put in place with its starting edit, XMP and preview (`merge_hdr`'s helpers), its RAWs checked unchanged. `pano_command` and the app's Merge to Panorama window both call it. It never reaches `app` | `merge_pano.rs` |
| `merge_hdr` | Publishing a merge for the command line and the Library: the active photo's edit, the starting edit, XMP and preview, the file put in place and added to a catalog. It never reaches `app` | `merge_hdr.rs` |
| `catalog_command` | Opening a catalog for a command-line command (`render --catalog` and the binary's catalog commands), plus the `catalog_edit` and `legacy_sidecar` callbacks passed to `render_command`: an upgrade's progress and backup, and removing an archived Lightroom catalog, reported to the error writer it is given; never reaches `app` | `catalog_command.rs` |
| `thumbnail` | Thumbnails made from what a photo file holds, upright, for the Library, Import Photos and `rawmakase thumbnail` (a freedesktop thumbnailer's command): a RAW's embedded preview, read alone where `environment::preview_reads` allows, or a rendered file decoded by `raster`, small where its format allows (`raster::decode_reaching`); within an edge or at the preview's own size, and the command's output encoded by its extension. Nothing developed and no lens profiles read (`photo::open` is for developing). It never reaches `app` or `catalog` | `thumbnail.rs` |
| `comparison` | Reproducible reference-image comparisons using the same develop APIs | `comparison.rs` |

`color` holds shared numeric primitives (matrices, sRGB transfer, HSV), the export color
spaces (`color::output::OutputSpace`: each space's matrix from linear sRGB, transfer curve
and luminance, the one owner of those facts for the engine, export settings and export)
and the tone-curve model (`color::curve`). It depends on nothing else, so camera profiles, XMP and the
interface use it without depending on recipe or render orchestration. Presets and
camera profiles independently use storage's asset-directory policy; neither
library discovers its folders through the other.

## Threads and jobs

The UI thread owns the `Editor` and draws every frame. Long work (decoding,
rendering, opening or importing a catalog, file operations, autosave) runs on
worker threads, which report back, mostly through named `worker::Event`s and
otherwise through a channel of the service's own (autosave, the catalog session's
background readers), and ask for a repaint; the UI thread applies a result only if
it is still wanted. Some short catalog work stays on the UI thread on purpose: the
synchronous barrier (`Editor::flush`, draining every queued autosave and saving
synchronously before catalog switches, file operations, exports, sync, undo or
metadata reads) and the catalog session writing what its background readers
found (`catalog_session::backfill`). Navigating between photos or to the Library
(`Editor::flush_for_navigation`) queues any unsaved edit onto the autosave
worker without waiting for saves already in flight; reopening a photo whose save
is still queued or failed restores that unsaved edit directly, and failed saves
for departed photos stay retained in memory for retry, flush or close. Closing
and quitting save the Develop edit and drain queued autosaves on the autosave
thread instead and wait only until a deadline (`Editor::flush_by`), so a stalled
catalog cannot hold up closing on it; exit's session flush likewise runs on
`session-save` under the shared deadline. One write
before it still runs on the UI thread without a deadline: a Library Copy Name or
metadata field being typed ([shutdown](shutdown.md#where-the-code-stands)). One table, `app::work`, says for each kind of work whether closing waits for it, whether the status line lists it (and where its progress shows otherwise), whether it slows the Library's edited previews or pauses the checksum reader, and its step of the exit sequence; the close guard, the status line, preview pacing and quitting read it, each from the state that owns the work. Four kinds of worker exist:

- **One-off tasks** (`app::task::spawn`): opening a catalog, an import, a file
  operation, a fit, and Develop's analyses of the open photo (Auto, Upright, Auto
  Straighten, the targeted adjustment and Point Color samples). A panic still
  reaches the UI as a failure. The state that owns
  the work says it is running. Fits and downloads are owned by a `Task`, whose
  generation and cancel flag reject stale results. Catalog dialogs, opening and
  import, folder changes, batch edits and file operations hold
  `app::activity::Activity`, which allows one foreground operation at a time and
  keeps the busy state; Import Photos holds it until it begins to copy, then runs beside them, and while it does
  `Activity` refuses folder changes and file operations, and
  `Editor::ready_for_catalog` any change of catalog; how each of those checks that its result still applies is
  its own (a catalog location, the catalog session's structural generation).
- **Latest-only workers** (`app::worker::Latest`): the Develop loader, its full-size
  stage and prefetch, the renderer (with lanes for the edit, Before and the reference), Reference
  View, stand-ins, the Loupe and its zoom, the Tone Curve's histogram, the vectorscope
  and the Presets panel's tiles. A single-slot mailbox replaces pending
  work with the newest request; a panicking job does not end the thread.
- **Owned services with their own queue**: autosave (its own thread and catalog
  connection), AI Denoise (`ai_denoise::Service`: one queue and one worker for
  Develop, export and the CLI), the Library's edited-preview scheduler and thumbnail
  workers, Build Standard-Sized Previews and Build Editable Previews, and the catalog
  session's background reads (capture times, photo info, checksums).
- **Rayon pools** inside a job, for pixel work; background work such as the
  neighbour's prefetch uses a small pool at background priority
  (`raw::background_pool`); Build Editable Previews takes every core but one
  in one while the Library is in front.

Every worker, what it blocks on, how it stops and whether quitting waits for it is
in the [shutdown contract](shutdown.md); a change that adds a worker or changes
what one waits on updates it.

The rules every job must follow (known gaps are tracked in #808):

- **Inputs are captured once**, when the job is made, and the same values give its
  cache identity. A job never reads editor state while it runs.
- **Results are checked against the current state.** A generation (the task's, the
  load's or the catalog session's structural one) rejects cancelled, superseded and
  duplicate completions, and a file's `Identity` rejects a result for a file replaced
  meanwhile.
- **Every ending clears busy state**: success, failure, panic, cancellation and a
  worker that disconnects.
- **No unbounded waits.** Quitting signals every worker, then waits with a
  deadline (`task::wait_for`); nothing joins in `Drop`.

Each load/render task owns its generation, cancellation token and lifecycle.
The single-slot mailbox replaces pending work. The app discards obsolete results,
and a failure only finishes its owning task. Worker messages use named fields;
render stages are enums, independent of user-facing status text. Exports capture
their recipe before starting, and overwrite confirmation holds the current photo.
Choosing what to export commits Library typing and reads every chosen photo's
name fields from the catalog in one snapshot; what only the files have (the
camera's make and model, and a photo without a catalog's capture time and info)
is read by one background read per scope, started only when the file-name
template needs it. The dialog's Example and the planned names both come from
these fields; a read of a replaced or cancelled scope is dropped, and Export
waits for, or says it goes on without, what its names need.

Document reset clears its edit history and decoded images together; a catalog
photo's History then comes back from the catalog with its edit. A frame's
history transaction is bound to the load generation, so navigation during drawing
cannot record the previous photo's edits against the new photo. A control names
the History step it makes in the editor's `StepName`, passed to it explicitly
with the recipe; the frame hands the last name given to History as it finishes,
after ending a wheel scroll or control-surface turn still going as steps of
their own. Preset-browser
preferences survive navigation; hover previews and compatibility results do not.
Session preference writes have an explicit destination; UI tests disable them or
inject a temporary file, without changing the process-wide environment.

Folder-drop workers resolve the imported folder tree keys against actual local
locations (including mapped symlinks). The source keys travel with the reopened
Library result; the UI applies them after restoring layout and filters, so the
result's source cannot be replaced by the old view. Filesystem resolution stays
on the worker.

What workers free is not the system's again until the allocator gives it back:
macOS's keeps large freed blocks, and the app then shows gigabytes while using
tens of megabytes; glibc's keeps the free space inside each thread's arena,
nearly a gigabyte after thumbnails and photo opens (measurements in
`platform::memory::release_freed`). The
ungated tier of `Editor::tick` has them given back once the process's CPU time
shows work has gone quiet for four seconds (`platform::memory::Release`), so no
worker reports in and a worker added later is covered. Opening a photo does not
go quiet between its bursts, so on macOS the Develop loader gives them back
itself at the two points where one stage's planes are freed and the next
allocates others: after a full-size decode, before its image is sent to be
rendered, and before the neighbour's prefetch decodes or opens a file. It does
not on Linux, where glibc reuses an arena's free space. It releases nothing the
app still holds: the open photo's decode stays while it is the document, in the
Library too.

### Previews

How preview renders are scheduled; what runs on the GPU, its backends, budgets and
textures are described in [`develop::gpu`](../crates/rawmakase-engine/src/develop/gpu/mod.rs)'s
module docs.

There is no separate draft pipeline. Fit renders the current pipeline from the
smallest pyramid level at or above the physical viewport size on every change. By
default that full render is all an edit shows: the last one stays until it lands, and a
thin bar over the photo says after 150 ms that a render is running, the edit's or that of
Before, the reference photo or the magnifier (`Editor::render_progress_ui`). With Preferences > General > Develop > Slow edits on
(`Session::draft_previews`, a job's `RenderJob::drafts`), once
two warm full renders take at least 80 ms without an intervening render under 40 ms
(`develop::draft::Drafts` hysteresis, with cold upload/pan renders never forcing
drafts on), a reduced render from the pyramid is published first as a draft stage: at 100% the region at half resolution or less, and for the whole photo at an
edge halved until it has at most a megapixel. The single-slot mailbox keeps only the
latest pending job. An edit of the same document and view (`Editor::schedule_edit`,
`Task::supersede`) lets the running render finish, and its frame shows with the
settings it was asked for, so a GPU slower than the slider still shows frames during
a drag; any other render, and the next view or photo, cancels the running ones, and
a result older than the one shown is dropped. While a continuous editing gesture
(`EditSession::current_gesture`) is active, the 640 px library thumbnail readback and
SQLite preview store are deferred until the gesture settles.

`develop::PreviewRenderer` owns the optional GPU processor and fallback state.
The desktop renderer creates it on its worker thread. The engine compiles a GPU
backend only with its feature (`metal`, `vulkan`, `dx12`, none by default; the
app turns on all three) and opens a device only as it is told
(`develop::gpu::Options`, which the desktop's `environment::gpu_options` builds
from wgpu's variables at startup), so a library build without a backend renders
on the CPU and reads no GPU variable. `develop::gpu::Processor` supports both a
shared UI device (`Processor::with_device`, which guards submissions and 2 ms
poll slices with the global `SURFACE` lock for `egui-wgpu` resize safety) and a
dedicated compute device (`Processor::new` and `Processor::with_dedicated_device`,
which bypass `SURFACE` locking and poll slicing). On macOS Metal, the desktop opens
a second compute `wgpu::Device` on `egui-wgpu`'s adapter (`request_compute_device`)
and `app::shell::presentation` imports presented `MTLTexture`s zero-copy into the
UI device, deferring `TextureLease` release via `queue.on_submitted_work_done` so
the worker pool never overwrites a texture still sampled by the UI. Presented
viewport, minimap, and HDR GPU targets are returned as ref-counted `gpu::TextureLease`
handles (with `gpu::WeakTextureId` slot identities) so the pool reclaims a slot only
once no frontend holds a lease. `app::worker::renderer` emits UI-agnostic
`PreviewSurface` frames (`CpuRgb8`, `GpuLease`, `ReadbackRgba8`) and
`app::develop::hdr_preview` produces UI-agnostic `CpuHdrFrame` buffers;
`app::shell::presentation` is the thin `egui-wgpu` adapter that registers leased
textures, uploads CPU HDR frames, and garbage-collects expired leases at the start
of each frame.
Headless UI tests and the `RenderBackend::Cpu` entry point remain CPU-only. Domain color processing
and RAW development keep the CPU pipeline as the authoritative reference: the GPU
preview port covers recipes resolved with a camera profile, and everything else
renders on the CPU. For exports, `develop::ExportBackend` provides a separate
dedicated headless compute device (decoupled from eframe's UI device and
`SURFACE` lock, with no `wgpu` device or buffer exported outside `rawmakase-engine`),
executing banded SDR renders with deterministic two-tier fallback to the CPU
`develop::render_export` oracle. Desktop exports and Build Standard-Sized and 1:1
Previews share one backend, `environment::export_backend()`, which the editor creates and
hands to `export::queue::Queue` and the preview build worker (each releasing
working GPU buffers when it drains to idle; the backend renders one photo at a
time, so either may wait for the other's render), while CLI `rawmakase render` and `render-batch` default to
CPU and opt in with `--gpu`. Any GPU failure falls back to the CPU and turns the
failing path off for the session. GPU work already submitted cannot be
interrupted, so obsolete results are discarded before they are published;
full-quality CPU stages check cancellation within pixel, row and column work, and
banded GPU exports check cancellation between bands and in 2 ms poll slices.

### AI Denoise

AI Denoise ([rendering quality](rendering-quality.md#ai-denoise)) has one service, `ai_denoise::Service` (`crates/rawmakase-denoise`, so the command line uses it without the app): one
queue and one worker thread for Develop, export and the CLI (one service per
command, so `render-batch` loads the model once, with the user's cache in the folder
Preferences chose, as the app keeps it). A job's
inputs are captured once as its key (the file's identity, the model's SHA-256, the
adapter version, the provider and the build), which also names its cache entry; a
request for a key already queued or running waits for that job. Develop's requests
run the tiles covering the 100% view first and publish one partial source after
them, then the final one; each publication is a new `AiSource`, so the retouch
cache, the pyramid and the GPU upload see a new source. A non-finite tile on the GPU
discards the attempt, which reruns on the CPU under the CPU's key with every job
queued behind it, and the GPU is not used again in the session. A request carries the
file's identity when its plain image was decoded (`AiBase::get` takes it too), and
Develop's request is keyed by it without reading the file on the UI thread; the
worker reads the file before and after the job, and a request joined to a job of
the same file under another path (a hard link) is checked against its own file as
each result is handed to it: a file changed since, before or during the job, cached
result or not, gets no result, so a photo is never denoised from another file. A result is rejected when the model
changed during the job, and an update for a plain image that is no longer the open
photo's is dropped. A panic in a job's run fails that job; one while handing a result
to a listener fails that listener alone; and if the worker thread dies anyway, the job
it held and every queued one fail, so no Develop request or export waits for it, and
the next request starts a new worker. The Detail panel's switch and Amount are ordinary edits (one
History step each); a result arriving is not one. `app::develop::panels::inspector::ai_denoise` draws
the panel's controls, credit and install offer; the model installs through
`app::develop::model_installer` through `rawmakase-install`, the installer the AI masks extension uses for the selection models; `rawmakase_denoise::pack` says which files it holds, and whether a folder holds them is `rawmakase-pack`'s.

### AI Upscale

AI Upscale ([rendering quality](rendering-quality.md#ai-upscale)) mirrors AI Denoise's architecture with its own crate (`crates/rawmakase-upscale`, `ai_upscale::Service`) and strictly domain-free ONNX inference adapter (`rawmakase-inference::upscale`, running `SPAN_X2` 512×512 → 1024×1024 with 24 px overlap hard-crop streaming). Domain transforms (green-anchored `Metadata` white balance + reversible pedestal-shifted HDR log companding for RAWs, `rendered_from_scene`/`scene_from_rendered` for rendered files) and cycle-free 2× `CameraImage` assembly live in `rawmakase-decode::ai::upscale`. `AiSource` is an enum (`Denoise` / `Upscale`) enforcing mutual exclusion at the engine boundary; `develop::effective_base` primes 1× `auto_ca::prime(plain)` and swaps to the 2× base before `Geometry::new` at every engine entry point. Develop keeps 1× `document.full()` + `ai: Option<AiSource>` on background worker jobs while using `Editor::effective_image_for(recipe)` for UI/viewport geometry and dust-heal lookups, and refuses execution on offline editable previews (`opened_from_copy()`) or photos exceeding `MAX_INPUT_PIXELS` (65 MP) / `MAX_OUTPUT_EDGE` (32,768 px). Results are stored in a streaming 256-row banded `flate2` f16 disk cache (`ai-upscale` / `.aiupscale`) with pre-decode lookup keys and header dimension verification.

## Data flow

The [code map](code-map.md#how-an-operation-moves-through-the-app) follows each
operation step by step; in terms of the crates:

- **Opening a photo.** The Library (`app::library`) decides whether Develop may
  open it (below). Its starting edit is resolved from the catalog's record (`edits::resolve`:
  saved edit, Lightroom edit or raw defaults); the loader opens it through
  `rawmakase-decode` (`photo::open_source`, then the embedded preview, the half-size
  and the full-size decode through the decode cache) and the renderer develops it
  with `rawmakase-engine`.
- **Editing.** Panels edit a local recipe draft committed through
  `Editor::commit_pointer_draft`, and discrete edits or tool gestures enter
  explicitly through `change_edit`, `replace_edit`, `jump_history`,
  `edit_gesture` or `replace_gesture` (`edit_session`), recording one History
  step per discrete edit or gesture and marking the edit for saving. The
  renderer gets the captured recipe and view; autosave writes the edit through
  `catalog::edit_rows` on its own thread.
- **Exporting.** The export job captures each photo's recipe and options, decodes
  with `DecodePolicy::Export`, renders SDR outputs through `develop::ExportBackend`
  (dedicated headless GPU compute with zero-copy `Rgb8`/`Rgb16` readback for
  unwatermarked outputs and deterministic fallback to the CPU `develop::render_export`
  oracle; HDR masters still render on the CPU until GPU HDR export lands), and
  `rawmakase-export` encodes and publishes the file atomically. With AI Denoise on
  it asks the service for the photo's complete AI source first. A batch snapshots
  installed camera profiles per camera and runs several photos at once when the
  computer has the CPUs for it, each on its own background pool, overlapping CPU
  decode and encoding with the queue's shared `ExportBackend` and decoding a photo
  once its estimated memory fits beside the others' within half the computer's
  (`batch::Lanes`); outcomes keep the photos' order.
- **Settings in and out.** XMP and presets enter through `rawmakase-interop`
  (parse, then apply to a recipe, which is validated); exports' XMP and Lightroom
  presets leave through it. A Lightroom catalog is imported by
  `rawmakase-catalog` (`catalog::lightroom`, inside `Db::with_lightroom`); its
  Develop settings are converted by interop's `lr_develop`.
- **Library previews.** Thumbnails come from the files' embedded previews
  (`raw`, `raster`); edited previews are rendered with `develop::render_fitted` on the CPU and
  stored in the catalog's preview cache.

Whether Develop opens a catalog photo has one owner, `app::library::Refusal`:
`Library::develop_from` says what Develop opens it from: its original, or, while
nothing is at the original's path (`edits::Original::is_absent`) and the catalog
records an up-to-date copy whose file is there, its editable preview
([editable previews](editable-previews.md)); otherwise why not (no copy, a copy out
of date, a path that is there but can't be read). Only the loader sets what a
document was opened from, and only a document opened from its copy passes the
identity the catalog recorded for it with its saves (autosave and the flush before
navigating or closing). AI masks, AI Denoise and Fit Camera Look are turned off
for it, with the reason. Export of an offline photo stays refused
(`availability_refusal`). Build and Discard Editable Previews
(`app::library::editable_previews`, a row of `app::work`) write copies on a
background worker and record them on the interface's catalog connection, after
checking the result still applies. `develop_refusal` refuses an offline file, and a JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL whose header
`raster::probe` finds Develop can't edit (`raster::Unsupported`, such as a CMYK
JPEG, an HDR or animated file, or a tiled AVIF), before anything opens it. The probe reads the file, so only work on one
photo uses it (opening it, its dialog, Quick Develop, the context menu,
automation's `open`); export and preview builds over many photos use
`availability_refusal` and meet such a file as that photo's failure; `Refusal::opening` turns the same error, should
opening find it, into the reason the loader reports. Whether the Library shows a photo developed or as its file is
`Library::develops`: a RAW always, any other format once it has an edit, since
its defaults reproduce the file. Preview builds and stored previews follow the
same rule from the photo's edit record.

## Desktop composition

`src/app/mod.rs` owns the `egui` `Editor`, presentation wiring and UI-side lifecycle,
wrapping the headless `rawmakase_app::app::AppCore` (`crates/rawmakase-app/src/app/core.rs`)
for `LibraryCore`, `Document`/`EditSession`, Develop edit entry points, worker event dispatch,
undo/command core, work/shutdown policy table, two-tier `tick(HostState) -> TickSchedule`,
host clock/scheduling and `Wake` routing, close guard, dialog runner, keymap, environment
services, messages state, undo log, foreground activity, chrome/lights/workspace panels,
commands/automation hub, extensions runtime (`Host`), update checker, Lensfun and AI Denoise
model installers, preview/editable preview builders, loader/renderer/reference workers,
preset/look/profile-menu data, community profile downloads, settings transfer state,
gesture leases (`GestureLeases`), and plain CPU-buffer workers while keeping `egui` texture
caches, `LibraryUi`, modal/dialog flows and view state on the `Editor` side. `Editor` fields
stay private to `crate::app`. UI and workflow methods have visibility limited to the app
module, one file per tool, workflow or policy. `EditSession` has no outer frame wrapper: every
mutation enters explicitly through `change_edit`, `replace_edit`, `jump_history`,
`edit_gesture`, `replace_gesture`, `commit_pointer_draft`, or
`ensure_aspect_read` (with keyboard and control-command parameter edits sharing
`develop::ops` free functions over `&mut Recipe`), with gesture leases and tick-driven expiry tracked separately on `AppCore::gestures`
and slider/Before peeks cloned without mutating the session recipe. Each Develop
adjustment panel has its own file in `inspector/panels/`: it edits a local
recipe draft alongside a stack-local `StepName` and returns the actions it can't
carry out itself (Auto, imports, dialogs), which `Editor::controls` commits via
`commit_pointer_draft` and carries out after every panel is drawn. The
[code map](code-map.md#desktop-application) lists them.

The `Editor` takes what photos are opened with (`libraries::Libraries`: the
lens, camera profile and preset libraries, Lensfun's database, Camera Look's
fits and the caches) at startup from `environment`, the one window-free
module that reads the environment's configuration, which the command line
shares. Its workers take the handles they are given from that value, not from
a folder looked up for them. The library's `Context` wraps the same type; the
desktop doesn't use the library ([its users](embedding-plan.md#its-users-in-the-tree)).

`Editor` deliberately remains the coordinator for state shared across panels.
A panel should call the domain API responsible for an operation, rather than
implementing file formats, SQL or pixel processing itself. Thumbnail decoding
belongs to `raw`; library browsing does not call into the preview renderer
(`PreviewRenderer` and its state). Its edited previews use `develop::render_fitted`,
Develop's Fit path on the CPU, keeping nothing between photos.

Some features span several owners; each module's docs describe its part:

- `window_platform::menu` owns the macOS menu objects and queues typed actions, waking the
  UI without reaching editor state (with plain action and key-equivalent data in
  `platform::menu`); `app::shell::native_menu` owns availability and
  revalidates each action before calling the existing editor operations; an item for a
  key map command becomes a press of that command for the frame's key handlers
  (`FrameKeys::choose`). Close and
  Quit keep the normal save guard. `window_platform::titlebar` owns the macOS header's
  drag area and double-click.
- `window_platform::tablet` translates pen motion, tip contact and barrel buttons
  from the Wayland tablet protocol into egui's pointer input. A reader wakes the
  editor for queued tablet events. The editor dispatches them on winit's thread
  and stops the reader before winit closes the display.
- The community camera-profile catalogue: the model's `camera_profiles::catalogue`
  owns the data, its validation, matching and verification and never reaches the
  network; `app::develop::profile_download` owns the request, the task and the offer, and
  `app::develop::panels::inspector::profile_offer` draws it.
- The Metadata panel's map: `app::library::map` owns the view, the tile requests and
  their disk cache, and reaches the network only while Preferences › General's Map is
  on and the panel shows a photo with a place; the editor keeps the setting
  (`session.json`) and hands the Library its source each frame, as the monitor
  profile. Its workers stop at exit as `work::Kind::MapTiles`.
- Shortcuts: see [Commands and keys](#commands-and-keys).
- `app::shell::messages_state` (on `AppCore`) owns what the app says to the user,
  `app::shell::messages` renders the bar, and the running-work line is read each
  frame from the state that owns the work, so nothing starts or ends it by hand.
- `app::preferences::monitor` resolves the Monitor profile into the profile each render job
  captures; `window_platform::display` owns the OS queries. No choice changes the
  renderer's output color space or export profiles.
- An export's color space travels in its `ExportSettings` (export.json), captured
  with the job, never in a recipe, `ExportOptions` or the catalog.
  `ExportSettings::output_space` is the one check of space and format before
  rendering. Only `develop::render_export` makes an `ExportImage` in a space other
  than sRGB, on the CPU. The preview's stages render in their own space
  (`Stages::space`): sRGB, or ProPhoto for an SDR threshold view
  (`PreviewRenderer::set_threshold`), which the GPU presents as the view, or
  whose ProPhoto pixels the renderer turns into the view before they leave it, and
  for the photo's render the histogram and clipping warnings judge in Melissa RGB
  (`Stages::judging`), whose ProPhoto pixels never leave the renderer either. An
  HDR edit's threshold view (`PreviewRenderer::set_threshold_hdr`) instead judges
  the limited HDR master in linear ProPhoto: the GPU presents it directly into the
  viewport's 8-bit texture (`Processor::present_hdr_view`) with no readback, or
  reads back the master (`Processor::master_hdr`, or the CPU master as fallback)
  and turns it into the view before leaving the renderer.
  `render_base` and `render_preview` refuse a space other than their stages'.

## Boundaries to preserve

- Dependencies between top-level modules are listed in
  `scripts/deps-allowed.txt`, and `scripts/deps.py check` (CI and `make check`)
  fails on a new one or on a cycle; add a line only when the new dependency
  points down the intended layering. `scripts/deps-closures.txt` lists what some
  modules must never reach, even through others: the edit session never reaches
  the RAW decoders, the renderer or the app, and the renderer never reaches the app or
  export. The check prints the chain that breaks a rule.
- `scripts/deps-crates.txt` lists the workspace crates each crate must never
  depend on, directly or through others: the model never on file formats, the
  catalog, rendering or decoding; the RAW decoders on no edit; the protocol on no other
  crate, inference on none but the cancellation token and the pinned-file record, the selection models on none but inference and those two,
  and the app never on the selection models or the remote client. `scripts/deps.py check` reads the rules against
  `cargo metadata --no-deps`, so an edge that points up the layering fails
  without a build.
- The model, file formats, catalog and control protocol are crates, so Cargo
  rules out a dependency back on the app. `scripts/crate-closures.sh` (CI and
  `make check`) fails when one of them gains the app, a GPU or GUI crate, or a
  C RAW library or Little CMS binding, and when any workspace crate depends on
  one or a build script links one (`rawmakase-decode` has no build script). The
  only C compiled comes with Rust crates' own sources (the catalog's bundled
  SQLite, ring, Wayland's backend on Linux); HEIC pixels come from the operating
  system's decoders, opened at run time ([dependencies](dependencies.md)).
- **The app crate holds what needs a window; the library's crates take their
  configuration as values.** The crates the library is made of
  ([library plan](embedding-plan.md)) read no environment variable and start
  no program: a folder, a font, the ONNX Runtime's path and the GPU's options
  are given by their caller. `scripts/ambient.py check` (run by
  `scripts/deps.py check`) searches their production code for `std::env`, the
  `directories` crate, wgpu's `from_env` and `with_env`, `Command::new`, the
  ambient data and cache folders (`data_dir()` and the like, and
  `rawmakase_protocol::paths`) and temporary files made with no folder, and
  compares the sites with `scripts/deps-ambient.txt`. The list only shrinks: a
  new site fails, and so does a count the code has dropped below until the
  list is lowered. What remains is listed until the plan moves it to the app's
  startup.
- Every workspace crate that has no unsafe code says so with
  `#![forbid(unsafe_code)]`, binaries too. Unsafe code is where the operating
  system or a decoder needs it (decoding, `rawmakase-fs`, inference, export's
  memory-mapped font, the extension SDK and host, the app), each block with its
  `SAFETY` note.
- Keep `eframe`, `egui`, `winit`, `rfd` and window-bound adapters in the root
  `rawmakase` crate behind its default `egui` feature. The desktop core lives in
  `crates/rawmakase-app` with zero GUI or windowing dependencies, and building
  `rawmakase --no-default-features` compiles the desktop CLI without linking any
  GUI crate. `render` and `render-batch` are `render_command`, `merge-hdr` is
  `merge_command` (and `merge_hdr`, which the Library shares), `merge-pano` is
  `pano_command` and `thumbnail` is `thumbnail` (whose thumbnails the Library
  shares), which `scripts/deps-closures.txt`, `scripts/deps-crates.txt` and
  `scripts/crate-closures.sh` keep free of GUI crates and `app`: what the
  desktop keeps (the session's raw defaults and AI Denoise cache) is read by the
  binary and passed in.
- The catalog owns its connection, and only `catalog::db` sees it (issue #341).
  Catalog code reads through `Reads` and writes inside `Db::write` in portable
  SQL (`sql!`), with values in the catalog's own types, so a second backend
  could be added behind `Db` without touching domain code; a test fails on
  `rusqlite` anywhere else but the preview cache and the check of a Lightroom
  file before import. Lightroom import runs inside `Db::with_lightroom`, the
  only place `SqliteSql` runs; do not expose the connection publicly or put
  Lightroom-specific queries back into general catalog operations. Portable
  SQL stays portable: CI prepares every `sql!` statement on Postgres against
  `schema.postgres.sql` (no Postgres backend ships), so an `INSERT OR`, a
  reserved word or a SQLite-only function fails CI the day it is
  written.
- The app names and reopens a catalog by its `CatalogLocation`, never by a
  path: sessions, autosave, Sync and folder jobs carry it, and behaviour that
  only makes sense for a file (its size, revealing it, the path `session.json`
  keeps) matches on `CatalogLocation::File`.
- Raster masks (`MaskShape::Bitmap`) and AI Remove patches (`RetouchOp::patch`)
  hold only a content ID. The pixels live in
  `model::storage::mask_assets`, a process-wide store that resolves each kind as
  itself (`resolve_coverage`, `resolve_patch`): a generated raster is
  *unsaved* until a catalog write stores it, saved ones are read back through the
  loader the app installs from the open catalog (`Catalog::mask_asset_loader`) and
  can be evicted. Rendering resolves rasters through it and fails, never renders an
  empty mask or a spot without its patch, when one cannot be provided; the retouch
  layer resolves patches for every caller (preview, export, Library previews,
  measurement). `edit_rows` stores a save's unsaved
  rasters in the same transaction as the rows naming them and rejects an edit
  whose references do not exist; rasters are never collected. Every catalog keeps
  them: one of an earlier format is upgraded as it opens (see
  [catalogs](catalogs.md)).
- A photo's edit (its recipe, export options, identity and edit time, spots
  and masks, and History) is written only by `catalog::edit_rows`: a checked
  save or clear, an exact copy for a virtual copy, removal with one, and the
  format upgrade's migration of every stored edit.
- The settings earlier releases chose an engine or operator with, and
  `preset_settings` (a copy of an applied preset's settings nothing read), are
  `model::saved_format::OBSOLETE_SETTINGS`, its one owner. Reading any `Recipe`
  drops them from its unknown settings (and nothing else), so catalog edits,
  History, snapshots, presets, sidecars and the session all migrate on the way
  in; `catalog::format_upgrade` removes them from stored rows when a catalog of
  an earlier format opens, after a backup and in one transaction.
- A catalog stores each camera profile and Lensfun calibration once
  (`recipe_assets`), and its stored recipes, History states and snapshots name
  them by content id. `model::stored_recipe` owns that stored form and only the
  catalog writes it (`edit_rows`, `develop_history`, `snapshots`); the derived
  `Serialize` keeps writing them inline everywhere else. Stored text is read only
  inside `storage::recipe_assets::reading` with the source it came from (the
  catalog's own connection, or the `SharedSource` an `EditRecord` carries to
  another thread), and a reference read with no source fails rather than
  rendering without its profile. Values read are verified against their id before
  they are parsed; the process-wide cache only shares verified values, and the
  upgrade's check reads past it.
- A look's settings as Lightroom writes them (`camera_profiles::look_source`) are
  kept only for writing the look out: the profile library reads them from the
  look file, a catalog stores them as a `recipe_assets` kind of their own, named
  from the stored recipe under `look_source` (releases that predate it keep it as
  an unknown setting), and writers find them by the look's UUID and fingerprint in
  a process-wide registry. Unlike the assets above, that registry is global: it
  only ever decides what is written, never how an edit renders.
- Parsing XMP produces settings, while application validates and resolves a
  recipe. Collection discovery and favorites belong in `presets`. Auto settings in
  XMP are interpreted in `xmp` and measured by the engine through the model's `PhotoMeasures`,
  so a preset's Auto is the app's Auto. A preset applied to a photo (Develop's
  click, a batch on the Library's selection) goes through
  `presets::apply_to_photo`, and the rule that turns on a switched-off panel a
  change edits is `model::edit::turn_on_edited_panel`, applied by Develop's edit
  session and by batch edits alike.
- Validate recipe changes at domain boundaries. Saved format versions and
  migrations are shared by native presets, catalog edits and legacy sidecars. Every saved recipe renders
  with the one engine, and fields it lacks take the recipe defaults, so changes to
  recipe defaults must account for older saved edits.
- Never change an original's contents or a Lightroom source. A photo's file is
  moved, renamed or put in the Trash only by a file operation the user
  invoked (`catalog::file_ops`), confirmed in a dialog except for operations
  already asked for and Lightroom's direct Remove from Catalog (`⌥Delete`) and
  Move to Trash (`⌘⌥⇧Delete`, which still asks when any photo is on a drive
  with no Trash); nothing copies over, replaces or deletes
  one outright without confirmation. A move to another volume copies it, verified, and puts the original in
  the Trash only once the catalog follows the copy. Editable previews
  ([docs/editable-previews.md](editable-previews.md)) are not a user's photos
  but RAWmakase's own derived files in the catalog's copies folder: their
  owner, the catalog's `editable_previews` and the app's Build, Discard
  and removal sweep, deletes them outright, as the preview cache's are. Preserve unsupported source data, legacy sidecars, no-clobber
  publication, ICC/EXIF handling and temporary-file write behavior.
- Rendering math stays in `develop` and `camera_profiles`. Fit previews, regions
  and exports must continue to share the relevant processing paths. What the
  [scene tone stage](scene-tone-stage.md) measures of a photo comes from one
  measurement copy of the full-resolution photo (`Toned::measured`, cached per
  image), never from the region or preview size being rendered; the darkest level
  the default black follows comes from the same copy without red eye corrections
  and spot removal (`Toned::unretouched`, the same copy when there are none).
- AI Denoise keeps the crate direction: `rawmakase-inference` runs the model and
  knows no workspace crate but the cancellation token and the pinned-file record; `rawmakase-decode` packs the mosaic and assembles the
  result without knowing the model and defines `AiBase`; `rawmakase-denoise`
  implements `AiBase` with inference (`ai_denoise::Service`) and owns the queue,
  which files its model pack holds (`pack`) and the cache's use; the app and the command
  line choose the cache's and the model's folders and the runtime's library. **The engine never sees `AiBase`:** it receives a resolved,
  immutable `develop::AiSource` (highlights recovered on its own, equal only to
  itself) inside the captured `Denoise`, from the Develop session
  (`PreviewRenderer::set_ai`) or from export (`render_with_ai`). An export of a
  photo with AI Denoise on gets the complete source or fails that photo with the
  reason; it never renders the plain image in its place, and callers without the
  service pass `AiService::refusing`.
- Keep OS integration in `platform`, and decoding and color management in
  `rawmakase-decode`. Use the existing asset-path policy instead of duplicating environment
  variable handling in feature modules.

## Invariants the code relies on

- Dialog and relink actions are exhaustive enums carrying their target ID, so a
  new menu item cannot silently become another operation through a catch-all
  branch.
- XMP application is a sequence of named profile, basic, white-balance, color,
  curve, grading, effects and geometry stages. Each stage mutates a private
  recipe; unsupported settings and final validation must pass before that recipe
  is returned.
- Bare relative filenames resolve their parent to `.` consistently for JSON
  writes, catalog creation/import, RAW enumeration and image export.
- Saved-recipe migration validates the envelope and recipe object before
  mutation; malformed legacy recipes return errors rather than panicking.
- Export defaults are validated before catalog writes and on restoration.
  An edit the catalog cannot load is protected: it never enters autosave and is
  not replaced. Failed saves remain pending for retry.
- Autosave queues saves in FIFO order on its own thread and catalog connection,
  so a slow disk or network share cannot stall editing or photo navigation.
  Failed saves for departed photos stay retained in memory for retry, reopen or
  flush; explicit barriers (`Editor::flush`, `Editor::flush_by`) drain every
  queued save and retry failed ones before catalog switches, file operations,
  exports, sync, undo or closing.
- File operations change catalog rows only on positive evidence: rows follow a
  file proven at its new path (the same file object, by its exact name in the
  folder's listing), and go only with a Trash receipt and the file gone from
  its path; a file's absence alone authorises nothing. A file leaves its path
  only by an exclusive rename on the same volume (never a link and unlink),
  by the system Trash, which fails closed: a volume without one is refused,
  never deleted from, or by Delete Permanently (#1273), which only photos on
  a drive with no Trash are offered, which the user confirms in a question of
  its own, and which deletes each file only while it is the file planned,
  journalled, its rows going once every file of the photo is gone. To another volume a file is copied (into a hidden
  partial copy, hashed as read, synced, read back, then renamed exclusively),
  the catalog follows only proven copies, and the original goes to the Trash
  only after that, while it is still the file copied and its extras
  (extended attributes, resource forks, alternate data streams) are still
  its copy's; a drive that can't keep them leaves it where it is; the one
  file ever unlinked is a partial copy the run made and never named. Such copies are
  made only between volumes whose file ids stay (local APFS, HFS+, ext,
  XFS, Btrfs or NTFS ones) or FAT and exFAT ones, where a copy is proven by
  its exact name and SHA-256 instead and no file id is journalled (#573);
  and a name held by another file object, or not proven, is never taken for
  a copy gone. A folder moved to another volume is copied whole into one
  hidden folder there, then named by one exclusive rename; its originals go
  to the Trash whole only when the folder holds exactly what was copied, and
  the only folders ever removed are empty ones that copy made. On FAT and
  exFAT both are proven by names, as photos are (#573). A folder put in the
  Trash goes in one Trash call, only while its whole tree is exactly as the
  user was asked about (`file_ops::tree_trash`), and its subtree's rows go
  only with the receipt, the folder gone from its path and, where it can be
  read, the trashed folder proven the one planned. A root folder moved into
  another root moves as a folder does, and leaves the catalog's roots, with
  its locations on every computer, in the transaction that re-keys its
  folders; it is journalled as its own kind (`move_root`), which earlier
  releases fail closed on. A folder moved out of its root beside the
  catalog's roots becomes a root of its own: the root is added and the
  folder's subtree re-keyed into it in the transaction that completes the
  move, journalled as its own kind (`new_root`), which earlier releases fail
  closed on too. A folder merged with the folder of its name
  (`file_ops::merge`) is made only of those steps (folders moved whole,
  photos moved, duplicates and emptied folders put in the Trash), each
  journalled and recovered as it is on its own; its plan is made again under
  the lock, every file compared again, and nothing runs unless that plan is
  the one confirmed. A folder moved beside the roots may be merged with a
  folder of its name there that the catalog has no root for: under the lock
  that folder is added as a root, with nothing in it read or added, and the
  merge planned again into that root, so its steps are a root merge's and no
  journal kind is new; when that plan isn't the one confirmed, or the run
  ends with nothing merged into it, the root is taken out again (a process
  ending in between leaves it, an empty root, as it isn't journalled). A
  duplicate goes to the Trash only when its bytes are proven the file's
  there by SHA-256, while that file is still the one compared, and never
  when it has work in the catalog the Trash would lose.
  Import Photos copies photos into the library as
  `import_copy` items, each file copied as a move to another drive copies it
  and named by an exclusive rename; a copy written whole is never removed, the
  source is never written, and the catalog adds a photo only once every file of
  its item is proven copied; earlier releases fail closed on the kind. Every disk step is journalled, after its folders
  are synced, before the item's next, and recovery decides whatever a crash left from
  the journal and the disk, putting back only what it proves. Items moved or
  renamed within a drive go up to 100 at a time (#692), each step in one
  commit and each folder synced once for all of them, so every item still
  steps, syncs and journals its files one after another. One process at a
  time changes a catalog's files, under an OS lock on a file beside the
  catalog named after its canonical path; catalogs on network volumes or with
  several hard links are refused. Each item's preconditions (its family's
  placement and user-state digests, its folders' resolved paths) are captured
  once in the plan and checked again in the transaction that journals it, the
  one that completes it, and by recovery.
- A community profile download captures its profile, camera metadata and
  destination once and survives navigation. It applies only to the photo it was
  asked for, while that photo is still open (same load), its file still has the
  `storage::Identity` it was opened with (checked when the download starts and at
  completion), it still has the profile it had and no camera-look fit was asked for
  since, as one History step; otherwise the profile is only installed. What applies
  is the installed file read once and verified as the download was. Cancellation
  and publication claim one atomic state ([`app::develop::profile_download`](../src/app/develop/profile_download.rs)).

## Compatibility

The library API is internal: the RAWmakase binary, its examples and its tests are
its only clients, so modules and functions change freely with them and nothing is
kept for outside callers. `src/lib.rs` exports only the modules they use; the rest
(`catalog_session`, `decode`, `demosaic`, `edit_session`, `platform`, `time`)
are `pub(crate)`, and the desktop app exposes only `app::run`, so the
compiler reports what in them nothing uses. The compatibility surface is the saved data: recipe and
preset envelopes are versioned and migrated by `model::saved_format` (written as
version 11, which releases before the one engine refuse, 12 for a recipe naming a
Lensfun lens, which releases before Lensfun refuse, 13 for one with AI Denoise
not at its default, which releases before AI Denoise refuse, 14 for one with HDR
on, or 15 for one holding a generated spot, which releases before generated spots
refuse); a catalog opens at versions 1 to 7 (others are refused, the file left
unchanged), one below 7 is upgraded to it as it opens, after a verified backup and
in one transaction, and its schema only ever gains tables, applied idempotently on
open; see [catalogs](catalogs.md#sqlite-format-versions-1-to-7). A catalog stores
each camera profile and Lensfun calibration once and its recipes name them by
content id; that stored form never leaves the catalog, so presets, sidecars and the
session keep holding them inline. A film negative conversion (`Recipe::negative`) is
written only when on and needs no new version: releases that predate it keep it as an
unknown setting and render the scan unconverted; its black point, added after 0.10.0,
lives in the fields 0.10.0 reads, which refuses a field it doesn't know inside the
conversion ([negative conversion](negative-conversion.md#older-releases)); a
conversion of a scan SilverFast declares linear, measured on its linear decode, is
marked by a copy of it at the recipe's top level (`negative_linear_scan`), which those
releases keep as an unknown setting, and one without the mark is carried from the
earlier decode where it is used (`NegativeConversion::for_photo`). Copy
Settings groups added since
v0.4.10, which reads `session.json`'s `copy_groups` strictly, are saved apart from it
(`copy_ai_denoise`, `copy_ai_upscale`, `copy_hdr`, `copy_negative`). An AI Denoise
or AI Upscale result is never part of the saved data: the recipe names no model, and
results are cached under keys holding the model's SHA-256 and the adapter version.

## Validation

`make check` runs the standard suite (see the [README](../README.md#development)).
Photographic checks and measured results live in the per-stage pages and in dated
[records](records/); see the [documentation index](README.md).

## Commands and keys

`app::shell::commands::registry` lists every command a key runs (`COMMANDS`, the
automation actions first, in their order) and its bindings: one per command and
context, each with its default chords, its variants and how its presses are
matched. A command's id names it to the key map, automation and MIDI.

`app::shell::frame_keys::FrameKeys` is the thin `egui` input adapter and one
reader of the frame's key presses, translating `egui::Key`/`egui::Modifiers` to
plain `keymap::KeyCode`/`Mods` and delegating precedence and conflict
arbitration to `keymap::arbitrate` over `keymap::{Effective, Live, Binding}`. Each
handler keeps its place in the frame and its guards, and takes its bindings'
presses from it; a press runs one command. A chord's modifiers match exactly,
except a command's variants (Shift to go on to the next photo, extend the selection
or feather; Shift and Alt for a Basic step) and Shift and Alt on a punctuation key,
which layouts need to type it. Held modifiers, gestures, text fields, dialogs'
Enter and Escape and other widget-local keys are read where they are used; the
fixed ones a user's chord could collide with are listed in `keymap::rules`.

An enabled extension's `[[command]]`s join as `<extension>/<command>`
(`registry::extension_command`, interned once per process with one binding
that runs everywhere the usual guards allow). The key map's `Effective` holds
them beside the registry's, and everything that looks a command or a binding
up asks it: the keys, the conflicts, Preferences > Shortcuts, the reference
card and `keymap.toml`. A key map entry for one whose extension is off is kept
as unknown and takes effect again when it is turned on. An extension's default
key is not a built-in default, so its clashes are found as a user's are.

The user's key map is `<data dir>/keymap.toml`, owned by `keymap::file::KeymapFile`,
the only reader and writer of the file. It holds only the commands the user
changed, each with its whole list of chords; the others keep this release's
defaults (`keymap::Effective`). The desktop editor reads it at start-up; test
editors use the defaults and never touch the data folder. It is edited in place
with `toml_edit`, so comments, order and entries this release doesn't know survive
a change, and written with `storage::write_atomic`. Each change is applied to the
file as it is then, read again first, so another instance's changes survive; a file
that no longer reads, or a newer release's, is then left alone as at start-up.
A file that doesn't read is
never written but by Reset All, which moves it aside first; a bad entry skips its
command alone. After a failed write the file is read back and what it holds is in
effect: memory never runs chords the file doesn't have. `keymap::rules` refuses
the chords the system or a text field owns, those egui-winit turns into Cut, Copy
or Paste on Windows, a command's variants, plain keys for commands that run while
typing, and the fixed keys' chords.

Precedence is by context level (`rules::level`): a tool's bindings over Develop's,
a Library view's over the Library's, a module's over everywhere. With a user's
chords involved, a press belongs to the highest level among the bindings that can
take it now: their context active and none of their guards (`keymap::Guards`:
typing, a menu open, a focused control, busy, a window over the workspace)
holding, as the editor says while it goes through the frame (`Editor::keys`). A
lower step leaves the press, which is reserved for that one owner and runs
nothing if the owner no longer runs in the frame. Two commands on that level that
share it conflict (`keymap::conflicts`), whatever their step: a press of it runs
neither, nor anything below, and the message line names both. On the number row a
binding of the digit comes before one of the symbol the key types. A user's chord
is matched as its binding's own chords are, except that a digit goes by its place.
The defaults have no conflicts on any platform; their explicit order in the code
stays as it was, and a tool takes away a rating or Reject key only on the keys it
has itself.

Preferences > Shortcuts (`app::preferences::shortcuts`) edits the key map through
`KeymapFile`, and while it waits for a key no binding sees a press. The reference
card (`app::shell::shortcuts`) and the macOS menu (`app::shell::native_menu`) show
the chords in effect; `platform::menu` takes only plain key-equivalent data. A menu
item shows a Cmd chord that every binding of its command has and that no other
binding shares. On the key it had before the key map
(`platform::menu::Action::native_key_equivalent`: Cmd+, Cmd+Shift+E, Cmd+/) it
keeps the availability it had then, so Export… still works while typing; on a key
the user gave it, it is enabled only while one of those bindings could take it
(`Live::runs`). The dispatcher skips a chord only while the installed menu's item
that holds it is enabled, so a press runs once. The items with fixed keys (`platform::menu::Action::fixed_key_equivalent`)
are reserved in `keymap::rules` on every platform's check.

The key map file is new: older releases don't read it, and `session.json` is
unchanged. Automation and MIDI keep their names and output; a command with no
default key that the user gives one runs as automation runs it.

## Live application control

`app::shell::commands` defines transport-independent application operations, target
checks, parameter units and explicit results. `Editor` executes each mutation
inside its generation-bound edit transaction, then answers that request.
`app::shell::automation` owns the input queue and the control socket, whose
adapter authenticates, bounds and expires requests, each with a separate reply
channel. Control devices are an extension's: MIDI is the bundled extension
`rawmakase.midi` (`extensions/midi`, the `rawmakase-midi` crate and program,
built with the SDK alone and midir on macOS and Windows). Its program finds
and connects each device, and translates its input (held modifiers, encoder
formats, its mapping) into named device operations without the editor:
adjust a parameter by ticks, an absolute 0–127 value, photo-dial ticks with
their detent, and an action spec with `advance`. Adapters never write catalog
edits or render pixels themselves.

A program's devices report their connections with `adapter.device`, which the
session's reader thread applies to the program start's device table
(`app::extensions::Devices`) through the host crate's `Lifecycle` hook,
outside the bounded operation queue; a full queue refuses an operation with
`channel_full` without holding up the reader. `adapter.operate` reaches
`Editor::device_operations`, which runs each operation only while the table
says its connection epoch is the device's current one, read just before it
runs, as a gesture of `Source::Device` with the program start's number the
host issued. `Editor::device_operate` applies each with the semantics every
device shares: adjustments follow the active mask, the photo dial does nothing
in the Library grid (checked before the detent state, which the core keeps per
device source), Auto Advance joins metadata actions, and absolute values span
the parameter's range. A disconnection, the program's end or crash and
disabling the extension end that device's gesture (checked after each poll of
the host). The socket's legacy `cc` and `note` commands go through a core
compatibility adapter of their own (`automation/legacy.rs`), with a frozen copy
of the Loupedeck+ table and their own held modifiers and photo dial,
independent of the MIDI extension (default D3).
Headless test editors do not start listeners or touch connection/configuration
files; only desktop initialization starts them.

External parameter commands default to global scope. A device may resolve the
active mask; explicit mask commands require generation and revision guards because
recipe masks have no persistent IDs. Output jobs capture the photo and recipe
revision and call `export::job`; successful queueing is distinct from published
output. The protocol and CLI are documented in [External control](automation.md).

The workspace's `crates/rawmakase-protocol` holds what the app and its clients
agree on: the protocol version, the `control.json` endpoint and the
data-directory policy. `tools/rawmakase-ctl` is the client library and the
standalone binary; the built-in `rawmakase control` subcommand and the MCP
program depend on it rather than including its source. None of these crates
depends on the app, so the client builds without GUI, GPU or native libraries. The CLI
performs transport and polling only, without creating an Editor or GUI context.

MCP is the bundled extension `rawmakase.mcp` ([extensions](extensions/overview.md#bundled-extensions)):
a stdio adapter built with the official Rust MCP SDK, in `extensions/mcp` (the
`rawmakase-mcp` crate and program), with one externally launched control
adapter. `rawmakase mcp`, the command clients are configured with, is a
launcher: through `rawmakase_extensions::external` it reads `extensions.json`,
fails when the extension is disabled, and otherwise runs the program found
beside the app with the same standard streams and arguments (`exec` on Linux
and macOS; on Windows in a kill-on-close job, propagating its exit code). The
program shares connection discovery and request/reply validation with the
command-line client, and sends the same guarded commands through the local
socket, each naming its adapter (`"adapter":"rawmakase.mcp/mcp"`).
`Editor::control_commands` refuses a request naming an adapter that isn't an
enabled adapter of an enabled extension (`Host::adapter_enabled`) with
`adapter_disabled`, when it runs and again when a parked `wait` is answered, so
disabling the extension stops a server already running. It owns tool
schemas and temporary preview images, but no recipe state or editing logic.
Point-curve validation, history, auto adjustment and target checks remain in the
application command layer. MCP errors retain application error codes; output
jobs retain their captured edit revision. See [MCP](mcp.md) for setup and tools.

### Automation boundaries

Application commands return typed state snapshots and results; the socket adapter
encodes them as protocol JSON. A single action-name table supports parsing,
discovery and device mapping serialization. Gesture ownership belongs to the
application command layer, with separate device and socket scopes: a device's
gestures belong to `Source::Device`, its program start, device and connection
epoch, so another device, a reconnection or a restarted program never
continues one.

The automation owner manages the bounded queue and local socket independently
of MIDI. Each MIDI device owns its mapping and connection state in the MIDI
extension's program, using its profiles. Keys run commands through the registry ([Commands and
keys](#commands-and-keys)); further work can share parameter descriptors with all
editing panels.
The protocol crate can also hold the request types, so MCP schemas reuse
them instead of declaring their own. These follow-ups do not require a new editing engine or MIDI-specific commands.

## Camera white-balance calibration

Calibration facts stay in the model: DNG metadata or exact camera table rows
combined with the per-file white-balance presets the RAW decoders (`rawmakase-raw`) read.
Camera profiles apply them after signature matching. XMP carries Temperature
and Tint; it does not implement calibration rules.
See [camera parity](camera-parity.md) for the offline Adobe audit and references.
