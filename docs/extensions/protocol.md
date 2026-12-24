# Extension protocol reference

Version 1 (`PROTOCOL` in `crates/rawmakase-extension-protocol`). What the app
and an extension's program say to each other. The SDK
(`crates/rawmakase-extension`) speaks it for you; this page is for reading logs,
writing an SDK in another language, and reviewing changes. The types are in
`message.rs`, `method.rs` and `controls.rs` of the protocol crate; where this
page and they differ, they are right. Viewer input is in `viewer.rs` and buffer
descriptors in `buffer.rs`.

## Transport

- The app creates the channel before starting the program, and the program
  attaches to it once:
  - **Linux, macOS**: one end of a Unix socket pair, as file descriptor 3,
    named in `RAWMAKASE_EXTENSION_FD=3`.
  - **Windows**: a named pipe, `\\.\pipe\rawmakase-ext-<app pid>-<random>`, named
    in `RAWMAKASE_EXTENSION_PIPE`. The app creates it as the first and only
    instance of its name and refusing remote clients, and accepts only a
    client whose process id is the program's. The program opens it for
    overlapped I/O, so reading and writing don't wait on each other.
- Stdin is the null device; stdout and stderr go to
  `<data>/extension-data/<id>/log.txt`, rotated at 1 MiB.
- The program runs in its working folder in its package, with every process it
  starts in one unit the app ends whole: a process group on Linux and macOS, a
  job object that kills its processes when closed on Windows (the app starts
  the program suspended and puts it in the job before it runs). When the
  program exits, the rest of its unit is ended at once.
- **Framing**: one JSON object per line, UTF-8, `\n`-terminated, at most
  1 MiB (`MAX_LINE`) without the newline. A longer line is skipped to its
  newline and reported; the session goes on (in API 2 the program's side is
  stricter, [below](#api-mode)). Bulk data never travels in JSON: it is in
  shared memory whose [handles](#handles) go with the line.

### API mode

The app starts the program with `RAWMAKASE_EXTENSION_API` set to its
manifest's `api` (`ENV_API`), and the SDK reads it before it reads the first
line, so both sides know the rules from the start. Without it, a program
serves API 1. The SDK refuses to serve an `api` it doesn't know, and the
program exits.

- **API 1** takes no handles. A message declaring some is answered
  `invalid_request` (the app never sends one: it fails such a request itself),
  a malformed request is answered `invalid_request`, an oversized line is
  skipped, and the session goes on.
- **API 2** and later take the [handles](#handles) the app passes with its requests,
  and the program's reader gives up the recovery above: a framing fault ends
  the program, which logs why. The app is the only sender of handles and
  serialises every line itself, so a fault means corruption, not input to
  tolerate, and a reader that went on could give a request the wrong handles.
  The faults are:
  - a line declaring more handles than have arrived;
  - handles still queued at a clean frame boundary, with every byte read
    belonging to a whole line (a partial line may wait for its bytes with its
    handles queued);
  - control data cut off (`MSG_CTRUNC`);
  - an oversized, malformed or undecodable line;
  - the stream ending inside a line;
  - on Windows, an `hv` that doesn't list `handles` distinct values.

  Exiting closes every handle the program holds, and the app fails the
  requests it was waiting on with `exited`.
- **API 3** is API 2 with [`retouch.generate`](#retouchgenerate-request), which the
  app sends only to a program serving it; the SDK refuses one serving an earlier
  `api` with `invalid_request`, and an SDK that serves only up to API 2 refuses to
  start for an `api = 3` manifest.

- **API 3** is API 2, and adds [photo sources](#sourcereport-request): the
  events `source-started` and `source-stopped`, and `source.report`. A
  manifest declaring a `[[source]]` declares `api = 3`.
- **API 4** is API 3 with a delivery's requests
  ([`export.begin`, `export.file` and `export.end`](#exportbegin-exportfile-and-exportend-requests)),
  which the app sends only to a program serving it; the SDK refuses one serving an
  earlier `api` with `invalid_request`. A manifest declaring an
  `[[export-destination]]` declares `api = 4`.
- **API 5** and **API 6** are API 4 on the wire: they add to the manifest only
  (filters, and an export destination's `name-setting`).

The app's side keeps the recovery rules in every mode: a program's malformed
line never ends a session.

### Handles

Only the app sends handles, and it allocates every buffer, in both
directions; the program only maps them.

- A message carrying handles declares their count beside its fields,
  `"handles": n`, at most 8 (`MAX_HANDLES`). The sender checks the whole
  message (`MAX_LINE`, `MAX_HANDLES`, and that `n` is the number it passes)
  before sending any of it. A buffer descriptor's `handle` is its index among
  them.
- **Linux, macOS:** the handles travel as `SCM_RIGHTS` on the `sendmsg` that
  carries the line's first byte; if that call takes only part of the line, the
  rest follows as plain writes and the handles are never sent again. The
  program receives with `recvmsg`, with room for 8 descriptors, takes every
  descriptor delivered into an owning guard before it looks at any flag, and
  queues them in arrival order. A line declaring `handles: n` takes the next
  `n` once it is whole; a line declaring none takes none. This is right
  whatever the kernel's read boundaries: a message's handles arrive with its
  first byte, so no later than its newline and after every earlier message's.
- **Windows:** the app duplicates each handle into the program
  (`DuplicateHandle`, not inheritable) before sending, and the line lists the
  values, `"hv": [...]`, in index order. The program owns them once the line
  is read, and its exit closes them. When the send fails before the line's
  first byte goes, the app closes them in the program again
  (`DUPLICATE_CLOSE_SOURCE`).
- **Close-on-exec:** on Linux the channel is `SOCK_CLOEXEC` and descriptors
  arrive with `MSG_CMSG_CLOEXEC`, atomically. macOS has neither flag: the SDK
  sets `FD_CLOEXEC` with `fcntl` straight after `recvmsg`, so a program that
  starts a process on another thread in that moment may hand it a copy of a
  read-only input or an output. Rust's `std::process::Command` passes no such
  descriptor. On Windows the duplicates aren't inheritable.
- **The program never sends handles.** The app receives with `recvmsg` too,
  with room for 512 descriptors, more than any kernel delivers with one
  message (Linux 253, 64-bit macOS 254), closes every one that arrives at
  once and never uses it. Receiving one, or cut-off control data, is a
  protocol fault: the app [hangs the program up](#leases). A program's
  request declaring handles is answered `invalid_request`.
- **The app refuses** to send a request with handles to an API 1 program; the
  request fails at once with `invalid_request`.

| | Allocates | An input | An output |
| --- | --- | --- | --- |
| Linux | `memfd_create(MFD_CLOEXEC \| MFD_ALLOW_SEALING)`, `ftruncate` | Written, the app's view unmapped, then sealed against writing, shrinking, growing and further seals. The SDK refuses an input not sealed against writing (`F_GET_SEALS`) | Sealed against shrinking and growing, so a program can't make the app's view fault |
| macOS | `shm_open` with a random name and `O_CREAT \| O_EXCL`, unlinked at once, `ftruncate` | Not sealable; the app never reads an input back | Its size is fixed |
| Windows | `CreateFileMappingW` with no name | Duplicated with `FILE_MAP_READ` alone | Duplicated with read and write access |

### Buffers

A pixel buffer in shared memory is described in the request that carries it,
and its handle goes with the line. The pixels never travel in JSON.

```json
{"handle":0,"bytes":3686400,"width":1280,"height":960,"stride":3840,
 "channels":3,"sample":"u8",
 "meaning":{"color":{"primaries":"srgb","white":"d65","transfer":"srgb","alpha":"none"}},
 "region":{"space":"image_frame","rect":[0,0,1,1],"scale":0.25,"overlap":0},
 "access":"read"}
```

| Field | Meaning |
| --- | --- |
| `handle` | The index of the buffer's handle among the message's handles |
| `bytes` | The mapping's length |
| `width`, `height` | Pixels |
| `stride` | Bytes from one row's start to the next's |
| `channels` | 1 to 4, interleaved: 1 for `coverage`, 3 for color, 4 for color with alpha |
| `sample` | `u8`, `u16` or `f32`; `f32` may hold values below 0 and above 1 |
| `meaning` | `"coverage"` (how much of each pixel a mask covers, 0 to the sample's maximum), or `{"color":{…}}` with `primaries` (`srgb`, `rec2020`, `pro_photo`, `adobe_rgb`, `camera`), `white` (`d65`, `d50`, `camera`), `transfer` (`linear`, `srgb`, `{"gamma":g}`) and `alpha` (`none`, `straight`, `premultiplied`) |
| `region` | Where the pixels lie: `space` (`image_frame`, `developed`, `output`, `camera`), `rect` (`[x0, y0, x1, y1]`, normalised to that space), `scale` (buffer pixels per full-resolution pixel), `overlap` (pixels beyond `rect` on each side, for tiles) |
| `access` | `read` (the app filled it) or `write` (the program fills it) |

**Layout.** Samples are little-endian and channels interleaved. Rows run top to
bottom, row `r` starting at byte `r * stride`. `camera` primaries and white
carry camera RGB before white balance, for raw patches.

**Where pixels lie.** `overlap` pixels on each side lie outside `rect`, for
tiles, and count in `width` and `height`; the `width - 2 * overlap` columns
between them span `rect` exactly, edge to edge. Column `i`'s centre is at

```
u(i) = x0 + (i - overlap + 0.5) * (x1 - x0) / (width - 2 * overlap)
```

and row `j`'s likewise with `y0`, `y1` and `height` (`Region::column_centre`
and `row_centre` in the protocol crate). With no overlap over `[0, 0, 1, 1]`
this is `u = (i + 0.5) / width`. For example, a 4-column buffer with
`overlap` 1 over `x0 = 0.25`, `x1 = 0.75` has its centres at 0.125, 0.375,
0.625 and 0.875: the first and last lie outside the rect. An overlap pixel
whose centre falls beyond the photo's edge holds the edge pixel's value.

**Checks.** A receiver refuses a descriptor, with `invalid_request`, unless:

- it has at least one pixel, and as many channels as its meaning;
- `stride >= width * channels * sample size`;
- `stride * height <= bytes <= 256 MiB`, computed without overflow;
- `rect` is finite, ordered and non-empty within [0, 1], `scale` finite and
  positive, and `overlap` leaves at least one pixel of the rect;
- a gamma is finite and positive;
- every value is one it knows. Unlike parameters, a descriptor refuses fields
  it doesn't know, since a later field may change how the bytes are laid out.

A request's buffers hold at most 256 MiB together (`MAX_REQUEST_BYTES`), and
one extension's requests in flight at most 512 MiB (`MAX_EXTENSION_BYTES`),
counting requests cancelled but not yet answered. The app refuses a request
over either budget before it allocates anything (`too_large` past the
request's, `busy` past the extension's). The extension's budget holds across
restarts because the app keeps one ledger per extension and gives it to every
session of that extension's program, so a restarted program can't allocate
while its predecessor still holds buffers.

### Leases

A request's buffers are its lease, counted against the budgets until the
program can no longer touch them.

- **Reply.** The SDK unmaps a handler's buffers and closes their handles once
  the handler has returned, and only then replies, so a reply means the
  program let go. On `ok` the app reads what the program wrote, then drops the
  buffers; on an error it drops them at once.
- **Cancel or deadline.** The request settles for the app as before (it is no
  longer busy, and a late reply is dropped), but its lease *lingers*, still
  counted, until the program's one reply for that id arrives, whatever it
  says. The SDK answers a cancel for a request still queued behind another at
  once, closing its handles, and the handler loop skips it; a running handler
  sees `is_cancelled` and returns.
- **Lossless.** The app's reader records each reply to a leased request
  before it queues the reply for the app, where a full queue may drop it, so
  a dropped reply still releases its lease. A request whose reply was dropped
  still gets one outcome: the error the program sent, or, for an `ok` whose
  value is lost, `channel_full`.
- **Hung.** The app treats the program as hung when a lingering lease passes
  10 s (`LEASE_GRACE`) without a reply, when the program answers a request
  that carried handles with `invalid_request` (it may hold handles it never
  adopted, even if that reply was dropped), or when it sends the app a
  handle. The session then kills the program's unit by itself, fails every
  request still pending once with `exited`, keeps the outcomes already
  delivered, refuses new requests with `exited`, and reports `Hung`. Leases
  stay counted until the unit has ended: then nothing of the program's can
  hold them.
- **Exit and quit.** A program that exits or crashes fails what it held with
  `exited`, and its leases end once its unit has. Quitting, and dropping a
  session, end the unit at the quit deadline or at once as before; a lease's
  grace never extends either, and the leases stay counted until the unit
  has really ended, released by its termination tracking without blocking
  anything.

### Viewer input

What the user points at on the photo, in its image frame (the camera-oriented
default crop, before lens correction, Transform and crop), normalised to
[0, 1] from the top left:

| `kind` | Fields |
| --- | --- |
| `point` | `x`, `y` |
| `points` | `clicks`: `[{"x":…,"y":…,"positive":true}]` |
| `box` | `x0`, `y0`, `x1`, `y1` |
| `prompt` | `clicks`, and optionally `bounds`: `{"x0":…,"y0":…,"x1":…,"y1":…}` |

Every coordinate is finite and in [0, 1], a box is ordered and not empty, and
there are at most 32 clicks (`MAX_CLICKS`). There is no minimum box size: the
app ignores a drag under 0.2% of the photo as a gesture, but a box it derives,
such as a mask's extent, may be thinner.

Mask generators take `prompt`, and each prompt describes one object.
Picking is in parts: a click or a drag starts a part's prompt (replacing the
parts so far, or beside them with Shift); in Deselect, or with Alt, a click
or a drag is a part whose coverage the app takes out of the parts before it.
The app keeps what the parts select together as one component. A tile waits for its first part; a
component made by a generator that takes `prompt` and not `none` is picked
whenever it is selected, its separate patches becoming parts whose prompt is
their box. The part's whole prompt is sent after each change; input made
while a request runs is ignored, not queued. Selecting another mask or
component, another photo or another tool ends picking, and Escape stops a
tile still waiting. Commands take every kind but `brush`,
which isn't collected yet, as the [manifest](manifest.md#viewer-input-for-commands)
describes.

## Envelope

| Message | Shape |
| --- | --- |
| Request | `{"t":"req","id":n,"m":method,"p":{…}}` (`p` may be left out) |
| Success | `{"t":"ok","id":n,"v":value}` |
| Failure | `{"t":"err","id":n,"code":code,"message":text}` |
| Progress | `{"t":"progress","id":n,"done":0.5,"text":"…"}` (both optional) |
| Cancel | `{"t":"cancel","id":n}` |
| Event | `{"t":"event","e":name,"p":{…}}` |

Ids are per direction: each side numbers its own requests. Every request gets
exactly one reply. Fields a message or its parameters don't know are ignored.
A line that isn't a message is reported; when it was a request with a
readable id, it is answered `invalid_request`.

## Session

1. **Handshake.** The app sends `hello`; the program answers with its
   protocol and the contributions it implements. Another protocol on either
   side ends the session with `unsupported_protocol`. Nothing else is
   answered before `hello` but with `invalid_request`.
2. **Requests** go both ways. The SDK runs the app's requests one at a time;
   its reader keeps reading meanwhile, so cancellation and the app's replies
   to the program's own requests arrive while a handler runs.
3. **Deadlines.** Every app request has one: 30 s by default, 5 s for `hello`.
   At its deadline the app sends `cancel`, stops admitting the request (a
   proposal belonging to it is refused `not_admitted`), and fails it with
   `deadline` when the program answers, or 2 s later.
4. **Cancellation.** `cancel` asks the other side to stop; the reply is then
   `cancelled`. A request the app cancels is settled at once: a reply arriving
   afterwards is dropped, so a request has one outcome, whichever was recorded
   first. The SDK answers a cancel for a request still queued at once; one
   whose handler runs sees it through `is_cancelled`. A request with buffers
   keeps its [lease](#leases) until the program's reply.
5. **Flow.** The app never blocks on a program: what it sends goes through a
   bounded queue (64 messages), and when the program stops reading and the
   queue is full, the send fails with `channel_full`. The program's operations
   (`adapter.operate`, reads, proposals) go into another bounded queue the app
   drains each frame; when it is full they are answered `channel_full` at once.
   `adapter.device` is applied as it is read, outside that queue, so a
   disconnection is never held up behind its device's input.
6. **End.** On quit the app sends `quitting`, closes its side (Linux and
   macOS), and ends the unit if the program hasn't exited within 1 s or by the
   quit deadline. A program that exits fails every request it held with
   `exited`; it is started again at its next request, or at once when it
   starts with the app (`with-app`), until it is Failed. A program the app
   [hangs up](#leases) is killed the same way and counts as one that exited.

## App to program

### `hello` (request)

```json
{"protocol":1,"app_version":"0.5.0","extension":"dev.jane.analog",
 "settings":{"default-stock":"Tri-X"},
 "contributions":["command/auto-film-look","panel/looks","mask-generator/subject"],
 "data_dir":"…/extension-data/dev.jane.analog","cache_dir":"…","session":3}
```

`settings` holds every setting, defaults filled in, a [secret](manifest.md#setting)
one as the string kept for it (`""` when none is). `contributions` are the
manifest's, as `<table>/<id>`. `session` numbers this program start, so a
restarted program's devices are never taken for the previous run's. Reply:
`{"protocol":1,"implements":["command/auto-film-look","panel/looks"]}`.

### `command.run` (request)

`{"command":"auto-film-look","target":snapshot,"input":null}`. `target` is a
[snapshot](#snapshots-and-proposals) of what the command applies to (absent for
`applies-to = "none"`). `input` is the [viewer input](#viewer-input) the
manifest's `input` declares, of that kind, such as
`{"kind":"box","x0":0.1,"y0":0.2,"x1":0.6,"y1":0.9}`; it is `null` (or absent)
for `input = "none"`. The target is read when the command is sent, with its
input, so a proposal applies only to what the command was sent with. The app
checks the input before sending it, whatever the program's API. Serving
API 2, the SDK checks it again before the handler runs, refusing input that
doesn't pass with `invalid_request`; serving API 1, it hands the input over
as it came, as it always has. Handlers read it with
`CommandRun::viewer_input`, which checks it either way. A `prompt` command is
sent again at each change ([manifest](manifest.md#viewer-input-for-commands)).
Reply: any value (`null` for nothing). Edits go as `propose.settings` while it
runs.

### Panels (requests)

- `panel.open` `{"panel":id}`
- `panel.changed` `{"panel":id,"control":id,"value":value}`, sent when the user
  commits a value (a text field on Enter or when it loses focus)
- `panel.clicked` `{"panel":id,"control":id}`, for a button

Each is answered with the panel's controls, whole: `{"controls":[…]}`
([controls](#panels)). A value that doesn't validate is answered with the
controls, the offending one carrying the error as its `help`.

### `mask.generate` (request)

Asks a [mask generator](manifest.md#mask-generator) for a mask's coverage:

```json
{"generator":"subject","input":{"kind":"prompt","clicks":[…],"bounds":{…}},
 "image":buffer,"coverage":buffer,"image_key":"…"}
```

- `input` is [viewer input](#viewer-input), or absent or `null` for an
  automatic mask.
- `image` is the photo as the model sees it, [buffer](#buffers) for reading:
  3-channel `u8` sRGB, region `image_frame` `[0, 0, 1, 1]`.
- `coverage` is where the program writes the mask, a buffer for writing:
  1-channel `u8` `coverage`, the image's size and region. Both are allocated by
  the app, in their own handles, 256 MiB at most together. The request is API
  2: a mask generator's manifest declares `api = 2`.
- `image_key` is the app's digest of the image's size, pixels and rendering, so
  the program can keep its analysis of a photo without hashing.
- `candidate` is an optional 0-based scope index when the generator offers
  several scopes for one prompt (ordered smallest to largest). Omitted to ask
  for the generator's default choice.
- `edge` is optional edge refinement for the operation: `mode` (`"soft"`,
  the default, or `"crisp"`), `shift` (`-1.0..=1.0`, contracting or expanding
  before edge snapping) and `feather` (`0.0..=1.0`, softening the refined
  boundary). Omitted when at defaults.

The SDK refuses a request whose input or buffers don't pass their checks,
don't fit together, or don't map (a handle missing, smaller than its
descriptor, or on Linux an input not sealed), with `invalid_request`, before
the handler runs. The handler borrows the image read-only and the coverage
writable for its call (`MaskAsk`); the SDK unmaps both after it returns and
before the reply. Reply:

```json
{"model":"sam2.1-hiera-small@0123456789abcdef","model_key":"…","empty":"no_subject"}
```

`model` names the model, saved with the mask as its provenance. `model_key`
stands for everything besides the pixels that the result depends on (the
model's identity and weights, and the versions of its contract and
processing), saved in the mask's input identity. Each is 1 to 128 bytes.
`empty` is set when nothing was found: `no_subject`, `no_sky` or
`nothing_there`. When the generator offers multiple scopes for the prompt,
`candidate` and `candidates` are both set with `1 <= candidates <= 16` and
`candidate < candidates`; otherwise both are omitted. A generator whose model
isn't installed answers `needs_setup`; one whose runtime or worker is missing
answers `unavailable`.

### `mask.setup` (request)

`{"generator":"subject"}`, sent when the user agrees to the setup a
`needs_setup` error asked for. The program installs what the generator needs,
reporting `progress`, and answers `null`.

The app gives `mask.generate` 200 seconds and `mask.setup` an hour, which
progress doesn't extend: a download that takes longer is cancelled and goes
on at the next Download. One mask request runs at a time. A request the user
gave up on (Cancel, another photo, disabling the extension) is cancelled at
once and its answer dropped, while its buffers stay leased until the program
answers. The app copies the coverage out, refuses it when its size doesn't
match the request, takes an all-zero coverage as nothing found, and saves the
mask with `model` and an input identity computed from `image_key`,
`model_key`, the generator and the viewer input.

### `retouch.generate` (request)

Asks a [retouch generator](manifest.md#retouch-generator) to regenerate the area
the user painted (experimental AI Remove and AI Replace):

```json
{"generator":"retouch","image":buffer,"coverage":buffer,"result":buffer,"image_key":"…"}
```

- `image` is the region of the photo around the painted area, upright, as
  [buffer](#buffers) for reading: 3-channel `u8` sRGB, region `image_frame` with
  its `rect` and `scale`, no overlap, at most 2048 pixels along either side
  (`MAX_RETOUCH_SIDE`). It is the photo as the patch will be laid on it (noise
  reduction, spots and red eye applied) through a fixed rendition: a JPEG or TIFF
  as its own pixels, a RAW as its default rendering.
- `coverage` is how much of each pixel the user painted, 0 to 255 with the
  brush's feather, for reading: 1-channel `u8` `coverage`, the image's size and
  region. A service that takes a binary mask needs the program to make one (for
  example everything above 0, grown by a few pixels).
- `result` is where the program writes the region with the painted area
  regenerated, for writing: the image's size, region and meaning. Outside the
  painted area the app keeps its own pixels, so what is written there doesn't
  matter.
- All three are allocated by the app, in three handles, 256 MiB at most together.
- `image_key` is the app's digest of the image's and the coverage's sizes and
  pixels and how they were rendered.

The SDK refuses a request whose buffers don't pass their checks, don't fit
together or don't map, with `invalid_request`, before the handler runs, and
borrows the image and coverage read-only and the result writable for the call
(`RetouchAsk`). Reply:

```json
{"model":"fal-ai/nano-banana/edit","model_key":"fal|fal-ai/nano-banana/edit|1","summary":"change the shoes to high heels"}
```

`model` names the model, saved with the patch as its provenance; `model_key`
stands for everything besides the pixels the result depends on. Each is 1 to 128
bytes. `summary`, optional, says what it did in the user's words (the prompt its
panel held, say), one line of 1 to 256 bytes; the patch keeps it and the tool
shows it for the spot. What the request needs besides the area (a mode, a
prompt) is the program's own, from its generator's panel: the app sends what is
still being typed there before the request. Errors: `needs_input` when the user
has to give something first (a prompt), with the message the tool shows as it
is, the area painted again to try once more; `needs_setup` when the user has to
set something up first (an API key), with a plain-text message the tool shows
with a button to the extension's page; `unavailable` when its service can't be
reached or won't work now (offline, a quota, a rate limit), with the service's
message; `refused` when the service declined the request's content. Keep keys
out of every message. `invalid_request` is for a request the program can't read:
the app then ends the program, as it may hold the request's handles.

The app gives `retouch.generate` 200 seconds, one request at a time. A request
the user gave up on (Cancel, another photo, disabling the extension, quitting) is
cancelled at once and its answer dropped, while its buffers stay leased until the
program answers. The app copies the result out, inverts the rendition it captured
for the request, and keeps it as the spot's patch only if what the region was made
from still holds; it never sends the same request again by itself, since each may
be a paid call.

### `raw.open` and `raw.strip` (requests)

A `[[raw-converter]]` decodes and demosaics a camera file in place of the
app's own demosaic ([manifest](manifest.md#raw-converter)); both requests go
only to a program serving `api = 7` or later.

`raw.open` asks whether the converter takes a file, and says what the app
expects back:

```json
{"converter":"engine","path":"/photos/B0001.3FR","identity":"…",
 "width":8278,"height":6208}
```

- `identity` is the app's identity of the file (size and content digest), so
  a converter's own cache tells a changed file from its path alone.
- `width` and `height` are the visible area the app's own decode reports,
  which the converted image must match.

The reply is `{"supported":bool,"recovered":bool}`. `supported: false` is
not an error: the app decodes the file as always and doesn't ask this
converter about that file again in the session. `recovered` says the
converter already reconstructed clipped highlights, so the app skips its own
highlight recovery, whose per-pixel rule would pull the reconstruction
toward neutral.

`raw.strip` asks for one horizontal band of the converted image, top to
bottom, one band at a time per file:

```json
{"converter":"engine","path":"/photos/B0001.3FR","identity":"…",
 "y0":0,"y1":512,"buffer":buffer}
```

- `buffer` is where the program writes the strip, a [buffer](#buffers) for
  writing: 3-channel `f32` linear camera RGB (`camera` primaries and white,
  `linear` transfer), the image's width by `y1 − y0` rows, region `camera`
  without overlap.
- The pixels are on the decode's normalized scale: black 0, the sensor's
  white 1, white balance not applied, values above 1 kept (reconstructed
  highlights).

Strips of one file never interleave with another's, so a converter decodes
once and serves the strips from its own buffer, keyed by `identity`. The SDK
refuses a request whose buffer doesn't pass its checks with
`invalid_request`; a cancelled strip is answered `cancelled`, and its buffer
stays leased until the program's reply, as every buffer does
([leases](#leases)).

### `export.begin`, `export.file` and `export.end` (requests)

Send an export's files to an [export destination](manifest.md#export-destination)
as the export writes them (`api = 4`). A delivery is one `export.begin`, one
`export.file` for each file written, and one `export.end`, all naming the same
`delivery` id and the destination. The app sends them in that order, one
delivery's files only once its `export.begin` is answered, at most 8 of them
unanswered at a time, and its `export.end` only once every file it sent is
answered. Deliveries to one extension go one after another: the next one's
`export.begin` waits for the previous one to end. The SDK hands the requests
to the destination one at a time, and refuses one that doesn't follow its
delivery (a file past `count` or sent twice, an `export.end` whose `files`
isn't the number received, a request of a delivery that never began or has
stopped) with `invalid_request`.

```json
{"delivery":"3","destination":"web","folder":"/Users/jane/Pictures/Wedding","count":12,
 "options":{"title":"Ola & Tomek","layout":"Grid","columns":3}}
```

`export.begin` comes when the export is queued. `folder` is the one folder
the files go to, with its subfolder: the folder the export settings chose, or
the originals' folder when the photos go beside originals that are all in one.
It is left out when they go beside originals in several folders. `count` is how many
photos the export is to write; fewer files can come, as a photo can be
skipped, fail or be cancelled. `options` holds every
[option](manifest.md#export-destination) the destination declares, by id:
what the user chose for this export in the Export dialog, or the option's
default, each of its control's type (a string for `text`, `choice` and
`segmented`, a boolean for `toggle`, a number for `number`). They are read once,
when the export is queued, with the destination's options as declared then.
The SDK reads them with `option_str`, `option_bool` and `option_f64`. The reply
is `null` once the destination takes the delivery. Refusing it (`needs_setup`
for an account to set up, `unavailable` for a service that can't be reached,
`invalid_request` for an export it can't take, such as one with no `folder`)
sends no files; the export goes on, and the top bar says "Not sent to Web
Gallery: offline". While one of the extension's secret settings is still being
read from the credential store, or written to it, no `export.begin` is sent: the export goes on
without the delivery, and the top bar says so.

```json
{"delivery":"3","destination":"web","index":4,
 "path":"/Users/jane/Pictures/Wedding/IMG_0005.jpg","name":"IMG_0005.jpg",
 "width":2048,"height":1365,"captured":"2026-05-04T10:21:33",
 "photo_uuid":"0b7c3f9e-5d1a-4c2b-9f00-1a2b3c4d5e6f",
 "catalog":{"title":"Vows","caption":"…","keywords":["Anna"],"label":"yellow","rating":4}}
```

`export.file` comes as soon as the export has the file in place. Photos are
written side by side, so files can come out of order; `index` is the photo's
place in the export, 0 to `count` less one. `path` is absolute and `name` is
its file name; `width` and `height` are its pixels; `captured` is when the
photo was taken by the camera's clock, without a time zone, left out when the
catalog doesn't know it. The file is written whole when the request is sent;
the app doesn't touch it afterwards, and nor should the program, which writes
what it makes (a gallery's pages) beside it or elsewhere, unless an option the
user turned on says it does (S3 Upload's Delete after upload, for files sent). Until the delivery is
over, a later export doesn't write over it either: an export into a folder a
delivery under way writes to names its own copies apart wherever it would
replace a file, as Use Unique Names does, and the top bar says so. That covers
the names a delivery's export takes while it runs (a `-2`) too. The reply is `null`
once the file is received: how it went is said in `export.end`'s answer, so a
destination answers at once and uploads meanwhile.

- `photo_uuid` is the photo's UUID in the catalog, and **the id to keep**: a
  destination stores it to recognise the photo in a later export (a web
  gallery's picks, an uploader replacing what it sent before), as a string it
  compares and never parses. A virtual copy has its own. The integer photo
  ids of other requests (`read.photos`, proposals) are only for the current
  session. Copies of a catalog file share the UUIDs of the photos they had
  when they were copied; [Photo UUIDs](../catalogs.md#photo-uuids) says when
  a photo gets one. It is left out for a photo outside the catalog and for one
  that has none yet (added by an older release while this one had the catalog
  open); that never fails the export or the delivery.
- `catalog` is what the catalog says of the photo (a virtual copy's own), left
  out for a photo outside it. `title`, `caption` and `keywords` (the names
  the export writes) come only when the export's Metadata includes them: not
  with Copyright Only or Copyright & Contact Info Only. `label` is `red`,
  `yellow`, `green`, `blue` or `purple`, as the key map's `toggle_label:`
  actions name them (`LABELS`), left out without one or with a label of another
  name; `rating` is 0 (no stars) to 5.
- **Privacy.** `photo_uuid` lets a service link the same photo across
  exports. A destination gets it, and the catalog's facts, only once the user
  picks it under Send To.

```json
{"delivery":"3","destination":"web","files":11,"cancelled":false}
```

`export.end` comes once the export is over, even when it was cancelled
(`cancelled`), with how many `export.file` requests the delivery sent. Its
reply says how each file went:

```json
{"files":[{"index":4,"result":"sent","remote_id":"p9","url":"https://jane.example/wedding/p9"},
          {"index":7,"result":"failed","message":"too large"}],
 "message":"Published Wedding","location":"https://jane.example/wedding"}
```

`files` holds a result for each file that wasn't sent or has something to
show, by its `index`: `sent`, `skipped` (not sent on purpose) or `failed`, with
an optional one-line `message`. A file left out was sent, so a delivery of
thousands of files answers with the few that need a word. A result for a file
the delivery didn't send makes the whole answer invalid. `remote_id` and `url`,
optional, are what the destination gave the file; the app shows them and keeps no record of them
(keeping one is a [publish service](../extensions-plan.md)'s part, not an
export destination's). `message`, optional, says what it did, and `location`,
optional, is where the user sees the result: a path or a URL. Each is one line
of at most 1024 bytes, a file's `message`, `remote_id` and `url` at most 256
(`MAX_FILE_TEXT`), no file has two results, and the whole answer is one
protocol line of at most 1 MiB; the SDK checks its
handler's answer, and the app refuses one that doesn't fit. The top bar says
what the export did, then what was sent ("Exported 12 of 12 · Sent 11 of 12
files to Web Gallery"), with the message, the location, why each file wasn't
sent and each file's URL or remote id when the line is opened. The exported
files stay either way, but for those an option the user turned on deletes once
they are sent.

**Deadlines.** `export.file` has the usual request deadline. `export.begin`
has 2 minutes, as it may wait behind a stopped delivery's handler still
finishing in the program. `export.end` has 2 minutes without news: each `progress` the program
sends for it (`Context::progress` in the SDK) moves its deadline 2 minutes
ahead as the app reads it, so a long upload that reports how far it is never runs out. The top
bar shows the latest progress under "Sending to Web Gallery" while the export
is over and the delivery isn't, with a button that stops it. Closing the app
waits while a delivery is open, as it does for an export, or stops it with
**Stop sending and close**.

**Stop, cancel and exit.** Stop in the top bar, or on the extension's page in
Preferences > Extensions, ends the delivery: a request in flight is cancelled
(the program answers `cancelled` soon after), nothing more is sent, and the
program gets the event `export-stopped` with the delivery and destination, so
it stops what it still sends in the background (`ExportDestination::stopped`
in the SDK; `collected` forgets the delivery). A request of a delivery the
program took that fails (its deadline, say; an `export.begin` past its
deadline too, which the program may still have taken) stops it the same way,
and an `export.end` that fails or is cancelled leaves the delivery open in the
SDK until that `export-stopped` comes, as does an answer the app refuses (one
naming a file it wasn't sent) or one too long for a protocol line.
`export-stopped` takes the room kept for answers when the app's own messages
fill the program's queue; a program that doesn't read even that is stopped, as
it would never stop what it sends. Disabling the extension, a crash, a reload
and quitting send no `export-stopped`: the program gets `quitting`, or is
stopped, and every delivery open on it ends in the app, between its requests
too. Cancelling the export doesn't stop the
delivery: its `export.end` comes with `cancelled`, after the files written
before the cancel. A program that exits or crashes mid-delivery ends it; its
later requests aren't sent to the program started again, and the top bar says
why. While a delivery is open, between its requests too, an `on-demand`
program isn't stopped for being idle. The app never sends a delivery again by
itself.

### Events

| Event | Parameters |
| --- | --- |
| `setting-changed` | `{"id":setting,"value":value}` |
| `selection-changed` | none; read it with `read.selection` |
| `photo-opened` | `{"photo":id}` or `{"photo":null}` |
| `catalog-closed` | none; tokens from it are refused from now on |
| `source-started` | `{"source":id,"scope":n,"catalog":"Photos"}`: a source may report in scope `n`, adding to the catalog named ([below](#sourcereport-request)) |
| `source-stopped` | `{"source":id,"scope":n}`: reports in scope `n` are refused from now on |
| `export-stopped` | `{"delivery":id,"destination":id}`: a delivery stopped before its `export.end` was answered; nothing more of it comes ([above](#exportbegin-exportfile-and-exportend-requests)) |
| `quitting` | none; the channel closes next |

## Program to app

| Request | Parameters | Reply |
| --- | --- | --- |
| `read.capabilities` | none | The control layer's parameters and actions, as `rawmakase control capabilities` prints them |
| `read.action` | `{"spec":"…"}` | `{"supported":bool}`: whether a device's button may run it, an action name, a shortcut that stands for an action, or a held modifier (`hold:shift`), for a program to check one a user typed |
| `read.selection` | none | A snapshot of the Library's selection |
| `read.open-photo` | none | A snapshot of the photo open in Develop (no photos when none is) |
| `read.photos` | `{"ids":[…]}` | A snapshot of these photos |
| `propose.settings` | `{"op":n,"token":t,"changes":[{"photo":id,"settings":{…}}]}` | `{"applied":[ids],"refused":[{"photo":id,"code":code}]}` |
| `adapter.device` | `{"adapter":id,"device":id,"state":"connected"\|"disconnected"\|"removed","epoch":n}` | `null` |
| `adapter.operate` | `{"adapter":id,"device":id,"epoch":n,"ops":[…]}` | `{"applied":n}` |
| `notify` | `{"level":"info"\|"warning"\|"error","text":"…"}` | `null` |
| `status` | `{"text":"…"}` or `{"text":null}` | `null` |
| `source.report` | `{"source":id,"scope":n,"folder":"…","files":["…"],"show":bool,"negative":film}` | `{"added":n,"photos":[{"path":"…","photo":id}],"refused":[{"path":"…","reason":r}],"converting":n}`, once the files are added |

Event: `panel-update` `{"panel":id,"controls":[…]}` replaces an open panel's
controls unasked.

### Snapshots and proposals

A read returns `{"token":t,"photos":[{"id":n,"path":"…","settings":{…}}]}`.
Settings use the control layer's names and units; on a JPEG, PNG or TIFF,
`temperature` and `tint` are its relative Temp and Tint (−100 to 100) in a
read as in a proposal. The token is opaque: it names
the catalog, its session and structure, and each photo's file and edit as
read. A proposal sends it back; the app checks each photo just before applying
and refuses one whose file, edit or metadata moved on as `stale_target`,
applying the rest, each as one History step. `op` is the id of the app's
`command.run` request the proposal belongs to; once that request is answered,
cancelled or past its deadline, the proposal is refused `not_admitted` and
nothing changes.

What the app checks, photo by photo:

- A token of a catalog that has since closed, been switched for another or
  read again (which a removal that may reuse ids does) is refused whole,
  `stale_target`.
- The photo open in Develop is checked against Develop's state now, whether or
  not it was open when read. Read from Develop, it must still be the same load
  with no edit since; read from the catalog, Develop must show just what the
  catalog holds (nothing unsaved, not protected, the saved settings) and the
  catalog state must be the same. Alone in the proposal, it changes as one
  step of its History.
- A photo read from Develop that is no longer open is accepted only if, when
  it was read, Develop showed just what the catalog holds. Otherwise the read
  saw settings the catalog never had, or a protected edit, and the photo is
  refused `stale_target`.
- Any other photo must still have the file and the catalog state it was read
  with, checked before its file is opened and again inside the catalog's one
  write for the proposal, so nothing changed meanwhile is overwritten. It is
  changed as a batch edit changes it, with a History step, off the UI thread;
  the reply comes when that work is done. One Undo covers every photo of the
  proposal: when the open photo is among others, it is saved first and
  changed with them, then opens again with what was written.
- A cancellation of the command (answered, cancelled, past its deadline, the
  extension disabled, its program gone, the app quitting) or the user's
  Cancel before that write leaves every photo unchanged; the reply is then
  `not_admitted`, sent as soon as the command stops being admitted, without
  waiting for the work to stop, or `cancelled` for the user's Cancel. A
  program that cancels its proposal is answered `cancelled` and its work stops
  the same way. Once the write has begun it completes or fails as a whole, and
  what it wrote stands, with its Undo; the reply then says what it wrote.
- While another batch edit runs, the photos of a proposal that needs one are
  refused `busy`.
- A read returns at most 200 photos and a proposal changes at most 200
  (`too_large`). A setting name the control layer doesn't know, or a value that
  isn't a finite number, refuses that photo `invalid_request`.

A photo's settings in a read are Develop's for the open photo and, for any
other, the settings Develop would open it with: its saved RAWmakase edit, else
its Lightroom edit, else the raw defaults, so a read means the same whether or
not the photo is open. A photo whose settings can't be read (an edit that
can't be read, or protected because its file changed; a file that can't be
opened) has no settings and an `error` saying why, and a proposal for it is
refused `stale_target`. Photos not open are read off the UI thread, and the
reply comes when that is done; a program that cancels its read is answered
`cancelled`.

### `source.report` (request)

A `[[source]]`'s files, found complete, for the app to add to the catalog of
its scope ([Photo sources](overview.md#photo-sources)):

```json
{"source":"camera","scope":4,"folder":"/Users/jane/Captures",
 "files":["/Users/jane/Captures/2026-11-14/DSC01234.ARW"],"show":true}
```

- `scope` is the number `source-started` gave. A report in a scope that isn't
  its source's current one (stopped, of an earlier program start, or never
  issued) is refused `not_admitted` and adds nothing.
- `folder` is absolute, the folder the source puts its files in; `files` are
  1 to 200 absolute paths, each in `folder` or below it, written whole and
  closed. Each file's folder is placed as Add Folder places the folders below
  the one chosen: in the catalog folder this computer's locations name, or
  under a new root, `folder`, when none does.
- `show` (default `false`) shows the last photo the report added, in the
  order reported: it becomes the Library's selected photo, or opens in
  Develop when Develop shows a photo, as a click opens it. A file the
  catalog had already is never shown, and a report that adds nothing shows
  nothing.
- `negative` (absent by default) says the files are film negatives, for a
  film scanner's source: `"color"`, `"bw"`, or `"auto"`, which is `"bw"` for
  a file that says it is monochrome (a one-sample DNG) and `"color"` for any
  other; nothing is guessed from the picture. Each photo the report **added**
  then gets, as its edit, what the Negative panel's **Film** choice and then
  its **Auto** give it ([Negative conversion](../negative-conversion.md)):
  one History step, "Negative", and the file is never changed. Three kinds
  of photo are left exactly as they are: one the catalog had already, one
  that came with an edit (a saved one, or a sidecar's settings), and one
  whose starting edit already converts a negative. One that another window
  edits while it is being converted keeps that edit, and the batch's summary
  names it. Without `negative` nothing
  is converted, as before. Any other value is refused `invalid_request`, and
  nothing is added.

While other work holds the catalog (a folder being added or synchronized, a
batch edit, a file operation, another report), the request is answered
`busy` at once, and the program reports again; the SDK's `Host::report` does
so for up to a minute. Otherwise the app adds the files on a worker, as one
import batch, and answers once they are added:

```json
{"added":1,
 "photos":[{"path":"/Users/jane/Captures/2026-11-14/DSC01234.ARW","photo":812}],
 "refused":[{"path":"/Users/jane/Captures/notes.txt","reason":"not_a_photo"}]}
```

`added` counts the photos added; `photos` lists, in the order reported, every
file the catalog has now, added or there already, with its photo's id; files
reported twice are listed once. A Copy Name or metadata field being typed in
the Library is saved before the Library reads the catalog again, and a
keyword being typed stays; when it
can't be saved, the Library isn't read again, so the typing stays, and the
photos added are missing from `photos` and show with the next read. `refused` lists the others with a `reason`:
`not_found`, `not_a_photo` (not a format RAWmakase reads, or hidden),
`outside_folder`, `linked_elsewhere` (its folder's catalog folder is elsewhere
on this computer) or `ambiguous` (more than one catalog folder could be its
folder; Add Folder… asks which). A report of files the catalog has already
starts no import batch.

A report that asked for `negative` is answered with `converting` too: how
many photos its conversion was started on, which is every photo it added (one
the conversion then leaves as it is, as above, is counted), or 0 when it
added none or the conversion couldn't start: the open edit couldn't be saved,
profiles were being imported, or the Library was reading metadata or
couldn't be read again. The status line then says so, and the photos stay as
added, to be converted in the Negative panel.

The conversion is a Library batch of its own, **Convert Negatives**, started
once the photos are added and shown; the reply doesn't wait for it, and the
import stands whatever becomes of it. It is a batch as the user's own are,
so asking for it is asking for these, which a report without `negative`
never does:

- the open edit is saved first, which ends a slider drag or a snapshot name
  being typed;
- a progress window with Cancel shows over the app once the batch has run
  for a moment, each frame being decoded at full size to be measured, and
  cancelling leaves the frames unconverted;
- it holds the catalog until it ends, so a report sent meanwhile is answered
  `busy` (the SDK's `Host::report` waits up to a minute; a report of many
  files can convert for longer, and the program then reports again);
- it is one command of Undo, taking back that report's conversions, and as
  any new command it clears Redo.

A frame Auto can't level (blank, or flat inside its crop) keeps the film
choice with its levels not measured, and the batch's summary says why. An
app that predates `negative` ignores it and never sends `converting`: its
absence after asking says nothing was converted.

Until the worker begins writing, once it has read the files, the report is
withdrawn when its scope stops (`not_admitted`), when the program cancels it
(`cancelled`) or with its session, and nothing is written. Once the write has begun it finishes, and
the program, if its session still runs and it wasn't answered already, is
answered with what was added. A report that fails to write is answered
`not_added` with why.

### Control adapters

`adapter.device` and `adapter.operate` name a `[[control-adapter]]` the
extension declares and the app launches (`launch = "app"`); any other is
refused, `adapter_disabled` for `adapter.operate`, `invalid_request` for
`adapter.device`. An externally launched adapter doesn't use this protocol at
all; it sends control requests naming itself
([Externally launched adapters](overview.md#externally-launched-adapters)).

`adapter.device` reports a device: `device` is the program's id for it,
`epoch` counts up each time it connects. The app applies it on its reader
thread as it reads it, ahead of any operation still queued. A `connected`
epoch must be higher than any before for that device (`invalid_request`
otherwise); a `disconnected` or `removed` of an earlier epoch than the latest
changes nothing, so a stopped thread's late report never ends its successor's
connection. Each program start has devices of its own: the app numbers the
start (`hello`'s `session`) and keeps a gesture to one start, device and epoch,
so a restarted program reusing device ids and epochs never continues one.

`adapter.operate` is answered with how many operations ran; when the device
isn't connected in `epoch` before the first runs, it is refused
`stale_target`. A disconnection, the program's end and disabling the
extension end the device's gesture. Only an `adapter.operate` that ran an
operation counts as useful work for the crash count; `adapter.device` doesn't.

### Device operations

`ops` are applied in order with the app's device semantics, each only while
`epoch` is the device's current one, read just before it runs, so input
queued before a disconnection never runs. An operation that fails (no photo
open, a parameter the app doesn't know) is said in the app's top bar, and the
rest still run:

| Operation | Fields | Meaning |
| --- | --- | --- |
| `adjust` | `param`, `ticks` (signed) | A relative turn of a parameter's dial |
| `value` | `param`, `value` (0–127) | A fader's absolute position, mapped onto the parameter's range |
| `photo` | `ticks`, `detent` | The photo dial's raw ticks: the app counts `detent` ticks per photo, per device and epoch, the first tick of a turn moving at once; where the dial does nothing (the Library grid) ticks are dropped before they count |
| `action` | `spec`, `advance` | An action in the control layer's notation (`undo`, `cmd+shift+z`, `mixer:hue`), the device's held modifiers already merged into a shortcut; `advance` moves to the next photo after a metadata action |

## Panels

A panel is a list of controls in one column. Each is an object with a `type`,
an `id` (required for those that send a value), and optionally `label`,
`help`, `disabled` and `visible_when` (`{"control":id,"equals":value}`):

| `type` | Fields |
| --- | --- |
| `section` | `title`, `controls`, `collapsed` |
| `slider` | `value`, `min`, `max`, `step`, `unit`, `centred` |
| `angle` | `value` (degrees) |
| `toggle` | `value` |
| `choice`, `segmented` | `options` (`[{"id":…,"title":…}]`), `value` (an option's id) |
| `color` | `value` (`[r,g,b]`, or `[r,g,b,a]` with `alpha`), sRGB 0–1 |
| `curve` | `points` (`[[x,y],…]`, 0–1, increasing x) |
| `number` | `value`, `min`, `max` |
| `text` | `value`, `multiline` |
| `file` | `value`, `extensions` |
| `folder` | `value` |
| `button` | `title`; clicking sends `panel.clicked` |
| `label`, `help` | `text` |
| `progress` | `value` (0–1, or none for unknown) |
| `image` | `path`, a PNG the program wrote in its data or cache folder |

The app refuses a panel that nests sections deeper than 8, holds more than 1000
controls, reuses an id, or has a value outside its range.

## Error codes

| Code | Meaning |
| --- | --- |
| `cancelled` | The request was cancelled |
| `deadline` | The request outlived its deadline |
| `invalid_request` | Its parameters don't fit its method, it came before `hello`, or the line wasn't a message |
| `unknown_method` | The method isn't part of this protocol |
| `stale_target` | A proposal's photo moved on since its snapshot |
| `disabled` | The extension or the contribution is disabled |
| `busy` | The side is doing something that excludes this request now |
| `channel_full` | The other side isn't keeping up; nothing was done |
| `too_large` | The reply or message would exceed a line |
| `unsupported_protocol` | The other side speaks another protocol |
| `exited` | The program exited, or the channel closed, before the reply |
| `not_admitted` | A proposal for an app request no longer in flight |
| `needs_setup` | The contribution needs something installed first. The message is JSON, `{"what":"the Subject model","bytes":184000000}`, for the app's setup card; a message that doesn't read as that is shown as text |
| `unavailable` | What the contribution runs on, such as a runtime library or a remote worker, isn't available; the message says why |
| `not_added` | A source's report couldn't be written to the catalog; the message says why |
| `refused` | The service the contribution runs on declined the request on its content (a hosted model's safety policy); the message says why |
| `needs_input` | The request needs something from the user first, such as a prompt in the contribution's panel; the message says what, and is shown as it is |

The control layer's own codes (`no_document`, `not_editable`, …, [automation](../automation.md))
pass through unchanged.
