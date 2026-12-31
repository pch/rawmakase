# Rendering engine

RAWmakase renders every edit with one engine, whichever release saved it. Exposure and the Basic panel's tone controls (Whites, Blacks, Highlights, Shadows, Clarity, Texture and Dehaze) render on scene values before the camera profile's look and tone curve, where Camera Raw 18.7 applies them: the [scene tone stage](scene-tone-stage.md). Contrast, the parametric curve, the color mixer, Saturation/Vibrance, color grading, calibration, sharpening, color noise reduction, grain and manual lens vignetting are responses measured against Camera Raw too: see [tone controls](tone-controls.md), [color mixer and grading](color-mixer.md) and [lens corrections](lens-corrections.md). Earlier engines and the earlier operators of each control are no longer rendered: an edit saved with them renders with the current engine, and the settings that chose them are dropped when it is read ([color pipeline](color-pipeline.md)). Saved recipes are schema/pipeline 11 today (see [imported Lightroom profiles](lightroom-profiles.md) for the embedded profile data). Older binaries reject newer files rather than misreading them.

See [preview performance](preview-performance.md) for how previews are rendered today, timing measurements and supported-hardware validation.

## Preview and detail

Every change renders the real pipeline at viewport size in physical pixels (including display scale), from a resolution pyramid for Fit and zoomed-out views. When a render takes more than a moment, an edit publishes a reduced render first, labeled **Draft • refining**, and the full render replaces it: at 100% a reduced render of the region (also when panning), and for the whole photo one with at most a megapixel. Fast renders, and views still cached, go straight to full resolution. While an edit continues, the running render finishes and shows before the next one starts; a new photo, view or size cancels it, and an older result never replaces a newer one ([architecture](architecture.md#previews)).

Sharpening (`develop/sharpening.rs`) is applied before resizing. New edits and Lightroom imports start at Lightroom Classic's raw defaults (Amount 40, Radius 1.0, Detail 25, Masking 0; every raw and DNG import in the catalogue sampled, process versions 2012 to 6) and render with an unsharp mask fitted to Camera Raw 18.7 on a synthetic chart (slanted edges, sine gratings of 0.04 to 0.3 cycles per pixel, texture, noisy flats; 45 renders). It is about 2.4 times the strength of RAWmakase's earlier operator (a luminance-only Gaussian unsharp mask, no longer rendered) on fine detail per Amount, shapes the high-pass as `d / (1 + (|d|/halo)³)` so strong edges get small halos, makes dark halos 0.57 of light ones, scales the strength with Detail (0.3× at 0, 2.1× at 100) and fades out detail below a Masking threshold. The Detail panel's reset gives the Lightroom defaults. As in Lightroom, holding Alt (Option) on a Sharpening slider shows a grayscale view in place of the photo while the button stays down (`sharpening::preview`, from a render without sharpening, grain or post-crop vignette): Amount the sharpened luminance, Radius and Detail the edges sharpening adds on mid gray (at Amount 150 whatever Amount is, so they stay visible), and Masking its mask, white where sharpening applies. Like the sharpening, the views are scaled with the photo at Fit, so they are judged at 100%. Masks' Sharpness is not shown. On desktops where Alt-drag moves the window (GNOME, some X11 window managers), the window manager takes the drag first. Camera Raw's ringing at Detail above 50 is not modelled. Positive sharpening tapers smoothly to zero in deep shadows using the blurred encoded luminance (`Sharpener::shadow_bounds` / `shadow_taper`, fitted to Camera Raw 19.0.1 across ISO 500–32,000 synthetic noise ramps) so default sharpening does not amplify high-ISO shadow noise; negative mask Sharpness blur is untapered. Full-resolution region rendering includes the required sharpening halo, and its pixels match the full render. No separate Fit-only sharpening changes the result. Luminance noise reduction is described below.

Color noise reduction (`develop/color_noise.rs`) starts at Lightroom's raw default of 25 (Detail and Smoothness 50) and follows Camera Raw 18.7–19.0 as it renders photos, whose noise it knows from the camera's noise profile. The chroma of the camera image, in square-root values (where shot noise is about the same at every brightness), is split into a six-level Laplacian pyramid (`levels 0..=5`, reaching coarse 32–64 px extreme-ISO blotches while scaling the coarsest band gently with `finest_noise` so low-ISO color stays untouched). At each level the color noise is measured in the photo itself: the RMS of the level's detail in its smoothest 10% of 8×8 blocks, leaving out blocks near the sensor's clipping and, unless too few others remain (a dark, noisy photo), blocks with black pixels; a coarser level never counts more noise than the finer one, and a level with fewer than 16 such blocks takes 0.6 of the finer level's. Each level's detail is then kept by the sixth power of its effective size over a
threshold, a multiple of that noise set by Amount, Detail and Smoothness, so noise goes
and strong color edges stay sharp. On fine scales (`photo_level < 2`) at high ISO
(measured from post-binomial level-1 noise scaled by `0.65^-offset` over
`1.35–2.70 × REFERENCE_NOISE`, so full, `Decode::Half`, and area-reduced decodes agree
without Nyquist aliasing), each pixel's effective chroma energy smoothly ramps in
4-direction 3-tap neighbor support (`min(dot(d, prev), dot(d, next))`) down to a
`0.005 * |d|²` floor (and ramps off as `Amount -> 0`), keeping low/mid-ISO calibration,
coarse spots, small colored features, and sharp corners untouched while rejecting
isolated 1-pixel and 2×2 extreme-ISO magenta/green Bayer noise spikes. On synthetic RGGB charts with the noise of a Nikon D7100 at ISO 2000 (from issue 465) and 1/16, 1/4 and 4 times it, each carrying its DNG noise profile, Camera Raw keeps the same share of the noise at each scale whatever its level, and at Amount 25 takes out about 95% of it at every scale; it keeps a little more of a clean photo's coarse color, which the thresholds follow as a power of the finest level's noise. Fitted to those renders (Amount 10–100, Detail and Smoothness 0–100), the share of noise kept at each of four scales differs from Camera Raw's by a mean |log ratio| of 0.13–0.24 over the 80 cases, against 1.4–2.0 for the operator fitted earlier to charts without a noise profile, where Camera Raw assumes little noise (`scripts/corpus/color-noise.py`). On the D7100 photo the noise measured at the finest level is 0.0086, against 0.0083 predicted from the noise profile Adobe's DNG Converter writes for it. It runs once on the camera image before everything else, as spot removal does. The Detail panel's reset gives Lightroom's default. Edits from earlier releases render with it too; the operators they were saved with are not kept.

Luminance noise reduction (`develop/luminance_noise.rs`) runs on the full camera
image after Color noise reduction, before retouching, the preview pyramid and tone
mapping. A five-level Laplacian pyramid of square-root luminance separates fine
grain from multi-pixel blotches. Each band estimates its noise from the tenth
percentile of 8×8 block energies, excluding blocks with near-clipped camera channels
and preferring blocks completely free of luminance-black pixels (falling back to
partially above-black blocks only when fewer than sixteen clean blocks exist) so
black-clipped high-ISO shadows do not bias the estimate low. When too few blocks
remain in the finest band, it falls back to screening for clipping by luminance.
Unmeasurable coarser bands fall back to 0.6× the finer band's estimate. Per-band
flat-noise suppression strength is decoupled from edge protection and fitted to
Camera Raw 19.0.1 across ISO 500–32,000: Amount follows a piecewise-linear curve
with a kink at 25, Contrast multiplies coarser bands down to restore macro
variation without altering fine grain suppression, and Detail moves a sixth-power
edge-protection threshold evaluated against `max(0.7 * iso_5x5, dir_5tap)` (combining
isotropic 5×5 energy with the strongest 4-direction 5-tap coherent signed average) so
flat areas attenuate uniformly without heavy-tailed outlier specks while oriented edges
and fine texture stay sharp. Color Detail does not control luminance reduction. The result preserves
square-root chroma. Both amounts at zero bypass the stage; saved slider values and
XMP units are unchanged. The preview cache keys the source and all noise settings,
and CPU and GPU rendering sample the same denoised image. This is an approximation,
not Adobe's algorithm: texture-only scenes can overestimate noise, and high amounts
can lose faint detail.

### Noise reduction on a reduced decode

A reduced decode (such as the half-size draft) keeps its photo's
metadata over fewer pixels (`CameraImage::photo_scale`). Both noise reductions treat
its pyramid as the photo's from level `−log₂(photo_scale)` on: level 1 for a
half-size draft, a little under 1 for one of a photo with an odd side
(`demosaic::half` rounds up), 1.2 for 2560 pixels of a 6000-pixel photo. Color
noise reduction takes the photo's thresholds there (geometrically between two
levels, the noise exponent linearly), luminance noise reduction its suppression strength and edge threshold. Between two of the photo's levels a level's settings are
interpolated. A level that straddles the start of the photo's unfiltered residual
takes the last level's settings and is filtered in proportion to its part before the
residual: of each detail, it removes that share of what a whole level would. A level
that starts at the residual, or past it, is left alone. So noise reduction changes
continuously with the decode's scale. Filtered whole or not at all, the straddling
level changed it in a step where it reached the residual (offset 1 for a half-size
decode): 1.3 to 2.1% of what noise reduction changes, 44 and 88 times the median
step for color across half-size decodes of photos 1003 to 1043 pixels wide, against
at most 1.14 times now. The noise each level is measured with is the decode's own. A
full decode, whatever its metadata says, filters exactly as before.

Measured on a synthetic photo (an RGGB mosaic of flats and texture with shot noise,
demosaiced bilinearly) against the photo denoised and rendered at the reduced size,
as the share of the noise each keeps at 1, 2, 4 and 8 output pixels relative to the
share the photo keeps: for its half-size decode and for it reduced to 0.43 by area,
the worst |log ratio| over six settings stays bounded by `preview_renderer`'s measured
table (at most `0.71` for color Amount 10, `0.28` / `0.20` for color at its default 25,
and `0.37` / `0.45` for color 25 with Detail and Smoothness 80, where removing the
coarse level-5 floor exposes the fine-scale ratio at ~2% residual noise). At 1
pixel a reduced decode also holds noise aliased from the photo's finer scales, which
the photo's finest level took out: at color Amount 10 a decode keeps about twice
the photo's share there, and with Luminance Detail 20 and Contrast 50, 1.4 times.
Starting the decode's levels half a level finer instead helped luminance and made
low color Amounts worse. Texture keeps its detail within 10% of the photo's across all
scales for color NR and at 4–8 px for luminance NR (within 20% at 1–2 px where
luminance NR softens fine noisy texture on full-res photos more than on a reduced
decode). The half-size decode of a photo with an odd side denoises within
0.03% of what noise reduction changes of an even photo's. AI Denoise refuses reduced
decodes.

A clipped red, green or blue region can have moderate luminance while giving an
artificially low noise estimate. Screening for channel clipping keeps those
regions out of the preferred estimate.

## AI Denoise

AI Denoise replaces the demosaic for a photo with RawNIND
UtNet2 (Bayer), which denoises and demosaics the mosaic in one pass. The photo's
visible mosaic is packed as RGGB planes (an X-Trans mosaic is demosaiced, its white
balance taken off and sampled again as RGGB), run in 512-pixel packed tiles with 64
pixels of mirrored or real context, and brought to the mosaic's scale by one gain
fitted on 8×8 packed blocks without clipped samples or dark channels. Fed a mosaic
clipped at black, the model lifts the deep shadows; their channels are scaled back
to the mosaic's own mean over 64-pixel packed blocks, in full below 0.01 of white and
not at all above 0.03. The result is white balanced as development balances the
mosaic; within 8 pixels of a clipped sample, feathered over 8 more, it is the plain
demosaic, which the model never saw unclipped. Highlights are then recovered on this
image of its own, never with the plain image's recovery, since recovery depends on
each pixel's values.

Rendering blends the two recovered images by Amount before color and luminance noise
reduction, which then apply as without it. Each pixel keeps the AI source's color, its
channels scaled together, and takes a luminance (`(R + 2G + B) / 4` of the already
white-balanced camera channels, matching sensor green density) blended from the two by
a weight, falling back to a neutral luminance delta in deep shadows so raw channel
color noise does not return; at 100% it is the AI source itself.
The weight is Camera Raw 18.7's: its Denoise records the blend it applies (`BlendParams`)
as 0.4375 at Amount 25, 0.70 at 50 and 1 at 100 (and a second value, 0.5, 0.75 and 1).
That the first is luminance's and linear interpolation between them (from 0 at 0) are
RAWmakase's reading, not established Camera Raw
behaviour. Switching AI Denoise on sets manual Luminance and Color noise reduction to
0, and switching it off brings Color's defaults back, as Camera Raw writes them from
its defaults (how it treats manual noise reduction the user changed is not measured); everything after is unchanged. Half-size drafts and a photo
without a ready result (computing, model not installed, failed) render the plain
image, the state shown beside the switch; export never does, and fails the photo
instead. The recipe names no model: as with every other setting, an edit renders
with the installed model, and results are cached under a key holding the model's
SHA-256, the adapter version, the provider and the build, so a changed model or
adapter recomputes them. Cached and fresh results differ only by half-precision
rounding. Measured on an M1 Pro, an Amount change updates the Fit preview in
155 ms at 24 MP and 357 ms at 61 MP, and Develop's resident memory while dragging
grows by 0.80 GB (24 MP) and 0.90 GB (61 MP).

The Library's edited previews, Compare, Survey and the Loupe show AI Denoise only
from a finished result in the cache for the photo's file and the installed model, on
any provider. The previews then decode the photo at full size, as Develop does, and
assemble the result over it. Without a finished result they render the plain image,
from the half-size decode, as before. The Loupe never runs the model, and doesn't show
a partial result. Once any job stores a result, previews of that file shown plain are
made again. A preview records what it shows in its cache tag: no AI Denoise (`-fit`), the
plain image of an edit with it (`-fit-noai`), or the finished result of a named model
(`-fit-ai-<model>`). The plain and AI previews never replace each other, the plain one is
not used once a result is finished, and a changed model makes the preview again. Develop
gives its render to the Library only once its result is final; a render with a partial
result is shown in Develop only. Previews that earlier releases kept for edits with
AI Denoise, under `-fit` with or without the result, are not shown again. An offline photo
keeps whichever preview it has. Only RAWmakase's own edits are read this way. An imported
Lightroom edit with Denoise previews plain in the Library until it is edited in Develop.

The choices above were measured on 2026-11-02 (M1 Pro, ONNX Runtime 1.23.2; the 190
CC0 photos above ISO 400 in the pixls archive, RawNIND's held-out test pairs). Tiles
start at rawnind_jddc's grid origin: with the padded image's own grid, 9 of 59
non-RGGB photos differed from upstream's alignment by up to MAE 0.009 and p99.9 0.17
after the comparison transform, against at most 2 × 10⁻⁵ and 0.0017 on upstream's grid.
One gain serves all three channels: on mid-tone blocks they agree within 3.2%; the
Canon R10's 14% spread at ISO 32,000 came from lifted dark blocks, which the fit now
leaves out. Overlap 32 left a band at tile borders 5–7 times the difference elsewhere,
so the overlap is 64. Deep shadows were lifted up to 2.5 EV at ISO 204,800 before the
correction. Against the scene's low-ISO frame (both in linear Rec.2020, a
per-channel least-squares gain onto the reference, clipped and sRGB-encoded, then
MS-SSIM over 5 scales), AI Denoise beat the best of manual Luminance 0, 25, 50 and 75 on
82 of RawNIND's 85 noisy Bayer frames (mean 0.942 against 0.779) and on 19 of 27 X-Trans
frames (0.955 against 0.904; its losses at ISO 2500 or below, by at most 0.01), with no
maze or grid at 100%. No tile was non-finite on the CPU or CoreML, which stays within
1.2 × 10⁻⁶ (relative) of the CPU, so CoreML's GPU (an ML Program in single precision) is used on
Apple Silicon: a 24 MP photo takes about 3.5 s there and 20 s on the CPU. Against Camera Raw 18.7's
Denoise on five of those CC0 photos at Amount 50 and 100 (100% crops, side by side):
similar at ISO 12,800–20,000 (Camera Raw keeps slightly more fine texture); behind at
ISO 32,000 and above, where RawNIND leaves color blotches in dark areas and Camera Raw
keeps more detail, and on X-Trans, where the RGGB rebuild leaves the result softer and
mottled beside Camera Raw's own X-Trans model.

Measured again on 2026-11-18 against Camera Raw 18.7's renders of the same five photos
(Adobe defaults, Denoise off, 50 and 100, full size), with the metrics of
[#802](https://github.com/pch/rawmakase/issues/802) (color and luminance noise in flat
areas, color blotches in dark areas, gradient energy in textured areas, ΔE00 of 32-pixel
block means): at Amount 50 Camera Raw keeps about as little color noise as at 100, while
mixing the plain image back channel by channel kept 4–16 times as much (camera values
are not white balanced, so an equal change of them is not neutral). Keeping the AI
source's color cut it from 14.2 to 1.3 (Camera Raw 1.0) on the Canon R10 at ISO 32,000
and from 15.1 to 2.5 (2.3) on the Nikon Z fc at ISO 204,800, with luminance noise and
detail unchanged. The dark correction over 16-pixel blocks left color patches of that
size in dark areas at ISO 32,000 and above (blotch measure 8.7 and 10.2 at Amount 100,
Camera Raw 4.6 and 5.1); over 64-pixel blocks they are 4.6 and 5.2, and ΔE00 in dark
areas fell from 5.8 to 4.4 on the R10 and rose from 11.5 to 13.4 on the Z fc, whose deep
shadows already differ in color from Camera Raw's with AI Denoise off.

### AI Denoise on the Neural Engine

On Apple Silicon Macs AI Denoise can run on the Neural Engine instead of CoreML's GPU,
when the user chooses it (Preferences › Performance › AI Denoise › Use the Neural Engine;
off by default). The Neural Engine computes in half precision only. RawNIND's activations
reach about 1.3 million and half precision stops at 65,504, so the network can't run
there as it is, and ONNX Runtime's CoreML provider keeps it in single precision on the
CPU and GPU. RAWmakase therefore runs a converted form of it, through Core ML directly
(`rawmakase_inference::neural_engine`): `scripts/models/convert_denoise_ane.py`
multiplies each convolution's output by a power of two so that the largest value seen in
calibration (the repository's colour-chart DNGs and synthetic tiles) lands at 2¹², and
the weights are rounded to half precision. Every operation in the network is positively
homogeneous, so in full precision the result is unchanged. The model's metadata holds
the input and output scales and the SHA-256 of the ONNX model it was made from; a model
made from another is refused.

Nothing of the converted model is downloaded. The repository holds what has no weights
(`crates/rawmakase-inference/models/neural-engine`: the package's manifest, the ML
Program, and each tensor's powers of two). The first time the Neural Engine runs, the
app makes the weights from the installed `model_bayer.onnx` (each tensor times its powers
of two, rounded to half precision), checks them against the SHA-256 the conversion wrote,
compiles the package for the Mac, and keeps it in a `neural-engine` folder inside the
model's, with a notice of what was changed (a few seconds in all). Removing the model
removes it too.

Its results are cached under their own provider (`NeuralEngine`) and the converted
model's name, so they never stand in for the GPU's single-precision ones, and a model
converted again recomputes them; the Library's previews show a finished result of
either. When the converted model can't be made or won't load, its load takes longer than
a minute (Apple's compiler service stuck), a prediction fails or a tile is not finite,
the job runs on CoreML's GPU under the GPU's key, and the Neural Engine is not used again
in that session unless the user turns it on again (after a load that never finished,
not until the app is restarted, as Apple's compiler service stays stuck); a non-finite
tile on the GPU still moves the job to the CPU. The command line's renders use the GPU,
whatever the app's choice. The Neural Engine is offered from macOS 14 on, which the
converted program needs. A failure while the job is being cancelled (the model removed,
the app quitting) switches nothing off.

Measured on 2026-11-25 on an M4 Pro with a 47 MP Leica DNG (88 tiles), against the CPU's
result after the gain fit: the Neural Engine's is 91.7 dB from it, 99.9% of values within
3.7 × 10⁻⁴ of white and none further than 1.7 × 10⁻³; encoded at 8 bits with a 2.2
gamma, 0.4% of values differ, by at most 3 levels. CoreML's GPU stays within 10⁻⁶. The
model itself took 1.15 s on the Neural Engine against 1.92 s on the GPU, and the whole job
(packing, tiles, gain fit) 1.9–2.1 s against 3.4–3.8 s; the CPU took 18.8 s. On an M1
iPad Pro the same model ran a tile in 13 ms against 56 ms on its GPU.

### AI Denoise and AI Upscale on WebGPU

On Linux and Windows both run on the CPU unless you install ONNX Runtime's WebGPU
plugin, which uses any GPU with a Vulkan or DirectX 12 driver. RAWmakase neither ships
nor downloads it. Put these two files in this computer's own `runtime` folder, which
`RAWMAKASE_DATA_DIR` does not move (`~/.local/share/rawmakase/runtime` on Linux,
`%LOCALAPPDATA%\RAWmakase\runtime` on Windows):

- the ONNX Runtime library, 1.24.4 or newer (`libonnxruntime.so`, `onnxruntime.dll`);
- the plugin from the `onnxruntime-ep-webgpu` package
  (`libonnxruntime_providers_webgpu.so`, `onnxruntime_providers_webgpu.dll`).

Where the plugin is beside the runtime that loads, new results are computed on WebGPU and
cached under its own provider name. If it doesn't load, finds no GPU, or a tile fails or
is not finite, the job runs on the CPU under the CPU's key, the reason is printed to
standard error, and that feature does not try WebGPU again until the app restarts.
Selections and the render server still run on the CPU. AI Denoise and AI Upscale take
turns on the GPU, tile by tile, as some ONNX Runtime versions need.

Newer ONNX Runtime builds and the plugin report usage to Microsoft by default. RAWmakase
sets `ORT_DISABLE_TELEMETRY` before either loads, which turns that off; a program that
embeds RAWmakase's crates sets it itself.

Measured on 2026-12-31 on an Apple M5 Max under Linux (Vulkan, plugin 0.6.0, a 61 MP Sony
ARW): AI Denoise's model took 4.6 s against 30.3 s on the CPU. On six tiles, four of them
real sensor data, WebGPU stayed within 1.0 × 10⁻⁶ (relative) of the CPU. AI Upscale's
model took 52 ms a tile against 570–660 ms, within 1.2 × 10⁻⁴. Released ONNX Runtime
versions list only PCI GPUs on Linux, so this measurement used a build that also lists
GPUs from the device tree. With released ONNX Runtime 1.32.0, the same photo's AI Denoise
took 8.6–10.8 s on an NVIDIA RTX 3090 against 81–95 s on that computer's CPU, and
11.8–12.4 s on an AMD Radeon RX 9070 against 35.6 s; the six tiles were as close to the
CPU on both, and on an Intel Arc Pro B60, which was not timed. No Windows computer was
tested.

## AI Upscale

Detail › AI Upscale non-destructively doubles a photo's width and height (2×) on
this computer using SPAN (`spanx2_ch48`, Apache-2.0, 1.66 MB static `512×512 →
1024×1024` ONNX, `overlap = 24` hard-crop streaming). It supports both RAW
(Bayer, X-Trans, DNG) and rendered formats (JPEG, PNG, TIFF, WebP, AVIF, HEIF,
JPEG XL), stays mutually exclusive with AI Denoise, and leaves manual Sharpening
and Noise Reduction untouched. For RAWs, the highlight-recovered camera image is
green-anchored with its immutable `Metadata` white balance and transformed through
reversible pedestal-shifted HDR log companding (`pedestal = clamp(-min, 0.02,
0.25)`, `peak = max(4.0, max_val)`, `k = 32.0`) before tiling and inverted after;
for rendered files, pixels convert through `rendered_from_scene` /
`scene_from_rendered`. At render time, `develop::effective_base` primes 1×
`auto_ca::prime(plain)` and swaps to the 2× base before `Geometry::new` so crops,
masks, spots, sharpening, grain, and vignette stay aligned. Photos larger than
65 MP or whose 2× output exceeds 32,768 px on either edge, and offline editable
previews, are refused with an inline note; HDR rendered files fall back to their
2× SDR rendition via `check_hdr_file`. Finished results are stored in a streaming
256-row banded `flate2` f16 disk cache (`ai-upscale`, 10 GiB cap).

## Tone and highlights

Profile-based recipes also store a camera exposure baseline independently of the Exposure slider. The verified X100F DR100 reference baseline is +0.15 EV; unverified camera/DR combinations use zero. Point curves use a natural cubic spline and the sRGB transfer function in ProPhoto primaries, with a hue-preserving master pass followed by independent RGB curves. Clipped input endpoints and 0–255 point editing are supported. Contrast preserves endpoints. See the comparison report for reference-derived metadata and limits.

Every resolved recipe has a camera profile (without an imported or embedded one, the camera matrix with the DNG default tone curve) and uses the profile tone curve. Before it, the scene tone stage keeps scene values above 1 and rolls them off to a white point measured from the sensor's white and the photo's maximum, as Camera Raw's default render does; Shadows and Highlights are a measured local operator there ([tone controls](tone-controls.md#shadows-and-highlights)).

Highlight reconstruction follows Camera Raw 18.7's measured rule in white-balanced camera space, before color conversion ([partially clipped highlights](#partially-clipped-highlights)): every channel is pulled up towards the mean of the other two by a weight that rises with its own sensor level, so a clipped channel becomes that mean and a channel near the sensor's white mostly follows the others. It cannot recreate fully clipped texture. The recovered image is lazily cached per decoded image. Extreme WB changes after demosaicing still have limitations.

Master point curves still have a saturated-color residual. The parametric curve is measured ([tone controls](tone-controls.md#parametric-curve)). Generated-ramp regression data checks neutral master and independent RGB curves separately from RAW/profile differences; see `tests/data/README.md`. Exact Lightroom rendering parity is **not** established.

## Color mixer and grading

The color mixer, Saturation, Vibrance, color grading and Point Color render Camera Raw 18.7's measured responses: see [color mixer and grading](color-mixer.md). Legacy split-tone XMP imports restore blending 100 and clear modern grading controls. The earlier approximations, and the `reference_color` choice between them, are no longer rendered; the [color validation table](records/macos-lightroom-validation.md) records how they compared.

## Camera calibration

Calibration renders neutral-preserving primary Hue/Saturation matrices plus an asymmetric green/magenta shadow tint. The Calibration panel groups Shadows, Red Primary, Green Primary and Blue Primary, using −100–100 values; its Process row shows the current version, the only one. Calibration does not modify the installed DCP.

The primary sliders render Camera Raw 18.7's measured changes (in `calibration.rs`), replacing the original coefficients, measured on X100F/Adobe Standard. Camera Raw rendered a dense synthetic chart (1,728 colors and a gray ramp) with each primary's Hue and Saturation at −100, −50, +50 and +100. For each position, the six numbers of a neutral-preserving matrix at RAWmakase's calibration step were fitted by rendering the same chart through RAWmakase's own pipeline (Gauss–Newton on CIELAB differences), and positions in between are interpolated. Camera Raw leaves grays alone under every calibration slider, as the matrices do. On the fitting chart the 24 renders went from mean ΔE00 1.0–3.4 to 0.66–0.80, against 0.80 for the default render there; on the corpus chart the `calibration-*` cases went from 1.11–2.02 to 0.62–0.68 (default 0.66), and calibration combined with the color mixer from 1.55 to 0.66. Several sliders add their changes, which was checked only on that pair. Shadow Tint keeps its earlier fit (0.71 and 0.91 on the chart). The chart is one synthetic camera with its embedded profile; other cameras and profiles are not measured.

## Partially clipped highlights

Highlight recovery runs once on the full decoded camera image, before the scene
tone controls, and feeds Fit, regions and export. It is Camera Raw 18.7's rule as
measured on flat patches rendered through a linear profile (`scripts/corpus/probe_dng.py`
with an As Shot neutral, so channels clip at different scene levels): in
white-balanced camera space each channel is pulled up towards the mean of the other
two, never down, by the weight `((s − 0.25) / 0.75)^1.8`, where `s` is the channel's
own fraction of the sensor's white. A clipped channel (`s` = 1) becomes the mean of the
other two outright; a channel at 0.9 of its white follows them by 0.77 of the gap, one
at half by 0.14, one in the lower quarter not at all. The
three pulls are solved together (each channel's target is the others' pulled values,
anchored at what the sensor recorded), so with two channels clipped the lower one lands
between the unclipped channel and the higher clip, and once the unclipped channel passes
the higher clip the pixel is neutral at that level, as Camera Raw renders it. Nothing
reads neighbouring pixels: on flat patches Camera Raw's result is exactly this per-pixel
rule, and a clipped sky keeps whatever gradient its unclipped channels carry.

Measured on 136 patches (six hue directions at two saturations and six levels of the
sensor's white, all unclipped; four hues at eight levels through every clip, under two
As Shot neutrals), the rule reproduces Camera Raw within 0.005 RMS of the level per
channel, the shoulder both renderers apply above white excluded. It replaces the
neighbourhood-ratio estimate and the connected-area color map of earlier releases: those
reconstructed the patch's true color (a warm patch with green clipped stayed warm,
where Camera Raw moves it towards neutral and brighter), which is why clipped skies
rendered duller and pinker than Camera Raw's. The rule also changes unclipped colors
whose channels approach the white, as Camera Raw does: a saturated red at 0.9 of its
white loses a third of its chroma. This infers Camera Raw's color, not missing detail,
and is not Adobe's algorithm. Cancellation discards the recovered image.

## Camera profiles

DCP ColorMatrix1/2 now support DNG temperature/tint and camera-neutral inversion. Camera calibration is signature-matched; missing color matrices fall back to the original WB approximation. Profile matrices, signatures and rendering parameters are embedded in saved recipes.

RAWmakase supports a bounded DCP subset: three-channel forward matrices, one or two standard illuminants, reciprocal-temperature interpolation, interpolated HSV calibration tables, linear/sRGB-indexed look tables, profile tone curves and baseline exposure offsets. The profile curve processes the low/high channels and interpolates the middle channel to preserve hue. DCPs without an embedded curve use the Adobe DNG SDK default curve. The profile tone stage clips to the SDR domain. This is an independent implementation, not exact Adobe processing-order parity.

No Adobe profiles are bundled. New edits prefer a matching imported Adobe Color, then Adobe Standard profile, then a DNG's embedded profile; without those, every camera uses RAWmakase Color, our own look over its camera matrix (see [RAWmakase profiles](lightroom-profiles.md#rawmakase-profiles)). Published third-party DCPs, such as RawTherapee's, can be imported like any other profile. Profiles for another model are rejected, never substituted.

The **Profile** selector lists compatible DCPs in the local `camera-profiles` library. Each photo opened lists them again; the camera each DCP was made for is remembered while the app runs, keyed by the file's size, modification time and (on Unix) status change time, so after the first scan only the photo's camera's profiles are read. **Import profile…** loads a matching DCP file. Profile data and copyright are embedded into JSON recipes, so moving the profile file doesn't change an existing edit. Histories share immutable profile data. Matrix-only DCPs, HDR/triple-illuminant profiles and profiles forbidding embedding are rejected with an explanation. Compatible enhanced XMP look profiles can be explicitly imported together with their base DCP; see [supported look features and comparisons](lightroom-profiles.md). Profiles alone cannot reproduce Lightroom's demosaicing, local tone operators or detail algorithms.

Specification used: Adobe Digital Negative Specification 1.7.1.0, camera profile tags and chapter 6:
https://helpx.adobe.com/content/dam/help/en/photoshop/pdf/DNG_Spec_1_7_1_0.pdf

## Reference comparison

Export the same RAW from Lightroom at full resolution in sRGB, with matching orientation, WB, exposure, crop, and lens corrections. Use 16-bit TIFF for the least quantization loss. Then run:

```
rawmakase compare source.ARW lightroom.tiff /tmp/sony-comparison --origin 2400 1200
```

The output directory must not already exist. `--recipe preset.json` optionally supplies RAWmakase edits; without it the current engine defaults are used, independently of sidecars. The tool writes unscaled 512-pixel crops, a 4× difference visualization, the exact recipe, and full-image sRGB MAE/RMSE/PSNR. These metrics measure differences, not quality, and do not compensate for exposure or registration. A reference with different dimensions is rejected rather than stretched.

Five X100F Lightroom comparisons across three photographs were checked on macOS, including custom white balance, master/RGB point curves and nonzero tone sliders. The corrected profile tone substantially reduced preview error, but full Lightroom parity is not established. See [macOS and Lightroom validation](records/macos-lightroom-validation.md) for measurements and limitations. The supplied private archives installed 62 matching camera profiles and 603 Settings presets in the user data directory; none are bundled. See [XMP support](xmp-presets.md).

CLI profile selection: `rawmakase render source.RAF output.jpg --profile /path/to/profile.dcp`. Profile libraries are read from `$RAWMAKASE_DATA_DIR/camera-profiles` and the platform RAWmakase data directory (`~/Library/Application Support/RAWmakase` on macOS, XDG on Linux); camera matching is mandatory.
