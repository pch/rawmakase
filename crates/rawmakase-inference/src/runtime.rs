//! Lazy loading of the ONNX Runtime shared library and the model session.
//!
//! The library is never linked: it is opened at run time from the first of the
//! paths its caller lists that opens ([`LoadOptions::runtime`]), so an absent or unusable runtime is
//! an [`InferenceError::RuntimeUnavailable`] value and nothing else in the app
//! is affected. Where to look for it is the program's: [`runtime_candidates`] and
//! [`dirs_beside`] take what a program reads from its environment and its
//! executable's place, and read nothing themselves. The first library opened,
//! and the one environment `ort` allows per process, are kept for the life of
//! the process (ONNX Runtime cannot be unloaded safely), with the path it came
//! from: a later load listing none of it is refused with the reason.

use rawmakase_cancel::Cancel;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use ort::device::Device;
use ort::environment::Environment;
use ort::ep::{self, ExecutionProviderDispatch};
use ort::memory::DeviceType;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{RunOptions, Session as OrtSession};
use ort::value::TensorRef;

use crate::denoise::TileModel;
use crate::error::InferenceError;
use crate::manifest::{RAWNIND, SPAN_X2, denoise_files, upscale_files};
use crate::upscale::TileModel as UpscaleTileModel;
use rawmakase_pack::PinnedFile;

/// The environment variable naming the ONNX Runtime library file RAWmakase's
/// programs load, read by the programs ([`runtime_candidates`]), never here.
pub const RUNTIME_ENV: &str = "RAWMAKASE_ORT_LIB";

/// Environment variable in which the app passes a bundled extension's
/// program the folders it searches for the runtime beside its own
/// executable ([`dirs_beside`]), joined as `PATH` is
/// ([`std::env::join_paths`]). The program searches them after
/// [`RUNTIME_ENV`], so AI masks and AI Denoise share the app's copy.
pub const HOST_RUNTIME_DIRS: &str = "RAWMAKASE_HOST_RUNTIME_DIRS";

/// The folder of a computer's own data folder where the app keeps an ONNX
/// Runtime it didn't come with, which the app and the AI masks extension
/// both look in first.
pub const LOCAL_RUNTIME: &str = "runtime";

/// How often a running inference polls the caller's cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(15);

/// Upper bound on the intra-op threads: beyond this the encoder kernels
/// stop scaling and only compete with the UI and render threads.
const MAX_THREADS: usize = 8;

/// The process-wide ONNX Runtime environment, built once the library opens,
/// and the library's path. `ort` refuses a second environment even after the
/// first is dropped, so it is never released.
static ENVIRONMENT: Mutex<Option<(PathBuf, Environment)>> = Mutex::new(None);

/// The library file names to look for, most specific first.
pub fn runtime_file_names() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &["onnxruntime.dll"]
    } else if cfg!(target_vendor = "apple") {
        &["libonnxruntime.dylib"]
    } else {
        &["libonnxruntime.so", "libonnxruntime.so.1"]
    }
}

/// The folders beside the executable at `exe` that a package may place the
/// runtime in, for a program to search ([`runtime_candidates`]). System search paths
/// are deliberately absent: on Windows a bare `onnxruntime.dll` resolves to
/// the older copy in System32.
pub fn dirs_beside(exe: &Path) -> Vec<PathBuf> {
    let Some(exe_dir) = exe.parent().map(Path::to_path_buf) else {
        return Vec::new();
    };
    let mut dirs = vec![exe_dir.clone(), exe_dir.join("lib")];
    if cfg!(target_os = "macos") {
        // Contents/MacOS/rawmakase -> Contents/Frameworks
        dirs.insert(0, exe_dir.join("../Frameworks"));
    } else if cfg!(target_os = "linux") {
        dirs.push(exe_dir.join("../lib/rawmakase"));
        dirs.push(exe_dir.join("../lib"));
    }
    dirs
}

/// Which hardware the sessions are asked to run on. `Cpu` is the default and the
/// only thing every platform ships; the others are a request, granted only when
/// the loaded ONNX Runtime actually registers the provider: a missing CUDA
/// runtime or CoreML device is an error from
/// `rawmakase_selection::Subject::load_with`, never a silent slide back to the CPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Provider {
    #[default]
    Cpu,
    /// NVIDIA GPUs through ONNX Runtime's CUDA execution provider.
    Cuda,
    /// Apple Silicon through ONNX Runtime's CoreML execution provider.
    CoreML,
    /// Apple's Neural Engine, which computes in half precision only. A model runs there
    /// only in a form converted for it: AI Denoise's is run by Core ML directly
    /// (`neural_engine`, on Apple platforms only). Asked of ONNX Runtime, it is CoreML
    /// limited to the CPU and the Neural Engine.
    NeuralEngine,
    /// Any GPU through ONNX Runtime's WebGPU plugin (Vulkan on Linux, DirectX 12 on
    /// Windows), where the plugin is installed beside the runtime ([`webgpu_offered`]).
    WebGpu,
}
impl Provider {
    /// The name ONNX Runtime gives it, for reporting what was registered.
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Cuda => "CUDA",
            Self::CoreML => "CoreML",
            Self::NeuralEngine => "NeuralEngine",
            Self::WebGpu => "WebGPU",
        }
    }
    /// The providers to register, fastest first, with the CPU last as the
    /// fallback for whatever nodes the accelerated one does not take. Only
    /// `Cpu` is allowed to fail quietly (it cannot).
    fn providers(self) -> Vec<ExecutionProviderDispatch> {
        let cpu = ep::CPU::default().with_arena_allocator(false).build();
        match self {
            Self::Cpu => vec![cpu],
            Self::Cuda => vec![ep::CUDA::default().build().error_on_failure(), cpu],
            Self::CoreML => vec![ep::CoreML::default().build().error_on_failure(), cpu],
            Self::NeuralEngine => vec![
                ep::CoreML::default()
                    .with_compute_units(ep::coreml::ComputeUnits::CPUAndNeuralEngine)
                    .build()
                    .error_on_failure(),
                cpu,
            ],
            // A plugin is chosen by its device, not named here: `build_session_with`.
            Self::WebGpu => vec![],
        }
    }
}

/// The WebGPU plugin's file name on this system.
fn webgpu_plugin_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "onnxruntime_providers_webgpu.dll"
    } else {
        "libonnxruntime_providers_webgpu.so"
    }
}

/// The WebGPU plugin beside the ONNX Runtime library `runtime`, if there is one.
fn webgpu_plugin(runtime: &Path) -> Option<PathBuf> {
    let plugin = runtime.with_file_name(webgpu_plugin_name());
    plugin.is_file().then_some(plugin)
}

/// Whether to ask for [`Provider::WebGpu`]: the user put ONNX Runtime's WebGPU plugin
/// beside one of the libraries in `runtime`. Nothing ships or downloads it. Apple's
/// systems have CoreML instead. Opens nothing, so another of the libraries may be the
/// one that loads, and the plugin may not load or find a GPU: loading a model then
/// fails, and the services run it on the CPU.
pub fn webgpu_offered(runtime: &[PathBuf]) -> bool {
    !cfg!(target_vendor = "apple")
        && runtime
            .iter()
            .any(|library| webgpu_plugin(library).is_some())
}

/// Held while a WebGPU session is made, run or dropped: with some ONNX Runtime versions
/// the plugin needs its callers to keep these from overlapping on a device, and AI
/// Denoise and AI Upscale have a thread each. `None` on other providers.
fn webgpu_turn(provider: Provider) -> Option<MutexGuard<'static, ()>> {
    static TURN: Mutex<()> = Mutex::new(());
    (provider == Provider::WebGpu).then(|| TURN.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Refuses WebGPU for a session handed out bare: nothing would make its runs and its drop
/// take their turns ([`webgpu_turn`]), as [`Network`] does.
fn without_turns(provider: Provider) -> Result<(), InferenceError> {
    if provider == Provider::WebGpu {
        return Err(failed("only AI Denoise and AI Upscale run on WebGPU"));
    }
    Ok(())
}

/// A model's session, dropped in its turn ([`webgpu_turn`]).
struct Network {
    /// `None` only while it is dropped.
    session: Option<OrtSession>,
    provider: Provider,
}

impl Network {
    fn session(&mut self) -> &mut OrtSession {
        self.session.as_mut().expect("kept until dropped")
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        let _turn = webgpu_turn(self.provider);
        self.session = None;
    }
}

/// The GPU the WebGPU plugin runs on, the plugin registered on first use.
fn webgpu_device(environment: &Environment) -> Result<Device<'_>, InferenceError> {
    /// Once, as the environment is.
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            let plugin = loaded_runtime()
                .as_deref()
                .and_then(webgpu_plugin)
                .ok_or("no WebGPU plugin beside ONNX Runtime")?;
            environment
                .register_ep_library("rawmakase-webgpu", plugin)
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(failed)?;
    environment
        .devices()
        .find(|device| {
            device.ep().is_ok_and(|ep| ep == "WebGpuExecutionProvider")
                && device.hardware_device().ty() == DeviceType::GPU
        })
        .ok_or_else(|| failed("ONNX Runtime found no GPU for WebGPU"))
}

/// How a model is loaded: [`Denoiser::load_with`] and the selection models'
/// `load_with`.
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// The ONNX Runtime library files to load, absolute paths, tried in
    /// order until one opens: the program's to find ([`runtime_candidates`]),
    /// or the one an app gives. None is
    /// [`InferenceError::RuntimeUnavailable`]. A process runs one runtime:
    /// once one has loaded, a load that names it again gets it, and one that
    /// names only others is refused.
    pub runtime: Vec<PathBuf>,
    /// Intra-op threads; `None` picks [`default_threads`].
    pub threads: Option<usize>,
    /// Hardware to ask for; `None` is the same as [`Provider::Cpu`].
    pub provider: Option<Provider>,
}

/// Threads for one inference: the available parallelism capped at 8. ONNX
/// Runtime's own default would use every core including the efficiency cores.
pub fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(4, usize::from)
        .clamp(1, MAX_THREADS)
}

/// The loaded AI Denoise model ([`RAWNIND`]). One tile at a time; dropping it releases the
/// model's memory.
pub struct Denoiser {
    network: Network,
}

impl Denoiser {
    /// Opens the runtime as `rawmakase_selection::Subject::load_with` does and the
    /// denoiser in folder `dir` (with its `LICENSE` and `NOTICE`). A provider the
    /// manifest does not allow is an error. On CoreML the graph runs as an ML Program
    /// on the CPU and GPU, in single precision: the network's activations overflow
    /// half precision.
    pub fn load_with(dir: &Path, options: &LoadOptions) -> Result<Self, InferenceError> {
        let provider = options.provider.unwrap_or_default();
        if !RAWNIND.providers.contains(&provider) {
            return Err(InferenceError::Failed(format!(
                "AI Denoise does not run on {}",
                provider.name()
            )));
        }
        let environment = load_runtime_with(options)?;
        check_files(dir, &denoise_files())?;
        let threads = options.threads.unwrap_or_else(default_threads).max(1);
        let network = catch_unwind(AssertUnwindSafe(|| {
            build_session_with(
                &environment,
                Model::File(&dir.join(RAWNIND.model.name)),
                threads,
                GraphOptimizationLevel::All,
                provider,
                denoise_providers(provider),
            )
        }))
        .map_err(|_| {
            InferenceError::Failed("ONNX Runtime panicked while loading the model".into())
        })??;
        let network = Network {
            session: Some(network),
            provider,
        };
        Ok(Self { network })
    }

    /// The provider the runtime accepted.
    pub fn provider(&self) -> Provider {
        self.network.provider
    }
}

impl TileModel for Denoiser {
    fn run(&mut self, input: &[f32], cancel: Cancel<'_>) -> Result<Vec<f32>, InferenceError> {
        cancelled(cancel)?;
        let side = RAWNIND.tile;
        if input.len() != 4 * side * side {
            return Err(InferenceError::OutputInvalid(format!(
                "a denoiser tile holds {} values, expected {}",
                input.len(),
                4 * side * side
            )));
        }
        let _turn = webgpu_turn(self.network.provider);
        let network = self.network.session();
        guarded(cancel, |options| {
            let tensor =
                TensorRef::from_array_view(([1usize, 4, side, side], input)).map_err(failed)?;
            let outputs = network
                .run_with_options(ort::inputs![RAWNIND.input => tensor], options)
                .map_err(failed)?;
            let output = outputs.get(RAWNIND.output).ok_or_else(|| {
                InferenceError::ModelInvalid(format!(
                    "the denoiser has no output `{}`",
                    RAWNIND.output
                ))
            })?;
            let (shape, data) = output.try_extract_tensor::<f32>().map_err(failed)?;
            let expected = [1, 3, 2 * side as i64, 2 * side as i64];
            if **shape != expected {
                return Err(InferenceError::OutputInvalid(format!(
                    "the denoiser answered with shape {shape:?}, expected {expected:?}"
                )));
            }
            Ok(data.to_vec())
        })
    }
}

/// The loaded AI Upscale model ([`SPAN_X2`]). One static `512×512 → 1024×1024` tile at
/// a time; dropping it releases the model's memory.
pub struct Upscaler {
    network: Network,
}

impl Upscaler {
    /// Opens the runtime and the upscaler pack in folder `dir` (with its `LICENSE`,
    /// `NOTICE`, and `MODEL_CARD.md`). On CoreML the graph runs as a single-precision
    /// ML Program on CPU and GPU, matching [`Denoiser::load_with`].
    pub fn load_with(dir: &Path, options: &LoadOptions) -> Result<Self, InferenceError> {
        let provider = options.provider.unwrap_or_default();
        if !SPAN_X2.providers.contains(&provider) {
            return Err(InferenceError::Failed(format!(
                "AI Upscale does not run on {}",
                provider.name()
            )));
        }
        let environment = load_runtime_with(options)?;
        check_files(dir, &upscale_files())?;
        let threads = options.threads.unwrap_or_else(default_threads).max(1);
        let network = catch_unwind(AssertUnwindSafe(|| {
            build_session_with(
                &environment,
                Model::File(&dir.join(SPAN_X2.model.name)),
                threads,
                GraphOptimizationLevel::All,
                provider,
                denoise_providers(provider),
            )
        }))
        .map_err(|_| {
            InferenceError::Failed("ONNX Runtime panicked while loading the model".into())
        })??;
        let network = Network {
            session: Some(network),
            provider,
        };
        Ok(Self { network })
    }

    /// The provider the runtime accepted.
    pub fn provider(&self) -> Provider {
        self.network.provider
    }
}

impl UpscaleTileModel for Upscaler {
    fn run(&mut self, input: &[f32], cancel: Cancel<'_>) -> Result<Vec<f32>, InferenceError> {
        cancelled(cancel)?;
        let side = SPAN_X2.tile;
        if input.len() != 3 * side * side {
            return Err(InferenceError::OutputInvalid(format!(
                "an upscaler tile holds {} values, expected {}",
                input.len(),
                3 * side * side
            )));
        }
        let _turn = webgpu_turn(self.network.provider);
        let network = self.network.session();
        guarded(cancel, |options| {
            let tensor =
                TensorRef::from_array_view(([1usize, 3, side, side], input)).map_err(failed)?;
            let outputs = network
                .run_with_options(ort::inputs![SPAN_X2.input => tensor], options)
                .map_err(failed)?;
            let output = outputs.get(SPAN_X2.output).ok_or_else(|| {
                InferenceError::ModelInvalid(format!(
                    "the upscaler has no output `{}`",
                    SPAN_X2.output
                ))
            })?;
            let (shape, data) = output.try_extract_tensor::<f32>().map_err(failed)?;
            let out_side = (SPAN_X2.scale * side) as i64;
            let expected = [1, 3, out_side, out_side];
            if **shape != expected {
                return Err(InferenceError::OutputInvalid(format!(
                    "the upscaler answered with shape {shape:?}, expected {expected:?}"
                )));
            }
            Ok(data.to_vec())
        })
    }
}

/// The denoiser's providers: CoreML as an ML Program on the CPU and GPU (the measured
/// configuration), the CPU otherwise.
fn denoise_providers(provider: Provider) -> Vec<ExecutionProviderDispatch> {
    match provider {
        Provider::CoreML => vec![
            ep::CoreML::default()
                .with_model_format(ep::coreml::ModelFormat::MLProgram)
                .with_compute_units(ep::coreml::ComputeUnits::CPUAndGPU)
                .with_static_input_shapes(true)
                .build()
                .error_on_failure(),
            ep::CPU::default().with_arena_allocator(false).build(),
        ],
        other => other.providers(),
    }
}

/// A borrowed tensor view of a `[1, c, h, w]` feature map, for feeding a session.
/// Public for `rawmakase-selection`, which feeds its decoder the encoder's outputs.
pub fn view(f: &([usize; 4], Vec<f32>)) -> Result<TensorRef<'_, f32>, InferenceError> {
    TensorRef::from_array_view((f.0, &f.1[..])).map_err(failed)
}

/// [`InferenceError::Cancelled`] when `cancel` is raised. Public for
/// `rawmakase-selection`, which checks it between its own steps.
pub fn cancelled(cancel: Cancel<'_>) -> Result<(), InferenceError> {
    if cancel.is_cancelled() {
        Err(InferenceError::Cancelled)
    } else {
        Ok(())
    }
}

/// Runs `work` with a watcher that terminates the run when `cancel` is raised, and a
/// panic in the runtime turned into an error. Public for `rawmakase-selection`, which
/// runs its own models through it.
pub fn guarded<T>(
    cancel: Cancel<'_>,
    work: impl FnOnce(&RunOptions) -> Result<T, InferenceError>,
) -> Result<T, InferenceError> {
    let options = RunOptions::new().map_err(failed)?;
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Acquire) {
                if cancel.is_cancelled() {
                    let _ = options.terminate();
                    return;
                }
                std::thread::sleep(CANCEL_POLL);
            }
        });
        let result = catch_unwind(AssertUnwindSafe(|| work(&options)));
        done.store(true, Ordering::Release);
        result
    });
    if cancel.is_cancelled() {
        return Err(InferenceError::Cancelled);
    }
    match result {
        Ok(result) => result,
        Err(_) => Err(InferenceError::Failed(
            "ONNX Runtime panicked during inference".into(),
        )),
    }
}

/// A runtime error as [`InferenceError::Failed`]. Public for `rawmakase-selection`, which
/// maps its own runtime calls' errors through it.
pub fn failed(error: impl std::fmt::Display) -> InferenceError {
    InferenceError::Failed(error.to_string())
}

/// [`InferenceError::ModelInvalid`] unless every one of `files` is in `dir` at its
/// manifest size: checked before the runtime is touched. Public for
/// `rawmakase-selection`, which checks its own models' files.
pub fn check_files(dir: &Path, files: &[PinnedFile]) -> Result<(), InferenceError> {
    for file in files {
        let path = dir.join(file.name);
        let meta = std::fs::metadata(&path).map_err(|e| {
            InferenceError::ModelInvalid(format!("cannot read {}: {e}", path.display()))
        })?;
        if !meta.is_file() || meta.len() != file.size_bytes {
            return Err(InferenceError::ModelInvalid(format!(
                "{} is not the expected {} bytes",
                path.display(),
                file.size_bytes
            )));
        }
    }
    Ok(())
}

/// A session for the model at `model_path` on `provider`, with the CPU as the fallback
/// for nodes the provider does not take. Public for `rawmakase-selection`, which builds
/// its own models' sessions with it. WebGPU is refused.
pub fn build_session(
    environment: &Environment,
    model_path: &Path,
    threads: usize,
    level: GraphOptimizationLevel,
    provider: Provider,
) -> Result<OrtSession, InferenceError> {
    without_turns(provider)?;
    build_session_with(
        environment,
        Model::File(model_path),
        threads,
        level,
        provider,
        provider.providers(),
    )
}

/// [`build_session`] for a model read from `model_path` and edited in memory; the
/// path only names it in errors.
pub fn build_session_from_memory(
    environment: &Environment,
    model_path: &Path,
    model: &[u8],
    threads: usize,
    level: GraphOptimizationLevel,
    provider: Provider,
) -> Result<OrtSession, InferenceError> {
    without_turns(provider)?;
    build_session_with(
        environment,
        Model::Bytes(model_path, model),
        threads,
        level,
        provider,
        provider.providers(),
    )
}

/// Where a session's model comes from: its file, or bytes read from that file and
/// edited (the path then only names it in errors).
#[derive(Clone, Copy)]
enum Model<'a> {
    File(&'a Path),
    Bytes(&'a Path, &'a [u8]),
}

fn build_session_with(
    environment: &Environment,
    model: Model<'_>,
    threads: usize,
    level: GraphOptimizationLevel,
    provider: Provider,
    providers: Vec<ExecutionProviderDispatch>,
) -> Result<OrtSession, InferenceError> {
    let _turn = webgpu_turn(provider);
    let builder = OrtSession::builder(environment)
        .map_err(failed)?
        .with_optimization_level(level)
        .map_err(failed)?
        .with_intra_threads(threads)
        .map_err(failed)?
        .with_inter_threads(1)
        .map_err(failed)?
        .with_intra_op_spinning(false)
        .map_err(failed)?
        .with_memory_pattern(false)
        .map_err(failed)?;
    let mut builder = match provider {
        Provider::WebGpu => builder.with_devices([webgpu_device(environment)?], None),
        _ => builder.with_execution_providers(providers),
    }
    .map_err(failed)?;
    let (path, committed) = match model {
        Model::File(path) => (path, builder.commit_from_file(path)),
        Model::Bytes(path, bytes) => (path, builder.commit_from_memory(bytes)),
    };
    committed.map_err(|e| {
        InferenceError::ModelInvalid(format!(
            "cannot load {} on {}: {e}",
            path.display(),
            provider.name()
        ))
    })
}

/// Opens the first of `candidates` that loads as an ONNX Runtime library, if
/// no runtime is open yet, and returns the environment sessions are built in;
/// a candidate that doesn't load (a library for another architecture, a
/// damaged copy, a file the variable names that has gone) is passed over for
/// the next. A process loads one runtime: once one has opened, a load whose
/// candidates name it gets it again, and one whose candidates don't is
/// refused as [`InferenceError::RuntimeUnavailable`], naming both, since it
/// would not be the one that runs. When none loads, every one is named with
/// why.
pub fn load_runtime(candidates: &[PathBuf]) -> Result<Environment, InferenceError> {
    if candidates.is_empty() {
        return Err(none_given());
    }
    let mut loaded = ENVIRONMENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((from, environment)) = loaded.as_ref() {
        return the_one_loaded(from, candidates).map(|()| environment.clone());
    }
    let (path, environment) = first_that_opens(candidates, open_runtime)?;
    *loaded = Some((path, environment.clone()));
    Ok(environment)
}

/// No runtime to try, whether or not one has loaded.
fn none_given() -> InferenceError {
    InferenceError::RuntimeUnavailable(format!(
        "no ONNX Runtime library was given or found ({} or the like)",
        runtime_file_names()[0]
    ))
}

/// The first of `candidates` that `open` opens, with it, else every one
/// named with why it didn't.
fn first_that_opens<T>(
    candidates: &[PathBuf],
    open: impl Fn(&Path) -> Result<T, String>,
) -> Result<(PathBuf, T), InferenceError> {
    if candidates.is_empty() {
        return Err(none_given());
    }
    let mut tried = Vec::new();
    for path in candidates {
        match open(path) {
            Ok(opened) => return Ok((path.clone(), opened)),
            Err(why) => tried.push(format!("{}: {why}", path.display())),
        }
    }
    Err(InferenceError::RuntimeUnavailable(tried.join("; ")))
}

/// [`load_runtime`] with `options`' libraries.
pub fn load_runtime_with(options: &LoadOptions) -> Result<Environment, InferenceError> {
    load_runtime(&options.runtime)
}

/// The path the process's ONNX Runtime was loaded from, once one has been.
pub fn loaded_runtime() -> Option<PathBuf> {
    let loaded = ENVIRONMENT.lock().unwrap_or_else(|e| e.into_inner());
    loaded.as_ref().map(|(path, _)| path.clone())
}

/// Refuses `candidates` unless one of them is the runtime loaded `from`: a
/// process runs one.
fn the_one_loaded(from: &Path, candidates: &[PathBuf]) -> Result<(), InferenceError> {
    if candidates.iter().any(|path| same_file(from, path)) {
        return Ok(());
    }
    let named: Vec<String> = candidates.iter().map(|p| p.display().to_string()).collect();
    Err(InferenceError::RuntimeUnavailable(format!(
        "{} can't be used: this process runs the ONNX Runtime loaded from {}",
        named.join(", "),
        from.display()
    )))
}

/// Whether `a` and `b` name the same file, through links, or are the same
/// path when either can't be resolved.
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The ONNX Runtime libraries a program tries, in order, from what it read
/// of its environment: the file `variable` names (the value of [`RUNTIME_ENV`], unless empty), then
/// the runtime files there are in each of `dirs`, in order (such as a folder
/// the app keeps a downloaded runtime in, the app's folders passed to an
/// extension in [`HOST_RUNTIME_DIRS`], and [`dirs_beside`] the program).
/// [`load_runtime`] tries them until one loads, so one that doesn't load
/// never hides the next. Reads no environment itself, and opens nothing.
pub fn runtime_candidates(variable: Option<std::ffi::OsString>, dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = variable
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .collect();
    candidates.extend(
        dirs.iter()
            .flat_map(|dir| runtime_file_names().iter().map(move |name| dir.join(name)))
            .filter(|path| path.is_file()),
    );
    candidates
}

fn open_runtime(path: &Path) -> Result<Environment, String> {
    if !path.is_absolute() {
        return Err("the runtime path must be absolute".into());
    }
    if !path.is_file() {
        return Err("no such file".into());
    }
    // `ort` validates the version and returns an error rather than panicking,
    // but a panic here must still never take the caller down.
    catch_unwind(AssertUnwindSafe(|| {
        let builder = ort::init_from(path).map_err(|e| e.to_string())?;
        // Microsoft's builds, which we bundle, send usage telemetry on Windows
        // unless it is switched off, and `ort` enables it by default. Photo
        // editing stays local, so nothing about the models or their runs is
        // reported.
        let built = builder
            .with_name("rawmakase")
            .with_telemetry(false)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(built)
    }))
    .map_err(|_| "loading the library panicked".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dynamic library on any of Apple's systems is a `.dylib`, on an iPad as
    /// on a Mac.
    #[test]
    fn apples_systems_look_for_a_dylib() {
        if cfg!(target_vendor = "apple") {
            assert_eq!(runtime_file_names(), ["libonnxruntime.dylib"]);
        }
    }

    /// WebGPU is asked for where the plugin is beside any of the libraries: the first may
    /// be missing or not load (a stale `RAWMAKASE_ORT_LIB`).
    #[test]
    fn webgpu_is_offered_by_a_plugin_beside_any_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let library = |folder: &str| {
            let folder = dir.path().join(folder);
            std::fs::create_dir(&folder).unwrap();
            folder.join(runtime_file_names()[0])
        };
        let (with, without) = (library("with"), library("without"));
        std::fs::write(with.with_file_name(webgpu_plugin_name()), b"").unwrap();
        assert!(!webgpu_offered(&[]));
        assert!(!webgpu_offered(std::slice::from_ref(&without)));
        assert_eq!(
            webgpu_offered(&[without, with]),
            !cfg!(target_vendor = "apple")
        );
    }

    #[test]
    fn a_missing_runtime_is_an_error_value() {
        let missing = PathBuf::from("/nonexistent/rawmakase/libonnxruntime.dylib");
        let err = load_runtime(&[missing]).unwrap_err();
        assert!(
            matches!(err, InferenceError::RuntimeUnavailable(_)),
            "{err:?}"
        );
        let err = load_runtime_with(&LoadOptions::default()).unwrap_err();
        assert!(
            matches!(err, InferenceError::RuntimeUnavailable(_)),
            "{err:?}"
        );
    }

    #[test]
    fn a_relative_runtime_path_is_refused() {
        let err = load_runtime(&[PathBuf::from("libonnxruntime.dylib")]).unwrap_err();
        assert!(matches!(err, InferenceError::RuntimeUnavailable(_)));
    }

    #[test]
    fn a_file_that_is_not_a_library_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join(runtime_file_names()[0]);
        std::fs::write(&fake, b"not a library").unwrap();
        let err = load_runtime(&[fake]).unwrap_err();
        assert!(
            matches!(err, InferenceError::RuntimeUnavailable(_)),
            "{err:?}"
        );
    }

    /// A candidate that doesn't open (a library for another architecture, a
    /// damaged copy, a stale variable's file) is passed over for the next,
    /// as the search always did; when none opens, each is named with why.
    #[test]
    fn a_runtime_that_does_not_open_gives_way_to_the_next() {
        let candidates = [
            PathBuf::from("/local/runtime/libonnxruntime.dylib"),
            PathBuf::from("/the/variable/libonnxruntime.dylib"),
            PathBuf::from("/app/Frameworks/libonnxruntime.dylib"),
        ];
        let bundled = |path: &Path| {
            (path.starts_with("/app"))
                .then_some("opened")
                .ok_or_else(|| format!("dlopen failed for {}", path.display()))
        };
        let (path, _) = first_that_opens(&candidates, bundled).unwrap();
        assert_eq!(path, candidates[2]);
        let none = first_that_opens(&candidates[..2], bundled).unwrap_err();
        let InferenceError::RuntimeUnavailable(why) = none else {
            panic!("{none:?}")
        };
        for candidate in &candidates[..2] {
            assert!(why.contains(&*candidate.to_string_lossy()), "{why}");
        }
        assert!(why.contains("dlopen failed"), "{why}");
    }

    /// Once a runtime is loaded, a load whose candidates name its file, by
    /// any path to it, gets it again, and one whose candidates don't is
    /// refused with both named.
    #[test]
    fn a_second_runtime_is_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = dir.path().join("a").join(runtime_file_names()[0]);
        std::fs::create_dir(loaded.parent().unwrap()).unwrap();
        std::fs::write(&loaded, b"").unwrap();
        let other = dir.path().join(runtime_file_names()[0]);
        std::fs::write(&other, b"").unwrap();
        assert!(the_one_loaded(&loaded, std::slice::from_ref(&loaded)).is_ok());
        let around = dir.path().join("a/../a").join(runtime_file_names()[0]);
        assert!(the_one_loaded(&loaded, &[other.clone(), around]).is_ok());
        let refused = the_one_loaded(&loaded, std::slice::from_ref(&other)).unwrap_err();
        let InferenceError::RuntimeUnavailable(why) = refused else {
            panic!("{refused:?}")
        };
        assert!(why.contains(&*other.to_string_lossy()), "{why}");
        assert!(why.contains(&*loaded.to_string_lossy()), "{why}");
    }

    /// No runtime to try says so (with one loaded too, which the ignored
    /// `real_runtime` test checks).
    #[test]
    fn no_runtime_to_try_says_none_was_given() {
        let Err(InferenceError::RuntimeUnavailable(why)) = load_runtime(&[]) else {
            panic!("an empty list loaded a runtime")
        };
        assert!(
            why.starts_with("no ONNX Runtime library was given or found"),
            "{why}"
        );
    }

    /// The variable's library, then the files in the program's folders, in
    /// order: the order a bundled extension's program relies on to
    /// find the app's runtime before its own, every one tried.
    #[test]
    fn the_candidates_keep_their_order() {
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join(runtime_file_names()[0]), b"").unwrap();
            path
        };
        let (host, own, empty) = (folder("host"), folder("own"), dir.path().join("empty"));
        let name = runtime_file_names()[0];
        let found = runtime_candidates(
            Some("/the/variable".into()),
            &[empty, host.clone(), own.clone()],
        );
        assert_eq!(
            found,
            [
                PathBuf::from("/the/variable"),
                host.join(name),
                own.join(name)
            ]
        );
        // An empty variable names nothing.
        assert_eq!(
            runtime_candidates(Some("".into()), std::slice::from_ref(&own)),
            [own.join(name)]
        );
    }

    /// Beside a packaged executable: its own folder and `lib`, and each
    /// system's place for a package's libraries.
    #[test]
    fn the_folders_beside_an_executable_are_its_packages() {
        let dirs = dirs_beside(Path::new("/app/bin/rawmakase"));
        assert!(dirs.contains(&PathBuf::from("/app/bin")), "{dirs:?}");
        assert!(dirs.contains(&PathBuf::from("/app/bin/lib")), "{dirs:?}");
        assert!(dirs_beside(Path::new("")).is_empty());
    }
}
