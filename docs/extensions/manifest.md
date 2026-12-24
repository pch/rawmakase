# Manifest reference

Every extension has one manifest, `rawmakase-extension.toml`, at the root of its
package. Its JSON Schema is [manifest.schema.json](manifest.schema.json),
generated from `crates/rawmakase-extension-protocol/src/manifest.rs` (a test
fails when the committed file and the types disagree). This page explains it;
where they differ, the schema and the types are right.

**Unknown keys are an error**, at every level and for whole tables, so a typo
can't silently turn a feature off. The tables this version reads are below; the
design's future ones (`[[importer]]`, `[[presets]]`, …) are refused
until a version that builds them raises `api`.

```toml
[extension]
id = "dev.jane.analog"
name = "Analog Toolkit"
version = "1.2.0"
rawmakase = ">=0.5, <0.6"
api = 1
authors = ["Jane Doe"]
license = "MIT"
repository = "https://github.com/jane/rawmakase-analog"
description = "Film-stock Auto looks."
icon = "icon.png"

[access]
network = false
files = "photos"
devices = []

[program]
path = "bin/analog"
start = "on-demand"

[[setting]]
id = "default-stock"
name = "Default stock"
control = { choice = ["Tri-X", "HP5", "Portra 400"] }
default = "Tri-X"

[[command]]
id = "auto-film-look"
title = "Auto Film Look"
places = ["library.photo-menu", "library.auto", "develop.auto"]
key = "Ctrl+Alt+F"
applies-to = "selection"

[[panel]]
id = "looks"
title = "Film Looks"
place = "develop"

[[control-adapter]]
id = "mcp"
launch = "external"
```

## `[extension]`

| Key | Required | Meaning |
| --- | --- | --- |
| `id` | yes | Reverse-DNS, two or more parts of lowercase letters, digits and hyphens (`dev.jane.analog`), at most 128 characters. Permanent: settings and edits store it. `rawmakase.*` is reserved for the official extensions |
| `name` | yes | Shown in Preferences |
| `version` | yes | The extension's version, [semver](https://semver.org) (`1.2.0`) |
| `rawmakase` | yes | The RAWmakase versions it supports, a semver range (`>=0.5, <0.6`). Outside it the package is refused, and an installed one is listed as incompatible. Before 1.0 no compatibility is promised, so state the minor versions tested |
| `api` | yes | The manifest format it was written for. This version reads `1` to `7`; a higher one is refused as written for a newer RAWmakase. `2` adds [`[[mask-generator]]`](#mask-generator); `3` adds [`[[source]]`](#source), [`[[retouch-generator]]`](#retouch-generator) and the `secret` setting control, with API 2's framing and handle rules; `4` adds [`[[export-destination]]`](#export-destination); `5` adds [`[[filter]]`](#filter); `6` adds an export destination's `name-setting`; `7` adds [`[[raw-converter]]`](#raw-converter), with API 2's framing and handle rules. The app tells the program its manifest's `api` when it starts it ([protocol](protocol.md#api-mode)) |
| `authors` | no | Names |
| `license` | no | An SPDX expression |
| `repository` | no | `https://github.com/<owner>/<repo>` |
| `description` | no | A sentence or two for the extension's page |
| `icon` | no | A PNG in the package (a relative path) |

## `[access]`

What the extension declares it reaches, shown before installing and when an
update asks for more. Not enforced: an extension runs with your permissions.

| Key | Default | Meaning |
| --- | --- | --- |
| `network` | `false` | It uses the network |
| `files` | `"photos"` | `photos` (what the app hands it) or `any` |
| `devices` | `[]` | Kinds of devices, for example `"midi"`, `"usb"`, `"camera"` |

## `[program]`

Needed by every extension with commands, panels, control adapters, mask
or retouch generators, sources or export destinations.

| Key | Default | Meaning |
| --- | --- | --- |
| `path` | — | The executable in the package: relative, `/` between plain names, no `..`, `\` or `:`, and no name Windows reads differently (see [Publishing](publishing.md)). On Windows `.exe` is added when the name has no extension |
| `start` | `"on-demand"` | `on-demand`: at its first request, stopped after a while with nothing to do. `with-app`: with the app, until it quits |

## `[[setting]]`

Settings shown on the extension's page in Preferences, stored in
`extensions.json` and sent to the program in `hello` and `setting-changed`.

| Key | Required | Meaning |
| --- | --- | --- |
| `id` | yes | Lowercase letters, digits and hyphens, unique among the settings |
| `name` | no | The label; the id without one |
| `help` | no | A line under it. A link written `[text](https://…)` shows its text; a bare `https://` address is a link too |
| `control` | yes | How it is edited (below) |
| `default` | yes | Its value until changed; must fit the control |
| `step` | no | A slider's step |
| `unit` | no | A slider's or a number's unit |
| `visible-when` | no | `{ setting = "<id>", equals = <value> }`: shown only while another of its settings (not a secret) has that value, for example a key only while its service is chosen. Hidden, it keeps its value and the program still gets it |

`control` is one of: `{ slider = [min, max] }`, `{ number = [min, max] }`,
`"angle"`, `"toggle"`, `{ choice = ["a", "b"] }`, `{ segmented = ["a", "b"] }`,
`"text"`, `"color"` (a default of `[r, g, b]`, 0 to 1), `"file"`, `"folder"`, and,
from `api = 3`, `"secret"`.

A **secret** setting holds something like an API key. Its default must be `""`.
The app keeps its value in the system's credential store (the macOS keychain, the
Windows Credential Manager, the Secret Service on Linux), never in
`extensions.json`, which records only that one is set (`secrets`), and never shows
it again: its page has a field to type a new one into, Save and Remove, and says
Set only once the store has it. Uninstalling the extension (in Preferences or with
`rawmakase extensions remove`) deletes it from the store; one the store can't
delete then (a locked keyring) stays listed in `extensions.json`'s
`forgotten_keys` and is deleted at RAWmakase's next start. The program receives it as a string in `hello` and
`setting-changed` (`""` while none is set, or while the store is still being read
when the program starts: a `setting-changed` follows once it is). The app keeps it
out of its own JSON, errors, logs and diagnostics; what the program does with it is
the program's, so never log it and keep it out of the errors you answer with. Where
there is no store (Linux without a Secret Service) the page says so; an extension
may read a conventional environment variable then, which an app started from the
desktop may not inherit.

## `[[command]]`

Commands join the app's command registry as `<extension>/<command>`, so they can
have keys, run from `rawmakase control action <extension>/<command>`, and run
from the extension's page.

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | — | Lowercase letters, digits and hyphens, unique among the commands |
| `title` | — | Shown in menus and Preferences > Shortcuts |
| `places` | `[]` | Fixed slots it is shown in (below) |
| `key` | none | Its default key in the key map's notation (`Ctrl+Alt+F`); the user's key map overrides it |
| `applies-to` | `"none"` | `none`, `photo` (the open photo) or `selection`; the app refuses the command when that isn't there |
| `input` | `"none"` | Viewer input collected on the photo first: `none`, `point`, `points`, `box`, `prompt` or `brush` ([below](#viewer-input-for-commands)) |

### Viewer input for commands

A command whose `input` isn't `none` asks for a photo open in Develop; run
anywhere else, it says so and doesn't run. Run there, from any place commands
run, it puts away the open tool and shows a card on the photo naming the
command and what to do:

| `input` | On the photo | Sent |
| --- | --- | --- |
| `point` | One click | At the click, once |
| `points` | Clicks, and Alt-clicks for points to leave out, at most 32 | Once, at Done or Enter |
| `box` | One drag, at least 1% of the photo on each side; a smaller drag is ignored | At the end of the drag, once |
| `prompt` | Clicks and a box, one part of the object at a time; the app takes a part out itself for Deselect | After each change, one at a time: input made while the last runs is ignored |

Escape or Cancel ends collecting without running the command; for `prompt`,
Done or Escape ends it after the runs already sent. Another photo, taking up
a tool, leaving Develop, and the extension being disabled or crashing end it
too. The command's `applies-to` target is read each time it is sent, with the
input. The [protocol](protocol.md#commandrun-request) says what `input`
carries.

`brush` isn't collected yet. A manifest that declares it loads, but its
command doesn't run: its Run button is disabled, and running it any other way
says why.

`places` takes these names: `library.photo-menu`, `library.toolbar`,
`library.auto`, `develop.auto`, `develop.tool-strip`, `file.import`,
`file.export`, `extensions.menu`. Every name is checked now, so a manifest
written today stays valid; the app draws commands into these slots once an
extension that uses them is built (decision D6 in the
[design](../extensions-plan.md#phase-2-decisions)).

## `[[panel]]`

A panel of host-drawn controls the program fills ([protocol](protocol.md#panels)).

| Key | Meaning |
| --- | --- |
| `id` | Lowercase letters, digits and hyphens, unique among the panels |
| `title` | The panel's title |
| `place` | `develop` (Develop's right column), `library` (the Library's right column), `window` (a window of its own), `preferences` (the extension's page) or `generator` (the drawer of the tool of the [`[[retouch-generator]]`](#retouch-generator) that names it) |

This release draws a `generator` panel in its generator's tool drawer, and every
other panel on the extension's page in Preferences > Extensions, whatever its
`place`; the other places are checked and will be drawn once an extension that
uses them is built.

## `[[control-adapter]]`

An adapter translating a device or a protocol into commands.

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | — | Unique among the adapters; control requests name it as `<extension>/<id>` |
| `name` | the id | Shown in Preferences |
| `launch` | `"app"` | `app`: the extension's program, started by the app (MIDI). `external`: started by something else, such as an AI agent starting an MCP server; it reaches the app through the control socket, naming the adapter in each request's `adapter` field, and is not supervised by it ([Externally launched adapters](overview.md#externally-launched-adapters)) |

## `[[mask-generator]]`

From `api = 2`; a manifest with `api = 1` that declares one is refused. A mask
generator turns the photo, and what the user points at, into a raster mask's
coverage ([`mask.generate`](protocol.md#maskgenerate-request)). The app renders
the photo for it, stores the mask and makes one History step of it; the
extension never sees an edit.

```toml
[[mask-generator]]
id = "subject"
input = ["none", "prompt"]
prompt-hint = "Click the subject on the photo, or drag a box around it"
[[mask-generator.tile]]
name = "Subject"
[[mask-generator.tile]]
name = "Background"
invert = true
```

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | — | Lowercase letters, digits and hyphens, unique among the mask generators |
| `input` | — | The viewer input it takes, each at most once: `none` (an automatic mask) and `prompt` (clicks and a box, picked in parts). Other kinds are refused for now |
| `provenance` | `"<extension>/<id>"` | What saved masks record as their source, so a mask finds its generator again to be picked or regenerated. Leave it out: any other value is refused, except that the bundled `rawmakase.ai-masks` claims `subject` and `sky`, the values Select Subject and Select Sky saved before extensions. No two generators of a manifest share one |
| `prompt-hint` | none | The line shown while the user picks with `prompt` |
| `tile` | `[]` | Shortcuts in the mask drawer, each asking this generator for a new mask component (below) |

Tiles show in the Masking drawer while the extension is enabled. A mask a
generator made records its `provenance`, and picking and Regenerate find the
generator again through it: a component is picked on the photo while it is
selected when its generator takes `prompt` and not `none`, and Regenerate is
offered when it takes `none`.

Each `[[mask-generator.tile]]`:

| Key | Default | Meaning |
| --- | --- | --- |
| `name` | — | The tile's name |
| `invert` | `false` | Whether the new component is inverted: Background is an inverted Subject |

## `[[source]]`

From `api = 3`; a manifest with an earlier `api` that declares one is
refused. A source finds new photos as they arrive, such as a watched folder
or a tethered camera, and reports each file once it is complete
([`source.report`](protocol.md#sourcereport-request)); the app adds them to
the catalog. Talking to the camera or watching the folder is the program's
work; placing, adding and showing the photos is the app's.

```toml
[program]
path = "bin/tether"
start = "with-app"

[[source]]
id = "camera"
name = "Tethered camera"
```

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | — | Lowercase letters, digits and hyphens, unique among the sources |
| `name` | the id | Shown on the extension's page |

A source needs `program.start = "with-app"`: it watches while the app runs,
whether or not anything asks the program for something. It is off until the
user turns it on for a catalog on the extension's page in Preferences >
Extensions, and adds only to the catalogs it is on for, while they are open
([Photo sources](overview.md#photo-sources)). A source that reads files
outside the photos the app hands it should say so with `files = "any"` in
[`[access]`](#access).

## `[[retouch-generator]]`

From `api = 3`; a manifest with an earlier `api` that declares one is refused,
and the app never sends `retouch.generate` to a program serving an earlier one.
A retouch generator regenerates the area the user painted, from an
extension's tool on Develop's rail
([`retouch.generate`](protocol.md#retouchgenerate-request); AI Retouch's AI
Remove and AI Replace are one,
[retouching](../retouching.md#ai-remove-and-ai-replace-experimental)). The app
renders the region for it, keeps the answer as a patch saved with the edit, and
makes one History step of it; the patch renders without the extension.

```toml
[[retouch-generator]]
id = "retouch"
name = "AI Retouch"
uploads = true
panel = "retouch"
icon = "icons/retouch.svg"

[[panel]]
id = "retouch"
title = "AI Retouch"
place = "generator"
```

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | — | Lowercase letters, digits and hyphens, unique among the retouch generators. Patches record `<extension>/<id>` as what made them |
| `name` | — | Its name: its tab in the tool's drawer, its History step and its messages. The extension's first generator's name is also the tool's: its rail button's tip and its drawer's title |
| `uploads` | `false` | It sends what it is given off this computer (a hosted model). The app asks the user once per extension before the first request, and keeps the answer in `extensions.json` |
| `icon` | — | Its rail icon, which the extension's first generator's gives its tool: an SVG in the package, which must hold it, at most 256 KB. Drawn as RAWmakase's own icons are, a 24-unit square outline in white (`currentColor` is drawn white), tinted by the app, which has none of its own for a generator. `cargo rawmakase package` refuses one it can't draw; one missing or broken anyway shows on the rail as a warning sign, its tooltip saying the icon can't be shown, and the generator still works |
| `description` | none | One line of what it is ("Runs on this computer: nothing is uploaded"), shown below the tabs while its tab is chosen, when the extension has more than one generator |
| `panel` | none | A [`[[panel]]`](#panel) with `place = "generator"` that the tool's drawer shows, for what the program needs besides the area (a mode, a prompt). Its values are the program's, from `panel.changed`; the app sends any still being typed before the request, so they reach the program first |

Each enabled extension's generators are one tool on Develop's rail, after the
app's own, with its first generator's `icon` and `name`. When it has more than
one, the tool's drawer has a tab for each, in the manifest's order (segments
while their names fit, wrapped tabs otherwise): the tab chosen takes new spots
and shows its generator's panel, and the tool opens again on it. Put the
generator most people want first. RAWmakase draws the brush, the area painted,
Send, Clear and what a request is doing; everything else, including what the
tool says of itself (that it is experimental, what a request costs), is its
panel's. A panel's `help` control without a label is a note as wide as the
drawer, as a generator's `description` is.

## `[[export-destination]]`

From `api = 4`; a manifest with an earlier `api` that declares one is
refused, and the app never sends a delivery to a program serving an earlier
one. An export destination sends an export's files on as they are written: an
upload, a web gallery, a printer. The Export dialog offers it under
Export Location's Send To; the app sends the program each file as the export
writes it, between a beginning and an end
([`export.begin`, `export.file` and `export.end`](protocol.md#exportbegin-exportfile-and-exportend-requests)). Rendering,
encoding and writing the files stay the app's; sending them is the program's.

```toml
[program]
path = "bin/gallery"
start = "on-demand"

[[export-destination]]
id = "web"
name = "Web Gallery"

[[export-destination.option]]
id = "title"
name = "Title"
help = "Empty: the folder's name"
control = "text"
default = ""

[[export-destination.option]]
id = "layout"
name = "Layout"
control = { segmented = ["Grid", "Rows"] }
default = "Grid"

[[export-destination.option]]
id = "columns"
name = "Columns"
control = { number = [1, 6] }
default = 3
visible-when = { setting = "layout", equals = "Grid" }
```

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | — | Lowercase letters, digits and hyphens, unique among the export destinations. Export settings name it `<extension>/<id>` |
| `name` | — | Its name in Send To and in what the top bar says: one line |
| `name-setting` | none | From `api = 6`: the id of a `text` `[[setting]]` with the user's own name for it. Send To and the top bar use that name, and Send To lists the destination only while there is one. For something the user sets up several times (accounts, buckets): declare a fixed number of destinations, each with its settings, and a `name` that says which one it is |
| `option` | none | What the user chooses for each export, below |

**Options** (`[[export-destination.option]]`, each under the destination
before it) are drawn under Send To in the Export dialog once the destination
is chosen, in the manifest's order, and sent with the files
([`export.begin`](protocol.md#exportbegin-exportfile-and-exportend-requests)'s `options`). They take
a [`[[setting]]`](#setting)'s keys and rules (`id`, `name`, `help`,
`control`, `default`, `unit`, `visible-when`, which names another option of
the same destination), with the controls `"text"`, `"toggle"`,
`{ number = [min, max] }`, `{ choice = [...] }` and `{ segmented = [...] }`
only; any other control is refused. Ids are unique within the destination.
The export settings keep what the user chose for each destination; a value
the options no longer take (the extension changed them) is the option's
default again. Settings that are the same for every export (an account, a
server) belong in `[[setting]]`.

Its program may start on demand or with the app. A destination that writes
outside the exported files (a gallery's pages beside them) should say so with
`files = "any"` in [`[access]`](#access), and one that uploads with
`network = true`.

## `[[raw-converter]]`

From `api = 7`; a manifest with an earlier `api` that declares one is
refused. A raw converter decodes and demosaics a camera file itself, and
the app renders from its image in place of the app's own demosaic, for the
file extensions it claims ([`raw.open` and `raw.strip`](protocol.md#rawopen-and-rawstrip-requests)).
A file the converter refuses, or a request that fails, decodes as always.

```toml
[program]
path = "bin/engine"

[[raw-converter]]
id = "engine"
name = "Hasselblad engine"
extensions = ["3fr", "fff"]
```

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | — | Lowercase letters, digits and hyphens, unique among the raw converters |
| `name` | the id | Shown on the extension's page |
| `extensions` | — | The file extensions it takes, lowercase, without the dot, each claimed by at most one of the extension's converters |

## `[[filter]]`

From `api = 5`; a manifest with `api < 5` that declares one is refused.
Extensions declaring only `[[filter]]` entries need no `[program]` table. See
the [filter guide](filters.md) for the pixel contract, `FilterCtx`, std430
parameter layout, WGSL hardening, and CPU WASM sandbox rules.

| Key | Required | Meaning |
| --- | --- | --- |
| `id` | yes | Lowercase letters, digits and hyphens, unique within the extension; saved as `<extension>/<id>` |
| `name` | yes | Shown in Develop's Filters picker and cards |
| `description` | no | Shown in Preferences > Extensions and filter pickers |
| `stage` | yes | `"display"` (after per-pixel develop, before sharpening/detail) or `"finish"` (after vignette/grain, before resize/output encoding) |
| `scope` | no | `"global"` (default), `"mask"`, or `"both"` |
| `mask-blend` | conditional | `"auto"` or `"kernel"`. Forbidden when `scope = "global"`; required explicitly when `scope` allows masks and any pass has `reach > 0` |
| `hdr` | no | `false` (default) or `true`. Filters with `hdr = false` are skipped in both the HDR master and SDR rendition of an HDR edit |
| `params-version` | no | Integer `>= 1` (default `1`), passed to optional WASM `migrate_params` |
| `gpu` | yes | Relative package path to the WGSL kernel (`.wgsl`, ≤ 1 MiB) |
| `cpu` | yes | Relative package path to the CPU WASM kernel (`.wasm`, ≤ 16 MiB) |
| `kind` / `reach` | shorthand | Single-pass shorthand: `"point"` (`reach = 0` or omitted) or `"neighbourhood"` (`reach` `1..=16`); mutually exclusive with `buffers` and `[[filter.pass]]` |
| `buffers` | no | Up to 4 distinct named RGBA `f32` intermediate buffers (excluding `"src"` and `"dst"`) for multi-pass filters |
| `pass` (`[[filter.pass]]`) | multi-pass | 1..=8 ordered passes forming an acyclic DAG (`entry`, `kind`, `reach`, `scale-div` ∈ `{1, 2, 4, 8, 16}`, 1..=3 `inputs`, 1 `output`; final pass writes `"dst"`). Total effective full-resolution reach ≤ 280 px per axis (256 px spatial radius + 24 px upsampling headroom) |
| `param` (`[[filter.param]]`) | no | Up to 64 ordered host-drawn parameters: `slider`, `number`, `angle`, `toggle`, `choice`, `segmented`, `color`, or `curve` (max 4 curves), plus optional `section` and `visible-when` |
