//! GPU port of the per-pixel color and tone stage (`develop.wgsl`). Samples from the
//! stage cache stay on the device while only the recipe changes; parameters and tables
//! are uploaded per render. The result is read back for the CPU finishing steps.
use super::Processor;
use crate::color::OutputSpace;
use crate::develop::pipeline::{
    Samples,
    pixel_params::{PixelParams, slot},
};
use crate::rendered::Rendered;
use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use std::ops::Range;
use std::sync::{Arc, Weak, mpsc};
use wgpu::util::DeviceExt;

/// Invocations per workgroup, as declared in `develop.wgsl`.
const GROUP: u32 = 256;
/// Stand-in position for samples outside the photo; `develop.wgsl` tests against it
/// rather than NaN, which shader compilers may assume never occurs.
const OUTSIDE: f32 = -3e38;

/// Which features a develop pipeline is compiled with: `develop.wgsl` tests them as
/// constants, so a pipeline without one leaves its code out. A shader carrying every
/// feature runs fewer pixels at a time on small GPUs (an Intel UHD 620 ran it eight at
/// a time); a pass that needs less of it runs a smaller program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Variant {
    /// Mask adjustments.
    pub(crate) masks: bool,
    /// Per-mask point curves (`P_MASK_CURVES >= 0`).
    pub(crate) local_curves: bool,
    /// Masks' own Point Color swatches (`P_MASK_POINTS >= 0`).
    pub(crate) local_points: bool,
    /// The color mixer, Point Color, a look's RGB table, color grading and the color
    /// controls (`ADJUST`).
    pub(crate) color: bool,
    /// The Shadows/Highlights map.
    pub(crate) local: bool,
    /// Dehaze.
    pub(crate) dehaze: bool,
    /// An HDR master: the scene tone stage's HDR Whites and Blacks, and the profile's
    /// HDR finish, written unclipped as linear ProPhoto in place of display values
    /// (`pixel_params_hdr`).
    pub(crate) hdr: bool,
    /// The space the pass encodes its output in: an export's, or ProPhoto for a
    /// preview's threshold view; sRGB (0) compiles out the matrix and the other
    /// transfer curves.
    pub(crate) output_space: OutputSpace,
    /// When true (with `output_space == Srgb` and `!hdr`), writes the ProPhoto judged
    /// output alongside sRGB in the second half of `output` (`output[3*n..6*n]`) in a
    /// single pass.
    pub(crate) judged: bool,
    /// When true (and `!hdr`), stops before output encoding and writes unclipped linear
    /// Rec. 2020 D65 for `display`-stage extension filters.
    pub(crate) linear_rec2020: bool,
    /// When true, the pass reads cached S1 camera color (`Keep::Read`) and compiles out
    /// `scene_color`, `negative` and camera-table lookups to cut register pressure.
    pub(crate) kept_read: bool,
    /// Profile LookTable (`P_LOOK`).
    pub(crate) look: bool,
    /// Enhanced profile / look HSV table (`P_ENH`).
    pub(crate) enh: bool,
    /// Enhanced profile / look tone curve (`P_ENH_CURVE`).
    pub(crate) enh_curve: bool,
    /// RAW SDR pre-tone-curve Vibrance table (`P_RAW_VIBRANCE`).
    pub(crate) raw_vibrance: bool,
    /// RAW SDR pre-tone-curve Color Mixer / HSL (`P_RAW_HSL`).
    pub(crate) raw_hsl: bool,
    /// PV2012 profile tone curve operator for SDR rendered files (`P_RENDERED_TONE`).
    pub(crate) rendered_tone: bool,
    /// Sample `P_LOOK` and `P_ENH` via exact `f32` `textureLoad` on 3D `Rgba32Float`
    /// textures (`bindings 9..10`) for vectorized 128-bit TMU reads and 3D tiled caching.
    pub(crate) tex_lut: bool,
    /// When true, `P_TONE`'s `(x, y)` knots lie on the uniform `[0, 1]` lattice
    /// `i / (n - 1)`, allowing an O(1) direct index instead of a binary search.
    pub(crate) tone_uniform: bool,
    /// Levels, parametric curve, master point curve, or RGB channel curves.
    pub(crate) curves: bool,
    /// Clarity map or Clarity curves inside `local_gain`.
    pub(crate) clarity: bool,
    /// SDR Highlight Priority (S3) or Color Priority (S4) post-crop vignette.
    pub(crate) vignette: bool,
}
impl Variant {
    /// Everything.
    #[cfg(test)]
    pub(crate) const FULL: Self = Self {
        masks: true,
        local_curves: true,
        local_points: true,
        color: true,
        local: true,
        dehaze: true,
        hdr: false,
        output_space: OutputSpace::Srgb,
        judged: false,
        linear_rec2020: false,
        kept_read: false,
        look: true,
        enh: true,
        enh_curve: true,
        raw_vibrance: true,
        raw_hsl: true,
        rendered_tone: true,
        tex_lut: false,
        tone_uniform: false,
        curves: true,
        clarity: true,
        vignette: true,
    };
    /// An HDR master's: what an HDR edit uses (`model::hdr::check_recipe`).
    #[cfg(test)]
    pub(crate) const HDR: Self = Self {
        masks: false,
        local_curves: false,
        local_points: false,
        color: false,
        local: false,
        dehaze: false,
        hdr: true,
        output_space: OutputSpace::Srgb,
        judged: false,
        linear_rec2020: false,
        kept_read: false,
        look: true,
        enh: true,
        enh_curve: true,
        raw_vibrance: false,
        raw_hsl: false,
        rendered_tone: false,
        tex_lut: false,
        tone_uniform: false,
        curves: true,
        clarity: false,
        vignette: false,
    };
    /// Numeric code for `OutputSpace` matching `develop.wgsl` and `export_finish.wgsl`.
    pub(crate) const fn output_space_code(space: OutputSpace) -> u32 {
        match space {
            OutputSpace::Srgb => 0,
            OutputSpace::AdobeRgb => 1,
            OutputSpace::ProPhoto => 2,
        }
    }
    /// The WGSL constants (and optional 3D LUT texture bindings) `develop.wgsl` reads.
    pub(crate) fn constants(self) -> String {
        let lut_helpers = if self.tex_lut {
            "@group(0) @binding(9) var look_tex: texture_3d<f32>;\n\
             @group(0) @binding(10) var enh_tex: texture_3d<f32>;\n\
             fn lookup_tex3d_exact(tex: texture_3d<f32>, dims: vec3<u32>, h: f32, s: f32, v: f32) -> vec3<f32> {\n\
                 let fx = rem_euclid(h, 1.0) * f32(dims.x);\n\
                 let fy = clamp(s, 0.0, 1.0) * f32(dims.y - 1u);\n\
                 let fz = clamp(v, 0.0, 1.0) * f32(dims.z - 1u);\n\
                 let bx = u32(floor(fx));\n\
                 let by = u32(floor(fy));\n\
                 let bz = u32(floor(fz));\n\
                 let tx = fx - f32(bx);\n\
                 let ty = fy - f32(by);\n\
                 let tz = fz - f32(bz);\n\
                 let x0 = bx % dims.x;\n\
                 let x1 = select(x0 + 1u, 0u, x0 + 1u >= dims.x);\n\
                 let y0 = by;\n\
                 let y1 = min(by + 1u, dims.y - 1u);\n\
                 let z0 = bz;\n\
                 let z1 = min(bz + 1u, dims.z - 1u);\n\
                 let c000 = textureLoad(tex, vec3(y0, x0, z0), 0).xyz;\n\
                 let c010 = textureLoad(tex, vec3(y1, x0, z0), 0).xyz;\n\
                 let c100 = textureLoad(tex, vec3(y0, x1, z0), 0).xyz;\n\
                 let c110 = textureLoad(tex, vec3(y1, x1, z0), 0).xyz;\n\
                 let c00 = mix(c000, c010, ty);\n\
                 let c10 = mix(c100, c110, ty);\n\
                 let lo = mix(c00, c10, tx);\n\
                 if z0 == z1 {\n\
                     return lo;\n\
                 }\n\
                 let c001 = textureLoad(tex, vec3(y0, x0, z1), 0).xyz;\n\
                 let c011 = textureLoad(tex, vec3(y1, x0, z1), 0).xyz;\n\
                 let c101 = textureLoad(tex, vec3(y0, x1, z1), 0).xyz;\n\
                 let c111 = textureLoad(tex, vec3(y1, x1, z1), 0).xyz;\n\
                 let c01 = mix(c001, c011, ty);\n\
                 let c11 = mix(c101, c111, ty);\n\
                 return mix(lo, mix(c01, c11, tx), tz);\n\
             }\n\
             fn lookup_look_sdr(data: i32, dims: vec3<u32>, h: f32, s: f32, v: f32) -> vec3<f32> {\n\
                 return lookup_tex3d_exact(look_tex, dims, h, s, v);\n\
             }\n\
             fn lookup_enh_sdr(data: i32, dims: vec3<u32>, h: f32, s: f32, v: f32) -> vec3<f32> {\n\
                 return lookup_tex3d_exact(enh_tex, dims, h, s, v);\n\
             }\n"
        } else {
            "fn lookup_look_sdr(data: i32, dims: vec3<u32>, h: f32, s: f32, v: f32) -> vec3<f32> {\n\
                 return table_lookup(Table(data, dims, false), h, s, v);\n\
             }\n\
             fn lookup_enh_sdr(data: i32, dims: vec3<u32>, h: f32, s: f32, v: f32) -> vec3<f32> {\n\
                 return table_lookup(Table(data, dims, false), h, s, v);\n\
             }\n"
        };
        format!(
            "const V_MASKS: bool = {};\nconst V_LOCAL_CURVES: bool = {};\nconst V_LOCAL_POINTS: bool = {};\nconst V_COLOR: bool = {};\nconst V_LOCAL: bool = {};\nconst V_DEHAZE: bool = {};\nconst V_HDR: bool = {};\nconst V_OUTPUT_SPACE: u32 = {}u;\nconst V_JUDGED: bool = {};\nconst V_LINEAR_REC2020: bool = {};\nconst V_KEPT_READ: bool = {};\nconst V_LOOK: bool = {};\nconst V_ENH: bool = {};\nconst V_ENH_CURVE: bool = {};\nconst V_RAW_VIBRANCE: bool = {};\nconst V_RAW_HSL: bool = {};\nconst V_RENDERED_TONE: bool = {};\nconst V_TONE_UNIFORM: bool = {};\nconst V_CURVES: bool = {};\nconst V_CLARITY: bool = {};\nconst V_VIGNETTE: bool = {};\n{lut_helpers}",
            self.masks,
            self.local_curves,
            self.local_points,
            self.color,
            self.local,
            self.dehaze,
            self.hdr,
            Self::output_space_code(self.output_space),
            self.judged,
            self.linear_rec2020,
            self.kept_read,
            self.look,
            self.enh,
            self.enh_curve,
            self.raw_vibrance,
            self.raw_hsl,
            self.rendered_tone,
            self.tone_uniform,
            self.curves,
            self.clarity,
            self.vignette,
        )
    }
    /// Whether `params`'s profile tone curve `(x, y)` knots lie on the uniform
    /// `i / (n - 1)` grid over `[0, 1]`.
    pub(crate) fn has_uniform_tone(params: &PixelParams) -> bool {
        if let Some(st) = &params.static_tables {
            return st.tone_uniform;
        }
        let base = params.get(slot::TONE)[0];
        let count = params.get(slot::TONE_COUNT)[0];
        if base < 0. || !base.is_finite() || count < 2. || !count.is_finite() {
            return false;
        }
        let base = base as usize;
        let n = count as usize;
        let Some(slice) = params
            .tables
            .get(base..base.saturating_add(n.saturating_mul(2)))
        else {
            return false;
        };
        crate::develop::pipeline::pixel_params::is_uniform_tone_curve((0..n).map(|i| slice[i * 2]))
    }
    /// What a pass with `params` needs in `output_space`.
    pub(super) fn of_in(params: &PixelParams, output_space: OutputSpace) -> Self {
        let set = |at: Range<usize>| params.get(at)[0] != 0.;
        let at = |at: Range<usize>| params.get(at)[0] >= 0.;
        let masks = !params.weights.is_empty();
        let local = set(slot::LOCAL);
        let levels = params.get(slot::LEVELS);
        let channels = params.get(slot::CHANNELS);
        Self {
            masks,
            local_curves: masks && at(slot::MASK_CURVES),
            local_points: masks && at(slot::MASK_POINTS),
            color: at(slot::MIXER)
                || at(slot::POINT)
                || (at(slot::RGB) && params.get(slot::RGB)[5] != 0.)
                || at(slot::GRADE)
                || set(slot::ADJUST),
            local,
            // A mask's Dehaze adds to the recipe's.
            dehaze: set(slot::DEHAZE) || masks,
            hdr: at(slot::HDR),
            output_space,
            judged: false,
            linear_rec2020: false,
            kept_read: false,
            look: at(slot::LOOK),
            enh: at(slot::ENH),
            enh_curve: at(slot::ENH_CURVE),
            raw_vibrance: at(slot::RAW_VIBRANCE),
            raw_hsl: at(slot::RAW_HSL),
            rendered_tone: set(slot::RENDERED_TONE),
            tex_lut: false,
            tone_uniform: Self::has_uniform_tone(params),
            curves: levels[0] != 0.
                || levels[1] != 1.
                || levels[2] != 1.
                || at(slot::PARAMETRIC_LUT)
                || at(slot::MASTER)
                || channels[0] >= 0.
                || channels[1] >= 0.
                || channels[2] >= 0.,
            clarity: local
                && (params.get(slot::LOCAL_A)[2] >= 0.
                    || at(slot::CLARITY_MAP)
                    || at(slot::CLARITY_BASE)
                    || at(slot::CLARITY_PIX)),
            vignette: !at(slot::HDR) && params.has_pipeline_vignette(),
        }
    }
}
/// Unfiltered 3D `Rgba32Float` textures for a profile's `P_LOOK` and `P_ENH` HSV LUTs,
/// cached per [`crate::develop::pipeline::pixel_params::StaticProfileTables`] identity.
struct ProfileLutTextures {
    stand_in: wgpu::TextureView,
    cached: Option<(
        Weak<crate::develop::pipeline::pixel_params::StaticProfileTables>,
        Option<wgpu::TextureView>,
        Option<wgpu::TextureView>,
    )>,
}

impl ProfileLutTextures {
    fn new(device: &wgpu::Device) -> Self {
        let stand_in = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Profile 3D LUT stand-in"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            stand_in,
            cached: None,
        }
    }

    fn upload_3d(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[f32],
        slot_val: [f32; 5],
        label: &str,
    ) -> Option<wgpu::TextureView> {
        if slot_val[0] < 0. {
            return None;
        }
        let off = slot_val[0] as usize;
        let (h, s, v) = (slot_val[1] as u32, slot_val[2] as u32, slot_val[3] as u32);
        let max_dim = device.limits().max_texture_dimension_3d;
        if h == 0 || s == 0 || v == 0 || h > max_dim || s > max_dim || v > max_dim {
            return None;
        }
        let cells = (h as usize) * (s as usize) * (v as usize);
        let src = data.get(off..off.checked_add(cells * 3)?)?;
        let mut rgba = Vec::with_capacity(cells * 4);
        for c in src.as_chunks::<3>().0 {
            rgba.extend_from_slice(&[c[0], c[1], c[2], 0.0]);
        }
        let size = wgpu::Extent3d {
            width: s,
            height: h,
            depth_or_array_layers: v,
        };
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            tex.as_image_copy(),
            bytemuck::cast_slice(&rgba),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(s * 16),
                rows_per_image: Some(h),
            },
            size,
        );
        Some(tex.create_view(&Default::default()))
    }

    fn views_for(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        st: Option<&Arc<crate::develop::pipeline::pixel_params::StaticProfileTables>>,
    ) -> (wgpu::TextureView, wgpu::TextureView, bool) {
        let Some(st) = st else {
            return (self.stand_in.clone(), self.stand_in.clone(), false);
        };
        if let Some((weak, look, enh)) = &self.cached
            && weak.as_ptr() == Arc::as_ptr(st)
            && weak.strong_count() > 0
        {
            let ok = (st.look[0] < 0. || look.is_some()) && (st.enh[0] < 0. || enh.is_some());
            return (
                look.clone().unwrap_or_else(|| self.stand_in.clone()),
                enh.clone().unwrap_or_else(|| self.stand_in.clone()),
                ok,
            );
        }
        let look = Self::upload_3d(device, queue, &st.data, st.look, "Profile Look 3D LUT");
        let enh = Self::upload_3d(device, queue, &st.data, st.enh, "Profile Enhanced 3D LUT");
        let ok = (st.look[0] < 0. || look.is_some()) && (st.enh[0] < 0. || enh.is_some());
        let lv = look.clone().unwrap_or_else(|| self.stand_in.clone());
        let ev = enh.clone().unwrap_or_else(|| self.stand_in.clone());
        self.cached = Some((Arc::downgrade(st), look, enh));
        (lv, ev, ok)
    }
}

pub(super) struct Developer {
    pub(super) layout: wgpu::BindGroupLayout,
    /// Develop pipelines compiled so far, one per variant.
    pipelines: Vec<(Variant, wgpu::ComputePipeline)>,
    pipeline_layout: wgpu::PipelineLayout,
    /// The pass's parameters, tables and mask weights, kept and written in place:
    /// creating a buffer of them per render took about 25 ms on an Intel UHD 620.
    inputs: [Option<wgpu::Buffer>; 5],
    /// Static profile-table prefix currently resident at offset 0 of `inputs[1]`, so
    /// slider ticks only upload the small dynamic tail via `queue.write_buffer`.
    uploaded_static: Option<Weak<crate::develop::pipeline::pixel_params::StaticProfileTables>>,
    /// Packed mask weights currently resident in `inputs[2]`, so slider drags on a
    /// masked photo avoid re-uploading tens of megabytes of unchanged mask weights.
    uploaded_weights: Option<Weak<Vec<u32>>>,
    /// Unfiltered `Rgba32Float` 3D LUT textures sampled via exact trilinear `textureLoad`.
    lut_textures: Option<ProfileLutTextures>,
    /// The Shadows/Highlights map's grids on the device, most recently used first: one
    /// per map base, which a slider drag's renders share (`PixelParams::grid`).
    grids: Vec<(crate::develop::local_tone::MapGrid, wgpu::Buffer)>,
    /// Uploaded sample sets, most recently used first, so switching between Fit and
    /// 100% does not upload again.
    pub(super) samples: Vec<Uploaded>,
}
/// The camera color (S1: white balance, the profile's matrix and HueSatMap, Camera
/// Calibration) of one set of samples, for the recipe as it reads it
/// (`PixelParams::color`): no Basic slider, nor Exposure, changes it, so the develop pass
/// reads it instead of computing it again while they move.
pub(super) struct Kept {
    pixels: wgpu::Buffer,
    positions: wgpu::Buffer,
    recipe: crate::model::recipe::Recipe,
    color: wgpu::Buffer,
    /// A submitted pass wrote `color` for these samples and `recipe`. Until then it is
    /// written again: a pass recorded but never submitted (a cancelled render) left it
    /// as it was. `recipe` is that of the last render of these samples, written or not.
    written: bool,
    /// The pass being recorded writes it; marked written once submitted. Recording the
    /// next pass clears it: a pass recorded earlier was never submitted.
    pending: bool,
}
/// What a develop pass does with the kept camera color of its samples; the value is
/// the shader's `size.z`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keep {
    /// Computes the color.
    Run = 0,
    /// Reads the kept color.
    Read = 1,
    /// Computes the color and keeps it.
    Write = 2,
}
impl Keep {
    /// From the samples' entry, when there is one: whether its recipe is this render's,
    /// and whether a submitted pass wrote it. It is kept from the second render with the
    /// same recipe, so a white balance drag, where every value is new, does not pay for
    /// writing it.
    pub(super) fn step(entry: Option<(bool, bool)>) -> Self {
        match entry {
            Some((true, true)) => Self::Read,
            Some((true, false)) => Self::Write,
            _ => Self::Run,
        }
    }
    /// As [`Self::step`] for a second pass over the same samples in the same encoder:
    /// it reads the color once a submitted pass wrote it for this recipe, or the first
    /// pass, recorded just before it, writes it; otherwise it computes it without
    /// keeping it, so a white balance drag doesn't pay to write it twice.
    pub(super) fn paired(entry: Option<(bool, bool, bool)>) -> Self {
        match entry {
            Some((true, written, pending)) if written || pending => Self::Read,
            _ => Self::Run,
        }
    }
}
/// Sample sets whose camera color is kept: the Fit and its draft, and a 100% region.
const KEPT: usize = 3;
impl Kept {
    /// Whether a submitted pass wrote it, so later renders read it.
    #[cfg(test)]
    pub(super) fn read_once(&self) -> bool {
        self.written
    }
}
/// Marks the kept color written once the pass that writes it is submitted: the last
/// recorded, as each develop pass is submitted before the next is recorded. A second
/// pass over the same samples in the same encoder only reads it ([`Keep::paired`]).
pub(super) fn submitted(kept: &mut [Kept]) {
    for k in kept.iter_mut().filter(|k| k.pending) {
        k.pending = false;
        k.written = true;
    }
}

/// Selects the S1 camera-color keep mode (`Keep::Run`, `Keep::Write`, `Keep::Read`)
/// and buffer for `pixels`/`positions` under `params`, updating `kept` in place.
#[cfg(feature = "webgpu")]
pub(super) fn prepare_kept(
    device: &wgpu::Device,
    kept: &mut Vec<Kept>,
    pixels: &wgpu::Buffer,
    positions: &wgpu::Buffer,
    params: &PixelParams,
    n: u64,
) -> (u32, Option<wgpu::Buffer>) {
    for k in kept.iter_mut() {
        k.pending = false;
    }
    match &params.color {
        Some(recipe) => {
            let bytes = n * 12;
            let entry = kept
                .iter()
                .position(|k| k.pixels == *pixels && k.positions == *positions)
                .map(|i| kept.remove(i))
                .filter(|k| k.color.size() >= bytes);
            let step = Keep::step(entry.as_ref().map(|k| (k.recipe == *recipe, k.written)));
            let color = match entry {
                Some(k) => k.color,
                None => device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Kept camera color"),
                    size: bytes,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }),
            };
            kept.insert(
                0,
                Kept {
                    pixels: pixels.clone(),
                    positions: positions.clone(),
                    recipe: recipe.clone(),
                    color: color.clone(),
                    written: step == Keep::Read,
                    pending: step == Keep::Write,
                },
            );
            kept.truncate(KEPT);
            (step as u32, Some(color))
        }
        _ => (0, None),
    }
}

/// As [`prepare_kept`] for a second pass over the same samples in the same encoder:
/// reads what the first pass kept or found written without mutating `kept`.
#[cfg(feature = "webgpu")]
pub(super) fn prepare_kept_paired(
    kept: &[Kept],
    pixels: &wgpu::Buffer,
    positions: &wgpu::Buffer,
    params: &PixelParams,
    n: u64,
) -> (u32, Option<wgpu::Buffer>) {
    match &params.color {
        Some(recipe) => {
            let entry = kept.iter().find(|k| {
                k.pixels == *pixels && k.positions == *positions && k.color.size() >= n * 12
            });
            let step = Keep::paired(entry.map(|k| (k.recipe == *recipe, k.written, k.pending)));
            (step as u32, entry.map(|k| k.color.clone()))
        }
        _ => (0, None),
    }
}
/// Map grids kept: a Fit, its draft and a 100% region share one per map base.
const GRIDS: usize = 2;
/// Uploaded sample sets kept, and their device memory budget.
const UPLOADS: usize = 3;
const UPLOAD_BUDGET: u64 = 512 << 20;
pub(super) struct Uploaded {
    pub(super) source: Arc<Samples>,
    pub(super) pixels: wgpu::Buffer,
    pub(super) positions: wgpu::Buffer,
    pub(super) output: wgpu::Buffer,
    pub(super) staging: wgpu::Buffer,
}
impl Developer {
    pub(super) fn create_layouts(
        device: &wgpu::Device,
    ) -> (wgpu::BindGroupLayout, wgpu::PipelineLayout) {
        Self::create_layouts_with_tex(device, false)
    }
    pub(super) fn create_layouts_with_tex(
        device: &wgpu::Device,
        tex_lut: bool,
    ) -> (wgpu::BindGroupLayout, wgpu::PipelineLayout) {
        let mut entries: Vec<_> = (0..9)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: if binding == 5 {
                        wgpu::BufferBindingType::Uniform
                    } else {
                        wgpu::BufferBindingType::Storage {
                            read_only: !matches!(binding, 2 | 8),
                        }
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        if tex_lut {
            for binding in [9u32, 10u32] {
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                });
            }
        }
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Develop buffers"),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Develop layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        (layout, pipeline_layout)
    }
    pub(super) fn compile_pipeline(
        device: &wgpu::Device,
        pipeline_layout: &wgpu::PipelineLayout,
        variant: Variant,
    ) -> wgpu::ComputePipeline {
        let source = crate::develop::pipeline::pixel_params::wgsl_prelude()
            + &variant.constants()
            + include_str!("develop.wgsl");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Develop"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Develop"),
            layout: Some(pipeline_layout),
            module: &shader,
            entry_point: Some("develop"),
            compilation_options: Default::default(),
            cache: None,
        })
    }
    #[cfg(feature = "webgpu")]
    pub(super) fn new(device: &wgpu::Device) -> Self {
        Self::new_with_tex(device, false)
    }
    pub(super) fn new_with_tex(device: &wgpu::Device, tex_lut: bool) -> Self {
        let (layout, pipeline_layout) = Self::create_layouts_with_tex(device, tex_lut);
        let lut_textures = tex_lut.then(|| ProfileLutTextures::new(device));
        Self {
            layout,
            pipelines: Vec::new(),
            pipeline_layout,
            inputs: Default::default(),
            uploaded_static: None,
            uploaded_weights: None,
            lut_textures,
            grids: Vec::new(),
            samples: Vec::new(),
        }
    }
    /// Input `slot` (parameters, tables, weights, an empty grid or kept color), at
    /// least 16 bytes.
    pub(super) fn input_buffer(&mut self, device: &wgpu::Device, slot: usize) -> wgpu::Buffer {
        self.sized(device, slot, 16)
    }
    /// Input `slot` with room for `size` bytes, grown when too small.
    fn sized(&mut self, device: &wgpu::Device, slot: usize, size: u64) -> wgpu::Buffer {
        let kept = &mut self.inputs[slot];
        if kept.as_ref().is_none_or(|b| b.size() < size) {
            if slot == 1 {
                self.uploaded_static = None;
            } else if slot == 2 {
                self.uploaded_weights = None;
            }
            *kept = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(
                    [
                        "Develop parameters",
                        "Develop tables",
                        "Mask weights",
                        "No map",
                        "No kept color",
                    ][slot],
                ),
                size: size.next_power_of_two(),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        kept.clone().expect("created above")
    }
    /// Uploads `params.static_tables` (only when changed or the buffer grew) and the
    /// small dynamic tail `params.tables` into `inputs[1]`.
    pub(super) fn upload_tables(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &PixelParams,
    ) -> wgpu::Buffer {
        let total_bytes = (params.tables_len() as u64 * 4).next_multiple_of(4).max(16);
        let buffer = self.sized(device, 1, total_bytes);
        let static_slice = params.static_tables_slice();
        let static_bytes = (static_slice.len() as u64) * 4;
        let same_static = match (&self.uploaded_static, &params.static_tables) {
            (Some(prev), Some(curr)) => {
                prev.as_ptr() == Arc::as_ptr(curr) && prev.strong_count() > 0
            }
            (None, None) => true,
            _ => false,
        };
        if !same_static {
            if !static_slice.is_empty() {
                queue.write_buffer(&buffer, 0, bytemuck::cast_slice(static_slice));
            }
            self.uploaded_static = params.static_tables.as_ref().map(Arc::downgrade);
        }
        if !params.tables.is_empty() {
            queue.write_buffer(&buffer, static_bytes, bytemuck::cast_slice(&params.tables));
        }
        buffer
    }
    /// Uploads packed mask `weights` into `inputs[2]` only when the `Arc<Vec<u32>>`
    /// identity changed or the buffer grew.
    pub(super) fn upload_weights(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        weights: &Arc<Vec<u32>>,
    ) -> wgpu::Buffer {
        if weights.is_empty() {
            return self.input_buffer(device, 2);
        }
        let bytes: &[u8] = bytemuck::cast_slice(weights);
        let size = (bytes.len() as u64).next_multiple_of(4).max(16);
        let buffer = self.sized(device, 2, size);
        let same = self
            .uploaded_weights
            .as_ref()
            .is_some_and(|prev| prev.strong_count() > 0 && prev.as_ptr() == Arc::as_ptr(weights));
        if !same {
            queue.write_buffer(&buffer, 0, bytes);
            self.uploaded_weights = Some(Arc::downgrade(weights));
        }
        buffer
    }
    /// Input `slot` (parameters, tables, weights) holding `data`: grown when too small,
    /// and written through `queue`, which copies it before the passes of the next
    /// submission and after those of earlier ones. Each develop pass is submitted
    /// before the next is recorded.
    pub(super) fn input(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: usize,
        data: &[u8],
    ) -> wgpu::Buffer {
        let size = (data.len() as u64).next_multiple_of(4).max(16);
        let buffer = self.sized(device, slot, size);
        if !data.is_empty() {
            queue.write_buffer(&buffer, 0, data);
        }
        buffer
    }
    /// The device's copy of `grid`, uploaded unless kept; without one, an empty buffer.
    /// Reuses an evicted grid buffer of sufficient size via `queue.write_buffer` so
    /// Exposure drags do not allocate and destroy a multi-megabyte GPU buffer per tick.
    pub(super) fn grid(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: Option<&crate::develop::local_tone::MapGrid>,
    ) -> wgpu::Buffer {
        let Some(grid) = grid else {
            return self.input_buffer(device, 3);
        };
        let buffer = match self.grids.iter().position(|(g, _)| g.same(grid)) {
            Some(i) => self.grids.remove(i).1,
            None => {
                let values = grid.values();
                let bytes: &[u8] = bytemuck::cast_slice(&values);
                let reused = (self.grids.len() >= GRIDS)
                    .then(|| self.grids.pop().map(|(_, b)| b))
                    .flatten()
                    .filter(|b| b.size() >= bytes.len() as u64);
                match reused {
                    Some(buf) => {
                        queue.write_buffer(&buf, 0, bytes);
                        buf
                    }
                    None => device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Shadows/Highlights map"),
                        contents: bytes,
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    }),
                }
            }
        };
        self.grids.insert(0, (grid.clone(), buffer.clone()));
        self.grids.truncate(GRIDS);
        buffer
    }
    /// The develop pipeline for `variant`, compiled on first use.
    pub(super) fn pipeline(
        &mut self,
        device: &wgpu::Device,
        variant: Variant,
    ) -> wgpu::ComputePipeline {
        if let Some((_, p)) = self.pipelines.iter().find(|(v, _)| *v == variant) {
            return p.clone();
        }
        let pipeline = Self::compile_pipeline(device, &self.pipeline_layout, variant);
        self.pipelines.push((variant, pipeline.clone()));
        pipeline
    }
}
/// Samples made on the device (`resident.rs`), and the develop stage's output.
pub(crate) struct DeviceSamples {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: wgpu::Buffer,
    pub(super) positions: wgpu::Buffer,
    pub(super) output: wgpu::Buffer,
}
/// What the develop stage reads: samples prepared on the CPU, or on the device.
#[derive(Clone, Copy)]
pub(crate) enum Input<'a> {
    Cpu(&'a Arc<Samples>),
    Device(&'a DeviceSamples),
}
impl Input<'_> {
    pub(super) fn size(&self) -> (u32, u32) {
        match self {
            Input::Cpu(s) => (s.width, s.height),
            Input::Device(s) => (s.width, s.height),
        }
    }
}
impl Developer {
    /// Makes `samples` the most recent upload, uploading them unless they are there.
    pub(super) fn upload(&mut self, device: &wgpu::Device, samples: &Arc<Samples>) {
        let developer = self;
        let n = samples.pixels.len() as u64;
        if let Some(i) = developer
            .samples
            .iter()
            .position(|u| Arc::ptr_eq(&u.source, samples))
        {
            let uploaded = developer.samples.remove(i);
            developer.samples.insert(0, uploaded);
        } else {
            // Release the least recently used buffers before allocating more.
            let bytes = |u: &Uploaded| u.source.pixels.len() as u64 * 44;
            developer.samples.truncate(UPLOADS - 1);
            while developer.samples.iter().map(bytes).sum::<u64>() + n * 44 > UPLOAD_BUDGET
                && developer.samples.pop().is_some()
            {}
            let positions: Vec<[f32; 2]> = samples
                .positions
                .iter()
                .map(|p| if p[0].is_nan() { [OUTSIDE; 2] } else { *p })
                .collect();
            let init = |label, contents: &[u8]| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: wgpu::BufferUsages::STORAGE,
                })
            };
            let buffer = |label, usage| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: n * 12,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let uploaded = Uploaded {
                source: samples.clone(),
                pixels: init("Develop samples", bytemuck::cast_slice(&samples.pixels)),
                positions: init("Develop positions", bytemuck::cast_slice(&positions)),
                output: buffer(
                    "Developed pixels",
                    wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                ),
                staging: buffer(
                    "Develop readback",
                    wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                ),
            };
            developer.samples.insert(0, uploaded);
        }
    }
}
impl Processor {
    /// Uploads CPU samples unless they are on the device already, and records the
    /// develop pass; returns the buffers that hold its result and the samples'
    /// positions (`OUTSIDE` where there is no photo).
    pub(super) fn record_develop(
        &mut self,
        input: Input,
        params: &PixelParams,
        encoder: &mut wgpu::CommandEncoder,
    ) -> (wgpu::Buffer, wgpu::Buffer) {
        self.record_develop_with(
            input,
            params,
            params.space,
            None,
            false,
            false,
            false,
            encoder,
        )
    }
    /// Records the develop pass writing unclipped linear Rec. 2020 D65 for
    /// `display`-stage extension filters.
    pub(super) fn record_develop_linear_rec2020(
        &mut self,
        input: Input,
        params: &PixelParams,
        encoder: &mut wgpu::CommandEncoder,
    ) -> (wgpu::Buffer, wgpu::Buffer) {
        self.record_develop_with(
            input,
            params,
            crate::color::OutputSpace::Srgb,
            None,
            false,
            false,
            true,
            encoder,
        )
    }
    /// Single-pass dual-output develop: writes sRGB into `into[0..3*n]` and ProPhoto
    /// (for histogram / clipping judgment) into `into[3*n..6*n]` in one compute dispatch.
    pub(super) fn record_develop_dual(
        &mut self,
        input: Input,
        params: &PixelParams,
        into: &wgpu::Buffer,
        encoder: &mut wgpu::CommandEncoder,
    ) -> (wgpu::Buffer, wgpu::Buffer) {
        self.record_develop_with(
            input,
            params,
            crate::color::OutputSpace::Srgb,
            Some(into),
            false,
            true,
            false,
            encoder,
        )
    }
    /// As [`Self::record_develop`], encoded in `space`, and into `into` when given
    /// rather than the samples' own output: a second render of the same samples, such
    /// as the photo's ProPhoto render its histogram judges, beside its sRGB one.
    pub(super) fn record_develop_in(
        &mut self,
        input: Input,
        params: &PixelParams,
        space: crate::color::OutputSpace,
        into: Option<&wgpu::Buffer>,
        encoder: &mut wgpu::CommandEncoder,
    ) -> (wgpu::Buffer, wgpu::Buffer) {
        self.record_develop_with(
            input,
            params,
            space,
            into,
            into.is_some(),
            false,
            false,
            encoder,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn record_develop_with(
        &mut self,
        input: Input,
        params: &PixelParams,
        space: crate::color::OutputSpace,
        into: Option<&wgpu::Buffer>,
        paired: bool,
        judged: bool,
        linear_rec2020: bool,
        encoder: &mut wgpu::CommandEncoder,
    ) -> (wgpu::Buffer, wgpu::Buffer) {
        let device = &self.device;
        let developer = self
            .developer
            .get_or_insert_with(|| Developer::new_with_tex(device, true));
        let (w, h) = input.size();
        let n = w as u64 * h as u64;
        let (pixels, positions, output) = match input {
            Input::Device(s) => (s.pixels.clone(), s.positions.clone(), s.output.clone()),
            Input::Cpu(samples) => {
                developer.upload(device, samples);
                let u = &developer.samples[0];
                (u.pixels.clone(), u.positions.clone(), u.output.clone())
            }
        };
        // A pass recorded before this one and still pending was never submitted (a
        // cancelled render): it wrote nothing, so submitting this one does not mark it.
        if !paired {
            for k in &mut self.kept {
                k.pending = false;
            }
        }
        // 1 reads the kept camera color, 2 computes and keeps it, 0 computes it.
        // (`PixelParams::set_masks` already clears `params.color` when any mask adjusts
        // local Temperature or Tint or has a light of its own, so non-WB masks reuse the kept S1 camera color.)
        let (mode, color) = match &params.color {
            Some(recipe) if paired => {
                let entry = self.kept.iter().find(|k| {
                    k.pixels == pixels && k.positions == positions && k.color.size() >= n * 12
                });
                let step = Keep::paired(entry.map(|k| (k.recipe == *recipe, k.written, k.pending)));
                (step as u32, entry.map(|k| k.color.clone()))
            }
            Some(recipe) => {
                let bytes = n * 12;
                // The entry for these samples, most recently used first.
                let entry = self
                    .kept
                    .iter()
                    .position(|k| k.pixels == pixels && k.positions == positions)
                    .map(|i| self.kept.remove(i))
                    .filter(|k| k.color.size() >= bytes);
                let step = Keep::step(entry.as_ref().map(|k| (k.recipe == *recipe, k.written)));
                let color = match entry {
                    Some(k) => k.color,
                    None => device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("Kept camera color"),
                        size: bytes,
                        usage: wgpu::BufferUsages::STORAGE,
                        mapped_at_creation: false,
                    }),
                };
                self.kept.insert(
                    0,
                    Kept {
                        pixels: pixels.clone(),
                        positions: positions.clone(),
                        recipe: recipe.clone(),
                        color: color.clone(),
                        written: step == Keep::Read,
                        pending: step == Keep::Write,
                    },
                );
                self.kept.truncate(KEPT);
                (step as u32, Some(color))
            }
            _ => (0, None),
        };
        let color = color.unwrap_or_else(|| developer.input_buffer(device, 4));
        let output = into.cloned().unwrap_or(output);
        let mut variant = Variant::of_in(params, space);
        variant.linear_rec2020 = linear_rec2020 && !variant.hdr;
        variant.judged = judged
            && !variant.linear_rec2020
            && space == crate::color::OutputSpace::Srgb
            && !variant.hdr;
        variant.kept_read = mode == Keep::Read as u32 && !variant.hdr;
        let queue = &self.queue;
        let tex_views = developer.lut_textures.as_mut().map(|lt| {
            let (look_v, enh_v, ok) = lt.views_for(device, queue, params.static_tables.as_ref());
            (look_v, enh_v, ok)
        });
        if let Some((_, _, ok)) = &tex_views
            && *ok
            && !variant.hdr
            && (variant.look || variant.enh)
        {
            variant.tex_lut = true;
        }
        let pipeline = developer.pipeline(device, variant);
        let params_buffer = developer.input(device, queue, 0, bytemuck::cast_slice(&params.params));
        let tables = developer.upload_tables(device, queue, params);
        let weights = developer.upload_weights(device, queue, &params.weights);
        let grid = developer.grid(device, queue, params.grid.as_ref());
        let groups = (n as u32).div_ceil(GROUP);
        let max = device.limits().max_compute_workgroups_per_dimension;
        let (gx, gy) = (groups.min(max), groups.div_ceil(groups.min(max)));
        let size = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Develop size"),
            contents: bytemuck::cast_slice(&[n as u32, gx, mode, 0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut entries: Vec<_> = [
            &pixels,
            &positions,
            &output,
            &params_buffer,
            &tables,
            &size,
            &weights,
            &grid,
            &color,
        ]
        .into_iter()
        .enumerate()
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding: binding as u32,
            resource: buffer.as_entire_binding(),
        })
        .collect();
        if let Some((look_v, enh_v, _)) = &tex_views {
            entries.push(wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(look_v),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(enh_v),
            });
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Develop bindings"),
            layout: &developer.layout,
            entries: &entries,
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Develop pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        (output, positions)
    }
    /// The per-pixel stage over `samples`. Does not change CPU state on failure.
    pub(crate) fn develop(
        &mut self,
        samples: &Arc<Samples>,
        params: &PixelParams,
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        self.check_develop(Input::Cpu(samples), params, cancel)?;
        self.scoped(|gpu| gpu.develop_inner(samples, params, cancel))
    }
    /// Whether the device can develop `samples` at all.
    pub(super) fn check_develop(
        &self,
        input: Input,
        params: &PixelParams,
        cancel: Cancel<'_>,
    ) -> Result<()> {
        cancel.check("Render superseded")?;
        let (w, h) = input.size();
        ensure!(w as u64 * h as u64 > 0, "Empty develop region");
        ensure!(
            self.fits_develop(w, h, params),
            "Region exceeds GPU buffer limits or memory budget"
        );
        Ok(())
    }
    /// Whether `w × h` fits the dimension-only GPU develop buffer and memory limits,
    /// checked before packing per-pixel tables or mask weights.
    pub(crate) fn fits_develop_extent(&self, w: u32, h: u32) -> bool {
        let n = w as u64 * h as u64;
        let limits = self.device.limits();
        n * 12 <= limits.max_storage_buffer_binding_size
            && n * 12 <= limits.max_buffer_size
            && n * 44 <= 1024 * 1024 * 1024
    }
    /// Whether a `w` × `h` region with `params` is within the device's buffer limits
    /// and the develop memory budget. A region outside them renders on the CPU; it
    /// says nothing about the device, which stays in use for the next region.
    pub(crate) fn fits_develop(&self, w: u32, h: u32, params: &PixelParams) -> bool {
        self.fits_develop_extent(w, h)
            && (params.tables_len() as u64 * 4)
                <= self.device.limits().max_storage_buffer_binding_size
    }
    /// Runs `work` inside validation, internal and memory error scopes; a device error
    /// releases the uploaded samples and resident buffers and fails.
    pub(crate) fn scoped<T>(&mut self, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let allocation = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let result = work(self);
        let memory_error = pollster::block_on(allocation.pop());
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        if let Some(error) = memory_error.or(internal_error).or(validation_error) {
            self.clear_device_caches();
            anyhow::bail!("{error}");
        }
        result
    }
    /// As [`Self::scoped`], wrapping `OutOfMemory` in [`super::PyramidOutOfMemory`] so
    /// pyramid callers can treat VRAM exhaustion as a per-photo fallback while still
    /// releasing cached device buffers.
    pub(crate) fn scoped_pyramid<T>(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let allocation = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let result = work(self);
        let memory_error = pollster::block_on(allocation.pop());
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        if let Some(error) = memory_error {
            self.clear_device_caches();
            return Err(anyhow::Error::new(super::PyramidOutOfMemory(
                error.to_string(),
            )));
        }
        if let Some(error) = internal_error.or(validation_error) {
            self.clear_device_caches();
            anyhow::bail!("{error}");
        }
        result
    }
    /// Drops uploaded CPU sample sets that nothing outside the GPU holds any longer
    /// and any kept camera-color buffers whose samples are no longer cached on the
    /// device. Returns whether anything was released.
    pub(super) fn forget_gone_develop(&mut self) -> bool {
        let mut released = false;
        if let Some(d) = &mut self.developer {
            let before = d.samples.len();
            d.samples.retain(|u| Arc::strong_count(&u.source) > 1);
            if d.samples.len() < before {
                released = true;
            }
        }
        let resident = self.resident.as_ref();
        let developer = self.developer.as_ref();
        let before = self.kept.len();
        self.kept.retain(|k| {
            let in_resident =
                resident.is_some_and(|r| r.has_sample_buffers(&k.pixels, &k.positions));
            let in_developer = developer.is_some_and(|d| {
                d.samples
                    .iter()
                    .any(|u| u.pixels == k.pixels && u.positions == k.positions)
            });
            in_resident || in_developer
        });
        if self.kept.len() < before {
            released = true;
        }
        released
    }
    pub(super) fn clear_device_caches(&mut self) {
        let mut released = false;
        if self.denoised.take().is_some() {
            released = true;
        }
        if let Some(d) = &mut self.developer
            && !d.samples.is_empty()
        {
            d.samples.clear();
            released = true;
        }
        if !self.kept.is_empty() {
            self.kept.clear();
            released = true;
        }
        if self.release_resident() {
            released = true;
        }
        if self.local_laplacian.take().is_some() {
            released = true;
        }
        if let Some(mut f) = self.filters.take() {
            self.disabled_filter_digests
                .extend(f.take_disabled_digests());
            released = true;
        }
        if released {
            self.poll_release();
        }
    }
    fn develop_inner(
        &mut self,
        samples: &Arc<Samples>,
        params: &PixelParams,
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.record_develop(Input::Cpu(samples), params, &mut encoder);
        cancel.check("Render superseded")?;
        let device = &self.device;
        let n = samples.pixels.len() as u64;
        let uploaded = &self.developer.as_ref().unwrap().samples[0];
        encoder.copy_buffer_to_buffer(&uploaded.output, 0, &uploaded.staging, 0, n * 12);
        let submission = super::submit_on(&self.queue, encoder, self.shared_with_surface);
        submitted(&mut self.kept);
        let (tx, rx) = mpsc::sync_channel(1);
        uploaded
            .staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        let poll = super::wait_on(device, submission, self.shared_with_surface);
        if let Err(error) = poll {
            uploaded.staging.unmap();
            return Err(error.into());
        }
        rx.recv_timeout(std::time::Duration::from_secs(1))
            .context("GPU readback timed out")??;
        if cancel.is_cancelled() {
            uploaded.staging.unmap();
            return Err(rawmakase_cancel::Cancelled::new("Render superseded").into());
        }
        let mapped = uploaded.staging.slice(..).get_mapped_range()?;
        let pixels = bytemuck::cast_slice::<u8, [f32; 3]>(&mapped).to_vec();
        drop(mapped);
        uploaded.staging.unmap();
        Ok(Rendered {
            width: samples.width,
            height: samples.height,
            pixels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Keep, Variant};
    use crate::develop::pipeline::pixel_params::{PixelParams, slot};
    use std::ops::Range;

    /// A render reads the kept camera color only after a submitted pass wrote it for
    /// the same recipe; a pass recorded but never submitted (a cancelled render) leaves
    /// it to be written again.
    #[test]
    fn the_kept_colour_is_read_only_once_a_submitted_pass_wrote_it() {
        // (same recipe as the entry, written): new samples, a new white balance, the
        // second render of a recipe, then the third.
        assert_eq!(Keep::step(None), Keep::Run);
        assert_eq!(Keep::step(Some((false, true))), Keep::Run);
        assert_eq!(Keep::step(Some((true, false))), Keep::Write);
        assert_eq!(Keep::step(Some((true, true))), Keep::Read);
    }

    /// A second pass over the same samples in the same encoder (the ProPhoto render a
    /// frame's histogram judges) reads the color the first wrote or found written, and
    /// otherwise computes it without keeping it: it never writes it again.
    #[test]
    fn a_paired_pass_reads_what_its_first_pass_kept_and_writes_nothing() {
        // (same recipe as the entry, written, written by the first pass).
        assert_eq!(Keep::paired(None), Keep::Run);
        assert_eq!(Keep::paired(Some((false, true, false))), Keep::Run);
        assert_eq!(Keep::paired(Some((true, false, false))), Keep::Run);
        assert_eq!(Keep::paired(Some((true, false, true))), Keep::Read);
        assert_eq!(Keep::paired(Some((true, true, false))), Keep::Read);
    }

    /// Each color stage on its own compiles the color code into the pass, a pass
    /// without any leaves it out, and masks bring Dehaze with them.
    #[test]
    fn each_stage_selects_its_variant() {
        let off = [
            (slot::MIXER, &[-1.][..]),
            (slot::POINT, &[-1., 0.]),
            (slot::RGB, &[-1., 0., 0., 0., 0., 1.]),
            (slot::GRADE, &[-1., 0.]),
            (slot::ADJUST, &[0.]),
        ];
        let variant = |on: &[(Range<usize>, &[f32])], masks: bool| {
            let mut values = off.to_vec();
            values.extend_from_slice(on);
            let mut p = PixelParams::with(&values);
            if masks {
                p.weights = std::sync::Arc::new(vec![1]);
            }
            Variant::of_in(&p, p.space)
        };
        let none = variant(&[], false);
        assert!(!none.color && !none.local && !none.dehaze && !none.masks);
        // A look's RGB table at zero amount changes nothing.
        assert!(!variant(&[(slot::RGB, &[0., 0., 0., 0., 0., 0.])], false).color);
        for on in [
            (slot::MIXER, &[0.][..]),
            (slot::POINT, &[0., 0.]),
            (slot::RGB, &[0., 0., 0., 0., 0., 1.]),
            (slot::GRADE, &[0., 0.]),
            (slot::ADJUST, &[1.]),
        ] {
            assert!(
                variant(std::slice::from_ref(&on), false).color,
                "{:?}",
                on.0
            );
        }
        assert!(variant(&[(slot::LOCAL, &[1.])], false).local);
        assert!(variant(&[(slot::DEHAZE, &[0.3])], false).dehaze);
        let masked = variant(&[], true);
        assert!(masked.masks && masked.dehaze);
    }

    #[test]
    fn specialization_detects_uniform_tone_and_inactive_stages() {
        let mut p = PixelParams::with(&[
            (slot::LOOK, &[-1., 0., 0., 0., 0.]),
            (slot::ENH, &[-1., 0., 0., 0., 0.]),
            (slot::RAW_VIBRANCE, &[-1.]),
            (slot::RAW_HSL, &[-1., -1., -1.]),
            (slot::ENH_CURVE, &[-1.]),
            (slot::RENDERED_TONE, &[0.]),
            (slot::LEVELS, &[0., 1., 1.]),
            (slot::PARAMETRIC_LUT, &[-1.]),
            (slot::MASTER, &[-1.]),
            (slot::CHANNELS, &[-1., -1., -1.]),
            (slot::LOCAL, &[1.]),
            (slot::LOCAL_A, &[0., 0., -1.]),
            (slot::CLARITY_MAP, &[-1.]),
            (slot::CLARITY_BASE, &[-1., 0., 0.]),
            (slot::CLARITY_PIX, &[-1., 0., 0.]),
            (slot::TONE, &[0.]),
            (slot::TONE_COUNT, &[5.]),
        ]);
        p.tables = [0., 0., 0.25, 0.2, 0.5, 0.5, 0.75, 0.8, 1., 1.].to_vec();
        let v = Variant::of_in(&p, p.space);
        assert!(
            !v.look && !v.enh && !v.enh_curve && !v.raw_vibrance && !v.raw_hsl && !v.rendered_tone
        );
        assert!(!v.tex_lut);
        assert!(!v.curves);
        assert!(!v.clarity);
        assert!(v.tone_uniform);
        assert!(!v.kept_read);

        // Non-uniform knot falls back to binary search.
        p.tables[2] = 0.2;
        assert!(!Variant::has_uniform_tone(&p));
        // Out-of-bounds or <2 knots never claim uniform.
        p.tables.truncate(4);
        assert!(!Variant::has_uniform_tone(&p));
        p.params[slot::TONE_COUNT].copy_from_slice(&[1.]);
        assert!(!Variant::has_uniform_tone(&p));

        // Activating any profile table, curve, or clarity slot flips its flag.
        let with_clarity = PixelParams::with(&[
            (slot::LOCAL, &[1.]),
            (slot::LOCAL_A, &[0., 0., -1.]),
            (slot::CLARITY_MAP, &[0.]),
            (slot::CLARITY_BASE, &[-1., 0., 0.]),
            (slot::CLARITY_PIX, &[-1., 0., 0.]),
        ]);
        assert!(Variant::of_in(&with_clarity, with_clarity.space).clarity);
    }
}
