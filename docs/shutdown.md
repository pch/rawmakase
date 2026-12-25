# Shutdown contract

What each long-lived worker thread may block on, how it is told to stop, and whether
the UI thread may wait for it when RAWmakase quits. Code that adds a worker, or
changes what one waits on, updates its row here.

## Rules

1. **Signal, then close, then join.** At exit the UI thread first sets every
   cancel and stop flag. It then drops the channel ends the workers wait on, and
   only then joins the workers listed as joinable below, with a deadline. GPU
   resources go last: the preview renderer is joined before eframe drops the
   painter and device.
2. **Join only what is bounded and needs nothing from the UI thread.** A worker is
   joinable when, once signalled, it finishes within its current job and never
   waits for a reply from the UI thread. Everything else stays detached, keeps a
   stop signal it checks, and has a comment saying why it is not joined.
3. **No blanket join in `Drop`.** Dropping a handle signals; joining is a decision
   made in one exit hook, in the order above. The Wayland tablet reader borrows
   the display and must also stop and join if unwinding bypasses that hook.
4. **Never hold a bounded receiver while joining its sender.** A worker blocked in
   `send` on a full channel never sees its stop signal.
5. **The exit hook runs on every exit path, but cannot refuse one.** On macOS,
   quitting from the Dock or by logging out with nothing pending closes the window
   without a close request, so eframe calls `App::on_exit` but never the close
   guard, and the process ends right after it. `on_exit` therefore saves what it
   can: the edit and the autosave in flight. Pending work is kept from that path
   before it starts; see Quit on macOS below.
6. **One deadline bounds quitting.** The loaders, previews, exports and output
   jobs read photo files, and the catalog may be on a network share, so a stalled
   read or write can outlast any job. Saving the edit and joining the workers share
   one deadline: a save still running when it passes is abandoned, and a worker
   still running is left detached to end with the process.

## Workers

"Stop" is the signal the worker checks; "Join" is what the exit hook may do.

Each worker the exit hook waits for under its shared deadline keeps its `JoinHandle`, and hands it over as a
`task::Stopping` when asked to stop. AI Denoise's service, shared with the command
line, hands back its `JoinHandle` itself, and the app wraps it.

Workers that read or decode photos behind the user's back start from
`raw::spawn_background` or `raw::background_pool` (`crates/rawmakase-decode`):
their threads run at a lower scheduling priority (Linux and Windows), and parallel
work they start runs on a pool of two background threads, never the shared pool.
Exports run each photo on a pool of the batch's own at the same priority, several
photos at once on a computer with enough logical CPUs. A photo starts decoding
once its estimated memory fits beside the others' within half the computer's
(`export::batch::Lanes`); a JPEG, PNG or TIFF is read whole before that.
The Library's edited previews use a wider pool while the Library is in front
with nothing else rendering (up to four renders on every core but one, one per
4 GB of memory; see
`previews::Pace`), and drop back to one render on two threads, cancelling the
wider renders under way, when it is not. While visible embedded thumbnails are
pending, Library edited-preview renders wait (still serving local cache hits)
and in-flight off-screen `ahead` renders are cancelled; photos on non-local
mounts skip off-screen `ahead` renders and run at most one render at a time on
the two-thread background pool. Its thumbnail workers (two to four, by
core count) run at normal priority, as the one worker before them did, so the
grid fills first.
That pool belongs to the worker: dropping it, when the worker's work returns, lets
its threads end on their own; nothing joins them, so a pool never blocks the thread
that drops it.

Build Editable Previews takes every core but one at the same pace, one photo at
a time, on a background pool of its own beside its two-thread one; a photo
under way when the pace drops finishes on the wider pool. The worker drops both
pools as it ends, and nothing joins their threads.

| Worker | Where | Blocks on | Stop | Join |
| --- | --- | --- | --- | --- |
| Develop loader, with its full-size loader and prefetcher | `app/worker/loader.rs` | A job; file I/O, RAW decodes and JPEG, PNG or TIFF decodes (cancellable between rows); decode cache reads and writes | All three `Latest`s stopped, between jobs; the load `Task`'s cancel within one; `NeighbourPrefetch::cancel` for a prefetch, whether it still waits for the open photo's first full-size render or is decoding | Yes, all three, after cancelling the load and the prefetch |
| Preview renderer | `app/worker/renderer.rs` | A job; CPU and GPU renders, up to 10 s per GPU submission | `Latest` stopped; the After and Before render `Task`s | Yes, before the painter and device are dropped |
| Vectorscope, the edit's and the Reference View photo's | `app/develop/vectorscope.rs` | A job: measuring a preview frame (with a mask's weights over it) in a few milliseconds; for the Reference View photo, or an HDR edit's range mask, a CPU render of the photo reduced to 1024 pixels | Both `Latest`s stopped, between jobs; the photo's cancel, set when the scope stops showing or another photo is asked for, between render stages. A cancelled job publishes nothing | Yes, both |
| Reference View loader | `app/worker/reference.rs` | A job; file I/O and decodes | `Latest` stopped; the reference `Task` | Yes |
| Autosave | `app/develop/autosave.rs` | The FIFO job channel; original-file identity checks and SQLite commits | Its job sender dropped | Yes, after the bounded flush at exit drains queued/failed saves and drops the job sender, which lets saves in flight finish |
| Session writer | `app/preferences/session.rs` (`SessionState`, thread `session-save`, spawned lazily on the first deferred write) | Its condvar (400 ms debounce window) and one atomic write + fsync (`storage::atomic_json`) of `session.json` at a time | `SessionState::close` at exit (flushes any pending debounced snapshot immediately without waiting for debounce, then exits); `Drop` signals stop without flushing or joining | Yes, under the shared exit deadline, after `remember_place` and `remember_zoom_level`, before `mark_clean_exit` |
| XMP sidecar writer | `app/library/sidecar_writer.rs` (`SidecarWriter`, thread `sidecar-writer` on `raw::spawn_background`) | Its command channel (with 400 ms auto-flush debounce); one file at a time: acquiring `file_ops::OperationLock`, one SQLite snapshot, reading/merging/staging/fsyncing/renaming one sidecar, and one CAS delete from `sidecar_pending` | Its stop flag (and manual batch cancel flag), checked between files, plus `PauseGate` paused and its command sender dropped; `Drop` only signals and never joins | Yes, under the shared exit deadline (`work::Kind::SidecarWrite`). The close guard waits only for an explicit manual Save Metadata to Files batch (with Cancel); unwritten automatic rows stay persisted in `sidecar_pending` for the next open |
| Export queue | `export/queue.rs` | A batch: decodes, renders (sharing one headless `develop::ExportBackend` across all lanes and with Preview builds, one render at a time, a lane waiting for a build's render seeing its cancel as soon as it has the GPU; checked for cancel between GPU pyramid stages, channels, and bands, and in 2 ms poll slices up to a 5 s per-submission deadline, with reusable GPU buffers released when the queue drains to idle; a device turned off after a loss, a stall, a driver error or a panic is dropped on a detached `export-gpu-drop` thread, never joined) and file writes, on lanes the queue's thread joins (several photos at once on a computer with nine or more logical CPUs, each lane on its own background pool); a lane waits for memory for its next photo at most 50 ms past a cancel | `closed`, between batches; the running batch's cancel, between photos, stages, and GPU submissions | Yes, after cancelling the running batch |
| Preview builds | `app/library/preview_build_worker.rs` | A queue of photos: decodes, renders through the export queue's `develop::ExportBackend` (on the GPU when it takes the edit, waiting for an export's GPU render first and seeing its cancel as soon as it has the GPU; its working GPU buffers released when the queue drains) and SQLite writes. While idle it returns space in steps of about 25 ms, pausing as long after each. A wait for the SQLite write lock can take up to 5 s per operation and is not interrupted by cancellation. At exit it closes its cache connection without folding the WAL into the file (`PreviewCache::close_at_exit`), which as the last connection took up to 1.65 s on a busy Windows runner; the next connection reads the WAL | `closed`, between photos and between those writes; the running build's cancel, inside the decode and render | Yes, after cancelling |
| Editable preview builds | `app/library/editable_previews.rs` | A queue of photos: one identity read and one build of a copy each (a full-size decode and a DNG write), on two background threads, or every core but one at full pace, each photo on the pool of the pace it starts at; no catalog connection (the interface records each result) | `closed`, between photos; the running build's cancel, inside the build (between stages, within highlight recovery and per tile) | Yes, after cancelling: what it wrote is dropped, and the original is still there to build from again |
| Command output jobs | `app/shell/commands/output.rs` | One export or preview job | Each job's cancel, between stages | Yes, after cancelling; the close guard waits for them |
| Control socket listener | `app/shell/automation/socket.rs` | A blocking `accept`; then its connections, which it joins | The stop flag, seen after a wake-up connection | Yes, under the deadline: if the wake-up connection fails, `accept` never returns |
| Control socket connections | `app/shell/automation/socket.rs` | A 5 s read; **a wait for the UI thread's reply: 3 s, or up to 8 s for a `wait` command**; a 5 s write | The stop flag; the request queue's receiver dropped, which answers the wait at once | Through the listener, after the request queue's receiver is dropped |
| Library thumbnails | `app/library/previews/thumbnails.rs` | A dispatcher (`thumbnail-dispatch`) feeding two to four `thumbnail` workers side by side (scoped threads) over a bounded condvar queue, each with its own preview cache connection: file reads, cache reads and writes (SQLite busy timeout 5 s), best-effort `last_used` flushes when idle and on drop; **a send on a result channel bounded at 24** | Its channels dropped; the thread joined returns once every worker has | Yes, after dropping the result receiver |
| Preset thumbnails | `app/presets/thumbnails.rs` | A job: one batch of tiles, each a preset applied (its Auto measured on the decoded photo, uncancellably, on this thread) and rendered on two background-priority threads | `Latest` stopped; the batch's cancel, between tiles and inside a render. A cancelled tile reports nothing | Yes, under the deadline |
| Stored preview readers (opening, neighbour) | `app/develop/stand_in.rs` | A job; one preview cache read and JPEG decode (dropping the connection flushes any remaining buffered `last_used` touches, best effort, bounded by SQLite's 250 ms busy timeout) | Both `Latest`s stopped, between jobs | Yes, both |
| Library edited previews | `app/library/previews/edits.rs` | A queue of renders, one or several under way on its pools; the preview cache's lock during reads and writes, including best-effort `last_used` flushes when idle and on drop (SQLite busy timeout 5 s) | Its queue closed (`EditQueue::close`, or dropped), which cancels every render under way and drains queued cache invalidations; the worker returns once they have stopped | Yes, after closing |
| Edited-preview locality probes | `app/library/previews/edits.rs` (`probe_locality`, thread `edit-locality`, at most one per mount key) | One filesystem locality check (`statfs` / `GetDriveTypeW`), possibly on a stalled network share | Checks `state.closed` before recording any result | No: it can hang on a stalled mount |
| Library screen previews | `app/library/screen.rs` | A job; renders | `ScreenPreviews` closed, which cancels the renders under way | Yes, after closing |
| Library background readers | `catalog_session/background.rs` | File reads in batches, possibly on a network share; automatic backfill (`capture_times`, `photo_info`, `import_stacks`) pauses on a condvar while foreground loads, exports, builds, or visible Library previews run, processes local files first, skips unmounted remote shares, serializes remote reads, and yields 25 ms between consecutive remote files | The reader's cancel, checked per photo and waking paused/yielding waits immediately via the shared condvar (`stop_backfill` replaces the control gate so a stalled share cannot wedge a new generation) | No: a stalled share can hang a read |
| Smart collections | `catalog_session/smart.rs` (`start`, on `raw::spawn_background`'s two background threads) | One evaluation on a read-only catalog connection of its own: either a full scan of every photo's rule inputs (unordered `rule_photos`, `folder_paths`, collections, keywords, texts, photo info, and edit times and edit facts when a rule asks) followed by matching every photo, or an incremental per-photo indexed lookup for rating/flag/label changes once a baseline for the current clock (day and week start) is ready | Its cancel flag and `ReadInterrupt` (`sqlite3_interrupt` + cancellable SQLite `busy_handler` + SQLite `progress_handler` every 1,000 VM opcodes + periodic row-loop and post-query checks), raised before any UI-thread `CatalogSession` write, when the revision or clock is superseded, and when its job is dropped (another catalog opened, quitting). At most one runs: a superseded one is waited for before the next starts | No: a one-shot job, detached; it writes nothing, and active SQLite queries and lock waits abort promptly on cancel. It sends at most one result, which a session for another revision or catalog drops |
| Synchronize Folder scan | `app/catalog/folder_sync.rs` | Opening a read-only SQLite connection (`busy_timeout` 5 s) to read scan inputs (followed by location `canonicalize` after the snapshot closes, plus target `canonicalize` for Find on Disk), listing folders and hashing files possibly on a network share, and a second read-only SQLite snapshot to seal each acted-on family's digest and summary | Its cancel flag, between preparation queries, between location canonicalizations, before Find on Disk's `canonicalize`, between files and hash chunks, between sealed families, and before returning or delivering a plan | Yes, under the deadline: a stalled filesystem read or in-flight SQLite statement / `busy_timeout` wait can't be interrupted |
| Checksum reader | `catalog_session/checksums.rs` | Reading one file in 1 MiB chunks, possibly on a network share; interruptible rate-limit sleeps; condvar waits while paused (user toggle or foreground loads/exports/builds/visible Library previews) or while remote header backfill runs; skips startup `stat` re-checks on remote masters with stored checksums, skips unmounted remote shares, and yields 25 ms between remote files | The reader's cancel, between files/chunks and waking paused/yielding/rate-limit waits immediately via the shared condvar | No: a stalled share can hang a read |
| Volume probe | `app/library/volumes_core.rs` (`Volumes::check`, thread `volume-probe`) | Each due root's mount (`statfs`, the volume's name, mountinfo or `GetVolumePathNameW` and the serial number), whether each due drive is mounted, locality (`rawmakase_fs::volume_facts`), and free space (local/removable drives every 3 s; network mounts every 30 s with free space every 5 min or on reconnect); writing `drives.json` | None (one check per thread) | No: it can hang on a stalled mount |
| Memory release | `platform/memory.rs` (`Release::poll`, thread `memory-release`) | 128 large allocations, never written, and their frees, which push the freed blocks the allocator kept back to the system (macOS), or `malloc_trim(0)` (Linux with glibc); no thread elsewhere | None: the call ends on its own and holds nothing | No: nothing waits for it, and it ends with the process |
| Selection thread | `app/develop/tools/subject_mask/worker.rs` | The pixel work either side of a mask generator's request (`app/extensions/mask_generator`), Select Subject's, Sky's and Background's included: the input rendered into shared memory, and the coverage copied out and kept as a raster. The request itself, and the models, wait in the extension's program (the AI masks extension's for Subject, Sky and Background, which runs them there or on the remote worker), not here | Its job's cancel flag, raised at exit; its mailbox dropped. The request in flight is cancelled with the extensions' requests (step 2.1) | Yes, under the deadline |
| AI Remove thread | `app/develop/tools/subject_mask/worker.rs` (its own `Worker`, `ai-remove`) | The pixel work either side of an AI Remove request (`app/extensions/retouch_generator`): the region and its coverage rendered through the captured rendition into shared memory, and the result copied out, inverted and kept as a patch. The request waits in the extension's program (and its service), not here | Its job's cancel flag, raised at exit; its mailbox dropped. The request in flight is cancelled with the extensions' requests (step 2.1) | Yes, under the deadline |
| Credentials thread | `app/extensions/secrets.rs` | Opening the system's credential store (a D-Bus session on Linux), and reading and writing extensions' secret settings in it, which may wait for the user to unlock it | Its mailboxes dropped (step 2.3, with the extensions' programs); a call blocked in the store is not interrupted. A first key is recorded in `extensions.json` before it is written, so one the store keeps after its answer was cut off is found at the next start | Yes, under the deadline; a store still waiting then is left to the exit |
| AI Denoise model install | `app/develop/model_installer.rs` (the files are `rawmakase-denoise`'s `pack.rs`, the work `rawmakase-install`'s; it stops with AI Denoise) | One thread for the pack (AI Denoise's model with its `LICENSE`, `NOTICE` and model card). Subject's and Sky's are installed by the AI masks extension's program, in its `mask.setup` request, and stop with it. HTTP for its files, as requests resuming where the file stopped (connect 20 s, 30 s per response, 60 s for each body in total, 2 min each request) and file writes, in 256 KB chunks | Its cancel flag, between chunks and requests, and while waiting for another window's install | Yes, under the deadline; a partial download is kept for the next install to resume, under the folder's install lock |
| AI Film Dust model install and detection | `app/develop/model_installer.rs` (the `Installer` AI Denoise's pack uses, thread `model-install`; the files are `rawmakase-dust`'s `pack.rs`) and `src/app/develop/tools/film_dust.rs` (thread `film-dust-detect`, kept by `Installer::track`; both stop with `Kind::AiDenoise`) | Model download/removal through `rawmakase-install` (same HTTP timeouts as AI Denoise's pack), or one local tiled ONNX detection run through `rawmakase-dust` and `rawmakase-inference` | Install cancel flag between chunks/requests; detection `Task` cancel flag (set in exit step 2.1, on Cancel, photo change, or model removal) checked between tiles, inside ONNX Runtime calls, between the contrast filter's blocks, and before the result is handed over | Yes, under the shared exit deadline, so ONNX Runtime is never torn down under a running call. `Installer::remove` joins the tracked detection threads on its own thread before it deletes the pack folder; that thread is kept and waited for at exit in their place |
| AI Denoise | `crates/rawmakase-denoise/src/lib.rs` (`Service`, thread `ai-denoise`) | Its queue (a condition variable); one job at a time: opening and packing the RAW (a full decode for X-Trans), ONNX Runtime tile runs (about 0.3 s each on an M1 Pro's CPU, with the default thread count less two) or, when the user chose it on Apple Silicon, Core ML's on the Neural Engine (loading its model, made from the ONNX model and compiled the first time, waits at most 60 s and can't be cancelled; a load given up keeps its own thread; removing the model waits 5 s for the worker, so a first load still running then may write its `neural-engine` folder again after the model is removed, which a later install takes over), and writing its cache entry (150–370 MB). Export waiters block on the queue in 100 ms waits, checking their own cancel and the stop flag | The stop flag, between jobs; the running job's cancel, between tiles and inside a run (ONNX Runtime terminates it); queued jobs dropped. A waiting export fails at once | Yes, under the deadline; the thread owns its ONNX session, never unloaded under a running call; removing the model cancels the running job and has the worker drop its sessions between jobs, waited for up to 5 s off the UI thread. A cancel stores nothing. `render` and `render-batch` stop the library's `AiDenoise` (and a developer output its own service) with `stop_within`, waiting at most 3 s once their exports are written; the library's handle, dropped, signals the worker and waits for nothing |
| The Loupe's AI Denoise loader | `app/develop/ai_denoise.rs` (`cached_loader`) | A job; reading one finished result from the AI Denoise cache (150–370 MB), assembling it over the photo's full-size image and recovering its highlights. It never runs the model | `Latest` stopped, between jobs; the photo's load cancel, set when the photo is left or another load replaces it, between the cache read, the assembly and the recovery | Yes |
| AI Upscale model install | `app/develop/model_installer.rs` (`UPSCALE`, files in `rawmakase-upscale`'s `pack.rs`, work in `rawmakase-install`; stops with `Kind::AiUpscale`) | One thread for the `span-x2-ch48` model pack (`model_x2.onnx`, `LICENSE`, `NOTICE`, `MODEL_CARD.md`): resumable HTTPS downloads (same timeouts as AI Denoise's pack) and 256 KB file writes, or pack removal after calling `Service::unload` | Its cancel flag between chunks/requests and while waiting for another window's install lock | Yes, under the deadline; partial downloads resume cleanly |
| AI Upscale | `crates/rawmakase-upscale/src/lib.rs` (`Service`, thread `rawmakase-ai-upscale`, stops with `Kind::AiUpscale`) | Its queue (a condition variable); one job at a time: verifying file identity, reading or writing a 256-row banded `flate2` f16 cache entry in `ai-upscale/`, and running 512×512 → 1024×1024 (`overlap = 24`) ONNX Runtime tiles on CoreML (with automatic session-wide CPU fallback on load failure or non-finite output) or CPU. Blocking export/CLI waiters poll in 25 ms condvar waits | The stop flag between jobs; the active job's cancel flag (set by `stop`, `unload`, or when all waiters withdraw) checked between tiles and inside ONNX Runtime calls; queued jobs fail with `Cancelled` on `stop`. File identity is re-checked before caching | Yes, under the deadline; the worker owns the ONNX session; `unload()` cancels the active tile and waits up to 5 s off the UI thread before removing files; `stop_within` holds the thread guard across its bounded poll; `Drop` on `rawmakase_core::AiUpscale` signals `stop()` without joining |
| The Loupe's AI Upscale loader | `crates/rawmakase-app/src/app/develop/ai_upscale_state.rs` (`cached_loader`, stops with `Kind::AiUpscaleLoupe`) | A job; reading one finished 2× entry from `ai-upscale/` and assembling the cycle-free 2× `CameraImage` over the photo's full-size image. Never runs ONNX inference | `Latest` stopped between jobs; the photo's load cancel flag set when the photo is left or superseded | Yes, under the deadline |
| Lensfun profiles | `app/develop/lensfun.rs` (the work is `rawmakase-install`'s `lensfun.rs`) | One job: `versions.json` and the archive over HTTPS (connect 20 s, 30 s per response, 60 s for the body, 2 min each request), unpacking and checking it in memory, writing one version folder and the manifest; or removing the folder; or waiting for another instance's install lock (at most 5 min) | Its cancel flag, between download chunks, archive entries and files written, before the version folder is renamed and before the manifest is written, and while waiting for the lock | Yes, under the deadline; a cancel before the manifest leaves the version in use, and a crash leaves a staging folder the next install removes |
| Camera-profile download | `app/develop/profile_download.rs` | One HTTPS request (connect 10 s, response 15 s, body 20 s, total 30 s), bounded reads and atomic profile import | Cancel claims the task before publication; checked between reads and before import. An install already publishing finishes atomically | No: a one-shot task stays detached; network waits are bounded, staging files are temporary and the library importer never clobbers an existing file. Dropping its task signals cancellation; a panic reports failure through the normal task wrapper |
| Manage Profiles change | `app/presets/profile_manager.rs` (the work is `camera_profiles::manage`) | One change to the profile library (renaming a look, moving looks to a group, moving files to the Trash), then listing the library | None: it is short and local, one at a time | No: a one-shot task stays detached. Each look file is written whole (`write_atomic`) and each Trash move is one system call, so quitting mid-change leaves every file as it was or as changed. It reports back on every path, a panic included (a listing that panics again reports an empty one), so its busy state, which holds imports and downloads, always clears |
| Auto Sync batch | `app/develop/auto_sync.rs` (the work is `library::sync::synchronize`) | One batch of steps of the open photo for the other selected photos: their catalog edit records loaded first, then targets prepared in parallel on up to 8 scoped threads joined before saving (serially for measuring Autos): file identities, skipping headers and profiles when a saved edit and the changed groups don't need them, else a RAW or rendered file's header (`photo::source_metadata`), with full-file opens, Upright decodes and uncached `Absent` Camera Look fits serialized one at a time under `decode_gate`, then one SQLite write transaction | None of its own (manual batches take `BatchProgress::cancel` between targets, upon acquiring `decode_gate`, inside decodes/fits and before saving): the exit sequence drops the steps not written yet, so no new batch starts. The close guard waits for them, with Close anyway, which drops them and leaves the batch writing to finish alone | Yes, under the deadline; all scoped worker threads join before saving, and its transaction completes or the process ending rolls it back |
| Extension proposal | `app/extensions/targets.rs` (the work is `library::sync::apply_proposal`) | One proposal of up to 200 photos not open in Develop, possibly on a network share: their catalog fingerprints and file identities (the first 64 KB of each), a RAW's header or a rendered file's decode, a Camera Look fit or a full decode only for a photo that needs one, then one SQLite write transaction | Its batch cancel: the batch window's Cancel, and set by the extension host whenever the command it belongs to stops being admitted (answered, cancelled, past its deadline, the extension disabled, its program gone, quitting's step 2.1). Taken between photos, inside decodes and fits, and inside the write transaction: before the write, every photo is left unchanged; once the write has begun it completes or fails as a whole and stands, with its Undo | No: a one-shot job, detached, as batch edits are. A stalled read can't be interrupted, and once its cancel is set it writes nothing, so quitting has nothing to wait for. The close guard waits for it as for any batch edit, and its command's deadline (30 s) cancels it. It reports back on every path, a panic included, which ends the batch and answers the program |
| Extension read | `app/extensions/targets.rs` (`Reading::finish`; the settings are `library::sync::starting_recipe`) | A read of up to 200 photos not open in Develop, for a program's `read.*` or a command's target, possibly on a network share: per photo its catalog fingerprint and file identity (the first 64 KB), its edit record and, unless it has a saved edit, a RAW's header or a rendered file's decode and a Camera Look fit | Its cancel flag, set when the program's session ends (disabled, uninstalled, crashed, quitting's step 2.1), when the program cancels its read, or when the command whose target it reads is stopped. Taken between photos and inside decodes and fits | No: a one-shot job, detached. It writes nothing, and a stalled read can't be interrupted. It reports back on every path, a panic included; a report whose asker is gone, or whose catalog was closed or read again, is dropped or refused |
| Availability check | `app/library/availability.rs` | Bounded dedicated directory-listing threads (`availability-scan`: up to 4 on local volumes, 1 sequential worker on network/non-local volumes, never the global Rayon pool) streaming per-folder results; automatic scans check local folders and visible priority folders (deferring unvisited remote folders until visited or checked by Find Missing Photos), while all remote scans pause during foreground photo loads or pending visible thumbnails and yield 25 ms between directories | Its cancel flag and pause gate's condvar, set when a newer scan starts or `Availability` is dropped (catalog closed, quitting), waking paused/yielding waits at once and checked between and within directories | No: a stalled share can hang `read_dir` |
| Develop refusal probe | `app/library/refusal.rs` (`RefusalProbe`, thread `refusal-probe`, lazily spawned) | Single-slot coalescing mailbox probing non-RAW image headers (`raster::probe`) and offline editable-preview usability (`Original::is_absent`, copy file check) off the UI thread | Its `stopped` flag and condvar, signalled on `Drop` (catalog closed, quitting); pending probes never run and superseded revisions are dropped | No: a stalled share can hang `open`/`read`/`stat` |
| Update checker | `app/shell/updates.rs` | Up to an hour between checks; a check or download of up to 15 min | Its request sender dropped, between requests | No: a download has no cancel |
| Installation probe | `diagnostics.rs` | `updates::installation()`, which can run the package manager | None; the system probe stops waiting for it after 10 s and reports it unavailable | No |
| GVFS bridge reaper (Linux) | `platform/network.rs` | The bridge process, which outlives the app | None | Never |
| Merge to HDR | `app/merge_hdr/mod.rs` (the work is `rawmakase_hdr_merge::merge` and `merge_hdr::publish`) | One merge: reading its photos (possibly on a network share), decoding each full size, aligning, deghosting and merging them (seconds to minutes, 1.5–3.2 GB for three 24 MP frames), then writing the DNG beside the active photo through a staging file | Its cancel flag: Cancel in the top bar, Cancel it and close, quitting's step 2.1 and step 3. Taken between frames, within each pass over the pixels and while the DNG is written; a merge cancelled before its file is renamed into place publishes nothing and removes the staging file | Yes, under the deadline: a stalled read can't be interrupted. The close guard waits for it, with Cancel it and close. A DNG published just as it was cancelled stays where it was saved, unadded, and the message says where; its import (below) is a one-shot job |
| Edit In import | `app/edit_in/mod.rs` (the work is `Catalog::import_files`) | Adding one TIFF Edit In rendered (through the export queue, above), or for Edit a Copy first copying the photo's file beside it (never over another file): opening the catalog, the file's metadata, one SQLite write transaction | None: it is short | No: a one-shot job, detached, as a source's report is. It holds the folder-change activity until it reports back, on every path, a panic included; a result for an import no longer awaited is dropped. A TIFF still waiting for the catalog at exit stays on disk, unadded, and a copy not made yet is not made; a copy is staged beside the photo and published without replacing a file, so one cut short leaves only its staging file, which is deleted when the job ends |
| Edit In's file watch | `app/edit_in/watch.rs` (`watching`, which owns `notify`'s watcher) | Its channel of folders to watch: making, changing and dropping the system watcher (FSEvents, inotify, ReadDirectoryChangesW; dropping waits for the macOS run loop) happen here, never on the UI thread; the watcher's own thread sends the window the followed files an event names. For folders on drives that aren't local, a wait of 5 s, then a stat of their followed files | Its channel's sender dropped, once no file is followed and at exit (`work::Kind::EditInWatch`): seen at once, even mid-wait; it drops the watcher and ends | Yes, at exit, under the shared deadline (`task::Stopping`); otherwise detached. It wakes the window only for a followed file that changed, or a folder it can't watch |
| Edit In's look at files sent out | `app/edit_in/mod.rs` (`Editor::watch_sent`, `edit_in::look`) | One look at the files with a change announced, never while the last is out: a stat of each, and for a change that has settled, a read of its first 64 KB | None: it is short | No: a one-shot job, detached; a look out at exit ends with the process. Its result is applied on the UI thread; a change it can't take up yet (the catalog busy, the photo open not reopened) is tried again each second, 30 times at most, then waits for the next save |
| Edit In's editor launch | `app/edit_in/mod.rs`, `platform/open_with.rs` | Starting the editor: on macOS `/usr/bin/open -a`, waited for (it returns within moments) to report a failure; elsewhere the editor itself, whose process a thread of its own waits for until it is closed, so none is left a zombie | None | No: detached. A launch out at exit, or an editor still open, is left running |
| Merge to HDR import | `app/merge_hdr/mod.rs` (the work is `merge_hdr::import`, `Catalog::import_files_with`) | Adding the one DNG with its starting edit: opening the catalog, the file's metadata and sidecar, one SQLite write transaction | None: it is short | No: a one-shot job, detached, as a source's report is. It holds the folder-change activity until it reports back, on every path, a panic included; a result for a merge no longer running, or another catalog, is dropped |
| Merge to Panorama's solve | `app/merge_pano/mod.rs` (the work is `merge_pano::solve`) | Solving the window's photos: reading their identities, decoding each at half size four at a time (possibly on a network share), finding and matching their features and solving the cameras, then reading each place's Library thumbnail, the preview cache's through one connection of its own, else the file's embedded preview (seconds to a minute, about 2.5 GB for 61 R5 frames) | Its cancel flag: closing the window, Merge, a new solve (Merge exposures (HDR) turned on or off), quitting's step 2.1 and step 3. Taken within each photo's decode, while the photos are matched and before each thumbnail; the cameras' adjustment, under a second, runs to its end | Yes, under the deadline: every solve thread still running is waited for, a replaced one too; a stalled read can't be interrupted. It writes no file of its own; reading the cache marks the thumbnails used, and its connection may fold the log in when it closes. A result for a solve the window no longer shows is dropped |
| Merge to Panorama's picture | `app/merge_pano/mod.rs` (the work is `Solution::picture`) | Stitching the window's picture of the solve from the thumbnails the solve read, at most 1200 pixels wide, once per solve and projection (tens of milliseconds) | Its cancel flag: closing the window, another picture asked for, a new solve, Merge, quitting's step 2.1 and step 3. Taken while the seams are worked out and between rows | Yes, under the deadline, as the solves are. It writes nothing; a picture for a projection the window no longer shows is dropped |
| Merge to Panorama | `app/merge_pano/mod.rs` (the work is `merge_pano::stitch_and_publish`) | One stitch of the solve the window showed: decoding each place's photo at full size (an HDR place's bracket merged by Merge to HDR) into a scratch file beside the first photo, rendering the canvas a band at a time on the GPU or the CPU into the DNG, then writing it beside the first photo through a staging file (tens of seconds, about 5 GB for a 185 MP HDR panorama) | Its cancel flag: Cancel in the top bar, Cancel it and close, quitting's step 2.1 and step 3. Taken between photos, within the decodes and merges, between bands and while the DNG is written; a stitch cancelled before its file is renamed into place publishes nothing, and its scratch and staging files are removed. On Unix the scratch file is unlinked as soon as it is created, so a stitch left running at the deadline leaves no scratch file behind; its staging file can stay | Yes, under the deadline, as Merge to HDR is. The close guard waits for it, with Cancel it and close. A DNG published just as it was cancelled stays where it was saved, unadded, and the message says where |
| Merge to Panorama import | `app/merge_pano/mod.rs` (the work is `merge_hdr::import`) | As Merge to HDR's import | None: it is short | No, as Merge to HDR's import: it holds the folder-change activity until it reports back, on every path, a panic included |
| Extension source report | `app/extensions/sources.rs` (`Editor::add_reported`; the work is `Catalog::import_files`) | Adding up to 200 files a photo source reported, possibly on a network share: opening the catalog, each file's metadata and sidecar, then one SQLite write transaction, as Add Folder's | Its write gate, closed when the report's scope ends, its program cancels it or its session ends (disabled, uninstalled, crashed, quitting's step 2.1). Looked at before the catalog is opened, and taken once the files are read, right before the transaction: a closed gate writes nothing; once the write has begun it completes or fails as a whole and stands | No: a one-shot job, detached, as Add Folder is. It holds the catalog's folder-change activity until it reports back, on every path, a panic included; the Library then reads the catalog again in place and the program is answered |
| Extension program | `app/extensions/mod.rs` (the process is `crates/rawmakase-extensions/src/process.rs`) | A program of the user's: anything, for as long as it likes. The app never waits for it except through the stopper below; its requests have deadlines (30 s, 5 s for `hello`), checked on the UI thread each frame, after which they are cancelled and failed 2 s later | `quitting`, then its channel's sending side closed | Through its stopper |
| Wayland tablet | `window_platform/tablet/reader.rs` | Polls the compositor socket and a control socket. Reads ready Wayland messages into libwayland's queues. Once the tablet queue has events, it waits on the control socket while the editor dispatches them | Shutting down the control socket interrupts either wait. The reader cancels a prepared socket read if stopping from poll | Yes, before winit tears down the borrowed `wl_display`. The reader needs no UI acknowledgement after stop. `Drop` also joins if unwinding bypasses `on_exit` |
| Unix termination signal watcher | `window_platform/quit.rs` (`TerminationWatcher`, thread `signal-watcher`) | `poll` on the non-blocking self-pipe written by the async-signal-safe `SIGTERM`/`SIGHUP`/`SIGINT` handler | `TerminationWatcher::stop` after `run_app_on_demand` returns: restores previous signal handlers, sets the watcher's stop flag and writes a wake byte to the pipe; `Drop` does the same without joining | Yes, in `TerminationWatcher::stop` after the event loop returns; wakes and exits immediately |
| Extension reader | `rawmakase-extensions` `session.rs` | A blocking read of the program's channel; **a send on the owner's queue, bounded at 64**, which it never blocks on: an operation that doesn't fit is refused `channel_full`, anything else dropped and counted | The program's end of the channel closing, when it exits or is ended | No: it ends on EOF once its process unit is gone. Nothing joins it in `Drop` |
| Extension writer | `rawmakase-extensions` `session.rs` | Its queue (64 of the app's lines and 1024 of the reader's answers, sends refused rather than blocking when full); a write to the channel | Its queue's sender dropped (`Session::stop`, or the session dropped) | No: it ends with its queue or on the broken pipe |
| Extension waiter | `rawmakase-extensions` `process.rs` | `waitid` (Unix, without reaping first, so the group id can't be reused) or `WaitForSingleObject` on the primary process; then ending the whole process group or job | None: it ends with the process | No |
| MIDI device threads and sender | `extensions/midi/src/lib.rs`, in the MIDI extension's program | A device thread: a 2 s wait on its stop channel between port scans, and its connection's reports to the app (`adapter.device`), which the session's reader answers itself. The sender: its bounded queue, then each `adapter.operate` reply, at most 60 s | `quitting` stops them, as do the channel closing and the program ending; a device's thread also when its configuration changes | Not by the app: they end with the program, which its stopper waits for and then ends |
| S3 uploads | `extensions/s3/src/delivery.rs`, in the S3 extension's program | Up to three threads per export sent to a bucket, each putting one file at a time: HTTP (connect 20 s; 120 s per request, and more for a large body at 256 KB/s), and up to 4 s before another attempt | The delivery's stop flag, set by `export-stopped`, a cancelled `export.end` and the delivery's end: checked between reads of the file, requests and attempts. A multipart upload cut off by it is aborted at the bucket (at most 10 s) | Not by the app, nor by the program: they end with the program's exit. A multipart upload under way then stays unfinished at the bucket, for its lifecycle rule to remove |
| AI masks model runs and downloads | `extensions/ai-masks/src/lib.rs`, in the AI masks extension's program | One request at a time: a model run (the photo's analysis, a few seconds, when not kept; on Apple Silicon, Select Sky's Core ML load, which makes and compiles the model the first time and loads each input size's function, waits at most 60 s and can't be cancelled, holding the extension's models meanwhile, so removing the models waits for it too; a load given up keeps its own thread, and may write the sky model's `core-ml` folder again after the model is removed, which a later install takes over), a remote worker's answer, where every wait is a bounded socket read (at most 3 min), or a model download on a thread of the request's (`models.rs`, as AI Denoise's pack downloads, through `rawmakase-install`) | The request's `cancel`: polled within 15 ms by an ONNX Runtime run and seen after a Core ML one, forwarded to the remote worker, and passed to the download between chunks. `quitting` and the channel closing end the program | Not by the app: they end with the program, which its stopper waits for and then ends; a partial download is kept to be resumed |
| Extension stopper | `rawmakase-extensions` `session.rs` (`Session::stop`) | Waiting for the program to exit by itself, at most `min(1 s, deadline − 200 ms)` of the shared deadline | None: then it ends the process group (`killpg`) or job (`TerminateJobObject`) and returns | Yes, under the deadline; it returns by it. The exit hook then ends every unit not yet confirmed ended (`kill_remaining`, which never blocks) |
| Finding people: scan | `app/library/people/scan.rs` | One photo at a time: its embedded preview read and decoded, then the face models run on it (two detector runs and one embedder run per face, milliseconds each, on its own threads), in batches of 32 sent to the Library; the models loaded once, at its start | Its cancel flag (Stop in the top bar, finding people turned off, the Library dropped, or `work::Kind::FindPeople` at exit): seen between photos and before each model run. A photo half scanned keeps nothing and is scanned next time | Yes, at exit, under the shared deadline (`task::Stopping`) |
| Finding people: preview reader | `app/library/people/scan.rs` | One photo's embedded preview read and decoded, at most two waiting for the models | The scan's cancel flag, seen before each photo, or the scan ending, which drops what it was sending to: it ends after the photo it is reading | No: a detached thread, which ends on its own after one preview |
| Finding people: grouping | `app/library/people/worker.rs` | One step: reading every face on a read-only connection of its own and grouping from nothing (at the start and after all face data is deleted: 15 to 27 s for 60,000 faces), else the faces and rejections a batch or a person's change touched, then one answer for all it was asked | Its closing flag, raised and its sender dropped by `work::Kind::FindPeople` at exit and by letting go of it when its Library is dropped (another catalog opened): it drops what is still asked and ends after the step it is on, or part way through grouping every face from nothing (`Grouper::load`) | Yes, at exit, under the shared deadline |
| Finding people: face cut-outs | `app/library/people/crops.rs` | One face at a time: its photo's preview read and the face cut out for the People view | Its closing flag and its sender, as grouping's, at exit and when its Library is dropped: the faces still asked for are dropped | Yes, at exit, under the shared deadline |
| Map tiles | `app/library/map/fetch.rs` | One tile at a time per worker (two): a read of the tile kept on disk, or an HTTPS request to the tile server, bounded at 20 s, then a write to the cache directory | The fetcher closed (`work::Kind::MapTiles` at exit) or dropped with its Library: seen between tiles and within 1 s while idle. A tile not asked for again within 750 ms is never fetched | Yes, at exit, under the shared deadline (`task::Stopping`); a Library replaced by another catalog leaves them to end after their current tile |
| Startup cache garbage collection | `src/app/mod.rs` (`CacheGc`, thread `cache-gc`, started in `Editor::new` at background priority) | One pass over `decoded/`, `ai-denoise/`, `ai-upscale/` and `camera-look/`: listing each directory, reading entry headers (up to 4 MiB in `decoded/`, 64 KiB in `ai-denoise/` and `ai-upscale/`) and complete JSON entries (up to 16 MiB) in `camera-look/`, and unlinking stale, corrupt, expired, orphaned `.tmp*` or over-cap files | Its cancel flag (`Editor::cancel_jobs`, `CacheGc::stop` and `Drop`), checked before each file and each trim removal, and stopping if the cache folder is relocated | Yes, at exit, under the shared deadline (`task::Stopping`); a stalled external drive leaves it detached past the deadline |

The Develop loader, Reference View, Library previews, preview builds, exports and
Sync also fit the default Camera Look of a photo without color data, once per file
and build (seconds; a fit cache hit otherwise, and nothing for every other photo).
The fit takes the job's cancel flag inside its renders and between its stages, so it
stops as a decode does; a fit stopped that way is neither used nor cached. A job
waiting for another's fit of the same file sees its own cancel within 50 ms.

An extension's program is stopped outside quitting too, without counting as a
crash: when its extension is disabled, uninstalled or replaced (its requests are
cancelled first and the session dropped, which ends its unit at once), and an
`on-demand` program idle for 5 minutes (sent `quitting`, ended by its stopper
1 s later if it hasn't exited). Preferences > Extensions' downloads, installs
and update checks are one-shot jobs, below, and so are an extension's reads and
proposals of photos not open in Develop.

One-shot jobs stay detached: Auto, Upright, Auto straighten, Profile → Fit Camera
Look, the Point Color and
Targeted Adjustment samples, Infrared and AI Film Dust Removal's background heals, for a range
mask sample, the drawer's status or Show Detected Dust when no render will heal the
scan (it may first wait for a render healing the same photo, which holds the photo's
lock for its analysis and healing, about a second on 18 MP; a newer sensitivity's
heal, another image in the document or the document being dropped sets its cancel
flag, which it takes between rows and between pieces of at most 128 samples square
and their margin), the onboarding scan, catalog open and import, file
dialogs, bulk import, the preset scan, batch edits (Sync Settings, Paste Settings, Auto Settings, Auto
Negative Levels or a preset on the Library's selection; their Cancel is taken between photos, while
waiting on the UI-owned `BatchMaskHost` for an automatic AI mask — polled every 50 ms and also
unblocked when `Editor::cancel_jobs` cancels the batch and drops the bridge — and right
before saving, discards the whole batch, and the batch ends only when its worker
reports back, a panic included), an extension's read and proposal of photos not
open and a source's report (their rows above), folder relink and move, the
file operations' plan, run and recovery (Remove from Catalog, moving photos, New
Folder Inside, and deciding what a crash left when a catalog opens; the close guard
waits for a run, with Close anyway, and the journal leaves anything cut short to
recovery), the
folder availability probe (which can hang on a stalled mount like the volume
probe), Preferences > Extensions' installs, GitHub downloads and update checks
(HTTPS with connect, response and body timeouts; a panic reports as a failure,
so the page never stays busy), the update receipt acknowledgement, the Report an Issue system probe and the watermark fonts. They report through the event channel or a generation check,
so a result that arrives after its document is gone is dropped. File dialogs on
macOS run their panel on the main thread, so they are never joined from it.

## The exit sequence

1. Close guard, on a window close: refuse while an export, a Send To
   delivery, a batch edit, a folder change, a merge to HDR, a panorama's
   stitch or a command output job runs (a delivery offers Stop sending and close), and save the edit after the
   autosave in flight, on the autosave thread. A save the catalog does not answer
   within the deadline keeps the window open, saying so, with Close without saving.
   A close refused only to let work finish is asked for again once it has.
2. `on_exit` stops and joins the Wayland tablet reader before winit closes
   the borrowed display. The remaining exit work shares one deadline:
   1. Cancel: the load, render, reference and prefetch tasks, the running export
      batch, the merge to HDR, the panorama's window solve, picture and stitch, the command output jobs, the library's renders and every request
      in flight to an extension's program (each is sent `cancel` and settled
      as cancelled at once, so a proposal it sends later is refused, and a
      proposal's worker still running writes nothing it hadn't written).
   2. Close: drop the update request sender, the control request receiver and the
      library's channels. The extension host admits no request and reads
      nothing from its programs from now on.
   3. Stop: the `Latest` workers, the export queue, the merge to HDR, the panorama's solves, pictures and stitch, the command output jobs, the
      library's previews, finding people (the scan's cancel flag, grouping's and
      the face cut-outs' senders), selection, AI Denoise (its stop flag and the running
      run's cancel), the model installs, Lensfun, the control socket and the
      extensions' programs, MIDI's and AI masks' among them. Each program is sent `quitting`, its channel's
      sending side is closed and its receivers are dropped, and its stopper is
      given the absolute shared deadline: it waits for the program to exit for
      at most `min(1 s, deadline − 200 ms)`, then ends its process group or
      job.
   4. Commit any pending Library draft, then remember the final place and zoom
      level and close the session writer so any pending debounced `session.json`
      snapshot flushes in parallel with saving the edit. Save the edit, if the
      close guard did not, as it does, while those wind down; a failure, or a
      save still running at the deadline, is written to stderr. Then drop the
      autosave job sender.
   5. Join the joinable workers above until the deadline. The renderer is among
      them, so it is done before eframe drops the device; any worker still
      running at the deadline is left detached. Then every extension program's
      process group or job not confirmed ended is ended at once
      (`Host::kill_remaining`: `killpg` or `TerminateJobObject`, which return
      at once), so helpers a program left die even when the deadline had
      already passed or a stopper was left detached.
   6. Delete the temporary files of the exports this editor queued that are
      still being written (its `export::InFlight`; another editor's, or a
      library's in the same process, are not its to delete), on a thread of
      its own waited for 0.5 s: they are on the folder an export may have stalled on.
   7. Clear the active marker in `session.lock` and release its advisory lock
      (`SessionState::mark_clean_exit`), so the next launch knows this one exited
      cleanly. A crash (a panic, `SIGKILL`, a driver reset, a second termination
      signal during shutdown, or a forced termination that bypasses `on_exit`
      such as Windows session shutdown) leaves the marker in place while the OS
      releases the lock, telling the next launch to open in Library Grid without
      restoring the last photo or view.
3. eframe drops the editor, then the painter. The detached workers end with the
   process.
4. The process exits. Where HEIC photos decode through the system's libheif (Linux
   and other Unix systems but macOS), its static destructors would crash a decode
   still running on a detached worker, so an exit function registered when
   libheif is first opened (`decode::raster::heic::libheif`) runs first: no decode,
   or libheif initialization, starts after it, and it waits for those running up to
   2 s, then ends the process at once with status 1 rather than run the
   destructors under them. It is registered before libheif's initialization (an
   exit during it waits for it) and again after it and the HEVC decoder check,
   because the initialization loads decoder plugins whose destructors register
   then, and the process runs exit functions and destructors in the reverse order
   of their registration: once the initialization is done, the wait runs before
   the plugins' destructors. An exit that begins during the initialization still
   waits for it, but may run the destructors of plugins loaded by then first. This
   ordering is hardening: no build has been shown to crash with the wait
   registered before the plugins load.

## Quit on macOS

The close guard refuses to close while an export, a Send To delivery, a batch
edit, a folder change, a merge to HDR, a panorama's stitch or a command output job runs, and asks before closing when the edit cannot be
saved. winit's app menu binds Quit to
`terminate:`, which skips it, so at launch the app points that item at the key
window's `performClose:` instead (`window_platform/quit.rs`): Cmd-Q and the menu's Quit
then close the window as its close button does, and the guard runs.

Quitting from the Dock or by logging out still sends `terminate:`. winit's app
delegate has no `applicationShouldTerminate:`, so the app adds one
(`window_platform/quit.rs`). While any of that work runs, or an edit, Copy Name or
metadata field is not saved yet (pending, being saved or failed), it cancels the
quit and closes the window instead, so the close guard saves first and asks if
that fails, restoring a minimized window to show its question. With nothing
pending it lets the quit go at once, as before. A logout the app cancels this way stops, and
macOS says the app interrupted it.

With Preferences > General's Ask before quitting on, the close guard first asks
"Quit RAWmakase?" and refuses the close until it is answered, before it saves or
stops anything. Cancel, or Escape, keeps the window open and the next close asks
again; Quit closes the window again, and that close goes through the guard as
before. Keep editing in the pending work's window gives up a close answered Quit,
so the next one asks again. With it on, a quit from the Dock or a logout counts as
pending work above, so it closes the window and asks too; a logout stops until it
is answered. Restart to Update closes without asking: choosing it is the answer.

## Unix termination signals

On Unix, the desktop event loop installs a `TerminationWatcher`
(`window_platform/quit.rs`) for `SIGTERM`, `SIGHUP` (unless already ignored by
the parent, as under `nohup`) and `SIGINT`. The async-signal-safe handler sets
an atomic flag and writes one byte to a process-lifetime non-blocking
`FD_CLOEXEC` self-pipe, preserving `errno`; because signals are never blocked
with `pthread_sigmask` and `exec` resets caught handlers to `SIG_DFL`, spawned
extension processes keep unblocked default signal dispositions. The
`signal-watcher` thread wakes winit with a user event, and `SurfaceGate` calls
`ActiveEventLoop::exit()`, which enters `on_exit` directly (bypassing
interactive confirmation prompts such as Ask before quitting or pending-work
modals so non-interactive termination and session logout cannot hang until
`SIGKILL`). `on_exit` cancels background work, flushes pending Library drafts,
`session.json` and dirty Develop edits within the shared deadline, and clears
`session.lock`. A second termination signal ends the process immediately via
`_exit(128 + sig)`, leaving `session.lock` dirty.

## File operations

`catalog::file_ops` runs a confirmed operation on the thread that calls it (in the
app, a one-shot worker of `app::file_ops`), item by item, holding the catalog's
operation lock (an OS lock on a file beside the catalog) for the whole run of an
operation that changes files; Remove from Catalog changes none and takes no lock. Its cancel flag is checked between
items only: a step under way finishes, or fails, and is journalled before the next.
It is never interrupted mid-step from outside. When the process ends while it runs,
the lock dies with it and the journal leaves the unfinished item to recovery,
which runs before the next file operation and when the Library opens the catalog,
and finishes it on the evidence on disk or reports it. The top bar's Stop, and any request to close the window, set the run's cancel
flag, so it stops after the photo under way; the close guard then waits for it.
Close anyway closes at once without saving: the open edit was saved before the
operation began, and nothing may be written while it holds the catalog.
Import Photos runs the same way, holding the operation lock from its run's start
to its end, and stops after the photo being copied. It holds the foreground
only until it begins to copy (what a crash left is decided first). Photos are
edited while it copies (`Activity::set_importing`), so Close anyway saves the open
edit before it closes, as when nothing runs; an edit that can't be saved can be
given up there. A file copied in part is left to recovery, which never deletes a
copy written whole. While its dialog is open it
holds nothing: its scan of the source, its thumbnails and its plans are one-shot
workers that only read, cancelled when the dialog closes and left to end with
the process at exit.

## Headless server

`rawmakase-cli serve` and `rawmakase-cli worker` own no window and no
catalog; their shutdown is a drain (`server::JobServer::shutdown`):

1. **Stop admitting.** SIGTERM or Ctrl-C (Ctrl-Break, console close or
   system shutdown on Windows) sets the process's terminate flag. `serve`
   stops accepting connections and closes its listener; `worker` stops
   reading stdin. A request that still reaches the server is refused as
   `draining` (HTTP 503). A second signal ends the process at once
   (`_exit(130)`).
2. **Drain.** Admitted jobs (captured, waiting for a worker or memory, or
   rendering) run on until `drain_seconds` (default 30) has passed. A job
   leaves the server only after its report is written, so a drained job's
   client has its answer.
3. **Cancel.** Jobs still admitted at the deadline have their cancel flags
   set. Decoding, rendering, AI Denoise, staging and S3 transfers check the
   flag at least once per band or 64 KiB chunk (an in-flight S3 socket wait
   cannot be interrupted mid-call and is bounded by the S3 response/transfer
   timeouts, and by `server::CANCEL_GRACE` at shutdown); a multipart upload
   that is cancelled is aborted (`AbortMultipartUpload`, bounded by its own
   10 s timeout). The server waits up to `server::CANCEL_GRACE` (10 s) for
   them.
4. **Stop AI Denoise and AI Upscale.** Each worker gets up to 3 s (`AI_DENOISE_DEADLINE`) to end (`stop_ai_denoise`, `stop_ai_upscale`).
5. **Exit.** Status 0 if every job left; otherwise the process reports how
   many cancelled jobs had not stopped and exits with an error, leaving
   their threads to end with the process.

Every job's memory reservation, execution slot and admission are guards
released on drop, so a job that fails, is cancelled or panics frees them;
nothing joins a job thread. An HTTP job is also cancelled when its client
closes or resets the connection (a watcher peeks at the socket every
25 ms), and a `worker` job by a `{"cancel": "<id>"}` line. Staged sources and
outputs are temporary files removed when the job drops them; a killed
process can leave them in the staging folder, which is safe to empty
while the server is stopped.

## Where the code stands

The `egui` exit hook (`src/app/shell/exit.rs`) runs the sequence above (#269,
#270, #330), delegating core job cancellation (`AppCore::cancel_core_jobs`),
core channel closure (`AppCore::close_core_channels`), core worker stopping
(`AppCore::stop_core_kind` via `src/app/work.rs`'s `WORK` table), and bounded
edit flushing (`AppCore::flush_dirty_edit_by` via `Editor::flush_by`) to
`crates/rawmakase-app/src/app/work_core.rs` (which also provides the standalone
headless `AppCore::exit_by`). Worker files listed in the table above that
belong to the headless core live under `crates/rawmakase-app/src/` (such as
`crates/rawmakase-app/src/app/worker/`, `app/develop/autosave.rs`,
`app/library/sidecar_writer.rs`, `app/library/previews/`, `app/extensions/`,
`catalog_session/`, `platform/`), while UI-specific modal/dialog workers stay
under `src/app/`. The workers quitting stops, and their exact order, are the
stop steps of `WORK` in `src/app/work.rs` (with core-owned rows backed by
`work_core.rs`), which also says what closing waits for. One write still
happens on the UI thread without a deadline: a Copy Name or metadata field
being typed in the Library, which the close guard and the exit hook save
through the catalog session before the edit. A catalog on a network share that
stops answering mid-typing would still hold up closing; exit's session flush
runs on `session-save` under the shared deadline.

The macOS menu adapter owns no workers. At `on_exit` it disconnects native menu
targets before releasing their main-thread owner; callbacks only enqueue typed
actions and request a repaint. File > Close Window and the existing app-menu Quit
both enter the window-close guard above.
