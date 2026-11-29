# Merge Panorama

In Library Grid or the filmstrip, select overlapping RAWs and choose **Photo
Merge → Panorama…**. Choose Cylindrical for a horizontal sweep, or Spherical
to keep latitude spacing even in a taller view. **Auto Crop** starts on. It
sets the starting edit's crop and can be undone in Develop; the DNG still
contains the whole stitch and its coverage mask.

The merge takes two to twelve mosaic RAWs in a single row, from the same
camera at one focal length, orientation, and exposure. Shoot in sequence and
leave plenty of textured overlap. Camera focal length is read from the photo.
The catalog orders the selection by capture time and file name, or by file name
alone if capture times are missing. Wide sweeps that wrap behind the middle
frame and canvases above 125 megapixels are rejected.

The new linear DNG goes beside the first frame as `<name>-Pano.dng` (or
`-Pano-2.dng` and so on if a name is taken), is added to the catalog with its
starting edit, and is selected. The source files and their edits are untouched.
The DNG carries camera color calibration and as-shot white balance. Its starting
edit uses the user's raw defaults and carries the first photo's white balance
and profile. Single-frame lens corrections start off because the projection
has different geometry. Exposure, white balance, tone controls and highlight
recovery use Develop's linear RAW path.

The CPU aligns neighbouring views on reduced cylindrical proxies. Patch matches
give an initial rotation and a fit on agreeing rays refines it. The selected
projection maps those rotations onto a common canvas. Full-size frames are
decoded one at a time and feathered near their handoffs in camera RGB without a
rendered tone curve or white balance. Large merges make their thumbnails from
a reduced version of the canvas. Some motion and parallax can produce
doubled detail in the overlap. HDR brackets, multi-row stitching, GPU execution
and seams that route around moving objects are outside this version.

The [Photo Merge worker](hdr-merge.md#in-the-app) handles cancellation and
catalog import for both kinds of merge. Source identities are captured before
decoding and checked again before publication. If a file changes before
publication, nothing is written. If a DNG was saved and could not be imported
into the original catalog, the app reports its location.
