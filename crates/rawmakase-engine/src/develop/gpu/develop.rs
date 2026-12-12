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
use std::sync::{Arc, mpsc};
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
}
impl Variant {
    /// Everything.
    #[cfg(test)]
    pub(crate) const FULL: Self = Self {
        masks: true,
        color: true,
        local: true,
        dehaze: true,
        hdr: false,
        output_space: OutputSpace::Srgb,
        judged: false,
        linear_rec2020: false,
    };
    /// An HDR master's: what an HDR edit uses (`model::hdr::check_recipe`).
    #[cfg(test)]
    pub(crate) const HDR: Self = Self {
        masks: false,
        color: false,
        local: false,
        dehaze: false,
        hdr: true,
        output_space: OutputSpace::Srgb,
        judged: false,
        linear_rec2020: false,
    };
    /// Numeric code for `OutputSpace` matching `develop.wgsl` and `export_finish.wgsl`.
    pub(crate) const fn output_space_code(space: OutputSpace) -> u32 {
        match space {
            OutputSpace::Srgb => 0,
            OutputSpace::AdobeRgb => 1,
            OutputSpace::ProPhoto => 2,
        }
    }
    /// The WGSL constants `develop.wgsl` reads.
    pub(crate) fn constants(self) -> String {
        format!(
            "const V_MASKS: bool = {};\nconst V_COLOR: bool = {};\nconst V_LOCAL: bool = {};\nconst V_DEHAZE: bool = {};\nconst V_HDR: bool = {};\nconst V_OUTPUT_SPACE: u32 = {}u;\nconst V_JUDGED: bool = {};\nconst V_LINEAR_REC2020: bool = {};\n",
            self.masks,
            self.color,
            self.local,
            self.dehaze,
            self.hdr,
            Self::output_space_code(self.output_space),
            self.judged,
            self.linear_rec2020,
        )
    }
    /// What a pass with `params` needs in `output_space`.
    pub(super) fn of_in(params: &PixelParams, output_space: OutputSpace) -> Self {
        let set = |at: Range<usize>| params.get(at)[0] != 0.;
        let at = |at: Range<usize>| params.get(at)[0] >= 0.;
        let masks = !params.weights.is_empty();
        Self {
            masks,
            color: at(slot::MIXER)
                || at(slot::POINT)
                || (at(slot::RGB) && params.get(slot::RGB)[5] != 0.)
                || at(slot::GRADE)
                || set(slot::ADJUST),
            local: set(slot::LOCAL),
            // A mask's Dehaze adds to the recipe's.
            dehaze: set(slot::DEHAZE) || masks,
            hdr: at(slot::HDR),
            output_space,
            judged: false,
            linear_rec2020: false,
        }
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
        Some(recipe) if params.weights.is_empty() => {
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
        Some(recipe) if params.weights.is_empty() => {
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
        let entries: Vec<_> = (0..9)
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
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let (layout, pipeline_layout) = Self::create_layouts(device);
        Self {
            layout,
            pipelines: Vec::new(),
            pipeline_layout,
            inputs: Default::default(),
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
        let developer = self.developer.get_or_insert_with(|| Developer::new(device));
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
        let (mode, color) = match &params.color {
            Some(recipe) if paired && params.weights.is_empty() => {
                let entry = self.kept.iter().find(|k| {
                    k.pixels == pixels && k.positions == positions && k.color.size() >= n * 12
                });
                let step = Keep::paired(entry.map(|k| (k.recipe == *recipe, k.written, k.pending)));
                (step as u32, entry.map(|k| k.color.clone()))
            }
            Some(recipe) if params.weights.is_empty() => {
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
        let pipeline = developer.pipeline(device, variant);
        let queue = &self.queue;
        let params_buffer = developer.input(device, queue, 0, bytemuck::cast_slice(&params.params));
        let tables = developer.input(device, queue, 1, bytemuck::cast_slice(&params.tables));
        let weights = developer.input(device, queue, 2, bytemuck::cast_slice(&params.weights));
        let grid = developer.grid(device, queue, params.grid.as_ref());
        let groups = (n as u32).div_ceil(GROUP);
        let max = device.limits().max_compute_workgroups_per_dimension;
        let (gx, gy) = (groups.min(max), groups.div_ceil(groups.min(max)));
        let size = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Develop size"),
            contents: bytemuck::cast_slice(&[n as u32, gx, mode, 0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let entries: Vec<_> = [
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
            && (params.tables.len() as u64 * 4)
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
                p.weights = vec![1];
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
}
