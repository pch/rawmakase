//! The context: the configuration an app gives the library once, as values,
//! and what is made from them.
use crate::{Error, ErrorKind, Result};
use rawmakase_decode::camera_look::cache::FitCache;
use rawmakase_decode::decode_cache::DecodeCache;
pub use rawmakase_decode::libraries::CacheLimits;
use rawmakase_decode::libraries::Libraries;
use rawmakase_decode::photo::LensProfiles;
use rawmakase_interop::presets::PresetLibrary;
use rawmakase_model::camera_profiles::ProfileLibrary;
use rawmakase_model::lens::lensfun::installed::Handle as LensfunHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The library's configuration, given as values, and what is made from them:
/// an app makes one and keeps it. A clone is the same context; it is `Send` and
/// `Sync`.
///
/// Each value is one the library reads from here; one that nothing reads is
/// not offered. They are the data folders,
/// from which the lens profile, camera profile and preset libraries and
/// Lensfun's database are made; and the cache folder, its limits and its
/// build id, from which the decode, AI Denoise and Camera Look caches are
/// made. What a new photo starts from is not the context's: an app's
/// preferences change it while photos are open, so each photo is given it
/// ([`Context::raw_defaults`]). With a `gpu-*` feature, the GPU its renderers
/// and exports use (`ContextBuilder::gpu`). With `ai-denoise`, the local data
/// folder AI Denoise's model is kept in and the ONNX Runtime library it runs on.
#[derive(Clone, Debug)]
pub struct Context {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    data_dirs: Vec<PathBuf>,
    libraries: Libraries,
    decodes_unkept: bool,
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    local_data_dir: Option<PathBuf>,
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    onnx_runtimes: Vec<PathBuf>,
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    gpu: crate::gpu::GpuState,
    /// Whether exports render on the GPU too.
    #[cfg(all(
        feature = "export",
        any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12")
    ))]
    gpu_exports: bool,
    /// What exports render with, made when the first one starts.
    #[cfg(feature = "export")]
    export: std::sync::OnceLock<rawmakase_engine::develop::ExportBackend>,
}

/// Builds a [`Context`]; made by [`Context::builder`].
#[derive(Debug, Default)]
#[must_use]
pub struct ContextBuilder {
    data_dirs: Vec<PathBuf>,
    cache: Option<(PathBuf, CacheLimits, String)>,
    ai_upscale_cache_limit: Option<u64>,
    cache_folder: Option<PathBuf>,
    /// An app's full decodes are not added to the cache.
    decodes_unkept: bool,
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    local_data_dir: Option<PathBuf>,
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    onnx_runtimes: Vec<PathBuf>,
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    gpu: Option<crate::Gpu>,
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    gpu_exports: bool,
}

impl ContextBuilder {
    /// The data folders, in order. The first is where RAWmakase would write
    /// what an app imports; all are searched for what has been imported: the
    /// camera profiles in each folder's `camera-profiles`, the lens profiles in
    /// its `lens-profiles` and the XMP presets in its `xmp-presets`; the
    /// presets' order and Lensfun's database are kept in the first. Without any,
    /// no installed profile, preset or Lensfun lens is found.
    pub fn data_dirs<P: Into<PathBuf>>(mut self, dirs: impl IntoIterator<Item = P>) -> Self {
        self.data_dirs = dirs.into_iter().map(Into::into).collect();
        self
    }

    /// The cache folder, its limits and the build id its entries belong to,
    /// given together. There is no default build id: a default would let a
    /// newer library read an older one's results. An app gives one that
    /// changes with every build of itself and of the library. Without a cache,
    /// decoded photos, AI Denoise results and AI Upscale results are not kept.
    pub fn cache(
        mut self,
        dir: impl Into<PathBuf>,
        limits: CacheLimits,
        build_id: impl Into<String>,
    ) -> Self {
        self.cache = Some((dir.into(), limits, build_id.into()));
        self
    }

    /// Maximum size in bytes of the AI Upscale disk cache (`ai-upscale/` or
    /// `RAWmakase AI Upscale` under [`cache_folder`](Self::cache_folder)).
    /// Defaults to 10 GiB when [`cache`](Self::cache) is set; pass `0` to
    /// disable writing AI Upscale cache entries.
    pub fn ai_upscale_cache_limit(mut self, bytes: u64) -> Self {
        self.ai_upscale_cache_limit = Some(bytes);
        self
    }

    /// This computer's own data folder, never one synced between computers:
    /// AI Denoise's and AI Upscale's model packs are kept in its `models`, where
    /// the desktop installs them. With the `ai-denoise` or `ai-upscale` feature.
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    pub fn local_data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.local_data_dir = Some(dir.into());
        self
    }

    /// The ONNX Runtime libraries AI Denoise and AI Upscale may run on, tried in order
    /// until one loads: each the library file itself, by its absolute path
    /// (`onnxruntime.dll`, `libonnxruntime.dylib` or `libonnxruntime.so`),
    /// which the library never looks for. An app that found several (its own
    /// download, then the one it was installed with) gives them all, so one
    /// that won't load gives way to the next. A process runs one ONNX
    /// Runtime: once one has loaded, a context none of whose libraries is
    /// that one is refused when it first runs a model. With the `ai-denoise`
    /// or `ai-upscale` feature.
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    pub fn onnx_runtimes<P: Into<PathBuf>>(
        mut self,
        libraries: impl IntoIterator<Item = P>,
    ) -> Self {
        self.onnx_runtimes = libraries.into_iter().map(Into::into).collect();
        self
    }

    /// A folder chosen for the cache's decoded photos, AI Denoise results and
    /// AI Upscale results, in place of the cache folder's own, as the desktop's
    /// Preferences choose one: they are kept in its `RAWmakase Cache`,
    /// `RAWmakase AI Denoise` and `RAWmakase AI Upscale`. Only with a
    /// [`cache`](Self::cache), whose limits and build id still hold, and whose
    /// folder keeps Camera Look's fits: [`build`](Self::build) refuses it
    /// without one.
    pub fn cache_folder(mut self, folder: impl Into<PathBuf>) -> Self {
        self.cache_folder = Some(folder.into());
        self
    }

    /// Whether an app's full decodes ([`Photo::decode`](crate::Photo::decode))
    /// are added to the cache, as the desktop's are, so that the photo opens
    /// fast next time: on by default. A program that renders each photo once,
    /// such as `rawmakase render`, turns it off, to read the cache without
    /// adding a photo's whole decode to it (hundreds of megabytes for a large
    /// RAW) or evicting another program's entries for it.
    pub fn keep_decodes(mut self, on: bool) -> Self {
        self.decodes_unkept = !on;
        self
    }

    /// The GPU the context's renderers use: a device of its own, opened as
    /// the options say ([`Gpu::Open`](crate::Gpu::Open), the default), or
    /// none ([`Gpu::Off`](crate::Gpu::Off)). Only with a `gpu-*` feature:
    /// without one, renderers are the CPU's.
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    pub fn gpu(mut self, gpu: crate::Gpu) -> Self {
        self.gpu = Some(gpu);
        self
    }

    /// Whether exports render on the context's GPU too, where they are the
    /// CPU's otherwise: faster, as the desktop's exports are, with the CPU
    /// for what the GPU port doesn't cover, but their pixels are the GPU's,
    /// within its tolerances of the CPU's, not the reference's
    /// (`rawmakase render` without `--gpu`). Off by default. Only with a
    /// `gpu-*` feature.
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    pub fn gpu_exports(mut self, on: bool) -> Self {
        self.gpu_exports = on;
        self
    }

    /// The context, or [`ErrorKind::Invalid`] for an empty build id or a
    /// chosen cache folder without a cache.
    pub fn build(self) -> Result<Context> {
        if self.cache_folder.is_some() && self.cache.is_none() {
            return Err(Error::new(
                ErrorKind::Invalid,
                "A chosen cache folder needs a cache: its limits and build id",
            ));
        }
        if let Some((_, _, build_id)) = &self.cache
            && build_id.trim().is_empty()
        {
            return Err(Error::new(
                ErrorKind::Invalid,
                "A cache needs a build id: the id of the build that made its entries",
            ));
        }
        let cache =
            (self.cache.as_ref()).map(|(dir, limits, id)| (dir.as_path(), *limits, id.as_str()));
        let libraries = Libraries::new(&self.data_dirs, cache);
        if let Some(limit) = self.ai_upscale_cache_limit {
            libraries.ai_upscale.set_limit(limit);
        }
        if let Some(folder) = &self.cache_folder {
            libraries.decoded.set_folder(Some(folder));
            libraries.ai_denoise.set_folder(Some(folder));
            libraries.ai_upscale.set_folder(Some(folder));
        }
        Ok(Context {
            inner: Arc::new(Inner {
                libraries,
                decodes_unkept: self.decodes_unkept,
                data_dirs: self.data_dirs,
                #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
                local_data_dir: self.local_data_dir,
                #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
                onnx_runtimes: self.onnx_runtimes,
                #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
                gpu: crate::gpu::GpuState::new(self.gpu.unwrap_or_default()),
                #[cfg(all(
                    feature = "export",
                    any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12")
                ))]
                gpu_exports: self.gpu_exports,
                #[cfg(feature = "export")]
                export: std::sync::OnceLock::new(),
            }),
        })
    }
}

impl Context {
    /// Starts a context's configuration.
    pub fn builder() -> ContextBuilder {
        ContextBuilder::default()
    }

    /// The data folders as given, in order.
    pub fn data_dirs(&self) -> &[PathBuf] {
        &self.inner.data_dirs
    }

    /// The cache folder as given. A chosen cache folder
    /// ([`ContextBuilder::cache_folder`]) holds the decodes, AI Denoise results
    /// and AI Upscale results in its place; Camera Look's fits stay here.
    pub fn cache_dir(&self) -> Option<&Path> {
        self.inner.libraries.cache_dir.as_deref()
    }

    /// The build id the cache's entries belong to.
    pub fn build_id(&self) -> Option<&str> {
        let libraries = &self.inner.libraries;
        libraries
            .cache_dir
            .as_ref()
            .map(|_| libraries.decoded.build())
    }

    /// The adapter of the GPU the context's renderers use, opening the
    /// context's own device if it isn't open yet, or
    /// [`ErrorKind::Unsupported`] with why there is none: the GPU turned
    /// off, or no hardware adapter of the backends asked for. Renderers then
    /// render on the CPU.
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    pub fn gpu_adapter(&self) -> Result<wgpu::AdapterInfo> {
        (self.inner.gpu.opened())
            .map(|device| device.adapter.clone())
            .map_err(|why| Error::new(ErrorKind::Unsupported, why))
    }
}

/// What the operations read of the context.
impl Context {
    /// Whether `other` is this context, or a clone of it.
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    pub(crate) fn is(&self, other: &Context) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
    pub(crate) fn keeps_decodes(&self) -> bool {
        !self.inner.decodes_unkept
    }
    pub(crate) fn lenses(&self) -> &LensProfiles {
        &self.inner.libraries.lenses
    }
    pub(crate) fn profiles(&self) -> &ProfileLibrary {
        &self.inner.libraries.profiles
    }
    pub(crate) fn preset_library(&self) -> &PresetLibrary {
        &self.inner.libraries.presets
    }
    pub(crate) fn lensfun(&self) -> &LensfunHandle {
        &self.inner.libraries.lensfun
    }
    /// The decode cache, when the context was given a cache folder.
    pub(crate) fn decoded(&self) -> Option<&DecodeCache> {
        let libraries = &self.inner.libraries;
        libraries.cache_dir.as_ref().map(|_| &libraries.decoded)
    }
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    pub(crate) fn gpu_device(&self) -> Option<crate::gpu::Device> {
        self.inner.gpu.device()
    }
    /// What the context's exports render with: on the CPU, unless it was
    /// asked to export on its GPU (`ContextBuilder::gpu_exports`) and has
    /// one; then on the backend the context's device opened on, through a
    /// headless device of the export's own, falling back to the CPU for what
    /// it doesn't cover, as the desktop's export does.
    #[cfg(feature = "export")]
    pub(crate) fn export_backend(&self) -> &rawmakase_engine::develop::ExportBackend {
        self.inner.export.get_or_init(|| {
            #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
            if self.inner.gpu_exports
                && let Some(options) = self.inner.gpu.export_options()
            {
                use rawmakase_engine::develop::{ExportBackend, ExportBackendPolicy};
                return ExportBackend::with_switch(ExportBackendPolicy::Auto, None, false)
                    .with_gpu(move || options.clone());
            }
            rawmakase_engine::develop::ExportBackend::cpu_only()
        })
    }
    pub(crate) fn fits(&self) -> FitCache {
        self.inner.libraries.fits.clone()
    }
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    pub(crate) fn libraries(&self) -> &Libraries {
        &self.inner.libraries
    }
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    pub(crate) fn local_data_dir(&self) -> Option<&Path> {
        self.inner.local_data_dir.as_deref()
    }
    #[cfg(any(feature = "ai-denoise", feature = "ai-upscale"))]
    pub(crate) fn onnx_runtimes(&self) -> &[PathBuf] {
        &self.inner.onnx_runtimes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        std::env::temp_dir().join("rawmakase-core-context-test")
    }

    #[test]
    fn a_context_makes_its_caches_from_the_folder_and_limits() {
        let limits = CacheLimits {
            decoded: 7,
            ai_denoise: 9,
        };
        let ctx = Context::builder()
            .cache(root(), limits, "build-1")
            .build()
            .unwrap();
        assert_eq!(ctx.cache_dir(), Some(root().as_path()));
        assert_eq!(ctx.build_id(), Some("build-1"));
        let decoded = ctx.decoded().unwrap();
        assert_eq!(decoded.dir(), root().join("decoded"));
        assert_eq!(decoded.limit(), 7);
        assert_eq!(ctx.inner.libraries.ai_denoise.limit(), 9);
    }

    /// A chosen folder holds both caches' entries, in the subfolders the
    /// desktop's Preferences keep them in.
    #[test]
    fn a_chosen_cache_folder_holds_the_entries() {
        let ctx = Context::builder()
            .cache(root(), CacheLimits::default(), "build-1")
            .cache_folder("/chosen")
            .build()
            .unwrap();
        assert!(
            ctx.decoded()
                .unwrap()
                .dir()
                .starts_with("/chosen/RAWmakase Cache")
        );
        assert!(
            ctx.inner
                .libraries
                .ai_denoise
                .dir()
                .starts_with("/chosen/RAWmakase AI Denoise")
        );
        assert_eq!(ctx.cache_dir(), Some(root().as_path()));
        let e = Context::builder()
            .cache_folder("/chosen")
            .build()
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Invalid, "without a cache: {e}");
    }

    #[test]
    fn a_cache_needs_a_build_id() {
        for id in ["", "  "] {
            let e = Context::builder()
                .cache(root(), CacheLimits::default(), id)
                .build()
                .unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Invalid, "{e}");
        }
    }

    #[test]
    fn the_libraries_are_made_from_the_data_folders() {
        let ctx = Context::builder()
            .data_dirs(["/data", "/older"])
            .build()
            .unwrap();
        assert_eq!(
            ctx.data_dirs(),
            [PathBuf::from("/data"), PathBuf::from("/older")]
        );
        assert_eq!(
            ctx.lenses().dirs(),
            [
                PathBuf::from("/data/lens-profiles"),
                PathBuf::from("/older/lens-profiles")
            ]
        );
    }

    #[test]
    fn a_context_without_a_cache_has_none() {
        let ctx = Context::builder().build().unwrap();
        assert!(ctx.cache_dir().is_none() && ctx.build_id().is_none());
        assert!(ctx.decoded().is_none() && ctx.fits().dir().is_none());
    }

    #[test]
    fn contexts_cross_threads() {
        fn send_sync<T: Send + Sync + 'static>() {}
        send_sync::<Context>();
    }
}
