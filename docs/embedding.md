# RAWmakase as a library

`rawmakase-core` is RAWmakase for other apps: one crate an app links to open,
decode, edit, render and export photos as RAWmakase does, without the desktop
interface. This guide is for the programmer writing that app. How the library
was built, and what was deliberately left for later, is the
[library plan](embedding-plan.md).

**What it does:** one photo, start to finish: opening it, decoding, editing
its settings, presets and Auto, with Undo, Redo and unsaved changes in an
edit session, rendering a view on the CPU or the GPU and exporting a file,
with AI Denoise (the `ai-denoise` feature). Catalogs, Merge to HDR and
downloading model packs come when an app asks for them. Nothing is stable
before 1.0: pin a release tag. The library's public items are listed in
[`crates/rawmakase-core/public-api.txt`](../crates/rawmakase-core/public-api.txt),
which CI compares with the code. The listing names the library's own
items; a type it re-exports from a crate under it (`ToneCurve`, `Control`,
`OutputSpace` and the others the listing's `pub use` lines name) is listed
by name only, so a change to one of their methods is not seen there.

## Depending on it

The library is not on crates.io. Depend on it by path, or by git at a
release tag (the first release that has it is still to come):

```toml
[dependencies]
rawmakase-core = { git = "https://github.com/pch/rawmakase", tag = "vX.Y.Z" }
```

That is the only RAWmakase crate an app names. The crates under it
(`rawmakase-model`, `rawmakase-decode` and the others) are how it is built;
their own public items promise nothing.

Its features (`edit`, `export`, `ai-denoise`, `ai-upscale` and the `gpu-*`
ones) are additive: turning one on adds items, and code that compiles without it
still compiles with it, since another crate in an app's build may turn it
on. A type whose fields or variants a feature changes is
`#[non_exhaustive]`, what a feature adds to a type every build has is a
method, never a public field, and a type that is `Send`, `Sync`,
`UnwindSafe` or `RefUnwindSafe` stays so. So an `ExportRequest` is made by
`ExportRequest::new` and changed in place, and a match on a `GpuBackend`
has a `_` arm. Three features change what runs:

- With a `gpu-*` feature, a context never given a `Gpu` opens a device of
  its own and renders on it (`Gpu::Open`, the default).
- With `ai-denoise`, an export of an edit with AI Denoise on and no service
  in its request is `Invalid` ("give the export an AI Denoise service"),
  where it was `Unsupported`.
- With `ai-upscale`, an export of an edit where `Recipe::uses_ai_upscale()` is
  true and no service is in its request is `Invalid` ("give the export an AI
  Upscale service"), where it was `Unsupported`.

It builds for Linux, Windows, macOS, and iOS and iPadOS (`aarch64-apple-ios`,
and `aarch64-apple-ios-sim` for the simulator). On Apple's systems a HEIC is
decoded by ImageIO, and the library links ImageIO's name for an ISO gain map,
which macOS 15 and iOS and iPadOS 18 added: an app built on it runs on those
or later.
[`examples/swift`](../examples/swift/README.md) shows it from SwiftUI
through UniFFI, with tests that run in the iOS simulator.

## The context

An app makes one [`Context`] when it starts and keeps it. Everything the
library needs to know about where it runs is given to the context as values:
RAWmakase's code in the library reads no environment variable and starts no
program to find it out.

```rust
use rawmakase_core::{CacheLimits, Context};

let ctx = Context::builder()
    .cache(&app.cache_dir, CacheLimits::default(), app.build_id())
    .build()?;
```

What the context takes today:

| Value | What for | Default |
| --- | --- | --- |
| The data folders, in order | Imported lens profiles, camera profiles and XMP presets are looked for in each one's `lens-profiles`, `camera-profiles` and `xmp-presets`; Lensfun's database and the presets' order are kept in the first | None: only RAWmakase's own profiles and presets |
| The cache folder, its limits and a build id, given together | Decoded photos and AI Denoise's results are kept there, up to the limits (4 GiB and 10 GiB by default), and Camera Look's fits | No cache |
| A folder chosen for the cache's entries (`ContextBuilder::cache_folder`) | Decoded photos and AI Denoise's results are kept in it instead, as the desktop's Preferences choose one | The cache folder's own |
| The GPU, with a `gpu-*` feature (`ContextBuilder::gpu`) | What renderers render on: a device of the context's own, opened with the backends, flags, power preference and DirectX compiler's folder an app gives (`Gpu::Open`), or none (`Gpu::Off`) | A device of its own, with every backend compiled in |
| This computer's own data folder, with `ai-denoise` (`ContextBuilder::local_data_dir`) | AI Denoise's model pack is looked for in its `models`, where the desktop installs it | None: no model |
| The ONNX Runtime library, with `ai-denoise` (`ContextBuilder::onnx_runtimes`) | The library files AI Denoise may run on, by their absolute paths, tried in order until one loads; never looked for | None: AI Denoise fails saying so |

The build id names the build that made a cache's entries; entries of another
id are not read. There is no default, since a default would let a newer
library read an older one's results: give one that changes whenever your app
or the library changes, such as your app's version and build number. A new
build id makes each photo's decode, AI Denoise result and Camera Look fit be
made again, once, the first time it is asked for, and the former build's
entries are never read again. They are not deleted at once: the decoded
photos and AI Denoise's results are trimmed least recently used first when
their cache passes its limit, so a former build's entries can fill the limits
until then (an app on a device with little storage gives smaller ones), and
Camera Look's fits, about 100 KB each and made only for photos without color
data, are never trimmed.

More values join as the library takes them (fonts, catalogs' folders); a
value is offered only once the library reads it from the context.

What a photo without an edit starts from is not the context's, since an
app's preferences change it while photos are open: `Context::raw_defaults`
reads the raw defaults the app's preferences choose (Adobe Default, a camera
profile, look or LUT, or a preset, for every camera, for each camera, or for
a camera's in-camera picture style), and each photo is given them. An app
makes new ones when its preferences change; a photo started from the old
ones keeps what it started from.

## An editor

What an app with a window holds for the photo it shows is an `Editor` (the
`edit` feature): the photo, its decode, its edit session and the renders of
what is shown, and the rules between photos:

- **Every call names its photo** by the `PhotoKey` the app asked for it with.
  A call naming a photo no longer shown (a slider moved as the next photo
  opened) is `NotOpen` and changes nothing; an interface drops it without a
  word, as `Error::came_too_late` says.
- **Opens land in the order they were asked**, wherever they run: `ask` on
  the interface's thread names the photo, `open` decodes it off that thread.
  An open a later one superseded is `Cancelled`, and its decode stopped.
- **No photo is let go of with its edit.** The photo an open replaces, or
  one closed, is handed back with its edit (`Closed`) for the app to save,
  between saves and never in the middle of one.
- **Saves land in the order they were taken**, with the app's own store and
  its own error.
- **Quitting closes the photo first.** Dropping the last `Editor` drops the
  photo shown with its unsaved changes, without a word: an app that quits
  closes it (`Editor::close`) and saves what it hands back, and waits for
  that save to succeed, since a save under way is not a saved edit.
- **Each change returns the revision of its frames.** A frame of a lower
  revision than the photo's first (`Opened::revision`) is of the photo
  before, and the interface doesn't show it.

The app keeps its threads (the render thread runs `Renders`), where an edit
is stored, its preferences, export, and what is on screen.

```rust
use rawmakase_core::{Context, Editor, Gesture, Parameter, RawDefaults, Rendered, View};
use std::sync::mpsc;

fn main() -> rawmakase_core::Result<()> {
    let ctx = Context::builder().build()?;
    let (editor, mut renders) = Editor::new(&ctx);
    // The render thread is the app's, and so is its stack size.
    let (frames, shown) = mpsc::channel();
    std::thread::spawn(move || {
        renders.run(|rendered| match rendered {
            Rendered::Frame { tag, frame, .. } if !frame.is_draft() => {
                let _ = frames.send((tag, frame));
            }
            Rendered::Frame { .. } => {} // a draft, shown while a slider moves
            Rendered::Failed { tag, error } => eprintln!("revision {tag}: {error:#}"),
        })
    });
    editor.set_view(View::Fit(1600)); // nothing renders before there is a view

    // Where the user picks the photo, on the interface's thread:
    let key = editor.ask();
    // Off that thread, as it decodes the whole photo:
    let defaults = ctx.raw_defaults(&RawDefaults::default());
    let opened = editor.open(key, "photo.dng", &defaults, None)?; // or its stored edit
    if let Some(mut replaced) = opened.replaced {
        // The photo before, with its edit: saved before it is opened again.
        replaced.save(|recipe| recipe.save_to("before.edit.json"))?;
    }

    // A slider dragged and let go: one History step.
    let edited = editor.edit(key, Gesture::Held, |photo, recipe| {
        photo.set(recipe, Parameter::Exposure, 0.3)
    })?;
    edited.value?;
    editor.release(key);
    // The frame that shows it, or a later one. (A frame below the photo's
    // first revision, `opened.revision`, would be of the photo before.)
    let (revision, frame) = loop {
        let (revision, frame) = shown.recv().expect("the render thread runs");
        if revision >= edited.revision {
            break (revision, frame);
        }
    };
    println!("revision {revision}: {}x{}", frame.width(), frame.height());

    // Saved to the app's store; the inner result is the write's own.
    editor.save(key, |recipe| recipe.save_to("photo.edit.json"))??;
    // An export names its photo when the button is pressed, and runs later.
    let snapshot = editor.snapshot(key)?;
    let _ = (snapshot.photo(), snapshot.recipe());
    Ok(())
}
```

`edit`'s change and `read` run with the editor locked: they take what they
need and return, and call nothing slow. Auto and a preset that measures the
photo work on a `Snapshot`'s decode first, and set their result with `edit`
only if the recipe is still the snapshot's. A view that changes
continuously (a window resized, a region panned) cancels each render as it
changes: an interface says the view once it settles. An app with threads
and state of its own, as Safelight has, builds on what the editor is made
of: an `EditSession` per photo and a `RenderLoop` per view.

## A photo, start to finish

A whole program: open a photo, edit it in a session with Undo, save the
edit, read it back and export it. A context needs nothing to start with: no
data folder means only RAWmakase's own profiles and presets, and no cache
means each decode reads the file again. `Cancel::NEVER` is the `Cancel` of
work nothing will cancel; an app's own is `Cancel::new(&flag)`, over an
`AtomicBool` it sets.

```rust
use rawmakase_core::{
    Cancel, Context, EditSession, Existing, ExportRequest, Gesture, Parameter, RawDefaults,
    Recipe, View,
};

fn main() -> rawmakase_core::Result<()> {
    let ctx = Context::builder().build()?;
    let photo = ctx.open("photo.dng", Cancel::NEVER)?; // metadata and the profiles that fit
    let defaults = ctx.raw_defaults(&RawDefaults::default()); // Adobe Default
    let started = photo.starting_recipe(&defaults)?; // and a note if the defaults couldn't be used
    let mut session = EditSession::new(started.recipe);

    // Each change is one History step; `edit` returns what the change returns.
    let exposure = photo.value(session.recipe(), Parameter::Exposure);
    session.edit(Gesture::Released, |r| photo.set(r, Parameter::Exposure, exposure + 0.5))?;
    session.edit(Gesture::Released, |r| photo.set(r, Parameter::Temperature, 5200.))?; // kelvin
    session.edit(Gesture::Released, |r| r.curve_mut().insert([0.25, 0.2]));
    session.undo(); // the curve point
    session.redo();

    // Where the edit is kept is the app's: the recipe to write, then how
    // the write went. A file of it is written whole or not at all.
    if let Some(save) = session.begin_save() {
        let written = save.recipe().save_to("photo.edit.json");
        session.finish_save(save, written.map_err(|e| format!("{e:#}")));
    }
    let recipe = Recipe::load_from("photo.edit.json")?;

    let image = photo.decode(rawmakase_core::Decode::Full, Cancel::NEVER)?;
    let frame = ctx.render(&image, &recipe, View::Fit(1024), Cancel::NEVER)?;
    println!("{}x{} on screen", frame.width(), frame.height());

    let mut request = ExportRequest::new("photo.jpg");
    request.existing = Existing::Replace; // without it, a file already there is `Exists`
    let exported = photo.export(&recipe, &request, Cancel::NEVER, |_| {})?;
    for notice in &exported.notices {
        eprintln!("photo.jpg: {notice}");
    }
    Ok(())
}
```

- **A photo** keeps its metadata and the camera profiles that fit. A RAW's
  photo keeps none of its bytes or pixels; a rendered file's (a JPEG, a HEIC,
  a TIFF) keeps its decoded pixels from opening, 12 bytes each, until the
  photo is dropped. A decode of either kind refuses a file changed since it
  was opened (`Changed`); a RAW's reads the file again, unless the app still
  holds the photo's last full decode.
- **A recipe** is the library's `Recipe`, changed by the library's rules.
  Change a slider with
  `Photo::set`, which brings along what depends on it, in the recipe's units,
  those of `Photo::control`'s range (Contrast from −1 to +1, which its text
  shows as −100 to +100; Temperature in kelvin for a RAW, relative for a
  rendered file), read it with `Photo::value`, and draw it from `Photo::control`: its
  range, step, scale, value and text. A profile is
  one of `Photo::profiles`, or a file read for the photo
  (`Photo::load_profile`), chosen with `Photo::set_profile`. Each
  `Parameter` has a name (`exposure`, `temperature`) for a binding.
  HDR and AI Denoise are switches on the recipe itself (`set_hdr`,
  `set_ai_denoise`), which need nothing of the photo. Presets apply with
  `Photo::apply_preset`, measuring their Auto settings on a decode and
  their Upright on a full one. Its `Applied` says why a Guided Upright's
  guides correct less than they might (`Applied::upright`): a
  `GuidedUpright`, `Partial` when they corrected as nearly as they allow or
  `NotApplied` when they corrected nothing, with an `UprightIssue` to match
  on (`TooFew`, `TooShort`, `SameLine`, `TooSteep`, `Disagree`) and
  show, in Develop's words, with `message` or `{}`. `Photo::auto_tone` and
  `auto_white_balance` are the Basic panel's Auto.
- **An edit session** (`EditSession`, the `edit` feature, on by default)
  holds the recipe while it is edited, with its History and whether it has
  changes not yet saved. Each change is `EditSession::edit` with the same
  calls on the recipe it is given (`Photo::set`, the curve's methods), and
  a `Gesture` saying whether the control is still held: a drag is one
  History step once it is released (or `release` is called), and a change
  that changes nothing is none. `undo`, `redo`, `can_undo`, `can_redo` and
  `has_unsaved_changes` are what an Edit menu shows. Where the recipe is
  saved is the app's: `begin_save` gives a `Save` with the recipe to write,
  and `finish_save` takes it back with how the write went, so an edit made
  while it is written, on another thread, still needs saving afterwards, and
  the result of a save another has replaced counts for nothing.
- **A renderer** (`Context::renderer`) is kept by the thread that renders
  a view: the whole photo at a size, or a region at 100%. Before an edit's
  frame, `Renderer::draft_due` says whether a reduced draft should be shown
  first, as the desktop does, and `render_draft` renders it.
- **An export** (`Photo::export`) develops the photo in full, using a full
  decode the app holds, and writes what an `ExportRequest` asks: its
  target, in the format the file's extension names, encoded as its
  `ExportSettings` choose (quality, color space, HDR, size, metadata). It
  never replaces a file unless the request says `Existing::Replace`, and
  never the photo's own. It returns what it wrote (`Exported`: the size,
  an HDR export's peak) and what it has to say of the file as `Notice`s (a
  JPEG over its size limit, a Guided Upright whose guides couldn't be
  solved), which print in the desktop's words. A preset's Upright mode or
  Straighten Auto is measured for the photo by `apply_preset` and
  `apply_settings` when they are given its full decode, so a render shows
  what the export writes; given a half-size draft or nothing, they leave it
  unmeasured, a render leaves it out, and the export measures it on its full
  decode, as the desktop's batch export does. It renders on the CPU, the reference, unless the context was built
  with `gpu_exports(true)` (a `gpu-*` feature): faster, with the GPU's
  pixels.
- **A recipe's saved form** (`Recipe::to_json`, `Recipe::from_json`) is the
  whole edit, spots, masks and profile with it, in the versioned form
  RAWmakase saves edits in, which later releases read: what an app keeps
  as a photo's edit, in a file with `Recipe::save_to` (written beside it
  and put in place, so a failed save leaves the last one) and
  `Recipe::load_from`, or wherever else it keeps them. A preset
  (`Photo::save_as_preset`) is what is shared between photos, and leaves
  the photo's own parts out; `Context::recipe_from_preset` reads it back as
  a recipe to render as it stands. `Context::load_preset` reads XMP presets
  (Lightroom's, Camera Raw's) to apply to a photo with `apply_preset`, not
  this file: applying a RAWmakase preset over a photo's own edit waits for
  an app that asks.

A context is cheap to clone, and a clone is the same context. It is `Send` and
`Sync`.

## AI Denoise

With the `ai-denoise` feature, an export of an edit with AI Denoise on runs
it, as the desktop's export does. Its service is the app's:
`Context::ai_denoise` makes one, with one worker thread that loads the model
once and runs one photo at a time, and the app keeps it, gives it to each
export that needs it (`ExportRequest::set_ai_denoise`), and stops it when it is
done (`AiDenoise::stop`, which waits until the deadline it is given and no
longer). Its results are kept in the context's cache, so an export of the
same file again, with any setting changed, reuses the result.

An edit has AI Denoise on through `Recipe::set_ai_denoise(true)`, as the
Detail panel's switch does it: Luminance and Color noise reduction go to 0,
since the denoised photo has no noise left for them, and its Amount
(`Parameter::AiDenoiseAmount`) is kept. That is the edit to make. An edit
whose saved form has only the switch on keeps its Color noise reduction and
renders a little differently (on one test photo, by up to 3 of 255 on 8% of
its pixels).

```rust
let ctx = Context::builder()
    .local_data_dir(&app.local_data)       // models/ holds the model pack
    .onnx_runtimes([&app.onnx_runtime_library]) // the library files themselves
    .cache(&app.cache_dir, CacheLimits::default(), app.build_id())
    .build()?;
let ai = ctx.ai_denoise();
let mut request = ExportRequest::new(out);
request.set_ai_denoise(Some(ai.clone()));
photo.export(&recipe, &request, cancel, |_| {})?;
ai.stop(Duration::from_secs(3));
```

The library downloads nothing: the model pack is installed in the local
data folder's `models` by the desktop app (or, once the plan's `install`
feature joins, by the app through the library). Without it, an export of an
edit with AI Denoise on is `Missing(Model)`; without a service in the request,
with another context's, or with a context given no local data folder or no
ONNX Runtime library, it is `Invalid`; with a service that was stopped,
`Other`; and without the feature, `Unsupported`. Each is refused before the
photo decodes. Libraries given none of which loads (no such file, not an
ONNX Runtime library, or a version this build can't use) are `Invalid` too,
as giving none is: they are the app's values, and the message names each
with why. That is found out when the model first loads, after the photo has
decoded. The library looks for none: an app that found several, such as its
own download and the one it was installed with, gives each
(`ContextBuilder::onnx_runtimes`), and they are tried in that order
until one loads. A renderer does not
run AI Denoise: a frame of an edit with it on renders as if it were off.

On Apple Silicon (a Mac on macOS 14, an iPad or an iPhone on iPadOS or iOS 17,
or later; not the iOS simulator: `AiDenoise::neural_engine_available`), the
model can run on the Neural Engine instead, which the app chooses with
`AiDenoise::set_neural_engine(true)`, as the desktop's Preferences > Performance
does. It runs a model converted for the Neural Engine, in half precision, and
needs no ONNX Runtime library; its results are kept apart from the GPU's and the
CPU's. If it fails to load or run the model, the service gives it up and the
photo runs on CoreML's GPU through the context's ONNX Runtime library; why is
kept (`AiDenoise::neural_engine_failure`) and told with the export's error should
that run fail too, and an export the service can then run nowhere is refused
before the photo decodes. Choosing it again tries it again, unless a load of its
model never finished, which nothing tries again until the app restarts. An app
that may meet a failure gives a runtime too.

A process runs one ONNX Runtime, loaded the first time a model runs: a
second context none of whose libraries is the one loaded is refused, naming
them and the one loaded, when it first runs one.

## The GPU

Renderers render on the GPU with one of the `gpu-*` features: `gpu-metal`,
`gpu-vulkan` or `gpu-dx12`, each wgpu's backend of that name, none on by
default and each compiled only on its own systems. An app turns on its
target's, as the examples do:

```toml
[target.'cfg(target_vendor = "apple")'.dependencies]
rawmakase-core = { git = "…", tag = "…", features = ["gpu-metal"] }
[target.'cfg(windows)'.dependencies]
rawmakase-core = { git = "…", tag = "…", features = ["gpu-dx12"] }
[target.'cfg(all(unix, not(target_vendor = "apple")))'.dependencies]
rawmakase-core = { git = "…", tag = "…", features = ["gpu-vulkan"] }
```

Without one, there is no GPU to configure and every renderer is the CPU's.
With one, the context opens a device of its own when its first renderer is
made, unless told not to (`Gpu::Off`). Its backends are tried in the
order `GpuOptions::backends` gives, by default DirectX 12 before Vulkan as
the desktop tries them (#623); `GpuBackend` is `#[non_exhaustive]`, since
another crate in the build may turn on a backend the app doesn't name.
Nothing is read from the
environment: DirectX 12's shader compiler is loaded from the folder
`GpuOptions::dxc_dir` names, never from beside the executable, which in an
Electron app is Electron's, and FXC compiles without it.
`Context::gpu_adapter` names the adapter, or says why there is none.

A renderer on the GPU renders what the GPU port covers there and the rest on
the CPU; `Frame::on_gpu` says which. A frame asked for as pixels
(`Renderer::render`) is finished on the GPU and read back as 8-bit RGBA, so
its `rgb16` is the 8-bit values widened. A frame is pixels, never a texture
on the app's own device: no app on the library draws with wgpu yet (Electron
and SwiftUI can't use its textures), so the plan defers that until one asks.

A frame larger than the device's textures or buffers is finished on the CPU,
and the next one that fits is the GPU's again. A device
that is lost or destroyed is not recovered: renders on it fail, and today
may panic inside wgpu, so an app that loses its device makes a new context.

Each renderer compiles its shaders as it first needs them, which costs more
than a small frame on the CPU: `Context::render`, which keeps nothing,
renders a frame of up to a megapixel on the CPU and a larger one on a new
renderer on the GPU (on a 24 MP photo on a Radeon 780M, 339 ms on the CPU
against 404 ms on the GPU at 512 pixels, and 1,759 against 512 ms in full).
An editor, or an app rendering many thumbnails on one thread, keeps a
`Renderer`, which renders on the GPU every time. The GPU
port's agreement with the CPU is validated on an Apple M1 Pro; other GPUs
can differ a little more (an AMD Radeon 780M exceeds two of its test
tolerances slightly).

## Errors

Every operation returns `rawmakase_core::Error`. Its `kind()` says what
happened, for the kinds an app treats differently:

| Kind | Means | What an app usually does |
| --- | --- | --- |
| `Cancelled` | The `Cancel` the call was given was set, or an `Editor` open a later one superseded | Nothing: the app asked for it |
| `Unsupported` | A file or request RAWmakase doesn't handle (a CMYK JPEG) | Says so, with the message |
| `Missing(what)` | Something named isn't there: a `File`, a `Profile` an edit names, the `Raster` a mask or AI Remove spot was made from, or the `Model` AI Denoise runs | Offers to find or install it |
| `Changed` | The file is not the one the work was made for | Opens the photo again |
| `Exists` | The destination is already there | Asks whether to replace it |
| `Invalid` | A recipe, setting or value that doesn't validate | Shows the message |
| `NotOpen` | The photo an `Editor` call names is no longer the one shown | Nothing: the call came too late, and nothing changed |
| `Other` | Anything else | Shows the message |

`{}` prints the outermost message and `{:#}` the whole chain of causes, as
the `rawmakase` command line prints its errors. `ErrorKind` is
`#[non_exhaustive]`: match it with a `_` arm.

## Threads

The API is synchronous. Long operations take a `Cancel`; an export reports
progress through a callback; pixel work runs on rayon's pools. The calling
thread needs little stack once the library is built optimized, as the
workspace builds it (`opt-level` 1): opening, a full decode, a render and an
export of an edited photo fit in 256 KB (they measured 128 KB for a RAW, and
112 KB for a JPEG, a PNG, a HEIC, a JPEG XL or a WebP), except opening an
AVIF, whose AV1 decoder needs about 336 KB (about 400 KB built at
`opt-level` 3, as a release build is); tests keep both true, at 256 KB and,
for an AVIF, 512 KB. So a build with the library optimized may call it
from Swift's secondary threads (512 KB) and Grand Central Dispatch's.
Unoptimized (`opt-level` 0, a debug build's default for every crate), it needs
more than those threads have to open a rendered file, about 656 KB, as its
color transform builds a table on the stack; a renderer on the GPU needs
about 416 KB to compile its shaders the first time. A debug build must
therefore build the library's crates optimized, with `opt-level = 1` under
`[profile.dev.package."*"]`, which brings them back to the figures above, or
call the library only from threads of 1 MB or more. Rayon's pool, where the
pixel work runs, has Rust's default stacks. The library
starts one thread of its own: AI Denoise's worker, when its service is first
asked for a result. It ends when the app stops the service, or when the last
handle on it is dropped, and nothing waits for it as it ends.

`Context`, `Photo`, `Image`, `Error` and `Editor` are `Send` and `Sync`; a
`Renderer` and an editor's `Renders` are `Send` and belong to one thread.
An `Editor` runs its renders on the thread the app gives `Renders::run`, and
ends it when the last `Editor` is dropped, which drops the photo shown with
its edit (an app closes it first to save it); `close` and `save` wait for a
save under way, so they belong off the interface's thread, and a `save`'s
write doesn't call the editor. An editor built on the parts instead
runs a `RenderLoop` on a render thread of its own
(`RenderLoop::run`, which blocks) and submits each edit to it from any
thread as a `RenderJob`. The edit waiting is replaced and the running one
finishes and shows; a draft renders first when `Renderer::draft_due` asks
for one, and its frame follows once no newer edit has come for the quiet
time (`RenderLoop::QUIET`, 50 ms, unless `quiet` sets another). A frame
older than the one shown, and a draft after its own edit's frame, never
reach the app, and a job whose `cancel` the app sets, because its photo or
view is gone, is dropped without a word. A render that panics is reported
as its job's failure, and the loop goes on. `RenderLoop::close` ends `run`
after the render it is in; nothing joins the thread.

## What is shared in a process

Two contexts in one process, with different folders, each see their own
profiles, presets, lens corrections and caches. The library keeps a few
things once per process, each where sharing can't change a result:

- **The mask store**: a raster is named by the digest of its pixels and
  checked against it when read, so whichever reader has it gives the same
  pixels. Two contexts share rasters and nothing else.
- **Content-addressed caches**: the recipe asset cache and the look
  sources, verified the same way (the look sources are never freed, which a
  long-running process will notice before a desktop does); a color
  transform, the parsed profile catalogue and a Camera Look fit being made;
  and the last AI Remove patches decoded, four at most and up to 192 MiB
  together.
- **The ONNX Runtime library**, which a process loads once: a context none
  of whose libraries is the one loaded is refused, naming them and the one
  loaded, when it first runs a model.
- **The lock that keeps GPU work off a surface being resized.**
- **Two things a process can only do once.** Where HEIC is decoded by the
  system's libheif (Unix other than Apple's), the library is opened once and
  a handler registered for the process's exit waits up to two seconds for
  decodes still running, then ends the process at once rather than let
  libheif's own teardown crash under them. On Apple platforms, a Core ML
  load that stalls past a minute turns the Neural Engine off for the rest
  of the process.

## On iPadOS and iOS

The library builds for `aarch64-apple-ios` and `aarch64-apple-ios-sim`, as
CI checks, with Metal for its GPU. What an app on an iPad or an iPhone meets
beyond that:

- **Memory is counted as the system sees it.** Apple's default allocator keeps
  large blocks it has freed, and iPadOS counts them against the app. Safelight
  measured a full-size Leica photo's peak at 4.6 GB, and at 3.2 GB once blocks
  of 16 MB and more were mapped directly (Leon Bergmann's measurement). The
  allocator is the app's choice: the library allocates through Rust's global
  allocator, which the app's own Rust crate sets (`#[global_allocator]`). The
  desktop app keeps the default and gives those blocks back when its work goes
  quiet and while a photo loads (`platform::memory::release_freed` in the
  desktop's code, measured on macOS); the library does neither, and whether
  that way works on iPadOS is unmeasured.
- **What a photo being edited holds, on every platform.** The decode the app
  holds as an `Image` is the photo's pixels, 12 bytes each (565 MB at 47
  megapixels). A renderer adds a noise-reduced copy of them, on the CPU, while
  Color or Luminance noise reduction is on, as it is in a RAW's starting
  recipe (Color at 25); on the GPU it uploads the copy it renders from once and
  keeps it resident, as many bytes again, when it fits the device's buffer
  limits; and it keeps the reduced levels the fitted view is drawn from. Measured
  on a 47-megapixel photo at 100% with a renderer on the GPU: 2.2 to 2.8 GB,
  and 1.5 to 2.1 GB with noise reduction off; on an iPad's unified memory all
  of it counts. The renderer, not the `Image`, is what keeps these: once the app
  has dropped the photo's `Image` (and, for a rendered file, its `Photo`), it
  usually lets the photo go at its next render of another photo, though a photo
  rendered without noise reduction can stay until a later render of the fitted
  view or of a region's draft.
  Dropping the renderer, or closing a `RenderLoop`, which drops its own, frees
  all of it; until then, the photo before is still held while the next one
  decodes.
- **Threads**: Swift's secondary threads and Grand Central Dispatch's have
  room for the library once it is built optimized, which a debug build must
  ask for (see Threads).
- **The cache folder** is the app's to give, inside its container (the
  library never looks for a home folder or reads an environment variable for
  a folder), and so are its limits: the defaults (4 GiB of decoded photos and
  10 GiB of AI Denoise's results) are the desktop's, and a device with little
  storage wants smaller ones. A new build id makes its entries again once (see
  The context).

## Selections

Select Subject, Sky and Background run models the library doesn't link:
they are `rawmakase-selection`'s, beside it, which the desktop runs through
its AI masks extension. A mask made from a selection names its pixels,
which RAWmakase keeps in its catalog, apart from the recipe: a render or an
export of a recipe with one whose pixels this process hasn't been given is
`Missing(Raster)`, and `Photo::save_as_preset` refuses one as `Invalid`.
An app that runs the selection networks itself (on the Neural Engine, say)
uses `rawmakase-selection` directly: `rawmakase_selection::networks` gives
what each network is fed (`sky_input`, `panoptic_input`, `encoder_input`) and
reads its answers (`SkyAnswer::coverage`, `PanopticAnswer::labels`,
`Embedding::from_outputs`), exactly as the crate's own sessions feed and read
them, with each network's input and output names in `manifest::names`; and
`Subject::load_decoder` loads SAM 2's decoder alone, which answers clicks
(`Decoder::segment`) and finishes Subject (`Decoder::analyze_from`). Its
loading options and errors are `rawmakase-inference`'s (`LoadOptions`,
`InferenceError`), which the app names from that crate until the selection
crate re-exports them; a model's files, and whether a folder holds them, are
`rawmakase-pack`'s (`PinnedFile`, `is_installed`), named from that crate
likewise. Giving the library coverage as a mask comes when an app
asks for it.

## Changes

Each change to the library's public items is noted here. Nothing is
promised before 1.0. The items are listed in
`crates/rawmakase-core/public-api.txt` and compared in CI, which also checks
that every type an item names is one an app can name from the library; a
change to the listing comes with a line here.

- **Started**: `Context` with its cache (folder, limits, build id), `Error`
  and `ErrorKind`.
- **Data folders**: `ContextBuilder::data_dirs` and `Context::data_dirs`; the
  cache's build id now keys its entries.
- **One photo, start to finish**: `ContextBuilder::raw_defaults`;
  `Context::open`, `presets`, `load_preset`, `renderer`, `render` and
  `export` (the `export` feature, on by default); `Photo`, `Decode`, `Image`
  and `DecodeStats`; `Parameter`, `Control`, `Scale`, `Preset` and `Applied`;
  `Photo::save_recipe` and `Context::load_recipe` (now `save_as_preset`
  and `recipe_from_preset`);
  `Renderer`, `Frame` and `View`; `Mailbox`, `Numbered`, `Taken` and `Shown`; and the
  model's `Recipe`, `Metadata`, `CameraProfile`, `ToneCurve` and `Inserted`,
  interop's `RawDefaults` and `ExportSettings`, and `Cancel`, re-exported.
  `ExportSettings::load` and `save` still read and write the desktop's own
  file in its data folder; step 15 gives them a path. The values their
  fields take are re-exported too: `Format`, `Include`, `OutputSpace`,
  `HdrOutput`, `HdrGamut` and `HdrTransfer`, and `DefaultChoice` and
  `CameraDefault`. `Image::output_size` and `size_in` return a `Result`,
  since they resolve the recipe as the renderer does. An export writes the
  format its file's extension names, whatever the settings' `format`.
- **The model's Recipe from main**: `Recipe::lens_file_correction` and its
  three methods, which came with the re-exported `Recipe`.
- **Export settings of the library's own**: `ExportSettings` is the
  library's, with only what an export honours: the color space or HDR
  encoding, quality, lossy JPEG XL, a JPEG's size limit, a long edge, the
  resolution and which metadata goes in. The desktop dialog's settings it
  replaces (their folder, naming, watermark, Send To, and `load` and
  `save` of the desktop's own file) are no longer shown, nor `Format`: an
  export's format is its file's extension.
- **A photo's metadata and profiles of the library's own**: `Photo::metadata`
  is the library's `Metadata`, plain values (camera, lens, exposure, the
  decoded size, whether it is a rendered file or monochrome), and
  `Photo::profiles` gives `Profile`s, with their names and what kind they
  are. The decoder's `Metadata` and the model's `CameraProfile`, whose
  matrices, tables and renderer methods they showed, are no longer
  re-exported, and `Image::metadata` is gone.
- **The rest of the surface the library's own**: `Recipe` is the
  library's, over the model's: its point curve through `curve` and
  `curve_mut`, its profile's name through `profile`, HDR through `hdr`
  and `set_hdr`, `validate`, and `uses_ai_denoise`; its sliders through
  `Photo::set`, and its profile, one of `Photo::profiles`, through
  `Photo::set_profile`, which starts it at 100% and has the white balance
  and Black & White follow it, as the desktop's Profile menu does. `Parameter` is the library's list of the model's settings,
  with `ALL`, `name` and `named`. `Preset` is a handle with its id, name,
  group and kind; `Applied`, `RawDefaults`, `DefaultChoice` and
  `CameraDefault` are the library's values. `Cancelled`, which
  `Cancel::check` returns, is re-exported. The model's methods on these,
  which took the decoder's metadata and camera profiles, are no longer
  shown, and no item names a type an app can't name from the library.
- **Raw defaults given to each photo**: `ContextBuilder::raw_defaults` is
  gone. `Context::raw_defaults` reads raw defaults into `Defaults`, which
  `Photo::starting_recipe` takes, so an app whose preferences change gives
  new ones to the photos it opens next.
- **A held full decode used again**: while an app holds an `Image` of a
  photo's last full decode, the photo's next full decode and its export
  use it, through the same context.
- **A render loop in place of its parts**: `RenderLoop`, `RenderJob` and
  `Rendered` run what an editor's render thread does, which the Electron
  example had written out; `Mailbox`, `Numbered`, `Taken` and `Shown` are
  no longer shown.
- **The GPU**: the `gpu-metal`, `gpu-vulkan` and `gpu-dx12` features, and
  with them `Gpu`, `GpuOptions` and `GpuBackend`, `ContextBuilder::gpu`,
  `Context::gpu_adapter`, and wgpu, re-exported as `wgpu`.
  `Frame::on_gpu` and `into_rgba8` are there with or without them.
- **No texture path yet**: `Renderer::present` and `present_draft`,
  `Presented`, `reconfiguring_surface`, `Gpu::Device` and `Gpu::limits`
  are gone, before any release had them: no app on the library drew with
  wgpu. A frame is pixels, finished on the GPU.
- **Kinds the docs promised**: a recipe with another camera's profile is
  `Invalid`, `Photo::save_recipe`'s refusal of a mask made from a selection
  is `Invalid`, and sensor data RAWmakase can't develop is `Unsupported`,
  where each was `Other`.
- **One-off frames by size**: `Context::render` renders a frame of up to a
  megapixel on the CPU, with or without a GPU feature, and a larger one on
  the GPU; a kept `Renderer` uses the GPU.
- **A named full-size view**: `View::Full` renders the whole photo at its
  full size, which `View::Fit(0)` did; a `Fit` within 0 pixels is
  `Invalid`.
- **Export from the photo, as a request**: `Context::export` is gone.
  `Photo::export` takes the recipe, an `ExportRequest` (its `target`,
  `settings` and `existing`, an `Existing` in place of a `bool`), the
  `Cancel` and the progress callback, and returns an `Option<Notice>` in
  place of an `Option<String>`. A photo exports through the context it was
  opened with; a second context is no longer passed.
- **What is missing**: `ErrorKind::Missing` carries a `Missing`: a `File`,
  a `Profile` (a camera profile an edit names, or a calibration or look
  that a catalog's edit names) or a `Raster` (a mask's or an AI Remove
  spot's pixels).
  Nothing the library does can miss a preset or a model yet; `Missing` is
  `#[non_exhaustive]` for when they can.
- **Files the readers refuse are unsupported**: an AVIF that isn't AV1 or
  needs a crop applied, and a HEIF image that isn't HEVC or needs a
  property RAWmakase doesn't apply, are `Unsupported`, where they were
  `Other`.
- **Auto measures its own photo**: `Photo::auto_tone`,
  `auto_white_balance` and `apply_preset` refuse an image that is not a
  decode of the photo's file (the same file, and, where both were read, the
  same size and first 64 KB as opened) as `Invalid`, where they measured
  whatever they were given.
- **An edit session**: the `edit` feature, on by default, with
  `EditSession`, its `Gesture` and the `Save` a save begins with.
- **What `render` needed** (step 20, the command line written over the
  library): `Photo::starting_recipe` returns `Started`, the recipe and the
  note the desktop shows when a photo's raw defaults could not be used;
  `Photo::export` returns `Exported` (the size written, an HDR export's
  peak and the `Notice`), and with `ContextBuilder::gpu_exports` renders
  on the context's GPU; `Photo::load_profile` reads a profile file for the photo, and
  `Photo::set_profile` takes one, as it refuses only another camera's;
  `Recipe::to_json` and `Recipe::from_json`, the whole edit as RAWmakase
  saves one; `ContextBuilder::cache_folder`, a folder chosen for the
  cache's entries, which `build` refuses without a cache;
  `ContextBuilder::keep_decodes`, for a program that reads the cache but
  adds no photo's decode to it; and
  `Photo::apply_settings`, an XMP's settings applied as they stand, whole or
  refused, keeping the Upright corrections they record, where
  `apply_preset` applies what fits the photo, as Develop does; and
  `Photo::apply_settings_lenient`, which applies a photo's XMP settings on a
  best-effort basis (keeping stored Upright corrections and panel switches,
  while reporting unsupported spots, masks or settings in `Applied::skipped`).
- **AI Denoise**: the `ai-denoise` feature, with `ContextBuilder::local_data_dir`
  and `onnx_runtimes`, `Context::ai_denoise`, `AiDenoise` (`is_installed`,
  `stop`, and the Neural Engine: `set_neural_engine`, `neural_engine`,
  `neural_engine_available`, `neural_engine_failure`) and
  `ExportRequest::ai_denoise`; `Missing::Model`. An export of an
  edit with AI Denoise on runs it with the request's service, where it was
  refused as `Unsupported`; without the feature it still is. AI Denoise is
  switched on with `Recipe::set_ai_denoise` (read with `ai_denoise`), which
  zeroes Luminance and Color as Lightroom's switch does; a context may be
  given several runtimes, tried in order.
- **Finishing** (stages 5 and 6): `Photo::save_recipe` and
  `Context::load_recipe` are `Photo::save_as_preset` and
  `Context::recipe_from_preset`, named for the preset they write and read.
  `Exported::notice` is `Exported::notices`, a list, with
  `Notice::GuidedUpright`: an export measures what the edit has yet to
  measure (a preset's Upright or Straighten Auto) on its full decode,
  where it left it out. `EditSession::begin_save` is `#[must_use]`.
  `Recipe::save_to` and `Recipe::load_from` keep the whole edit in a file,
  written whole or not at all. `apply_preset` and `apply_settings` measure
  a preset's Upright on a full decode they are given, and
  `Preset::measures_photo` says so for one that names an Upright mode (a
  preset changing a lens setting needs the full decode too, which it can't
  see: pass the full decode whenever the app holds one).
- **The editor** (the `edit` feature): `Editor`, `Renders`, `PhotoKey`,
  `Opened`, `Closed`, `Current` and `Snapshot`, what an app with a window
  holds for the photo it shows, lifted from the examples: `Editor::ask`,
  `open`, `close`, `set_view`, `edit` (returning `Edited`), `reset`,
  `release`, `undo`, `redo`, `read`, `read_shown`, `snapshot` and `save`;
  `Closed::save`, `Snapshot::image`; `ErrorKind::NotOpen` and
  `Error::came_too_late`.
- **Picture-style & profile raw defaults** (#1423): `DefaultChoice::Profile`
  and `DefaultChoice::profile(&Profile) -> Option<Self>` (refusing
  `Camera Look (fitted)`), `StyleDefault`, `RawDefaults::styles`, and
  `Metadata::camera_look`.
- **Optical raw defaults** (#1820): `RawDefaults::lens_profile_corrections`
  and `RawDefaults::remove_chromatic_aberration`, independent opt-in booleans
  layered after Master / camera / Picture Style resolution for unedited RAWs
  without replacing the selected color profile.
- **A Guided Upright says why**: `Applied::upright`, a `GuidedUpright`
  (`Partial` or `NotApplied`) with its `UprightIssue`, for guides that
  can't be solved as drawn when `apply_preset` or `apply_settings` measures
  them on a full decode; guides corrected as nearly as they allow were
  measured without saying why. `apply_settings` returns `Applied` where it
  returned the `Recipe`. Its `substitute` names the profile it stood in
  for one the settings name that the camera lacks, and its `skipped` lists
  a Kelvin white balance it left out of a rendered file, both of which it
  used to leave unsaid, and
  `Notice::GuidedUpright` holds the `UprightIssue` where it held its
  message, which `{}` still prints.
- **Additive features**: `ExportRequest` and `GpuBackend` are
  `#[non_exhaustive]`, as their fields and variants change with the
  features, so turning one on never stops an app built without it from
  compiling. An
  `ExportRequest` is no longer written as a literal (`..ExportRequest::new`
  included): it is made by `ExportRequest::new` and its fields set in
  place. Its `ai_denoise` field, which only the `ai-denoise` feature had, is
  `ExportRequest::set_ai_denoise`, a method with the feature on a type
  every build with `export` has. A match on a `GpuBackend` has a `_` arm.
  `Context`, `Photo`, the editor's handles and `ExportRequest` stay
  `UnwindSafe` and `RefUnwindSafe` with a `gpu-*` feature or `ai-denoise`,
  where they had lost them.
- **Photo sidecar XMP without `SidecarForExtension`** (#1563):
  `Context::load_photo_settings` reads an XMP sidecar under photo-settings rules
  even when its writer omitted `photoshop:SidecarForExtension`.
- **Adobe Default baseline for photo sidecars** (#1618):
  `Photo::adobe_default` resolves Adobe Default for a RAW and rendered defaults
  with HDR off for a rendered photo, matching the baseline Lightroom and Camera
  Raw sidecars are stored relative to.
- **Reduced preview export** (#1642):
  `Image::preview` builds a highlight-recovered, reduced-resolution `Image`
  that preserves `photo_scale()` (setting `DecodeStats::reduced` to `true` when
  shrunk), `Image::can_export` reports whether a recipe can export directly from
  an `Image` without full-resolution-only stages (AI Denoise, AI Film Dust
  Removal, or Infrared Dust Removal), and `Photo::export_image` exports directly
  from a pre-decoded `Image` of the same photo without re-decoding at full
  sensor resolution.
- **Mask overlay weights**: `Image::mask_overlay_weights` computes 8-bit overlay
  alpha (`0..=255`) for a mask index at a given `max_edge` (`0` for full output
  resolution), returning `Result<Option<(u32, u32, Vec<u8>)>>`. It resolves the
  recipe with the same panel policy as rendering (switched-off Transform and
  Lens Corrections panels do not shift the overlay; a switched-off Masks panel
  returns `Ok(None)`), validates bitmap mask assets, and renders the pre-mask
  developed pixels through the full preview path when the mask contains color
  or luminance range components.
- **View-mapping coordinate helpers**: `Image::view_to_image`,
  `Image::image_to_view`, `Image::view_radius`, `Image::view_points_to_image`,
  and `Image::image_aspect` map coordinates and long-edge-normalized radii
  between rendered view space and camera-oriented image space across crop,
  straighten, rotation, flips, Transform/Upright, and resolved lens distortion.
- **Camera Raw HDR-to-SDR rendition** (#1733): `SdrRenditionMode` (`HdrOff`,
  default, and `CameraRaw`), `ExportSettings::sdr_rendition` (for plain SDR
  exports and gain-map bases of HDR edits), and `Notice::SdrRenditionFallback`
  (reported when Camera Raw SDR rendition falls back to HDR-off because the
  edit's HDR master cannot render; `Notice` is `Clone` rather than `Copy`).
- **AI Upscale** (#1725): the `ai-upscale` feature, with `Context::ai_upscale`,
  `AiUpscale` (`is_installed`, `stop`), `ExportRequest::set_ai_upscale`, and
  `Recipe::{ai_upscale, set_ai_upscale, uses_ai_upscale}` (strictly mutually
  exclusive with AI Denoise). An export where `Recipe::uses_ai_upscale()` is
  true (AI Upscale enabled with the Detail panel on; a stored
  `Recipe::ai_upscale() == true` with the Detail panel off exports at 1×) runs
  the 2× upscaler with the request's service (never falling back silently to
  1×), and `Image::can_export` refuses reduced previews when
  `Recipe::uses_ai_upscale()` is true. Interactive `Renderer` frames do not run
  AI Upscale.
- **Camera aspect markers**: `Metadata::aspect_marker` (and
  `Metadata::{aspect_marker_crop, aspect_marker_label}`) parses Sony viewfinder
  Aspect Marker metadata (MakerNote tag `0x2049`) separately from
  `camera_crop`, and `RawDefaults::apply_aspect_marker` (default `false`) opts
  unedited RAW photos into starting with that centered marker crop when no
  in-camera aspect-ratio crop is already present.
