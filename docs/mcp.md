# Editing with MCP

`rawmakase mcp` exposes RAWmakase's live editor to a local MCP client. It uses
stdio and needs no Python/Node installation, account, login, or API key. The
desktop app must be running and responsive.

The MCP server is a bundled extension, **MCP** in **Preferences > Extensions**:
it comes with RAWmakase and is enabled until you disable it there. Its program,
`rawmakase-mcp`, is installed beside the app (in `Contents/MacOS` on macOS, in
`/usr/lib/rawmakase` or the portable bundle on Linux, beside `rawmakase.exe` on
Windows). The command your client runs is still `rawmakase mcp`: it starts that
program with the same arguments, so the setup below is unchanged.

Disabling the extension stops RAWmakase's MCP: a server already running gets
`adapter_disabled` for its next tool call, and for one waiting or queued at that
moment, and `rawmakase mcp` then exits at once with "The MCP extension is
disabled in Preferences > Extensions". Enable it again to use MCP; restart the
client's server if it gave up meanwhile. Scripts using `rawmakase control` are
not affected.

## Connect

1. Start RAWmakase and open a catalog.
2. Open **Preferences > Extensions > MCP**, and on its **Settings** tab enable
   **Allow local scripts and applications** (the same setting as Preferences >
   General > Scripting). Until it is on, MCP's row says **Can't run**.
3. Open **MCP setup** there to read this guide in your default browser. Configure your
   MCP client to launch the RAWmakase executable with argument `mcp`, using an
   absolute path as shown below. Close Preferences before asking the client to edit.

### macOS

For the app installed in `/Applications`, add this to your Codex configuration:

```toml
[mcp_servers.rawmakase]
command = "/Applications/RAWmakase.app/Contents/MacOS/rawmakase"
args = ["mcp"]
tool_timeout_sec = 150
```

Or register it from Terminal:

```sh
codex mcp add rawmakase -- /Applications/RAWmakase.app/Contents/MacOS/rawmakase mcp
```

### Linux

Find your installed executable with `command -v rawmakase`. For a package
installed in `/usr/bin`, use:

```toml
[mcp_servers.rawmakase]
command = "/usr/bin/rawmakase"
args = ["mcp"]
tool_timeout_sec = 150
```

Or register it from your shell:

```sh
codex mcp add rawmakase -- /usr/bin/rawmakase mcp
```

Replace `/usr/bin/rawmakase` with the absolute path reported by
`command -v rawmakase` if different. For a portable installation, use the
executable inside the extracted bundle and keep its accompanying files.

### Windows

The installer defaults to `%LOCALAPPDATA%\Programs\RAWmakase`. Register that
installation from PowerShell:

```powershell
$rawmakaseExe = Join-Path $env:LOCALAPPDATA 'Programs\RAWmakase\rawmakase.exe'
codex mcp add rawmakase -- $rawmakaseExe mcp
```

Or add the following to your Codex configuration, replacing `YOUR_NAME` with
your Windows profile directory. The single quotes preserve backslashes in TOML;
use the full path rather than `%LOCALAPPDATA%` in the configuration:

```toml
[mcp_servers.rawmakase]
command = 'C:\Users\YOUR_NAME\AppData\Local\Programs\RAWmakase\rawmakase.exe'
args = ["mcp"]
tool_timeout_sec = 150
```

For a custom install directory or portable ZIP, use the absolute path to that
`rawmakase.exe` instead, keeping the accompanying DLLs and `rawmakase-mcp.exe`
in the extracted bundle.

### Other clients and options

After registering with `codex mcp add` on any platform, set `tool_timeout_sec = 150`
in that server's configuration to allow the preview's 120-second wait.

See the [official Codex MCP configuration documentation](https://learn.chatgpt.com/docs/extend/mcp?surface=cli).
For clients using `mcpServers` JSON, this macOS example has the same settings.
Substitute your Linux or Windows executable path; JSON requires Windows
backslashes to be doubled (for example, `C:\\Users\\YOUR_NAME\\...`):

```json
{
  "mcpServers": {
    "rawmakase": {
      "command": "/Applications/RAWmakase.app/Contents/MacOS/rawmakase",
      "args": ["mcp"]
    }
  }
}
```

For an app with a separate data directory, append `--data-dir` and its absolute
path to the arguments. The default follows `RAWMAKASE_DATA_DIR` and the app's
platform conventions; whether the extension is enabled is read from that same
data folder. The adapter reads the local socket token automatically;
there is no separate MCP authentication flow. MCP opens no network listener.

## Tools

| Tool | What it does |
| --- | --- |
| `get_capabilities` | Lists parameter names, displayed units/ranges, supported actions and curve limits |
| `get_state` | Reads current photo, camera profile and amount, generation/revision, values, crop rectangle, curves, masks, loading and saving state |
| `find_photos` | Searches catalog filenames and capture dates (`captured`: `2026-09-25`, `2026-09` or `2026`) with pagination |
| `list_collections` | Lists collection sets, collections and smart collections with ids, parents and photo counts |
| `create_collection_set` | Makes a collection set, at the top or in another set, and returns its id |
| `create_collection` | Makes a collection, at the top or in a set, optionally with `photo_ids` in it, and returns its id |
| `add_to_collection`, `remove_from_collection` | Puts photos in a collection or takes them out; files on disk are not touched |
| `set_photo_metadata` | Sets a photo's title, caption or note (at least one) as one undo step, on the `photo_id` given and never the selection; the note stays in the catalog and is never exported |
| `open_photo` | Opens a catalog ID and waits up to 30 seconds for decoding |
| `set_parameter` | Sets Basic, Detail (sharpening and manual noise reduction), `straighten`, or Color Mixer parameters |
| `set_parameters` | Sets several parameters in one guarded edit (one undo step and one revision when the recipe changes); all names and values are validated before anything changes |
| `set_tone_curve` | Sets RGB, red, green or blue point curves; one channel per undo step |
| `set_crop` | Sets an explicit normalized `[left, top, right, bottom]` crop rectangle (`rect`) or fits the largest crop of a literal width/height ratio (`aspect`, with optional `center`), as one undo step |
| `reset_crop` | Resets the crop rectangle to `[0, 0, 1, 1]` as one undo step, leaving straighten and orientation unchanged |
| `create_mask` | Creates a mask from Select Subject, Sky or Background (waiting up to 60 seconds via AI Masks), the entire image, a luminance or color range, or a linear or radial gradient; returns the mask index and fresh state |
| `add_mask_component` | Adds, subtracts or intersects a Subject, Sky, Background, entire-image, range or gradient component on an existing `target.mask` |
| `invert_mask` | Inverts `target.mask`, or one component when `component` is given, as one undo step |
| `delete_mask` | Deletes `target.mask`, or one component when `component` is given (deleting the last component deletes the mask), as one undo step |
| `list_presets` | Lists develop presets with ids, groups and how they fit the open photo |
| `apply_preset` | Applies a develop preset by id or name as one undo step and reports skipped settings |
| `list_profiles` | Lists camera profiles and looks that fit the open photo with ids, groups, Profile Amount support and active state |
| `set_profile` | Sets the open photo's camera profile by id or name (and optional Profile Amount, 0–200%) as one undo step, or adjusts the active profile's amount |
| `apply_curve_preset` | Applies linear, medium-contrast or strong-contrast RGB curves, retaining the individual color channels |
| `auto_tone` | Starts automatic tone adjustment |
| `auto_white_balance` | Starts automatic white balance |
| `run_action` | Named operations such as undo/redo, reset, color/B&W treatment, ratings, flags and labels |
| `save_photo` | Waits for the current edit to be saved to the catalog |
| `preview_photo` | Returns a rendered JPEG image plus captured revision for visual inspection |
| `measure_photo` | Measures the guarded edit's SDR rendition in memory without writing an output file: clipping percentages (evaluated in the requested `color_space`; use `melissa` to match Develop's SDR histogram and clipping overlay), optional 256-bin luminance and R/G/B histograms, and mean/median color of up to 32 normalized rectangles in `srgb`, `melissa`, `adobe-rgb` or `prophoto`, reporting `preview` vs. `full` size plus captured generation and revision |
| `export_photo` | Starts a JPEG, TIFF or PNG export to a new absolute output path, in sRGB unless `color_space` is `adobe-rgb` or `prophoto` (TIFF only; another path is refused). Supports `fit` (`width_height`, `dimensions`, `long_edge`, `short_edge`, `megapixels`, `percentage`, with optional `unit`: `px`, `in`, `cm`; cannot combine with `max_edge`), `output_sharpening` (`screen`, `matte_paper`, `glossy_paper` with `low`/`standard`/`high`, or `custom`), `quality` (1–100, JPEG/JPEG XL only), and `ppi` (1–10000, default 240). The keywords people are named by are left out, as Remove Person Info's default leaves them |
| `get_job` | Reports export progress, completion or failure |
| `build_previews` | Queues Standard-Sized (or, with `kind: one_to_one`, 1:1) previews of the selected photos; `get_state`'s `building_previews` shows progress |

`set_parameter` and `set_parameters` use displayed units: Exposure in EV,
Temperature in kelvin, Tint in tint units, Straighten in degrees,
`sharpening_amount` in 0–150, `sharpening_radius` in pixels (0.5–3), and other
basic, Detail and mixer controls in percent. Explicit masks use local units
listed by `get_capabilities`; Straighten and Detail parameters are global only
(for `set_parameters`, every parameter in the batch must support masks).
Parameter values clamp to the allowed range.
Curve points instead reject invalid coordinates: 2–32 `[input, output]` pairs,
black at 0 and white at 1, inputs increasing by at least 0.00049. In an HDR edit
they can go on above white, up to 500/255. Curves use the editor's natural cubic
interpolation. They are global; masks do not support curves.
`set_crop` uses normalized 0–1 coordinates of the straightened frame (`[left, top, right, bottom]`,
width and height at least 0.01) or a literal width/height `aspect` (`"148:100"` or `1.48`)
with an optional `[x, y]` `center` clamped inside the frame. `get_state` reports the stored
`crop` rectangle (usually 0–1, though an imported Lightroom crop reaching past the frame can
lie in −1…2). Crop tools are global only.

All editing tools require a `target` containing the latest `generation` and
`revision`; include `photo_id` for catalog photos. Parameter edits accept an
optional `mask` index, while `add_mask_component`, `invert_mask` and
`delete_mask` require `target.mask`. `create_mask` creates a new mask (omit
`target.mask`) and returns its index in `result.mask` alongside the fresh guards
in `structuredContent.state`. For `color_range`, `point` (`[x, y]`) and `area`
(`[x0, y0, x1, y1]`) use normalized `0..=1` coordinates on the developed photo
(matching `preview_photo`); `linear` and `radial` use normalized image-space
coordinates (`-4..=4`, where `0..=1` is the oriented photo before crop and
transform, and radial `radii` are fractions of the long edge). AI masks
(`subject`, `sky`, `background`) run through the bundled AI Masks extension on a
cataloged photo with its models installed, and wait up to 60 seconds until ready.
Deleting a mask or component with `delete_mask` affects only the open photo and
never opens an Auto Sync confirmation dialog. Use fresh guards returned in
`structuredContent.state` after each edit. Library rating, flag and label
actions always require an explicit `photo_id` from `find_photos`, even if a
photo is selected. Stale guards produce a tool error without applying the command.

## Example workflow

Ask your agent:

> Find DSCF0042, open it, and show me a preview. Lift exposure slightly, recover
> the highlights, and add a gentle S-curve. Show the result before saving.

The agent can:

1. Call `get_capabilities`, `find_photos`, and `open_photo`.
2. Read the returned state and preview the original edit with `preview_photo`.
3. Call `set_parameter` with `param: "exposure"`, `value: 0.35`, and current guards.
4. With the new guards, set `highlights` to `-20`.
5. With the next guards, call `set_tone_curve`:

   ```json
   {
     "channel": "rgb",
     "points": [[0, 0], [0.25, 0.2], [0.75, 0.8], [1, 1]],
     "target": {"photo_id": 17, "generation": 3, "revision": 9}
   }
   ```

   The target numbers are examples; use the actual state, not these literals.

6. Call `preview_photo` again. It returns image content directly to the client.
7. Use `run_action` with `undo` if needed, or `save_photo` to persist the result.
8. For a finished file, call `export_photo`, then `get_job` until `completed`.
   While the state's `output_waits` names a reason (a Lightroom edit being
   applied, Upright analysing), `preview_photo` and `export_photo` answer
   `not_ready`: poll `get_state` until it is `null`.

Auto tools start background work. Poll `get_state` until `auto_running` is false,
then inspect the resulting values, the state’s `message`, and a preview; starting an operation does not
prove that its background calculation succeeded. Black-and-white conversions
may also report `treatment_pending`. Read fresh guards after background work.

### Organising collections

Ask your agent:

> Make a collection set for the Kansai trip, with one collection per day.

The agent can call `create_collection_set`, then for each day `find_photos`
with that day's `captured` date and `create_collection` with the set's id as
`parent_id` and the photos' ids, and finally `list_collections` to check the
counts. Each call is one undoable step, as the Library's Create Collection is.
A name already used in the same place fails with `already_exists`, naming the
one there. The collection tools need no target guards. Photo ids sent in one
call are bounded by the request limit of 64 KiB, several thousand ids; send
more in further `add_to_collection` calls. Smart collections, renaming, moving
and deleting stay in the Library.

## Completion and limits

Application errors are MCP tool errors with structured codes, including
`stale_target`, `busy`, `not_ready`, `protected` and `adapter_disabled` (the
MCP extension is disabled). A connection error or
`outcome_unknown` does not imply a mutation failed: inspect state before retrying.
The adapter never retries mutations automatically. It reconnects from the app's
connection file for each tool call, so restarting the app does not require
restarting the MCP server. Read fresh state and discard old target guards and output-job IDs after an app restart.

Preview uses a temporary JPEG, returns its pixels inline, and removes the file.
Its maximum edge defaults to 1600 and is limited to 2048; image payloads are
limited to 8 MiB. The reported preview path is temporary, not a persistent asset.
Use `export_photo` for a file to keep. Four MCP calls may be active at once;
RAWmakase allows two concurrent output jobs. Cancelling a wait does not undo an
already-applied edit or completed file export. Preview polling stops on
cancellation and removes its temporary directory.

A minimized or suspended desktop may not process commands; queued requests
expire safely. This server does not provide a headless editor or remote HTTP
access. For shell automation without MCP, see [External control](automation.md).
