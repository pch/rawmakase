# Spot removal and red eye

Status: experimental and early. It works, but none of it is measured against
Lightroom yet, and details may change.

The Remove tool (Q) works like Lightroom Classic's Remove panel in Heal and Clone
modes. AI Remove and AI Replace are a tool of their own, AI Retouch, experimental
and from an extension ([below](#ai-remove-and-ai-replace-experimental)).

## Using it

- **Click** a spot: RAWmakase adds a circle and picks a source nearby automatically.
- **Drag** to paint a brushed area; its source is picked when you release.
- **Cmd-drag** (Ctrl-drag on Linux) places a spot and drags its source by hand.
- Drag a spot's pin or circle to move it; drag its source circle to move the source.
- **/** picks the next best source for the selected spot.
- **[ ]** change the size (of the selected spot, or of new ones); **Shift+[ ]** the
  feather. **Delete** removes the selected spot, **H** hides the pins.
- **A** turns on Visualize Spots, a black-and-white view of fine detail where dust
  stands out; its Threshold slider shows fainter detail.
- Hold **Space** to pan while the tool is open.
- The drawer's Mode, Size, Feather and Opacity apply to the selected spot, or to new
  spots when none is selected. The mouse wheel over the photo sizes the brush and
  the selected spot (Shift: feather), as in Lightroom; one scroll is one History step.

Paste Settings and presets leave a photo's spots alone, as Lightroom's defaults do.

## How it renders

- Spots are stored as parameters (`retouch`) beside the recipe, not in it: in the
  catalog's `local_edits` table, so the recipe itself holds none. Photos are edited
  in a catalog; `photo.ARW.rawmakase-local.json` files that development builds wrote
  next to a sidecar are only read, when a legacy sidecar is imported. Positions are in image space: the photo as the camera oriented it, within its default crop, before lens
  correction, Transform, crop and straightening. Spots stay on their dust when those
  change. Sizes are fractions of the long edge.
- Operations apply in order to the linear, highlight-recovered camera image before
  anything else, so every later edit, and export at full resolution, sees the
  retouched pixels.
- **Clone** blends the source in with the feathered shape.
- **Feather** follows Camera Raw 18.7, measured on Clone spots at Feather 25–100: a
  table of the source's weight in the linear blend against the distance from the
  centre, interpolated between those settings and from a hard edge below 25. On those
  spots the rendered coverage is within a mean 0.003 of Camera Raw's (at most 0.07,
  at Feather 25 on the rim's last pixel); the original smoothstep was 0.06–0.13 off,
  its soft edge reaching much further in. Every spot, including those saved with the
  original feather, renders with the measured one.
- **Heal** copies the source, then adds a membrane: the difference between
  destination and source on a one-pixel ring around the shape, extended inward by
  solving Laplace's equation (multigrid V-cycles, so large brushed areas solve as
  quickly as small spots). This is done on log values: on test data, a texture
  healed from a darker area had an RMS residual of 0.014 in log values, 0.028 with
  ln(1 + x) and 0.035 in linear values. Log values reproduce a smooth gradient
  within 1% (0.01 EV); linear values would be exact there.
- **Automatic source:** candidates on rings at 1.5–6 radii (of the brushed area's
  size for brushes) are scored on a reduced copy of the neighbourhood by how well the
  border matches (SSD of log values on a ring around the shape), how similar the
  texture is (gradient energy), and penalties for overlapping the spot itself, other
  spots and clipped highlights; the best is refined by a local search. On a synthetic
  chart (dust on a gradient and on a lit texture, through a real camera profile) the
  healed spots differ from the clean render by a mean ΔE00 of 0.42; the dust was
  10.2 (`tests/color/retouch.rs`).
- **Previews** keep the retouched image and recompute only the 256-pixel tiles a
  change reaches (and anything that reads them, until nothing more changes), then
  patch those areas of the preview pyramid. Exports build the retouched image at
  once. Tests check that the tiles match a full rebuild and that Fit, 100% regions
  and exports agree.

## AI Remove and AI Replace (experimental)

AI Remove and AI Replace regenerate what you paint over with a hosted model,
through an extension that holds your own API key. It isn't bundled: install **AI
Retouch** from Preferences > Extensions > Available (`dev.pch.ai-remove`,
[github.com/pch/rawmakase-ai-retouch](https://github.com/pch/rawmakase-ai-retouch)),
set the key on its page, and the rail gains **AI Retouch** after its own tools,
whose Mode offers **AI Remove** and **AI Replace**. Without the extension the
Remove drawer says where to get it. Any extension declaring a
`[[retouch-generator]]` ([manifest](extensions/manifest.md#retouch-generator)) is
offered the same way: an extension's generators are one rail tool, named and
drawn by its first, with a tab for each in its drawer; RAWmakase knows no provider. Below, "AI Retouch" stands for
any of them.

- **Its own tool.** An extension's tool is on the rail only while the extension
  is enabled, and closes if it goes. Its tabs choose the generator new spots go
  to; each spot keeps the one that made it. Its spots and the Remove
  tool's are one list, rendered in order, but each tool shows, selects, deletes and
  resets only its own: AI spots in AI Retouch, Heal and Clone spots in the Remove
  tool. Both share the brush (size, feather, opacity), the keys (`[` `]`, Delete,
  H, A) and Visualize Spots.
- **Its controls.** At the top, the drawer shows the generator's own panel, drawn by
  RAWmakase from what the extension declares: AI Retouch's mode (Remove or Replace)
  and its prompt ("remove the dogs, keep the people", "a wooden bench"). Their
  values are the extension's; RAWmakase sends any still being typed before a
  request. A request the extension can't take yet (no prompt for Replace) makes
  nothing, says why, and paints the area again. What the extension says it did is
  kept with the spot and shown when it is selected.
- **Click** adds a dab, a **drag** a stroke: they gather into one area, drawn on
  the photo, and nothing is sent while painting. **Send** (or **Enter**) sends
  the area as one spot, with the brush's size,
  feather and opacity then; **Clear** (or **Esc**) forgets it, as does another
  photo. The spot's strokes aren't joined across the gaps between them. While a
  request runs, a card on the photo names the generator with Cancel.
  One request runs at a time.
- The first time, RAWmakase asks once per extension whether it may send the painted
  area and its surroundings to the service set up in it; the answer is kept in
  `extensions.json`. The question is a card on the photo beside the painted area,
  which stays drawn until Send or Cancel, and in the drawer; painting again while
  it is open is refused, so the area asked about is never replaced unseen.
- Success adds one Generate spot as one History step named after the generator
  ("AI Remove", "AI Replace"). A failure adds nothing and says why, named after
  its mode, in a card at the area on the photo as well as the drawer: the
  extension needs setting up (a key; **Set up…** opens that extension's page),
  the service is unavailable, or it declined the area. **Extension details…**
  opens the failed extension's About tab, where its errors and **Details → Log**
  help diagnose a program that stopped unexpectedly. Nothing is ever sent again
  by itself: each request is one paid call. After "needs setting up", sending to
  that extension waits until one of its settings or keys changes, it starts
  again, or the failure is dismissed (for a fix made on the service's side).
- A Generate spot can be selected, have its Feather and Opacity changed, hidden and
  deleted, but not moved, resized or given a source (`/`, the source circle and
  Cmd-drag don't apply), and Mode never turns it into Heal or Clone, nor those into
  it: choosing a mode with one selected applies to new spots.
- It works on catalog photos only, once the photo has finished developing, and
  waits for AI Denoise to finish when it is on. HDR files and edits with HDR on are
  refused: "AI Remove doesn't work on HDR edits yet".
- The result applies only if what it was made from still holds when it arrives:
  the same photo and load, file, catalog photo, decoded image, AI Denoise source and
  noise reduction, and the same spots, red eye corrections, camera exposure and
  Spot Removal and Red Eye panel switches. Otherwise it is dropped: "The photo
  changed while removing; paint again". Slider edits made meanwhile survive.

How it works (`develop::retouch::rendition`, `app::develop::tools::ai_remove`):

- The request is the region around the painted area (its bounds grown by half their
  size on each side, at least 64 pixels, within the photo, upright, reduced to at
  most 2048 pixels on its long side), rendered from the image the patch will be laid
  on: noise reduction as the edit has it and every existing spot and red eye
  correction applied. It is 8-bit sRGB through a fixed rendition captured with the
  request: the photo's default white balance, the camera stage's matrix for the
  edit's profile, the default exposure and Camera Raw's default rendering, so a
  JPEG or TIFF is sent as its own pixels and a RAW as its default rendering. A
  RAW's region is also exposed for itself before it is quantised: up to three
  stops brighter when its unpainted pixels' median is below mid-grey (deep
  shadows: a round-trip error of 1% instead of 4% on test data), or darker when
  the brightest 0.5% would render above 98% white; the answer is inverted through
  that same exposure. The
  painted area goes with it as continuous coverage; the extension decides the
  binary mask its service takes.
- The answer is inverted through the captured rendition back to linear camera RGB,
  before white balance, and kept as the spot's patch: three half-precision channels
  over the region, stored by content id with the edit as mask rasters are. The patch
  follows white balance, exposure and profile changes, and renders without the
  extension, in previews, Library previews and exports alike.
- It renders as Heal does with the patch as its source: the membrane over the
  shape's ring takes the residual error back to the photo's own values, then the
  feathered coverage and opacity apply. On synthetic saturated, dark, gradient and
  textured surroundings this was never worse than a plain feathered composite of
  the patch, and far better where the rendition had clipped (an out-of-sRGB ground:
  a log error of 0.003 against 0.66), so it is the one way patches render.
- Then the fill is given the photo's texture (`develop::retouch::texture`), at
  every render, from the image it is laid on:
  - Detail: where the photo has at least 1.25 pixels per patch pixel (a large area
    of a large photo), each painted pixel takes the fine detail the patch can't
    hold from the unpainted neighbourhood that looks most like it. A
    nearest-neighbour field over the patch (PatchMatch's search) is found once
    per patch and shape. The detail is the photo there less its average over a
    patch pixel, added in log values, so the patch keeps its tone. On a textured
    test ground a 4× coarser patch's fill had 0.01 of the photo's fine texture
    without it and 0.99 with it.
  - Grain: the noise of a band 8 pixels around the shape is measured (in
    square-root values, where shot noise is about constant, with a median that
    edges hardly move), and so is the noise of what renders without grain, the
    fill mixed with the photo by coverage and opacity, among pixels mixed alike
    (eight steps of the mix) in each 16-pixel block, so a fill that keeps the
    photo's grain in one part and lacks it in another is made up only where it
    lacks it. What each lacks is added to the fill as Gaussian noise fixed by the
    pixel and the patch, so a render is repeatable, and sized to the brightness
    that renders.
    Measuring the mix as it renders counts whatever the fill shares with the
    photo: a fill that reproduces the photo takes none, and independent grain
    mixed half and half is made up, so the grain holds across a soft edge and at
    partial opacity. It is added in linear values, symmetric about each pixel's
    and never below black, so it leaves the tone the membrane matched. A photo
    without grain gives none; a block with fewer than 32 pixels at a step of the
    mix is measured over that whole step, and a step with fewer takes none.
- A patch that can't be provided fails the render with its reason and protects the
  edit when it opens, as a missing mask raster does; it never renders without it.
- A patch records whether it was made with AI Denoise on; it renders on either, and
  the spot's settings say when the photo's differs.
- Formats: a recipe with a Generate spot is saved as schema 15, and a catalog that
  stores one is raised to version 7 ([catalogs](catalogs.md)), so earlier releases
  refuse it rather than drop the spot. Generate spots never go to XMP: Lightroom
  can't read them, and RAWmakase writes no spots to XMP.

Known limitations: the round trip is 8-bit, so clipped highlights and colors
outside sRGB inside the painted area are not recovered, and shadows more than three
stops below mid-grey are still quantised (about 1% on test data); a patch is at
most 2048 pixels on its long side, and on a large area of a high-resolution photo
the detail it lacks is borrowed from its surroundings, not generated, so structure
finer than the patch (lettering, a fence) isn't recreated; grain is matched in
strength, not in its pattern or color; Lightroom never sees these spots; the
photo's region leaves the computer.

## Infrared Dust Removal

Status: experimental, early. RAWmakase's own: Lightroom has no such setting, and
it is tuned on one scanner's files.

A film scanner that scans the film in infrared as well keeps a map of its dust: the
dyes are nearly transparent to infrared, while dust, hairs and scratches block it.
For a photo whose file carries that scan, the top of the Remove drawer shows:

- **Remove dust using infrared**, the switch, off to start.
- **Sensitivity**, 0 to 100, 50 to start: higher finds fainter defects. It is kept
  while the switch is off.
- **Show detected dust**, which outlines on the photo the regions the last render
  healed. It is the view's, not the photo's: no History step, not saved.
- A line saying what the last render did: "N regions healed (M px)", "No defects
  detected at this sensitivity.", "Finding dust…" while it works, "Turn on to remove
  dust using the infrared scan." while off, or why nothing was healed (below).

When the edit's render isn't under way and nothing has healed the scan at the shown
sensitivity, as when Before rendered another sensitivity and After's frame came from
the cache, the line and Show Detected Dust have the scan healed off the interface's
thread, as a range sample does (below); its end, as a render's, draws the result.
Nothing asks for frames on a timer, and on a photo without a plane, where nothing
will be found, they ask for nothing.

A rule sets the section apart from the spot controls under it. The switch and each
Sensitivity change are one History step (a drag is one, as other sliders'); Undo
takes them back.

**Which files.** SilverFast's HDRi TIFFs: beside the RGB page and a reduced preview
(`NewSubfileType` 1), a page of 16-bit single-sample BlackIsZero samples of exactly
the RGB page's size, marked with `NewSubfileType`'s transparency-mask bit (4), in a
file whose `Software` names SilverFast and whose colour page is 16-bit integer RGB
without HDR light, as SilverFast's HDRi scans are (`raster::infrared`). An HDR
file's master is rendered from its light, which the plane can't heal, so a float or
HDR file's marked page isn't read: its removal would change the SDR rendition alone.
A plane compressed in one strip (LZW, Deflate) is read with room for compression that
grows it, up to half again the plane's size. That bit alone isn't
infrared (TIFF uses it for masks), nor a fourth sample, an alpha channel, any grey
page, or a page of another size, which is never resampled onto the colour: those
files open as the RGB photos they are, without the section. The plane never changes
the colour: the RGB decodes sample for sample as it does without it. The header-only
metadata Library Sync and Auto Sync read (`raster::metadata`) says whether a file has
the page from its tags alone, without reading the page. Opening the file reads it: a
page whose tags fit but whose samples are damaged counts in the header's metadata and
opens without a plane, so without the section.

RAWmakase Scanner's DNGs too (`rawmakase_raw`'s `container::dng`, attached by
`raw::Raw::develop`). Such a scan is a DNG whose first directory holds the raw image,
16-bit integer LinearRaw RGB, with `Software` exactly `RAWmakase Scanner`, and which
has one more directory, chained after it (not among its SubIFDs), marked in all three of these ways:
`NewSubfileType` 0x80000000 (2147483648, a private value: bit 2, SilverFast's mark, is
a transparency mask's in a DNG, which other readers would lay over the picture),
`ImageDescription` exactly `Infrared`, and `Software` exactly `RAWmakase Scanner`.
That page holds one 16-bit unsigned sample a pixel, BlackIsZero (0 is no infrared
through the film), at exactly the raw image's `ImageWidth` and `ImageLength`, in
strips or tiles, uncompressed with no predictor, or Deflate with none or horizontal
differencing, its rows and columns not interleaved. A tile holds no more samples than the image, or 2^20 for a small scan's
padded tiles: a tile is decoded whole, so a larger one would cost a small file the
memory of a huge one.
A marked page that doesn't fit (another size, depth, photometric interpretation or
storage), two marked pages, a monochrome or floating-point scan, or any page of a DNG
another program wrote (SilverFast's among them, whose DNG infrared isn't known) is no
plane, and the DNG opens as it always has. A transparency mask is never taken for
infrared. A page whose strips or tiles hold fewer samples than their rows (a
truncated file) isn't read either: the zeros that would fill them in mean no infrared,
which is dust. The header-only metadata says such a file has a plane, from its tags
alone, while opening it full size, which reads the page, says it has none and
develops it without: a scan listed with the plane whose Dust Removal section is
missing has a page that couldn't be read.
The plane covers what develops: of a scan with an `ActiveArea`, the samples inside it.
A scan over 100 megapixels develops at half size wherever a RAW's reduced decode is
taken (Develop's draft, the Library's stored previews and Loupe, the CLI's fast
render), and that image has no plane, since none is resampled: there its dust shows,
while Develop's full-size image and an export heal it. The decode cache keeps
pixels alone, so a scan with a plane is neither stored in it nor read from it, and is
not decoded ahead of time. Its header says it has the page, as a TIFF's tags do.

**What is saved.** Only the switch and the sensitivity, as `infrared_dust` at the
recipe's top level, omitted at its default (off, 50), without a new schema version:
0.10.0 and 0.11.0, which predate it, keep it as a setting they don't know and render
the dust untreated. A member a later release adds to it is kept and written back.
XMP neither writes nor reads it (an XMP preset with its group chosen still offers
Lightroom's Amount), and applying XMP settings or an XMP preset leaves it as it was. Copy, Paste and Sync carry it in a group of its own, **Infrared Dust
Removal**, beside Spot Removal: a roll shares its sensitivity but not its dust, so
Spot Removal never carries it and it never carries spots. Paste leaves it out until
it is chosen (`session.json`'s `copy_infrared_dust`, apart from `copy_groups`, which
older releases read strictly). Presets, which are XMP, never hold it. On a photo
without an infrared plane the setting renders nothing.

**How it renders** (`develop/retouch/infrared/`). The plane is analysed once a decoded
photo: the film's area, samples brighter than half the plane's 99th percentile with
holes filled, the largest such region, 24 samples in from its edge (the holder darkens
the infrared as dust does); and each sample's local level, a median 31 samples wide
along rows and then along columns, narrow enough to follow the faint ghost of the
picture the dyes leave in the infrared. A defect is a sample of the film whose
infrared is below a fraction of its level: 92% at Sensitivity 0, 97% at 50, 98% at
100, linearly between. The mask is opened by one step (dropping lone noisy samples)
and dilated by two within the film, covering the defect's soft edge and the plane's
registration. Each 4-connected region is healed from a nearby clean patch of film,
its donor (24 angles at 1.5 to 6 times its size; the best match of log values on a
ring around it; no donor may cover a defect or leave the film), through Heal's
membrane, or by the membrane alone when it has under 30 pixels or no donor fits.
A region whose window (its bounds and 4 samples around them) would hold more than
65,536 pixels, such as a hair or scratch running diagonally across the film, whose
bounds can be most of the frame, is healed in pieces: the cells of a 128-sample grid
over it, each with 16 samples of film around it and a donor of its own, so a heal's
memory and the time between its checks for cancellation are a piece's, however long
the region. Where the region is solid (a dense cluster of scratches the dilation
merges into one), a cell's margin grows by 16 samples at a time until clean film lies
on every side of it, as around a whole region, up to 256; such larger pieces are
healed one at a time. A cell with no clean film at all within 256 samples is left as
scanned and not counted as healed, rather than filled from nothing. A rendered file is healed in its linear values, not its pseudo-scene, and
only the masked pixels change.

The healed image takes the place of the highlight-recovered image as the source of
every stage after it (`quality::source_recovered`): noise reduction, the recipe's own
spots and red eye corrections (which still apply over it), Develop at every zoom
(its pyramid is built from it), the GPU's develop and export paths, exports, the
Library's stored previews and Loupe, the CLI, the histogram, clipping, Navigator and
magnifier (all drawn from Develop's renders), and AI Remove's patches. What renders
from a reduced copy, which has no plane to heal from, reduces it from the healed
image (`quality::healed_preview`): preset tiles, the Tone Curve's histogram, the
vectorscope of a photo without a frame of its own (the reference photo), and the
input a selection model (Select Subject, Sky) is given. A photo renders identically
with the switch on or off when it has no plane. Auto, Auto White Balance and
Negative's Auto levels measure the scan as decoded, before healing: the dust is a
fraction of a percent of the frame, and a toggle must not move the saved levels.
So does the camera look's fit, which only RAWs have. A range mask's sample, a box's
or a click's, reads the healed image a render has already made for the current sensitivity
(`retouch::infrared::source_now`), since it runs on the interface's thread, which
never heals a scan itself. Until a render has made it, a box or a click samples
nothing, says so, and has the scan healed off that thread (a render of another
sensitivity, such as Before's, replaces the healed image, and a frame from the cache
makes none), so the same sample made again then takes it; a new Color Range keeps
waiting for its first sample meanwhile. AI Denoise works on RAW mosaics only, so it
never meets a scan with an infrared plane. AI Remove's and a selection's results are
dropped when the switch or the sensitivity changed while they ran, as for a spot
added meanwhile.

**Kept, and when it is made again.** The analysis is kept with the decoded photo's
recovered image, and the mask and the healed image for the last sensitivity asked:
asking again costs nothing, another sensitivity heals again without analysing again,
and another decode (a replaced file, another photo) starts from nothing. What the
drawer shows is read for the sensitivity it shows; a result for another sensitivity
or another decode is never shown. A cancelled render keeps nothing healed. Previews
of an edit with the switch on carry its rendering version
(`retouch::infrared::rendered`), so they are made again when it changes.

**When nothing is healed.** The film's area and the mask follow rules measured on one
scan, so a plane they don't fit heals nothing rather than smear the picture, and the
line says why: the film covers less than a quarter of the plane ("shows too little
film"); dark areas enclosed by the film are more than 1% of it, as a holder's would be
("the film can't be told from its holder"); or the mask covers more than 2% of the
film, as the picture's ghost or a film that blocks infrared would ("N% of the film
looks like dust"; the one scan measured has 0.15% at 50 and 0.28% at 100).

**Registration.** The plane is taken to lie exactly on the colour, sample for sample.
On the one scan measured (5184 × 3588, both pages), the picture's ghost in the
infrared puts it within about half a pixel of the colour (vertically +0.4 to +0.6
px, horizontally within ±0.3 px by region; phase correlation and cross-correlation
of band-passed patches), with no consistent offset to apply; the two-step dilation
covers it.

**Cost**, measured on that scan (18.6 MP) on a 32-thread Core i9-13900HX, release
build, single runs: reading the plane, 35.5 MiB (2 bytes a sample; the decode's
resident memory grew 36 MB); the analysis 0.6 to 1.0 s, kept as 3 bytes a sample
(53 MiB); the mask and healing at a sensitivity 0.2 to 0.5 s; the healed image, 12
bytes a pixel (213 MiB), kept while the photo is open; a render of it, a range
sample's on the interface's thread among them, takes it as its own recovered image
without copying it. With the switch on, the
process's resident memory settled 293 MB above the same render with it off, and
peaked at 825 MB (550 MB off) for a full-size CLI export. Reduced copies (the
pyramid, Auto's and the tiles') hold no plane; a copy at the photo's own size
shares the one plane. The plane is read whenever such a file opens, the switch on or
off. The CLI's server mode reserves 24 bytes a pixel more for a job whose recipe
turns the switch on (`memory::INFRARED_DUST_BYTES_PER_PIXEL`: the
plane, the healed copy and the mask's working planes).

**Limits.**
- One scanner's files and one film (a colour negative) measured. Silver black and
  white film and Kodachrome block much of the infrared; the mask cap refuses most such
  planes, but not every one.
- A speck wider than about half the local level's median (some 15 samples) raises
  that level itself, so only its rim is found (seen on synthetic specks).
- Hairs and scratches thinner than three samples are lost in the opening, and faint
  long scratches are partly missed; a scratch is healed region by region, and one
  with no clean film near it is filled smoothly, without grain.
- Dust at the film's very edge (within 24 samples of the holder) isn't looked for.
- The healed image is a full-size copy of the photo while the switch is on.
- An editable preview (the offline copy) has no plane: the setting is kept and
  renders nothing there.
- A page that is SilverFast's but doesn't read (a damaged file) leaves the photo
  without the section; nothing says why yet.
- The GPU paths start from the healed image as the CPU's do, but no test with a
  hardware GPU has run yet.

## AI Film Dust Removal

Status: experimental, v7. RAWmakase's own: trained and validated for monochrome and colour film negatives from visible RGB/intensity samples, without requiring an infrared dust channel (which fails on silver-gelatin B&W negatives and is absent on camera-digitized scans).

Whenever **Negative Conversion** is turned on (Color or B&W), the Remove drawer shows **AI Film Dust Removal** (below Infrared Dust Removal if the scan also has an infrared plane):

- **Remove dust (AI)**, the switch, off to start.
- **Model download** (when not yet installed): downloads the pinned `film-dust v7` (`r26-dual-v7`, 3-channel RGB + monochrome) ONNX pack (~12.3 MB, SHA-256 verified) from [`gradusnikov/film-dust`](https://github.com/gradusnikov/film-dust/releases/tag/v0.7.0) (with [Hugging Face](https://huggingface.co/wgradkowski/film-dust/tree/v0.7.0) fallback) on demand, into the local models folder. Weights are not bundled in the repository or binary (see upstream `THIRD_PARTY_LICENSES.md` for FILM-AA attribution); **Remove model** deletes the local weights while keeping saved edits working.
- **Detect dust** / **Re-detect** / **Cancel**: runs local tiled ONNX inference on the scan off the UI thread, computes the local grain contrast filter (`rawmakase-dust`), and saves a compact sparse dust map (`Kind::DustMap`) into the catalog alongside the edit. Switching **Remove dust (AI)** off while a detection runs cancels it, so its result can't turn healing back on. A photo above the dust map's 150 MP limit is refused before the model runs, and a frame with more than 1.5 million candidate pixels is refused before their contrast is computed.
- **Sensitivity**, 0 to 100, default 50: re-thresholds the saved sparse dust map in milliseconds without re-running ONNX. Sensitivity 50 matches the published operating point (`confidence >= 0.50`, `local contrast >= 4.0`); Sensitivity 0 is stricter (`0.70`, `7.0`) and 100 is more aggressive (`0.30`, `1.5`).
- **Show detected dust**: outlines detected regions on the photo (active healed regions in magenta, manually excluded regions in muted grey with a diagonal slash). Clicking any ring drawn inside the photo excludes or re-includes that region as a single Undoable History step (without placing a manual Heal spot), while a drag that starts on a ring paints or places a spot as anywhere else; **Reset exclusions** restores all regions. An exclusion is saved as its ring's centre and excludes one region: of the regions it matches (its point lies in their ring, or within 2 px of one of their pixels), the one whose centre is nearest, so a ring next to the one clicked keeps healing.

**What is saved.** The switch, sensitivity, sparse dust map asset reference (`id`, `manifest_sha256`, frame dimensions, contract flag), and excluded region centres are stored in the recipe as `film_dust` (schema 18 for saved recipe envelopes, omitted at its default; version-7 catalogs open in earlier 0.12.x builds with `film_dust` preserved in `unknown` and rendered untreated). The sparse dust map itself is stored in the catalog's existing `bitmaps` table (`Kind::DustMap`, 16-byte sparse candidate records) and participates automatically in catalog save, Export as Catalog, Import from Catalog, garbage collection, and missing-asset protection. Because the sparse dust map travels with the edit, Sensitivity, toggling, exclusions, previews, and exports all render without the ONNX model installed. Copy, Paste, Sync, native JSON presets, and XMP presets leave `film_dust` alone (a photo's dust is its own). Detection requires the full-resolution online photo and a non-protected edit; if Negative Conversion is turned off while AI Film Dust Removal is active or has a saved dust map, its controls stay visible so it can still be toggled or cancelled.

**How it renders** (`rawmakase-dust`, `develop/retouch/film_dust.rs`). Detection reads exact 16-bit scanner RGB/grayscale samples for SilverFast linear negative TIFFs and uncompressed `LinearRaw` DNGs (`raster::scanner::read_contract`), falling back to white-balance-divided camera-gain RGB or linear rendered RGB for other negatives (monochrome scans are replicated to `[I, I, I]` for the 3-channel model). The scanner samples are read from the file again, so they are used only while the file is still the one the open photo was decoded from (`Document::image_file`): the file is opened once, everything is read through that handle, and its identity is read from it before the samples and after them. A DNG's samples are turned into values 16 MiB at a time as they are read, never held whole beside their bytes, and a DNG's are taken from the directory the photo decodes from, in strips that each hold their own whole rows and only without opcode lists, which the decoder would apply; a grayscale TIFF whose white is zero is not read as stored samples either; otherwise detection uses the decoded pixels. The installed manifest must be the pinned release's, and the ONNX session is built from the model bytes that were verified, not from the file opened again. The decoded pixels are read a range at a time, so preparing the model's input doesn't make a second copy of a RAW's frame. At render time, active candidate pixels above the Sensitivity thresholds are grouped into 8-connected components, filtered by exclusion points, dilated by two steps (never into an excluded region's pixels, which are no donor either: a patch holding an excluded region is never copied over dust), checked against a 10% frame coverage refusal cap, and healed on the linear highlight-recovered image via the same donor-and-membrane healing stage as Infrared Dust Removal (`quality::source_recovered`, after infrared healing if both are enabled). With AI Denoise on, the render takes its pixels from the AI Denoise source (all of them at Amount 100), so that source is healed with the same map as well (`AiSource::healed`), from its own surroundings; a Color or Luminance Range sample reads it healed too. An HDR file's master refuses AI Film Dust Removal by name, as it does Heal and Clone (`model::hdr::check_hdr_file`); its SDR rendition heals. A dust map fits the photo's full size only, so every render from a reduced copy heals first and reduces after (`quality::healed_preview`, the HDR master's preview included), and the Library's quick previews decode a RAW at full size when its edit heals dust.

**Limits (v7).**
- Dual-decoder architecture: freezes the v2 encoder and v5 (`r17-ultra`) chroma-gated colour branch (bit-identical to v5/v6 on colour negatives) and extends the dedicated monochrome decoder with anisotropic directional strip context (`StripCtx` at `1/16` and `1/4` scale) trained on real 16-bit B&W blower pairs, synthetic monochrome/scratch/clump pairs, and 1,154 verified monochrome hard negatives. Mask-aware local grain contrast estimation excludes pixels with `confidence >= 0.50` (dilated by 2 px) from background and grain estimation, preventing high-confidence large dust blobs (> 15 px) and dense dust clouds from depressing their own contrast scores (lower-confidence blobs below `0.50` are not excluded from the background estimate).
- Targets local specks, hairs, and—on monochrome negatives—transport scratches and large fibrous lint clumps; border holders, severe water marks, and long straight scratches on colour negatives remain outside v7's scope.
- Requires the local ONNX Runtime shared library (the same runtime used by AI Denoise / subject masks) to run new detections; rendering existing saved dust maps requires no ONNX Runtime.
- See the upstream [`MODEL_CARD.md`](https://github.com/gradusnikov/film-dust/blob/v0.7.0/MODEL_CARD.md) for benchmark methodology, metrics, and licence details.

## Not verified against Lightroom

- Heal's correction was compared with Camera Raw 18.7 on flat and gradient
  destinations healed from a brighter flat, a blue flat and a texture: inside the
  spot RAWmakase is within 0.5 L* of Camera Raw, as close as the rest of the render.
  The membrane itself is our own; Lightroom's algorithm is not public.
- Lightroom's automatic source choice is not measured: Camera Raw renders the source
  a file stores, so its choice can't be scripted.
- Previews keep one full-resolution retouched copy of the photo in memory while it
  has spots.

# Red eye

Status: experimental. Red Eye and Pet Eye are fitted to Camera Raw 18.7 on synthetic
eyes.

## Using it

The **Red Eye** tool sits between Remove and Masking, as in Lightroom Classic. Like
Lightroom's, it has no keyboard shortcut (Lightroom's menu leaves it unassigned, and
Shift+R is its Reference View).

- **Click** the centre of an eye: RAWmakase finds the red pupil inside the circle shown
  around the pointer and corrects it. The mouse wheel over the photo, or **[** and
  **]**, make the circle smaller or larger; dragging doesn't size it, as in Lightroom.
  If nothing red enough is found, the status line says "Unable to find red eye", as
  Lightroom does.
- Click a correction to select it; drag it to move it. **Delete** removes the selected
  one, and Reset removes them all.
- **Type** picks Red Eye or Pet Eye for new corrections, and changes the selected one.
  Pet Eye finds a pupil that glows brighter than the iris around it, whatever its
  color, and turns it black.
- **Pupil Size** and **Darken** change the selected correction (both 50 by default).
  A pet eye has no Darken (Camera Raw makes it black whatever Darken says) but has
  **Add Catchlight**, on by default at Lightroom's place; drag the small circle to move
  the catchlight. It stays within the pupil.
- Each drag, click or slider change is one History step: "Add Red Eye Correction",
  "Update Pet Eye Correction", "Delete Red Eye Correction" and so on.
- Copy, Paste, Sync and presets leave red eye corrections alone: Lightroom's Copy
  Settings has no group for them. The panel switch (`EnableRedEye`) turns them off.

## How it works

- **Finding the pupil:** redness is the log ratio of red to the larger of green and
  blue in the linear camera image. The pupil is the connected area around the reddest
  point near the circle's centre whose redness is more than half-way from the circle's
  rim (the face) to that point, with any catchlight inside filled in. Its ellipse has
  the area's centre and, from its second moments, semi-axes and a tilt. Red must reach
  3.5 times the larger of green and blue (a brown iris is about 2.5 in linear values,
  a red pupil 10 or more); an area reaching most of the rim is refused. On test eyes
  this finds pupils of 3 to 45 pixels within half a pixel, keeps a red-brown iris out,
  and finds tilted pupils whatever the camera orientation. For Pet Eye the score is
  the log of the largest channel; the pupil's level is where the brightest twentieth
  of the circle's centre begins (so a catchlight isn't taken for the pupil), its edge is
  where the glow falls to 65% of that, and it must be at least 1.6 times brighter than
  the second ring of pixels around it (past its anti-aliased edge), so a bright face
  around a dark iris doesn't hide it.
- **Storage:** corrections are parameters beside the recipe, like spots (`red_eye` in
  the catalog's `local_edits`), in image space, so they stay on the eye through crop,
  straightening, Transform, rotation and flips. Releases that predate them open the
  photo without them. A correction of a kind a later release adds is not shown, but
  is kept and saved back as it was, and never stops the photo's other spots and masks
  from loading.
- **Rendering:** on the linear camera image, before Heal and Clone (so a heal copying
  from an eye copies the corrected pupil), with previews recomputing only the tiles a
  change reaches. Inside a soft ellipse every pixel moves towards a dark neutral, as
  Camera Raw's does: the level is the mean of green and blue in `v^(1/2.4)` encoding
  (red counts −0.11), scaled by a gain of 1.28, 0.90 and 0.39 at Darken 0, 50 and 100
  (quadratic between), keeping 2.2% of the original color's log ratios, and blended
  with the falloff in the same encoding. The falloff is full to 0.55 and gone at 1.42
  times the half-way distance, which is 0.585 + 0.975 × Pupil Size times the ellipse.
- **Pet Eye** blends towards black with the same falloff at 0.953 times the distance.
  Its catchlight is stored as an offset in units of the semi-axes along x and y
  (Lightroom's `highlightX`/`highlightY` minus 0.5, doubled), times the half-way
  distance; it is full to 0.06 and gone at 0.17 of that distance, blends towards a
  linear 0.5, and fades with the pupil's correction towards the ellipse's edge.

## Measured against Camera Raw 18.7

Synthetic DNGs (the color charts' invented camera, with red pupils, irises, grey
ramps and color patches) were opened in Camera Raw with `crs:RedEyeInfo` written by
hand, and rendered to 16-bit sRGB.

- **Format:** XMP holds an `rdf:Seq` with one text item per eye:
  `x = 0.520833, y = 0.341797, width = 0.013021, height = 0.019531, alpha = 0.000000,
  density = 0.750000, strength = 0.080000, redBias = 0.200000, pupilSize = 0.500000,
  pupilDarkenAmount = 0.500000, adaptivePupilColor = 0, gammaEncodeCorrection = 1,
  showPetEyeHighlight = 1, highlightX = 0.591000, highlightY = 0.424000`. Camera Raw
  also reads the first ten fields alone. A Lightroom catalog keeps the same values as a
  table, the ellipse in `pupil.ellipse` (`centerX`, `centerY`, `sizeX`, `sizeY`,
  `alpha`).
- **Coordinates:** the centre is normalised to the unrotated sensor frame, as spots
  are (checked on a photo tagged as portrait). `width` and `height` are semi-axes as
  fractions of that frame's width and height. `alpha` is not an angle but the
  correlation of x and y over the ellipse: 0.5 tilted a 150 × 60 pixel ellipse by 12.6°
  and kept its extent along x and y; Camera Raw refuses `alpha = 1`.
- `density`, `strength` and `redBias` record Lightroom's detection; changing them did
  not change the render. `adaptivePupilColor = 1` is Pet Eye: a black pupil whatever
  Darken says, with a catchlight when `showPetEyeHighlight = 1`. `highlightX` and
  `highlightY` put it at 2 × (h − 0.5) of the falloff's half-way distance along each
  axis (0.5 is the centre); one placed outside the pupil, such as 0.9, 0.1, is not
  drawn. `gammaEncodeCorrection = 0`, an older rendering, is read as 1.
- **Pet Eye against Camera Raw:** the falloff's half-way point is within a pixel or
  two at Pupil Size 0, 50 and 100 on 15–60 pixel pupils. The catchlight's centre is
  within 0.05 of the pupil's radius of Camera Raw's and its area within 7%; its
  brightness is 234–252 against 232–245 (8-bit). Camera Raw renders the pupil at 3
  against RAWmakase's 0, and near the pupil's edge Camera Raw dims the catchlight
  more (152 against 214 at `highlightX = 0.2`).
- **Falloff:** on grey, the correction is half applied at 0.59 times the ellipse at
  Pupil Size 0, growing by 0.97 per unit of Pupil Size, and fades from 0.69 to 1.46
  times that; RAWmakase's falloff matches within an RMS weight of 0.02–0.03.
- **Color:** on 25 in-gamut reds, browns, skin and greys and on grey ramps at five
  Darken values, RAWmakase's corrected pixels sit a mean ΔE76 of 1.8 from Camera Raw's
  (grey ramps 0.5–1.4, patches 2.6–3.4), after taking out the difference between the
  two renders without the correction. Saturated reds that Camera Raw clips render
  differently without the correction too, and were left out.

## Not like Lightroom

- Camera Raw also desaturates strongly red pixels joined to the pupil beyond the
  ellipse: a red-orange iris around a 20-pixel ellipse changed out to its edge at 78
  pixels, and saturated red patches kept 30–55% of the correction to twice the
  ellipse's size. RAWmakase corrects only within the ellipse, so a reddish iris keeps
  its color; on brown irises and skin the two agree (under 7% in Camera Raw).
- Lightroom's own detection is not public; RAWmakase's finds a similar ellipse but not
  the same one, and does not try again with a larger area when the first fails.
- Camera Raw's catchlight sits slightly further from the centre vertically than
  horizontally for the same offset (0.196 against 0.186 of the radius for Lightroom's
  default); RAWmakase treats both axes alike.
