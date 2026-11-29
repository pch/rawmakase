# Panorama

Status: In progress. Photo Merge › Panorama: several overlapping RAWs, taken
by turning the camera, stitched into one scene-referred linear DNG that opens
as an ordinary raw, as Lightroom's panoramas do. It lives in
`crates/rawmakase-pano` and arrives in stages. Done so far:

- The geometry: which photos overlap, which were taken from one place, one
  rotation per place and the lens, the straightened horizon, the projection
  and the canvas.
- Each place's exposure gain.
- `rawmakase merge-pano`, which prints the geometry.

Still to come: the stitch into a DNG, HDR panoramas, and the Photo Merge
window.

## The solve

`rawmakase_pano::solve` takes the photos in the order they were taken, from
one camera and of one size (either way up):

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

Lightroom's Boundary Warp (warping a panorama to fit a rectangle) is not
planned: US 9,978,120 B2 covers it. Nor is Fill Edges' content-aware fill.

## The command line

```
rawmakase merge-pano IMG_1.CR3 IMG_2.CR3 … [--projection spherical|cylindrical|perspective]
```

The photos go in the order they were taken. It prints each place (where it
points, its photos, which one it was solved with and which are kept per
exposure, and its gain), the lens, the residual and the worst pair, the field
of view, the projection and the canvas. It writes nothing.
