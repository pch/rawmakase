# Film looks

How RAWmakase's built-in Fuji-ish looks (`assets/looks/fuji-ish`,
`camera_profiles::film_looks`) are measured and fitted. What they are and how close
they come is in [Fuji-ish film looks](../../docs/lightroom-profiles.md#fuji-ish-film-looks).

A Fujifilm camera in **USB RAW CONV./BACKUP RESTORE** mode develops a RAF sent to it
with its own processor and sends the JPEG back. These tools send it raw files whose
sensor data is a lattice of flat patches, so the camera's film simulations are measured
patch by patch, then fit looks over RAWmakase's own pipeline to them.

The protocol follows [fujifilm-ptp-reference](https://github.com/zgrimz/fujifilm-ptp-reference).
Tested with an X100F (firmware 2.11) on Linux.

## Measure

On macOS install `pyobjc-framework-ImageCaptureCore` in the capture environment. The Mac transport uses Apple’s camera session because the system driver already owns the USB interface.

Run from this folder. Needs Python with `pyusb`, `numpy`, `scipy`, `pillow`, `rawpy` and
`scikit-image`, `exiftool`, and an
**uncompressed** RAF the camera shot at DR100 (the template; any subject). Only patch
means are kept: neither the template nor the camera's JPEGs leave your machine.

```sh
python3 capture.py flats    template.RAF data/   # JPEG offset and vignetting gain
python3 capture.py lattice  template.RAF data/   # 33³ patches × every film simulation
python3 capture.py tungsten template.RAF data/   # optional: the same under illuminant A
```

`flats` stops if the camera corrects distortion. The X100F's lattice is
[`x100f/lattice.npz`](x100f/lattice.npz): 35,937 patches in 4 frames, each film
simulation's sRGB means in 1/256 levels.

## Fit

```sh
python3 prepare_fit.py x100f work/
RAWMAKASE_FILM_LOOKS="$PWD/work" RAWMAKASE_FILM_LOOKS_RAF=/absolute/path/to/a.RAF \
  cargo test -p rawmakase-decode --release --lib film_looks_fit -- --ignored --nocapture
python3 write_looks.py work ../../assets/looks/fuji-ish
```

Both variables need absolute paths: Cargo runs the test from its crate's folder.
Run preparation again for existing work folders so the fitter can check the
recorded lattice camera model against the RAF.
`capture.py` records the camera model in each lattice it writes, and preparation
refuses a lattice captured on another body. Older lattices carry no model; for
those it refuses a lattice holding simulations the named model lacks.

The raw file only lends its camera's metadata (matrix, size, exposure shift); any
DR100 file of the same body will do, such as raw.pixls.us's X100F samples. The fit
(`crates/rawmakase-decode/src/camera_look/film_looks_fit.rs`) lays the lattice out as
flat blocks, runs them through RAWmakase's scene stage over `film_looks::base`, and
fits each look with the Camera Look solver (color) or a zero-saturation table (black
and white). It prints the fit's error on the lattice, and, with `tungsten.npz`
captured, the error under tungsten.

## Exposure offsets

```sh
cargo build --release --bin rawmakase
python3 exposure_offsets.py ../../target/release/rawmakase <Fujifilm RAFs>...
```

For RAFs shot with a film simulation at DR100 with tones and Color at 0, renders each
with the matching built-in look at a range of exposures and prints the one matching
the camera's embedded JPEG best. The binary already adds `film_looks::EXPOSURE`, so
what it prints is what is still missing: add a body's median to its entry (0 for a
body not listed yet).

## X100VI capture

The X100VI (firmware 1.32, fixed 23 mm lens) was measured using macOS Image Capture's PTP pass-through with an uncompressed ISO 125 Provia RAF, DR100 and unshifted Auto WB. The body returned a 625-byte profile with 29 little-endian 32-bit fields starting at byte 509. The observed IOPCodes were `FF179503` for sRGB RAFs and `FA179503` for Adobe RGB RAFs. The film simulation is field 8. Codes 1–15 matched the X100F. The additional codes are 16 ETERNA, 17 Classic Neg., 18 ETERNA Bleach Bypass, 19 Nostalgic Neg. and 20 REALA ACE. All five were verified by converting the same RAF and reading the resulting JPEG metadata.

Each +2 tone probe changed exactly one field: Highlights 16, Shadows 17, Color 18, Sharpness 19 and Clarity 27 changed from 0 to 20. High ISO NR used field 20 (8192 at neutral and 0 at +2). Minimum sharpening read −40. Grain used field 9 (Off 1, Weak/Small 2, Strong/Small 3, Weak/Large 4). Color Chrome and FX Blue used fields 10 and 25 (Off 1, Weak 2). DR100 and DR200 read 100 and 200 in field 6. The daylight and +1 EV shots carried the expected capture metadata, but their as-shot conversion profiles matched the neutral profile. The captures used as-shot WB with zero shifts. Lens Modulation Optimizer Off was confirmed in a rendered JPEG after changing field 21 to 2.

The [X100VI lattice](x100vi/lattice.npz) contains patch averages for all 20 simulations. The median repeated-reference standard deviation (median across RGB channels, then reference patches) was 0.075–0.105 in 8-bit levels. Marker offsets were −12.50 and −21.50 pixels, with maximum deviation below 0.02 pixels. The median Provia neutral-ramp exposure shift relative to the X100F was +0.0145 EV for JPEG levels between 35 and 215. After exposure alignment the median Provia chromatic distance in the Lab a*/b* plane was 2.19 across 2,410 unclipped patches. The lattice shift compares normalized camera-RGB coordinates. Both RAWmakase Standard profiles report 0.00 EV. The recipe applies a separate camera baseline of +0.15 EV for the X100F and −0.15 EV for the X100VI in these DR100 files. Including the X100VI’s +0.25 EV film profile offset leaves a +0.0645 EV residual against the X100F. This exceeds the 0.05 EV review threshold. The merged fit uses the original +0.01448 EV lattice shift and the +0.25 EV film profile offset.

To reproduce the X100VI fit, use the X100VI RAF for the normal Rust fitting step, between these two commands. The third argument selects only the five new simulations, and the fourth argument to the preparation step shifts the input coordinates in stops.

```sh
python3 prepare_fit.py x100vi work/ X100VI 0.01448
python3 write_looks.py work/ ../../assets/looks/fuji-ish X100VI
```

The X100VI fit detects sustained tint on the pure-grey ramp and fits monotone
red, green and blue curves for Classic Neg. and Nostalgic Neg. The SDR renderer
applies these in encoded ProPhoto after the HSV table and shared tone curve.
The fit anchors the shared tone to the ramp, removes the channel tint from the
targets before fitting the HSV table, then tests one channel-curve refinement.
Bleach Bypass uses the same ramp to set its shared tone. Fitting its tone from
all colours had left pale neutral surfaces visibly too dark. The other two new
looks use the original colour solver.

The reported fit median and p95 use the solver's near-neutral weights and
exclude JPEGs clipped in any channel. Grey-ramp medians use all 33 grey steps
once each. Both describe the dense fit before XMP curve simplification.
Photo scores use the exported XMPs through the normal renderer.

These five looks were fitted at DR100. On three DR200 skies, Classic Neg.,
Bleach Bypass and Nostalgic Neg. clipped more cloud detail than the camera.
On one glare frame the Classic Neg. render clipped all three output channels in
60% of the sampled sky, compared with 29% in the camera JPEG. Replacing the
look's shared curve with an identity curve reduced this to 5% and increased
the whole-frame median ΔE00 from 1.94 to 3.35. Removing only the channel curves
left 59% clipped. Lowering exposure by one stop increased median ΔE00 to 12.95.
