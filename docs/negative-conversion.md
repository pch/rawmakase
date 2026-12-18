# Negative conversion

Status: Current. Turning a scanned film negative into a positive in Develop, before
everything else renders. The settings are `model::negative`'s; rendering, the film
base picker and Auto are `develop::negative`'s; the panel is
`app::develop::panels::inspector::panels::negative`.

## What it does

A camera scan of a negative (a RAW of the film on a light source), a film scanner's
DNG or TIFF, or any other scan RAWmakase develops is a negative: inverted, and for
colour film behind an orange mask. The Negative panel, at the bottom of Develop below
Calibration (collapsed by default), turns it into a positive at the very start of the
per-pixel stage, before white balance.
Everything after it (white balance, Basic, curves, the color mixer, grading, masks,
export) works on the positive, as for any photo, and so does everything that
measures the photo: Auto tone, Auto white balance, the white balance selector, the
scene tone stage's measures and white point, Shadows and Highlights, Contrast's
pivot, Dehaze, Point Color, the Targeted Adjustment Tool and the B&W panel's Auto
mix. The positive renders as a print, not as a photo of a scene
([How the positive renders](#how-the-positive-renders)). For a converted negative, the scene tone stage's measures and white point,
Shadows and Highlights, Contrast's pivot, Dehaze and the B&W Auto mix measure only
inside the active crop and geometry/lens warp so a cropped-out film holder cannot
skew tone or airlight; changing crop or geometry therefore re-measures them, while
the Crop tool keeps measuring inside the active crop so tone does not jump when
opening or closing it.

The original file is never changed: the conversion is part of the photo's edit.

## Using it

1. Open a frame, expand the **Negative** panel at the bottom of Develop (below
   **Calibration**, collapsed by default) and set **Film** to **Color** or **B&W**.
   On a photo with the default look, RAWmakase Color, **Color** also sets the
   profile to RAWmakase Standard ([The profile](#the-profile)).
2. Click the **film base picker** (the eyedropper on the Film base row), then click
   the clear film edge beside the frame: the unexposed film, orange mask and all. It
   becomes the black point, and nothing else changes. The picker reads the photo as
   it is shown, so pick the base before cropping the edge away. It reads the scan's own
   values in a 9 × 9 pixel patch; a patch with a clipped pixel (the light around the
   film) or no light is refused, and so is one denser than a tenth of the frame inside
   the crop by more than 0.01 (on a grid of block medians, as Auto measures): the base
   is the thinnest film there is, and denser film as the black point would render most
   of the frame black. The panel and the status line say why. Without a
   picked base, Auto takes the frame's thinnest film as the black point (the row says
   "From Auto").
3. Crop to the image, leaving out the film holder and the clear edge, then press
   **Auto** on the Levels row: it sets the brightness from the frame's midtones inside
   the crop. The base can be picked before Auto or after it: the result is the same.
4. Finish with Basic (Exposure, Contrast, Whites, Blacks) and white balance, as for
   any photo. The positive renders as a plain print, linear from a short toe to paper
   black up to white (a dim frame's upper tones lifted a little); Contrast and the
   tone curve give it a paper's punch. The profile's look still applies: RAWmakase
   Standard (or the camera matrix) gives the most neutral print, and RAWmakase Color
   or Adobe Color add their own contrast curve and colour to it.
5. Sync the conversion to the rest of the roll: Copy Settings, Paste and Sync carry
   it as its own group, **Negative Conversion**, and the profile with **Treatment &
   Profile**. The frames then share the film and the base, and also the levels of
   the frame they were synced from, which suit that frame only. To give each frame
   its own levels, select them in the Library and click **Auto Negative Levels**
   under Quick Develop ([Levelling a roll](#levelling-a-roll)).

Each action (the film type, a picked or cleared base, Auto, Reset) is one History
step, named "Negative". Color's step includes the profile it sets, so Undo takes
back both.

### Converting a scanner's photos as they arrive

A photo source (an extension that adds a scanner's files to the catalog) may say its
files are negatives and of which film. Each photo it adds then gets the Film choice
and Auto of the steps above as its edit, in a batch named **Convert Negatives** that
one Undo takes back. A photo that came with an edit or a conversion, or that the
catalog had already, is left as it is, and nothing is converted unless the source
asks ([`source.report`](extensions/protocol.md#sourcereport-request)).

### From the command line

`rawmakase render` (and `rawmakase-cli render`) converts a scan with two options, both
off unless given, so a render without them is what it always was:

```sh
rawmakase render scan.dng positive.jpg --negative auto --auto-levels
```

- `--negative color` and `--negative bw` set the film, as the panel's **Film** choice
  does: a conversion the edit already has keeps its base and takes the new film, its
  levels carried over as the panel carries them (B&W has one density for all three
  channels); a new one has no levels measured yet. Color on the default look also takes
  RAWmakase Standard as the profile, as in the panel; a profile given with `--profile`
  is kept, RAWmakase Color too, unless `--xmp` sets another.
- `--negative auto` keeps a conversion the edit already has exactly as it is (a
  `--recipe`'s, or the catalog's edit with `--catalog`). Without one it takes the film
  from the file: B&W for one that stores a single grey sample a pixel, a monochrome DNG
  or a grayscale TIFF, PNG or JPEG; Color for any other. Nothing is guessed from the
  picture, so black & white film scanned in colour, or saved as RGB, needs
  `--negative bw`; so does an AVIF or HEIF, which is always read as colour.
- `--auto-levels` measures the conversion's levels on this frame, inside the edit's
  crop, as the panel's **Auto** does: only the levels change, and a picked film base
  is kept. The edit needs a conversion, its own or `--negative`'s; without one, and for
  a frame Auto can't level (blank, flat, or with too little unclipped film), the
  command fails and writes nothing. Given with an edit that already has levels, it
  measures them again. An Upright or Straighten Auto the starting edit hasn't measured
  yet is measured only when the photo is written, as for `--auto`, so the levels are
  then measured in the uncorrected frame. With `--fast` on a RAW it isn't measured at
  all: the half-size output keeps the angle and corrections the edit has.

It is not `--auto`, the Basic panel's Auto tone. The order is fixed, whatever the
order on the command line: the starting edit (`--recipe` or `--sidecar`, else the
catalog's or the raw defaults), `--exposure` and `--profile`, `--xmp` (with `--exposure`
again over it, so it wins over the XMP's), then `--negative`, `--auto-levels`,
`--auto-wb` and `--auto`. The two Autos of the Basic panel so measure the positive, as
they do in the app. With `--fast` the levels are measured on the half-size decode. The
film chosen and each step are printed, and `--save-recipe` saves the edit with the
conversion, to render the rest of a roll with `--recipe`.

### Levelling a roll

A roll's frames share their film and base, not their levels: each frame needs Auto
measured on itself. There are two ways to do that for the whole roll at once, without
opening each frame. Both give each frame exactly what pressing **Auto** on it in
Develop would: its levels, measured inside its own crop, through its own film and
base. Nothing else in its edit changes.

Use the Library's command once the roll has a conversion, whichever frame it came
from; that is the usual case after syncing a conversion. Use Auto Sync in Develop
only while you set up the conversion, before the open frame is levelled.

**In the Library, for a roll that already has its conversion:**

1. Give the roll the conversion, as in step 5. In the Library, select the frames
   with the converted frame as the active photo, which Sync takes its settings
   from, click **Sync Settings…**, check **Negative** in the Sync Scope
   that opens, and click **Sync Now**.
2. Select the frames to level in the grid.
3. In the right panel, under **Quick Develop**, click **Auto Negative Levels**.

A window shows the progress while the frames are measured; its **Cancel** stops the
batch before it saves anything. Each frame gets one History step ("Negative", Auto),
and one **Undo** takes back the whole batch. Selected photos without a conversion are
left as they are; when none of them has one, nothing runs and the status line says
so. A frame Auto can't level (blank, or too flat inside its crop) or that can't be
read is left as it was and named in the status line; the other frames are saved.

**In Develop, with Auto Sync, while setting up the conversion:**

1. Open a frame of the roll that Auto hasn't levelled yet, and select the other
   frames with it in the filmstrip (Shift-click or Cmd/Ctrl-click).
2. Turn on **Auto Sync** with its button at the left of the filmstrip's bar. Each
   change to the open frame then goes to the selected frames too, in the settings
   of the sync scope (the arrow beside the button opens it); **Negative
   Conversion** is one of them unless you unchecked it.
3. Set **Film** on the open frame, and pick its base if you want one. With Auto
   Sync on, these go to the selected frames as well.
4. Press **Auto** on the Negative panel's Levels row. The open frame gets its levels,
   and each other selected frame the levels Auto measures on it. Each frame gets one
   History step for Auto, and one Undo takes it back on every frame.

Auto Sync passes Auto on to the other frames only when it changes the open frame.
Pressing Auto again on a frame Auto has already levelled changes nothing, so nothing
goes to the others, and they keep the levels they had. This is what happens on the
frame a levelled conversion was synced from. For such a roll, use **Auto Negative
Levels** in the Library instead.

## How it renders

On each decoded camera value `v` (for a TIFF or JPEG, the file's own linear value):

```text
d   = log10(base / v)                       density above the film base
d   = mean(d) in every channel              B&W only
R   = mean(dmax - dmin) / 0.6               decades of scene from the thin end to dmax
s   = R / (dmax - dmin)                     each channel's contrast
E   = 10 ^ ((d - black) · s) - 1            scene exposure above the black point
out = max(E, 0) / E(dmax)
```

`dmax` renders at 1.0 before white balance, with denser film above it, as in 0.10.0.
The black point is the frame's thin end (`black = dmin`), or a picked film base
(`black = 0`). With no base picked, `dmin` and `dmax` are the frame's levels: its thin
end and its white. With one, they are set when the base is picked (see below), and
`dmin` then only sets the range. Film more than 16 stops denser than the white renders
as 16 stops denser (in scene exposure counted from no light, before the black point is
subtracted), so a valid recipe stays finite against film that let no light through.

The black point renders black, as a black point does anywhere else: a subtraction in
linear light, so film thinner than it renders black too, and the print's toe then
takes that black to the paper black
([How the positive renders](#how-the-positive-renders)). A colour negative's channels
each have their own black point, which takes the mask out of the shadows, and their
own share of the contrast, from their range: a grey renders grey whatever the layers'
gammas. B&W film has one density, so a toned base or the light's colour leaves no
cast. Density reads back through a film gamma of 0.6 rather than being stretched to
fill the range, so above the shadows a thin negative keeps a short scene range; near
the black point the subtraction steepens it (see Limits). With a picked base, a gain
on the scan before the conversion (the light, the camera's exposure) cancels, since
the base is picked in the same values.

## How the positive renders

The positive is a print: `dmax` at 1.0 and the midtones where Auto metered them. A
photo of a scene gets a rendition for display automatically, and a print doesn't
(`develop::negative::renders_as_print`, which the per-render state of the profile and
scene tone stages reads, on the CPU and the GPU alike):

- **No profile tone curve.** The camera profile's tone curve (the ACR3 curve of the
  camera matrix and RAWmakase Standard, or a DCP's own), or without a profile the
  default shoulder, is left out: it lifts a scene's midtones for display, and on a
  print lifted a chart's middle grey from L* 53 to 73. The profile's colour stays: its
  matrices, HueSatMap and LookTable, and the look it carries (RAWmakase Color's and
  Adobe Color's tables and curve, a creative look, a `.cube`), which are what the
  Profile menu chooses.
- **No default white point or default black.** The scene tone stage maps a photo's
  sensor white to 1 with a shoulder from about 0.25 of scene value, and darkens its
  deepest shadows; on the chart's print that pressed the white patch from L* 97.8 to
  85.7 and left middle grey where it was. A print keeps its values from 0.12 up to
  middle grey as they are, and renders through its own print curve instead.
- **A toe to paper black.** Below 0.12 a toe `x + 0.006·(1 − x/0.12)³` takes the
  conversion's black point to a paper black of 0.006 (L* 5.4) rather than to 0, and
  joins the straight line smoothly at 0.12. It's a restrained default for the print's
  black, not a measured paper: it restores no detail the film or the black point
  clipped, and a chart's black patch still renders far below its reference. Shadows
  works before the curve and doesn't move this black; Blacks and the curves work after
  it and can take it down to true black, or lift it.
- **A dim frame's upper tones lifted.** When the frame's brightest (the 128-pixel
  maximum at Exposure 0) is below 0.85, the tones between middle grey and white are
  lifted by `a·(y − 0.18)²·(1 − y)²`, with `a` chosen once per render to bring that
  maximum towards 0.85 and capped at 6, so a low-key frame isn't forced up to white.
  Middle grey and white stay where they were. Exposure, Highlights, Shadows, Dehaze
  and masks don't change `a`; the crop and the conversion, which change the maximum,
  do. A frame that already reaches 0.85 isn't lifted. A bright speck or a film
  holder's edge inside the crop raises the maximum and so turns the lift off. The
  lift has been validated only on a synthetic flat frame (a neutral density wedge,
  whose maximum of 0.69 it brought to 0.84): none of the real scans it was tried on
  triggered it, as each reached above 0.85.
- **A shoulder above white.** Highlights Auto leaves above 1 roll off into white
  rather than clip: from a knee at 0.8 the curve `0.8 + d / (1 + c·d)` (`d` the value
  above the knee) joins the straight line with its slope and brings the frame's
  brightest (the scene tone stage's 128-pixel maximum, at the as-shot white balance,
  after Exposure) to 1; above it values rise slowly on to white. A frame with nothing
  above white has no shoulder. However far above white the frame reaches, a value at
  0.94 (a chart's white patch, L* 97.8) stays at 0.88 or above (L* 95). The whole
  print curve (toe, lift and shoulder) applies as the white point does, to the
  brightest and darkest channels with the middle one keeping its place: greys stay
  grey and channels keep their order, and a dark colour loses a little chroma as the
  toe lifts it towards the neutral paper black.
- **Above white, neutral white.** Where a colour's brightest channel goes past white,
  it goes towards neutral white too, `1 − 1/x²` of the way at that channel's scene
  value `x` (three quarters a stop above white, all but a sixteenth two stops above),
  as a print's paper is white wherever the film let through more light than its
  white. Film that let next to no light through (a holder's edge, the film past the
  frame) converts to values far above white whose channels differ by the scan's
  noise; each clipped on its own, they turned a chart's border into green, blue and
  magenta speckles, and now render plain white. The roll-off keys on the brightest
  channel before the print curve, so the shoulder can't hide a colour above white.
- **The controls work as on any photo.** Exposure, Contrast, Highlights, Shadows,
  Whites, Blacks, Texture, Clarity, Dehaze, the curves, the mixer, grading and masks
  render as they do for a photo whose sensor white is 1. The shoulder follows the
  frame's highlights as found, as a photo's white point follows its sensor's white,
  so Highlights darkens or lifts them rather than moving the white with them.

Everything that measures the render reads the print: the histogram, the Targeted
Adjustment Tool and Point Color's dropper, Library previews and exports. Basic's Auto
tone is the exception. It measures the positive through its own basis in place of the
scene tone stage (`auto_basis` in `pipeline/pixel.rs`), an exposure ramp that has no
black for a print, so it doesn't see the print curve: no toe, no upper lift, no
shoulder and no neutral-white roll-off. The sliders it sets from that basis are fitted
to photos (see Limits). A camera scan's Contrast pivot is measured on the
positive's scene values, before the scene tone stage, as a raw photo's is; a scanned
TIFF or JPEG keeps a rendered file's pivot, measured through the scene tone and profile
stages, so on it the print. Otherwise a scanned TIFF or JPEG is measured as a RAW is:
its converted light is the conversion's, not the file's, so a rendered file's own
white doesn't apply to it, and Highlights and Shadows work on it as on a RAW scan
(none of a rendered file's adjustments for a white pinned at 1).

On a camera scan of a colour negative of a ColorChecker (Auto, default Basic, the
camera matrix), mean ΔE00 against the chart's reference values went from 15.7 to 6.4
as exported, from 9.9 to 5.8 with the exposure matched on middle grey, and middle grey
from L* 72.7 to 53.2 (reference 50.7); the grey row, from white to black, renders at
L* 95.4, 85.2, 71.3, 53.2, 34.5 and 0.9 (reference 96.4, 81.7, 66.5, 50.7, 36.2 and
20.7). RAWmakase Color's look adds 0.8 to the mean, half of it its table and half its
curve. The black stays crushed: a chart's black patch lies just above the frame's thin
end, which Auto takes as the black point (see Limits). Measured again on the same scan
for the print's toe, the mean ΔE00 as exported went from 6.39 to 6.20 and the black
patch from L* 0.8 to 5.9, the other five greys unchanged; the chart's frame reaches
above 0.85, so its upper tones aren't lifted.

## The profile

Setting **Film** to **Color**, from Off or from B&W, on a photo whose profile is
RAWmakase Color sets the profile to RAWmakase Standard (`Recipe::set_negative_film`). RAWmakase Color is the default look, and its table and
curve are colour enhancement made for digital captures: on a converted negative they
added saturation and part of a cast. Standard is its base, the same profile without
them (`camera_profiles::open::standard_of`): the same matrices and exposure. Only the
profile changes; white balance (gains, Temp and Tint) and the baseline exposure stay
exactly as they were, so Sync and Auto Sync carry no white balance from the step. On
the ColorChecker scan, a new conversion (Color, Auto, default Basic) measures a mean
ΔE00 of 6.39, 5.81 and 5.56 (as exported, with the exposure matched, and with the
exposure and grey matched) where it measured 7.23, 6.41 and 6.24 with RAWmakase
Color, the colour patches gaining most (7.67 to 6.71); on camera scans of scenes it
takes away much of the look's extra saturation.

- **Any other profile stays.** A DCP, Adobe's profiles, a creative look or `.cube`,
  Embedded (a scanned TIFF or JPEG) and Camera Matrix are a choice, made for the
  photo or by the default profile setting, and are kept as they are. A DCP keeps its
  tables. (RAWmakase Color has no Amount; should an edit hold it at another Amount,
  that is a choice too.)
- **Only turning a colour conversion on changes it.** RAWmakase Color chosen again
  afterwards stays: Auto, the film base picker, B&W, Off and Reset Negative leave the
  profile alone. Going from B&W back to Color turns a colour conversion on again, and
  sets Standard again.
- **B&W doesn't change it.** A B&W conversion renders grey either way: the look's
  table leaves greys as they are, and its mild contrast curve moves tones by 1% on
  average (2% at most).
- **Off and Reset Negative keep it.** The profile is Basic's: turning the conversion
  off or resetting the panel leaves the profile it has, Standard included. Choose
  RAWmakase Color again in Basic for a positive.
- **Presets, Paste and Sync carry the profile their source has**, as for any photo:
  a conversion synced from a frame set to Standard brings Standard where Treatment &
  Profile is synced too, and Auto Sync carries the step's profile with Treatment &
  Profile among its groups. Nothing else changes a profile on the photos they reach.
  Where Paste or Sync brings RAWmakase Standard to a raw with RAWmakase Color, it
  only takes the look off: the photo takes its own Color's Standard. To a raw
  already on RAWmakase Standard (a frame converted before), it changes nothing of its
  profile: the photo keeps its own Standard. Either way the photo keeps its white
  balance and baseline exposure exactly (unless White Balance or Process Version is
  synced too, which bring theirs). A preset names its profile as
  Lightroom's do and chooses it as Lightroom does.

The profile is the edit's own setting, so nothing new is saved: an edit made before
keeps its profile and renders as it did.

## The film base and Auto

**The film base sets the black point and nothing else.** Picking it moves the black
point to the base. Each channel keeps its contrast, and its `dmax` is set where that
contrast keeps the frame's middle grey (Auto's: 0.18 before the camera's baseline
exposure) where the frame's levels put it, so a grey there renders as it did, in every
channel. Picking the base before Auto or after it gives the same conversion. A
scene's darkest shadows are usually a little denser than the base (the film's fog,
the lens's flare), so with the base picked they render a little above black, and in
colour a little differently per channel where the layers' fog differs: a softer print
than Auto's, whose black point is the frame's thinnest film. **Clear film base** (the
× beside "Picked") puts the black point back at the frame's thin end and gives back
the levels the base was picked on, when it is cleared on the photo it was picked on.
Clearing works from the photo's own middle grey, so a conversion pasted from a photo
with a different baseline exposure clears to the levels that keep its middle grey on
this photo, not to the other photo's thin end. A base picked in 0.10.0 denser than
the frame, whose white sits at or below the base, clears to the levels that render
its midtones as it does.

**Auto sets the brightness from the frame's range.** It samples a reduced copy of the
scan inside the crop, leaving out 5% at each side and any clipped sample, and measures
on blocks of 4 × 4 samples, each the median density of its samples, so dust, specks
and isolated speculars don't count:

- The thin end is the 0.5th percentile of the blocks, in each channel: the black
  point, unless a base is picked. The dense end, the frame's white, is the 99.5th
  percentile; a colour negative's is its densest near-neutral tones where it has them
  (else the dense percentile), so greys render grey and a coloured highlight, denser
  in one layer than any white, isn't taken for a cast or for the white. A neutral
  denser than the percentiles (a small neutral specular) gives the white's colour
  only: it is brought back to the percentiles' level. A neutral so near the thin end
  that a channel's range would fall below the narrowest Auto levels is passed over
  for the percentiles. Both ends leave out blocks with an unlit sample (at most
  2<sup>−8</sup> of the sensor's white), so a sliver of the film holder doesn't
  become the white; a scene's own film that dense (a sky on a dark base) then renders
  above 1.0. A frame of which fewer than a tenth of the blocks let more light through
  (a dark scan, a pinhole in it) is measured from all of them.
- Middle grey (0.18) sits at 0.57 of the frame's range of log exposure, from the black
  point to the white. A normal frame, from a hundredth of its white to its white, puts
  its middle grey there on film with a toe (0.574 on the synthetic film the tests
  use); a ColorChecker's 19% patch sits at 0.54 of its range.
- The frame's texture nudges it: blocks that differ from at least half their
  neighbours by more than 0.05 in density (a third of a stop of the scene), metered as
  the mean of the 5th to 95th percentiles of their scene exposure's logarithm. Middle
  grey moves a fifth of the way toward that, and a tenth of the range at most (under a
  stop on a normal frame). Texture is often mostly dark edges (a chart's black frame,
  a carousel's shadows, a lava field), which pulled all the way would overexpose the
  rest by a stop or two. If fewer than a tenth of the blocks qualify, every block is
  metered.
- Middle grey is placed so that it renders at middle grey once the camera's baseline
  exposure is applied. The baseline applies after the conversion, as to any photo from
  that camera (+0.5 EV for some Nikons, more with a Canon's Highlight Tone Priority),
  but it belongs to the sensor's response to a scene, not to film on a light, so Auto
  leaves it out. A 19% grey then renders where a positive photo's metered grey does at
  default settings.
- Flat sky within the frame's range, the rebate and plain backgrounds don't move the
  brightness. A sky brighter than everything else is the frame's white, so the
  midtones darken (about a stop for a sky two stops over the rest) and the sky lands
  above 1.0, where the white point and Highlights handle it.
- Contrast follows the film: density is turned into scene exposure through the film
  gamma, with no stretching to fill the range.

Apart from the inset, Auto measures everything inside the crop: a sliver of the film
holder left in it recorded no light, and Auto can't tell it reliably from a scene's
own dense areas (a sky along an edge, or dense film over a dark base), so only its
ends leave unlit film out. A holder in the crop still raises the white the highlights
roll off to. When Auto
sees an unlit strip along the crop's edge (samples at most 2<sup>−8</sup> of the
sensor's white, where camera scans record 0.0005 to 0.002 of it inside a holder,
running along at least 40% of an edge), the panel says so under Levels: crop the holder
out and press Auto again. The note goes when the crop, the geometry or lens framing
(Straighten, Rotation, Flip, Transform, Upright, lens corrections, or switching the
Lens Corrections or Transform panel) or the conversion changes (another film base, a
paste, Off, or undoing that Auto, which redo doesn't bring back), when Auto runs again
without finding one, and with the photo; it is not part of the edit. On a dark scan it
can show for dense film where there is no holder; the levels are the same either way.
Auto refuses a blank or flat frame.

## Where it applies

- Camera scans (RAWs), scanner DNGs (one-channel linear DNGs among them, which open
  as monochrome) and rendered files (TIFF, JPEG and the other formats Develop opens).
  A rendered file's decoded values are its pseudo-scene (`develop::rendered`), so the
  conversion reads the file's own linear values from it: Camera Raw's default
  rendering of the pseudo-scene (`rendered::rendered_from_scene`), applied before the
  conversion. Both render on the GPU as on the CPU; for a rendered file the GPU port
  reads that rendering's white curve and tone curve from tables
  (`rendered::gpu_tables`).
- **Scanner TIFFs** convert from the light their samples hold. A scanner's TIFF with
  an ICC profile is converted through it, and one without is taken as sRGB, as any
  rendered file is. SilverFast's HDR and HDRi scans are raw scanner RGB with no
  profile, and say so in their XMP (in SilverFast's `LSI/` namespace, `HDRScan` Yes
  and `Gamma` 1): a 16-bit RGB TIFF that SilverFast wrote (its `Software` tag) with
  that declaration, and no ICC profile tag at all (even one whose bytes don't read),
  decodes as linear light in sRGB's primaries
  (`raster::linear_scan`), not through sRGB's curve. That curve stretched the scan's
  densities differently in each channel, which Auto can't take back: on a scan of a
  bus, the midtone greys came out cyan-blue and the sky a spike of blue. Only the
  file's own facts count, in the packet's top-level `rdf:RDF`; the snapshot of scan
  settings SilverFast embeds (`OriginalScanFrame`) contradicts them and is never
  read. A `Software` or XMP tag larger than SilverFast writes (1 KB, 1 MiB) is
  refused by its size before it is read. An HDRi file's infrared
  page is read for [Infrared Dust Removal](retouching.md#infrared-dust-removal),
  which heals the scan before it is converted, and never touches the colour: the RGB
  decodes sample for sample as without it, and the conversion's Auto measures the
  scan as decoded, so turning the removal on or off moves no saved levels. Turning
  the conversion off leaves the removal as it is. A fourth sample is ignored. The scanner's own primaries are
  unknown, so sRGB's are assumed: colours can still differ from SilverFast's own
  positive. Every other TIFF, 8-bit scans and greyscale ones included, decodes as
  before.
- Native JSON presets carry it with the rest of the recipe. One saved from a rendered
  scan keeps its conversion in this release's decode of that scan, marked as such
  (`NegativeConversion::resolved`), so it applies to a SilverFast linear scan as it
  is. A native preset that doesn't say (one saved before linear scans decoded as
  linear light, or on a RAW) isn't applied to a linear scan's conversion: its levels
  could be an ordinary scan's or an earlier release's of a linear scan, and either
  guess renders some such presets far too bright or almost black, so the scan keeps
  its own conversion and Develop says so. On any other photo it applies as before.
  XMP doesn't carry the conversion: Lightroom has
  no such setting, so exports' XMP, XMP presets and New Develop Preset leave it out,
  and applying an XMP preset keeps the photo's conversion as it was.
- Between a RAW and a rendered file, Paste and Sync keep the target's conversion, even
  an equal one: the base is in decoded values, which the two don't share.
- Between rendered files, Paste, Sync and Auto Sync move a conversion in the light it
  was measured in (`NegativeConversion::transferred`): one an earlier release saved on
  a SilverFast linear scan is carried on that scan first, and one measured on an
  ordinary TIFF reaches a linear scan as it is, marked as of its current decode, not
  taken for an earlier release's levels and carried again.

## Limits

- **No crosstalk correction.** The dye layers' crosstalk isn't undone, so a colour
  negative's saturated colours can come out less saturated or shifted. A correction
  measured per stock, and roll analysis, are later steps.
- **The film gamma (0.6) is provisional**, chosen to look natural on real camera
  scans, not fitted per stock.
- **The darkest tones render near the paper black.** Auto's black point is the
  frame's thinnest film, and a scene's darkest object (a chart's black patch, L* 20.7)
  is barely denser: it renders near the paper black (L* 5.9). A black point that keeps
  a scene's darkest reflectance is a later step; Blacks and Shadows lift it.
- **The profile's look applies to the print, its tone curve doesn't.** The look the
  Profile menu shows applies as chosen. Only RAWmakase Color is set aside for a colour
  conversion ([The profile](#the-profile)); a photo that starts with Adobe Color, from
  the default profile setting, keeps it, as RAWmakase can't tell it from a look picked
  for the photo. A DCP's own tone curve is left out, but a look's curve (Adobe Color's,
  a creative look's) still applies, though it was made for levels after a tone curve;
  a look whose character lives in a DCP's tone curve loses it. RAWmakase Standard gives
  the most neutral print.
- **Basic's Auto is fitted to photos, not prints.** It measures the positive without
  the print curve (its basis leaves out the toe, the upper lift, the shoulder and the
  neutral-white roll-off), and the sliders it sets were fitted to photos rendered
  through a tone curve that lifts the upper tones again: on converted negatives it sets Highlights about −60 to −80 and
  Shadows about +45 to +50, which leaves a print's highlights flat and grey (a B&W
  camera scan's 99th-percentile lightness went from L* 89 to 81). On an uncropped
  frame whose unlit border is in it, its Shadows can wash the frame out. Use the
  Negative panel's Auto and Basic by hand for now.
- **A flat frame starts dim in the highlights.** On a short-range, flat or overcast
  scan the frame's brightest parts land around 0.67 to 0.70 linear (about L* 86). The
  print's upper lift brings them towards 0.85, but only when nothing in the crop (a
  speck, a holder's edge) is brighter, and it is capped; raise Exposure, Whites or
  Contrast for the rest. The lift is validated on a synthetic flat frame only: no
  real scan tested so far triggered it.
- **A very thin, flat negative comes out contrasty.** Its black point (the thin end)
  sits close below its midtones, and a black point is a subtraction: the few tenths of
  a stop between them become the whole range from black to middle grey. Picking the
  base, which lies further below, softens it, as do Contrast and Blacks.
- **Auto's brightness follows the frame's range.** A frame with no white in it (a
  low-key scene) or one whose white is a bright sky renders as if its densest film
  were the scene's white, nudged only a little by its texture; finish with Exposure.
- **What runs before the conversion sees the negative:** highlight recovery, noise
  reduction and AI Denoise, Texture, spot removal, lens corrections. They work on the
  scan as it is, which suits them.
- **What still reads the negative:** red eye detection measures the camera values,
  so it measures the negative; Upright, Auto
  Straighten and the brush's Auto Mask find edges in the camera values, which a
  negative keeps where they are; AI Remove sends the model the negative around the
  area, and turns its answer back the same way.
- **An HDR master** doesn't render a conversion, a raw's or an HDR file's. A raw's
  converted positive is a print, which renders in SDR only (what a print renders
  above white isn't designed yet); an HDR file's master (an HDR TIFF, AVIF or
  gain-map JPEG with HDR on) applies Exposure to the file's light before anything
  reads it, so a conversion after it would run Exposure backwards. The master is
  refused by name, as other settings it doesn't render are, and the photo shows its
  SDR rendition, which converts; the Negative panel says so.

## Older releases

The conversion is saved in the edit only when it is on, and needs no new saved
format version. A release that predates it keeps it as a setting it doesn't know and
writes it back unchanged, but renders the scan as the negative it is. Its Copy
Settings choice is saved apart in `session.json` (`copy_negative`), so an older
release reading the session loses at most that checkbox.

The black point and the midtone meter came after 0.10.0, and the conversion keeps
0.10.0's saved fields (`film`, `base`, `dmin`, `dmax`) and adds none: 0.10.0 refuses
a field it doesn't know inside the conversion, and would then not read the photo's
edit at all. The fields keep their meaning where they can:

- **0.10.0's edits in this release.** `dmax` still renders at 1.0 and the range still
  sets the contrast, with a picked base or without. But the black point is new: the
  thin end, or the picked base if one was picked, now renders black, where 0.10.0
  rendered it at a dark grey. And the positive renders as a print, without the
  profile's tone curve and the scene tone stage's default white point and black: the
  midtones are darker (a chart's middle grey from L* 73 to 53) and the highlights less
  compressed. Negative edits made with 0.10.0 therefore look different: darker, with
  deeper shadows and highlights that keep their separation, and Blacks pulled down to
  make up for the missing black point now darkens them further. Set Blacks back
  toward 0, or press Auto again, and raise Exposure or Contrast for a brighter print.
- **0.11.0's converted edits in this release.** They keep every saved field and
  number, and render with the print's toe and, on a dim frame, its upper lift: the
  deepest shadows, which rendered at 0, now render at the paper black, about L* 5,
  and a frame whose brightest is below 0.85 has brighter upper tones. Blacks and the
  curves, which work after the print curve, still reach pure black; Blacks or Shadows
  raised to make up for crushed blacks, or Contrast and Whites raised to brighten a
  flat frame, may now overdo it, so move them back toward 0 where they do.
- **This release's edits in 0.10.0.** 0.10.0 reads, renders and saves the same fields:
  the same edit without its black point (the thin end at a dark grey, as 0.10.0 renders
  its own), rendered as a photo (brighter midtones, through the profile's tone curve),
  and the photo's highlights pinned at 1.0. Nothing is refused or lost.

**SilverFast's linear scans** (see [Where it applies](#where-it-applies)) decoded
through sRGB's curve in earlier releases, and their conversions' base and levels are
in that decode's values: read as they are on the linear decode, they render the frame
almost black.

- **Their conversions saved before this release** are carried into the linear decode
  wherever they are used, in Develop, Library previews and exports alike
  (`NegativeConversion::for_photo`), without changing the saved edit: a picked base is
  the same patch of film, and the black point and the white (`dmin` and `dmax`) the same
  densities of film. The midtones move with the linear decode's shorter density range,
  and the colour is the corrected decode's: on six such scans the frame rendered about
  L* 4 to 6 brighter than before (Auto measured afresh on the linear decode renders
  it about L* 4 to 8 darker than before). Opening such an edit changes nothing and
  leaves nothing to save. Press **Auto** for levels measured on the linear decode, or
  pick the base again: either is one History step, which Undo takes back, and saves
  the conversion in the linear decode.
- **Their conversions measured in this release** are saved with a copy of the
  conversion beside it at the recipe's top level (`negative_linear_scan`), which marks
  them as of the linear decode. 0.10.0 and 0.11.0 read the conversion, keep the copy as
  a setting they don't know and write it back. They decode the scan through sRGB's
  curve, on which these levels render the frame almost white. A conversion those
  releases change (their Auto) no longer matches its copy, and reads here as one of
  theirs, carried as above.

The Library's previews of a converted negative made by an earlier rendering (0.10.0's,
the one before the print, or 0.11.0's print before its toe and upper lift) are made
again: their thumbnails' tag and their Standard and 1:1 previews' identity include the
conversion's rendering, `develop::negatives_rendered`. Other photos keep theirs. A
TIFF's thumbnails and Standard and 1:1 previews are made again once, for the linear
scans: which TIFFs are such scans only the file says, and a preview's freshness is
told without reading it.

Picking the base after Auto in 0.10.0 moved every density but not the levels, so an
edit saved that way rendered stops too dark in 0.10.0, and renders so here too; press
Auto again.
