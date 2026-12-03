# A library for other apps: plan

Status: Built (2026-11-29), a stage at a time, each stage its own pull
request: stage 1 in [#1318](https://github.com/pch/rawmakase/pull/1318),
stage 2 in [#1359](https://github.com/pch/rawmakase/pull/1359), stage 3 in
[#1368](https://github.com/pch/rawmakase/pull/1368) and
[#1372](https://github.com/pch/rawmakase/pull/1372), stage 4 in
[#1375](https://github.com/pch/rawmakase/pull/1375), and stages 5 and 6 with
the earlier reviews' follow-ups in
[#1381](https://github.com/pch/rawmakase/pull/1381). This is now the record
of what was built and why, each step with the notes on where the code
corrected the plan; [Deferred](#deferred) lists what was left on purpose.
The guide an app author follows is [`embedding.md`](embedding.md). Every
step had to improve RAWmakase itself, judged alone: a surface with no user
failed that. The API's shape was tried in a prototype (stage 0), and the
plan was corrected from it.

One library that another app links to open, decode,
edit, render and export photos as RAWmakase does, without the desktop
interface. The [headless plan](headless-plan.md) covers a command-line
binary and a server; [the last section](#beside-the-headless-plan) says
where the two meet.

## Why

Safelight, an iPad app, already builds on RAWmakase
([#1287](https://github.com/pch/rawmakase/pull/1287#issuecomment-7168830238)). Its
Rust core depends on twelve workspace crates by path, from a fork of eight
commits, and keeps hand copies of thirteen pieces of the desktop app
([its fork notes](https://github.com/ljbergmann/safelight/blob/main/docs/FORK.md)).
That it worked at all shows the domain code never needed a window. That it
took twelve crates, a fork and thirteen copies shows there is no library:
there are the desktop app's parts, which happen to be crates.

## Goal

A library a Rust programmer would choose to use:

- **One crate to depend on**, with an API designed as one thing, documented,
  and with examples.
- **Modular.** Everyone gets opening, decoding and rendering. Editing and
  writing files are on by default and can be left out. Catalogs, AI Denoise,
  Merge to HDR, installers and the GPU are chosen by feature, and what is not
  chosen is not compiled.
- **Configured by values.** Where data lives, which fonts, which GPU and
  which ONNX Runtime are given when the library is set up. RAWmakase's code
  in the library reads no environment variable and starts no program.
- **Safe.** Nothing in its API is `unsafe` or needs `unsafe` to use.
- **Errors a caller can act on**: cancelled, unsupported, missing, changed on
  disk, invalid, and the rest, as a type and not as text.
- **Used in the tree.** `render` and `render-batch` and the example apps are
  its users in the repository. It is a product for apps that embed
  RAWmakase, not the desktop's renderer, and it won't become that: the
  desktop presents textures and needs the clip overlay, the monitor
  profile, the Navigator, thumbnails and loupe samples. The desktop shares
  the crates under the library and one bundle of their handles
  ([its users](#its-users-in-the-tree)).
- **No operation without a user.** The library gains an operation only for
  an example app, the command line, or a named request from an embedder.

Not goals:

- A promise of stability. Nothing is promised before 1.0, as for
  [extensions](extensions-plan.md#decisions-taken); an app pins a release
  tag. The library's public items are listed and compared in CI (step
  25), so a change to them is seen, not so that it is refused.
- Publishing to crates.io.
- A C or Swift interface. An app writes its own bindings over the library,
  as Safelight does with UniFFI.
- Extensions on iPadOS. The extension host starts programs and passes shared
  memory, and it is not part of the library.

## Where it started

Before stage 1 (checked against `main` at `9d6dc2f7d`), the crates already
built without the app, but there was no library: the domain code read its
folders, fonts, GPU options and runtime from the environment in sixty-odd
places, a context of handles was rebuilt by every caller, export, AI Denoise
and the installers were reachable only through the app, and CI built nothing
as an embedder would. Safelight's fork (twelve crates by path, thirteen
copies of the desktop's code) was the evidence. The detail of that survey is
in this file's history; each step below says what it changed.

## The design

### One library, built from the crates

A new crate, `rawmakase-core`, is the library. An app depends on it and, for
the selection models, on one crate beside it. The crates under it stay as
they are: they are how the library is built and how its layering is checked
(`scripts/deps-crates.txt`, `scripts/crate-closures.sh`), not what anyone
outside the workspace depends on, and their own `pub` items promise nothing.

The library is three things:

- **Handles of its own** for what an app does things with: a photo, a
  decoded image, a renderer, a catalog. They are the library's types, with
  the library's methods, and the crates' own (`Raw`, `CameraImage`,
  `PreviewRenderer`, `FullSize`) are not shown through them. A decoded
  image's buffers and its recovered copy are not an app's to reach into;
  what a caller may want to know of a decode (its size, how many samples
  clipped as it was scaled to integers, its highest level) the handle gives
  as plain numbers. The decode records no highest level: the handle measures
  it with one pass over the pixels, as `render`'s line of numbers does
  today. Its scale factor is not shown: every decode sets it to 1.0
  (`CameraImage::scale_factor`; only a test sets another), so it says
  nothing yet.
- **A photo handle that knows its file.** Decoding consumes the opened file
  (`Raw::develop` takes `self`), so a photo handle keeps what it opened
  and opens the file again for a later decode: the desktop's staged open, Half then Full, reads the file
  twice, as the app's does today. While the app holds the last full
  decode, a full decode and an export use it. Export needs the source file
  too (the overwrite check, the camera's EXIF), so it takes the photo, and
  never a bare buffer.
- **The edit, as the library's types.** A recipe, a photo's metadata, a
  preset, the raw defaults and export settings are the library's own
  types over the model's and interop's. Re-exported as they were, they
  showed every method the renderer and the desktop use (most taking the
  decoder's metadata or a camera profile, which an app can't make) and two
  dozen types an app couldn't name. A recipe is changed through the
  library's rules: a slider as a parameter, by its id, so that what
  depends on it follows (white balance from Temp and Tint), and a curve
  through the curve's methods; the rest of an edit joins as the library
  gives it rules. Plain values (the tone curve, a slider's description, an
  HDR encoding) are re-exported as they are. No item of the library names
  a type an app can't name from it (review holds this until stage 6's
  listing checks it). There is [one way](#one-way-to-change-a-recipe) to
  change a recipe.
- **A context**, described below, which every operation that needs
  configuration goes through.

`docs/embedding.md` is its guide, whose changes list records each change
to the surface. The library's public items are listed in
`crates/rawmakase-core/public-api.txt` and compared in CI (step 25).

### Parts are chosen by feature

| Part | Feature | Brings |
| --- | --- | --- |
| Opening and decoding photos; recipes, XMP, presets, profiles; rendering to pixels on the CPU | always | model, interop, raw, decode, engine |
| The edit session, History and the tools' rules | `edit`, on by default | `rawmakase-editing` |
| Writing files: JPEG, TIFF, PNG, JPEG XL, HDR, watermarks | `export`, on by default | `rawmakase-export` |
| GPU previews | `gpu-metal`, `gpu-vulkan`, `gpu-dx12` | wgpu's backend |
| Catalogs (deferred until an embedder asks; step 13) | `catalog` | `rawmakase-catalog`, SQLite |
| AI Denoise | `ai-denoise` | `rawmakase-denoise`, the ONNX Runtime binding |
| Merge to HDR (deferred until an embedder asks; step 19) | `hdr-merge` | `rawmakase-hdr-merge` |
| Downloading model packs and Lensfun's database | `install` | `rawmakase-install`, an HTTPS client |

A feature is an optional dependency on a crate, so the boundaries between
the parts are the ones Cargo already keeps: none of the base's crates may
reach the catalog, inference or the installer today, by
`scripts/deps-crates.txt`. The app links all of these crates already, and
uses them directly, not through the library's features.

Two of today's dependencies cut across the table and are removed:

- `rawmakase-denoise` links the installer to ask whether its pack is
  installed. That question is about files and digests. The record of a
  pinned file and the receipt that says a folder's files were checked (its
  format, writing it, comparing it) get one owner, `rawmakase-model`'s
  `storage`, which the installer, AI Denoise and the AI masks extension all
  reach already. AI Denoise then links no HTTP client, and installing its
  pack is the `install` feature's. `rawmakase-inference` keeps its
  `ModelFile` records, and their users turn them into the model's.
  (*Corrected* 2026-11-30: one record, `rawmakase-pack`'s `PinnedFile`, a
  crate of its own that depends on nothing, since the installer must not
  reach inference and inference must not reach the model; inference and the
  selection models name their files with it, and nobody turns one into
  another.)
- Decoding depends on the engine, so the smallest build compiles wgpu with
  no backend. Step 24 measured what that costs (about 3 s of a clean
  build's 64 and 2 MB of its binary) and left wgpu a dependency: the cost is
  build time, not behavior.

### The selection models stay beside the library

Select Subject, Sky and Background are not a feature of the library. The
desktop app must never link them, the library is what the app is built on,
and a feature of a crate the app depends on is a dependency of the app, to
the rule's check and to Cargo's builds of the workspace. More than that,
they need nothing of the library and it needs nothing of theirs: pixels go
in and coverage comes out.

So `rawmakase-selection` is the one other crate an app may depend on, with
its own documented surface, which re-exports the types of the crates under
it that its API names (the load options, the provider, its error, a model's
files, and the same `Cancel` the library re-exports), so an app names no
third crate. It takes the ONNX Runtime's paths as values, tried in order,
as the library does, and an app that uses both gives both the same ones,
since a process loads one runtime. The library's side is what it already is for
the AI masks extension: it renders the image a selection is made from, and
takes coverage back as a mask's raster with what the mask records of its
source. An app that runs the models links both; an app that gets coverage
some other way links the library alone.

### A context is values and caches, and it makes what runs

An app makes one `Context` and keeps it. It is given, as values:

- the data folders, in order. The first is written to, and holds Lensfun's
  database and the watermarks; all are searched for camera profiles, lens
  profiles and presets, as the desktop searches its data folder and the
  older Linux one for those three today;
- the local data folder (models, this computer's id);
- the cache folder with its limits and a build id, given together: cache
  entries are keyed by the id, and there is no default for it, since a
  default would let a newer library read an older one's results. The desktop
  keeps passing what it keys by today, so its caches stay valid;
- the system font file and the font folders, where the app wants watermarks
  to use them;
- the GPU, when a `gpu-*` feature is on: the backend, flags, power
  preference and DirectX compiler's folder to open one with (the app's own
  device and queue are deferred: step 7);
- the ONNX Runtime library's path, for AI Denoise;
- this computer's name, and the folders a catalog's file operations must
  never move, for catalogs.

It owns what is made from them, each shareable between threads: the camera
profile, lens profile and preset libraries with their caches, a handle on
the installed Lensfun database that sees an install made while the app
runs, the fonts, Camera Look's fits, and the decode and AI Denoise caches.
What the desktop changes while it runs stays changeable: a cache's limit
and folder, and a cache moved back to its default folder goes to the
context's, not to one looked up.

It owns no thread and no list of work in flight. What runs is made by the
context and owned by the app: a renderer, and AI Denoise's service, whose
worker the app stops with a deadline (step 17), as it holds the Neural
Engine choice. An export runs on the caller's thread and leaves nothing
behind it; the desktop's cleanup at quit of the exports it started
(its `export::InFlight`, step 15) stays the desktop's. A renderer is
not owned by the context but made by it: it holds the pyramid and, with a `gpu-*` feature,
the GPU's state for one view, and belongs to the thread that renders, as
the app's does. It gives a view what the desktop's gives its own: the whole
photo at a size, a region at 100%, and a reduced draft first when the full
frame will be slow, since a CPU render of a whole photo takes a few tenths
of a second. The rule for the draft moves from the app's worker to the
engine and has one owner, which the app's worker then asks too. Being
synchronous, the renderer does not show two frames from one call: it says
whether a draft is due and at what size, and the caller renders the draft
and then the frame. Which edit is rendered next is the caller's, since it
owns the thread, but the rule for it is the library's to carry, because the
prototype needed it whole: a single-slot mailbox, as the app's
`app::worker::Latest`, where a new edit replaces the one waiting and the
running render finishes, with the draft-then-frame sequence over it; and
the rules for stale frames every front end repeats: a frame older than the
one shown is dropped, a draft never replaces its own frame, and a new
photo's first frame is numbered after the edits made before it. Step 5
builds them, with what a front end needs beside them: the frame as 8-bit
RGBA (the engine gives float RGB), the tone curve sampled for drawing, and
the size a decoded image renders to at a view's size, without which a
caller can't tell whether a draft is due.

The raw defaults are not the context's. An app's preferences change them
while photos are open, and a context is shared and fixed once built, so a
copy in it would go stale: the context reads them into a value
(`Context::raw_defaults`) that each new photo is started from, as the
desktop passes its own to each job. The render thread's loop over the
mailbox, the draft rule and the stale frames is the library's too
(`RenderLoop`), which the app runs on its own render thread: every front
end needed it whole.

Operations are methods on the context or on what it hands out. Two contexts
in one process, with different folders, each see their own libraries,
caches and fonts.

**RAWmakase's code in the library reads no environment and starts no
program.** Each function that does so today gets a form that takes the
value, callers below an entry point take it as an argument, and when the
last caller is moved the ambient form leaves the library. Functions take
what they need (a lens library, a folder), not the context: the context is
the library crate's, and the crates under it stay free of it. The app's
workers hold the context and pass from it.

What that means case by case:

- Folders, fonts, the runtime's place, the computer's name: values of the
  context. `rawmakase-model` stops depending on `rawmakase-protocol`.
- The `directories` crate leaves the library's crates. An export setting's
  default destination is unset until the app fills it, and the Lightroom
  keyword-set folder is found by the app.
- The GPU's options are the context's; the engine stops asking wgpu to read
  the environment. What wgpu, a graphics driver or the dynamic linker read
  on their own is theirs.
- Developer tools go where developers run them: AI Denoise's benchmark
  leaves its crate for the app's binary, and the tone rule's dump becomes an
  argument the developer command passes.
- Temporary files are made beside their destination or in the cache folder.
  Two are not today: a downloaded profile is staged in the system's
  temporary folder (`camera_profiles::catalogue::Entry::install_into`), and
  so is the snapshot a Lightroom catalog is imported from.

The desktop's policies stay the desktop's: `RAWMAKASE_DATA_DIR`, each
platform's default folders, where fonts and the runtime are looked for, the
GPU variables, the developer switches. They move to one window-free module
of the app crate (`environment`), which reads them once at startup and
makes from them what photos are opened with
(`rawmakase_decode::libraries::Libraries`, the type a context wraps), and
which the command line shares. The desktop holds no context: it uses no
operation of the library (see [its users](#its-users-in-the-tree)); the
command line's `render` and `render-batch` make one (step 20).
`rawmakase-protocol`'s `paths` stays what it was written as: where a control
client finds the running app.

A check in CI holds this, in the style of `scripts/deps.py`
(`scripts/ambient.py`, which `deps.py check` runs). It names the crates the
library is made of, and the selection crate, and searches their code
outside tests for `std::env`, the `directories` crate, wgpu's `from_env` and
`with_env`, `Command::new`, the ambient data and cache folders
(`data_dir()` and the like called with no folder, and
`rawmakase_protocol::paths`) and a temporary file made with no folder given,
leaving out what is compiled only for tests (`cfg(test)` and the
`test-support` features). It compares what it finds with a list in the
repository (`scripts/deps-ambient.txt`, a count per file and kind), which
may only shrink, and is empty (step 22).

### What stays process-wide

Shared state is kept only where sharing cannot change a result, and each
case is written into the guide:

- **The mask store**, with its readers. A raster is named by the digest of
  its pixels and checked against it when read, so whichever reader has it
  gives the same pixels; and an export in flight must outlive the catalog
  it started under. A reader is registered for the catalog an app shows,
  as the desktop does today (and the library's catalog handle would, if an
  embedder asks for one), and stays registered; `Catalog::open` itself never registers, because Export as
  Catalog and the app's workers open connections that must not. Two
  contexts therefore share rasters, and nothing else.
- **The recipe asset cache and the look sources**, content addressed and
  verified the same way. The look sources are never freed, which a
  long-running process will notice before a desktop does.
- **Pure caches**: a color transform, the parsed profile catalogue, a
  Camera Look fit being made.
- **The ONNX Runtime library**, which a process loads once. Inference
  records the path it loaded, and a context none of whose libraries is that
  one is refused with the reason when it first needs a model.
- **The lock that keeps GPU work off a surface being resized.**
- **The last AI Remove patches decoded**, four at most and up to 192 MiB
  together, kept by their content.
- **Two things a process can only do once.** Where HEIC is decoded by the
  system's libheif (Unix other than Apple's), the library is opened once
  and a handler is registered for the process's exit, which waits up to two
  seconds for decodes still running and then ends the process at once
  rather than let libheif's own teardown crash under them. On Apple
  platforms, a Core ML load that stalls past a minute turns the Neural
  Engine off for the rest of the process, for every context.

Everything else moves: the libraries, the Lensfun database, the camera
profile headers and the fonts to the context; the catalog's file readers to
an argument of opening a catalog; the thumbnail budget to the preview
cache; the exports in flight to the program that started them, so a
library's export is never deleted by another's cleanup.

### A safe API

No item of the library is `unsafe`, and using it needs none. The library
crate and `rawmakase-editing` forbid unsafe code (`forbid`, which no
attribute inside can lift), and so does every crate
that has none today. The engine forbids it too: the lint accepts what
`bytemuck`'s derive expands to for its GPU uniforms.
What is left is where the operating system or a decoder requires it, each
block with its `SAFETY` note: decoding's system HEIC decoders, AV1
interface, thread priority and cache record; `rawmakase-fs`; Core ML; one
memory-mapped font in export.

A crate over the library that uses a binding generator can only deny unsafe
code: napi-derive's expansion carries `allow(unsafe_code)`, which `forbid`
rejects, and UniFFI's scaffolding does the same. The reference apps say
`deny(unsafe_code)` and write none; the library crate keeps `forbid`.

### Errors a caller can act on

The library returns one error type. It says which kind of thing happened,
for the kinds a caller treats differently, and carries the chain of causes:

- cancelled;
- unsupported, with the reason (a CMYK JPEG; a HEIC on a system with no
  decoder, once its refusal keeps its type: it is made while the pixels
  decode, through the `image` crate, which keeps only the text);
- missing, and what: a file, a profile, a mask's raster (`Missing`, which
  gains a preset or a model once an operation of the library can miss
  one: none does yet);
- changed: the file is not the one the job was made for;
- exists: the destination is already there, and the call was not told to
  replace it;
- invalid: a recipe or setting that doesn't validate;
- anything else, as its message.

The crates under it keep `anyhow`, with a typed cause at each point a kind
comes from. Unsupported, a missing raster or model, and an install's
failures have one. Five are added before the library can tell them apart:
`Cancelled`, in `rawmakase-cancel` with a check that returns it; an invalid
recipe or setting; a file's identity that no longer matches; a profile or
preset that isn't there; a destination that already exists. Each carries the wording used today as its own
message, as `raster::Unsupported` does, and not as a context laid over a
second cause: the command line prints errors with their chain, and a chain
one link longer would print differently.

### Threads

The library's API is synchronous. Its types are `Send` and `Sync` where an
app would share them, and say so; long operations take a `Cancel` and
report progress through a callback; pixel work uses rayon's pools. The
guide says which threads it starts and when each ends:

- AI Denoise's worker, made by the context and owned by the app, which
  stops it through a call with a deadline;
- threads inside one call that end before it returns (the lanes of a batch
  export, a catalog's ingest readers);
- on Apple platforms, a thread that loads a model into Core ML, which the
  library stops waiting for after a minute and which then outlives the call.

The library adds no join in `Drop`. The export queue's worker and the
command line's service wrapper, which waits up to three seconds as it is
dropped, are the app's and the command line's, and are not in it.

### Editing is a crate above the model

`rawmakase-editing` owns editing a photo apart from any window: the edit
session (History, frames, gestures, save state) and what the tools do, in
plain types. It depends on `rawmakase-model` and `rawmakase-interop` and
never reaches rendering, decoding, the catalog or inference.

Neither existing crate could hold it and stay what it is. The model is what
an edit is, as values: a session is state that changes over time, with a
clock in its save state. Interop is file formats, and nothing here is one.

Tool math is split by what it is:

| Kind | Example | Owner |
| --- | --- | --- |
| A rule about a setting's values: limits, order, defaults, names, and reading them | Point Color's range handles, the curve splits' spacing, Duplicate's name and the group limit, a new spot's fallback source offset, a Red Eye correction's size from the last one, a raster mask's extent | `rawmakase-model`, beside the setting |
| What a tool does with a pointer, and the geometry it works in, whatever draws it | the wheel's fine drag and its lock to hue or saturation, crop handle resizing, the crop's aspect presets, the Straighten ruler, the crop guides' lines, brush stroke spacing, Before and After's transfers | `rawmakase-editing`, one module per tool |
| Drawing | colors, strokes, hit areas in points, anything in `egui` types | the app |

What needs the photo's pixels stays the engine's (where a spot's source is
found, where a pupil is). Positions and sizes cross the boundary as
`[f32; 2]` and `[f32; 4]`, as `model::image_frame` takes them. Masks' and
spots' long-edge units are `model::image_frame`'s `LongEdge` (once the
engine's `Space`), which the tools that use them reach there.

The second row is the part of this plan most likely to be shaped by one
toolkit. It is built tool by tool, when a second front end needs the tool,
and not ahead of that.

### The session's consistency is its own

The sequences the editor performs become session operations, so a second
front end cannot get their order wrong:

- **Opening a stored edit.** The recipe, its History, then clean; or
  protected, in each of the four cases the editor protects today: an edit
  that can't be read, a History that can't be read or is a newer release's,
  a mask whose raster is missing or the wrong size
  (`mask_assets::ensure_shaped`), and an AI Remove patch that is
  (`ensure_patches`).
- **A save, in two phases.** Starting one takes the snapshot, with a held
  gesture as the step it will become, and a ticket; finishing one with its
  ticket records the outcome, and counts only while that save is the one in
  flight. Neither touches History: leaving the photo ends a held gesture as
  its step before it saves. (*Corrected* from "counts a held gesture as
  changed … ends the gesture's step": see step 10's notes.) The save before
  navigation is the two phases around a write on the calling thread;
  autosave and the save with a deadline are the same two around the app's
  thread. A save that can't start is a failed one: a file that couldn't be
  identified when it opened, or no saver thread as the app closes. A photo
  that belongs to no catalog has nothing to save, and that is not a failure.
- **Whether autosave may run now.**
- **The save state's other transitions, each by name**: a failed save tried
  again at once after a relink; what was analysed from the photo stored in
  every History state, to be saved without a step; a starting edit that
  arrives after the photo opened, settled as clean; unsaved changes
  discarded. An Undo or Redo from the shared log marks the edit changed
  after `restore` or `set` (`src/app/shell/undo.rs:546`), and that mark does
  real work: `restore` compares the recipe with the log's target before it
  moves, and misses a move between two History states with equal settings
  and a state analysis brought up to date since. `restore` and `set` take
  the mark over by comparing what they did.
- **One way to set the settings as a whole as a named step**, right inside a
  frame and outside one, counting a change of masks. Today the caller must
  know which of `name_next_step` with `replace`, or `change`, fits where it
  stands, and the wrong one records two steps or none.
- **What is saved with the edit is written in one transaction**: the export
  options with the settings and History. (*Corrected:* nothing changes the
  export options while a photo is open, so they stay the document's and the
  save job takes them beside its target, not the session.)
- **Nothing outside the session sets its save state.** After the above,
  `save_state_mut` is left to tests (the crate's `test-support` feature).
- **A frame belongs to one load of one photo** (*corrected:* to one
  session, renewed as a photo's edit opens; see step 10), identified uniquely in the
  process, so a frame finished against the next photo's session records
  nothing.

### One way to change a recipe

A recipe is changed through `Photo::set` and the model's rule under it
(`model::edit::change_setting`), through the curve's methods, through the
recipe's switches (`set_hdr`, `set_ai_denoise`, the latter over the model's
`switch_ai_denoise`), and through the operations a photo gives (a profile,
a preset, Auto). A switch needs nothing of the photo; what a change needs
measured of it (Upright's corrections, a Straighten Auto) is measured by the
photo's operations on its full decode, and by the export for what is left,
through one owner (`edit::measure`). The edit session
of stage 3 is the stateful layer over those same operations, keeping
History and what is to be saved: it is not a second implementation of what
a change brings with it.

Where handles must correspond, the library checks: a render refuses a
recipe made for another camera's photo (`Invalid`), and Auto tone, Auto
white balance and a preset's Auto settings refuse an image that is not a
decode of that photo's file (`Invalid`). An edit handle
that owns its photo and recipe is not added unless an app needs one.

### One crate for what is downloaded on request

`rawmakase-model-install` becomes `rawmakase-install`: what RAWmakase
fetches when the user asks, checked and put in place in a folder its caller
names. It takes the record of a pinned file (`rawmakase-pack`'s, which
was the model's until 2026-11-30) and depends on the model and that
record alone. Lensfun's installer moves in beside the model packs' as a
second module, since it is no part of the engine and can't go into the model
or interop either: an HTTPS client brings `ring`, built from C, into trees
decoding shares.

The two modules share what is the same in both: the lock file and how it is
taken, how the HTTP client is built, and the bounded read. What differs
stays each one's own: Lensfun is HTTPS only, since the transport is its one
check, where model packs are checked against pinned digests; Lensfun gives
up on the lock after five minutes, where a model pack waits for the other
install; and each keeps its progress and its errors.

### A model's contract is apart from what runs it

AI Denoise has this: its service takes a loader. `rawmakase-selection` gets
the same shape: for each model, the input it is fed and what its answers
mean are functions of their own, and the ONNX Runtime session is one caller
of them. RAWmakase needs this itself to run the selection models on Core ML.

What a saved mask records of its model and its input has one owner: the
model's identity in the selection crate's manifest, the input's beside
`SELECTION_INPUT_VERSION` in the engine as functions of plain values, with
the app turning an extension's request into them. The texts are pinned by
tests before the move, since saved masks record them.

### Platform checks say what they mean

A check is `target_vendor = "apple"` when it is about Apple's frameworks,
and `target_os = "macos"` only for what macOS alone has. Every platform
switch has an arm that compiles everywhere and fails honestly: a HEIC on a
system with no decoder is refused with a reason. With folders, fonts, the
runtime's place and the computer's name given to the context, most of the
desktop-only assumptions the crates have today leave them altogether.

### The engine names its GPU backends

`rawmakase-engine` gets a feature per wgpu backend it renders with (`metal`,
`vulkan`, `dx12`; not OpenGL, which the renderer refuses), none on by
default. The library's `gpu-*` features turn them on, and so does the app
for the ones it ships. `ctx.renderer()` is always there. Without a `gpu-*`
feature the context has no GPU to configure and its renderers are the
CPU's: there is no way to ask for a GPU that was not compiled.

### Its users in the tree

A library only its guests use decays, so it has users in the repository,
and an operation joins only for one of them or for an embedder who names
it:

- `render` and `render-batch` are written over the library (step 20, early
  in stage 4). Their tests are its acceptance tests, and they are the
  headless binary's commands. `--tap`, which writes a stage of the
  pipeline, is RAWmakase's own tool and not a library's API: a tap run
  stays written on the engine from decode to file. The line of numbers a
  normal run prints comes from the decoded image's statistics.
- The example apps (`examples/embed`, `examples/electron`,
  `examples/swift`), each depending on the library and nothing else, as a
  stranger's would.

The desktop is not one of them, and won't be: it presents its frames as
textures and draws overlays, the monitor profile, the Navigator,
thumbnails and loupe samples, which the library's pixels don't carry, and
its render worker keeps its own scheduling. What the desktop and the
library share is below them: the crates, and one plain type holding the
handles both make from the configuration
(`rawmakase_decode::libraries::Libraries`: the libraries, Lensfun, Camera
Look's fits, the caches), which the desktop's `environment` module makes
and its jobs take, and which the context wraps. The desktop does not use the
library. (*Built, corrected* with step 20: the app crate depends on it, for
its command line's `render` and `render-batch`, and a rule in
`scripts/deps-closures.txt` keeps the desktop's modules off it.)

### RAWmakase does this work

The work is RAWmakase's own. Safelight's fork and copies are evidence of
what an embedder needs and a reference for how one solved it, not patches
to merge. Its part is to say whether a release lets it delete a copy, a
fork commit or a dependency on a crate under the library.

## What using it looks like

A sketch of the shape, not the names:

```rust
let ctx = Context::builder()
    .data_dirs([&app.data])
    .local_data_dir(&app.local)
    .cache(&app.cache, CacheLimits::default(), app.build_id())
    .build()?;

let defaults = ctx.raw_defaults(&app.raw_defaults); // the app's preferences, read
let photo = ctx.open(path, cancel)?;            // header, metadata, profiles that fit
let mut recipe = photo.starting_recipe(&defaults)?; // as the app opens it
photo.set(&mut recipe, Parameter::Temperature, 5200.)?; // white balance follows

let image = photo.decode(Decode::Full, cancel)?; // reads the file again each time
let pixels = ctx.render(&image, &recipe, Size::fit(2048), cancel)?;

photo.export(&recipe, &ExportRequest::new(out), cancel, |_| {})?;
```

With `edit`, a session holds the recipe, History and what is to be saved,
over the same operations. `ctx.renderer()` makes a renderer for a view, on
the thread that will use it, on the GPU when a `gpu-*` feature is on; a
small one-off frame (`ctx.render`) is the CPU's. Catalogs through the library
wait for an embedder who asks.

## Proof

A plan can't show that a design is good; only building on it can. So the
design is tested from outside, early, by programs that are not RAWmakase,
against measures that pass or fail. "Elegant" stays a judgment: the measures
bound it.

### The API first, as a prototype

Before any crate is refactored, the library's API is written as a thin layer
over the crates as they are, on a branch, and the first reference app is
built on it. The prototype still reads its folders from the environment
underneath, so it proves nothing about configuration or iPadOS; it proves
the shape. If an app built on it is awkward, the API changes while that
costs nothing. The refactor then makes the same API true, and how little the
reference apps' source has to change when it does is itself a measure.

### Reference apps

Three programs, each in `examples/` as a Cargo workspace of its own outside
the root one, depending on the library by path as a stranger's would:

- **`examples/embed`**: Rust, no interface, tested on the color-chart DNGs.
- **`examples/electron`**: a single-view editor in Electron. Open a photo;
  Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Temp and Tint; a
  point tone curve; Export; Undo and Redo once the library has `edit`. A
  Node addon over the library. The photo, its recipe and the renderer stay
  on the Rust side; what crosses is small: a parameter's id and value, a
  curve point added, moved or removed, the controls' current values and
  ranges back as JSON, and pixels as an RGBA buffer. A whole recipe is not
  sent on every change: it carries its profile's tables.
- **`examples/swift`**: the same editor in SwiftUI over UniFFI bindings,
  built for macOS and run in the iOS simulator.

They share nothing but the library. A helper both would want is an API the
library is missing. Both UI examples stay, since each proves a binding the
other doesn't. `examples/embed` gates every pull request; the Electron and
Swift examples run when their folder or `crates/rawmakase-core` changes,
and weekly.

### What each must pass

1. **One dependency.** Its manifest names one RAWmakase crate. No file is
   copied from `src/`, and nothing is forked.
2. **No environment, no `unsafe`.** It sets no environment variable and
   writes no `unsafe`, and denies it. What its binding generator expands to
   is the generator's.
3. **Small glue.** The Rust between the library and the interface is
   counted. The count after the prototype becomes a budget, and growing
   past it means the library is missing something.
4. **The desktop's pixels.** The app and `rawmakase render` export the
   same photo with the same saved recipe to a lossless format, in sRGB,
   each with an empty data folder of its own, and the decoded pixels are
   equal. Files are not compared: their metadata may differ.
5. **Live editing.** The time from a slider's change to pixels in the app
   is measured beside the same render called from Rust, returning pixels,
   on the same computer, photo, frame size and backend: the CPU from stage
   1, the GPU with its readback from stage 2. The render is also timed from
   inside the app, and each result records the frame's size. The prototype
   found the difference was not all the binding's: the same render took
   15–20% longer inside Electron's main process than in a plain Rust
   process (about a tenth longer in plain Node); stage 2 found the likely
   reason (step 7: new pages for each frame's buffers). A
   draft shows first when the full frame is slow. `examples/slider_benchmark`
   is not the baseline: it times a frame presented on the GPU, which an app
   that needs pixels doesn't get.
6. **Scheduling and cancellation.** Dragging fast queues nothing: the
   newest edit replaces the one waiting, and the running render finishes
   and shows, as on the desktop. A render cancelled because the photo or
   the view changed returns the cancelled kind and is never shown as an
   error.
7. **History across the binding.** Undo, Redo and whether there are unsaved
   changes come from the edit session.
8. **Features.** Its tree has no SQLite, no HTTP client and no ONNX Runtime
   binding.
9. **iOS.** The Swift app's test renders one photo in the iOS simulator in
   CI, which shows it runs there and not only that it compiles.

A measure is taken from the stage that makes it possible: 1 to 4, 6 and 8,
and 5 on the CPU, from stage 1; 5 on the GPU and 9 from stage 2; 7 from
stage 3.

### Three more tests

- **A cold start.** A programmer or an agent given the guide and the
  rustdoc, and nothing of the repository, writes the Electron app's Rust
  side. Needing to read a crate under the library is a failure of the API
  or its guide. It is cheap to repeat at every stage.
- **The command line.** `render` and `render-batch` written over the
  library (step 20), printing what they print today.
- **Safelight.** The count of its fork's commits, its copies and its
  dependencies on crates under the library, kept in the guide. The plan is
  done for an embedder when its author can bring each to zero, or one for
  the selection crate. Its author is asked to build on stage 2 and report
  what it lets them delete; the counts stay out of the guide until they
  answer.

## Work, in order

Each stage is a pull request of its own, and its steps are commits in it,
each a commit or a short run of them, in this order. Moves are mechanical
and separate from any change in behavior. Stage 0 proves the API's shape
before anything is refactored; stage 1 is a slice through the whole design,
so the design is proved on one path before it is spread.

### 0. The prototype

- The library's API over the crates as they are, and `examples/electron` on
  it, on a branch that is not merged: sliders, white balance, the tone
  curve and Export, on the CPU, without Undo and Redo, since the edit
  session is still in the app crate and nothing is copied out of it. The
  desktop's draft rule is in the app crate too, so the prototype shows a
  draft by a rule of its own, a fixed reduced size while a control is
  held: enough to try the shape of asking for a draft and then the frame,
  and replaced by the real rule in step 5. It reports measures 1 and 3 to
  6, the part of 2 that is about `unsafe`, and what the API lacked. Until
  step 2 a cancelled render is told apart by asking the `Cancel` it was
  given, as the app's worker does, and until step 4 measure 4's empty data
  folder is two variables set by the test (`RAWMAKASE_DATA_DIR` and
  `XDG_DATA_HOME`, since the older Linux folder is searched too). The plan
  is corrected from what the prototype finds before stage 1 starts.

  Built (2026-11-25), on a branch not merged. Measures 1, 2's `unsafe`
  part, 4 and 6 passed; 3 counted 679 lines of Rust glue and 152 of
  JavaScript that talks to the addon; 5 was taken (a 0.7 MP chart: 38 ms
  from a slider to pixels in the page, a 480-pixel draft 10 ms; a 24 MP
  photo at 1431×954: 85 and 10 ms). What it found is written into this
  plan: `open` takes a `Cancel`; decoding consumes the opened file and
  export needs it; the raw defaults are a value of the context; the
  parameters' names, reading and controls, the curve's results, the
  mailbox and stale-frame rules, RGBA, the sampled curve and the output
  size in step 5; the "exists" kind; the build id first in step 4; the
  decode's statistics; `deny` for binding crates; and why measure 5
  records the render's time inside the app.

### 1. One photo, start to finish

1. The guard: the check of environment reads and programs started, with
   today's list; `forbid(unsafe_code)` in the crates that have none, the
   engine as its uniforms allow; `docs/architecture.md` gains the rules (the
   app crate holds what needs a window; a library crate reads no
   environment and starts no program).

   Built. The check found 83 sites in 45 files and kinds; counting the
   ambient folders, which the plan's first list of patterns left out, is
   what makes it see the sixty-odd `data_dir()` calls. Twenty-one crate
   roots gained `forbid(unsafe_code)`, the engine's among them, and the
   extensions', the tools' and the remote worker's binaries.
2. Typed causes: `Cancelled` in `rawmakase-cancel`, an invalid recipe or
   setting, a file's identity changed, a missing profile or preset. Each
   has today's text as its message.

   Built. `rawmakase_cancel::Cancelled`, made by `Cancel::check` with the
   work's own wording, at every point decoding, the engine, export and AI
   Denoise's service stopped with a text; the RAW adapter turns the
   decoders' own `Error::Cancelled` into it, since nothing above
   `rawmakase-decode` may name `rawmakase-raw`. `rawmakase_model::error`
   holds `Invalid`, `Missing`, `Changed` and `Exists`, each printing what
   the error it replaces printed (its message, or the error it was made
   from with that error's causes), so a chain reads the same: an invalid
   recipe (`Recipe::validate`, its local edits too), export output or
   options (every refusal of `ExportSettings` and `ExportOptions`, typed
   where it is made, and an HDR export of an edit with HDR off); a missing camera profile named by
   settings and a missing saved naming preset; a photo's file changed since
   it was shown (export) or since its edit was saved (the catalog, and
   reading a stored edit); an export's destination and a new catalog that
   already exist. AI Denoise's failures reach export and the command line
   as one message, "AI Denoise: " and the chain, as before, except a
   cancelled run, which stays `Cancelled`. Merge to HDR, inference and the installer keep the
   cancelled and exists variants of their own error types, which the
   library maps where it shows them. An enhanced profile that is "missing
   or unsupported" stays untyped, since it may be either.
3. `rawmakase-core` with the context and its error type. The context holds
   the configuration's values and the two things that can be made from
   values today, the decode and AI Denoise caches from a folder and a
   limit; the rest of one photo's path joins it in step 4 and the optional
   parts in their own steps, as each is made explicit.
   The app's `environment` module; the app building the context at startup
   and its workers holding it. The guide (`docs/embedding.md`) and the
   listing of public items start here.

   Built. The context holds the cache folder, its limits and its build id,
   and makes the decode and AI Denoise caches from them; the other values
   join with the change that first reads them, so the context never offers
   a setting the crates under it still look up for themselves (the
   prototype's context recorded folders it couldn't honor). The build id is
   required and stored, and keys the caches from step 4's first change. The app's
   `Editor` holds the context and reads its decode cache from it; the
   command line's AI Denoise cache comes from the same `environment`
   module. The listing was read from rustdoc's JSON with a pinned nightly
   (`scripts/public-api.py`, tested on fixture crates beside it), in a CI
   job of its own, following re-exports into the workspace's crates;
   stage 2 removed it, since the API changes in every step and promises
   nothing yet, and it returns in stage 6. The crates' cache
   handles the app's workers need are in a `workspace` module behind a
   feature of that name, which only the app turns on, so they are no part
   of the surface; the library's own conversion from the crates' errors is
   private to it, so `anyhow` isn't either. The error kinds also read the
   crates' existing typed causes (a missing mask raster, patch or catalog
   asset; AI Denoise's `Unsupported`), keep a cancelled job cancelled
   whatever else its chain says, and keep their own kind through an
   `anyhow` error and back; "already exists" from the system is not taken
   for an existing destination, which is typed where it is refused (a
   destination taken between a check and a write among them). The map's
   tiles take the context's cache folder too.
4. Explicit inputs for the path one photo takes, one change each, each call
   site passing from the context. First the caches' build id and the
   default folder they return to: the key comes from `current_exe`
   (`decode_cache::build_identity`), which in an Electron app is Electron's
   own binary, so every build of an addon shares one key and reads another
   build's results. Then the lens profile library into
   `photo::open`; the camera profile library, with its header cache its
   own, with loading a look and the profile manager's and the community
   catalogue's lookups; the preset library and its layout file; the
   Lensfun database, through a handle that follows its folder; Camera
   Look's cache; the watermark folder; the fonts, with their cache the context's; a
   downloaded profile staged beside its destination; an export setting's
   default destination and the keyword sets' Lightroom folder, the last
   uses of `directories`.

   Built: every change above. The caches' build id first. A decode and an AI Denoise cache are
   made with the build they key entries by and the folder they return to
   when a chosen folder is given up (`set_folder(None)`), both from the
   context; the keys keep their form, and the desktop passes the
   executable's identity as before, so its entries are still read. The
   ambient check counts `build_identity()` calls now, and no
   longer counts a function's definition as a call to it.

   The lens profile library: `lens::lcp::Profiles`, a handle on the
   profiles in a set of folders that a clone shares, made by the context
   from its data folders (`ContextBuilder::data_dirs`), replaces the
   process-wide one, and every opener takes it (`photo::open`,
   `open_source`, `header_metadata`, `lens_profiles`, the editable
   preview, Camera Look's fit and default, the developer tools). The
   app's workers take it from the context when they are made or a job is
   captured; the Library gets it beside its AI Denoise cache, before
   anything is shown; the command line from the `environment` module's
   context. Opening a photo also names a lens a RAW gives only by its id
   (Pentax's, an older Nikon's) after the profile of that id, so a photo's
   info is read with the context's profiles too: the catalog session holds
   them, given with the Library's, and so do the naming and import readers.
   Merge to HDR, AI Denoise and its benchmark open photos with no imported
   profiles: they read the sensor data and the camera's EXIF, and take a
   lens name from the decoder only when a frame's EXIF can't be read.

   The camera profile library: `camera_profiles::ProfileLibrary`, the same
   kind of handle with its header cache its own, made by the context from
   its data folders, replaces the process-wide cache and the free functions
   that read the ambient folders. It lists and installs (`installed`,
   `listed`), loads a look over its base (`load`), fingerprints the library,
   finds Adobe's own profiles to import, and gives the profile manager its
   folder; the community catalogue's status takes it. In the app, a bundle
   of the libraries photos are opened and resolved with
   (`environment::Libraries`) travels where one did, through the Library's
   previews, Reference View, Merge to HDR and the command line.

   The preset library and its layout file: `presets::PresetLibrary`, made by
   the context from its data folders, lists the built-in presets and those
   installed in each folder's `xmp-presets`, and loads and saves the user's
   arrangement in the first folder's `preset-layout.json`. The Presets
   panel's scan, Manage Presets and the preset import's duplicate check take
   it from the context. Favorites stay where they are until step 16, which
   gives them their folder.

   The Lensfun database: `installed::Handle::Installed` now carries the
   folder it follows (the context's first data folder's `lensfun`) and the
   cache of what was read there; the process-wide cache, `installed::dir`
   and `installed::current` are gone. XMP presets, Copy and Sync's transfer
   and presets applied to a photo take a handle (the wrappers that took the
   ambient one are folded into the functions they wrapped). The raw
   defaults carry one (`DevelopDefaults::with_lensfun`), since a default
   preset may name a Lensfun lens; a Lightroom edit can't, being Lightroom's
   own settings, so it converts against none. In the app the Lensfun panel,
   the presets' thumbnails, Sync and Merge to HDR take the context's, and
   `rawmakase lensfun` installs into its folder.

   Camera Look's cache: `camera_look::cache::FitCache`, the folder fits are
   kept in (the context cache folder's `camera-look`) and the build they
   are keyed by, both from the context; with no cache folder a fit is made
   each time and kept nowhere. The default look of a photo without color
   data (`with_default`) takes it, and the `environment::Libraries` bundle
   carries it with the lens profiles, so the loader, the editable preview's
   build, the Library's previews, Sync, export, Merge to HDR and the
   command line fit through the context's. Develop's Fit Camera Look keys
   its "the file changed meanwhile" check by it too.

   The watermark folder: `watermark::Watermarks`, the folder presets and
   their images are saved in, or none, where nothing is saved and a
   graphic watermark's image is not found (never looked for in the working
   folder). The presets' listing, saving and deleting, a watermark's
   readying and its missing image take it; an export's batch and photo
   capture it. The library has no export operations yet, so the app's
   `environment` module makes it from the context's first data folder
   until step 15 gives the context its own.

   The fonts, with their cache: `watermark::fonts::Fonts`, the system font
   and the folders installed families are listed from, as given, holding
   the families once listed and each system face once read (the
   process-wide `FAMILIES` and system faces are gone); the watermarks
   carry it. The system font is given as a file, or as a function that
   finds a weight's face when it is first drawn: the desktop's, in the
   app's `environment` module, asks `fc-match` on Linux and reads
   `SystemRoot` on Windows, so the export crate starts no program and
   reads no environment variable. The app gives the font folders
   fastframe-fonts finds, which the export crate's copy of that lookup
   (`watermark/font_dirs.rs`) matched, a test said; the copy is gone, and
   the export crate with it no longer depends on `directories`. The app
   makes its watermarks once, so the fonts are listed once, as before.

   A downloaded profile is staged in a hidden folder beside its
   destination, not in the system's temporary folder, and installed from
   there through the same import as a chosen one.

   An export setting's Desktop and Pictures destinations resolve against
   the user's folders as given (`export_settings::UserFolders`), passed
   where a target, a base folder or a batch's plan is worked out; without
   one, that destination has no folder, as a Folder destination has none
   until chosen, where it used to be a folder of that name in the working
   folder when even the home folder was unknown. The desktop finds them
   in its `environment` module (user-dirs.dirs on Linux, the shell's known
   folders on Windows) at each use, as before: stage 1 found them once at
   startup, which missed a folder moved while the app ran, and stage 2 put
   the asking back.

   The keyword sets' folders: `keyword_sets::KeywordSets` has no default
   that reads the environment; without its own folder it lists the
   built-in sets and Lightroom's and saves none. The app's libraries
   bundle carries the data folder's `Keyword Sets` and Lightroom's folder,
   found in the `environment` module, to the Library's panel, which reads
   its sets again when they change. With it the interop crate no longer
   depends on `directories`, and no library crate calls it.

   GPU export, which landed on `main` while this was built, read
   `RAWMAKASE_EXPORT_GPU` in the engine (`ExportBackend::new` and
   `from_env`); the ambient check listed it when the branch moved onto
   it, and the switch now comes from the caller
   (`ExportBackend::with_switch`, read by the app's `environment`
   module), its cancelled renders typed as `Cancelled` too.
5. The library's operations: opening, with a `Cancel`, since opening a
   rendered file decodes it, and a RAW the decoders don't support refused
   as unsupported (the RAW adapter turns `rawmakase_raw`'s `Unsupported`
   and `NotRaw` into a typed cause, as it does its `Cancelled`); decoding
   and its statistics, the photo handle
   opening its file again for each decode; starting recipes from the
   context's raw defaults; presets with measures, Auto; changing a recipe
   by parameter, with what that needs of the model: a name for each
   parameter, its value read through `&Recipe` (today `ParameterId::ALL`
   is `cfg(test)`, and `value_mut` is the only way to a value), and a
   control's description, its range, step, scale, value and text, with
   Temp's reciprocal mapping moved from `src/app/ui/widgets.rs` to the
   model and a step for the sliders that state none; the curve's methods
   saying what they did (`ToneCurve::insert` returns an index even when
   the curve is full at 32 points and nothing was inserted, and
   `move_point` ignores an index out of range); the mailbox and the
   stale-frame rules, RGBA frames, the curve sampled for drawing and a
   decoded image's output size at a view's size; a renderer on the CPU (the whole photo, a region, and the
   draft rule, moved from the app's worker to the engine and kept per
   view, since the app's worker renders several views with one renderer,
   and told whether a frame still has finishing to do after it, which the
   rule counts today only for a frame presented on the GPU), and with
   `export` writing
   files, HDR masters and gain maps among them, from the photo and with the
   destination as an argument (interop's `ExportSettings` is the Export
   dialog's type, and the library's call reads no default destination from
   it, so it needs nothing of step 4's last change); `examples/embed` tested on the
   color-chart DNGs in `tests/corpus/charts`, and `examples/electron` moved
   from the prototype onto it. `scripts/crate-closures.sh` keeps the root
   crate, the GUI crates (`emath` and `ecolor` named too), rfd and the
   extension host out of the library's tree and, read from each example's
   own workspace, out of theirs. Each example declares a workspace of its
   own, commits its own `Cargo.lock`, and is formatted and linted in a CI
   job of the examples' own, apart from the app's, where they also build,
   test and take their measures. The script's search for `rawmakase_raw`
   reads tracked files, so an example's build and Node folders are not
   searched: today it walks `examples/` on disk, `target/` and
   `node_modules/` with it, and this step, the first to add an example
   workspace, fixes that.

   Built so far: a RAW the decoders don't read. The RAW adapter types
   `rawmakase_raw`'s `NotRaw` and `Unsupported` as `raw::Unsupported`,
   with the decoders' wording, and the library's error gives it
   `ErrorKind::Unsupported`.

   What a front end needs of the model: every setting has a name
   (`ParameterId::name`, as `midi.json` and the control socket already
   spelled their fourteen, which now take theirs from it, and `named`),
   `ParameterId::ALL` is public, a value is read through `&Recipe`
   (`value`, made with `value_mut` from one table so the two can't
   disagree), and `ParameterId::control` describes a slider: its range,
   what a recipe may hold, its step (`Descriptor::step`, a drag step or
   one unit of the last decimal shown), its scale and its value and text.
   Temp's reciprocal mapping is the model's `params::Scale`, which the
   app's sliders use. `ToneCurve::insert` says whether it added a point,
   found one there or found the curve full (`Inserted`), and `move_point`
   whether there was a point to move; the app's curve behaves as before.

   The draft rule, moved from the app's render worker to the engine
   (`develop::draft`): `Drafts`, kept per view, says whether a render
   starts with a draft (while that view is edited, unless its last full
   render was quick) and is told how each full render went, how long it
   took and whether it was finished with nothing left to do; the app tells
   it a frame presented on the GPU is finished and one read back is not,
   as it counted before. `draft_edge` sizes a whole-photo draft.

   The library's operations: `ContextBuilder::raw_defaults`, and a photo
   started from them; `Context::open` (a RAW's metadata and the profiles
   that fit, its Camera Look fitted through the context's cache, a rendered
   file decoded) and `Photo::decode`, which keeps no RAW's bytes, reads the
   file again and refuses one changed since it was opened
   (`ErrorKind::Changed`); `Image` with its statistics and its size at a
   view; `Photo::set`, `value` and `control`; `Context::presets`,
   `load_preset` and `Photo::apply_preset` with the decode's measures;
   `auto_tone` and `auto_white_balance`; a CPU `Renderer` that keeps the
   draft rule per view (`draft_due`, `render_draft`); RGBA frames;
   `ToneCurve::sampled` for drawing the curve; `Mailbox` and `Shown`; and,
   with the `export` feature (on by default), `Context::export` through
   the export crate's job, HDR masters and gain maps among what it writes,
   to the file it is given. The export job's decode cache is now optional
   (`job::Photo::cache`): the library's context may have none, and the
   desktop's default is its own folder. The re-exported `ExportSettings`
   still carries `load` and `save`, which read the desktop's file in the
   data folder (counted by the ambient check) until step 15 gives them a
   path.

   `Photo::save_recipe` and `Context::load_recipe`, a RAWmakase preset as
   `rawmakase render --recipe` reads it, which the fourth measure needs and
   the plan's list didn't name. `examples/embed`, a workspace of its own
   with its own lock file, opens, renders and exports every chart DNG, and
   its ignored test (run by CI's "Reference apps" job and `make check`,
   once the desktop's binary is built) compares its export with
   `rawmakase render`'s. `scripts/crate-closures.sh` searches the files Git
   keeps or would keep, and checks each example's tree from its own lock
   file: one RAWmakase crate, and no app, GUI, C imaging library, SQLite,
   HTTP client or ONNX Runtime binding.

   `examples/electron` moved from the prototype onto the library, a
   workspace of its own with its own lock file. Its render thread is now the
   library's `Mailbox` (`take`, then `take_within` after a draft), the
   library's draft rule (`Renderer::draft_due` and `render_draft`) and
   `Shown`, numbered by the mailbox, in place of the prototype's own
   single-slot mailbox, its stale-frame checks and its fixed-size draft
   while a control was held, which is gone from the addon and the page with
   its `hold` call. Its controls come from `Parameter::named` and
   `Photo::control`, its curve from `Inserted` and `ToneCurve::sampled`,
   and its export from the photo, replacing the file the user chose. The
   glue (lines that are neither blank nor comments) is 614 lines of Rust
   (679 in the prototype) and 149 of JavaScript that talks to the addon
   (152); measure 4 passes on three chart DNGs, and its Rust side is checked
   in CI (since stage 2 by a workflow of its own, `electron-example.yml`).

   What the port found missing, settled since (see the revision below):
   the render thread's loop (take an edit, render the
   draft if one is due, wait for quiet, render the frame, drop a cancelled
   render, rebuild the renderer after a panic, filter with `Shown`) is the
   same for every front end and still 171 lines of the example's, so by the
   reference apps' rule it is the library's to give; the quiet time after a
   draft is the app's guess (50 ms), as the desktop waits none; and no
   chart DNG is large enough for a whole photo's draft, so the real rule is
   tested on a fake renderer only. Measure 5 was taken on a loaded machine
   (the chart at 970 × 742 on the CPU: about 35 ms in Rust, 63 ms inside
   Electron's main process, 78 ms from a slider to pixels in the page) and
   is to be taken again on a quiet one before the 15–20% gap is explained.

   What the library's review found its error kinds don't yet tell apart,
   left for a change of typed causes of its own (stage 3's foundation): a
   rendered file the decoders can't read and a HEIC with no system decoder
   are `Other`, not `Unsupported`; a region outside the photo, a recipe or
   preset file that doesn't parse or comes from a later release are
   `Other`, not `Invalid`. Stage 2 typed three others the docs promised: a
   profile for another camera (`Invalid`), a preset's refusal of a
   selection mask (`Invalid`) and sensor data RAWmakase can't develop
   (`Unsupported`). An export reads the camera's EXIF
   from the file after the photo was decoded, as the desktop's does, and
   checks the file again only through AI Denoise; exports capturing their
   files whole are steps 13 and 15's.

   Revised after stage 1's review. The surface is closed: every type an
   item names is the library's or one it re-exports, which
   `scripts/public-api.py` checked while it lasted (stage 2 removed it). `Recipe`,
   `Parameter` (made from the model's one table, `with_parameters!`),
   `Preset`, `Applied`, `Metadata`, `Profile`, `RawDefaults` with its
   choices, and `ExportSettings` (only what an export honours: its folder,
   naming, watermark and Send To were the dialog's, and its `load` and
   `save` read the desktop's file) are the library's own; the listing went
   from 823 items to 555. The raw defaults left the context for
   `Context::raw_defaults` and `Photo::starting_recipe`'s argument. The
   render loop the port found missing is the library's `RenderLoop`, with
   the worker's tests over a held renderer; the quiet time is
   `RenderLoop::QUIET` (50 ms), an app's to change, and follows the input's
   pace, not the renderer's. A full decode the app holds (one
   `Photo::decode` made, which the cache keeps) is used again by the next
   full decode and the export, through the same context. The library's
   `ExportSettings` refuses what the desktop's would clamp (quality,
   size limit, long edge, resolution), and a render loop's job whose photo
   or view is gone reports nothing, its failures included.

   Opening still reads a RAW whole for its facts. The header read the
   desktop's photo info and Sync use leaves a maker note, a DNG's private
   data or a Sony SR2 directory beyond its first 512 KB unread, as zeros,
   where white balance, the lens and the camera's crop come from; the
   dataset's check compares only photo info. Reading the header alone
   waits for a dataset check that the facts an edit starts from (white
   balance, lens, crops) are the whole file's for every camera. What the library
   repeated of the crates under it is theirs: the full-size decode with
   its cache (`FullSize::recovered`, which the export job uses too) and an
   export's checks before a decode (`export::check_destination`, made
   public with typed causes, and `job::check`, which `job::run` calls
   first). `Renderer::draft_due` still starts over when the image or the
   Fit size changes: the frame for a new decode or size is not an edit, and
   the next edit drafts by the new frame's time.

### 2. Platforms and the GPU

6. Apple platforms: decoding's ImageIO table and the four switches in
   `raster/heic.rs`; AI Denoise's preferred provider.

   Built. ImageIO's dependencies and its module are Apple's
   (`target_vendor = "apple"`), as are `decoder`'s arm and the read of the
   whole file a system decoder takes from memory, so a HEIC decodes on iOS
   as on macOS; its failures name macOS on a Mac and "the system" on
   Apple's others.
   AI Denoise prefers the Neural Engine on any Apple Silicon but the iOS
   simulator's (`target_abi = "sim"`), which runs on the Mac's CPU. The
   library's crates check for `aarch64-apple-ios` and
   `aarch64-apple-ios-sim` without an Apple SDK; AI Denoise's crate needs
   one, since it still reaches the installer's HTTPS client and `ring`'s C
   (step 17 cuts that), and is checked only where Xcode is.

   Proved on a Mac (2026-11-28, Xcode 27.2, Rust 1.100.1): before the step,
   `main` didn't compile `rawmakase-decode` for either iOS target (no
   `pixels` for a HEIC, and a `decoder` with no arm that returned). After
   it, the library with no feature, its default, `workspace` and all of
   them, and AI Denoise's crate, build with their tests for macOS,
   `aarch64-apple-ios` and `aarch64-apple-ios-sim`. Decoding's tests, its
   HEICs through ImageIO among them, the library's and AI Denoise's pass on
   macOS and, run in an iPad simulator, on iOS's ImageIO too. Two things
   the switches had missed: AI Denoise's runtime is looked for as a
   `.dylib` on every Apple system, not only macOS (a test failed in the
   simulator first), and one AI Denoise test makes a pipe with the
   `mkfifo` program, which iOS lacks, so it runs only where there is one.
   Nothing ran on a device, and the real AI Denoise model was not run
   (no model or ONNX Runtime on that Mac).
7. The engine's backend features and the GPU's options as values, the
   library's `gpu-*` features, renderers made by the context, and
   `examples/embed` and `examples/electron` turning on their target's. A
   renderer gives a frame as pixels (a texture on the app's own device was
   built and is deferred, below).
   Measure 5 decides whether pixels need a second path, finished on the
   GPU and read back as 8-bit, in place of today's float readback and CPU
   finish. The DirectX shader compiler's folder is one of the options:
   since #1254 the engine loads `dxcompiler.dll` from beside `current_exe`,
   which in an Electron app is Electron's own binary, not the addon's
   folder. Main's lookup came with its environment reads, which
   `scripts/deps-ambient.txt` counts until this step removes them.

   Built on Linux (Vulkan); Metal was measured on a Mac after it, below.
   The engine has `metal`, `vulkan` and `dx12`, none on by default, and the
   app turns on all three, as eframe already compiled them. How the engine
   opens a device is a value, `develop::gpu::Options` (backends, flags,
   power preference and the backends' options, DirectX 12's compiler among
   them), which the previews' `Processor`, `PreviewRenderer::with_gpu` and
   the export backend take, the last when it first renders on the GPU. The
   desktop's `environment::gpu_options` reads wgpu's variables and makes
   the Windows choice (#623, #768) and the DXC beside the executable
   (#1254) as the engine did, so the engine reads no environment and the
   ambient list loses its ten GPU entries. The standalone preview and
   export devices now take the window's flags and power preference from
   wgpu's variables too, where they used wgpu's defaults; with none set
   nothing changes. wgpu is built with `std`, which only eframe turned on.

   The library's `gpu-metal`, `gpu-vulkan` and `gpu-dx12` turn the engine's
   on. With one, `ContextBuilder::gpu` takes `Gpu::Open(GpuOptions)` (the
   backends among those compiled, `GpuBackend`, flags, power preference and
   DXC's folder, `dxc_dir`, never the executable's), the default, opened
   once when the first renderer is made and shared by every renderer, each
   backend tried in the order given (wgpu's own order is fixed; by default
   DirectX 12 before Vulkan, as the desktop tries them, #623), DirectX 12
   again with FXC when DXC fails, as the desktop's choice does;
   or `Gpu::Off`. The
   renderers `Context::renderer` makes render on it, and on the CPU what
   the port doesn't cover (`Frame::on_gpu`). A frame as pixels is finished
   on the GPU and read back as 8-bit RGBA (the engine's `Display::pixels`):
   measure 5 decided it, below. The engine checks a frame against the
   device's textures before presenting it, and
   against its buffers before finishing it, so one too large is finished on
   the CPU without turning the GPU off. A one-off frame (`Context::render`)
   of up to a megapixel is the CPU's, and a larger one a new GPU
   renderer's: a renderer on the GPU compiles its shaders for its first
   frame, which on a 24 MP ARW on the Radeon 780M made a new GPU renderer
   404 ms at 512 pixels against the CPU's 339, about even at 1536 pixels
   (423 and 442), and 512 ms in full against the CPU's 1,759; a kept
   renderer's frame takes a few milliseconds. A device
   lost or destroyed is not recovered (renders on it fail, and may panic in
   wgpu): an app makes a new context, and the engine's recovery is left for
   later. `RenderLoop` gives pixels.

   Deferred: a frame as a texture on the app's own device. It was built
   (`Gpu::Device`, `Renderer::present`, `present_draft`, `Presented`, a
   frame's texture kept while the app held it, a CPU frame uploaded, and
   `reconfiguring_surface` for an app sharing its device) and removed before
   it landed: no example or app called it, Electron and a SwiftUI app can't
   draw a wgpu texture, and pixels finished on the GPU take about 5 ms.
   Bringing it back, for an app that draws with wgpu on its own device and
   asks for it: the engine's presenting is the desktop's and stays; the
   library would hand the context the app's device, pass the textures of
   the frames the app still holds as the engine's `drawn` on every render,
   pixels included, upload what the CPU renders with the device's limits
   checked, refuse an OpenGL or software adapter, and expose the surface
   lock; the commit that removed it (step 7) holds the code and its tests.
   `examples/embed` and `examples/electron` turn on their target's backend;
   the Electron app passes the addon's folder as DXC's and says on the page
   whether a frame came from the GPU. CI builds the library with each
   backend alone and with all three, and tests it with all three, on a
   runner with no GPU, where the GPU's own tests are ignored.

   Measure 5, on this plan's Linux machine (AMD Ryzen 7 8745HS, Radeon 780M
   over Vulkan; other work running, load average 4 to 13 on 16 threads),
   medians of 30 to 40 Exposure changes. The pixels' path first: on a
   24-megapixel Sony ARW at 1431 × 954, the float readback finished on the
   CPU took 13.1 ms (33.9 ms with grain and a vignette, which the CPU
   finishes) and the frame finished on the GPU and read back as 8-bit 4.7
   ms (5.1 ms); at 2560 px, 56.9 ms (124.4) against 9.9 ms (10.7). So
   pixels take the second path. The loupe's existing readback, repacked to
   RGB on the CPU, took 17 ms, which is why the RGBA one is its own. The
   desktop's frame, presented, is the GPU's texture and needs neither.

   | Photo, frame | Device | Rust render | Inside Electron's main process | Slider to pixels in the page |
   | --- | --- | --- | --- | --- |
   | Chart, 970 × 742 | CPU | 24.8 ms | 29.5 ms | 36.0 ms |
   | Chart, 970 × 742 | GPU | 3.4 ms | 4.1 ms | 10.9 ms |
   | ARW, 1064 × 709 | CPU | 33.4 ms | 38.4 ms | 45.2 ms |
   | ARW, 1064 × 709 | GPU | 3.7 ms | 4.4 ms | 11.5 ms |

   The Electron figures are the probe's with Chromium at a scale factor of
   2, which makes its view 970 and 1064 px wide (at 1 it is 573). No draft
   was shown at these sizes: every full frame was quick. Stage 1's CPU
   measure (35 ms in Rust and 63 ms inside Electron, on a loaded machine)
   comes out at 25 and 30 ms. The 15–20% the render takes longer inside
   Electron's main process stays, and is the same on the GPU, where the
   render's own work is a few milliseconds of readback and copies; making
   glibc map every large allocation afresh (`MALLOC_MMAP_THRESHOLD_`)
   reproduces it in plain Rust (24.9 to 28.2 ms on the CPU, 4.0 to 4.8 ms
   on the GPU). So the difference is most likely the cost of new pages for
   each frame's buffers, as Chromium's allocator, which replaces `malloc` in
   Electron's main process, gives blocks that large; it is not the
   binding's. That the allocator does so inside Electron was not itself
   measured. The rest from a slider to the page (about 7 ms) is IPC to
   the page and a canvas draw.

   The library's DirectX 12 code compiles in CI's Linux job, and the
   desktop's in its Windows job; DXC from `dxc_dir` and the library on
   DirectX 12 run nowhere yet. Three of the engine's GPU tests fail on the
   Radeon here before and after this step: two exceed their tolerances (an
   HDR master by 0.0028, a 16-bit export by 39 levels against 32) and one
   needs a private profile.

   On Metal, on a Mac (2026-11-28; a 16-inch MacBook Pro, MacBookPro18,1,
   M1 Pro with 32 GB; a browser and the desktop open, the load average
   falling from 20 after the builds to about 10 during the runs). The
   engine's GPU tests with `metal` pass, the Radeon's two tolerance
   failures among them, all but the one that needs a private lens profile:
   it stops at once without `RAWMAKASE_LCP`, as the same test on `main`
   does. The library's tests with `gpu-metal` pass on macOS, the eight its
   `gpu` module had then among them (five since the texture path left), and, run in an iPad simulator, on the simulator's
   Metal too once the engine asked for no more than the adapter has: the
   simulator allows 15 inter-stage shader variables to wgpu's default 16,
   and refused the device, which failed the five tests that need a GPU
   (`required_limits` now lowers wgpu's defaults to the adapter's). The
   library builds with `gpu-metal` for both iOS targets, and CI checks
   both.

   Measure 5 on Metal, medians of 35 to 40 Exposure changes, the Rust bench
   with 30 ms between them:

   | Photo, frame | Device | Rust render | Inside Electron's main process | Slider to pixels in the page |
   | --- | --- | --- | --- | --- |
   | Chart, 970 × 742 | CPU | 42.3 ms | 45.2 ms | 47.4 ms |
   | Chart, 970 × 742 | GPU | 8.5 ms (4.4 back to back) | 3.7 ms | 6.0 ms |
   | 20 MP Sony ARW, 1824 × 1026 | CPU | 142 ms (240 with the draft first) | 150 ms | 253 ms, drafts shown |
   | 20 MP Sony ARW, 1824 × 1026 | GPU | 15.7 ms | 9.8 ms | 14.7 ms |

   The ARW is another than the Linux machine's, and 16:9, so Chromium at a
   scale factor of 2 shows it 1824 px wide. A frame presented on the GPU,
   the desktop's (`examples/slider_benchmark`, back to back), took 4.9 ms
   on the chart (6.9 for Exposure), beside 4.4 ms for the same frame as
   pixels read back as 8-bit, back to back in the Electron example's bench:
   two benches, so the readback's own cost isn't isolated, but nothing says
   it is large on an M1 Pro. On the GPU the plain Rust process is the
   slower one, most likely the GPU's clock rather than the library: the
   chart's frame takes 4.4 ms back to back, 5.7 with 5 ms between edits,
   8.5 with 30 and 9.9 with 100, as an idle GPU would slow down between
   them, where Electron's compositor keeps it busy; the clock itself was
   not read. On the CPU the render takes about 6% longer
   inside Electron's main process (45.2 to 42.3 ms, 150 to 142), not the
   15–20% of the Linux machine, which fits that gap being glibc's pages,
   though that was not measured here either.
8. `examples/swift`, and CI on the macOS runner: the library checked for
   the device target, `aarch64-apple-ios`, with the features it has then,
   each feature added later joining the check; and built for the
   simulator's, `aarch64-apple-ios-sim`, for the Swift app's test, which
   renders one photo in the iOS simulator. Nothing runs on a device. When
   AI Denoise joins (step 17), the simulator is not taken for a device
   with a Neural Engine.

   Built. `examples/swift` is the Electron example's editor in SwiftUI: a
   workspace of its own with its own lock file, whose Rust side
   (`src/editor.rs`) depends on `rawmakase-core` and UniFFI and is shown to
   Swift through UniFFI's proc macros, built as a static library per target
   into an XCFramework with the generated Swift (`scripts/build.sh`,
   neither committed). A Swift package holds the model, the views, a
   SwiftUI app that builds for macOS and iOS, and tests that open a color
   chart, render it, change Exposure and export through the model the
   window uses, on macOS and in the iOS simulator
   (`scripts/test-simulator.sh`, an iPad Pro when installed). A slider's
   position maps to its value through the library's `Scale`, which the
   binding exports, where the Electron page wrote Temp's mapping in
   JavaScript. CI: the macOS job also checks the library without its
   default features for both iOS targets, and with step 7 with
   `gpu-metal`, on every pull request. A workflow of its own ("Swift
   example") formats, lints and tests the Rust side, builds it for macOS
   and the simulator, and runs the Swift tests on macOS and in the
   simulator; after the review of stages 1 and 2 it runs, as the Electron
   example's does, only on the pull requests that change the example, the
   library crate or the workflow, weekly and on demand, where
   `examples/embed` stays on every pull request and in `make check`
   (`make check-examples` runs all three). Measures: one RAWmakase crate,
   checked from its lock file; no environment variable set and no
   `unsafe` written, in Rust (`deny`, as UniFFI's expansion allows it) or
   in Swift; 471 lines of Rust glue (the Electron example's, for the same
   editor, 531 now) and 206 of Swift that talk to the binding, the views
   185; and the ninth: the chart renders in the iOS simulator. There is no
   Xcode project, so no app bundle for an iPad or iPhone: the simulator
   runs the tests, not the window. (*Corrected* after the plan: the
   example has an iPad and iPhone app now, `App/RAWmakase.xcodeproj`, which
   CI builds for the simulator and `scripts/run-simulator.sh` runs there;
   it has still never run on a device.) With step 7 the example turns on
   `gpu-metal`, as the other two turn on their target's backend: Metal is
   the only one Apple's systems have, and the simulator test then renders on
   it (the iOS simulator's Metal on a Mac) where the system gives one, and
   on the CPU where not; each frame says which.

   The cold start, taken for the first time with this example: an agent
   (Claude Sonnet 5.5) given the guide, the library's rustdoc and a chart
   DNG, and nothing else of the repository, wrote this app's Rust side over
   UniFFI in about five minutes, 318 lines, its tests (a frame at 400
   pixels, Exposure brightening it, a TIFF exported) passing, and read no
   crate under the library. What it found missing or wrong, for the
   library's next change of docs: `Control`'s fields link to the model's
   `ParameterId::name` and `Descriptor::step`, which an app can't see;
   `ToneCurve::remove` says nothing of what its `bool` means or whether an
   end can go; the guide doesn't say a `RenderJob`'s `cancel` is set only
   when its photo or view goes, not for a newer edit, nor how an app
   cancels an `open`, `decode` or `export` (with its own `AtomicBool`),
   nor that `Recipe`, `Frame` and `Control` are `Send` and `Sync` and
   `Photo` isn't `Clone`; and the parameters' names are shown only by two
   examples.

### 3. Editing

Steps keep the numbers the notes above cite; each stage lists them in the
order they are done.

The foundation, first, before the session work. **Built** (2026-11-28,
stacked on stage 2); what was done and where the code corrected the plan
follows each item.

- One plain type holding the handles made from the configuration (the lens
  profiles, camera profiles, presets, Lensfun, Camera Look's fit cache, the
  decode and AI Denoise caches), in a crate under the library, which the
  desktop uses directly and `Context` wraps privately. `rawmakase-core`'s
  `workspace` module and feature and the app's `environment::Libraries`
  are deleted, with the forwarding layers and the three `expect`s in
  `src/environment.rs`.
  *Built:* `rawmakase_decode::libraries::Libraries`, in decoding as the
  lowest crate that can name every handle (its caches and Camera Look's
  fits are decoding's, the presets interop's, the rest the model's). The
  decode and AI Denoise caches gained a cache-less form, as Camera Look's
  fit cache had, for a context without a cache folder. The desktop holds
  the bundle and no `Context`, and no longer depends on `rawmakase-core`.
  Keyword sets left the bundle for the editor, which gives them to each
  Library; watermarks and fonts, the user's folders and the GPU's options
  stay the `environment` module's, each made where it is used.
- `Library::new` takes the libraries, and `set_libraries` goes: today the
  Library is built with empty ones and filled by a setter, which a read
  before it would miss.
  *Built:* with the keyword sets, and the AI Denoise cache and the map's
  cache folder, whose setters went too; a test catches a catalog job's
  Library before the editor receives it.
- The command line builds one context: `ai_denoise.rs` and
  `raw_defaults.rs` take the caller's instead of building their own.
  *Built, corrected:* the command line uses no operation of the library
  either, so it holds no context: it makes its libraries once, which both
  helpers and the desktop it starts take. A context joins it with step 20.
- The library's API: export takes a request value in place of seven
  positional arguments and a bare `bool`, is reached from the photo so no
  second context is passed, and returns its notice as a type; `View::Fit(0)`
  becomes a named full-size view; `Missing` says what is missing (a file, a
  profile, a preset, a model); the failures still reported as `Other` get
  their kinds; Auto tone and Auto white balance refuse an image that is not
  the photo's decode.
  *Built, corrected:* `Photo::export(recipe, &ExportRequest, cancel,
  progress)` returns `Option<Notice>`; `View::Full`, with `Fit(0)` refused;
  `ErrorKind::Missing(Missing)` with a `File`, a `Profile` or a `Raster`:
  nothing the library runs can miss a preset or a model yet, so they are
  not variants. The readers' refusals of a file kind they don't read (an
  AVIF or HEIF image needing what they don't apply) became `Unsupported`:
  by a count of failure sites on the path (`bail!`, `anyhow!` and
  `ensure!` against typed causes, outside tests, in the RAW decoders,
  decoding, the engine, export and the library), 257 typed and 292 untyped
  before, 268 and 284 after. What stays `Other`
  is a damaged or truncated file, an encoder's or the GPU's failure, and
  the crates' own invariants, which a caller can only show; and a HEIC on
  a system with no decoder, refused while its pixels decode, through the
  `image` crate, which keeps only the message. Auto's refusal covers a
  preset's Auto settings too.

10. The session operations, in place in the app crate, one change each:
    opening a stored edit with its four protections; the two-phase save,
    under the save before navigation, autosave and the save with a
    deadline; autosave's readiness; the four other transitions, with
    `restore` and `set` marking what they changed; export options into the
    session, after which `save_state_mut` is removed; the whole-recipe step,
    taken up by Paste, Reset and Before and After; the frame's load. They
    hold `AGENTS.md`'s rule that session operations keep edits, History and
    dirty state consistent, and need no library.
    *Built, corrected* (2026-11-29): `EditSession::open` takes an `Opening`
    (the settings and what is `Stored`: nothing, an edit with its History, or
    an edit that can't be read) and protects in the four cases; `begin_save`
    returns what to write with a `SaveTicket`, and `finish_save` takes the
    ticket, so a result counts only while its save is the one in flight (not
    after the edit opened again, its changes were forgotten, or another save
    began); `fail_save` fails a save that can't start without a snapshot;
    `Editor::start_save` puts them in front of the save before navigation,
    autosave and the save with a deadline; `autosave_due`; `settle_start`,
    `forget_unsaved_changes` (Close without saving, and a Sync reopening the
    photo), which leave a protected edit protected, `retry_save_now` and
    `store_analysis`, which saves only when something was stored and now
    takes Guided's solution too (`analysed_mut` went); `restore` marks a
    move of History as well as of the settings, and the editor's
    unconditional mark after an Undo went; `replace_as_step`; and `owns`,
    the frame's session. Where the code corrected the plan:
    - *Nothing changes the export options* while a photo is open: the
      per-photo options are only read and written back. They stay the
      document's, captured into the save job beside its target, and the edit
      frame's check of their change, which no control could make, is
      deleted, as is the plan's test of "export options changed alone".
    - *A save does not end a held gesture.* Leaving the photo ends it as its
      step first, then saves: a drag is never split by a save made while it
      is held (the library's Save during a drag), and a save that fails on
      leaving keeps the step, still to be saved, where it kept the drag held.
    - *A frame belongs to a session, not a load.* Each session has an
      identity unique in the process, renewed when a photo's edit opens; a
      load given up while the photo stays (quitting, a file moving) keeps
      its frame, since the edit is the same.
    - *The whole-recipe step took more callers*: a Lightroom History step,
      a snapshot and the preset Amount besides Paste, Reset and Before and
      After. A preset loaded from a file stays a `replace` and a commit,
      since its analysis is stored between them. A Reset of settings already
      at their defaults had left "Reset Settings" to name the next edit;
      `replace_as_step` leaves no name when nothing changes.
    - Autosave's readiness went in with the two-phase save, which it gates.
9. `edit_session` moves to `rawmakase-editing`, with its tests, so the
   crate's boundary holds what step 10 established.
   *Built:* the crate depends on the model and interop alone, which
   `scripts/deps-crates.txt` holds; the app re-exports it as `edit_session`,
   so none of the app's code changed. What only a test may do (set up the
   settings, History and save state directly) is its `test-support`
   feature, which the app's tests turn on. `scripts/deps.py` learned a whole
   crate re-exported under another name, so the rules keeping the command
   line from the edit session still hold.
11. Before and After's settings rules to `rawmakase-editing`, as a function
    from Before and After to what each becomes and the step's name, applied
    with the whole-recipe step.
    *Built:* `before_after::transfer` and `framed_like`, tested at the
    crate.
12. The library's `edit` feature, over the same operations as `Photo::set`
    ([one way to change a recipe](#one-way-to-change-a-recipe)), and the
    examples editing through a session: Undo, Redo and unsaved changes in
    the two apps.
    *Built, corrected:* the feature is on by default, as editing was to be.
    `EditSession::edit(gesture, change)` runs the library's own operations
    on the recipe it is given inside one editing frame, so a drag held is
    one step once released (`release` ends one with no last change), and a
    change of nothing is none; `undo`, `redo`, `can_undo`, `can_redo`,
    `has_unsaved_changes`, and `begin_save` and `finish_save`, which takes
    back the `Save` it began, around the app's own write. The editing
    session's Undo and Redo became operations of their own (saved) for it,
    and every operation that records a step or moves through History ends a
    held gesture as its own step first; History's
    log of steps for an app-wide Undo is the desktop's, and the library's
    session keeps none. Unsaved changes mean nothing without a save, so
    each example gained Save, which writes the edit as a recipe through the
    two-phase save, off the interface's thread. The Rust glue grew by 106
    lines in the Electron example and 73 in the Swift one.

### 4. The optional parts

17. AI Denoise, first, in several changes. The pinned-file record and the
    receipt to the model's `storage`, used by the installer, AI Denoise and
    the AI masks extension. `rawmakase-denoise` without the installer: its
    `install` and what it re-exports of the installer go to the app, which
    has both. Its benchmark to the app's binary. The runtime's path a
    value, recorded by inference: looking for the runtime (the variable,
    the folders beside the executable, the file names) moves to the
    programs that do it today, which are the app, the AI masks extension
    and the remote worker, and the selection crate's loaders take the path
    they are given. AI Denoise's cache keys from the context's build id,
    its photos opened with the context's lens profiles, its model and
    cache folders from the context. Its service is made by the context and
    owned by the app, which stops it with a deadline: the context owns no
    thread. Its failures keep their kinds: today the service records a
    failed run as text (`Outcome::Failed(String)`), and a file changed
    under a run is an untyped error, so both become the typed causes of
    step 2 here.
    *Built, corrected* (2026-11-29), in seven changes:
    - `storage::pinned` owns `PinnedFile`, the receipt's format and
      `is_installed`; the installer takes the model's record and no longer
      depends on inference (`deps-crates.txt` holds that). Inference keeps
      `ModelFile`, and AI Denoise and the AI masks extension turn their
      records into the model's, as planned. (*Corrected* 2026-11-30: the
      record is `rawmakase-pack`'s, a leaf crate both sides may reach, and
      inference and the selection models name their files with it, so
      nothing is turned into anything. For callers:
      `rawmakase_inference::ModelFile` is gone, use
      `rawmakase_pack::PinnedFile`; `rawmakase_model::storage::pinned::*` is
      `rawmakase_pack::*`; a hand-written mapping between them can go.)
    - `rawmakase-denoise` links neither the installer nor an HTTP client
      (the closure check holds that): its `model_install` became `pack`,
      which files the pack holds and its folder under a local data folder
      given; the app installs it. The ambient `model_dir` and the
      installer's `models_dir` went.
    - The benchmark became the binary's `denoise_command`, over the
      service's public API (`Service::on`, `entry`, `key`, `open_mosaic`),
      and `stop_within` is the one way to stop the worker with a deadline.
    - Inference opens the first of the runtimes its caller lists
      (`LoadOptions::runtime`) that loads, and records it; a later load
      listing none of that file is refused with both paths. The search is
      each program's (the app's `environment`, the AI masks extension, the
      remote worker) over `runtime_candidates` and `dirs_beside`, which read
      nothing and keep every runtime found, in order. *Corrected twice:*
      the first version kept only the first found, so an old copy in the
      local data folder's `runtime`, or `RAWMAKASE_ORT_LIB` naming one that
      won't load, stopped AI Denoise where main went on to the bundled one;
      each program now tries them all again. When none loads, the error
      names each one tried and why it didn't load. The library's context
      takes them as values too (`ContextBuilder::onnx_runtimes`, tried in
      order), so the command line gives it all of its own
      and loads none itself.
      Runtimes given none of which loads are `Invalid`, as giving none is:
      they are the app's values, like the local data folder, and not something
      missing that the library could offer to find or install (no
      `Missing` names a runtime, and none should: the library looks for
      none). The denoise service keeps that kind for every waiter, from
      inference's `RuntimeUnavailable`, which its loader now hands back
      typed.
    - *Corrected:* an app could not switch AI Denoise on through the
      library: `AiDenoiseAmount` is its Amount, and the switch was the
      model's alone. `Recipe::set_ai_denoise` (and `ai_denoise`) is the
      switch, beside `set_hdr`, with the model's side effects (Luminance
      and Color to 0, Color's defaults back when switched off) and a
      switched-off Detail panel turned back on, as a slider in it does.
    - The cache keys were already the cache's build id; what was left of the
      ambient caches was the desktop's: the cache folder and build id
      lookups moved from decoding to the app's `environment`, and the
      caches' `Default`s, which only tests used (some wrote to the user's
      real cache), went.
    - Failures keep their kinds: a run's failure is kept with its kind for
      every waiter (`Changed`, the model's new `MissingModel`,
      `Unsupported`, `Cancelled`), and `ai::failed`'s one message keeps the
      run's error inside it for the library to read.
    - The library's `ai-denoise` feature: `ContextBuilder::local_data_dir`
      and `onnx_runtimes`, `Context::ai_denoise`, `AiDenoise` (owned by the
      app, `stop(deadline)`, the last handle dropped asks the worker to end
      and waits for nothing) and `ExportRequest::ai_denoise`.
      *Corrected:* only exports run it. A renderer would need the service's
      progressive results, which no app on the library asks for, so a frame
      of an edit with AI Denoise on renders as if it were off, as before.
      The Neural Engine choice stays the desktop's: no app asked for it.
      The command line's `CommandLine` wrapper, which waited in `Drop`,
      went: `render` and `render-batch` stop the library's service with a
      deadline.
20. `render` and `render-batch` over the library, in place, with their
    tests as the library's acceptance tests. A catalog's edit and a legacy
    sidecar's are passed in by the binary, as raw defaults are today; a
    `--tap` run stays on the engine.
    *Built, corrected* (2026-11-29): `render_command` makes a `Context`
    from the desktop's folders, the cache folder Preferences chose, AI
    Denoise's model and runtime and, with `--gpu`, the desktop's GPU, and
    opens, edits, decodes and exports through it; the app crate depends on
    the library for this alone (re-exported as `library`, which the
    desktop's modules may not reach). Compared before and after on the chart
    DNGs in 37 cases (each format and color space, `--max-edge`,
    `--quality`, lossy and lossless JPEG XL, `--exposure`, `--xmp`, Auto,
    `--recipe`, `--save-recipe`, every HDR export, `--hdr`, `--tap`,
    `--fast`, `--gpu`, the refusals, and `render-batch` on the CPU and the
    GPU): every SDR file and saved recipe is byte for byte the same, every
    message the same, and the HDR exports' pixels the same; their files now
    carry the camera's EXIF as the desktop's do, in place of zeroed
    exposure fields. Where the command line had to reach around the
    library, the library changed: `Started` (the raw defaults' note,
    which it dropped), `Exported` (what was written, and an HDR export's
    peak), `Photo::load_profile` (with `set_profile` taking any profile of
    the photo's camera), exports on the context's GPU when it is asked to
    (`ContextBuilder::gpu_exports`, which `--gpu` turns on),
    `ContextBuilder::cache_folder`, and `Recipe::to_json` and `from_json`,
    the whole edit in RAWmakase's saved form. What stays on the crates, and
    why:
    - *A catalog's or a legacy sidecar's edit*: reading them needs the
      catalog (deferred) or the data folder's old sidecars, and a Lightroom
      edit is resolved against the photo's decoder facts. The command line
      reads them and hands the recipe across in its saved form, which reads
      back whole (a test holds that).
    - *The developer's outputs*: `--tap`, `--hdr` (a master in linear
      ProPhoto RGB for comparisons with Camera Raw) and `--fast` (a
      half-size export) are RAWmakase's own tools, written on the engine
      from the library's edit. They read the desktop's full decode from the
      cache when it has one, else decode the photo again: with Auto or an
      XMP that measures the photo, which the library decodes for, that is
      a second decode (measured at about 4% of a `--fast` run's CPU time on
      a 61 MP ARW, and a full decode's worth for a full-size `--tap` or
      `--hdr`), since the library keeps its decode's pixels and the command adds
      no decode to the cache.
    - *Option checks* stay the command's, in its words, before anything
      renders: the library refuses the same things in its own.
    *Corrected* by review (each a change the comparison didn't cover, now
    fixed or kept on purpose):
    - An `--xmp`, and each `render-batch` job's, is applied as its settings
      stand, as the command always applied one, not as Develop applies a
      preset: that way it lost the Upright corrections an XMP records and
      rendered what fitted, where the command refuses a job it can't apply
      whole, which the corpus gate reads as not rendered.
      `Photo::apply_settings` applies an XMP's settings whole or refuses them
      with the reason the command has always printed; whether the XMP is a
      photo's sidecar or a preset stays the file's to say, as the parser
      reads it. The library decodes for it only when the XMP measures the
      photo (Auto), so a `--tap` or `--hdr` run with an XMP that doesn't
      decodes once.
    - `render-batch` writes JPEG XL losslessly, as its help says, and the
      command line's context has the desktop's cache with the limits
      Preferences chose, which its AI Denoise results are kept to.
    - Kept, as the desktop does it, and the only changes left: `--profile`
      follows the Profile menu (a monochrome profile turns Black & White on,
      and the profile the edit already has stays at its amount); Auto and a
      profile turn a switched-off panel they change back on; `render-batch`
      starts a photo without color data from its fitted Camera Look, as
      `render` always did; the command line's decodes read the desktop's
      decode cache, where they decoded afresh, and add nothing to it
      (`ContextBuilder::keep_decodes`: keeping each full decode added 297
      MB to the user's cache for each render of a 61 MP ARW, and about
      0.8 s to its median time on a loaded machine); rendered files
      (JPEG, TIFF…) are developed where the command refused them, except by
      the developer's outputs; an `--exposure` out of range says its range;
      and a render's AI Denoise worker lives until its export is written,
      where it was stopped before the render.
13. Catalogs, made explicit: the file readers passed at open; the thumbnail
    budget in the preview cache; this computer's id from the local data
    folder and its name given, with no program started; the folders file
    operations protect (in planning and in `holds_own`), and the legacy
    sidecar's, passed in; a Lightroom import's snapshot made beside its
    destination; the catalog's own files in the data folder (new-photo and
    import defaults, the preview cache's path) given their folder; the
    kinds of the catalog's other failures (a folder sync or Find on Disk
    stopped, an Export as Catalog over an existing one, a legacy sidecar's
    file changed), which are still text. Deferred until an embedder asks:
    the library's catalog handle (which would register the mask reader for
    the catalog an app shows) and its `catalog` feature. The Library's sort
    moved to `rawmakase-catalog` (`catalog::sort`,
    [#1484](https://github.com/pch/rawmakase/pull/1484)), with the
    folder stacks' regrouping: an app linking the catalog crate gets the
    desktop's order from `Catalog::photos`, `Sort::keys`, `Sort::sort` and,
    in All Photographs and folders, `stacked`; the library shows it once it
    has that feature.
    *Built, corrected* (2026-11-29): the computer, the folders file
    operations protect, the legacy sidecar's folder and the file readers are
    not passed to each operation that reads them but given once, as one
    value a catalog is opened with and keeps (`catalog::Opener`): file
    operations, import recovery and the catalogs a catalog makes (Export as
    Catalog, a Lightroom import) need them long after the open, and an
    opener is what "this program, on this computer" is to a catalog. Its
    folders are the program's own (the data folders, never moved into, out
    of or renamed with a folder holding them) and the system's Trash (the
    freedesktop one, beside folders named as a Trash, which stay refused by
    name). The desktop's and the command line's opener is
    `environment::catalogs`, made once, where the computer's name is still
    asked of `scutil` or `hostname`: a desktop policy, out of the catalog.
    `install_file_readers`, `Computer::this` and the ambient
    `Catalog::open` and `create` went; tests open catalogs on a computer
    named for tests, as before. The thumbnail budget is a value of the
    preview cache's handle (`preview_cache::Previews`: its file and the
    budget its clones share, which every connection opened from it prunes
    to), and the desktop's handle is `environment::previews`. The new-photo
    and import defaults are read and saved in a folder given (`load_in`,
    `save_in`). The failures' kinds are `Cancelled`, `Exists` and
    `Changed`, each with its wording; a Lightroom import over an existing
    catalog is `Exists` too. The schema, migrations and stored settings
    are unchanged, and the catalog's crate reads no folder or variable of its own (it still reads `/etc/machine-id`, which names the computer, not a configuration).
14. A photo's info and capture time to `rawmakase-decode`, with whether to
    read in pieces passed in.
    *Built, corrected:* one change, not a move and then a behavior change:
    decoding can't reach the desktop's `RAWMAKASE_PREVIEW_READS`, so the
    move itself had to take whether to read in pieces, and every caller
    passes what it read before. `rawmakase_decode::file_info` holds the
    info (`read_info`), the capture time and camera location, whether a
    kind of file has a date and whether a file can be read now; the
    backfill keeps its own rule for a date taken as absent (read whole,
    unchanged), and export's file naming and Auto-Stack's reads call it
    too. Two of its tests stay with the backfill, as they build their
    files with the app's and export's fixtures.
15. Export's rest, as values: a watermark by name; export settings read and
    written at a path and to and from the saved JSON, both through the code
    that keeps what a later release wrote; rename settings and saved
    templates given their folder. The context keeps no list of exports in
    flight.
    *Built, corrected* (2026-11-29): export settings are read and written at
    a path (`ExportSettings::load_from`, `save_to`), through the code that
    keeps a later release's choices, which tests of files a later release
    wrote cover. The JSON form, for an app that keeps export settings in a
    document of its own, followed (2026-11-30): serde reads and writes them by
    the same rule, also offered as `ExportSettings::from_value` and
    `to_value`. Rename Photos' choices and the saved file-name templates take
    their folder (`load_in`, `save_in`). The
    watermark an export names is `Watermarks::named` (Simple Copyright, or a
    saved preset), where the Export dialog had the rule. The export crate's
    list of temporary files in flight became a value the program owns
    (`export::InFlight`): the desktop records its batches' files, and its
    control interface's outputs' (`job::run` takes one), in the
    editor's, which its quit deletes, and an export staged with none (the
    library's, the command line's) is recorded nowhere, so no program's
    cleanup deletes another's export.
16. Importing profiles and presets from files: the three importers leave
    `src/app/presets/bulk_import.rs` for `rawmakase-interop` with their
    destinations passed in and progress through a callback;
    `lcp::import_into` becomes public; saved curves, favorites and user
    presets given their folder; the editor keeps the task.
    *Built:* `rawmakase_interop::import`, with `Destinations` (a data
    folder's libraries by default) and progress as text to a callback;
    `rawmakase import-profiles` calls it without the app, and
    `import-lens-profiles` calls `lcp::import_each` with its folder. The
    camera profiles' `import_files`, which looked up the data folder, went
    for `import_into_dir`, and `import_readable` takes its library.
    *Corrected:* the favorites became the preset library's, kept beside its
    layout in its first data folder, where the file always was, rather
    than a free function given a folder; saved curves and user presets are
    made `in_data_dir`. The ambient list lost five entries, seven sites.
18. The installer crate, in two changes: `rawmakase-model-install` becomes
    `rawmakase-install` over the model's file record (`rawmakase-pack`'s
    since 2026-11-30), since a crate named
    for model packs that installs Lensfun's database is misnamed (the
    rename reaches the root manifest, the AI masks extension,
    `scripts/deps-crates.txt`, the `Makefile`, CI, `docs/architecture.md`,
    `docs/code-map.md` and the headless plan; `scripts/crate-closures.sh`
    gains its rule, which forbids inference); then `lensfun_install` moves
    in, with its test archives left in `tests/lensfun/` where the app's
    tests read them too.
    *Built:* the rename, and the closure check's rule for the crate, which
    forbids inference, GPUs, GUIs and native imaging; then `lensfun` moves
    in beside `models` (the model packs' installer, which was the crate's
    root), both re-exported by the app under the names it used, so none of
    its code changed. The two modules' locks, HTTP clients and bounded reads
    are still each their own: sharing them changes the installers' behavior
    and is left to the `install` feature, which has no user yet.
19. Merge to HDR through the library: deferred until an embedder asks.

### 5. The selection models

21. The selection crate's seam: the model's and the input's identity to
    their owners, after tests that pin today's texts, and the library taking
    coverage as a mask's raster with its source. Its documented surface,
    with the re-exports its API needs, is deferred until an embedder asks.
    *Built, corrected* (2026-11-29): the identities moved without the Core
    ML work, which needs neither. Tests pinned the texts first, at the AI
    masks extension and the desktop. A raster's model identity is the
    selection manifest's (`ModelSpec::provenance` and `key`, and
    `SkySpec`'s), found by the image encoder's weights rather than a file's
    place in the list. Its input identity is the engine's, beside
    `SELECTION_INPUT_VERSION`, as functions of plain values
    (`selection_image_key`, `selection_input_identity`), and the desktop
    writes what the viewer collected as the input's text. (*Corrected*
    2026-11-30, from Safelight's report: the text and the input image's
    1280-pixel edge are the engine's too, `SelectionAsked` and
    `SELECTION_INPUT_EDGE`, so the identity is made from what was asked and
    no program writes the text by hand. For callers: `selection_input` takes
    no edge, and `selection_input_identity` takes a `SelectionAsked` in
    place of the text.) The library taking
    coverage is *deferred* with the selection crate's surface: no app on the
    library makes a selection; until one does, a render or export of a
    recipe with a selection mask whose pixels the process hasn't been given
    is `Missing(Raster)`. *Built* (2026-11-30), when an embedder asked: the
    seam itself, `rawmakase_selection::networks` (each network's input and
    answer as values, which the sessions go through too), the networks' names
    in `manifest::names`, and SAM 2's decoder loading alone
    (`Subject::load_decoder`). The re-exports and the library taking coverage
    are still deferred.

### 6. Finishing

22. The last ambient forms leave the library's crates, the tone rule's dump
    becomes an argument, `rawmakase-model` drops `rawmakase-protocol`, and
    the check's list is empty.
    *Built:* the dump is `rawmakase render --tap … --rule-dump <path>`
    (`quality::render_stage_dumping_rule`), which `scene-tone-rule.py`
    passes. The data folders the model re-exported from the protocol
    (`storage::data_dir`, `local_data_dir`, `asset_dirs`) are the desktop's
    `environment`'s, and `deps-crates.txt` keeps the protocol out of the
    model, the editing crate and the library. `ProfileLibrary::for_tests`,
    which read the folders of whoever ran the tests, went for
    `ProfileLibrary::none()`.
23. Tool and panel math, when a second front end needs a tool, in the order
    it asks: first `Space` to `model::image_frame`; a rule that is inline
    today becomes a named function with a test where it is, then moves.
    *Started* 2026-12-01, when Safelight asked for six: `Space` is
    `model::image_frame`'s, as `LongEdge`, with the radii a spot, a red eye
    correction and a Generate region are measured by (`LongEdge::radii`,
    which was `model::retouch::radii`). Each keeps its own arithmetic,
    since they differ in the last bit and what is cached and stored through
    them stays as it was; a retouch texture's cell size
    (`retouch/texture.rs`) writes the conversion again, left as it is
    ([#1427](https://github.com/pch/rawmakase/pull/1427)). Point Color's
    range handles are the swatch's: which handle a press takes, how far a
    drag moves it and what a reset restores, with the ranges' labels and
    History step in the editing crate
    ([#1429](https://github.com/pch/rawmakase/pull/1429)). A mask's
    Duplicate is the model's, with one owner for the mask limit and its
    sentence ([#1430](https://github.com/pch/rawmakase/pull/1430)). The crop
    guides are the editing crate's `crop_guides`: the overlay chosen and
    turned, when it shows and the lines it draws, read back from a front
    end's saved names ([#1433](https://github.com/pch/rawmakase/pull/1433));
    that move set the convention the others follow, positions as plain
    `[f32; 2]` points, each function naming its own frame. Unlike the order
    above, the crop guides' and the Color Grading wheels' inline rules were
    named as they moved, each checked bit for bit against the old code. The
    Color Grading wheels are split by the same table: which recipe values a
    wheel holds, their units and limits are the model's
    (`model::color_grading`), and where a press lands, how a drag moves and
    what History calls each change the editing crate's
    ([#1434](https://github.com/pch/rawmakase/pull/1434)). Rotate and Flip
    are the model's `orientation`
    ([#1439](https://github.com/pch/rawmakase/pull/1439)). The Crop tool's
    geometry and the Straighten ruler are the editing crate's `crop` and
    `straighten`: a drag on a handle or side, fit to a ratio, X, the aspect
    presets and the padlock's choice, the ruler's angle and History step,
    with the crop's smallest size the model's (`Recipe::MIN_CROP_SIZE`)
    ([#1441](https://github.com/pch/rawmakase/pull/1441)); X no longer
    crashes on an uncropped photo, and every crop these rules make passes
    `Recipe::validate`, where a side could round a hair under the minimum
    and the edit then failed to save
    ([#1443](https://github.com/pch/rawmakase/pull/1443)). The Remove and
    Red Eye tools' value rules are the model's (`model::retouch`,
    `model::red_eye`: limits, defaults, what a new correction inherits,
    the limit refusals), and the `[` `]` and wheel steps, Remove's brush and
    stroke, and Red Eye's Type menu and click circle the editing crate's
    (`steps`, `retouch`, `red_eye`); a Remove stroke's dab spacing is
    measured in `LongEdge` units, so the conversion has one owner
    ([#1445](https://github.com/pch/rawmakase/pull/1445)). What the two
    tools do with a press is the editing crate's too: the press and drag
    state, both add flows with the engine's searches passed in, the sources
    `/` tries, the drawers' rules and the "Update … Correction" step
    ([#1457](https://github.com/pch/rawmakase/pull/1457)). That completes
    the six Safelight asked for; hit precedence and each tool's spot scope
    stay the front end's.
24. The engine's CPU path apart from its GPU port: the types the CPU path
    shares with the port are separated (`render_preview` builds
    `develop::gpu::Finish`; `quality::Output` carries GPU frames) and the
    preview renderer's GPU entry points are put behind an engine feature.
    Making wgpu optional in the engine, with `scripts/crate-closures.sh`
    checking a tree built without it, follows only if measured to matter: it
    adds a build the desktop never runs.
    *Measured, then built in part* (2026-11-29). In a clean release build of
    the library with no features, on 16 jobs, the 28 crates only wgpu brings
    (wgpu, wgpu-core, wgpu-hal, naga and theirs) take 58 of 395 CPU seconds.
    They hold the engine back about 3 s of 64 s, and give 2.2 MB of the
    24 MB of symbols in a program that opens, renders and exports. That
    doesn't argue for a build the desktop never runs, so wgpu stays. With it
    stays the feature gate on the GPU entry points, which would compile the
    same crates. What was separated is what front ends had to work around:
    `quality::Output` carried an HDR master's preview that no SDR caller
    gets, so the desktop's render worker and the library's renderer matched
    a variant that never comes, and the CPU entry points took the pixels
    with an `unreachable!`. The engine now makes a `Rendering` inside it,
    and its SDR entry points give an `Output` of pixels or a frame. `Finish`
    stays the GPU module's: moving it serves only the optional build.
25. The library's public items listed and compared in CI, once the surface
    is to be promised, with an existing tool if one fits (stage 2 removed
    the repository's own listing, `scripts/public-api.py`, while the API
    changed in every step); every type an item names is one an app can name
    from the library.
    *Built:* cargo-public-api (0.52.0, pinned) lists the library with every
    feature that builds on Linux into `crates/rawmakase-core/public-api.txt`.
    CI's "Library's public items" job compares it, and checks that each type
    an item names from a crate under the library is one the library
    re-exports. `scripts/public-api.py` (about 70 lines) runs both and
    blesses. rustdoc's JSON needs a nightly, which the script names
    (`nightly-2026-11-02`, the oldest that builds the workspace's Rust 1.98
    and whose format the pinned tool reads).

### The follow-ups of the reviews

Recorded by the architectural reviews of stages 3 and 4, and built with
stages 5 and 6.

- *The editing crate's side doors* (stage 3). The two preset paths set the
  settings with `EditSession::replace` and recorded them with `commit`,
  with the analysis stored between, so the order was the callers'. Both
  are now `replace_as_step`, which takes an optional step name, and the
  analysis is stored after it, as Before and After already did. `replace`
  and `commit` are left to tests. An editor frame open in `change` or in
  recording a change is a `debug_assert!`, and `begin_save` is
  `#[must_use]`. The undo log that spans the desktop's catalog commands
  (`Recorded`, `take_recorded`) is an opt-in of the crate
  (`EditSession::with_undo_log`), numbered by the program's own clock. It
  can't move to the desktop, since only History knows the marks it
  records, and it shouldn't stay in every session, since the library's had
  to drain one it never used. The clock (`sequence`) went to the desktop's
  undo module, beside the catalog commands it orders.
- *An Upright or Straighten still to be measured* (stage 4). Measuring has
  one owner in the library (`edit::measure`): `apply_preset` and
  `apply_settings` measure on a full decode they are given, as Develop does
  once the full image is there, so a render shows what an export writes,
  and the export measures what is left on its full decode, as the
  desktop's batch export does. (Measured at export alone, as first built,
  a frame and its export differed by 12 of 255 on average with Upright
  Auto; the architectural review found it.) A Guided Upright whose guides
  can't be solved says why, so `Exported`'s notice became `notices`, which
  `render` and `render-batch` print. Guides that correct nothing are left
  for the export to measure and report; guides that correct as nearly as
  they allow are measured when the preset is applied, so the frame matches
  the export. Both say why in `Applied::upright`, a typed `UprightIssue`
  that `Notice::GuidedUpright` holds too
  ([#1485](https://github.com/pch/rawmakase/pull/1485); other results it
  measures and doesn't report are
  [#1486](https://github.com/pch/rawmakase/issues/1486)).
- *Explicit, two ways* (stage 4). The RAW decoders' file readers reach a
  catalog by one route, its opener: `NewPhotoDefaults` is what Preferences
  give, and nothing else. Imports go where the libraries look first
  (`Destinations::of`, each library's `destination`), which Preferences'
  folder buttons and a profile download use too. A handle per store, made
  once, would only have added types: each call site knows the data folder
  and the store, nothing of their layout. So the naming was settled alone.
  A handle on a data folder's files is made `in_data_dir` (`Watermarks`
  joined), a value in one file of a data folder is `load_in` and `save_in`,
  and a value kept at any path is `load_from` and `save_to`: export
  settings are, since export presets are files of them.
- *A preset and an edit, by name.* `Photo::save_as_preset` and
  `Context::recipe_from_preset`. The Electron and Swift examples' Save,
  which clears their unsaved changes, wrote a preset; it writes the whole
  edit now, through `Recipe::save_to`, which writes it beside the file and
  puts it in place, as the preset path did (`Recipe::load_from` reads it).

### Safelight's move

Recorded from Safelight's move onto `rawmakase-editing` and the catalog's
`Opener` ([#1287](https://github.com/pch/rawmakase/pull/1287#issuecomment-7275437836)),
each its own pull request. *Changed for callers* lists what a program using
the crates directly has to change.

- *A stored History opens by the catalog's answer.* `Catalog::load_history`
  threw away why a History couldn't be read, so the desktop told none from
  unreadable with a second read and called a damaged History a newer
  release's; every app copied that rule. The catalog now answers in one
  read with a `StoredHistory` (none, saved, a newer release's, or
  unreadable and why), which `EditSession::open` takes as it is, and
  `StoredHistory::readable` is the one rule for which of them a save may
  replace (the session and Library sync both use it). A History that can't
  be read, a catalog that can't be read just then included, still leaves
  the edit protected. *Changed for callers:* `load_history` returns
  `StoredHistory` rather than `Result<Option<SavedHistory>>`; `has_history`
  is removed;
  `rawmakase_editing::StoredHistory` is the model's
  (`model::saved_history::StoredHistory`), and a newer release's History
  is its own variant, `Newer`, rather than an `Unreadable` reason; the
  reason a protected edit gives reads "Its History is from a newer
  release" or "Its History can't be read (…)", and no longer names
  RAWmakase.
- *Clear History is an operation of the session.* An app emptied History
  by opening the edit again without its History and storing an analysis
  that changed nothing, only to mark the edit for saving; and that save
  kept the stored History, since a save with no steps left what was
  stored (`HistoryUpdate::of`). `EditSession::clear_history` keeps the
  settings, empties History and marks the edit to be saved, ending a held
  gesture first and leaving a protected edit protected; inside a frame,
  the frame's change is where the emptied History starts, as with Undo.
  What a session's save does to the stored History is now the session's
  to say (`Saving::history_update`): keep it when its History has no steps
  and wasn't cleared, replace it otherwise, so a cleared History is stored as none.
  The desktop has no Clear History and gains none; one would first need
  its shared undo log to say what Undo does across a clear.
  *Changed for callers:* `HistoryUpdate` is the model's
  (`model::saved_history`), re-exported by the catalog as before and now by
  `rawmakase-editing`;
  `HistoryUpdate::of` is removed: save with `saving.history_update()`;
  `Saving::history` is no longer public (the History to write is in
  `history_update()`'s `Replace`), and `Saving` is made only by
  `begin_save`.
- *One way to name a History state.* `EditSession::jump` counted from the
  first step ever recorded, so a click still named its state when a
  held gesture's step dropped the oldest, while `History::steps` listed the
  steps kept, and `History::state` (Copy History Step Settings to Before)
  counted as listed: a caller added `dropped()` for one and not the other.
  The listing now gives each step with the state it leaves
  (`history::Row::at`), and `History::start` the one before them, as a
  `history::Mark`, the value `jump` and `state` take. A `Mark` names the
  state itself, not its count, so a row a front end keeps between updates
  stays right: once its step is undone and replaced, a click on it goes
  nowhere, where its count would name a step of the new branch. The
  desktop's History panel takes its rows' marks. *Changed for callers:*
  `EditSession::jump`, `History::jump` and `History::state` take a `Mark`
  (`row.at()` or `history().start()`), not a count; `History::steps` lists
  `Row`s, which read as the `Step` they list; `History::dropped` and
  `History::go_to` are no longer public. A click on the start row at the
  limit, when a held gesture's step drops the oldest as the click ends it,
  now goes nowhere, where the count went to the new oldest state.

### What changed for callers

For a program that uses the crates under the library directly, as
Safelight does, and not only `rawmakase-core`: what each stage changed that
its build or behaviour notices, from the merged diffs (base `9d6dc2f7d`).
The library's own changes are in [the guide's list](embedding.md#changes).
Additions are left out unless they replace something.

**Stage 1** ([#1318](https://github.com/pch/rawmakase/pull/1318)):
- `rawmakase-model`: typed causes (`error::{Invalid, Missing, Changed,
  Exists}`, and `Cancelled` in `rawmakase-cancel`): tell a cancelled job by
  `downcast_ref`, not its message.
- Folders and caches are values: `DecodeCache::new` and `AiCache::new`
  take the build id, `DecodeCache::key` takes `&self`; every opener in
  `rawmakase-decode` (`photo::open`, `open_source`, `editable_preview::open`,
  `camera_look`'s) takes the lens profiles; `lens::lcp::Profiles`,
  `camera_profiles::ProfileLibrary`, `lensfun::installed::Handle`,
  `interop::presets::PresetLibrary`, `export::watermark::Watermarks` and
  `export::fonts::Fonts` replace the free functions and process-wide caches
  they had (`library_dirs`, `load`, `installed`, …), and the functions that
  used them take the handle.
- `interop::export_settings`: `UserFolders` is a new argument of
  `base_folder`, `target`, `target_for` and `export_folder`.
- `rawmakase-export`: `Batch` gains `watermarks`, `lenses`, `profiles` and
  `fits`; `job::Job` gains `watermarks` and `lenses`.
- `rawmakase-engine`: `ExportBackend::from_env` is `with_switch`; no
  environment variable is read.
- `model::color::curve`: `ToneCurve::insert` returns `Inserted` (its
  `index()` is the old value), `move_point` returns `bool`.

**Stage 2** ([#1359](https://github.com/pch/rawmakase/pull/1359)):
- `rawmakase-engine`: the GPU backends are features (`metal`, `vulkan`,
  `dx12`), none on by default: without one a direct dependent renders on
  the CPU. `Processor::new` and `PreviewRenderer::with_gpu` take a
  `gpu::Options`; `gpu::backends` and `backend_options` are gone, and the
  DirectX compiler's folder is a value.
- `gpu::Display` gains `pixels`, and `Frame` its `pixels`: a struct literal
  needs it, or `..Default::default()`.

**Stage 3** ([#1368](https://github.com/pch/rawmakase/pull/1368),
[#1372](https://github.com/pch/rawmakase/pull/1372)):
- `rawmakase-editing` is new, the desktop's edit session moved out:
  `EditSession`, `History`, `Opening`/`Stored`, `begin_save` and
  `finish_save` with a ticket.
- `before_after::transfer` takes Before unframed, as copied or as the
  photo starts. It is new here, with that contract from the start; what
  changed was the desktop code it replaced, which framed Before first, so a
  copy of that code must stop framing it.
- `rawmakase-export`: `job::run` returns `Noted` (its `text()` is the old
  message), and an over-limit export reports `OverLimit`.

**Stage 4** ([#1375](https://github.com/pch/rawmakase/pull/1375)):
- `rawmakase-model-install` is `rawmakase-install`, with Lensfun's
  installer; `models::install` takes `PinnedFile` (then the model's).
- `rawmakase-denoise`: the installer, `bench`, `model_dir` and the
  command line are gone, replaced by `pack`; `Service::new` and `on` take
  ONNX Runtime's candidate paths; the loader returns `InferenceError`
  rather than a `String`; failures keep their kinds.
- `rawmakase-inference`: `LoadOptions` takes `runtime: Vec<PathBuf>`;
  `runtime_search_dirs` is gone, and a second, different runtime is
  refused.
- `rawmakase-selection`: `Subject::load` is `load_with`.
- `rawmakase-catalog`: catalogs open through `catalog::Opener` (the
  computer, its folders, Trash, the legacy store and the file readers);
  `Catalog::create`/`open` are left to tests; `install_file_readers` and
  `Computer::this` are gone; the thumbnail budget is the `Previews`
  handle's.
- `rawmakase-export`: `Batch` gains `in_flight` (an `InFlight`, `Default`),
  and `job::run` takes it; `export::remove_unfinished` is
  `InFlight::remove_unfinished`.
- `rawmakase-interop`: `ExportSettings::load`/`save` are `load_from`/
  `save_to`; rename settings and templates take their folder.
- `rawmakase-decode`: `decode_cache::cache_dir` is gone; `file_info` is new
  in its place for photo info.

**Stages 5 and 6** ([#1381](https://github.com/pch/rawmakase/pull/1381)):
- `rawmakase-engine`: `quality::Output` loses `pixels()` and `Hdr`: an HDR
  master asked of an SDR entry point is an error.
- `rawmakase-model::storage`: `data_dir`, `local_data_dir` and
  `asset_dirs` are gone: the caller gives its folders.
- `rawmakase-editing`: the whole-recipe step is `replace_as_step`
  (`replace` and `commit` are left to tests); the undo log is opt-in
  (`EditSession::with_undo_log`), and `editing::sequence` is gone.
- `rawmakase-catalog`: `NewPhotoDefaults::new` takes the metadata only.
- `rawmakase-export`: `Watermarks::in_dir` is `in_data_dir`.

**After the stages, 30 November:**
- [#1397](https://github.com/pch/rawmakase/pull/1397): AI Denoise's
  `Loader` is a struct (`Loader::new(load, name)`, `onnx_runtime`), and
  naming `Provider::NeuralEngine` is enough to run there.
- [#1402](https://github.com/pch/rawmakase/pull/1402): beyond 100
  megapixels an image that isn't a mosaic develops at half size in the
  reduced mode.
- [#1386](https://github.com/pch/rawmakase/pull/1386),
  [#1390](https://github.com/pch/rawmakase/pull/1390): a RAW under a name
  the Library doesn't list, or saved as a TIFF or JPEG, opens as its RAW.
- [#1419](https://github.com/pch/rawmakase/pull/1419): `Catalog::load_history`
  returns `StoredHistory` (none, saved, `Newer`, `Unreadable` with why), not
  `Result<Option<SavedHistory>>`; pass it to `Stored::Edit` as it is;
  `has_history` is gone; `StoredHistory::readable` says what a save may
  replace.
- [#1420](https://github.com/pch/rawmakase/pull/1420):
  `EditSession::clear_history`; save with `saving.history_update()` (the
  model's `HistoryUpdate`, re-exported by the catalog and the editing
  crate); `HistoryUpdate::of` is gone and `Saving::history` private.
- [#1421](https://github.com/pch/rawmakase/pull/1421): `EditSession::jump`,
  `History::jump` and `History::state` take a `history::Mark`
  (`row.at()` from `History::steps`, or `History::start`), not a count;
  `steps` lists `Row`s, which read as their `Step`; `dropped` and `go_to`
  are no longer public.
- [#1422](https://github.com/pch/rawmakase/pull/1422):
  `rawmakase_inference::ModelFile` is gone, use `rawmakase_pack::PinnedFile`;
  `rawmakase_model::storage::pinned::*` is `rawmakase_pack::*`.
- [#1424](https://github.com/pch/rawmakase/pull/1424):
  `masks::selection_input_identity` takes a `SelectionAsked` where it took
  the input's text; `masks::selection_input` no longer takes the edge
  (`SELECTION_INPUT_EDGE`).

**Tool rules** (plan step 23), for a program that copied the desktop's:
- [#1427](https://github.com/pch/rawmakase/pull/1427):
  `rawmakase_engine::develop::masks::Space` is
  `rawmakase_model::image_frame::LongEdge`; `model::retouch::radii(r,
  aspect)` is `LongEdge::new(aspect).radii(r)`, or
  `frame.long_edges().radii(r)` from an `ImageFrame`.
- [#1429](https://github.com/pch/rawmakase/pull/1429): Point Color's range
  handles are `point_color::Range` (`ALL`, `label`), `point_color::Handle`
  (`ALL`, `index`) and `PointColor::{range_points, nearest_handle,
  move_handle, reset_points}`; the History step is
  `rawmakase_editing::history::point_color_range_step`.
- [#1430](https://github.com/pch/rawmakase/pull/1430): a mask's Duplicate is
  `masks::duplicate(&mut groups, index) -> Result<usize, MasksFull>`, its
  shown name `MaskGroup::display_name(index)`; the limit is
  `masks::room_for_another` with `MasksFull` (a `std::error::Error`) and
  `masks::MAX_NAME_BYTES` bounds a name.
- [#1433](https://github.com/pch/rawmakase/pull/1433): the crop guides are
  `rawmakase_editing::crop_guides` (`Guide`, `GuideShow`, `Attention`,
  `CropGuides`), with `[f32; 2]` points; a saved choice reads back through
  `CropGuides::new(Guide::from_key(..).unwrap_or_default(), orientation,
  GuideShow::from_key(..).unwrap_or_default())`.
- [#1434](https://github.com/pch/rawmakase/pull/1434): a wheel's region,
  title and slots are `model::color_grading::Region` (`ALL`, `title`,
  `grade(&Recipe)`, `grade_mut`), its units and limits the same module's
  (`hue_from_degrees`, `saturation_from_percent`, `luminance_from_percent`
  clamp and give `None` for NaN); the wheel itself is
  `rawmakase_editing::color_grading` (`HueSat`, `Pickup`, `WheelDrag`,
  `click`, and `wheel_step`, which takes a `Region` and returns a `Step`).
- [#1439](https://github.com/pch/rawmakase/pull/1439):
  `rawmakase_engine::develop::{turn, mirror, turned_crop, QuarterTurn,
  Mirror}` are `rawmakase_model::orientation::*`.
- [#1441](https://github.com/pch/rawmakase/pull/1441): the crop's handles,
  drags, fit, X and aspect presets are `rawmakase_editing::crop` (`Handle`,
  `CropDrag`, `fit`, `swap_orientation`, `swapped_aspect`, `ASPECTS`,
  `aspect_name`, `aspect_key`/`aspect_from_key` returning `Option`,
  `aspect_shown`, `chosen_aspect`, `constraint`, `ORIGINAL`, `FREE`); the
  ruler is `rawmakase_editing::straighten` (`ruler_angle`, `ruler_step`);
  the crop's smallest size is `Recipe::MIN_CROP_SIZE`.
- [#1445](https://github.com/pch/rawmakase/pull/1445): Remove's and Red
  Eye's limits, defaults and refusals are `model::retouch` (`clamp_size`,
  `RetouchOp::fallback_offset`, `room_for_another` with `SpotsFull`) and
  `model::red_eye` (`EyeType`, `RedEyeOp::new`, `room_for_another` with
  `CorrectionsFull`); `red_eye::{outline, contains, catchlight_at,
  set_catchlight}` take a `LongEdge`, not an aspect; the steps, brush,
  stroke and click circle are `rawmakase_editing::{steps, retouch,
  red_eye}`.
- [#1457](https://github.com/pch/rawmakase/pull/1457): a Remove press and
  its drags are `retouch::{Target, press, Press, SpotDrag}`, a new spot's
  source `retouch::spot_to_add`, `/` `retouch::TriedSources`, the drawer
  `retouch::Brush::{shown_mode, choose_mode, shown, set}` and
  `retouch::size_fixed`; Red Eye's are `red_eye::{Target, click,
  CorrectionDrag, Search, set_type, switch_catchlight, finish_edit,
  update_step}`, with `Search::correction` refusing as `InvalidCorrection`.

**After the tool rules**, from Safelight's remaining asks:
- [#1484](https://github.com/pch/rawmakase/pull/1484): the Library's sort
  orders are `rawmakase_catalog::catalog::sort` (`Sort` with `keys`, which
  returns the catalog's error, and `sort`, `capture_order`, `stacked`); the
  desktop's order is `Catalog::photos`, then `Sort::keys`, `Sort::sort` and,
  in All Photographs and folders, `stacked`.
- [#1485](https://github.com/pch/rawmakase/pull/1485): `Photo::apply_settings`
  returns `Applied` where it returned the `Recipe` (`Applied::recipe`), with
  `skipped` and `substitute` filled as `apply_preset`'s; `Applied::upright`
  is a `GuidedUpright` with an `UprightIssue`, which `Notice::GuidedUpright`
  holds where it held its message; `interop::presets::Preset::ignored_white_balance`
  is public.
- [#1489](https://github.com/pch/rawmakase/pull/1489): the library's
  features are additive. `ExportRequest` and `GpuBackend` are
  `#[non_exhaustive]`: a request is made by `ExportRequest::new` and set in
  place, its AI Denoise by `set_ai_denoise` (the `ai-denoise` feature), and
  a match on a backend has a `_` arm. The handles stay `UnwindSafe` and
  `RefUnwindSafe` with any feature.

**Outside the library's stages**, from the desktop's own work in the same
weeks: `gpu::Display::scope` and `Frame::scope` (the vectorscope,
[#1374](https://github.com/pch/rawmakase/pull/1374)); `Recipe::negative`
and `Recipe::lens_file_correction` (new fields, so struct literals need
them).

### The editor lifted into the library

The examples each carried the glue around one open photo (its decode, its
edit session, the render loop, opens superseding one another, saves in
order, an export naming its photo), and every bug outside reviewers found
in them was there; the two copies already disagreed on how a superseded
open is told apart. `rawmakase_core::Editor` owns it (the `edit` feature),
designed with an architectural review before any code: every call names
its photo by a `PhotoKey` from `ask` (on the interface's thread, which
orders opens), a call naming a photo no longer shown is `NotOpen`, a
superseded open is cancelled, a photo is handed back with its edit
(`Closed`, saved with `Closed::save`) between saves and never in the middle
of one, saves land in order with the app's own store, each change returns
its revision, and the render thread stays the app's (`Renders`). Measure 3
(small glue), in lines that are neither blank nor comments: the Swift
example's Rust went from 562 to 421 and the Electron example's from 678 to
574, and neither holds a lock, flag or counter of its own; what is left is
each binding's records and one forwarding call for each operation. The
interface sides kept their size (263 lines of Swift, 416 of the page's
JavaScript): the frame floor and the silence on a late call are theirs.
Left for later: a staged open (Half, then Full); the photo replaced saved
by an example (neither has a store of its own: Save writes where the user
chooses); and frames while the view changes (a window resized, a region
panned), which each change cancels now: showing them would need a frame to
say which view it is of.

## Deferred

Each is left until a user asks for it, or until what it would cost is shown
to be worth it.

- **Catalogs through the library** (step 13's handle and feature), **Merge
  to HDR** (step 19) and the **`install` feature**: no embedder has asked.
  The crates are explicit already, so each is a layer, not a refactor.
- **The library taking coverage, and the selection crate's re-exports**
  (step 21): the seam is built; no app on the library makes a selection.
- **Presets finished, and measuring after the fact.** A RAWmakase preset
  is read back only as a recipe to render as it stands
  (`recipe_from_preset`), not applied over a photo's own edit as Develop
  applies one, and a recipe that holds an Upright mode without this photo's
  corrections (one read back that way, or a preset applied with only a
  draft) has no public call to measure it: its frames leave Upright out
  until the export measures it. The edit file and the preset file share one
  envelope, so each reader takes the other's file. Both wait for an app
  that applies saved presets, with crop, rotate and Upright in the
  library's own vocabulary.
- **Tool and panel math** (step 23): it waits for a second front end to need
  a tool, since it is the part most likely to be shaped by one toolkit.
- **wgpu optional in the engine** (step 24): measured at 3 s of a clean
  build and 2 MB of a binary, against a build the desktop never runs.
- **A texture path for renderers** (step 7): no app on the library draws
  with wgpu.
- **Names.** `rawmakase-core` and `Context` are working names. The library
  could take the bare name `rawmakase` if the app's package gave it up,
  which reaches packaging, CI and every `-p rawmakase`.
- **The mask store as a value.** It is the one piece of shared state a
  server would want per job, and making it one changes every render entry
  point. Not needed for one app in one process.
- **The default system font.** An app passes it. Whether the library should
  also offer the lookup the desktop does, as a function an app calls, is
  undecided; called from inside, it would break the rule.
- **The catalog session** (`src/catalog_session/`): no window in it, but it
  depends on `platform` and nobody has asked for it.
- **The desktop's pixel readers on the GPU's 8-bit readback**, behind a
  parity check against the float path: a candidate, not built.
- **Memory limits** a caller can't set (the stage cache's 512 MB, the mask
  store's 256 MB, the kept AI Remove patches' 192 MiB): they become the
  context's when measured to matter.

## How each step is checked

- The moves: the tests move with the code, `scripts/deps.py check` and
  `scripts/crate-closures.sh` gain the new crates' rules, and the app's
  tests pass unchanged. No rendering reference is touched.
- Explicit inputs: the desktop renders, exports and lists what it did
  before, by its existing tests, and finds assets in both of its data
  folders; two contexts with two data folders in one process each get their
  own profiles, presets, lens corrections and fonts; a Lensfun database
  installed while a context lives is seen by it.
- Caches: the desktop's entries made before the change are still read; two
  contexts with one cache folder and two build ids don't read each other's.
- The library: the example crate's tests; the guide's changes list says
  what a change did to the surface; a cancelled decode, render and export each
  return the cancelled kind, and an invalid recipe, a changed file and a
  missing profile theirs; `render` and `render-batch`'s tests through it,
  printing what they print today.
- Features: CI builds the library with none, with each alone and with all,
  and checks that its tree has no SQLite (no `catalog` feature yet), and,
  as those features join, that a build without `install` has no HTTP
  client and one without `ai-denoise` no ONNX Runtime binding. The app's
  tree has no selection crate, as today.
- The session operations, at the session's own boundary: each of the four
  protections on opening; a save that fails; an edit made between a save's
  two phases; a held gesture through a save; export options changed alone;
  a frame finished after navigation, against a kept session and a new one;
  a whole-recipe step inside a frame and outside one, each one step and one
  Undo, with the mask count moved when the masks changed; an Undo to a
  History state whose settings equal the ones shown, and one to a state
  analysis changed since, each left to be saved.
- AI Denoise and the installers: a pack installed by an earlier release is
  still found installed; both installers' tests as they are and the AI
  masks extension's setup tests; a Lensfun download from a plain HTTP
  address is still refused, and its lock still gives up after its wait; a
  context that names a second ONNX Runtime is refused.
- Export settings: a file a later release wrote, read and written back
  through both forms, unchanged.
- Saved masks' identities: the pinned texts before and after.
- Apple platforms: the iOS build and the simulator test of step 8. What
  happens on a device is Safelight's to report.
- The reference apps: the measures under "Proof", each taken from the stage
  that makes it possible, `examples/embed` on every pull request and the
  UI examples when they or the library change, and the cold start repeated
  at the end of each stage.

## Beside the headless plan

The [headless plan](headless-plan.md) builds `rawmakase-cli`, which works on
files and never links the catalog. With this plan it is a binary over the
library without the `catalog` feature: step 20 writes its two main commands
that way, steps 16 and 18 take `import-profiles` and `lensfun` out of the
app crate, and the `environment` module is where it reads
`RAWMAKASE_DATA_DIR` and the rest. Moving the commands into a crate of
their own, the older-glibc builds and the server stay that plan's.

A context is also what the server's
[captured jobs](headless-plan.md#2-captured-jobs) capture from: once
nothing is read from the environment, a job's inputs are the values a
context holds.

That plan made removing wgpu from a headless build a question to measure
first. Step 24 measured it: about 3 s of a clean build and 2 MB of a
binary, too little for a build the desktop never runs.
