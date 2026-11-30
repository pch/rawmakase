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
