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
macros. The photo, its edit session and its renders are the library's
`Editor`, on the Rust side, which also keeps the order between photos: an
open superseded by a later one is cancelled, a change or a save naming a
photo another has replaced changes nothing, and saves land in the order
they were taken. What crosses into Swift is the key of the photo asked for,
a control's name and value, a curve point added, moved or removed, Undo and
Redo, the controls' state and the session's history as records, and frames
as RGBA.

## Build and run

Rust (stable, with the simulator's target for the Mac's processor,
`aarch64-apple-ios-sim` on Apple Silicon or `x86_64-apple-ios` on Intel, and
`aarch64-apple-ios` for a device) and Xcode are needed.

```sh
scripts/build.sh             # the Rust side and the binding's Swift, into build/
swift run EditorApp          # the window, on macOS
swift run EditorApp --photo=../../tests/corpus/charts/synthetic-d65.dng
scripts/run-simulator.sh     # the iPad app in the simulator, built, installed and launched
scripts/run-simulator.sh "iPhone 18 Pro"   # on another simulator, by name
scripts/build.sh --device    # also for an iPhone or iPad
```

`scripts/build.sh` builds the Rust side as a static library for macOS and the
iOS simulator, for the Mac's own processor (and, with `--device`, for a
device; only Apple Silicon has been run), generates the binding's
Swift into `Sources/RawmakaseBinding/` with UniFFI's generator (built from
this package with its `bindgen` feature), and puts the libraries and the C
header in `build/RawmakaseFFI.xcframework`, which `Package.swift` names.
Neither is committed.

The package's `EditorApp` is a SwiftUI `App` that builds for both systems.
On iPadOS and iOS it runs from the app bundle
[`App/RAWmakase.xcodeproj`](App/RAWmakase.xcodeproj) makes: one target that
compiles the same `EditorApp.swift` over the package's `Editor` library and
carries the repository's synthetic chart DNG (by reference, not a copy),
which it opens when it starts. `scripts/run-simulator.sh` builds the Rust
side and the app, boots a simulator (an iPad Pro if one is installed,
picked by `scripts/simulator.py`), brings its window up and launches the
app there; `SKIP_RUST=1` reuses the Rust side built last. To run it from
Xcode, run `scripts/build.sh` first, open the project and choose a
simulator; opened before, Xcode says "Could not resolve package
dependencies: local binary target 'RawmakaseFFI' … does not contain a
binary artifact", as the package names the XCFramework the script makes.
For a device, `scripts/build.sh --device` and a signing team. The app has
one window: its editor holds one photo.
The project is a small hand-written file rather than one a generator makes
from a description: it has one app target and one UI test target, and a
generator would be one more tool to pin and install for CI and for every
reader, to save editing about twenty lines when a file is added.

Open a photo, drag the sliders (double-click or double-tap a control's name,
or long-press it, to reset it), click or tap the curve to add a point, drag it,
double-click or double-tap it to remove it, and Export. On macOS the format
is the extension you choose (JPEG, 16-bit TIFF or PNG, in sRGB); on iPadOS
and iOS a JPEG goes into the app's Documents folder, and Save's recipe
beside it, which the Files app shows under the app's name (an export never
replaces an earlier one; a save replaces the photo's recipe). The panel
sits beside the photo when the window is wider than tall and below it
otherwise, on an iPad held upright with the curve beside the sliders. The
curve is never in the panel's scroll view on a touch screen, where a swipe
meant to scroll would move a point: where the panel can't hold both, a
switch shows the sliders or the curve. "Saved" and "Exported" go by
themselves; a failure stays over the photo until tapped. Open, Undo, Redo,
Save and Export are buttons as well as ⌘O, ⌘Z, ⇧⌘Z, ⌘S and ⌘E.

## How it is put together

| File | What it is |
| --- | --- |
| [`src/editor.rs`](src/editor.rs) | The binding of the library's `Editor`: the records, the error and the frame callback UniFFI writes the Swift side from, the render thread, which runs the editor's renders (the newest change replaces the one waiting, the running render finishes and shows, a draft shows first when the library says one is due, and a render is cancelled only when its photo or view is gone), and one call for each thing the window does. It keeps no state of its own. A slider's position maps to its value through the library's `Scale` (`slider_position`, `slider_value`). |
| [`Sources/Editor/EditorModel.swift`](Sources/Editor/EditorModel.swift) | The model the views and the tests use: it holds the binding's `Editor`, asks it for a key on the main actor when the user picks a photo and names the photo by that key in every edit, Save and Export, opens, saves and exports off the main thread (an export writes the photo and recipe taken when Export was pressed), drops without a word a change that came too late for its photo, and turns frames into `CGImage`s, showing none older than the open photo's first. |
| [`Sources/Editor/EditorView.swift`](Sources/Editor/EditorView.swift), [`CurveView.swift`](Sources/Editor/CurveView.swift) | The views. Sliders are built from what the library says of each control (range, step, scale, text); nothing about a control is written in Swift. |
| [`Sources/EditorApp/`](Sources/EditorApp/EditorApp.swift) | The app, for macOS and, through `App/`, iPadOS and iOS. |
| [`App/`](App/RAWmakase.xcodeproj) | The Xcode project for the iPad and iPhone app, its `Info.plist` additions, and [`UITests/`](App/UITests/ScreensTests.swift), which walks the app through each state a user meets in both orientations and keeps a screenshot of each. |
| [`SwiftTests/EditorTests/`](SwiftTests/EditorTests/RenderTests.swift) | The Swift tests, which open a color chart, render it, change Exposure and export, through the model the window uses. |

It renders on Metal, the library's `gpu-metal`, where the system has a GPU
for it (a Mac and the iOS simulator on a Mac are tested; nothing has run on
a device), and on the CPU where not; the window says which rendered each
frame and how long it took. In the simulator on an M1 Pro Mac a frame of
the chart takes 8 to 30 ms on Metal once the app is warm; the first one
after a cold launch takes 1 to 4 s while Metal builds its pipelines.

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
scripts/screenshots.sh OUT   # the app's states on an iPad and an iPhone, as pictures in OUT/
```

CI's "Swift example" workflow formats, lints and tests the Rust side, and,
on macOS, builds it for the simulator, runs the Swift tests on macOS and
there and builds the app and its UI tests, on the pull requests that change this folder or the library crate,
weekly and on demand; `make check-examples` checks the Rust side here. CI
checks the library for iOS on every pull request.

The library plan's measures, as this example takes them:

- **One dependency.** `Cargo.toml` names `rawmakase-core` and UniFFI;
  `scripts/crate-closures.sh` checks its tree from its lock file.
- **No environment, no `unsafe`.** As above.
- **Small glue.** 421 lines of Rust (`src/lib.rs` and `src/editor.rs`, lines
  that are neither blank nor comments), and 263 of Swift that talk to the
  binding (`EditorModel.swift`); the views, which fit a Mac window, an iPad
  and an iPhone, are 417. They were 562 and 266 before the library's
  `Editor` took over the photo, its session and renders, superseding opens
  and ordered saves; what is left of the Rust is the binding's records and
  one forwarding call for each operation, with no lock, flag or counter of
  its own, and Swift no longer numbers its edits. The Electron example's
  Rust for the same editor is 574, its binding included (678 before). Undo, Redo, Save
  and the history each answer carries added 73 lines of Rust here and 106
  there (stage 3).
- **History across the binding.** Undo, Redo and whether there are unsaved
  changes come from the library's `EditSession`; each drag is one step, as
  the app's UI test checks on an iPhone. The step ends when SwiftUI's slider
  says its drag ended, which on iPadOS it can say once per frame of its own
  animation: in the iPad simulator a quick flick has made a step of each
  frame. The library's editor, which owns a gesture's end, is where that
  belongs.
- **iOS.** The Swift tests render the chart in the iOS simulator, and CI
  walks the app through its states on an iPhone there.

## What it does not do

No prompt for unsaved changes on closing, no crop, masks or presets, no 100% view, no raw defaults other than Adobe
Default, no choice of where Save and Export write on iPadOS and iOS, no opening
from the Photos library (Open shows the Files app's picker), no saving
when the app is sent to the background, no app icon, and no run on a real
iPad or iPhone yet.
