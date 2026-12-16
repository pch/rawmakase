//! The stages before the per-pixel develop stage, on the device (`local.wgsl`): the
//! photo is uploaded once and kept there, and each region is sampled through geometry, lens correction and noise reduction
//! straight into the develop stage's input.
use super::sampling;
use super::{Processor, develop::DeviceSamples};
use crate::{
    camera_data::{CameraImage, Coverage},
    develop::stage_cache::{ImageKey, Keyed as _, Same, SampleKey},
};
use anyhow::{Result, ensure};
use rawmakase_cancel::Cancel;
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// Device samples kept, as the stage cache keeps CPU samples.
const SAMPLES: usize = 4;
/// Other images kept resident besides the active one: enough for Fit / whole-photo
/// histogram and a reduced 100% draft to stay parked alongside the full photo so
/// neither evicts level 0 or its cached samples during 100% slider drags.
const PARKED: usize = 2;

/// A photo (or pyramid level) supplied to the resident GPU sampling path: either a CPU
/// image to upload on demand, or an already-resident GPU buffer (for example the
/// GPU-only noise-reduced photo) paired with its metadata and weak cache key.
pub(crate) enum ResidentPhoto<'a> {
    Cpu(&'a Arc<CameraImage>),
    Gpu {
        meta: &'a CameraImage,
        key: ImageKey,
        buffer: wgpu::Buffer,
    },
}

impl<'a> ResidentPhoto<'a> {
    pub(crate) fn meta(&self) -> &'a CameraImage {
        match self {
            Self::Cpu(image) => image,
            Self::Gpu { meta, .. } => meta,
        }
    }
    pub(crate) fn key(&self) -> ImageKey {
        match self {
            Self::Cpu(image) => ImageKey::cpu(image),
            Self::Gpu { key, .. } => key.clone(),
        }
    }
}

pub(super) struct Resident {
    /// sample_region, with its layout.
    pipelines: Vec<(wgpu::BindGroupLayout, wgpu::ComputePipeline)>,
    /// Current photo on the device, keyed weakly so the GPU cache never keeps the
    /// CPU image alive after the caller drops it.
    pub(super) photo: Option<(ImageKey, wgpu::Buffer)>,
    /// The photo's transparency mask, four values to a `u32`, kept by the mask
    /// it was made of (weakly): a pyramid level shares the photo's.
    coverage: Option<(Same<Coverage>, wgpu::Buffer)>,
    pub(super) samples: Vec<(SampleKey, Arc<DeviceSamples>)>,
    /// Other images' state (Fit/histogram pyramid levels, reduced 100% draft, or the
    /// full photo), most recently parked first, so switching views or measuring the
    /// whole-photo histogram at 100% does not evict and re-upload the full photo.
    parked: Vec<Parked>,
}
struct Parked {
    photo: (ImageKey, wgpu::Buffer),
    samples: Vec<(SampleKey, Arc<DeviceSamples>)>,
}
const SAMPLE: usize = 0;

fn storage(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
impl Resident {
    pub(super) fn create_sample_pipeline(
        device: &wgpu::Device,
    ) -> (wgpu::BindGroupLayout, wgpu::ComputePipeline) {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sample_region"),
            entries: &[
                storage(10, true),
                storage(11, true),
                storage(12, true),
                storage(14, false),
                storage(15, false),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Local stages"),
            source: wgpu::ShaderSource::Wgsl(
                (super::sampling::wgsl_prelude() + include_str!("local.wgsl")).into(),
            ),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sample_region"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("sample_region"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("sample_region"),
            compilation_options: Default::default(),
            cache: None,
        });
        (layout, pipeline)
    }
    fn new(device: &wgpu::Device) -> Self {
        let pipelines = vec![Self::create_sample_pipeline(device)];
        Self {
            pipelines,
            photo: None,
            coverage: None,
            samples: Vec::new(),
            parked: Vec::new(),
        }
    }
    pub(super) fn photo_buffer(&self, key: &ImageKey) -> Option<wgpu::Buffer> {
        if let Some((kept, buf)) = &self.photo
            && kept == key
        {
            return Some(buf.clone());
        }
        self.parked
            .iter()
            .find(|p| p.photo.0 == *key)
            .map(|p| p.photo.1.clone())
    }
    #[cfg(test)]
    pub(super) fn parked_photo(&self) -> Option<(&ImageKey, &wgpu::Buffer)> {
        self.parked.first().map(|p| (&p.photo.0, &p.photo.1))
    }
    #[cfg(test)]
    pub(super) fn has_photo_buffer(&self, buffer: &wgpu::Buffer) -> bool {
        self.photo.as_ref().is_some_and(|(_, b)| *b == *buffer)
            || self.parked.iter().any(|p| p.photo.1 == *buffer)
    }
    pub(super) fn has_sample_buffers(
        &self,
        pixels: &wgpu::Buffer,
        positions: &wgpu::Buffer,
    ) -> bool {
        let matches = |samples: &[(SampleKey, Arc<DeviceSamples>)]| {
            samples
                .iter()
                .any(|(_, s)| s.pixels == *pixels && s.positions == *positions)
        };
        matches(&self.samples) || self.parked.iter().any(|p| matches(&p.samples))
    }
    fn release(&mut self) -> bool {
        let had = self.photo.is_some()
            || self.coverage.is_some()
            || !self.samples.is_empty()
            || !self.parked.is_empty();
        self.photo = None;
        self.coverage = None;
        self.samples.clear();
        self.parked.clear();
        had
    }
    /// Makes `key` current if it is parked, parking the current image. On a miss with
    /// no current photo (for example after a cancelled upload or `forget_resident`),
    /// leaves `parked` alone so a retry does not evict a live parked photo.
    fn switch_to(&mut self, key: &ImageKey) -> Switch {
        if let Some(i) = self.parked.iter().position(|p| p.photo.0 == *key) {
            let hit = self.parked.remove(i);
            if let Some(photo) = self.photo.take() {
                self.parked.insert(
                    0,
                    Parked {
                        photo,
                        samples: std::mem::take(&mut self.samples),
                    },
                );
            }
            self.photo = Some(hit.photo);
            self.samples = hit.samples;
            return Switch::Hit;
        }
        let Some(photo) = self.photo.take() else {
            return Switch::Miss { evicted: false };
        };
        self.parked.insert(
            0,
            Parked {
                photo,
                samples: std::mem::take(&mut self.samples),
            },
        );
        let before = self.parked.len();
        self.parked.retain(|p| !p.photo.0.gone());
        let mut evicted = self.parked.len() < before;
        if self.parked.len() > PARKED {
            self.parked.truncate(PARKED);
            evicted = true;
        }
        Switch::Miss { evicted }
    }
}
enum Switch {
    Hit,
    Miss { evicted: bool },
}
/// Workgroups for `n` invocations of 256 as (x, y) within the device's limits.
fn groups(device: &wgpu::Device, n: u64) -> (u32, u32) {
    let groups = n.div_ceil(256) as u32;
    let max = device.limits().max_compute_workgroups_per_dimension;
    (groups.min(max), groups.div_ceil(groups.min(max).max(1)))
}
fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    entries: &[(u32, &wgpu::Buffer)],
) -> wgpu::BindGroup {
    let entries: Vec<_> = entries
        .iter()
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: buffer.as_entire_binding(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &entries,
    })
}
fn dispatch(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::ComputePipeline,
    groups: &[&wgpu::BindGroup],
    size: (u32, u32),
) {
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(pipeline);
    for (i, group) in groups.iter().enumerate() {
        pass.set_bind_group(i as u32, *group, &[]);
    }
    pass.dispatch_workgroups(size.0, size.1, 1);
}

impl Processor {
    fn resident(&mut self) -> &mut Resident {
        let device = &self.device;
        self.resident.get_or_insert_with(|| Resident::new(device))
    }
    /// Whether `image` and its per-pixel buffers fit the device.
    pub(crate) fn fits_resident(&self, image: &CameraImage) -> bool {
        let limits = self.device.limits();
        // Four values per pixel, the limit this path has always kept to (the photo's
        // buffer holds three).
        let bytes = image.pixels.len() as u64 * 16;
        let mask = image
            .metadata
            .coverage
            .as_ref()
            .map_or(0, |c| c.values.len() as u64);
        bytes <= limits.max_storage_buffer_binding_size
            && bytes <= limits.max_buffer_size
            && mask <= limits.max_storage_buffer_binding_size
    }
    /// The buffer of `image`'s transparency mask, uploaded once while it stays
    /// the photo's; a small empty one for a photo without one, which the shader
    /// never reads (`S_COVERAGE` is 0).
    fn coverage(&mut self, image: &CameraImage, cancel: Cancel<'_>) -> Result<wgpu::Buffer> {
        let device = self.device.clone();
        let resident = self.resident();
        let Some(mask) = &image.metadata.coverage else {
            // Another photo's mask need not stay alive.
            if resident.coverage.take().is_some() {
                self.poll_release();
            }
            return Ok(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("No transparency mask"),
                size: 16,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }));
        };
        if let Some((kept, buffer)) = &resident.coverage
            && kept.is(mask)
        {
            return Ok(buffer.clone());
        }
        if resident.coverage.take().is_some() {
            self.poll_release();
        }
        let packed: Vec<u32> = mask
            .values
            .chunks(4)
            .map(|c| {
                let mut b = [0u8; 4];
                b[..c.len()].copy_from_slice(c);
                u32::from_le_bytes(b)
            })
            .collect();
        let buffer = self.upload_buffer(
            "Transparency mask",
            bytemuck::cast_slice(&packed),
            wgpu::BufferUsages::STORAGE,
            cancel,
        )?;
        self.resident().coverage = Some((Same::of(mask), buffer.clone()));
        Ok(buffer)
    }
    /// The photo's buffer, uploaded once while it stays the current photo, or adopted
    /// directly when the caller already produced it on the GPU.
    fn photo_for(
        &mut self,
        source: &ResidentPhoto<'_>,
        cancel: Cancel<'_>,
    ) -> Result<wgpu::Buffer> {
        let key = source.key();
        let resident = self.resident();
        if let Some((kept, buffer)) = &resident.photo
            && *kept == key
        {
            return Ok(buffer.clone());
        }
        let mut released = match resident.switch_to(&key) {
            Switch::Hit => return Ok(resident.photo.as_ref().unwrap().1.clone()),
            Switch::Miss { evicted } => evicted,
        };
        // A photo nothing else holds any more (another photo was opened) is not kept.
        let before = resident.parked.len();
        resident.parked.retain(|p| !p.photo.0.gone());
        if resident.parked.len() < before {
            released = true;
        }
        if released {
            self.forget_gone_develop();
            self.poll_release();
        }
        let buffer = match source {
            ResidentPhoto::Cpu(image) => {
                self.upload_pixels("Photo", &image.pixels, wgpu::BufferUsages::STORAGE, cancel)?
            }
            ResidentPhoto::Gpu { buffer, .. } => buffer.clone(),
        };
        self.resident().photo = Some((key, buffer.clone()));
        Ok(buffer)
    }
    #[cfg(test)]
    pub(super) fn photo(
        &mut self,
        image: &Arc<CameraImage>,
        cancel: Cancel<'_>,
    ) -> Result<wgpu::Buffer> {
        self.photo_for(&ResidentPhoto::Cpu(image), cancel)
    }
    /// Places an already-populated device `buffer` into the resident cache under `key`
    /// without re-uploading (for example a GPU-halved Fit level). Returns `true` when
    /// releasing an evicted buffer already polled the device.
    pub(super) fn seed_resident_photo(&mut self, key: ImageKey, buffer: wgpu::Buffer) -> bool {
        let resident = self.resident();
        if let Some((kept, _)) = &resident.photo
            && *kept == key
        {
            return false;
        }
        let mut released = match resident.switch_to(&key) {
            Switch::Hit => return false,
            Switch::Miss { evicted } => evicted,
        };
        let before = resident.parked.len();
        resident.parked.retain(|p| !p.photo.0.gone());
        if resident.parked.len() < before {
            released = true;
        }
        resident.photo = Some((key, buffer));
        if released {
            self.forget_gone_develop();
            self.poll_release();
        }
        released
    }
    /// Replaces an existing resident entry keyed by `old` with `new` (or seeds `new`
    /// with `buffer` if `old` was not resident), reusing the same GPU buffer without
    /// uploading it again when a GPU-only denoised photo is materialized on the CPU.
    /// Returns `true` when this call already polled the device after dropping buffers.
    pub(super) fn rekey_resident(
        &mut self,
        old: &ImageKey,
        new: ImageKey,
        buffer: wgpu::Buffer,
    ) -> bool {
        let mut rekeyed = false;
        let mut dropped_samples = false;
        if let Some(r) = &mut self.resident {
            if r.photo.as_ref().is_some_and(|(kept, _)| kept == old) {
                r.photo = Some((new.clone(), buffer.clone()));
                if !r.samples.is_empty() {
                    r.samples.clear();
                    dropped_samples = true;
                }
                rekeyed = true;
            } else if let Some(p) = r.parked.iter_mut().find(|p| p.photo.0 == *old) {
                p.photo = (new.clone(), buffer.clone());
                if !p.samples.is_empty() {
                    p.samples.clear();
                    dropped_samples = true;
                }
                rekeyed = true;
            }
        }
        if rekeyed {
            if dropped_samples {
                self.forget_gone_develop();
                self.poll_release();
                return true;
            }
            false
        } else {
            self.seed_resident_photo(new, buffer)
        }
    }
    fn buffer(&self, label: &str, bytes: u64) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes.max(16),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }
    /// Samples a region on the device (`pipeline::sample_region`), reusing the samples
    /// for an equal `key`. `params` holds geometry, lens and noise reduction from `S_OUT`
    /// on (see `local.wgsl`).
    pub(crate) fn sample(
        &mut self,
        source: &ResidentPhoto<'_>,
        mut params: Vec<f32>,
        (width, height): (u32, u32),
        key: SampleKey,
        cancel: Cancel<'_>,
    ) -> Result<Arc<DeviceSamples>> {
        let meta = source.meta();
        ensure!(self.fits_resident(meta), "Photo exceeds GPU buffer limits");
        let n = width as u64 * height as u64;
        ensure!(
            n > 0 && n * 12 <= self.device.limits().max_storage_buffer_binding_size,
            "Region exceeds GPU buffer limits"
        );
        let photo = self.photo_for(source, cancel)?;
        let resident = self.resident();
        if let Some(i) = resident.samples.iter().position(|(k, _)| *k == key) {
            let entry = resident.samples.remove(i);
            let samples = entry.1.clone();
            resident.samples.insert(0, entry);
            return Ok(samples);
        }
        let coverage = self.coverage(meta, cancel)?;
        let device = self.device.clone();
        params[sampling::WIDTH.start] = meta.width as f32;
        params[sampling::HEIGHT.start] = meta.height as f32;
        if let Some(c) = &meta.metadata.coverage {
            params[sampling::COVERAGE.start] = c.width as f32;
            params[sampling::COVERAGE.start + 1] = c.height as f32;
        }
        let (gx, gy) = groups(&device, n);
        params[sampling::COUNT.start] = gx as f32;
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Sampling parameters"),
            contents: bytemuck::cast_slice(&params),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let samples = DeviceSamples {
            width,
            height,
            pixels: self.buffer("Device samples", n * 12),
            positions: self.buffer("Device positions", n * 8),
            output: self.buffer("Developed pixels", n * 12),
        };
        let resident = self.resident();
        let mut encoder = device.create_command_encoder(&Default::default());
        let (layout, pipeline) = &resident.pipelines[SAMPLE];
        let group = bind(
            &device,
            layout,
            &[
                (10, &photo),
                (11, &coverage),
                (12, &params),
                (14, &samples.pixels),
                (15, &samples.positions),
            ],
        );
        dispatch(&mut encoder, pipeline, &[&group], (gx, gy));
        cancel.check("Render superseded")?;
        super::submit_on(&self.queue, encoder, self.shared_with_surface);
        #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
        let samples = Arc::new(samples);
        let resident = self.resident();
        resident.samples.insert(0, (key, samples.clone()));
        resident.samples.truncate(SAMPLES);
        Ok(samples)
    }
    /// Lets go of `image` and its buffer if the resident path keeps it (current or
    /// parked): an image about to be replaced (an AI Denoise blend at another Amount)
    /// need not stay alive while its successor is made. Returns `true` when anything
    /// was dropped and the device was polled.
    pub(crate) fn forget_resident(&mut self, image: &ImageKey) -> bool {
        let mut released = false;
        if let Some(r) = &mut self.resident {
            if r.photo.as_ref().is_some_and(|(kept, _)| kept == image) {
                r.photo = None;
                r.samples.clear();
                released = true;
            }
            let before = r.parked.len();
            r.parked.retain(|p| p.photo.0 != *image);
            if r.parked.len() < before {
                released = true;
            }
        }
        if released {
            self.forget_gone_develop();
            self.poll_release();
        }
        released
    }
    /// Lets go of what the device keeps of images that are gone: any GPU-only denoised
    /// buffer whose source decode is gone, the current and parked images when nothing
    /// else holds them, with their buffers, a transparency mask only this holds, and
    /// the samples made from an image that is gone. Nothing else can name such an
    /// image again, so none of it could be reused.
    ///
    /// The current image goes here and not only when the next one is uploaded: a
    /// render that doesn't take this path (one for the histogram, with no display; a
    /// recipe the device doesn't render; any after this path failed) uploads none,
    /// and the photo before it would stay, its cached stages with it.
    pub(crate) fn forget_gone(&mut self) {
        let mut released = false;
        if self.denoised.as_ref().is_some_and(|d| d.source.gone()) {
            self.denoised = None;
            released = true;
        }
        if let Some(r) = &mut self.resident {
            if r.photo.as_ref().is_some_and(|(kept, _)| kept.gone()) {
                r.photo = None;
                r.samples.clear();
                released = true;
            }
            let before = r.parked.len();
            r.parked.retain(|p| !p.photo.0.gone());
            if r.parked.len() < before {
                released = true;
            }
            if r.coverage.as_ref().is_some_and(|(kept, _)| kept.gone()) {
                r.coverage = None;
                released = true;
            }
            let before = r.samples.len();
            r.samples.retain(|(key, _)| !key.gone());
            if r.samples.len() < before {
                released = true;
            }
            for p in &mut r.parked {
                let before = p.samples.len();
                p.samples.retain(|(key, _)| !key.gone());
                if p.samples.len() < before {
                    released = true;
                }
            }
        }
        if self.forget_gone_develop() {
            released = true;
        }
        if released {
            if let Some(p) = &mut self.presenter {
                p.samples_staging = None;
            }
            if let Some(ll) = &mut self.local_laplacian {
                ll.clear_buffers();
            }
            if let Some(f) = &mut self.filters {
                f.release_buffers();
            }
            self.poll_release();
        }
    }
    /// Drops everything kept on the device for the resident path, returning whether
    /// anything was held.
    pub(super) fn release_resident(&mut self) -> bool {
        self.resident.as_mut().is_some_and(Resident::release)
    }
}
