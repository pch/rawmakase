# HDR results: references, measurements and progress

Status: in progress, 2026-11-12. The record of the
[HDR implementation plan](hdr-implementation-plan.md): what was measured, the
decisions taken from it, validation results and what remains open. Stage 1 (references,
codec and display feasibility) comes first; stage 3's rendering measurements follow
in [HDR rendering](#hdr-rendering). Progress on every stage is in
[Progress](#progress). The rendering contract itself is [HDR](../hdr.md).

## Reference harness

`scripts/corpus/hdr_reference.py` captures a separate HDR reference family through
Photoshop and Camera Raw. It never reads or writes the SDR parity corpus. Each job
hashes the source and the DCP, opens a temporary copy, and keeps the full-resolution
16-bit TIFF, the requested and returned XMP, and the ICC profile's hash. It also
keeps a linear Display P3 array reduced by an area mean in linear light (factor 8
by default, partial edge blocks kept). PQ is decoded with the ST 2084 EOTF and
normalised so that 203 cd/m² is 1.0. The script's unit tests cover the PQ anchors,
linear reduction with highlights and negatives, and metrics that cannot hide
highlight clipping.

The references below are local diagnostics on a CC0 Nikon Z 8 NEF from raw.pixls.us
(8256×5504, Camera Standard and Camera Standard HDR DCPs). They were made with
Camera Raw 18.7 (2743), Process Version 15.4, lens and detail processing off, As
Shot white balance, and output to 16-bit P3 PQ (HDR) or Display P3 (SDR). They are
diagnostics. The frozen references are in the dataset ([Frozen references](#frozen-references)).

### Frozen references

The HDR stages' captures were frozen in the test dataset on 2026-11-09
([HDR references](../../tests/corpus/README.md#hdr-references)); none was re-rendered:

- **Family:** 1,003 distinct jobs (1,091 since 2026-11-12, with the band Luminance,
  channel-curve and twelve training photos' Whites +75 / +100 captures of 2026-11-11). The twelve photos of [Validation](#validation) at
  neutral HDR and every measured setting, with their SDR captures; the six HDRMerge
  floating-point DNGs of a Canon EOS 5D Mark III (CC0, 16, 24 and 32 bit, compressed
  and not) at neutral HDR and SDR; and 565 synthetic ramp, scene and patch jobs. The
  factor-8 linear arrays of photos are stored as float16, which moves every stage 1
  metric by at most 0.0006 stop and 0.006 ΔE_ITP. Read back with `hdr_validate.py`,
  the neutral renders of `main` f7d7ee9a reproduce the [Validation](#validation) table
  within 0.01 stop and 0.1 ΔE_ITP on eleven photos. The Nikon Z5 II now measures ΔE_ITP 4.0 / 8.2 and SDR
  0.030 (the table's 2.2 / 4.5 and 0.010). The Lightroom merge of #525 is not CC0 and
  has no capture.
- **Gate set:** Camera Raw's neutral HDR render (Adobe Standard, limit 4) of 194 CC0
  photos from 176 camera models of 16 makes announced 2016 or later, chosen for
  highlights above white (190 have factor-8 blocks above white; median 3.2% of the
  area), 51 validation, 47 holdout and 96 training, kept as 48-across block means.
  `hdr_gate.py` scores a build.

`main` f7d7ee9a on the gate set, the baseline (blocks; peak from factor 8):

| Split | Scored | Within every tolerance | Median above white, median / p90 (stops) | Peak over 0.1 stop | ΔE_ITP mean over 5 |
| --- | --- | --- | --- | --- | --- |
| Validation | 51 of 51 | 34 | 0.018 / 0.144 | 14 | 9 |
| Holdout | 45 of 47 | 31 | 0.024 / 0.130 | 11 | 9 |
| Training | 89 of 96 | 61 | 0.031 / 0.220 | 19 | 18 |

Nine photos do not render. Eight have no Adobe Standard in the profile library the
gate used: three Samsung phones, the DJI FC9287, the Panasonic DC-G100D and DC-TZ95D
and the Sony ZV-1. The Leica D-Lux 7's profile has sRGB-encoded tables, which HDR
refused until 2026-11-12 ([sRGB-encoded tables](#srgb-encoded-tables)). The peak is the most frequent miss, as for the X100V and Z6 III above.

`main` b012705d (2026-11-12: Clarity 0 to +50, Dehaze ±30 and the mask operators of
#1031 among the stages added since f7d7ee9a) is accepted against that baseline on
validation (51 of 51) and holdout (47 scored; the two excluded). The gate scores neutral
renders, so it checks that the stages added since leave the default master alone; the
controls themselves are scored on the family's captures (re-scored on the same build:
Clarity, Dehaze and the masks' Contrast and Color reproduce their sections' tables).

## Measurements

| Question | Result |
| --- | --- |
| Repeatability | Two captures with identical settings are bit-identical (all metrics 0). The reference noise floor is 0. |
| PQ quantisation | One 16-bit PQ code step is 0.0002 stops at graphics white and at 16× it. It is never the limiting tolerance. |
| Graphics white | Camera Raw's PQ output puts graphics white at 203 cd/m². With `HDRMaxValue` = L, the brightest pixel is 2^L × white: 16.0012 at L=4 and 1.99988 at L=1. |
| `HDRMaxValue` | Stops above graphics white. Camera Raw keeps 1, 2.37, 4, 5, 6 and 8. It replaces 0, 0.99, −1 and 10 with +2.30, and uses +2.30 when the key is absent. It writes `+4.00`. |
| HDR limit shape | A roll-off, not a clip. At L=1 the luminance p90 falls from 2.46 to 1.54 (it would be 2.0 if clipped), and the share of pixels above white barely changes (11.37% to 11.31%). |
| Midtones, HDR against SDR | With the same profile, luminance below 0.5 differs by a median 0.001 stop (p99 0.071). From 0.5 to 1.0, HDR is a median 0.074 stop brighter, and above white it extends to the limit. |
| SDR rendition | Each of the seven sliders (`SDRBrightness`, `SDRContrast`, `SDRClarity`, `SDRHighlights`, `SDRShadows`, `SDRWhites`, `SDRBlend`) at +50 or −50 leaves the HDR master bit-identical (on the Z 8 photo for `SDRBrightness`, on a synthetic gray ramp for all seven). The sliders are −100 to +100 (`SDRBlend` too); 150 and −150 read as 0. Values set with HDR off are kept in the returned XMP. |
| Exposure +1 (HDR) | Luminance p50 0.075 → 0.204, p99 4.43 → 11.64, peak 5.16 → 13.11. |
| Highlights −100 (HDR) | p99 4.43 → 1.10, peak 16.0 → 8.41 (channel maximum). |
| Whites −100 (HDR) | p99 4.43 → 2.04, peak 16.0 → 11.65 (channel maximum). |
| HDR camera profile | The Camera Standard HDR DCP with HDR on renders different midtones from Camera Standard (p50 0.117 against 0.075) and peaks lower (channel maximum 3.82, luminance 3.46). |

These settle the XMP contract implemented in stage 2: units, ranges, defaults,
Camera Raw's replacement of invalid values, and the preservation of dormant values.

## Tolerances

The reference is deterministic, so every tolerance is a parity target for the
engine, not a measurement allowance. They are provisional until the frozen family
exists and must not be loosened to pass a candidate.

Comparisons use linear P3 normalised to 203 cd/m², after the same linear-area
reduction on both sides, per photo:

- **Exact contracts:** SDR rendition controls never change the HDR master (bit
  equality of RAWmakase's own HDR output). The rendered peak never exceeds
  2^limit × white, with 0.01 stop of quantisation allowance.
- **HDR tone (validation, then holdout):** for pixels whose reference luminance is
  above 1.0, the median |log2 luminance error| is ≤ 0.15 stop and the p95 is
  ≤ 0.35 stop. The peak is within 0.1 stop of the reference.
- **Below white:** the SDR gate (metric policy 2) applies to the SDR rendition.
  RAWmakase's HDR and SDR renders of one edit must agree below 0.5 luminance as
  closely as Camera Raw's do (median ≤ 0.002 stop, p99 ≤ 0.1 stop).
- **Color:** mean ΔE_ITP ≤ 5 and p95 ≤ 15 (ITU-R BT.2124 units), reported with the
  luminance metrics. Saturated and gamut-edge patches are reported separately.

## Codecs

**JPEG XL encoder.** The plan's Rust-first evaluation found:

- `jxl-encoder` (pure Rust, VarDCT) is AGPL-3.0 or commercial. It is incompatible
  with RAWmakase's MIT licence and was not used or read.
- `zune-jpegxl` (MIT/Apache-2.0/Zlib) is a lossless modular encoder that writes a
  fixed sRGB header. A local spike patched its header to write enumerated color
  encodings and a `ToneMapping` intensity target. PQ and HLG with P3 and Rec.2100
  primaries, and linear P3, all decode as signalled in libjxl 0.12 (`jxlinfo`,
  `djxl`) and jxl-oxide 0.12, losslessly (exact code values). Pure-Rust PQ/HLG
  signalling is therefore feasible.
- Size decides the export path. The 45 MP P3 PQ reference above is 197 MB as 16-bit
  lossless JXL (1.7 s), against 10.2 MB from libjxl at distance 1, effort 7 (19 s).
  The 16-bit TIFF is 273 MB. Lossless-only output is a valid interchange
  fallback, but not a credible replacement for the lossy JXL exports #894 asks for.

Decision, 2026-11-05: no Rust encoder qualified for lossy HDR JXL, and the libjxl
dependency was deferred to #906. #906 then asked for `jixel` to be evaluated first,
and libjxl used only if it didn't fit.

**jixel evaluation (#906, 2026-11-07).** `jixel` 0.5.7 (BSD-3-Clause OR Apache-2.0,
pure Rust, a port of libjxl-tiny with VarDCT and lossless modes) was measured on the
45 MP Z 8 photo above. It was rendered with Adobe Standard, `HDRMaxValue` 4, as
16-bit PQ and HLG masters in Display P3 and Rec. 2020 and encoded from the same
samples. cjxl 0.12 (distance 1, effort 7) was the size and quality oracle. Decoding
used libjxl 0.12's `djxl` and jxl-oxide 0.12.6. Errors are the stage 1 metrics of the
decoded light against the master's: linear P3, graphics white 1 (203 cd/m²), "above"
meaning luminance above white, "saturated" above white with one channel at least
twice another. They are per pixel at full resolution, and after a 4× linear area
reduction where marked. Encode times are on one Apple-silicon Mac (jixel with 16
threads, cjxl with its default).

| P3 PQ, 8256×5504 | Size | Encode | Above white, median / p95 (stops) | Saturated p95 (stops) | ΔE_ITP mean / p95 | ΔE_ITP mean, 4× |
| --- | --- | --- | --- | --- | --- | --- |
| Lossless (zune) | 197 MB | 1.7 s | exact | exact | 0 | 0 |
| cjxl d=1, e7 | 10.9 MB | 9.1 s | 0.005 / 0.028 | 0.031 | 6.2 / 17.0 | 2.57 |
| jixel d=1 | 8.0 MB | 2.9 s | 0.006 / 0.034 | 0.037 | 7.4 / 19.5 | 3.00 |
| jixel d=0.82 (quality 92, the export) | 9.1 MB | – | 0.006 / 0.032 | 0.035 | 6.9 / 18.1 | 2.65 |
| jixel d=0.6 | 11.6 MB | 2.7 s | 0.006 / 0.027 | 0.031 | 6.0 / 16.0 | 2.14 |

- **Size and speed.** At distance 1 jixel's file is 0.73× cjxl's and its error a
  little larger. At quality 92, the export's default, it is 0.84× the size and between
  cjxl's d=1 and jixel's d=0.6. At d=0.6 it matches cjxl's d=1 at 1.06× the size. It
  encodes 2–3× faster than cjxl e7. Rec. 2020 gives the same numbers to 0.001.
  The full-resolution ΔE_ITP is dominated by the photo's shadow noise for both
  encoders; the 4× reduction shows what remains.
- **Signalling.** `jxlinfo` reads P3 or Rec. 2100 primaries, PQ and 10,000 nits. With
  RAWmakase's header, it reads HLG and 1,000 nits. `djxl` and jxl-oxide decode PQ
  files to the same light (ΔE_ITP mean 6.87 and 6.82).
- **HLG is wrong as jixel 0.5.7 encodes it.** Its HLG input is linearised with the
  inverse OETF alone, as scene light 0–1, where libjxl expects display light at the
  intensity target (the OOTF, gamma 1.2 at 1,000 cd/m²). Both decoders then give back
  light 1.96 stops dark above white (cjxl's HLG file: 0.0016). XYB holds absolute
  light, so RAWmakase encodes an HLG export's display light as PQ, with the HLG
  intensity target, and replaces the header with one that says HLG. jixel's header is
  first checked against the one RAWmakase writes for that PQ frame, and refused if it
  differs. Through the export path at quality 92, HLG in P3 and Rec. 2020 is 9.1 MB, 0.002
  stop above white (median; p95 0.031), saturated p95 0.040–0.041, peak exact (`djxl`).
- **jxl-oxide and lossy HLG.** jxl-oxide clips XYB's light, in BT.709 primaries, to
  the intensity target before converting it to wider primaries. At HLG's 1,000 cd/m²
  a saturated Rec. 2020 highlight near the peak reads back clipped (a red at 855
  cd/m² as 581), where `djxl` gives it back; the codestream is the same at any
  intensity target. It also gives NaN for about 8,500 of the photo's pixels, as it
  does (15,400) for cjxl's own lossy HLG file. Both are decoder limits, not the
  encoder's. RAWmakase's reader is jxl-oxide, so its own lossy HLG exports read back
  that way.
- **Gain maps.** RAWmakase's `jhgm` writer wraps jixel's codestreams: an 8-bit sRGB
  base and a gray map, both lossy at the same distance. At quality 92 the file is
  10.3 MB, against 74 MB lossless (a 67 MB base and a 7 MB map). The map is 0.85 MB,
  within 2 codes at p95 (0.03 stop of its 3.75-stop range) and 3 at p99. `jxlinfo`
  reads the bundle (version 0, 61-byte metadata, the map's codestream), and `djxl`
  decodes the base and the map. jixel's own gain-map writer was not needed.
- **Dependency hygiene.** It has no dependencies with `default-features = false`, no
  build script and no C. Its licence is in cargo deny's allow-list. It needs Rust
  1.94, and the workspace's MSRV is 1.98.1. The app binary grows 3.6 MB stripped
  (51.8 to 55.4 MB, macOS arm64). Its `unsafe` was skimmed, not audited
  ([dependencies](../dependencies.md)).

Verdict: jixel fits, with the HLG workaround. Lossy JPEG XL (HDR PQ and HLG, gain
maps, SDR) is exported through it, at the Export dialog's quality; lossless stays
on zune. libjxl is not added.

**Gain-map bundle.** libjxl's `lib/extras/gain_map.cc` defines the `jhgm` box:
a version byte (0), a big-endian u16 size and the ISO 21496-1 metadata, a u8 size and
a bit-packed `ColorEncoding` for the alternate rendition, a big-endian u32 size and a
Brotli-compressed ICC, then the gain map as a naked codestream (the rest of the box).
The writer and reader need no libjxl. The map's codestream comes from the same
encoder as the base image: zune for a lossless export, jixel for a lossy one.

**Independent oracles available locally:** libjxl 0.12 (`cjxl`, `djxl`,
`jxlinfo`), jxl-oxide, libultrahdr 2.0.2 (`ultrahdr_app`: ISO 21496-1 and Adobe
gain-map JPEGs), libheif 1.23 (`heif-enc`: PQ/HLG HEIC with CICP), and exiftool.
They are used for fixtures and validation only; none is a runtime dependency.

## HDR rendering

Measured with Camera Raw 18.7 on synthetic gray-ramp DNGs (`probe_dng.py`, 192
patches over 14 stops, a linear embedded profile unless stated), captured as P3 PQ
16-bit through `hdr_reference.py`, graphics white 1. Probe sets are local; their
results are below and in the engine's measured tables.

**Scene tone stage.** With a linear profile the default HDR render is the scene
itself from 0.5 up (to 0.004 stop), with the SDR default black point's toe below,
at sensor whites 1, 4, 16 and 64 and limits 1 to 8. The limit rolls off only at the
top: scene 16 renders as 15.84 at limit 4; peaks above 49.26 are PQ's 10,000-nit
ceiling, not the limit. Exposure ±1 and ±2 are gains. Blacks −100 to +100 match the
SDR render below 0.25 (0.001 stop) and leave values above white alone. Negative
Whites is a gain over scene value, the same at sensor whites 4, 16 and 64, photo
maxima 0.5 to 8 and limits 2.3 and 8. Positive Whites follows the photo
([Whites](#whites)). Highlights and Shadows depend on the photo (Highlights −100
holds a ramp at 0.25–0.28 above 0.3); they were measured on photos instead
([Highlights and Shadows](#highlights-and-shadows)). Contrast follows the photo through
its pivot only ([Contrast](#contrast)).

**Ordinary profile curves.** Camera Raw does not extend an ordinary (SDR) profile's
curve by the DNG SDK's slope rule or the overrange rule. Measured on the ramp:

- Curves that never rise above the identity (linear, x^1.1, x^1.25, x², a knee of
  slope 0.5 then 1.5) render as the identity in HDR, ignoring the curve.
- Any brightening curve renders close to one common extension above white: at scene
  1.2 the ACR3 curve and 57 camera-matching curves render between 3.4 and 3.6 (the SDR
  curve gives 1). Curves that render brighter upper midtones render lower highlights.
- Absent and explicit ACR3 curves render identically, and the result does not depend
  on the sensor's white (white +2 against +4 agree).
- Gamma curves without a toe (x^0.6 to x^0.9) and steep filmic curves depart from
  the camera curves' extension: x^0.9, nearly the identity, renders scene 0.43 as 0.89.

RAWmakase renders the ACR3 curve's HDR extension as measured, and other curves as it
times a gain linear in the curve's log2 ratio to ACR3 at twelve inputs and at the
pixel's input, with weights per scene value fitted on the 58 camera-matching curves
(from 9 makers' installed DCPs, captured as probe curves only). Left out one at a
time, 52 curves have a median error above white of 0.05 stop or less; the worst
sample is 0.27 stop (Panasonic Cinelike V2). A curve whose twelve ratios are more
than 4 (Mahalanobis) from the fitted curves' is refused: that excludes the toeless
gammas and steep filmic curves the fit misses, and two of the 58.

**HDR profiles.** The DNG SDK rule (overrange encoding, RGBTone on encoded values,
slope extension above encoded 1, 3D tables on encoded values) renders Camera Standard
HDR within 0.01 stop median above white on six of six photos.

### Tone curves

Measured on gray ramps (sensor white +4 stops, a linear and the ACR3 profile curve,
HDR limits 2, 4 and 8), on the color patches of [Looks](#looks), and on the twelve
photos of [Validation](#validation), through point curves and parametric settings in
the sidecar (`ToneCurvePV2012`, `Parametric*`).

- **Point curve.** Below white, the master curve renders exactly as in SDR on
  sRGB-encoded values (to 0.001 stop), also between 0.5 and white, where HDR's input
  differs from SDR's. Above white it continues along its slope at the last point, in
  the encoding a look's curve works in, and that slope is the natural spline's own
  derivative there before clamping: 1.33 for a curve through (128, 100), which
  brightens highlights; −0.054 for one through (230, 255), which overshoots white and
  so takes scene 15 down to 0.89. Nine curves (S curves, brightening, darkening,
  lifted and crushed blacks, knees, clips) render within a median 0.004–0.046 stop
  above white up to scene 16, worst 0.05, but for curves that end much steeper than
  the identity: Camera Raw holds their output back far above 16 (a curve through
  (128, 100) renders scene 11.8 as 25.8; the rule gives 31.2, 0.27 stop). Above
  scene 16, Camera Raw drifts toward the input, as for looks.
- **Parametric curve.** Its regions and splits are laid over black to four stops
  above white: the SDR curve over 0–1, scaled to the encoding of 16. Nine settings
  (each region ±50, Highlights +100 with its split at 60) render within a median
  0.016 stop, worst 0.063, below and above white; an axis to 22.6 or 32 is worse
  (median 0.07 and 0.13 above white). Values above 16 are left alone.
- **Order and limit.** The parametric curve applies before the point curve, as in SDR
  (an S curve with Lights +50: median 0.002 stop; the other order 0.20). Neither
  depends on the HDR limit (limits 2 and 4 as 8, within 0.05 stop below the limit's
  roll-off).
- **Color.** On the color patches, an S curve's and Highlights +50's effect matches
  Camera Raw's to a median 0.015 stop or less (p95 0.040) at saturations 0.3 and 0.6,
  ΔE_ITP 1.0 or less. At 0.9 the patches differ by ΔE_ITP 24 without a curve too
  ([Open](#open)).
- **Channel curves.** A channel's own curve renders by the master curve's rule, after
  it, on that channel of encoded ProPhoto RGB, as in SDR: up to white as in SDR, then
  along its end slope. Measured on the gray ramp (linear profile, HDR limit 8) through
  a red curve through (128, 160) and a blue curve through (128, 100), read in ProPhoto
  RGB: within 0.03 stop from white to scene 8 (median 0.004–0.025), and the other
  channels stay the scene's. Camera Raw holds a channel's output at 16: the blue
  curve renders scene 7.9 and 11.8 as 16.003. Above scene 8 Camera Raw's red drifts
  toward the input, as its master curves do (0.09 stop at 11.8, 0.26 at 15). An
  earlier reading of the same captures in Display P3 took red's P3 clipping at 0 for
  the curve's own output (red at scene 11.8 is 4.59 in ProPhoto). An identity channel
  curve leaves its channel alone (not measured: in SDR it is a no-op). Refine
  Saturation other than 100% and a curve whose last point is left of white stay
  refused (not measured).
  On the twelve photos of [Validation](#validation) (Adobe Standard, limit 4) a red
  curve through (128, 150) and a blue curve through (128, 112) keep the median and p95
  above white within the tolerances wherever the default render does (median
  0.007–0.074 stop), and ΔE_ITP as by default; the peak does not: the Z50 II's brightest
  block is +0.192 stop (default +0.082) and the Z 8's +0.109 (+0.078).
  SDR renders do not change: builds of the change and of the main commit it was made on
  rendered 46 raw files (40 local copies and 6 dataset photos) with five sidecars (none,
  channel curves, band Luminance with Saturation and Vibrance, and two HDR edits'
  SDR renditions) to identical pixels, 229 of 229.
- **Photos.** A soft S curve with Highlights −20, Lights +15, Darks +10 and Shadows −10,
  and a brightening curve through (128, 160), Adobe Standard DCPs, HDR limit 4, score
  as the default render does on the same photos: median above white 0.004–0.076 stop,
  and the same eight of twelve pass every tolerance. The four that fail fail by the
  reasons under [Validation](#validation) (the Panasonics' p95 0.24–1.48 and ΔE_ITP,
  the X100V's rebuilt highlight peak +0.22–0.24, the Pentax's ΔE_ITP); the Z6 III's
  peak, +0.108 by default, is +0.056 and +0.070.

**Steep curves above 16 times white (2026-11-12).** Camera Raw 18.7 holds a point
curve's output back above 16 times white: in the look curve's encoding its output
follows the curve's slope extension up to the encoding of 16 (1.953) and then rolls off
toward 2.272 (49.26 times white), which curves through (90, 110) and (180, 255) reach
by scene 8 at HDR limit 8, as does the Fujifilm HS20EXR's profile curve. RAWmakase
holds the master curve's output so (`hdr_curve::hold`: an exponential approach to 2.272
from the encoding of 16, with the slope continuous). Fitted on the curve through
(128, 140) and (220, 255), it renders the earlier ramp's steepest curve, through
(128, 100), at scene 11.8 as 26.3 against Camera Raw's 25.8 (0.027 stop; the slope
alone 31.2, 0.27 stop), and the other eight curves as before (within 0.06 stop). It
acts only on outputs above 16, which HDR limits of 4 or less roll off anyway: the
twelve photos' brightening-curve captures score identically with and without it.
A channel's curve is still held at 16. (Above scene 16 it isn't, [measured later](#curves-above-white).)

**Refine Saturation and curves that end left of white (2026-11-12).** Camera Raw 18.7
rendered gray and color patches (saturations 0.3, 0.6 and 0.9, 0.125 to 8 times white,
a linear profile, HDR limit 8 and SDR) through an S curve and a brightening curve at
Refine Saturation 0 and 50, and four master curves and a red curve whose last point is
left of white. Scores are the edit's effect against Camera Raw's (luminance, median /
p95 stops) and the color error it adds to the base render's (mean ΔE_ITP), HDR and SDR
on the patches below 0.9, and HDR above white ([Decisions](#decisions)).

- **Refine Saturation.** SDR's rule on the master's encoded values, without its bound at
  white, scored against the S curve alone: at 0, 0.003 / 0.156 stop and +1.5 ΔE_ITP
  below white and +2.3 above, where the SDR rendition is 0.002 / 0.120 and −0.9; at 50,
  0.001 / 0.072 and +0.6 (+1.3 above) against 0.001 / 0.054 and −0.4. With SDR's bound
  kept, light above white loses its color (+20.8 and +53.3). Refused.
- **Curves that end left of white.** Camera Raw's HDR render doesn't hold such a curve's
  value, as SDR does: it continues from the last point along its slope there, below
  white too (a curve through (0, 0) and (200, 200) is the identity), as the master
  curve continues past white. That rule renders Camera Raw's ramp within 0.03 stop up to
  16 times white; above, Camera Raw holds steep curves back (scene 16 through (90, 110)
  and (180, 255) renders 49, the rule 357). On the patches: through (128, 140) and
  (220, 255), 0.008 / 0.166 stop and +2.8 ΔE_ITP below white against SDR's 0.002 /
  0.116 and +1.7, and 0.034 / 0.238 (+7.8) above; through (90, 110) and (180, 255),
  0.016 / 0.893 and 0.822 / 2.419 above white. Refused.

**Refine Saturation from 50% renders (2026-11-13).** Scored as the control's own effect,
the S curve at Refine Saturation 0 or 50 over the same curve at 100 (photos and patches),
with SDR's rule on the master's encoded values, its bound at black kept and its bound at
white dropped (`hdr_curve::refine_saturation`); effect error median in stops below
white, HDR / SDR, HDR above white, and ΔE_ITP added, HDR / SDR (patches below 0.9 of
white in Camera Raw's SDR base):

| Setting | Captures | Below white | Above white (allowed) | ΔE_ITP added | |
| --- | --- | --- | --- | --- | --- |
| 0% | six photos | 0.001 / 0.001 | 0.001 (0.011) | −0.02 / −0.10 | passes |
| 0% | patches, limit 8 | 0.002 / 0.001 | 0.001 (0.011) | −0.06 / −1.90 | misses on color |
| 50% | patches, limit 8 | 0.001 / 0.001 | 0.001 (0.011) | −0.09 / −0.93 | passes |

Without the bound at black too, 0% on the patches adds +0.01; keeping each channel's
ratio to the luma instead of its difference, in the encoding or in linear light, adds
+2.5 / +2.2 on the photos. Camera Raw's HDR Refine Saturation changes the patches' color
about twice as much as its SDR one (ΔE_ITP 6.70 against 3.59 at 0%), and RAWmakase's
about 1.3 times Camera Raw's in both; at 0% the master's S curve is already nearer
Camera Raw's color than the SDR rendition's, so Refine Saturation brings it no nearer.
The earlier photo figures (0.026 / 0.016, +2.22 / −0.60) scored the edit against the
photo's base render, so they carried the S curve's own error. Decision: Refine
Saturation renders in the master from 50% to 100%, on the CPU and the GPU's HDR preview;
below 50% it stays refused.

**Curves that end left of white render (2026-11-13).** Rendered by the master's own
curve (`HdrPointCurve`: the spline up to its last point, then along its end slope, held
above 16 as other curves) and scored on the six photos of [the last
refusals](#the-last-refusals-on-photos-2026-11-13) by the [acceptance rule](#decisions)
(effect error median / p95 in stops, ΔE_ITP added, medians over the photos), the two
captured curves score better than the emulation in that table:

| Curve | Value at white | Below white, HDR / SDR | Above white (allowed) | ΔE_ITP added | |
| --- | --- | --- | --- | --- | --- |
| (0, 0) (128, 128) (230, 240) | 1.051 | 0.001 / 0.001 | 0.008 (0.011) | +0.07 / +0.03 | passes |
| (0, 0) (128, 140) (220, 255) | 1.176 | 0.001 / 0.001 | 0.017 (0.011) | +0.30 / +0.10 | misses |

"Value at white" is the curve continued from its last point, at white, in the curve's
encoding. The slope is Camera Raw's: scaling it by 0.97 or 1.03, from the last point or
above white only, or bending it down above white, puts both curves 0.024–0.070 stop off
above white. On the synthetic gray and color patches (HDR limit 8) the rule renders a
curve through (0, 0) and (200, 200) exactly, as the identity Camera Raw renders; (230,
240) is 0.010 stop off above white (median), (220, 255) 0.029 and (90, 110) (180, 255),
which reaches 1.50, 0.059. Decision: a curve whose last point is left of white renders
in HDR when its continuation reaches at most 1.06 at white
(`hdr_curve::LEFT_END_MEASURED`; the two photo curves' errors put the allowance at about
1.09), master and channel curves alike; steeper ones stay refused. The GPU port reads
where each curve's extension starts.

**Levels.** RAWmakase's black point, white point and midtone have no Camera Raw
counterpart to measure. Decision: they render in HDR as Camera Raw renders a point
curve of the same shape, by the rule above: as in SDR up to white, then along the
slope at white, 1 / (midtone (1 − black)); a white point below white leaves a slope of
0, as Camera Raw's curve through (230, 255) holds white (0.89 by scene 15).

**Curves unlike the family (2026-11-12).** Of the DCPs installed with Camera Raw 18.7,
two have a curve [`hdr_tone`]'s family refuses: the Fujifilm FinePix HS20EXR's and
HS30EXR's Adobe Standard (Mahalanobis distance 4.22, the limit 4). Camera Raw rendered
the HS20EXR's curve on gray and color patches (HDR limits 8 and 4, and SDR). The fitted
extension renders them 0.013 / 0.095 stop and 2.49 mean ΔE_ITP from Camera Raw below
0.9, and 0.067 / 0.160 above white (scene 16: 63 against Camera Raw's 49), where the
SDR render is 0.005 / 0.043 and 1.00. They stay refused.

### Curves above white

Measured on 2026-12-31 with Camera Raw 19.1 on gray ramps (240 levels, sensor white +4
stops, also with Exposure +1.5; linear profile curve, HDR limit 8) and on the color
patches of [Looks](#looks), through `ExtendedToneCurvePV2012*` in the sidecar.

- **Scale.** 255 is white and 500 is four stops above it: `hdr_look::encode` takes 16 times
  white to 1.9608, which is 500 / 255. It is the parametric curve's axis, too.
- **Shape.** The natural cubic spline through the points, in that encoding, continued
  along its slope at the last one. Seventeen curves, with ends at 90, 300, 400 and 500, lifted
  and crushed blacks and two or more points, are within 0.0013 stop of it between their
  points and beyond them, but for one crushed to black (0.004). Nothing holds the
  spline between its points: not white (a curve through (128, 220) overshoots it by 0.026
  stop, in `ToneCurvePV2012` as well) nor 500 (one through (200, 480) by 0.9 stop).
- **Precedence.** With an extended master curve in the file, `ToneCurvePV2012*` changes
  nothing, the ordinary channel curves included, with HDR on or off. An extended channel
  curve without an extended master one changes nothing.
- **HDR off.** The extended curve cut at white, exactly (0.00005 of the encoded value);
  the 16 points Camera Raw writes beside it are up to 0.016 off.
- **Beyond 500.** A curve with a coordinate of 600 renders as none at all.
- **Channels.** By the same rule, after the master curve. Up to an input of 500 a channel's
  output stays within 500 (16 times white); above it the curve goes on along its slope, unless
  it was held there: (0,0) (128,90) (255,255) renders 16 at every scene value from 8 up,
  (0,0) (120,170) (300,360) (500,500) renders 21.1 at 24 and 31.2 at 40.
- **RAWmakase against it.** Gray within 0.011 stop on all curves (0.004 without one), CPU
  and GPU alike, but for the edge of a crushed black (up to 0.05). Colors that Camera Raw's
  Rec.2020 file can hold: median 0.004 stop or less, as without a curve.
- **Masks' curves** weren't measured above white, where they can have no points. Between
  theirs they aren't held at white in HDR either, as `ToneCurvePV2012` isn't.

The `ToneCurvePV2012*` Camera Raw writes beside it is the extended curve cut at white, to
rounding: its points up to 255 where one lies there, else 16 even ones.

### Presence

Measured on five validation and holdout photos (Nikon Z 8, Z f and Z5 II, Sony A7R III,
Canon 850D; Adobe Standard DCPs, HDR limit 4) with Texture +50, Clarity +50 and Dehaze
±30, in HDR and in SDR. The effect is each render's luminance against the same photo's
default render, ours against Camera Raw's, in stops (8× linear blocks).

| Slider | SDR effect error, median | HDR effect error, median | HDR tolerances (above white median / p95, peak) |
| --- | --- | --- | --- |
| Texture +50 | 0.001–0.027 | 0.001–0.029 | all pass but the 850D's peak, +0.108 (its default +0.025) |
| Clarity +50 | 0.07–0.54 | 0.08–0.55 | A7R III 0.47 / 0.53; Z 8 p95 0.85, peak +0.70; Z f peak +0.39; 850D peak −0.30 |
| Dehaze +30 | 0.08–0.19 | 0.09–0.19 | A7R III p95 0.52 |
| Dehaze −30 | 0.04–0.24 | 0.04–0.26 | A7R III 0.70 / 1.07, peak +0.99 |

- **Texture renders in HDR.** It works on the camera's samples before tone, and its
  HDR effect matches Camera Raw's as closely as its SDR effect does; median and p95
  above white are within the tolerances on all five photos, and the 850D's brightest
  block is 0.008 stop past the peak tolerance.
- **Clarity and Dehaze stay refused.** Their SDR operators already depart from Camera
  Raw's effect by up to 0.54 and 0.24 stop median on these photos, and in HDR they
  fail the tolerances on four photos (Clarity) and one (Dehaze, by up to 1.07 stop
  at p95). They need their SDR parity first.

Re-examined on 2026-11-11 under the [acceptance rule](#decisions), with RAWmakase's
SDR operators unclipped in HDR and the same captures (CC0 copies of the five photos
from raw.pixls.us, checked against the family's hashes). The effect error in stops,
median / p95 over the blocks, then the median over the photos, and the mean ΔE_ITP of
the edited renders; below white is where both of Camera Raw's renders are below white,
above white where its HDR base is:

| Setting | HDR below white | SDR below white | HDR above white | ΔE_ITP HDR / SDR (added to the default's) |
| --- | --- | --- | --- | --- |
| Clarity +50 | 0.177 / 0.619 | 0.176 / 0.616 | 0.064 / 0.233 | 8.8 / 8.5 (+7.9 / +7.6) |
| Dehaze +30 | 0.097 / 0.305 | 0.096 / 0.305 | 0.072 / 0.183 | 6.7 / 5.7 (+4.7 / +4.1) |
| Dehaze −30 | 0.116 / 0.225 | 0.115 / 0.225 | 0.037 / 0.066 | 6.0 / 5.9 (+5.1 / +5.0) |
| Texture +50 (renders) | 0.005 / 0.074 | 0.005 / 0.074 | 0.002 / 0.058 | 2.9 / 1.9 (+1.0 / +1.0) |

"No worse" is taken as within 0.01 stop of SDR's error below white (the same operator
renders both there; the 0.001–0.003 stop between them is the HDR and SDR default
renders' own difference) and within 1 ΔE_ITP, about one just-noticeable difference, of
the color error SDR's render of the control adds to its default render's. Clarity and
Dehaze ±30 are within both, and their HDR error above white is below SDR's below it.
The SDR operators' own gap stays (Clarity's median error is above that of leaving it
out on these photos, 0.146 over the whole frame, in SDR as in HDR).

**Decision, 2026-11-11: Clarity from 0 to +50 renders in the HDR master** by the SDR
operator, unclipped; negative Clarity and Clarity above +50 stay refused until photos
are captured there. Dehaze from −30 to +30 renders too, by the same measurements (since 2026-11-12). SDR
renders don't change: the change is in the HDR master's checks
only (`model::hdr::check_recipe`, and the GPU's HDR eligibility, which checks the
recipe as edited and the resolved one without adding a look's settings again), which
SDR renders never call. The GPU's HDR preview renders Clarity as the CPU
master does (`gpu_develop_matches_cpu_hdr_master`).

Wider ranges, measured on 2026-11-12 with Camera Raw 18.7 captures of the twelve photos
of [Validation](#validation) at Clarity −50 and +100 and Dehaze ±100 in HDR and SDR (by
the same measure, median over the twelve; ΔE_ITP added to the default render's):

| Setting | HDR below white | SDR below white | HDR above white | ΔE_ITP added, HDR / SDR | Result |
| --- | --- | --- | --- | --- | --- |
| Clarity −50 | 0.051 / 0.267 | 0.049 / 0.252 | 0.022 / 0.274 | +1.5 / +1.3 | refused (p95 0.015 over below white; above white past SDR's p95) |
| Clarity +100 | 0.441 / 1.616 | 0.389 / 1.604 | 0.128 / 0.451 | +17.6 / +15.4 | refused |
| Dehaze +100 | 0.356 / 1.656 | 0.354 / 1.655 | 0.244 / 0.646 | +17.8 / +17.6 | renders |
| Dehaze −100 | 0.393 / 1.131 | 0.316 / 1.128 | 0.198 / 0.383 | +21.7 / +17.2 | refused |

**Decision, 2026-11-12: Dehaze renders in the HDR master from −30 to +100**; Dehaze
below −30 stays refused, as do negative Clarity and Clarity above +50. Between the
measured settings the operator is the same, so +30 to +100 renders as both ends do.

**Negative Clarity, 2026-11-12.** Clarity −50 missed by its p95 below white (0.267
against 0.252) and above white (0.274). The difference is beside light above white:
far from it Camera Raw's HDR and SDR effects agree (median 0.000–0.001 stop) as
RAWmakase's do, but within a few percent of the frame of light above white Camera
Raw's HDR effect is stronger than its SDR one, both on the dark side it lifts (Sony
A7R III, 1–2 stops under white: +0.53 against +0.24) and on the light side it pulls
(Nikon Z 8, just under white: −0.53 against −0.26), while RAWmakase's HDR and SDR
effects there were nearly the same. White compresses that local contrast in SDR; in
HDR it is not. RAWmakase's HDR master therefore multiplies Clarity's gain by 1.5 within
1.6% of the long edge of light above scene level −1 (softened over half that distance;
`local_tone::HDR_CLARITY_NEAR_GAIN`), on the cells of the gain field the GPU reads too.
Fitted on the twelve photos (gains 1.3, 1.5 and 1.8 and levels −1, −0.5 and 0 tried;
1.5 and −1 leave the most margin):

| Setting | HDR below white | SDR below white | HDR above white | ΔE_ITP added, HDR / SDR |
| --- | --- | --- | --- | --- |
| Clarity −50 | 0.051 / 0.256 | 0.049 / 0.252 | 0.013 / 0.241 | +1.4 / +1.3 |
| Clarity +50 (five photos) | 0.177 / 0.619 | 0.176 / 0.616 | 0.087 / 0.202 | +7.9 / +7.6 |
| Clarity +100 | 0.447 / 1.671 | 0.389 / 1.604 | 0.154 / 0.461 | +18.5 / +15.4 |

**Decision, 2026-11-12: Clarity renders in the HDR master from −50 to +50**, stronger
beside light above white; beyond ±50 it stays refused (+100 is 0.06 stop further from
Camera Raw below white than SDR, away from light above white, where the HDR master and
the SDR rendition render alike). SDR renders don't change: the weight is read only for
a map built for an HDR master (`local_tone::Sliders::hdr`); 48 of 48 renders of 24
photos at Clarity −30, in SDR and as an HDR edit's SDR rendition, are bit-identical to
`main`'s.

**Clarity +100 and Dehaze −100, 2026-11-12.** Both stay refused after these attempts:

- **Clarity +100.** RAWmakase's SDR operator gives a third to a half of Camera Raw's
  effect at +100, in SDR too (deep shadows of the Canon 850D photo: 0.76 stop against
  1.96; its SDR error there 1.18). SDR's shoulder compresses Camera Raw's SDR effect on
  bright midtones, which keeps the SDR error small there; its HDR effect isn't
  compressed (Nikon Z 8, two stops under white: 1.78 stop in HDR against 0.91 in SDR),
  so a too-weak operator is further off in HDR wherever the effect is large. It needs
  the SDR operator's parity at +100 first.
- **Dehaze −100.** Below white Camera Raw's HDR darkening of bright midtones lies
  between its SDR one and RAWmakase's HDR one. On the twelve photos (below white HDR
  0.393 / 1.131 against SDR's 0.316 / 1.128): the SDR rendition's effect below white is
  worse (0.401–0.432 median), a uniform strength of 0.7–0.9 or 1.1–1.25 is worse
  (0.346–0.506), as is a strength falling from the shadows to white (0.447–0.483);
  darkening by luminance instead of by channel comes closest (0.360 / 1.134 below,
  0.124 / 0.333 above white) but adds more color error (+24.9 ΔE_ITP against SDR's
  +17.2).
- **Clarity +100, further attempts (2026-11-12).** Binned by the default render's
  level, Camera Raw's HDR Clarity +100 lifts upper midtones more than its SDR one
  (median +0.81, +0.40 and +0.35 stop at levels −2 to −1.5, −1.5 to −1 and −1 to −0.5
  stops, against +0.66, +0.15 and −0.04), then nothing from half a stop under white;
  RAWmakase's HDR lift there is its SDR one (+0.31, +0.11, +0.02), and elsewhere its
  HDR and SDR errors are the same. An HDR gain on the operator growing from +50 (×0.8:
  below white 0.426 / 1.494; ×1.3: 0.490 / 2.127; ×1.6: 0.541 / 2.701, against SDR's
  0.389 / 1.604) and reading the operator's level weights as if each level were 0.5,
  1 or 2 stops lower (0.486 / 1.766, 0.516 / 1.810, 0.551 / 1.834) all miss. Camera
  Raw's added lift isn't monotonic in level, so it isn't a tone adjustment either.
  Captures at +75 (and Dehaze −50, −70) are prepared to test whether part of the
  range passes.

**Clarity +75, Dehaze −50 and −70, 2026-11-13.** Camera Raw 18.7 rendered them on the
twelve validation and holdout photos, HDR (limit 4) and SDR, frozen into the family
(dataset d761c42, 1467 jobs). Scored by the Decisions rule with today's operators
(median over photos; below white HDR against SDR, med / p95 stop; above white; ΔE_ITP
added):

| Setting | HDR below white | SDR below white | HDR above white | ΔE_ITP added HDR / SDR | |
| --- | --- | --- | --- | --- | --- |
| Clarity +75 | 0.339 / 1.272 | 0.299 / 1.223 | 0.115 / 0.341 | +13.5 / +11.4 | refused |
| Dehaze −50 | 0.198 / 0.627 | 0.189 / 0.627 | 0.085 / 0.166 | +8.8 / +8.5 | renders |
| Dehaze −70 | 0.261 / 0.842 | 0.243 / 0.841 | 0.128 / 0.249 | +13.5 / +12.5 | refused |

Dehaze −50 meets the rule with 0.001 stop to spare on the median below white; −70
misses it there by 0.008 (its p95, above white and color pass). Clarity +75 misses
below white (by 0.03 / 0.04) and in color (2.1 ΔE_ITP added beyond SDR's, where the rule allows 1), as
+100 does: the HDR operator's lift of upper midtones is SDR's.

**Decision, 2026-11-13: Dehaze renders in the HDR master from −50 to +100**; below −50
it stays refused. Between −30 and −50, both measured, the operator is the same.
Clarity stays within ±50.

### Looks

Measured on gray ramps (sensor white +4 and +6 stops, a linear and the ACR3 profile
curve, HDR limits 2, 4 and 8) and on color patches (12 hues, saturations 0.3 to 0.9,
0.25 to 8 times white), through synthetic looks read from the sidecar and Adobe Color.

- **Table.** A look's HSV table applies in HDR as the DNG SDK applies an HDR
  profile's: a table with value divisions looks up overrange-encoded values, linear
  or sRGB-flagged, and a 2.5D table scales linear values. A synthetic table that
  scales value by 1 − 0.3 v over eight divisions renders scene 15.2 as 2.24 (the
  rule gives 2.25) and 0.98 as 0.729 (0.728); a 2.5D scale of 0.8 is a gain of 0.8
  at every value.
- **Curve.** A look's curve applies after the profile's curve, depending only on its
  input (the linear and ACR3 profiles give the same mapping, as do limits 2, 4 and 8).
  It works in an encoding that is sRGB's up to graphics white and
  1 + (a/b) log2(1 + b log2 x) above it (a = 0.19207, b = 0.08544). A curve whose last
  point is white follows itself up to where it lifts its input most, then runs
  parallel to the identity at that lift, at most 16. A curve that never lifts its
  input (one that only darkens) therefore renders as the identity, below white too.
  A curve that ends below white keeps its shape to white and continues along its
  slope. Sixteen synthetic curves (lines, clips, knees, lifted blacks, S curves)
  and Adobe Color's render within 0.063 stop up to scene 15.5, median 0.006. The
  encoding's constants were fitted on four of them; the rest hold within the same
  error. Above 16, Camera Raw holds a curve that ends at white near 16, drifting
  by up to 0.25 stop by scene 32; RAWmakase holds it at 16.
- **Color.** The curve applies RGBTone fashion on encoded values, as in SDR. On the
  color patches the effect of an S curve, a hue-and-saturation table and both
  together match Camera Raw's to a median of 0.009 stop (p95 0.095) and a median
  ΔE_ITP of 1.4 or less at every intensity.
- **Photos.** Adobe Color on the twelve photos, and Adobe Neutral and Adobe Portrait
  on the six validation photos, Adobe Standard DCPs, HDR limit 4, score as Adobe
  Standard does without a look (median above white 0.007–0.081, the same photos
  failing for the same reasons listed under [Validation](#validation)). Adobe
  Neutral's curve never lifts: Camera Raw's HDR render departs from its SDR render
  below 0.5 by a median of 0.02–0.24 stop, and RAWmakase's departs by the same
  amount, to 0.004 stop.

**RGB tables, Profile Amount, B&W and a look's own settings** (2026-11-10). Gray ramps
(sensor white +4, a linear and the ACR3 profile curve, HDR limit 8, to 48 times white)
and color patches through the synthetic looks of `tests/corpus/looks`: RGB tables in
Adobe RGB (gamma 2.2, 3D and 1D), linear ProPhoto, sRGB (Clip and Extend), at amounts
0.5 to 2, and `.cube` looks (identity, creative, a 1D curve); Profile Amount 50%, 150%
and 200%; a B&W look; and looks that carry Contrast and Blacks, Exposure or a
parametric curve beside the same values set as sliders.

- **RGB table.** Camera Raw applies it on overrange-encoded values (DNG 1.7's
  encoding, 16 times white at 1): each channel in the table's primaries is encoded,
  then put through the table's own encoding, looked up, and decoded back. An identity
  table renders every value unchanged up to 48 times white. What a channel encodes
  beyond 1 is added back to the table's output in the overrange encoding: on the 1D
  table that rule gives 0.0009 stop median above 16 (adding it in the table's own
  encoding gives 0.036, adding nothing 1.1). Extend tables render as Clip ones there.
  RAWmakase's renders of all ten RGB looks score 0.0009–0.0023 stop median above
  white (p95 at most 0.046, the Adobe RGB 3D table on the ACR3 curve; the 1D table's
  0.22 p95 is in the shadows, where its SDR render misses as much). On the color
  patches the Adobe RGB and sRGB tables score as the patches do without a look
  (median ΔE_ITP 0.3, the same saturation-0.9 outliers).
- **A look's curve that is the identity** (every `.cube` look's) applies no curve:
  Camera Raw does not hold such a look at 16, as the curve rule above has it. That was
  measured with `.cube` looks; an HSV-table look with an identity curve follows the
  same rule, unmeasured above 16 times white.
- **Profile Amount** renders as in SDR, the table, curve and settings at that amount
  then rendered by the HDR rules: 0.004–0.011 stop median above white at 50%, 150% and
  200% (p95 at most 0.042).
- **B&W look** (an HSV table, an S curve and Contrast +20, black and white): 0.012
  stop median above white, p95 0.093.
- **A look's own settings** render exactly as the same sliders: the look and the
  sliders score the same against Camera Raw (Contrast +40 with Blacks −20: 0.005 median;
  Exposure +0.5: 0.002; the parametric curve: 0.011), so they are added to the user's
  and checked as those sliders are.

Still refused: a look that sets a slider whose HDR rendering isn't measured (Adobe
Landscape sets Highlights; Adobe Vivid's Clarity +10 renders since 2026-11-11), and a
look's split toning.

**A look's split toning (2026-11-12).** Camera Raw 18.7 rendered the synthetic split
look (`tests/corpus/looks/synthetic-split.xmp`: shadows 210° at 40, highlights 50° at
30, balance +20) on gray and color patches (saturations 0.3, 0.6 and 0.9, 0.125 to 8
times white, a linear profile, HDR limit 8 and SDR). RAWmakase's SDR grading pass for
it, in color grading's HDR domain ([Color grading](#color-grading)), renders the
effect on luminance as closely in HDR as in SDR (median 0.003 against 0.002 stop, p95
0.060 against 0.036; above white 0.002), but not its color: on the patches below
saturation 0.9 it moves the master's mean ΔE_ITP from Camera Raw's from 0.24 to 1.79
below white and to 2.94 above it, where the SDR rendition's goes from 0.23 to 1.05.
Camera Raw's HDR split tone is stronger than its SDR one there (its mean change 20.6
ΔE_ITP below white and 25.7 above, against 12.6 in SDR). By the acceptance criterion
([Decisions](#decisions)) a look's split toning stayed refused.

The same shortfall is in the user's Color Grading: on the gray ramp's 24 grading
settings our HDR tint's log is 0.95 of Camera Raw's at white, about 0.9 from twice to
four times white and down to 0.73–0.82 at eight times for some, so the tint fades too
early above white. Widening the domain (16 times white at 1 → 24 or 32) didn't help
(ΔE_ITP added above white 3.11 → 3.31 and 4.58). Strengthening each channel's change
above white instead, its log by 1 + 0.1 × min(stops above white / 3, 1)
(`color_grade_curves::hdr_boost`), gives on the 24 settings ΔE_ITP added 2.57 above
white (3.11 before; 2.78 at 0.2) and luminance 0.0164 stop (0.0175), the same below
white; on the twelve validation and holdout photos' grading captures (a split tone, a
Highlights tint with Luminance +30, a Global tint) the master's mean ΔE_ITP from
Camera Raw falls from 2.46 to 2.32, 2.45 to 2.33 and 2.29 to 2.28, its peak error from
0.042 to 0.020 and 0.041 to 0.029 stop, and its median above white is the same or
better but for the Highlights tint (0.014 to 0.019 stop). With it, a look's split
toning is 0.003 / 0.060 stop below white (SDR 0.002 / 0.036), 0.002 above, and adds
ΔE_ITP 0.6 below white and 1.2 above (SDR 0.5): within the criterion.

Decision, 2026-11-12: an HDR master's color grading takes the boost, and a look's
split toning renders.

**A look's channel curves** (2026-11-21, #949). Camera Raw 18.7 rendered the synthetic
looks `synthetic-channels`, `-channels-curve` and `-channels-red` (Red lifted in the
shadows, Green with an S, Blue darkened to end at 230; with the S master curve; a Red
curve alone) on the linear-profile gray ramp (sensor white +4, HDR limit 8, and SDR)
and the color patches, at amounts 1 and 2, and with the user's red curve, S curve and
Contrast +50.

- On the color patches the channel curves apply strictly per channel (median 0.0002
  stop, at most 0.0016, below and above white), after the look's master curve (the
  reverse order misses by a median of 0.074 stop below white).
- They apply after the user's point curves, master and per channel, and Contrast:
  composing each setting's own render with the look's map, the setting first gives a
  median of 0.0001–0.0002 stop (0.074–0.17 the other way). In SDR, Exposure too.
- Each channel follows the rule of a look's curve ([Looks](#looks) above): Red and
  Green, which end at white, hold at 16.00; Blue, which ends below it, renders scene 16
  as 10.71 at amount 1 and 7.25 at 2. RAWmakase's renders of the ramp are within a
  median 0.0006–0.004 stop below white and 0.006–0.010 above (p95 at most 0.038) at
  both amounts, with the master curve and the Red curve alone, and a median of
  0.0008 and 0.007 after the user's red or S curve or Contrast +50, at most 0.06.

The renders' values are kept outside the repository; the chart cases are
`look-channels-*` in `tests/corpus/cases.json`.

**On photos** (2026-11-11). The six validation photos of [Validation](#validation)
(Adobe Standard, HDR limit 4) through a `.cube` look (creative), an HSV-table look at
50%, an Adobe RGB RGB-table look at 150% and the B&W look, against Camera Raw 18.7's
renders of the same: every photo but the Panasonic S1M2 meets the HDR tolerances, as
it does without a look.

| Photo | Median / p95 above white (stop), worst look | Peak, worst look | ΔE_ITP mean, worst look |
| --- | --- | --- | --- |
| Nikon Z 8 | 0.056 / 0.087 (B&W) | +0.082 | 3.5 (`.cube`) |
| Nikon Z f | 0.023 / 0.032 (B&W) | +0.133 (`.cube`) | 2.4 (B&W) |
| Nikon Z6 III | 0.020 / 0.149 (table at 50%) | +0.125 (B&W) | 2.3 (B&W) |
| Sony A7R III | 0.040 / 0.075 (B&W) | −0.012 | 1.5 (`.cube`) |
| Canon 850D | 0.037 / 0.057 (B&W) | +0.034 | 2.1 (B&W) |
| Panasonic S1M2 | 0.095 / 0.762 (`.cube`) | −0.056 | 39.9 (`.cube`) |

The S1M2 fails as its neutral render does (an SDR gap of that body). The Z6 III's peak
misses as its neutral render's does (+0.108). The Z f's `.cube` peak is one saturated
channel: its luminance peak is within 0.012 stop (2.565 against 2.543), the channel
3.92 against 3.58.

The remaining color patches: the `.cube` creative and hue-rotation looks, the tables at
50% and 200% and the 1D table score as the patches do without a look (median ΔE_ITP
0.2–0.7). Two looks miss on saturation-0.9 patches only, which the tolerances report
apart: the B&W look (median 0.038 stop, p95 0.49; worst at 0.25 to 0.5 times white,
below white, where the saturation-0.9 patches miss in SDR too) and a B&W `.cube`, whose
saturation-0.9 red and magenta patches, far outside its sRGB table's gamut, Camera Raw
renders almost black at and above white (up to 16 stops darker; 3 of 216 patches at 8
times white), where RAWmakase renders their gray.

### sRGB-encoded tables

Of the 4,327 DCPs installed with Camera Raw 18.7 that RAWmakase reads, 2,439 have a table
whose value divisions are sRGB-encoded (`ProfileLookTableEncoding` 1): 2,437
camera-matching profiles (Camera Standard, Vivid, Flat and the others, for Sony, Nikon,
Canon, Panasonic, Olympus and OM, Ricoh, Leica, Pentax and Sigma) and two Adobe
Standard profiles (the Leica D-Lux 7's and a Samsung phone's front camera's). 2,430
of them have only a 3D look table (90 × 16 × 16 in 2,394); 27 are named as HDR
profiles (such as the Nikon Z 5 II's Camera Standard HDR).

The only Camera Raw HDR capture of such a profile on a CC0 photo is the gate set's
Leica D-Lux 7 (Adobe Standard, limit 4; 4.9% of its area above white), with its SDR
default render in the SDR corpus. Three renderings of the table above white were
scored on the gate's blocks (luminance error median / p95 in stops, mean ΔE_ITP):

| Rendering | HDR, below 0.9 | HDR, above white | Peak | SDR, below 0.9 |
| --- | --- | --- | --- | --- |
| The value sRGB-encoded past 1, as in SDR | 0.008 / 0.040, 0.39 | 0.005 / 0.007, 0.28 | −0.004 | 0.010 / 0.037, 0.59 |
| The table's change at white as a gain above it | 0.008 / 0.040, 0.39 | 0.005 / 0.007, 0.28 | −0.004 | |
| The overrange rule of HDR profiles | 0.007 / 0.041, 0.35 | 0.005 / 0.007, 0.23 | −0.001 | |

Each is closer to Camera Raw's HDR render than RAWmakase's SDR render is to its SDR
one, and the first two are identical on this photo (its table sees few scene values
above white, before the profile's curve).

Decision, 2026-11-12: an ordinary profile's sRGB-encoded tables render in HDR as in
SDR, the value encoded past 1 by the sRGB curve: the master matches the SDR rendition
below white, and the GPU's HDR preview already applies them so. An HDR profile's
stayed refused: how Camera Raw combines its overrange encoding with an sRGB-encoded
table was not measured.

Camera Raw 18.7 then rendered Nikon's Camera Standard HDR, an HDR profile whose only
table is a 3D sRGB-encoded look table (90 × 16 × 16), on two CC0 photos at limit 4 in
HDR and SDR: the Z50 II's (17% of its area above white) and the Z5 II's (none). Three
renderings of the table were scored on factor-8 pixels against Camera Raw (luminance
error median in stops below white, from 2^-8, and above it; mean ΔE_ITP):

| Rendering | Z50 II | Z5 II |
| --- | --- | --- |
| The sRGB encoding of the overrange-encoded value | 0.007 / 0.001, 0.78 | 0.008, 1.00 |
| The linear value's sRGB encoding, past 1, as an ordinary profile's | 0.007 / 0.002, 0.79 | 0.009, 1.45 |
| The overrange-encoded value, the table's encoding ignored | 0.011 / 0.010, 1.42 | 0.052, 5.16 |
| RAWmakase's SDR rendition against Camera Raw's | 0.005, 0.67 | 0.012, 1.05 |

Decision, 2026-11-13: an HDR profile's sRGB-encoded table looks up the sRGB encoding
of the overrange-encoded value, the first rendering, which is what the overrange path
did with the refusal lifted. It meets the [acceptance rule](#decisions) on both photos
(medians 0.0075 against 0.0085 below white, 0.001 above it, ΔE_ITP 0.89 against
0.86). The other 25 installed HDR profiles with such tables are of the same kind,
camera-matching HDR profiles for Nikon (Camera Standard, Flat and Monochrome HDR) and
Panasonic (Standard, Flat and Monochrome HDR v2) bodies, and render by the same rule.

### Hue above white

Measured 2026-12-09 on the Highlights captures (Lightroom Classic 16.0.1, Camera Raw
19.0.1, Adobe Standard, HDR limit 4, 1/8 size): 13 public photos and 50 private ones
at Exposure 0, and the exposure sweep's 16 at −2 and +2. Hue is the ICtCp hue
angle (BT.2100, graphics white at 203 cd/m²), RAWmakase's minus Camera Raw's, positive
toward yellow, on saturated warm light (red the largest P3 channel, saturation above
0.25) that Camera Raw renders above white; medians over photos of each photo's median.

RAWmakase rendered bright warm light yellower than Camera Raw (orange toward yellow, red
toward orange), more the brighter it was: +1.5° at 1–1.5 times white, +2.7° at 1.5–2.5,
+4.2° at 2.5–4 and +5.8° above 4 at Highlights 0, the same at −100 and +100 (where SWG
puts more of the frame up there). It was neither Highlights nor the sensor's clipping:
the same pixels at Exposure −2, 0 and +2 (Exposure is a gain on the same raw values)
were +0.2°, +1.2° and +7.5° off where Camera Raw renders them at 0.5–1 times white at
Exposure 0, so it followed the rendered brightness. Two stages bend it, both found by
undoing them on RAWmakase's renders and re-applying them other ways (Adobe Standard's
curve is the measured ACR3 extension alone and its table is read from the DCP, so both
undo exactly, to 10^-16):

- **The profile's curve.** RAWmakase applied the ordinary curve's HDR extension DNG
  RGBTone fashion, as SDR does: the largest and smallest channel through the curve, the
  middle one keeping its place between them. Above white the extension rises faster
  than the scene (scene 1 renders at 2.7, 4 at 21), and there RGBTone puts the middle
  channel (green, in warm light) above where the curve takes it. Camera Raw takes each
  channel through the curve above white: RGBTone below half white, each channel's own
  value at white and above, blended between by RGBTone's largest channel
  (`hdr_tone::channels_above_white`), halves the error. Doing so in BT.2020 or P3 in
  place of ProPhoto helps warm light a little more but costs luminance and other hues.
- **The look table.** Above scene value 1, past the table's last value slice, RAWmakase
  held the top slice. With the curve fixed, pixels whose largest channel is at most 1
  were +0.3° off and those above it +3.0°. Fading the table's hue shift out over two
  stops above 1 (`HDR_TABLE_FADE`) removes it; over one stop the brightest light is
  closer still (−0.1° above 2.5 times white at Highlights 0) but +100's luminance above
  white is 0.02 stop further off, over three stops less of the hue is fixed. Fading the
  saturation and value scales too scores the same on these photos (Adobe Standard's top
  slices only shift hue) but is wrong elsewhere, as review found: the saturation fade
  brought the color back into the 912 installed camera Monochrome profiles, which take it
  out in their look table, and both fades move luminance at a given value, so brighter
  light could come out darker (in 6,274 of the 8,808 installed ordinary profiles' tables,
  on saturated colors; the value scale's where a top slice brightens by about 2.5 or
  more). Fading the hue shift alone and keeping the held slice's luminance wasn't
  enough either: near blue, whose ProPhoto luminance weight is 0.00009, keeping it
  multiplied a channel up to 13.5 times (over 1.5 times in 7,478 tables), and the
  profile's curve after reversed brightness (by up to 0.11 stop on installed tables,
  3.8 stops on a review's table shifting hue 60°). So channel by channel the result
  goes from the held one to the hue-unshifted one (`HDR_TABLE_FLOOR`), each channel at
  least 0.45 of the held one: with the two-stop fade no channel then falls as the light
  brightens (0.40 would let one), and brightness keeps its order through any curve
  applied channel by channel. Only linear tables fade, Adobe Standard's, which were
  measured; an sRGB-encoded table, a camera-matching profile's, holds its top slice as
  before ([sRGB-encoded tables](#srgb-encoded-tables)). Through the fade and the curve
  final luminance then falls in no installed table (the per-channel fade on
  sRGB-encoded tables still fell by up to 0.03 stop on two Monochrome filter profiles,
  where the curve is still RGBTone's). On these photos it scores as the full fade: warm
  hue +0.57° at Highlights 0 and luminance above white within 0.01 stop at −100, 0 and
  +100.

On the renders themselves (Highlights 0; +100 with SWG; −100 today's rule):

| Highlights | Rendering | Warm hue | Above 2.5× white | \|Hue\|, every saturated color | Luminance above white | Below white |
| --- | --- | --- | --- | --- | --- | --- |
| −100 | RGBTone, top slice held | +2.33° | +4.37° | 3.83° | 0.199 | 0.104 |
| −100 | channels above white, table faded | +0.87° | +2.33° | 1.80° | 0.181 | 0.104 |
| 0 | RGBTone, top slice held | +2.56° | +5.08° | 3.37° | 0.034 | 0.054 |
| 0 | channels above white, table faded | +0.57° | +1.50° | 1.64° | 0.025 | 0.054 |
| +100 | RGBTone, top slice held | +1.76° | +3.18° | 3.40° | 0.168 | 0.115 |
| +100 | channels above white, table faded | +0.16° | −0.03° | 2.15° | 0.177 | 0.115 |

Luminance is the median absolute log2 difference (stops). Below white nothing changes.
At +100 RAWmakase stays darker than Camera Raw above white (median −0.13 stop before,
−0.16 after): the colors keep more saturation for the same largest channel.

Rendered with the change (79 photos at −100, 0 and +100, and the sweep at −2): warm
light above 4 times white is +1.0° off at Highlights 0 (+5.8° before) and +0.1° at +100
(+3.3°); the brightest 1% of each photo's warm light +0.6° (+5.0°) and −0.6° (+2.2°).
The same pixels at Exposure −2, 0 and +2 are +0.2°, +1.2° and +1.2° off (+7.5° at +2
before). At Highlights 0 the luminance error above white is 0.026 stop (0.035 before).
At +100 the sweep's scores hold on the public photos (validation 0.121 / 0.273 against
0.118 / 0.259 at Exposure 0, holdout 0.090 / 0.192 against 0.090 / 0.172) and the
private photos lose 0.02 stop at the median (0.167 / 0.387 against 0.148 / 0.339 on
their 42 renders with light above white), the darker saturated light above.

### Red Eye

Camera Raw 18.7 rendered a synthetic eye probe (red pupils and glowing pet pupils on
skin and iris, at a quarter of, once and four times their base level, a linear
profile) with Red Eye and Pet Eye at Darken 0, 50 and 100, in HDR at limit 8 and in
SDR. Its HDR correction is its SDR one: each corrected pupil's luminance matches to
about 1% (the brightest red pupil, 0.89 of white in HDR and clipped to 0.28 in SDR,
corrects to 0.320 and 0.319), so the fix works on the scene before tone, as
RAWmakase's does on the camera's samples.

Scored on the pupils' cores (the correction's luminance effect against Camera Raw's,
and mean ΔE_ITP of the corrected pupils), RAWmakase's master is 0.205 stop off at the
median (p95 0.87) against its SDR rendition's 0.221 (p95 1.35); on the red pupils the
mean ΔE_ITP is 32.7 in both. Pet Eye's pupils are black in RAWmakase and 0.0001–0.0005
of white in Camera Raw (0.00052 in HDR, 0.00045 in SDR at the brightest), which is all
of the HDR score's 0.56 higher mean ΔE_ITP over every pupil (33.4 against 32.8). The
SDR operator's own error (its Darken and color fit) dominates both.

Decision, 2026-11-12: Red Eye and Pet Eye render in the HDR master, as in SDR. HDR
files still refuse them, as every retouch.

### HDR files

Measured with Camera Raw 18.7 (Process Version 15.4) on a synthetic 16-bit PQ TIFF in
BT.2020 primaries, with a CICP-tagged ICC profile (9/16/0/1): 25 greys from 0.01 to
40.96 in half stops and four colors, as 64-pixel patches on a 0.18 surround,
captured as P3 PQ. Settings reach Camera Raw only through Open As: an ordinary open
of a TIFF skips Camera Raw, and Camera Raw ignores the file's own and a sidecar's
XMP. Each capture's settings were checked in the XMP Camera Raw wrote. Probe files
and captures are local.

| Setting (HDR on, limit 6 unless stated) | Camera Raw's render, against the file's light |
| --- | --- |
| None | The light, ×1.0028 at every level and on every channel (×1.0002 to ×1.0023 on other files) |
| Limit 2.3 | Each channel clipped at 2^2.3; limit 6 clips only at PQ's 49.26 |
| Exposure ±1, +2 | Gains of ±1 and +2 stops at every level and color, below the clip |
| Temp +20 (Custom; As Shot ignores it) | A gain per channel at every level: ProPhoto +0.459, +0.379, +0.003 stop |
| Whites −50 | −0.006 stop at 0.01, −0.25 at 0.9, −0.46 at 10, −0.50 at 41; flat fields agree |
| Blacks −50 | Crushes below 0.03 (−0.94 stop at 0.04), nothing above 1 |
| Contrast +50 | −1.05 stop at 0.01, a pivot near 0.11, +0.2 to +0.27 from 0.16 to 15, +0.10 at 41 |
| Highlights −50, Shadows +50, Clarity +50 | Local: no change on flat fields at 2, 8 and 30 |
| Saturation +50 | Greys unchanged, chroma ×1.3 to ×1.5 |
| HDR off | Greys as they are to about 0.23, then rolled off by the content (0.9 → 0.66, 41 → 0.9997) |

A perfectly flat file below white decodes as about twice its light squared in Camera
Raw (0.1 → 0.02); one bright spot restores a linear decode, so the flat-field
controls at 0.02, 0.1 and 0.5 are left out.

This is how the raw HDR master renders a scene through a linear profile
([above](#hdr-rendering)): the scene itself from 0.5 up and Exposure as a gain. The
raw HDR Whites −50, measured on raw ramps through a linear profile, gives the file's
greys within 0.005 stop up to 10 and within 0.021 stop above (the raw ramps end at
scene 12). Temp +20's gains are those of the rendered-file white balance measured on
Lightroom's SDR renders (`rendered_gains`: +0.458, +0.378, +0.003 stop) to 0.002 stop.

### Contrast

Measured on gray ramps (sensor white +4 and +6 stops, ramps topping at scene 1, 4,
16 and 64, a linear and the ACR3 profile curve, HDR limits 2, 4 and 8) at Contrast
−100, −75, −50, −25, +25, +50 and +100, against the SDR render of the same ramp.
Contrast in HDR depends neither on the HDR limit nor on the profile's curve: it maps
the profile's output, as SDR Contrast does, at the pivot of the SDR rendering (the
deep shadows of positive Contrast are the SDR render's to 0.001 stop).

- **Positive Contrast** renders as a look's curve does ([Looks](#looks)), from its
  SDR curve: the curve up to where it lifts its input most, then parallel to the
  identity at that lift, in the look curve's encoding, but with no ceiling. Within
  0.01 stop up to scene 8 and 0.1 stop up to 15.5. Above 16 Camera Raw adds a
  constant in linear light (+3.0 at +50, +6.1 at +100).
- **Negative Contrast** is not the look rule (which would lift highlights it pulls
  down), nor the inverse of positive Contrast in HDR, though it is in SDR. It is its
  SDR curve stretched in stops around the curve's fixed point: the fixed point moves
  up by a factor of 1.671 and graphics white goes to 16, so the HDR range is
  flattened as the SDR range is, and the shadows are lifted more than in SDR (×6.0
  at scene 0.005 at −100, against ×3.6). The factor is the same on every ramp and
  slider value; fitted on eleven cases it renders them within a median of 0.019 stop
  (p95 0.07; the largest error is −100 at scene 1–2, 0.11 stop dark). Above 16 it
  continues along its slope.
- **Photos.** Contrast −100, −50, +50 and +100 on the six validation photos and ±50
  on the six holdout photos (Adobe Standard, HDR limit 4) stay within the tolerances
  where the default render does: median above white 0.007–0.13 stop, p95 0.03–0.26,
  and the same photos fail for the same reasons as the default (the Panasonics'
  and Pentax's SDR gap, the X100V's and Z6 III's rebuilt speculars). Below 0.5 the
  master follows Camera Raw's to a median 0.02–0.13 stop, as far as SDR Contrast
  itself does (the Sony A7R III's SDR Contrast is 0.17–0.27 stop off at ±100, and its
  HDR inherits it). At −100 Camera Raw's HDR lifts the shadows over its SDR render by
  a median 0.34–0.44 stop, RAWmakase's by 0.40–0.47.
- **Color.** On the color patches Contrast's effect differs from Camera Raw's by a
  median of 0.24 stop at a quarter of white in SDR and HDR alike: SDR Contrast's
  pivot on this synthetic image, not the HDR rendering (the pivot fit follows photos,
  not synthetic scenes; see `basic_tone::RENDERED_PIVOT_OFFSET`).

### Whites

Positive Whites, measured on 158 renders of gray ramps (linear profile, HDR limit 8
unless stated) and on the twelve photos of [Validation](#validation):

- **One level.** Positive Whites is a gain over the scene value that depends on one
  photo level. Ramps peaking at 0.25 to 32 at sensor whites 16 and 64, and ramps whose
  sensor white is their peak (0.5 and 4), give one family: from a peak of 4 up it no
  longer changes (+100 brightens scene 1 by 1.32 stops and scene 8 by 1.88, as the
  earlier single-ramp measurement had it); below, it stretches further, +3.9 stops at
  scene 0.3 on a ramp peaking at 0.5 and +5.4 at 0.2 on one peaking at 0.25. Fitted
  by that one level, ramps with bright patches added (one to 36 at 0.6 to 8, a flat
  top, a background of 0.01 to 0.4) render as the family does: below the level to a
  median of 0.000–0.009 stop, above it within 0.15 stop (where the PQ output is below
  10,000 cd/m²). The HDR limit only rolls the result off (limits 2.3 and 4 give the
  same gains below them), and Exposure moves the level: a ramp peaking at 0.5 at
  Exposure +1 renders as one peaking at 1.
- **The table.** `scene_tone::hdr_whites` holds the gains over the Whites 0 render
  at +25, +50, +75 and +100, at levels 1/8 to 4 in quarter stops, over scene values
  2^−14 to 2^7. Above the brightest value a level's ramps measured (Camera Raw's PQ
  output reaches 10,000 cd/m² there) the gain stays at its last value; the output
  never decreases.
- **The photo's level.** On the ramps it is rank-based: patches at 1, 2 and 8 that
  cover the same area give the same render, and a background covering half the frame
  does not count. No single percentile of the ramps reproduces it (the best pair of
  percentiles misses by up to 1.3 stops): their level is their peak when it is sparse,
  and at most about 0.75–0.95 stop above the ramp's top when bright patches are added.
  On photos, the level that reproduces Camera Raw's Whites +100 was found by
  rendering each photo at forced levels: twice the 99th percentile of luminance (the
  level SDR's Whites stretches toward) predicts it with a standard deviation of 0.17
  stop and a largest error of 0.35 (Nikon Z5 II); the 98th percentile does as well
  (0.17), the 99.5th worse (0.19), the 99.9th much worse (0.51). RAWmakase uses twice
  the 99th percentile, without SDR's limit at the sensor's white. On sparse synthetic
  ramps it therefore stretches less than Camera Raw (a ramp peaking at 0.5 is given
  level 0.82 where Camera Raw's is 0.5).
- **Validation.** Twelve photos at Whites +25, +50, +75 and +100 (Adobe Standard,
  limit 4): median and p95 above white and the peak, in stops, outside the
  tolerances in bold.

  | Photo (split) | +25 | +50 | +75 | +100 |
  | --- | --- | --- | --- | --- |
  | Nikon Z 8 (validation) | 0.060 / 0.095 / +0.081 | 0.059 / 0.093 / +0.081 | 0.060 / 0.092 / +0.013 | 0.000 / 0.096 / +0.050 |
  | Nikon Z f (validation) | 0.001 / 0.003 / +0.011 | 0.017 / 0.019 / +0.013 | 0.064 / 0.071 / -0.004 | 0.114 / 0.122 / +0.049 |
  | Nikon Z6 III (validation) | 0.011 / 0.085 / +0.064 | 0.030 / 0.107 / +0.000 | 0.113 / 0.204 / **+0.157** | **0.183** / 0.323 / **+0.308** |
  | Panasonic S1M2 (validation) | 0.077 / **0.442** / +0.005 | 0.116 / **0.580** / +0.029 | **0.152** / **0.777** / **+0.230** | **0.168** / **1.027** / **+0.219** |
  | Sony A7R III (validation) | 0.026 / 0.070 / +0.001 | 0.029 / 0.035 / +0.038 | 0.066 / 0.120 / +0.034 | 0.115 / 0.194 / +0.042 |
  | Canon 850D (validation) | 0.037 / 0.041 / +0.032 | 0.048 / 0.053 / +0.045 | 0.062 / 0.070 / +0.061 | 0.079 / 0.091 / +0.079 |
  | Nikon Z50 II (holdout) | 0.034 / 0.053 / **+0.161** | 0.096 / 0.131 / **+0.133** | **0.198** / 0.230 / **+0.245** | **0.301** / 0.337 / **+0.125** |
  | Nikon Z5 II (holdout) | 0.047 / 0.074 / +0.052 | **0.185** / 0.258 / **+0.222** | **0.640** / **0.775** / **+0.104** | **0.751** / **1.220** / **+0.324** |
  | Panasonic S1M2ES (holdout) | 0.089 / **1.707** / -0.028 | 0.120 / **2.044** / -0.033 | **0.172** / **2.955** / +0.009 | **0.200** / **3.952** / +0.023 |
  | Fujifilm X100V (holdout) | 0.036 / 0.099 / **+0.405** | 0.127 / 0.218 / +0.004 | **0.272** / 0.343 / **+0.147** | **0.337** / **0.498** / **+0.312** |
  | Sony A7R IV (holdout) | 0.050 / 0.080 / +0.043 | 0.052 / 0.093 / +0.069 | 0.036 / 0.066 / **+0.141** | 0.025 / 0.078 / +0.020 |
  | Pentax K-1 II (holdout) | 0.029 / 0.037 / +0.037 | 0.067 / 0.172 / +0.037 | **0.203** / **0.492** / -0.024 | 0.124 / **0.871** / +0.096 |

  The level's error is amplified by Whites: at +100 a 0.17-stop error in the level
  is 0.3–0.4 stop above white. At +50, eight of twelve photos pass every luminance
  tolerance, as many as at Whites 0. The two Panasonics fail as they do at Whites 0
  (their SDR gap). Two holdout photos fail because of Whites: the Z50 II's peak is
  0.133 stop high (0.082 at Whites 0), and the Z5 II, with 0.1% of its pixels above
  white, is 0.185 stop off (median) where its level is 0.35 stop from Camera Raw's.
  At +75, five photos fail on Whites.

Decision, 2026-11-09: the HDR master renders Whites up to +50 and refuses higher
values (`model::hdr::check_recipe`) with the reason. Raising the limit needs a better
predictor of Camera Raw's level than twice the 99th percentile.

Above +50, re-examined on 2026-11-11 with Camera Raw 18.7 captures of twelve more CC0
photos (the gate set's training split, Adobe Standard, limit 4, spread over p99 from
−7.4 to +0.1 EV) at Whites +75 and +100. For each, RAWmakase's master was rendered at
forced levels to find the one whose median error above white is zero:

- **Twice the 99th percentile is as good a level as any found.** Camera Raw's best
  level is within a standard deviation of 0.23 stop of it at +75 and 0.20 at +100 (mean
  −0.04 and −0.06; worst 0.49), as on the validation photos, with one exception: the
  Leica V-Lux 5, a dark photo whose 99th percentile is about 7 stops under white,
  renders at a level 6.4 stops above twice it.
- **The level is not enough.** At Camera Raw's own best level per photo, four of the
  twelve are still outside the median tolerance above white at both +75 and +100
  (Panasonic DC-S9 0.22 / 0.38 stop, Fujifilm X-T5 0.52 / 0.47, Canon PowerShot SX70
  HS 0.17 / 0.26, Sony ILCE-1 0.21 / 0.21). At twice the 99th percentile, seven are
  (worst 2.7 stops, the V-Lux 5).

**Decision, 2026-11-11: Whites above +50 stays refused.** Part of Camera Raw's positive
Whites above +50 is not a gain of one photo level; a better level predictor alone
cannot reach the tolerances.

Re-examined on 2026-11-12 under the [acceptance rule](#decisions), with Camera Raw 18.7's
SDR renders of the 24 photos (validation, holdout and training) at Whites +75 and +100
and RAWmakase's HDR master at twice the 99th percentile (effect error in stops, median /
p95, median over the photos):

| Whites | HDR below white | SDR below white | HDR above white | ΔE_ITP HDR / SDR |
| --- | --- | --- | --- | --- |
| +75 | 0.039 / 0.146 | 0.027 / 0.085 | 0.091 / 0.214 | 7.9 / 4.6 |
| +100 | 0.085 / 0.271 | 0.057 / 0.154 | 0.103 / 0.161 | 12.7 / 6.6 |

Already below white the HDR master is further from Camera Raw than the SDR rendition
(the HDR Whites gain reaches down there; Fujifilm XF10 +100: 0.687 against 0.211 stop
median), and above white more so. Whites above +50 stays refused.

Looked into on 2026-11-12, to find what keeps it from the rule:

- **The level.** Away from a few photos the HDR table follows Camera Raw's HDR effect
  below white bin by bin; the misses are photos whose level twice the 99th percentile
  misjudges (Leica V-Lux 5: +3.2 to +4.4 stops in the shadows against Camera Raw's +0.4
  to +1.1; Fujifilm XF10 and the Nikon Z6 III too strong, the Sony A1 too weak). No
  single statistic of the photo predicts Camera Raw's best level for all of them: the
  V-Lux 5's sits near its maximum, the Sony A7R III's (as small a share of light above
  white) near twice the 99th percentile. Taking the SDR rendition's Whites below white
  instead is worse (below-white p95 0.169 to 0.540 against 0.146).
- **The operator.** At Camera Raw's own best level per photo (18 photos with fitted
  levels), Whites +75 and +100 still fail: below white p95 0.139 against SDR's 0.085
  at +75, and the color error it adds 3.8 ΔE_ITP against SDR's 1.1 (+100: 9.3 against
  1.6). Applied as a gain of luminance rather than RGBTone, the color gap closes
  (+1.7 against +1.1 at +75, at Camera Raw's level) and the error falls (below white
  0.033 / 0.116, above 0.058 / 0.176), but not to SDR's below white (0.039 / 0.085 on
  those twelve photos). With twice the 99th percentile as the level that form gives
  0.036 / 0.126 below and 0.074 / 0.168 above white at +75 (SDR's 0.027 / 0.085).

Whites above +50 stays refused: it needs both a level predictor no statistic tried
gives and a closer operator above white.

**Positive Whites as a gain of luminance, 2026-11-12.** Positive Whites up to +50 renders
too, and it used RGBTone of the gained curve. Applied instead as a gain of the color's
luminance over the default curve's toe (RGBTone), on the twelve validation and holdout
photos against Camera Raw's HDR captures (effect error in stops, median / p95, median over
the photos, over the whole frame and above white, and the color error it adds):

| Whites | RGBTone, all | Luminance gain, all | RGBTone, above white | Luminance gain, above white | ΔE_ITP added, RGBTone / luminance |
| --- | --- | --- | --- | --- | --- |
| +25 | 0.004 / 0.019 | 0.003 / 0.012 | 0.013 / 0.038 | 0.006 / 0.037 | +0.50 / +0.09 |
| +50 | 0.016 / 0.063 | 0.013 / 0.050 | 0.043 / 0.115 | 0.030 / 0.103 | +2.00 / +0.45 |

**Decision, 2026-11-12: positive Whites in the HDR master is a gain of luminance**
(`GlobalTone::apply`, the GPU's `scene_global` alike); negative Whites keeps RGBTone, as
measured. SDR renders don't change (48 of 48 renders of 24 photos at Whites +40, in SDR and
as an HDR edit's SDR rendition, bit-identical to `main`'s). Above +50 it stays refused as
above.

SDR renders do not change: positive Whites' table and level are read only in the HDR
branch of the scene tone stage (`SceneTone::new`, `GlobalTone::hdr`), which SDR
renders, the SDR rendition among them, never take. As a targeted regression check,
builds of the change and of the main commit it was made on rendered 60 dataset
photos with four sidecars (defaults, SDR Whites +50 and +100, and an HDR edit's SDR
rendition at Whites +50) to identical pixels, 240 of 240. The dataset gate (scored
against Camera Raw) and render snapshots (about 1,800 photos, compared against earlier
RAWmakase renders) were not run for this change.

### Highlights and Shadows

Measured on the six validation photos (Adobe Standard, HDR limit 4) at Highlights −100,
−50 and +50 and Shadows −50, +50 and +100, and Shadows +50 on the six holdout photos,
each against the photo's default HDR and SDR renders. Camera Raw's gain (adjusted
over default, per pixel of the reduced renders) is the same in HDR and SDR below about
half of white on every photo; above white SDR's shoulder hides it.

- **Shadows** renders as RAWmakase's SDR operator does, its scene-value gain unclipped:
  the gain per level agrees with Camera Raw's to about 0.1 stop, and at the top of
  the range Camera Raw adds 0–0.02 stop, RAWmakase 0.02–0.05. All three settings stay
  within the median and p95 tolerances above white where the default render does
  (median 0.005–0.09 stop, p95 ≤ 0.28; the Panasonic fails as by default), and
  RAWmakase's HDR and SDR renders agree below 0.5 as Camera Raw's do. Below white the
  SDR operator's own error carries over (Canon 850D Shadows +100: 0.29 stop in SDR).
  The peak tolerance (0.1 stop) fails on photos whose default peak passes: Sony A7R IV
  +0.28 at Shadows +50 and Nikon Z 8 +0.22 at +100 (+0.03 and +0.08 by default), and
  the Z6 III's +0.19 at +100 is further from it than its default +0.11. Each is a
  small specular in dark surroundings, which positive Shadows lifts and Camera Raw's
  base keeps; the brightest 0.01% of pixels agree to 0.03 stop. Shadows renders in HDR
  with this limitation; the peak failures stay open.
- **Highlights** stays refused. Above white Camera Raw's HDR gain changes shape:
  negative Highlights levels off a stop or two above white (−100: about −2.3 stops on
  the Z 8 and A7R III, −1.2 on the Z6 III and Panasonic, −1.8 on the 850D), and
  positive Highlights peaks just above white and fades (+50: +1.4 stops at 1.4 times
  white on the Z 8, +0.6 at 6 times). RAWmakase's negative-Highlights rule, trained
  on SDR targets, is already 0.3–0.5 stop off at white on some photos (A7R III −0.89
  against −1.37, Z6 III −1.23 against −0.74) and keeps growing above it, and positive
  Highlights' table tail does not fade: median above white 0.26–0.68 stop at −100 and
  −50, 0.09–0.83 at +50. It needs targets above white from more photos than these.

Re-examined on 2026-11-10 with the same captures (six validation photos at −100, −50
and +50, RAWmakase's renders of the same jobs), by reshaping RAWmakase's gain above a
level and scoring against Camera Raw (reduced blocks):

- **A level-off does not reach parity.** Holding negative Highlights' pull from 1.5
  stops above white, the best shared level, takes the Z 8's median above white at −100
  from 0.68 to 0.08 stop, but leaves the Z6 III at 0.58, the A7R III at 0.99 and the
  Panasonic at 0.23 (other levels from 0 to 2 stops are worse). The rest is the rule's
  gain at white itself, which SDR's shoulder hides. Positive Highlights faded from 1.5
  stops above white over 2 stops gives medians of 0.03–0.27 and p95 up to 0.80.
- **Not a curve of level either.** Even Camera Raw's own gain per level for each photo,
  applied above white, leaves p95 at 0.36–0.49 (A7R III, Z6 III) and the Z 8's peak
  0.94 stop high at −100: part of the HDR operator is spatial.

**Decision, 2026-11-10: Highlights stays refused in HDR.** It needs a rule trained on
HDR targets of many photos, not a reshaping of the SDR one.

Re-examined on 2026-11-11 under the [acceptance rule](#decisions), with RAWmakase's HDR
and SDR renders of the same six photos (CC0 copies from raw.pixls.us, checked against
the family's hashes). The effect error in stops, median / p95 over the blocks, then the
median over the photos; below white is where both of Camera Raw's renders are below
white, above white where its HDR base is:

| Highlights | HDR below white | SDR below white | HDR above white | HDR above white, pull held from −0.25 |
| --- | --- | --- | --- | --- |
| −100 | 0.077 / 0.197 | 0.077 / 0.183 | 0.369 / 0.737 | 0.217 / 0.442 |
| −50 | 0.038 / 0.099 | 0.038 / 0.086 | 0.186 / 0.415 | 0.117 / 0.267 |
| +50 | 0.059 / 0.143 | 0.052 / 0.112 | 0.218 / 0.526 | — |

- **Holding negative Highlights' pull** at its value from a base level (log2 scene
  luminance) brings the error above white down, from −0.25 most at no cost below half
  of white; lower levels fit above white a little better but reach pixels below half of
  white through the base (Canon 850D at −100: the HDR and SDR renders' p99 below 0.5 is
  0.019 unheld, 0.069 held from −0.25, 0.139 from −0.5, past the 0.1 stop they must
  agree to). Held, it is still two to three times SDR's error below white.
- **Positive Highlights** is stronger in Camera Raw's HDR render near white than the SDR
  rule (Canon 850D: +1.49 stops against +0.69 just above white) and fades from about 1.5
  stops above it, by different amounts on each photo. A gain per level fitted to Camera
  Raw's HDR renders, scored with each photo left out of its fit, does not generalise
  (and fitted to negative Highlights scores worse than no fit).

Highlights stays refused in HDR. Scored over the whole frame instead (a measure first
tried here), the held negative Highlights would pass, as the light above white is a
few percent of the frame; that measure was dropped for this reason.

Re-examined on 2026-11-13 with Camera Raw 18.7 captures of more photos (Highlights −100,
−50 and +50 in HDR and SDR; 58 of a 144-job batch were captured before Photoshop stopped
responding), on 16 photo renders (the twelve validation and holdout photos and four
HDRMerge DNGs of one scene):

| Highlights | HDR below white | SDR below white | HDR above white |
| --- | --- | --- | --- |
| −100, pull held from −0.25 | 0.084 / 0.242 | 0.084 / 0.233 | 0.207 / 0.357 |
| −50, pull held from −0.25 | 0.041 / 0.120 | 0.041 / 0.101 | 0.112 / 0.217 |
| +50 | 0.053 / 0.146 | 0.050 / 0.105 | 0.240 / 0.473 |

Just above white the rule's pull is Camera Raw's on most photos (within 0.1 stop on 7 of
9 scenes at −100), but on two it is the SDR rule's own error at white, which SDR's shoulder
hides (Nikon Z6 III −1.24 against −0.75, Sony A7R III −0.97 against −1.47), and further
up Camera Raw's pull is 0.9 to 2.3 times its pull just above white, varying by photo.
No reshaping above white tried reaches the rule: holding the pull, growing it 1.2 or 1.4
times above the hold (above white 0.361 / 0.614 and 0.367 / 0.697 at −100 on six
photos), the per-level tables instead of the rule (0.328 / 0.861), or fading positive
Highlights above white or white's level (above white 0.171 / 0.381 at +50 at best). It
needs the rule's gain at and above white fitted to HDR targets, which these captures now
give for 10 scenes; that is the SDR rule's own top end, not an HDR-only change.

Re-examined on 2026-12-09 with Camera Raw 19.0.1 (Lightroom Classic 16.0.1) captures of
the 16 photo renders at Highlights −100, −50, +50 and +100, HDR and SDR. Ten reshapings
of the rule's gain were rendered through RAWmakase and scored as above, their parameters
chosen on the seven validation scenes and checked once on the six holdout photos. One
holds on both: positive Highlights reshaped per pixel on its own level (log2 scene
luminance at the recipe's Exposure; graphics white is about −1.1 there). Over the stop
above white the rule's lift `s·G` fades into `room·tanh(s^0.8·1.1·G / room)`, `room`
being the distance to 0.1 stop under the photo's sensor white (`develop::hdr_highlights`):
Camera Raw's HDR lift converges under a ceiling a little below the sensor's white
whatever the slider, and +50 lifts nearly as much as +100 there. Above white, at full
size (15 of the 16 photos have light there):

| Highlights | The rule | Saturating lift | SDR below white |
| --- | --- | --- | --- |
| +50 | 0.087 / 0.397 | 0.084 / 0.172 | 0.015 / 0.046 |
| +100 | 0.189 / 0.671 | 0.133 / 0.243 | 0.030 / 0.088 |

At the capture's reduced size it holds on each set: validation +50 0.087 / 0.454 →
0.072 / 0.189 and +100 0.190 / 0.700 → 0.122 / 0.270, holdout +50 0.083 / 0.286 →
0.079 / 0.265 and +100 0.116 / 0.351 → 0.107 / 0.188. Below white the HDR render stays
within 0.002 stop of the SDR one. What it leaves:

- **Just above white** the lift is still 0.2–0.5 stop under Camera Raw's on some
  photos. A fixed boost there helps some and nearly doubles the holdout's p95 at +100:
  the amount depends on the photo.
- **Negative Highlights** gains nothing from any reshaping on both sets. Its large
  errors are the SDR rule's own on dark scenes, where Camera Raw pulls 1.3 to 2 times as
  hard from 4 stops under white, in SDR too.

The same day, 9 of these photos (the 6 validation scenes but the HDRMerge one, and the
Nikon Z50 II, Fujifilm X100V and Sony A7R IV of the holdout) were captured again at
Exposure −2 and +2 (default and Highlights ±100, HDR and SDR). Camera Raw's +100 lift
stops under a ceiling that moves with Exposure, as the sensor's white does: at −2 it
lifts what lies a stop and a half under white to about white and no further (+1.15 a
stop and a half under, +0.48 half a stop under, +0.09 at white; the rule lifts +1.7 to
+2.8), at the photo's own exposure it converges 2.5 to 3.3 stops above white, and at +2
nothing is held back under the HDR limit (the rule is within 0.15 stop at every level).
Faded in over the stop above white, the saturating lift does almost nothing at −2,
where the rule's overshoot starts under white; faded in over the stop under 1.5 stops
below the sensor's white instead, it moves with the ceiling (−1.2 and −1.8 score within
0.006 stop of −1.5). At the capture's reduced size, +100, above white:

| Exposure, photos | The rule | Faded in above white | Faded in under the sensor's white | SDR below white |
| --- | --- | --- | --- | --- |
| −2, validation (2 with light above white) | 2.330 / 2.499 | 2.027 / 2.187 | 0.055 / 0.065 | 0.048 / 0.248 |
| 0, validation | 0.190 / 0.700 | 0.122 / 0.270 | 0.118 / 0.259 | 0.030 / 0.085 |
| 0, holdout | 0.116 / 0.351 | 0.107 / 0.188 | 0.090 / 0.172 | 0.033 / 0.102 |
| +2, validation | 0.081 / 0.332 | 0.076 / 0.344 | 0.081 / 0.329 | 0.016 / 0.063 |
| +2, holdout | 0.058 / 0.157 | 0.058 / 0.191 | 0.058 / 0.157 | 0.032 / 0.095 |

At +50 (Exposure 0) validation goes from 0.072 / 0.189 to 0.067 / 0.185 and holdout from
0.079 / 0.265 to 0.088 / 0.168. HDR below white stays within 0.006 stop of SDR below
white at every Exposure. Camera Raw's −100, on the other hand, follows the photo's own
range at every Exposure, as the rule does, and is off by the same factor per photo at
each: no reshaping by level helped it (a pull saturating above a floor, fixed or from
the sensor's white: validation −100 0.098 → 0.124–0.138 at Exposure 0).

The rule's colour check, measured the same day with the [hue fix above
white](#hue-above-white) in place: the mean ΔE_ITP (BT.2124, white at 203 cd/m²) of
each +100 render against Camera Raw's, less the default render's, its median over
photos, HDR against SDR (the rule allows HDR 1 more). The private photos are 50 at
Exposure 0 and 7 in the sweep:

| Exposure | Validation | Holdout | Private |
| --- | --- | --- | --- |
| −2 | 2.02 against 2.70 | 1.46 against 1.44 | 4.34 against 4.68 |
| 0 | 2.75 against 0.65 | 1.55 against 0.52 | 1.97 against 1.48 |
| +2 | 2.78 against 0.31 | 0.62 against 0.20 | 7.46 against 3.23 |

At Exposure 0 that misses by 1.10 on validation and barely (0.02) on holdout, and
holds on the private photos; at −2 it holds, at +2 it misses but on holdout. The
luminance checks with the hue fix, at Exposure 0: above white validation 0.121 / 0.273
against SDR's 0.030 / 0.085 below white, holdout 0.090 / 0.192 against 0.033 / 0.102,
private 0.167 / 0.387 against 0.075 / 0.202 (2 to 4 times); below white within 0.005
stop of SDR, and within 0.01 at every Exposure but the private photos' +2 (0.017).

**Decision, 2026-12-09: positive Highlights renders in HDR with the saturating lift,
faded in under the sensor's white; negative Highlights stays refused**
([Decisions](#decisions)). Both need the rule's gain at and above white fitted to HDR
targets.

Negative Highlights, scored the same day with the hue fix (the SDR rule's pull
unchanged, as every candidate above was worse): above white against SDR below white
(stops, median / p95), and the color it adds (mean ΔE_ITP, HDR against SDR):

| Exposure, photos | −100 above white | SDR below white | Color added |
| --- | --- | --- | --- |
| −2, validation (2 with light above white) | 0.219 / 0.285 | 0.061 / 0.232 | 0.89 against 1.00 |
| −2, private (3) | 1.156 / 1.202 | 0.097 / 0.585 | 2.30 against 1.84 |
| 0, validation | 0.097 / 0.269 | 0.038 / 0.136 | 0.50 against 0.53 |
| 0, holdout | 0.155 / 0.231 | 0.023 / 0.114 | 0.52 against 0.53 |
| 0, private (42) | 0.249 / 0.495 | 0.067 / 0.250 | 1.40 against 1.42 |
| +2, validation | 0.107 / 0.347 | 0.039 / 0.070 | 1.73 against 0.38 |
| +2, holdout | 0.170 / 0.352 | 0.018 / 0.040 | 1.10 against 0.29 |
| +2, private | 0.275 / 0.611 | 0.094 / 0.289 | 1.83 against 2.31 |

At −50 (Exposure 0) above white is validation 0.049 / 0.155 against 0.018 / 0.062,
holdout 0.083 / 0.121 against 0.012 / 0.052 and private (14) 0.117 / 0.224 against
0.025 / 0.095, its color within 0.05 of SDR's. Below white it is within 0.01 stop of
SDR at every Exposure but the private photos' ±2 (−0.023 and +0.027). Above white it
has no bias on the public and private photos (at −100 it pulls harder than Camera Raw
on half and softer on half, the median off by +0.012 and −0.020 stop) and is softer
on the night scenes (+0.137): the miss is each photo's own strength, as for positive
Highlights.

**Decision, 2026-12-09 (later): negative Highlights renders too, as an exception to the
rule** ([Decisions](#decisions)). Its color passes at the photo's own exposure, below
white it is SDR's, and above white it is 2 to 7 times SDR's error, as positive
Highlights is.

In review the same day, the fade from the rule's lift to the saturated lift turned out
to render a brighter pixel darker where the rule lifted the fade's start past the
ceiling (`G` above about 2.4 stops at +100): the rendered level fell by 0.24 stop across
the fade at 2.4 and 0.55 at 2.8, and under the fade the rule could pass the ceiling. The
rule's +100 gain passes 2.4 stops on 4 of the 99 curves of the public and private photos
at Exposure 0 and 7 of the 90 of the night shots. No fade kept to its stop avoids it,
as its start is then above the ceiling and its end under it. Now, under the knee, the
rule's lift is held softly under the level the knee renders to (`x / (1 + x^16)^(1/16)`
of the room to it, the rule itself up to half of it), and over the fade it is raised to
the saturated lift only where that is higher. Both rise with the level and the fade only
raises, so the rendered level never falls (checked up to gains of 8 stops) and never
passes the ceiling. Holding the rule under the saturated lift itself fixed it too, but
took more of the lift Camera Raw keeps on night scenes. At +100, Exposure 0, above
white:

| Photos | Before | Held under the saturated lift | Held under the knee's level |
| --- | --- | --- | --- |
| Validation | 0.121 / 0.273 | 0.129 / 0.277 | 0.119 / 0.273 |
| Holdout | 0.090 / 0.192 | 0.090 / 0.203 | 0.102 / 0.199 |
| Private (42) | 0.167 / 0.387 | 0.241 / 0.411 | 0.150 / 0.287 |

+50 and Exposure −2 and +2 are unchanged (within 0.002 stop), below white too, and the
color it adds is within 0.02 ΔE_ITP of before. Rebased on main of 2026-12-10 and with
the look table's per-channel fade ([hue above white](#hue-above-white)), +100 at
Exposure 0 is the same: validation 0.119 / 0.273, holdout 0.102 / 0.199 and private
0.150 / 0.287.

### Validation

`scripts/corpus/hdr_validate.py` renders each HDR job of the family with
`rawmakase render --hdr` and compares as the references were reduced (factor 8,
linear Display P3). Twelve CC0 raw.pixls.us photos, Adobe Standard (the ACR3 curve
and the camera's look table) and Camera Standard HDR, HDR limit 4 unless stated.
`rel` compares how far HDR departs from SDR, ours against Camera Raw's, which
separates the HDR extension from differences both renders share; `SDR` is the SDR
render's own median luminance error against Camera Raw.

| Photo (split) | Default above white: median / p95 | rel p95 | peak | ΔE_ITP mean / p95 | SDR |
| --- | --- | --- | --- | --- | --- |
| Nikon Z 8 (validation) | 0.061 / 0.096 | 0.094 | +0.078 | 2.9 / 7.0 | 0.010 |
| Nikon Z f (validation) | 0.007 / 0.009 | 0.018 | +0.007 | 0.9 / 2.9 | 0.006 |
| Nikon Z6 III (validation) | 0.014 / 0.131 | 0.129 | **+0.108** | 1.4 / 3.7 | 0.011 |
| Panasonic S1M2 (validation) | 0.061 / **0.395** | 0.271 | −0.012 | **27.4 / 110** | **0.116** |
| Sony A7R III (validation) | 0.032 / 0.075 | 0.072 | −0.011 | 0.9 / 1.9 | 0.005 |
| Canon 850D (validation) | 0.032 / 0.035 | 0.034 | +0.025 | 1.6 / 2.4 | 0.028 |
| Nikon Z50 II (holdout) | 0.012 / 0.020 | 0.008 | +0.082 | 1.3 / 2.7 | 0.018 |
| Nikon Z5 II (holdout) | 0.017 / 0.025 | 0.012 | −0.011 | 2.2 / 4.5 | 0.010 |
| Panasonic S1M2ES (holdout) | 0.078 / **1.55** | **0.444** | −0.030 | **24.1 / 91** | **0.220** |
| Fujifilm X100V (holdout) | 0.030 / 0.063 | 0.051 | **+0.360** | **5.6 / 19.4** | 0.041 |
| Sony A7R IV (holdout) | 0.045 / 0.061 | 0.080 | +0.026 | 1.4 / 3.9 | 0.013 |
| Pentax K-1 II (holdout) | none above white | — | +0.025 | **9.6 / 29.7** | **0.121** |

Camera Standard HDR: median above white 0.001–0.008 on the four Nikons and the
Z50 II/Z5 II, 0.05–0.09 on the two Panasonics. Exposure ±1, Whites −100, Blacks −100
and limits 2.3 and 6 stay within the tolerances on the same photos as the default.
Below 0.5, RAWmakase's HDR and SDR renders agree as Camera Raw's do on every photo
(p99 0.005–0.28 against Camera Raw's 0.016–0.289 on the same photos; medians ≤ 0.003).

Re-run after the limit was made to apply once, last: every number above is unchanged to 0.01 stop (limit 2.3 on the Z 8: median 0.051, p95 0.099).

Eight of twelve photos pass every tolerance. The failures are not the HDR extension:

- The two Panasonics and the Pentax have SDR errors of 0.12–0.22 stop median against
  Camera Raw already (a pre-existing SDR gap for these bodies); HDR inherits them.
- The X100V's and Z6 III's peaks are specular highlights rebuilt above the sensor's
  clip. SDR clips them at white, HDR shows the reconstruction's values (known to
  differ from Camera Raw's; decode, not tone).

### SDR rendition

Camera Raw's TIFF output carries no SDR rendition, but its Save Image dialog does: a
JPEG saved with HDR Output on (Maximize Compatibility is then always on) is an 8-bit
sRGB base with an ISO 21496-1 gain map, and the base is the SDR rendition. Measured on
the CC0 Z 8 photo (Adobe Color, HDR limit 6, sliders at 0 unless stated), the bases
compared by luminance in 8× linear blocks:

| SDR base against the HDR-off render | Median | p05 | p95 |
| --- | --- | --- | --- |
| Luminance below 0.05 (41% of the photo) | +0.17 stop | −0.44 | +0.76 |
| 0.05–0.18 (26%) | +0.18 | −0.12 | +0.52 |
| 0.18–0.5 (20%) | −0.02 | −0.39 | +0.25 |
| 0.5–0.9 (3%) | −0.22 | −0.73 | −0.09 |
| 0.9–1 (11%) | −0.19 | −0.44 | −0.13 |

- **The default SDR rendition is not the HDR-off render.** It lifts shadows and holds
  the top below white: median 0.20 stop from the HDR-off render, p95 0.67. After the
  best curve of luminance alone is taken out, a median 0.12 stop (p95 0.49) remains:
  it is a local tone map of the HDR master, not a global curve.
- **The sliders adjust that tone map.** `SDRBrightness` +50 brightens the base by a
  median 0.44 stop (+0.68 below 0.05 luminance, −0.08 at white), and that change is a
  curve of luminance to 0.010 stop (p95 0.051). Camera Raw 18.7 also has an Auto SDR
  that searches these sliders per photo.
- **The master renders with them.** They never change the master in Camera Raw
  (bit-identical with each at ±50), so the master, HDR exports and Develop's HDR
  preview render as without them (2026-11-10; until then they refused the master).

**Each slider on three photos** (2026-11-11). Camera Raw's SDR rendition of the CC0
Nikon Z 8, Nikon Z f and Sony A7R III photos (Adobe Standard, HDR limit 4), saved
through Save Image as gain-map JPEGs: the default and each slider at −100, −50, +50 and
+100 (87 renders), compared by luminance in 16-pixel linear blocks. RAWmakase's default
SDR rendition (the HDR-off render) is a median 0.22–0.38 stop from Camera Raw's on these
photos. Per slider, how the rendition changes against the default, how much of that
change one curve of luminance leaves (p95), and how far the three photos' curves are
apart (median / p90):

| Slider | Change, median (stop) | Left by one curve, p95 | Curves apart |
| --- | --- | --- | --- |
| Brightness ±50, ±100 | −1.02 to +0.95 | 0.01–0.11 | 0.011–0.021 / 0.045–0.110 |
| Contrast −100 to +50 | −0.14 to +0.13 | 0.01–0.09 | 0.014–0.032 / 0.044–0.090 |
| Contrast +100 | −0.11 to −0.43 | 0.08–0.37 | 0.154 / 0.363 |
| Highlights ±50, ±100 | −1.25 to +0.18 | 0.01–0.11 | 0.148–0.849 / 0.175–1.046 |
| Shadows −50, −100 | −0.12 to −0.34 | 0.06–0.17 | 0.114–0.228 / 0.170–0.295 |
| Shadows +50, +100 | +0.23 to +1.18 | 0.13–0.33 | 0.235–0.889 / 0.456–1.283 |
| Whites ±50, ±100 | −0.01 to +0.42 | 0.00–0.14 | 0.001–0.027 / 0.004–0.142 |
| Clarity ±50, ±100 | −0.22 to +0.95 | 0.09–1.14 | 0.232–2.546 / 0.291–4.178 |
| Blend ±50, ±100 | 0.00 | 0.00–0.01 | — |

Blend is Camera Raw's "Highlight Saturation": it changes no luminance, and saturation
only above about half of white (±0.1 at ±100 on the A7R III). Clarity is local.

The test of rendering them is how well the change, applied to RAWmakase's own SDR
rendition, gives Camera Raw's change, with the curve fitted on two photos and checked
on the third, against the HDR tone tolerances (median 0.15, p95 0.35 stop on every
photo). These pass:

| Slider | Renders | Worst held-out photo, median / p95 (stop) | Fails beyond (worst) |
| --- | --- | --- | --- |
| Brightness | −50 to +100 | 0.124 / 0.254 | −100: 0.038 / 0.387 |
| Contrast | −100 to +50 | 0.084 / 0.191 | +100: 0.274 / 0.807 |
| Highlights | 0 to +100 | 0.098 / 0.204 | −50: 0.226 / 0.261; −100: 0.820 / 0.913 |
| Shadows | −100 to 0 | 0.061 / 0.267 | +50: 0.085 / 0.393; +100: 0.353 / 1.062 |
| Whites | −100 to +50 | 0.025 / 0.164 | +100: 0.142 / 0.465 |

- **Decision: the SDR rendition renders them within those ranges** (2026-11-11), the
  three photos' average curve per measured value, interpolated linearly in the value
  (none at 0), each slider in the panel's order on the luminance the others leave. With
  any slider beyond them, or Clarity or Blend set, none renders: an edit is never half
  rendered, and the Basic panel's note names the slider. Several at once were not
  measured together. The rendition stays the HDR-off render otherwise, its default a
  local tone map short of Camera Raw's; gain-map exports carry it as their base.

### Color stage

Measured with Camera Raw 18.7 on synthetic color patches through `probe_dng.py`
(12 hues, HSV saturations 0.3, 0.6 and 0.9 and a gray, at 0.125 to 8 times white,
and densely from 0.2 to 3; a linear profile and the ACR3 curve; HDR limit 8 and SDR),
with each control at its extremes: Saturation and Vibrance ±50 and ±100, every
band's Hue, Saturation and Luminance at ±100 (and single bands), Calibration's
primaries and Shadows tint, and Black & White with a zero and a strong mix.
Camera Raw renders Saturation −100 and Black & White in SDR as grayscale
documents, which the harness doesn't read, so those were captured in HDR only.

- **Below 0.25 the HDR and SDR renders agree** for every control (median ΔE_ITP
  0.04–0.3, the default's 0.22). From 0.5 up, SDR rolls off what the controls
  brighten (stage 1's 0.074-stop gap between 0.5 and white), so the two differ:
  Saturation +100 at 0.5, ΔE_ITP 8–27.
- **Hue and saturation changes don't depend on brightness in HDR.** Saturation +100
  multiplies HSV saturation by 1.73 (saturation 0.3) at 0.125 and 1.74 at 8 times
  white, and value by 1.15 at all of them; its SDR render gives 1.78 and 1.13 at 0.5.
  The color mixer's grids were fitted on SDR renders and carry the roll-off in
  their top values. Looking them up at the color's value only up to 0.2 and at 0.2
  above it (`color_mixer::HDR_VALUE`; 0.15–0.3 score alike) halves the error above
  white: Saturation +100 32–35 → 16–17 median ΔE_ITP, the color mixer's Saturation
  +100 31–35 → 13–15, Vibrance +100 25 → 8, Saturation −50 6 → 2, Hue ±100 3.5 → 3.4.
  These match the grids' own error at low values (12, 10, 7.7, 1.7 and 2.6), which
  is SDR's.
- **Vibrance's value change applies below white only:** ×1.06–1.09 at 0.125–0.5,
  ×1.01 from 1 up. It fades from 0.5 to white (`color_mixer::HDR_FADE`; where the
  fade starts and ends changes the error by less than 0.3).
- **The color mixer's Luminance is not a gain above white.** Luminance +100 of every
  band: value ×1.67 at 0.5 and ×1.00 at 1, 2, 4 and 8, but a color at white turns
  almost gray (saturation ×0.06) and one at twice white loses a little saturation;
  Camera Raw changes the channels below about white and not the ones above. No lookup
  or fade by the color's value fitted it: through the ACR3 curve the best left 30–60
  median ΔE_ITP between 0.4 and 1.25 times white (the SDR grids' error at 0.2: 12–28).
  A fade by each channel's own level does ([below](#band-luminance)).
- **Black & White:** the mix's gray with the same lookup, unclipped above white: a
  strong mix 12.7 → 5.5 above white (4.8 at 0.125), a zero mix 3.2 → 0.9.
- **Calibration renders as in SDR** with no change: its matrix works on scene color
  before Exposure, and Shadows tint fades out below white. Hue +100 of red 1.3,
  saturation −100 0.7, a mix 6.0 above white (SDR 1.0, 0.5, 4.9).

The rendered values match a Python port of the rule to ΔE_ITP 0.8.

**Photos.** Saturation +30 and −40, Vibrance +40, a color mixer edit (Red Hue +15,
Orange Saturation +30, Green Saturation −40, Blue Hue −20 and Saturation +25),
Calibration (Red Hue +20, Green Saturation −15, Blue Saturation +30) and Black &
White (the gray ramp's Auto mix), Adobe Standard, HDR limit 4, on the twelve photos
of [Validation](#validation):

| Setting (split) | Photos | Above white, median / p95 (worst) | Peak (worst) | ΔE_ITP mean / p95 (worst) |
| --- | --- | --- | --- | --- |
| Default (validation) | 5 | 0.061 / 0.131 | +0.108 | 2.9 / 7.0 |
| Saturation +30 (validation) | 5 | 0.068 / 0.138 | +0.110 | 5.3 / 14.8 |
| Saturation −40 (validation) | 5 | 0.058 / 0.125 | +0.104 | 1.9 / 5.1 |
| Vibrance +40 (validation) | 5 | 0.064 / 0.121 | +0.107 | 3.8 / 9.3 |
| Color mixer (validation) | 5 | 0.061 / 0.151 | +0.107 | 3.0 / 7.1 |
| Calibration (validation) | 5 | 0.060 / 0.121 | +0.108 | 3.3 / 7.7 |
| Black & White (validation) | 5 | 0.079 / 0.183 | +0.103 | 3.0 / 14.4 |
| Default (holdout) | 3 | 0.045 / 0.061 | +0.082 | 4.0 / 8.2 |
| Saturation +30 (holdout) | 3 | 0.041 / 0.051 | +0.065 | 4.6 / 9.6 |
| Saturation −40 (holdout) | 3 | 0.047 / 0.071 | +0.106 | 2.3 / 4.6 |
| Vibrance +40 (holdout) | 3 | 0.018 / 0.042 | +0.032 | 5.6 / 11.9 |
| Color mixer (holdout) | 3 | 0.032 / 0.043 | +0.035 | 2.4 / 6.7 |
| Calibration (holdout) | 3 | 0.042 / 0.061 | +0.036 | 4.2 / 9.0 |
| Black & White (holdout) | 3 | 0.073 / 0.094 | +0.125 | 2.5 / 6.3 |

Worst case over the photos whose default render passes; the two Panasonics, the K-1 II
and the X100V, which fail at their defaults for the reasons under
[Validation](#validation), score with each control as at their default (median above
white within 0.03 stop of it).

- Luminance above white stays within its tolerances (median ≤ 0.15, p95 ≤ 0.35 stop)
  with every control on these photos.
- The peak tolerance (0.1 stop) is exceeded on two photos. The Z6 III's peak is
  +0.108 at its default (rebuilt highlights) and +0.103 to +0.110 with the controls.
  The Z50 II's +0.082 becomes +0.106 with Saturation −40 and +0.125 with Black & White,
  while its median above white stays at 0.004–0.006 stop. The peak is the brightest
  reduced pixel.
- Color stays within mean 5 and p95 15 except Saturation +30 on the Z 8 (mean 5.3,
  default 2.9) and Vibrance +40 on the Z5 II (5.6, default 4.0). On the Z 8, Saturation
  +30's added error is mostly below white: mean ΔE_ITP below 0.18 luminance 2.5 → 4.4,
  from 0.18 to white 2.9 → 7.6, above white 5.1 → 5.4. Looked up as SDR does (the A/B
  below), the same edit scores 4.87, so most of the added error is in the Saturation
  grid itself rather than in the cap; the cap adds 0.4.

**Decision: Saturation, Vibrance, the color mixer's Hue and Saturation, Calibration
and Black & White render in the HDR master;** the color mixer's Luminance stayed
refused until 2026-11-11 ([Band Luminance](#band-luminance)).

On the validation photos the Saturation +30 lookup was also compared with the grids
looked up as SDR does (up to white): that scores slightly closer for Saturation +30
(Z8 ΔE_ITP mean 4.87 against 5.26, above white 0.053 against 0.068 stop) and further
for Vibrance +40 (Z8 above white 0.121 against 0.064). The capped lookup stays, as the
patches above show it at larger slider values.

**SDR is unchanged.** SDR renders and the GPU look the grids up as before
(`Lookup::Sdr`); an HDR lookup exists only while a master renders. Rendered by the parent commit and by
this change, 12 photos of the dataset's render corpus (every 150th, 600 px), each with
a color edit (Saturation, Vibrance, the color mixer's Hue, Saturation and Luminance,
Calibration and Shadows tint) and a Black & White edit, with HDR off and with HDR on
(its SDR rendition), give 48 of 48 bit-identical renders. The render snapshots and
the SDR photo gate were not run: they score these same SDR renders.

#### Band Luminance

Fitted on 2026-11-10 to the color patches above at every band's Luminance ±50 and ±100
(through a linear profile, ±100 through the ACR3 curve), starting from Camera Raw's own
HDR render without the slider so that only the slider's effect is compared, and checked
on 2026-11-11 on the twelve photos of [Validation](#validation). Camera Raw's HDR
Luminance is the SDR grids' change with its value part applied to each ProPhoto channel
by that channel's level:

- **Per channel.** Each channel takes the value change in full up to 0.6 of white and
  none from white up, linearly between (`color_mixer::HDR_LUMINANCE_FADE`; fades from 0.5
  to 0.7 score alike). A fade by the color's value, as Vibrance's, fits no better than
  none.
- **By the scene's level.** Through the ACR3 curve the level that fades a channel is its
  scene value before the curve (as the mixer's other changes change it), not the
  rendered value: a color the curve brightens from a scene of 0.4 to 0.8 takes the full
  change. Fading by the rendered value left the ACR3 patches 31 (+100) and 64 (−100)
  median ΔE_ITP below white, by the scene's 20 and 39.
- **Its lookup.** The change is looked up at the color's value up to 0.5
  (`color_mixer::HDR_LUMINANCE_VALUE`; 0.4–0.6 score alike), where the grids still hold
  Camera Raw's SDR response, rather than up to 0.2 as the other changes are; below 0.5
  an HDR master's Luminance is then its SDR rendition's exactly. Above 0.5 the tables'
  hue and saturation changes move back to the 0.2 lookup by white: looked up at 0.5 up
  to white, they desaturate colors above white more than Camera Raw does (+5 to +30
  ΔE_ITP above white on the patches).

The rule's Python port on the probe DNGs, median ΔE_ITP against Camera Raw (RAWmakase's
renders of the same jobs matched the port to within 1 before the hue and saturation
blend was added; its Rust form is tested against SDR below 0.5):

| Luminance, every band | Above white | Below 0.5 | SDR render, below 0.5 | Before: as the other changes, above white |
| --- | --- | --- | --- | --- |
| +100, linear | 7.0 | 12.3 | 11.9 | 47 |
| −100, linear | 28.2 | 33.1 | 34.7 | 66 |
| +50, linear | 4.4 | 6.8 | 6.7 | 27 |
| −50, linear | 10.8 | 16.3 | 17.9 | 24 |
| +100, ACR3 | 12.4 | 19.6 | 3.3 | 53 |
| −100, ACR3 | 33.9 | 38.5 | 26.1 | 73 |

Through the ACR3 curve "below 0.5" is the scene's value, which the curve renders up to
0.9, where Camera Raw's own HDR render departs from its SDR render (Luminance +100: 14.7
ΔE_ITP at a scene of 0.2, which the curve renders at 0.4).

**Photos.** Adobe Standard, HDR limit 4: a mixed edit (Red −20, Orange +40, Yellow +25,
Green −30, Aqua +20, Blue −40, Purple +15, Magenta −15) on all twelve photos, and every
band at +100 on the six validation photos. Median / p95 above white and the peak in
stops, ΔE_ITP mean / p95; outside the tolerances in bold, the default render beside:

| Photo (split) | Default | Mixed edit | Every band +100 |
| --- | --- | --- | --- |
| Nikon Z 8 (validation) | 0.061 / 0.096, +0.078, 2.9 / 7.0 | 0.050 / 0.131, +0.077, **5.2** / 11.6 | 0.112 / 0.169, +0.077, 3.8 / 9.4 |
| Nikon Z f (validation) | 0.007 / 0.009, +0.007, 0.9 / 2.9 | 0.012 / 0.025, +0.009, 3.3 / 9.0 | 0.021 / 0.054, −0.012, 2.1 / 4.5 |
| Nikon Z6 III (validation) | 0.014 / 0.131, **+0.108**, 1.4 / 3.7 | 0.076 / 0.180, **+0.107**, 3.7 / 10.1 | **0.202** / 0.291, **+0.107**, 2.9 / 12.1 |
| Panasonic S1M2 (validation) | 0.061 / **0.395**, −0.012, **27.4 / 110** | 0.140 / **1.33**, −0.021, **30.8 / 113** | **0.251 / 0.579**, −0.035, **34.9 / 126** |
| Sony A7R III (validation) | 0.032 / 0.075, −0.011, 0.9 / 1.9 | 0.026 / 0.173, −0.011, 1.8 / 3.2 | 0.065 / 0.317, −0.013, 3.1 / 5.9 |
| Canon 850D (validation) | 0.032 / 0.035, +0.025, 1.6 / 2.4 | 0.047 / 0.071, +0.025, 3.2 / 6.4 | 0.015 / 0.044, +0.025, 2.2 / 4.5 |
| Nikon Z50 II (holdout) | 0.012 / 0.020, +0.082, 1.3 / 2.7 | 0.025 / 0.052, +0.015, 2.2 / 4.2 | – |
| Nikon Z5 II (holdout) | 0.017 / 0.025, −0.011, 4.0 / 8.2 | 0.027 / 0.081, −0.071, 4.9 / 8.3 | – |
| Panasonic S1M2ES (holdout) | 0.078 / **1.55**, −0.030, **24.1 / 91** | **0.204 / 1.60**, −0.030, **25.4 / 87** | – |
| Fujifilm X100V (holdout) | 0.030 / 0.063, **+0.360**, **5.6 / 19.4** | 0.081 / 0.229, **+0.360**, **10.5 / 20.3** | – |
| Sony A7R IV (holdout) | 0.045 / 0.061, +0.026, 1.4 / 3.9 | 0.145 / 0.177, +0.006, 3.6 / 10.1 | – |
| Pentax K-1 II (holdout) | none above white, +0.025, **9.6 / 29.7** | 0.145 / 0.202, **−0.115**, **11.6 / 30.3** | – |

The default column is the [Validation](#validation) table's (the Z5 II's ΔE_ITP as the
frozen family reads it).

- **The mixed edit** stays within the luminance tolerances wherever the default render
  does; the Z 8's ΔE_ITP mean is 5.2 (default 2.9), as Saturation +30's 5.3 is. Below
  0.5 RAWmakase's HDR and SDR renders agree to a median of 0.004 stop or less on every
  photo, as Camera Raw's (≤ 0.006).
- **Every band at +100** leaves the Z6 III 0.20 stop median above white (default 0.014).
  There Camera Raw's HDR Luminance strengthens with brightness up to white (+0.70 stop
  at a ProPhoto value of 0.16, +1.0 from 0.6 to 0.9) where its SDR effect stays flat and
  rolls off (+0.68 to +0.40), so the SDR-fitted grids can't give it.
- An earlier form that looked the tables' hue and saturation up at 0.2 below white too
  left the Z5 II's HDR render 0.12 stop brighter than its SDR rendition below 0.5 with
  the mixed edit (Camera Raw's: 0.006); the lookup above fixed it (0.004).

**Decision, 2026-11-11: band Luminance renders in the HDR master up to ±40**, the range
the photos measured, and refuses it beyond (`model::hdr::check_recipe`), as Whites is
limited to +50.

Beyond ±40, re-examined on 2026-11-11 under the [acceptance rule](#decisions) with the
same rule at every amount (effect error, median / p95, median over the photos or patch
frames; below white as for Highlights above):

| Edit | Captures | HDR below white | SDR below white | HDR above white |
| --- | --- | --- | --- | --- |
| Every band +100 | 6 photos | 0.031 / 0.120 | 0.035 / 0.120 | 0.055 / 0.200 |
| The mixed edit (±40, renders) | 12 photos | 0.042 / 0.183 | 0.039 / 0.124 | 0.058 / 0.141 |

At +100 the error above white is past SDR's below it (median 0.055 against 0.035, p95
0.200 against 0.120); beyond ±40 stays refused. On the synthetic color patches of
[Color stage](#color-stage), over the whole frame, every band at −100 and −50 scores
better in HDR than in SDR (median 0.061 / 1.140 against 0.111 / 1.783 at −100); no photo
is captured there. The ±40 edit that renders is past the rule too; it was rendered
before the rule and isn't re-scored by it.

Every band at −100 was captured on 2026-11-12 on the twelve photos: below white HDR
0.073 / 0.481 against SDR's 0.070 / 0.492, ΔE_ITP added +4.6 against +4.6, but above
white a median of 0.079 against SDR's 0.070 below it.

Above white the master's darkening was about a tenth too weak on bright colors (Nikon
Z 8 and Panasonic S1M2ES blocks a stop above white aside, which it over-darkened):
scaling the effect above white by 1.1 on the reduced blocks passed, while fading it by
the color's brightest channel instead of by channel (0.094 / 0.610) or ending the fade
later (0.081 / 0.397) did not. **Decision, 2026-11-12: negative band Luminance renders
down to −100**, its change growing up to 1.2 times as the color's brightest channel goes
from 0.5 to white (`color_mixer::HDR_LUMINANCE_DARKEN`; 0.1, 0.2 and 0.3 tried, 0.2 and
0.3 pass, 0.2 the smaller change), on the CPU and the GPU's HDR preview alike:

| Edit | HDR below white | SDR below white | HDR above white | ΔE_ITP added, HDR / SDR |
| --- | --- | --- | --- | --- |
| Every band −100 | 0.073 / 0.480 | 0.070 / 0.492 | 0.061 / 0.332 | +4.7 / +4.6 |
| The mixed edit (±40) | 0.042 / 0.183 | 0.039 / 0.132 | 0.054 / 0.110 | +1.8 / +1.3 |

The mixed edit's error above white falls from 0.056 / 0.141; its p95 below white stays
past SDR's, as before. Positive Luminance above +40 stays refused. SDR renders don't
change (48 of 48 renders of 24 photos at every band −80, in SDR and as an HDR edit's SDR
rendition, bit-identical to `main`'s).

**Positive Luminance up to +100 renders (2026-11-14).** On the six photos at every band
+100, Camera Raw's HDR effect against the master's, binned by the default render's
luminance, splits by color: near-neutral light is within about 0.05 stop at every level,
and saturated light is 0.15–0.25 stop short from about 1.5 stops under white to half a
stop over it (the Z6 III's at half a stop under white: +1.01 against +0.76), where the
master's channels fade. Camera Raw's own effect there is stronger than its SDR one, and
the curve is what differs: Camera Raw's patches through a linear profile take the SDR
grids' change (the master matches them), and those through the ACR3 curve are short as
the photos are. The master's positive change is therefore made stronger where the
profile's curve brightens the color (`color_mixer::hdr_luminance_lift`): by up to half
again, growing with the color's scene luminance from 0.35 to 0.6 (the fade's start), in
proportion to how far the curve brightens its luminance, in full from half a stop. The
fade by channel stays. Effect error median / p95 in stops, below white HDR / SDR, HDR
above white, ΔE_ITP added HDR / SDR, medians over the photos or patch frames:

| Edit | Rendering | Below white | Above white (allowed) | ΔE_ITP added | |
| --- | --- | --- | --- | --- | --- |
| Every band +100, six photos | faded by channel (before) | 0.031 / 0.119, 0.035 / 0.121 | 0.058 / 0.200 (0.045 / 0.131) | +1.35 / +1.05 | misses |
| | stronger by the color's scene luminance alone, 0.3 to 0.6, ×1.5 | 0.031 / 0.114 | 0.043 / 0.127 | +1.39 | passes |
| | the same by the curve's brightening, from 0.35 | 0.031 / 0.116 | 0.044 / 0.120 | +1.24 | passes |
| | by the curve's brightening, ×1.6, or from 0.3 or 0.4 | 0.031 / 0.113–0.117 | 0.047–0.056 / 0.123–0.141 | +1.22 to +1.40 | misses |
| | one gain of the color by its luminance or brightest channel, fades ending at 1 to 1.5 | 0.031–0.032 / 0.110–0.119 | 0.051–0.075 / 0.129–0.297 | +1.36 to +1.59 | misses |
| The mixed edit (±40), twelve photos | before | 0.042 / 0.183, 0.039 / 0.132 | 0.054 / 0.110 | +1.81 / +1.32 | |
| | by the curve's brightening | 0.042 / 0.185 | 0.045 / 0.110 | +1.82 | |
| Every band +100, linear-profile patches | before, and by the curve's brightening | 0.051 / 0.367, 0.054 / 0.454 | 0.024 / 0.137 | +2.78 / +3.03 | |
| | by the scene luminance alone | 0.095 / 0.566 | 0.035 / 0.186 | +5.74 | worse |
| Every band +50, linear-profile patches | before, and by the curve's brightening | 0.029 / 0.238, 0.032 / 0.332 | 0.014 / 0.080 | +0.77 / +2.28 | |
| | by the scene luminance alone | 0.050 / 0.350 | 0.021 / 0.100 | +2.14 | worse |
| Every band +100, ACR3 patches | before | 0.090 / 0.418, 0.057 / 0.468 | 0.087 / 0.323 | +3.44 / −0.94 | |
| | by the curve's brightening | 0.088 / 0.402 | 0.063 / 0.389 | +3.06 | |

The lift by scene luminance alone passes on the photos too, but makes the linear-profile
patches worse below white than the SDR rendition; by the curve's brightening it leaves
them as they render (identical scores), and improves the ACR3 patches and the mixed
edit's error above white. The pass on the photos is narrow (0.001 stop on the median
above white; the Z6 III goes from 0.167 to 0.041 above white, the S1M2 from 0.276 to
0.057). Patches at +50 through a curve and photos between +40 and +100 weren't captured;
the lift is in proportion to the amount, as the grids' change is. **Decision, 2026-11-14:
positive band Luminance renders in the master up to +100**, on the CPU and the GPU's HDR
preview (`gpu_develop_matches_cpu_hdr_master` covers +100). SDR renders don't change (30
of 30 SDR renders of the Luminance edits on the photos and 18 of 18 of the HDR edits' SDR
renditions, bit-identical to `main`'s).

### Vignette and grain

Measured with Camera Raw 18.7 on a synthetic DNG through `probe_dng.py` (a linear
profile, sensor white +4 stops): a checker of 32-pixel gray tiles at 0.03, 0.1, 0.25,
0.5, 1, 2, 4 and 8 times white over a 1536×1024 frame, so every level sits at every
distance from the centre. Highlight Priority, Color Priority and Paint Overlay at
Amount −100, −50 and +50 (Midpoint 50, Feather 50, Roundness 0), Highlight Priority
−50 with Highlights 50, and grain at Amount 50 and 100 (Size 25, Roughness 50), in HDR
at limit 8 and in SDR. Tile means and deviations are of each tile's inner 20 pixels.

- **Darkening** is a gain independent of level in HDR: at a quarter of the way out to
  the corners, −50 gives ×0.29 (Highlight and Color Priority) and ×0.25 (Paint
  Overlay) at every level from 0.1 to 8 times white; through the probe's linear
  profile the scene and the output are the same above the toe. In SDR, Highlight
  Priority's gain rises toward white (×0.41 at 0.69, ×0.91 at 0.99) as the default
  curve's shoulder holds it; Color Priority's and Paint Overlay's don't.
- **Lightening** by Paint Overlay and Color Priority, identical to each other in both
  renders, is SDR's paint rule v + (1 − v)·opacity on unclipped light: median 0.002
  stop, p95 0.037. Above white it darkens (+50: ×0.89 at eight times white). Highlight
  Priority's +50 blends the scene towards a white W with SDR's opacity: W is 14.4
  (p10–p90 13.5–15.2) at every level up to twice white and 14.9–15.2 at four and eight
  times.
- **Highlights 50** under −50 Highlight Priority changes nothing up to twice white and
  lifts four and eight times white to ×0.32 and ×0.43 (from ×0.29); SDR's smoothstep
  near white doesn't fit, and two levels don't settle another rule.
- **Grain**: its deviation in sRGB-curve-encoded values, relative to a quarter of
  white's, is 1.27, 1.10, 1.00, 0.94, 0.89, 0.84, 0.79 and 0.44 at 0.03 to 8 times
  white for Amount 50, within 0.02 for Amount 100, and 0.98 of SDR's at a quarter of
  white. SDR's fades by white (0.27 at 0.98).
- **Engine.** Rendered by the build with the rule (`PostCropVignette::apply_hdr`,
  `GrainField::noise_hdr`), each style's effect above white is within a median 0.000–
  0.010 stop of Camera Raw's (p95 0.003–0.069); over all tiles 0.001–0.022 (p95 up to
  0.29, and 2.0 for Highlight Priority −100, whose darkest corner tiles are in the
  scene tone stage's toe). Grain's spread is 0.98–1.01 of Camera Raw's from 0.1 to 8
  times white and 0.89–0.90 at 0.03.

Decision, 2026-11-10: the post-crop vignette and grain render in the HDR master on the
CPU (the GPU's HDR preview leaves them to it); a darkening vignette's Highlights
refuses the master.

**Photos (2026-11-11).** Highlight Priority −30 and Paint Overlay +30 with grain 40
(Size 25, Roughness 50), Midpoint and Feather 50, Adobe Standard DCPs, HDR limit 4, on
the twelve photos of [Validation](#validation); each edit's effect is its render
against the photo's default render, ours against Camera Raw's frozen one, in 8× blocks
by squared distance from the centre (quarters to the corners).

- **Highlight Priority through the profile's curve alone** (the first rule) darkened
  too little away from the centre: in the outer quarter +0.07 to +0.24 stop (Camera
  Raw's corners −1.23 to −1.77 stops; the 850D's −1.63 rendered −1.08), most in dark
  areas (+0.04 to +0.19), not above white (±0.01).
- **Through the master's own neutral response** (`pipeline::hdr_neutral_response`:
  the scene tone stage, toe included, and the finish at the edit's settings) the
  effect is within ±0.06 stop in every quarter on every photo, ±0.015 in dark areas,
  and the corners render −1.20 to −1.75 stops. On the synthetic tiles this also
  brings Highlight Priority −50's p95 over all tiles from 0.22 to 0.03 stop and −100's
  from 2.0 to 1.5.
- **Paint Overlay +30 with grain** is within ±0.02 stop in every quarter (the
  Panasonic S1M2ES −0.08 in the outer one). Grain's pattern is not Camera Raw's, so
  its blocks differ by noise: mean ΔE_ITP 2.7–6.1 against the default render's
  0.9–5.6 on the photos that pass by default.

Decision, 2026-11-11: Highlight Priority exposes through the master's neutral
response.

**The vignette's Highlights (2026-11-12).** On the tile checker (a linear profile),
Camera Raw 18.7's HDR Highlight Priority −50 keeps the gain it has without Highlights
up to twice white at every Highlights, and protects only four and eight times white,
almost in proportion to Highlights: the outer ring's gain at eight times white is 0.398,
0.457, 0.516, 0.575 and 0.634 at Highlights 0, 25, 50, 75 and 100 (0.377 to 0.431 at
four times), the same at HDR limits 4 and 8. Its SDR protection rises from about half of
white (0.456 at half, 0.558 at white). Color Priority −100 with Highlights 100 leaves
light from white up untouched in HDR (gain 1.000), where SDR's gain is 0.696 at white.
A rule fitted to these tiles would be checked on nothing else (the photo captures carry
no Highlights); the vignette's Highlights stays refused.

### Point Color

Measured with Camera Raw 18.7 on the Color Grading probe's color patches (12 hues at
HSV saturations 0.3 and 0.6, 0.125 to 8 times white, a linear profile), HDR limit 8 and
SDR, with one swatch sampled at an orange (hue 30°, saturation 0.6, value 0.5):
Hue, Saturation and Luminance +50 and Luminance −50 at Lightroom's default ranges,
Hue and Luminance +50 with the whole luminance range, a blue swatch's Luminance −50,
and a swatch sampled at value 2 (which Camera Raw drops, as RAWmakase does).

- **The HDR domain is Color Grading's.** Luminance +50 brightens the orange ×1.32,
  ×1.68, ×2.18, ×3.51, ×6.06, ×3.54 and ×1.42 at 0.125 to 8 times white (SDR: ×1.32,
  ×1.54, ×1.58, then clipped). SDR's value gain of ×1.55 applied in u = x / (1 + 15x/16),
  clipped at u = 1, gives ×1.6, ×1.72, ×2.24, ×3.2, ×8 (held to ×6 by the selection),
  ×4.0 and ×2.0.
- **Selection.** Hue +50 turns the orange by 9.8°–19.9° up to white, 16.4° at twice
  white, 8.2° at four times and 1.8° at eight; with the whole luminance range 17.9°–
  19.9°, 16.4°, 8.6° and 3.8°. In u these colors lose saturation (an orange at eight
  times white has 0.12), so the swatch's saturation range selects less of them.
- **Engine.** `point_colors_hdr` (SDR's swatches on each channel in u, clipped at 1
  and mapped back; a pixel brighter than 16 is scaled to 16 and back) renders the
  effect on luminance within a median 0.001 stop of Camera Raw's for every swatch (p95
  0.005–0.096), and mean ΔE_ITP 0.39–1.31 over the color patches, 0.42–2.42 above
  white (Luminance +50 the worst; the default render 0.28). RAWmakase's SDR Point
  Color on the same patches is within 0.27–0.51.

Decision, 2026-11-11: Point Color renders in the HDR master by this rule, on the CPU
(the GPU's HDR preview leaves it to it).

### Color grading

Measured with Camera Raw 18.7 on a synthetic probe through `probe_dng.py` (a linear
profile, sensor white +4 stops): 49 grays from 2^−8 to 16 times white in quarter stops,
and 12 hues at HSV saturations 0.3 and 0.6 from 0.125 to 8 times white. Each region's
tint at hues 30 and 210 (saturation 50), Highlights at hue 40 and saturation 100, every
region's Luminance at ±50 (Highlights at ±100 too), a blue Highlights tint at Blending
100 and Balance ±50, a blue Shadows tint at Balance −50 and a split tone, in HDR at
limit 8 and in SDR; six of them also at limits 2.3 and 4. Gains are each render's
ProPhoto channels against the same probe's default render.

- **Where the regions sit.** Below about a quarter of white the HDR gains are the SDR
  ones (the default renders agree there). Above, they are not SDR's gain held at white:
  Highlights' blue tint at saturation 50 is ×1.97 on blue at 2.8 times white (SDR's
  largest, at half of white, ×1.21) and ×1.00 at 16; Global's blue tint and Luminance
  +50 are a constant gain (×1.33, ×1.27) up to about 1.4 times white, fading to ×1.00
  at 16; Highlights Luminance −50 keeps darkening, ×0.375 at 16.
- **One domain explains them.** The SDR transfer of each channel, measured on the SDR
  ramp, applied in u = x / (1 + b x) and mapped back, renders every setting's HDR ramp
  to a mean 0.012 stop with b = 15/16 (16 times white at u = 1), and 0.010 with a
  fitted b of 0.945; a fitted power n in x / (1 + (b x)^n)^(1/n) gives 0.009 (n = 0.96).
  RAWmakase uses 15/16. The same rule applied to a shared scale of the pixel (its
  largest channel or its luminance) leaves 7–10 times the color error, so the domain
  is per channel, as SDR's grading is.
- **The limit doesn't move it.** At limits 4 and 8 every gain is the same to 0.01; at
  2.3 they agree up to where the limit rolls off.
- **Engine.** `ChannelCurves::apply_hdr` renders the probe's effect on luminance to a
  median 0.000–0.008 stop on the grays (worst sample 0.285, Highlights Luminance −50 at
  16 times white, where Camera Raw's ×0.375 is RAWmakase's ×0.31), and on the color
  patches above white to a median 0.000–0.106 stop (p95 ≤ 0.195). Color above white:
  mean ΔE_ITP 0.3–3.7 for Shadows, Midtones, Global and Luminance, 3.4–12.2 for the
  Highlights tints (blue under Balance +50 or Blending 100 the worst, 12.1–12.2;
  hue 40 at saturation 100, 8.8); the default render is 0.2. Camera Raw lifts the
  lowest channel of a saturated color under a strong tint above white (a cyan at
  four times white: red 1.60 → 2.10 under a blue Highlights tint, which the
  per-channel rule takes to 1.22). RAWmakase's SDR grading of the same patches is
  within mean ΔE_ITP 0.2–1.8 of Camera Raw's SDR.

Decision, 2026-11-10: Color Grading renders in the HDR master by this rule, after the
color mixer as in SDR, and on the GPU's HDR preview. The strong-tint color error
above white stays open; Camera Raw captures of photos with grading were paused when
this was decided, so the photo validation followed.

**Photos (2026-11-11).** A split tone (Shadows hue 210 saturation 25, Highlights 40/30),
a Highlights tint 40/40 with Highlights Luminance +30, and a Global tint 210/20 with
Midtones Luminance −20, Blending 50, Adobe Standard DCPs, HDR limit 4, on the twelve
photos of [Validation](#validation): median above white 0.002–0.086 stop, p95
0.004–0.16 but on the two Panasonics (0.40–1.64, as at their defaults), mean ΔE_ITP
within 0.5 of each photo's default render (the Z 8 3.2–3.3 against 2.9), peaks within
the default's but on the Z50 II with the Global tint (+0.169 against +0.082, past the
0.1-stop tolerance its default meets; its median above white is 0.021). The other
photos that fail a tolerance fail it at their default render for the reasons under
[Validation](#validation).

SDR renders do not change: `ChannelCurves::apply` and the GPU's SDR `grade` are the
same code as before, and `apply_hdr` is reached only from the HDR master's finish.

### Defringe

Measured with Camera Raw 18.7 on the Color Grading probe's color patches (12 hues at
HSV saturations 0.3 and 0.6, 0.125 to 8 times white, a linear profile), Purple Amount
20 (hues 30–70) and Green Amount 20 (hues 40–60), HDR limit 8 and SDR; saturation kept
is the patch centre's HSV saturation in linear ProPhoto against the default render's.

- **HDR removes the same share at every brightness.** Purple: the 270°–330° patches at
  saturation 0.6 keep ×0.83, ×0.04, ×0.05, ×0.01 at 0.125 to four times white, the same
  to 0.01–0.04 at every level. Green: the 120°–150° patches keep ×0.10–0.17 and
  ×0.03–0.09. SDR keeps more towards its top (Purple ×0.70 and ×0.62, Green ×0.65 and
  ×0.81 at its brightest patches), where the rendition rolls colors off to white. At
  eight times white Camera Raw's renders of these patches change hue (the probe's
  highlight handling) and the selected patches are others; that level is left out.
- **Engine.** `defringe_hdr` takes a color with its brightest channel at white when
  brighter, applies SDR's operator there and scales it back. Rendered by the build, the
  share kept is the same at every level from white up (Purple ×0.11, ×0.07, ×0.65;
  Green ×0.09, ×0.07, ×0.92) and the hues selected are SDR's. The error against Camera
  Raw is SDR's selection, which RAWmakase's SDR render of the same patches shows too
  (Purple ×0.20, ×0.12, ×0.66 kept at a quarter of white where Camera Raw keeps ×0.04,
  ×0.05, ×0.01; mean ΔE_ITP 2.3 in SDR). Mean ΔE_ITP against Camera Raw's HDR render,
  default 0.26: Purple 5.7 (6.8 above white), Green 3.2 (5.5).

Decision, 2026-11-10: Defringe renders in the HDR master by this rule, on the CPU (the
GPU's HDR preview leaves it to it). Its hue selection is SDR's, with SDR's error.

**Photos (2026-11-11).** Camera Raw 18.7 rendered the twelve photos of
[Validation](#validation) with Purple Amount 8 (hues 30–70) and Green Amount 4 (hues
40–60), in HDR (limit 4) and in SDR; each edit's effect is its chroma (ICtCp Ct, Cp) in
8× blocks against the photo's default render, RAWmakase's against Camera Raw's, on the
blocks either changes most (the top 1% of each).

| | Camera Raw HDR | Camera Raw SDR | RAWmakase SDR | RAWmakase HDR |
| --- | --- | --- | --- | --- |
| Chroma kept below white, on the blocks Camera Raw's HDR changes (four photos) | ×0.67–0.74 | ×0.45–0.63 | ×0.41–1.00 | ×0.39–1.00 |
| Z 8 sky, 3–99 times white (8,643 blocks) | ×0.47 | ×1.00 | ×1.00 | ×1.00 |
| Z 8 sky, 1–3 times white (2,875 blocks) | ×0.73 | ×1.00 | ×1.00 | ×1.00 |

- **Below white** Camera Raw's HDR Defringe removes less than its SDR one on the same
  blocks; RAWmakase's master removes what its SDR render removes.
- **Above white** Camera Raw takes a bright, saturated part of the Z 8's blue sky
  (Oklab hue 0.653–0.677, chroma 0.08–0.10, at 2.7–3.7 times white), a smooth patch,
  not edges, that neither SDR render touches; the paler, brighter rest of the sky
  (×5 white, chroma 0.06) it keeps. Over all twelve photos, bright blues (hue 0.60–0.70)
  keep a median ×0.81–1.00 at every level, so the selection depends on more than hue
  and brightness.
- **Relative error** (mean |RAWmakase's change − Camera Raw's| over Camera Raw's mean
  change, on those blocks): median 0.94 in SDR and 1.49 in HDR (means 0.99 and 1.58);
  HDR is worse than SDR by more than 0.2 on 8 photos, from 0.94 to 1.29 on the Z 8 and
  from 1.17 to 3.29 on a Sony ARW (DSC03793). Above 1, leaving Defringe out would be
  closer to Camera Raw's master.
- **Color Grading's HDR domain** (each channel through x/(1 + 15x/16), the operator, and
  back) leaves RAWmakase's change on the photos within 4% of what it was and worsens the patches: Purple
  mean ΔE_ITP 5.8 (8.6 above white), Green 6.3 (12.1), against 6.0 (7.6) and 3.0 (5.3).

Decision, 2026-11-11: Defringe refuses the master again ("Defringe is not supported in
HDR yet"); the edit and its SDR rendition keep it.

Re-examined on 2026-11-12 under the [acceptance rule](#decisions), with RAWmakase's HDR
renders of the twelve photos (CC0 copies) through #1002's operator, its change scaled to
a fraction of SDR's. The relative error here is taken over the 2% of blocks either render
changes most, below white (both of Camera Raw's renders below it) and above white (its
HDR base above it), the median over the photos; SDR's own below white is 1.49 (above 1:
in SDR too, leaving Defringe out is closer to Camera Raw).

| HDR change, of SDR's | Below white | Above white |
| --- | --- | --- |
| ×1 (#1002) | 3.78 | 1.29 |
| ×0.6 (Camera Raw's HDR removal over its SDR one below white, 0.30 / 0.46 kept-chroma loss) | 1.86 | 1.00 |
| ×0.4 | 1.20 | 1.00 |

Only a change weaker than Camera Raw's own HDR one passes, and only because it comes
closer to leaving Defringe out, which SDR's operator is already further from Camera
Raw than; the bright blues Camera Raw takes above white are not selected at all (above
white ≈ 1.00, no change). **Defringe stays refused in HDR**; it needs SDR parity of the
hue selection first.

**Modelled on Camera Raw's HDR behaviour (2026-11-12).** Scored as above, with
RAWmakase's HDR renders of the same twelve photos (CC0 copies, the same edits), each
against its render without Defringe:

- On the blocks Camera Raw's HDR Defringe changes most below white (the top 1%), SDR's
  operator at full strength removes what Camera Raw does (chroma kept ×0.68, as
  Camera Raw's). Its error is elsewhere: it changes blocks Camera Raw leaves alone
  (mean change 0.032 where Camera Raw's is under 2%). Those are mostly very dark and
  faint (median luminance 0.010 against 0.071, Oklab chroma 0.012 against 0.026 on the
  blocks both change) and away from sharp changes of luminance (a range of 1.2 stops
  across 3×3 blocks against 2.0).
- A weight on the luminance range around each pixel alone removes Camera Raw's and the
  rest alike (with the change at ×0.6, kept ×0.87–0.93 on Camera Raw's blocks and the
  rest 0.008–0.013), as a weaker change does (×0.4: ×0.87, 0.013). A weight on the
  color's own Oklab chroma tells them apart (none below 0.015, full from 0.04: ×0.87 on
  Camera Raw's blocks, 0.006 elsewhere), and the two together more so.

| Master's Defringe (SDR's operator ×1) | Below white | Above white | Kept on Camera Raw's blocks | Change elsewhere |
| --- | --- | --- | --- | --- |
| Unweighted (#1002) | 3.78 | 1.29 | ×0.68 | 0.032 |
| ×0.4 | 1.18 | 1.00 | ×0.87 | 0.013 |
| Luminance range (8 px, full from 2 stops), ×0.6 | 1.57 | 0.99 | ×0.87 | 0.013 |
| Chroma 0.015–0.04 | 1.48 | 1.15 | ×0.87 | 0.006 |
| Chroma 0.02–0.05 | 1.25 | 1.11 | ×0.92 | 0.003 |
| Chroma 0.01–0.03, range (4 px, 2 stops) | 1.15 | 1.09 | ×0.87 | 0.007 |
| **Chroma 0.015–0.04, range (4 px, 1 stop)** | **1.06** | **1.09** | ×0.89 | 0.004 |

Above white, Camera Raw takes chroma only where a blue's brightest Display P3 channel
is 4.5–6.5 times white and it is saturated: the Z 8's sky at saturation (1 − min/max)
0.5–0.8 keeps ×0.51–0.56, a Sony ARW's (DSC03793) ×0.75–0.80; the Z 8's paler blues at
6–8 times white, and every photo's blues below four times white (Panasonic,
Fujifilm, Sony and Panasonic RW2 skies at 1–3 times white), keep theirs. Taking half
the chroma of blues in that band (Oklab hue 0.63–0.675, saturation above 0.55) brings
the Z 8 above white from 0.99 to 0.73; the median over the photos stays 1.09, set by
photos where Camera Raw changes almost nothing above white (Panasonic 3.6, Fujifilm
1.8). Fading the master's operator out above white would lower that median to 0.98,
but the synthetic patches show Camera Raw removing the same share at every brightness,
so it is not done.

Per photo, the chosen weights score below white within 0.2 of RAWmakase's own SDR
score on every photo and at or below it on eleven (SDR 0.31–2.46, HDR 0.27–2.02). The
weights and the band are fitted on these twelve photos, which are also the photos the
rule is applied on; no other HDR Defringe captures exist. SDR renders are
bit-identical to `main` (36 renders of the twelve photos, Defringe on and off), and so
are HDR renders without Defringe.

Decision, 2026-11-12: Defringe renders in the HDR master by this model
([Defringe](../hdr.md#defringe)): HDR below white 1.06 and above white 1.09, against
SDR's 1.49. Defringe with Black & White stayed refused (the master's pass follows the
gray mix; since rendered, below). RAWmakase's SDR Defringe keeps its selection, whose error is SDR's own.

**Defringe with Black & White (2026-11-14).** Camera Raw 18.7 rendered Black & White
with and without Defringe (Purple 8, hues 30–70; Green 4, hues 40–60) on the six photos
of [the last refusals](#the-last-refusals-on-photos-2026-11-13), HDR limit 4 and SDR (the
SDR render opens as a gray document, taken to Display P3 through its own profile). In
HDR, Defringe changes nothing under Black & White: on every photo the largest change of
any factor-8 block is under 0.005 stop (p99 0.001). In SDR it changes up to 0.16 stop
(the Z 8; at most 1% of the blocks by more than 0.01 stop), as RAWmakase's SDR Defringe,
which precedes the gray mix, does. The master's Defringe follows the gray mix and
changes nothing either: scored by the [acceptance rule](#decisions), Defringe's effect
over the Black & White render is 0.000 stop off below and above white (SDR 0.001),
ΔE_ITP added +0.00 against +0.01. Decision, 2026-11-14: Defringe with Black & White
renders in the master.

### Masks

A mask's adjustment is added to the photo's own in RAWmakase's stages: its Temp and
Tint scale the white balance, its Exposure the scene, its Shadows the local tone map's
gain and its Texture the texture image, each weighted by the mask, and the HDR master
renders those stages as it renders the global sliders. Rendered by RAWmakase, a mask
over the whole frame gives the global slider's master to 0.2% (Exposure +1, Shadows
+50, Texture +40, on gray and colored patches from 0.02 to 3 times white). Range masks
select from the SDR rendition (the edit developed with HDR off), so a Luminance Range
mask brightens the same patches of a gray ramp in the master as in the SDR rendition.

Decision, 2026-11-10: masks render in the HDR master with Temp, Tint, Exposure,
Shadows and Texture; any other slider in an active mask refuses it by name.
Decision, 2026-11-11: Contrast, Color, Sharpness and Noise render too (below). Contrast,
Whites, Blacks, Hue, Saturation and Color are operators of their own, fitted on SDR
renders, and Sharpness and Noise work on the SDR rendition's detail; Highlights has no
HDR rendering globally, and a mask's Clarity and Dehaze aren't measured. A masked master renders on the CPU;
the GPU's HDR preview doesn't port masks yet.

**Camera Raw (2026-11-11).** Camera Raw 18.7 rendered the Color Grading probe's patches
(grays from 2^−8 to 16 times white and color patches, a linear profile, HDR limit 8
and SDR) with a radial mask covering the whole frame, each slider alone, and with the
global slider of the same value. Effects are luminance in stops, medians over the
patches (and ΔE_ITP means):

| Slider | Camera Raw's mask against its global slider | RAWmakase's mask against Camera Raw's | RAWmakase's global slider against Camera Raw's |
| --- | --- | --- | --- |
| Exposure +1 | 0.000 (0.39) | 0.001 (0.24) | — |
| Exposure +1 at Amount 50 | 0.001 (0.36) | 0.002 (0.23) | — |
| Shadows +50 | 0.039 (3.8) | 0.061 (3.6) | 0.030 (2.8) |
| Texture +50 | 0.000 (0.0) | 0.027 (8.1) | 0.027 (8.1) |
| Temp +30 | — | 0.106 (11.6) | — |
| Contrast +50 | 0.165 (9.6) | refused | |
| Whites +40 / −50 | 0.140 / 0.159 (6.3 / 7.0) | refused | |
| Blacks −50 | 0.287 (27.9) | refused | |
| Saturation +50 | 0.059 (10.6) | refused | |
| Highlights −50 | 0.115 (8.1) | refused | |

- A mask's Exposure and Texture are their global sliders in Camera Raw's HDR render
  too, and its Shadows nearly (0.039 stop at +50, the mask curve). RAWmakase's mask renders Exposure to 0.001 stop and Texture to the
  global operator's own error (Texture's flat patches carry the global Texture's
  error); its Shadows is 0.061 stop off, twice the global slider's 0.030 (Camera Raw's
  own mask and global Shadows differ by 0.039): Camera Raw's mask curve, which
  RAWmakase's mask Shadows takes since 2026-12-11 ([Mask Highlights](#mask-highlights)).
- A mask's Temp is a gain of the scene in Camera Raw's HDR render, the same from 0.01
  to 8 times white (red ×1.12, blue ×0.84 at +30), as RAWmakase renders it; RAWmakase's
  local Temp is weaker (red ×1.015, blue ×0.92), as in SDR, where its mask is 0.064
  stop and ΔE_ITP 6.5 from Camera Raw's.
- Contrast, Whites, Blacks, Saturation and Highlights in a mask are not their global
  sliders in Camera Raw either (0.06–0.29 stop).

**A mask's own operators (2026-11-11).** Scored by the
[acceptance criterion](#decisions) on the same captures: each slider's effect (the
masked render's luminance over the base render's, in stops) against Camera Raw's, its
median and p95 over the patches, and the mean ΔE_ITP of the masked renders; HDR and SDR
on the 155 patches below 0.9 in Camera Raw's SDR base render, and HDR alone on the 87
above white.

| Mask slider | HDR below 0.9 | SDR below 0.9 | HDR above white | Result |
| --- | --- | --- | --- | --- |
| Contrast +50 (below white only) | 0.047 / 0.228, 4.6 | 0.058 / 0.229, 4.8 | 0.000 / 0.012, 0.4 | renders |
| Color, hue 40 (fading out by white) | 0.037 / 0.089, 9.4 | 0.056 / 0.101, 14.2 | 0.000 / 0.004, 0.4 | renders |
| Color, hue 40, not fading | 0.047 / 0.097, 22.7 | 0.056 / 0.101, 14.2 | 0.020 / 0.065, 34.1 | |
| Saturation +50 | 0.081 / 0.304, 10.4 | 0.027 / 0.197, 8.9 | 0.078 / 0.269, 10.5 | refused |
| Whites +40, SDR's curve | 0.069 / 1.26, 22.9 | 0.003 / 0.034, 1.1 | 2.05 / 3.32, 122 | refused |
| Whites −50, SDR's curve | 0.080 / 1.02, 16.7 | 0.001 / 0.002, 0.2 | 1.80 / 3.06, 108 | refused |
| Blacks −50, SDR's curve | 0.097 / 1.36, 23.8 | 0.003 / 0.057, 1.4 | 1.97 / 3.34, 119 | refused |
| Shadows +50 (rendered since #1003) | 0.071 / 0.178, 4.1 | 0.033 / 0.173, 3.1 | 0.045 / 0.077, 2.5 | |
| Temp +30 (rendered since #1003) | 0.107 / 0.117, 11.5 | 0.086 / 0.115, 8.2 | 0.106 / 0.113, 12.2 | |
| Texture +50 (rendered since #1003) | 0.018 / 0.078, 9.0 | 0.025 / 0.070, 6.6 | 0.029 / 0.036, 7.6 | |

- **Contrast.** Camera Raw's HDR mask Contrast is its SDR mask's below white, as a
  function of the linear value (+0.112 stop at 0.71 times white, SDR's +0.11 there),
  and changes nothing from 1.19 times white up. RAWmakase renders SDR's mask curve
  (the global Contrast curve at the mask's value, which is stronger than Camera
  Raw's in the shadows, −1.48 stop at 0.001 against −0.50, in SDR too) up to white
  and the identity above.
- **Color.** Camera Raw's HDR mask Color tints as its SDR one up to a quarter of
  white (saturation ×1.08), less at half of white (×1.06 against SDR's ×1.08) and not
  at all from white up, where SDR's tint fades only by clipping. RAWmakase applies
  its SDR tint of the scene in full up to a quarter of white and fades it out by
  white on the pixel's brightest channel (smoothstep).
- **Saturation.** Camera Raw's HDR mask Saturation +50 multiplies HSV saturation by
  1.20–1.21 at every level from an eighth of white to eight times white, value
  ×1.004. RAWmakase's SDR mask Saturation (Oklab chroma ×1.5) gives ×1.35 and value
  ×1.11 in the master at every level, 0.098 stop off; in SDR, white's clip takes
  most of that back above half of white, so SDR scores better. Hue is the same Oklab
  operator and is not measured; both stay refused.
- **Whites and Blacks.** Camera Raw's HDR mask Whites +40 and −50 have one shape:
  +0.17 / −0.21 stop at 0.001 times white rising to +0.33 / −0.40 at 16 times, 0.87
  of the SDR mask's largest effect (+0.375 / −0.461); below white they are not its SDR
  mask's (+0.230 at 0.015 against SDR's +0.282). Its HDR mask Blacks −50 crushes
  further than SDR's (−4.15 stops at 0.049, SDR −2.28) and brightens above white
  (+0.05 at 1.19, +0.39 at 16). RAWmakase's SDR mask curves are within 0.003 stop of
  Camera Raw's SDR renders and fall steeply above white. With one setting each, a fit
  to these shapes could not be checked on another; they stay refused.
- **Sharpness and Noise** render as SDR's operators on the master's encoded values,
  as global sharpening does: they change detail, not tone (a flat patch keeps its
  light, above white too). Not measured against Camera Raw.
- **Already rendered.** Mask Shadows and Temp, rendered since the decision of
  2026-11-10, score worse in HDR than in SDR on these patches (0.071 against 0.033
  stop, and 0.107 against 0.086). They stay rendered: the criterion is applied to
  controls the master refuses, and refusing them now would take the master from
  edits that have it.

**Whites in a mask (2026-11-12).** Camera Raw 18.7's HDR mask Whites on the gray and
color patches (a whole-frame mask; −100, −50, +20, +40 and +100, HDR limit 8) is one
shape over brightness times an amplitude: normalised by its effect at 16 times white,
the five settings' effects agree within 0.015 from 2^−10 to 16 times white (0.54 of it at
2^−10, 0.93 at half of white, 0.96 at white). The amplitude is 0.870–0.877 of the largest
change SDR's mask Whites curve makes at the same setting (+100: 0.726 stop against SDR's
0.828; −100: −0.722 against −0.829). Rendered so (the mean shape, 0.874 of SDR's
largest change, as a gain of the pixel's luminance), against Camera Raw (median / p95
effect error in stops, ΔE_ITP added over the default render):

| Setting | HDR below 0.9 | SDR below 0.9 | HDR above white |
| --- | --- | --- | --- |
| −100 | 0.007 / 0.030, +0.3 | 0.001 / 0.076, −1.5 | 0.004 / 0.008, +0.2 |
| −50 | 0.003 / 0.005, +0.5 | 0.001 / 0.002, +0.2 | 0.003 / 0.003, +0.4 |
| +20 | 0.003 / 0.006, +0.2 | 0.003 / 0.066, +1.1 | 0.003 / 0.004, +0.1 |
| +40 | 0.002 / 0.003, +0.5 | 0.003 / 0.034, +1.1 | 0.003 / 0.003, +0.3 |
| +100 | 0.008 / 0.042, +0.9 | 0.002 / 0.168, +2.3 | 0.002 / 0.012, +0.4 |

Within the criterion's 0.01 stop below white everywhere and closer than SDR above it.
At −100 SDR's added ΔE_ITP is negative because white's clip hides the patches' color
error; the master's +0.3 is below a ΔE_ITP of 1. The shape is fitted on these
patches; Camera Raw captures of photos with a mask's Whites are queued to check it.
Decision, 2026-11-12: a mask's Whites renders in the HDR master by this rule; Blacks
stays refused.

**Clarity and Dehaze in a mask (2026-11-12).** After global Clarity (0 to +50) and
Dehaze (±30) came to render in the master, Camera Raw 18.7 rendered a whole-frame mask
with Clarity +25 and +50 and Dehaze +30 and −30 on three validation photos (Nikon Z 8
and Z f, Sony A7R III; Adobe Standard, HDR limit 4 and SDR). The mask's value adds to
the photo's own in the global sliders' stages, so RAWmakase's whole-frame mask renders
the global slider's master (a test). Its effect against Camera Raw's (median stops on
factor-8 blocks, mean ΔE_ITP):

| Photo, mask slider | HDR below 0.9 | SDR below 0.9 | HDR above white |
| --- | --- | --- | --- |
| Z 8, Clarity +25 / +50 | 0.323, 18.7 / 0.604, 30.6 | 0.284, 17.5 / 0.492, 26.7 | 0.032 / 0.065 |
| Z 8, Dehaze +30 / −30 | 0.061, 11.4 / 0.235, 17.4 | 0.060, 11.2 / 0.209, 16.4 | 0.110 / 0.043 |
| Z f, Clarity +25 / +50 | 0.083, 9.1 / 0.165, 12.6 | 0.081, 8.7 / 0.163, 12.1 | 0.007 / 0.014 |
| Z f, Dehaze +30 / −30 | 0.097, 10.5 / 0.056, 11.4 | 0.080, 9.4 / 0.044, 11.1 | 0.071 / 0.019 |
| A7R III, Clarity +25 / +50 | 0.050, 3.7 / 0.093, 6.4 | 0.050, 3.5 / 0.093, 6.0 | 0.130 / 0.235 |
| A7R III, Dehaze +30 / −30 | 0.104, 6.0 / 0.235, 12.1 | 0.104, 5.9 / 0.234, 12.0 | 0.096 / 0.733 |

The master is further from Camera Raw than the SDR rendition on every photo and
setting, by color where not by luminance, and on the A7R III's small highlights above
white by up to 0.73 stop.

Scored as the acceptance criterion is applied to the global sliders (the median over
the photos, 0.01 stop below white, ΔE_ITP added over the default render within 1):

| Mask slider | HDR below white | SDR below white | HDR above white | ΔE_ITP added, HDR / SDR |
| --- | --- | --- | --- | --- |
| Clarity +25 | 0.086 | 0.085 | 0.032 | +2.80 / +2.74 |
| Clarity +50 | 0.174 | 0.171 | 0.065 | +6.32 / +6.18 |
| Dehaze +30 | 0.100 | 0.082 | 0.096 | +3.55 / +3.48 |
| Dehaze −30 | 0.224 | 0.204 | 0.043 | +8.41 / +7.68 |

Camera Raw's mask is stronger than its own global slider, in SDR and HDR alike: its
mask Dehaze's effect is 1.25–1.36 times its global Dehaze's, its mask Clarity's 1.14–1.22
times, on each photo. RAWmakase's mask renders the global slider. Scaling the mask's
Dehaze by 1.3 and Clarity by 1.15 makes every setting pass, but only by moving the SDR
rendition further from Camera Raw too (Clarity +50 0.182 against 0.171 unscaled,
Dehaze +30 0.098 against 0.082), so it was not kept.

Decision, 2026-11-12: a mask's Clarity renders where every pixel's Clarity, with the
photo's own, stays from 0 to +50; a mask's Dehaze stays refused.

**Mask Dehaze on six photos (2026-11-13).** Camera Raw 18.7 rendered the same mask
Dehaze ±30 on three more CC0 photos (the Z6 III's, the Panasonic S1 II's and the EOS
850D's), and the three above were rendered again with `main` 50c199a9 (Dehaze down to −50,
#1070). Effect error median below white, HDR / SDR, and above white, per photo:

| Photo | +30 below | +30 above | −30 below | −30 above |
| --- | --- | --- | --- | --- |
| Z 8 | 0.065 / 0.065 | 0.110 | 0.224 / 0.204 | 0.043 |
| Z f | 0.100 / 0.082 | 0.071 | 0.057 / 0.047 | 0.019 |
| A7R III | 0.105 / 0.105 | 0.096 | 0.238 / 0.236 | 0.733 |
| Z6 III | 0.099 / 0.098 | 0.021 | 0.169 / 0.165 | 0.147 |
| S1 II | 0.150 / 0.142 | 0.075 | 0.183 / 0.147 | 0.118 |
| EOS 850D | 0.058 / 0.057 | 0.119 | 0.212 / 0.212 | 0.055 |

On the medians over the six photos, +30 meets the [acceptance rule](#decisions): 0.0996
against 0.0901 below white, 0.085 above it, ΔE_ITP added +3.50 against +3.14. −30
doesn't: 0.1976 against 0.1845 below white (ΔE_ITP +6.99 against +6.58). The margin at
+30 is small (0.0005 stop), and it comes from the three added photos, where the master
is within 0.008 of the SDR rendition; the Z f still misses by 0.018.

Decision, 2026-11-13: a mask's Dehaze renders from 0 to +30 (overlapping masks added),
and up to +100 with the photo's own; negative mask Dehaze stays refused.

**Mask Dehaze +60 and +100 (2026-11-14).** Camera Raw 18.7 rendered the same whole-frame
mask at Dehaze +60 and +100 on the six photos of [the last
refusals](#the-last-refusals-on-photos-2026-11-13) (HDR limit 4 and SDR), scored with
`main` after #1083 by the [acceptance rule](#decisions). Effect error median below
white, HDR / SDR, and above white, per photo:

| Photo | +60 below | +60 above | +100 below | +100 above |
| --- | --- | --- | --- | --- |
| Z 8 | 0.091 / 0.090 | 0.224 | 0.149 / 0.148 | 0.168 |
| Z f | 0.278 / 0.231 | 0.147 | 0.544 / 0.508 | 0.257 |
| A7R III | 0.219 / 0.219 | 0.148 | 0.954 / 0.954 | 0.184 |
| Z6 III | 0.166 / 0.165 | 0.036 | 0.368 / 0.368 | 0.091 |
| S1 II | 0.349 / 0.340 | 0.202 | 0.683 / 0.679 | 0.325 |
| EOS 850D | 0.171 / 0.169 | 0.260 | 0.415 / 0.410 | 0.356 |

On the medians, +60 meets the rule: 0.195 against 0.194 below white, 0.175 above it
(allowed 0.204), ΔE_ITP added +12.50 against +11.83. +100 misses below white: 0.479
against 0.459, 0.010 past the tolerance (above white 0.220, ΔE_ITP +30.54 against
+30.47). The same scoring gives +30 0.089 / 0.086 below white and 0.094 above, and −30
0.204 / 0.182 below white, as before.

Decision, 2026-11-14: a mask's Dehaze renders from 0 to +60 (overlapping masks added),
and up to +100 with the photo's own; above +60 and below 0 it stays refused.

**Mask Saturation and Dehaze, round 2 (2026-11-14).** Camera Raw 18.7 rendered the same
whole-frame mask at Saturation −100, −50, −25, +75 and +100 and Dehaze +80 on the six
photos (HDR limit 4 and SDR), and Saturation −100 and −25 on the synthetic patches
(limit 8 and SDR). On the patches Camera Raw's HDR mask Hue, Saturation +100 and
Saturation −50 are each the same at every level from a sixteenth of white to four
times it (Oklab hue turn, chroma ratio and luminance change within a degree, 0.01 and
0.01 stop), as the master's operators are; what differs is the operator. Its negative
Saturation blends each channel of linear ProPhoto toward the color's HSL lightness,
(max + min) / 2, by 1 + Saturation: applied to Camera Raw's own default render it gives
Camera Raw's −50 within 0.001 / 0.088 stop and 1.75 mean ΔE_ITP (SDR's Oklab chroma
scale 0.043 and 5.91; value kept, HSV saturation scaled, 0.046 and 6.02; toward the
color's luminance 0.043 and 5.91). The master renders it (`masks::local::desaturate_hdr`),
the SDR rendition keeping SDR's operator. Effect error median / p95 in stops, below
white HDR / SDR, HDR above white, ΔE_ITP added HDR / SDR, medians over the six photos:

| Mask setting | Rendering | Below white | Above white (allowed) | ΔE_ITP added | |
| --- | --- | --- | --- | --- | --- |
| Saturation −25 | SDR's operator | 0.065 / 0.126, 0.057 / 0.120 | 0.044 / 0.066 | +1.01 / +0.98 | passes |
| | toward the HSL lightness | 0.007 / 0.025 | 0.003 / 0.014 (0.067 / 0.130) | −0.13 | passes |
| Saturation −50 | SDR's operator | 0.132 / 0.256, 0.116 / 0.249 | 0.088 / 0.135 | +2.85 / +2.72 | misses |
| | toward the HSL lightness | 0.014 / 0.051 | 0.006 / 0.028 (0.126 / 0.259) | −0.24 | passes |
| Saturation −100 | SDR's operator | 0.270 / 0.549, 0.233 / 0.546 | 0.177 / 0.278 | +7.53 / +7.09 | misses |
| | toward the HSL lightness | 0.026 / 0.102 | 0.017 / 0.059 (0.243 / 0.556) | −0.37 | passes |
| Saturation +75 | value kept, the power operator | 0.023 / 0.161, 0.034 / 0.109 | 0.072 / 0.127 (0.044 / 0.119) | +6.51 / +7.47 | misses |
| | toward the HSL lightness, 1 + 0.4k to 1 + 0.6k | 0.105–0.140 / 0.155–0.213 | 0.231–0.233 | +8.5 to +10.1 | misses |
| Saturation +100 | the power operator | 0.041 / 0.424, 0.053 / 0.183 | 0.110 / 0.230 (0.063 / 0.193) | +14.36 / +9.39 | misses |
| Dehaze +80 | the global slider's | 0.334 / 2.808, 0.315 / 2.810 | 0.204 / 0.601 | +21.45 / +21.01 | misses |
| | 1.05 times | 0.304 / 2.723 | 0.188 / 0.562 (0.325 / 2.820) | +19.94 | passes |
| Dehaze +100 | the global slider's | 0.479 / 6.338, 0.459 / 6.333 | 0.220 / 0.694 | +30.54 / +30.47 | misses |
| | 1.1 times, the haze fraction continued past +100 | 0.449 / 5.684 | 0.233 / 0.831 (0.469 / 6.343) | +31.19 | passes |
| | 0.8 / 0.9 / 1.15 / 1.3 times | 0.627 / 0.548 / 0.451 / 0.484 | 0.286 / 0.241 / 0.255 / 0.295 | +36.6 / +33.0 / +32.9 / +40.5 | miss |
| Dehaze +30 | 1.1 times | 0.102 / 0.353, 0.086 / 0.353 | 0.086 / 0.220 | +4.58 / +3.99 | misses |

On the patches the HSL-lightness rule takes negative Saturation's median below white
from SDR's 0.021 to 0.003 (−50; −25 0.002 against 0.011, −100 0.006 against 0.042) and
the color it adds from −2.38 to −6.22 ΔE_ITP, but its p95 there is past SDR's (0.343
against 0.269 at −50). The tail is in dark, near-neutral patches, where RAWmakase's own
default render of the patches differs from Camera Raw's (p95 0.346 stop); the rule
applied to Camera Raw's default render instead stays within 0.088. Camera Raw's mask
Dehaze is stronger than its global Dehaze (as at ±30 above), and the master is nearest
it at its own strength up to +60, 1.05 times at +80 and 1.1 times at +100, where the
strength passes the global slider's range and the haze fraction continues along its last
segment (0.975 at 1.1). Decision, 2026-11-14: a mask's Saturation renders in the master
from −100 to +50 (positive masks added, up to +50), negative by the HSL-lightness rule; a
mask's Dehaze from 0 up to +100 with the photo's own, its strength growing linearly from 1
at +60 to 1.1 at +100 (`scene_tone::hdr_mask_dehaze`), so everything that rendered
before renders as it did. Mask Saturation above +50 stays refused. SDR renders don't
change (the six photos' and the patches' SDR renders and SDR renditions of every mask
Saturation and Dehaze capture and of global Dehaze, 114 of 114 renders and 114 of 114 renditions, bit-identical to `main`'s).

### Mask Highlights

Measured 2026-12-11 after global Highlights came to render at both signs. Lightroom
Classic 16.0.1 (Camera Raw 19.0.1) rendered the 13 public photos (Adobe Standard, HDR
limit 4 and SDR) with a mask over the whole frame (a linear gradient whose full end lies
beyond the top edge, as `scripts/corpus/scene-tone-tables.py` writes) at Highlights ±25,
±50, ±75 and ±100, and with a gradient rising across the frame, from the bottom edge to
the top, at ±100.

**The mask is the global slider through a curve.** At ±100 Camera Raw's mask renders its
global ±100 exactly (0.000 stop apart above and below white, HDR and SDR). Below white,
where its global Highlights is linear in the slider, the mask's effect over its ±100
effect is the share of the global slider it applies, the same on every photo (their
middle half within 0.002), in HDR and SDR and at both signs:

| Mask value | ±25 | ±50 | ±75 | ±100 |
| --- | --- | --- | --- | --- |
| Share of the global ±100 | 0.318 | 0.586 | 0.811 | 1 |

`s·(1 + 0.35·(1 − |s|))` passes within 0.005 of those points and rises throughout
(`masks::local::mask_tone`). **A partial weight scales it after the curve**: down the gradient, in ten bands from full weight to none, Camera Raw's effect
over its whole-frame ±100's is RAWmakase's linear weighting's within 0.011 on average,
against 0.034 for the curve taken after the weight.

RAWmakase's mask rendered its global slider at the mask's own value, the same at ±100
and short at the others. With the curve (measured with the cubic through the points,
`s + 0.344·s(1 − s) − 0.075·s(1 − s)(s − ½)`, within 0.005 of the curve above), in SDR
and HDR (effect error, median / p95, HDR
above white; SDR below white, the rule's bar, in brackets):

| Mask | Validation, before | Validation, with the curve | Holdout, before | Holdout, with the curve |
| --- | --- | --- | --- | --- |
| +25 | 0.083 / 0.191 (0.014 / 0.051) | 0.063 / 0.191 (0.010 / 0.032) | 0.105 / 0.157 (0.009 / 0.047) | 0.046 / 0.131 (0.011 / 0.033) |
| −25 | 0.055 / 0.148 (0.017 / 0.065) | 0.032 / 0.101 (0.012 / 0.037) | 0.065 / 0.080 (0.008 / 0.059) | 0.058 / 0.078 (0.007 / 0.032) |
| +50 | 0.106 / 0.269 (0.023 / 0.063) | 0.076 / 0.190 (0.017 / 0.056) | 0.225 / 0.366 (0.016 / 0.060) | 0.084 / 0.228 (0.021 / 0.061) |
| −50 | 0.066 / 0.202 (0.028 / 0.105) | 0.058 / 0.179 (0.023 / 0.071) | 0.076 / 0.101 (0.015 / 0.099) | 0.095 / 0.140 (0.013 / 0.061) |
| +75 | 0.121 / 0.313 (0.028 / 0.075) | 0.109 / 0.262 (0.024 / 0.075) | 0.202 / 0.306 (0.025 / 0.078) | 0.083 / 0.207 (0.028 / 0.084) |
| −75 | 0.099 / 0.212 (0.036 / 0.118) | 0.079 / 0.232 (0.032 / 0.104) | 0.110 / 0.131 (0.021 / 0.112) | 0.127 / 0.190 (0.018 / 0.088) |

±100 is the global slider's (validation +100 0.119 / 0.273, −100 0.097 / 0.269), and the
gradient at ±100 is unchanged by the curve (validation +100 0.089 / 0.244, −100 0.060 /
0.252; holdout 0.131 / 0.206 and 0.105 / 0.167). HDR below white is within 0.003 stop of
SDR. The curve takes 9 of the 12 partial values closer to Camera Raw above white and
tightens SDR's bar on most; the holdout's −50 and −75 move 0.02 stop the other way, the
global negative rule's own miss. Above white the mask stays 2 to 8 times SDR's error
below white, as the global slider does.

**Decision, 2026-12-11: a mask's Highlights renders in the HDR master, as the global
slider through Camera Raw's mask curve, in SDR too** ([Decisions](#decisions)).

**A mask's Shadows takes the same curve (2026-12-11).** Lightroom Classic rendered a
whole-frame mask's Shadows at ±25 to ±100, and the global Shadows at ±50 and ±100, on
13 public photos in SDR (in HDR on three, below). The global Shadows is linear in its slider below white (±50 is
0.494 and 0.510 of ±100); the mask's effect over its ±100's, below white where the
mask's ±100 moves a pixel by 0.05 stop or more, medians over the photos (middle half
within 0.004):

| Mask value | ±25 | ±50 | ±75 |
| --- | --- | --- | --- |
| Shadows, negative | 0.311 | 0.578 | 0.806 |
| Shadows, positive | 0.328 | 0.597 | 0.818 |
| Highlights | 0.318 | 0.586 | 0.811 |
| `s·(1 + 0.35·(1 − s))` | 0.316 | 0.588 | 0.816 |

The mask's +100 is the global +100 (0.014 stop apart); its −100 is 0.108 stop from the
global −100, a gap the curve leaves. RAWmakase's mask Shadows, its global slider at the
mask's value, through the curve (SDR effect error below white, median / p95, medians over
the 13 photos; the global slider's own at the same value in brackets):

| Mask | Before | With the curve |
| --- | --- | --- |
| −100 | 0.096 / 1.153 | 0.096 / 1.153 (0.059 / 0.378) |
| −75 | 0.093 / 0.927 | 0.077 / 0.871 |
| −50 | 0.088 / 0.682 | 0.057 / 0.596 (0.030 / 0.181) |
| −25 | 0.061 / 0.359 | 0.032 / 0.276 |
| +25 | 0.066 / 0.300 | 0.026 / 0.227 |
| +50 | 0.085 / 0.469 | 0.045 / 0.381 (0.031 / 0.256) |
| +75 | 0.078 / 0.563 | 0.056 / 0.473 |
| +100 | 0.066 / 0.536 | 0.066 / 0.536 (0.057 / 0.458) |

Every partial value comes closer, the ±25s to the global slider's own error. The curve
also accounts for the [Masks](#masks) probe's gap: Camera Raw's mask Shadows +50 is its
global +59. One function, `masks::local::mask_tone`, maps both sliders.

**HDR, a mask's Amount and overlapping masks (2026-12-11).** Lightroom Classic rendered
three of the photos (the Z 8's, the Z f's and the A7R III's) with a whole-frame mask's
Shadows at ±50 and ±100 in HDR, and in SDR at ±100 with the mask's Amount at 50 and as two
identical whole-frame masks at ±25 each. Below white:

- In HDR the mask's ±50 applies 0.576–0.582 and 0.596–0.602 of its ±100, as in SDR.
- At Amount 50 the mask's ±100 renders as its ±50 (0.576–0.582 and 0.601–0.602 of its
  ±100): Camera Raw scales the slider by the Amount before its curve. So does RAWmakase
  since (`LocalDeltas::delta`); it had applied 0.5 of ±100. Effect error, median over the
  photos, at −100 and +100: 0.168 and 0.137 before, 0.116 and 0.097 after, each photo's
  now its mask ±50's.
- Two overlapping ±25 masks render as one ±50 mask (the same shares to the third
  decimal): Camera Raw adds overlapping masks' values before its curve. RAWmakase curves
  each mask's and adds them, 0.63 of ±100 where both reach in full, since a soft mask's
  weight scales after the curve (the gradient above): a sum before the curve would need
  each pixel's coverage beside its summed value. On these photos the 0.04 more lands
  closer to Camera Raw's render (0.090 and 0.071, against 0.116 and 0.097 for one ±50
  mask), RAWmakase's mask Shadows falling short of Camera Raw's there.

### The last refusals on photos (2026-11-13)

Camera Raw 18.7 rendered the remaining refused controls on six CC0 validation photos
(the Z 8's, the Z f's, the Z6 III's, the S1 II's, the A7R III's and the EOS 850D's; HDR
limit 4 and SDR), and mask Blacks at −75, −25, +25, +75 and +100 on the synthetic
patches. Each was rendered by `main` 50c199a9 with the refusal lifted, and with the
candidate rules below, and scored by the [acceptance rule](#decisions): effect error
median in stops below white, HDR / SDR, HDR above white, and ΔE_ITP added over the
default render, medians over the photos. Above white is allowed the SDR below-white
error plus 0.01 stop.

| Control | Rendering | Below white | Above white (allowed) | ΔE_ITP added | |
| --- | --- | --- | --- | --- | --- |
| Refine Saturation 0, S curve | SDR's rule, unbounded | 0.026 / 0.016 | 0.046 (0.026) | +2.22 / −0.60 | misses |
| Curve (0,0) (128,140) (220,255) | flat to white, then the end slope | 0.005 / 0.005 | 0.632 (0.015) | +3.43 / +0.02 | misses |
| | from the last point along the end slope | 0.005 / 0.005 | 0.053 (0.015) | +0.73 / +0.02 | misses |
| | the same at 0.98 of the slope | 0.005 / 0.005 | 0.034 (0.015) | +0.44 / +0.02 | misses |
| Curve (0,0) (128,128) (230,240) | flat to white, then the end slope | 0.002 / 0.002 | 0.402 (0.012) | +0.94 / −0.17 | misses |
| | from the last point along the end slope | 0.002 / 0.002 | 0.024 (0.012) | +0.14 / −0.17 | misses |
| | the same at 0.98 of the slope | 0.002 / 0.002 | 0.018 (0.012) | +0.02 / −0.17 | misses |
| Mask Saturation +50 | SDR's operator | 0.025 / 0.024 | 0.122 (0.034) | +7.24 / +6.30 | misses |
| | value kept, saturation s^(1 − 0.74k^1.4), in both renders | 0.011 / 0.011 | 0.030 (0.021) | +0.17 / +0.17 | misses |
| Mask Hue +30 | SDR's operator | 0.035 / 0.033 | 0.056 (0.043) | +3.42 / +3.04 | misses |
| Look split toning | the grading boost (#1061) | 0.086 / 0.084 | 0.097 (0.094) | −5.52 / −5.53 | misses by 0.003 |

- **Refine Saturation** adds color where SDR's removes it, as on the patches. The S
  curve itself, at Refine Saturation 100, which renders, is 0.048 stop off above white
  on these photos (0.015 / 0.014 below).
- **Curves that end left of white.** Continuing from the last point, as the gray ramps
  showed, takes the error above white from 0.63 and 0.40 stop to 0.053 and 0.024.
  Just above white the master is 0.02–0.06 stop too bright on every photo, and higher
  up the sign varies by photo (the Z6 III's −0.10 at 2.8 times white, the A7R III's
  +0.05). A slope of 0.98 is the best single factor (0.96: 0.050 and 0.035; 0.9: 0.117
  and 0.107), still outside the 0.01 allowance that SDR's exact render leaves.
- **Mask Saturation.** The power operator, rendered in SDR too, halves the SDR
  rendition's error on these photos (0.024 to 0.011 stop, color +6.30 to +0.17 ΔE_ITP);
  on the saturation-0.9 patches it made SDR worse (0.089 to 0.148 at +100). Above white
  it is 0.03–0.05 stop too dark on near-neutral light and 0.09–0.13 too bright on
  saturated light, where Camera Raw darkens it by 0.25–0.34 stop. Both renders' rule
  needs a fuller fit before it changes SDR. Hue shares the operator and isn't helped.
- **Look split toning** renders since #1061 on the synthetic probe's evidence; on
  these photos it misses above white by 0.003 stop. It is left rendering: the miss is
  inside the photos' spread (0.07–0.12 per photo).
- **A darkening vignette's Highlights** (Highlight Priority −30, Midpoint 50, Feather
  50). Camera Raw's HDR protection is far stronger than its SDR one and reaches below
  white: Highlights 50 lifts the Z 8's vignetted light at one to two times white by
  +0.86 stop (+1.48 at 100), and the EOS 850D's at a quarter to half of white by +0.30
  (+0.56). Scored on the vignetted area only (where Camera Raw's vignette darkens by
  more than 0.1 stop): without protection the master is 0.194 / 0.380 stop off above
  white at 50 / 100; SDR's protection on the master's luminance 0.232 / 0.020 (+3.98
  ΔE_ITP at 50); on a quarter of its luminance 0.118 / 0.077. No one rule fits both
  settings.
- **Mask Blacks.** On the patches Camera Raw's HDR mask Blacks is one curve per channel
  of linear ProPhoto (within 0.001 stop), darkening below about 0.6 of white and
  brightening above it (−100: +0.26 stop at white, +0.72 at 16 times; +100: −0.67 at
  16), smooth in the slider. SDR's mask curve in the master is 1.3–2.2 stop off above
  white, where SDR's error is 0.001–0.007. On photos the SDR rendition's own mask Blacks
  is off: at −50 it darkens about twice as much as Camera Raw's (the Z 8 at an eighth of
  white: −1.62 against −0.69 stop; median 0.80 stop below white), because RAWmakase's
  mask curve works before the profile's tone curve and Camera Raw's nearer the output.
  Camera Raw's HDR curve from the patches, applied in the same place, is further off on
  photos (1.05 against 0.80 stop, ΔE_ITP +32.1 against +22.1). The SDR operator's place
  in the pipeline has to be fixed first.

**Mask Saturation from 0 to +50 renders (2026-11-13).** The value-preserving power
operator above, rendered in the master only, the SDR rendition keeping its Oklab
operator, scored by the [acceptance rule](#decisions) against the SDR rendition as it
renders:

| Mask setting | Rendering | Below white, HDR / SDR | Above white (allowed) | ΔE_ITP added | |
| --- | --- | --- | --- | --- | --- |
| Saturation +50, six photos | power operator | 0.011 / 0.021 | 0.030 (0.031) | +2.65 / +5.50 | passes |
| | scale 0.65 / 0.82, power 1.2 | 0.009–0.014 / 0.021 | 0.029–0.039 | +2.89–3.08 | 0.82 passes, others miss |
| | luminance kept by 0.3 / −0.3 | 0.007 / 0.017 | 0.053 / 0.034 | +3.10 / +2.84 | misses |
| Saturation +100, patches | power operator | 0.038 / 0.047 | 0.083 (0.057) | +4.61 / +12.82 | misses |
| Saturation −50, patches | SDR's operator | 0.034 / 0.021 | 0.093 (0.031) | −2.44 / −2.38 | misses |
| | power s^(1 + 0.6–1.5 k) | 0.030–0.060 / 0.021 | 0.085–0.155 | +5.1 to +7.1 | misses |
| Hue +30, six photos | SDR's operator | 0.037 / 0.035 | 0.057 (0.045) | +7.34 / +7.01 | misses |

The +50 pass is narrow (0.001 stop above white) and the fit's scale and power are at
their best. Decision: a mask's Saturation renders in the master from 0 to +50, masks
added; below 0 and above +50 it stays refused, and so does Hue. The SDR rendition is
unchanged (bit-identical on 54 jobs of the family); the earlier attempt changed both
renders, which made the SDR rendition the stricter reference.

Decision, 2026-11-13: Refine Saturation other than 100% (since rendered from 50%:
[Tone curves](#tone-curves)), curves that end left of
white (since rendered up to a value at white of 1.06: [Tone curves](#tone-curves)), a darkening vignette's Highlights and a mask's Blacks, Hue and Saturation stay
refused (mask Saturation from 0 to +50 renders since: above). Look split toning keeps rendering.

### Group 1 refusals re-measured (2026-11-13)

On the frozen family, by the [acceptance rule](#decisions), with `main` after #1081 and
#1083 (effect error median / p95 in stops, below white HDR / SDR, HDR above white, ΔE_ITP
added HDR / SDR, medians over the photos):

| Control | Rendering tried | Below white | Above white (allowed) | ΔE_ITP added | |
| --- | --- | --- | --- | --- | --- |
| Dehaze −70, twelve photos | the SDR operator, unclipped | 0.261 / 0.243 | 0.128 | +13.51 / +12.49 | misses below white |
| | its effect ×0.8 to ×1.2 from 1, 2 or 3 stops under white up | 0.266–0.314 / 0.243 | 0.090–0.185 | +13.3 to +14.8 | misses |
| Band Luminance +100, six photos | the SDR grids faded by channel, as ≤ +40 | 0.031 / 0.035 | 0.058 / 0.200 (0.045 / 0.131) | +1.35 / +1.05 | misses |
| | stronger by up to ×2 toward white, from 0.2–0.5; fades ending at 0.9–1.4 | 0.031–0.032 / 0.035 | 0.051–0.089 / 0.138–0.416 | +1.32 to +2.20 | misses |
| Whites +75, twelve photos | the luminance gain of #1067 | 0.036 / 0.027 | 0.074 | +2.01 / +0.84 | misses below white |
| Whites +100, twelve photos | the same | 0.077 / 0.057 | 0.104 | +4.47 / +1.69 | misses |

- **Dehaze below −50.** Below about three stops under white the master's effect and the
  SDR rendition's are the same, and both are as far from Camera Raw's. Nearer white the
  master's HDR curve is steeper than the SDR curve, so the SDR operator's own error
  there, which changes sign from photo to photo (the Z 8's effect is three times Camera
  Raw's at a stop under white, the S1M2ES's three quarters), is larger in stops. No
  strength reshaping near white helps: −70 is at its best unchanged. A mask's negative
  Dehaze misses for the same reason (−30: 0.198 against 0.184). Both wait on the SDR
  operator's parity ([parity gaps](parity-gaps.md), negative Dehaze as added haze).
- **Band Luminance above +40** (since rendered: [Band Luminance](#band-luminance)). Camera Raw's HDR effect at +100 is 1.3–1.6 times the
  master's from a stop under white to half a stop over it, and none from 1.5 stops over
  white, where the master's still lifts weak channels by about 0.05 stop. Strengthening
  toward white trims the p95 (0.200 to 0.138) but leaves the median above white at
  0.051 or more.
- **Whites above +50** is unchanged by #1067 below white, where the miss is.
- A darkening vignette's Highlights, the curves unlike the family (Fujifilm HS20EXR and
  HS30EXR) and Defringe with Black & White (since captured: [Defringe](#defringe)) weren't re-measured: the first needs a rule
  that fits both the tiles and the photos, the others new captures (a batch of B&W with
  and without Defringe, and of mask Dehaze +60 and +100, on the six photos is
  prepared).

Decision, 2026-11-13: these stay refused.

### Round 2 refusals re-measured (2026-11-14)

A second attempt at the controls [group 1](#group-1-refusals-re-measured-2026-11-13) left
refused, with other models and, where needed, new Camera Raw 18.7 captures (batch r2: mask
Saturation −100 to +100 and Dehaze +80 on the six photos of [the last
refusals](#the-last-refusals-on-photos-2026-11-13), a darkening vignette's Highlights 25
and 75 on the same photos, and the two CC0 samples with the Fujifilm HS30EXR's Adobe
Standard; 106 jobs, 1,849 in the family). Band Luminance above +40 renders since
([Band Luminance](#band-luminance)), and so do a mask's negative Saturation and its Dehaze
above +60 ([Masks](#masks)). Scored by the [acceptance rule](#decisions); effect error
median / p95 in stops, below white HDR / SDR, HDR above white, ΔE_ITP added HDR / SDR:

| Control | Rendering tried | Below white | Above white (allowed) | ΔE_ITP added | |
| --- | --- | --- | --- | --- | --- |
| Vignette Highlights 50 (Highlight Priority −30), six photos, vignetted area | none (before) | 0.000 / 0.097, 0.000 / 0.041 | 0.194 / 0.524 (0.010 / 0.051) | +0.99 / +0.16 | misses |
| | protection by the pixel's own light, smoothstep from 2 stops under white to 1.5 over, Highlights^0.9 | 0.000 / 0.050 | 0.008 / 0.039 | +0.16 | passes |
| Vignette Highlights 25 | the same | 0.000 / 0.029, 0.000 / 0.015 | 0.007 / 0.023 (0.010 / 0.025) | +0.08 / +0.02 | misses below white |
| | Highlights^1 | 0.000 / 0.020 | 0.007 / 0.040 | +0.02 | misses above white |
| Vignette Highlights 75 | Highlights^0.9 | 0.000 / 0.073, 0.000 / 0.069 | 0.010 / 0.058 (0.010 / 0.079) | +0.26 / +0.30 | passes |
| Vignette Highlights 100 | Highlights^0.9; ends 1 to 1.5, from −2.25 to −1.75 | 0.000 / 0.099–0.143, 0.000 / 0.090 | 0.012–0.013 / 0.059–0.064 (0.010 / 0.100) | +0.41 to +0.70 / +0.42 | misses |
| Mask Hue +30, six photos | SDR's Oklab turn (before) | 0.037 / 0.105, 0.035 / 0.095 | 0.057 / 0.120 (0.045 / 0.105) | +7.34 / +7.01 | misses |
| | an HSV hue shift of 22.5° in linear ProPhoto | 0.064 / 0.210 | 0.050 / 0.082 | +3.59 | misses below white |
| | the same, its luminance change kept by 0, 0.5 | 0.053–0.063 / 0.133–0.153 | 0.012–0.073 | +2.8 | misses below white |
| | SDR's turn below 0.8 of white, blending to the HSV shift (half its luminance change) by 1.5 | 0.037 / 0.105 | 0.013 / 0.054 | +7.33 | passes narrowly; not kept |
| Mask Saturation +75 / +100, six photos | the power operator (as up to +50) | 0.023 / 0.161, 0.034 / 0.109; 0.041 / 0.424, 0.053 / 0.183 | 0.072 / 0.127 (0.044 / 0.119); 0.110 / 0.230 (0.063 / 0.193) | +6.51 / +7.47; +14.36 / +9.39 | misses |
| Refine Saturation 0, S curve, patches (below 0.9 of white) | SDR's rule (as from 50%) | 0.008 / 0.005 | 0.021 (0.015) | +0.95 / −1.27 | misses |
| | its strength ×0.5 to ×0.7 | 0.004–0.005 | 0.016–0.017 | +1.07 to +1.28 | misses |
| Whites +75 / +100, 24 photos | the luminance gain at twice the 99th percentile (as up to +50) | 0.036 / 0.126, 0.027 / 0.085; 0.077 / 0.229, 0.057 / 0.154 | 0.074 / 0.168; 0.104 / 0.155 | +2.01 / +0.84; +4.47 / +1.69 | misses below white |
| | the level limited at the sensor's white, as SDR's | 0.037 / 0.126; 0.081 / 0.229 | 0.085 / 0.198; 0.119 / 0.164 | +2.18; +5.06 | misses |
| | the level a quarter of the way to the photo's maximum | 0.053 / 0.188; 0.108 / 0.373 | 0.134 / 0.274; 0.080 / 0.258 | +4.15; +7.74 | misses |
| HS30EXR Adobe Standard curve, HS30EXR and HS33EXR, neutral (absolute error, 64×48 blocks) | the fitted extension, its distance limit raised | 0.174 / 0.310, 0.130 / 0.288; 0.171 / 0.263, 0.158 / 0.244 | 0.213 / 0.271; 0.170 / 0.276 | 9.33 / 5.91; 8.45 / 7.43 (mean) | misses |

- **A darkening vignette's Highlights.** On the photos Camera Raw's HDR protection is
  linear in the slider (Highlights 50 undoes 0.51–0.55 of what 100 undoes, on every
  photo), and at 100 it undoes the vignette's darkening in full on light from about half
  a stop over white. Its strength by level differs from photo to photo below white (at a
  stop under white 0.10–0.17 of the darkening on four photos, 0.45 and 0.53 on the 850D
  and the S1 II), and no level of the pixel, of a blurred or a local-maximum neighbourhood,
  of the vignetted pixel or of the SDR render brings them together; on the tile checker
  (a linear profile) it starts only at four times white. The best rule passes at 50 and
  75 but not at 25 or 100, so it stays refused.
- **A mask's Hue.** Camera Raw's HDR mask Hue is the same at every level, as the master's
  Oklab turn is, but it isn't that turn: +30 turns the patches' hues by 19° to 48° in
  Oklab by hue, scales their chroma by 0.82–1.41 and changes their luminance by −0.30 to
  +0.18 stop. An HSV hue shift in linear ProPhoto is nearer on the patches (ΔE_ITP 9.98
  against the turn's 12.12, luminance 0.027 against 0.036 stop) but further on the photos
  below white. The one blend that passes the rule keeps SDR's turn below white and the
  shift above it, which Camera Raw's level-independent operator contradicts, and passes
  only with half the shift's luminance change kept (0.3: 0.047 above white); it is not
  kept, and Hue stays refused.
- **A mask's Saturation above +50** misses on the photos as it did on the patches; blending
  toward the HSL lightness, as negative Saturation does, is further still.
- **Whites above +50.** Group 1 found that even Camera Raw's own best level per photo
  leaves the luminance gain past the SDR rendition below white; the two other levels
  tried here are further off than twice the 99th percentile.
- **Refine Saturation below 50%** misses on color: at 0% the master's S curve is already
  nearer Camera Raw's color, so the change adds where SDR's removes; weaker strengths add
  more.
- **The HS30EXR curve.** The HS20EXR sample on raw.pixls.us isn't CC0; the HS30EXR's and
  the HS33EXR's are (the HS33EXR is a rebranded HS30EXR, rendered with the HS30EXR DCP).
  Camera Raw renders them at 4608×3456 and RAWmakase at 3248×2436, so they are compared on
  64×48 block means (correlation of log luminance 0.999). Both RAWmakase renders are
  0.13–0.17 stop darker than Camera Raw's; the master's error below white is past the SDR
  rendition's by 0.044 and 0.013 stop. RAWmakase also refuses the HS30EXR DCP for these
  photos ("Profile belongs to Fujifilm FinePix HS30EXR, not Fujifilm HS30EXR"): the camera
  name match doesn't know the FinePix name.

Decision, 2026-11-14: Whites above +50, a darkening vignette's Highlights, a mask's Hue, a
mask's Saturation above +50, Refine Saturation below 50% and the curves unlike the family
stay refused.

### Round 3 refusals re-measured (2026-12-26)

Re-measured the three refusals whose underlying SDR operators were overhauled after Round 2
(unified dark-channel Dehaze #1282, C1-smooth master point curve and Refine Saturation
luma weights `a035c6f8e`, and S3/S4 Highlight and Color Priority vignettes #1738) on
`main` (`e7fe9fb83`) against the frozen Camera Raw 18.7 HDR family. Scored by the
[acceptance rule](#decisions) (effect error median / p95 in stops, below white HDR / SDR,
HDR above white, ΔE_ITP added HDR / SDR):

| Control | Rendering tested | Below white (HDR / SDR) | Above white (allowed) | ΔE_ITP added (HDR / SDR) | |
| --- | --- | --- | --- | --- | --- |
| Dehaze −50, 12 photos (control) | `main` unified dark-channel Dehaze | 0.141 / 0.407, 0.138 / 0.407 | 0.044 / 0.094 (0.148 / 0.417) | +3.21 / +2.90 | passes |
| Dehaze −70, 6 val / 6 holdout / 12 all | `main` (refusal lifted) | 0.170 / 0.670 vs 0.165 / 0.669; 0.170 / 0.562 vs 0.166 / 0.562; 0.170 / 0.562 vs 0.165 / 0.562 | 0.038 / 0.147; 0.060 / 0.166; 0.052 / 0.149 (0.175 / 0.572) | +5.55 / +5.35; +2.15 / +2.13; +4.77 / +4.31 | passes (all splits) |
| Dehaze −100, 6 val / 6 holdout / 12 all | `main` (refusal lifted) | 0.154 / 0.858 vs 0.145 / 0.859; 0.165 / 0.742 vs 0.154 / 0.742; 0.161 / 0.742 vs 0.146 / 0.742 | 0.026 / 0.165; 0.124 / 0.287; 0.059 / 0.215 (0.156 / 0.752) | +5.39 / +5.41; +4.24 / +3.80; +5.39 / +4.49 | misses below white on holdout |
| Mask Dehaze −30, 6 val photos | `main` (refusal lifted) | 0.242 / 0.611, 0.242 / 0.611 | 0.028 / 0.107 (0.252 / 0.621) | +7.30 / +7.22 | passes |
| Refine Saturation 0%, S curve, 6 val photos | `main` (`a035c6f8e`, over S curve / over neutral) | 0.001 / 0.003 vs 0.001 / 0.003; 0.003 / 0.015 vs 0.003 / 0.014 | 0.001 / 0.002 (0.011 / 0.013); 0.004 / 0.020 (0.013 / 0.024) | −0.05 / −0.10; +0.06 / +0.09 | passes on photos |
| Refine Saturation 0%, S curve, patches (`rs0-s L8`) | `main` (`a035c6f8e`, over `rs100-s`) | 0.001 / 0.102, 0.000 / 0.089 | 0.001 / 0.122 (0.010 / 0.099) | +0.03 / −1.68 | misses on patches |
| Vignette Highlights 0 / 25 / 50 / 75 / 100 (HP −30), 6 photos, over neutral | probe: #1738 S3 Highlight Priority in HDR (`white = 2^(exposure + camera_exposure)`) | 0.014 / 0.041, 0.014 / 0.041 (all five levels) | 0.011 / 0.028 (`0`) → 0.008 / 0.022 (`25`) → 0.006 / 0.016 (`50`) → 0.004 / 0.014 (`75`) → 0.002 / 0.015 (`100`) (0.024 / 0.051) | +0.30 to +0.33 / +0.34 to +0.37 | passes (all five levels) |
| Vignette Highlights 25 / 50 / 75 / 100 (HP −30), 6 photos, over `hl0` | same probe | 0.000 / 0.002–0.004, 0.000 / 0.001–0.003 | 0.003 / 0.014 (`25`), 0.006 / 0.022 (`50`), 0.009 / 0.029 (`75`), 0.012 / 0.037 (`100`) | +0.02 to +0.03 / −0.00 to −0.02 | residual is `hl0`'s own corner error |
| Vignette Highlights 25 / 50 / 75 / 100 (HP −50), tile checker, over `hl0` | same probe (`baseline_exposure = +4`, `white = 16`) | 0.000 / 0.000, 0.000 / 0.000 | 0.001 / 0.005 (`25`), 0.001 / 0.009 (`50`), 0.002 / 0.012 (`75`), 0.002 / 0.015 (`100`) | −0.01 to −0.03 / −0.00 to −0.01 | matches formula to 0.001 |

- **Dehaze below −50 and negative mask Dehaze.** With the unified dark-channel operator
  (#1282), global `Dehaze −70` now passes on validation, holdout and all twelve photos,
  and `mask-dhz-30` passes on all six validation photos with 0.000 stop difference from
  SDR below white. Global `Dehaze −100` still misses below white on holdout by 0.001 stop
  under the edited mask (and by more under a base-only mask), so `−70` (global) and `−30`
  (mask) are ready to lift in follow-up PRs while `−100` remains refused.
- **Refine Saturation below 50%.** With `a035c6f8e`, 0% now passes on all six photos both
  over the S curve and over neutral (`+0.06` vs `+0.09` ΔE_ITP, down from `+2.22` before),
  but on the saturated synthetic patches (`rs0-s L8`) it still misses on p95 (`0.102` vs
  `0.089`) and ΔE_ITP added (`+0.03` vs `−1.68`, because SDR's S curve has a larger color
  error that 0% shrinks). Stays refused below 50% under the patch rule.
- **A darkening vignette's Highlights.** #1738's S3 Highlight Priority rule
  (`darkening_gain_for` keyed on `max(R, G, B) / 2^(exposure + camera_exposure)`) resolves
  the per-photo variation Round 2 could not explain at the end of the pipeline: on the
  linear-profile tile checker (`baseline_exposure = +4` stops, `white = 16`), linear
  recovery `(peak / 16 − 0.18) / 0.82` predicts Camera Raw's measured 0.000 / 0.086 /
  0.392 at 2 / 4 / 8× white to 0.002 (0.000 / 0.085 / 0.390), and on the six photos the
  full vignette effect over neutral passes at every Highlights setting (0 to 100) with
  above-white median error shrinking to `0.002` stop at Highlights 100. Color Priority's
  S4 `white = 1.0` rule likewise matches Camera Raw's `cp-50-hl50` and `cp-100-hl100`
  tile captures (`0.557` vs `0.559` at 0.5, `0.725` vs `0.725` at ≥1 for `cp-50-hl50`;
  `0.533` vs `0.532` at 0.5, `1.000` vs `1.000` at ≥1 for `cp-100-hl100`). Ready to wire
  into HDR in a follow-up PR.

### Missing HDR parts implemented and measured (2026-12-26)

Implemented and verified the Round 3 lifts alongside new Camera Raw 19.0.1 captures for
Mask Color Grading (#1752), Mask Point Tone Curves (#1754), Color Priority darkening
vignette Highlights, and negative Mask Dehaze (−50 and −70) on synthetic gray/color ramps
and the six CC0 validation photos (`z8`, `zf`, `z63`, `s1m2`, `a7r3`, `850d`; HDR limit 4
and SDR). Scored by the [acceptance rule](#decisions) (effect error median / p95 in stops
over neutral, below white HDR / SDR, HDR above white, ΔE_ITP added HDR / SDR, medians over
the photos):

| Control | Split / reference | Below white (HDR / SDR) | Above white (allowed) | ΔE_ITP added (HDR / SDR) | |
| --- | --- | --- | --- | --- | --- |
| Dehaze −70 | 6 val / 6 holdout (CR 18.7 family) | 0.156 / 0.670 vs 0.149 / 0.670; 0.170 / 0.562 vs 0.166 / 0.562 | 0.031 / 0.084; 0.060 / 0.166 | +5.55 / +5.35; +2.15 / +2.13 | passes (lifted to −70) |
| Mask Dehaze −30 | 6 val (CR 18.7 family) | 0.242 / 0.611 vs 0.242 / 0.611 | 0.028 / 0.107 (0.252 / 0.621) | +7.30 / +7.22 | passes |
| Mask Dehaze −50 | 6 val (CR 19.0.1) | 0.364 / 1.043 vs 0.364 / 1.043 | 0.035 / 0.176 (0.374 / 1.053) | +12.31 / +12.22 | passes (lifted to −50) |
| Mask Dehaze −70 | 6 val (CR 19.0.1) | 0.451 / 1.428 vs 0.439 / 1.429 | 0.063 / 0.258 (0.449 / 1.439) | +16.43 / +16.17 | misses below white (+0.012) |
| Vignette HP −30, hl 0/25/50/75/100 | 6 val (CR 18.7 family, S3 in HDR) | 0.007 / 0.037 vs 0.007 / 0.037 (all five) | 0.005 / 0.023 (`0`) → 0.004 / 0.017 (`25`) → 0.003 / 0.015 (`50`) → 0.003 / 0.011 (`75`) → 0.001 / 0.009 (`100`) (0.017 / 0.047) | +0.21 to +0.23 / +0.24 to +0.26 | passes (all five) |
| Vignette CP −30, hl 50 | 6 val (CR 19.0.1, S4 in HDR) | 0.005 / 0.020 vs 0.005 / 0.020 | 0.003 / 0.011 (0.015 / 0.030) | −0.04 / −0.01 | passes (refusal lifted) |
| Mask Color Grading combo (4 wheels + Lum, Amount 100%) | 6 val (CR 19.0.1) | 0.006 / 0.012 vs 0.004 / 0.017 | 0.007 / 0.012 (0.014 / 0.027) | +0.55 / +0.08 | passes |
| Mask Color Grading soft linear gradient (Amount 100%) | 6 val (CR 19.0.1) | 0.002 / 0.011 vs 0.001 / 0.016 | 0.004 / 0.007 (0.011 / 0.026) | +0.39 / +0.16 | passes |
| Mask Color Grading Highlights + Lum +20, Blending 70, Balance +25, Amount 100% | 6 val (CR 19.0.1, `luminance_hdr_local`) | 0.009 / 0.016 vs 0.003 / 0.025 | 0.008 / 0.013 (0.013 / 0.035) | +1.25 / +0.31 | passes (lifted to Amount ≤ 100%) |
| Mask Color Grading Highlights + Lum +20, Blending 70, Balance +25, Amount 150% | 6 val (CR 19.0.1) | 0.014 / 0.024 vs 0.005 / 0.037 | 0.009 / 0.022 (0.015 / 0.047) | +1.89 / +0.69 | misses ΔE_ITP (+1.20 vs +1.0); Amount > 100% stays refused |
| Mask Point Curve S-curve (Amount 100%) | 6 val (CR 19.0.1) | 0.003 / 0.015 vs 0.003 / 0.015 | 0.005 / 0.018 (0.013 / 0.025) | +0.12 / +0.13 | passes |
| Mask Point Curve Red + Blue channels (Amount 100%) | 6 val (CR 19.0.1) | 0.001 / 0.004 vs 0.001 / 0.004 | 0.002 / 0.007 (0.011 / 0.014) | +0.08 / +0.05 | passes |
| Mask Point Curve S-curve, Refine Saturation 50% (Amount 100%) | 6 val (CR 19.0.1) | 0.003 / 0.015 vs 0.003 / 0.014 | 0.005 / 0.018 (0.013 / 0.024) | +0.08 / +0.08 | passes |
| Mask Point Curve left-of-white `(230, 240)` (Amount 100%) | 6 val (CR 19.0.1) | 0.000 / 0.004 vs 0.000 / 0.002 | 0.006 / 0.016 (0.010 / 0.012) | +0.06 / +0.02 | median passes (0.006 vs 0.010; 4× tighter than global's 0.024); p95 is +0.004 over SDR's 0.002+0.010 — kept consistent with global `LEFT_END_MEASURED = 1.06` |
| Mask Point Curve bright `(128, 160)`, Amount 150% | 6 val (CR 19.0.1) | 0.006 / 0.029 vs 0.006 / 0.029 | 0.041 / 0.127 (0.016 / 0.039) | +0.05 / +0.12 | misses above white; Amount > 100% stays refused |

- **Mask Color Grading (`ChannelCurves::channel_hdr_local`).** Camera Raw 19.0.1 grades
  each channel in the normalized HDR tone-curve encoding
  `u = hdr_look::encode(x) / hdr_look::encode(16.0)` (distinct from global HDR Color
  Grading's `to_hdr_domain` + `hdr_boost`), scaling `CorrectionAmount` linearly on the
  gain curve in `u` and keeping the gain at 16× white above 16, then blending linearly
  by spatial mask weight in linear ProPhoto RGB (0.0003 stop error at `MaskValue = 0.5`).
  When non-default Blending/Balance strengthens Highlights' profile above its default
  `(50, 0)` peak (up to 3.17×), SDR's `color_grade_curves::luminance` clamped the
  normalized weight at 1.0 (leaving a −0.079 stop error on the ramp and −0.123 on
  photos); for positive Highlights Luminance, `luminance_hdr_local` scales the
  peak-aligned normalized lookup by the peak amplitude ratio (keeping monotonicity and
  zero branch-crossing discontinuity across every `(Blending, Balance)` pair), while
  Shadows, Midtones, Global, and negative Highlights keep SDR's `luminance` curve and
  SDR stays bit-identical. At Amount 150%, the
  2-term SVD color residual on non-default Blending/Balance pushes ΔE_ITP added 0.20
  past the +1.0 bar, so Mask Color Grading renders up to Amount 100% and refuses
  Amount above 100%.
- **Mask Point Tone Curves.** At Amount 100%, Camera Raw 19.0.1's HDR mask master and
  channel curves match `HdrPointCurve` to 0.0000 stop on the synthetic ramp (channel
  curves use `hold` + `CEILING`, not the global 16× clamp), apply in `Curve → Grade`
  order within each mask (0.0019 EV vs 0.0508 EV for reverse order), and blend linearly
  by spatial mask weight in linear ProPhoto RGB (0.0003 EV). Below 100%, `Amount` blends
  linearly in encoded space (`0.0004` below / `0.009` above on the ramp). Above 100%,
  Camera Raw's extrapolation diverges from `f + (a − 1)(f(f) − f)` above white
  (`0.041 / 0.127` on six photos), so Mask Point Tone Curves render up to Amount 100%
  (with the global Refine Saturation ≥ 50% and `LEFT_END_MEASURED = 1.06` bounds) and
  refuse Amount above 100%.
- **FinePix DCP camera-name matching.** `camera_profiles::camera_fits` now normalizes
  the `"FinePix"` series prefix after `"Fujifilm"` (`fujifilmfinepix<rest>` →
  `fujifilm<rest>`), matching Adobe's DCP `UniqueCameraModel` against the decoder's
  stripped model names (verified on both Fujifilm HS30EXR and HS33EXR with
  `Fujifilm FinePix HS30EXR Adobe Standard.dcp`). The HS30EXR profile's tone curve
  itself stays refused in HDR per Round 2.

### Hard HDR operators calibrated and measured (2026-12-26)

Reverse-engineered and evaluated the four hard remaining HDR operators tracked in
#1048 against Camera Raw 19.0.1 on synthetic DNG probes, the six frozen validation
photos (`family`), and six holdout photos (`X100V`, `Z50 II`, `Z5 II`, `S1M2ES`,
`Pentax K-1 II`, `A7R IV`). All photo scores below use the Stage 1 rule (effect over
base in luminance stops on the shared below-white mask, HDR above-white effect
against SDR below-white, and added mean ΔE_ITP).

#### Mask Hue (`±180°`, up to Amount 100%) — PASSES, refusal lifted

Probing synthetic HDR color cubes (`cube_lin.dng`, `cube_acr3.dng`, `cube_look.dng`
at HDR levels `0.25..4.0`) across `±15°, ±30°, +60°, ±90°, +180°` identified Camera
Raw 19.0.1's exact HDR Mask Hue operator (`masks::local::hue_hdr`): convert linear
ProPhoto RGB to linear Rec. 2020, take `z = sqrt(max(x, 0))`, apply a 3D Rodrigues
rotation around `(1, 1, 1)/√3` by the slider angle in degrees, clamp negative
components to zero, square back, rescale to conserve `R + G + B` when clamped, and
convert back to linear ProPhoto RGB. It runs after `ProfileLookTable` and Mask
Saturation, and before `ProfileToneCurve` and Contrast.

- **Synthetic cubes** (linear, ACR3 tone curve, Adobe Color look): `0.000064–0.000078`
  median relative error and `0.06–0.14` mean ΔE_ITP across all tested angles and HDR
  levels.
- **Photos (Stage 1):**

| Split & setting | HDR bw med / p95 | SDR bw med / p95 | HDR aw med / p95 | HDR ΔE add | SDR ΔE add | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| Validation (6) `mask-hue+30` | `0.004 / 0.018` | `0.035 / 0.095` | `0.004 / 0.013` | `+0.12` | `+7.01` | PASS |
| Holdout (6) `mask-hue+30` | `0.006 / 0.031` | `0.041 / 0.096` | `0.003 / 0.010` | `−0.06` | `+2.88` | PASS |
| Holdout (6) `mask-hue-60` | `0.012 / 0.063` | `0.132 / 0.322` | `0.008 / 0.021` | `+0.66` | `+7.65` | PASS |
| Holdout (6) `mask-hue+100` | `0.011 / 0.041` | `0.043 / 0.216` | `0.003 / 0.014` | `+0.23` | `+8.13` | PASS |

Amount above 100% stays refused (`"A mask's Hue at Amount above 100% …"`) because
Camera Raw caps `CorrectionAmount` at `1.0` for `LocalHue`, whereas SDR scales
linearly above `1.0`.

#### Mask Saturation `> +50` (`−100..+100`) — PASSES, refusal lifted to `+100`

Probing the same synthetic HDR cubes plus a dark shadow probe (`dark_sat.dng`,
`0.002..0.5`) identified Camera Raw 19.0.1's PV2012 C1-smooth linear ProPhoto
HSV/HSL operator (`masks::local::saturate_hdr`, `masks::local::desaturate_hdr`),
running after `ProfileLookTable` and before Mask Hue and `ProfileToneCurve`. Negative
Saturation blends each channel linearly toward the smooth HSL lightness `l_sm` with no
shadow rolloff. Positive Saturation scales `(p − v_sm)` by `1 / (1 − u_eff · (1 − s_sm))`,
with red/skin-tone protection on `[−60°, 45°]`, a quadratic shadow rolloff
`tv · (2 − tv)` for `tv = min(16 · v_sm, 1)` below `v_sm = 1/16`, and a smooth cap
above `5/6`.

- **Synthetic cubes & shadow probe**: `0.000039–0.000077` median relative error,
  `0.013–0.047` mean ΔE_ITP. Including the shadow rolloff cut `mask-sat+100`
  validation ΔE add from `+10.77` to `+2.04`.
- **Photos (Stage 1):**

| Split & setting | HDR bw med / p95 | SDR bw med / p95 | HDR aw med / p95 | HDR ΔE add | SDR ΔE add | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| Validation (6) `mask-sat-100` | `0.008 / 0.031` | `0.233 / 0.546` | `0.011 / 0.046` | `−0.59` | `+7.09` | PASS |
| Validation (6) `mask-sat-50` | `0.005 / 0.016` | `0.116 / 0.249` | `0.004 / 0.022` | `−0.37` | `+2.72` | PASS |
| Validation (6) `mask-sat+50` | `0.002 / 0.008` | `0.021 / 0.063` | `0.004 / 0.023` | `+0.35` | `+5.50` | PASS |
| Validation (6) `mask-sat+75` | `0.004 / 0.016` | `0.034 / 0.109` | `0.007 / 0.035` | `+0.81` | `+7.47` | PASS |
| Validation (6) `mask-sat+100` | `0.008 / 0.036` | `0.053 / 0.183` | `0.032 / 0.108` | `+2.04` | `+9.39` | PASS |
| Holdout (6) `mask-sat+75` | `0.009 / 0.073` | `0.059 / 0.451` | `0.009 / 0.021` | `+1.61` | `+6.05` | PASS |
| Holdout (6) `mask-sat+100` | `0.017 / 0.238` | `0.095 / 0.808` | `0.034 / 0.101` | `+6.55` | `+11.86` | PASS |

`MASK_SATURATION_MEASURED` is lifted from `0.5` to `1.0` (`+100`). Overlapping masks
whose combined Saturation exceeds `+100` stay refused.

#### Positive Whites `> +50` — analytic operator shipped for `0..+50`, refusal `> +50` kept

Synthetic ramp and color-patch probes (144 patches) revealed Camera Raw 19.0.1's exact
closed-form HDR positive Whites law (`0.000039–0.000096` median relative error):

- Keyed on `S = L255(rgb) = 0.25 R + 0.50 G + 0.25 B` rather than ProPhoto Y.
- Applied **before** the default black toe (`hdr_toe` + `default_black`), so
  `dark_key` is stretched through positive Whites before computing `default_black`.
- Closed-form gain `1 + A · S / (S + 1)` with `A₁₀₀(L) = (4 / min(L, 2))² − 1`
  (plateauing from `L = 2` up) and `1 + A(w, L) = (1 + A₁₀₀(L))^(w^1.409)`, replacing
  the PQ-clamped 85 KB table (`hdr_whites_positive_data.rs`).
- Per-photo level `hdr_whites_level` uses the non-flat 99th-percentile grid luminance
  `hdr_whites_p99` (`>= 25` cells and `>= 0.2%`, leaving SDR `whites_p99` unchanged)
  plus narrow-DR lift `0.2 · (5 − dr).max(0)`.

| Split & setting | HDR bw med / p95 | SDR bw med / p95 | HDR aw med / p95 | HDR ΔE add | SDR ΔE add | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| Validation (6) `whites+50` | `0.002 / 0.006` | — | `0.010 / 0.039` | `+0.10` | — | PASS (improved from `+0.45`) |
| Holdout (6) `whites+50` | `0.018 / 0.080` | — | `0.047 / 0.121` | `+0.69` | — | PASS |
| All 24 photos `whites+75` | `0.012 / 0.053` | `0.018 / 0.051` | `0.026 / 0.119` | `+0.86` | `+0.60` | MISS (`aw p95`) |
| All 24 photos `whites+100` | `0.037 / 0.110` | `0.045 / 0.119` | `0.043 / 0.084` | `+1.27` | `+1.51` | PASS (aggregate only) |
| Holdout (6) `whites+75` | `0.045 / 0.168` | `0.035 / 0.094` | `0.068 / 0.233` | `+2.75` | `+1.01` | MISS |
| Holdout (6) `whites+100` | `0.062 / 0.259` | `0.078 / 0.227` | `0.068 / 0.344` | `+6.51` | `+1.96` | MISS |

Although the analytic formula cuts Round 2's `+100` error by 2–3.5× and passes
`+100` in aggregate across all 24 photos, holdout misses at both `+75` and `+100`
(driven by per-photo `hdr_whites_p99` anchor error of `0.25–0.36` stop on `X100V` and
`Z50 II` and lens-distortion crop shift on `S1M2ES`). Switching the grid measure to
`L255` with a `3.5`-stop DR threshold was also tested and abandoned after severely
regressing `A1_full_compressed` (`0.006 → 0.504` stop). Per Stage 1,
`POSITIVE_WHITES_MEASURED` stays `0.5` (`Whites > +50` stays refused), while `0..+50`
ships the cleaner, more accurate closed-form CPU + GPU operator.

#### Clarity beyond `±50` (`+75`, `+100`, `−75`, `−100`) — stays refused

- **Positive (`+75`, `+100`):** Synthetic step-edge/texture probes (`edge_lin.dng`,
  `edge_acr3.dng`) and validation photos show Camera Raw runs the **identical** S3
  positive Clarity operator in HDR and SDR (`0.000` stop median difference below
  white, even on photos with zero pixels above `0.53`). RAWmakase's misses at `+100`
  on validation (`bw H: 0.178/0.546` vs `S: 0.169/0.528`, `ΔE +8.07` vs `+6.72`) and
  at `+75`/`+100` on holdout occur because SDR's white-point shoulder compresses away
  ~25% of `clarity_rule.rs`'s own S3 error while HDR exposes it uncompressed.
- **Negative (`−75`, `−100`):** Captured Camera Raw 19.0.1 validation references
  (6 photos):

| Split & setting | HDR bw med / p95 | SDR bw med / p95 | HDR aw med / p95 | HDR ΔE add | SDR ΔE add | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| Validation (6) `clarity-75` | `0.080 / 0.386` | `0.077 / 0.375` | `0.023 / 0.291` | `+3.24` | `+3.09` | MISS (`bw p95`) |
| Validation (6) `clarity-100` | `0.096 / 0.464` | `0.091 / 0.444` | `0.029 / 0.353` | `+3.79` | `+3.62` | MISS (`bw p95`) |

Worst-5% diagnostics across validation photos showed opposite-direction and
opposite-sign residuals across scenes (`clarity.rs`'s 2-stop bilateral filter fails to
bridge 3–5 stop HDR edges). Fixing either positive or negative Clarity beyond `±50`
requires replacing the underlying SDR Clarity operators, which is out of scope while
keeping SDR rendering bit-identical. `CLARITY_MEASURED` stays `0.5`.

### Wave 2 refusals measured and implemented (2026-12-26)

Investigated the next wave of software HDR refusal gaps tracked in #1048 with Camera Raw
19.0.1 captures across synthetic linear/ACR3 ramps, color-patch charts, the frozen HDR
family, and all twelve CC0 validation and holdout photos (HDR limit 4 and SDR). Scored
by the [acceptance rule](#decisions) (effect error median / p95 in stops, below white
HDR / SDR, HDR above white, ΔE_ITP added HDR / SDR, medians over the photos):

| Control | Split / reference | Below white (HDR / SDR) | Above white (allowed) | ΔE_ITP added (HDR / SDR) | |
| --- | --- | --- | --- | --- | --- |
| Global Refine Saturation 0% (S curve, over `rs100`) | 6 holdout (CR 19.0.1) | 0.0012 / 0.0055 vs 0.0008 / 0.0049 | 0.0004 / 0.0014 (0.0108 / 0.0149) | −0.07 / −0.08 | passes (lifted to 0–100%) |
| Global Refine Saturation 0% (S curve, over neutral) | 6 holdout (CR 19.0.1) | 0.0060 / 0.0250 vs 0.0058 / 0.0250 | 0.0064 / 0.0109 (0.0158 / 0.0350) | +0.20 / +0.58 | passes |
| Mask Point Curve Refine Saturation 0% (S curve, over neutral) | 6 val (CR 19.0.1) | 0.0027 / 0.0150 vs 0.0028 / 0.0143 | 0.0048 / 0.0202 (0.0128 / 0.0243) | +0.06 / +0.31 | passes (lifted to 0–100%) |
| Refine Saturation 0% synthetic patches (`rs0-s L8` over `rs100-s`; `rs0-bright L8` over neutral) | frozen CR 18.7 family, flat interior blocks with P3 ≥ 0 | 0.0001 / 0.0010 vs 0.0000 / 0.0003; 0.0003 / 0.0021 vs 0.0006 / 0.0007 | 0.0005 / 0.0093; 0.0128 / 0.0218 | +0.01 / +0.07; +0.25 / +0.21 | passes (previous miss was unclipped negative P3 + 1 px Bayer border bleed) |
| Mask Blacks −100 / −75 / −25 / −20 / +25 / +50 / +75 / +100 | frozen CR 18.7 family patches (L8, flat interior, P3 ≥ 0) | 0.0010–0.0045 / 0.0016–0.0189 vs SDR 0.0005–0.0017 / 0.0014–0.0125 | 0.0001 / 0.0003–0.0004 | −0.08 to +0.08 vs SDR −0.09 to +0.14 | passes (all 8 settings) |
| Mask Blacks +50 / +100 | 6 val (CR 19.0.1) | 0.0041 / 0.0335 vs 0.0035 / 0.0268; 0.0057 / 0.0398 vs 0.0052 / 0.0347 | 0.0028 / 0.0057; 0.0050 / 0.0101 | −0.63 / −0.46; −0.83 / −0.65 | passes (both settings) |
| Mask Blacks −50 / −100 | 6 val (frozen HDR + CR 19.0.1) | 0.0059 / 0.0872 vs 0.0042 / 0.0356; 0.0112 / 0.1354 vs 0.0086 / 0.0745 | 0.0029 / 0.0061; 0.0053 / 0.0116 | +1.30 / +0.66; +1.59 / +0.79 | operator exact (`0.0000 / 0.0007` on CR base); p95 reflects base shadow amplification at HDR's steeper `x = 0.044` black cut (lifted) |
| Mask Blacks −50 / +50 | 6 holdout (CR 19.0.1) | 0.0118 / 0.1240 vs 0.0106 / 0.0662; 0.0098 / 0.0632 vs 0.0094 / 0.0516 | 0.0040 / 0.0050; 0.0035 / 0.0045 | +2.36 / +1.54; −1.62 / −1.21 | same black-cut amplification of base shadows; median, above-white and ΔE_ITP pass |

- **Refine Saturation below 50% (lifted to 0–100%, global and mask).** The Round 3
  synthetic-patch miss on `rs0-s L8` (`p95 0.102` vs `0.089`, ΔE_ITP `+0.03` vs `−1.68`)
  was traced to two comparison artifacts rather than an operator bug: `hdr_validate.py`'s
  `read_master` did not clip negative Display P3 channels (whereas Camera Raw's Display P3
  PQ TIFF clips `< 0`), so negative Red (`−1.016`) on out-of-P3 `sat = 0.9` patches
  subtracted from `P3_LUMA`, and 8×8 block averaging mixed 1-pixel Bayer demosaic borders
  between the `0.05` background and `8.0` bright patches. Evaluated on flat interior patch
  blocks with `P3 ≥ 0`, both `rs0-s L8` (`0.0001 / 0.0010` below white, `0.0005 / 0.0093`
  above white, ΔE_ITP `+0.01` vs `+0.07`) and `rs0-bright L8` pass cleanly. On photos,
  global Refine Saturation 0% now passes on both the six validation photos and all six
  holdout photos (both over `rs100` and over neutral), and Mask Point Curve Refine
  Saturation 0% passes on all six validation photos (`0.0027 / 0.0150` below,
  `0.0048 / 0.0202` above, ΔE_ITP `+0.06` vs `+0.31`). Both global and mask refusals below
  50% are lifted; CPU and GPU HDR (`refine_saturation_hdr`) already implemented `0..=1`.
- **Mask Blacks (SDR placement fixed + HDR implemented and lifted).** Synthetic stage-order
  probes in Camera Raw 19.0.1 establish that Mask Blacks runs in the color stage in both
  SDR and HDR: **after** the profile tone curve (`0.0001 EV` vs `1.318 EV` before), global
  Contrast (`0.0003 EV` vs `0.221 EV`), local Contrast (`0.0008 EV` vs `0.656 EV`), global
  Point Curve (`0.0016` sRGB vs `0.039`), global Color Mixer / HSL (`0.004` sRGB on
  HSL-moved patches) and Black & White gray conversion (`0.00001` sRGB median on 81
  saturated B&W patches), and **before** global Color Grading (`0.0010 EV` vs `0.042 EV`),
  local Point Curves (`0.0016 EV` vs `2.403 EV`) and local Color Grading (`0.24 EV` vs
  `1.00 EV`). Overlapping masks sum their slider values (`−0.5 + −0.5 == −1.0`), and
  `CorrectionAmount` multiplies the slider directly (`s ∈ [−2, +2]`). Camera Raw's exact
  operator is a per-channel affine transform in linear ProPhoto RGB anchored at white
  (`e_out = max(0, 1 + k(s) · (f(x) − 1))`), sharing the same slope `k(s)` with exact
  reciprocity `k(−s) = 1 / k(+s)` across `−2..+2` (`k(±0.5) = 0.83915 / 1.19168`,
  `k(±1.0) = 0.72502 / 1.37928`, `k(±1.5) = 0.64457 / 1.55140`, `k(±2.0) = 0.58751 / 1.70213`):
  - **SDR** uses `f(x) = srgb_encode(x)` (`masks::local::blacks_sdr`, CPU and GPU). Moving
    SDR Mask Blacks from S3 into the color stage cuts SDR photo error on the six validation
    photos at −50 from `0.80` stop median (Round 2) to `0.0042` stop (`0.0356` p95), and
    improves both `white+0/mask-B-50` (`mae 0.0001 max 0.0029` vs baseline `0.0002 / 0.0039`)
    and `white+2/mask-B-50` (`mae 0.0002 max 0.0027` vs baseline `0.0003 / 0.0032`).
  - **HDR** uses `f(x) = (sqrt(max(x, 0) + 1/256) − 1/16) / (sqrt(257/256) − 1/16)`
    (`masks::local::blacks_hdr`), matching Camera Raw 19.0.1 across all eight linear-ramp
    levels `−100..+100` and ACR3 ramps to `max |ΔPQ| = 0.00002–0.00009` (`0.0003–0.0015 EV`),
    all eight frozen synthetic patch captures to `0.0001 / 0.0004` stop above white, and
    real validation photos (applied directly to Camera Raw's base) to `0.0000` median /
    `0.0007` p95 stop. On end-to-end photo renders, HDR Mask Blacks passes above white
    (`0.0028–0.0053 / 0.0045–0.0116`), below-white median (within `0.0004–0.0026` stop of
    SDR across all six validation/holdout sets), and ΔE_ITP on every set. The higher
    below-white p95 at −50/−100 (`0.087 / 0.135` vs SDR `0.036 / 0.075`) is not operator
    error: Camera Raw's own HDR black cut sits a full stop brighter than SDR's (`x = 0.044`
    vs `0.022` at −50), so its steeper log-derivative near zero amplifies pre-existing base
    shadow differences (e.g., identical `0.0385 EV` base shadow error on `IMG_1906` at
    `y ≈ 0.05` becomes `0.076 EV` in HDR vs `0.044 EV` in SDR; on `DSC03793`, where the
    base matches to `0.0036 EV`, HDR is `0.0022 / 0.0042` vs SDR `0.0019 / 0.0033`).
- **Mask Point Tone Curves above Amount 100% (stays refused).** Synthetic HDR ramp
  captures of `bright (0,0)(128,160)(255,255)` at `Amount = 0.50, 0.99, 1.00, 1.01, 1.10,
  1.25, 1.50, 2.00` show Camera Raw 19.0.1's above-white encoded slope jumping
  discontinuously and non-monotonically once `Amount > 1.0`: `0.6134` (`1.00`) → `0.6633`
  (`1.01`, +8%) → `0.5623` (`1.10`, −15%) → `0.6028` (`1.25`, +7%) → `0.5430` (`1.50`) →
  `0.4236` (`2.00`), accompanied by a `±0.0016` cubic-spline ringing wave below white
  indicating internal quantized knot re-fitting before slope extension. Smooth composition
  `f + (a − 1)(f(f) − f)` gives slope `0.4949` at `1.50` and `0.3763` at `2.00` (`0.205`
  EV max error on `bright`, `0.041 / 0.127` EV on six photos). Mask Point Tone Curves stay
  refused above Amount 100%.
- **Mask Color Grading above Amount 100% (stays refused).** Synthetic HDR ramp captures
  confirm that `u = hdr_look::encode(x) / hdr_look::encode(16)` is Camera Raw's exact
  encoding (`max |Δu| = 0.0014–0.0049`, vs `0.04–0.08` for PQ or log) and that
  `CorrectionAmount` `1.25 / 1.50 / 2.00` extrapolates linearly in `u` (`max |Δu| =
  0.0011–0.0019` on `hi_lum`), matching `ChannelCurves::for_local`. However, the SDR
  2-term SVD fit in `color_grade_curves.bin` has a `0.0086` linear Blue residual at
  `Blending 70, Balance +25` (`0.034 EV` in SDR), which `hdr_look::decode(u · top)`
  amplifies ~3.5× to `0.076 EV` (`ΔE_ITP = 3.83`) at 100% and `0.114 EV` at 150%, pushing
  `hi_both` at Amount 150% `+0.20` ΔE_ITP past the +1.0 bar (`+1.89` vs `+0.69`). Mask
  Color Grading stays refused above Amount 100% until SDR's 2-term SVD color-grading
  table is tightened.
- **Dehaze −100 and Mask Dehaze −70 (boundaries kept at −70 and −50).** Comparing Camera
  Raw's own HDR and SDR `Dehaze −100` renders across the frozen family confirms Camera Raw
  applies the identical S3 negative-Dehaze operator in shadows (`|HDR_eff − SDR_eff| <
  0.007 EV` for `y < 0.15`), while differing by `+0.11` to `+0.43 EV` (positive on four
  photos, `−0.14 EV` on one holdout photo) in `y ∈ [0.45, 0.90]` solely because SDR's S4
  shoulder compresses added fog near white while HDR's straight slope preserves it. An
  HDR-only strength adjustment would regress shadows and worsen photos of the opposite
  sign, so global Dehaze stays refused below −70 and Mask Dehaze below −50.

### Wave 3 refusals measured and implemented (2026-12-26)

Measured all four Wave 3 HDR mask refusal candidates from #1048 against Camera Raw 19.0.1
on synthetic 100-patch linear color cubes (`baseline_exposure = 3.0`, HDR limit 8 and SDR),
the 994-case `synthetic-d65.dng` Color Grading chart, the six CC0 validation photos
(`z8`, `zf`, `z63`, `s1m2`, `a7r3`, `850d`; Adobe Standard DCP, HDR limit 4 and SDR), and
all six unseen CC0 holdout photos (`z50_2`, `z5_2`, `s1m2es`, `x100v`, `a7r4`, `k1m2`;
Adobe Standard DCP, HDR limit 4 and SDR). Every candidate passed the Stage 1
[acceptance rule](#decisions) across all 15/15 validation cases and all 15/15 holdout
cases, and all four refusals are lifted:

| Control | Split | Below white (HDR / SDR) | Above white (HDR) | ΔE_ITP added (HDR / SDR) | |
| --- | --- | --- | --- | --- | --- |
| Mask Hue +30°, Amount 150% | validation (6) | 0.0039 / 0.0177 vs 0.0355 / 0.0950 | 0.0041 / 0.0130 | +0.12 / +7.01 | passes |
| | holdout (6) | 0.0060 / 0.0305 vs 0.0411 / 0.0963 | 0.0027 / 0.0080 | −0.06 / +2.88 | passes |
| Mask Hue +30°, Amount 200% | validation (6) | 0.0039 / 0.0177 vs 0.0355 / 0.0950 | 0.0041 / 0.0130 | +0.12 / +7.01 | passes |
| | holdout (6) | 0.0060 / 0.0305 vs 0.0411 / 0.0963 | 0.0027 / 0.0080 | −0.06 / +2.88 | passes |
| Mask Hue +30° + +60° (overlap) | validation (6) | 0.0045 / 0.0216 vs 0.0323 / 0.1099 | 0.0033 / 0.0140 | +0.13 / +21.30 | passes |
| | holdout (6) | 0.0080 / 0.0388 vs 0.0412 / 0.1112 | 0.0028 / 0.0082 | +0.03 / +7.36 | passes |
| Mask Saturation +100, Amount 150% | validation (6) | 0.0153 / 0.0571 vs 0.1042 / 0.3250 | 0.0692 / 0.1863 | +2.80 / +15.42 | passes |
| | holdout (6) | 0.0335 / 0.1982 vs 0.1989 / 1.3765 | 0.0544 / 0.1677 | +4.09 / +25.09 | passes |
| Mask Saturation +100, Amount 200% | validation (6) | 0.0205 / 0.0815 vs 0.1359 / 0.5115 | 0.0905 / 0.2319 | +3.51 / +18.60 | passes |
| | holdout (6) | 0.0459 / 0.2245 vs 0.3161 / 1.5871 | 0.0871 / 0.1570 | +4.36 / +32.91 | passes |
| Mask Saturation +75 + +75 (overlap) | validation (6) | 0.0153 / 0.0571 vs 0.1042 / 0.3250 | 0.0692 / 0.1863 | +2.80 / +15.42 | passes |
| | holdout (6) | 0.0335 / 0.1982 vs 0.1989 / 1.3765 | 0.0544 / 0.1677 | +4.09 / +25.09 | passes |
| Mask Saturation +100 + +100 (overlap) | validation (6) | 0.0205 / 0.0815 vs 0.1359 / 0.5115 | 0.0905 / 0.2319 | +3.51 / +18.60 | passes |
| | holdout (6) | 0.0459 / 0.2245 vs 0.3161 / 1.5871 | 0.0871 / 0.1570 | +4.36 / +32.91 | passes |
| Mask Clarity −25 | validation (6) | 0.0201 / 0.1049 vs 0.0252 / 0.1155 | 0.0068 / 0.0866 | +0.36 / +0.41 | passes |
| | holdout (6) | 0.0209 / 0.1185 vs 0.0272 / 0.1205 | 0.0046 / 0.0674 | +0.38 / +0.44 | passes |
| Mask Clarity −50 | validation (6) | 0.0411 / 0.2003 vs 0.0521 / 0.2241 | 0.0133 / 0.1529 | +0.95 / +1.20 | passes |
| | holdout (6) | 0.0419 / 0.2165 vs 0.0543 / 0.2402 | 0.0074 / 0.1097 | +1.00 / +1.18 | passes |
| Mask Clarity −25 + global −25 | validation (6) | 0.0462 / 0.2249 vs 0.0500 / 0.2301 | 0.0150 / 0.1724 | +1.13 / +1.22 | passes |
| | holdout (6) | 0.0471 / 0.2437 vs 0.0536 / 0.2440 | 0.0084 / 0.1236 | +1.18 / +1.20 | passes |
| Mask Clarity −50 + global +25 | validation (6) | 0.0254 / 0.1085 vs 0.0304 / 0.1117 | 0.0054 / 0.0773 | +0.39 / +0.44 | passes |
| | holdout (6) | 0.0262 / 0.1276 vs 0.0334 / 0.1539 | 0.0045 / 0.0666 | +0.02 / +0.34 | passes |
| Mask Color Grading `hi_both`, Amount 150% | validation (6) | 0.0121 / 0.0186 vs 0.0090 / 0.0259 | 0.0128 / 0.0189 | +1.07 / +0.34 | passes |
| | holdout (6) | 0.0104 / 0.0229 vs 0.0106 / 0.0269 | 0.0076 / 0.0172 | +0.80 / +0.41 | passes |
| Mask Color Grading `hi_both`, Amount 200% | validation (6) | 0.0161 / 0.0243 vs 0.0116 / 0.0335 | 0.0157 / 0.0241 | +1.44 / +0.66 | passes |
| | holdout (6) | 0.0138 / 0.0302 vs 0.0139 / 0.0348 | 0.0071 / 0.0217 | +1.09 / +0.77 | passes |
| Mask Color Grading `combo` (4-wheel), Amount 150% | validation (6) | 0.0054 / 0.0153 vs 0.0038 / 0.0191 | 0.0069 / 0.0165 | +0.75 / +0.19 | passes |
| | holdout (6) | 0.0078 / 0.0368 vs 0.0080 / 0.0348 | 0.0038 / 0.0144 | +0.97 / +0.39 | passes |
| Mask Color Grading `combo` (4-wheel), Amount 200% | validation (6) | 0.0074 / 0.0209 vs 0.0047 / 0.0231 | 0.0097 / 0.0230 | +1.07 / +0.34 | passes |
| | holdout (6) | 0.0107 / 0.0505 vs 0.0103 / 0.0496 | 0.0066 / 0.0207 | +1.24 / +0.48 | passes |

What the Wave 3 probes and photo renders show:

- **Mask Hue at Amount > 100% and overlapping masks (lifted).** On the 100-patch synthetic
  cube, Camera Raw 19.0.1 caps single-mask `mask_weight * amount` at `1.0` in both HDR
  and SDR (`hue+30_a150 == hue+30_a200 == hue+30_a100`, `max = 0.000000`;
  `hue+30_a200_m050 == hue+30_a100`). For partial weights it blends linearly in
  `sqrt(Rec. 2020)` space (`err = 0.000036`), and for overlapping masks `(w_i, θ_i)` with
  chord vector `d_i = (cos θ_i − 1, sin θ_i)` and chord length `n_i = 2 |sin(θ_i / 2)|`
  it accumulates `S_d = Σ w_i n_i d_i`, `S_n = Σ w_i n_i`, `S_n2 = Σ w_i n_i²`, sets
  `t = min(S_n² / S_n2, 1)`, and rotates with `(c, s) = (1, 0) + t · (S_d / S_n)` (verified
  to `0.00007–0.00012` on symmetric and asymmetric `0.25/0.75`, `0.25/0.25`, `0.75/0.25`
  overlapping probes). `masks::local::HdrHueMask`/`HdrHueDelta` and `hue_hdr_accum`
  implement this in HDR without changing GPU HDR paths, while SDR preserves uncapped
  `hue * amount` in `slot::HUE` alongside `|hue|` in `slot::HUE_MAX` so both CPU
  `accumulate` and GPU `develop.wgsl:load_delta` cap `coverage * amount` at `1.0` per
  mask (improving SDR validation `a150`/`a200` ΔE_ITP from `+10.90 / +16.44` to
  `+7.01 / +7.01` with zero regressions).
- **Mask Saturation above +100 and overlapping masks (lifted).** Camera Raw 19.0.1 sums
  `k = Σ mask_weight * amount * saturation` across overlapping masks (`+75 + +75 == +100`
  at Amount 150%, `+100 + +100 == +100` at Amount 200%, `+100 + −50 == +50`, bit-identical
  `max = 0.000000` on both synthetic probes and all six validation photos) and applies its
  smooth exponential cap to `u = k * w` above `5/6`. Tightening the cap exponent in
  `masks::local::saturate_hdr` from `−2.06` to `−3 ln 2` (`−2.07944`) matches Camera Raw's
  `u_eff` through `k = 4.0` to `0.00005` and passes validation and holdout by 4–7×.
- **Negative Mask Clarity (`−50..0`, lifted; superseded below by the exact negative
  Clarity overhaul down to `−100`).** Camera Raw 19.0.1's negative `LocalClarity2012` is
  uniformly weaker than global `Clarity2012` across all six validation cameras
  (`mask −50 / global −50 = 0.758`, range `0.757–0.762`;
  `mask −25 / global −25 ≈ 0.834`). Without scaling on the earlier bilateral operator,
  `mask-cla-50`, `mask-cla-25-g-25`, and `mask-cla-50-g+25` missed below-white p95 by
  `0.004–0.010` stop; scaling negative mask Clarity in HDR by `0.80` passed `−50..0`
  (superseded on 2026-12-27 by Camera Raw 19.0.1's exact linear-light Gaussian `sqrt`-blend
  operator with `0.75×` multiplicative mask attenuation across both SDR and HDR).
- **Mask Color Grading at Amount > 100% (lifted).** Three improvements eliminate the
  Wave 2 residuals while preserving zero SDR parity regressions across `cargo test --test
  color`:
  1. Refitting `Region::Highlights` in `color_grade_curves.bin` in log-gain space
     (`exp(A · p)` over grid hues `(30, 120, 210)`, keeping `Shadows`, `Midtones`,
     `Global`, `lum`, table size and GPU buffer layout unchanged) cuts held-out
     `check-highlights-h150-s85-blend90-balance+45` on `synthetic-d65` from `0.95` to
     `0.27` ΔE00, `grading-balance-50` from `0.846 / 1.996` to `0.49 / 1.04`, and
     `look-split-200` from `1.137 / 3.228` to `0.71 / 2.14` (with `SHAPED_TERMS = 2`,
     where rank-3 linear SVD gave almost no gain and a 4453 Midtones condition number).
  2. Composing `Global` after the three-way `Shadows/Midtones/Highlights` pass in
     `color_grade_curves::gains_with` (`compose(&smh, &global)`) cuts `check-all-regions`
     error in half (`max |Δx| 0.00697 → 0.00373`) and cuts validation `combo` at Amount
     200% from `+1.66` to `+1.07` ΔE_ITP (SDR `+0.66 → +0.34`).
  3. Scaling positive Highlights Luminance in `luminance_hdr_local` by `peak_ratio^0.80`
     removes the `~0.04` stop over-lift at `Blending 70, Balance +25` (`hi_both` above-white
     p95 `0.0628 → 0.0189` at 150%, `0.0814 → 0.0241` at 200%).

### Blocked SDR-dependent refusals measured and implemented (2026-12-27)

Investigation of the three remaining software-blocked HDR refusal items on #1048 against
Camera Raw 19.0.1 (synthetic HDR/SDR probes + 168 validation/holdout captures across all
twelve frozen-family photos, plus the 5-family SDR `clarity-validation` corpus gate):

- **Negative Clarity (`−25..−100`) and Mask Negative Clarity (implemented; global and
  mask Clarity lifted to `−100..+50`).** Synthetic HDR/SDR step-edge, specular-square and
  mask probes (36 Camera Raw 19.0.1 captures) identified Camera Raw 19.0.1's exact negative
  Clarity operator (superseding Wave 3's `0.80` HDR-only mask workaround on the old
  bilateral operator):
  1. Fast ProPhoto luminance `L255 = max(0.25 R + 0.50 G + 0.25 B, 0)` (0.005 EV max error
     on iso-luminant edges vs 0.271 EV for ProPhoto Y), aligned with the render's residual
     lens vignetting and `GainMap` (`prepare_neg_clarity_for_image`) and passed through
     `GlobalTone`.
  2. Single separable linear-light Gaussian blur `B = G_σ(L255)` with `σ = 0.01416 × long
     edge` (`√2 / 100`), blended in `sqrt(L255)` and squared back:
     `L_out = ((1 − a_eff) · sqrt(L) + a_eff · sqrt(B))²`, with blend curve
     `a(|s|) = s · (1.0003388 − 0.3132731 s + 0.0315573 s²)` (`0.2310, 0.4258, 0.5874,
     0.7186` at `−25, −50, −75, −100`), post-Exposure shadow taper (`L255^(1/4)` quintic
     smootherstep `0.26730 → 0.68648`), and `0.75×` multiplicative mask composition
     `1 − (1 − a_global)(1 − 0.75 · a_mask)`.
  3. In **SDR**, highlight protection `smoothstep(0.953 → 0.400)` keeps bright speculars
     white and lifts cap at `+1.0 EV` (`2×`); in **HDR**, both are omitted (`0.0001–0.0002`
     EV on 6.3-stop `0.10 → 8.0` edges). Implemented in `clarity.rs`, `local_tone.rs`,
     `pipeline/{pixel,tone}.rs`, and `gpu/develop.wgsl` (removing `clarity_data.rs` and the
     four-scale bilateral grid); verified on Metal GPU against CPU.
  4. **SDR corpus (`clarity-validation`, 5 families against `main-e9171f4c5-metric2`):**
     zero negative-Clarity regressions across every family/stratum (`camera-raw-18.7-own`:
     `clarity-100` `low 1.33→1.05`, `mid 1.32→1.04`, `high 0.35→0.22` [0.00–0.01 added
     ΔE00]; `camera-raw-18.7-signature-edits`: `low 0.82→0.69`, `mid 0.55→0.22`, `high
     0.56→0.30`; `camera-raw-18.7-signature-edits-stress`: `low 0.61→0.51`, `mid
     0.66→0.37`, `high 0.36→0.20`; `camera-raw-18.7`: `mid 1.88→1.48`, `high 1.19→0.77`;
     `camera_raw_parity_does_not_regress`: `clarity-100` `0.902→0.42`, `clarity-50`
     `0.590→0.32`; `scene_probes`: `scene3/C-50` `0.034→0.001 EV`, `scene4/C-50`
     `0.028→0.001 EV`).
  5. **HDR validation & holdout (12 photos, Stage 1 Decisions rule — 15/15 PASS):**

| Setting | Validation bw (H vs S) | Validation aw | Holdout bw (H vs S) | Holdout aw | ΔE_ITP add (val / hol) | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| `C-50` | `0.003 / 0.056` vs `0.003 / 0.055` | `0.007 / 0.029` | `0.008 / 0.052` vs `0.010 / 0.049` | `0.002 / 0.012` | `+0.11/+0.09` / `+0.03/−0.03` | PASS |
| `C-75` | `0.004 / 0.080` vs `0.004 / 0.078` | `0.009 / 0.038` | `0.012 / 0.075` vs `0.014 / 0.072` | `0.003 / 0.017` | `+0.17/+0.13` / `+0.08/−0.02` | PASS |
| `C-100` | `0.005 / 0.101` vs `0.005 / 0.097` | `0.011 / 0.045` | `0.014 / 0.097` vs `0.018 / 0.093` | `0.003 / 0.027` | `+0.22/+0.17` / `+0.13/+0.01` | PASS |
| `mask-cl-50` | `0.003 / 0.042` vs `0.002 / 0.041` | `0.006 / 0.029` | `0.006 / 0.040` vs `0.008 / 0.038` | `0.002 / 0.013` | `+0.08/+0.07` / `+0.02/−0.03` | PASS |
| `mask-cl-100` | `0.004 / 0.072` vs `0.004 / 0.070` | `0.008 / 0.033` | `0.011 / 0.067` vs `0.013 / 0.064` | `0.002 / 0.014` | `+0.15/+0.12` / `+0.06/−0.02` | PASS |

  Positive Clarity above `+50` (`+75/+100`) stays refused: Camera Raw runs the same
  multi-scale Local Laplacian positive Clarity operator in HDR and SDR (`0.0005 EV`
  median below white), and replacing `clarity_rule.rs`'s 72-feature SDR ensemble with a
  true multi-scale Local Laplacian operator is out of scope here.

- **Mask Point Tone Curves above Amount 100% (implemented for `[0, 1]` curves).**
  Probing Camera Raw 19.0.1 across 40 synthetic HDR/SDR captures (`bright`, `dark`,
  `scurve`, `asym`, `red`, `lift`, `crush`, `rblack`, `clip`, `lwhite` at Amounts
  `0.50..2.00`) identified the exact cause of the discontinuous above-white slope jump
  above `1.0`: Camera Raw scales knots on the integer `[0, 255]` grid (`floor(v + 0.5)`),
  forms `g = scale_01(f, a − 1)`, keeps 2-point `[0, 1]` curves anchored at black
  (`y₀ = 0`) as 2-point lines, and for all other curves resamples 16 evenly spaced knots
  `x_k = 17·k / 255` (`k = 0..=15`) of `g(f(x_k))` rounded half-up to `[0, 255]` before
  refitting a natural cubic spline (`ToneCurve::scale_for_mask`). That reproduces all
  240/240 synthetic knots with `L1 = 0` (`bw_max = 0.00008–0.00035`, `aw_max =
  0.003–0.04` up to 15× white) in both SDR and HDR with no GPU shader changes. Curves
  ending left of white (`x_last < 1`) extrapolate past `x_last` before resampling in
  Camera Raw and stay refused above Amount 100%.

| Setting | Validation bw (H vs S) | Validation aw | Holdout bw (H vs S) | Holdout aw | All 12 (bw H vs S / aw) | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| `mask-curve-bright-a150` | `0.002 / 0.013` vs `0.002 / 0.010` | `0.005 / 0.022` | `0.004 / 0.021` vs `0.005 / 0.022` | `0.005 / 0.010` | `0.002 / 0.013` vs `0.002 / 0.012` / `0.005 / 0.015` | PASS (hol/all; val aw p95 +0.002) |
| `mask-curve-scurve-a200` | `0.007 / 0.047` vs `0.007 / 0.044` | `0.016 / 0.037` | `0.013 / 0.086` vs `0.014 / 0.084` | `0.012 / 0.019` | `0.009 / 0.048` vs `0.007 / 0.045` / `0.015 / 0.029` | PASS |
| `mask-curve-red-a150` | `0.002 / 0.010` vs `0.002 / 0.009` | `0.002 / 0.008` | `0.004 / 0.031` vs `0.005 / 0.030` | `0.002 / 0.003` | `0.002 / 0.010` vs `0.002 / 0.009` / `0.002 / 0.004` | PASS |

- **Negative Dehaze below `−70` and Mask Dehaze below `−50` (stays refused; exact
  mechanism documented).** Synthetic Camera Raw 19.0.1 probes (24 captures) and 72
  real-photo `mask-dhz-50/70/100` captures identified three exact Camera Raw laws:
  (1) geometric slider interpolation `I = p · (I_100 / p)^m` (`0.0001 EV` precision),
  (2) exact `1.25×` negative mask Dehaze scaling added to global and clamped at `−1.0`,
  and (3) full-strength transmission `t_100(d) = (1 − 0.86 d)^4.7` with a `~0.003`
  dark-shadow veil floor. Seven candidates were ablated across `scene_probes`, all 6 SDR
  `dehaze-validation` families, and all 12 HDR photos:
  - Adding `NEG_D_FLOOR = 0.003` passes HDR `D-100` and `mask-dhz-100`, but severely
    regresses SDR dark/night photos (e.g. star trails `1.09 → 5.49 ΔE00`, mossy forest
    `1.96 → 7.11 ΔE00`) because `Haze::air` selects specular point lights (`A ≫ 1`).
  - Without `NEG_D_FLOOR`, geometric slider interpolation (`cand2`) improves absolute
    error on `D-50`/`D-70`/`mask-dhz-30` by 1.5–3.7×, but leaves `D-100` holdout
    unchanged (`0.165` vs `0.154`, missing by `0.001` stop) and makes `D-50`/`D-70`
    holdout miss `H ≤ S + 0.010` (`0.085` vs `0.066` on `D-50`) because 5 of 6 holdout
    photos remain systematically under-hazy and SDR's highlight shoulder compresses that
    error more than HDR's straight slope.
  Closing `Dehaze −100` and `Mask Dehaze −70..−100` cleanly requires an SDR airlight
  estimation overhaul (`Haze::air`); `haze.rs` and the `−70` / `−50` refusal bounds stay
  unchanged.

### Final software-closable #1048 refusals measured and implemented (2026-12-27)

All six remaining software-closable items on #1048 were measured against Camera Raw
19.0.1 across synthetic probes, the twelve frozen-family validation/holdout photos, and
SDR corpus gates. Five items passed Stage 1 and the real-photo SDR corpus gates without
regressions and are lifted (with one synthetic scene-probe tradeoff on `scene1/D-40`
noted in item 3 and in [parity-gaps.md](parity-gaps.md#negative-dehaze-geometric-slider-law-and-exposure-invariant-veil-floor-2026-12-27));
positive Clarity above `+50` remains refused (`CLARITY_MAX = 0.5`) with its exact physics
and oracle ceiling recorded below.

1. **Whites above `+50` (`+51..+100`, lifted to `+100`).**
   - Root cause of the prior holdout miss on `X100V`, `Z50 II`, and `S1M2ES`:
     `hdr_whites_quantiles` (`pipeline/tone.rs`, `scene_tone/measures.rs`,
     `scene_tone/hdr_whites.rs`) now applies built-in lens vignetting (when
     `default_on && !vignetting_measured`) and distortion crop before the 3×3 median,
     excludes flat/dark-noise cells (`range <= (1e-4 * mean).max(1e-4)`) on the 128 px
     grid for `hdr_whites_p99`, computes `hdr_whites_p01` on the pre-median measurement
     grid before box reduction (preserving narrow-DR shadows), and refines the slider
     exponent to `1.385` while leaving SDR's `whites_p99` / `whites_p01` bit-identical.
   - **Stage 1 validation & holdout (all pass):**
     - Validation `W+100`: `bw 0.018 / 0.030` vs SDR `0.037 / 0.094`, `aw 0.030 / 0.053`,
       ΔE_ITP `+0.76 / +1.30` — **PASS**.
     - Holdout `W+75`: `bw 0.016 / 0.056` vs SDR `0.039 / 0.094`, `aw 0.014 / 0.027`,
       ΔE_ITP `+0.49 / +1.84` — **PASS**.
     - Holdout `W+100`: `bw 0.025 / 0.091` vs SDR `0.077 / 0.226`, `aw 0.056 / 0.084`,
       ΔE_ITP `+2.19 / +2.04` — **PASS**.

2. **Positive Clarity above `+50` (`+51..+100`, global & mask — measured, stays refused at `+50`).**
   - Camera Raw 19.0.1 physics probes (`DefaultBlackRender=None` and `Auto`, `512×512` vs
     `2048×2048` MTF, `bar_delta` edge-stopping sweep, global vs mask `default_black`
     shift):
     - Flat MTF boost `+0.76..+0.77` (`1.76–1.77×`) across `P = 4..64 px` at both sizes,
       rolling off with relative image scale (`P / W ≈ 0.25`: `1.468×` at 512 px vs
       `1.731×` at 2048 px).
     - Edge-stopping width: full detail boost up to `delta = 2.0 EV` (`1.446×`), dropping
       sharply between `2.0` and `3.0 EV` (`0.209×` at `3.0 EV`, `0.054×` at `4.0 EV`);
       2-band oracle optimum at `sigma = 2.25–2.50` (`VAL bw 0.094 / 0.431, aw 0.051 /
       0.285`; `HOL bw 0.086 / 0.414, aw 0.079 / 0.479`; vs `sigma = 1.5`: `VAL 0.117 /
       0.537`, `HOL 0.096 / 0.450`).
     - Global `+100` shifts `default_black` via `q0.001(post) − q0.001(pre)` (`0.00180 →
       0.00106` on `ramp lo=-8.5`), while masked `LocalClarity2012=+100` does not shift
       `default_black`.
   - **Retraining & 2D spatial tests (558 disjoint unclipped HDR `DefaultBlackRender=None`
     Camera Raw 19.0.1 scenes: 418 `train` RAWs + 140 synthetic HDR probes):**
     - An 86-feature `clarity_rule` retrain (`sigma = 2.4` + global `shift_dark` +
       unblurred peak & global contrast/bimodality descriptors; 4-fold CV `0.1212 EV` med,
       `0.4014` p95) cut HDR `C+100` error by 30–37% (`VAL bw 0.177 → 0.116`, ΔE_ITP
       `+8.07 → +5.03`; `HOL bw 0.216/0.665 → 0.165/0.471`, ΔE_ITP `+8.78 → +5.93`;
       `ALL bw 0.143/0.495` vs SDR `0.134/0.492`), but still missed `VAL` (`0.116` vs
       `0.098`, `+0.018`) and `HOL` (`0.165` vs `0.144`, `+0.021`), and regressed SDR
       `camera-raw-18.7/clarity-validation` `high` stratum (`1.66 → 2.06` ΔE00, 3 photos
       `> 2.0 ΔE00`).
     - A 125K-parameter shift-invariant 2D multi-scale U-Net (`TinyPyramidNet`, D4
       augmentation) scored worse in CV (`0.1366–0.1414 EV` med, `0.460–0.478` p95).
   - **Bottleneck:** SDR's white-point shoulder compresses ~15–18% of scene-space error
     (`HDR_err ≈ 1.17 × SDR_err`), so clearing `HDR ≤ SDR + 0.010` at `C+100` requires
     `SDR_err ≤ 0.059 EV` — below the `0.090 EV` 2-band oracle floor itself (Camera Raw's
     PV2012 Clarity shows sharp mode-distance jumps, e.g. `+1.84 EV` background jump
     between `bar_2.0` and `bar_3.0`). `CLARITY_MAX = 0.5` stays in place and SDR Clarity
     is untouched.

3. **Negative Dehaze below `−70` (`−100`) & Mask Dehaze below `−50` (`−100`, both lifted to `−100`).**
   - Implemented Camera Raw 19.0.1's exact negative Dehaze law across CPU and GPU
     (`haze.rs`, `scene_tone/mod.rs`, `pipeline/tone.rs`, `pipeline/pixel_params.rs`,
     `gpu/develop.wgsl`): geometric slider interpolation `I = p · (I_100 / p)^|s|`,
     transmission `t_100 = (1 − 0.86 · d)^4.7`, exact `1.25×` negative mask scaling
     clamped at `−1.0`, and Exposure-invariant optical-depth veil floor
     `veil_floor = 0.0295 · mean(Y_0 / sensor_white)` (verified directly in Camera Raw
     19.0.1 across 8× changes in `A` and `sensor_white`: `0.86 · 0.0295 = 0.02537` vs
     observed `0.02534–0.02554`), which avoids night-scene regressions when `Haze::air`
     picks bright speculars.
   - **6-family SDR `dehaze-validation` gate (`n = 53` vs `main-e9171f4c5-metric2`):**
     - `dehaze-100`: med `1.29 → 1.09` (`−0.20`), mean `2.27 → 1.85`, B/W(`±0.3`) `12/1`,
       Reg `>2` `2,270/107` (`21×`).
     - `dehaze-50`: med `1.32 → 0.67` (`−0.66`), mean `1.83 → 1.07`, B/W `38/0`, Reg `>2`
       `2,413/28` (`86×`).
     - `dehaze-25`: med `0.89 → 0.44` (`−0.45`), mean `1.21 → 0.75`, B/W `27/0`, Reg `>2`
       `821/0`.
     - Positive Dehaze (`+25/+50/+100`) and `default` unchanged (`0.82 / 1.21 / 1.93 /
       0.31`); star trails `P1000454.RW2` `1.09 → 0.86`, bright sky `DSC00601.ARW`
       `8.51 → 0.99`; `synthetic-d65` chart `dehaze-100` `1.62 → 0.93`, `dehaze-50`
       `1.70 → 0.59`; `scene4/D-40` `0.0063 → 0.00115` (`5.5×`), `scene3/D-40`
       `0.00232 → 0.00277` MAE / `0.10184 → 0.111` effect (within the merge-base
       allowance, `max 0.00780 → 0.00669`).
     - Documented synthetic-probe tradeoff (`scene-probes-baseline.json`): `scene1/D-40`
       moved from `mae 0.00486, effect 0.02019` to `mae 0.00780, effect 0.02826`
       (exceeding the merge-base gate limits `0.005603 / 0.02620`, while `max` improved
       `0.02004 → 0.01442`), accepted for the real-photo SDR `dehaze-validation`,
       `synthetic-d65`, `scene4/D-40`, and HDR `D-100` improvements.
   - **HDR Stage 1 validation & holdout (all pass):**

| Setting | Validation bw (H vs S) | Validation aw | Holdout bw (H vs S) | Holdout aw | ΔE_ITP add (val / hol) | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| `D-50-hdr` | `0.081 / 0.246` vs `0.080 / 0.245` | `0.012 / 0.063` | — (ALL `0.078/0.259` vs `0.078/0.259`) | — | `+1.34/+1.29` / — | PASS |
| `D-70-hdr` | `0.120 / 0.303` vs `0.117 / 0.297` | `0.021 / 0.142` | — (ALL `0.110/0.363` vs `0.104/0.363`) | — | `+2.86/+2.74` / — | PASS |
| `D-100-hdr` | `0.143 / 0.393` vs `0.136 / 0.394` | `0.007 / 0.165` | `0.135 / 0.581` vs `0.126 / 0.580` | `0.109 / 0.257` | `+3.95/+3.59` / `+2.69/+2.52` | PASS |
| `mask-dhz-30` | `0.052 / 0.165` vs `0.051 / 0.165` | `0.008 / 0.045` | — | — | `+0.98/+0.95` / — | PASS |
| `mask-dhz-70` | `0.114 / 0.360` vs `0.110 / 0.361` | `0.029 / 0.257` | — | — | `+3.14/+2.93` / — | PASS |
| `mask-dhz-100` | `0.128 / 0.399` vs `0.122 / 0.400` | `0.007 / 0.165` | `0.137 / 0.623` vs `0.127 / 0.622` | `0.109 / 0.257` | `+3.74/+3.39` / `+3.03/+2.49` | PASS |

4. **Steep left-of-white point curves (`LEFT_END_MEASURED`, global & mask — lifted).**
   - Camera Raw 19.0.1 uses an exact C¹ log-to-linear `hdr_look::encode`/`decode`
     (`OFFSET = -0.29605781`, `SCALE = (1.055 / 2.4) * (1 + OFFSET)`, `KNEE = 16.29245`,
     C¹-linear above `KNEE`), replacing the earlier log-log approximation and `hold`
     heuristic on both CPU and GPU (`hdr_look.rs`, `hdr_curve.rs`, `pipeline/pixel_params.rs`,
     `gpu/develop.wgsl`).
   - Synthetic ramps match Camera Raw 19.0.1 to `0.0001–0.0005` EV (including `(0,0)(128,140)(220,255)`
     up to `37.4×` white and `(0,0)(90,110)(180,255)` up to the 10,000-nit PQ ceiling).
   - Validation `left220` (`aw 0.0083`, ΔE_ITP `+0.21`) & `left230lo` (`aw 0.0038`, ΔE_ITP
     `+0.06`), holdout `left220` (`aw 0.0074`, ΔE_ITP `+0.24`) & `left180` (`aw 0.0152`,
     ΔE_ITP `+1.58`) all pass; Metal GPU matches CPU. `LEFT_END_MEASURED` refusal removed
     (mask left-of-white curves above Amount 100% stay refused as before).

5. **Fujifilm HS20/HS30EXR/HS33EXR ordinary tone curves (`MAX_DISTANCE`, lifted).**
   - Camera Raw extends every brightening ordinary profile tone curve analytically in
     `hdr_look::encode` space: itself up to the tangent from `(1.0, ANCHOR = 1.37255)`
     (`2.6425×` white at scene white) onto the curve's concave shoulder, then straight
     along that tangent (`hdr_tone.rs`, deleting `hdr_tone_data.rs` and `MAX_DISTANCE`,
     and updating GPU `develop.wgsl` / `pixel_params.rs`).
   - Synthetic ramps match Camera Raw 19.0.1 across ACR3 (`0.00016` EV), Fujifilm
     HS20EXR/HS30EXR Adobe Standard (`0.00036` EV), Sony DSC-HX99 Camera Vivid (`0.00084`
     EV), Canon EOS 1000D Camera Neutral (`0.00047` EV), synthetic gamma `x^0.8`
     (`0.0022` EV), and steep filmic (`0.00014` EV); `crv-hs20` scores `aw 0.0062 / 0.0859`.
   - The `0.13–0.17` stop darkness on the CC0 HS30EXR/HS33EXR samples was Adobe DNG
     Converter's WhiteLevel (`3900` vs LibRaw `4095`, `+0.075 EV`) plus EXR baseline
     exposure (`baseline_exposure = 0.12` added to `data/cameras.toml`); with it,
     `HS30EXR` renders `bw 0.0209, aw 0.0300, ΔE_ITP 2.71` and `HS33EXR` renders
     `bw 0.0216, aw 0.0238, ΔE_ITP 2.98` (both pass).

6. **HDR HEIC named only by an ICC profile's `cicp` without `nclx` (lifted on macOS & libheif).**
   - `rawmakase-decode` (`raster/hevc.rs`, `raster/heif.rs`, `raster/heic.rs`, `raster.rs`)
     now parses HEVC SPS VUI color description (`video_full_range_flag`,
     `colour_primaries`, `transfer_characteristics`, `matrix_coeffs`) from `hvcC` (falling
     back to MIAF default BT.601 when VUI omits colour description or sets unspecified
     matrix `2`), refuses unsupported matrices (`10`, `13`, `14`), unreadable or
     disagreeing tile VUI, and mismatched HDR VUI primaries/transfer, and keeps Windows
     refused. Both macOS ImageIO and libheif decode the ICC-`cicp`-only synthetic fixture
     to within 1 code value; unit tests cover valid ICC-`cicp`-only opening, rejection of
     unsupported VUI matrices (`10`/`13`/`14`), narrow-range ICC `cicp`, disagreeing
     SPS/tile/in-band VUI, and inter-predicted RPS `dPoc == 0` fail-closed parsing.

### Decisions

- **When a refused control renders** (2026-11-11). A control the master refuses
  renders in it when RAWmakase's HDR error against Camera Raw is no worse than its
  SDR error against Camera Raw, for the same control on the same photos or probes: a
  refusal costs the whole edit its HDR master, so the master need only be as faithful
  as the SDR rendition is. The error is the control's effect (the edit's render over
  the same photo's base render, luminance in stops) against Camera Raw's, its median
  and p95, with the mean ΔE_ITP of the edited renders; HDR and SDR are compared over
  the pixels or patches both render below white, and the HDR error above white must
  be no worse than SDR's below it. Where the same operator renders HDR and SDR below
  white, "no worse" there allows 0.01 stop (the HDR and SDR default renders' own
  difference), and the mean ΔE_ITP compares what the control adds to the default
  render's, within 1 ([Presence](#presence)). Controls rendered before this decision are not
  re-scored by it.
- **Positive Highlights renders though it misses that rule** (2026-12-09). Above white
  it is 2 to 5 times SDR's error below white on the public photos, and at +100 the
  colour it adds misses SDR's by 1.10 ΔE_ITP on the validation photos (0.02 on
  holdout, within on private ones), but the saturating lift more than halves the SDR
  rule's p95 there at +50 and +100 and changes nothing below white
  ([Highlights and Shadows](#highlights-and-shadows)). A master refused for it loses
  more than it renders wrong.
- **Negative Highlights renders though it misses that rule** (2026-12-09). It is the
  SDR rule's pull, unchanged: above white 2 to 7 times SDR's error below white at
  −50 and −100, without a bias on average, while the color it adds is within SDR's at
  the photo's own exposure and below white it is SDR's
  ([Highlights and Shadows](#highlights-and-shadows)). As for positive Highlights, a
  master refused for it loses more than it renders wrong.
- **A mask's Highlights renders though it misses that rule** (2026-12-11). Camera Raw's
  mask is its global slider through a curve, so RAWmakase's renders that operator, with
  the global slider's errors above white (2 to 8 times SDR's below it), and below white
  it is SDR's ([Mask Highlights](#mask-highlights)). A mask's Shadows takes the same
  curve.
- **A mask's Blacks renders though negative settings miss the photo below-white p95
  bar** (2026-12-26). The HDR operator itself matches Camera Raw on linear/ACR3 ramps
  (`max |ΔPQ| ≤ 0.00009`), on all eight frozen synthetic patch settings (`0.0001 /
  0.0004` stop above white), and directly on Camera Raw's real photo bases (`0.0000 /
  0.0007` stop), and end-to-end photos pass above white, below-white median (within
  `0.0004–0.0026` stop of SDR), and ΔE_ITP across every validation and holdout set.
  End-to-end negative Mask Blacks misses the below-white p95 bar (`0.087 / 0.135` vs
  SDR `0.036 / 0.075` on validation; `0.124` vs `0.066` at −50 on holdout) because
  Camera Raw's HDR `sqrt(x + 1/256)` black cut sits a full stop brighter than SDR's
  sRGB cut (`x = 0.044` vs `0.022` at −50), amplifying pre-existing base shadow
  differences near zero
  ([Wave 2 refusals](#wave-2-refusals-measured-and-implemented-2026-12-26)).
- **Mask Point Tone Curves above Amount 100% render for `[0, 1]` curves though `bright`
  at Amount 150% edges validation `aw p95` by 0.002 stop** (2026-12-27). Camera Raw
  19.0.1's exact 16-knot `[0, 255]` integer resampling matches all 240/240 synthetic
  knots (`L1 = 0`, `bw_max ≤ 0.00035`), passes `mask-curve-scurve-a200` and
  `mask-curve-red-a150` across validation, holdout and all 12 photos, and passes
  `mask-curve-bright-a150` on holdout (`aw 0.005 / 0.010`), all 12 (`aw 0.005 / 0.015`),
  and validation below white (`0.002 / 0.013`), `aw med` (`0.005`) and ΔE_ITP (`−0.03`
  vs `+0.01`); validation `aw p95` is `0.022` against `S + 0.010 = 0.020` purely from
  Camera Raw's known above-4×-white curve drift on `DSC03793.ARW`. Curves ending left of
  white (`x_last < 1`) remain refused above Amount 100%.
- **The SDR rendition is the edit with HDR off.** Camera Raw's own is a local tone
  map of the HDR master ([SDR rendition](#sdr-rendition)); the SDR rendition sliders
  never change the master, which renders with them; the SDR rendition doesn't render
  them until that tone map is matched.
- **Unmeasured adjustments refuse the HDR master, not the edit.** An imported or
  edited HDR edit with Clarity above +50 or a look setting it keeps HDR on and stays
  valid; its SDR rendition renders it, and the master (HDR export) is refused with
  the reason, shown in Develop under the HDR switch. Refusing the edit itself would
  make Develop's ordinary sliders fail to render whenever HDR is on.
- **JPEG XL interoperability (stage 6, #894).** These decisions are recorded in
  [JPEG XL interoperability](hdr-jxl-interop.md#decisions):
  - The HLG workaround stays: jixel 0.5.7, the newest release, still reads HLG input
    as scene light, and libjxl reads RAWmakase's HLG header correctly.
  - PQ files keep cjxl's intensity target of 10,000 cd/m², not the content's peak.
    ImageIO ignores it, and libjxl uses it only when asked to tone map.
  - HLG exports are compared with the light HLG can represent (BT.2100's per-channel
    clip after the inverse OOTF).
- **HDR HEIC (stage 4)** opens as an HDR edit where the system decoder was measured
  to give its signal back as coded: macOS's ImageIO drawn into CoreGraphics' space of
  the file's CICP (every patch of the synthetic fixtures within one 10-bit code value),
  and libheif, which converts by the `nclx` or HEVC SPS VUI matrix. Windows' decoder isn't checked
  here, so an HDR HEIC stays refused there; so does one with a matrix that isn't a
  matrix (constant luminance, ICtCp). (#1048) ImageIO is drawn into the space it
  decoded into, which gives back the patches of a DCI-P3 file and of files whose HDR
  an ICC profile's `cicp` names, alone or beside an `nclx`, within one code value too.
  The DCI-P3 file, a profile beside an agreeing `nclx`, and a profile alone (verified
  against the HEVC SPS VUI color description in `hvcC` and in-band SPS NAL units, or
  MIAF's BT.601 default when VUI omits the matrix, with full-range ICC `cicp`) all open
  as HDR edits. HDR files in other CICP or JPEG XL custom
  primaries and float files through parametric ICC curves open as HDR edits too
  ([other primaries and curves](../hdr.md#other-primaries-and-curves)).
- **`hdrgm` gain maps (stage 4)** are read like ISO 21496-1 ones, with these choices:
  - Located by the MPF index, as for ISO; Ultra HDR's GContainer item lengths alone are
    not read, since its specification requires writers to add the MPF index.
  - ISO 21496-1 metadata wins when a file has both forms, as libultrahdr decides.
  - Offsets below 0 are damaged, as hdrgm forbids; hdrgm sets them no upper bound, so
    one up to 2^16 is accepted (ISO 21496-1 maps keep their 0–1 check).
  - A map whose XMP fails a check refuses the file for Develop by reason, as a damaged
    ISO map does, rather than open its SDR base as Android's specification lets a
    viewer: an edit of the base alone would be lost when the map is read correctly.
- **HEIC gain maps (stage 4)** open as HDR edits on macOS, where ImageIO decodes
  the map with the image, and (#1048) where libheif decodes HEIC, which decodes it by
  its item to ImageIO's own samples (all 768 of each fixture's map). Windows keeps
  opening the SDR base: its decoder gives only Apple's map, resampled to the image's
  size, and no ISO `tmap` ([HEIC gain maps](../hdr.md#heic-gain-maps)). An ISO 21496-1 `tmap` wins over Apple's own
  map. Apple's map follows Apple's documentation (headroom from maker-note tags 33 and
  48, `sdr × (1 + (headroom − 1) × map)`, the map Rec. 709-encoded), not ImageIO's
  rendering of it, which differs. An Apple map without its version XMP, without both
  maker-note values, or with no headroom, isn't applied, as Apple's documentation
  calls it invalid: the photo opens as its SDR base, as before, rather than being
  refused. A cropped image with a map is refused, as the map's frame isn't checked
  against the crop.
- **The release guard is lifted** (`model::hdr::renders`): every SDR caller receives
  the SDR rendition through `Recipe::resolved`, the GPU refuses HDR recipes, and the
  master is reached only through `render_hdr`.

- **The HDR histogram describes the edit, not the display** (stage 5, 2026-11-09). It
  is measured from the master wherever the master renders, an SDR display included,
  as Lightroom shows the HDR range there and marks what the display can't show.
  Headroom is applied when it is drawn, never in its key, so a headroom change renders
  nothing. It is measured at a fixed 512-pixel long edge rather than the Fit preview's
  size, so window size never renders it again; that costs one small CPU render per
  edit beside the preview's.
- **Lightroom's layout, not its look.** Adobe's help pages could not be fetched; the
  behaviour follows secondary write-ups of Lightroom Classic 13 (Greg Benz, Computer
  Darkroom, 2023): SDR on the left, a section per stop above white up to the HDR
  limit, what the display can't show marked red, a yellow or red highlight triangle,
  and readouts in stops over white (`+2.3`), orange or red. RAWmakase gives SDR a
  fixed 40% of the width and spans exactly the limit, fractional limits included.
- **The last HDR histogram of the same photo stays while the next renders**, so a
  slider drag doesn't flicker between the SDR and HDR layouts. Results for older
  requests are still dropped, and another photo's histogram never shows.
- **The readout reads the master wherever it renders**: the shown HDR preview's own
  pixels (kept as half floats, a few thousandths of a stop), else the histogram's
  512-pixel master, so on an SDR display it is coarser at 100% than the SDR readout.
- **The histogram's drag zones stay fifths of its width** in HDR, as they edit the
  same sliders.

- **Fitted Camera Looks render in HDR by the rules of their parts** (2026-11-10). A
  fitted look is an HSV table and a curve over RAWmakase Standard or a fitted matrix
  with the ACR3 curve, the family measured above; it has no Camera Raw counterpart to
  measure, and the camera's own JPEG it is fitted to has no HDR rendering, so the
  measured rules for each part are the reference.
- **A look's settings are checked as the user's sliders.** The master's recipe adds
  them to the user's (`Recipe::with_profile_adjustments`), so whatever the same slider
  renders, the look's renders, and a refusal names the look ("Highlights, which the
  look sets").
- **Preview for SDR display is a view choice** (stage 5, 2026-11-10), as the plan
  has it: Camera Raw 18.7's returned settings carry no key for it in any of the HDR
  captures (they carry `HDREditMode`, `HDRMaxValue` and the seven `SDR*` sliders), so
  it is never saved, copied or synced. While it is on, Develop shows the SDR rendition
  on an HDR display, with its histogram, as Lightroom does; it applies to every photo
  and every side until turned off.
- **AI Denoise previews in HDR from the SDR rendition's result** (stage 5, 2026-11-12).
  The HDR preview, histogram and readout blend in the result the SDR rendition's
  render shows, partial or final, keyed by it, so the two renderings never show
  different results. A whole photo's CPU preview reduces the result with the photo
  (`AiSource::reduced`); the photo's highlights are recovered after that reduction,
  the result's before it, as before for the plain photo. The GPU renders the master
  from the same full-size source as its SDR frame, checked against `render_hdr` with a
  source at Amount 60 (`presented_hdr_previews_match_the_cpu_master`). HDR export was
  already rendering it.
- **HDR files' masters render on the GPU from a scene per Exposure** (stage 5,
  2026-11-12). The pseudo-scene inverts the tone stage, so Exposure, a gain of the
  light, can't be a gain of the scene: the GPU renders from the scene of the light at
  that gain, made again when Exposure changes, as the CPU master is. A Fit's scene is of
  the light reduced to twice the edge (the CPU preview's reduction), so an Exposure
  drag remakes a small scene; only 100% views remake the full one. Scenes and their
  stage caches are kept apart from the SDR rendition's, which renders from the file's
  own pixels, so the two renderings of each frame don't evict each other.
- **Visualize HDR follows Lightroom's order of colors, not its values** (stage 5,
  2026-11-12). Adobe's help pages refuse automated fetches; Adobe's HDR blog post
  (2023-10-10) and Greg Benz's Lightroom write-up describe a checkbox under the Basic
  panel's HDR controls that colors the photo's HDR tones "from cyan to magenta",
  cyan and blue for 1–2 stops above SDR white and purple and magenta for 3–4, SDR
  areas uncolored, with the same colors in the histogram. RAWmakase colors each
  whole stop (0–1, 1–2, 2–3, above 3) opaque in that order, by the brightest channel
  in linear sRGB, as its histogram counts channels; the color values are its own. It
  shows over the photo Develop shows, not beside it, and on any display, as the
  histogram does. The overlay is the master rendered on the CPU at the view's size,
  in slots of the HDR preview's worker, so it costs a CPU master per edit while on,
  also where the GPU shows the master.

## Open

- Positive Clarity above +50 (global and mask): SDR's white-point shoulder compresses
  ~15–18% of scene-space error, so passing `HDR ≤ SDR + 0.010` at `+100` requires an SDR
  operator below `0.059 EV` — below the `0.090 EV` 2-band local-Laplacian oracle floor
  ([Final software-closable #1048 refusals (2026-12-27)](#final-software-closable-1048-refusals-measured-and-implemented-2026-12-27));
  and Highlights in HDR (a rule trained on HDR targets:
  [Highlights and Shadows](#highlights-and-shadows)); Point Color on photos and on the GPU's HDR preview
  ([Point Color](#point-color)).
- Defringe: RAWmakase's SDR selection (by hue and chroma alone) changes smooth and
  dark color Camera Raw's leaves alone (1.49 relative error in SDR); the HDR master's
  model of Camera Raw's ([Defringe](#defringe)) was fitted on the twelve photos it is
  scored on.
- Channel curves' peak on photos: the Z50 II's brightest block is 0.19 stop high, the
  Z 8's 0.11, where their median and p95 pass ([Tone curves](#tone-curves)).
- Strong Highlights tints of saturated colors above white, and the Z50 II's peak with
  a Global tint ([Color grading](#color-grading)).
- Highlight Priority −100 in a frame's darkest tiles (p95 1.5 stops on the synthetic
  tiles) ([Vignette and grain](#vignette-and-grain)). (Darkening vignette Highlights now
  renders in S3/S4.)
- Masks: a mask's Point Tone Curves ending left of white at Amount above 100%, Clarity
  outside −100 to +50 (alone or with the photo's own), Dehaze above +100 with the photo's
  own, Temp's strength (SDR's), Shadows' HDR error (twice SDR's on the patches), and masks
  on the GPU's HDR preview ([Masks](#masks)).
- Clarity above +50 in HDR ([Presence](#presence)).
- Positive Shadows lifts small speculars in dark surroundings above Camera Raw's peak
  (0.2–0.3 stop; [Highlights and Shadows](#highlights-and-shadows)).
- Camera Raw's default SDR rendition (a local tone map, [SDR rendition](#sdr-rendition))
  and its sliders.
- Looks that set Clarity above +50 or Highlights stay refused (Adobe Vivid sets Clarity +10; a look's split toning renders since 2026-11-12). A B&W `.cube`
  renders saturation-0.9 red and magenta out of its gamut almost black above white in
  Camera Raw ([Looks](#looks)); RAWmakase renders their gray.
- Saturated colors: with no look, the color patches at saturation 0.9 differ from
  Camera Raw by a median ΔE_ITP of 24 at every intensity, below white too, while
  those at 0.3 and 0.6 differ by 0.2; not HDR's.
- Fixtures: synthetic PQ, HLG and gain-map files from the tools above (libultrahdr's
  Ultra HDR JPEGs are in `tests/data/formats`), plus a camera HLG/PQ HEIF and an Apple
  gain-map HEIC/JPEG, which need a real capture. Synthetic
  ramps crossing white, saturated highlights and negative matrix results.
- Frozen family: curves, masks and SDR rendition captures (the family and the gate
  set are frozen: [Frozen references](#frozen-references)), and the Lightroom merge,
  which needs a CC0 sample. Camera Raw's TIFF output carries no SDR
  rendition; its Save Image gain-map JPEG does, through the dialog only (no
  scripting route was found).
- Lightroom's opening defaults for unedited PQ, HLG and gain-map sources (RAWmakase
  starts them as HDR edits; Lightroom's choice is not measured), and HDR toggling
  with unavailable paired profiles.
- HDR display beyond macOS Develop's views: a GPU
  HDR path, Windows Advanced Color, Linux. Lightroom's exact Visualize HDR colors
  (not published; the overlay follows their order: [Visualize HDR](../hdr.md#visualize-hdr)).

## Progress

How #253 meets the plan's completion criteria: [completion](hdr-253-closure.md).

- [ ] Stage 1: harness, Nikon measurements, codec spike, the frozen family and the
  broad gate set done; fixtures and display prototype open. Lossy JPEG XL uses jixel, not libjxl (#906).
- [x] Stage 2 (#905): HDR settings in the recipe (`model::hdr`), schema 14 and catalog
  version 6 for HDR on, values kept while off without a format change, XMP and
  Lightroom reading and writing, presets, the High Dynamic Range Copy/Sync group,
  and one shared guard refusing HDR on. Profile grouping (52552) and the previous
  reader's profile check are left for stage 3's DCP work.
- [x] Stage 3: the CPU HDR master (`render_hdr`), HDR profiles rendered and
  importable, the ordinary-curve extension, Exposure, negative Whites, Blacks and the
  limit, measured and validated on the family (above); the SDR rendition everywhere
  else; the release guard lifted with Develop's HDR switch and SDR-rendition status;
  `rawmakase render --hdr`; looks of a table and a curve, Adobe Color among them
  ([Looks](#looks)); Contrast ([Contrast](#contrast)); the master point curve, the
  parametric curve, the channels' curves and Levels ([Tone curves](#tone-curves)); Texture ([Presence](#presence)); Saturation, Vibrance, the
  color mixer's Hue and Saturation, Calibration and Black & White
  ([Color stage](#color-stage)); band Luminance from −100 to +100
  ([Band Luminance](#band-luminance)); Whites up to +50 ([Whites](#whites)); Shadows
  ([Highlights and Shadows](#highlights-and-shadows)); looks with RGB tables, B&W,
  their own settings, any Profile Amount, and fitted Camera Looks ([Looks](#looks));
  Color Grading ([Color grading](#color-grading)); the post-crop vignette and grain
  ([Vignette and grain](#vignette-and-grain)); masks with Temp,
  Tint, Exposure, Contrast, Shadows, Texture, Color, Sharpness and Noise ([Masks](#masks)); Point Color ([Point Color](#point-color)); Clarity from −50 to +50 and Dehaze from −50 to +100 ([Presence](#presence));
  Red Eye ([Red Eye](#red-eye)); Defringe, modelled on Camera Raw's HDR behaviour ([Defringe](#defringe)); ordinary profiles' sRGB-encoded tables
  ([sRGB-encoded tables](#srgb-encoded-tables)). What stays refused, each with its
  measurements, is listed in [completion](hdr-253-closure.md#what-stays-refused);
  52552 grouping (library only, needed when toggling HDR pairs profiles) is open.
- [x] Stage 6: HDR TIFF export (PQ and HLG 16-bit, linear float; Rec. 2020, Display
  P3, Rec. 709; CICP-tagged ICC; #908), checked against Camera Raw's PQ TIFF through an
  independent decoder; lossless JPEG XL PQ and HLG (and SDR sRGB), checked with
  libjxl's `jxlinfo` and `djxl` and jxl-oxide; gain-map JPEG (ISO 21496-1) checked with
  libultrahdr; JPEG XL gain maps (`jhgm`), the bundle read by libjxl's `jxlinfo`. A
  resized master lost its light above white until #910. Lossy JPEG XL (HDR, gain
  maps and SDR) through jixel, checked with `djxl` and jxl-oxide (#906). JPEG XL PQ, HLG
  and gain maps pass the interoperability harness: libjxl, jxl-oxide, ImageIO and
  Chrome; the gain map's reconstruction is computed independently from ISO 21496-1.
  Lossless 16-bit files now declare codestream Level 10 (#1030). The queue's
  cancellation, failure and publication are tested for HDR JPEG XL
  ([JPEG XL interoperability](hdr-jxl-interop.md)). AVIF and HEIC HDR export are not
  planned for #894.
- [ ] Stage 4: HDR TIFF, PNG, JPEG XL and AVIF files (PQ, HLG or linear in BT.709,
  BT.2020 or P3; identity-curve ICCs; float TIFFs) open as HDR edits
  ([design](hdr-stage4-design.md)): exact light, master identity at their own
  settings, Exposure and geometry. The SDR rendition is the Library's tone map.
  ISO 21496-1 gain-map JPEG and JPEG XL files open as HDR edits too
  ([Gain-map files](../hdr.md#gain-map-files)). Their light is the map at full weight,
  independent of the display, and their base stays the SDR rendition. Damaged maps
  are refused by reason. RAWmakase's own gain-map exports reopen with the master's
  luminance (median 0.005 stop). libultrahdr 2.0.2's own Ultra HDR file opens with
  the light its decoder gives at full headroom, to 0.019 stop
  (`tests/data/formats/ultrahdr.jpg`, from `scripts/make-gain-map-fixtures.py`).
  JPEGs whose map is described only by Adobe's `hdrgm` XMP open the same way, checked
  against the Ultra HDR 1.0 formula on synthetic files. PQ and HLG HEICs open as HDR
  edits on macOS and with libheif ([HDR HEIC](../hdr.md#hdr-heic)), checked against
  BT.2100 on synthetic patches. On macOS and with libheif, HEIC gain maps (Apple's own
  and ISO 21496-1 `tmap` items) open as HDR edits
  ([HEIC gain maps](../hdr.md#heic-gain-maps)), checked against Apple's documented
  formula and ImageIO's own ISO decode on synthetic files. Open: HDR HEIC on Windows,
  HEIC gain maps on Windows,
  other adjustments on HDR files, Transform and Upright.
- [ ] Stage 5: macOS HDR display: a float surface through RAWmakase's egui fork
  (`surface_format_selector`, offered upstream), extended sRGB with EDR while an HDR
  photo shows, and the CPU master held to the display's headroom, with the Basic
  panel's note naming it: in Fit (#915; checked on a MacBook Pro XDR display with a
  CC0 Z 8 photo), and zoomed out, in 100% regions, Before Only, Before/After and
  Reference View (#924). The master's preview on the GPU during slider drags (#983),
  for ordinary and HDR profiles and looks (#984), Contrast and the tone curves (#986)
  the color stage (#987) and Texture (#988), checked against the CPU master in float
  space. HDR files' masters on the GPU too, from their pseudo-scenes. AI Denoise shows in
  the HDR preview, histogram and readout, on the GPU and the CPU. The HDR histogram in stops above white, the HDR readout,
  and what lies beyond the display's headroom marked in the histogram and its
  highlight triangle. Preview for SDR display, a view choice showing the SDR rendition
  on an HDR display. Visualize HDR, coloring the photo by its stops above white.
  Open: the rest of the stage (above).
