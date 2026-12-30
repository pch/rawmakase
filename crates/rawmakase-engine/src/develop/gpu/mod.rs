//! Optional compute backends for previews and SDR exports: the per-pixel develop
//! stage, sharpening, Lanczos resizing, display finishing, and banded export finishing.
//!
//! For previews on the desktop, [`Processor`] shares the UI's wgpu device so a preview
//! is finished straight into a texture the viewport draws (`present.rs`). Headless
//! callers (tests, benchmarks) create their own device. Buffers are bounded and reused
//! for equal dimensions; callers retain CPU pixels for fallback.
//!
//! For exports, [`ExportBackend`] (`export.rs`) owns a dedicated headless compute device
//! decoupled from eframe's UI device and [`SURFACE`], executing horizontal bands with
//! exact halo overlap, `OutputSpace` encoding, and deterministic two-tier fallback to the
//! CPU reference ([`crate::develop::render_export`]). The CPU stages remain the
//! authoritative reference (`docs/architecture.md`).
//!
//! # Backends and devices
//!
//! Portable WGSL compute through wgpu: Metal on Apple's systems, Vulkan on supported
//! Linux drivers, including NVIDIA and AMD, and DirectX 12 on Windows, each compiled
//! in by the engine's feature of its name (`metal`, `vulkan`, `dx12`), none by
//! default; a build without one renders on the CPU. How a device is opened is given
//! as [`Options`], never read from the environment. The desktop builds its options
//! once at startup from wgpu's variables (`WGPU_BACKEND` and the rest) and its own
//! choice on Windows ([`windows_choice`]): Windows leaves Vulkan out while a DirectX
//! 12 device can be created, because an Intel Vulkan driver crashed the app at launch
//! where DirectX 12 worked (#623); if that device fails, it tries Vulkan and then
//! OpenGL before opening the window (#768). The UI and standalone processors share
//! those options, the DirectX 12 shader compiler among them: only a `dxcompiler.dll`
//! loaded by absolute path from a folder the caller names ([`dx12_compiler_in`]),
//! with Windows' built-in FXC when the DLL is absent or fails to start a DirectX 12
//! device (#1254). The desktop creates the UI's device with the storage limits
//! previews need ([`required_limits`]) and a high-performance adapter. On Linux the
//! window's adapter is the first GPU the system lists instead: the display's GPU, or
//! the discrete one under `prime-run` or `DRI_PRIME=1`, because a render-offload GPU
//! can claim it presents to the window and then fail to configure it. OpenGL and
//! software adapters are not used for compute. Every GPU call runs inside its own
//! validation, internal and out-of-memory error scopes, so a failure disables the
//! preview GPU without reaching the UI. Only ordinary 32-bit storage buffers,
//! Rgba8Unorm storage textures and compute workgroups are used, without vendor
//! extensions. Hardware validated so far: Apple M1 Pro.
//!
//! # What runs here
//!
//! The per-pixel color and tone stage (`develop.wgsl`, fed by
//! `pipeline/pixel_params.rs`) runs on the stage cache's samples for every recipe
//! resolved with a camera profile; unresolved recipes use the CPU stage. Each pass is
//! compiled for the features its parameters use (`develop::Variant`); the
//! Shadows/Highlights map's grids stay on the device per map base, and each sample
//! set's camera color per the recipe fields it reads (`develop::Kept`), written once
//! a second render with the same settings asks for it and read after its pass is
//! submitted.
//!
//! An edit with HDR on has its master's preview rendered too, by the develop pass's
//! HDR variant and `present_hdr.wgsl`, into a half-float texture of the view's own
//! (`Processor::present_hdr`; docs/hdr.md#gpu-preview), with the clipping warning and
//! Visualize HDR drawn into it where asked, reading back nothing because the
//! histogram and reduced copies are the SDR rendition's. For an HDR threshold view,
//! `Processor::present_hdr_view` judges the sharpened, limited linear ProPhoto master
//! on the GPU (`view = 1 | 2`) and presents it into the viewport's 8-bit texture with
//! no readback, while `Processor::master_hdr` (`master = 1`) reads the master back
//! when rendered without a display.
//!
//! When the GPU renders a preview, the developed pixels stay on the device and
//! `present.wgsl` finishes them into a texture that egui draws directly (registered
//! as a native texture by the render worker): sharpening, vignettes and grain, the
//! clipping overlay, the monitor profile (a 52³ lattice sampled from
//! `color_management` once per profile, interpolated trilinearly) and 8-bit encoding,
//! in the CPU reference's order. The histogram is counted in the same pass and the
//! minimap's copy is reduced on the GPU; only the histogram (3 KB) and, for catalog
//! photos, a 640-pixel Library thumbnail are read back. Nothing is converted or
//! uploaded on the UI thread. Recipes the port does not cover, and machines without a
//! usable adapter, render on the CPU, and the worker then prepares the display bytes,
//! histogram and reduced copies before the UI uploads the texture. Full-resolution
//! regions keep the sharpening halo before cropping. Lanczos3 resizing of full
//! renders stays on the GPU for readback callers. The status line says `GPU` for
//! presented frames, `GPU finish` when only finishing used the GPU, and `CPU`
//! otherwise.
//!
//! For the same recipes, the stages before the per-pixel stage also run on the
//! device when the photo fits its buffer limits (`resident.rs`, `pyramid.rs`): the
//! photo or pyramid level is kept there (keyed weakly by [`super::stage_cache::ImageKey`]
//! so caches never keep a dropped decode alive), and regions are sampled there through
//! geometry and lens correction. Color and luminance noise reduction run on the full
//! camera image before retouching and before the preview pyramid is built
//! (`develop::recipe::Denoise` captures their settings and execution together), using
//! the shared GPU Laplacian pyramid runner (`pyramid.rs`) when the photo fits device
//! limits and falling back to the CPU reference otherwise. When no CPU-only stage needs
//! full-resolution denoised pixels (no retouching, Texture, Auto Mask, range masks,
//! per-mask detail/finish, or unsupported recipe), the noise-reduced result stays in
//! its device buffer (`GpuDenoised`) without being read back to the CPU: Fit pyramid
//! levels (`halve_rgb`) and the `MAP_EDGE` measurement copy (`box_reduce`) are built
//! straight from that device buffer, and 100% resident sampling binds it directly. If a
//! later render needs CPU pixels, the processor reads the existing device buffer back
//! in bounded 12 MiB slices and re-keys it under the new CPU image without uploading it
//! again. Measured Texture computes its [`crate::develop::texture::TextureDetail`]
//! through the same shared GPU pyramid runner (reusing the resident GPU photo buffer
//! when uploaded), cached in the stage cache across slider drags. The
//! Shadows/Highlights map (with Clarity's gain) is built on the CPU from the photo's
//! measurement copy, and the scene tone stage reads it in `develop.wgsl`. A mask's
//! Clarity or Texture renders the whole preview on the CPU (while still sharing
//! GPU-computed Texture detail when available). A failure in these stages turns off
//! only this path for the session.
//!
//! # Textures, buffers and failure
//!
//! Presented textures are kept per view (the whole photo, or a 100% region) and
//! size, two of each, so a slider moving alternates between the reduced preview's and
//! the full render's textures without allocating. Each texture carries a generation
//! that changes whenever it is written; the worker reuses a finished frame when
//! switching views only while its texture still holds it.
//!
//! Buffers are reused by dimensions, limited by the adapter and a 1 GiB aggregate
//! buffer budget. Whole photos and transparency masks are uploaded in bounded 12 MiB
//! slices (`create_buffer` + `queue.write_buffer`, waiting between slices) rather than
//! `create_buffer_init`, so uploading a large photo does not allocate a photo-sized
//! staging buffer. Whenever a photo's device buffers are dropped or [`Processor`] is
//! dropped, the processor briefly polls the device in short slices (matching [`wait_on`]
//! so a shared UI device stays responsive) and—unless a window surface
//! reconfiguration is active—submits an empty batch inside error scopes so pending
//! staging writes flush, completed backend command buffers drop, and wgpu deferred
//! destructions release GPU memory promptly without an unbounded wait. No compatible
//! adapter, oversized buffers, allocation or validation errors and readback failures
//! fall back to the CPU. After a GPU failure the preview renderer releases the backend
//! and does not retry it for every edit; restarting creates a new backend. GPU work
//! already submitted cannot be interrupted: obsolete results are discarded before they
//! are published.
use crate::model::recipe::Recipe;
use crate::rendered::Rendered;
use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use std::{
    sync::{PoisonError, RwLock, RwLockWriteGuard, mpsc},
    time::Duration,
};
use wgpu::util::DeviceExt;
mod develop;
pub mod export;
pub(crate) mod filters;
mod local_laplacian;
mod present;
mod pyramid;
mod resident;
pub(crate) mod sampling;
mod uniforms;
#[cfg(feature = "webgpu")]
pub mod webgpu;
mod weights;
pub(crate) use develop::Input;
pub use export::{
    EXPORT_GPU_ENV, ExportBackend, ExportBackendPolicy, ExportBackendStatus, ExportFallbackKind,
};
pub(crate) use filters::GpuFilterFault;
pub use present::{Display, Frame, HdrFrame, MonitorLut, Slot, TextureLease, WeakTextureId};
pub(crate) use present::{FilterInput, Finish, READ_BACK};
pub(crate) use resident::ResidentPhoto;

/// Held by shared-surface previews while they submit work, and exclusively while
/// the window's surface is reconfigured for a new size.
static SURFACE: RwLock<()> = RwLock::new(());

/// Keeps shared-device previews from submitting work to the shared device until
/// dropped.
///
/// Before configuring a surface, wgpu waits for the GPU to go idle and fails
/// ("Failed to wait for GPU to come idle") when another thread submits during
/// that wait. The surface then keeps its old size while egui draws the frame
/// for the new one, which wgpu rejects. Resizing a tiled window on macOS while
/// Develop rendered did exactly that, and crashed. Dedicated-device processors
/// (`Processor::new`, `shared_with_surface = false`) do not share the window's
/// surface and bypass this lock completely.
pub fn reconfiguring_surface() -> RwLockWriteGuard<'static, ()> {
    SURFACE.write().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `submit` unless the window's surface is being reconfigured, in which
/// case it waits for that to finish first.
fn submitting<T>(submit: impl FnOnce() -> T) -> T {
    let _surface = SURFACE.read().unwrap_or_else(PoisonError::into_inner);
    submit()
}

/// Runs `submit` directly on a dedicated device, or under a shared read lock on
/// [`SURFACE`] when sharing a device with a live window surface.
fn maybe_submitting<T>(shared_with_surface: bool, submit: impl FnOnce() -> T) -> T {
    if shared_with_surface {
        submitting(submit)
    } else {
        submit()
    }
}

pub(super) fn submit_on(
    queue: &wgpu::Queue,
    encoder: wgpu::CommandEncoder,
    shared_with_surface: bool,
) -> wgpu::SubmissionIndex {
    let commands = encoder.finish();
    maybe_submitting(shared_with_surface, || queue.submit([commands]))
}

/// Waits up to ten seconds for `submission` to finish on the GPU.
///
/// When `shared_with_surface` is `true`, wgpu holds the device's resource lock
/// through a whole `PollType::Wait`, and the UI thread needs that lock
/// exclusively to acquire and present each window frame. Waiting in 2 ms slices
/// lets the UI's frames through in between. Dedicated compute devices
/// (`shared_with_surface = false`) wait in a single direct poll with zero
/// slicing overhead.
pub(super) fn wait_on(
    device: &wgpu::Device,
    submission: wgpu::SubmissionIndex,
    shared_with_surface: bool,
) -> Result<(), wgpu::PollError> {
    const TIMEOUT: Duration = Duration::from_secs(10);
    if !shared_with_surface {
        return device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(TIMEOUT),
            })
            .map(drop);
    }
    const SLICE: Duration = Duration::from_millis(2);
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        match device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission.clone()),
            timeout: Some(SLICE),
        }) {
            Err(wgpu::PollError::Timeout) if std::time::Instant::now() < deadline => {}
            result => return result.map(drop),
        }
    }
}

fn wait_cancellable_on(
    device: &wgpu::Device,
    submission: wgpu::SubmissionIndex,
    cancel: Cancel<'_>,
    shared_with_surface: bool,
) -> Result<()> {
    const TIMEOUT: Duration = Duration::from_secs(10);
    cancel.check("Render superseded")?;
    if !shared_with_surface {
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(TIMEOUT),
        })?;
        cancel.check("Render superseded")?;
        return Ok(());
    }
    const SLICE: Duration = Duration::from_millis(2);
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        cancel.check("Render superseded")?;
        match device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission.clone()),
            timeout: Some(SLICE),
        }) {
            Ok(_) => return Ok(()),
            Err(wgpu::PollError::Timeout) if std::time::Instant::now() < deadline => {}
            Err(err) => return Err(err.into()),
        }
    }
}

struct ProcessorHost<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    shared_with_surface: bool,
}

impl pyramid::PyramidHost for ProcessorHost<'_> {
    type Error = anyhow::Error;

    fn device(&self) -> &wgpu::Device {
        self.device
    }

    fn submit(&self, encoder: wgpu::CommandEncoder) -> wgpu::SubmissionIndex {
        submit_on(self.queue, encoder, self.shared_with_surface)
    }

    fn wait(&self, submission: wgpu::SubmissionIndex, cancel: Cancel<'_>) -> Result<()> {
        wait_cancellable_on(self.device, submission, cancel, self.shared_with_surface)
    }

    fn cancelled(&self) -> anyhow::Error {
        anyhow::anyhow!("Render superseded")
    }

    fn readback_error(&self, message: String) -> anyhow::Error {
        anyhow::anyhow!("{message}")
    }

    fn exceeds_limits(&self, message: String) -> anyhow::Error {
        anyhow::anyhow!("{message}")
    }
}

/// Full-resolution noise-reduced photo kept solely on the GPU so Fit, 100%,
/// measurement copies and Fit↔100% switches avoid holding a duplicate 12 B/px CPU copy.
pub(super) struct GpuDenoised {
    /// Highlight-recovered source image, held weakly so dropping the caller's `Image`
    /// frees the decode immediately.
    pub(super) source: super::stage_cache::Same<crate::camera_data::CameraImage>,
    denoise: super::recipe::Denoise,
    width: u32,
    height: u32,
    /// Identity token keying `Resident`, `Pyramid`, `StageCache::measured`, and sample
    /// caches. Dropped with this entry so caches invalidate automatically when replaced.
    tag: std::sync::Arc<super::stage_cache::GpuImageTag>,
    /// Full-resolution denoised camera RGB (`STORAGE | COPY_SRC | COPY_DST`).
    buffer: wgpu::Buffer,
}

pub struct Processor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::ComputePipeline; 4],
    buffers: Option<Buffers>,
    /// Per-pixel develop stage, created on first use.
    developer: Option<develop::Developer>,
    /// Display finishing, created on first use.
    presenter: Option<present::Presenter>,
    /// The photo and its local-tone and sampling stages on the device.
    resident: Option<resident::Resident>,
    /// Full-resolution GPU noise-reduced copy kept on the device without a CPU duplicate.
    denoised: Option<GpuDenoised>,
    /// Shared GPU Laplacian pyramid pipelines, created on first use.
    pyramid: Option<pyramid::GpuPyramid>,
    /// Multi-pass GPU extension filter runner, created on first use.
    filters: Option<filters::GpuFilterRunner>,
    /// Session-disabled filter digests preserved if `self.filters` is torn down
    /// by [`Self::clear_device_caches`].
    disabled_filter_digests: std::collections::HashSet<[u8; 32]>,
    /// GPU batched local Laplacian filter for `MapBase`, created on first use.
    local_laplacian: Option<local_laplacian::LocalLaplacian>,
    /// The develop pass's camera color kept for its samples (see `develop::Kept`), most
    /// recently used first.
    kept: Vec<develop::Kept>,
    name: String,
    /// Whether this processor shares a `wgpu::Device` with a live window surface
    /// (true for [`Self::with_device`], false for [`Self::new`]). Gates the global
    /// `SURFACE` lock and 2 ms poll slicing so dedicated devices pay zero overhead.
    shared_with_surface: bool,
}
struct Buffers {
    dimensions: [u32; 4],
    source: wgpu::Buffer,
    scratch: wgpu::Buffer,
    output: wgpu::Buffer,
    staging: wgpu::Buffer,
}
/// How the engine opens a GPU device of its own (a preview's, an export's): the
/// backends, the instance's flags, the power preference and the backends' own options,
/// the DirectX 12 shader compiler among them. Given by the caller as values: the engine
/// reads no environment variable for them, and what wgpu, a driver or the dynamic
/// linker read on their own is theirs. A caller's own device is made by the caller,
/// and [`Processor::with_device`] takes it.
#[derive(Clone, Debug)]
pub struct Options {
    pub backends: wgpu::Backends,
    pub flags: wgpu::InstanceFlags,
    pub power_preference: wgpu::PowerPreference,
    pub backend_options: wgpu::BackendOptions,
}
impl Default for Options {
    /// Every backend this build has (wgpu's primary ones: OpenGL is not used for
    /// compute), wgpu's flags for this build, a high-performance adapter, and DirectX
    /// 12 with Windows' built-in FXC compiler, which needs no file of its own.
    fn default() -> Self {
        Self {
            backends: wgpu::Backends::PRIMARY,
            flags: wgpu::InstanceFlags::from_build_config(),
            power_preference: wgpu::PowerPreference::HighPerformance,
            backend_options: backend_options_with(wgpu::Dx12Compiler::Fxc),
        }
    }
}
impl Options {
    /// These options with DirectX 12's shader compiler loaded from `dir`: its
    /// `dxcompiler.dll` by absolute path when it is there ([`dx12_compiler_in`]).
    #[must_use]
    pub fn dxc_in(mut self, dir: Option<&std::path::Path>) -> Self {
        self.backend_options.dx12.shader_compiler = dx12_compiler_in(dir);
        self
    }
    pub(crate) fn instance(&self) -> wgpu::Instance {
        wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: self.backends,
            flags: self.flags,
            backend_options: self.backend_options.clone(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        })
    }
    fn with_compiler(&self, compiler: wgpu::Dx12Compiler) -> Self {
        let mut options = self.clone();
        options.backend_options.dx12.shader_compiler = compiler;
        options
    }
}
/// DirectX 12's shader compiler from the folder `dir`: on Windows its
/// `dxcompiler.dll`, loaded by absolute path when it is there, and Windows' built-in
/// FXC otherwise. wgpu's default ([`wgpu::Dx12Compiler::Auto`]) loads the DLL by bare
/// name, so Windows searches `PATH` and can load another application's incompatible
/// build (#1254). The desktop gives the folder of its executable, beside which it
/// ships the DLL; a library's caller names its own, since the executable may be
/// another program's (Electron's, say). Elsewhere wgpu's default, which no backend
/// there reads.
pub fn dx12_compiler_in(dir: Option<&std::path::Path>) -> wgpu::Dx12Compiler {
    dx12_compiler(cfg!(windows), dir, |path| path.is_file())
}
/// On Windows, the backends and DirectX 12 compiler a device starts with, tried in
/// order with `options`' flags, power preference and other backend options: DirectX
/// 12 with `options`' compiler, then (when `allow_fxc_fallback`) with FXC, then Vulkan,
/// then OpenGL (#623, #768), each with OpenGL beside it for the window. Elsewhere
/// `options`' own, untried. The desktop's choice, made once at startup.
pub fn windows_choice(
    options: &Options,
    allow_fxc_fallback: bool,
) -> (wgpu::Backends, wgpu::Dx12Compiler) {
    choose_windows(
        cfg!(windows),
        options.backends,
        options.backend_options.dx12.shader_compiler.clone(),
        allow_fxc_fallback,
        |backends, compiler| {
            let mut tried = options.with_compiler(compiler);
            tried.backends = backends;
            device_starts(&tried)
        },
    )
}
fn backend_options_with(shader_compiler: wgpu::Dx12Compiler) -> wgpu::BackendOptions {
    wgpu::BackendOptions {
        dx12: wgpu::Dx12BackendOptions {
            shader_compiler,
            ..Default::default()
        },
        ..Default::default()
    }
}
/// wgpu commits to one adapter and gives up if its device fails, so on Windows each
/// backend is tried here first (#768). When DirectX 12 fails under the bundled DXC
/// (for example on a Shader Model 5.1 driver where wgpu hides the adapter under DXC,
/// or if the DLL is damaged), DirectX 12 is retried with FXC before moving on to
/// Vulkan (#623) or OpenGL. Vulkan comes before OpenGL because previews don't use
/// OpenGL for compute. With nothing working, the usual choice reports why. Wgpu
/// prefers Vulkan when both are available, and Intel's Vulkan driver for HD Graphics
/// 530 (igvk64.dll 31.0.101.2125) crashes the process at most launches, while DirectX
/// 12 and OpenGL start reliably there (#623), so Vulkan is left out while DirectX 12
/// works.
fn choose_windows(
    windows: bool,
    elsewhere: wgpu::Backends,
    preferred: wgpu::Dx12Compiler,
    allow_fxc_fallback: bool,
    mut starts: impl FnMut(wgpu::Backends, wgpu::Dx12Compiler) -> bool,
) -> (wgpu::Backends, wgpu::Dx12Compiler) {
    use wgpu::{Backends, Dx12Compiler};
    if !windows {
        return (elsewhere, preferred);
    }
    if starts(Backends::DX12, preferred.clone()) {
        return (Backends::DX12 | Backends::GL, preferred);
    }
    if allow_fxc_fallback
        && !matches!(preferred, Dx12Compiler::Fxc)
        && starts(Backends::DX12, Dx12Compiler::Fxc)
    {
        return (Backends::DX12 | Backends::GL, Dx12Compiler::Fxc);
    }
    let backends = if starts(Backends::VULKAN, preferred.clone()) {
        Backends::VULKAN | Backends::GL
    } else if starts(Backends::GL, preferred.clone()) {
        Backends::GL
    } else {
        Backends::DX12 | Backends::GL
    };
    (backends, preferred)
}
fn dx12_compiler(
    windows: bool,
    dir: Option<&std::path::Path>,
    exists: impl FnOnce(&std::path::Path) -> bool,
) -> wgpu::Dx12Compiler {
    if !windows {
        return wgpu::Dx12Compiler::default();
    }
    if let Some(dxc) = dir.map(|dir| dir.join("dxcompiler.dll"))
        && dxc.is_absolute()
        && let Some(path) = dxc.to_str()
        && exists(&dxc)
    {
        return wgpu::Dx12Compiler::DynamicDxc {
            dxc_path: path.to_owned(),
        };
    }
    wgpu::Dx12Compiler::Fxc
}
/// Whether `options` give an adapter whose device can be created, chosen and limited
/// as the window's will be (egui's defaults and [`required_limits`]). DirectX 12 and
/// Vulkan need real hardware: their software adapters must not hide a usable OpenGL
/// driver.
fn device_starts(options: &Options) -> bool {
    // wgpu refuses to make an instance with no backend compiled in.
    if !wgpu::Instance::enabled_backend_features().intersects(options.backends) {
        return false;
    }
    let instance = options.instance();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: options.power_preference,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    })) else {
        return false;
    };
    let gl = options.backends == wgpu::Backends::GL;
    if !gl && adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        return false;
    }
    let required_limits = if gl {
        wgpu::Limits {
            max_texture_dimension_2d: 8192,
            ..wgpu::Limits::downlevel_webgl2_defaults()
        }
    } else {
        required_limits(&adapter)
    };
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("RAWmakase backend check"),
        required_limits,
        ..Default::default()
    }))
    .is_ok()
}
/// A hardware compute device of its own, opened as `options` say, with the limits
/// previews need ([`required_limits`]), named `label`: what [`Processor::new`] and a
/// library's context open. Fails cleanly when no hardware adapter of a backend this
/// build has is found.
pub fn open(
    options: &Options,
    label: &str,
) -> Result<(wgpu::Device, wgpu::Queue, wgpu::AdapterInfo)> {
    ensure!(
        wgpu::Instance::enabled_backend_features().intersects(options.backends),
        "No GPU backend asked for is in this build"
    );
    let instance = options.instance();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: options.power_preference,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))?;
    let info = adapter.get_info();
    ensure!(
        info.device_type != wgpu::DeviceType::Cpu,
        "Software GPU adapter"
    );
    ensure!(
        info.backend != wgpu::Backend::Gl,
        "OpenGL adapters are not used for compute"
    );
    let (device, queue) = request_compute_device(&adapter, label)?;
    Ok((device, queue, info))
}
/// Opens a compute `(wgpu::Device, wgpu::Queue)` on an existing `adapter` with
/// [`required_limits`]. Used by [`open`] and by frontends that open a second
/// compute device on the UI's adapter (for example Metal zero-copy texture
/// sharing without contending on the UI device's locks or command queue).
pub fn request_compute_device(
    adapter: &wgpu::Adapter,
    label: &str,
) -> Result<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(label),
        required_limits: required_limits(adapter),
        ..Default::default()
    }))
    .map_err(Into::into)
}
/// Device limits previews need: storage buffers for a whole photo kept on the device
/// (735 MB for 61 megapixels), up to 2 GB where the adapter allows. The rest are
/// wgpu's defaults, lowered to what the adapter has where it has less: the iOS
/// simulator's Metal allows 15 inter-stage shader variables, not 16, and a device
/// asked for with 16 is refused, where the engine's compute passes use none.
pub fn required_limits(adapter: &wgpu::Adapter) -> wgpu::Limits {
    let limits = adapter.limits();
    wgpu::Limits {
        max_storage_buffer_binding_size: limits.max_storage_buffer_binding_size.min(2 << 30),
        max_buffer_size: limits.max_buffer_size.min(2 << 30),
        max_texture_dimension_2d: limits.max_texture_dimension_2d,
        ..wgpu::Limits::default().or_worse_values_from(&limits)
    }
}
/// Maximum pixels uploaded in one `queue.write_buffer` staging slice (12 MiB), so
/// uploading a full-resolution photo never allocates a photo-sized staging buffer.
const UPLOAD_SLICE_PIXELS: usize = 1 << 20;
/// Maximum bytes uploaded in one `queue.write_buffer` staging slice (12 MiB),
/// divisible by `wgpu::COPY_BUFFER_ALIGNMENT` (4).
const UPLOAD_SLICE_BYTES: usize = UPLOAD_SLICE_PIXELS * 12;

impl Drop for Processor {
    /// Drops every cached GPU buffer and texture before polling the device so
    /// released memory returns promptly while the shared device stays alive.
    fn drop(&mut self) {
        self.buffers = None;
        self.developer = None;
        self.presenter = None;
        self.denoised = None;
        self.resident = None;
        self.pyramid = None;
        self.filters = None;
        self.local_laplacian = None;
        self.kept.clear();
        self.poll_release();
    }
}

impl Processor {
    /// Releases dropped GPU buffers promptly rather than waiting for the next render.
    ///
    /// Waits briefly in short slices (matching [`wait_on`] so the UI thread can keep
    /// presenting on a shared device) for in-flight submissions to complete. Unless a
    /// window surface reconfiguration is already in progress (`SURFACE.try_read()`),
    /// submits an empty batch inside error scopes to flush any pending staging writes
    /// and let the backend queue drop completed command buffers, then polls wgpu's
    /// deferred destruction queues. Never waits unboundedly, cannot deadlock on
    /// `SURFACE`, never leaks errors to an uncaptured error handler, and skips work
    /// while unwinding so `Drop` cannot double-panic.
    pub(super) fn poll_release(&self) {
        if std::thread::panicking() {
            return;
        }
        const SLICE: Duration = Duration::from_millis(2);
        const BUDGET: Duration = Duration::from_millis(50);
        let shared = self.shared_with_surface;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let deadline = std::time::Instant::now() + BUDGET;
            let poll_until = |target: Option<wgpu::SubmissionIndex>| {
                if !shared {
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    let _ = self.device.poll(wgpu::PollType::Wait {
                        submission_index: target,
                        timeout: Some(remaining),
                    });
                    return;
                }
                loop {
                    match self.device.poll(wgpu::PollType::Wait {
                        submission_index: target.clone(),
                        timeout: Some(SLICE),
                    }) {
                        Err(wgpu::PollError::Timeout) if std::time::Instant::now() < deadline => {}
                        _ => break,
                    }
                }
            };
            poll_until(None);
            let flush = || {
                let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
                let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
                let allocation = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                let sub = self.queue.submit([]);
                let _ = pollster::block_on(allocation.pop());
                let _ = pollster::block_on(internal.pop());
                let _ = pollster::block_on(validation.pop());
                sub
            };
            let sub = if shared {
                SURFACE.try_read().ok().map(|_surface| flush())
            } else {
                Some(flush())
            };
            if sub.is_some() {
                poll_until(sub);
            }
        }));
    }

    fn upload_sliced(
        &self,
        label: &str,
        total_bytes: usize,
        slice_bytes: usize,
        usage: wgpu::BufferUsages,
        cancel: Cancel<'_>,
        mut write_slice: impl FnMut(&wgpu::Queue, &wgpu::Buffer, usize, usize),
    ) -> Result<wgpu::Buffer> {
        cancel.check("Render superseded")?;
        ensure!(
            slice_bytes > 0 && slice_bytes.is_multiple_of(4),
            "GPU upload slice size must be a positive multiple of 4"
        );
        ensure!(
            total_bytes.is_multiple_of(4),
            "GPU buffer upload length must be a multiple of 4"
        );
        let size = (total_bytes as u64).max(16);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if total_bytes == 0 {
            return Ok(buffer);
        }
        if total_bytes <= slice_bytes {
            write_slice(&self.queue, &buffer, 0, total_bytes);
            return Ok(buffer);
        }
        let mut submitted = false;
        for start in (0..total_bytes).step_by(slice_bytes) {
            if let Err(err) = cancel.check("Render superseded") {
                drop(buffer);
                if submitted {
                    self.poll_release();
                }
                return Err(err.into());
            }
            let end = (start + slice_bytes).min(total_bytes);
            write_slice(&self.queue, &buffer, start, end);
            let submission = maybe_submitting(self.shared_with_surface, || self.queue.submit([]));
            submitted = true;
            if let Err(err) =
                wait_cancellable_on(&self.device, submission, cancel, self.shared_with_surface)
            {
                drop(buffer);
                self.poll_release();
                return Err(err);
            }
        }
        Ok(buffer)
    }

    /// Uploads `bytes` (whose length must be a multiple of 4) into a new GPU buffer
    /// in bounded slices so large uploads do not allocate a matching full-size
    /// staging buffer.
    pub(super) fn upload_buffer(
        &self,
        label: &str,
        bytes: &[u8],
        usage: wgpu::BufferUsages,
        cancel: Cancel<'_>,
    ) -> Result<wgpu::Buffer> {
        self.upload_buffer_sliced(label, bytes, usage, UPLOAD_SLICE_BYTES, cancel)
    }

    fn upload_buffer_sliced(
        &self,
        label: &str,
        bytes: &[u8],
        usage: wgpu::BufferUsages,
        slice_bytes: usize,
        cancel: Cancel<'_>,
    ) -> Result<wgpu::Buffer> {
        self.upload_sliced(
            label,
            bytes.len(),
            slice_bytes,
            usage,
            cancel,
            |queue, buffer, start, end| {
                queue.write_buffer(buffer, start as u64, &bytes[start..end]);
            },
        )
    }

    /// Uploads camera `pixels` into a new GPU storage buffer in bounded slices
    /// without forcing a patched decode (`Pixels::range`) to materialize a whole copy.
    pub(super) fn upload_pixels(
        &self,
        label: &str,
        pixels: &crate::camera_data::Pixels,
        usage: wgpu::BufferUsages,
        cancel: Cancel<'_>,
    ) -> Result<wgpu::Buffer> {
        self.upload_pixels_sliced(label, pixels, usage, UPLOAD_SLICE_PIXELS, cancel)
    }

    fn upload_pixels_sliced(
        &self,
        label: &str,
        pixels: &crate::camera_data::Pixels,
        usage: wgpu::BufferUsages,
        slice_pixels: usize,
        cancel: Cancel<'_>,
    ) -> Result<wgpu::Buffer> {
        ensure!(slice_pixels > 0, "GPU pixel upload slice must be non-empty");
        let total_bytes = pixels
            .len()
            .checked_mul(12)
            .context("GPU pixel upload length overflow")?;
        let slice_bytes = slice_pixels
            .checked_mul(12)
            .context("GPU pixel upload slice size overflow")?;
        self.upload_sliced(
            label,
            total_bytes,
            slice_bytes,
            usage,
            cancel,
            |queue, buffer, start, end| {
                let slice = pixels.range(start / 12..end / 12);
                queue.write_buffer(buffer, start as u64, bytemuck::cast_slice(&slice));
            },
        )
    }

    /// A device of its own, opened as `options` say ([`open`]). Fails cleanly if no
    /// hardware compute adapter is available. Dedicated devices do not share a
    /// window surface (`shared_with_surface = false`) and bypass the global
    /// `SURFACE` lock and 2 ms poll slicing.
    pub fn new(options: &Options) -> Result<Self> {
        let (device, queue, info) = open(options, "RAWmakase preview compute")?;
        Self::init(device, queue, &info, false)
    }
    /// Uses the UI's device and queue, so previews can be presented into textures it
    /// draws. The device should have [`required_limits`]; smaller limits only make
    /// large regions fall back to the CPU. Enables the global `SURFACE` lock and
    /// 2 ms poll slicing (`shared_with_surface = true`) to prevent surface resize
    /// deadlocks and UI stalls.
    pub fn with_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter: &wgpu::AdapterInfo,
    ) -> Result<Self> {
        Self::init(device, queue, adapter, true)
    }
    /// Uses a caller-provided compute device and queue that do not drive a window
    /// surface (for example a second Metal `wgpu::Device` opened from the UI's
    /// adapter so compute work gets its own `wgpu` locks and `MTLCommandQueue`
    /// while sharing textures zero-copy). Bypasses the global `SURFACE` lock and
    /// 2 ms poll slicing (`shared_with_surface = false`).
    pub fn with_dedicated_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter: &wgpu::AdapterInfo,
    ) -> Result<Self> {
        Self::init(device, queue, adapter, false)
    }
    fn init(
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter: &wgpu::AdapterInfo,
        shared_with_surface: bool,
    ) -> Result<Self> {
        ensure!(
            adapter.device_type != wgpu::DeviceType::Cpu,
            "Software GPU adapter"
        );
        ensure!(
            adapter.backend != wgpu::Backend::Gl,
            "OpenGL adapters are not used for compute"
        );
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Preview finishing"),
            source: wgpu::ShaderSource::Wgsl(include_str!("finish.wgsl").into()),
        });
        let entries: Vec<_> = (0..5)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: if binding == 4 {
                        wgpu::BufferBindingType::Uniform
                    } else {
                        wgpu::BufferBindingType::Storage {
                            read_only: binding == 3,
                        }
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Preview buffers"),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Preview compute layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipelines = [
            "blur_horizontal",
            "sharpen",
            "resize_vertical",
            "resize_horizontal",
        ]
        .map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let memory_error = pollster::block_on(allocation.pop());
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        if let Some(error) = memory_error.or(internal_error).or(validation_error) {
            anyhow::bail!("{error}");
        }
        Ok(Self {
            device,
            queue,
            layout,
            pipelines,
            buffers: None,
            developer: None,
            presenter: None,
            resident: None,
            denoised: None,
            pyramid: None,
            filters: None,
            disabled_filter_digests: std::collections::HashSet::new(),
            local_laplacian: None,
            kept: Vec::new(),
            name: adapter.name.clone(),
            shared_with_surface,
        })
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Whether this processor shares its `wgpu::Device` with a window surface
    /// (true for [`Self::with_device`], false for [`Self::new`]).
    pub fn is_shared_with_surface(&self) -> bool {
        self.shared_with_surface
    }

    /// Whether `image` fits the GPU Laplacian pyramid buffer and dispatch limits.
    pub(crate) fn fits_pyramid(&self, image: &crate::camera_data::CameraImage) -> bool {
        let limits = self.device.limits();
        let max_binding = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let max_wg = limits.max_compute_workgroups_per_dimension;
        let bytes = image.pixels.len() as u64 * 12;
        bytes > 0
            && bytes <= max_binding
            && image.width.div_ceil(16) <= max_wg
            && image.height.div_ceil(16) <= max_wg
    }

    /// Whether `filters` fit this preview device's storage-buffer limit, VRAM budget,
    /// per-dispatch work ceiling, and session GPU-disable state.
    pub(crate) fn fits_filters(
        &self,
        width: u32,
        height: u32,
        filters: &crate::develop::filters::ResolvedFilters,
        render_scale: f32,
        mask_groups: usize,
    ) -> bool {
        if filters.is_empty() {
            return true;
        }
        if filters
            .display
            .iter()
            .chain(&filters.finish)
            .any(|f| self.disabled_filter_digests.contains(&f.content_digest))
            || self
                .filters
                .as_ref()
                .is_some_and(|runner| runner.has_disabled_digest(filters))
        {
            return false;
        }
        filters::fits_filters_for_limits(
            &self.device.limits(),
            width,
            height,
            filters,
            render_scale,
            filters::PREVIEW_FILTER_VRAM_CAP,
            Some(filters::MAX_PREVIEW_FILTER_WORK),
            mask_groups,
        )
    }

    /// Runs [`crate::develop::local_tone`]'s local Laplacian filter on the GPU inside
    /// error scopes. Returns `Ok(None)` when the request exceeds device limits, and
    /// wraps allocation failures in [`PyramidOutOfMemory`], so callers can fall back
    /// to the CPU reference without disabling the GPU for later edits.
    pub(crate) fn local_laplacian(
        &mut self,
        logs: &[f32],
        w: usize,
        h: usize,
        levels: usize,
        sym: bool,
    ) -> Result<Option<Vec<f32>>> {
        self.scoped_pyramid(|gpu| {
            let device = gpu.device.clone();
            let queue = gpu.queue.clone();
            let shared = gpu.shared_with_surface;
            let runner = gpu
                .local_laplacian
                .get_or_insert_with(|| local_laplacian::LocalLaplacian::new(&device));
            runner.run(&device, &queue, shared, logs, w, h, levels, sym)
        })
    }

    /// Runs Color and/or Luminance noise reduction into a fresh device buffer
    /// (`STORAGE | COPY_SRC | COPY_DST`) without reading it back.
    fn run_denoise_buffer(
        &mut self,
        label: &str,
        base: &crate::camera_data::CameraImage,
        chroma: Option<super::color_noise::ChromaDenoise>,
        chromatic: Option<&super::color_noise::PreDenoiseCa>,
        luminance: Option<super::luminance_noise::LuminanceDenoise>,
        cancel: Cancel<'_>,
    ) -> Result<wgpu::Buffer> {
        let photo = self.upload_pixels(
            label,
            &base.pixels,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            cancel,
        )?;
        let device = &self.device;
        let runner = self
            .pyramid
            .get_or_insert_with(|| pyramid::GpuPyramid::new(device));
        let host = ProcessorHost {
            device,
            queue: &self.queue,
            shared_with_surface: self.shared_with_surface,
        };
        let photo_scale = base.photo_scale();
        if let Some(d) = chroma {
            runner.apply_chroma_denoise(
                &host,
                &photo,
                base.width,
                base.height,
                base.metadata.wb,
                photo_scale,
                d,
                chromatic,
                cancel,
            )?;
        }
        if let Some(d) = luminance {
            runner.apply_luminance_denoise(
                &host,
                &photo,
                base.width,
                base.height,
                base.metadata.wb,
                photo_scale,
                d,
                cancel,
            )?;
        }
        Ok(photo)
    }

    /// Runs Color and/or Luminance noise reduction on `base` through the shared GPU
    /// Laplacian pyramid runner (`pyramid.rs`), returning a denoised camera image.
    pub(crate) fn denoise(
        &mut self,
        base: &crate::camera_data::CameraImage,
        chroma: Option<super::color_noise::ChromaDenoise>,
        chromatic: Option<&super::color_noise::PreDenoiseCa>,
        luminance: Option<super::luminance_noise::LuminanceDenoise>,
        cancel: Cancel<'_>,
    ) -> Result<crate::camera_data::CameraImage> {
        cancel.check("Render superseded")?;
        ensure!(self.fits_pyramid(base), "Photo exceeds GPU pyramid limits");
        let result = self.scoped_pyramid(|gpu| {
            let photo = gpu.run_denoise_buffer(
                "Preview pyramid photo",
                base,
                chroma,
                chromatic,
                luminance,
                cancel,
            )?;
            let host = ProcessorHost {
                device: &gpu.device,
                queue: &gpu.queue,
                shared_with_surface: gpu.shared_with_surface,
            };
            let pixels = pyramid::GpuPyramid::readback_photo(
                &host,
                &photo,
                base.width,
                base.height,
                cancel,
            )?;
            Ok(camera_image_with_pixels(
                base,
                base.width,
                base.height,
                pixels,
            ))
        });
        self.poll_release();
        result
    }

    /// The identity token of the currently kept GPU-only denoised photo, if any.
    pub(crate) fn denoised_tag(&self) -> Option<std::sync::Arc<super::stage_cache::GpuImageTag>> {
        self.denoised.as_ref().map(|kept| kept.tag.clone())
    }

    /// The identity token of the GPU-only denoised photo when it will be replaced by
    /// `(source, denoise)` rather than reused.
    pub(crate) fn replaced_denoised(
        &self,
        source: &std::sync::Arc<crate::camera_data::CameraImage>,
        denoise: Option<&super::recipe::Denoise>,
    ) -> Option<std::sync::Arc<super::stage_cache::GpuImageTag>> {
        let kept = self.denoised.as_ref()?;
        (!(kept.source.is(source) && Some(&kept.denoise) == denoise)).then(|| kept.tag.clone())
    }

    /// Drops the GPU-only denoised photo and forgets its resident entry and samples,
    /// polling the device once so its buffer returns before a replacement is allocated.
    pub(crate) fn forget_denoised(&mut self) {
        let Some(old) = self.denoised.take() else {
            return;
        };
        let key = super::stage_cache::ImageKey::gpu(&old.tag);
        drop(old);
        if !self.forget_resident(&key) {
            self.poll_release();
        }
    }

    /// Returns a cloned handle to the GPU-only denoised buffer matching `tag`, if still
    /// resident on this processor.
    pub(crate) fn denoised_buffer(
        &self,
        tag: &std::sync::Arc<super::stage_cache::GpuImageTag>,
    ) -> Option<wgpu::Buffer> {
        let kept = self.denoised.as_ref()?;
        std::sync::Arc::ptr_eq(&kept.tag, tag).then(|| kept.buffer.clone())
    }

    /// Ensures `(source, denoise)` has its Color and/or Luminance noise-reduced result
    /// kept in a device buffer without reading it back to the CPU, returning its weak
    /// cache identity token.
    pub(crate) fn ensure_denoised_resident(
        &mut self,
        source: &std::sync::Arc<crate::camera_data::CameraImage>,
        denoise: &super::recipe::Denoise,
        cancel: Cancel<'_>,
    ) -> Result<std::sync::Arc<super::stage_cache::GpuImageTag>> {
        cancel.check("Render superseded")?;
        ensure!(
            denoise.chroma.is_some() || denoise.luminance.is_some(),
            "GPU-only denoise requires chroma or luminance noise reduction"
        );
        if let Some(kept) = &self.denoised
            && kept.source.is(source)
            && kept.denoise == *denoise
        {
            return Ok(kept.tag.clone());
        }
        // Release any superseded GPU denoised buffer before allocating the next one.
        self.forget_denoised();
        ensure!(
            self.fits_pyramid(source),
            "Photo exceeds GPU pyramid limits"
        );
        // Compute any AI Denoise blend only for the sliced upload, then drop the CPU
        // blend before the Laplacian pyramid allocates working buffers.
        let blended = denoise.ai.as_ref().map(|ai| ai.apply(source));
        cancel.check("Render superseded")?;
        let (width, height, wb, photo_scale) = (
            source.width,
            source.height,
            source.metadata.wb,
            source.photo_scale(),
        );
        let result = self.scoped_pyramid(|gpu| {
            let photo = {
                let upload_src = blended.as_deref().unwrap_or(source.as_ref());
                gpu.upload_pixels(
                    "Resident denoised photo",
                    &upload_src.pixels,
                    wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                    cancel,
                )?
            };
            drop(blended);
            let device = &gpu.device;
            let runner = gpu
                .pyramid
                .get_or_insert_with(|| pyramid::GpuPyramid::new(device));
            let host = ProcessorHost {
                device,
                queue: &gpu.queue,
                shared_with_surface: gpu.shared_with_surface,
            };
            if let Some(d) = denoise.chroma {
                runner.apply_chroma_denoise(
                    &host,
                    &photo,
                    width,
                    height,
                    wb,
                    photo_scale,
                    d,
                    denoise.chromatic.as_ref(),
                    cancel,
                )?;
            }
            if let Some(d) = denoise.luminance {
                runner.apply_luminance_denoise(
                    &host,
                    &photo,
                    width,
                    height,
                    wb,
                    photo_scale,
                    d,
                    cancel,
                )?;
            }
            Ok(photo)
        });
        // Release temporary Laplacian pyramid working buffers promptly.
        self.poll_release();
        let buffer = result?;
        let tag = std::sync::Arc::new(super::stage_cache::GpuImageTag);
        self.denoised = Some(GpuDenoised {
            source: super::stage_cache::Same::of(source),
            denoise: denoise.clone(),
            width,
            height,
            tag: tag.clone(),
            buffer,
        });
        Ok(tag)
    }

    /// Builds pyramid level `steps` (`steps >= 1`) directly on the GPU from the
    /// GPU-only denoised buffer matching `tag`, reads back only that reduced level, and
    /// optionally seeds it into `Resident` so Fit renders without re-uploading it.
    /// Returns `Ok(None)` if `tag` is no longer resident (for example after an earlier
    /// transient OOM cleared device caches), so the caller can decline without tripping
    /// `pyramid_fallback`.
    pub(crate) fn denoised_level(
        &mut self,
        source: &std::sync::Arc<crate::camera_data::CameraImage>,
        tag: &std::sync::Arc<super::stage_cache::GpuImageTag>,
        steps: usize,
        seed_resident: bool,
        cancel: Cancel<'_>,
    ) -> Result<Option<std::sync::Arc<crate::camera_data::CameraImage>>> {
        cancel.check("Render superseded")?;
        let Some((photo_buf, width, height)) = self
            .denoised
            .as_ref()
            .filter(|d| std::sync::Arc::ptr_eq(&d.tag, tag))
            .map(|kept| (kept.buffer.clone(), kept.width, kept.height))
        else {
            return Ok(None);
        };
        let result = self.scoped_pyramid(|gpu| {
            let device = &gpu.device;
            let runner = gpu
                .pyramid
                .get_or_insert_with(|| pyramid::GpuPyramid::new(device));
            let host = ProcessorHost {
                device,
                queue: &gpu.queue,
                shared_with_surface: gpu.shared_with_surface,
            };
            let (lw, lh, level_buf) =
                runner.halve_to_level(&host, &photo_buf, width, height, steps, cancel)?;
            let pixels = pyramid::GpuPyramid::readback_photo(&host, &level_buf, lw, lh, cancel)?;
            let level = std::sync::Arc::new(camera_image_with_pixels(source, lw, lh, pixels));
            Ok((level, level_buf))
        });
        self.poll_release();
        let (level, level_buf) = result?;
        if seed_resident && self.fits_resident(&level) {
            self.seed_resident_photo(super::stage_cache::ImageKey::cpu(&level), level_buf);
        }
        Ok(Some(level))
    }

    /// Builds the `local_tone::MAP_EDGE` measurement copy directly on the GPU from the
    /// GPU-only denoised buffer matching `tag` (`box_reduce` + CPU lens tail). Returns
    /// `Ok(None)` if `tag` is no longer resident, so a transient OOM on an earlier stage
    /// does not escalate into a session-wide `pyramid_fallback`.
    pub(crate) fn denoised_measurement(
        &mut self,
        source: &std::sync::Arc<crate::camera_data::CameraImage>,
        tag: &std::sync::Arc<super::stage_cache::GpuImageTag>,
        file_correction: bool,
        cancel: Cancel<'_>,
    ) -> Result<Option<crate::camera_data::CameraImage>> {
        cancel.check("Render superseded")?;
        let Some((photo_buf, width, height)) = self
            .denoised
            .as_ref()
            .filter(|d| std::sync::Arc::ptr_eq(&d.tag, tag))
            .map(|kept| (kept.buffer.clone(), kept.width, kept.height))
        else {
            return Ok(None);
        };
        let crop = super::local_tone::inner_crop_rect(source)
            .map(|[x0, y0, x1, y1]| [x0 as u32, y0 as u32, x1 as u32, y1 as u32])
            .unwrap_or([0, 0, width, height]);
        let (meas_w, meas_h) =
            super::pipeline::measurement_size(width, height, super::local_tone::MAP_EDGE);
        let pixels = self.scoped_pyramid(|gpu| {
            let device = &gpu.device;
            let runner = gpu
                .pyramid
                .get_or_insert_with(|| pyramid::GpuPyramid::new(device));
            let host = ProcessorHost {
                device,
                queue: &gpu.queue,
                shared_with_surface: gpu.shared_with_surface,
            };
            runner.box_reduce(
                &host, &photo_buf, width, height, crop, meas_w, meas_h, cancel,
            )
        })?;
        let reduced = camera_image_with_pixels(source, meas_w, meas_h, pixels);
        Ok(Some(super::pipeline::finish_measurement_source(
            reduced,
            file_correction,
        )))
    }

    /// Materializes the CPU copy of a matching GPU-only denoised photo when a CPU path
    /// (retouching, Texture, Auto Mask, range masks, unsupported recipe) needs it.
    /// When `keep_resident` is true and the image fits resident limits, re-keys the
    /// existing device buffer under the new CPU `Arc` so downstream resident GPU sampling
    /// reuses it without uploading again; otherwise drops the GPU buffer promptly so no
    /// unused full-resolution buffer stays pinned in `Resident`. With `retain`, the
    /// GPU-only buffer stays as it is, for the renders after a threshold view that
    /// reads it back. Returns `Ok(None)` when no matching GPU-only denoised buffer is
    /// kept.
    pub(crate) fn readback_denoised(
        &mut self,
        source: &std::sync::Arc<crate::camera_data::CameraImage>,
        denoise: &super::recipe::Denoise,
        keep_resident: bool,
        retain: bool,
        cancel: Cancel<'_>,
    ) -> Result<Option<std::sync::Arc<crate::camera_data::CameraImage>>> {
        cancel.check("Render superseded")?;
        let (photo_buf, width, height) = match &self.denoised {
            Some(kept) if kept.source.is(source) && kept.denoise == *denoise => {
                (kept.buffer.clone(), kept.width, kept.height)
            }
            _ => return Ok(None),
        };
        let result = self.scoped_pyramid(|gpu| {
            let host = ProcessorHost {
                device: &gpu.device,
                queue: &gpu.queue,
                shared_with_surface: gpu.shared_with_surface,
            };
            pyramid::GpuPyramid::readback_photo(&host, &photo_buf, width, height, cancel)
        });
        // Drop the local buffer handle before `forget_denoised` / `forget_resident` /
        // `poll_release` so the buffer's last handle is released prior to polling.
        drop(photo_buf);
        let pixels = match result {
            Ok(pixels) => pixels,
            Err(error) => {
                if !cancel.is_cancelled() {
                    self.forget_denoised();
                }
                return Err(error);
            }
        };
        let out = std::sync::Arc::new(denoised_readback(source, denoise, width, height, pixels));
        if retain {
            return Ok(Some(out));
        }
        let mut polled = false;
        if let Some(old) = self.denoised.take() {
            let old_key = super::stage_cache::ImageKey::gpu(&old.tag);
            let buf = old.buffer;
            drop(old.tag);
            if keep_resident && self.fits_resident(&out) {
                polled =
                    self.rekey_resident(&old_key, super::stage_cache::ImageKey::cpu(&out), buf);
            } else {
                drop(buf);
                polled = self.forget_resident(&old_key);
            }
        }
        if !polled {
            self.poll_release();
        }
        Ok(Some(out))
    }

    /// Computes measured [`super::texture::TextureDetail`] for `image` at `scale` through
    /// the shared GPU Laplacian pyramid runner (`pyramid.rs`), reusing the resident GPU
    /// photo buffer when `image` is already uploaded.
    pub(crate) fn texture_detail(
        &mut self,
        image: &std::sync::Arc<crate::camera_data::CameraImage>,
        scale: f32,
        cancel: Cancel<'_>,
    ) -> Result<super::texture::TextureDetail> {
        cancel.check("Render superseded")?;
        ensure!(self.fits_pyramid(image), "Photo exceeds GPU pyramid limits");
        let mut uploaded = false;
        let result = self.scoped_pyramid(|gpu| {
            let key = super::stage_cache::ImageKey::cpu(image);
            let existing = gpu.resident.as_ref().and_then(|r| r.photo_buffer(&key));
            let photo = match existing {
                Some(buf) => buf,
                None => {
                    uploaded = true;
                    gpu.upload_pixels(
                        "Preview texture photo",
                        &image.pixels,
                        wgpu::BufferUsages::STORAGE,
                        cancel,
                    )?
                }
            };
            let device = &gpu.device;
            let runner = gpu
                .pyramid
                .get_or_insert_with(|| pyramid::GpuPyramid::new(device));
            let host = ProcessorHost {
                device,
                queue: &gpu.queue,
                shared_with_surface: gpu.shared_with_surface,
            };
            let offset = super::texture::level_offset(image, scale);
            runner.compute_texture_detail(&host, &photo, image.width, image.height, offset, cancel)
        });
        if uploaded {
            self.poll_release();
        }
        result
    }

    /// Sharpen with a blur of `sigma` (the recipe's, scaled to the image's pixels),
    /// then resize. Does not mutate the CPU input on success or failure.
    pub fn finish(
        &mut self,
        image: &Rendered,
        recipe: &Recipe,
        sigma: f32,
        max_edge: u32,
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        cancel.check("Render superseded")?;
        recipe.validate()?;
        ensure!(sigma.is_finite() && sigma > 0., "Invalid sharpening radius");
        ensure!(
            image.width > 0
                && image.height > 0
                && image.pixels.len() as u64 == image.width as u64 * image.height as u64,
            "Invalid GPU image dimensions"
        );
        let (dimensions, [source_bytes, scratch_bytes, output_bytes]) = self
            .finish_sizes(image.width, image.height, max_edge)
            .map_err(|refused| anyhow::anyhow!(refused))?;
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let allocation = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let result = self.finish_inner(
            image,
            recipe,
            sigma,
            dimensions,
            [source_bytes, scratch_bytes, output_bytes],
            cancel,
        );
        let memory_error = pollster::block_on(allocation.pop());
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        if let Some(error) = memory_error.or(internal_error).or(validation_error) {
            if self.buffers.take().is_some() {
                self.poll_release();
            }
            anyhow::bail!("{error}");
        }
        result
    }
    /// Whether a rendered image of `width` × `height` can be finished here at
    /// `max_edge`: checked before [`Self::finish`], so one too large for the device's
    /// buffers or dispatches is finished on the CPU without turning the GPU off.
    /// [`Self::finish`] refuses what it refuses.
    pub(crate) fn fits_finish(&self, width: u32, height: u32, max_edge: u32) -> bool {
        self.finish_sizes(width, height, max_edge).is_ok()
    }
    /// The input and output sizes of finishing `width` × `height` at `max_edge`, and its
    /// source, scratch and output buffers' bytes, or why the device can't.
    fn finish_sizes(
        &self,
        w: u32,
        h: u32,
        max_edge: u32,
    ) -> std::result::Result<([u32; 4], [u64; 3]), &'static str> {
        let (width, height) = super::quality::output_size(w, h, max_edge);
        let pixels = w as u64 * h as u64;
        let source_bytes = pixels * 12;
        let output_bytes = width as u64 * height as u64 * 12;
        let resize = (width, height) != (w, h);
        let scratch_bytes = (pixels * 4).max(if resize {
            w as u64 * height as u64 * 12
        } else {
            0
        });
        let limits = self.device.limits();
        if ![source_bytes, output_bytes, scratch_bytes]
            .into_iter()
            .all(|n| n <= limits.max_storage_buffer_binding_size && n <= limits.max_buffer_size)
        {
            return Err("Image exceeds GPU buffer limits");
        }
        if source_bytes + scratch_bytes + output_bytes + if resize { output_bytes } else { 4 }
            > 1024 * 1024 * 1024
        {
            return Err("Preview exceeds GPU memory budget");
        }
        if w.div_ceil(16) > limits.max_compute_workgroups_per_dimension
            || h.div_ceil(16) > limits.max_compute_workgroups_per_dimension
        {
            return Err("Image exceeds GPU dispatch limits");
        }
        Ok((
            [w, h, width, height],
            [source_bytes, scratch_bytes, output_bytes],
        ))
    }
    fn finish_inner(
        &mut self,
        image: &Rendered,
        recipe: &Recipe,
        sigma: f32,
        dimensions: [u32; 4],
        sizes: [u64; 3],
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        let [w, h, ow, oh] = dimensions;
        let resize = w != ow || h != oh;
        if self
            .buffers
            .as_ref()
            .is_none_or(|b| b.dimensions != dimensions)
        {
            self.buffers = None; // Release the old allocation before allocating another photo.
            let buffer = |label, size, usage| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size,
                    usage,
                    mapped_at_creation: false,
                })
            };
            self.buffers = Some(Buffers {
                dimensions,
                source: buffer(
                    "Preview RGB",
                    sizes[0],
                    wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::COPY_DST
                        | wgpu::BufferUsages::COPY_SRC,
                ),
                scratch: buffer("Preview scratch", sizes[1], wgpu::BufferUsages::STORAGE),
                output: buffer(
                    "Resized preview",
                    if resize { sizes[2] } else { 4 },
                    wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                ),
                staging: buffer(
                    "Preview readback",
                    sizes[2],
                    wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                ),
            });
        }
        let b = self.buffers.as_ref().unwrap();
        let sharpener = crate::develop::sharpening::Sharpener::new(recipe);
        // The CPU's taps, so a reduced image's sigma below half a pixel sharpens alike.
        let (radius, mut weights) = crate::develop::quality::gaussian(sigma);
        let radius = radius as u32;
        let (x_stride, x_weights) = weights::lanczos_axis(w, ow);
        let (y_stride, y_weights) = weights::lanczos_axis(h, oh);
        weights.extend(x_weights);
        let y_offset = weights.len() as u32;
        weights.extend(y_weights);
        let coefficients = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Preview coefficients"),
                contents: bytemuck::cast_slice(&weights),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let params = uniforms::FinishParams {
            width: w,
            height: h,
            out_width: ow,
            out_height: oh,
            radius,
            x_stride,
            y_stride,
            y_offset,
            amount: recipe.sharpening * sharpener.gain,
            threshold: sharpener.threshold,
            halo: sharpener.halo,
            dark: sharpener.dark,
        };
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Preview parameters"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let entries: Vec<_> = [&b.source, &b.scratch, &b.output, &coefficients, &uniform]
            .into_iter()
            .enumerate()
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Preview compute bindings"),
            layout: &self.layout,
            entries: &entries,
        });
        self.queue
            .write_buffer(&b.source, 0, bytemuck::cast_slice(&image.pixels));
        cancel.check("Render superseded")?;
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut dispatch = |pipeline: usize, width: u32, height: u32| {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Preview finishing pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines[pipeline]);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
        };
        if recipe.sharpening != 0. {
            dispatch(0, w, h);
            dispatch(1, w, h);
        }
        if resize {
            dispatch(2, w, oh);
            dispatch(3, ow, oh);
        }
        encoder.copy_buffer_to_buffer(
            if resize { &b.output } else { &b.source },
            0,
            &b.staging,
            0,
            sizes[2],
        );
        let submission = submit_on(&self.queue, encoder, self.shared_with_surface);
        let (tx, rx) = mpsc::sync_channel(1);
        b.staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        let poll = wait_on(&self.device, submission, self.shared_with_surface);
        if let Err(error) = poll {
            b.staging.unmap();
            return Err(error.into());
        }
        rx.recv_timeout(Duration::from_secs(1))
            .context("GPU readback timed out")??;
        if cancel.is_cancelled() {
            b.staging.unmap();
            return Err(rawmakase_cancel::Cancelled::new("Render superseded").into());
        }
        let mapped = b.staging.slice(..).get_mapped_range()?;
        let pixels = bytemuck::cast_slice::<u8, [f32; 3]>(&mapped).to_vec();
        drop(mapped);
        b.staging.unmap();
        Ok(Rendered {
            width: ow,
            height: oh,
            pixels,
        })
    }
}

/// A later render can enable lateral CA without changing the resident denoise
/// pixels. Keep the measurement that [`super::ai_denoise::AiBlend`] used.
fn denoised_readback(
    source: &crate::camera_data::CameraImage,
    denoise: &super::recipe::Denoise,
    width: u32,
    height: u32,
    pixels: Vec<[f32; 3]>,
) -> crate::camera_data::CameraImage {
    let mut image = camera_image_with_pixels(source, width, height, pixels);
    if let Some(ai) = &denoise.ai {
        image.metadata.lateral_ca = ai.source.image().metadata.lateral_ca.clone();
    }
    image
}

/// Inherit the metadata and decode flags without cloning the original pixels.
fn camera_image_with_pixels(
    meta: &crate::camera_data::CameraImage,
    width: u32,
    height: u32,
    pixels: Vec<[f32; 3]>,
) -> crate::camera_data::CameraImage {
    crate::camera_data::CameraImage {
        width,
        height,
        pixels: pixels.into(),
        metadata: meta.metadata.clone(),
        recovered: Default::default(),
        fast: meta.fast,
        scale_factor: meta.scale_factor,
        scale_clipped: meta.scale_clipped,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}

/// Typed error returned when a GPU Laplacian pyramid stage hits device memory limits,
/// allowing callers to fall back to CPU for that photo without disabling GPU pyramids
/// or resident GPU sampling for subsequent smaller photos.
#[derive(Debug)]
pub(crate) struct PyramidOutOfMemory(pub(crate) String);

impl std::fmt::Display for PyramidOutOfMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PyramidOutOfMemory {}

#[cfg(test)]
mod tests;
