# Masking

Status: experimental and early. It works, but the local sliders are not measured
against Lightroom yet, and details may change.

The Masking tool (Shift+W) works like Lightroom Classic's Masking panel for the
masks that need no AI model: Brush, Linear Gradient, Radial Gradient, Color Range and
Luminance Range, plus **Entire Image**, which Lightroom doesn't have, and
**Select Subject**, **Select Sky**, **Select Background**, **Select Object** and
**Depth Range**, which run models on this computer (below). People masks are not
implemented yet.

## Select Subject, Sky, Background and Objects

Four tiles above the Create row (Subject, Sky, Background and Object; also in each
mask's Add, Subtract and Intersect menus) make a mask from the photo, with models
running on this computer. Subject, Sky and Background take one click. The result is one named mask and one History step with
neutral sliders, its overlay shown until the first adjustment.

- **Subject** is the people and animals in the photo (as many as there are, up to
  eight). A panoptic model (DETR, trained on COCO) finds each one; Segment Anything 2 is
  then asked for each with its box, points inside it and points on the others, the
  drawing that agrees best with what DETR found is kept, and the edge is moved onto the
  photo's own (no halo under a local adjustment). It
  knows nothing else: for a sign, a car or a rocket it says "No person or animal found"
  and offers **Click the subject…**.
- **Sky** is where a scene-parsing model (UperNet with ConvNeXt, trained on ADE20K) says
  the sky is, pixel by pixel, with the edge moved onto the photo's own. Where the
  same model sees a tree crown, leafy or bare, the photo's colors find the sky between
  its branches and twigs, and the large sky behind them; where it is sure of a fence,
  railing or bridge truss, they find the small gaps between the struts. Everywhere else
  (buildings, land, open sky and its clouds, and whatever it cannot name) the model's
  answer stands. Over and beside water neither applies, so a lake reflecting
  the sky or the water between reeds is left out by the model and not by its colors.
  Under a night sky neither applies either: the sky is as dark as the trees and water
  below it, and the colors cannot tell them apart.
  The colors ease in and out over tens of pixels where the kinds meet, so there is no
  seam. "No sky found" when less than 1% of the frame is sky.
- **Background** is the subject inverted as a component, so adding a brush to it still
  adds coverage.
- **Object** is whatever you point at, picked on the photo with Subject's models
  (Segment Anything 2 alone, so it shares their download). Like a gradient, the tile
  waits for the photo; while an Object component is selected, the photo picks it:
  - a **click** or a **dragged box** selects a part, replacing what was selected;
  - **Shift-click** or **Shift-drag** adds another part, so a row of windows is one
    Object;
  - **Alt-click** or **Alt-drag** deselects: what the model finds there is taken out,
    so a sleeve comes off a shirt, or one cow out of a herd. The component's
    **Select | Deselect** switch makes every click and box deselect, as the brush's
    Paint | Erase does, and Alt switches for the moment, as it does on the brush.
    What is left of an outline the model drew slightly differently the second time
    (under a tenth of what it was) goes with it.
  - A floating pill beneath the picked part lets you switch between the model's
    scopes (tightest to broadest) and open **Refine Edge** for that pick:
    **Soft** (the default; local color-line matting that preserves fractional
    coverage for hair, fur, feathers and soft transitions) or **Crisp**
    (color-guided edge snapping), plus **Expand / Contract** and **Feather Edge**.

  There is no mode to enter or leave: selecting another mask or component, or another
  tool, ends picking, and Escape stops a tile still waiting for its first part. The
  parts make one component, as the people Subject finds do, and each is a History step
  ("Select Object"). Undo and Redo take parts out and put them back. Selecting an
  Object again splits it into its separate patches, each a part with its own box, so
  three cows picked together are three parts again. From a mask's Add, Subtract or Intersect menu the parts make one
  component combined that way, and Background's are inverted together.
- **Subject**, **Sky** and **Background** are automatic. To fix one, add or subtract
  an Object from its mask's menu: Subtract › Object, then a click on what should not
  be there. When no person or animal is found, the card offers **Select Object**
  instead, inverted for Background.
- **Regenerate** on a selected automatic component finds it again, replacing only that
  component's raster. Clean up further with ordinary Add or Subtract brush components.

Setting up: the first use shows a card in place of the tiles with the steps that are
left, in order, with the finished ones ticked: download the models.

- **On this computer.** The models are downloaded on request, each feature's when it is
  first used: Subject and Background share Segment Anything 2.1 Hiera small (four files,
  184 MB) and DETR panoptic (87 MB); Sky has UperNet (one file, 243 MB). Each file is
  checked against a pinned SHA-256; nothing downloads at startup, on opening a
  catalog or the drawer, or at an update. They run on the CPU through ONNX Runtime, which
  ships with every package, Arch included (beside the executable, or in
  `/usr/lib/rawmakase` on Linux; `make install` from source does not install it, so put
  `libonnxruntime` in the data folder's `runtime/` or name it in `RAWMAKASE_ORT_LIB`). No photo leaves the
  computer. **Remove selection model** and **Remove sky model** delete them; saved masks keep
  working without them or the runtime. The first selection on a photo takes a few seconds;
  Subject, Background and clicks on the same photo after that are quick, and so is Sky
  again. Sky is the slower one: on the 8-core AMD Ryzen 7 5800X3D it was measured on, the
  model and the edge took 4.4 seconds a photo on average over 138 photos (median 4.6 s,
  at most 6.0 s), the photo's render not included; where a tree crown or a lattice calls
  for the colors' edge, that is about 0.6 s of it. On Apple Silicon Macs with macOS 15 or
  later, Sky's network runs on the GPU instead, from a half-precision Core ML form of the
  same model ([below](#select-sky-on-apples-gpu)): on an M4 Pro, 0.5 s a photo against
  3.3 s on its CPU (median over 12 photos).
- **Catalog only.** The result is a raster stored in the catalog, so it needs a catalog
  photo. Every catalog keeps rasters: one of an earlier format is upgraded when it opens
  (see [catalogs](catalogs.md)).
- **What the models see:** the photo at the camera's default crop with the camera
  rendering (no tone, color, profile or geometry edits; spots and red eye included),
  about 1280 pixels on the long side—or, for a small dragged box or a click while
  zoomed in, a crop around that region rendered from the full-resolution photo so
  fine details (like buttons, earrings or lips) are not lost to downscaling. Sliders and crop edits during
  or after selecting do not matter; changing spots or red eye meanwhile discards the
  result, as does any change to the masks' structure (adding, removing, Undo).
- **Not copied:** masks made from a selection belong to their photo. Copy, Paste and
  Sync leave them out (and say so), and presets cannot hold them.
- **Limits:** one 4096-pixel, 8-bit raster per selection. A raster nothing names
  any more (not the edit, its History, a snapshot or a virtual copy) is deleted one
  to two weeks later, as the catalog opens
  ([catalogs](catalogs.md#unused-masks-and-patches)). Grow/shrink and feather are
  not implemented. Fine hair is as sharp as the 256-pixel mask and the edge refinement
  make it, not a matting model's. Subject is limited to what DETR was trained to name (people and animals); clicks
  cover the rest. Sky is as sharp as the model's answer and the edge
  refinement make it: thin wires are not separated from the sky; dark rock or ceilings
  can be taken for a night sky, a sea lost in haze for sky, and a thin blown-out gap of
  sky can be missed. Near a crown or a lattice, a pale fence, a wet rail in fog or the
  lower part of a trunk can take some of the sky's coverage.


### Select Sky on Apple's GPU

ONNX Runtime's CoreML provider can't run Sky's network on the GPU (it fails to build it
there, and splits it into pieces that run no faster than the CPU), so on Apple Silicon
with macOS 15 or later the AI masks extension runs a Core ML form of it directly
(`rawmakase_selection::core_ml`, through `rawmakase_inference::core_ml`). Nothing more is
downloaded: the repository holds the program, which has no weights
(`crates/rawmakase-selection/models/core-ml`, written by
`scripts/models/convert_sky_coreml.py`), and the extension makes the weights from the
installed `upernet-convnext-base-sky-fp16.onnx` the first time Sky runs. Every weight is one
of that file's tensors in half precision, as it is or transposed; the result is checked by
SHA-256. It is compiled for the Mac once and kept in a `core-ml` folder inside the sky
model's; removing the sky model removes it.

- **One function per input size.** Core ML can't take the network at a size known only
  when it runs, so the program has one for each of the sizes Select Sky feeds 3:2, 4:3,
  16:9 and square photos (the long edge at 1024 px, the short one with a pixel either side),
  sharing one copy of the weights. A photo of another shape, a panorama for one, is selected
  on the CPU as before.
- **Fallbacks.** A model that can't be made or a Core ML error lets go of the converted
  model until the sky model is loaded again: that photo and the later ones are selected on the
  CPU. A load that outlasts a minute does the same until the extension's program restarts
  (with the app), since the next would likely hang too. Older macOS and Intel Macs use the
  CPU.
- **Same result.** On the conversion's check (macOS's desktop pictures) the sky's
  probabilities stay within 0.017 of the CPU's, 0.002 on average. On 42 photos with sky, the
  masks agree with the CPU's at IoU 0.9998 (median), 0.991 at worst. A raster records the
  same model as on the CPU, as it does when the remote worker answers with CUDA or CoreML.
- **Measured** on an M4 Pro, 12 photos at the 1280 px the app renders for a selection: the
  whole selection (network and edge) 0.50 s median (0.28–0.60 s) against 3.32 s
  (3.00–3.69 s) on the CPU. The first selection after Sky is installed takes about 4 s,
  making and compiling the model; the first after the app starts, about 0.7 s.

## Using it

- **The drawer**, top to bottom: **New Mask** tiles when the photo has no masks
  yet; once masks exist, a pinned top section holding the list of masks
  (scrolling on its own once it grows tall), the compact **New mask** menu and
  **Overlay** switch beneath the list, and a collapsible tool settings card for
  the selected part, above an independently scrolling pane of the selected
  mask's adjustment sliders. When the drawer is too short to leave room for the
  sliders, it unpins and scrolls as one column. **Done** closes Masking.
- **Create:** the New Mask tiles, or **K** (Brush), **M** (Linear Gradient),
  **Shift+M** (Radial Gradient), **Shift+J** (Color Range); what a waiting tool
  wants is said, briefly, under the tiles when empty or beside Overlay once masks
  exist (in full on hover). Gradients are drawn by
  dragging on the photo. Color Range samples the color you click, or the colors in a
  box you drag over an object; with a Color Range selected, a click or box picks
  again, and with **Shift** adds a sample, up to five, as in Lightroom (a sixth is
  refused, keeping the five). Luminance
  Range starts at the brightest half and has Range and Falloff sliders; click a
  tone to select tones like it, or drag a box to select the tones in it.
- **Depth Range** selects by distance, on a slider from Near to Far with a falloff
  on each side. A model that runs on this computer (Depth Anything V2 Small, a
  download of about 99 MB) estimates the photo's depth, so the camera needs to
  record none. With the Depth Range selected, click the photo to select depths near
  that point's, or drag a box to set the range to the depths inside it (the 5th to
  95th percentile of a grid of samples). Either selects everything at those distances, also outside the
  box. **Show Depth Map** draws the estimate over the photo, near bright and far
  dark. The part's **⋯** menu has **Regenerate depth map**.
- **Entire Image** covers the whole photo, at once and with nothing to set. Its
  adjustments add to the global sliders instead of changing them, so a look or a
  second grade can have its own name, eye and Amount, and go to other photos by
  itself (Sync and Copy with only that mask, or a preset). It combines like any
  other part: start from it and **Subtract** a subject or a gradient for
  "everything except". It has no key by default (`mask:new_entire_image`), no pin
  and no settings card; clicks on the photo zoom and pan while it is selected.
- **Mask list:** opens with the first mask selected when the photo already has
  masks. Click to select, click the selected mask again to select none (a clear
  view of the photo without leaving Masking), double-click to rename, the eye
  hides a mask's effect. The selected mask expands inline with its parts
  (components) connected below its chevron by a tree rail, each showing how it combines (`+`,
  `−`, `∩`) and its own **⋯** menu to invert or delete it, followed by the
  **Add**, **Subtract** and **Intersect** menus; the mask's **⋯** menu renames,
  duplicates, inverts, resets edits on, or deletes it. Closed mask rows show their primary part's
  kind icon (and part count when a mask has more than one) in place of a
  chevron, switching to a chevron once opened so the icon is not repeated above
  its parts. A shape waiting to be added
  to a mask is dropped when another mask, or none, is selected.
- The **Float Masks** icon moves the list onto the photo once the photo has a
  mask. Drag the dotted grip in the palette header to move it, or use the
  **Dock Masks** icon to return the list to the drawer. RAWmakase remembers
  your choice between launches. The list docks automatically when the photo
  area is too small. On photos with no masks, the creation tools stay in the
  drawer.
- **Part settings and adjustments:** when the selected part has settings
  of its own (a brush, radial gradient's feather, color or luminance range, or
  an AI selection's Regenerate / Refine), they appear in a collapsible card
  pinned in the right drawer; click its header to collapse or re-expand it. A
  Linear Gradient or Entire Image has no settings of its own, so no card is
  shown. Below the
  divider, **Amount** and the local adjustment sliders scroll independently and
  keep their scroll position when switching masks.
- **Brush:** **Paint** or **Erase**; drag to paint, and hold **Option/Alt** to
  erase while painting. There are two painting brushes, **A** and **B**, each
  keeping its own Size, Feather, Flow and Density (say a large soft one and a small
  hard one; **/** switches), and Erase keeps its own; Paint goes back to the one
  last painted with. **Auto Mask** keeps the brush to colors like the one under
  its centre. **[ ]** or the mouse wheel over the photo sizes the brush (with
  **Option/Alt**, the Erase brush); **Shift+[ ]** or Shift-scroll sets its feather.
- **Gradients**, as in Lightroom: drag a linear gradient's pin, or anywhere
  between its outer lines, to move it, either outer line across it to widen or
  narrow that side, and its middle line to turn it. Drag a radial gradient's
  centre, or anywhere inside it, to move it; each square handle on its edge
  sizes that axis about the centre, the round handles on the inner ellipse set
  where the feather starts (as the Feather slider does), and a drag just outside
  the edge turns it. The pointer shows each: a two-way arrow along what a handle
  sizes, a curved one where a drag turns. Hold **Shift** while drawing for a
  linear gradient straight across or down the photo, or a radial one that is a
  circle.
- **The red overlay** shows a mask only while nothing else tells where it is. An
  Entire Image or a single gradient never turns it on by itself: the one is
  everywhere, the other has its outline on the photo. Any other mask (a brush, a
  range, a selection, or several parts together) shows in red until its first
  adjustment, so the effect isn't covered, and again once its edits are reset.
  **Add**, **Subtract** and **Intersect** bring it back to any mask, from the click
  on the kind of part until the next adjustment, as does a command that adds a part.
  Giving the part up (Escape), or any Undo, Redo or click in History, ends that.
  Hovering a mask's row or pin previews its overlay at any time; hovering the row
  of one of its parts previews what that part covers by itself, before it is
  added, subtracted or intersected.
- **O** or the **Overlay** switch turns the selected mask's overlay on or off
  whatever the rule says. The choice lasts through painting, erasing and
  adjusting until another mask is selected or this one is given another part. The switch shows what is on the
  photo, and is dimmed with no mask selected. An overlay turned on still hides
  while you hold or drag one of the mask's adjustment sliders, drag a point on its
  curve (or its Input/Output fields), or hold Slider Keys to move a slider, and
  returns when you let go.
- Adjustments sit under **Amount** in seven collapsible subsections—**Tone**
  (Exposure, Contrast, Highlights, Shadows, Whites, Blacks), **Color** (Temp,
  Tint, Hue, Saturation, Color Hue, Color Sat), **Point Color** (the mask's own
  swatches; collapsed by default without any), **Color Grading** (Shadows,
  Midtones, Highlights and Global wheels with Luminance, Blending and Balance;
  collapsed by default when unedited), **Curve** (RGB, Red, Green and Blue point
  curves, the Point Curve preset menu, and Refine Saturation; collapsed by
  default on uncurved masks and expanded automatically when edited),
  **Presence** (Texture, Clarity, Dehaze, Grain), and **Detail** (Sharpness, Noise)—
  following Develop's Solo Mode, with an active indicator and per-group Reset on
  modified headers. History names them like "Mask 2: Exposure", "Mask 2: Shadow
  Hue & Saturation", "Mask 2: Curve", "Mask 2: Refine Saturation", or "Mask 2:
  Reset Curve".
- **Point Color** works as the Color Mixer's tab does ([color
  mixer](color-mixer.md#point-color)), on the mask only: its dropper adds a swatch
  of the color clicked in the photo, up to eight to a mask, with Masking left open.
  The color is taken as the swatch will see it, after the photo's own Point Color and
  that of the masks before it. Visualize Range grays out everything the selected
  swatch doesn't select, the photo outside the mask included, and hides the
  mask's overlay. In black & white, Point Color has no effect and is off.
- **Grain** adds to the photo's Grain Amount inside the mask, or below zero takes
  some of it away. Size and Roughness are the photo's, in Effects.
- On a color RAW photo, **White Balance** above Temp and Tint chooses what they mean. With
  **Relative**, as in Lightroom, they shift the photo's white balance. With
  **Kelvin**, the mask has a white balance of its own, whatever the photo's is:
  useful where two lights meet, such as a window and a lamp. Switching starts
  from the mask's present look, or the nearest relative values on the way back.
  Under an Amount of 100 the two fade a little differently. The eyedropper beside
  it sets the mask to Kelvin from a click on something neutral and leaves Masking
  open; **Escape** puts it away. A Kelvin mask pasted to a JPEG or monochrome photo
  has no effect there, and White Balance can make it Relative again.
- Clicks that no mask shape needs still zoom and pan; hold **Space** to pan while
  painting.

## How it renders

- Masks are stored as parameters beside the recipe, like spots (see
  [retouching](retouching.md)), in image space, so they follow crop, straighten, Transform and lens
  corrections. Components combine in order: Add takes the larger weight, Subtract
  removes (not below zero), Intersect takes the smaller; each component and the
  whole mask can be inverted. When a component is added to an inverted mask, the
  inversion is folded into the existing parts first (directly onto a single part,
  by De Morgan's law for Add/Intersect chains, or as a mid-stack inversion
  boundary—saved as schema 17—when a Subtract or partial-opacity part precedes
  it) so the new part acts on the visible inverted mask.
- For every rendered pixel the weight of each mask is evaluated at its image
  position: gradients analytically, brushes from an image-space raster (at least four
  pixels per brush radius, up to 2048 on the long side, cached by the strokes), and
  Entire Image is full coverage at every position, and
  ranges from the pixel's developed color without local adjustments (Oklab
  chromaticity for Color Range, Oklab lightness for Luminance Range).
- A recipe with an Entire Image part is saved as schema 25, so releases before it
  refuse the edit rather than fail on the mask; a catalog keeps catalog version 7,
  as with a box sample below. XMP has no such mask: a sidecar holds a luminance
  range over every tone (`LumRange` 0 0 1 1), which covers the same pixels in
  Lightroom, marked `rawmakase:EntireImage`. Read back, a marked range that still
  covers every tone is Entire Image; narrowed in Lightroom, or with the mark
  dropped, it is a Luminance Range.
- A box's Color Range sample is one sample, as in Lightroom: the box's main
  colors, up to four, each selecting as a click on it would with Refine. They
  are found by k-means over the box's pixels in the space Color Range compares
  colors in (from a rendering 768 pixels on its long edge of the photo reduced to
  twice that, kept for the photo's next box; on a 6 MP decode about 0.15 s, close
  to a click's sample). A color with less than 15% of the box is left out as
  background the box took in beside its object. A box's Luminance Range runs
  from the 5th to the 95th percentile of its
  lightness. A recipe with a box sample is saved as schema 16, so releases
  before it refuse the edit rather than drop the area; a catalog keeps catalog
  version 7, whose earlier readers fail to read such a mask and leave its rows
  as stored, as with AI Remove spots ([retouching](retouching.md)).
- A pixel's adjustment is the sum over its masks of weight × Amount × sliders, run
  through the normal pipeline at the point each global control acts:
  - Exposure scales the scene values together with the global Exposure, Color tints
    them.
  - Highlights, Shadows, Dehaze and Clarity run in the scene tone stage with the
    global sliders, at the pixel's summed slider values, and Contrast with the
    global Contrast after the profile curve: a mask covering the whole photo renders
    like the global slider, as in Camera Raw. A mask's Whites is Camera Raw's
    separate scene-tone curve applied after the global curves
    ([scene-tone-stage.md](scene-tone-stage.md#masks)).
  - **Blacks** runs in the color stage, after the profile tone curve, Contrast,
    global tone curves, Color Mixer, Black & White gray conversion and a look's RGB
    table, and before global Color Grading and per-mask Point Curves / Color Grading
    (`masks::local::blacks_sdr` / `blacks_hdr`). Measured against Camera Raw 19.0.1,
    it applies a per-channel affine transform anchored at white (`1 + k(s)(f(x) − 1)`)
    in sRGB-encoded ProPhoto RGB (SDR) or `(sqrt(x + 1/256) − 1/16) / (sqrt(257/256) − 1/16)`
    ProPhoto RGB (HDR), with overlapping masks summed before `k(s)` and `k(−s) = 1 / k(+s)`.
  - Temp and Tint scale the camera channels by the white balance change of a
    ±50 mired or ±50 tint shift at ±100.
  - A mask can instead have a light of its own (`LocalAdjust::white_balance`, a
    Temperature in kelvin and a Tint; RAW photos only). The
    masked area's camera stage then runs at that white balance: channel gains, camera
    matrix and HueSatMap blend, as the photo's would (`masks::light`). Changing the
    photo's white balance leaves that stage's result as it is where the mask is full;
    Shadows, Highlights and Clarity still read maps measured at the photo's. Where such
    masks overlap they share the pixel by weight rather than add up, and Amount past 100
    goes no further than the light. Relative Temp and Tint of other masks apply on top.
    Lightroom has only relative values: XMP holds the nearest (clamped to ±100) in
    `crs:LocalTemperature` and `crs:LocalTint`, and the light in
    `rawmakase:LocalWhiteBalance`, which is ignored once those two were changed
    elsewhere.
  - Texture and Clarity scale the samples by the local-contrast detail the global
    sliders use.
  - Hue rotates (capping each mask's `mask_weight * amount` at `1.0`, matching Camera
    Raw) and Saturation scales
    Oklab chroma before toning in SDR. In HDR masters, Mask Saturation (at any Amount
    and with overlapping masks) and Mask Hue (at any Amount and with overlapping masks)
    use Camera Raw 19.0.1's linear ProPhoto PV2012 HSV/HSL and `sqrt(Rec. 2020)`
    Rodrigues operators right after `ProfileLookTable` and before `ProfileToneCurve`
    ([HDR masks](hdr.md#masks)).
  - **Point curves and Color Grading** run together in one sequential per-mask
    pass in mask-list order (`0 → n − 1`) in linear ProPhoto RGB, immediately
    after global Color Grading and a look's split toning (and after Black &
    White conversion, so either a local channel curve or local Color Grading
    tints a B&W photo; before SDR rendition and output encoding). Measured
    against Camera Raw 19.0.1 on `synthetic-d65.dng`:
    - Within each mask, **Point Curves** (`crs:MainCurve`, `crs:RedCurve`,
      `crs:GreenCurve`, `crs:BlueCurve`, SDR/identity `crs:Extended*Curve`, and
      `crs:LocalCurveRefineSaturation`) run first, and **Color Grading** runs
      second on the curved result (`0.000000` MAE against a mask carrying both
      in Camera Raw 19.0.1, in both color and B&W).
    - Each mask evaluates `MainCurve` first via PV2012's C1-smooth hue-preserving
      secant and Photoshop-luma Refine Saturation (`0.000000` MAE), then
      `RedCurve`/`GreenCurve`/`BlueCurve`, in sRGB-encoded ProPhoto RGB clamped
      to `[0, 1]^3`, decoded back to linear ProPhoto RGB. Mask `Amount` scales
      each curve before evaluation: linearly toward the identity on the 1D LUT
      for `Amount ∈ [0, 1]` (`0.000024` MAE), and for `Amount ∈ (1, 2]` via
      `ToneCurve::scale_for_mask` (forming `g = scale(a − 1)` on the `[0, 255]`
      integer grid, keeping 2-point `[0, 1]` black-anchored lines as 2-point
      lines, and resampling `g(f(x))` at 16 evenly spaced integer-rounded knots
      into a natural cubic spline; this reproduces Camera Raw 19.0.1 in both SDR
      and HDR for curves ending at white, whereas curves ending left of white
      hold their last value before resampling in SDR rather than extrapolating
      as Camera Raw does, and remain refused above Amount 100% in HDR).
    - Mask Color Grading then applies the mask's per-channel ProPhoto RGB gain
      curves, with `CorrectionAmount` blending or extrapolating gains linearly
      (clamped at zero before the mask weight blend), independent of the global
      Color Grading panel switch.
    - Spatial mask weight `w ∈ [0, 1]` blends each mask's combined curve+grade
      output once back into the pixel's unclipped linear ProPhoto color
      (`pro + (out - pro) * w`), so uncovered (`w = 0`) pixels are returned
      untouched without matrix round-trip drift.
    - Recipes with mask Color Grading save as schema 20; recipes with
      non-default mask curves or local Refine Saturation save as schema 21.
      Mask Color Grading renders in HDR masters across Amount 0–200%; mask Point
      Tone Curves render across Amount 0–200% for `[0, 1]` curves (curves ending
      left of white render up to Amount 100%; [HDR masks](hdr.md#masks)).
  - Mask Point Color runs in the color stage, right after the photo's own Point
    Color and before black & white, a look's table, Color Grading and every mask's
    curves. Each mask's swatches run in mask order on the result of the one before
    (`PointColors::for_mask`); `CorrectionAmount` scales the three shifts and Variance
    (clamped to ±100) and the mask's weight blends the result in linear ProPhoto RGB.
    Black & white leaves it out, as it does the photo's.
  - Mask Grain times Amount times weight adds to the photo's Grain Amount at each
    pixel, kept within 0–100 (`effects::grain`), over the same pattern: Size,
    Roughness and the seed are the photo's. A mask's Grain shows with the photo's
    Amount at 0.
  - Recipes with mask Point Color or Grain save as schema 27.
  - Sharpness adds to the finishing sharpening per pixel (below zero it softens);
    Noise blends in an edge-aware average (positive values only).
- **GPU:** mask weights (one byte per mask and pixel, up to 16 masks) and
  pre-scaled local curve LUTs go to the develop shader, which applies every
  slider (including mask Point Color, Color Grading and local point curves) except
  Texture, Clarity, Sharpness, Noise and Grain; those run around it on the CPU. Local curves
  leave the cached S1 camera color intact. A hardware test checks the GPU
  against the CPU (largest difference 2e-5). Masks with ranges,
  Texture, Clarity, Sharpness, Noise or Grain sample the photo on the CPU instead of
  keeping it on the device.
- Weights are cached per region by the masks' shapes, so dragging a slider reuses
  them; range masks also depend on the rest of the recipe.

## Not verified against Lightroom

- Mask Blacks, local point curves (including Amount above 100% for `[0, 1]` curves),
  local Refine Saturation, mask Color Grading, and negative Mask Clarity (−100 to 0) are
  measured against Camera Raw 19.0.1 in both SDR and HDR (synthetic ramps/patches and
  CC0 validation/holdout photos; [HDR masks](hdr.md#masks)). Mask Hue and Mask
  Saturation (including Amount above 100% and overlapping masks) are measured against
  Camera Raw 19.0.1 in HDR on synthetic color cubes, six validation photos, and six
  holdout photos ([HDR masks](hdr.md#masks)).
  None of the other local sliders have been measured
  against Camera Raw in SDR: Contrast, Highlights, Shadows, Whites and Dehaze reuse the
  global measurements; Temp, Tint, Hue (SDR), Saturation (SDR), Color, Texture, positive
  Clarity, Sharpness and Noise are our own approximations of Lightroom's behaviour.
- Mask Point Color and Grain are read from and written to the fields Adobe's own
  presets use, but their rendering is not measured: where they run, how masks combine,
  what Amount does to them and Grain's range (−100 to 100) are our reading of
  Lightroom's behaviour. The swatch and grain operators are the photo's, which are
  measured.
- Lightroom's gradient and brush feather profiles, Flow build-up and Auto Mask edge
  detection are approximations.
- Color Range's Refine and Luminance Range's smoothness are not calibrated to
  Lightroom's numbers.
- Moiré and Defringe local sliders are not implemented.
