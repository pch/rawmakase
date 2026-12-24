# Panorama

Status: In progress. Photo Merge › Panorama: several overlapping RAWs, taken
by turning the camera, stitched into one scene-referred linear DNG that opens
as an ordinary raw, as Lightroom's panoramas do. It lives in
`crates/rawmakase-pano` and arrives in stages. Done so far:

- The geometry: which photos overlap, which were taken from one place, one
  rotation per place and the lens, the straightened horizon, the projection
  and the canvas.
- Each place's exposure gain.
- The stitch, a band of the canvas at a time, into a DNG with a transparency
  mask.
- `rawmakase merge-pano`, which prints the geometry and writes the DNG
  (`--solve-only` writes nothing).
- The stitch on the GPU, with the CPU form as its reference and fallback.
- Seams: frames blend only in a narrow band along where one hands over to
  the next.
- HDR panoramas: each place's exposures merged by Merge to HDR, then
  stitched (`--hdr`).
- Auto Crop, and the DNG's starting edit, XMP and preview.
- `--catalog` and `--stack`, as `merge-hdr`'s.
- Photo Merge › Panorama… in the app: a window that shows the solve before
  anything is stitched.

Still to come: seams that go around what moved or stands near (after a
patent check; today a seam that crosses such a thing still blends it),
multiband blending, and lens profiles for vignetting.

## The solve

`rawmakase_pano::solve` takes the photos in the order they were taken, from
one camera and of one size (either way up), each given once. A photo whose
EXIF names another lens, or a focal length more than 2% from the first
photo's, is refused: the solve fits one lens to them all.

1. **Proxies.** Each photo is decoded at half size, four at a time
   (`Raw::develop_frame_half`: each pixel a 2 × 2 block of the mosaic,
   white balance taken off, clipped where any of its block would be, as
   Merge to HDR's frames are but without the demosaic), and averaged down by
   a whole factor to at most 2 MP of green, turned upright by its
   orientation. Features are found on
   the proxy's natural log, flat below 10⁻⁴ of white, so they don't depend
   on exposure.
2. **Features.** Scale-invariant features (Lowe 2004): extrema of the
   difference of Gaussians over three scales an octave, refined to a
   fraction of a pixel and a scale, with a contrast threshold of 0.02 (half
   the paper's, for dim night scenes) and the paper's edge test; a direction
   from a 36-bin histogram of gradients (each peak within 80% of the highest
   makes a feature); and a 128-value descriptor of 4 × 4 histograms of 8
   directions, clamped at 0.2 and normalised. At most 2000 features a photo,
   the strongest of each cell of an 8 × 8 grid, so one bright area doesn't
   take them all.
3. **Places.** Each photo is matched with the six after it: nearest
   descriptors that are nearer than 0.8 of the second nearest and are each
   other's nearest. A pair overlaps when a homography, fitted by RANSAC over
   four-point direct linear transforms (inliers within 3 proxy pixels,
   refitted to them while a refit explains no fewer than the best sample),
   explains more than 8 + 0.3 × its matches (Brown & Lowe
   2007). Photos whose homography moves no corner by a tenth of the frame's
   shorter side were taken from one place: a burst, or the exposures of a
   bracket, which a hand re-aims by a degree or so between them. Each place
   keeps its sharpest photo of each exposure (exposures within 0.1 stop are
   one; sharpness is the mean square of the Laplacian of the halved log
   proxy, so noise counts less than detail) and is solved with the kept
   photo that has the most features.
4. **Overlaps between places.** Every pair of places is matched and checked
   the same way. A place that joins none of the others is refused by name;
   so is a set of fewer than two.
5. **Cameras.** The focal length starts from the EXIF's in pixels (focal
   length times the focal plane's resolution, which cameras state for the
   full width), else from what the homographies imply (for H ∝ K R K⁻¹ with
   K = diag(f, f, 1), diag(1/f, 1/f, 1) H K is a rotation: its first two
   rows, and columns, are orthogonal and of equal length), else from the
   EXIF's 35 mm equivalent. The rotations start along a maximum spanning
   tree of the overlaps by inlier count, from the best-joined place. Then
   Levenberg–Marquardt adjusts every rotation but that place's, the focal
   length and a radial distortion (u_d = u (1 + k₀ρ² + k₁ρ⁴), ρ in half
   diagonals) against each match's distance, where it was observed, from
   where the other camera's ray lands, with a Huber loss of 2 proxy pixels.
   The frames aren't lens-corrected yet, so the distortion stands in for a
   lens profile. One row of photos turning about one axis hardly fixes the
   focal length, and the distortion would make up for a wrong one, so both
   have priors: the focal length within 3% of the EXIF's, the distortion
   terms within 0.05 of none, each weighed as a quarter of the matches. The
   solve is refused when half the matches stay more than 1.5 proxy pixels
   from where the cameras put them.
6. **Straightening.** The world is turned so its down is as nearly
   perpendicular to every camera's x axis as one direction can be (the
   smallest eigenvector of their scatter; Szeliski & Shum 1997, Brown & Lowe
   2007), pointing the way the cameras' own down does, and its forward is
   their mean forward direction made level. That needs the x axes to span a
   plane (they turn more than about ±6° about one axis: the scatter's middle
   eigenvalue over a hundredth of its largest); a single vertical column, or
   one camera, keeps the cameras' own down instead, made perpendicular to
   their mean x axis. Like Brown & Lowe it assumes the cameras weren't
   rolled: a row taken with the camera rolled comes out level, under a
   horizon tilted by the roll.
7. **Projection.** Spherical (longitude and latitude both linear),
   Cylindrical (latitude by its tangent: verticals stay vertical) or
   Perspective (a plane). Asked for nothing, it chooses as Lightroom's Auto
   Select Projection is documented to: Perspective while the field is under
   120° each way and no frame is more than 70° from forward, else
   Cylindrical while the latitudes stay within ±55°, else Spherical. The
   canvas is what the frames' borders cover at the solved focal length: one
   pixel is the frames' own at the projection's centre.

On a handheld HDR panorama of 61 Canon R5 frames (40 mm, portrait, at night,
1/30 s, ISO 800 and 1600, bursts of one to three) the solve finds its 12
places and keeps each one's sharpest frame per exposure, in 32 s with 2.5 GB
at most (Apple M-series). Its spherical canvas is 21480 × 8328 pixels;
Lightroom's merge of the same frames is 21432 × 8152. Its median residual is
5.9 pixels of the full frame (1.2 of the proxy).

## The stitch

`rawmakase_pano::stitch` solves the panorama, then decodes each place's photo
again at full size into a scratch file in the folder the DNG goes to (on its
volume, not a system temporary folder that may be held in memory or shared;
readable by its owner alone; three half-precision samples a pixel, about
270 MB for 45 MP), removed when the stitch ends however it ends. The canvas is rendered 256 rows at a time: each
pixel's direction in the projection is turned into every camera that sees
it (not past where a barrel distortion's polynomial turns back, which would
fold far directions back into the frame), through the lens's distortion and the frame's orientation, sampled from
the part of the frame the band needs by Catmull–Rom interpolation, and
multiplied by the place's gain. Where no frame reaches, the transparency mask
is 0.

**Seams.** Each spot of the canvas belongs to the frame that sees it nearest
its centre: the largest feathering weight, the product of its distances from
the frame's edges over half the frame (the seams Brown & Lowe 2007 place).
This is decided on a grid 8 times coarser than the canvas, and each frame's
share is that assignment blurred by two box passes of 5 cells, read back
bilinearly: frames blend over a band about 64 pixels wide along their seams,
and elsewhere a pixel is one frame's. A frame's feathering weight times 10⁻³
is added to its share, so a pixel at the panorama's edge that the grid gives
no frame still takes those that see it. Feathering over the whole overlap, as
the stitch did first, ghosted whatever differed between two frames there
(leaves near the camera, seen from two places); now only a seam that crosses
such a thing blends it (`what_one_frame_alone_saw_is_not_ghosted`, which
fails with feathering).

On the GPU (the default; `--cpu` asks for the CPU), each band's regions are
uploaded and one compute dispatch per camera (`remap.wgsl`) adds its weighted
samples to the band's running sums, which are read back and divided by their
weights: the same steps in 32-bit floats, on a device of the stitch's own
chosen as previews choose theirs (no software adapter, no OpenGL), within the
1 GB previews keep to. A band the device fails is rendered on the CPU, and so
is the rest of the stitch; `merge-pano` says which rendered it. On a synthetic
panorama the two agree within 0.2% wherever both see a pixel, and on coverage
for all but 0.1% of the pixels (`the_gpu_renders_as_the_cpu_does`, which
skips without a GPU, as on CI).

Each band goes straight to Merge to HDR's DNG writer
(`rawmakase_hdr_merge::encoded_bands`), which compresses it before asking for
the next, so the samples of the whole canvas are never held at once; the
compressed file is, until it is written. The samples are camera RGB, not
white balanced, times the gains (the largest 1, so none grows), with
the sensor's white at WhiteLevel 32768. The place nearest the median gain
gives the DNG its camera facts and white balance (`camera_facts`, shared with
Merge to HDR), and BaselineExposure is that camera's plus what its gain took
away, so the panorama renders at that place's brightness. Readers take a
BaselineExposure within ±5 (RAWmakase drops one past it), as Merge to HDR
keeps it: when the median place's would pass it, the place nearest it that
keeps within it is taken, and when none does, the headroom is cut and the
brightest light clips, which `merge-pano` says. The canvas is upright and
uncropped. The region of each frame a band reads is found from a grid over
the band, widened by how far apart the grid's points land in the frame,
which is many times their spacing where a wide lens's corners are stretched.

`merge-pano` writes the DNG as Merge to HDR publishes its: staged in the
folder it goes to, synced, the RAWs checked unchanged since they were first
read (their identities captured before anything), Ctrl-C checked, then renamed
into place without replacing a file, as `--output` says or beside the first
photo as `<name>-Pano.dng` (`-Pano-2` and on, the first free when it is put
in place). Nothing is published after a cancel, a changed RAW or a failure. Canvases over 1.2 gigapixels
are refused: their half-precision samples would likely compress past the 4 GiB
a TIFF's offsets reach. So are canvases over 65,000 pixels on a side,
Lightroom's limit for its panoramas, which also keeps a band's 256 rows within
about half a gigabyte while they render on the CPU. A folder the DNG can't be
written to is refused before any photo is read.

The handheld panorama above stitches to 21390 × 8170 pixels, an 800 MB DNG,
in 35 s on an M4 Pro (3.7 GB at most) with the machine otherwise idle:
decoding the 61 photos at half size for their proxies takes 13 s (29 s with
the full demosaic), matching and solving 1 s, decoding the 12 kept ones again
at full size 10 s (now two at a time; not yet measured on an idle machine),
and rendering and compressing the canvas 9 s on the GPU (10 s on the CPU). Buildings line up across the seams; leaves near
the camera, seen from two places, ghost where feathering blends them.

## Auto Crop, the starting edit and the preview

While the canvas renders, the seam grid's cells that hold an uncovered pixel
are marked; Auto Crop is the largest rectangle of any aspect of unmarked
cells (the largest rectangle under each row's histogram of unmarked cells
above it), so it never reaches an uncovered pixel and loses at most a cell
(8 pixels) to rounding. It is the starting edit's crop, not cut from the
pixels, so it can be undone.

The DNG's starting edit, XMP and preview are made as Merge to HDR's are
(`merge_hdr`), with three differences. The edit is the DNG's raw defaults
with the first photo's white balance and profile, but not its lens profile
corrections: the stitch undid the distortion, and the vignetting a profile
corrects is a single frame's, not the panorama's. The XMP says
`aux:IsMergedPanorama` and `aux:DistortionCorrectionAlreadyApplied`, as
Lightroom's panoramas do; it doesn't claim vignetting or chromatic aberration
corrected, and leaves out Lightroom's `panorama:` fields (Transformation,
VirtualFocalLength, VirtualImageXCenter and YCenter), whose units Lightroom's
files don't make clear. RAWmakase reads `aux:DistortionCorrectionAlreadyApplied`
back when opening a DNG (`Metadata::distortion_correction_already_applied`) and
skips profile distortion if Enable Profile Corrections is later turned on, while
leaving vignetting, chromatic aberration and manual Distortion available. And the edit and the preview are worked out from a
small DNG of the same photo (the canvas averaged to at most 2048 pixels on its
long edge while it renders, under the same facts), not from the DNG itself,
which RAWmakase would decode whole. On the 191 MP HDR panorama, opening it
whole took the stitch to 11 GB; it now takes 5.8 GB, most of it for Merge to
HDR's brackets.

## HDR panoramas

With `--hdr` (Lightroom's Photo Merge › HDR Panorama), a place with photos of
more than one exposure is merged by Merge to HDR before the places are
stitched. The place is solved with the photo Merge to HDR aligns its bracket
to (`bracket::reference`: the one nearest the median exposure, of two the
darker), and the bracket's other photos are aligned to it by the homographies
the panorama's own matches found between them (chained through the photos in
between when two weren't matched), turned into the decoded frames' pixels,
not by Auto Align. Each place keeps its sharpest photo of each exposure.

Nor is each bracket's exposure step Merge to HDR's to measure, place by
place. The solve measures each photo's step over its place's reference as it
measures the places' gains (the median ratio of their proxies' light at
their matches), and every photo takes the median of the steps measured for
its EXIF step at every place, or the EXIF step where none could be measured
(a measurement more than half a stop from it is left out); Merge to HDR is
given those (`Given::exposures`), and refuses one more than half a stop from
the EXIF's as it refuses a step it measured. A merged place's shadows come from its brighter
photo, so a step measured wrong at one place shows as a seam in a dark sky:
on the Seoul panorama one place's merge measured its ISO 1600 photo 0.53
stops over its ISO 800 one where the others measured 0.86 to 1.03, and its
sky came out 1.35 times its neighbour's. The merged light, in the bracket's
darkest photo's units, is scaled to its reference photo's, so the place's
gain applies to it as to a single photo. A merged place holds more
light than one photo's white; the stitch scales every place down by the most
any holds after its gain, and raises BaselineExposure by as much, so nothing
clips (within the bound above). An HDR place renders at its reference photo's brightness, the darker
of two.

On the Seoul panorama (12 places of an ISO 800 and an ISO 1600 photo, at
night, by hand) Auto Align refused the first bracket ("too little of it is
exposed well in both frames"); aligned by the matches, all 12 merge and the
panorama stitches in 42 s on a loaded machine, with 5.2 GB at most (a
bracket's merge holds up to four frames). Lit signs and windows that clip in
the single-photo stitch keep their detail, and buildings' edges don't double.

## Where the methods come from

Everything here is written from the published papers and textbooks below, in
Rust, with no new dependency; no code is copied or translated from another
project, and GPL stitchers (Hugin, libpano13, enblend) are used, if at all,
only to compare results.

| Method | Source |
|---|---|
| Features and descriptors | Lowe, IJCV 2004 (US 6,711,293, expired March 2020) |
| RANSAC, normalised DLT | Fischler & Bolles 1981; Hartley & Zisserman, *Multiple View Geometry* |
| Overlap test, rotation model, adjustment, straightening | Brown & Lowe, IJCV 2007; Szeliski & Shum 1997 |
| Levenberg–Marquardt, Rodrigues rotations, Jacobi, Cholesky | textbook |
| Projections | cartography |
| Exposure gains | Brown & Lowe 2007, §6, in logarithms |
| Feathering, Catmull–Rom interpolation, box blur | textbook |
| Seams by nearest frame centre | Brown & Lowe 2007 |

Lightroom's Boundary Warp (warping a panorama to fit a rectangle) is not
planned: US 9,978,120 B2 covers it. Nor is Fill Edges' content-aware fill.

## The command line

```
rawmakase merge-pano IMG_1.CR3 IMG_2.CR3 … [-o out.dng | --solve-only] [--hdr] [--projection spherical|cylindrical|perspective] [--cpu] [--catalog Photos.rawmakase [--stack]]
```

The photos go in the order they were taken. It prints each place (where it
points, its photos, which one it was solved with and which are kept per
exposure, and its gain), the lens, the residual and the worst pair, the field
of view, the projection and the canvas, then stitches the DNG, unless
`--solve-only`. Ctrl-C stops it without writing anything.

`--catalog` adds the DNG to that catalog, which must have the first RAW, as
`merge-hdr --catalog` does (the two share `merge_command::add`): the
panorama starts from the first RAW's edit there (its white balance and
profile), and its starting edit, Auto Crop with it, is its catalog edit, which
is where RAWmakase takes a DNG's develop settings from (not from its XMP).
`--stack` puts it on top of a stack with its RAWs, which must all be in the
catalog. A test does this with real panorama RAWs, which can't be committed
(`a_panorama_is_added_and_stacked`, run with `RAWMAKASE_PANORAMA` set to their
folder and `--ignored`).

## In the app

Photo › Photo Merge › Panorama… (the macOS menu), the thumbnail and filmstrip
menu's Photo Merge › Panorama…, or the `merge_panorama` command, which has no
key by default (Lightroom's Ctrl+M minimizes the app on a Mac), take the
selected photos. The window puts them in the order they were taken (by
capture time, then name), since the solve matches each photo with the ones
after it, and says when the catalog already tells they can't be a panorama:
fewer than two photos, a file chosen twice (a photo and its virtual copy), or
more than one camera.

It starts solving at once, on a thread of its own (`merge_pano::solve`, the
photos' identities read first), and shows how far it is. Then it draws the
panorama and Auto Crop dashed over it, what the crop leaves out dimmed, with
a line for the photos and places, the field and the canvas.

The picture is stitched from each place's thumbnail as the Library has it
(its preview cache's, else the RAW's embedded preview, within 640 pixels),
its reference photo's, so an HDR place shows one exposure. The solve's
thread reads them once it has solved: the cache's through one connection,
the others side by side, and a preview that can't be read or makes its
decoder panic is left out rather than failing the solve. The picture is
stitched with the DNG's geometry (`Solution::picture`: the solve's cameras
and lens, the seams, the gains over the median place's) into at most 1200
pixels on the long side, on the CPU, on a thread of its own, again for each
projection; the outlines show until it is done. So it shows where the
frames land and how they join, but:

- it looks like the thumbnails, not like the DNG with its starting edit;
- its seams blend over the same number of pixels as the DNG's, so over a
  wider part of the panorama;
- a thumbnail whose shape isn't its frame's (an in-camera crop to another
  aspect, a letterboxed preview) is left out, and one the camera corrected
  for its lens is drawn through the solve's distortion all the same, a
  little out of place at its edges.

Where a place has no thumbnail it has a hole, and where none has one the
frames' outlines stand in.

The crop is worked out from the solve's cameras alone
(`Solution::outlines`, `Solution::crop_estimate`): frames are the
rectangles the canvas is measured by, without the lens's distortion, and the
crop is the largest rectangle they cover on a grid at most 512 cells
across, so it can differ from the stitch's, which is measured on what the
frames cover, by a little at its edges. A solve that fails says
why, in the drawing's place, and so does a canvas too large for a DNG. A
frame that crosses the longitude behind the camera (a full 360° panorama) is
drawn across the whole canvas: the projections don't wrap yet, here or in the
stitch's canvas.

- **Projection** is Auto (which says what it chose) or one of the three.
  Changing it changes only the canvas (`Solution::reprojected`), so the
  picture is stitched again from the same thumbnails at once; a projection too narrow for the photos says so.
- **Merge exposures (HDR)** is offered when the solve found places with more
  than one exposure, and says how many, and stays while it is on, so a
  failed HDR solve can be turned off again. It solves again: an HDR place is
  solved with the photo its bracket is aligned to.
- **Auto Crop** is the starting edit's crop, or none when off.
- **Create Stack** and **Open after Merge** are Merge to HDR's.

Merge waits for the solve the window shows. Its thread first checks that no
photo changed since the window solved it, and refuses, saying which, before
stitching anything. It saves the open edit, then
captures what the stitch reads once: the photos' files as the solve read
them, the solve in the window's projection (`stitch_solved` doesn't solve
again), the active photo's edit as the catalog has it, and the raw defaults.
The panorama is published beside the first photo as `merge-pano` publishes
it (`merge_pano::stitch_and_publish`), starting from the active photo's white
balance and profile, and stitches on the GPU the app opens previews with. Its notes (highlights
that had to clip) are told before it is published.
From there it is Merge to HDR's lifecycle: progress and Cancel in the top bar
(the bar's `widgets::bar_progress`, shared with it), the DNG added under the
catalog's folder-change activity on a worker of its own, stacked and
selected or opened. Closing the window cancels its solve, and a new solve
cancels the one it replaces; quitting cancels the solves and the stitch and
waits for every thread still running under the exit's deadline
([shutdown](shutdown.md)); a cancel publishes nothing.

