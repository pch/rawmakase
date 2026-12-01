//! The GPU a context renders on, with a `gpu-*` feature: a device of the
//! context's own, opened as [`GpuOptions`] say.
use rawmakase_engine::develop::gpu as engine;
use std::path::PathBuf;
use std::sync::OnceLock;

/// A GPU backend this build has: one for each `gpu-*` feature turned on, so a
/// backend that was not compiled can't be asked for. Another crate in an
/// app's build may turn on a backend the app doesn't name, so a match on one
/// has a `_` arm, without which it doesn't compile in any build:
///
/// ```compile_fail,E0004
/// # use rawmakase_core::GpuBackend;
/// fn name(backend: GpuBackend) -> &'static str {
///     match backend {
///         #[cfg(feature = "gpu-metal")]
///         GpuBackend::Metal => "Metal",
///         #[cfg(feature = "gpu-vulkan")]
///         GpuBackend::Vulkan => "Vulkan",
///         #[cfg(feature = "gpu-dx12")]
///         GpuBackend::Dx12 => "DirectX 12",
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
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
#[derive(Clone, Debug)]
pub enum Gpu {
    /// None: every renderer renders on the CPU.
    Off,
    /// A device of the context's own, opened as the options say when a
    /// renderer first needs it, and shared by every renderer the context
    /// makes. Without a hardware adapter, renderers render on the CPU. The
    /// default, with [`GpuOptions::default`].
    Open(GpuOptions),
}

impl Default for Gpu {
    fn default() -> Self {
        Gpu::Open(GpuOptions::default())
    }
}

/// The device the context's renderers share.
#[derive(Clone, Debug)]
pub(crate) struct Device {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) adapter: wgpu::AdapterInfo,
}

/// The context's GPU, as configured, and its device once opened.
#[derive(Debug)]
pub(crate) struct GpuState {
    config: Gpu,
    opened: OnceLock<std::result::Result<Device, String>>,
}

// The device is opened once, behind a `OnceLock`, and wgpu keeps its own
// state behind locks, so a panic caught while the context is in use leaves
// nothing half-changed for the next call. Without these, wgpu's device would
// take `UnwindSafe` away from a context, and every handle holding one, when a
// `gpu-*` feature is on, and break an app's `catch_unwind` that compiles
// without it.
impl std::panic::UnwindSafe for GpuState {}
impl std::panic::RefUnwindSafe for GpuState {}

impl GpuState {
    pub(crate) fn new(config: Gpu) -> Self {
        Self {
            config,
            opened: OnceLock::new(),
        }
    }

    /// The device renderers use, opened the first time; none when the GPU is
    /// off or no device could be opened.
    pub(crate) fn device(&self) -> Option<Device> {
        self.opened().ok().cloned()
    }

    /// How an export's own device is opened: on the backend the context's
    /// device opened on, as its options say; none when the GPU is off or no
    /// device opens.
    #[cfg(feature = "export")]
    pub(crate) fn export_options(&self) -> Option<engine::Options> {
        let Gpu::Open(options) = &self.config else {
            return None;
        };
        let backend = self.opened().ok()?.adapter.backend;
        let backend = GpuBackend::ALL
            .iter()
            .copied()
            .find(|b| b.wgpu() == wgpu::Backends::from(backend))?;
        Some(options.engine(backend))
    }

    /// The device, or why there is none.
    pub(crate) fn opened(&self) -> std::result::Result<&Device, String> {
        match &self.config {
            Gpu::Off => Err("The GPU is turned off".into()),
            Gpu::Open(options) => self
                .opened
                .get_or_init(|| {
                    open(options)
                        .map(|(device, queue, adapter)| Device {
                            device,
                            queue,
                            adapter,
                        })
                        .map_err(|e| format!("{e:#}"))
                })
                .as_ref()
                .map_err(Clone::clone),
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

#[cfg(test)]
mod tests;
