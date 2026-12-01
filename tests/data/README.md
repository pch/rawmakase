# Lightroom curve references

`lightroom-point-curves.json` contains numeric samples from **generated ramps**, not user photographs. The fixtures contain no private image data and no Adobe source code.

Reproduce inputs with `python scripts/make-curve-fixtures.py NEW_DIRECTORY` (numpy, Pillow, tifffile). There are seven 1024-pixel ramps, each repeated for 32 rows: neutral, single-channel ramps with other channels at 0.25, and paired-channel ramps with one channel fixed at 0.5. All inputs are 16-bit sRGB TIFF with embedded XMP settings.

Reference exports were made on 2026-09-26 with Lightroom Classic 15.5.1 in a disposable copied catalog, after **Read Metadata from Files**. Export: full-size 16-bit sRGB TIFF, no sharpening/watermark. Curve Refine Saturation is 100; all other adjustment controls are zero. No RAW demosaicing or camera profile is involved.

The JSON has 224 rows: sample the center of each strip (`y = 16, 48, …, 208`), then `x = 0, 32, …, 992`. Each row has five RGB16 triplets: Lightroom linear baseline, S master, independent RGB, clipped master, clipped/nonmonotonic RGB. Curve points are defined in the generator and the regression test. Using Lightroom's linear export as input isolates curve behavior from its small ICC round-trip error.

The Rust test checks both RGB cases over all strips and master curves on the neutral strip. Mean absolute RGB error is bounded to 0.0001 (0–1 scale); neutral master error to 0.00003. The looser peak bound accommodates dark clipped RGB values and ICC quantization. **This does not establish full parity:** saturated master-curve colors still differ (whole-ramp MAE 0.00240 for the S curve and 0.00333 for the clipped curve). Parametric curves and non-default Refine Saturation are not covered by these goldens.

# Rendered-format fixtures (`formats/`)

Tiny synthetic WebP, AVIF and JPEG XL files for the decoder and metadata tests, all drawn by
`python3 scripts/make-format-fixtures.py tests/data/formats` (Pillow with WebP, `avifenc`,
`cjxl`; the script prints the encoder versions it ran with, which go in the commit
message). No camera data or photos.
`corners.png` is the 16×12 source: red, green, blue and white 4×4 corners
(top-left, top-right, bottom-left, bottom-right) on grey. Metadata fixtures carry Make
"Fixture", Model "Synthetic 1", DateTimeOriginal 2024:05:04 10:21:33 and the XMP title
"Fixture title". Orientation fixtures: AVIF `irot`/`imir`, WebP and JXL EXIF Orientation 6.
`pq.*` use the PQ transfer (HDR), `animated.*` have two frames, `tiled.avif` is a 2×2 grid of 64×64 cells (MIAF forbids smaller tiles). `cropped.avif` has a clean aperture (`clap`), an essential property RAWmakase does not read. `split-exif.avif` is `metadata.avif` with its Exif item stored in two `iloc` extents. `ten-bit-420.avif` is one flat color, (200, 80, 40), in 10-bit 4:2:0.

The HEIC fixtures are drawn by `python3 scripts/make-heic-fixtures.py tests/data/formats` (Pillow and
`pillow-heif`, whose libheif and x265 versions the script prints for the commit message), from the
same `corners.png` drawing. `metadata.heic` (Exif and XMP as above), `ten-bit.heic`, `p3.heic`
(CICP P3) and `pq.heic` (10-bit PQ) are libheif's own files, each a 64×64 picture it crops (`clap`)
to 16×12. `wide.heic` is a 192×128 picture, to be patched to a smaller header; `transparent.heic`
and `half-alpha.heic` are 16×12 with an alpha image, transparent everywhere and red at half
opacity. All are 4:2:0, as phones write, so the system decoders macOS and Windows use read them.
The script writes the others around x265's HEVC: `rotated.heic` and
`rotated-mirrored.heic` add `irot` 1 and `imir` 0 as their AVIF namesakes do, and `grid.heic` is a
2×2 grid of 64×64 tiles cut to 120×100, laid out as an iPhone writes one: hidden tiles carrying the
`nclx` (BT.709, limited range), an sRGB ICC profile on the grid, the grid's description in `idat`.

The Ultra HDR fixtures are written by libultrahdr's `ultrahdr_app`, from renditions drawn by
`python3 scripts/make-gain-map-fixtures.py tests/data/formats` (the script prints libultrahdr's
version and the decoded pixels the decoder test checks). `ultrahdr.jpg` and
`ultrahdr-quarter-map.jpg` are 64×48 ISO 21496-1 gain-map JPEGs: a Display P3 base with a
three-channel map in the base's color space, the base's size and a quarter of it (16×12). The
HDR rendition is a ramp to 8× SDR white; the SDR one compresses each channel differently, so
the map's channels differ. Made with libultrahdr 2.0.2.

The HDR HEIC fixtures are written by libheif's `heif-enc` (x265) from a 16-bit PNG drawn by
`python3 scripts/make-hdr-heic-fixtures.py tests/data/formats`. `hdr-pq.heic`, `hdr-hlg.heic`,
`hdr-pq-p3.heic` and `hdr-pq-dci.heic` are 64×32: eight flat 16×16 patches of known 10-bit
signal (the script's `PATCHES`, repeated in the decoder test), deep shadow to highlights and
saturated colors, in BT.2020 primaries (PQ and HLG), Display P3 (PQ) or SMPTE RP 431-2's
DCI-P3 with its own white (PQ), BT.2020's matrix, full range, 4:2:0.
`hdr-pq-icc.heic` is the PQ signal with no `nclx`, its transfer named only by the `cicp` tag of a
minimal ICC v4 profile the script writes (BT.2020 colorants, linear curves), and
`hdr-pq-nclx-icc.heic` the same with an `nclx` of BT.2020 PQ beside the profile. Made with
libheif 1.23.6 and x265 4.3.

The HDR JPEG XL fixtures `hdr-pq-p3.jxl`, `hdr-pq-dci.jxl` and `hdr-hlg-ebu.jxl` are written by
libjxl's `cjxl` 0.12 (lossless) from 4×1 16-bit PNGs with a cICP chunk drawn by
`python3 scripts/make-hdr-jxl-fixtures.py tests/data/formats`: PQ in Display P3 and in DCI-P3,
and HLG in EBU Tech. 3213's primaries, which JPEG XL writes as custom chromaticities;
`hdr-pq-709-dci.jxl` and `hdr-pq-2020-e.jxl` are PQ in BT.709's primaries with DCI's white and
in BT.2020's with illuminant E, written with cjxl's `-x color_space=…` from the same signal.
`linear-ebu.jxl` and `linear-srgb.jxl` are linear light in those chromaticities and in sRGB's
primaries, SDR files.

The HEIC gain-map fixtures are written by macOS's ImageIO with
`swift scripts/make-heic-gain-map-fixtures.swift tests/data/formats` (macOS 15 or later; the
script prints the system version; made on macOS 27.2). Each base is 64×48 8-bit Display P3, red
ramping left to right and green top to bottom. `apple-gain-map.heic` has Apple's auxiliary map
(32×24 grey, a ramp) with its `HDRGainMapVersion` XMP and maker-note tags 33 = 1.01 and 48 =
0.0089; `apple-gain-map-turned.heic` is the same with EXIF orientation 6 (`irot` 3);
`apple-gain-map-no-headroom.heic` has no maker note and `apple-gain-map-unversioned.heic` no
version XMP. `iso-gain-map.heic` is ImageIO's ISO 21496-1 (`tmap`) encoding of an HDR ramp to 4×
SDR white.

`thumbnailed.heic` is written by ImageIO too, with
`swift scripts/make-heic-thumbnail-fixture.swift tests/data/formats` (made on macOS 27.2): 1024×768
8-bit Display P3 in four flat quadrants (red, green, near white, blue clockwise from the top left as
stored), EXIF orientation 6 (`irot` 3), a grid of tiles without a crop, and ImageIO's own 320×240
thumbnail (`thmb`), as an iPhone writes its photos.
