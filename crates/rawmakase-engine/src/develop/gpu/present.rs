//! Preview display on the device: the developed pixels are finished (`present.wgsl`)
//! straight into a texture the viewport draws, so a preview is never read back or
//! uploaded again. Only the histogram and, when asked, a small thumbnail, a reduced
//! copy for the vectorscope, the shown pixels for the white balance loupe, or the
//! whole frame as RGBA for a caller that wants pixels (a library's renderer) come back.
use super::{
    Processor,
    develop::Input,
    filters::{ColorBridgeMode, FilterSubmission, GpuFilterRunner, StageRun},
    uniforms::PresentParams,
};
use crate::develop::{
    effects::{GrainField, PostCropVignette},
    filters::ResolvedFilters,
    masks::MaskWeights,
    pipeline::pixel_params::PixelParams,
    quality,
};
use crate::model::filters::FilterStage;
use crate::model::recipe::Recipe;
use crate::rendered::{ClipOverlay, ClipSide, Histogram, Rendered};
use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use std::{
    hash::{Hash, Hasher},
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
use wgpu::util::DeviceExt;

/// Global monotonic allocator for pooled preview texture IDs, so IDs never
/// collide across [`Processor`] resets.
static NEXT_TEXTURE_ID: AtomicU64 = AtomicU64::new(1);

/// Backing pool entry for one GPU preview texture.
struct PooledTexture<T = wgpu::Texture> {
    id: u64,
    texture: T,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    /// Generation last written into `texture` by the presenter.
    generation: AtomicU64,
}

/// Owned, ref-counted lease on a pooled GPU preview texture.
///
/// Cloning keeps the slot pinned in [`Presenter`]; while any [`TextureLease`]
/// exists outside the pool (`Arc::strong_count > 1`), the presenter never
/// overwrites or evicts that slot. Dropping the last external lease returns the
/// slot to the pool automatically for reuse or eviction.
#[derive(Clone)]
pub struct TextureLease {
    slot: Arc<PooledTexture>,
    leased_generation: u64,
}

impl TextureLease {
    /// Globally unique identity of the underlying pooled texture slot.
    pub fn id(&self) -> u64 {
        self.slot.id
    }

    /// Borrow the leased GPU texture.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.slot.texture
    }

    /// Generation written into this texture when this lease was minted.
    pub fn generation(&self) -> u64 {
        self.leased_generation
    }

    /// Width and height of the texture in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.slot.size
    }

    /// Format of the texture (`Rgba8Unorm` for SDR, `Rgba16Float` for HDR).
    pub fn format(&self) -> wgpu::TextureFormat {
        self.slot.format
    }

    /// Weak identity handle for keying frontend texture registration caches
    /// without keeping the texture alive or leased.
    pub fn weak_id(&self) -> WeakTextureId {
        WeakTextureId {
            id: self.slot.id,
            slot: Arc::downgrade(&self.slot),
        }
    }

    /// Returns `true` if the underlying texture still holds the exact generation
    /// this lease was minted for.
    pub fn is_intact(&self) -> bool {
        self.slot.generation.load(Ordering::Acquire) == self.leased_generation
    }
}

impl std::fmt::Debug for TextureLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextureLease")
            .field("id", &self.slot.id)
            .field("size", &self.slot.size)
            .field("format", &self.slot.format)
            .field("generation", &self.leased_generation)
            .finish()
    }
}

/// Weak identity handle for a pooled preview texture.
///
/// Frontends key their native texture registration cache by [`Self::id`] and
/// drop stale registrations once [`Self::is_alive`] returns `false` (meaning
/// both the presenter pool and all external [`TextureLease`]s have dropped it).
#[derive(Clone)]
pub struct WeakTextureId {
    id: u64,
    slot: Weak<PooledTexture>,
}

impl WeakTextureId {
    /// Globally unique identity of the pooled texture slot.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether the pooled texture is still alive in the presenter pool or held
    /// by at least one [`TextureLease`]. Never mutates the strong count.
    pub fn is_alive(&self) -> bool {
        self.slot.strong_count() > 0
    }
}

impl PartialEq for WeakTextureId {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for WeakTextureId {}

impl Hash for WeakTextureId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl std::fmt::Debug for WeakTextureId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WeakTextureId")
            .field("id", &self.id)
            .field("alive", &self.is_alive())
            .finish()
    }
}

#[cfg(not(target_arch = "wasm32"))]
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<TextureLease>();
    assert_send_sync::<WeakTextureId>();
};

/// The histogram buffer: 256 bins per channel, then `Clipped`'s highlight and
/// shadow counts per channel.
const HISTOGRAM_WORDS: u64 = 768 + 6;

/// The view a presented image is for; each keeps its own textures, so drawing one
/// never shows another's pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// The whole photo: Fit and zoomed-out views.
    Whole,
    /// A 100% region and its reduced preview.
    Region,
    /// Before's whole photo and region beside the edit, in Before/After views: kept
    /// apart so neither side is presented into a texture the other still shows.
    BeforeWhole,
    BeforeRegion,
    /// The reference photo's whole photo and region, in its panel beside the
    /// edit: apart from Before's, as both can show at once.
    ReferenceWhole,
    ReferenceRegion,
    /// The magnifier's 100% region over a fitted photo.
    Magnifier,
    /// Before's magnifier region when Before and After show a pair of lenses
    /// side by side: kept apart from [`Self::Magnifier`] so neither overwrites
    /// the texture the other lens draws.
    BeforeMagnifier,
}
/// How a preview is shown.
pub struct Display {
    pub slot: Slot,
    /// Red and blue overlays for clipped highlights and shadows.
    pub clipping: ClipOverlay,
    pub monitor: Option<Arc<MonitorLut>>,
    /// Long edge of a reduced copy for the Navigator.
    pub navigator: Option<u32>,
    /// Long edge of a reduced copy read back for library thumbnails.
    pub thumbnail: Option<u32>,
    /// Long edge of a reduced copy read back for the vectorscope, without overlays
    /// or monitor profile as the thumbnail is. A frame smaller than this is read
    /// back at its own size.
    pub scope: Option<u32>,
    /// Read back the shown pixels without overlays or monitor profile, for the
    /// white balance selector's loupe.
    pub samples: bool,
    /// Read back the shown texture as 8-bit RGBA, for a caller that wants the
    /// frame as pixels: finished here, it skips the float readback and the CPU's
    /// finishing, which grain and vignettes make slow (docs/embedding-plan.md,
    /// step 7).
    pub pixels: bool,
}
/// A presented preview.
pub struct Frame {
    #[cfg(test)]
    pub width: u32,
    #[cfg(test)]
    pub height: u32,
    /// Rgba8Unorm lease holding the 8-bit display values.
    pub texture: TextureLease,
    pub navigator: Option<TextureLease>,
    /// The whole photo's histogram in Melissa RGB, as [`crate::rendered::Judged`]
    /// counts it; empty for a region or when none is wanted.
    pub histogram: Box<Histogram>,
    /// Width, height and RGB bytes of the reduced copy for thumbnails.
    pub thumbnail: Option<(u32, u32, Vec<u8>)>,
    /// Width, height and RGB bytes of the reduced copy for the vectorscope, when
    /// `Display::scope`.
    pub scope: Option<(u32, u32, Vec<u8>)>,
    /// Width, height and RGB bytes of the shown pixels, when `Display::samples`.
    pub samples: Option<(u32, u32, Vec<u8>)>,
    /// Width, height and RGBA rows of the shown texture, when `Display::pixels`.
    pub pixels: Option<(u32, u32, Vec<u8>)>,
}
/// A presented HDR master preview ([`Processor::present_hdr`]).
pub struct HdrFrame {
    /// Rgba16Float lease holding extended sRGB for the window.
    pub texture: TextureLease,
}
/// The display a render that presents nothing is given: an HDR master read back for a
/// threshold view rendered without a display ([`Processor::master_hdr`]). The GPU paths take a display to present
/// to; this one's slot is never written, as nothing is presented.
pub(crate) static READ_BACK: Display = Display {
    slot: Slot::Whole,
    clipping: ClipOverlay::NONE,
    monitor: None,
    navigator: None,
    thumbnail: None,
    scope: None,
    samples: false,
    pixels: false,
};
/// Where [`Processor::present_hdr_inner`] puts the master.
#[derive(Clone, Copy)]
enum HdrTo<'a> {
    /// Presented for the window, held to the display's headroom.
    Window {
        display: &'a Display,
        headroom: f32,
        /// The clipping warning and Visualize HDR, drawn into the master.
        marks: Option<crate::develop::HdrMarks>,
    },
    /// Read back, after the limit, for a threshold view.
    Master,
    /// `side`'s threshold view of the master after the limit, judged as `judge`
    /// says, presented into the 8-bit texture of `display.slot`.
    View {
        display: &'a Display,
        side: ClipSide,
        judge: crate::develop::HdrThreshold,
    },
}
enum HdrDone {
    Frame(HdrFrame),
    Master(Rendered),
    View(Box<Frame>),
}
/// The sRGB-to-monitor transform sampled on a lattice of 8-bit values, so the shader
/// applies it itself via a 3D `Rgba8Unorm` texture. Built once per profile, from the
/// transform the caller supplies (`color_management::display_transform`), so the engine
/// links no color management.
pub struct MonitorLut {
    size: u32,
    /// Packed RGBA8 texels (`size^3 * 4` bytes; blue along X, green along Y, red along Z).
    rgba: Vec<u8>,
}
/// Lattice points per axis: 52 puts one on every fifth 8-bit value.
const LUT_SIZE: u32 = 52;
impl MonitorLut {
    /// Samples `transform`, which changes sRGB triples in place.
    pub fn sample(transform: impl FnOnce(&mut [u8]) -> Result<()>) -> Result<Self> {
        let n = LUT_SIZE as usize;
        let step = |i: usize| (i * 255 / (n - 1)) as u8;
        let mut rgb: Vec<u8> = (0..n * n * n)
            .flat_map(|i| [step(i / (n * n)), step(i / n % n), step(i % n)])
            .collect();
        transform(&mut rgb)?;
        let mut rgba = Vec::with_capacity(n * n * n * 4);
        for p in rgb.as_chunks::<3>().0 {
            rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        Ok(Self {
            size: LUT_SIZE,
            rgba,
        })
    }
}
/// Finishing of a developed region: sharpening with `sigma`, then spatial effects at
/// `scale` output pixels per full-resolution pixel for the region's `origin` in an
/// output of `full` pixels, showing `crop` of the region.
pub(crate) struct Finish {
    pub(crate) sigma: f32,
    pub(crate) origin: [u32; 2],
    pub(crate) full: [u32; 2],
    pub(crate) scale: f32,
    pub(crate) crop: [u32; 4],
}

/// Extension filter inputs captured for one GPU preview presentation or histogram pass.
#[derive(Clone, Copy)]
pub(crate) struct FilterInput<'a> {
    pub(crate) filters: &'a ResolvedFilters,
    pub(crate) weights: Option<&'a MaskWeights>,
    pub(crate) photo_size: [u32; 2],
}

impl<'a> FilterInput<'a> {
    pub(crate) fn new(
        filters: &'a ResolvedFilters,
        weights: Option<&'a MaskWeights>,
        photo_size: [u32; 2],
    ) -> Self {
        Self {
            filters,
            weights,
            photo_size,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Photo(Slot),
    /// An HDR master's preview of the view (`Processor::present_hdr`), in half floats.
    Hdr(Slot),
    Navigator,
    /// Internal: the photo without overlays, for thumbnails, the vectorscope and
    /// loupe samples.
    Plain,
    Thumbnail,
    Scope,
}
struct Target<T = wgpu::Texture> {
    kind: Kind,
    slot: Arc<PooledTexture<T>>,
}

/// Pool of reusable render targets keyed by [`Kind`] and dimensions.
///
/// A slot is eligible for reuse or eviction only when `Arc::strong_count(&slot) == 1`
/// (i.e. no external lease holds it). Generic over `T` solely so deterministic
/// unit tests can exercise every lease-pool transition without a hardware GPU.
struct TargetPool<T = wgpu::Texture> {
    targets: Vec<Target<T>>,
    generation: u64,
}

impl<T> Default for TargetPool<T> {
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            generation: 0,
        }
    }
}

impl<T> TargetPool<T> {
    /// Acquires an unleased slot of `kind` and `size`, allocating via `create`
    /// if none is free, trimming excess unleased slots for `kind`, bumping the
    /// slot's generation, and returning a fresh strong handle plus its generation.
    fn acquire(
        &mut self,
        kind: Kind,
        size: [u32; 2],
        format: wgpu::TextureFormat,
        create: impl FnOnce() -> T,
    ) -> (Arc<PooledTexture<T>>, u64) {
        let internal = matches!(kind, Kind::Plain | Kind::Thumbnail | Kind::Scope);
        if let Some(i) = self
            .targets
            .iter()
            .position(|t| t.kind == kind && t.slot.size == size && Arc::strong_count(&t.slot) == 1)
        {
            let target = self.targets.remove(i);
            self.targets.insert(0, target);
        } else {
            let slot = Arc::new(PooledTexture {
                id: NEXT_TEXTURE_ID.fetch_add(1, Ordering::Relaxed),
                texture: create(),
                size,
                format,
                generation: AtomicU64::new(0),
            });
            self.targets.insert(0, Target { kind, slot });
        }
        // Trim excess unleased slots of this kind (index 0 is always first in `same`
        // and `keep >= 1`, so the newly acquired slot is never evicted).
        let keep = if internal { 1 } else { TARGETS };
        let same: Vec<usize> = (0..self.targets.len())
            .filter(|&i| {
                self.targets[i].kind == kind && Arc::strong_count(&self.targets[i].slot) == 1
            })
            .collect();
        for &i in same.iter().skip(keep).rev() {
            self.targets.remove(i);
        }
        self.generation += 1;
        let target = &self.targets[0];
        assert_eq!(
            Arc::strong_count(&target.slot),
            1,
            "Presenter attempted to overwrite a leased texture slot"
        );
        target
            .slot
            .generation
            .store(self.generation, Ordering::Release);
        (Arc::clone(&target.slot), self.generation)
    }

    fn contains(&self, id: u64) -> bool {
        self.targets.iter().any(|t| t.slot.id == id)
    }
}
/// Textures kept per kind besides leased ones: a view alternates between two sizes
/// while a slider moves at 100% (reduced preview, full region).
const TARGETS: usize = 2;

pub(super) struct Presenter {
    layout: wgpu::BindGroupLayout,
    reduce_layout: wgpu::BindGroupLayout,
    /// blur_horizontal, sharpen, present, judge_only, spatial_only.
    pipelines: [wgpu::ComputePipeline; 5],
    reduce: wgpu::ComputePipeline,
    reduce_sampler: wgpu::Sampler,
    histogram: wgpu::Buffer,
    histogram_staging: wgpu::Buffer,
    /// Reusable MAP_READ staging buffers for thumbnail, vectorscope and loupe-sample
    /// readbacks so slider drags and hover readouts do not allocate and zero-fault
    /// staging memory on every frame.
    thumbnail_staging: Option<wgpu::Buffer>,
    scope_staging: Option<wgpu::Buffer>,
    pub(super) samples_staging: Option<wgpu::Buffer>,
    /// Two 1×1 Rgba8Unorm stand-in storage texture views (distinct so bindings 6 and 9
    /// never alias the same write-only texture) bound when an output is unused.
    stand_in: [wgpu::TextureView; 2],
    scratch: Option<wgpu::Buffer>,
    /// The photo's ProPhoto render, which its histogram and clipping overlay judge;
    /// retained across unjudged frames so alternating with regions or overlays does
    /// not reallocate it.
    judged: Option<wgpu::Buffer>,
    lut: Option<(Arc<MonitorLut>, wgpu::TextureView)>,
    no_lut: wgpu::TextureView,
    pool: TargetPool<wgpu::Texture>,
    /// `present_hdr.wgsl`'s bindings, encode/blur_horizontal/sharpen/present pipelines,
    /// and 1×1 stand-in storage texture views (`[Rgba16Float, Rgba8Unorm]`) bound when a
    /// pass does not write to one or both outputs, made when an HDR master is first
    /// presented.
    hdr: Option<(
        wgpu::BindGroupLayout,
        [wgpu::ComputePipeline; 4],
        [wgpu::TextureView; 2],
    )>,
}
impl Presenter {
    fn new(device: &wgpu::Device) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let write_texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::Rgba8Unorm,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Present bindings"),
            entries: &[
                storage(0, false),
                storage(1, false),
                storage(2, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                storage(5, false),
                write_texture(6),
                storage(7, true),
                storage(8, true),
                write_texture(9),
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let reduce_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Reduce bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                write_texture(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline = |source: &str, layout: &wgpu::BindGroupLayout, entry: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(entry),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let present = include_str!("present.wgsl");
        let histogram = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: HISTOGRAM_WORDS * 4,
                usage,
                mapped_at_creation: false,
            })
        };
        let make_stand_in = |label| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::STORAGE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let stand_in = [
            make_stand_in("Present stand-in shown"),
            make_stand_in("Present stand-in plain"),
        ];
        Self {
            pipelines: [
                "blur_horizontal",
                "sharpen",
                "present",
                "judge_only",
                "spatial_only",
            ]
            .map(|entry| pipeline(present, &layout, entry)),
            reduce: pipeline(include_str!("reduce.wgsl"), &reduce_layout, "reduce"),
            reduce_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Reduce linear sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            layout,
            reduce_layout,
            histogram: histogram(
                "Histogram",
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
            histogram_staging: histogram(
                "Histogram readback",
                wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            ),
            thumbnail_staging: None,
            scope_staging: None,
            samples_staging: None,
            stand_in,
            scratch: None,
            judged: None,
            lut: None,
            no_lut: device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("No monitor profile"),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D3,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default()),
            pool: TargetPool::default(),
            hdr: None,
        }
    }
    /// `present_hdr.wgsl`'s layout, pipelines and 1×1 stand-in views
    /// (`[Rgba16Float, Rgba8Unorm]`), made on first use.
    fn hdr_pipelines(
        &mut self,
        device: &wgpu::Device,
    ) -> (
        wgpu::BindGroupLayout,
        [wgpu::ComputePipeline; 4],
        [wgpu::TextureView; 2],
    ) {
        self.hdr
            .get_or_insert_with(|| {
                let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                };
                let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("HDR present bindings"),
                    entries: &[
                        storage(0, false),
                        storage(1, false),
                        storage(2, true),
                        wgpu::BindGroupLayoutEntry {
                            binding: 3,
                            visibility: wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 4,
                            visibility: wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::StorageTexture {
                                access: wgpu::StorageTextureAccess::WriteOnly,
                                format: wgpu::TextureFormat::Rgba16Float,
                                view_dimension: wgpu::TextureViewDimension::D2,
                            },
                            count: None,
                        },
                        storage(5, true),
                        wgpu::BindGroupLayoutEntry {
                            binding: 6,
                            visibility: wgpu::ShaderStages::COMPUTE,
                            ty: wgpu::BindingType::StorageTexture {
                                access: wgpu::StorageTextureAccess::WriteOnly,
                                format: wgpu::TextureFormat::Rgba8Unorm,
                                view_dimension: wgpu::TextureViewDimension::D2,
                            },
                            count: None,
                        },
                    ],
                });
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("present_hdr.wgsl"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("present_hdr.wgsl").into()),
                });
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("HDR present"),
                        bind_group_layouts: &[Some(&layout)],
                        immediate_size: 0,
                    });
                let pipelines = ["encode", "blur_horizontal", "sharpen", "present"].map(|entry| {
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some(entry),
                        layout: Some(&pipeline_layout),
                        module: &module,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        cache: None,
                    })
                });
                let stand_in = |format| {
                    device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some("HDR present stand-in"),
                            size: wgpu::Extent3d {
                                width: 1,
                                height: 1,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format,
                            usage: wgpu::TextureUsages::STORAGE_BINDING,
                            view_formats: &[],
                        })
                        .create_view(&Default::default())
                };
                let stand_ins = [
                    stand_in(wgpu::TextureFormat::Rgba16Float),
                    stand_in(wgpu::TextureFormat::Rgba8Unorm),
                ];
                (layout, pipelines, stand_ins)
            })
            .clone()
    }
    /// A texture lease of `kind` and size, reusing an unleased slot when one
    /// matches and allocating otherwise.
    fn target(
        &mut self,
        device: &wgpu::Device,
        kind: Kind,
        width: u32,
        height: u32,
    ) -> TextureLease {
        let format = match kind {
            Kind::Hdr(_) => wgpu::TextureFormat::Rgba16Float,
            _ => wgpu::TextureFormat::Rgba8Unorm,
        };
        let (slot, leased_generation) = self.pool.acquire(kind, [width, height], format, || {
            let mut usage = wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC;
            if matches!(kind, Kind::Thumbnail | Kind::Scope) {
                usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC;
            }
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Preview"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        });
        TextureLease {
            slot,
            leased_generation,
        }
    }
}

impl Processor {
    /// Whether a frame of `crop` from developed samples of `width` × `height` fits
    /// this device's textures and dispatches: checked before presenting, so a frame
    /// too large for them renders on the CPU without turning the GPU off, as
    /// [`Self::fits_develop`] does for the samples' buffers. [`Self::present`] and
    /// [`Self::present_hdr`] refuse what it refuses, so the two can't disagree.
    pub(crate) fn fits_present(&self, width: u32, height: u32, crop: [u32; 4]) -> bool {
        let limits = self.device.limits();
        let [_, _, w, h] = crop;
        w.max(h) <= limits.max_texture_dimension_2d
            && w.div_ceil(16).max(h.div_ceil(16)) <= limits.max_compute_workgroups_per_dimension
            && width.div_ceil(16).max(height.div_ceil(16))
                <= limits.max_compute_workgroups_per_dimension
    }
    /// Whether [`Self::judge_histogram`] fits this device's compute dispatch limits
    /// (without requiring a full-size texture, since `judge_only` writes no texture).
    pub(crate) fn fits_judge(&self, width: u32, height: u32, crop: [u32; 4]) -> bool {
        let max = self.device.limits().max_compute_workgroups_per_dimension;
        let [_, _, w, h] = crop;
        w.div_ceil(64).max(h.div_ceil(64)) <= max
            && width.div_ceil(16).max(height.div_ceil(16)) <= max
    }
    /// The cached `Judged render` storage buffer, if one has been allocated.
    #[cfg(test)]
    pub(super) fn judged_buffer(&self) -> Option<&wgpu::Buffer> {
        self.presenter.as_ref().and_then(|p| p.judged.as_ref())
    }
    /// Develops `samples` and finishes them into a texture for `display`, reading back
    /// what `display` asks for and, for the whole photo when `histogram` is wanted,
    /// its histogram in Melissa RGB. With a `threshold` view, `params` develop in
    /// ProPhoto and the texture holds that view of them
    /// ([`crate::develop::threshold::view`]) in place of the photo, with the photo's
    /// histogram but no reduced copies: those are the photo's. Fails without side
    /// effects on the CPU.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        display: &Display,
        threshold: Option<ClipSide>,
        histogram: bool,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Frame> {
        self.check_develop(input, params, cancel)?;
        let (width, height) = input.size();
        let [x, y, w, h] = finish.crop;
        ensure!(
            w > 0
                && h > 0
                && x + w <= width
                && y + h <= height
                && finish.full[0] > 0
                && finish.full[1] > 0,
            "Invalid preview crop"
        );
        ensure!(
            self.fits_present(width, height, finish.crop),
            "Preview exceeds GPU texture limits"
        );
        ensure!(
            self.fits_filters(
                width,
                height,
                filter_in.filters,
                finish.scale,
                filter_in.weights.map_or(0, MaskWeights::groups),
            ),
            "Extension filters exceed GPU limits"
        );
        self.scoped(|gpu| {
            gpu.present_inner(
                input, params, recipe, finish, display, threshold, histogram, filter_in, cancel,
            )
        })
    }
    /// Develops `samples` with an HDR master's parameters (`pixel_params_hdr`) and
    /// finishes them into a half-float texture of `display.slot`'s HDR view: extended
    /// sRGB for the window, held to `headroom`, after the limit of `recipe`. Nothing is
    /// read back; the monitor profile and reduced copies are the SDR rendition's.
    /// `marks`, the clipping warning's and Visualize HDR's, are drawn into it as
    /// [`crate::rendered::hdr_clipping_mark`] marks each pixel of the master after the
    /// limit, but outside the photo. Fails without side effects on the CPU.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present_hdr(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        display: &Display,
        headroom: f32,
        marks: Option<crate::develop::HdrMarks>,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<HdrFrame> {
        let judged = marks.map_or(1., |m| m.headroom);
        ensure!(
            [headroom, judged].iter().all(|h| h.is_finite() && *h >= 1.),
            "Invalid display headroom"
        );
        let to = HdrTo::Window {
            display,
            headroom,
            marks,
        };
        self.hdr_to(input, params, recipe, finish, to, filter_in, cancel)
            .map(|done| match done {
                HdrDone::Frame(frame) => frame,
                _ => unreachable!("a window's frame was asked for"),
            })
    }
    /// As [`Self::present_hdr`], `side`'s threshold view of the master after the
    /// limit, judged as [`crate::develop::threshold::view_hdr`] judges the master
    /// [`Self::master_hdr`] reads back, presented into the 8-bit texture of
    /// `display.slot` in place of the photo. Nothing is read back but the frame's
    /// pixels when `display.pixels`; the frame counts no histogram.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present_hdr_view(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        display: &Display,
        side: ClipSide,
        judge: crate::develop::HdrThreshold,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Frame> {
        ensure!(
            judge.headroom.is_finite() && judge.headroom >= 1.,
            "Invalid display headroom"
        );
        let to = HdrTo::View {
            display,
            side,
            judge,
        };
        self.hdr_to(input, params, recipe, finish, to, filter_in, cancel)
            .map(|done| match done {
                HdrDone::View(frame) => *frame,
                _ => unreachable!("a threshold view was asked for"),
            })
    }
    /// As [`Self::present_hdr`], read back instead of presented: the master's pixels
    /// in `finish.crop` after sharpening and the limit of `recipe` (linear ProPhoto,
    /// 1 = graphics white), for a threshold view to judge. Nothing the window draws
    /// is written.
    pub(crate) fn master_hdr(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        self.hdr_to(
            input,
            params,
            recipe,
            finish,
            HdrTo::Master,
            filter_in,
            cancel,
        )
        .map(|done| match done {
            HdrDone::Master(master) => master,
            _ => unreachable!("the master was asked for"),
        })
    }
    /// [`Self::present_hdr_inner`] for an HDR master's parameters and a crop the
    /// device can finish; refused otherwise, without side effects on the CPU.
    #[allow(clippy::too_many_arguments)]
    fn hdr_to(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        to: HdrTo,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<HdrDone> {
        ensure!(
            params.get(crate::develop::pipeline::pixel_params::slot::HDR)[0] >= 0.,
            "Not an HDR master's parameters"
        );
        self.check_develop(input, params, cancel)?;
        let (width, height) = input.size();
        let [x, y, w, h] = finish.crop;
        ensure!(
            w > 0 && h > 0 && x + w <= width && y + h <= height,
            "Invalid preview crop"
        );
        // The crop's dispatch too: `present_hdr_inner` dispatches over it.
        ensure!(
            self.fits_present(width, height, finish.crop),
            "Preview exceeds GPU texture limits"
        );
        ensure!(
            self.fits_filters(
                width,
                height,
                filter_in.filters,
                finish.scale,
                filter_in.weights.map_or(0, MaskWeights::groups),
            ),
            "Extension filters exceed GPU limits"
        );
        self.scoped(|gpu| {
            gpu.present_hdr_inner(input, params, recipe, finish, to, filter_in, cancel)
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn present_hdr_inner(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        to: HdrTo,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<HdrDone> {
        let device = self.device.clone();
        let mut encoder = device.create_command_encoder(&Default::default());
        let (pixels, positions) = self.record_develop(input, params, &mut encoder);
        let (width, height) = input.size();
        let run_display = filter_in.filters.has_display();
        let run_finish = filter_in.filters.has_finish();
        let mut filter_sub = FilterSubmission::default();
        if run_display || run_finish {
            let runner = self
                .filters
                .get_or_insert_with(|| GpuFilterRunner::new(&device));
            runner.clear_fault(&mut encoder);
            if run_display {
                runner.record_stage(
                    &device,
                    &self.queue,
                    &mut encoder,
                    filter_in.filters,
                    filter_in.weights,
                    &pixels,
                    &pixels,
                    None,
                    &StageRun {
                        stage: FilterStage::Display,
                        width,
                        height,
                        origin: finish.origin,
                        full_size: finish.full,
                        photo_size: filter_in.photo_size,
                        render_scale: finish.scale,
                        is_hdr: true,
                        in_mode: ColorBridgeMode::HdrLinearProPhoto,
                        in_offset: 0,
                        out_mode: ColorBridgeMode::HdrLinearProPhoto,
                        out_offset: 0,
                        write_dual_judged: false,
                    },
                    &mut filter_sub,
                )?;
            }
        }
        let presenter = self
            .presenter
            .get_or_insert_with(|| Presenter::new(&device));
        let (layout, [encode, blur, sharpening, present], [stand_in_hdr, stand_in_view]) =
            presenter.hdr_pipelines(&device);
        let n = width as u64 * height as u64;
        if presenter.scratch.as_ref().is_none_or(|b| b.size() < n * 4) {
            presenter.scratch = None;
            presenter.scratch = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Sharpening blur"),
                size: n * 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }));
        }
        let sharpen = recipe.sharpening != 0.;
        let sharpener = crate::develop::sharpening::Sharpener::new(recipe);
        let (radius, weights) = if sharpen {
            quality::gaussian(finish.sigma)
        } else {
            (0, vec![1.])
        };
        let weights = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Sharpening weights"),
            contents: bytemuck::cast_slice(&weights),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let [cx, cy, cw, ch] = finish.crop;
        let m = crate::color::hdr_output::HdrGamut::Rec709.prophoto_to_rgb();
        let values = super::uniforms::HdrPresentParams {
            width,
            height,
            crop_x: cx,
            crop_y: cy,
            crop_w: cw,
            crop_h: ch,
            radius: radius as u32,
            sharpen: sharpen as u32,
            amount: recipe.sharpening * sharpener.gain,
            threshold: sharpener.threshold,
            halo: sharpener.halo,
            dark: sharpener.dark,
            peak: recipe.hdr.peak(),
            headroom: match to {
                HdrTo::Window { headroom, .. } => headroom,
                HdrTo::Master => 1.,
                HdrTo::View { judge, .. } => judge.headroom,
            },
            master: matches!(to, HdrTo::Master) as u32,
            view: match to {
                HdrTo::View { side, .. } => match side {
                    ClipSide::Highlights => 1,
                    ClipSide::Shadows => 2,
                },
                _ => 0,
            },
            beyond_at: crate::rendered::HIGHLIGHT_CLIP * recipe.hdr.peak(),
            crushed_at: crushed_at(),
            visualize: match to {
                HdrTo::View { judge, .. } => judge.visualize,
                HdrTo::Window { marks, .. } => marks.is_some_and(|m| m.visualize),
                HdrTo::Master => false,
            } as u32,
            judge: match to {
                HdrTo::View { judge, .. } => judge.headroom,
                HdrTo::Window { marks, .. } => marks.map_or(1., |m| m.headroom),
                HdrTo::Master => 1.,
            },
            marks: match to {
                HdrTo::Window { marks: Some(m), .. } => {
                    m.highlights as u32 | (m.shadows as u32) << 1
                }
                _ => 0,
            },
            shadow: super::uniforms::pack_color(crate::rendered::ClipOverlay::SHADOW_COLOR),
            within: super::uniforms::pack_color(crate::rendered::HdrLight::WITHIN_COLOR),
            beyond: super::uniforms::pack_color(crate::rendered::HdrLight::BEYOND_COLOR),
            stop0: super::uniforms::pack_color(crate::rendered::HDR_STOP_COLORS[0]),
            stop1: super::uniforms::pack_color(crate::rendered::HDR_STOP_COLORS[1]),
            stop2: super::uniforms::pack_color(crate::rendered::HDR_STOP_COLORS[2]),
            stop3: super::uniforms::pack_color(crate::rendered::HDR_STOP_COLORS[3]),
            m00: m[0][0],
            m01: m[0][1],
            m02: m[0][2],
            m10: m[1][0],
            m11: m[1][1],
            m12: m[1][2],
            m20: m[2][0],
            m21: m[2][1],
            m22: m[2][2],
            ..Default::default()
        };
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("HDR present parameters"),
            contents: bytemuck::bytes_of(&values),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        // `shown` takes the window's half-float texture and `view_out` the viewport's
        // 8-bit one. A pass writes one of them, or neither for the master, which is
        // written back into `pixels`; cached 1×1 views stand in for the others.
        let target = match to {
            HdrTo::Window { display, .. } => {
                Some(presenter.target(&device, Kind::Hdr(display.slot), cw, ch))
            }
            HdrTo::View { display, .. } => {
                Some(presenter.target(&device, Kind::Photo(display.slot), cw, ch))
            }
            HdrTo::Master => None,
        };
        let (view, view_out) = match (to, &target) {
            (HdrTo::Window { .. }, Some(hdr)) => (
                hdr.texture().create_view(&Default::default()),
                stand_in_view,
            ),
            (HdrTo::View { .. }, Some(photo)) => (
                stand_in_hdr,
                photo.texture().create_view(&Default::default()),
            ),
            _ => (stand_in_hdr, stand_in_view),
        };
        let scratch = presenter.scratch.clone().unwrap();
        let buffers = [&pixels, &scratch, &weights, &uniform];
        let mut entries: Vec<_> = buffers
            .into_iter()
            .enumerate()
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        entries.push(wgpu::BindGroupEntry {
            binding: 5,
            resource: positions.as_entire_binding(),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::TextureView(&view),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 6,
            resource: wgpu::BindingResource::TextureView(&view_out),
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("HDR present bindings"),
            layout: &layout,
            entries: &entries,
        });
        if sharpen {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("HDR sharpen"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &group, &[]);
            for pipeline in [&encode, &blur, &sharpening] {
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            }
        }
        let present_group = if run_finish {
            let runner = self
                .filters
                .get_or_insert_with(|| GpuFilterRunner::new(&device));
            runner.record_stage(
                &device,
                &self.queue,
                &mut encoder,
                filter_in.filters,
                filter_in.weights,
                &pixels,
                &pixels,
                None,
                &StageRun {
                    stage: FilterStage::Finish,
                    width,
                    height,
                    origin: finish.origin,
                    full_size: finish.full,
                    photo_size: filter_in.photo_size,
                    render_scale: finish.scale,
                    is_hdr: true,
                    in_mode: if sharpen {
                        ColorBridgeMode::HdrEncodedProPhoto
                    } else {
                        ColorBridgeMode::HdrLinearProPhoto
                    },
                    in_offset: 0,
                    out_mode: ColorBridgeMode::HdrLinearProPhoto,
                    out_offset: 0,
                    write_dual_judged: false,
                },
                &mut filter_sub,
            )?;
            if sharpen {
                // `finish` filters decoded extended-sRGB back to linear ProPhoto, so `present`
                // must not decode a second time.
                let mut post = values;
                post.sharpen = 0;
                let post_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("HDR present parameters (post-filter)"),
                    contents: bytemuck::bytes_of(&post),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let post_entries = [
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: pixels.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: scratch.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: weights.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: post_uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: positions.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(&view_out),
                    },
                ];
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("HDR present post-filter bindings"),
                    layout: &layout,
                    entries: &post_entries,
                })
            } else {
                group
            }
        } else {
            group
        };
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("HDR present"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &present_group, &[]);
            pass.set_pipeline(&present);
            pass.dispatch_workgroups(cw.div_ceil(16), ch.div_ceil(16), 1);
        }
        let check_fault = !filter_sub.is_empty();
        if check_fault {
            self.filters
                .as_ref()
                .expect("filter runner initialized")
                .copy_fault_to_staging(&mut encoder, 0);
        }
        let staging = matches!(to, HdrTo::Master).then(|| {
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("HDR master readback"),
                size: n * 12,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_buffer_to_buffer(&pixels, 0, &staging, 0, n * 12);
            staging
        });
        let shown_pixels = match (to, &target) {
            (HdrTo::View { display, .. }, Some(photo)) if display.pixels => Some(readback(
                &device,
                &mut encoder,
                photo.texture(),
                "Frame readback",
            )),
            _ => None,
        };
        cancel.check("Render superseded")?;
        let submission = super::submit_on(&self.queue, encoder, self.shared_with_surface);
        super::develop::submitted(&mut self.kept);
        let read = (staging.as_ref()).or(shown_pixels.as_ref().map(|(.., buffer)| buffer));
        let (tx, rx) = mpsc::channel();
        let mut expected_maps = 0usize;
        if let Some(buffer) = read {
            expected_maps += 1;
            let tx = tx.clone();
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(result);
                });
        }
        if check_fault {
            expected_maps += 1;
            let tx = tx.clone();
            self.filters
                .as_ref()
                .expect("filter runner initialized")
                .fault_staging(0)
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(result);
                });
        }
        drop(tx);
        let poll = super::wait_on(&device, submission, self.shared_with_surface);
        let mapped: Result<()> = poll.map_err(anyhow::Error::from).and_then(|_| {
            for _ in 0..expected_maps {
                rx.recv_timeout(Duration::from_secs(1))
                    .context("GPU readback timed out")??;
            }
            Ok(())
        });
        if let Err(error) = mapped {
            if let Some(buffer) = read {
                buffer.unmap();
            }
            if check_fault {
                self.filters
                    .as_ref()
                    .expect("filter runner initialized")
                    .fault_staging(0)
                    .unmap();
            }
            return Err(error);
        }
        if check_fault {
            let fault_word = {
                let buf = self
                    .filters
                    .as_ref()
                    .expect("filter runner initialized")
                    .fault_staging(0);
                let view = buf.slice(..4).get_mapped_range()?;
                u32::from_le_bytes(view[..4].try_into().expect("4-byte fault word"))
            };
            self.filters
                .as_ref()
                .expect("filter runner initialized")
                .fault_staging(0)
                .unmap();
            if fault_word != 0 {
                if let Some(buffer) = read {
                    buffer.unmap();
                }
                self.filters
                    .as_mut()
                    .expect("filter runner initialized")
                    .check_fault_word(fault_word, &filter_sub, filter_in.filters)?;
            }
        }
        if let Some(staging) = staging {
            let pixels = {
                let bytes = staging.slice(..).get_mapped_range()?;
                let all = bytemuck::cast_slice::<u8, [f32; 3]>(&bytes);
                // `present_hdr.wgsl` marks a pixel outside the photo with its finite
                // `OUTSIDE`: the view's NaN ([`crate::develop::threshold`]).
                let outside = |p: [f32; 3]| p[0] <= -1e37;
                (cy..cy + ch)
                    .flat_map(|row| {
                        let start = (row * width + cx) as usize;
                        all[start..start + cw as usize].iter().copied()
                    })
                    .map(|p| if outside(p) { [f32::NAN; 3] } else { p })
                    .collect()
            };
            staging.unmap();
            cancel.check("Render superseded")?;
            return Ok(HdrDone::Master(Rendered {
                width: cw,
                height: ch,
                pixels,
            }));
        }
        let frame_pixels = shown_pixels.as_ref().map(frame_rgba).transpose();
        if let Some((.., buffer)) = &shown_pixels {
            buffer.unmap();
        }
        let frame_pixels = frame_pixels?;
        cancel.check("Render superseded")?;
        let target = target.expect("a presented frame has its target");
        if let HdrTo::Window { .. } = to {
            return Ok(HdrDone::Frame(HdrFrame { texture: target }));
        }
        Ok(HdrDone::View(Box::new(Frame {
            #[cfg(test)]
            width: cw,
            #[cfg(test)]
            height: ch,
            texture: target,
            navigator: None,
            histogram: Box::new(Histogram::EMPTY),
            thumbnail: None,
            scope: None,
            samples: None,
            pixels: frame_pixels,
        })))
    }
    /// The generation of `texture` if it is still a preview target, to tell whether a
    /// frame's pixels are still in it.
    pub fn generation(&self, texture: &wgpu::Texture) -> Option<u64> {
        let presenter = self.presenter.as_ref()?;
        presenter
            .pool
            .targets
            .iter()
            .find(|t| t.slot.texture == *texture)
            .map(|t| t.slot.generation.load(Ordering::Acquire))
    }
    /// Re-leases a cached pooled texture if it still belongs to this processor's
    /// pool and still holds `generation`. Taking `&self` ensures no concurrent
    /// mutable presentation can race with the strong-count check.
    pub fn lease_if_intact(&self, weak: &WeakTextureId, generation: u64) -> Option<TextureLease> {
        let presenter = self.presenter.as_ref()?;
        if !presenter.pool.contains(weak.id) {
            return None;
        }
        let slot = weak.slot.upgrade()?;
        (slot.generation.load(Ordering::Acquire) == generation).then_some(TextureLease {
            slot,
            leased_generation: generation,
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn present_inner(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        display: &Display,
        threshold: Option<ClipSide>,
        histogram: bool,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Frame> {
        let device = self.device.clone();
        let mut encoder = device.create_command_encoder(&Default::default());
        let (width, height) = input.size();
        let n = width as u64 * height as u64;
        // The histogram is the whole photo's, never a region's, and only for a caller
        // that shows one: a threshold view's is the photo's too, counted from its own
        // ProPhoto pixels.
        let counting = histogram && display.slot == Slot::Whole;
        // The photo's histogram and clipping overlay judge it in Melissa RGB, as a
        // threshold view does: from a ProPhoto render of the same samples beside the
        // sRGB one shown (`rendered::Judged`). When the extra retained working set fits
        // within `MAX_DUAL_EXTRA_BYTES` and `n * 24` fits in a storage buffer,
        // `record_develop_dual` writes both sRGB (`[0..3*n]`) and ProPhoto (`[3*n..6*n]`)
        // into one retained buffer in a single compute pass (`dual = true`).
        let wants_judged = threshold.is_none() && (counting || display.clipping.any());
        let limits = device.limits();
        let can_dual = wants_judged
            && params.space == crate::color::OutputSpace::Srgb
            && dual_output_allowed(n, &limits);
        let visualize = recipe
            .point_colors
            .iter()
            .any(|p| p.view != crate::model::point_color::SwatchView::Adjust);
        let run_display = filter_in.filters.has_display() && !visualize;
        let run_finish = filter_in.filters.has_finish() && !visualize;
        let mut filter_sub = FilterSubmission::default();
        if run_display || run_finish {
            self.filters
                .get_or_insert_with(|| GpuFilterRunner::new(&device))
                .clear_fault(&mut encoder);
        }
        let (pixels, positions, judged, dual) = if run_display {
            let (raw_pixels, positions) =
                self.record_develop_linear_rec2020(input, params, &mut encoder);
            if can_dual {
                let buffer = self
                    .presenter
                    .as_mut()
                    .and_then(|p| p.judged.take())
                    .filter(|b| b.size() >= n * 24)
                    .unwrap_or_else(|| {
                        device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("Judged render"),
                            size: n * 24,
                            usage: wgpu::BufferUsages::STORAGE,
                            mapped_at_creation: false,
                        })
                    });
                self.filters
                    .get_or_insert_with(|| GpuFilterRunner::new(&device))
                    .record_stage(
                        &device,
                        &self.queue,
                        &mut encoder,
                        filter_in.filters,
                        filter_in.weights,
                        &raw_pixels,
                        &buffer,
                        None,
                        &StageRun {
                            stage: FilterStage::Display,
                            width,
                            height,
                            origin: finish.origin,
                            full_size: finish.full,
                            photo_size: filter_in.photo_size,
                            render_scale: finish.scale,
                            is_hdr: false,
                            in_mode: ColorBridgeMode::LinearRec2020,
                            in_offset: 0,
                            out_mode: ColorBridgeMode::Srgb,
                            out_offset: 0,
                            write_dual_judged: true,
                        },
                        &mut filter_sub,
                    )?;
                (buffer.clone(), positions, Some(buffer), true)
            } else {
                let judged_buf = wants_judged.then(|| {
                    self.presenter
                        .as_mut()
                        .and_then(|p| p.judged.take())
                        .filter(|b| b.size() >= n * 12)
                        .unwrap_or_else(|| {
                            device.create_buffer(&wgpu::BufferDescriptor {
                                label: Some("Judged render"),
                                size: n * 12,
                                usage: wgpu::BufferUsages::STORAGE,
                                mapped_at_creation: false,
                            })
                        })
                });
                self.filters
                    .get_or_insert_with(|| GpuFilterRunner::new(&device))
                    .record_stage(
                        &device,
                        &self.queue,
                        &mut encoder,
                        filter_in.filters,
                        filter_in.weights,
                        &raw_pixels,
                        &raw_pixels,
                        judged_buf.as_ref(),
                        &StageRun {
                            stage: FilterStage::Display,
                            width,
                            height,
                            origin: finish.origin,
                            full_size: finish.full,
                            photo_size: filter_in.photo_size,
                            render_scale: finish.scale,
                            is_hdr: false,
                            in_mode: ColorBridgeMode::LinearRec2020,
                            in_offset: 0,
                            out_mode: ColorBridgeMode::from_output_space(params.space),
                            out_offset: 0,
                            write_dual_judged: false,
                        },
                        &mut filter_sub,
                    )?;
                (raw_pixels, positions, judged_buf, false)
            }
        } else if can_dual {
            // Prepare/evict obsolete CPU sample uploads before allocating the packed
            // `n * 24` judged buffer so cache misses do not overlap old uploads with it.
            if let Input::Cpu(samples) = input {
                let developer = self
                    .developer
                    .get_or_insert_with(|| super::develop::Developer::new_with_tex(&device, true));
                developer.upload(&device, samples);
            }
            let buffer = self
                .presenter
                .as_mut()
                .and_then(|p| p.judged.take())
                .filter(|b| b.size() >= n * 24)
                .unwrap_or_else(|| {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("Judged render"),
                        size: n * 24,
                        usage: wgpu::BufferUsages::STORAGE,
                        mapped_at_creation: false,
                    })
                });
            let (pixels, positions) =
                self.record_develop_dual(input, params, &buffer, &mut encoder);
            (pixels, positions, Some(buffer), true)
        } else {
            let (pixels, positions) = self.record_develop(input, params, &mut encoder);
            let judged = wants_judged.then(|| {
                let buffer = self
                    .presenter
                    .as_mut()
                    .and_then(|p| p.judged.take())
                    .filter(|b| b.size() >= n * 12)
                    .unwrap_or_else(|| {
                        device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("Judged render"),
                            size: n * 12,
                            usage: wgpu::BufferUsages::STORAGE,
                            mapped_at_creation: false,
                        })
                    });
                let prophoto = crate::color::OutputSpace::ProPhoto;
                self.record_develop_in(input, params, prophoto, Some(&buffer), &mut encoder);
                buffer
            });
            (pixels, positions, judged, false)
        };
        // A threshold view is drawn alone: the reduced copies stay the photo's.
        let photo_only = |wanted: bool| wanted && threshold.is_none();
        let presenter = self
            .presenter
            .get_or_insert_with(|| Presenter::new(&device));
        if let Some(buffer) = &judged {
            presenter.judged = Some(buffer.clone());
        }
        let sharpen = recipe.sharpening != 0.;
        let scratch_bytes = if !sharpen {
            4
        } else if dual {
            n * 8
        } else {
            n * 4
        };
        if presenter
            .scratch
            .as_ref()
            .is_none_or(|b| b.size() < scratch_bytes)
        {
            presenter.scratch = None;
            presenter.scratch = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Sharpening blur"),
                size: scratch_bytes,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }));
        }
        let sharpener = crate::develop::sharpening::Sharpener::new(recipe);
        let (radius, weights) = if sharpen {
            quality::gaussian(finish.sigma)
        } else {
            (0, vec![1.])
        };
        let weights = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Sharpening weights"),
            contents: bytemuck::cast_slice(&weights),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let lut = match &display.monitor {
            Some(lut) => {
                if !presenter
                    .lut
                    .as_ref()
                    .is_some_and(|l| Arc::ptr_eq(&l.0, lut))
                {
                    let n = lut.size;
                    let tex = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("Monitor profile 3D LUT"),
                        size: wgpu::Extent3d {
                            width: n,
                            height: n,
                            depth_or_array_layers: n,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D3,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    self.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        &lut.rgba,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(n * 4),
                            rows_per_image: Some(n),
                        },
                        wgpu::Extent3d {
                            width: n,
                            height: n,
                            depth_or_array_layers: n,
                        },
                    );
                    presenter.lut = Some((lut.clone(), tex.create_view(&Default::default())));
                }
                presenter.lut.as_ref().map(|l| l.1.clone())
            }
            None => None,
        };
        let e = &recipe.effects;
        let effects = e.grain != 0. || PostCropVignette::is_paint_overlay_active(e);
        let [cx, cy, cw, ch] = finish.crop;
        let vignette = PostCropVignette::paint_overlay(e, finish.full);
        let grain = GrainField::new(e, finish.full[0].max(finish.full[1]) as f32 / finish.scale);
        // `judging` finishes the judged render, in ProPhoto, rather than `pixels`.
        let overlays = display.clipping.any() || display.monitor.is_some();
        let wants_plain =
            photo_only(display.thumbnail.is_some() || display.scope.is_some() || display.samples);
        let write_plain_target = wants_plain && overlays;
        let parameters = |shown: bool, judging: bool, apply_effects: bool| -> wgpu::Buffer {
            let values = PresentParams {
                width,
                height,
                crop_x: cx,
                crop_y: cy,
                crop_w: cw,
                crop_h: ch,
                radius: radius as u32,
                sharpen: if shown && sharpen && !judging && !run_finish {
                    2
                } else {
                    sharpen as u32
                },
                amount: recipe.sharpening * sharpener.gain,
                threshold: sharpener.threshold,
                clipping: if shown {
                    display.clipping.shader_flags()
                } else {
                    0
                },
                lut_size: display
                    .monitor
                    .as_ref()
                    .filter(|_| shown)
                    .map_or(0, |l| l.size),
                origin_x: finish.origin[0],
                origin_y: finish.origin[1],
                full_w: finish.full[0],
                full_h: finish.full[1],
                scale: finish.scale,
                grain: grain.amount,
                grain_cell: grain.cell,
                grain_coarse: grain.coarse,
                grain_seed: grain.seed,
                vignette: vignette.map_or(0., |v| v.amount),
                vignette_style: vignette.map_or(0, |v| v.style.code() as u32),
                vignette_highlights: vignette.map_or(0., |v| v.highlights),
                vignette_scale_x: vignette.map_or(1., |v| v.scale[0]),
                vignette_scale_y: vignette.map_or(1., |v| v.scale[1]),
                vignette_power: vignette.map_or(2., |v| v.power),
                vignette_midpoint: vignette.map_or(0., |v| v.midpoint),
                vignette_feather: vignette.map_or(1., |v| v.feather),
                effects: apply_effects as u32,
                count: (shown && counting) as u32,
                halo: sharpener.halo,
                dark: sharpener.dark,
                grain_fine: grain.fine,
                output_space: super::develop::Variant::output_space_code(if judging {
                    crate::color::OutputSpace::ProPhoto
                } else {
                    params.space
                }),
                view: match threshold {
                    None => 0,
                    Some(ClipSide::Highlights) => 1,
                    Some(ClipSide::Shadows) => 2,
                },
                view_cutoff: threshold.map_or(0., ClipSide::romm_cutoff),
                write_plain: (shown && write_plain_target) as u32,
                // Only the shown image counts and carries warnings: the plain copy for
                // the thumbnail, vectorscope and samples judges nothing. `2` means the
                // ProPhoto judged pixels are packed in `pixels` at offset `n` (single-pass
                // dual output); `1` reads the separate `judged` buffer.
                judge: if shown && judged.is_some() && !judging {
                    if dual { 2 } else { 1 }
                } else {
                    0
                },
                high_cutoff: ClipSide::Highlights.romm_cutoff(),
                low_cutoff: ClipSide::Shadows.romm_cutoff(),
                ..Default::default()
            };
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Present parameters"),
                contents: bytemuck::bytes_of(&values),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };
        let lut = lut.unwrap_or_else(|| presenter.no_lut.clone());
        let lut_sampler = presenter.reduce_sampler.clone();
        let scratch = presenter.scratch.clone().unwrap();
        let histogram = presenter.histogram.clone();
        let layout = presenter.layout.clone();
        let stand_in = presenter.stand_in[1].clone();
        let [blur, sharpening, present, _judge_only, spatial_only] = presenter.pipelines.clone();
        // Runs `pipelines` over `size` with `view` as the texture. Only the shown image
        // counts towards the histogram and carries the overlay and monitor profile.
        // `judging` runs them over the judged render instead of `pixels`.
        let record = |encoder: &mut wgpu::CommandEncoder,
                      view: &wgpu::TextureView,
                      plain_view: &wgpu::TextureView,
                      shown: bool,
                      judging: bool,
                      apply_effects: bool,
                      pipelines: &[&wgpu::ComputePipeline],
                      [x, y]: [u32; 2]| {
            let uniform = parameters(shown, judging, apply_effects);
            let source = match &judged {
                Some(judged) if judging => judged,
                _ => &pixels,
            };
            // Read alone, as the present pass reads it; a pass with nothing to judge,
            // finishing the judged render itself, or reading the dual-packed `pixels`
            // buffer binds `positions` in its place (avoiding aliasing `pixels` rw/ro).
            let judged_binding = judged
                .as_ref()
                .filter(|_| !judging && !dual)
                .unwrap_or(&positions);
            let entries = [
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: source.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: scratch.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: weights.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&lut),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: histogram.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: judged_binding.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(plain_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::Sampler(&lut_sampler),
                },
            ];
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Present bindings"),
                layout: &layout,
                entries: &entries,
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Present"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &group, &[]);
            for pipeline in pipelines {
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups(x.div_ceil(16), y.div_ceil(16), 1);
            }
        };
        let photo = presenter.target(&device, Kind::Photo(display.slot), cw, ch);
        let view = photo.texture().create_view(&Default::default());
        if sharpen {
            // When ProPhoto is in a separate buffer (`!dual`), sharpen it in-place first
            // before `blur_horizontal` overwrites `scratch` with the shown plane's blur.
            if judged.is_some() && !dual {
                record(
                    &mut encoder,
                    &view,
                    &stand_in,
                    false,
                    true,
                    effects,
                    &[&blur, &sharpening],
                    [width, height],
                );
            }
            if run_finish {
                // Materialize sharpened pixels (and dual ProPhoto plane when `dual`)
                // into `pixels` before `spatial_only` and `finish`-stage filters run.
                record(
                    &mut encoder,
                    &view,
                    &stand_in,
                    true,
                    false,
                    effects,
                    &[&blur, &sharpening],
                    [width, height],
                );
            } else {
                // `present` applies vertical sharpening in registers (`sharpen == 2`).
                record(
                    &mut encoder,
                    &view,
                    &stand_in,
                    true,
                    false,
                    effects,
                    &[&blur],
                    [width, height],
                );
            }
        }
        if run_finish {
            if effects {
                record(
                    &mut encoder,
                    &view,
                    &stand_in,
                    true,
                    false,
                    true,
                    &[&spatial_only],
                    [width, height],
                );
                if judged.is_some() && !dual {
                    record(
                        &mut encoder,
                        &view,
                        &stand_in,
                        false,
                        true,
                        true,
                        &[&spatial_only],
                        [width, height],
                    );
                }
            }
            let runner = self
                .filters
                .get_or_insert_with(|| GpuFilterRunner::new(&device));
            let space_mode = ColorBridgeMode::from_output_space(params.space);
            runner.record_stage(
                &device,
                &self.queue,
                &mut encoder,
                filter_in.filters,
                filter_in.weights,
                &pixels,
                &pixels,
                None,
                &StageRun {
                    stage: FilterStage::Finish,
                    width,
                    height,
                    origin: finish.origin,
                    full_size: finish.full,
                    photo_size: filter_in.photo_size,
                    render_scale: finish.scale,
                    is_hdr: false,
                    in_mode: space_mode,
                    in_offset: 0,
                    out_mode: space_mode,
                    out_offset: 0,
                    write_dual_judged: false,
                },
                &mut filter_sub,
            )?;
            // Dual-plane fidelity: run `finish` filters on the ProPhoto judged plane too
            // so Melissa RGB histogram and clipping match wide-gamut CPU judging.
            if let Some(judged_buf) = &judged {
                let (j_buf, j_offset) = if dual {
                    (&pixels, (n * 3) as u32)
                } else {
                    (judged_buf, 0u32)
                };
                runner.record_stage(
                    &device,
                    &self.queue,
                    &mut encoder,
                    filter_in.filters,
                    filter_in.weights,
                    j_buf,
                    j_buf,
                    None,
                    &StageRun {
                        stage: FilterStage::Finish,
                        width,
                        height,
                        origin: finish.origin,
                        full_size: finish.full,
                        photo_size: filter_in.photo_size,
                        render_scale: finish.scale,
                        is_hdr: false,
                        in_mode: ColorBridgeMode::ProPhoto,
                        in_offset: j_offset,
                        out_mode: ColorBridgeMode::ProPhoto,
                        out_offset: j_offset,
                        write_dual_judged: false,
                    },
                    &mut filter_sub,
                )?;
            }
        }
        let presenter = self.presenter.as_mut().expect("presenter initialized");
        // Library thumbnails, the vectorscope and loupe samples show the photo without the
        // overlay or monitor profile; when either is active, `present` writes the clean
        // sRGB copy to `Kind::Plain` in the same compute pass (`write_plain = 1`).
        let plain = write_plain_target.then(|| {
            let plain = presenter.target(&device, Kind::Plain, cw, ch);
            let view = plain.texture().create_view(&Default::default());
            (plain, view)
        });
        // Only a frame of the whole photo counts a histogram and reads it back.
        let counted = counting;
        if counted {
            encoder.clear_buffer(&presenter.histogram, 0, None);
        }
        let plain_view = plain.as_ref().map_or(&stand_in, |(_, view)| view);
        record(
            &mut encoder,
            &view,
            plain_view,
            true,
            false,
            effects && !run_finish,
            &[&present],
            [cw.div_ceil(4), ch.div_ceil(4)],
        );
        let mut reduce = |kind: Kind,
                          source: &wgpu::TextureView,
                          edge: u32,
                          encoder: &mut wgpu::CommandEncoder| {
            let (rw, rh) = quality::output_size(cw, ch, edge.max(1));
            let target = presenter.target(&device, kind, rw, rh);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Reduce bindings"),
                layout: &presenter.reduce_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(
                            &target.texture().create_view(&Default::default()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&presenter.reduce_sampler),
                    },
                ],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Reduce"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&presenter.reduce);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(rw.div_ceil(16), rh.div_ceil(16), 1);
            target
        };
        let navigator = display
            .navigator
            .filter(|_| photo_only(true))
            .map(|edge| reduce(Kind::Navigator, &view, edge, &mut encoder));
        let thumb_lease = display.thumbnail.filter(|_| photo_only(true)).map(|edge| {
            let source = plain.as_ref().map_or(&view, |(_, view)| view);
            reduce(Kind::Thumbnail, source, edge, &mut encoder)
        });
        let scope_lease = display.scope.filter(|_| photo_only(true)).map(|edge| {
            let source = plain.as_ref().map_or(&view, |(_, view)| view);
            reduce(Kind::Scope, source, edge, &mut encoder)
        });
        let thumbnail = thumb_lease.map(|lease| {
            readback_cached(
                &device,
                &mut encoder,
                lease.texture(),
                &mut presenter.thumbnail_staging,
                "Thumbnail readback",
            )
        });
        let scope = scope_lease.map(|lease| {
            readback_cached(
                &device,
                &mut encoder,
                lease.texture(),
                &mut presenter.scope_staging,
                "Vectorscope readback",
            )
        });
        let samples = photo_only(display.samples).then(|| {
            let source = plain
                .as_ref()
                .map_or(photo.texture(), |(lease, _)| lease.texture());
            readback_cached(
                &device,
                &mut encoder,
                source,
                &mut presenter.samples_staging,
                "Loupe readback",
            )
        });
        let shown_pixels = display
            .pixels
            .then(|| readback(&device, &mut encoder, photo.texture(), "Frame readback"));
        if counted {
            encoder.copy_buffer_to_buffer(
                &presenter.histogram,
                0,
                &presenter.histogram_staging,
                0,
                HISTOGRAM_WORDS * 4,
            );
        }
        let check_fault = !filter_sub.is_empty();
        let fault_staging = check_fault.then(|| {
            let runner = self.filters.as_ref().expect("filter runner initialized");
            runner.copy_fault_to_staging(&mut encoder, 0);
            runner.fault_staging(0).clone()
        });
        cancel.check("Render superseded")?;
        let submission = super::submit_on(&self.queue, encoder, self.shared_with_surface);
        super::develop::submitted(&mut self.kept);
        let (tx, rx) = mpsc::channel();
        let map = |buffer: &wgpu::Buffer| {
            let tx = tx.clone();
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(result);
                });
        };
        if counted {
            map(&presenter.histogram_staging);
        }
        if let Some(ref fbuf) = fault_staging {
            map(fbuf);
        }
        let readbacks: Vec<_> = thumbnail
            .iter()
            .chain(&scope)
            .chain(&samples)
            .chain(&shown_pixels)
            .collect();
        for (.., buffer) in &readbacks {
            map(buffer);
        }
        drop(tx);
        let poll = super::wait_on(&device, submission, self.shared_with_surface);
        let mapped: Result<()> = poll.map_err(anyhow::Error::from).and_then(|_| {
            for _ in 0..counted as usize + fault_staging.is_some() as usize + readbacks.len() {
                rx.recv_timeout(Duration::from_secs(1))
                    .context("GPU readback timed out")??;
            }
            Ok(())
        });
        let unmap = |presenter: &Presenter| {
            if counted {
                presenter.histogram_staging.unmap();
            }
            if let Some(ref fbuf) = fault_staging {
                fbuf.unmap();
            }
            for (.., buffer) in &readbacks {
                buffer.unmap();
            }
        };
        if let Err(error) = mapped {
            unmap(presenter);
            return Err(error);
        }
        let fault_word = if let Some(ref fbuf) = fault_staging {
            let view = fbuf.slice(..4).get_mapped_range()?;
            u32::from_le_bytes(view[..4].try_into().expect("4-byte fault word"))
        } else {
            0
        };
        let read_histogram = |buffer: &wgpu::Buffer| -> Result<Box<Histogram>> {
            let mut histogram = Box::new(Histogram::EMPTY);
            let counts = buffer.slice(..).get_mapped_range()?;
            let counts = bytemuck::cast_slice::<u8, u32>(&counts);
            for (c, channel) in counts[..768].as_chunks::<256>().0.iter().enumerate() {
                histogram.bins[c].copy_from_slice(channel);
            }
            histogram
                .clipped
                .highlights
                .copy_from_slice(&counts[768..771]);
            histogram.clipped.shadows.copy_from_slice(&counts[771..774]);
            Ok(histogram)
        };
        let histogram = if counted {
            read_histogram(&presenter.histogram_staging)
        } else {
            Ok(Box::new(Histogram::EMPTY))
        };
        let rgb = |(tw, th, row, buffer): &(u32, u32, u32, wgpu::Buffer)| -> Result<_> {
            let used = *row as u64 * *th as u64;
            let bytes = buffer.slice(..used).get_mapped_range()?;
            let (tw_u, th_u, row_u) = (*tw as usize, *th as usize, *row as usize);
            let dst_row = tw_u * 3;
            let mut rgb = vec![0u8; dst_row * th_u];
            let strip_row = |src: &[u8], line: &mut [u8], out: &mut [u8]| {
                // Copy one row out of potentially write-combining GPU mapped memory in a
                // single contiguous memcpy into an L1-sized scratch line before stripping alpha.
                line.copy_from_slice(src);
                for (d, s) in out
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(line.as_chunks::<4>().0)
                {
                    d[0] = s[0];
                    d[1] = s[1];
                    d[2] = s[2];
                }
            };
            // Only dispatch to Rayon for large (1 MP+) full-frame readbacks like loupe
            // samples; small thumbnails (~640×427) copy in <0.1 ms single-threaded and
            // avoid global Rayon threadpool wake/contention latency.
            // Borrow `&[u8]` explicitly so the slice is `Sync` on wasm32 WebGPU where
            // `wgpu::BufferView` itself is `!Sync`.
            let raw: &[u8] = &bytes;
            if tw_u * th_u >= 1_024 * 1024 {
                use rayon::prelude::*;
                rgb.par_chunks_exact_mut(dst_row).enumerate().for_each_init(
                    || vec![0u8; tw_u * 4],
                    |line, (y, out)| {
                        let src = &raw[y * row_u..y * row_u + tw_u * 4];
                        strip_row(src, line, out);
                    },
                );
            } else {
                let mut line = vec![0u8; tw_u * 4];
                for (y, out) in rgb.chunks_exact_mut(dst_row).enumerate() {
                    let src = &raw[y * row_u..y * row_u + tw_u * 4];
                    strip_row(src, &mut line, out);
                }
            }
            Ok((*tw, *th, rgb))
        };
        let small = thumbnail.as_ref().map(rgb).transpose();
        let scoped = scope.as_ref().map(rgb).transpose();
        let shown = samples.as_ref().map(rgb).transpose();
        let frame_pixels = shown_pixels.as_ref().map(frame_rgba).transpose();
        unmap(presenter);
        if fault_word != 0 {
            self.filters
                .as_mut()
                .expect("filter runner initialized")
                .check_fault_word(fault_word, &filter_sub, filter_in.filters)?;
        }
        let (histogram, small, scoped, shown, frame_pixels) =
            (histogram?, small?, scoped?, shown?, frame_pixels?);
        cancel.check("Render superseded")?;
        Ok(Frame {
            #[cfg(test)]
            width: cw,
            #[cfg(test)]
            height: ch,
            texture: photo,
            navigator,
            histogram,
            thumbnail: small,
            scope: scoped,
            samples: shown,
            pixels: frame_pixels,
        })
    }
    /// Develops `input` in ProPhoto, applies sharpening and spatial effects on the GPU,
    /// and reads back only the 3 KB Melissa RGB histogram (no texture or pixel readback).
    pub(crate) fn judge_histogram(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Box<Histogram>> {
        self.check_develop(input, params, cancel)?;
        let (width, height) = input.size();
        let [x, y, w, h] = finish.crop;
        ensure!(
            w > 0 && h > 0 && x + w <= width && y + h <= height,
            "Invalid preview crop"
        );
        ensure!(
            finish.full[0] > 0 && finish.full[1] > 0,
            "Invalid full preview size"
        );
        ensure!(
            self.fits_judge(width, height, finish.crop),
            "Preview exceeds GPU compute dispatch limits"
        );
        ensure!(
            self.fits_filters(
                width,
                height,
                filter_in.filters,
                finish.scale,
                filter_in.weights.map_or(0, MaskWeights::groups),
            ),
            "Extension filters exceed GPU limits"
        );
        self.scoped(|gpu| {
            gpu.judge_histogram_inner(input, params, recipe, finish, filter_in, cancel)
        })
    }
    fn judge_histogram_inner(
        &mut self,
        input: Input,
        params: &PixelParams,
        recipe: &Recipe,
        finish: &Finish,
        filter_in: FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Box<Histogram>> {
        let device = self.device.clone();
        let mut encoder = device.create_command_encoder(&Default::default());
        let (width, height) = input.size();
        let n = width as u64 * height as u64;
        let run_display = filter_in.filters.has_display();
        let run_finish = filter_in.filters.has_finish();
        let mut filter_sub = FilterSubmission::default();
        if run_display || run_finish {
            self.filters
                .get_or_insert_with(|| GpuFilterRunner::new(&device))
                .clear_fault(&mut encoder);
        }
        let (pixels, positions) = if run_display {
            let (raw_pixels, positions) =
                self.record_develop_linear_rec2020(input, params, &mut encoder);
            self.filters
                .get_or_insert_with(|| GpuFilterRunner::new(&device))
                .record_stage(
                    &device,
                    &self.queue,
                    &mut encoder,
                    filter_in.filters,
                    filter_in.weights,
                    &raw_pixels,
                    &raw_pixels,
                    None,
                    &StageRun {
                        stage: FilterStage::Display,
                        width,
                        height,
                        origin: finish.origin,
                        full_size: finish.full,
                        photo_size: filter_in.photo_size,
                        render_scale: finish.scale,
                        is_hdr: false,
                        in_mode: ColorBridgeMode::LinearRec2020,
                        in_offset: 0,
                        out_mode: ColorBridgeMode::ProPhoto,
                        out_offset: 0,
                        write_dual_judged: false,
                    },
                    &mut filter_sub,
                )?;
            (raw_pixels, positions)
        } else {
            self.record_develop_in(
                input,
                params,
                crate::color::OutputSpace::ProPhoto,
                None,
                &mut encoder,
            )
        };
        let presenter = self
            .presenter
            .get_or_insert_with(|| Presenter::new(&device));
        let sharpen = recipe.sharpening != 0.;
        let scratch_bytes = if sharpen { n * 4 } else { 4 };
        if presenter
            .scratch
            .as_ref()
            .is_none_or(|b| b.size() < scratch_bytes)
        {
            presenter.scratch = None;
            presenter.scratch = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Sharpening blur"),
                size: scratch_bytes,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }));
        }
        let sharpener = crate::develop::sharpening::Sharpener::new(recipe);
        let (radius, weights) = if sharpen {
            quality::gaussian(finish.sigma)
        } else {
            (0, vec![1.])
        };
        let weights = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Sharpening weights"),
            contents: bytemuck::cast_slice(&weights),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let e = &recipe.effects;
        let effects = e.grain != 0. || PostCropVignette::is_paint_overlay_active(e);
        let [cx, cy, cw, ch] = finish.crop;
        let vignette = PostCropVignette::paint_overlay(e, finish.full);
        let grain = GrainField::new(e, finish.full[0].max(finish.full[1]) as f32 / finish.scale);
        let values = PresentParams {
            width,
            height,
            crop_x: cx,
            crop_y: cy,
            crop_w: cw,
            crop_h: ch,
            radius: radius as u32,
            sharpen: if sharpen && !run_finish {
                2
            } else {
                sharpen as u32
            },
            amount: recipe.sharpening * sharpener.gain,
            threshold: sharpener.threshold,
            origin_x: finish.origin[0],
            origin_y: finish.origin[1],
            full_w: finish.full[0],
            full_h: finish.full[1],
            scale: finish.scale,
            grain: grain.amount,
            grain_cell: grain.cell,
            grain_coarse: grain.coarse,
            grain_seed: grain.seed,
            vignette: vignette.map_or(0., |v| v.amount),
            vignette_style: vignette.map_or(0, |v| v.style.code() as u32),
            vignette_highlights: vignette.map_or(0., |v| v.highlights),
            vignette_scale_x: vignette.map_or(1., |v| v.scale[0]),
            vignette_scale_y: vignette.map_or(1., |v| v.scale[1]),
            vignette_power: vignette.map_or(2., |v| v.power),
            vignette_midpoint: vignette.map_or(0., |v| v.midpoint),
            vignette_feather: vignette.map_or(1., |v| v.feather),
            effects: effects as u32,
            count: 1,
            halo: sharpener.halo,
            dark: sharpener.dark,
            grain_fine: grain.fine,
            output_space: super::develop::Variant::output_space_code(
                crate::color::OutputSpace::ProPhoto,
            ),
            high_cutoff: ClipSide::Highlights.romm_cutoff(),
            low_cutoff: ClipSide::Shadows.romm_cutoff(),
            ..Default::default()
        };
        let scratch = presenter.scratch.clone().unwrap();
        let histogram_buf = presenter.histogram.clone();
        let [stand_in_shown, stand_in_plain] = presenter.stand_in.clone();
        let [blur, sharpening, _present, judge_only, spatial_only] = presenter.pipelines.clone();
        let layout = presenter.layout.clone();
        let no_lut = presenter.no_lut.clone();
        let reduce_sampler = presenter.reduce_sampler.clone();
        let make_judge_group = |apply_effects: bool| {
            let mut v = values;
            v.effects = apply_effects as u32;
            let u = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Judge parameters"),
                contents: bytemuck::bytes_of(&v),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let entries = [
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: pixels.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: scratch.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: weights.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: u.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&no_lut),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: histogram_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&stand_in_shown),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&stand_in_plain),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::Sampler(&reduce_sampler),
                },
            ];
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Judge bindings"),
                layout: &layout,
                entries: &entries,
            })
        };
        let group = make_judge_group(effects);
        encoder.clear_buffer(&presenter.histogram, 0, None);
        if sharpen || (run_finish && effects) {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Judge pre-finish"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &group, &[]);
            if sharpen {
                pass.set_pipeline(&blur);
                pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
                if run_finish {
                    pass.set_pipeline(&sharpening);
                    pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
                }
            }
            if run_finish && effects {
                pass.set_pipeline(&spatial_only);
                pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            }
        }
        let final_group = if run_finish {
            self.filters
                .get_or_insert_with(|| GpuFilterRunner::new(&device))
                .record_stage(
                    &device,
                    &self.queue,
                    &mut encoder,
                    filter_in.filters,
                    filter_in.weights,
                    &pixels,
                    &pixels,
                    None,
                    &StageRun {
                        stage: FilterStage::Finish,
                        width,
                        height,
                        origin: finish.origin,
                        full_size: finish.full,
                        photo_size: filter_in.photo_size,
                        render_scale: finish.scale,
                        is_hdr: false,
                        in_mode: ColorBridgeMode::ProPhoto,
                        in_offset: 0,
                        out_mode: ColorBridgeMode::ProPhoto,
                        out_offset: 0,
                        write_dual_judged: false,
                    },
                    &mut filter_sub,
                )?;
            make_judge_group(false)
        } else {
            group
        };
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Judge"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &final_group, &[]);
            pass.set_pipeline(&judge_only);
            pass.dispatch_workgroups(cw.div_ceil(4).div_ceil(16), ch.div_ceil(4).div_ceil(16), 1);
        }
        let presenter = self.presenter.as_mut().expect("presenter initialized");
        encoder.copy_buffer_to_buffer(
            &presenter.histogram,
            0,
            &presenter.histogram_staging,
            0,
            HISTOGRAM_WORDS * 4,
        );
        let fault_staging = (!filter_sub.is_empty()).then(|| {
            let runner = self.filters.as_ref().expect("filter runner initialized");
            runner.copy_fault_to_staging(&mut encoder, 0);
            runner.fault_staging(0).clone()
        });
        cancel.check("Render superseded")?;
        let submission = super::submit_on(&self.queue, encoder, self.shared_with_surface);
        super::develop::submitted(&mut self.kept);
        let (tx, rx) = mpsc::channel();
        {
            let tx = tx.clone();
            presenter
                .histogram_staging
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(result);
                });
        }
        if let Some(ref fbuf) = fault_staging {
            let tx = tx.clone();
            fbuf.slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(result);
                });
        }
        drop(tx);
        let poll = super::wait_on(&device, submission, self.shared_with_surface);
        let mapped: Result<()> = poll.map_err(anyhow::Error::from).and_then(|_| {
            for _ in 0..1 + fault_staging.is_some() as usize {
                rx.recv_timeout(Duration::from_secs(1))
                    .context("GPU histogram readback timed out")??;
            }
            Ok(())
        });
        if let Err(error) = mapped {
            presenter.histogram_staging.unmap();
            if let Some(ref fbuf) = fault_staging {
                fbuf.unmap();
            }
            return Err(error);
        }
        let fault_word = if let Some(ref fbuf) = fault_staging {
            let view = fbuf.slice(..4).get_mapped_range()?;
            u32::from_le_bytes(view[..4].try_into().expect("4-byte fault word"))
        } else {
            0
        };
        let histogram = (|| -> Result<Box<Histogram>> {
            let mut histogram = Box::new(Histogram::EMPTY);
            let counts = presenter.histogram_staging.slice(..).get_mapped_range()?;
            let counts = bytemuck::cast_slice::<u8, u32>(&counts);
            for (c, channel) in counts[..768].as_chunks::<256>().0.iter().enumerate() {
                histogram.bins[c].copy_from_slice(channel);
            }
            histogram
                .clipped
                .highlights
                .copy_from_slice(&counts[768..771]);
            histogram.clipped.shadows.copy_from_slice(&counts[771..774]);
            Ok(histogram)
        })();
        presenter.histogram_staging.unmap();
        if let Some(ref fbuf) = fault_staging {
            fbuf.unmap();
        }
        if fault_word != 0 {
            self.filters
                .as_mut()
                .expect("filter runner initialized")
                .check_fault_word(fault_word, &filter_sub, filter_in.filters)?;
        }
        let histogram = histogram?;
        cancel.check("Render superseded")?;
        Ok(histogram)
    }
}
/// The largest channel value the clipping warning counts as crushed, as
/// [`crate::rendered::hdr_clipping_mark`] judges it in Melissa RGB: found on the
/// bits, so a channel at or below it is crushed there exactly when it is here.
fn crushed_at() -> f32 {
    use crate::rendered::ClipSide;
    let crushed =
        |bits: u32| ClipSide::Shadows.clips(crate::color::srgb_encode(f32::from_bits(bits)));
    // Non-negative floats order as their bits; 0 is crushed, 1 is not.
    let (mut lo, mut hi) = (0u32, 1f32.to_bits());
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if crushed(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    f32::from_bits(lo)
}
/// The RGBA rows of a [`readback`] of an 8-bit texture, mapped: width, height and
/// bytes.
fn frame_rgba(
    (tw, th, row, buffer): &(u32, u32, u32, wgpu::Buffer),
) -> Result<(u32, u32, Vec<u8>)> {
    let bytes = buffer.slice(..).get_mapped_range()?;
    let width = *tw as usize * 4;
    // Rows are padded to wgpu's copy alignment; whole rows copy at once.
    let mut rgba = Vec::with_capacity(width * *th as usize);
    for r in bytes.chunks_exact(*row as usize) {
        rgba.extend_from_slice(&r[..width]);
    }
    Ok((*tw, *th, rgba))
}
/// Records a copy of `texture` into a cached mappable buffer (reallocated only when
/// `slot` is smaller than needed): width, height, padded row bytes and the buffer.
fn readback_cached(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    slot: &mut Option<wgpu::Buffer>,
    label: &str,
) -> (u32, u32, u32, wgpu::Buffer) {
    let row = (texture.width() * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let size = row as u64 * texture.height() as u64;
    if slot.as_ref().is_none_or(|b| b.size() < size) {
        *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        }));
    }
    let buffer = slot.as_ref().unwrap().clone();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    (texture.width(), texture.height(), row, buffer)
}
/// Records a copy of `texture` into a mappable buffer: width, height, padded row
/// bytes and the buffer.
fn readback(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    label: &str,
) -> (u32, u32, u32, wgpu::Buffer) {
    let row = (texture.width() * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: row as u64 * texture.height() as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    (texture.width(), texture.height(), row, buffer)
}

/// Extra GPU memory cap for single-pass dual output (`+12 B/px` in `judged` and
/// `+4 B/px` in `scratch`, totaling `+16 B/px`). 256 MiB covers up to ~16.7 MP
/// (Retina/5K Fit and 100% regions with clipping warnings) while keeping huge
/// unresized frames on the two-pass path.
const MAX_DUAL_EXTRA_BYTES: u64 = 256 * 1024 * 1024;
fn dual_output_allowed(n: u64, limits: &wgpu::Limits) -> bool {
    n.checked_mul(16)
        .is_some_and(|extra| extra <= MAX_DUAL_EXTRA_BYTES)
        && n.checked_mul(24).is_some_and(|bytes| {
            bytes <= limits.max_storage_buffer_binding_size && bytes <= limits.max_buffer_size
        })
}

#[cfg(test)]
mod monitor_tests {
    use super::*;

    #[test]
    fn the_monitor_lut_samples_the_transform_it_is_given() -> Result<()> {
        let n = LUT_SIZE as usize;
        let identity = MonitorLut::sample(|_| Ok(()))?;
        assert_eq!(identity.size, LUT_SIZE);
        assert_eq!(identity.rgba.len(), n * n * n * 4);
        // Red runs slowest, blue fastest, on every fifth 8-bit value.
        assert_eq!(identity.rgba[..8], [0, 0, 0, 255, 0, 0, 5, 255]);
        assert_eq!(identity.rgba[identity.rgba.len() - 4..], [255; 4]);
        let inverted = MonitorLut::sample(|rgb| {
            rgb.iter_mut().for_each(|v| *v = 255 - *v);
            Ok(())
        })?;
        assert_eq!(inverted.rgba[..4], [255; 4]);
        assert!(MonitorLut::sample(|_| anyhow::bail!("no profile")).is_err());
        Ok(())
    }

    #[test]
    fn target_pool_reuses_unleased_slots_and_bumps_generation() {
        let mut pool: TargetPool<u32> = TargetPool::default();
        let next_backing = std::cell::Cell::new(0u32);
        let alloc = || {
            let n = next_backing.get() + 1;
            next_backing.set(n);
            n
        };

        let (slot1, gen1) = pool.acquire(
            Kind::Photo(Slot::Whole),
            [100, 80],
            wgpu::TextureFormat::Rgba8Unorm,
            alloc,
        );
        let id1 = slot1.id;
        assert_eq!(slot1.texture, 1);
        assert_eq!(slot1.generation.load(Ordering::Acquire), gen1);
        assert_eq!(Arc::strong_count(&slot1), 2);

        // Drop the external lease: strong_count returns to 1 (pool-only).
        let weak1 = Arc::downgrade(&slot1);
        drop(slot1);
        assert_eq!(weak1.strong_count(), 1);

        // Re-acquiring the same kind & size reuses the exact slot and bumps generation.
        let (slot2, gen2) = pool.acquire(
            Kind::Photo(Slot::Whole),
            [100, 80],
            wgpu::TextureFormat::Rgba8Unorm,
            alloc,
        );
        assert_eq!(slot2.id, id1);
        assert_eq!(slot2.texture, 1);
        assert_eq!(next_backing.get(), 1, "no new backing texture allocated");
        assert!(gen2 > gen1);
        assert_eq!(slot2.generation.load(Ordering::Acquire), gen2);
    }

    #[test]
    fn target_pool_never_overwrites_a_leased_slot_and_reclaims_on_drop() {
        let mut pool: TargetPool<u32> = TargetPool::default();
        let next_backing = std::cell::Cell::new(0u32);
        let alloc = || {
            let n = next_backing.get() + 1;
            next_backing.set(n);
            n
        };

        // Acquire first slot and keep its lease alive (simulating viewport display).
        let (leased_a, gen_a) = pool.acquire(
            Kind::Photo(Slot::Region),
            [64, 64],
            wgpu::TextureFormat::Rgba8Unorm,
            alloc,
        );
        // Second acquire of the same kind & size MUST allocate a fresh slot.
        let (leased_b, gen_b) = pool.acquire(
            Kind::Photo(Slot::Region),
            [64, 64],
            wgpu::TextureFormat::Rgba8Unorm,
            alloc,
        );
        assert_ne!(leased_a.id, leased_b.id);
        assert_eq!(next_backing.get(), 2);
        // The first lease's generation must remain completely untouched.
        assert_eq!(leased_a.generation.load(Ordering::Acquire), gen_a);
        assert!(gen_b > gen_a);

        // Dropping the first lease allows the third acquire to reuse slot A
        // while slot B remains pinned and intact.
        let id_a = leased_a.id;
        drop(leased_a);
        let (leased_c, gen_c) = pool.acquire(
            Kind::Photo(Slot::Region),
            [64, 64],
            wgpu::TextureFormat::Rgba8Unorm,
            alloc,
        );
        assert_eq!(leased_c.id, id_a, "reclaimed slot A after lease dropped");
        assert_eq!(
            next_backing.get(),
            2,
            "ping-pong reuse without allocating a third"
        );
        assert!(gen_c > gen_b);
        assert_eq!(
            leased_b.generation.load(Ordering::Acquire),
            gen_b,
            "slot B stayed intact while leased"
        );
    }

    #[test]
    fn target_pool_evicts_excess_unleased_slots_after_resize_and_keeps_leased_alive() {
        let mut pool: TargetPool<u32> = TargetPool::default();
        let mut next_backing = 0u32;
        let mut alloc = || {
            next_backing += 1;
            next_backing
        };

        let (s1, _) = pool.acquire(
            Kind::Photo(Slot::Whole),
            [100, 100],
            wgpu::TextureFormat::Rgba8Unorm,
            &mut alloc,
        );
        let w1 = Arc::downgrade(&s1);
        let (s2, _) = pool.acquire(
            Kind::Photo(Slot::Whole),
            [200, 200],
            wgpu::TextureFormat::Rgba8Unorm,
            &mut alloc,
        );
        let w2 = Arc::downgrade(&s2);
        let (s3, _) = pool.acquire(
            Kind::Photo(Slot::Whole),
            [300, 300],
            wgpu::TextureFormat::Rgba8Unorm,
            &mut alloc,
        );
        let w3 = Arc::downgrade(&s3);
        // All three are leased: none may be evicted.
        assert_eq!(pool.targets.len(), 3);

        // Drop s1 and s2, then allocate s4 (TARGETS = 2 keeps s4 and s2; s1 is evicted).
        drop(s1);
        drop(s2);
        let (s4, _) = pool.acquire(
            Kind::Photo(Slot::Whole),
            [400, 400],
            wgpu::TextureFormat::Rgba8Unorm,
            &mut alloc,
        );
        assert_eq!(
            w1.strong_count(),
            0,
            "oldest unleased slot evicted and dropped"
        );
        assert!(
            w2.strong_count() > 0,
            "recent unleased slot kept within TARGETS"
        );
        assert!(w3.strong_count() > 0, "leased slot s3 still pinned");
        assert!(Arc::strong_count(&s4) == 2);

        // Drop s3 (which is still in pool): next acquire of another size evicts it
        // once unleased slots exceed TARGETS.
        drop(s3);
        drop(s4);
        let (_s5, _) = pool.acquire(
            Kind::Photo(Slot::Whole),
            [500, 500],
            wgpu::TextureFormat::Rgba8Unorm,
            &mut alloc,
        );
        assert_eq!(w2.strong_count(), 0);
        assert_eq!(w3.strong_count(), 0);
    }

    #[test]
    fn dual_output_budget_caps_huge_frames() {
        let generous = wgpu::Limits {
            max_storage_buffer_binding_size: u64::MAX,
            max_buffer_size: u64::MAX,
            ..wgpu::Limits::default()
        };
        // Fit 1402 (~1.3 MP), Fit 2560 (~4.4 MP), and 4K Fit (~8.3 MP) stay single-pass.
        assert!(dual_output_allowed(1402 * 935, &generous));
        assert!(dual_output_allowed(2560 * 1707, &generous));
        assert!(dual_output_allowed(3840 * 2160, &generous));
        // A 20 MP unresized preview exceeds the 128 MiB extra working-set cap.
        assert!(!dual_output_allowed(5472 * 3648, &generous));
        assert!(!dual_output_allowed(u64::MAX / 16, &generous));
        // Tight device binding limits still win below the memory cap.
        let tight = wgpu::Limits {
            max_storage_buffer_binding_size: 16 * 1024 * 1024,
            max_buffer_size: 16 * 1024 * 1024,
            ..wgpu::Limits::default()
        };
        assert!(!dual_output_allowed(1402 * 935, &tight));
    }
}
