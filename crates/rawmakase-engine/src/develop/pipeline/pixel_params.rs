//! The per-pixel stage's inputs, flattened for the GPU port in `gpu/develop.wgsl`.
//! Recipes with a camera profile are ported (every photo has one once resolved); the
//! rest return `None` and render on the CPU, which stays the reference.
use super::{Camera, CurveSet, Source, camera_stage};
use crate::camera_profiles::CameraProfile;
use crate::develop::local_tone::LocalToneMap;
use crate::model::recipe::Recipe;
use std::ops::Range;
use std::sync::{Arc, Mutex, Weak};

/// Named slots of the parameter array and their ranges in it. `wgsl_prelude` turns them
/// into `P_*` index constants for the shader.
pub(crate) mod slot {
    use crate::develop::slots::slots;

    slots! {
        CAMERA: 9,
        // `Camera::clip`, each channel's.
        CAMERA_CLIP: 3,
        // A scanned negative's conversion (`negative::Inversion::gpu`): on, black &
        // white, the film base's log2, the black point in base-2 units, the stretch,
        // the white and the scale, then 1 for a rendered file and the tables that
        // render its linear values (`rendered::gpu_tables`); 0 when off.
        NEGATIVE: 19,
        WB: 3,
        HUE: 5,
        HUE2: 1,
        HUE_WEIGHT: 1,
        PROFILE_SCALE: 1,
        CALIBRATION: 9,
        SHADOW_TINT: 1,
        EXPOSURE: 1,
        // The scene tone stage's white curves (`GlobalTone::gpu_curves`), its SDR
        // negative-Whites L255 transfer, its default black and its blacks curve, or -1
        // each.
        SCENE_WHITE: 1,
        SCENE_NEG_WHITES: 1,
        SCENE_DEFAULT_BLACK: 1,
        SCENE_SHADOW_BLACK: 2,
        SCENE_BLACKS: 1,
        // For masks' Whites: its curves (`gpu_mask_table`), or -1; and
        // `GlobalTone::gpu_keys`. (Mask Blacks runs analytically in the color stage.)
        SCENE_TABLES: 1,
        SCENE_KEYS: 6,
        // A print's curve (`GlobalTone::gpu_print`), prepared on the CPU: paper black,
        // toe end, pivot, lift, knee and curvature; all 0 without one.
        SCENE_PRINT: 6,
        // Global Dehaze slider amount (`SceneTone::dehaze`).
        DEHAZE: 1,
        // Dehaze's haze model (`scene_tone::Dehazing`): its density's table, or -1, the
        // grid's size, scale, and Exposure-0 negative veil floor, the airlight at the
        // render's Exposure, and whether the haze is for an SDR rendered file (1) or
        // RAW/HDR (0).
        HAZE: 6,
        HAZE_AIR: 3,
        HAZE_RENDERED: 1,
        LOOK: 5,
        ENH: 5,
        ENH_CURVE: 1,
        // RAW SDR Saturation (applied before `LOOK`/`ENH`), pre-tone-curve Vibrance
        // grid offset (applied after `LOOK`/`ENH`, before `TONE`), and pre-tone-curve
        // HSL `[sliders_offset, pos_sat_table_offset, lum_table_offset]` (applied
        // after `RAW_VIBRANCE`, before `TONE`), or 0 / -1.
        RAW_SATURATION: 1,
        RAW_VIBRANCE: 1,
        RAW_HSL: 3,
        // An HDR master's look channel curves (`tone::LookChannels`): their samples,
        // or -1 each.
        ENH_CHANNELS: 3,
        // The profile's tone curve: its points, and how many.
        TONE: 1,
        TONE_COUNT: 1,
        // 1 when the SDR profile stage applies that curve, 0 for a print, which leaves
        // it out (`CurveSet::print`).
        PROFILE_TONE: 1,
        // 1 for SDR rendered files using PV2012's profile tone operator, else 0.
        RENDERED_TONE: 1,
        LOCAL: 1,
        LOCAL_SIZE: 2,
        LOCAL_SCALE: 2,
        LOCAL_A: 3,
        SHADOWS: 3,
        HIGHLIGHTS: 3,
        // Combined global pixel-level contrast curve (`local_tone::LocalToneMap::pix`).
        PIX: 3,
        // Positive Clarity's base and pixel curves (`local_tone::LocalToneMap::clarity_pos`),
        // and optional 1×1 local Laplacian base grid offset (`MapGrid::clarity_base_at`, or -1).
        CLARITY_BASE: 3,
        CLARITY_PIX: 3,
        CLARITY_MAP: 1,
        // The photo's global rule at full strength: the curves (as SHADOWS) of Shadows
        // +100, Highlights −100, Shadows −100 and Highlights +100, for masks
        // (`local_tone::LocalToneMap::rule`).
        RULE: 12,
        // Full-strength pixel-level contrast curves in `RULE`'s order, for masks
        // (`local_tone::LocalToneMap::rule_pix`).
        RULE_PIX: 12,
        // How Shadows and Highlights act together, for masks (`local_tone_rule::Pair`):
        // the four unit curves' extremes in `RULE`'s order, then Shadows' and Highlights'
        // blend fractions for each sign combination, then the four uniform log2 shifts.
        // All 0 without one: nothing is blended or shifted.
        PAIR: 16,
        // An HDR master's positive Highlights near and above white
        // (`hdr_highlights::HdrHighlights`): 1, its ceiling and its knee, or 0 for none.
        HDR_HIGHLIGHTS: 3,
        BASIC: 1,
        LEVELS: 3,
        // The measured parametric curve's table, or -1 (see `parametric::curve`).
        PARAMETRIC_LUT: 1,
        MASTER: 1,
        REFINE_SATURATION: 1,
        CHANNELS: 3,
        MIXER: 1,
        // `black_white::gray_grid`, or -1.
        GRAY_GRID: 1,
        // `ColorMixer::saturation_gray`: how far colors fade to their luminance.
        SATURATION_GRAY: 1,
        // `ColorMixer::gray_source`: its grid, or -1.
        GRAY_SOURCE: 1,
        // Point Color: table offset and number of swatches (see `point_color::params`).
        POINT: 2,
        // A look's RGB table: samples offset, dimensions, divisions, gamma, gamut and
        // amount, then the matrices into its primaries and back.
        RGB: 6,
        RGB_INTO: 9,
        RGB_BACK: 9,
        // Color grading: gain tables and samples (see `color_grade::ColorGrade`).
        GRADE: 2,
        ADJUST: 1,
        DEFRINGE: 2,
        DEFRINGE_RANGES: 4,
        // Masks (see `masks::local`): how many, weight words per pixel, their deltas,
        // per-mask Color Grading gain curve offsets (-1 when unused), the local
        // curve header offset (-1 when no active mask carries curves), and their
        // lights' table (`masks::light`, -1 when no active mask has one).
        MASKS: 1,
        MASK_WORDS: 1,
        MASK_DELTAS: 1,
        MASK_GRADES: 1,
        MASK_CURVES: 1,
        MASK_LIGHTS: 1,
        // The masks' Point Color table (-1 when no active mask has swatches): 1 when one
        // shows its selection, then each mask's swatches' offset and number.
        MASK_POINTS: 1,
        EXPOSURE_EV: 1,
        LOCAL_WB: 6,
        LOCAL_TONE: 1,
        // The masks' Contrast pivot.
        LOCAL_PIVOT: 1,
        GLOBAL_SH: 2,
        // An HDR master's (`pixel_params_hdr`): the Whites gains offset over log2 scene
        // value (`GlobalTone::hdr_gains`, or -1 for SDR), followed by the profile's HDR
        // tone rule (`HdrTone`: 0 Overrange, 1 Identity, 2 Extended with start, value,
        // slope in `hdr_look::encode` space).
        HDR: 5,
        // 1 for an HDR profile (`ProfileDynamicRange` 1), whose tables look up and whose
        // curve maps overrange-encoded values (`camera_profiles::overrange`), else 0.
        HDR_PROFILE: 1,
        // 1 when `CameraProfile::uses_open_gamut_clamp` projects negative linear
        // ProPhoto channels back toward achromatic before the tone stage, else 0.
        OPEN_GAMUT_CLAMP: 1,
        // An HDR master's look curve (`hdr_look::LookTone`): 0 without a look, 1 Lifted
        // (until, lift), 2 Extended (slope, 0).
        HDR_LOOK: 3,
        // An HDR master's look channel curves, after the user's (`tone::LookChannels`):
        // per channel as `HDR_LOOK`, all 0 where the curve is the identity; their samples
        // are `ENH_CHANNELS`'.
        HDR_LOOK_CHANNELS: 9,
        // An HDR master's Contrast (`basic_tone::HdrContrast`): its table, or -1, the
        // output at its top and the slope beyond.
        HDR_CONTRAST: 3,
        // An HDR master's tone curves (`tone::HdrCurves`): 1 when they apply, 1 when
        // Levels do (from `LEVELS`), where the master curve's extension starts (white,
        // or its last point left of white), its value there and slope beyond (its
        // samples are `MASTER`'s; the parametric curve's `PARAMETRIC_LUT`).
        HDR_CURVES: 5,
        // An HDR master's channel curves (`tone::HdrCurves`), per channel: 1 when its
        // curve applies (an identity curve leaves the channel alone), and where the
        // curve's extension starts, its value there and slope beyond (its samples are
        // `CHANNELS`').
        HDR_CHANNELS: 12,
        // An HDR master's color mixer (`ColorMixer::hdr_fading`): the fading Vibrance
        // value factors of its changes' grid and of its gray source (one float a cell),
        // then band Luminance's whole changes (three floats a cell), or -1 each; its grids are `MIXER`'s and `GRAY_SOURCE`'s, and black
        // & white's `GRAY_GRID`.
        HDR_MIXER: 4,
        // Global measured Clarity slider (`-1..=1`), for Highlight Priority's interaction
        // with negative Clarity and flat-image positive Clarity.
        CLARITY_SLIDER: 1,
        // SDR Highlight Priority (S3) or Color Priority (S4) post-crop vignette:
        // [amount, style (0=off, 1=HP, 2=CP), highlights, scale_x, scale_y, power,
        //  midpoint, feather, soft_power, feather_blend, white_ceiling].
        VIGNETTE: 11,
        // Output framing for pipeline vignette: [buf_width, origin_x, origin_y, full_w, full_h].
        VIGNETTE_FRAME: 5,
    }
}
pub(crate) fn wgsl_prelude() -> String {
    use crate::develop::point_color::{CONSTANT_PARAMS, SWATCH_PARAMS};
    let fields: String = slot::ALL
        .iter()
        .map(|(name, range)| format!("const P_{name}: u32 = {}u;\n", range.start))
        .collect();
    use crate::develop::scene_tone::{
        MASK_VALUES, SLIDER_STEP, SLIDERS, T_FIRST, T_SAMPLES, T_STEP, U_FIRST, U_SAMPLES, U_STEP,
        Y_FIRST, Y_SAMPLES, Y_STEP,
    };
    fields
        + &format!(
            "const POINT_CONSTANTS: i32 = {CONSTANT_PARAMS};\nconst POINT_SWATCH: i32 = {SWATCH_PARAMS};\nconst GRADE_SAMPLES: u32 = {}u;\n",
            crate::develop::color_grade_curves::SAMPLES
        )
        + &format!(
            "const SCENE_T: vec3<f32> = vec3({T_FIRST:?}, {T_STEP:?}, {T_SAMPLES}.0);\n\
             const SCENE_Y: vec3<f32> = vec3({Y_FIRST:?}, {Y_STEP:?}, {Y_SAMPLES}.0);\n\
             const SCENE_U: vec3<f32> = vec3({U_FIRST:?}, {U_STEP:?}, {U_SAMPLES}.0);\n\
             const SCENE_S: vec3<f32> = vec3(-1.0, {SLIDER_STEP:?}, {SLIDERS}.0);\n\
             const MASK_VALUES = array<f32, {}>({});\n\
             const LOCAL_FLOOR: f32 = {:?};\nconst LAPLACIAN_SIGMA: f32 = {:?};\n\
             const PAIR_SAME_POWER: f32 = {:?};\nconst PAIR_OPPOSITE_RATE: f32 = {:?};\n\
             const HL_BOOST: f32 = {:?};\nconst HL_GAMMA: f32 = {:?};\n\
             const HL_TANH_LIMIT: f32 = {:?};\nconst HL_RULE_KEPT: f32 = {:?};\n",
            MASK_VALUES.len(),
            MASK_VALUES.map(|v| format!("{v:?}")).join(", "),
            crate::develop::local_tone::FLOOR,
            crate::develop::local_tone::LAPLACIAN_SIGMA,
            crate::develop::local_tone_rule::PAIR_SAME_POWER,
            crate::develop::local_tone_rule::PAIR_OPPOSITE_RATE,
            crate::develop::hdr_highlights::BOOST,
            crate::develop::hdr_highlights::GAMMA,
            crate::develop::hdr_highlights::TANH_LIMIT,
            crate::develop::hdr_highlights::RULE_KEPT
        )
        + &{
            use crate::develop::scene_tone::hdr_whites::{GRID, IDENTITY_FROM, SAMPLES};
            let [first, step] = GRID;
            format!(
                "const SCENE_H: vec3<f32> = vec3({first:?}, {step:?}, {SAMPLES}.0);\n\
                 const RENDERED_WHITE: vec3<f32> = vec3({:?}, {:?}, {:?});\nconst RENDERED_TONE: u32 = {}u;\n\
                 const HDR_IDENTITY_FROM: f32 = {IDENTITY_FROM:?};\n\
                 const HDR_PER_CHANNEL: vec2<f32> = vec2({:?}, {:?});\nconst HDR_TABLE_FADE: f32 = {:?};\nconst HDR_TABLE_FLOOR: f32 = {:?};\n\
                 const LOOK_OFFSET: f32 = {:?};\nconst LOOK_SCALE: f32 = {:?};\nconst LOOK_KNEE: f32 = {:?};\nconst LOOK_KNEE_ENCODED: f32 = {:?};\nconst LOOK_TOP_SLOPE: f32 = {:?};\nconst LOOK_PEAK: f32 = {:?};\n\
                 const HDR_CONTRAST_SAMPLES: f32 = {}.0;\nconst HDR_CONTRAST_TOP: f32 = {:?};\nconst HDR_CURVE_CEILING: f32 = {:?};\nconst HDR_CURVE_TOP: f32 = {:?};\n\
                 const HDR_MIX_VALUE: f32 = {:?};\nconst HDR_MIX_FADE: f32 = {:?};\nconst HDR_LUMINANCE_FADE: f32 = {:?};\nconst HDR_LUMINANCE_VALUE: f32 = {:?};\n\
                 const HDR_LUMINANCE_DARKEN: f32 = {:?};\nconst HDR_LUMINANCE_DARKEN_FROM: f32 = {:?};\n\
                 const HDR_LUMINANCE_LIFT: f32 = {:?};\nconst HDR_LUMINANCE_LIFT_FROM: f32 = {:?};\nconst HDR_LUMINANCE_LIFT_CURVE: f32 = {:?};\n",
                crate::develop::rendered::GPU_WHITE[0],
                crate::develop::rendered::GPU_WHITE[1],
                crate::develop::rendered::GPU_WHITE[2],
                crate::develop::rendered::GPU_TONE,
                crate::camera_profiles::hdr_tone::CHANNELS[0],
                crate::camera_profiles::hdr_tone::CHANNELS[1],
                crate::camera_profiles::HDR_TABLE_FADE,
                crate::camera_profiles::HDR_TABLE_FLOOR,
                crate::camera_profiles::hdr_look::OFFSET,
                crate::camera_profiles::hdr_look::SCALE,
                crate::camera_profiles::hdr_look::KNEE,
                crate::camera_profiles::hdr_look::KNEE_ENCODED,
                crate::camera_profiles::hdr_look::TOP_SLOPE,
                crate::camera_profiles::hdr_look::PEAK,
                crate::develop::basic_tone::HDR_CONTRAST_SAMPLES,
                crate::develop::basic_tone::HDR_CONTRAST_TOP,
                crate::color::hdr_curve::CEILING,
                crate::color::curve::TOP,
                crate::develop::color_mixer::HDR_VALUE,
                crate::develop::color_mixer::HDR_FADE,
                crate::develop::color_mixer::HDR_LUMINANCE_FADE,
                crate::develop::color_mixer::HDR_LUMINANCE_VALUE,
                crate::develop::color_mixer::HDR_LUMINANCE_DARKEN,
                crate::develop::color_mixer::HDR_LUMINANCE_DARKEN_FROM,
                crate::develop::color_mixer::HDR_LUMINANCE_LIFT,
                crate::develop::color_mixer::HDR_LUMINANCE_LIFT_FROM,
                crate::develop::color_mixer::HDR_LUMINANCE_LIFT_CURVE,
            )
        }
}
/// Returns `true` when a tone curve's knot `x` coordinates lie on the exact
/// uniform `i / (n - 1)` grid over `[0, 1]`, allowing O(1) direct indexing
/// without binary search or knot-position drift on steep segments.
pub(crate) fn is_uniform_tone_curve(xs: impl ExactSizeIterator<Item = f32>) -> bool {
    let n = xs.len();
    if n < 2 {
        return false;
    }
    let denom = (n - 1) as f32;
    xs.enumerate().all(|(i, x)| x == i as f32 / denom)
}
/// Flattened immutable tables belonging to one [`CameraProfile`] (plus the constant
/// local-contrast table), built once per `Arc<CameraProfile>` so slider drags do not
/// flatten or re-upload hundreds of kilobytes of static profile LUTs on every tick.
pub(crate) struct StaticProfileTables {
    pub(crate) data: Vec<f32>,
    hue: [f32; 5],
    hue2: f32,
    pub(crate) look: [f32; 5],
    pub(crate) enh: [f32; 5],
    enh_curve: f32,
    tone: f32,
    tone_count: f32,
    local_tone: f32,
    pub(crate) tone_uniform: bool,
}

impl StaticProfileTables {
    fn build(profile: &CameraProfile) -> Self {
        let t = profile.gpu_tables(5000.);
        let mut data = Vec::new();
        let push = |data: &mut Vec<f32>, values: &mut dyn Iterator<Item = f32>| -> f32 {
            let at = data.len();
            data.extend(values);
            at as f32
        };
        let push_table =
            |data: &mut Vec<f32>, table: Option<&crate::camera_profiles::Table>| -> [f32; 5] {
                let Some(tbl) = table else {
                    return [-1., 0., 0., 0., 0.];
                };
                let offset = push(data, &mut tbl.data().iter().flatten().copied());
                let [a, b, c] = tbl.dims();
                [
                    offset,
                    a as f32,
                    b as f32,
                    c as f32,
                    tbl.srgb() as u8 as f32,
                ]
            };
        let hue = push_table(&mut data, t.hue.map(|h| h.0));
        let hue2 = match t.hue.and_then(|h| h.1) {
            Some(tbl) => push(&mut data, &mut tbl.data().iter().flatten().copied()),
            None => -1.,
        };
        let look = push_table(&mut data, t.look);
        let enh = push_table(&mut data, t.enhanced);
        let enh_curve = match t.enhanced_curve {
            Some(curve) => push(&mut data, &mut curve.values().iter().copied()),
            None => -1.,
        };
        let tone = push(&mut data, &mut t.tone.iter().flatten().copied());
        let tone_count = t.tone.len() as f32;
        let tone_uniform = is_uniform_tone_curve(t.tone.iter().map(|pt| pt[0]));
        let local_tone = push(
            &mut data,
            &mut crate::develop::basic_tone::gpu_tables().into_iter(),
        );
        Self {
            data,
            hue,
            hue2,
            look,
            enh,
            enh_curve,
            tone,
            tone_count,
            local_tone,
            tone_uniform,
        }
    }

    fn for_profile(profile: &Arc<CameraProfile>) -> Arc<Self> {
        static CACHE: Mutex<Vec<(Weak<CameraProfile>, Arc<StaticProfileTables>)>> =
            Mutex::new(Vec::new());
        let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some(i) = guard
            .iter()
            .position(|(weak, _)| weak.as_ptr() == Arc::as_ptr(profile))
        {
            let entry = guard.remove(i);
            let res = entry.1.clone();
            guard.insert(0, entry);
            return res;
        }
        drop(guard);
        let built = Arc::new(Self::build(profile));
        let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some((_, existing)) = guard
            .iter()
            .find(|(weak, _)| weak.as_ptr() == Arc::as_ptr(profile))
        {
            return existing.clone();
        }
        guard.insert(0, (Arc::downgrade(profile), built.clone()));
        guard.truncate(8);
        built
    }
}

pub(crate) struct PixelParams {
    pub(crate) params: Vec<f32>,
    /// Immutable prefix of the `tables` GPU buffer (cached per `Arc<CameraProfile>`),
    /// occupying indices `0..static_len()`.
    pub(crate) static_tables: Option<Arc<StaticProfileTables>>,
    /// Per-render dynamic tables appended right after [`Self::static_tables`].
    pub(crate) tables: Vec<f32>,
    /// Mask weights, four bytes per word, `MASK_WORDS` words per pixel; empty
    /// without masks. Shared via `Arc` from [`crate::develop::masks::MaskWeights::packed`]
    /// so slider ticks avoid repacking and re-uploading unchanged mask buffers.
    pub(crate) weights: Arc<Vec<u32>>,
    /// The Shadows/Highlights map's grids, which the shader reads from a buffer of their
    /// own (`LOCAL_A` offsets into it; Clarity's into `tables`).
    pub(crate) grid: Option<crate::develop::local_tone::MapGrid>,
    /// The recipe as the camera color reads it (`stage_cache::color_recipe`), when the
    /// develop pass may keep that color for its samples and reuse it while the stages
    /// after it change (see `gpu::develop::Kept`). `None` computes it every time.
    pub(crate) color: Option<Recipe>,
    /// The space the develop pass encodes its output in: sRGB but for a preview's
    /// threshold view, which renders in ProPhoto ([`crate::develop::threshold`]).
    pub(crate) space: crate::color::OutputSpace,
    /// Measured log2 `sensor_white` for Highlight Priority lightening's white ceiling.
    vignette_sensor_white: f32,
    /// Whether this render is a converted negative print (paper white pinned at `1.0`).
    vignette_print: bool,
}
impl PixelParams {
    /// Parameters of zeros but for `values`, without tables.
    #[cfg(test)]
    pub(crate) fn with(values: &[(Range<usize>, &[f32])]) -> Self {
        let mut p = Self {
            params: vec![0.; slot::HEADER],
            static_tables: None,
            tables: Vec::new(),
            weights: Arc::default(),
            grid: None,
            color: None,
            space: crate::color::OutputSpace::Srgb,
            vignette_sensor_white: 0.,
            vignette_print: false,
        };
        p.set(slot::MASK_GRADES, &[-1.]);
        p.set(slot::MASK_CURVES, &[-1.]);
        p.set(slot::MASK_POINTS, &[-1.]);
        for (at, v) in values {
            p.set(at.clone(), v);
        }
        p
    }
    /// Number of floats in the static profile-table prefix.
    pub(crate) fn static_tables_len(&self) -> usize {
        self.static_tables.as_ref().map_or(0, |s| s.data.len())
    }
    /// Static profile-table prefix slice.
    pub(crate) fn static_tables_slice(&self) -> &[f32] {
        self.static_tables.as_ref().map_or(&[], |s| &s.data)
    }
    /// Total number of floats across static + dynamic tables.
    pub(crate) fn tables_len(&self) -> usize {
        self.static_tables_len() + self.tables.len()
    }
    /// Contiguous copy of static + dynamic tables (for paths that upload in one slice).
    pub(crate) fn tables_all(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.tables_len());
        out.extend_from_slice(self.static_tables_slice());
        out.extend_from_slice(&self.tables);
        out
    }
    /// Borrows a sub-slice of the combined `(static_tables || tables)` space when it
    /// falls wholly inside either half.
    #[cfg(test)]
    pub(crate) fn table_slice(&self, start: usize, len: usize) -> &[f32] {
        let slen = self.static_tables_len();
        if start + len <= slen {
            &self.static_tables_slice()[start..start + len]
        } else {
            let dyn_start = start - slen;
            &self.tables[dyn_start..dyn_start + len]
        }
    }
    /// Sets the slot `at` (one of [`slot`]'s) to `values`, which must fill it.
    fn set(&mut self, at: Range<usize>, values: &[f32]) {
        self.params[at].copy_from_slice(values);
    }
    /// The values of the slot `at` (one of [`slot`]'s).
    pub(crate) fn get(&self, at: Range<usize>) -> &[f32] {
        &self.params[at]
    }
    /// Appends a table and returns its offset as a parameter value.
    fn push(&mut self, values: impl IntoIterator<Item = f32>) -> f32 {
        let at = self.tables_len();
        self.tables.extend(values);
        at as f32
    }
}
/// Whether the GPU port renders this (resolved) recipe's SDR rendition. An HDR edit
/// reaches it as its SDR rendition (`Recipe::resolved`), or as its master through
/// [`pixel_params_hdr`]. An HDR profile's 3D tables, which look up overrange-encoded
/// values (`CameraProfile::camera_color`), render on the CPU.
pub(crate) fn supported(r: &Recipe) -> bool {
    r.profile.as_ref().is_some_and(|p| !p.is_hdr())
        && !r.hdr.is_active()
        // The SDR rendition's sliders render on the CPU.
        && crate::develop::sdr_rendition::SdrRenditionTone::new(&r.hdr.sdr).is_none()
}
/// Whether the GPU port renders the HDR master of this recipe (resolved with HDR on,
/// `Recipe::resolved_hdr`) of a photo with `metadata`: one whose master renders
/// (`model::hdr::check_resolved_recipe`): what the SDR port samples (Texture's image among it), an
/// ordinary profile's tables and HDR tone curve, an HDR profile's overrange-encoded ones, a look's table and curve
/// (`CameraProfile::finish_hdr`), then Contrast, the tone curves and the color stage
/// (`tone::HdrFinish`). An HDR file's master renders from the pseudo-scene of its
/// light with its own recipe (`quality::hdr_file_recipe`), as `render_hdr` renders
/// it; `PreviewRenderer::render_hdr_file` gives the port nothing else of one. Other
/// rendered files have no master.
pub(crate) fn supported_hdr(
    r: &Recipe,
    metadata: &crate::camera_data::Metadata,
    filters: &crate::develop::filters::ResolvedFilters,
) -> bool {
    r.hdr.is_active()
        && (metadata.hdr_source.is_some() || !metadata.is_rendered())
        // The post-crop vignette and grain of a master render on the CPU only.
        && r.effects.grain == 0.
        && r.effects.vignette == 0.
        // So does its Defringe, which reads the luminance around each pixel.
        && r.effects.defringe == [0.; 2]
        // A master with masks renders on the CPU only.
        && crate::develop::masks::active_masks(&r.masks, filters)
            .next()
            .is_none()
        // So does its Point Color.
        && r.point_colors.is_empty()
        // `r` is resolved: its look's settings are its own already.
        && crate::model::hdr::check_resolved_recipe(r).is_ok()
        && r.profile.as_ref().is_some_and(|p| p.hdr_tone().is_ok())
}
/// Parameters for the per-pixel stage of `im`'s HDR master with the recipe `r`
/// (resolved with HDR on), or `None` when the GPU port does not cover it
/// ([`supported_hdr`]). The pass writes the master before its limit: linear
/// ProPhoto, 1 = graphics white, not negative, as `CurveSet`'s `HdrFinish` does.
pub(crate) fn pixel_params_hdr(
    im: Source,
    r: &Recipe,
    filters: &crate::develop::filters::ResolvedFilters,
) -> Option<PixelParams> {
    pixel_params_hdr_with(im, r, filters, None)
}
/// As [`pixel_params_hdr`], optionally accelerating the local Laplacian filter via `filter`.
pub(crate) fn pixel_params_hdr_with(
    im: Source,
    r: &Recipe,
    filters: &crate::develop::filters::ResolvedFilters,
    filter: Option<&mut crate::develop::local_tone::LaplacianFn<'_>>,
) -> Option<PixelParams> {
    if !supported_hdr(r, &im.metadata, filters) {
        return None;
    }
    let profile = r.profile.as_ref()?;
    let tone = profile.hdr_tone().ok()?;
    let camera = camera_stage(&im.metadata, r);
    let lut = CurveSet::for_image_with(im, r, camera, false, filter);
    let gains: Vec<f32> = lut.scene.global.hdr_gains()?.to_vec();
    let finish = lut.hdr.as_ref()?.gpu();
    let contrast = finish
        .contrast
        .map(|(table, top, slope)| (table.to_vec(), top, slope));
    let curves = finish.curves;
    let channels = finish.channels;
    let look = finish
        .look
        .map(|(curves, tones)| (Box::new(curves.clone()), tones));
    let fading = lut
        .mixer
        .as_ref()
        .and_then(|m| m.hdr_fading())
        .map(|[grid, source]| {
            let flat = |l: &Option<Vec<[f32; 3]>>| l.as_ref().map(|l| l.as_flattened().to_vec());
            [grid.vibrance.clone(), source.vibrance.clone()]
                .map(Some)
                .into_iter()
                .chain([flat(&grid.luminance), flat(&source.luminance)])
                .collect::<Vec<_>>()
        });
    let mut p = fill(r, lut, camera)?;
    let fading: [f32; 4] = match fading {
        Some(grids) => {
            let mut slots = [-1.; 4];
            for (slot, grid) in slots.iter_mut().zip(grids) {
                if let Some(grid) = grid {
                    *slot = p.push(grid);
                }
            }
            slots
        }
        None => [-1.; 4],
    };
    p.set(slot::HDR_MIXER, &fading);
    let contrast = match contrast {
        Some((table, top, slope)) => [p.push(table), top, slope],
        None => [-1., 0., 0.],
    };
    p.set(slot::HDR_CONTRAST, &contrast);
    let curves = match curves {
        Some(c) => match c.master {
            Some([start, value, slope]) => [1., c.levels as u8 as f32, start, value, slope],
            None => [1., c.levels as u8 as f32, -1., 0., 0.],
        },
        None => [0.; 5],
    };
    p.set(slot::HDR_CURVES, &curves);
    // Per channel: 1 when its curve applies, 2 when it stays four stops above white beyond
    // that, where its extension starts, its value there and slope beyond.
    let channels: [f32; 12] = match channels {
        Some(curves) => std::array::from_fn(|i| match &curves[i / 4] {
            Some(curve) => {
                let [start, value, slope] = curve.extension;
                [if curve.stays { 2. } else { 1. }, start, value, slope][i % 4]
            }
            None => 0.,
        }),
        None => [0.; 12],
    };
    p.set(slot::HDR_CHANNELS, &channels);
    let gains = p.push(gains);
    let hdr_rule = match tone {
        crate::camera_profiles::hdr_tone::HdrTone::Overrange => [gains, 0., 0., 0., 0.],
        crate::camera_profiles::hdr_tone::HdrTone::Identity => [gains, 1., 0., 0., 0.],
        crate::camera_profiles::hdr_tone::HdrTone::Extended {
            start,
            value,
            slope,
        } => [gains, 2., start, value, slope],
    };
    p.set(slot::HDR, &hdr_rule);
    use crate::camera_profiles::hdr_look::LookTone;
    let tone = |t: Option<LookTone>| match t {
        None => [0., 0., 0.],
        Some(LookTone::Lifted { until, lift }) => [1., until, lift],
        Some(LookTone::Extended { slope }) => [2., slope, 0.],
    };
    p.set(slot::HDR_LOOK, &tone(profile.hdr_look()));
    // The look's channel curves follow the user's (`tone::LookChannels`).
    if let Some((curves, tones)) = look {
        let samples = curves
            .each_ref()
            .map(|c| p.push(c.values().iter().copied()));
        p.set(slot::ENH_CHANNELS, &samples);
        p.set(slot::HDR_LOOK_CHANNELS, tones.map(tone).as_flattened());
    }
    Some(p)
}
/// Parameters for `im`'s per-pixel stage with the resolved recipe `r`, or `None` when
/// the GPU port does not cover it.
pub(crate) fn pixel_params(im: Source, r: &Recipe) -> Option<PixelParams> {
    pixel_params_with(im, r, None)
}
/// As [`pixel_params`], optionally accelerating the local Laplacian filter via `filter`.
pub(crate) fn pixel_params_with(
    im: Source,
    r: &Recipe,
    filter: Option<&mut crate::develop::local_tone::LaplacianFn<'_>>,
) -> Option<PixelParams> {
    if !supported(r) {
        return None;
    }
    let camera = camera_stage(&im.metadata, r);
    fill(
        r,
        CurveSet::for_image_with(im, r, camera, masks_need_map(r), filter),
        camera,
    )
}
/// Whether active masks change Shadows or Highlights, which read the map.
fn masks_need_map(r: &Recipe) -> bool {
    r.masks
        .iter()
        .any(|m| m.is_active() && (m.adjust.shadows != 0. || m.adjust.highlights != 0.))
}
fn set_local(p: &mut PixelParams, local: &LocalToneMap) {
    p.set(slot::LOCAL, &[1.]);
    p.set(slot::LOCAL_SIZE, &[local.width as f32, local.height as f32]);
    p.set(slot::LOCAL_SCALE, &local.scale);
    let grid = local.grid();
    let clarity = match &local.clarity {
        Some(c) if local.clarity_slider < 0. => p.push(c.values()),
        _ => -1.,
    };
    p.set(
        slot::LOCAL_A,
        &[0., grid.guided_at().map_or(-1., |at| at as f32), clarity],
    );
    p.set(
        slot::CLARITY_MAP,
        &[grid.clarity_base_at().map_or(-1., |at| at as f32)],
    );
    p.grid = Some(grid);
    let mut curve = |c: Option<&crate::develop::local_tone::Curve>| match c {
        Some(c) => [p.push(c.table), c.lo, c.hi],
        None => [-1., 0., 0.],
    };
    let shadows = curve(local.shadows.as_ref());
    let highlights = curve(local.highlights.as_ref());
    let pix = curve(local.pix.as_ref());
    let [clarity_base, clarity_pix] = match &local.clarity_pos {
        Some([cb, cp]) => [curve(Some(cb)), curve(Some(cp))],
        None => [curve(None), curve(None)],
    };
    let rule: Vec<f32> = local
        .rule
        .iter()
        .flat_map(|unit| curve(unit.as_ref()))
        .collect();
    let rule_pix: Vec<f32> = local
        .rule_pix
        .iter()
        .flat_map(|unit| curve(unit.as_ref()))
        .collect();
    p.set(slot::SHADOWS, &shadows);
    p.set(slot::HIGHLIGHTS, &highlights);
    p.set(slot::PIX, &pix);
    p.set(slot::CLARITY_BASE, &clarity_base);
    p.set(slot::CLARITY_PIX, &clarity_pix);
    p.set(slot::RULE, &rule);
    p.set(slot::RULE_PIX, &rule_pix);
    if let Some(pair) = &local.pair {
        let values: Vec<f32> = pair
            .extremes
            .into_iter()
            .chain(pair.fractions.into_iter().flatten())
            .chain(pair.shifts)
            .collect();
        p.set(slot::PAIR, &values);
    }
    if let Some(h) = &local.hdr_highlights {
        p.set(slot::HDR_HIGHLIGHTS, &[1., h.ceiling, h.knee]);
    }
}
fn set_rgb_table(p: &mut PixelParams, look: Option<&crate::camera_profiles::RgbLook>) {
    use crate::camera_profiles::{Dimensions, Gamut};
    let Some(look) = look else {
        return p.set(slot::RGB, &[-1., 0., 0., 0., 0., 0.]);
    };
    let t = look.table();
    let at = p.push(t.samples().iter().flatten().copied());
    let dimensions = match t.dimensions() {
        Dimensions::One => 1.,
        Dimensions::Three => 3.,
    };
    let extend = match t.gamut() {
        Gamut::Clip => 0.,
        Gamut::Extend => 1.,
    };
    p.set(
        slot::RGB,
        &[
            at,
            dimensions,
            t.divisions() as f32,
            t.gamma().code() as f32,
            extend,
            look.amount(),
        ],
    );
    let [into, back] = t.matrices();
    p.set(slot::RGB_INTO, into.as_flattened());
    p.set(slot::RGB_BACK, back.as_flattened());
}
fn fill(r: &Recipe, lut: CurveSet, camera: Camera) -> Option<PixelParams> {
    let profile = r.profile.as_ref()?;
    let static_tables = StaticProfileTables::for_profile(profile);
    let mut p = PixelParams {
        params: vec![0.; slot::HEADER],
        static_tables: Some(static_tables.clone()),
        tables: Vec::new(),
        weights: Arc::default(),
        grid: None,
        color: None,
        space: crate::color::OutputSpace::Srgb,
        vignette_sensor_white: lut.measures.sensor_white,
        vignette_print: lut.print,
    };
    p.set(slot::CAMERA, camera.matrix.as_flattened());
    p.set(slot::CAMERA_CLIP, &camera.clip);
    let mut negative = [0.; 19];
    if let Some(n) = camera.negative {
        let constants = n.gpu();
        negative[..18].copy_from_slice(&constants);
        // A rendered file's conversion reads its linear values: the default rendering
        // of the pseudo-scene the port samples.
        if constants[17] != 0. {
            negative[18] = p.push(crate::develop::rendered::gpu_tables().iter().copied());
        }
    }
    p.set(slot::NEGATIVE, &negative);
    p.set(slot::WB, &r.wb);
    let t = profile.gpu_tables(r.temperature);
    p.set(slot::HUE, &static_tables.hue);
    p.set(slot::HUE2, &[static_tables.hue2]);
    p.set(slot::HUE_WEIGHT, &[t.hue.map_or(0., |h| h.2)]);
    p.set(slot::PROFILE_SCALE, &[t.exposure_scale]);
    p.set(slot::CALIBRATION, lut.calibration.matrix.as_flattened());
    p.set(slot::SHADOW_TINT, &[lut.calibration.shadow]);
    p.set(slot::EXPOSURE, &[lut.exposure_gain]);
    let global = &lut.scene.global;
    let white = p.push(global.gpu_curves());
    let neg_whites = match global.neg_whites_samples() {
        Some(n) => p.push(n.iter().copied()),
        None => -1.,
    };
    let default_black = match global.default_black_samples() {
        Some(b) => p.push(b.iter().copied()),
        None => -1.,
    };
    let blacks = match global.blacks_samples() {
        Some(b) => p.push(b.iter().copied()),
        None => -1.,
    };
    p.set(slot::SCENE_WHITE, &[white]);
    p.set(slot::SCENE_NEG_WHITES, &[neg_whites]);
    p.set(slot::SCENE_DEFAULT_BLACK, &[default_black]);
    let shadow_black = match global.shadow_black_samples() {
        Some((s, rows)) => [p.push(rows.iter().copied()), s],
        None => [-1., 0.],
    };
    p.set(slot::SCENE_SHADOW_BLACK, &shadow_black);
    p.set(slot::SCENE_BLACKS, &[blacks]);
    p.set(slot::SCENE_KEYS, &global.gpu_keys());
    p.set(slot::SCENE_PRINT, &global.gpu_print());
    p.set(slot::SCENE_TABLES, &[-1.]);
    p.set(slot::DEHAZE, &[lut.scene.dehaze]);
    match &lut.scene.haze {
        Some(h) => {
            let density = p.push(h.haze.density.iter().copied());
            p.set(
                slot::HAZE,
                &[
                    density,
                    h.haze.width as f32,
                    h.haze.height as f32,
                    h.scale[0],
                    h.scale[1],
                    h.haze.veil_floor,
                ],
            );
            p.set(slot::HAZE_AIR, &h.air);
            p.set(
                slot::HAZE_RENDERED,
                &[if h.haze.rendered { 1. } else { 0. }],
            );
        }
        None => {
            p.set(slot::HAZE, &[-1., 0., 0., 0., 0., 0.]);
            p.set(slot::HAZE_RENDERED, &[0.]);
        }
    }
    p.set(slot::LOOK, &static_tables.look);
    p.set(slot::ENH, &static_tables.enh);
    p.set(slot::ENH_CURVE, &[static_tables.enh_curve]);
    p.set(slot::RAW_SATURATION, &[lut.raw_saturation]);
    let raw_vibrance = match &lut.raw_vibrance {
        Some(v) => p.push(v.factors.iter().flatten().copied()),
        None => -1.,
    };
    p.set(slot::RAW_VIBRANCE, &[raw_vibrance]);
    let raw_hsl = match &lut.raw_hsl {
        Some(h) => {
            let sliders = p.push(h.hsl.iter().flatten().copied());
            let pos_sat = if h.has_pos_sat {
                p.push(
                    crate::develop::color_mixer::RawHsl::pos_sat_table()
                        .iter()
                        .copied(),
                )
            } else {
                -1.
            };
            let lum = if h.has_lum {
                p.push(
                    crate::develop::color_mixer::RawHsl::lum_table()
                        .iter()
                        .copied(),
                )
            } else {
                -1.
            };
            [sliders, pos_sat, lum]
        }
        None => [-1.; 3],
    };
    p.set(slot::RAW_HSL, &raw_hsl);
    p.set(slot::ENH_CHANNELS, &[-1.; 3]);
    p.set(slot::TONE, &[static_tables.tone]);
    p.set(slot::TONE_COUNT, &[static_tables.tone_count]);
    p.set(slot::PROFILE_TONE, &[!lut.print as u8 as f32]);
    p.set(slot::RENDERED_TONE, &[lut.rendered_tone as u8 as f32]);
    p.set(slot::EXPOSURE_EV, &[r.exposure + r.camera_exposure]);
    p.set(slot::GLOBAL_SH, &[r.shadows, r.highlights]);
    if let Some(local) = &lut.local {
        set_local(&mut p, local);
    }
    let basic = match &lut.basic {
        Some(b) => p.push(b.values().iter().copied()),
        None => -1.,
    };
    p.set(slot::BASIC, &[basic]);
    p.set(slot::LOCAL_TONE, &[static_tables.local_tone]);
    p.set(slot::LOCAL_PIVOT, &[lut.photo.contrast_pivot]);
    p.set(slot::LEVELS, &[r.black_point, r.white_point, r.midtone]);
    let e = &r.effects;
    let parametric = match &lut.parametric {
        Some(c) => p.push(c.values().iter().copied()),
        None => -1.,
    };
    p.set(slot::PARAMETRIC_LUT, &[parametric]);
    let master = match &lut.master {
        Some(c) => p.push(c.values().iter().copied()),
        None => -1.,
    };
    p.set(slot::MASTER, &[master]);
    p.set(slot::REFINE_SATURATION, &[r.curve_saturation.clamp(0., 1.)]);
    let channels = lut.channels.each_ref().map(|c| match c {
        Some(curve) => p.push(curve.values().iter().copied()),
        None => -1.,
    });
    p.set(slot::CHANNELS, &channels);
    let mixer = match &lut.mixer {
        Some(m) => p.push(m.delta.iter().flatten().copied()),
        None => -1.,
    };
    p.set(slot::MIXER, &[mixer]);
    let gray_grid = match &lut.gray_grid {
        Some(g) => p.push(g.iter().flatten().copied()),
        None => -1.,
    };
    p.set(slot::GRAY_GRID, &[gray_grid]);
    p.set(
        slot::SATURATION_GRAY,
        &[lut.mixer.as_ref().map_or(0., |m| m.saturation_gray)],
    );
    let gray_source = match lut.mixer.as_ref().and_then(|m| m.gray_source.as_ref()) {
        Some(g) => p.push(g.iter().flatten().copied()),
        None => -1.,
    };
    p.set(slot::GRAY_SOURCE, &[gray_source]);
    let point = match &lut.point_colors {
        Some(pc) => [p.push(pc.params()), pc.len() as f32],
        None => [-1., 0.],
    };
    p.set(slot::POINT, &point);
    set_rgb_table(&mut p, lut.rgb_table.as_ref());
    let grade = match &lut.grade {
        Some(g) => [
            p.push(g.0.gain.iter().flatten().copied()),
            g.0.gain.len() as f32,
        ],
        None => [-1., 0.],
    };
    p.set(slot::GRADE, &grade);
    p.set(slot::MASK_GRADES, &[-1.]);
    p.set(slot::ADJUST, &[lut.color_adjustments as u8 as f32]);
    p.set(slot::DEFRINGE, &e.defringe);
    p.set(slot::DEFRINGE_RANGES, e.defringe_ranges.as_flattened());
    p.set(slot::MASK_CURVES, &[-1.]);
    p.set(slot::MASK_POINTS, &[-1.]);
    p.set(slot::HDR, &[-1., 0., 0., 0., 0.]);
    p.set(slot::HDR_PROFILE, &[profile.is_hdr() as u8 as f32]);
    p.set(
        slot::OPEN_GAMUT_CLAMP,
        &[camera.open_gamut_clamp as u8 as f32],
    );
    p.set(slot::HDR_LOOK, &[0., 0., 0.]);
    p.set(slot::HDR_LOOK_CHANNELS, &[0.; 9]);
    p.set(slot::HDR_CONTRAST, &[-1., 0., 0.]);
    p.set(slot::HDR_CURVES, &[0.; 5]);
    p.set(slot::HDR_CHANNELS, &[0.; 12]);
    p.set(slot::HDR_MIXER, &[-1.; 4]);
    p.set(
        slot::CLARITY_SLIDER,
        &[crate::develop::clarity::measured(r)],
    );
    p.set(slot::VIGNETTE, &[0.; 11]);
    p.set(slot::VIGNETTE_FRAME, &[1., 0., 0., 1., 1.]);
    Some(p)
}
impl PixelParams {
    /// Installs SDR Highlight Priority or Color Priority post-crop vignette parameters
    /// for `frame` (`develop.wgsl`). HDR masters and Paint Overlay stay disabled here.
    pub(crate) fn set_vignette(
        &mut self,
        r: &Recipe,
        frame: crate::develop::effects::VignetteFrame,
    ) {
        use crate::develop::effects::PostCropVignette;
        use crate::model::effects::VignetteStyle;
        if self.get(slot::HDR)[0] >= 0. {
            self.set(slot::VIGNETTE, &[0.; 11]);
            return;
        }
        let Some(v) = PostCropVignette::is_pipeline_active(&r.effects)
            .then(|| PostCropVignette::new(&r.effects, frame.full))
            .flatten()
        else {
            self.set(slot::VIGNETTE, &[0.; 11]);
            return;
        };
        let white = match v.style {
            VignetteStyle::HighlightPriority => {
                CurveSet::vignette_white_for(r, self.vignette_sensor_white, self.vignette_print)
            }
            VignetteStyle::ColorPriority => 1.0,
            VignetteStyle::PaintOverlay => return,
        };
        self.set(
            slot::VIGNETTE,
            &[
                v.amount,
                v.style.code() as f32,
                v.highlights,
                v.scale[0],
                v.scale[1],
                v.power,
                v.midpoint,
                v.feather,
                v.soft_power,
                v.feather_blend,
                white,
            ],
        );
        self.set(
            slot::VIGNETTE_FRAME,
            &[
                frame.buf_width.max(1) as f32,
                frame.origin[0] as f32,
                frame.origin[1] as f32,
                frame.full[0].max(1) as f32,
                frame.full[1].max(1) as f32,
            ],
        );
    }
    /// Updates only the output-frame origin `[x0, y0]` for a new export band while
    /// keeping the installed pipeline vignette parameters intact.
    pub(crate) fn set_vignette_origin(&mut self, origin: [u32; 2]) {
        self.params[slot::VIGNETTE_FRAME.start + 1] = origin[0] as f32;
        self.params[slot::VIGNETTE_FRAME.start + 2] = origin[1] as f32;
    }
    /// Whether this parameter block enables SDR Highlight Priority or Color Priority
    /// post-crop vignette inside `develop.wgsl`.
    pub(crate) fn has_pipeline_vignette(&self) -> bool {
        self.get(slot::VIGNETTE)[1] != 0.
    }
    /// Adds the masks' weights and adjustments. `false` when the port cannot render
    /// them: Texture, Clarity, Sharpness and Noise are applied around this stage on
    /// the CPU, and more masks than the parameters hold.
    pub(crate) fn set_masks(
        &mut self,
        im: Source,
        r: &Recipe,
        weights: Option<&crate::develop::masks::MaskWeights>,
    ) -> bool {
        use crate::develop::masks::local;
        let Some(w) = weights else {
            return true;
        };
        let n = w.groups();
        if n == 0 {
            return true;
        }
        // A mask's Clarity and Texture render on the CPU (`scene_stage`, `detail`).
        if n > crate::model::masks::MAX_GROUPS
            || w.deltas
                .iter()
                .any(|d| local::uses(d, &[local::slot::CLARITY, local::slot::TEXTURE]))
        {
            return false;
        }
        let words = n.div_ceil(4);
        self.set(slot::MASKS, &[n as f32]);
        self.set(slot::MASK_WORDS, &[words as f32]);
        let deltas = self.push(w.deltas.iter().flatten().copied());
        self.set(slot::MASK_DELTAS, &[deltas]);
        if w.has_grades() {
            let mut offsets = Vec::with_capacity(n);
            for curve in &w.grades {
                let at = match curve {
                    Some(c) => self.push(c.gain.iter().flatten().copied()),
                    None => -1.,
                };
                offsets.push(at);
            }
            let table = self.push(offsets);
            self.set(slot::MASK_GRADES, &[table]);
        } else {
            self.set(slot::MASK_GRADES, &[-1.]);
        }
        if w.has_curves() {
            let mut header = Vec::with_capacity(n * 5);
            for curve in &w.curves {
                match curve {
                    Some(c) => {
                        let m_off = match &c.master {
                            Some(lut) => self.push(lut.values().iter().copied()),
                            None => -1.,
                        };
                        let r_off = match &c.channels[0] {
                            Some(lut) => self.push(lut.values().iter().copied()),
                            None => -1.,
                        };
                        let g_off = match &c.channels[1] {
                            Some(lut) => self.push(lut.values().iter().copied()),
                            None => -1.,
                        };
                        let b_off = match &c.channels[2] {
                            Some(lut) => self.push(lut.values().iter().copied()),
                            None => -1.,
                        };
                        header.extend_from_slice(&[m_off, r_off, g_off, b_off, c.refine]);
                    }
                    None => {
                        header.extend_from_slice(&[-1., -1., -1., -1., 1.]);
                    }
                }
            }
            let curves_off = self.push(header);
            self.set(slot::MASK_CURVES, &[curves_off]);
        } else {
            self.set(slot::MASK_CURVES, &[-1.]);
        }
        // Black & white leaves Point Color out.
        let points = if w.has_point_colors() && !r.effects.monochrome {
            let mut table = vec![w.visualizes_range() as u8 as f32];
            for swatches in &w.point_colors {
                table.extend(match swatches {
                    Some(p) => [self.push(p.params()), p.len() as f32],
                    None => [-1., 0.],
                });
            }
            self.push(table)
        } else {
            -1.
        };
        self.set(slot::MASK_POINTS, &[points]);
        let math = local::LocalMath::new(&im.metadata, r);
        self.set(slot::LOCAL_WB, math.white_balance.as_flattened());
        if w.deltas.iter().any(|d| local::uses(d, &local::SCENE_SLOTS)) {
            let masks = self.push(crate::develop::scene_tone::gpu_mask_table());
            self.set(slot::SCENE_TABLES, &[masks]);
        }
        let lights = crate::develop::masks::light::MaskLights::new(&im.metadata, r, w);
        let table = match &lights {
            Some(l) => self.push(l.params()),
            None => -1.,
        };
        self.set(slot::MASK_LIGHTS, &[table]);
        // Only a mask's white balance (relative, or a light of its own) modifies S1
        // camera color; masks that leave S1 alone can reuse the kept camera-color buffer
        // on the GPU just like unmasked edits.
        if lights.is_some() || w.uses(&[local::slot::TEMPERATURE, local::slot::TINT]) {
            self.color = None;
        }
        self.weights = w.packed();
        true
    }
    /// Replaces only the packed per-pixel mask weights for a new band of the same
    /// photo and recipe, reusing the mask header and tables installed by [`Self::set_masks`].
    pub(crate) fn update_mask_weights(&mut self, w: &crate::develop::masks::MaskWeights) {
        self.weights = w.packed();
    }
}
