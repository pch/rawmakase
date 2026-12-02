//! The stages before the per-pixel develop stage, on the device (`local.wgsl`): the
//! photo is uploaded once and kept there, and each region is sampled through geometry, lens correction and noise reduction
//! straight into the develop stage's input.
use super::sampling;
use super::{Processor, develop::DeviceSamples};
use crate::{
    camera_data::{CameraImage, Coverage},
    develop::stage_cache::SampleKey,
};
use anyhow::{Result, ensure};
use rawmakase_cancel::Cancel;
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// Device samples kept, as the stage cache keeps CPU samples.
const SAMPLES: usize = 4;

pub(super) struct Resident {
    /// sample_region, with its layout.
    pipelines: Vec<(wgpu::BindGroupLayout, wgpu::ComputePipeline)>,
    pub(super) photo: Option<(Arc<CameraImage>, wgpu::Buffer)>,
    /// The photo's transparency mask, four values to a `u32`, kept by the mask
    /// it was made of: a pyramid level shares the photo's.
    coverage: Option<(Arc<Coverage>, wgpu::Buffer)>,
    pub(super) samples: Vec<(SampleKey, Arc<DeviceSamples>)>,
    /// The other image's state (Fit renders a pyramid level, 100% the photo), so
    /// switching views does not upload again.
    parked: Option<Parked>,
}
struct Parked {
    photo: (Arc<CameraImage>, wgpu::Buffer),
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
            parked: None,
        }
    }
    pub(super) fn photo_buffer(&self, image: &Arc<CameraImage>) -> Option<wgpu::Buffer> {
        if let Some((kept, buf)) = &self.photo
            && Arc::ptr_eq(kept, image)
        {
            return Some(buf.clone());
        }
        if let Some(parked) = &self.parked
            && Arc::ptr_eq(&parked.photo.0, image)
        {
            return Some(parked.photo.1.clone());
        }
        None
    }
    #[cfg(test)]
    pub(super) fn parked_photo(&self) -> Option<(&Arc<CameraImage>, &wgpu::Buffer)> {
        self.parked.as_ref().map(|p| (&p.photo.0, &p.photo.1))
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
        matches(&self.samples) || self.parked.as_ref().is_some_and(|p| matches(&p.samples))
    }
    fn release(&mut self) -> bool {
        let had = self.photo.is_some()
            || self.coverage.is_some()
            || !self.samples.is_empty()
            || self.parked.is_some();
        self.photo = None;
        self.coverage = None;
        self.samples.clear();
        self.parked = None;
        had
    }
    /// Makes `image` current if it is parked, parking the current one. On a miss with
    /// no current photo (for example after a cancelled upload or `forget_resident`),
    /// leaves `parked` alone so a retry does not evict a live parked photo.
    fn switch_to(&mut self, image: &Arc<CameraImage>) -> Switch {
        if let Some(p) = self.parked.take() {
            if Arc::ptr_eq(&p.photo.0, image) {
                self.parked = self.photo.take().map(|photo| Parked {
                    photo,
                    samples: std::mem::take(&mut self.samples),
                });
                self.photo = Some(p.photo);
                self.samples = p.samples;
                return Switch::Hit;
            }
            match self.photo.take() {
                Some(photo) => {
                    self.parked = Some(Parked {
                        photo,
                        samples: std::mem::take(&mut self.samples),
                    });
                    return Switch::Miss { evicted: true };
                }
                None => {
                    self.parked = Some(p);
                    return Switch::Miss { evicted: false };
                }
            }
        }
        self.parked = self.photo.take().map(|photo| Parked {
            photo,
            samples: std::mem::take(&mut self.samples),
        });
        Switch::Miss { evicted: false }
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
            && Arc::ptr_eq(kept, mask)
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
        self.resident().coverage = Some((mask.clone(), buffer.clone()));
        Ok(buffer)
    }
    /// The photo's buffer, uploaded once while it stays the current photo.
    pub(super) fn photo(
        &mut self,
        image: &Arc<CameraImage>,
        cancel: Cancel<'_>,
    ) -> Result<wgpu::Buffer> {
        let resident = self.resident();
        if let Some((kept, buffer)) = &resident.photo
            && Arc::ptr_eq(kept, image)
        {
            return Ok(buffer.clone());
        }
        let mut released = match resident.switch_to(image) {
            Switch::Hit => return Ok(resident.photo.as_ref().unwrap().1.clone()),
            Switch::Miss { evicted } => evicted,
        };
        // A photo nothing else holds any more (another photo was opened) is not kept.
        if resident
            .parked
            .as_ref()
            .is_some_and(|p| Arc::strong_count(&p.photo.0) == 1)
        {
            resident.parked = None;
            released = true;
        }
        if released {
            self.poll_release();
        }
        let buffer =
            self.upload_pixels("Photo", &image.pixels, wgpu::BufferUsages::STORAGE, cancel)?;
        self.resident().photo = Some((image.clone(), buffer.clone()));
        Ok(buffer)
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
        image: &Arc<CameraImage>,
        mut params: Vec<f32>,
        (width, height): (u32, u32),
        key: SampleKey,
        cancel: Cancel<'_>,
    ) -> Result<Arc<DeviceSamples>> {
        ensure!(self.fits_resident(image), "Photo exceeds GPU buffer limits");
        let n = width as u64 * height as u64;
        ensure!(
            n > 0 && n * 12 <= self.device.limits().max_storage_buffer_binding_size,
            "Region exceeds GPU buffer limits"
        );
        let photo = self.photo(image, cancel)?;
        let resident = self.resident();
        if let Some(i) = resident.samples.iter().position(|(k, _)| *k == key) {
            let entry = resident.samples.remove(i);
            let samples = entry.1.clone();
            resident.samples.insert(0, entry);
            return Ok(samples);
        }
        let coverage = self.coverage(image, cancel)?;
        let device = self.device.clone();
        params[sampling::WIDTH.start] = image.width as f32;
        params[sampling::HEIGHT.start] = image.height as f32;
        if let Some(c) = &image.metadata.coverage {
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
        super::submit(&self.queue, encoder);
        let samples = Arc::new(samples);
        let resident = self.resident();
        resident.samples.insert(0, (key, samples.clone()));
        resident.samples.truncate(SAMPLES);
        Ok(samples)
    }
    /// Lets go of `image` and its buffer if the resident path keeps it (current or
    /// parked): an image about to be replaced (an AI Denoise blend at another Amount)
    /// need not stay alive while its successor is made.
    pub(crate) fn forget_resident(&mut self, image: &Arc<CameraImage>) {
        let mut released = false;
        if let Some(r) = &mut self.resident {
            if r.photo
                .as_ref()
                .is_some_and(|(kept, _)| Arc::ptr_eq(kept, image))
            {
                r.photo = None;
                r.samples.clear();
                released = true;
            }
            if r.parked
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(&p.photo.0, image))
            {
                r.parked = None;
                released = true;
            }
        }
        if released {
            self.forget_gone_develop();
            self.poll_release();
        }
    }
    /// Lets go of what the device keeps of images that are gone: the current and
    /// the parked image when nothing else holds them (the photo left, whose pyramid
    /// went with it), with their buffers, a transparency mask only this holds, and
    /// the samples made from an image that is gone. Nothing else can name such an
    /// image again, so none of it could be reused.
    ///
    /// The current image goes here and not only when the next one is uploaded: a
    /// render that doesn't take this path (one for the histogram, with no display; a
    /// recipe the device doesn't render; any after this path failed) uploads none,
    /// and the photo before it would stay, its cached stages with it.
    pub(crate) fn forget_gone(&mut self) {
        use crate::develop::stage_cache::Keyed as _;
        let mut released = false;
        if let Some(r) = &mut self.resident {
            if r.photo
                .as_ref()
                .is_some_and(|(kept, _)| Arc::strong_count(kept) == 1)
            {
                r.photo = None;
                r.samples.clear();
                released = true;
            }
            if r.parked
                .as_ref()
                .is_some_and(|p| Arc::strong_count(&p.photo.0) == 1)
            {
                r.parked = None;
                released = true;
            }
            if r.coverage
                .as_ref()
                .is_some_and(|(kept, _)| Arc::strong_count(kept) == 1)
            {
                r.coverage = None;
                released = true;
            }
            let before = r.samples.len();
            r.samples.retain(|(key, _)| !key.gone());
            if r.samples.len() < before {
                released = true;
            }
            if let Some(p) = &mut r.parked {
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
            self.poll_release();
        }
    }
    /// Drops everything kept on the device for the resident path, returning whether
    /// anything was held.
    pub(super) fn release_resident(&mut self) -> bool {
        self.resident.as_mut().is_some_and(Resident::release)
    }
}
