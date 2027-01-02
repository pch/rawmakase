# HDR editing and rendering

Status: Current. What an edit with High Dynamic Range on renders, which parts of
the pipeline are measured against Camera Raw in HDR, and what is refused. The plan
and its progress are [HDR implementation plan](records/hdr-implementation-plan.md)
and [HDR results](records/hdr-stage1-results.md), and how #253 meets the plan's
completion criteria is [HDR completion](records/hdr-253-closure.md); the settings themselves are
`model::hdr` (Lightroom's `crs:HDREditMode`, `HDRMaxValue` and `SDR*`).
Merging a bracket of RAWs into one HDR raw is [Merge to HDR](hdr-merge.md).

## Two renderings of one edit

An edit with HDR on has two renderings:

- **The HDR master** (`develop::render_hdr`): linear ProPhoto RGB, 1 = graphics
  white, nothing clipped above white, no channel above 2^HDR limit
  (`rendered::HdrImage`). The CPU renders it, without the stage cache: HDR outputs
  encode it, and conversion to nits and to PQ or HLG belongs to them. The GPU port
  renders a preview of it for the window ([GPU preview](#gpu-preview)), checked
  against the CPU's; the CPU stays the reference.
- **The SDR rendition**: by default (`SdrRenditionMode::HdrOff`), the same edit with
  HDR off (`Recipe::resolved` turns HDR off; `Recipe::resolved_hdr` keeps it for the
  master). Optionally (`SdrRenditionMode::CameraRaw`), a Camera Raw–style local tone
  map of the pre-limit HDR master ([Camera Raw SDR rendition](#camera-raw-sdr-rendition)).
  Every SDR view and output renders the active mode: Develop's SDR previews, Reference
  View, the Library's previews and thumbnails, plain SDR exports, and gain-map bases.

RAWmakase defaults to defining the SDR rendition as the HDR-off render, which below 0.5
agrees with the HDR master as closely as Camera Raw's two renders do. Camera Raw's own is
not that: both its plain SDR exports of HDR edits and the SDR base of its gain-map JPEG
are a local tone map of the HDR master, which departs from its HDR-off render by a median
0.2 stop on typical photos ([record](records/hdr-stage1-results.md#sdr-rendition)) and
much more on high-contrast scenes with bright highlights (where shadows lift and upper
midtones compress by several L* units, #1733). Its SDR rendition sliders (`SDRBrightness`
and the others) adjust that tone map and never change the master (Camera Raw 18.7's is
bit-identical with each at ±50). RAWmakase keeps them in the edit and renders the master
with them, as without. Under `HDR-off`, the SDR rendition renders the change they make to
Camera Raw's, measured as one curve of luminance (`develop::sdr_rendition`), within the
ranges where that change is the same on every photo measured: Brightness −50 to +100,
Contrast −100 to +50, Highlights 0 to +100, Shadows −100 to 0 and Whites −100 to +50.
With any slider beyond them, or Clarity (a local operator) or Highlight Saturation
(`SDRBlend`) set, none renders under `HDR-off`, and the Basic panel's note says which
([record](records/hdr-stage1-results.md#sdr-rendition)). Values set while HDR is off
render nothing, as in Camera Raw. Range masks and Auto see the edit without them (and
always on HDR-off), so they change neither what a mask selects nor the master; while a
mask's overlay shows, and for the range pickers, Develop renders the HDR-off rendition
without them, so the overlay shows that selection. These edits' SDR previews render on
the CPU.

### Camera Raw SDR rendition

To match Lightroom Classic's SDR exports of HDR edits (#1733), RAWmakase offers an opt-in
**Camera Raw** SDR rendition (`model::hdr::SdrRenditionMode::CameraRaw`, default
`HdrOff`). It is an application and export preference — never saved in a photo's `Recipe`
or written to XMP:

- **Preferences > General > Develop > SDR rendition** chooses between `HDR-off` (default)
  and `Camera Raw` for Develop SDR previews, Reference View, Library previews/thumbnails,
  plain SDR exports, and gain-map bases.
- **Export dialog > File Settings > SDR Rendition** defaults to following the preference
  and lets each export or export preset override it (`HDR-off` or `Camera Raw`).
- **CLI** (`rawmakase render` and `rawmakase render-batch`): `--sdr-rendition hdr-off|camera-raw`
  (default `hdr-off`), plus per-job `"sdr_rendition"` in `render-batch` JSON lists; wired
  through `rawmakase_core::ExportSettings::sdr_rendition` and `export::job`.

**Algorithm (`develop::sdr_tonemap`).** Calibrated against Camera Raw 19.0.1 / Lightroom
Classic 16.0.1 in linear ProPhoto RGB on the pre-limit HDR master (before `HDRMaxValue`
roll-off and output color-space conversion):

1. A scale-invariant local spatial gain built from a 512 px whole-photo log2 luminance
   map (`local_tone::laplacian_base_cpu`) and 3×3 local linear guided upsampling
   (`local_tone::guided_upsample_ab`), driven by scene quantiles and a bounded
   `Highlights`/`Shadows` compression scalar so local detail is not double-boosted.
2. A 49-sample flat-field compression curve `f_flat([0, 8.0] → [0, 1.0])` in linear
   ProPhoto RGB with native `crs:SDRBlend` (Highlight Saturation, `-1..=1`): a linear
   blend between hue-preserving `RGBTone` (`-1`) and luminance-ratio scaling (`+1`).
3. Any measured `crs:SDR*` luminance sliders (`SDRBrightness`, `SDRContrast`,
   `SDRHighlights`, `SDRShadows`, `SDRWhites`) compose on top via
   `SdrRenditionTone::new_ignoring_blend`. Because `SDRBlend` renders natively, the Basic
   panel's SDR-settings note does not report Highlight Saturation as unrendered while
   Camera Raw SDR rendition is active (`SDRClarity` and out-of-range luminance sliders
   remain unrendered).

**Coverage and fallback.** Plain SDR exports (sRGB, Adobe RGB, ProPhoto RGB, with output
sharpening and watermarks), gain-map bases (sharing one pre-limit HDR master pass with
the HDR master via `render_hdr_and_camera_raw_sdr_with_filters`), Develop SDR previews
(SDR displays, "Preview for SDR display", Reference View, and Magnifier — using a cached
512 px whole-photo tone-map plan so 100% regions match Fit and export with no seams), and
Library previews/thumbnails all honor the mode. Library preview cache tags and built
Standard/1:1 preview identities mix in `SdrRenditionMode` for HDR edits only, so toggling
the preference refreshes HDR edits without invalidating ordinary SDR photos. HDR master
display on HDR displays, range-mask overlays/pickers, and Auto tone remain unaffected.

When an HDR edit cannot render its HDR master (`develop::check_hdr_master` refuses it),
plain SDR exports, Develop previews, Library previews, and the Basic panel's note fall
back cleanly to `HDR-off`: plain SDR exports report the refusal reason as a notice
(`Notice::SdrRenditionFallback` / `Noted::sdr_fallback`). Gain-map exports still require
a renderable HDR master and fail with the master refusal rather than falling back.

Develop shows the HDR master on a display with headroom ([Display](#display)) and
the SDR rendition everywhere else, and says which under the Basic panel's HDR switch,
with the reason when the master can't render.

## Display

**Coverage.** Light above SDR white has been seen on macOS (on a MacBook Pro XDR
display) and on Linux under Wayland (on Hyprland 0.57.2 with an NVIDIA RTX 3080 and an
OLED HDR monitor, #1703 / #1721), and on Windows 11 (Advanced Color, scRGB) with an
NVIDIA GeForce RTX 5090 and an HDR display, measured with a waveform scope reading the
composed desktop. Other Wayland compositors have HDR display paths tested only in code. Linux
under X11 has no HDR display path: an HDR edit shows its SDR rendition there, and the
Basic panel's note says the display shows no HDR. On every platform an HDR edit's
master renders for HDR export and its SDR rendition for SDR views and outputs, with
AI Denoise in both.

On macOS the window's surface is 16-bit float (`egui_wgpu::WgpuConfiguration`'s
`surface_format_selector`, from RAWmakase's egui fork until it is upstream), and its
Core Animation layer is tagged extended sRGB, so values above 1 are light above SDR
white. The interface keeps writing the same sRGB-encoded values it wrote before, so
it stays at SDR white. A display can show HDR when its potential headroom
(`maximumPotentialExtendedDynamicRangeColorComponentValue`) is above 1.05. The
window asks for EDR (`wantsExtendedDynamicRangeContent`) only while it shows an HDR
photo; until it does, macOS reports no current headroom.

On Linux under Wayland, the window's surface is 16-bit float only when an output
already shows HDR as the window opens (an output's image description, from the
color-management protocol, gives it headroom); an SDR display keeps the 8-bit
surface, and a display that shows HDR only later says HDR shows after RAWmakase
restarts. Wayland has no gamma-encoded extended sRGB, so the float surface is
linear extended sRGB (wgpu's `ExtendedSrgbLinear`), which the Vulkan WSI
declares to the compositor itself. The WSI holds the surface's color
management object for the swapchain's whole life, so RAWmakase can't declare
anything of its own: a second one is a protocol error that ends the connection.
egui still renders the same sRGB-encoded values, and the egui fork's last pass
decodes them to linear (`egui_wgpu::WgpuConfiguration::linear_float_surface`), so
the HDR preview needs no other encoding.

Where a compositor shows that surface's 1.0 decides the headroom and the black
level (`window_platform::display::wayland::SurfaceCalibration`). On Hyprland
0.56–0.57, an `EXT_LINEAR` surface's 1.0 lands at 80 cd/m² (whether Mesa omits
`set_luminances` or NVIDIA calls `set_luminances(0, 80, 203)`), while ordinary
sRGB windows on an HDR output are mapped to the monitor's `sdr_min_luminance`
and `sdr_max_luminance` (default 80 cd/m²). Those values are not exposed through
`wp_color_manager_v1` (Hyprland's HDR output description always reports 203 cd/m²
as reference white), so on Hyprland RAWmakase reads the window's monitor from
Hyprland's IPC socket (`j/monitors` and `j/clients`, `window_platform::display::hyprland`):
at startup `any_output_has_headroom` matches each `wl_output` v4 connector name
against `j/monitors` so an HDR output whose `sdr_max_luminance` already sits near
its peak keeps the 8-bit surface, and while running on a float surface the last
pass scales SDR white to `sdr_max_luminance` and lifts black to `sdr_min_luminance`
on HDR outputs (measuring headroom from `sdr_max_luminance`, and falling back to
80 cd/m² on SDR outputs or when IPC is unavailable). Hyprland `j/version` is also
read once (on a float surface) so Hyprland 0.58+'s `DST_REF / SRC_REF` scaling
for `EXT_LINEAR` surfaces accounts for drivers that declare scRGB reference
white 203 (NVIDIA's `set_luminances(0, 80, 203)` and Mesa 27.0+'s
`create_windows_scrgb()`) vs. earlier Mesa (which omits `set_luminances` and
uses Hyprland's default 80 cd/m² reference). Development builds of Hyprland
`main` that still report version `0.57.0` are treated as 0.57 until `0.58.0` is
tagged. Other compositors are assumed to anchor 1.0 to the output's reference
white, as the protocol's default luminances have it. A PQ output that names no
target luminance (nor a maximum of its own) shows no HDR. The headroom is read
from the window's surface's preferred image description on winit's own
connection and refreshed on `preferred_changed`, focus regain, or `RECHECK`
(2 s; moving between two HDR monitors with identical Wayland descriptions may
wait up to `RECHECK` or focus). Hyprland's `render:cm_auto_hdr` (which keeps
`colorManagementPreset` non-HDR in `j/monitors`) and `sdrbrightness` other than
1.0 (applied in encoded output space) are not followed. Light above SDR white on
Wayland has been verified on Hyprland 0.57.2 (NVIDIA RTX 3080, OLED HDR monitor,
#1703 / #1721); other Wayland compositors have not yet been checked on a real HDR
display.

On Windows the surface is 16-bit float when a display can show HDR as the window
opens, its HDR switch on or not (`DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2`'s
`highDynamicRangeSupported`, or before Windows 11 24H2 `advancedColorSupported`); a
PC with no such display keeps the 8-bit surface, and one connected later says HDR
shows after RAWmakase restarts. While the window's display has HDR off, the float
surface presents through its 8-bit format (egui-wgpu's `present_sdr`, set from each
read of the display, below): egui still renders to its float intermediate texture, and
the last pass copies it to the 8-bit surface as it is. When Windows reports HDR on,
the next frame reconfigures the surface to scRGB again, with no restart. From 0.5 to
0.7 the surface stayed scRGB with HDR off. On a GeForce under Windows 10 with HDR off,
0.5.0 to 0.7.0 flickered the whole screen while 0.4.12's 8-bit surface didn't (#1126).
An scRGB surface on an SDR desktop was the one change to how the window presents. The float surface is scRGB (wgpu's
`ExtendedSrgbLinear`, DXGI's `RGB_FULL_G10_NONE_P709`), decoded to linear by the same
last pass as on Wayland. With HDR on, scRGB's 1.0 is 80 cd/m², not the user's SDR
white, so the last pass multiplies by the SDR content brightness over 80 cd/m²
(`DISPLAYCONFIG_SDR_WHITE_LEVEL`) and the interface stays at SDR white; with HDR off,
Windows shows 1.0 as the display's white and nothing is scaled. HDR is on when the
display's DXGI output is in BT.2100 PQ (`IDXGIOutput6::GetDesc1`, as Microsoft's
guidance has it), and the headroom is that output's peak luminance over the SDR white.
Windows can use [display calibration data](https://learn.microsoft.com/en-us/windows/win32/wcs/display-calibration-mhc#supplemental-st2086-hdr-static-metadata)
to override the peak in the display's EDID when reporting `MaxLuminance`.

By default on Windows, Develop lets highlights above that peak through to the
composed desktop. The preview rolls off each linear sRGB channel toward the higher
of 256 times SDR white, the highest HDR limit an edit can have, and the reported peak
(`HdrDisplay::master_headroom`). That passes every color the signal holds unchanged: with
SDR white at 80 cd/m², PQ's 10,000 cd/m² is 125 times white, and Rec. 2020's red at that
level 208 in linear sRGB. Windows converts the composed desktop to the display signal
afterward and clips what it can't hold.
Preferences > General > Develop > HDR highlights restores the roll-off at the
reported headroom. Either way, that headroom determines whether a master is due
and what the clipping warning, histogram, readout and Basic panel report.

A display that can show HDR with its switch off says HDR is off in Windows' display
settings. A backend that presents a float surface only as plain sRGB (wgpu's OpenGL,
which RAWmakase falls back to where DirectX 12 and Vulkan don't start, or a Vulkan
driver without extended sRGB) says the graphics backend shows no HDR, on any
platform but macOS. Windows changes the switch and the SDR content brightness without a
message winit passes on, so a thread watches for Windows announcing them
(`window_platform::display::changes`): `WM_DISPLAYCHANGE` (a display's mode changed, HDR
switched on or off), which a hidden window of its own receives, and the registry keys
Windows writes for a display profile assignment, per user and system-wide, and each
display's `MonitorDataStore` key, which holds the HDR switch and the SDR content
brightness. The window reads its display again only after one of those, when it
reaches another display, or at its first frame, and the watcher wakes it to do so. A
display that can show HDR is also read again when the window gains the focus, as
Chromium does, since Windows documents no notification of the HDR switch or the SDR
content brightness and both are changed in another window. 0.5 and 0.6.0 read on a
timer instead (every two seconds whenever the window redrew). That was first suspected
for #1126's flicker, but reading only on changes didn't stop it. The timer is what the
window falls back to when a key can't be watched, and while its last read of the
display failed. DXGI is asked only about a display whose
advanced color info says it can show HDR (or when that info can't be read).
Measured in a virtual machine whose display shows no HDR: the interface on the scRGB
surface matches the 8-bit surface to two code values, and with SDR white and the
headroom forced, the HDR preview's light above white keeps its ratio to the
interface's white. On a real HDR display (2026-12-29, SDR white at 80 cd/m²) an edit's
highlights measured 2,600 to 3,000 cd/m² in the composed desktop; pushed further they
stopped flat at 3,372 cd/m² while the preview was held to the display's reported peak,
and go on past it now that it isn't.

While the display can show HDR, an edit with HDR on whose master renders is shown
as its master in Develop: in Fit, zoomed out, and
zoomed in to 100% or more, and in Before Only and on each side of Before/After and
Reference View, where each side shows its own settings' master or SDR rendition.

Where the GPU renders the master ([GPU preview](#gpu-preview)), the render worker
presents it with each SDR frame of the same view, drafts during slider drags
included: a render job asks for it at the headroom and marks due (`RenderJob::hdr`),
and the viewport draws it over the SDR picture it came with while the master is
still due at that headroom and marks (or unmarked while marks render). The status
line then says `GPU HDR`. Develop renders the view again when the preview headroom
changes by a tenth of a stop, the marks change, or a master becomes due or stops
being due (`Editor::follow_hdr_display`). Before's job compares its own inputs.

Elsewhere, and until a first GPU frame lands for a view, the CPU master shows
(`app::develop::hdr_preview`). Where the GPU presented the last view and its next
render is pending (after a headroom move, a pan, or a marks toggle), the viewport
waits for that GPU frame rather than starting a CPU master, showing the SDR
rendition meanwhile when the previous GPU master no longer matches (`Editor::cpu_master_needed`). A
whole photo is rendered on the CPU from a reduced copy of it at the size shown
(`develop::render_hdr_preview`); a
100% region (the part of the photo the SDR rendition renders at 100%, with its
margin) from the full photo, with the margin sharpening reads around it, so it is
that part of the full-size master (`develop::render_hdr_region`). AI Denoise blends
in the result the SDR rendition shows, partial or final, reduced with the photo for
a whole photo; each result renders the master again. The master is
converted to linear sRGB primaries, with negative values kept, as extended sRGB
keeps them. Each channel is rolled off to the preview headroom with the HDR
limit's roll-off and sRGB-encoded into a half-float texture. On macOS and Wayland
the preview headroom always follows the display's current headroom.

Each place a master can show is a slot: the edit's whole photo and region, and the
other side's. One worker renders them, the latest request of each slot only, the
edit's region first; asking a slot for something else (a pan, an edit, a new
headroom) cancels its render under way, and a result for anything but the slot's
latest request is dropped. A preview is drawn only while it matches the photo, the
settings, the part of the photo and the headroom (to a tenth of a stop) it was
rendered for; until then the SDR rendition stays. Zoomed in, the whole photo's
master shows under the region only with the region's, so a region still rendering
shows the SDR rendition's sharp region rather than a blurred master. A preview of a
view the frame didn't draw (a region after zooming out, a comparison closed, a
reference photo removed) is freed and its render cancelled when the frame ends; only
the edit's whole photo stays, to show again in Fit. While a master is due, the window reads the headroom again every two seconds,
since macOS changes it with the display's brightness without waking the window
(not on Windows, where the change is announced; see above).
Display changes are view changes, never edits.

**Preview for SDR display**, under the Basic panel's HDR switch while HDR is on, shows
the SDR rendition instead, as Lightroom's does: on every side of the viewport, with the
SDR rendition's histogram and readout, and without asking the display for EDR. It is a
view choice for every photo while RAWmakase runs (`ViewState::sdr_preview`), not part of
the edit: Camera Raw 18.7 writes no setting for it, and turning it on or off adds no
history step. An edit's SDR rendition settings (`crs:SDR*`, from Lightroom or Camera Raw)
are kept; the SDR rendition renders them within their measured ranges
([Two renderings of one edit](#two-renderings-of-one-edit)).

Beside the edit, the Basic panel's note also says what the other side shows, named
(Before or Reference), so a comparison of brightness says when one side is SDR.
Everything else shows the SDR rendition, and the Basic panel's note says why: the
camera's thumbnail, visualizations drawn into the render (the clipping warning where
the master doesn't judge it ([Clipping warning](#clipping-warning)), a
slider's Alt view, which judges the master itself ([Threshold view](#threshold-view)), Remove's spots), a monitor profile chosen in RAWmakase (it converts the SDR rendition
into device RGB, which has no extended range), the Library, other platforms, an SDR
display, and an 8-bit surface (when wgpu offers no float format). A failed render is
that edit's alone: its reason shows until the edit changes. The window asks for EDR
as long as a master is due, including while an edit's next preview renders, so the
display's headroom doesn't ramp down and up with every slider move. Where only the
CPU renders the master, slider drags wait for it, and the SDR rendition shows
meanwhile.

### GPU preview

`PreviewRenderer::render_hdr_to` (and `render_hdr_region_preview_to` for a 100%
drag preview) presents an HDR master's preview on the GPU, from the SDR rendition's
own samples, pyramid and caches, into a half-float texture of the view's HDR slot.
The develop pass's HDR variant (`develop.wgsl`, `V_HDR`) renders the scene tone
stage's HDR Whites and Blacks and the profile's finish (`CameraProfile::finish_hdr`):
an ordinary profile's look table and HDR tone curve; an HDR profile's hue and look
tables on overrange-encoded values and its curve on them, as the DNG SDK applies
them; and a look's table (on overrange-encoded values) and curve (`hdr_look`, on
its own encoding), then Contrast (`basic_tone::HdrContrast`'s table, top and slope)
and the tone curves (`HdrCurves`: Levels, the parametric curve and the master point
curve on `hdr_look`'s encoding, from the SDR port's own samples of the curves, then
each channel's curve), and
the color stage (the color mixer's grids looked up as `color_mixer::Lookup::Hdr`
looks them up, with Vibrance's fading value factors, band Luminance per channel by the
scene's level and Saturation's fade to gray,
then a look's RGB table on overrange-encoded values (`RgbTable::apply_hdr`) and color
grading in its HDR domain (`grade_hdr`); in black & white the gray, unclipped, comes
first, and the table and grading tone it, as in SDR). It writes linear ProPhoto unclipped; `present_hdr.wgsl` sharpens it on
sRGB-curve-encoded values with ProPhoto luminance, applies the limit, and encodes
extended sRGB held to the same preview headroom (`color::hdr_output::extended_srgb`,
which the CPU preview uses too). The HDR tone curve runs analytically on the GPU
(`HdrTone::Extended` in `look_encode`/`look_decode` space, matching the CPU); Whites'
gains are read as the CPU reads them.

It covers what `pixel_params::supported_hdr` accepts: a master that renders
(Exposure, Whites, Blacks, Shadows, white balance, Contrast, Levels and the tone
curves, channel curves included, the color stage, Color Grading, Texture, sharpening and what the SDR port samples), through
any profile and look whose HDR rendering is measured (`CameraProfile::hdr_tone`).
An HDR file's master renders from the pseudo-scene of its light, as `render_hdr`
renders it (`PreviewRenderer::render_hdr_file`): Exposure is a gain of the light baked
into the scene, so a new Exposure makes a new scene while every other change renders
from the one kept. Scenes are kept a size each, with stage caches of their own apart
from the SDR rendition's: Fit from the light reduced to twice its edge, as the CPU's
whole-photo preview reduces it, a 100% drag's preview from the light at its scale, and
100% from the full light. The post-crop vignette and grain, Defringe, Point Color, masks, and anything the SDR port leaves to the CPU
(`quality::HdrNotOnGpu`) give no GPU frame, and the CPU master is shown instead. Measured on an Apple M1 Pro
against `render_hdr` and `render_hdr_region` (`develop::gpu::tests`, run by the
"GPU matches CPU" workflow), with ordinary and HDR profiles, 3D tables, looks whose
curves end at white and below it, positive and negative Contrast, Levels, point and
parametric curves, channel curves, Saturation, Vibrance, the color mixer (band Luminance included), color grading, black & white, looks' RGB tables of every kind and amount, and Texture (neutral
colors, whose hue is undefined, left out of the color stage's comparison): the per-pixel stage agrees to 2×10^-4 of the value,
the presented texture to 1.3×10^-3 (half-float steps), at full size and in a
region, at headrooms 4 and 40, sharpened and not. An HDR file's master (a PQ ramp
from 2^-10 to 2^5 times white in four colors, at its own settings, Exposure +1, −0.7
and +0.5, limit 3, Rotate with a crop) agrees to 1.3×10^-3 at full size and in a
region, and a Fit's mean to 2% of the CPU preview's
(`presented_hdr_files_match_the_cpu_master`).

### Histogram and readout

With HDR on, Develop's histogram is the HDR master's (`app::develop::hdr_histogram`),
laid out as Lightroom Classic 15.6's: the left half is SDR, from black to graphics
white by the sRGB-encoded value as the SDR histogram bins its rendition; a solid line
marks graphics white, and the rest is four stops above it whatever the HDR limit,
with a dashed line at each whole stop and light past the fourth counted at the right
end (`rendered::HdrHistogram`, 32 bins a stop; measured on DSCF2959 at limits 2.3,
5.3 and 8). Channels
are the master's in linear sRGB primaries, as the preview shows them; bars of any
width are drawn as densities, so the two sections compare.

The histogram describes the edit, not the display, so it is measured wherever the
master renders, on an SDR display too: from a master of the whole photo 512 pixels
long, on a latest-only worker of its own, keyed by the photo and the settings as
the HDR preview is. A result for anything but the latest request is dropped; while
the next one renders, the last histogram of the same photo stays (another photo's
never shows), as the SDR histogram stays until its next render. Where the master is
refused (HDR off, an unmeasured adjustment) or hasn't rendered yet for
this photo, or failed, the SDR histogram shows, marked SDR, with the reason in its
tooltip. The master is measured while the histogram is hidden too, as the readout
falls back on it where no HDR preview shows.

The display's current headroom is applied only where the histogram is drawn, so a
change shows at once and renders nothing: what lies beyond it (all light above
white on a display without HDR, or while the window shows the SDR rendition) is
dimmed under a red bar, as Lightroom marks what the display can't show; on a
display with four stops of headroom or more, the last bar is marked so while the
light piled in it lies beyond the headroom, the whole bar wherever the headroom
falls in it. The last bar, which holds its bin and that light, isn't smoothed with
the bar before it and sets no scale, so light flattened at a four-stop limit, which
the conversion to sRGB primaries splits across the end, stays there. Wherever
the master judges the clipping warning, the highlight triangle lights only for light
past the histogram's four stops, by its channels in its linear sRGB primaries
(white when all three reach there; a neutral channel at the end, which the
conversion rounds a hair either way, doesn't count; a saturated ProPhoto color
flattened at a lower limit can still reach past them in one sRGB channel), as Lightroom Classic 15.6's lit white at Exposure +3.45 with an HDR limit
of 5.3 or 8 on DSCF2959, whatever the display's headroom: the triangle and the
headroom's mark are judged apart. Light short of four stops leaves it unlit, within
the display's headroom or beyond it, as light flattened at a limit of 2.3 did on
DSCF2959, and so does the SDR histogram standing in for the HDR one, as
Lightroom's did, though Adobe's
documentation says it lights yellow or red. A click or hover still shows its warning
([Clipping warning](#clipping-warning)). The shadow triangle works as in SDR.
While the clipping warning's highlights judge the master, the HDR section is tinted
as Lightroom Classic 15.6 tints it, faintly in the warning's colors: from white to the
display's headroom in its color for light the display shows, from the headroom to the
HDR limit in its color for light beyond it, in place of the dimming, and dimmed past
the limit, where no neutral light reaches (`hdr_sections`). Measured on DSCF2959 at a headroom of
one stop and none, HDR limit 2.3: about an eighth of the warning's color over the
histogram's background; clicking the highlight triangle off takes the tint away.

The RGB readout under the histogram reads the master too: from the HDR preview shown
there (its 100% region, or the whole photo, kept as half floats), otherwise from the
histogram's master of the edit as it is now; where the GPU's master shows, which
reads nothing back, from the histogram's. A channel up to graphics white reads as
its Melissa RGB percentage, one above it as its stops above white (`+1.3`), yellow
where the display shows it and red beyond its headroom or at the HDR limit.

### Visualize HDR

**Visualize HDR**, under the Basic panel's HDR switch while HDR is on, colors the
photo Develop shows (the edit, or Before alone; not the side beside it) by the stop
above SDR white its master reaches, as Lightroom's does: green up to one stop,
blue-violet up to two, yellow up to three, light blue beyond (`rendered::HDR_STOP_COLORS`,
Lightroom Classic 15.6's overlay colors measured on screen and converted to sRGB). Light at or below white is left clear,
so the photo shows through. A pixel's stop is that of its brightest channel in
ProPhoto primaries, as Lightroom judges it and as the threshold view colors it
(`rendered::hdr_highlight`), so a saturated color counts by its channel above white
and takes the same stop in both. The histogram marks each stop's section with the
same color along its foot. Like Preview for SDR display it is a view choice
(`ViewState::visualize_hdr`), never saved with the edit.

The overlay describes the edit, not the display, so it shows wherever the master
renders: on an SDR display, under Preview for SDR display, and over the GPU's master
or the SDR rendition alike. Where the GPU presents the master, it draws the overlay
into it, as it draws the clipping warning ([Clipping warning](#clipping-warning)).
Elsewhere it is the master rendered on the CPU by the HDR preview's
worker into slots of its own (`hdr_preview::Slot::OverlayWhole` and `OverlayRegion`),
as the preview renders it (the whole photo at the view's size, a 100% region at full
size), keyed as the master is but without the display's headroom, so a headroom
change renders nothing. While a 100% region's overlay renders, the whole photo's
shows in its place. Where the master is refused nothing is drawn, and the Basic panel's note says
why.

### Clipping warning

The clipping warning (J, or a histogram triangle clicked or hovered) of an edit with
HDR on whose master renders, while Preview for SDR display is off, judges the master
as a slider's threshold view does, as Lightroom Classic 15.6's does: each pixel whose
brightest channel of the master, in ProPhoto primaries, is above graphics white is
yellow where the display's headroom now shows it and red beyond it or flattened at
the HDR limit (`rendered::hdr_highlight`; Lightroom's colors measured on screen on
DSCF2959 and converted to sRGB: (254, 188, 0) and (255, 1, 2), which the readout and
the threshold view use too), and each pixel crushed in all three
channels, judged in Melissa RGB as in SDR, is blue. The warning and Visualize HDR
never show together, as in Lightroom Classic 15.6 (measured on DSCF2959 both ways):
turning either on turns the other off (J, the toolbar's button or a triangle's click
turns Visualize HDR off; Visualize HDR turns the warning off), and a triangle hovered
with Visualize HDR on shows its warning alone (`ViewState::toggle_clipping`,
`ViewState::set_visualize_hdr`). Under Preview for SDR display the warning is drawn
into the SDR rendition's frame, and Visualize HDR's overlay waits for a frame
without it. The rest is left clear, and the master
shows through: J no longer turns an HDR edit into its SDR rendition, whose render
then draws no warning of its own (`Editor::sdr_clipping`).

Like Visualize HDR's overlay, which it shares slots and a key with
(`develop::HdrMarks`), the warning describes the master, so it shows wherever the
master renders, on an SDR display too (all light above white red, as at headroom 1),
over the photo Develop renders (the edit, or Before alone); a side beside the edit
shows its SDR rendition's warning (`Editor::hdr_side_refused`). Its key carries the
display's headroom to a tenth of a stop, as the threshold view's does, while its
highlights are judged by it. Pixels outside the photo (a Transform or a panorama
without a crop) are left clear, in Visualize HDR's overlay too, as the threshold view
leaves them unclipped: the overlay's master marks them where it is made
(`develop::threshold_master`), so grain or sharpening lifting their white above
graphics white marks nothing. Where the GPU presents the master, it draws the marks
into it in the same pass (`PreviewRenderer::set_hdr_marks`, `present_hdr.wgsl`), as
`rendered::hdr_clipping_mark` marks each pixel, so they follow a slider with the
photo: the edit's render asks for them (`Editor::hdr_job`) and renders again when
they change, Visualize HDR included. The CPU's overlay isn't drawn where the master
drawn carries them over all of the part due, nor while the render bringing them is
asked for or runs where the GPU presented the view last shown (nor the CPU's master,
while a pending GPU render replaces a previous GPU-presented view),
nor over a photo drawn with marks of its own (a kept whole frame under a 100%
region not drawn yet, unless the CPU's master of the region covers it), whose marks
stand with the photo they mark until the region lands
(`Editor::cpu_overlay_needed`); likewise over a region the GPU marked that a failed
render left where it was. A master carrying other marks, stale ones after J is let
go, isn't drawn as the master at all (so turning J off briefly shows the clean SDR
rendition until the unmarked GPU frame lands). The GPU replaces marked pixels before
the viewport resamples them, as the SDR warning is drawn into its render, where the
CPU's overlay is blended after: at a zoom between Fit and 100%, a mark's edge pixels
may blend a little differently. Elsewhere (on an SDR display, with a device-RGB
monitor profile or 8-bit surface, or over the CPU's master) the CPU draws them over
the photo (`hdr_preview::marks`), about 0.7 s per frame at Fit on a 40 MP photo
where the GPU's add nothing to the master's 3 ms (Apple M1 Ultra, release build);
because each drag frame cancels the previous CPU overlay job, marks on the CPU
overlay path wait until a slider drag settles. Where Preview for SDR
display is on, HDR is off or the master is refused (`check_hdr_master`), the warning
is the SDR rendition's, as before.

### Threshold view

Holding Alt (Option) on Basic's Exposure, Highlights or Whites shows the threshold
view of an edit with HDR on as Lightroom Classic 15.6 shows it while its SDR preview
is off: black, and each pixel whose brightest channel of the master is above graphics
white in the readout's colors, yellow where the display's headroom now shows it, red
beyond it or flattened at the HDR limit (`rendered::HdrLight`). With Visualize HDR
on, the light takes its stop's color instead, as in Lightroom. Shadows and Blacks take
the master's channels at or below the Melissa threshold out of white, as in SDR. Each
pixel is lit or not, with no ramp. The corners a transform leaves outside the photo show
unclipped in both, as in SDR ([color pipeline](color-pipeline.md#display)), though
grain and sharpening take their white above graphics white in the master.

Measured in Lightroom on DSCF2959 and a synthetic sRGB TIFF: the view lit the same
pixels the clipping warning (J) lights in HDR, all of them, and nothing for a channel
that clips only in SDR. The boundary followed the display's headroom: at 1.3, 2.0 and
1.0 the same 33.7% of pixels were marked, 20.3%, 3.2% and 83.9% of them red. A channel
counts by its ProPhoto value, as Lightroom's HDR readout reads it: an sRGB red whose
linear sRGB red was 1.7 but whose ProPhoto red was 0.875 stayed black, and a pixel
whose red alone was above white was marked. HDR Limit 2.3 and 1.0 marked the same
pixels; a limit below the headroom wasn't tested, as that display's headroom stops at
the shortest limit, 1 stop. Preview for SDR display brings back the SDR rendition's
view, judged per channel, as here. Lightroom's HDR histogram stays live while the slider is
held; so does RAWmakase's, which measures the edit's master, never the view. The
view's frames are not judged in Melissa RGB, so the SDR histogram keeps the photo's
while it shows.

The view describes the master, so it shows wherever the master renders, on an SDR
display too (all light above white red, as at headroom 1). It renders the master as
the HDR preview does (`PreviewRenderer::set_threshold_hdr`). On the GPU the present
pass (`present_hdr.wgsl`) judges the limited master itself and writes the view into
the texture the viewport draws, in place of the photo, with nothing read back, as the
SDR view is presented. `threshold::view_hdr` is the reference: a render without a
display reads the limited master back and judges it on the CPU, and where the port
doesn't render the master, the CPU's (`render_hdr`, `render_hdr_preview`,
`render_hdr_region`) is judged. While it shows on an HDR-capable display, the window
keeps asking for EDR, so macOS keeps reporting the headroom it marks by; for the
highlights view, a headroom that moves by a tenth of a stop renders it again. The
Basic panel's note says what the landed view shows and what its colors mean. Where the
master is refused (Clarity above +50, say), the view judges the SDR rendition, and the
Basic panel's note falls back to its ordinary SDR presentation note.

## What the master renders

The pipeline is the SDR one up to the scene tone stage's output (S3), with these
HDR rules, each measured on Camera Raw 18.7's PQ output (synthetic gray ramps and the
HDR reference family):

| Stage | HDR rendering |
| --- | --- |
| S3 default | Identity from scene 0.5 up (`scene_tone::hdr_whites::IDENTITY_FROM`), with the default black point's toe below, whatever the sensor's white or the photo's maximum. SDR's shoulder to the white point is not applied. |
| Exposure | A gain before S3, as in SDR. |
| Whites | A measured gain over scene value (`scene_tone::hdr_whites`), the same at every sensor white and HDR limit. Negative Whites is the same at every photo maximum too (the gained curve RGBTone). Positive Whites is Camera Raw 19.0.1's closed-form gain `1 + A · S / (S + 1)` keyed on `S = 0.25 R + 0.50 G + 0.25 B` and applied before the default black toe (so it stretches the shadow key too, and keeps colors' saturation). Its amplitude `1 + A(w, L) = (1 + A₁₀₀(L))^(w^1.385)` with `A₁₀₀(L) = (4 / min(L, 2))² − 1` follows the photo's level `PhotoMeasures::hdr_whites_level` (from `hdr_whites_quantiles`: built-in lens vignetting and distortion crop when active, 3×3 median, non-flat 99th-percentile on the 128 px grid excluding flat/dark-noise cells, pre-median `hdr_whites_p01` narrow-DR lift, and Exposure) and plateaus from a level of 2 up. Renders across the full −100 to +100 range. |
| Blacks, default black | As in SDR, on values below 1; values above white are left alone. |
| Profile look table | An HDR profile's 3D table on overrange-encoded values, as the DNG SDK applies it; an ordinary profile's keeps the values above white it scales, its value looked up in the table's own encoding (an sRGB-encoded table's, as camera-matching profiles have, extended above white), and above scene value 1, past its last value slice, a linear table's hue shift fades out over two stops (`camera_profiles::HDR_TABLE_FADE`) rather than holding that slice's, which turned bright warm light yellow: channel by channel from the held result to the hue-unshifted one (its saturation and value scales kept), each channel at least 0.45 of the held one (`HDR_TABLE_FLOOR`), so no channel falls as the light brightens and brightness keeps its order through the curve after; an sRGB-encoded table (a camera-matching profile's, Monochrome ones among them) holds its top slice ([hue above white](records/hdr-stage1-results.md#hue-above-white)). An HDR profile's sRGB-encoded table looks up the sRGB encoding of the overrange-encoded value. |
| Profile tone curve | `camera_profiles::hdr_tone`: an HDR profile's curve by the DNG SDK's overrange rule; a curve that never brightens as the identity; any brightening ordinary curve follows itself up to the tangent point from `(1.0, 1.37255)` (`2.6425×` graphics white at scene white) onto its concave shoulder in `hdr_look::encode` space, then continues straight along that tangent line (C¹-linear above `~16.29×` white via `hdr_look::decode`), covering ACR3 and every camera-matching curve including Fujifilm HS20/HS30EXR. RGBTone, except an ordinary curve above white: each channel through it from white up, blended from RGBTone at half white (`hdr_tone::channels_above_white`), as RGBTone along the extension's rising slope turned warm light yellow ([hue above white](records/hdr-stage1-results.md#hue-above-white)). |
| Look table | A look's HSV table (Adobe Color's and the other Adobe Raw looks', RAWmakase Color's) after the profile's, on overrange-encoded values, as the DNG SDK applies an HDR profile's, unclipped. |
| Look curve | `camera_profiles::hdr_look`, after the profile's curve: the look's curve in an encoding that is sRGB's up to graphics white, C¹-logarithmic up to `KNEE` (~16.29 times white), and C¹-linear above `KNEE`. A curve that ends at white follows itself up to its largest lift, then runs parallel to the identity at that lift, at most 16 (so a curve that never lifts renders as the identity); one that ends below white continues along its slope there. A look whose curve is the identity (a `.cube` look's) applies none, so its light above 16 is not held there. RGBTone. |
| Look settings | A look's own sliders and settings (Lightroom's B&W and creative looks carry Contrast, Blacks, Exposure, Saturation, color mixer and parametric-curve settings) are added to the user's, as in SDR (`Recipe::with_profile_adjustments`), and render as those sliders do; one whose rendering isn't measured refuses the master, naming the look. A B&W look renders the black & white mix. |
| Profile Amount | As in SDR, the look's table, RGB table, curve and settings at that amount (`Enhanced::at_amount`), then rendered by the rules here. |
| Contrast | `develop::basic_tone::HdrContrast`, after the look, from the SDR Contrast curve at the photo's pivot (measured on the SDR rendering), in the look curve's encoding. Positive Contrast follows its curve up to its largest lift, then runs parallel to the identity at that lift; negative Contrast is its curve stretched in stops, its fixed point 1.671 times higher and white at 16. Above 16 positive Contrast adds a constant and negative continues along its slope. RGBTone. |
| Levels | RAWmakase's own (Camera Raw has none), after Contrast: as a point curve of its shape renders, as in SDR up to white and along its slope at white above it (none when the white point is below white). |
| Parametric curve | After Levels, RGBTone on the same encoding, its regions and splits laid over black to four stops above white (16); values above 16 are left alone. |
| Point curve | `color::hdr_curve::apply_master`, after the parametric curve: the master curve via Camera Raw's C1-smooth hue-preserving secant on `hdr_look::encode`'s C¹ log-to-linear encoding, as in SDR up to white; above the curve's last knot, straight along its natural-spline derivative there (the C¹-linear top branch of `hdr_look::decode` above ~16.29× white matches Camera Raw's high-slope ceiling without a separate hold heuristic). A curve whose last point is left of white continues along that slope from its last point, below white too, where SDR holds its value — including steep left-of-white curves. In an HDR edit the curve can have points above white, up to four stops (500 on Camera Raw's 0–255 scale, `color::curve::TOP`): Camera Raw's extended point curve, the same spline on the same encoding, held neither at white nor at 500 between its points. With HDR off the curve is cut at white. |
| Refine Saturation | `color::hdr_curve::apply_master`, on the master point curve from 0% to 100%: SDR's rule on the same encoded values — keeping the color's channel differences from before the curve around the Photoshop luma (`0.30 R + 0.59 G + 0.11 B`) of the per-channel curved color `[f(R), f(G), f(B)]`, without SDR's bound at white (with it light above white loses its color). |
| Channel curves | After the master curve: each channel's own curve on that channel of the look curve's encoding of ProPhoto RGB, by the master curve's rule, but light up to 16 times white isn't taken past that (`hdr_curve::HdrChannelCurve`); above it the curve goes on along its slope, or stays there when it was past it already. An identity curve leaves its channel alone. |
| Look's channel curves | After the user's channel curves (`tone::LookChannels`, docs/lightroom-profiles.md#channel-curves-in-looks): each of the look's Red, Green and Blue curves on that channel of the same encoding, by the rule of the look's curve above. An identity curve leaves its channel alone. |
| Saturation, Vibrance, the color mixer | The SDR grids of `develop::color_mixer`, after Contrast, the tone curves and Levels, as in SDR, on unclipped linear values ([The color stage](#the-color-stage)): looked up at the color's value up to 0.2 and at 0.2 above it; Vibrance's value change fades out from 0.5 to white; band Luminance, from −100 to +100, is looked up up to 0.5 and its value change applied per channel, fading out by the channel's scene level from 0.6 to white; negative Luminance is up to 1.2 times stronger as the color's brightest channel goes from 0.5 to white, and positive Luminance up to 1.5 times where the profile's curve brightens the color. |
| Look's RGB table | After the color mixer, as in SDR (`RgbTable::apply_hdr`): in the table's primaries, each channel is overrange-encoded (0 to 16 times white onto 0 to 1) before the table's own encoding and decoded after it, and what it encodes beyond 1 skips the table and is added back to its output in that encoding. `.cube` looks, Lightroom's creative looks and fitted Camera Looks' tables alike. |
| Point Color | SDR's swatches (`develop::point_color`), after the color mixer, on each channel taken into Color Grading's HDR domain (16 times white at 1) and back, clipping at 16 ([Point Color](#point-color)). |
| Color Grading | The SDR curves (`develop::color_grade_curves`), after the color mixer and a look's RGB table, on each channel taken into a domain that is the value itself in the deep shadows and 1 at 16 times white, u = x / (1 + 15x/16), and back ([Color grading](#color-grading)); above white each channel's change strengthened by up to a tenth of its log by three stops above white (`color_grade_curves::hdr_boost`). Above 16 the gain at 16. A look's split toning is a pass of its own, as in SDR. |
| Black & White | The SDR mix's gray (`develop::black_white`) looked up as the color mixer's, unclipped above white. |
| Defringe | After the color stage, before sharpening: SDR's operator weighted by the luminance range around each pixel and the color's chroma, and a band of bright, saturated blues losing chroma above white ([Defringe](#defringe)). |
| Calibration | As in SDR: a matrix on scene color before Exposure, and Shadows tint, which only reaches values below white. |
| Shadows | The SDR local tone operator (`develop::local_tone`) on scene values, unclipped: its gain at a pixel's base level as in SDR, before S3. |
| Highlights | Positive: the SDR operator's lift as for Shadows up to the stop under 1.5 stops below the sensor's white (log2 scene luminance at the recipe's Exposure: near graphics white at the photo's own exposure, under it when Exposure darkens the photo). Over that stop the lift `s·G` fades into `room·tanh(s^0.8·1.1·G / room)`, `room` being the distance to 0.1 stop under the sensor's white (`develop::hdr_highlights`), as Camera Raw's converges under a ceiling that moves with Exposure whatever the slider. Under that knee the rule's lift is held softly under the level the knee renders to (the rule itself up to half the room to it), and over the fade it rises to the saturated lift only where that is higher, so a brighter pixel never renders darker and nothing passes the ceiling. At +100, above white, it is 0.119 / 0.273 stop from Camera Raw (median / p95) on the validation photos and 0.102 / 0.199 on the holdout (the rule alone 0.190 / 0.700 and 0.116 / 0.351), and 0.055 / 0.065 with the photos 2 stops darker (2.330 / 2.499): at their own exposure still 2 to 4 times SDR's error below white ([record](records/hdr-stage1-results.md#highlights-and-shadows)). Negative: the SDR rule's pull unchanged. At −100, above white, it is 0.097 / 0.269 stop from Camera Raw on the validation photos and 0.155 / 0.231 on the holdout, at −50 0.049 / 0.155 and 0.083 / 0.121: 2 to 7 times SDR's error below white, with no bias on average (each photo's own strength; softer than Camera Raw's on night scenes), and its color within SDR's at the photo's own exposure. Both signs render though they miss the rule for refused controls ([decisions](records/hdr-stage1-results.md#decisions)). |
| Clarity | −100 to +50: negative Clarity (`develop::clarity`) runs after `GlobalTone` as Camera Raw 19.0.1's linear-light Gaussian blur of fast ProPhoto luminance (`L255 = 0.25 R + 0.50 G + 0.25 B`, σ = `0.01416` × long edge), blended in `sqrt(L255)` with post-Exposure shadow taper (`L255^(1/4)` smootherstep from `0.005` to `0.222`) and squared back to linear luminance (`L_out = ((1 − a_eff)·sqrt(L) + a_eff·sqrt(B))²`, with residual lens-vignetting alignment between the measurement copy and render, and no highlight taper or `+1.0 EV` lift cap in HDR); positive Clarity (`develop::clarity_rule`) runs on scene values up to +50. Above +50 it is refused (+75 and +100 miss on holdout). |
| Dehaze | −100 to +100: the SDR operator, with the photo's haze, unclipped, as in SDR (negative Dehaze uses Camera Raw 19.0.1's geometric slider law `p · (I_100 / p)^m`, transmission `t_100 = (1 − 0.86 d)^4.7`, and additive smoothstep-tapered Exposure-invariant veil floor `0.0295 · mean(Y / sensor_white)`). |
| Post-crop vignette | Darkening in Highlight Priority runs in S3 (`CurveSet::set_vignette`, keyed on `max(R, G, B) / 2^(exposure + camera_exposure)`) and in Color Priority runs in S4 (`CameraProfile::finish_hdr_with`, before the profile tone curve, `white = 1.0`), both with full `Highlights` protection; Paint Overlay (both signs) and Highlight/Color Priority lightening run after sharpening in `hdr_spatial_finish` on linear values, unclipped ([Vignette and grain](#vignette-and-grain)). |
| Grain | After the vignette: SDR's grain added to sRGB-curve-encoded values extended above 1, its strength going on above white and fading out by 16 times white. |
| Masks | Temp, Tint, Exposure, Shadows, Highlights, Clarity (−100 to +50), Dehaze (−100 to +100) and Texture through the same stages as their global sliders, weighted by the mask (negative Clarity composing multiplicatively at `0.75×` mask attenuation; negative mask Dehaze scaling at `1.25×` and clamping combined negative Dehaze at `−100`); Contrast below white only, Color fading out by white, Whites, Blacks, Saturation and Hue (at any Amount and overlapping), Sharpness and Noise on the encoded master; Point Tone Curves (0–200% Amount for `[0, 1]` curves, 0–100% for curves ending left of white) and Color Grading (at any Amount) sequentially per mask in linear ProPhoto RGB ([Masks](#masks)). |
| HDR limit | Each channel rolled off to 2^limit from 97% of it (`model::hdr::roll_off`), last. |
| Sharpening, resizing | On sRGB-curve-encoded values of the master's primaries, unclipped, with ProPhoto luminance; the limit applies after them. |

Lens corrections, geometry, noise reduction, AI Denoise, Red Eye, Heal and Clone, and Texture
work on camera samples before tone and render as in SDR.

### The color stage

Camera Raw 18.7's HDR renders of synthetic color patches (12 hues, saturations 0.3
to 0.9, 0.125 to 8 times white, a linear and the ACR3 profile curve) show:

- Hue and saturation changes don't depend on brightness. Saturation +100 multiplies
  saturation by 1.73–1.74 from 0.125 to 8 times white, and its value change (×1.15 at
  saturation 0.3) is the same at every brightness. Its SDR render gives 1.78 at 0.5,
  because SDR rolls off from there; the color mixer's grids, fitted on SDR renders,
  carry that roll-off at high values. An HDR master therefore looks them up at the
  color's value only up to 0.2 (`color_mixer::HDR_VALUE`) and keeps the change found
  there above it.
- Vibrance's value change applies below white and fades out by white (value ×1.06 at
  0.5, ×1.01 from 1 to 8); its saturation change does not.
- The color mixer's Luminance changes each channel below about white and not the ones
  above it: Luminance +100 of every band gives value ×1.67 at 0.5 and ×1.00 at 1, 2, 4
  and 8, where a color at white turns almost gray. An HDR master looks its change up at
  the color's value up to 0.5 (`color_mixer::HDR_LUMINANCE_VALUE`), so below 0.5 it is
  the SDR rendition's, and applies its value part to each ProPhoto channel by that
  channel's scene level (before the profile's curve, as the mixer's other changes change
  it): in full up to 0.6 (`color_mixer::HDR_LUMINANCE_FADE`), fading out to none at white.
  Its hue and saturation parts move to the other changes' lookup between 0.5 and white.
  Negative Luminance darkens bright colors just above white more than that: its change
  grows to 1.2 times as the color's brightest channel goes from 0.5 to white
  (`color_mixer::HDR_LUMINANCE_DARKEN`), and it renders down to −100. Positive Luminance
  is stronger where the profile's curve brightens a color: Camera Raw's HDR effect
  through Adobe Standard strengthens toward white where its SDR one rolls off, and
  through a linear profile it is the SDR one. Its change grows to 1.5 times as the
  color's scene luminance goes from 0.35 to 0.6, in proportion to how far the curve
  brightens the color's luminance, in full from half a stop
  (`color_mixer::hdr_luminance_lift`), and it renders up to +100.
- Black & White's gray is the mix's, unclipped above white.
- Calibration renders as in SDR: its matrix works on scene color, and Shadows tint
  fades out below white.

Measurements and validation: [color stage](records/hdr-stage1-results.md#color-stage).

### Vignette and grain

Camera Raw 18.7's HDR renders of gray tiles from 0.03 to 8 times white (a linear
profile, limit 8, each style at Amount −100, −50 and +50, and grain at 50 and 100)
show the SDR operators on unclipped light:

- **Darkening** in **Highlight Priority** runs in S3 (`CurveSet::set_vignette`,
  `PostCropVignette::darkening_gain_for` keyed on
  `max(R, G, B) / 2^(exposure + camera_exposure)`) and in **Color Priority** runs in S4
  (`CameraProfile::finish_hdr_with`, before the profile's tone curve, keyed on
  `white = 1.0`), matching Camera Raw's darkening and `Highlights` recovery in HDR across
  both tiles and photos. **Paint Overlay** darkening remains a linear output gain in
  `hdr_spatial_finish`.
- **Lightening** by Paint Overlay or Color Priority blends towards graphics white, so
  it darkens light above white (×0.89 at eight times white at a quarter of the way
  out); Highlight Priority blends the scene towards 14.4 (fitted: 13.5–15.2 at every
  level) through `pipeline::hdr_neutral_response` in `hdr_spatial_finish`.
- **Highlights** on a darkening vignette renders in both Highlight Priority (S3) and
  Color Priority (S4): on the six validation photos (`HP −30`, Highlights 0 to 100),
  HDR effect error over neutral is `0.007 / 0.037` stop below white (matching SDR
  `0.007 / 0.037`), shrinking from `0.005 / 0.023` to `0.001 / 0.009` stop above white
  at Highlights 100 (`CP −30, hl 50`: `0.005 / 0.020` below vs SDR `0.005 / 0.020`,
  `0.003 / 0.011` above).
- **Grain** is SDR's field added to sRGB-curve-encoded values extended above 1. Its
  spread there keeps going above white (0.89 of a quarter of white's at white, 0.79 at
  four times, 0.44 at eight), where SDR's fades by graphics white; it fades out by 16
  times white.

On the tiles RAWmakase renders every style's effect above white to a median 0.010
stop or less (p95 ≤ 0.07), and grain's spread to within 1% from a tenth of white up;
Highlight Priority −100 is further off in the frame's darkest tiles (p95 1.5 stops).
On the twelve validation and holdout photos (Adobe Standard), Highlight Priority −30's
effect is within ±0.06 stop of Camera Raw's in every ring from the centre to the
corners (its corner darkening −1.20 to −1.75 stops); Paint Overlay +30 with grain 40,
within ±0.02 (±0.08 on one Panasonic). The GPU's HDR preview leaves both effects to
the CPU master. Measurements:
[vignette and grain](records/hdr-stage1-results.md#vignette-and-grain).

### Point Color

Camera Raw 18.7 applies Point Color's swatches to an HDR master in the domain it
grades in ([Color grading](#color-grading)): each channel taken into u = x / (1 + 15x/16)
and back, where a swatch's shifts and ranges work as in SDR and channels clip at 1,
16 times white. On synthetic color patches from 0.125 to 8 times white:

- A Luminance shift is SDR's in u, so it lifts light above white far more than SDR,
  which clips there: Luminance +50 brightens an orange ×1.68 at a quarter of white,
  ×3.5 at white and ×6.1 at twice white, and ×3.8 and ×2.1 at four and eight times as
  the clip at 16 holds it.
- A color very bright in linear light has little saturation in u, so the swatch's
  saturation range stops selecting it: Hue +50 turns an orange 19° at white, 8° at
  four times white and 2–4° at eight.

`point_colors_hdr` renders that rule. On the patches its effect on luminance is
within a median 0.001 stop of Camera Raw's (p95 ≤ 0.10), and mean ΔE_ITP 0.4–1.3
(2.4 above white, for Luminance +50; RAWmakase's SDR Point Color on the same patches,
0.3–0.5). A master with Point Color renders on the CPU. Measurements:
[record](records/hdr-stage1-results.md#point-color).

### Color grading

Camera Raw 18.7 grades an HDR master with its SDR curves, but spreads the regions over
the HDR range: each channel is graded in u = x / (1 + 15x/16) and mapped back, so
16 times white grades as SDR's white does, whatever the HDR limit (limits 2.3, 4 and
8 render alike below the limit's roll-off). On a gray ramp from 2^−8 to 16 times
white:

- The shadows grade as in SDR, where u is nearly x.
- Highlights' tint and Luminance peak near three times white instead of at half of
  it, and much stronger in linear light: Highlights Luminance +50 brightens 2.8 times
  white ×1.60, where SDR's largest gain is ×1.15.
- Global's Luminance is a gain from the shadows to about 1.4 times white, then fades.
- Every lift and tint fades out by 16 times white; darkening keeps darkening up to it
  (Highlights Luminance −50: ×0.375 at 16).

`ChannelCurves::apply_hdr` renders that rule; on the ramp it gives Camera Raw's effect
to a median 0.000–0.008 stop under 24 settings. Above 16 a channel keeps its gain at 16.
Strong blue tints of saturated colors above white differ: Camera Raw lifts the lowest
channel there, which no per-channel rule does (up to 12 mean ΔE_ITP above white on the
synthetic patches; RAWmakase's SDR grading of the same patches is within 2). On the
twelve validation and holdout photos a split tone, a Highlights tint with Highlights
Luminance +30, and a Global tint with Midtones Luminance −20 score as the photos'
default renders do (median above white within 0.02 stop of the default's, mean
ΔE_ITP within 0.5). Measurements:
[color grading](records/hdr-stage1-results.md#color-grading).

### Defringe

Defringe renders in the master as Camera Raw 18.7's HDR Defringe was measured on
photos, not as SDR's (`develop::quality::hdr_defringe`). On the twelve validation and
holdout photos (Purple Amount 8 and Green Amount 4) Camera Raw's HDR Defringe departs
from its SDR one:

- below white it removes less than its SDR render (chroma kept ×0.67–0.74 where SDR
  keeps ×0.45–0.63 on the blocks it changes), and changes color along edges, leaving
  smooth and faint color alone; SDR's operator, by hue and chroma alone, also changes
  smooth areas and deep shadows Camera Raw leaves;
- above white it takes a band of bright, saturated blues its SDR render leaves alone:
  the Z 8 photo's sky with its brightest channel 4.5–6.5 times white (Oklab hue
  0.65–0.67, outside RAWmakase's Purple window) keeps ×0.51–0.56 of its chroma, and a
  Sony ARW's blues in the same band ×0.75–0.80; dimmer or paler blues keep it all.

So the master runs SDR's Oklab operator on each pixel (a color above white taken with
its brightest channel at white, then scaled back), weighted by the luminance range
within 4 pixels of the full photo (full from one stop) and by the color's Oklab chroma
(none below 0.015, full from 0.04); then a color in that band of blues (its brightest
Display P3 channel 4.5–6.5 times white, saturation above 0.55, Oklab hue 0.63–0.675)
loses half its chroma at Purple Amount 8, other Amounts by SDR's Amount curve. It runs
on the CPU after the color stage and before sharpening, the vignette and grain, as
SDR's Defringe precedes them; a region reads the window around it, so it renders as
that part of the whole. The GPU's HDR preview leaves it to the CPU.

On those photos the master's change scores a median 1.06 below white and 1.09 above
it, against 1.49 for RAWmakase's SDR Defringe against Camera Raw's SDR (the error over
the blocks either render changes most, relative to Camera Raw's change), and no photo
is worse than its SDR score by more than 0.2. On the blocks Camera Raw changes most it
keeps ×0.89 of their chroma where Camera Raw keeps ×0.68. The weights and the band were
fitted on these photos; no other photos have HDR Defringe captures.

With Black & White the master's Defringe is skipped, as Camera Raw 18.7's HDR
Defringe changes nothing under Black & White (SDR's precedes the mix and changes
fringes' gray). Before a look's table and grading toned black and white (#1187) it ran
on the gray, where it changed nothing either. Measurements:
[record](records/hdr-stage1-results.md#defringe).

### Masks

A mask's Temp and Tint, Exposure, Shadows and Texture are added to the photo's own
values in the stages that render the global sliders (white balance and Exposure on
the scene, the local tone map, Texture on the camera's samples), so in HDR they render
as those do: a mask over the whole frame renders the global slider's master
(`develop::quality::hdr` tests). Range masks (Color Range, Luminance Range)
select from the SDR rendition, as the mask overlay shows them, so the master adjusts
the pixels its SDR rendition adjusts. In Camera Raw 18.7's HDR renders of a
whole-frame mask on synthetic patches, a mask's Exposure and Texture render as their
global sliders do (median 0.000–0.001 stop), its Shadows +50 is 0.039 stop from the
global +50 (Camera Raw's mask curve, below), and Temp is a gain of the scene at every
level. RAWmakase's mask Exposure matches Camera Raw's to 0.001 stop and Texture
to the global slider's own error (0.027). Its mask Shadows was 0.061 stop off, twice the
global slider's 0.030, for want of Camera Raw's mask curve, which it now takes
(`masks::local::mask_tone`, below). Temp's strength is SDR's, as far from Camera Raw's
in SDR.

A mask's own operators render in the master where Camera Raw's HDR render of them
was measured and RAWmakase's comes as close to it as its SDR render comes to Camera
Raw's SDR one ([record](records/hdr-stage1-results.md#masks)):

- **Contrast**: SDR's mask curve on sRGB-encoded values up to white, and nothing above
  it (`masks::local::tone_hdr`), as Camera Raw renders it.
- **Color**: SDR's tint of the scene, in full up to a quarter of white and fading out
  by white on the pixel's brightest channel (`masks::local::color_hdr_strength`), as
  Camera Raw's stops tinting there.
- **Saturation** from −100 to +100 at any Amount (0–200%) and with overlapping masks:
  Camera Raw 19.0.1's PV2012 C1-smooth HSV/HSL operator on linear ProPhoto RGB,
  running after `ProfileLookTable` and before `ProfileToneCurve`
  (`masks::local::saturate_hdr`, `masks::local::desaturate_hdr`). Negative Saturation
  blends each channel toward the smooth HSL lightness; positive Saturation sums
  `mask_weight * amount * saturation` across overlapping masks and boosts chroma around
  the smooth HSV value with red/skin-tone protection on `[−60°, 45°]`, a quadratic
  shadow rolloff below `1/16`, and a smooth exponential cap
  `1 − (1/6) exp(−3 ln 2 · (u − 5/6))` above `u = 5/6` at every brightness. The SDR
  rendition keeps SDR's Oklab operator.
- **Hue** from −180° to +180° at any Amount (0–200%) and with overlapping masks: Camera
  Raw 19.0.1's `sqrt(Rec. 2020)` Rodrigues rotation around `(1, 1, 1)/√3` conserving
  `R + G + B` (`masks::local::hue_hdr_accum`), running right after Mask Saturation and
  before `ProfileToneCurve`. Both HDR and SDR cap each mask's `mask_weight * amount` at
  `1.0` (`accumulate_hdr_hue` in HDR; `accumulate` and GPU `load_delta` in SDR), partial
  weights blend linearly in `sqrt(Rec. 2020)` space in HDR, and overlapping masks combine
  symmetrically by chord length
  `n = 2 |sin(θ/2)|`. Level-independent across stops above white; verified at Amount
  100–200% and overlapping `+30° + +60°` on validation and holdout photos.
- **Sharpness and Noise**: SDR's operators on the master's encoded values, as global
  sharpening is; they change detail, not tone.
- **Whites**: Camera Raw's HDR mask Whites, a gain over brightness of one measured
  shape (`scene_tone::global`'s `HDR_MASK_WHITES_SHAPE`) times 0.874 of the largest
  change SDR's mask curve makes at that setting, still rising at 16 times white where
  SDR's curve falls.
- **Highlights**: the global slider's operator (the saturating lift for positive, the
  SDR rule's pull for negative), at the mask's value through Camera Raw's mask curve
  (`masks::local::mask_tone`, which a mask's Shadows takes too: ±25, ±50 and ±75 apply
  about 0.32, 0.59 and 0.81 of ±100), in SDR and HDR; the mask's Amount scales the value
  before the curve and a partial weight after it
  ([record](records/hdr-stage1-results.md#mask-highlights)).
- **Blacks**: Camera Raw 19.0.1's per-channel ProPhoto RGB affine transform in
  `f(x) = (sqrt(max(x, 0) + 1/256) - 1/16) / (sqrt(257/256) - 1/16)` (`masks::local::blacks_hdr`),
  running in the color stage after the profile tone curve, Contrast, global curves, Color
  Mixer, Black & White gray conversion and a look's RGB table, and before global Color
  Grading and per-mask Point Curves / Color Grading (matching SDR's `masks::local::blacks_sdr`,
  which uses the same slope `k(s)` in sRGB-encoded ProPhoto RGB). White (`x = 1`) stays fixed;
  negative Blacks crushes shadows and brightens above white, positive Blacks lifts shadows
  and pulls down above white, overlapping masks sum before `k(s)`, and `Amount` scales the
  slider directly (`k(-s) = 1 / k(+s)` across `−2..+2`). Matches Camera Raw 19.0.1 to
  `0.0001 / 0.0004` stop above white across all eight synthetic patch settings (`−100..+100`)
  and `0.0028–0.0053 / 0.0045–0.0116` stop above white across twelve validation and holdout
  photos ([record](records/hdr-stage1-results.md#wave-2-refusals-measured-and-implemented-2026-12-26)).
- **Point Tone Curves** (Amount 0–200% for curves ending at white, within the global
  point-curve bounds): master (`MainCurve`) and channel (`RedCurve`/`GreenCurve`/`BlueCurve`)
  curves run in `hdr_curve::encode` space via `hdr_curve::apply_master` (with Refine
  Saturation 0–100%) and `HdrPointCurve::evaluate_scaled` (capped at `hdr_curve::CEILING`),
  matching Camera Raw 19.0.1 in HDR (`0.001–0.005` stop median above white on six photos
  at Amount ≤ 100%). Above Amount 100%, `ToneCurve::scale_for_mask` replicates Camera Raw
  19.0.1's `[0, 255]` integer-knot resampling (2-point `[0, 1]` curves anchored at black
  stay 2-point lines; all other curves form `g = scale(a − 1)` and resample `g(f(x))` at
  16 evenly spaced integer-rounded knots `x_k = 17·k / 255` into a refitted natural cubic
  spline) for both SDR and HDR (`0.002–0.016` stop median above white across twelve photos
  at Amount 150–200%). Curves ending left of white render up to Amount 100% (including
  steep ones) and stay refused above Amount 100%.
- **Color Grading** at any Amount (0–200%): runs after the mask's point curves in linear
  ProPhoto RGB (and after Black & White conversion, as in SDR), grading each channel in
  the normalized HDR tone-curve encoding `u = hdr_look::encode(x) / hdr_look::encode(16)`
  (`ChannelCurves::channel_hdr_local`, with `Highlights` fitted in log-gain space,
  `Global` composed after the three-way `Shadows/Midtones/Highlights` pass, and
  `luminance_hdr_local` scaling positive Highlights Luminance by `peak_ratio^0.80` when
  Blending/Balance widen Highlights), extrapolating gains linearly in `u` with
  `CorrectionAmount` and blending linearly once per mask by the spatial mask weight
  (`0.004–0.016` stop median above white across twelve validation and holdout photos at
  Amount 150–200%).

A Curve that ends left of white at Amount above 100%
refuses the master by name. A mask's Clarity renders where both the masks' own Clarity
and, with the photo's and a look's own, every pixel stays from −100 to +50, the global
slider's range: positive masks add to the photo's in the global slider's stage, while
negative masks compose multiplicatively with Camera Raw's 0.75× mask attenuation
(`clarity::combined_neg_alpha`). The check is conservative, taking each mask's Clarity
at its Amount as reaching every pixel. A mask's Dehaze renders across the full −100 to
+100 range, and up to +100 alone or combined with the photo's and look's own, overlapping
masks added: negative mask Dehaze on RAW/HDR files scales by Camera Raw's `1.25×` factor
and clamps the combined negative total at −100 (`SceneTone::apply_dehaze`), while positive
mask Dehaze adds to the photo's in the global slider's stage and above +60 grows up to
1.1 times at +100 (`scene_tone::hdr_mask_dehaze`), past +100 continuing along
`haze::omega_hdr`'s last segment. A masked master renders on the CPU.

## What is refused

`model::hdr::check_recipe` refuses the master, not the edit, when the edit uses
something without a measured HDR rendering: a negative conversion (its positive is a
print, [negative conversion](negative-conversion.md#limits)), Clarity above +50,
a mask's Curve that ends left of white at Amount above 100%, a mask's Clarity outside
−100 to +50 (alone or with the photo's own), a mask's
Dehaze above +100 (alone or with the photo's own), an ordinary profile curve that ends
below white or lacks a concave shoulder tangent, and a look that sets any of
these ("Clarity above +50, which the look sets, …"; Adobe
Vivid's Clarity +10 and Adobe Landscape's Highlights −12 render). The edit stays valid and keeps HDR on, so nothing is downgraded:
its SDR rendition renders all of it, and the reason is shown where the master is
asked for.

## HDR files

An HDR file opens in Develop as an HDR edit ([the design](records/hdr-stage4-design.md)).
These files qualify:

- a TIFF, PNG, JPEG XL or AVIF whose CICP (in the file or its ICC profile) says PQ,
  HLG or linear light, at full range, in BT.709, BT.2020 or Display P3 (RAWmakase's
  own HDR exports among them), or in [other primaries](#other-primaries-and-curves)
  ITU-T H.273 gives chromaticities for, and a JPEG XL in custom chromaticities;
- a HEIC whose `nclx` or ICC profile `cicp` tag says PQ or HLG (at full range) in
  BT.709, BT.2020, Display P3 or the [other primaries](#other-primaries-and-curves),
  with a matrix (from `nclx`, or from the HEVC SPS VUI when `nclx` is absent, falling
  back to MIAF's BT.601 default when VUI omits it) of BT.709, BT.601 or BT.2020's
  non-constant luminance, on macOS and where libheif decodes it ([HDR HEIC](#hdr-heic));
- on macOS, and where libheif decodes it, a HEIC with a gain map over an SDR base:
  an iPhone's own (Apple's auxiliary image) or an ISO 21496-1 `tmap`
  ([HEIC gain maps](#heic-gain-maps));
- a TIFF of 32-bit float samples, through an ICC profile without CICP whose curves
  are the identity (Photoshop's 32-bit documents), or without a profile, read as
  linear sRGB primaries; 1.0 is graphics white. Integer samples with such a profile
  stop at graphics white, so they open as SDR files;
- a TIFF of 32-bit float samples through an ICC matrix profile with curves, an sRGB
  or Adobe RGB one say, whose curves are formulas or a gamma
  ([other primaries and curves](#other-primaries-and-curves));
- a JPEG or JPEG XL with an ISO 21496-1 gain map over an SDR base, or a JPEG with one
  described by Adobe's earlier `hdrgm` XMP, whose light the map reconstructs and whose
  base stays its SDR rendition ([Gain-map files](#gain-map-files)).

A PNG's own cICP chunk counts as its CICP and takes precedence over its ICC profile,
as the PNG specification says; the `png` crate reads it, checking its CRC. A
narrow-range cICP and an APNG are refused for Develop, HDR or not.

Its light (`camera_data::HdrLight`: linear ProPhoto, 1 = graphics white, signed) is
decoded exactly, in f32, by `HdrOutput::decode`, the inverse of the HDR export's
encoding. The image's own pixels are its SDR rendition: graphics white at 0.926 and
brighter light rolled off into white, as the Library shows it, which Develop's SDR
path renders through the rendered-file pseudo-scene. That SDR rendition is
RAWmakase's; Camera Raw's for these files is not measured.

A new HDR file starts with HDR on (`Recipe::for_new_rendered`), at the fewest whole
stops of limit whose roll-off starts at or above its peak
(`model::hdr::limit_containing`). A saved edit keeps its own settings; one that says
nothing of HDR, a Lightroom edit made before, reads HDR off, as it did when HDR
files didn't open.

Its master renders through the same stages as a raw's HDR master
(`develop::render_hdr`), from the HDR pseudo-scene of its light
(`develop::rendered::scene_from_light`), through the Embedded profile with a linear
curve (`CameraProfile::for_hdr_light`), which renders in HDR as the identity. The
pseudo-scene inverts what those stages render a scene as at a new file's settings,
DNG RGBTone fashion: the scene tone stage's HDR white curve at Whites 0, the identity
from 0.5 up and within 0.0015 stop of it below. At the file's own settings the
master is its light again, exactly from 0.5 up and within 0.0001 stop below, and
within 1e-5 of a pixel's brightest channel, the precision of the color matrices
the stages convert through, as a raw master's do; negative channels render as 0, as
no HDR master renders them. An edit without a profile renders with the Embedded
one. Exposure is a gain of the
light, applied before the pseudo-scene. That is how Camera Raw 18.7 renders a PQ
TIFF it opens as an HDR edit: its light at the file's settings, and Exposure ±1 and
+2 as gains of it at every level ([HDR files](records/hdr-stage1-results.md#hdr-files)). The master takes crop, straighten, Rotate and Flip, sharpening and
resizing as a raw's does, and then the limit, and the SDR rendition's sliders, which
never change it (measured on raws; for HDR files the same is assumed). Anything else
refuses the master by name (`model::hdr::check_hdr_file`); the edit keeps it, and its
SDR rendition renders it.

Still refused, as Develop refused every HDR file before:
- HEIC gain maps on Windows, which open as their SDR base, and the HDR HEICs and
  HEIC gain maps listed under [HDR HEIC](#hdr-heic) and
  [HEIC gain maps](#heic-gain-maps);
- HDR in XYZ primaries (CICP 10) or unspecified ones, float samples through a curve
  given as a table or through a profile of tables, and a CICP's camera transfers
  (BT.709's and its kin) beside float samples.

The Library shows them with graphics white as white and says why.

### Other primaries and curves

**Other CICP primaries.** HDR in primaries other than BT.709, BT.2020 and Display P3
decodes as theirs does, its transfer first, then a matrix to linear ProPhoto
(`hdr_output::CicpPrimaries`): the primaries' and white's chromaticities as ITU-T H.273
gives them, their white adapted to D65 by Bradford, then ProPhoto as the three gamuts
go there, unclipped. Those are BT.470 System M (4) and System B and G (5), SMPTE 170M
and 240M (6, 7), generic film (8), SMPTE RP 431-2's DCI-P3 with its own white (11) and
EBU Tech. 3213 (22). Their white comes out neutral, and HLG's system gamma works on
their own luminance. Built from the published chromaticities of BT.709, BT.2020 and
Display P3, the same construction gives those gamuts' own matrices to 2e-4. A PNG's
cICP of DCI-P3 PQ and of EBU Tech. 3213 HLG decode to the light encoded, within its
16-bit steps.

A JPEG XL whose codestream gives its color as enum values (not an ICC profile)
decodes by those: its primaries and white, BT.709, BT.2020 and Display P3 as their
gamuts, and any others, DCI-P3's and custom chromaticities among them, by the same
construction. The profile jxl-oxide makes of the encoding isn't used for HDR: its
`cicp` tag names P3 primaries as DCI-P3 whatever their white, so a Display P3 file
would decode 5% too red. Lossless PQ in Display P3 and DCI-P3 and HLG in custom
chromaticities (EBU Tech. 3213's) decode to the same light as a PNG of their signal
whose cICP names those primaries, to 1e-4. BT.709's or BT.2020's primaries with another
white (DCI's, illuminant E) decode with that white too. Until #1048 they opened as
BT.709 or BT.2020 with D65's white, their colors off by more than 2%; an edit of one
renders its corrected colors. Only PQ and HLG are read so: jxl-oxide names no linear
encoding by `cicp`, and a linear JPEG XL has always opened as an SDR file.

**Float samples through curves.** An ICC profile's curves describe 0 to 1. Float
samples beyond 1 decode exactly where the curve is a formula: an ICC parametric curve
(types 0 to 4) or a gamma (a one-entry `curv`), continued past 1 by its own formula
and mirrored below 0, as extended-range spaces such as Apple's extended sRGB and
scRGB continue sRGB's. 1.0 through the curve is graphics white. A CICP of sRGB's
transfer or of the gammas 2.2 and 2.8 names the curve, as ICC puts a `cicp` tag before
the profile's curves. Then the profile's colorants convert to linear ProPhoto. On
sRGB and Adobe RGB float TIFFs this gives each sample its formula's light to 1e-4. A
curve given as a table, which says nothing past 1, and a profile of tables stay
refused.

### HDR HEIC

RAWmakase has no HEVC decoder ([dependencies](dependencies.md)), so an HDR HEIC's
light decodes exactly only where the system's decoder gives its signal back as coded,
converted to RGB by the file's matrix and range and nothing else. Its color is that
of its ICC profile when it has one, which then describes the pixels, an `nclx` beside
it (or, when `nclx` is absent, the HEVC SPS VUI color description in `hvcC`, or MIAF's
default BT.601 when VUI omits the matrix) giving only how they convert to RGB
(ISO/IEC 23008-12); without a profile, the `nclx`'s. So a profile's `cicp` tag names
its HDR, an `nclx` or HEVC SPS VUI beside it gives the matrix, and an HDR `nclx` or
HDR VUI must say the same HDR as the profile.

- **macOS:** ImageIO decodes the file into a color space of its own, CoreGraphics'
  space of its CICP (`kCGColorSpaceITUR_2100_PQ` and the others) or one of its
  profile, and RAWmakase draws it into a bitmap of that same space, which
  CoreGraphics leaves as it is. On `tests/data/formats/hdr-*.heic`
  (scripts/make-hdr-heic-fixtures.py: flat patches of known 10-bit signal, PQ and HLG
  in BT.2020, PQ in Display P3 and in DCI-P3, and PQ in BT.2020 named by a profile's
  `cicp` beside an `nclx` and alone) it gives back every patch to within one code
  value. Drawn into CoreGraphics' BT.2020 PQ space instead, the DCI-P3 and profiled
  files' patches move by 280 to 332 codes.
- **Linux and other systems:** libheif converts by the matrix itself; the same
  fixtures are checked where it is installed (CI's Arch job). libheif 1.23 gives back
  every patch of the profiled files to within one code value too.

The signal then decodes as any HDR file's does, by BT.2100, in f32, and its Library
preview is RAWmakase's tone map. Refused for Develop:
- **"HDR"** on Windows, whose decoder (Windows Imaging Component with Microsoft's
  extensions) isn't checked, and CI's Windows runners have no HEVC extension to
  check it with; without an `nclx` when the HEVC SPS VUI cannot be parsed from `hvcC`
  (or tiles disagree on it); with a profile without a `cicp` tag of PQ or HLG at full
  range beside an HDR `nclx`, which then describes SDR pixels; with a profile whose
  `cicp` says other primaries or another transfer than an HDR `nclx` or HDR VUI; and
  in XYZ or unspecified primaries;
- **"HDR matrix N"** for an `nclx` or HEVC SPS VUI matrix that isn't one: constant
  luminance (10, 13) and ICtCp (14).

### HEIC gain maps

On macOS, and on Linux and other systems where libheif decodes HEIC, a HEIC with a
gain map opens as an HDR edit, its base its SDR rendition and its light the map at
full weight, as for [gain-map files](#gain-map-files) (`raster::heic`). The system
decoder decodes the map with the image: ImageIO as its auxiliary data
(`kCGImageAuxiliaryDataTypeISOGainMap` or `HDRGainMap`), libheif by the map's item
from the same file, its one grey channel as coded or RGB by its own matrix and range,
at 8 bits. The map is in the image's stored frame and turns with its `irot` and
`imir`. Two forms are read, the first when
a file has both:

- **ISO 21496-1:** a `tmap` item whose `dimg` references are the primary image and
  the map, as iPhones write since iOS 18. Its data is a version byte (0) and the ISO
  21496-1 metadata, read and applied as a JPEG's is.
- **Apple's own:** the primary image's auxiliary image of type
  `urn:com:apple:photo:2020:aux:hdrgainmap`, as iPhones wrote from iOS 14. It applies
  as Apple's [Applying Apple HDR effect to your photos](https://developer.apple.com/documentation/appkit/applying-apple-hdr-effect-to-your-photos)
  says, the formulas written out in `gain_map::Formula::Apple` and
  `gain_map::apple_headroom`:
  - the headroom, from the maker note's tags 33 and 48, is 2 raised to stops on one of
    four lines (−20 × t48 + 1.8 or −0.101 × t48 + 1.601 when t33 is below 1, else
    −70 × t48 + 3 or −0.303 × t48 + 2.303, the first of each where t48 is at most
    0.01), at least 0;
  - the map's sample is Rec. 709-encoded: it is made linear by that transfer;
  - each channel of the base, linear in its own primaries, becomes
    `base × (1 + (headroom − 1) × sample)`.

  An Apple map is applied only as its documentation calls it valid: with
  `HDRGainMap:HDRGainMapVersion` in the XMP describing it and both maker-note
  values, read from the file's own items as it was opened. Without them, or with a
  headroom of 1 (no stops), it isn't applied and the photo opens as its SDR base, as
  it did before; nothing about such a map refuses the photo. ImageIO renders Apple's maps its own
  way (a synthetic map decoded at full headroom comes out 0.3 to 0.4 stop darker
  than the documented formula gives above white), so the documentation, not ImageIO, is the reference.

A map smaller than the base (an iPhone's is half its size each way) is spread over it
between its samples' centres, as for JPEG. Refused for Develop, by reason:
- **"damaged gain-map"**: a `tmap` not over the primary image and one other, a map
  that isn't an HEVC picture or grid, larger than the image or not its shape, whose
  data isn't all in the file or whose pictures, as their SPS code them, take the image
  beyond 150 MP (checked before the decoder is asked for it), or that the decoder
  doesn't decode to its header's size in 8-bit grey or RGB;
- **"version N gain-map"**, **"HDR-base gain-map"** and the other refusals of ISO
  21496-1 metadata above, and **"alternate-color gain-map"** for a `tmap` in the
  alternate's color space, which its own `colr` describes;
- **"cropped HEIC gain-map"**: an image its `clap` crops, which the map, of the whole
  picture, isn't checked against.

Checked on synthetic files ImageIO writes (scripts/make-heic-gain-map-fixtures.swift):
an Apple map against the documented formulas written out in the test, a turned one
against the same file unturned, and an ISO 21496-1 one against ImageIO's own decode at
full headroom (0.02 stop, 0.032 at the darkest pixel). libheif 1.23 (on macOS, and on
Arch Linux, where the tests run) decodes both fixtures' maps to ImageIO's own
samples, all 768 of each, and the same checks pass with it; a grey picture coded at
limited range and at full range decodes the same in both.

Windows doesn't read HEIC gain maps, and the photo opens as its SDR base. Windows
Imaging Component's HEIF extension gives a gain only as a pixel format of the whole
image (`GUID_WICPixelFormat8bppGain` through `IWICBitmapSourceTransform::CopyPixels`,
at the size the image is asked for), which its documentation says only recent iOS
photos have: Apple's map, resampled by a filter it doesn't name, not the map's own
samples, and no ISO 21496-1 `tmap`. CI's Windows runners have no HEVC extension, so
no decode there could be checked either.

### Gain-map files

A JPEG or JPEG XL with an ISO 21496-1 gain map opens as an HDR edit too
(`raster::gain_map`). That covers RAWmakase's own gain-map exports, libultrahdr's
Ultra HDR, and Adobe's and Apple's ISO form. The reader mirrors the exports
([Gain maps](#gain-maps)):

- **JPEG:** the base carries the APP2 version marker naming ISO 21496-1 and an MPF
  index. The index's first secondary image whose own APP2 segment holds the metadata
  is the map.
- **JPEG XL:** the container's `jhgm` box holds the metadata and the map's
  codestream.
- **JPEG, XMP only:** Adobe's earlier gain-map format (`hdrgm` 1.0, which Lightroom and
  Camera Raw wrote before ISO 21496-1 and Android's Ultra HDR 1.0 adopted). The base's
  XMP says `hdrgm:Version="1.0"`, and the MPF index's first secondary image whose own
  XMP holds `hdrgm` metadata is the map. A file with both forms is read by its ISO
  metadata, as libultrahdr reads it. Ultra HDR's GContainer directory isn't read:
  its writers must write the MPF index too.

`hdrgm` metadata is read as Android's Ultra HDR 1.0 specification lists it: the
image's own properties (those of each top-level `rdf:Description`, not of a resource
nested in one), from the map's XMP packet and the extended packet it names
(`xmpNote:HasExtendedXMP`), whose chunks must be there and fill it once. Each value is
an attribute or an element of text alone, one for every channel or an ordered array
(`rdf:Seq`) of three such items; an `rdf:Bag`, an `rdf:Alt` or an item holding
anything but text is refused:
`GainMapMin` (0 when absent) and `GainMapMax` in stops, `Gamma` (1), `OffsetSDR` and
`OffsetHDR` (1/64 each), `HDRCapacityMin` (0) and `HDRCapacityMax`, and
`BaseRenditionIsHDR` ("False"). It applies by the same formula as ISO 21496-1's, at
full weight, always in the base's color space: the map's own profile isn't used. The
capacities only weigh the map for a display, so they are checked, not applied.

**The light** is the authored HDR rendition, reconstructed at the map's full weight:
what a display with the alternate rendition's whole headroom shows. No display's
headroom is read, so the light is the same on every monitor and in every export.
The steps:

1. The base is decoded through its ICC profile to linear light in its own primaries,
   where 1 is its white, taken as graphics white.
2. Each channel becomes (base + base offset) × 2^gain − alternate offset. The gain is
   interpolated in stops between the map's minimum and maximum by the map's sample,
   raised to 1/gamma.
3. The result goes to linear ProPhoto through the profile's colorants.

A single-channel map applies one gain to all three channels, a three-channel map one
each. A map smaller than the base is interpolated bilinearly between its samples'
centres, the edges held, as a GPU samples a texture. This matches how libultrahdr's
encoder makes one: each sample is the average of its block. libultrahdr's own
decoder samples corner-aligned instead.

**The SDR rendition is the base,** decoded exactly as the same JPEG or JPEG XL
without its map: the Library shows it, and Develop's SDR rendition and SDR exports
render it. That makes it the authored SDR rendition at neutral settings, not
RAWmakase's tone map. A catalog edit made before gain maps were read keeps its
settings, HDR off included, and renders as it did. New files start as HDR edits,
with the same defaults, master and refusals as the other HDR files above;
`HdrSource::gain_map` records the provenance.

**What is read.** Everything is read with bounds: segment, MPF, box and metadata
lengths are checked against the file, and the map's size against its header.
Refused for Develop, by reason (the Library shows the base):

- **"damaged gain-map".** Any of these:
  - a short or truncated payload, or a zero denominator;
  - a maximum below its minimum, a gamma not above 0, or an offset outside 0–1;
  - gains or headrooms beyond 16 stops;
  - no MPF index, or one that points outside the file or at no map with metadata;
  - a map larger than its base, or of another shape beyond a map sample's
    rounding;
  - a map that doesn't decode, or decodes to a size other than its header's;
  - for `hdrgm`: no `GainMapMax` or `HDRCapacityMax`, a value that isn't a number, an
    array of two or more than three, an offset below 0, a capacity below 0, or a
    maximum capacity not above the minimum.
- **"version N gain-map":** a minimum version above 0, in the base's marker, the
  metadata or the JPEG XL bundle, or an `hdrgm:Version` other than 1.0, in the base's
  XMP or the map's.
- **"HDR-base gain-map":** the base is the HDR rendition, by its flag (ISO's, or
  `hdrgm:BaseRenditionIsHDR="True"`) or because its headroom is at or above the
  alternate's.
- **"alternate-color gain-map":** the map applies in the alternate's color space,
  which an ICC profile or color encoding of its own describes.
- **"grey gain-map"** and **"table-profile gain-map":** a grey base, or a base whose
  profile converts through tables, which give the map no linear RGB to apply in.
- **"turned JPEG XL gain-map":** a JPEG XL whose base or map codestream is turned.
  Which frame the map is in is not settled for JPEG XL. A JPEG's map is in the base's
  stored frame and turns with its EXIF orientation.
- **"compressed gain-map":** a `jhgm` box compressed in `brob`.

A JPEG XL whose own samples are HDR opens by them as above, whatever map it carries.

**Checks.**

- RAWmakase's own gain-map exports of synthetic ramps reopen with the master's
  luminance: median 0.005 stop for both JPEG and lossless JPEG XL, worst 0.03 and
  0.015. That is the map's 8-bit steps; the single-channel maps carry luminance, and
  color is the base's.
- libultrahdr 2.0.2's own Ultra HDR file (Display P3 base, three-channel map the
  base's size) opens with the light libultrahdr decodes at full headroom, to 0.019
  stop on the checked pixels: median 0.004 and p95 0.014 over the image.
- With a quarter-size map, libultrahdr's corner-aligned sampling differs from
  RAWmakase's by a median 0.08 stop on that steep ramp.

## HDR export

An export with **HDR** on (the Export dialog's HDR rows for TIFF and JPEG XL, `ExportSettings::hdr`,
`rawmakase render --hdr-export`) writes the edit's HDR master instead of its SDR
rendition. The encoding is captured with the job (`export::job::prepare`) and never
reads the display or the editor. Gamut and transfer are separate choices
(`color::hdr_output`):

| Transfer | File | Graphics white |
| --- | --- | --- |
| PQ (ST 2084) | 16-bit TIFF | 203 cd/m², absolute; signal 0.5806 |
| HLG (BT.2100) | 16-bit TIFF | 203 cd/m² on HLG's 1,000 cd/m² reference display: the inverse OOTF (system gamma 1.2 on the gamut's luminance), then the OETF; signal 0.75 |
| Linear | 32-bit float TIFF | 1.0, as Photoshop's 32-bit documents |

PQ and HLG are also written as 16-bit JPEG XL (`export::jxl`), lossy at the Export
dialog's quality or, with Lossless checked, lossless (`ExportSettings::jxl_lossy`,
`render --jxl-quality`). The header names the primaries (JPEG XL's enumeration: P3 is
11 there, 12 in CICP) and the transfer, with the tone mapping's intensity target
([below](#hdr-metadata): the content's brightest light for PQ, 1,000 cd/m² for HLG),
and the file is a container with `Exif` and
`xml ` boxes. A file beyond codestream Level 5's limits declares Level 10 in a `jxll`
box, as cjxl's do: a lossless HDR export (its 16-bit samples need wider modular
buffers than Level 5 allows), and any export with a side longer than 262,144 pixels
or more than 2^28 pixels. Settings saved before JPEG XL could be lossy read as
lossless; new ones start lossy.

- **Lossy:** `jixel` encodes a VarDCT frame in XYB at libjxl's distance for the quality
  (`cjxl`'s mapping: 90 is distance 1, the default 92 is 0.82), at its fast effort.
  XYB holds absolute display light and the header only says which signal to decode
  it to. jixel reads PQ input correctly. Its 0.5.7 release took HLG input for
  normalised scene light, which decoded about two stops dark; 0.5.13 applies the
  OOTF, but its HLG is not yet checked against libjxl's. So an HLG export is given
  to it as the PQ of its light on HLG's 1,000 cd/m² reference display, and its
  header, checked against the one RAWmakase writes for that frame, is replaced with
  one that says HLG. The 45 MP Z 8 photo is about 9.1 MB at quality 92; libjxl's decoder gives back
  its light to a median 0.006 stop above white (p95 0.03) for PQ and 0.002 stop for
  HLG ([record](records/hdr-stage1-results.md#codecs)).
- **Lossless:** jixel's port of libjxl's fast lossless encoder encodes the frame, and
  RAWmakase writes the image header in place of jixel's, which has no tone mapping,
  checked first as the lossy one is. Lossless files are large (193 MB for the same
  photo, as large as its 16-bit TIFF). Releases up to 0.9.0 encoded lossless frames
  with `zune-jpegxl` 0.5.2, which loses bits in a long run of identical samples after
  noisy content ([etemesi254/zune-image#511](https://github.com/etemesi254/zune-image/issues/511)):
  a lossless export of a grainy photo with a flat area, such as a black border, could
  be written as a file no decoder reads. That holds for SDR as well as HDR: on a
  synthetic 45 MP photo with a black lower part, ±2 codes of grain at 8 bits was
  enough (±1 was not), and ordinary grain at 16 bits. Such files can't be repaired;
  they need exporting again.

JPEG XL also exports SDR, in 8-bit sRGB only, lossy or lossless as HDR is.

jxl-oxide (RAWmakase's own JPEG XL reader too) converts a lossy file's XYB light to its
primaries after clipping it, in BT.709 primaries, to the intensity target. A wide-gamut
HLG export's saturated highlights near 1,000 cd/m² therefore read back clipped there,
and some of its pixels as NaN, as they do from libjxl's own lossy HLG files; libjxl's
decoder doesn't clip them.

Gamuts: Rec. 2020, Display P3 and Rec. 709, all D65 (Bradford from the master's D50).
Out-of-gamut channels clip at 0, and each channel is held to the HDR limit again in
the output gamut. The ICC profile (`color_management::hdr_profile`) is ICC v4 with
the gamut's colorants and a `cicp` tag naming primaries and transfer; EXIF's
ColorSpace is Uncalibrated.

An HDR export needs an edit with HDR on (otherwise it is refused, not exported as
SDR) and is a TIFF or a JPEG XL (linear light a TIFF only). An SDR export of an HDR edit is its SDR rendition. HDR
exports go through the export queue as SDR ones do: staged to a temporary file beside
the target, which a cancel or a failure removes, and committed whole.

### HDR metadata

Each HDR format gets the light-level metadata it has a field for, measured from the
exported pixels, and nothing it would have to invent:

| Export | Written | Not written, and why |
| --- | --- | --- |
| JPEG XL, PQ | Intensity target: the brightest channel of the 16-bit samples written, in cd/m² (the content light level MaxCLL, CTA-861.3), or of their light in BT.709's primaries if that is brighter; at least 203 cd/m², at most 10,000; rounded up to the header's half float. `min_nits` 0, `linear_below` 0, absolute (not relative to the display) | JPEG XL has no field for a mastering display or for MaxFALL |
| JPEG XL, HLG | Intensity target 1,000 cd/m²: HLG's reference display, which decoders' inverse OOTF is defined for, so the decoded light stays BT.2100's | As PQ |
| TIFF (PQ, HLG, linear) | The ICC profile's `cicp` tag | TIFF and ICC v4 have no standard tag for content light level or a mastering display |
| Gain-map JPEG and JPEG XL | ISO 21496-1 headrooms (above) | ISO 21496-1 has neither; the base is SDR |

The intensity target is ISO/IEC 18181-1's upper bound on the image's luminance. It
was 10,000 cd/m² for every PQ export, cjxl's default and PQ's limit; with the
content's own light, a decoder that tone maps (libjxl, `djxl --display_nits`) maps
from where the photo's light stops rather than from 10,000. BT.709's primaries are included because
jxl-oxide clips a lossy file's light to the target in them before converting it to
wider primaries; a saturated P3 or Rec. 2020 color can be brighter there than in any
of its own channels, and this way jxl-oxide clips no light below 10,000 cd/m² at
the target (it still clips channels that are negative in BT.709, colors outside it,
as it did before). The light a lossy file decodes to
doesn't depend on the target: jixel and libjxl code XYB in absolute luminance (255
cd/m² is 1). HLG keeps 1,000 cd/m², because libjxl's HLG OOTF takes the target as the
display's peak and another value would change the decoded light.

Checked with libjxl 0.12 on a CC0 Z 8 photo (45 MP, HDR on at limit 4, Display P3
PQ): `jxlinfo` reads an intensity target of 2,422 cd/m² from both the lossless and
the quality 92 export. Read independently from the same pixels' PQ TIFF (`tifffile`
and ST 2084's EOTF), its brightest P3 channel (MaxCLL) is 2,297 cd/m² and its
brightest BT.709 channel 2,421, which the header's half float rounds up to 2,422.
`djxl` decodes the lossless export to the TIFF's light (to 0.001 cd/m²) and the
lossy one to it within 0.0035 stop above white at the median (p95 0.035), per pixel.
An HLG export of the photo reads 1,000 cd/m².

No mastering-display color volume (SMPTE ST 2086) is written: none of these formats
has a field for it (PNG's `mDCv` and AVIF's `mdcv` would, but RAWmakase exports
neither in HDR), and a photo has no mastering display to describe. MaxFALL is not
computed, as nothing would hold it.

### Watermarks

A watermark goes into the HDR master before it is encoded
(`watermark::Ready::apply_hdr`), placed, scaled and turned by the same code as in the
SDR export, for the master's size, which is the SDR rendition's. Its colors are sRGB
at graphics white: a white mark is 1.0 in linear light (203 cd/m² in PQ, HLG signal
0.75), never the peak, so it looks as it does in the SDR export instead of glowing
over the photo's highlights. It is blended as the sRGB SDR export blends it, in sRGB's
primaries and encoded values, with the sRGB curve continued above white (and its
linear segment below 0 for colors outside sRGB): where the master is within sRGB and
white, a marked pixel is the sRGB export's, and a partly transparent mark or a text's
antialiased edge weighs the photo as it does there. (Blending in linear light would
make a 60% white mark over black 0.6 of white instead of the SDR export's 0.32.) Over
light above white a partly transparent mark lets the light through as the blend
says: half-opaque white over 6× white is 2.88× white. Pixels the mark doesn't cover
keep their exact values. A gain-map export marks both its SDR base (exactly as the SDR
export) and its master, so the map between them keeps the mark at graphics white.
Each HDR format is checked on synthetic photos: the decoded light under an opaque
white mark is graphics white within 0.001 in PQ, HLG and linear TIFFs and lossless
JPEG XL, 0.05 (median) lossy, and in a gain-map JPEG's reconstruction at full
headroom.

### Gain maps

A JPEG export with HDR on writes a gain map (`export::gain_map`, ISO 21496-1) instead
of HDR pixels: the base is the edit's SDR rendition, exactly the SDR JPEG export's
pixels and metadata, and the gain map turns it into the HDR master on a display with
headroom. The map is one 8-bit channel the base's size, computed in the base's color
space (sRGB primaries, linear) from luminance as log2 of (HDR + 1/64) / (SDR + 1/64),
between its minimum and maximum over the photo, gamma 1. The base's headroom is 0 and
the alternate's that of the photo's brightest pixel, log2 of its luminance: a viewer shows
the map in full from that headroom on, and a share of it below. Until 2027-01-01 it was the
HDR limit, and a display that could show all of the photo's light but not the limit's dimmed
the photo. Camera Raw 17.5 and 18.0 write the photo's own too: four exports at limits of 4
and 8 say 2.89 to 3.66 stops, within 0.2 of their brightest pixel's luminance. The SDR rendition's
sliders (`crs:SDR*`), which Camera Raw's base follows, render in the base as in SDR exports,
where they render. The file is laid out as libultrahdr writes it: the base
with an ISO 21496-1 version marker and an MPF index, then the map's grayscale JPEG with
the metadata in APP2. A gain map's gamut is the base's, Rec. 709.

Since 2026-11-14 the JPEG also carries the same metadata as Adobe's gain-map XMP
(`hdrgm` 1.0, which Android's Ultra HDR 1.0 adopted), for readers that know only that
form: older Android releases, Chrome and Lightroom builds. Before, only ISO 21496-1 was
written. The base's XMP packet, the edit's metadata when it has any, gets
`hdrgm:Version="1.0"` and a GContainer `Container:Directory` listing the base
(`Primary`) and the map (`GainMap`, with its length in bytes); these stay in the
standard packet when the rest moves to ExtendedXMP. The map's own XMP, before its ISO
APP2 segment, holds `GainMapMin`, `GainMapMax`, `Gamma`, `OffsetSDR`, `OffsetHDR`,
`HDRCapacityMin`, `HDRCapacityMax` (the ISO base and alternate headrooms) and
`BaseRenditionIsHDR="False"`. Each value is the ISO field's own rational
(1/65,536 units) written as a decimal, so a reader gets the same numbers from either
form; ISO 21496-1 stays the authoritative one, and the one RAWmakase and libultrahdr
read when both are there. A JPEG XL gain map has no `hdrgm`.

A JPEG XL export can carry the same gain map (the Export dialog's "As a gain map over
the SDR rendition", or `--hdr-export gain-map` to a `.jxl`): the base is the 8-bit
sRGB SDR JPEG XL, and a `jhgm` box (libjxl's gain-map bundle) holds version 0, the
ISO 21496-1 metadata, no alternate color encoding or ICC profile (the map applies in
the base's color space), and the map's grayscale codestream. Both are lossy, at the
same distance, as a gain-map JPEG's map has its quality, or both lossless. RAWmakase
writes the bundle itself around jixel's codestreams. For the Z 8 photo at
quality 92 the file is 10.3 MB (74 MB lossless), and the lossy map is within 2 of its
256 codes at p95 (0.03 stop). libjxl 0.12's `jxlinfo` reads the box as a version 0
bundle with its 61-byte metadata and the map's codestream, and `djxl` decodes the base
and the map. No viewer checked applies a JPEG XL gain map: macOS ImageIO and Chrome
show its base, exactly the SDR export's pixels. Its ISO 21496-1 reconstruction is
checked by the interoperability harness instead, at several display headrooms
([JPEG XL interoperability](records/hdr-jxl-interop.md)).

libultrahdr 2.0.2 (`ultrahdr_app`) reads the Z 8 reference photo's gain-map export
(2048 px) as Ultra HDR with this metadata, and its decode at full headroom matches
RAWmakase's own reconstruction to 0.002 stop and the master above white to 0.006 stop
median (p95 0.022). Deep shadows carry the 8-bit JPEG base's quantization (p95 0.4
stop below 0.05 of white).

The `hdrgm` XMP was checked on the same photo's gain-map export (2048 px, HDR limit
+3) and on a copy whose two ISO 21496-1 URNs are made unrecognisable in place, so
readers can only use the XMP:
- exiftool 13.36 reads the base's `hdrgm:Version`, the directory (`Primary`, `GainMap`
  and its length, which matches the MPF entry), and the map's nine values as written;
- libultrahdr 2.0.2 reads both files as Ultra HDR with the same metadata (content
  boost 0.315 to 9.72, capacity 1 to 8, offsets 1/64), and decodes them to identical
  linear half floats;
- macOS 27.2's ImageIO, which Preview uses, gives the copy its gain map with the same
  values and an HDR decode at headroom 8, pixel for pixel the one it gives the file
  with both forms (within 0.0013 stop of libultrahdr's above white, median);
- RAWmakase opens a synthetic export through its `hdrgm` XMP with exactly the light
  its ISO 21496-1 metadata gives (`export::gain_map_input_tests`).

Checked with an independent reader: the Z 8 reference photo's PQ Display P3 export,
decoded by `tifffile` and the ST 2084 EOTF, scores against Camera Raw's own PQ TIFF
exactly as the master does (median 0.061 stop above white), and the master and the
decoded export agree to 0.003. libjxl 0.12's `jxlinfo` reads the JPEG XL exports' header
as written (P3 or Rec. 2100 primaries, PQ or HLG, intensity target), and `djxl`
decodes the lossless PQ export to exactly the TIFF's 16-bit samples.

JPEG XL PQ, HLG and gain-map exports pass `scripts/jxl-interop.py`, an opt-in harness
that exports synthetic fixtures and CC0 photos through the export queue and decodes
them with libjxl 0.12, jxl-oxide 0.12.6, macOS ImageIO and Chrome 156
([record](records/hdr-jxl-interop.md)):
- headers and boxes are as written above;
- the light comes back as BT.2100 defines it: to 0.0005 stop (p95 above white)
  lossless, and 0.01 stop at quality 92 after a 4× area reduction;
- a gain map's base is exactly the SDR export;
- the map's reconstruction follows ISO 21496-1 at every headroom checked, to 0.043
  stop (p95).

Decoder limits that are not the files':
- ImageIO renders saturated HLG colors its own way, as it does the same signal from
  libjxl's own file;
- ImageIO ignores the intensity target;
- jxl-oxide clips a lossy frame's saturated wide-gamut colors;
- Chrome maps HDR images to SDR in canvases.
