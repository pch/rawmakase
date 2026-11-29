# A photo editor in SwiftUI on RAWmakase's library

A reference app, not a product: one window that opens a photo, edits it with
the Basic sliders (Temp, Tint, Exposure, Contrast, Highlights, Shadows,
Whites, Blacks) and a point tone curve, with Undo, Redo and a mark for
unsaved changes, saves the whole edit (`Recipe::to_json`) and exports it, built on
[`rawmakase-core`](../../crates/rawmakase-core/src/lib.rs) (its
[guide](../../docs/embedding.md)) as an app outside RAWmakase would be, for
macOS and for iPadOS and iOS. It is one of the library plan's reference apps
([`docs/embedding-plan.md`](../../docs/embedding-plan.md), "Proof"), the same
editor as [`examples/electron`](../electron/README.md).

Its Rust side is a Cargo workspace of its own, with its own `Cargo.lock`,
and `rawmakase-core` is the only RAWmakase crate it depends on. It is shown
to Swift through [UniFFI](https://mozilla.github.io/uniffi-rs/)'s proc
macros. The photo, its edit session and the renderer stay on the Rust side;
what crosses into Swift is a control's name and value, a curve point added,
moved or removed, Undo and Redo, the controls' state and the session's history
as records, and frames as RGBA.

## Build and run

Rust (stable, with the simulator's target for the Mac's processor,
`aarch64-apple-ios-sim` on Apple Silicon or `x86_64-apple-ios` on Intel, and
`aarch64-apple-ios` for a device) and Xcode are needed.

```sh
scripts/build.sh             # the Rust side and the binding's Swift, into build/
swift run EditorApp          # the window, on macOS
swift run EditorApp --photo=../../tests/corpus/charts/synthetic-d65.dng
scripts/build.sh --device    # also for an iPhone or iPad
```

`scripts/build.sh` builds the Rust side as a static library for macOS and the
iOS simulator, for the Mac's own processor (and, with `--device`, for a
device; only Apple Silicon has been run), generates the binding's
Swift into `Sources/RawmakaseBinding/` with UniFFI's generator (built from
this package with its `bindgen` feature), and puts the libraries and the C
header in `build/RawmakaseFFI.xcframework`, which `Package.swift` names.
Neither is committed.

The package's `EditorApp` is a SwiftUI `App` that builds for both systems;
on iPadOS and iOS it runs from an app bundle an Xcode project makes, which
this example doesn't include: its test runs in the simulator instead.

Open a photo, drag the sliders (double-click a label to reset it), click the
curve to add a point, drag it, double-click it to remove it, and Export. On
macOS the format is the extension you choose (JPEG, 16-bit TIFF or PNG, in
sRGB); on iPadOS and iOS a JPEG goes into the app's Documents folder.

## How it is put together

| File | What it is |
| --- | --- |
| [`src/editor.rs`](src/editor.rs) | The editor: the photo, its recipe and the render thread, which runs the library's `RenderLoop` (the newest edit replaces the one waiting, the running render finishes and shows, a draft shows first when the library says one is due, and a render is cancelled only when its photo or view is gone), all on the Rust side, with the records, the error and the frame callback UniFFI writes the Swift side from. A slider's position maps to its value through the library's `Scale` (`slider_position`, `slider_value`). |
| [`Sources/Editor/EditorModel.swift`](Sources/Editor/EditorModel.swift) | The model the views and the tests use: it holds the binding's `Editor`, numbers the edits, opens and exports off the main thread (an export writes the photo and recipe taken when Export was pressed), and turns frames into `CGImage`s. |
| [`Sources/Editor/EditorView.swift`](Sources/Editor/EditorView.swift), [`CurveView.swift`](Sources/Editor/CurveView.swift) | The views. Sliders are built from what the library says of each control (range, step, scale, text); nothing about a control is written in Swift. |
| [`Sources/EditorApp/`](Sources/EditorApp/EditorApp.swift) | The app. |
| [`SwiftTests/EditorTests/`](SwiftTests/EditorTests/RenderTests.swift) | The Swift tests, which open a color chart, render it, change Exposure and export, through the model the window uses. |

It renders on Metal, the library's `gpu-metal`, where the system has a GPU
for it (a Mac and the iOS simulator on a Mac are tested; nothing has run on
a device), and on the CPU where not; the window says which rendered each
frame.

Where the app keeps RAWmakase's data is given to the library as values: a
data folder in Application Support, a cache folder in Caches, and the app's
executable's size and time as the cache's build id. The app sets no
environment variable and writes no `unsafe`, in Rust or in Swift; the Rust
root denies it, since what UniFFI's scaffolding and `#[uniffi::export]`
expand to allows it for themselves, which `forbid` would reject.

## Tests and measures

```sh
cargo test                   # the editor, without Swift
swift test                   # the Swift tests on macOS, after scripts/build.sh
scripts/test-simulator.sh    # the Swift tests in the iOS simulator (an iPad Pro if installed)
```

CI's "Swift example" workflow formats, lints and tests the Rust side, and,
on macOS, builds it for the simulator and runs the Swift tests on macOS and
there, on the pull requests that change this folder or the library crate,
weekly and on demand; `make check-examples` checks the Rust side here. CI
checks the library for iOS on every pull request.

The library plan's measures, as this example takes them:

- **One dependency.** `Cargo.toml` names `rawmakase-core` and UniFFI;
  `scripts/crate-closures.sh` checks its tree from its lock file.
- **No environment, no `unsafe`.** As above.
- **Small glue.** 546 lines of Rust (`src/lib.rs` and `src/editor.rs`, lines
  that are neither blank nor comments), and 242 of Swift that talk to the
  binding (`EditorModel.swift`); the views are 224. The Electron example's
  Rust for the same editor is 646, its binding included. Undo, Redo, Save
  and the history each answer carries added 73 lines of Rust here and 106
  there (stage 3).
- **History across the binding.** Undo, Redo and whether there are unsaved
  changes come from the library's `EditSession`.
- **iOS.** The Swift tests render the chart in the iOS simulator.

## What it does not do

No prompt for unsaved changes on closing, no crop, masks or presets, no 100% view, no raw defaults other than Adobe
Default, and no Xcode project for an iPad or iPhone app bundle.
