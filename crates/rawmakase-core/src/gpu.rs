//! The GPU a context renders on, with a `gpu-*` feature: a device of the
//! context's own, opened as [`GpuOptions`] say, or the app's own device and
//! queue, on which a frame can be a texture the app draws.
use crate::{Error, ErrorKind};
use rawmakase_engine::develop::gpu as engine;
use std::path::PathBuf;
use std::sync::OnceLock;

/// A GPU backend this build has: one for each `gpu-*` feature turned on, so a
/// backend that was not compiled can't be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GpuBackend {
    /// Metal, on Apple's systems (`gpu-metal`).
    #[cfg(feature = "gpu-metal")]
    Metal,
    /// Vulkan, on Linux and Windows (`gpu-vulkan`).
    #[cfg(feature = "gpu-vulkan")]
    Vulkan,
    /// DirectX 12, on Windows (`gpu-dx12`).
    #[cfg(feature = "gpu-dx12")]
    Dx12,
}

impl GpuBackend {
    /// Every backend this build has, in the order the desktop tries them:
    /// DirectX 12 before Vulkan, since an Intel Vulkan driver crashed the app
    /// at launch on a PC where DirectX 12 worked (#623).
    pub const ALL: &'static [GpuBackend] = &[
        #[cfg(feature = "gpu-metal")]
        GpuBackend::Metal,
        #[cfg(feature = "gpu-dx12")]
        GpuBackend::Dx12,
        #[cfg(feature = "gpu-vulkan")]
        GpuBackend::Vulkan,
    ];

    fn wgpu(self) -> wgpu::Backends {
        match self {
            #[cfg(feature = "gpu-metal")]
            GpuBackend::Metal => wgpu::Backends::METAL,
            #[cfg(feature = "gpu-vulkan")]
            GpuBackend::Vulkan => wgpu::Backends::VULKAN,
            #[cfg(feature = "gpu-dx12")]
            GpuBackend::Dx12 => wgpu::Backends::DX12,
        }
    }
}

/// How a context opens a GPU of its own ([`Gpu::Open`]). Nothing here is read
/// from the environment; what wgpu, a graphics driver or the dynamic linker
/// read on their own is theirs.
#[derive(Clone, Debug)]
pub struct GpuOptions {
    /// The backends an adapter is looked for in, in order: the first that
    /// opens a device on a hardware adapter is used. By default every one this
    /// build has.
    pub backends: Vec<GpuBackend>,
    /// wgpu's instance flags (validation, debugging). By default wgpu's for
    /// the build: validation in a debug build.
    pub flags: wgpu::InstanceFlags,
    /// Which adapter to prefer where there are several. By default the
    /// high-performance one.
    pub power_preference: wgpu::PowerPreference,
    /// The folder of DirectX 12's shader compiler, `dxcompiler.dll`, which
    /// is loaded from there by its absolute path when it is there, and never
    /// searched for. Without one, or without the file, DirectX 12 compiles
    /// with Windows' built-in FXC. The executable's own folder is not looked
    /// in: in an Electron app, say, it is Electron's.
    pub dxc_dir: Option<PathBuf>,
}

impl Default for GpuOptions {
    fn default() -> Self {
        Self {
            backends: GpuBackend::ALL.to_vec(),
            flags: wgpu::InstanceFlags::from_build_config(),
            power_preference: wgpu::PowerPreference::HighPerformance,
            dxc_dir: None,
        }
    }
}

impl GpuOptions {
    /// The engine's options for `backend` alone: wgpu looks in its backends in
    /// an order of its own, so they are tried one at a time.
    fn engine(&self, backend: GpuBackend) -> engine::Options {
        let defaults = engine::Options::default();
        engine::Options {
            backends: backend.wgpu(),
            flags: self.flags,
            power_preference: self.power_preference,
            ..defaults
        }
        .dxc_in(self.dxc_dir.as_deref())
    }
}

/// The GPU a context's renderers use ([`ContextBuilder::gpu`](crate::ContextBuilder::gpu)).
// The app's device carries its adapter's description; a context is given one
// once, so its size is no cost worth a box an app would have to make.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum Gpu {
    /// None: every renderer renders on the CPU.
    Off,
    /// A device of the context's own, opened as the options say when a
    /// renderer first needs it, and shared by every renderer the context
    /// makes. Without a hardware adapter, renderers render on the CPU. The
    /// default, with [`GpuOptions::default`].
    Open(GpuOptions),
    /// The app's own device and queue, which the context's renderers share
    /// and on which they can present frames as textures
    /// ([`Renderer::present`](crate::Renderer::present)). Made with at least
    /// [`Gpu::limits`]; with smaller limits large regions render on the CPU.
    /// An OpenGL or software adapter renders on the CPU.
    Device {
        /// The app's device.
        device: wgpu::Device,
        /// Its queue.
        queue: wgpu::Queue,
        /// The adapter it was made on.
        adapter: wgpu::AdapterInfo,
    },
}

impl Default for Gpu {
    fn default() -> Self {
        Gpu::Open(GpuOptions::default())
    }
}

impl Gpu {
    /// The limits to make a device given to the library with, as far as
    /// `adapter` allows: storage for a whole photo kept on the device (735 MB
    /// for 61 megapixels), up to 2 GB.
    pub fn limits(adapter: &wgpu::Adapter) -> wgpu::Limits {
        engine::required_limits(adapter)
    }
}

/// Holds GPU work back while an app reconfigures its window's surface, until
/// it is dropped. wgpu waits for the GPU to go idle before configuring a
/// surface and fails if another thread submits meanwhile, so an app that
/// presents frames from the library, or shares its device, takes this around
/// `Surface::configure`. One lock for the process: GPU work is held back for
/// every context.
pub fn reconfiguring_surface() -> std::sync::RwLockWriteGuard<'static, ()> {
    engine::reconfiguring_surface()
}

/// A device the context's renderers share, and whether it is the app's.
#[derive(Clone, Debug)]
pub(crate) struct Device {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) adapter: wgpu::AdapterInfo,
    pub(crate) apps: bool,
}

/// The context's GPU, as configured, and its own device once opened.
#[derive(Debug)]
pub(crate) struct GpuState {
    config: Gpu,
    opened: OnceLock<std::result::Result<Device, String>>,
}

impl GpuState {
    pub(crate) fn new(config: Gpu) -> Self {
        Self {
            config,
            opened: OnceLock::new(),
        }
    }

    /// The device renderers use, opening the context's own the first time;
    /// none when the GPU is off or no device could be opened.
    pub(crate) fn device(&self) -> Option<Device> {
        match &self.config {
            Gpu::Off => None,
            Gpu::Device {
                device,
                queue,
                adapter,
            } => Some(Device {
                device: device.clone(),
                queue: queue.clone(),
                adapter: adapter.clone(),
                apps: true,
            }),
            Gpu::Open(options) => self
                .opened
                .get_or_init(|| {
                    open(options)
                        .map(|(device, queue, adapter)| Device {
                            device,
                            queue,
                            adapter,
                            apps: false,
                        })
                        .map_err(|e| format!("{e:#}"))
                })
                .as_ref()
                .ok()
                .cloned(),
        }
    }

    /// Why renderers render on the CPU, when they do for want of a device.
    pub(crate) fn unavailable(&self) -> Option<String> {
        match &self.config {
            Gpu::Off => Some("The GPU is turned off".into()),
            Gpu::Device { .. } => None,
            Gpu::Open(_) => {
                self.device();
                self.opened.get()?.as_ref().err().cloned()
            }
        }
    }
}

/// A device on the first of `options`' backends that opens one. DirectX 12's
/// device that fails to start under the compiler in [`GpuOptions::dxc_dir`] (a
/// Shader Model 5.1 driver, a damaged DLL) is tried again with FXC before the
/// next backend, as the desktop's choice does (#1254).
fn open(options: &GpuOptions) -> anyhow::Result<(wgpu::Device, wgpu::Queue, wgpu::AdapterInfo)> {
    const LABEL: &str = "RAWmakase library";
    let mut failed = anyhow::anyhow!("No GPU backend was asked for");
    for &backend in &options.backends {
        let engine = options.engine(backend);
        match engine::open(&engine, LABEL) {
            Ok(opened) => return Ok(opened),
            Err(e) => failed = e,
        }
        #[cfg(feature = "gpu-dx12")]
        if backend == GpuBackend::Dx12
            && matches!(
                engine.backend_options.dx12.shader_compiler,
                wgpu::Dx12Compiler::DynamicDxc { .. }
            )
        {
            let mut fxc = engine;
            fxc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
            match engine::open(&fxc, LABEL) {
                Ok(opened) => return Ok(opened),
                Err(e) => failed = e,
            }
        }
    }
    Err(failed)
}

/// The error for presenting on a device that isn't the app's.
pub(crate) fn not_apps() -> Error {
    Error::new(
        ErrorKind::Unsupported,
        "Frames are presented only on the app's own device (Gpu::Device)",
    )
}

#[cfg(test)]
mod tests;
