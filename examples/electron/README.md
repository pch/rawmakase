# A photo editor in Electron on RAWmakase's library

A reference app, not a product: one window that opens a photo, edits it with
the Basic sliders (Temp, Tint, Exposure, Contrast, Highlights, Shadows,
Whites, Blacks) and a point tone curve, with Undo, Redo and a mark for
unsaved changes, saves the edit and exports it, built on
[`rawmakase-core`](../../crates/rawmakase-core/src/lib.rs) (its
[guide](../../docs/embedding.md)) as an app outside RAWmakase would be. It
is one of the library plan's reference apps
([`docs/embedding-plan.md`](../../docs/embedding-plan.md), "Proof").

It is a Cargo workspace of its own, with its own `Cargo.lock`, and
`rawmakase-core` is the only RAWmakase crate it depends on. The photo, its
recipe and the renderer stay on the Rust side; what crosses into JavaScript
is a control's name and value, a curve point added, moved or removed, Undo
and Redo, the controls' state and the edit session's history as JSON, and
frames as RGBA.

## Build and run

Rust (stable) and Node are needed; `npm install` fetches Electron.

```sh
npm install
npm run build                # the Node addon (release), into native/
npm start                    # builds it, then opens the window
npm start -- --photo=../../tests/corpus/charts/synthetic-d65.dng
```

Open a photo, drag the sliders (double-click a label to reset it), click the
curve to add a point, drag it, double-click it to remove it, and Export. Each
drag is one step for Undo and Redo (Ctrl+Z and Ctrl+Shift+Z, ⌘ on a Mac),
which come from the library's edit session, and the line under the photo says
"Edited" while the edit has changes not yet saved. Save writes the whole edit in
RAWmakase's saved form (`Recipe::to_json`), which `Recipe::from_json` reads
back. The
format is the extension you choose: JPEG, 16-bit TIFF or PNG, in sRGB. A file
already there is replaced, as the save dialog asked.

Frames render on the GPU of the system's backend (Metal on a Mac, Vulkan on
Linux, DirectX 12 on Windows), which `Cargo.toml` turns on, where there is a
hardware adapter, and on the CPU otherwise; the line under the photo says
which. DirectX 12's shader compiler is looked for beside the addon, as an app
would ship it, and Windows' FXC compiles without it.

## How it is put together

| File | What it is |
| --- | --- |
| [`src/editor.rs`](src/editor.rs) | The library's `Editor` with what this app adds: the context built from the app's folders, the render thread running the editor's `Renders`, and each operation in the interface's terms. The library holds the photo, its decode and its edit session (the recipe, its History and its unsaved changes), renders what is shown (the newest edit replaces the one waiting, a draft shows first when it says one is due, and a photo or view that goes away cancels its renders), numbers the revisions frames carry, and keeps opens and saves in order. An edit arrives as a control's name and a value, or a curve point added, moved or removed, held while the control is dragged, naming the photo by its key; the controls' state, the session's history and the revision go back as JSON, and frames as RGBA. A call naming a photo another has replaced, or an open superseded by a later one, changes nothing, and the page hears nothing of it. No Node in it. |
| [`src/binding.rs`](src/binding.rs) | The Node addon (napi-rs) over the editor, built with the `addon` feature. Opening and exporting return promises and run on Node's thread pool; frames come back through a thread-safe function. |
| [`main.js`](main.js), [`preload.js`](preload.js) | Electron's main process, which loads the addon and passes edits and frames over IPC, and the small API the page gets. Context isolation and the sandbox are on; the page has no Node. |
| [`renderer/`](renderer/app.js) | The page. Sliders are built from what the library says of each control (range, step, scale, text); nothing about a control is written in JavaScript. |
| [`src/bin/headless.rs`](src/bin/headless.rs), [`renderer/probe.js`](renderer/probe.js) | The measures' tools: the editor without a window, and a scripted run of the window. |

Where the app keeps RAWmakase's data (`main.js`, `folders`) is given to the
library as values: a data folder, and a cache folder with the addon's build
as the cache's build id. The app sets no environment variable and writes no
`unsafe`; its root denies it, since what `#[napi]` expands to allows it for
itself, and the editor forbids it. The render loop's scheduling and the
order of opens and saves are the library's, and tested there
(`rawmakase-core`'s `render_loop` and `editor` tests).

## Tests and measures

```sh
cargo test                   # the editor, without Node
cargo test -- --ignored      # the desktop's pixels; needs the desktop binary:
                             #   cargo build --bin rawmakase             (repository root)
npm run probe                # the scripted window: timings and screenshots in probe-out/
npm run build && electron . --probe=<dir> --photo=<file> --cpu   # the same on the CPU
cargo run --release --bin headless -- bench --home <dir> <photo> --edge <pixels> [--device cpu]
```

- **The editor** ([`tests/editor.rs`](tests/editor.rs)): on the color-chart
  DNG, as the addon drives it: controls by name, the curve, Undo, Redo and
  unsaved changes, a new view or photo, and calls naming a photo another has
  replaced.
- **The desktop's pixels** ([`tests/pixels.rs`](tests/pixels.rs)): the
  example's 16-bit TIFF and `rawmakase render --recipe` of the same photo with
  the recipe the example saved as a preset (`headless --recipe`) decode to
  equal pixels, each program with an
  empty data folder of its own.
- **Live editing** (`npm run probe`, `headless bench`): the time from a
  slider's change to pixels in the page, in parts, beside the same render
  called from Rust, and the editor itself timed from a slider's change to its
  frame's RGBA with no Node. Each records the frame's size.

Node and Electron are not built in CI. Its "Electron example" workflow
formats, lints (with and without the addon) and tests the Rust side, the
desktop's pixels included, on the pull requests that change this folder or
the library crate, weekly and on demand; `make check-examples` does the
same here.

## What it does not do

No crop, masks or presets, no prompt for unsaved changes on closing, no 100% view, and no raw defaults other than Adobe Default.
Frames are pixels sent to a canvas, not textures: a page can't draw a
texture on the addon's device.
