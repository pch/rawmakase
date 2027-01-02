//! `rawmakase-cli serve` and `rawmakase-cli worker`: their options, and the
//! [`JobServer`] built from them.
use super::config::{DEFAULT_DRAIN_SECONDS, DEFAULT_MAX_MEMORY_MIB, DEFAULT_MAX_QUEUE, FileConfig};
use super::{DrainOutcome, JobServer, ServerConfig};
use crate::captured_job::{
    AssetSnapshot, BuildIdentity, DEFAULT_MAX_S3_SOURCE_BYTES, ExecutionEnv, S3ProfileRegistry,
};
use crate::memory::MemoryLimiter;
use crate::safe_path::AllowedRoots;
use anyhow::{Context, Result, ensure};
use rawmakase_decode::ai::cache::AiCache;
use rawmakase_decode::ai::upscale_cache::UpscaleCache;
use rawmakase_decode::camera_look::cache::FitCache;
use rawmakase_engine::develop::ExportBackend;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// The options `serve` and `worker` share; each overrides the configuration
/// file's value.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct ServerOptions {
    /// The server's TOML configuration: roots, S3 profiles, raw defaults and
    /// limits (see docs/headless.md).
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// A folder local inputs may be opened under; repeat for more. Symlinks
    /// are refused anywhere below it.
    #[arg(long = "allow-root")]
    pub allow_root: Vec<PathBuf>,
    /// A folder local outputs may be written under; repeat for more.
    #[arg(long = "allow-output-root")]
    pub allow_output_root: Vec<PathBuf>,
    /// The hard memory limit for all jobs together, in MiB. A job whose
    /// estimate exceeds it is refused before it is queued.
    #[arg(long, value_parser = clap::value_parser!(u64).range(64..))]
    pub max_memory_mib: Option<u64>,
    /// Jobs rendering at once.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=64))]
    pub workers: Option<u64>,
    /// Jobs admitted at once (waiting or rendering); more are refused.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=4096))]
    pub max_queue: Option<u64>,
    /// Seconds SIGTERM or Ctrl-C lets admitted jobs finish before they are
    /// cancelled.
    #[arg(long)]
    pub drain_seconds: Option<u64>,
    /// Where sources are copied and outputs staged before they are published.
    #[arg(long)]
    pub staging_dir: Option<PathBuf>,
}

/// `serve`'s options.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct Serve {
    #[command(flatten)]
    pub server: ServerOptions,
    /// The address to listen on (IP:port); loopback unless the config names
    /// a token.
    #[arg(long)]
    pub listen: Option<String>,
}

/// What [`build`] makes of the options.
pub struct Built {
    pub server: JobServer,
    pub file: FileConfig,
    pub drain: Duration,
}

/// Builds the server from `options`, reading environment variables through
/// `env` (S3 credentials, the HTTP token). Reads every profile library once,
/// now; jobs never see later changes.
pub fn build(options: &ServerOptions, env: &dyn Fn(&str) -> Option<String>) -> Result<Built> {
    let mut file = match &options.config {
        Some(path) => FileConfig::read(path)?,
        None => FileConfig::default(),
    };
    file.input_roots.extend(options.allow_root.iter().cloned());
    file.output_roots
        .extend(options.allow_output_root.iter().cloned());
    let input_roots = AllowedRoots::from_dirs(&file.input_roots)?;
    let output_roots = AllowedRoots::from_dirs(&file.output_roots)?;
    ensure!(
        !input_roots.is_empty() || !file.s3_profiles.is_empty(),
        "no inputs allowed: pass --allow-root or configure an S3 profile"
    );
    let mut s3 = S3ProfileRegistry::default();
    for profile in file.s3_profiles(env)? {
        let client = rawmakase_s3::S3Client::new(profile, rawmakase_s3::TransferConfig::default())
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        s3.insert(client)?;
    }
    let s3 = Arc::new(s3);
    let data_dirs = file
        .data_dirs
        .clone()
        .unwrap_or_else(crate::environment::asset_dirs);
    let assets = Arc::new(AssetSnapshot::capture(
        &data_dirs,
        file.raw_defaults.clone(),
    ));
    let staging_dir = options
        .staging_dir
        .clone()
        .or_else(|| file.staging_dir.clone())
        .unwrap_or_else(|| std::env::temp_dir().join("rawmakase-server"));
    std::fs::create_dir_all(&staging_dir)
        .with_context(|| format!("creating staging folder {}", staging_dir.display()))?;
    let max_memory_mib = options
        .max_memory_mib
        .or(file.max_memory_mib)
        .unwrap_or(DEFAULT_MAX_MEMORY_MIB);
    let max_queue = options
        .max_queue
        .map(|v| v as usize)
        .or(file.max_queue)
        .unwrap_or(DEFAULT_MAX_QUEUE)
        .max(1);
    let workers = options
        .workers
        .map(|v| v as usize)
        .or(file.workers)
        .unwrap_or(1)
        .max(1);
    let memory = MemoryLimiter::new(max_memory_mib << 20, max_queue);
    let ai_denoise = file.ai_denoise_model.as_ref().map(|model| {
        let runtime = crate::environment::onnx_runtime();
        // Not WebGPU, installed or not: a job's identity names the CPU.
        let service = if rawmakase_inference::webgpu_offered(&runtime) {
            rawmakase_denoise::Service::on(
                AiCache::none(),
                rawmakase_inference::Provider::Cpu,
                runtime,
            )
        } else {
            rawmakase_denoise::Service::new(AiCache::none(), runtime)
        };
        service.set_model(Some(model.clone()));
        service
    });
    let ai_upscale_provider = rawmakase_inference::Provider::Cpu;
    let ai_upscale = file.ai_upscale_model.as_ref().map(|model| {
        let service = rawmakase_upscale::Service::on(
            UpscaleCache::none(),
            ai_upscale_provider,
            crate::environment::onnx_runtime(),
        );
        service.set_model(Some(model.clone()));
        service
    });
    let backend = Arc::new(if file.gpu {
        ExportBackend::auto()
    } else {
        ExportBackend::cpu_only()
    });
    let env_exec = ExecutionEnv {
        memory: memory.clone(),
        backend,
        s3: Arc::clone(&s3),
        staging_dir: staging_dir.clone(),
        // Nothing is kept between jobs: a decode cache keyed by staged copies
        // would never hit, and Camera Look's fits are made per job.
        decode_cache: None,
        fit_cache: FitCache::none(),
        ai_denoise,
        ai_upscale,
        max_s3_source_bytes: file
            .max_s3_source_mib
            .map_or(DEFAULT_MAX_S3_SOURCE_BYTES, |m| m << 20),
        before_render_hook: None,
    };
    let server = JobServer::new(ServerConfig {
        input_roots,
        output_roots,
        s3,
        assets,
        build: BuildIdentity {
            version: rawmakase_export::build_info::VERSION.to_string(),
            build_id: crate::environment::build_id(),
            gpu: file.gpu,
        },
        staging_dir,
        ai_denoise_model: file.ai_denoise_model.clone(),
        ai_denoise_provider: rawmakase_inference::Provider::default(),
        ai_upscale_model: file.ai_upscale_model.clone(),
        ai_upscale_provider,
        memory,
        max_queue,
        workers,
        env: env_exec,
    });
    let drain = Duration::from_secs(
        options
            .drain_seconds
            .or(file.drain_seconds)
            .unwrap_or(DEFAULT_DRAIN_SECONDS),
    );
    Ok(Built {
        server,
        file,
        drain,
    })
}

/// How long the AI Denoise worker may take to stop at exit.
const AI_DENOISE_DEADLINE: Duration = Duration::from_secs(3);

/// `rawmakase-cli serve`: answers HTTP until `stop` is set (SIGTERM or
/// Ctrl-C), then drains.
pub fn serve(options: &Serve, stop: &AtomicBool) -> Result<()> {
    let env = |name: &str| std::env::var(name).ok();
    let Built {
        server,
        mut file,
        drain,
    } = build(&options.server, &env)?;
    if let Some(listen) = &options.listen {
        file.listen = Some(listen.clone());
    }
    let token = match &file.auth_token_env {
        Some(var) => Some(
            env(var)
                .filter(|t| !t.is_empty())
                .with_context(|| format!("auth_token_env names {var}, which is not set"))?,
        ),
        None => None,
    };
    let addr = file.listen_addr(token.as_deref())?;
    let listener =
        std::net::TcpListener::bind(addr).with_context(|| format!("listening on {addr}"))?;
    eprintln!(
        "rawmakase-cli serve: listening on {}",
        listener.local_addr()?
    );
    let http_options = super::http::HttpOptions {
        token: token.map(Arc::from),
    };
    // Drained whatever ended the accept loop, so admitted jobs still report.
    let served = super::http::serve(listener, &server, &http_options, stop);
    let finished = finish(&server, drain);
    served.and(finished)
}

/// `rawmakase-cli worker`: runs JSON-line jobs from stdin until it ends, or
/// until `stop` is set, then drains.
pub fn worker(options: &ServerOptions, stop: &AtomicBool) -> Result<()> {
    let env = |name: &str| std::env::var(name).ok();
    let Built { server, drain, .. } = build(options, &env)?;
    let stdin = std::io::BufReader::new(std::io::stdin());
    let read = super::worker::run(stdin, std::io::stdout(), &server, stop);
    // Input ended: wait for what it admitted, unless a signal asks to drain.
    while !server.wait_idle(Instant::now() + Duration::from_millis(100)) {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
    }
    let finished = finish(&server, drain);
    read.and(finished)
}

fn finish(server: &JobServer, drain: Duration) -> Result<()> {
    let outcome = server.shutdown(drain);
    server.stop_ai_denoise(AI_DENOISE_DEADLINE);
    server.stop_ai_upscale(AI_DENOISE_DEADLINE);
    match outcome {
        DrainOutcome::Drained => Ok(()),
        DrainOutcome::Cancelled => {
            eprintln!("rawmakase-cli: drain deadline passed; remaining jobs were cancelled");
            Ok(())
        }
        DrainOutcome::TimedOut { remaining } => anyhow::bail!(
            "{remaining} cancelled job(s) had not stopped {} s after the drain deadline",
            super::CANCEL_GRACE.as_secs()
        ),
    }
}
