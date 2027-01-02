# External control

RAWmakase can be controlled locally by scripts and agents while its desktop app
is running. MIDI devices, the control client and the JSON protocol use named
application operations and the same editor workflows for history, treatment,
metadata, navigation, saving and rendering.

Enable **Allow local scripts and applications** first, under **Preferences >
General > Scripting** or on the MCP extension's page (Preferences > Extensions >
MCP > Settings): it is one setting, shown in both places. External control is
**off by default**. MIDI devices are the bundled MIDI
extension's, set up on its page in Preferences > Extensions; they do not
require external control to be enabled.

## Command-line client

The client is included in the app executable:

```sh
rawmakase control capabilities
rawmakase control photos DSCF0042
rawmakase control open --id 17
rawmakase control state
rawmakase control set exposure 0.5
rawmakase control set exposure=0.85 contrast=5 highlights=-65 shadows=38
rawmakase control action treatment:bw
rawmakase control save
rawmakase control preview /absolute/path/preview.jpg
rawmakase control measure --region shirt=0.4,0.6,0.1,0.1 --histogram
rawmakase control export /absolute/path/finished.tif
rawmakase control export /absolute/path/wide.tif --color-space prophoto
rawmakase control export /absolute/path/print.jpg \
  --fit width-height --width 1748 --height 1181 \
  --sharpen glossy-paper --sharpen-amount standard --quality 95 --ppi 300
```

On macOS the executable is inside `RAWmakase.app/Contents/MacOS/rawmakase`.
The optional standalone client, `rawmakase-ctl`, has the same arguments without
`control`; build it from this repository with
`cargo install --locked --path tools/rawmakase-ctl`.

Collections and collection sets can be listed, made and filled without the
Library's dialogs. Each change is one undoable step, as the Collections panel
makes it, and files on disk are never touched:

```sh
rawmakase control photos --captured 2026-09-25
rawmakase control collections
rawmakase control create-collection --set "Kansai trip"
rawmakase control create-collection "09-25 Nara" --parent 12 101 102 103
rawmakase control add-to-collection 13 104 105
rawmakase control remove-from-collection 13 101
```

`photos --captured` takes a day, month or year (`2026-09-25`, `2026-09`,
`2026`) and matches the capture time the catalog holds; each photo's
`captured` is listed beside its id. `collections` lists the sets, collections
and smart collections as the Collections panel shows them (the Quick
Collection and Lightroom's unsaved creations aren't listed), each set before
what is in it, with `id`, `name`, `kind` (`set`, `collection` or `smart`),
`parent_id`, `photos` and `takes_photos`. A set's `photos` counts every photo
in it once. A smart collection's `photos` is `null` while its photos are
worked out (`smart: "pending"`) or when its rules can't be evaluated
(`smart: "unsupported"`). A collection is made with the photos given, as
Create Collection's Include selected photos does; a set takes none. A name
already used in the same place is refused with `already_exists`, whose
message names the id of the one there. Adding a photo already in the
collection, or taking out one not in it, leaves it as it is; the reply counts
the photos `added` or `removed`. Smart collections are made and edited in the
Library; renaming, moving and deleting collections stay there too.

`open` waits for decoding by default. `--no-wait` returns when opening starts;
`--timeout` sets the wait limit. `photo next`, `photo prev` and `develop` initiate
navigation; inspect `loaded` before editing. `photos` returns IDs, filenames,
paths and metadata, with `--offset` and `--limit` pagination. It searches the
catalog's filenames independently of the Library's current filters. `search`
changes the Library search itself.

`set` uses displayed units: Exposure in EV, global Temperature in kelvin, global
Tint in tint units, `straighten` (alias `angle`, the Crop panel's Angle) in
degrees from −45 to 45, `sharpening_amount` in Lightroom's 0 to 150 scale,
`sharpening_radius` in pixels from 0.5 to 3, and the other basic, Detail
(`sharpening_detail`, `sharpening_masking`, `luminance_noise`,
`luminance_detail`, `luminance_contrast`, `color_noise`, `color_noise_detail`,
`color_noise_smoothness`) and mixer parameters in percent. Pass one slider and
value (`set exposure 0.5`) or several `name=value` assignments
(`set exposure=0.85 contrast=5 highlights=-65 shadows=38`) to apply them
together in one History step and one revision when the recipe changes (an
unchanged recipe adds no step or revision); every name, value and target guard
is checked first, so nothing changes if any part is invalid or stale. `turn`
moves Straighten 0.1° per tick and `sharpening_radius` 0.1 px per tick;
Straighten and Detail parameters have no mask scope. Values are
clamped to their supported ranges. `capabilities` lists these ranges and whether
a parameter supports masks. Global Exposure is the exception: `set` accepts
±8 EV, the most a saved edit may hold, while its listed range is the slider's
±5. A `turn` never moves a value further outside the listed range, and moves one
already outside it (an imported +6 EV, say) one step at a time toward it. Mixer channels are explicit: `band3.sat`,
`band3.hue`, `band3.lum`, `band3.gray`. Bare `band3` is a device mapping only.

Develop presets, built-in and imported, are listed by `presets` and applied by
`preset`, as a click in the Presets panel applies them: one History step, the
settings that don't fit the photo skipped and reported in `applied.skipped`.
`issue` in the list says in advance why a preset doesn't fully fit the open
photo. A name matches the panel's in any case, or part of one when only one
preset has it; an ambiguous name fails and lists the matches, so add a `group`
or use the `id`. Ids name presets in the loaded list only, and both commands
return `not_ready` while the list is still loading at startup. `state.preset` is
the listed preset last applied to the open photo.

```bash
rawmakase control presets --group "My Presets"
rawmakase control preset "Ett B&W New"
```

Camera profiles and looks that fit the open photo in Develop are listed by
`profiles` and chosen by `profile`, as the Develop Profile menu does: one
History step when the profile or amount changes (including white-balance/baseline
sync and Color/B&W treatment transitions; an unchanged selection returns
`changed: false` and adds no History step, so scripts should check `changed`
before undoing), with `state.profile` reporting the active profile's displayed name
(`"Default (camera matrix)"` when none is chosen on a RAW) and
`state.profile_amount` reporting Profile Amount in displayed percent (`0..=200`)
when the active profile supports it (or `null` otherwise). A name matches in any
case, or part of one when only one fitting profile has it; an ambiguous match
fails and lists the matches, so add `--group` or use `--id`. Ids name profiles
in the open photo's list only and are never read as file paths. Pass `--amount`
(`0..=200`) to set Profile Amount in the same undo step, or omit the name to
adjust only the current profile's amount; profiles without Profile Amount
support refuse `--amount`.

```bash
rawmakase control profiles --group Fuji-ish
rawmakase control profile "Classic Chrome-ish" --group Fuji-ish --amount 75
rawmakase control profile --amount 100
```

Point curves can be set on `rgb`, `red`, `green` or `blue` with `curve` (as well
as the `curve` protocol command and MCP tools), changing one channel per undo
step and leaving the others untouched. `state.tone_curve` includes RGB and
individual color-channel points. Give 2 to 32 normalized `input,output` pairs,
black at 0 and white at 1; inputs must increase by at least 0.00049. An HDR
edit's curves can have points above white, up to 500/255 (four stops,
`maximum` in `capabilities`); with HDR off the curve is cut at white. Invalid
curves fail without changing the recipe, and curves are global (they do not
accept `--mask`).
Built-in presets are `curve:linear`, `curve:medium_contrast` and
`curve:strong_contrast`.

```sh
rawmakase control curve rgb 0,0 0.25,0.2 0.75,0.8 1,1
```

The crop rectangle is reported in `state.crop` (and `rawmakase control get crop`)
as `[left, top, right, bottom]` in normalized coordinates of the straightened
frame (`null` outside Develop; usually 0–1, though an imported Lightroom crop
that reaches past the frame can lie in −1…2). The `crop` command edits it as
one undo step:

```sh
rawmakase control crop --aspect 148:100
rawmakase control crop --aspect 16:9 --center 0.5 0.4
rawmakase control crop --rect 0.1 0.1 0.9 0.9
rawmakase control crop --reset
```

`--aspect` takes a literal width-over-height ratio (`148:100`, `16:9`, `1.48`)
and fits the largest rectangle of that ratio inside the full straightened frame,
centered at `[0.5, 0.5]` by default or clamped inside the frame around `--center`.
`--rect` sets `[left, top, right, bottom]` directly in 0–1 with each side at
least 0.01. `--reset` restores `[0, 0, 1, 1]` while keeping `straighten` and
orientation unchanged. Malformed, out-of-range, or undersized rectangles and
invalid aspect or center inputs are rejected locally by `rawmakase control` and
fail with `invalid_request` over the JSON socket; photo-dependent aspect-fit
failures (such as an aspect ratio too extreme for the minimum crop size) fail
with `invalid_crop`, leaving the recipe unchanged. Crop commands are global
only; masks do not support crop.

Actions include `undo`, `redo`, `rating:3`, `pick`, `reject`, `label:red`,
`treatment:bw`, `treatment:color`, `copy`, `paste`, `auto_tone`, `auto_white_balance`, `export_dialog`
and `export_previous`; see `capabilities` for the complete list. Actions do not
simulate typing and do not depend on text focus or physical modifier keys.
Device rating/flag buttons retain Shift and Photo > Auto Advance behavior; label
buttons toggle their labels. Named `label:red` sets a label idempotently, while
`toggle_label:red` toggles it explicitly.

Panel actions hide or show the open module's panels, as the keyboard does:
`panels:sides` (Tab), `panels:all` (Shift+Tab, with the filmstrip and status
bar), and `panels:left`, `panels:right` and `panels:filmstrip` (F7, F8, F6).
`panels:presets` folds or opens Develop's Presets, Looks and History panel, as its rail
does. They need no photo. `state.panels` reports each panel of the open module as
`shown` or `hidden`. A device button can also be set to `tab`, `shift+tab` or
`f6`–`f8`.

`chrome` hides or shows everything but the photo, as F does: the workspace bar,
the panels, the filmstrip and the views' toolbars. It needs no photo. In the
Library the grid takes the window first and, applied again, the photo (the
Loupe) does; in Develop the photo has it from the first application. Applied
once more, or after a module switch, the chrome and the panels are back. A
`panels:` action while it is applied brings them back too, as they were, and
changes no panel. The window itself is not changed. `state.chrome` is `hidden`
while it is applied, and `state.panels` then reports every panel `hidden`. In
the Library, a Copy Name or metadata field still being typed is saved first; if
it cannot be, the action fails with `save_failed` and the chrome stays.

Dialog actions report that the action was applied, but require user interaction.
`auto_running` and `treatment_pending` describe asynchronous editor work;
`output_waits` says why `preview` and `export` would answer `not_ready`.
`open_failed` names the photo Develop could not open (a cut-short or
unreadable file), with the reason in `open_error`, which stays while `message`
moves on; `open` and MCP `open_photo` stop waiting for it with that error.
Prefer the explicit `export` command for unattended output.

## Guard the target

By default a semantic parameter command edits the **global controls of the open
photo**, regardless of which panel or mask is selected. Device-level commands
follow the hardware mapping, including the active mask.

Scripts sharing the app with a person should read `state` and pass its identity:

```sh
rawmakase control --photo-id 17 --generation 8 --revision 23 set exposure 0.5
rawmakase control --photo-id 17 --generation 8 --revision 24 create-mask background
rawmakase control --photo-id 17 --generation 8 --revision 25 --mask 0 set temperature 35
rawmakase control --photo-id 17 --generation 8 --revision 26 --mask 0 add-mask-component subtract linear --from 0.5 0 --to 0.5 0.5
rawmakase control --photo-id 17 --generation 8 --revision 27 --mask 0 invert-mask
rawmakase control --photo-id 17 --generation 8 --revision 28 --mask 0 delete-mask
```

These numbers are examples: use values returned by your running app. A mismatch
returns `stale_target` without applying the edit. A mask is an index into `masks`
in the state response (each entry lists `index`, `name`, `hidden`, `invert`,
`components` — with `op`, `kind`, `invert`, and `invert_after` when true — and
`values`). Since masks have no persistent IDs, **generation and
revision are mandatory for mask edits**, including `add-mask-component`,
`invert-mask` and `delete-mask`. A custom `--name` already used by another mask
on the photo is refused with `already_exists`. Each edit may advance the revision;
use `--state` to obtain the next target guards from the same reply.

`create-mask` and `add-mask-component` accept `subject`, `sky`, `background`,
`entire-image` (the whole photo, with no fields of its own), `luminance-range`,
`color-range`, `linear` and `radial`. AI masks (`subject`,
`sky`, `background`) run through the bundled AI Masks extension on a cataloged
photo and wait up to 60 seconds by default (`--no-wait` returns `selection_id`
immediately for polling with `selection <ID>`; `--timeout` sets the wait limit).
`color-range` samples normalized `0..=1` coordinates on the developed photo
(matching `preview`), while `linear` and `radial` use normalized image-space
coordinates (`-4..=4`, where `0..=1` is the oriented photo before crop and
transform, and radial `radii` are fractions of the long edge). `invert-mask` and
`delete-mask` act on the whole mask unless `--component N` is given; deleting a
mask's last component deletes the mask. Deleting a mask or component over
external control affects only the open photo and never opens an Auto Sync
confirmation dialog.

Mask Temperature and Tint use local −100…100 units, rather than global kelvin
and tint units. On a mask whose `white_balance` in the state is `kelvin`, not
`relative`, they use kelvin and tint units, as the photo's do, and its `values` are
in those units too; `capabilities` lists that range as the parameter's
`kelvin_mask`.
Local Exposure is −4…4 EV. Unsupported local parameters fail;
they never fall back to changing the global recipe.

Mutations fail while a dialog or blocking activity is active. Parameter edits
also fail in Library or while the photo is loading. Read-only state, discovery,
catalog queries and output-job polling remain available.

## Preview and export completion

`preview`, `measure` and `export` capture the decoded photo, recipe and its
generation and revision before starting a background job. Later UI edits do not
change that output. Preview defaults to a 1600-pixel long edge; use `--max-edge`
to choose a size. Export defaults to full size. Preview and export accept JPEG,
TIFF and PNG paths and use the existing export pipeline. They never overwrite an
existing file or change saved Export dialog settings.

`measure` renders in memory without writing an output file and reports tone and
color measurements of the SDR rendition: shadow and highlight clipping
percentages (overall — all three channels ≤ 0.001 for shadows, any channel
≥ 0.999 for highlights — and per channel, evaluated in the requested
`color_space`; use `melissa` to match Develop's SDR histogram and clipping
overlay), optional 256-bin luminance and R/G/B histograms (`--histogram` /
`"histogram": true`), and optional normalized crop rectangles (`--region
[label=]x,y,width,height`, up to 32) with mean and median values in both `0–1`
and `0–255` scales plus region clipping. By default it evaluates encoded `srgb`
at a 1600-pixel long edge; choose `--color-space` (`srgb`, `melissa`,
`adobe-rgb` or `prophoto`), `--max-edge`, or `--full` for full
cropped resolution (cannot be combined with `--max-edge`; refused with
`not_editable` when the photo is open from an offline editable preview). The
completed job carries `generation`, `revision`, rendered `width`/`height`,
`full_width`/`full_height`, and `source` (`"preview"` or `"full"`). Uncovered
canvas pixels (such as Transform corners with Constrain Crop off or uncropped
panoramas) are excluded from counts, clipping, histograms and regions. As a
read-only query, `measure` leaves edit history and open gestures untouched.

`export` writes sRGB unless `color_space` is `adobe-rgb` or `prophoto`
(`--color-space` for `rawmakase control export`), with that space's embedded
profile. ProPhoto RGB is written only as 16-bit TIFF: with a `.jpg` or `.png` path
the request fails with `invalid_request` before a job starts, rather than being
written in another space or format. A preview is always sRGB.

`export` also accepts the desktop Export dialog's sizing, output sharpening,
quality and resolution options (leaving any of them out keeps the defaults:
full size, no output sharpening, quality 92 and 240 ppi):

- **Resize to Fit (`fit`):** `width_height` or `dimensions` (`width`, `height`,
  optional `unit`: `px`, `in` or `cm`), `long_edge` or `short_edge` (`value`,
  optional `unit`), `megapixels` (`value`: 0.01–900), or `percentage` (`value`:
  1–100). Exports never enlarge. Cannot be combined with `max_edge`. On the CLI,
  pass `--fit` (`width-height`, `dimensions`, `long-edge`, `short-edge`,
  `megapixels`, `percentage`) with `--width`/`--height` or `--size`, and
  optional `--unit` (`px`, `in`, `cm`).
- **Output sharpening (`output_sharpening`):** `media` of `screen`,
  `matte_paper` or `glossy_paper` with optional `amount` (`low`, `standard`,
  `high`; default `standard`), or `media: "custom"` with optional
  `custom_amount` (0–300, default 60), `custom_radius` (0.2–3.0, default 0.6)
  and `custom_threshold` (0–10, default 2). Print media scale their blur radius
  with `ppi`. On the CLI: `--sharpen` with `--sharpen-amount` (or
  `--sharpen-custom-amount`, `--sharpen-radius`, `--sharpen-threshold`).
- **Quality (`quality`, `--quality`):** integer 1–100 (default 92) for JPEG and
  lossy JPEG XL; refused with `invalid_request` for TIFF and PNG.
- **Resolution (`ppi`, `--ppi`):** integer 1–10000 (default 240), written into
  EXIF `XResolution`/`YResolution`, TIFF resolution tags and PNG `pHYs`, and
  used to convert `in`/`cm` fit sizes and scale print sharpening.

Both wait for the open photo's edit to be final, as the Export dialog does:
while a Lightroom edit is still being applied, camera profiles are being
imported, or Auto, Upright or Auto Straighten is still working on it, they
fail with `not_ready` and say why; `state.output_waits` gives the same reason
while it holds, so a client can wait for it to be `null` and ask again. An
edit that is protected (its History is from a newer RAWmakase, or it couldn't
be read) fails with `protected` instead, since waiting doesn't clear it.

The client waits for file publication by default. For asynchronous operation:

```sh
rawmakase control preview /absolute/path/preview.jpg --no-wait
rawmakase control job 1
```

The job result contains `job_id`, `status`, `path`, `generation`, `revision` and
`progress`. Only `completed` confirms a published file; `failed` includes an
error. Two output jobs may run concurrently. The latest 32 jobs are retained;
IDs are scoped to the running app session. If a client stops waiting, the job
continues and can be read with `job`. `wait` with `until: "job"` answers as soon as
a job finishes, so a client need not poll. Closing the app cancels its remaining
jobs.

`save` waits for the current Develop edit to be saved to its catalog, or returns
an error. Protected and uncataloged edits cannot report save success. Ordinary edit
replies confirm the application transaction, including history and scheduling
rendering; they do **not** imply a finished render or durable save. `save_state`
is `saved`, `pending`, `saving`, `failed` or `protected`.

## JSON protocol (version 1)

When enabled, the app binds an ephemeral loopback TCP port and writes
`control.json` in its data directory with `protocol`, `port`, `token` and `pid`.
The token uses OS randomness. The connection file is owner-readable/writable on
Unix. Treat it as a credential. Any local program able to read it can control
the app; there is no remote network service.

One connection carries one newline-terminated JSON request and reply. For example:

```json
{"protocol":1,"request_id":"edit-42","token":"TOKEN","cmd":"set","param":"exposure","value":0.5,"target":{"photo_id":17,"generation":8,"revision":23}}
```

A successful reply includes `protocol`, the echoed `request_id`, `ok: true`,
`status: "applied"`, the state after this request, and a command-specific `result`.
For `export`/`preview`, `result.status` tracks the output job separately.
A failure uses `ok: false`, a stable `code` and a human-readable `error`.
Every request has its own reply; concurrent clients do not share a result slot.

A request sent by an extension's control adapter may name it in an optional
`adapter` field, `<extension>/<adapter>` as the extension's manifest declares
it; the bundled MCP server sends `"adapter":"rawmakase.mcp/mcp"` on every
request (`rawmakase-ctl`'s `Connection::with_adapter`). The app runs such a
request only while that adapter belongs to an extension loaded and enabled in
**Preferences > Extensions**, checked when the request runs and again when a
parked `wait` is answered: otherwise it fails with `adapter_disabled`, even
when it was already queued or waiting as the extension was disabled. Requests
without the field (`rawmakase control`, `rawmakase-ctl`, scripts) are
unaffected. The field identifies the sender cooperatively; the token still
decides who may control the app. It needs no new protocol version: an older
app ignores it.
Commands execute in queue order. The UI may still change between requests:
use target guards for a sequence that must refer to the same edit.

| Command | Fields | Result |
| --- | --- | --- |
| `state` | — | State snapshot |
| `capabilities` | — | Protocol, actions, parameters, ranges and scope support |
| `photos` | optional `query`, `offset`, `limit` (maximum 500), `captured` (`YYYY-MM-DD`, `YYYY-MM` or `YYYY`) | Catalog entries, each with its `captured` time, and total |
| `collections` | — | `collections`: sets, collections and smart collections, each set before its contents |
| `create_collection` | `name`; optional `kind`: `collection` (the default) or `set`, `parent_id` (a set's id), `photo_ids` (a collection's photos) | `created`: the new collection or set, as `collections` lists it |
| `add_to_collection`, `remove_from_collection` | `collection_id`, `photo_ids` (at least one) | `collection` as `collections` lists it, and the photos `added` and `removed` |
| `set_photo_metadata` | `photo_id`; at least one of `title`, `caption`, `note` (empty text clears the field; one left out stays) | `photo`: its `id` and the fields set, as they are after the change (never a field not asked about); one undo step |
| `presets` | optional `group` | Develop presets: `id`, `name`, `group`, `builtin`, `issue` |
| `preset` | `id`, or `name` with optional `group`; optional `target` | `applied` preset and skipped settings |
| `profiles` | optional `group` | Fitting camera profiles for the open Develop photo: `id`, `name`, `group`, optional `section`, `supports_amount`, `monochrome`, `active` |
| `profile` | `id`, or `name` with optional `group`, and/or `amount` (0…200); optional `target` | `profile`: `id`, `name`, `group`, `supports_amount`, `amount`, `changed`; one undo step when `changed` is true (no step when unchanged) |
| `set` | `param`, finite `value`, optional `target` | Post-edit state |
| `set_parameters` | `values` (object of 1–128 parameter names to finite floats, no duplicates/aliases), optional `target` (including `mask` when all parameters support masks) | Post-edit state; one undo step and one revision when the recipe changes |
| `curve` | `channel`: `rgb`, `red`, `green` or `blue`; `points`: 2–32 normalized input/output pairs; optional `target` | Post-edit state |
| `crop` | exactly one of `rect` (`[left, top, right, bottom]` in 0–1, width/height ≥ 0.01), `aspect` (positive number or `W:H` string, with optional `center`: `[x, y]` in 0–1), or `reset: true`; optional `target` | Post-edit state |
| `turn` | `param`, integer `ticks` (−1000…1000), optional `target` | Post-edit state; grouped gesture |
| `action` | named `action`, optional `target` | Post-action state |
| `open` | catalog `id` or `name` | `opened` identity; `wait` for `loaded` |
| `search` | `text` | Applied Library query |
| `module` | `module`: `develop` or `library` | Post-action state |
| `photo` | `step`: −1 or 1 | Selection change in Library; opened identity in Develop |
| `save` | optional `target` | `saved: true` |
| `preview`, `export` | absolute `path`, optional `max_edge`, optional `target`; `export` also optional `fit` (`mode`, sizes and optional `unit`), `color_space` (`srgb`, `adobe-rgb` or `prophoto`, TIFF only), `quality` (1–100, JPEG/JPEG XL only), `ppi` (1–10000, default 240), and `output_sharpening` (`media`, `amount` or custom parameters) | Captured output job |
| `measure` | optional `max_edge` (1…16384, default 1600) or `full: true`, optional `color_space`: `srgb` (default), `melissa`, `adobe-rgb` or `prophoto`, optional `histogram: true`, optional `regions` (up to 32 `{label?, x, y, width, height}` in `[0, 1]`), optional `target` | Captured in-memory measurement job (`measurement` on completion) |
| `job` | `job_id` | Output status |
| `create_mask` | `kind` (`subject`, `sky`, `background`, `entire_image`, `luminance_range`, `color_range`, `linear`, `radial`) with its fields, optional `name`, optional `target` (without `mask`) | `mask`, `component` and `status: "completed"` for the entire image, ranges and gradients, or `selection_id` and `status: "running"` for AI masks |
| `add_mask_component` | `op` (`add`, `subtract`, `intersect`), `kind` with its fields, required `target` with `mask`, `generation` and `revision` | `mask`, `component` and `status: "completed"`, or `selection_id` and `status: "running"` |
| `invert_mask` | optional `component`, required `target` with `mask`, `generation` and `revision` | `mask`, optional `component`, `status: "completed"` |
| `delete_mask` | optional `component`, required `target` with `mask`, `generation` and `revision` | `mask`, optional `component`, `status: "completed"` |
| `selection` | `selection_id` | Asynchronous AI mask selection status (`running`, `completed` with `mask`/`component`/`generation`/`revision`, or `failed` with `code`/`error`) |
| `build_previews` | optional `kind`: `standard` (the default) or `one_to_one` | `queued` and `skipped` (offline or not RAW) counts for the selection, as the thumbnail menu's Build Standard-Sized Previews; state's `building_previews` (`done`, `total`) shows progress while they build |
| `wait` | `until`: `loaded` with `photo_id`, `job` with `job_id`, or `selection` with `selection_id`; optional `timeout_ms` (1…5000, default 1000) | State once the photo is loaded (or replaced by another, or could not be opened), the job finished, or the selection is no longer running (query `selection` afterward to distinguish completion, failure, and `unknown_selection`), status `applied`; or at `timeout_ms`, status `timed_out` |
| `cc` | integer `cc`, `value` (0…127) | Legacy device mapping |
| `note` | integer `note` (0…127), `press`: `click`, `down`, `up` | Legacy device mapping |

Raw socket `cc` and `note` requests use the fixed Loupedeck+ default mapping,
a compatibility adapter kept in the app, independent of the MIDI extension's
devices and their custom mappings, and working with that extension disabled.
Their held modifiers are separate from physical devices. Use semantic `set`, `turn` and
`action` commands for device-independent scripting.

The legacy `action` shortcut notation (`cmd+shift+z`, etc.) resolves to supported
named actions. Unknown shortcuts fail explicitly. Legacy requests may omit
`protocol`; explicit unsupported versions are rejected. `target` accepts only
`photo_id`, `generation`, `revision`, and `mask`. In Library, semantic rating,
flag and label actions require an explicit `target.photo_id` from `photos`;
they never act on an unguarded selection. Physical device controls retain their
selection-based behavior. `photo` and named `next`/`previous` preserve the current
Library grid or Loupe view, or navigate the open photo in Develop.

Consecutive `turn` commands group into one undo step only for the same transport,
parameter, mask, photo generation and mixer channel within 400 ms. A UI edit or a
different command ends that group. Auto tone and white-balance commands return
`busy` if an automatic adjustment is already running.

Common error codes include `invalid_request`, `unsupported_protocol`,
`unauthorized`, `adapter_disabled`, `busy`, `stale_target`, `target_required`, `no_document`,
`not_ready`, `unsupported_parameter`, `unsupported_amount`, `not_editable`, `protected`, `save_failed`,
`already_exists`, `not_found`, `ambiguous`, `no_catalog`, `not_applied` (the catalog refused
the change, with its reason), `limit_reached`, `extension_unavailable`,
`needs_setup`, `selection_failed`, `unknown_selection` and `unknown_job`. `open` returns `not_editable` for a photo whose
file is offline, or a JPEG, PNG or TIFF Develop can't edit (a CMYK JPEG, say);
any other JPEG, PNG or TIFF opens as a RAW does. On a JPEG, PNG or TIFF,
`temperature` and `tint` move its relative Temp and Tint (−100 to 100).

The request limit is 64 KiB, the input queue is bounded and at most 16 socket
clients are served concurrently. If a request has not started within three
seconds, it is cancelled and returns `cancelled`: it will not execute later.
If execution already started but its reply times out, `outcome_unknown` means
inspect state before retrying, especially for relative or toggle operations.
There are no automatic mutation retries.

Commands execute in the desktop app's event loop, which keeps running while the
window is behind other apps, occluded or minimized: macOS then stops drawing it,
but requests, photo loading and saving go on. The pictures of photos opened
meanwhile stay in memory until the window is drawn again. A suspended app (a closed laptop
lid, say) doesn't process them; queued requests then expire safely. This is live
desktop control, not a headless daemon. For unattended rendering without a GUI, use
`rawmakase render` and its recipe options ([Headless rendering](headless.md)).

## Configuration and compatibility

`automation.json` in the data directory stores `{"protocol":1,"socket":true}`.
MIDI devices and their mappings are the bundled MIDI extension's, in its data
folder ([MIDI devices](midi.md)). An explicit legacy `socket` choice in an
unversioned `<data>/midi.json` is read when no `automation.json` exists;
saving Automation preferences moves that setting to `automation.json`. A fresh installation never enables the
socket implicitly. Turning it off removes the connection file and rejects queued
requests from that listener.

The `rawmakase control` and standalone client share their implementation and the
app's data-directory policy (`RAWMAKASE_DATA_DIR` or the platform default).
`--data-dir` can point the client to an app using an isolated data directory.

An agent can invoke the CLI directly or implement an adapter over this protocol.
The bundled MCP extension, which MCP clients start with `rawmakase mcp`, exposes
editing tools and preview images over stdio without knowing MIDI numbers or
keyboard shortcuts. See [MCP setup and editing workflow](mcp.md).
