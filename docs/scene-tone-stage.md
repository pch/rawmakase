# Scene tone stage

RAWmakase renders the Basic panel's tone controls where Camera Raw does: on scene
values, before the camera profile's look table and tone curve. This page is the
contract for that stage: how it is compared with Camera Raw, what the survey found
about Camera Raw's stage order, what the stage measures from each photo, and the
gates a change to it must pass. Tracking issue: #374 (from #354).

## Pipeline

| # | Stage | Domain |
|---|---|---|
| S0 | Decode, demosaic, highlight recovery of sensor-clipped channels (none for rendered files) | camera RGB |
| S1 | White balance (a rendered file's: a clip and a matrix), the profile's matrix and HueSatMap, Camera Calibration | linear, sRGB primaries |
| S2 | Exposure and the DNG exposure ramp (black point) | linear Rec.2020 |
| S3 | **Scene tone**: Dehaze, post-crop vignette (Highlight Priority, SDR), Highlights, Shadows, Clarity, the white point and Whites, Blacks | linear ProPhoto, unclamped |
| S4 | RAW SDR Saturation (linear ProPhoto, before look tables), Profile LookTable, enhanced look's HSV table, RAW SDR Vibrance (linear ProPhoto HSV, before tone curve), RAW SDR HSL (C¹-smooth linear ProPhoto HSL, before tone curve), post-crop vignette (Color Priority, SDR), ProfileToneCurve, look curve | linear ProPhoto → linear display RGB |
| S5 | Contrast, Levels, parametric and point curves, color mixer (HSL, Saturation and Vibrance on rendered SDR and HDR masters), Point Color, RGB-table looks, grading, gamut, output, post-crop vignette (Paint Overlay) | as before |

Each stage boundary has a `PixelOutput` tap, so tests can read a render between
stages through the same sampling, masks and caches as the display.

## Comparison contract

All Camera Raw comparisons go through one boundary: 16-bit ProPhoto RGB (gamma 1.8)
TIFFs from Photoshop 2026's Camera Raw (`scripts/corpus/camera_raw.py`, which opens
copies of the source with ProPhoto/16-bit open options), decoded to linear ProPhoto.

- **Stage probes** are synthetic DNGs (`scripts/corpus/probe_dng.py`): RGGB mosaics
  whose camera RGB is linear ProPhoto, with an embedded profile that maps it to XYZ
  D50 unchanged, As Shot white balance neutral, and either a linear ProfileToneCurve
  or a curved one. With the linear curve and no look, Camera Raw's ProPhoto output is
  its scene tone stage's output.
- **Photos at the scene stage**: `scripts/corpus/linear_profile.py` converts a RAW with
  Adobe DNG Converter and rewrites its embedded profile to a linear tone curve without
  a LookTable (keeping the camera's matrices, HueSatMap and baseline exposure), so a
  real photo can be read at the same boundary.
- **Final renders** (photo gates) compare Camera Raw's ProPhoto export, converted to
  sRGB by clipping (relative colorimetric, Bradford D50→D65), with RAWmakase's sRGB
  render of the settings Camera Raw embedded in its export.

For fitting the scene stage, samples Camera Raw clipped, or within 1% of the encoding
limits, are excluded and counted; final-render scores include them. Camera Raw
references are never re-blessed; RAWmakase snapshots and accepted-distance baselines
are re-blessed only per case with a reason.

## Survey (Camera Raw 18.7, Process Version 2012)

### Execution table

Measured with the probes above: each control rendered with a linear and with a curved
profile tone curve; "before the curve" means applying the curve to the linear render
predicts the curved render to the noise floor (encoded MAE 0.0003–0.003), "after"
that the control's curve measured on the linear probe predicts it when applied after
the profile curve. Look order: the same with a DCP LookTable, an XMP HSV look and an
XMP RGB-table look.

| Control | Stage | vs LookTable / HSV look | vs RGB-table look | Color handling |
|---|---|---|---|---|
| Exposure | S2 (scale), then S3's white point | before | before | RGBTone (white-point rolloff) |
| White point (default) | S3 | before | before | RGBTone |
| Whites | S3, with the white point | before | before | RGBTone (+), `L255` gain (−, SDR RAW) |
| Blacks | S3, after Whites (exact composition) | before | before | per channel (−, Auto ≤+25, rendered), `L255` gain (SDR RAW: Auto >+25, None >0) |
| Highlights, Shadows | S3 | before | before | luminance gain |
| Clarity | S3 | before | before | luminance gain |
| Dehaze | S3 | before | before | per channel (from/toward the airlight) |
| Post-crop vignette (Highlight Priority, SDR) | S3, after Exposure & Dehaze and before local tone, Whites, Blacks | before | before | uniform linear gain (darkening) or blend toward `2^(sensor_white + exposure)` (lightening); Highlights protection keys on `max(R, G, B) / 2^(exposure + camera_exposure)` |
| Post-crop vignette (Color Priority, SDR) | S4, after RAW Vibrance and before ProfileToneCurve | after LookTable / HSV look, before tone curve | before | uniform linear gain (darkening) or blend toward `1.0` (lightening); Highlights protection keys on `max(R, G, B)` |
| Post-crop vignette (Paint Overlay) | finish, after S5 | after | after | output-space linear blend |
| Texture | before the profile curve (full-resolution detail) | before | before | per channel |
| Contrast | S5, after the profile curve and looks | after | — | PV2012 C1-smooth secant (SDR), RGBTone (HDR) |

### What the default render does in S3

Camera Raw's default render is not the identity in S3. It maps a white point W* to
output 1, with a shoulder above about 0.25 (scene-linear), and leaves lower values
alone (identity when W* = 1), with the toe of its black point below about 0.02:

- W* is the sensor's white in scene units after Exposure, limited to twice the photo's
  maximum but not below 1. When the sensor's white is below 1 (negative Exposure), W*
  is that white, but not below 0.5. The sensor's white is the level at which a
  neutral's *last* channel clips, times 2^(baseline exposure + Exposure): with the
  first channel's clip the synthetic chart, whose white balance is not neutral, was
  0.02–0.04 too bright at +2 and +3 EV; with the last channel's, its gray ramp is within
  0.001 at Exposure 0 and −1.
- The photo's maximum is that of its brightest channel on a reduced copy (128 pixels
  on the long edge): on a 920-pixel probe a bright spot counts fully from about 8 pixels
  across and not at 2, and twice as large on a probe twice the size. A red highlight
  counts like a white one. Global `Highlights` moves this maximum (and therefore both
  `W*` and `white3.bin`'s top) to the post-`Highlights` 128-pixel maximum, capped at
  the sensor's white (`pipeline/tone.rs`, 2026-11-25): Camera Raw keys its highlight
  rolloff on the photo as global `Highlights` leaves it, not as it finds it (the
  highlight-side counterpart to `default_black` following post-`Shadows` `dark_key`).
  Masked `Highlights`, HDR masters and rendered files leave the global white point
  unchanged, and so does a converted negative, whose print has no default white point
  (below).
- The black point's toe does not follow the camera's baseline exposure. Engine 4 scaled
  it with the baseline (0.0015 × 2^(baseline + Exposure)), which crushed the deep
  shadows of files with a large baseline.
- The curve family is measured on neutral ramps at quarter stops of W*; above W* = 4
  it repeats in two-stop steps. Predicted from the table and this rule, 60 probes with
  different sensor whites, image maxima, sizes of bright areas and Exposure settings
  are within 0.00026 mean (0.0015 worst) encoded. For negative sensor whites
  (`sensor < 0`, `W* ∈ [−1, 0)`), `GlobalTone::new` interpolates bracketing quarter-stop
  `white.bin` rows geometrically at fixed `u = log2(x) − W*` (`y0^(1 − t) · y1^t`, for
  `Whites ≤ 0` and the `tail` curve) rather than linearly blending half-stop `white3.bin`
  rows at fixed `log`, keeping `y(2^W*) = 1` and exact identity in the linear region
  between grid points (cutting neutral-ramp 24-patch max encoded error at `sensor = −0.62`
  from `0.0749` to `0.0025` and `scene4/default` max error from `0.0157` to `0.0043`).
- Before applying the white curve or masked Whites in RGBTone, `scene_tone::rgb_tone`
  (and the GPU `scene_global`/`scene_mask` paths) clamps negative linear ProPhoto
  channels to `0` for both RAW and rendered files, matching Camera Raw 18.7 so a
  negative channel cannot lift the middle channel when `curve(0) == 0` (fixing both
  deep cool-magenta rendered patches and wide-gamut / Camera Calibration RAW patches).

Engine 4 clipped at 1 instead: a probe whose sensor white is at scene 4 rendered
scene 1.0 at 1.0, where Camera Raw renders 0.69.

A converted film negative renders as a print and gets neither the default white
point nor the default black (`scene_tone/print.rs`,
[negative conversion](negative-conversion.md#how-the-positive-renders)): the stage
runs as for a photo whose sensor white is 1 and whose profile's DefaultBlackRender is
None, so its default curve is the identity up to white. Before it one print curve
(`print::PrintCurve`, prepared on the CPU once per render; `GlobalTone`'s `print`, and
the GPU's `scene_global` reads its coefficients from `SCENE_PRINT`) takes scene black
to a paper black of 0.006 with a toe ending at 0.12, lifts a dim frame's upper tones
between middle grey and white, and with a shoulder from 0.8 brings the measured
maximum after Exposure to 1 and takes colours above white towards neutral white, keyed
on the brightest channel before the curve. The lift is keyed on the frame's measured
maximum at Exposure 0: none for a frame that reaches 0.85, otherwise a coefficient
that brings the maximum towards 0.85, capped at 6, and none when the maximum isn't
finite. Values from 0.12 to middle grey are left as they are. Whites, Blacks and the
masks' curves apply after it as on any photo, their level keys mapped through it, so
Blacks can still take the paper black to 0; the curve follows the maximum as
measured, not as global Highlights leaves it.

### Rendered files

A JPEG, PNG or TIFF is treated as Lightroom treats it: as Camera Raw's default rendering
of a scene. `develop::rendered` inverts that rendering — the S3 white curve at keys 0
(sensor white, maximum, Whites level and white point all 1; no black point) applied DNG
RGBTone fashion, followed by the S4 ACR3 default tone curve applied with Camera Raw's
PV2012 hue-ratio-preserving tone operator (`camera_profiles::pv2012_tone`) — once, when
`photo::open_source` opens an SDR rendered file. The resulting pseudo-scene renders
through the raw path with the Embedded profile, whose S4 tone curve uses
`CameraProfile::finish_rendered` (`pv2012_tone` on CPU and `P_RENDERED_TONE` in
`develop.wgsl`). HDR masters (`hdr.is_some()`, including HDR rendered files whose master
renders from `HdrLight` via `scene_from_light`) stay untouched.
`photo_measures` pins a rendered file's sensor white and maximum to 1, so at default
settings the render is the file (±1/255; finer in 16 bits) across every physical color
gamut (sRGB, Adobe RGB, Display P3, Rec.2020); extreme out-of-Rec.2020 ProPhoto corners
(brightest encoded channel ≥ 0.94 with darkest near 0) lie outside PV2012 ACR3's `[0, 1]³`
range and clamp identically to Camera Raw 18.7 (e.g. linear ProPhoto `[1, 0.2811, 0]`
renders as `[0.9991, 0.3077, 0.0374]`). S0 highlight recovery is skipped
(`quality::samples::recovered`): a rendered file's bright colors are its rendering, not
clipping.

Measured against Lightroom Classic 15.6 (Camera Raw 18.7) on synthetic charts (sRGB,
Display P3, 16-bit TIFF) and real colorful CC0 JPEGs: Exposure (−1 to +4 EV) matches
within about 1–2/255 on greys and saturated primaries alike (cutting synthetic chart
Exposure +2/+3 max ΔE00 from 9.28/13.32 to 0.93/1.27 in sRGB and 11.90/20.07 to
0.72/1.13 in Display P3, and real-photo saturated `C* > 40` Exposure +2/+3 mean ΔE00 by
31–35%); Whites, Blacks and their combinations within about 1–2/255 on greys; Contrast
with `basic_tone::RENDERED_PIVOT_OFFSET`. White balance is a matrix and a clip in S1
(`model::white_balance::rendered_white_balance`, see [color pipeline](color-pipeline.md)).
Saturation and Vibrance use rendered-file tables in `ColorMixer` (`rendered_sat_vib.bin`,
see [color mixer](color-mixer.md#rendered-files)).

For SDR rendered files (`is_rendered() && hdr_source.is_none()`; HDR rendered masters
stay on the RAW/HDR path), S3 scene tone applies rendered-specific adjustments to account
for the `F⁻¹`-inverted pseudo-scene (no sensor headroom above 1.0 and no `default_black`
toe):

- **Dehaze (`scene_tone/haze.rs`, `pipeline/tone.rs`, `gpu/develop.wgsl`):** estimates
  optical depth with a Fast Guided Filter on linear relative luminance
  `clamp(Y / Y_A, 0, 2)` (`r = 0.06 × long_edge`, `eps = 0.02`), storing `[mean_a, mean_b]`
  and reconstructing per-pixel depth against full-resolution `clamp(Y / Y_A, 0, 2)` so
  horizon and sky edges stay sharp and Exposure-invariant; uses `omega_rendered` (below
  RAW at +25: `0.26` vs. `0.27`, higher at +50/+75: `0.50`/`0.72` vs. `0.46`/`0.67`, same
  +100 endpoint `0.88`) and rational negative transmission `t = 1 / (1 + κ(|s|) · d)`
  with `neg_strength_rendered` and `Ycap`.
- **Clarity (`clarity_rule.rs`, `clarity.rs`, `local_tone.rs`):** positive Clarity applies a
  shift-invariant slope (`+0.06 × clamp(x − q90(base), −3.5, 1.0)`) to `G_flat` and
  `1.08×` detail gain to `G_pix` before monotone projection so rendered midtones and
  shadows do not over-lift; negative Clarity uses the shared post-`GlobalTone`
  linear-light Gaussian `sqrt(L255)` blend (`clarity.rs`), whose `L255^(1/4)` shadow
  taper already vanishes in deep shadows (`L < 0.005`) and whose SDR highlight protection
  (`smoothstep(0.953 → 0.400)`) protects highlights.
- **Shadows and Highlights (`local_tone_rule.rs`):** anchored to pre-Exposure file levels
  (`x_pre = x − exposure`), `Shadows +` tapers in deep shadows
  (`0.65 + 0.35 · smoothstep(−11, −7, x_pre)`) and `Highlights +` tapers near the 1.0
  ceiling (`1 − 0.20 · smoothstep(−2.5, 0, x_pre)`) before monotone projection; `Shadows −`
  and `Highlights −` stay unchanged.

Remaining known gaps on rendered files: Dehaze (reduced across positive and negative
amounts, though positive Dehaze still averages ~2.0–2.6 ΔE00 on held-out JPEGs), Clarity
(reduced, ~1.8 ΔE00 mean at +100 on held-out JPEGs), Highlights/Shadows on very dark or
bright files (reduced at `Shadows +` / `Highlights +` extremes), and bright-grey
highlight roll-off under strong cooling / cool-magenta Temp and Tint (e.g.
`Temp −50, Tint +50`, where Camera Raw rolls off boosted blue along an S3 white curve
near `W* ≈ 8` while its pseudo-scene rises above 1 near white; see
[color pipeline](color-pipeline.md)).

### Whites and Blacks

- **Whites** is a curve family over scene values. Positive Whites applies RGBTone and
  stretches toward the photo's own bright bulk level: a photo 4 stops below its
  sensor's white gets most of those stops back at +100 (a probe whose maximum is 0.25
  maps 0.0625 to white). Two probes with the same white point and maximum but
  different sensor whites differ too, so the table is measured over sensor white × the
  photo's maximum below it × Whites (`white3.bin`).
  On photos the level positive Whites stretches toward is not their maximum: a specular
  highlight at the sensor's white does not stop it. For each of 22 training photos the
  level that best reproduces Camera Raw's Whites +100 through the table is, within 0.1
  stops on average (median 0.06), twice the 99th percentile of the photo's luminance
  (capped at the sensor's white on rendered files, or `sensor.max(sensor.clamp(-1, 0) + 1)`
  on RAW files, below); its maximum misses by 1.0 stops on average, the 99.9th
  percentile by 0.6. For SDR positive Whites (`PhotoMeasures::whites_p99`, `whites_p01`),
  a 3×3 median on the measurement copy removes isolated point-source highlights (such as
  night streetlamps) before box-reduction to 128 px (`MAX_EDGE`); flat cells (where
  as-shot luminance range `hi - lo <= 1e-4 * max(mean, 1e-6)`, e.g. blown-out skies or
  uniform backgrounds, tested at as-shot white balance so Temp/Tint drags never flip a
  cell) are excluded from `whites_p99` (while `hdr_whites_quantiles` computes
  `hdr_whites_p99` and pre-median `hdr_whites_p01` after built-in lens vignetting
  and distortion crop, excluding flat/dark-noise cells `range <= (1e-4 * mean).max(1e-4)`),
  and `whites_p01` is taken over all 128 px cells. When the scene's dynamic
  range `dr = whites_p99 - whites_p01` is below 5 stops, Camera Raw lifts the stretch
  target by `0.2 * (5 - dr)` stops, capped at `sensor.max(sensor.clamp(-1, 0) + 1)` so
  high-stratum negative-Exposure scenes (`sensor <= 0`) do not over-stretch. In
  `GlobalTone::new`, positive Whites evaluates in `w_neg = sensor.clamp(-1, 0)`-normalized
  coordinates (`m_norm = (stretch - w_neg).min(sensor.max(1))`, composed through
  `white.bin(w_neg)` when `w_neg < 0`) and continues seamlessly beyond `below > 5` stops
  (`m_norm < -5`) by shifting the converged `below = 5` curve horizontally by
  `POS_WHITES_EXTRAP_ALPHA` per extra stop (`alpha = 1` at Whites +100, scale-invariant
  in `log2(x) - stretch`). Rendered files (`rendered = true`) keep their legacy
  `sensor_white` cap and 5-stop `white3.bin` clamp; the white point keeps the 128 px
  maximum. Negative SDR Whites on RAW files (both `DefaultBlackRender::Auto` and `None`)
  composes after the default white curve as a 129-sample uniform-linear `[0, 1]` LUT
  applied as a scalar gain on `L255 = 0.25 R + 0.50 G + 0.25 B` (preserving channel
  ratios and resolving the steep highlight shoulder near `y = 1`, uploaded to GPU as
  `P_SCENE_NEG_WHITES`); rendered files keep RGBTone negative Whites. An HDR render's
  positive Whites follows `hdr_whites_p99` and `hdr_whites_p01` (with the same 5-stop
  narrow-range lift) without the limit at the sensor's white ([HDR](hdr.md#what-the-master-renders)).
- **Blacks** composes after the white point and Whites exactly (encoded error 0.0000:
  Blacks maps their output). Negative Blacks maps the photo's darkest level to black
  when it lies above a fixed black point (about 0.016 scene); even a 4-pixel dark spot
  counts, so the minimum is measured at higher resolution than the maximum. Negative
  Blacks, the Auto `+0..+25` default-black fade, and rendered files work per channel;
  SDR RAW positive Blacks above `+25` with Auto default black (remapped `[+25, +100] ->
  [0, 1]`) and above `0` on `DefaultBlackRender::None` RAW profiles (`t = blacks`) apply
  `blacks_none.bin` as a scalar gain on `L255 = 0.25 R + 0.50 G + 0.25 B` (keeping gain
  `1.0` at `l >= 1.0` so SDR positive-Whites overshoot stays untouched).
- **The default black** follows the photo's dark scene level, including camera
  baseline exposure and the user's Exposure. Its key is the 0.1th percentile of
  the measurement copy's luminance before red-eye correction and spot removal.
  Global Shadows moves this key by its log-luminance gain: Camera Raw keys its default
  black on the photo's levels as Shadows leaves them, not as it finds them (with and
  without the profile's automatic black, the black's curve at Dehaze ±100 is a curve of
  the rendered image, not the default render's; 2026-11-16). Both positive and negative
  Shadows move it by the change in the 0.1th percentile of log luminance over the
  measurement copy's active crop (`q0.001(post) − q0.001(pre)`): on 228 training photos at
  Shadows −100, with the key left alone the tones four to eight stops under the top render
  0.3 to 0.6 stop too dark, with the median gain 0.2 to 0.5, and with the darkest levels'
  gain 0.04 to 0.14 (lighter tones within 0.02). Unifying positive Shadows to the same
  `q0.001` shift (2026-11-24, with the local-Laplacian `G_base + G_pix` rule refitted on
  targets extracted with that shift) also removes the systematic deep-shadow chroma
  under-saturation on warm/green hues at Shadows +100 (`orange` 0.97 → 0.99, `yellow`
  0.96 → 0.99, `green` 0.95 → 0.98 across 44 validation and stress photos). Highlights does
  not move the key: moving it by Highlights' gain on the darkest levels changed Highlights
  +100 on the training photos by 0.0002 (0.0118 against 0.0120 in the measure of
  [the global rule](#the-global-rule)).
  A mask's Shadows goes through Camera Raw's mask curve first (`masks::local::mask_tone`:
  a mask's ±50 is the global ±59). A mask selects the response at its combined Shadows
  value locally, from −100 to +100, interpolating prepared curves at steps of 0.1;
  pixels outside it keep the global response.
  Full-frame masked Shadows matched the global adjustment in Camera Raw probes
  with both Auto and None default-black rendering; Lightroom Classic 16's renders show
  a partial value matching the global slider at the mask curve's value
  ([record](records/hdr-stage1-results.md#mask-highlights)). Blacks retains its separate
  minimum-based key. On photos that key is almost always below `BLACK_KEYS`'s first
  row (−8 stops), so Blacks renders photos through that row; keying it on the 0.1th
  percentile changes nothing, and a key relative to the median gains under 0.1 ΔE00
  on the train photos ([parity gaps](records/parity-gaps.md), 2026-10-20).

  **Positive Blacks works on the scene value, not on the default render.** On neutral
  ramps with dark keys from −14 to −8, Camera Raw's Blacks +25 with the default black
  equals the render without one (DefaultBlackRender None) to six digits, and +100
  equals None's +100: the first 25 points remove the default black and the rest of
  the slider is None's Blacks from 0 to +100, at any dark key and white point
  (2026-11-12). `blacks_none.bin` holds None's curves (`scene-tone-tables.py
  render-blacks-none`, `blacks-none-table`), and `positive_blacks` reads them on the
  value without the default black from +25 up: within 0.011 EV RMS of Camera Raw on
  those ramps. Before, `blacks.bin` was read after the photo's own default black,
  though it was measured after the default black of a ramp whose key is −8, and photos
  with darker keys came out 0.3 to 1.0 EV too light two to four stops above their key
  (#474). Below +25 the default black fades out unevenly and by key (at +12.5, 0.90 of
  it is left at a key of −8 and 0.69 at −12); the output goes from the photo's default
  black alone to the value without it by the share of the way `blacks.bin`'s first
  row, measured at a key of −8, has gone at the same scene value (exact at that key,
  0.03 to 0.09 EV RMS at a key of −12), so a higher Blacks is never darker. Non-rendered
  RAW profiles with `DefaultBlackRender::None` (e.g. Adobe camera-matching and linear
  profiles) apply `blacks_none.bin` directly at `t = blacks` as an `L255` scalar gain
  for `blacks > 0`, matching Camera Raw 18.7 on both neutral ramps and saturated colors;
  rendered files (JPEG/PNG/TIFF, `rendered = true`) keep `blacks.bin` per channel as
  calibrated against Lightroom.

  Camera Raw 18.7 neutral ramps with the same scene values and different camera
  baselines produce the same dark outputs; raising Exposure moves the response.
  The earlier model subtracted sensor white from the key and used incomplete
  ramps measured at one baseline. Extending each row from its first nonzero
  sample also produced different low-end slopes for rows whose measured portions
  were actually the same curve.

  `default_black.bin` now contains paired DefaultBlackRender None → Auto transfers
  at absolute dark keys −14 to −7, every half stop. Above −7 the response is held
  at the measured saturated response. Samples are monotone; below a ramp's first
  measured input the generator continues its ratio, rather than storing missing
  samples as zero. These remain unmeasured tails, especially relevant to negative
  local adjustments that push pixels below the original scene minimum.

  The white tables already contain the black response of their calibration ramp,
  whose darkest patch is 14 stops below its maximum. The engine composes the
  inverse of that response with the photo's response before uploading the shared
  CPU/GPU correction table. Matching calibration and scene keys gives the identity;
  it does not apply black rendering twice. DefaultBlackRender None retains its
  separate white-curve path.

  Regenerate this family independently with `scene-tone-tables.py
  render-default-black DIR` and `scene-tone-tables.py default-black-table DIR`.
  The regression suite compares complete scene-stage renders across camera
  baselines and Exposure, and checks that correction curves preserve brightness
  order and the calibration identity. This corrects black rendering; it does not
  establish parity for the separate spatial Shadows operator.

### The global rule

Shadows and Highlights read a curve computed per photo from the photo's histogram of
base levels (`local_tone_rule.rs`; measured and fitted by
`scripts/corpus/scene-tone-rule.py`): positive Shadows and negative Highlights since
2026-10-27, negative Shadows and positive Highlights since 2026-11-17 (below). The
measurement: 1024-pixel
mosaics of flat square patches whose log levels form a chosen histogram, patch
positions permuted so level is uncorrelated with position, rendered with a linear
profile at Shadows +100 and Highlights −100. On them Camera Raw's gain is a function
of the patch's level given the histogram: eight arrangements of the same 16-level
staircase agree per level to 0.06 EV, with no dependence on a patch's neighbours. The
gain scales linearly with the slider (±50 is half of ±100 at every level), and the two
sliders together give about 0.9 of the sum of their gains.

What the rule looks like on filled histograms: Shadows lifts nothing within about 3
stops of the top, then about 0.5 EV per stop of depth, and the darkest half stop a
little less; Highlights is a hump over the top 3 to 4 stops, peaking half a stop
below the top, whose amplitude grows with the photo's range (top pull 0.5, 0.7, 0.9,
1.4 and 3.0 EV at ranges of 2, 4, 6, 8 and 10 stops). The shape of the histogram
matters beyond its keys: a gap under the brightest cluster adds about 0.5 EV of lift
per stop of gap to the cluster below it and pulls the bright cluster harder; a
dark-heavy histogram pulls its highlights more and lifts its darks less than a
bright-heavy one. No percentile-keyed table reproduces this: on the same mosaics the
previous tables missed by 0.2 to 0.7 EV root mean square, and by 1 to 3.6 EV on gapped
ones.

Deeper down, the Shadows lift keeps growing: on mosaics spanning 10.5 to 13.5 stops
it is 3.0 EV at 7 to 8 stops under the top, 3.7 at 9 to 10, 4.25 at 11 to 12 and
saturates near 4.3 EV at 12 stops and below (2026-10-28). How much a level is lifted
at a given depth still depends on the rest of the histogram, by 1 to 2 EV: with most
of the frame 9 to 12 stops down and the rest 2 to 5 stops down, Camera Raw lifts the
deep cluster 3 to 4.8 EV and the mid cluster only 0.1 to 0.3, where a filled
histogram lifts the same mid levels 0.9 to 1.4 EV. Highlights −100 pulls a patch
clipped in every channel, one clipped in green only and one just under white all
alike, −0.8 to −1.3 EV depending on the histogram: clipping as such does not hold
whites, so a clipped sky that renders darker than Camera Raw's is a reconstruction
difference ([parity gaps](records/parity-gaps.md#the-global-rule-2026-10-28)).

A perfectly flat maximum is a degenerate case for Camera Raw. Texture of 0.03 stop on
the brightest patch alone adds about 0.4 EV of Shadows lift to every dark patch and
removes the two-valued Highlights collapse; texture elsewhere, or a brighter spot,
does nothing. Flat charts and two-valued probes therefore never predicted photos; the
unclipped training mosaics (including `sky-00..05` with `a = 0.01`), synthetic scenes
and gap probes carry non-zero variation below ceiling so they do not collapse at a flat
3-channel maximum, and the rule's two texture inputs are clamped so it cannot
extrapolate on amplitude. Those unclipped mosaics, scenes and gap probes are also
written with realistic camera white-balance headroom (`AsShotNeutral = (0.5, 1.0, 0.7)`):
neutral `(1, 1, 1)` DNGs pull Camera Raw's `Highlights −100` `0.25–1.4 EV` deeper near
sensor white than real cameras (whose channel ratios saturate on the
`min(AsShotNeutral) ≤ 0.5` plateau), while `Shadows +100` is invariant. The dedicated clipped-patch mosaic families keep constant squares as designed (`clip-00..17`
at neutral `(1, 1, 1)` because its `all` (`1.3`), `green` (`[0.6, 1.3, 0.6]`) and `near`
(`0.95`) patches assume `sensor_white = 1.0` — `pks[0] >= WHITE` censors the `all` and
`green` top patches, while the 6 `near` mosaics stay uncensored around `0.95` and pull
`−0.99` to `−1.18 EV` rather than collapsing; `clipwb`, `clipwb2` and `partial` cover
clipped and near-white patches under non-neutral white balance).

The rule is an ensemble of four small networks (24 inputs, two hidden layers of 64,
two outputs; fitted from different seeds and averaged, since one fit's gain at a level
varies by 0.1 to 0.3 EV with the seed on real photos and the average lowers held-out
error in every depth band) from level-relative descriptors of the histogram: the
level's distance below the top (the maximum of the base) and above the bottom (0.1th
percentile), from the mean and five quantiles, the cumulative fraction at the level,
the range, the mass in eight bands of stops around the level, two global texture
measures, the fine and coarse texture of the pixels at the level itself, and the
fraction of the frame within one and within two stops of the top. The texture pair
is what a histogram cannot see: Camera Raw lifts a smooth dark region far less
than a rough one at the same depth (on dark regions under a fixed sky, 1.95 against
3.21 EV seven stops down and 2.71 against 4.11 ten stops down; broad shapes count as
texture too), and a rule without it over-lifted a dusk freeway's smooth sky and road
by 0.4 EV. The measure is the median absolute residual of a 2-pixel and a 12-pixel
box mean over the pixels within half a stop of the level, since an RMS is dominated by
the few edge pixels whose residual spans stops. The last pair tells the rule how
sparse the top is: the top is the maximum, so a clipped spot of a fraction of a
percent of the frame sets it, and on mosaics a square of 0.2 to 12% of the frame one
or two stops over the rest adds only 0.05 to 0.09 EV to Camera Raw's lift of the dark
patches, whether the square is unclipped, clipped in one channel or in all three
(2026-10-30). Without the pair every deep level of such a photo read as farther below
the top than Camera Raw lifts it, by up to 2 EV on a sunlit field under a clipped sky.
It is trained on 496 mosaics (random
histograms at fixed and random texture, histograms sampled from the training photos'
base levels, small bright and small dark minorities above or below a gap, a few tiny
bright spots in a dark field, deep ranges, bimodal deep-and-mid histograms, clipped
top patches, smooth skies of varying texture and extent over textured ground, dark
regions of varying texture under a fixed sky, colored patches of equal
luminance, and clipped squares and patches under a non-neutral white balance, so that
they reconstruct above the white as a photo's do) and on 283 training photos: the
221 of all three families' training sets and 62 more CC0 raw.pixls.us photos chosen
for small clipped spots, skies over deep ground, large bright areas and heavy clipping,
rendered with the linear profile, with targets counted down to 13 stops under white:
a first fit that stopped at 9 stops had never seen the deepest tones and lifted a
sunlit cabin's floor 2 EV where Camera Raw lifts it 3.7. The inputs come from the engine's own
measurement map of each probe and photo (`render --rule-dump`, the `taps` step): a
re-implementation of the map differed in its dark tail, since the engine averages
signed camera values before the matrix, and a rule fitted on the re-implementation
over-lifted bright-keyed photos by half a stop. Evaluated once per photo at 48 base
levels, it gives a `Curve` the per-pixel code, masks and the GPU read like the tables;
levels above the top or below the bottom hold the ends, and the output (level plus
gain) is projected onto nondecreasing values as the fitted tables are, so a clipped
plateau keeps no bright rim.

Camera Raw renders of linear-profile DNGs need `CameraProfile` set to the embedded
profile's name, or Camera Raw silently uses Adobe Color; with it, RAWmakase's scene
output equals Camera Raw's on real photos to 0.00 EV at default and at Exposure −3.

Scene gains against Camera Raw on the 221 training photos (per map pixel, EV root
mean square, median over photos): held out by photo the ensemble sits at 0.17 (Shadows
+100) and 0.12 (Highlights −100), where doing nothing is 0.78 and 0.41. Final renders
on the train sets against main before the rule, median ΔE00: Shadows +100 2.12 → 1.53
(7 of 14 photos better, 0 worse), +50 1.19 → 0.97, Highlights −100 1.53 → 1.27 (6
better, 0 worse), −50 1.12 → 1.01. The validation gate's figures are in [parity
gaps](records/parity-gaps.md#per-level-texture-and-the-ensemble-2026-10-28).

Measured and not in the rule: the pull and the lift are color-blind (at equal
luminance Camera Raw pulls neutral, blue, orange, green and cyan patches alike at
Highlights −100 and keeps their saturation), a sky's pull grows only mildly with its
cloud texture (0.3 EV from faint to strong, saturating) and strongly with how small
its share of the frame is (−2.4 EV at a quarter of the frame five stops over the
ground, −0.7 at two thirds), which the histogram already carries.

Not in the rule: Camera Raw's spatial regime. Textured bright squares smaller than
about 0.4% of the frame in a dark field are pulled by their size (an 8-pixel square
at 1024 −2 EV, 32 pixels −6 EV, 7 stops over the field), and the same pixels arranged
as scattered gaps or as a strip lift a dark scene differently (0.35 EV on the
scene-probe test). Textured dark squares in a bright field, by contrast, are lifted
by their level alone (depth 5: 1.8 to 2.4 EV from 16 to 512 pixels). The rule reads
such scenes through the histogram alone: the shadow-gap probe lifts 0.4 EV against
Camera Raw's 0.6.

**Negative Shadows and positive Highlights (2026-11-17).** Until then both rendered
from tables of the base level relative to a key (the photo's mean luminance for
Shadows, halfway between two percentiles for Highlights), and those were the two
settings where the engine followed Camera Raw's differences from photo to photo
least. On 108 training photos, the lift of the 32-pixel level by stops under the
photo's top (root mean square over photos of the engine's less Camera Raw's): at
Shadows −100 0.10, 0.15, 0.21, 0.29, 0.38 and 0.52 EV from the first to the sixth
stop, where Camera Raw's own lift varies by 0.09 to 0.69 from photo to photo; at
Highlights +100 0.34, 0.38, 0.31 and 0.27 in the top four stops against a spread of
0.55 to 0.44. Positive Shadows' and negative Highlights' rule left 0.05 to 0.27 and
0.23 to 0.10 against spreads of 0.09 to 0.59 and 1.39 to 0.59.

Camera Raw's Highlights +100 follows how dark the photo is: its lift of a photo's top
stop is 0.35 to 1.69 EV (10th to 90th percentile of 134 training photos) and
correlates −0.86 with the photo's median level; the bright areas of low-key photos (a
window in a dark room, a street at night) are lifted 1.3 to 3.3 EV where the table
lifted 0.5 to 1.9, and a daylight scene near white 0.1 where the table lifted 0.5.
A level's place in the histogram does not tell these apart, so the second ensemble
also reads the level and the photo's top, median and mean themselves
(`local_tone_rule_ext_data.rs`, 28 inputs; with the histogram's 24 alone the
held-out error at Highlights +100 was 0.130 EV against 0.112). It is fitted on 436 of
the mosaics above and 213 training photos at Shadows −100 and Highlights +100. Held out
by photo in four folds, its curve is 0.20 to 0.24 EV (Shadows −100) and 0.13 to 0.14 EV
(Highlights +100) from the target on the median photo, where the same fit gives 0.17
to 0.20 and 0.13 to 0.15 for the first ensemble's two settings.

The slider scales the curve linearly. On 243 training photos Camera Raw's lift in
stops at Shadows −50 is 0.49 to 0.50 of that at −100 at every level, and at Highlights
+50 0.50 of that at +100 from two stops under the photo's top down, rising to 0.56 in
the last half-stop.

The second ensemble's targets are not the gains read off Camera Raw's renders. The
stage applies the rule's gain and then its white curve, which is fitted per photo and
compresses everything near the photo's top (the default render above); Camera Raw's
renders show its gain after its own curve. Three rules follow, each found by a build
that failed without it ([the record](records/parity-gaps.md#negative-shadows-and-positive-highlights-by-the-global-rule-2026-11-17)):

- A target is the gain that gives Camera Raw's result through the engine's white curve
  of that photo, which the engine writes out with the measurement map
  (`render --rule-dump`), also above the photo's top: three quarters of the training
  photos top out under 0.9 of white, and Highlights +100 takes their bright areas above
  their own top. Predicting Camera Raw's Highlights +50 render from its default and
  +100 renders as this gain, linear in the slider, is off by 0.00 to 0.02 stop in the
  top two stops; as a gain on the output, by 0.02 to 0.04.
- A clipped result is a bound. At the black floor the gain was at most what the render
  shows. At white it was at least what takes the pixel's brightest channel to the level
  the engine renders white, and a quarter stop more, so that the fit's own scatter does
  not leave half of those pixels just under white. The brightest channel decides, not
  luminance: more than half of the pixels Camera Raw newly clips at Highlights +50 are
  colored highlights with a luminance under 0.97.
- Where the full slider clipped, a photo's render at half the slider gives twice its
  own gain.

The second ensemble reads a bottom that a few black pixels cannot set. The histogram's
bottom is the 0.1th percentile of the base levels, and a hole, a black object's core or
a black sensor border the render crops away puts it stops under everything else; the
rule then read every mid-tone as far above the bottom and darkened it. The four training
photos whose bottom sat more than four stops under their 10th percentile were the four
worst at Shadows −100, their mid-tones 0.3 to 0.9 stop too dark, while the eight between
three and four stops were as good as the rest. Its bottom is therefore held within 3.5
stops of the 10th percentile, and darker levels read as that bottom (`BOTTOM_GAP`; the
worst of the four, 0.0545 → 0.0221 at Shadows −100 and 0.0921 → 0.0519 at Highlights
+100; a validation photo of this kind, which the constant was not chosen on, 6.29 →
0.62 ΔE00 at Shadows −100 against the table's 2.21). The first ensemble reads the bottom it was
fitted with, and has the same weakness: that photo's darkest tones are 9 ΔE00 off at
Shadows +100.

On 228 training photos (the engine's change against Camera Raw's on the same default
render, root mean square of the difference of cube roots of linear values, where 0.01
is about 1.2 L\*; main → the rule, median and 90th percentile):

| Setting | Median | 90th percentile | Photos better / worse | Pixels at white: Camera Raw, main, the rule |
| --- | --- | --- | --- | --- |
| Shadows −100 | 0.0118 → 0.0068 | 0.0195 → 0.0107 | 202 / 11 | |
| Highlights +100 | 0.0159 → 0.0106 | 0.0376 → 0.0177 | 197 / 20 | 0.89%, 0.94%, 1.00% |
| Highlights +50 | 0.0083 → 0.0059 | 0.0184 → 0.0112 | 171 / 21 | 0.57%, 0.48%, 0.48% |

About half of the gain at negative Shadows is the default black's key (see the default
render above); its disagreement with Camera Raw on which pixels are black falls from
1.82 to 0.81 points per photo, and the lift's error four to eight stops under the top
from 0.37, 0.52 and 0.62 EV (RMS over photos) to 0.16, 0.25 and 0.30. At Highlights
+100 the lift's error in the photo's top stop falls from 0.29 to 0.10 EV and its mean
from −0.14 to 0.00; the disagreement on which pixels are white from 0.44 to 0.26 points
per photo (at +50 0.12 and 0.11).

On the validation sets (the median ΔE00 of each photo; median and mean over the three
main families' 29 Shadows and 32 Highlights photos): Shadows −100 0.78 → 0.54 and 1.04 →
0.66, −50 0.74 → 0.50 and 0.78 → 0.60, −25 0.57 → 0.50; Highlights +100 0.95 → 0.81 and
1.27 → 1.02, +50 0.75 → 0.67 and 0.89 → 0.79, +25 0.61 → 0.50. On the stress families'
24 photos the means fall alike (Shadows −100 0.84 → 0.70, Highlights +100 1.55 → 1.13,
+50 1.08 → 0.88) and two medians do not (Shadows −100 0.60 → 0.62, Highlights +50 0.78
→ 0.79). The gate's regression rule, which fails a stratum when any window of any photo
is 2 ΔE00 further from Camera Raw or a photo's clipping disagreement grows by half a
point, fails 42 of 432 setting and stratum pairs: at Highlights +100, 585 windows on 18
photos are that much worse and 3,132 on 32 photos that much better; at Shadows −100, 32
on 4 against 1,306 on 19. The band of L\* ≥ 90 goes from 3.02 to 2.18 at Highlights
+100 and from 2.13 to 2.05 at +50, but from 1.55 to 1.67 at +25; the band of L\* ≤ 10
from 0.93 to 0.67 at Shadows −100.

Still wrong after it: photos shot with an in-camera aspect crop, whose measurement copy
covers the whole sensor area where Camera Raw renders and measures the crop (of the 243
training photos, 15 have no linear profile to render with and 15 more do not align with
their renders, most of them for such a crop; none of the 30 is in the fit); a tail of daylight photos whose sky and mid-tones the rule lifts
less than Camera Raw does (20 of the 228 are worse than with the table at Highlights
+100); and the synthetic scenes the tables were fitted on, where the tables stay closer
at Highlights +50 (the error of the setting's effect on the three test scenes 0.023,
0.036 and 0.012 EV with the tables, 0.043, 0.077 and 0.019 with the rule; at Shadows
−50 0.019, 0.067 and 0.066 against 0.013, 0.014 and 0.075, the third scene further
with the rule). The synthetic chart's flat
patches are a degenerate case for both controls: its Highlights +100 is 7.0 ΔE00 from
Camera Raw's on average where the table's was 6.2 and its Highlights +60 4.9 where the
table's was 4.2, its Shadows −100 4.9 where the table's was 6.2 and its Shadows −60 3.0
where the table's was 3.7.

The earlier fitted tables (`local_tone_data.rs`, `shadow_context.rs`, the
regional level and the Highlights tail's fine mean) were removed once every
Shadows/Highlights render and mask used the global rule's curves.

**Shadows and Highlights together (2026-11-17).** Camera Raw's render of the two
sliders is not the product of their single gains, which is what the stage rendered until
then. On 60 training photos (scene values through a linear profile), the lift of the
32-pixel level at a combined setting less the sum of the two single-slider lifts, by
stops under the photo's top:

| Setting | 0–1 | 1–2 | 2–3 | 3–4 | 4–5 | 5–6 | 6–8 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Shadows +100, Highlights +100 | +0.25 | +0.36 | +0.43 | +0.45 | +0.47 | +0.48 | +0.47 |
| Shadows −100, Highlights −100 | −0.44 | −0.47 | −0.48 | −0.49 | −0.53 | −0.52 | −0.45 |
| Shadows +100, Highlights −100 | +0.23 | +0.13 | +0.04 | −0.03 | −0.10 | −0.16 | −0.21 |
| Shadows −100, Highlights +100 | −0.13 | −0.09 | −0.02 | +0.05 | +0.13 | +0.19 | +0.22 |

Moved the same way the two brighten or darken every level by nearly half a stop more
than their sum; moved opposite ways each does less at its own end. Exposure does not
enter (Exposure ±1 with either slider is the sum of the single renders below the top
stop), Whites with Highlights is the sum within 0.08 stop, and Blacks reads what
Shadows leaves, as the stage already applies it.

What fits Camera Raw's combined renders to 0.01–0.05 stop per photo is a blend: with
both sliders set, each one's curve gives up a fraction of its shape for a uniform gain
at the curve's extreme,

`gain(level) = s · ((1 − fs) · S(level) + fs · S_ext) + h · ((1 − fh) · H(level) + fh · H_ext)`,

with `S` and `H` the photo's unit curves of the sliders' signs (the global rule's) and
`S_ext`, `H_ext` their gains at the 1st and the 99th percentile of the photo's base
levels: the level its pixels reach, not the end of the curve's table, which runs a stop
past them (a build that read the table's end overshot by half a stop). Each slider
then protects the other end of the tonal range less than it does alone
(`local_tone_rule::Pair`). Two other readings were tried on the same renders and
rejected: one slider's curve read at the level the other leaves, and one slider's rule
reading the photo as the other left it; each helps one sign combination and worsens
others ([the record](records/parity-gaps.md#shadows-and-highlights-together-are-not-the-sum-of-each-alone-2026-11-17)).

The fractions do not depend on the sliders' size, only on their ratio and signs. At
half of both sliders they are what they are at ±100, and a slider's fraction grows with
the other slider up to equal amounts and stays there beyond, with no jump at zero (16
training photos, one slider at +100 and the other at a tenth, a quarter and a half of
it; median fraction as a share of that at equal sliders): 0.00–0.03, 0.08–0.11 and 0.31
for two sliders of one sign, and 0.17–0.20, 0.42–0.50 and 0.75–0.83 for opposite signs.
The stage ramps a fraction in as the ratio's power 1.7 for one sign and as
1 − e^(−2.4 × ratio), scaled to reach 1 at equal sliders, for opposite signs
(`local_tone_rule::ramp`).

The fractions at equal sliders differ by photo (Highlights' between 0.15 and 0.5 on
half of the photos) and by the sliders' signs, and a photo's own agree from one sign
combination to another (correlation 0.5 to 0.99). Since 2026-11-24 `Pair` also predicts
a uniform log2 shift `c0` (scaled by `min(|s|, |h|) · ramp(min/max, same)` and clamped to
`±1.5 EV`) alongside the two blend fractions, from 14 photo inputs: the six curve
descriptors above (reach, extreme magnitude and reciprocal extreme for both sliders) plus
eight histogram brightness descriptors (`top`, `q50`, `mean`, `bot`, `top − q50`,
`q50 − bot`, `q90 − q10`, `lin_mean − mean`), z-scored and clamped to `±4σ`
(`local_tone_rule_pair_data.rs`, fitted by `scene-tone-rule.py pair`). Each sign
combination is fitted to Camera Raw's own pair interaction `I = gp − gs − gh` (rather than
the single-curve-polluted residual `−E`) with each pair's own `dark_key` shift undone, over
per-pair unclipped pixels of 212 training photos. In `pipeline/tone.rs`, `default_black`'s
dark-key shift divides out the Highlights-only gain,
`log2(gain([s, h, 0]) / gain([0, h, 0]))`, so it stays bit-identical for single sliders,
continuous at `s → 0`, and captures the full pair interaction when both sliders are set.
Held-out five-fold CV gain error (EV RMS over pixels, median (mean) over 212 photos;
plain sum → 14-feature `Pair` fitted on `I`): `S+100/H+100` `0.324 (0.432) → 0.155 (0.212)`
(`187/14` closer/further by 0.02 EV), `S−100/H−100` `0.325 (0.439) → 0.169 (0.230)`
(`171/23`), `S+100/H−100` `0.160 (0.191) → 0.143 (0.174)` (`84/29`), `S−100/H+100`
`0.179 (0.210) → 0.152 (0.183)` (`110/26`).

On the four `pairs-validation` sets (33 photos) and six `mixed-validation` sets (56 photos)
against the 2026-11-24 Laplacian build (`v6.1-metric2`, pooled median / mean ΔE00):
`shadows-100+highlights-100` `1.25/1.17 → 0.86/1.05` (`18/5` better/worse),
`shadows+100+highlights+100` `2.76/3.20 → 2.62/3.07` (`21/11`),
`shadows+60+highlights-60+whites+30+blacks-30` `1.16/1.48 → 1.09/1.48`,
`shadows+100+highlights-100` `1.42/1.85 → 1.39/1.81` (`14/10`),
`shadows-100+highlights+100` `0.98/1.11 → 0.95/1.11` (`8/5`),
`shadows+80+highlights-30` `1.26/1.65 → 1.24/1.65` (`9/7`), and
`shadows+50+highlights-50` `0.71/1.03 → 0.70/1.02` (`8/1`, all six `mixed-validation` sets
passing). Single-slider renders and `mask-exposure+shadows` (`0.68/1.02`, `0/0`) stay
bit-identical. Masks carry the same blend and shift on both CPU and GPU (`P_PAIR: 16`). An
HDR master keeps the sum of the two curves, which is what its renders were judged with.

**Local Laplacian base and additive pixel-contrast curve `G_pix(l)` (2026-11-24).**
Replacing the guided-filter base with a local Laplacian base level (`local_tone.rs`,
`LAPLACIAN_SIGMA = 1.5`) and decomposing all four Shadows/Highlights directions into an
additive pair `G_base(base(x, y)) + G_pix(l(x, y))` removes the detail flattening of a
base-only gain without introducing edge halos. At render resolution, Shadows and
Highlights upsample the 512 px local Laplacian map via per-corner 3×3 local linear
guided upsampling (`UPSAMPLE_RADIUS = 1`, `UPSAMPLE_EPSILON = 0.05`, clamping `lap`'s
linear slope `a` to `[0, 1]` and using the self-guided slope `a_g = var / (var + ε)` for
`g_hat` in the per-corner `LAPLACIAN_SIGMA` remapping before spatial bilinear blending)
so multi-stop silhouettes do not bleed a map-cell halo into smooth backgrounds while
soft bokeh transitions keep `∂base/∂l` near the bilinear remap's bound and free of
solarization bands, whereas positive Clarity
keeps the bilinear-remapped full-depth base (`LocalToneMap::clarity_base`) it was fitted
on. Both ensembles take the same 32 features (the 28 histogram/texture descriptors plus
`[top, q50, mean, x]`), trained as 4-member dual-head MLPs (`H = 64`, `local_tone_rule_data.rs` and `local_tone_rule_ext_data.rs`,
fitted by `scripts/corpus/scene-tone-rule.py`); `G_pix(l)` spans `[bot, top]` and holds
flat outside, projected together with `G_base` so both `l + G_pix(l)` and
`l + G_base(l) + G_pix(l)` stay nondecreasing. `Pair` (`local_tone_rule_pair_data.rs`) is
refitted with `G_pix(l)` included, and `RuleStats` tallies only the active default crop
(`active_crop_rect`) on cropped sensors while `measurement_source` clamps optical-black
default-crop margins and dark built-in barrel-distortion corners. Across all 23 affected
validation sets (all six Camera Raw 18.7 families plus Sony A7R VI, against
`main-6ef32ab87-metric2`, pooled medians): Shadows +100 `1.74 → 1.19`, Adobe Color
Shadows +100 `1.36 → 0.95`, Shadows +50 `0.88 → 0.81`, Shadows −100 `0.54 → 0.51`,
Highlights +100 `0.86 → 0.68`, Highlights +50 `0.70 → 0.58`, Highlights −100 `0.72 → 0.64`,
Highlights −50 `0.58 → 0.52`, Shadows +100 / Highlights +100 `3.73 → 2.76`, Shadows +100 /
Highlights −100 `1.82 → 1.42`, Shadows +50 / Highlights −50 `0.84 → 0.70`, and masked
Exposure + Shadows `0.76 → 0.68` (22,349 regional windows >2 ΔE00 better vs 5,229 worse,
4.3×). On the synthetic chart, `shadows+100` improves `3.63 → 1.51`, `shadows+60`
`1.96 → 0.94`, and `highlights-100` `10.85 → 7.17`; only `amount-look-150` (mean
`1.29 → 1.24`, p95 `3.25 → 3.60`), `amount-look-200` (mean `1.51 → 1.58`, p95
`4.07 → 5.34`), `scene1/H-100` (mae `0.0092 → 0.0072`, effect `0.056 → 0.038 EV`,
`max 0.0551 → 0.0799`), and `scene3/S-50` (`mae 0.0013 → 0.0019`) update their
accepted-distance baselines, alongside the 17 Shadows/Highlights engine snapshots on
`synthetic-d65`. Remaining gaps outside S3 tone mapping: 7–10% lower chroma in
sensor-clipped bright highlights recovered under Highlights −100 (S0 highlight
reconstruction; unclipped highlights sit at 0.99–1.00 across all six hue bands) and
extreme night/specular-light outliers under same-sign `Pair` (`Shadows +100 / Highlights +100`).

### Local operators

Shadows, Highlights and Clarity are luminance gains from a smooth, edge-aware base
level: on photo-like synthetic scenes their gain is flat within regions whatever their
texture, and stops at edges. Their strength follows the photo: a dark square is lifted
+0.9 EV by Shadows +100 in a mid-gray scene and +1.6 EV in a bright one, and dark areas
of a dark scene are hardly lifted; Highlights −100 pulls the brightest area of a dark
scene down by up to 5.8 EV. With an ideal key per scene, one gain curve of the base
level relative to it explains Shadows +100 to 0.056 EV and Highlights −100 to 0.050 EV
on 40 scenes; keys predicted from the photo's percentiles (Shadows: 0.25·p99.9 +
0.75·p99, Highlights: halfway between p75 and p1 of log luminance) leave 0.17 and 0.11
in cross-validation, against 0.42 and 0.29 for doing nothing. A second dimension (the
pixel against its base) did not help in cross-validation.

On photos the synthetic Shadows tables did not carry over as well as Highlights'. On
22 training photos (cross-validated by photo, luminance gain in EV), Shadows' tables
fitted on the photos themselves against the photo's mean luminance (log2 of the mean
of the map's luminance) leave 0.12 at +100 and −100, against 0.25 and 0.24 for the
synthetic tables and 0.43 and 0.34 for doing nothing; the 90th percentile key does as
well. Highlights' synthetic tables match the photos' luminance gain (0.09–0.10 EV at
±100), but positive Highlights renders closer to Camera Raw with tables fitted on the
photos: rendered with tables fitted on the other half of the photos (two folds, 22
photos), median ΔE00 at +100 is 1.80 against 1.91 for the synthetic tables, at +50 1.57
against 1.69. At −100 the photo tables gain nothing (1.63 against 1.64), so negative
Highlights keeps the synthetic tables. The photo tables are measured through the
engine's own global curves, so they were refitted once the default black (below) was
added: the earlier taps lacked it and the fit had taken Camera Raw's black for Shadows'
gain (median ΔE00 on the training photos, Shadows +100 1.55 → 1.53 and +50 1.16 → 1.11,
Highlights unchanged within 0.02); the cross-validated figures above are from the earlier
taps.

**Brightness ordering of measured tables.** The fits' smoothness penalty does not
prevent a decreasing output curve, especially where the clipped-reference exclusion
leaves few samples. The original Highlights −100 tail had output slopes down to
−2.28 (log luminance out per log luminance in), turning bright centres darker than
edges. Smaller violations occurred at Highlights −50, Shadows −100, positive
Shadows' regional +100 row and Dehaze −100.

`Family::monotone` projects each row's **input + log gain** onto nondecreasing
values with pooled adjacent violators. This is the least-squares correction in
output log luminance; it leaves unaffected bins unchanged and permits flat
compression, rather than inventing a minimum contrast. It runs at compile time on
the shared data, so slider interpolation, masks, CPU rendering and GPU uploads
read the same corrected rows. Generated tables retain this projection. It constrains
each scalar response, not spatial ordering between pixels with different local
bases, nor every composition of controls. Clarity's spatial contrast is not such
a scalar response. The existing scene-probe baselines are not changed.

The engine snapshot for `synthetic-d65 / highlights-100` is updated for this
intentional correction: the offending bright neutral patches become darker
(largest change ΔE00 3.51; chart mean 0.058). Only that engine snapshot case is
updated; Camera Raw references and parity-distance baselines remain unchanged.

The clipped-spot references also show that Camera Raw has a modest spatial edge
lift of its own. Passing the ordering and rim tests does not establish an exact
match for highlight brightness in every scene; isolated highlights in very dark
scenes remain an approximation. Cloud contrast at Exposure 0 can also remain
flatter than Camera Raw after the ordering and partially clipped recovery fixes.
These regressions protect against solarization, not all differences in highlight
recovery or the strength of Shadows in dark scenes.

**Positive Highlights' bright end.** The photo tables have few samples far above the
key: in a dark photo with a bright object, the region 5–7 stops above the key, the
+100 table lifted 1.09 EV at +5, 0.50 at +6 and 1.03 at +7, a fitting artefact. Positive
Highlights now takes each bin from the photo table weighted by its photo samples
(count / (count + 20,000), smoothed over five bins) and from the synthetic scenes' table
for the rest, which carries the lift on smoothly (+100: 1.43, 1.56, 1.94 EV at +5, +6, +7)
and is the photo table below +4. Training photos render as before (median ΔE00 at +100
1.37, at +50 1.12 against 1.13); on validation Highlights +100 now passes on mid photos.

Still open on low-key photos: a dark photo's bright object a couple of stops above the key
(the moon in a night sky, 2.2 stops above it) is lifted about 1.6 EV by Camera Raw at
Highlights +100, as bright spots two stops above a dark surround are on the probes, and
0.35 by the table, which on the training photos only meets such levels near white. A
second table of the base level itself (headroom to white) helps in cross-validation
(Highlights +100 typical error 0.061 → 0.041 EV) but predicts 0.36 for the moon: the
training photos have no such scene. Highlights −100 on bright photos is short of the
rule's material improvement (1.53 against engine 4's 1.67). A median key for Highlights
fitted the photos' scene gain better in cross-validation at every position but rendered
the training photos worse (+100 1.37 → 1.44, −100 1.30 → 1.41), so the key is unchanged.
Since 2026-11-17 positive Highlights follows the global rule, which reads the base level
itself; these tables are what a map without the rule evaluates.

**Negative Highlights past the table.** The table spans base levels up to 7 stops over
the key, and past it each row used to hold its last column, so Highlights −100 stopped at
about −3.5 EV. On synthetic probes (a flat object 2–10 stops over a flat background,
clipped or just under the clip: clipping makes no difference) Camera Raw keeps pulling:
−6.6, −7.9, −9.1 and −10.2 EV at 7, 8, 9 and 10 stops, about 1.2 EV more per stop, and
at −50 and −25 about 0.5 and 0.25 more per stop. Past 7 stops the −100 row now continues
with the slope of its last 7 columns (`Family::tail`, −0.95 EV per stop over the key
after `monotone`, whose steps are never steeper than −1, so the output stays
nondecreasing); the other rows hold their last column, and positions between −100
and −50 take their share of the tail. On the six
highlights validation sets (56 photos) this left −50 and −25 unchanged and improved −100
in the photos with such areas, most in low-key photos with blown lights (the worst region
of three photos 17–18 ΔE00 better, the worst regional loss 0.8). Extending −50 and −25
with their own slopes, even scaled to Camera Raw's ratios, made regions of two photos up
to 2.4 ΔE00 worse, so they hold. The probes' pull at 2–6 stops is about twice the
table's, which is fitted on photos, where it is right; flat probes are not photos there.

The tail reads a finer level than the table. Camera Raw's pull depends on the object's
size, which the first probes (one 12% object) did not show: on a 7-stop block in a dark
1024-pixel frame, −100 pulls a 4-pixel square −1.1 EV, 8–32 pixels −2.8 and 64 pixels
and up −6.4. In one photo (a window with blinds in a dark kitchen) Camera Raw also left
the bright slats nearly untouched: its mask of reference pixels at L* ≥ 90 averaged
L* 92 where the main branch rendered 60 and the first tail 53, flattening the slats to
one grey (that mask's ΔE00 went from 23.1 to 29.5). A guided base follows contrasty fine
structure pixel by pixel, so a steep tail turns its detail into a plateau. Under the
earlier guided-base tables (since removed in favor of the global rule over the local
Laplacian base), the tail read the base capped at 0.5 stops over the mean of log
luminance in a 5 × 5 window of the map, taken as the largest such mean within the same
reach (`TAIL_RADIUS`, `TAIL_MARGIN`; the former `LOCAL_FINE` grid on the GPU): unchanged
on a block or a lamp, lower on stripes and specks. Without the largest-mean step the block's first two map
pixels, whose window includes the dark frame, were pulled up to 3 stops less than its
inside, a bright rim. A larger window (9 × 9 and up), or no
margin, gave back some of the gain of the lamp and ceiling-light photos. This follows
Camera Raw's size dependence only where it mattered in the photos: squares of 4 and
16 pixels are pulled −0.3 and −2.3 EV against Camera Raw's −1.1 and −2.9, and a large
block −3.6 against −6.4.

**Positive Shadows: the two-scale lift (historical, superseded by the global rule).** On the training photos Shadows +100 left the
darkest display tones (L* below 15) 5–7 L* too light, almost all of it from small dark
areas (0.2–3.5% of the frame) inside brighter surroundings, which Camera Raw lifts less
than large dark areas at the same base level. A second level fixed most of it under the
fitted-table engine: the
*regional level* K, a bilateral blur of the map's log luminance much wider than the base
(σ 25% of the long edge, range σ 4 stops; `clarity.rs`'s bilateral grid at one scale).
Positive Shadows' gain was a table of the base level less K plus a table of K less the
Shadows key (the former `SHADOWS_DETAIL`, `SHADOWS_REGION`), fitted together by least squares on the
training photos at the renders' size (1024 pixels), with the region table held at 0 at
the key (a constant could otherwise move between the tables). K was read from the map like
the base level, so region and preview size did not change it. Negative Shadows kept the
base-level table (an earlier two-scale fit made Shadows −100 worse on validation, bands
20–40 L* about 3.5 too light on bright photos) until it took the global rule's curve on
2026-11-17. Masks read the same three tables at their own
slider value before the global rule replaced them.

Chosen on the training photos alone (cross-validated by photo, 2 and 4 folds, EV of scene
gain): at Shadows +100 the error falls from 0.248 to 0.163 and in the deep shadows (base
4 stops below the key) from 1.06 to 0.39, at +50 from 0.123 to 0.082, and Shadows +50
with Highlights −50 from 0.161 to 0.117. A plain Gaussian regional level does most of it
(+100 0.185, +50 0.094); narrower edge-aware ones (σ 8–15%, range 2) less in the deep
shadows. The validation gate was also used during development (seven runs of earlier
fits and settings; of σ 25, 35 and 50% at range 4 it preferred 25%, 37, 38 and 40 failing
setting/stratum pairs against 40 before). With these tables Shadows +100 passes in all
three strata: its darkest band goes from 5.8 to 2.2 L* too light on mid photos and
6.3 → 0.5 (10–20 L*) on bright ones, with Adobe Color 4.8 → 1.7 and 9.1 → 1.8; per photo,
the band 0–10 L* of photos whose darkest tones are under 3% of the frame goes from 2.2–14.1
to −0.2–6.1 L*. Still failing: Shadows +100 with Adobe Color on bright photos
(median 1.56 against the rule's 1.53) and Shadows +50 with Highlights −50 on one mid photo
(Sony A6100: 0.94 with engine 4, 2.38 here, as before this change; each slider alone is
within 1.3), where Camera Raw's Highlights darkens bright areas less when Shadows is raised
than the sum of the two gains does.

**Sparse highlights in dark scenes (historical, superseded by the global rule).** The mean-only Shadows key under-lifted
large dark areas when small bright gaps were scattered through the image. The same
input histogram arranged as a bright strip needs a different correction in Camera
Raw. Under the fitted-table engine, positive Shadows added a calibrated scene-context
offset to its regional key (`shadow_context.rs`); negative Shadows and Highlights kept
their keys. Ten log-luminance percentiles
and luminance/texture distributions at four spatial scales distinguished these cases.
All statistics were relative to mean luminance, so increasing Exposure did not
activate the correction. The existing measurement copy defined the spatial scale;
CPU, GPU and masks shared the corrected key.

The calibration contained 137 anonymous contexts (22 photos, 115 synthetic scenes),
originally stored in `data/shadow-context.json` and generated by
`scripts/corpus/shadow-context.py` (both removed along with `shadow_context.rs` once the
global rule replaced the fitted tables). The minimum included a weak 0.002·offset² penalty. Smooth
inverse-distance weighting, with bandwidth set by the third neighbour, interpolated
these bounded offsets without switching abruptly between reference scenes.

The reported tree photo is explicitly a calibration case. Independent checks include
other photos and procedurally generated texture/spatial arrangements. The descriptor and interpolation were selected with grouped cross-validation
on the original 21 usable photo maps and synthetic seeds; the separate texture
probes were withheld. Calibration errors are approximations, not a claim to
reproduce Adobe's proprietary algorithm.
Regression tests compare actual rendered lift with fixed Camera Raw measurements,
including Exposure −2/0/+2, default black Auto/None, and identical pixels arranged
as scattered gaps versus a strip. Camera Raw references are not regenerated to
accommodate the engine.
The engine snapshots for ten positive-Shadows chart cases are refreshed. Against
unchanged Camera Raw chart references, Shadows +100 mean ΔE00 improves 6.64 → 5.21,
+60 improves 4.11 → 3.18, and the look at Amount 100 improves 1.58 → 1.13. One mixed
case is worse: warm white balance, Contrast +25, Highlights −40 and Shadows +30
moves from mean/p95 1.35/3.33 to 1.56/4.15. Only that case's accepted-distance entry
is updated; the general tolerances stay unchanged. Combined-control parity remains
an approximation; this tradeoff must not be described as universal parity.

What did not work, on the same photos:

- *A second table dimension for the pixel against its base* (Camera Raw does lift
  darker-than-their-base pixels less; cross-validation 0.66 → 0.52 EV in the deep shadows,
  display 6.6 → 5.0 L*), pixels below 2^-10 in the fit, smoother bases (guided ε 0.03–8,
  radius 1.6–6%), the default black before the gain, and a key from the brightest levels
  (0.25·p99.9 + 0.75·p99) for the regional table (cross-validated error doubled).
- *A full-resolution fast local Laplacian filter* (Paris, Hasinoff, Kautz 2011; Aubry et
  al. 2014) on log2 luminance with the Shadows curve fitted through it (the output is
  linear in the curve), with the curve's value at the reference level inside a detail
  threshold of 1–3 stops and edges following the curve, with and without a fitted detail
  slope per level. It reproduces the small dark areas (darkest band about 0 L* on those
  photos at a 2-stop threshold) but is blotchy: within the threshold, neighbouring regions
  share one gain where Camera Raw lifts them separately, and the median ΔE00 at Shadows
  +100 rose from 1.53 to 1.98 (1.64 with the detail slope). Its scale behaviour is also
  the reverse of Camera Raw's on synthetic probes (below). It follows the published
  method, not Adobe's code or patents, and is not in the engine.

**Probes.** Single squares 4 stops below a flat 0.18 surround, Shadows +100, rendered at
1024 and 4096 pixels: perfectly flat squares of 8–32 pixels (at 1024) are lifted 2.2 EV,
64 pixels 0.95, 128–256 pixels 0.3–0.5, with no halo and the same gain over the whole
square; the size counts relative to the image (4096-pixel renders match at four times
the pixels), and squares below about 6 pixels are not lifted at any size. The same dark
area scattered as 16-pixel spots is lifted 1.7–1.9 EV, so the dependence is spatial, not
on the histogram. With texture (±0.3 EV noise or ±0.5 EV blobs on everything) a 256-pixel
square is lifted 2.4–2.5 EV: the weak lift of large regions holds only for perfectly flat
areas, and is why the synthetic chart's flat patches stay far from Camera Raw at
Shadows ±60 and ±100 (mean ΔE00 4–7). On bright spots in a dark surround, Highlights ±100
is size-independent from about 8 pixels. Clarity's weights keep the percentile key they
were fitted with.

### Dehaze

Both positive and negative Dehaze use a single dark-channel atmospheric haze model
(`scene_tone/haze.rs`, GPU port in `gpu/develop.wgsl`), applied in scene-linear
ProPhoto RGB in S3 before `GlobalTone` (`white_curve` and `default_black`). On 99
linear-profile Camera Raw 18.7 training photos, the implied optical depths of Dehaze
+100 and Dehaze −100 correlate 0.996 (median), and both signs mix linearly with the
same chromatic airlight `A`.

The haze is measured once per photo on its measurement copy (512 pixels on the long
edge) at Exposure 0, the first time a render has non-zero Dehaze globally or in an
active mask (`needs_haze`), and kept in the stage cache alongside the photo's measures:

1. **Airlight `A`**: the dark channel `min_c` over a `(2r + 1)²` window with
   `r = max(1, round(0.005 × long_edge))` (3 px at 512) is ranked in camera
   white-balanced space (`ranked`, clamped at `camera.clip` and multiplied by `r.wb`,
   where saturated lights retain more of their weakest channel than in ProPhoto). `A`
   is the per-channel median of the haziest 0.17% of pixels (`HAZIEST_PER_TEN_THOUSAND
   = 17`) in scene-linear ProPhoto, with unit-luminance channels pulled toward neutral
   if outside `[0.1, 4.0]` while preserving luminance (`clamp_airlight`).
2. **Optical-depth density `density`**: the same `(2r + 1)²` window minimum of
   `min_c(I_c / A_c)`, smoothed by a Durand–Dorsey joint bilateral filter
   (`sigma_s = 0.047 × long_edge`, `sigma_r = 2.0` stops) guided by unblurred
   `log2(Y / Y_A)` clamped to `[-10.0, 2.0]` stops, then clamped to `[0, 1]`. Using
   `log2(Y / Y_A)` instead of a narrow guided filter or cube-root guide stays
   scale-invariant across deep shadow/sky boundaries and removes the bright silhouette
   halos of #600.
3. **Dark luminance floor**: both signs multiply `density` by
   `smoothstep(0.0005, 0.003, Y)` (`dark_weight`), matching Camera Raw's dark turn-on
   near 2⁻¹⁰ while remaining exact under Exposure scaling for `Y ≥ 0.003`.
4. **Positive Dehaze (`s > 0`)**: `J = (p − g·A) / t + g·A` with
   `d = min(density, min_c(p_c / (g·A_c))) · dark_weight(Y)` and
   `t = max(1 − ω(s)·d, 0.28)`. Capping `d` by the pixel's own relative dark channel
   prevents sub-cell bilinear interpolation across sharp full-resolution edges from
   driving dark pixels below zero (#600) and prevents sky density from bleeding onto
   saturated foliage. `ω` is piecewise linear through `(0, 0)`, `(0.2, 0.23)`,
   `(0.5, 0.46)` and `(1.0, 0.88)` (continuing the last segment for HDR masks past
   +100 via `omega_hdr`). No channel falls below `0.5` of `p` scaled by the
   luminance ratio (`CHANNEL_FLOOR = 0.5`).
5. **Negative Dehaze (`s < 0`)**: on RAW and HDR files, follows Camera Raw 19.0.1's
   exact geometric slider interpolation `I = p · (I_100 / p)^|s|` (with
   `I_100 = t_100·p + (1 − t_100)·(g·A)` and `t_100 = (1 − 0.86·d)^4.7`), where
   `d_local = min(density, Y / Y_{g·A}) · dark_weight(Y)` and
   `d = min(d_local + veil_floor · smoothstep(0.25, 0.10, d_local), 1.0)` with
   Exposure-invariant `veil_floor = 0.0295 · mean(Y_0 / sensor_white)` measured once on
   the Exposure-0 measurement copy. Capping `d_local` at `Y / Y_{g·A}` keeps dark edges
   and silhouettes from picking up bright-neighbour fog, while the tapered `veil_floor`
   scales with scene exposure rather than specular airlight `A`, lifting dark shadows
   cleanly without regressing night scenes. A mask's negative Dehaze on RAW/HDR files
   scales by `1.25×` and adds to global Dehaze clamped at `−1.0`
   (`SceneTone::apply_dehaze`). SDR rendered files keep `t = 1 / (1 + κ(|s|) · d)`
   without `1.25×` mask scaling.

The gain `g` combines `2^Exposure`, mask Exposure, and the Shadows/Highlights/Clarity
gain already applied to `p`, preventing negative Highlights from turning a sky black
when combined with positive Dehaze (#600).

On the 12 Dehaze-affected validation sets (all six Camera Raw 18.7 families: 53
`dehaze-validation` photos and 56 `mixed-validation` photos, against
`sh-laplacian-c57b4d1fb-metric2`, pooled medians): `dehaze-100` 6.83 → 1.29 (main 3
families 5.87 → 0.95, stress 7.51 → 1.98), `dehaze-50` 3.39 → 1.32, `dehaze-25`
1.58 → 0.89, `dehaze+25` 1.27 → 0.83, `dehaze+50` 1.65 → 1.21, `dehaze+100`
2.38 → 1.93, `color-dehaze+40` 1.46 → 1.05, and `dehaze+40+clarity+40` 1.93 → 1.73
(54,690 regional windows >2 ΔE00 better vs. 3,118 worse, 17.5×; all non-Dehaze
settings unchanged). On the one-shot `dehaze-holdout` sets (all six families, 52
scored photos with `holdout-excluded.txt`, against `main-6ef32ab87`, pooled medians):
`dehaze-100` 5.62 → 1.47 (main 3 families 5.22 → 0.64, 22/0; stress 6.49 → 2.34,
28/2), `dehaze-50` 2.89 → 1.39, `dehaze-25` 1.57 → 1.01, `dehaze+25` 1.20 → 0.98
(18/0), `dehaze+50` 1.60 → 1.44 (18/1), and `dehaze+100` 2.95 → 2.25 (30/0; 45,723
regional windows >2 ΔE00 better vs. 3,262 worse, 14.0×; clipping disagreement falls on
every setting, e.g. `dehaze-100` 3.74% → 1.19%). On the synthetic chart, every Dehaze
case improves 2×–4.6× (`dehaze-100` 7.42 → 1.62, `dehaze-50` 3.61 → 1.70, `dehaze+100`
5.87 → 1.69, `dehaze+50` 2.57 → 0.71, `pair-dehaze+50-saturation-30` 2.78 → 1.31). On
the Tier 1 stage probes, five of six Dehaze probes improve 1.4×–3.4× on every metric;
`scene3/D-40` improves MAE 0.00645 → 0.00232 and max 0.01357 → 0.00780 while its
log-EV effect error rises slightly (0.09194 → 0.10184 EV) due to `dark_weight` on its
deepest blocks. On the HDR family (`baselines/hdr/family`, `split=validation`, stops as
median/p95 and ΔE_ITP as HDR/SDR, main → unified model), all four supported global HDR
Dehaze settings improve below white and in ΔE_ITP: `Dehaze +30` (`n=4`) below white
0.095/0.336 → 0.040/0.238 stop (SDR 0.040/0.238), above white 0.112/0.245 → 0.086/0.280
(median improves, p95 rises slightly and both stay above SDR's below-white error;
positive Dehaze predates the 2026-11-11 HDR-vs-SDR rule), ΔE_ITP 6.17/5.32 → 4.14/3.30;
`Dehaze +100` (`n=6`) below white 0.358/1.609 → 0.247/1.403 (SDR 0.245/1.393), above
white 0.195/0.447 → 0.067/0.288, ΔE_ITP 19.07/18.68 → 13.78/13.75; `Dehaze −30` (`n=4`)
below white 0.190/0.347 → 0.111/0.267 (SDR 0.109/0.267), ΔE_ITP 7.45/7.18 → 5.46/4.99,
with a small above-white rise (0.065/0.098 → 0.077/0.116, still well below SDR); and
`Dehaze −50` (`n=6`) below white 0.278/0.666 → 0.170/0.477 vs. SDR 0.166/0.476, above
white 0.086/0.259 → 0.073/0.166, ΔE_ITP 14.20/13.66 → 7.62/7.07 (meeting the HDR-vs-SDR
rule with wider margin than `main`). HDR holdout (`split=holdout`, 14 jobs) confirms
these gains (`D+100-hdr` `n=6` below 0.388/1.788 → 0.295/1.378, above 0.270/0.515 →
0.127/0.303, ΔE_ITP 22.33/21.17 → 17.83/16.94; `D-50-hdr` `n=6` below 0.244/0.677 →
0.166/0.524 vs. SDR 0.163/0.520, above 0.064/0.129 → 0.088/0.131, ΔE_ITP 14.49/12.81 →
8.19/7.82; `Dehaze +30` `n=1` above 0.093/0.151 → 0.024/0.063; `Dehaze −30` `n=1` below
0.068/0.236 → 0.017/0.125, ΔE_ITP 5.80/5.61 → 2.36/2.63). HDR mask Dehaze improves at
`+30`/`+80`/`+100` (`mask-dhz +100` above white 0.217 → 0.070 stop, ΔE_ITP 32.71 →
23.25) while `+60` moves slightly (0.215 → 0.258 stop below white, ΔE_ITP 13.71 →
14.90); `DEHAZE_MEASURED = -0.5` and `HDR_MASK_DEHAZE_GAIN = 0.1` remain unchanged.
Remaining outliers are extreme low-key scenes with a small bright light source and
sunsets/clouds where a small warm highlight shifts the 0.17% airlight estimate away from
the sky.

### Clarity

Positive Clarity (`clarity > 0`) runs on a lazily built full-depth (`1×1`) symmetric local Laplacian base (`MapBase::clarity_laplacian`, σ = 1.5 EV, using `Plane::down_sym` / `Plane::up_sym` for exact 90°/180° rotation invariance while Shadows and Highlights stay on `MapBase::laplacian`) via an additive curve pair, `g(x, y) = G_base(cbase(x, y)) + G_pix(l(x, y))`, scaled linearly by the slider (`clarity_rule.rs`, `clarity_rule_data.rs`). A 6-member SiLU ensemble (`H = 64`) evaluates 72 shift-invariant descriptors of the measurement copy's active crop (clamping dead-black optical borders at `q01(logs) − 1.0 EV` via `DARK_TAIL_GAP` and returning exact zero curves on flat frames), projects both `G_flat` and `G_pix` onto monotone curves (`monotone`), and folds them into `G_base = G_flat − G_pix` and `G_pix` over a shared 48-knot `[lo, hi]` domain. Positive Clarity shares one model across CPU, GPU (`P_CLARITY_BASE`, `P_CLARITY_PIX`, `P_CLARITY_MAP`), HDR (up to +50) and masks. Negative Clarity (`clarity < 0`, `clarity.rs`) runs after `GlobalTone` on both CPU and GPU (`post_neg_clarity`): it aligns the measurement copy's fast ProPhoto luminance (`L255 = 0.25 R + 0.50 G + 0.25 B`) with any residual lens vignetting, transforms it through `GlobalTone`, blurs it with a single separable Gaussian (`σ = 0.01416 × long edge`), and applies `L_out = ((1 − a_eff)·sqrt(L) + a_eff·sqrt(B))²` with post-Exposure shadow taper `w_lo(L^(1/4))`, SDR highlight protection (`smoothstep(0.953 → 0.400)`) and `+1.0 EV` lift cap (both omitted in HDR), and `0.75×` multiplicative mask composition (`combined_neg_alpha`).

### Masks

A full-frame mask's Shadows, Highlights, Dehaze, Clarity and Contrast render like the
global sliders in Camera Raw (within 0.006–0.012 encoded, against effects of
0.03–0.12); its Whites and Blacks do not (Blacks +50 differs by 0.07 for an effect of
0.013, and Camera Raw applies a mask's Blacks later in the color stage after the
profile curve, global curves, Color Mixer and B&W, as `masks::local::blacks_sdr` /
`blacks_hdr`, rather than in S3). Lightroom Classic 16's renders (2026-12-11) refine Shadows and Highlights:
Camera Raw takes a mask's value through a curve of its own before the global operator
(a mask's ±25, ±50 and ±75 are the global ±32, ±59 and ±81, `masks::local::mask_tone`),
the same at ±100 but for a mask's Shadows −100, 0.108 stop from the global −100
([record](records/hdr-stage1-results.md#mask-highlights)). Lightroom stores a mask's Exposure normalised: `LocalExposure2012` 1 is +4 EV
(0.8 rendered as +3.2 EV).

## Testing

- **Clipped-highlight regressions (CI)**: `clipped_highlights_do_not_solarize`
  decodes a synthetic clipped plateau with a smooth radial edge on backgrounds
  five, seven and nine stops darker. Highlights 0, −50 and −100 run through both
  global XMP settings and a full-frame mask. Rim/centre luminance ratios must not
  exceed Camera Raw 18.7's measurements by more than 0.05. References are in
  `camera-raw/highlight-spots.json`, reproduced by
  `scripts/corpus/highlight-probes.py`; they are independent references, not
  blessable engine snapshots. The scalar curve test also sweeps every integer
  slider position, including interpolation and the clamped extensions, and checks
  global, per-pixel and GPU-uploaded tables. The hardware test
  `gpu_measured_tails_match_cpu_globally_and_in_masks` checks actual GPU evaluation.
- **Tier 1 (stage probes, CI)**: `scene_probes_do_not_regress` (`tests/color/scene_probes.rs`)
  renders synthetic probes to the S3 output tap (`develop::quality::render_stage`) and
  compares them with Camera Raw 18.7's renders of the same probes
  (`tests/corpus/camera-raw/scene-probes.json`, from `scripts/corpus/scene-probes.py`):
  white ramps at W* = 1, 4 and 16 (default, Whites ±50 and ±100), Exposure −2, −1 and +1
  on ramps at W* = 1 (clipped) and 4 (overrange), black ramps with darkest levels 2^-4
  and 2^-8 (Blacks ±50 and ±100), a full-frame mask's Whites +50 and Blacks −50, and
  three synthetic scenes (`probe_scenes.py` seeds 1, 3, 4, committed reduced to 384×256)
  at Shadows +100/−50, Highlights −100/+50, Dehaze ±40 and Clarity ±50. Ramps are scored
  by patch means, scenes by 24×16 block luminances; each case records its encoded (gamma
  1.8) mean and largest error and, for scenes, the mean error of the setting's effect in
  EV in `scene-probes-baseline.json`. A case fails when it gets further from Camera Raw
  than its baseline (5% plus 0.0005 mean, 0.003 largest, 0.005 EV effect); intended
  changes are blessed per case with `RAWMAKASE_BLESS=1`.
- **Tier 2 (structural, CI)**: stage placement (the full render equals the downstream
  stages replayed from the S3 tap), CPU/GPU equivalence per stage, cached against fresh
  renders, photo measures equal across preview sizes, regions and export.
- **Tier 3 (photo gates, private)**: below.

## Photo gates

`scripts/corpus/gate.py` holds the frozen metric and the acceptance rule. Photos,
references and renders stay outside the repository.

**Sets.** Train (fitting statistics), validation (accept or reject during
development) and holdout (scored once, at the switch decision), fixed before fitting,
from raw.pixls.us CC0 RAWs and the owner's RAWs. Each is stratified by scene
brightness: the 90th percentile of L* of Camera Raw's default render (Adobe
Standard), below 40, 40–75, above 75. One photo per camera model, so a scene never
appears in two sets.

**Settings.** Each percentage slider (Contrast, Highlights, Shadows, Whites, Blacks,
Texture, Clarity, Dehaze) at ±25, ±50, ±100; Exposure at −2, −1, +1, +2 EV; Exposure −1
with Whites +100, Shadows +50 with Highlights −50, Contrast +50 with Blacks −50,
Dehaze +40 with Clarity +40, a gradient mask with Exposure +2 EV and Shadows +50 (0.5 and 0.5 in Lightroom's normalised local units); and,
with Adobe Color, the default render, Shadows +100, Dehaze +40 and Whites +100 (#354).
The `pairs` sets hold Shadows with Highlights, whose render in Camera Raw is not the sum
of each alone: ±100 with ±100 in the four sign combinations, Shadows +80 with Highlights
−30, and Shadows +60 with Highlights −60, Whites +30 and Blacks −30.

**Metric.** Both renders reduced by area to 1024 pixels on the long edge. Per-photo
score: median ΔE00 over pixels (secondary: mean). A setting's score over a set: the
median of the per-photo scores (secondary: mean). Signed ΔL*: mean of RAWmakase −
Camera Raw L* over pixels whose Camera Raw L* falls in a 10-wide band, pooled over a
stratum's photos; bands with less than 1% of the pixels are skipped. Clipping
disagreement: the fraction of pixels where exactly one render is at white (any
channel ≥ 0.995) or at black (all ≤ 0.005). Valid pixels: the common frame less a
3-pixel border. Final-render scores include clipped pixels.

Metric policy 2 additionally retains mean ΔE00 for every overlapping spatial
window (edge 1/16 of the valid frame's long edge, half-window steps, including
the far edges). Corresponding windows are compared individually: a bad region
elsewhere cannot hide a new defect. Reference-defined highlights (L* ≥ 90) and
shadows (L* ≤ 10) are also scored separately whenever they contain at least 16
pixels, even below 1% of the frame. These use unsigned color distance, so
light/dark or color errors cannot cancel. Any non-finite pixel invalidates a
photo rather than being silently discarded.

All acceptance modes require three scored photos in **every** brightness
stratum for every declared setting. Missing strata, missing settings, unscored
references and inconclusive results fail, including in `dataset-gate.py`.
Every corresponding spatial or tonal region must stay within baseline +2 ΔE00;
every photo's clipping disagreement must stay within baseline +0.5 percentage
points, independently of the stratum average. These checks supplement, not
replace, the clipped-plateau and monotonicity regressions above.

`--rule regression` protects the preceding engine's measured behaviour.
`--rule parity` adds absolute requirements on **each photo**, including defaults:
median ΔE00 ≤ 2, every spatial/tonal region's mean ΔE00 ≤ 5, and clipping
disagreement ≤ 0.5%. These are initial engineering acceptance budgets, not
experimentally established perceptual-equivalence thresholds. They deliberately
do not become looser when the baseline is bad. Review regional crops and retain
full-resolution/detail tests before claiming Lightroom parity. Sharpening, noise
reduction, lens corrections and errors outside sRGB remain outside this gate.

Scores made before metric policy 2 cannot pass acceptance or resume a new metric
run: they do not contain regional errors. Rescore retained renders, or render
the same pinned baseline and candidate binaries into new run folders when the
renders were deleted. Keep Camera Raw references and old scores unchanged.

**Switch rule** (`--rule switch`, fixed before fitting). For every setting, on validation and then
holdout, in every brightness stratum:

1. **Material improvement**: the setting's score ≤ the default render's score + 1.0,
   or ≤ 60% of engine 4's score for that setting.
2. **Bands**: |signed ΔL*| ≤ 3 in every band, or ≤ 50% of engine 4's in that band.
3. **No photo regresses**: per-photo score worse than engine 4's by at most 1.0 for
   settings whose largest slider magnitude is ≤ 50 (Exposure ±1 EV counts as 50,
   ±2 EV as 100) and 2.0 above that.
4. **Endpoints**: clipping disagreement ≤ engine 4's + 0.5 percentage points.
5. **Default render** (all sliders 0): score no worse than engine 4's + 0.1.

Settings where engine 4 is already within the default render's score + 0.5 need only
rules 3–5. A stratum with fewer than 3 photos, or a photo with less than 50% valid
pixels, is inconclusive, which fails the gate until data is added. Any exception
needs the owner's explicit, documented approval per setting. A holdout is scored
once; if it fails and its errors are inspected, it becomes validation data and a
fresh holdout is frozen before further fitting. Adaptive statistics are identified
with controlled synthetic probes before fitting; no offsets are fitted to photos.
Engine 4's photo results are frozen first, as the comparison baseline.

### Default-black calibration validation

The paired black-response calibration corrects the baseline-exposure dependence
and is checked against fixed Camera Raw ramp outputs. Updating the engine
snapshots records this intentional rendering change; the Camera Raw reference
pixels remain unchanged. In scene 3, final-output mean absolute errors improve
for Contrast +50 (0.0074 → 0.0038), Dehaze +40 (0.0118 → 0.0090) and
Dehaze −40 (0.0107 → 0.0064). Their adjustment-relative errors increase from
0.064 to 0.074, 0.223 to 0.264 and 0.069 to 0.092 EV respectively because
the default rendering also changes. These are accepted calibration tradeoffs,
not evidence of complete Camera Raw parity. Shadows +100 on this scene changes
slightly in the other direction (output error 0.0023 → 0.0026). The weak
Shadows response in scenes with scattered bright gaps remains a separate issue.
