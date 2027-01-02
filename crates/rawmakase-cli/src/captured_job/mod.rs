//! Step 2: Immutable captured jobs and isolated execution engine.
//!
//! A render request (local or S3 source, optional recipe/XMP/profile, output
//! specification) is resolved **once, before queueing**, into an immutable
//! [`CapturedJob`]:
//!
//! - Source identity: an open [`OpenedLocalFile`] handle + `FileId` +
//!   [`Identity`](rawmakase_model::storage::Identity) for local files (never re-opened by path during execution),
//!   or `(profile, bucket, key, etag)` verified via `HEAD` for S3 sources
//!   (read with `If-Match` during execution).
//! - Recipe & mask asset validation: recipes whose raster masks or generated
//!   retouch patches reference pixels not carried by the job are refused
//!   **before queueing** with [`CaptureError::UncarriedMaskAssets`].
//! - Immutable [`AssetSnapshot`]: camera profiles ([`ProfileSnapshot`]),
//!   materialized LCP lens profiles ([`LensProfiles::snapshot`]), Lensfun
//!   database ([`LensfunHandle::snapshot`]), and server-configured raw defaults
//!   with their referenced presets resolved by content (never reading a
//!   desktop `session.json`).
//! - AI Denoise model identity (when enabled), build/engine version identity,
//!   and validated output specification.
//! - Deterministic SHA-256 content digests ([`CapturedJob::render_digest`] for
//!   cache/dedup identity of the rendered pixels, and
//!   [`CapturedJob::job_digest`] including destination and write policy).
//!
//! Execution uses **only** what [`CapturedJob`] carries and reports rendered
//! and uploaded outcomes separately so a failed or ambiguous upload is never
//! reported as a finished export.
use crate::memory::{
    MemoryEstimateInput, MemoryLimiter, ReserveError, estimate_job_bytes,
    estimate_provisional_s3_bytes,
};
use crate::safe_path::{AllowedRoots, OpenedLocalFile, ValidatedOutputPath};
use anyhow::{Context, Result, anyhow, ensure};
use rawmakase_cancel::Cancel;
use rawmakase_decode::ai::denoise::AiService;
use rawmakase_decode::ai::upscale::UpscaleService;
use rawmakase_decode::camera_look;
use rawmakase_decode::camera_look::cache::FitCache;
use rawmakase_decode::decode_cache::DecodeCache;
use rawmakase_decode::photo::{self, LensProfiles, Opened};
use rawmakase_decode::raster;
use rawmakase_denoise as ai_denoise;
use rawmakase_engine::develop::{self, ExportBackend, Measures, black_white::TreatmentChoice};
use rawmakase_export::export::{Replace, job as export_job};
use rawmakase_inference::{Provider, RAWNIND, SPAN_X2};
use rawmakase_interop::export_settings::{ExportSettings, Format, Include};
use rawmakase_interop::presets::find_preset;
use rawmakase_interop::raw_defaults::{DevelopDefaults, RawDefaults};
use rawmakase_interop::xmp::{self, Preset as XmpPreset};
use rawmakase_model::camera_data::{CameraImage, Decode as RawDecode, Demosaic, Metadata, Source};
use rawmakase_model::camera_profiles::{CameraProfile, ProfileLibrary, ProfileSnapshot};
use rawmakase_model::color::OutputSpace;
use rawmakase_model::color::hdr_output::{HdrGamut, HdrOutput, HdrTransfer};
use rawmakase_model::lens::lensfun::installed::Handle as LensfunHandle;
use rawmakase_model::model::masks::{bitmap_refs, depth_refs};
use rawmakase_model::model::recipe::Recipe;
use rawmakase_model::model::retouch::patch_ids;
use rawmakase_model::model::saved_format;
use rawmakase_model::storage;
use rawmakase_s3::{S3Client, S3Error, UploadReceipt, WritePolicy};
use rawmakase_upscale as ai_upscale;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Maximum inline or local-file recipe/XMP size accepted during capture (8 MiB).
const MAX_EDIT_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum camera profile file size accepted during capture (same limit as
/// `rawmakase-model`'s profile loader).
const MAX_PROFILE_BYTES: u64 = rawmakase_model::camera_profiles::catalogue::MAX_BYTES;
/// Default maximum S3 source download size (512 MiB).
pub const DEFAULT_MAX_S3_SOURCE_BYTES: u64 = 512 * 1024 * 1024;

/// Named administrator-configured S3 clients.
///
/// Requests only name a profile and object key; endpoints, buckets, capability
/// flags, and credentials remain inside this registry.
#[derive(Clone, Debug, Default)]
pub struct S3ProfileRegistry {
    clients: BTreeMap<String, Arc<S3Client>>,
}

impl S3ProfileRegistry {
    /// Registers a validated [`S3Client`] under its profile name.
    pub fn insert(&mut self, client: S3Client) -> Result<()> {
        let name = client.profile().name.clone();
        ensure!(
            !self.clients.contains_key(&name),
            "duplicate S3 profile name {name:?}"
        );
        self.clients.insert(name, Arc::new(client));
        Ok(())
    }

    /// Looks up a configured profile by name.
    pub fn get(&self, name: &str) -> Option<&Arc<S3Client>> {
        self.clients.get(name)
    }

    /// Number of configured S3 profiles.
    pub fn len(&self) -> usize {
        self.clients.len()
    }

    /// Whether no S3 profiles are configured.
    pub fn is_empty(&self) -> bool {
        self.clients.is_empty()
    }
}

/// Immutable snapshot of all external profile/lens/default libraries captured
/// once so execution never reads mutable global or desktop state.
#[derive(Clone)]
pub struct AssetSnapshot {
    /// Materialized in-memory camera profiles (DCPs and XMP looks).
    pub camera_profiles: ProfileSnapshot,
    /// Materialized in-memory LCP lens profiles (`Profiles::fixed`).
    pub lenses: LensProfiles,
    /// Frozen Lensfun database (`Handle::Given`).
    pub lensfun: LensfunHandle,
    /// Server-configured raw defaults with referenced presets loaded by
    /// content and `lensfun` frozen.
    pub raw_defaults: DevelopDefaults,
    /// Deterministic SHA-256 digest of `lenses`.
    pub lcp_digest: String,
    /// Deterministic digest of `lensfun` (`<version>:<sha256>` or `"none"`).
    pub lensfun_digest: String,
    /// Deterministic SHA-256 digest of `raw_defaults` settings and preset content.
    pub raw_defaults_digest: String,
}

impl fmt::Debug for AssetSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssetSnapshot")
            .field("camera_profiles", &self.camera_profiles.content_digest())
            .field("lcp_digest", &self.lcp_digest)
            .field("lensfun_digest", &self.lensfun_digest)
            .field("raw_defaults_digest", &self.raw_defaults_digest)
            .finish()
    }
}

impl AssetSnapshot {
    /// Captures all camera profiles, LCP lens profiles, Lensfun database, and
    /// explicit server raw defaults from `data_dirs` into immutable in-memory
    /// values.
    ///
    /// Never reads `session.json` or any desktop preference file.
    pub fn capture(data_dirs: &[PathBuf], raw_defaults: RawDefaults) -> Self {
        let camera_profiles = ProfileLibrary::in_data_dirs(data_dirs).snapshot();
        let lenses = LensProfiles::in_data_dirs(data_dirs).snapshot();
        let lcp_digest = lenses.current().content_digest();
        let lensfun = data_dirs
            .first()
            .map_or_else(LensfunHandle::none, |data| {
                LensfunHandle::installed_in(rawmakase_model::lens::lensfun::installed::dir_in(data))
            })
            .snapshot();
        let lensfun_digest = match lensfun.get() {
            Some(installed) => format!(
                "{}:{}",
                installed.manifest.version, installed.manifest.sha256
            ),
            None => "none".to_string(),
        };
        let develop_defaults =
            DevelopDefaults::with_presets(raw_defaults, find_preset).with_lensfun(lensfun.clone());
        let raw_defaults_digest = digest_raw_defaults(&develop_defaults);
        Self {
            camera_profiles,
            lenses,
            lensfun,
            raw_defaults: develop_defaults,
            lcp_digest,
            lensfun_digest,
            raw_defaults_digest,
        }
    }

    /// Empty snapshot with built-in profiles only and Adobe Default raw defaults.
    pub fn empty() -> Self {
        Self::capture(&[], RawDefaults::default())
    }
}

fn digest_raw_defaults(defaults: &DevelopDefaults) -> String {
    let mut h = Sha256::new();
    h.update(b"rawmakase-raw-defaults-v1\0");
    let settings_json = serde_json::to_string(defaults.settings()).unwrap_or_default();
    h.update((settings_json.len() as u64).to_le_bytes());
    h.update(settings_json.as_bytes());
    let mut presets: Vec<&XmpPreset> = defaults.presets().iter().collect();
    presets.sort_by(|a, b| a.id.cmp(&b.id));
    h.update((presets.len() as u64).to_le_bytes());
    for preset in presets {
        let repr = format!("{preset:?}");
        h.update((repr.len() as u64).to_le_bytes());
        h.update(repr.as_bytes());
    }
    hex_digest(h.finalize())
}

/// Build and rendering backend identity captured with a job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildIdentity {
    /// RAWmakase crate/engine version.
    pub version: String,
    /// Build identifier (binary fingerprint or configured build tag).
    pub build_id: String,
    /// Whether GPU export rendering is enabled.
    pub gpu: bool,
}

/// Captured AI Denoise model identity (present only when AI Denoise is active).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiDenoiseIdentity {
    /// Pinned model contract ID (`RAWNIND.id`).
    pub model_id: String,
    /// Pinned model contract version (`RAWNIND.version`).
    pub model_version: u32,
    /// Pinned ONNX model SHA-256 digest (`RAWNIND.model.sha256`).
    pub model_sha256: String,
    /// Selected execution provider name.
    pub provider: String,
}

impl AiDenoiseIdentity {
    /// Captures the pinned AI Denoise model identity for `provider`.
    pub fn current(provider: Provider) -> Self {
        Self {
            model_id: RAWNIND.id.to_string(),
            model_version: RAWNIND.version,
            model_sha256: RAWNIND.model.sha256.to_string(),
            provider: provider.name().to_string(),
        }
    }
}

/// Captured AI Upscale model identity (present only when AI Upscale is active).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiUpscaleIdentity {
    /// Pinned model contract ID (`SPAN_X2.id`).
    pub model_id: String,
    /// Pinned model contract version (`SPAN_X2.version`).
    pub model_version: u32,
    /// Pinned ONNX model SHA-256 digest (`SPAN_X2.model.sha256`).
    pub model_sha256: String,
    /// Selected execution provider name.
    pub provider: String,
}

impl AiUpscaleIdentity {
    /// Captures the pinned AI Upscale model identity for `provider`.
    pub fn current(provider: Provider) -> Self {
        Self {
            model_id: SPAN_X2.id.to_string(),
            model_version: SPAN_X2.version,
            model_sha256: SPAN_X2.model.sha256.to_string(),
            provider: provider.name().to_string(),
        }
    }
}

/// Photo input source in a [`RenderRequest`].
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceSpec {
    /// Local file path strictly under an allow-listed `--allow-root` directory.
    Local { path: PathBuf },
    /// S3 object referenced by administrator-defined profile name and key.
    S3 {
        profile: String,
        key: String,
        /// Optional expected ETag to verify at capture time (in addition to
        /// `HEAD` capture and `If-Match` read during execution).
        #[serde(default)]
        etag: Option<String>,
    },
}

/// Export destination in a [`RenderRequest`].
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DestinationSpec {
    /// Local file path strictly under an allow-listed output root.
    Local { path: PathBuf },
    /// S3 object referenced by administrator-defined profile name and key.
    S3 { profile: String, key: String },
}

/// Text payload provided either inline or via an allow-listed local file path.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum TextInput {
    /// Local file path under an allow-listed input root.
    Path { path: PathBuf },
    /// Inline UTF-8 text (recipe JSON or XMP XML).
    Inline { inline: String },
}

/// Camera profile payload provided via an allow-listed path or inline base64.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ProfileInput {
    /// Local `.dcp` or `.xmp` profile path under an allow-listed input root.
    Path { path: PathBuf },
    /// Inline base64-encoded `.dcp` or `.xmp` profile bytes.
    Inline { ext: String, base64: String },
}

/// HDR transfer option in a JSON [`RenderRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HdrTransferSpec {
    Pq,
    Hlg,
    Linear,
    GainMap,
}

/// HDR gamut option in a JSON [`RenderRequest`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HdrGamutSpec {
    #[default]
    Rec2020,
    DisplayP3,
    Rec709,
}

/// Render job request accepted by both HTTP (`rawmakase-cli serve`) and stdin
/// worker (`rawmakase-cli worker`) modes.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RenderRequest {
    /// Optional caller-supplied correlation identifier echoed in the response.
    #[serde(default)]
    pub id: Option<String>,
    /// Input photo source (local under allow-root, or S3 profile + key).
    pub source: SourceSpec,
    /// Output destination (local under allow-output-root, or S3 profile + key).
    pub destination: DestinationSpec,
    /// Optional native JSON recipe or preset (inline or local path). Cannot be
    /// combined with `sidecar`.
    #[serde(default)]
    pub recipe: Option<TextInput>,
    /// Optional XMP photo sidecar (inline or local path), read under
    /// photo-settings rules over Adobe Default regardless of path or
    /// `photoshop:SidecarForExtension`. Cannot be combined with `recipe`.
    #[serde(default)]
    pub sidecar: Option<TextInput>,
    /// Optional XMP develop preset applied over the base edit.
    #[serde(default)]
    pub xmp: Option<TextInput>,
    /// Optional explicit camera profile (`.dcp` or `.xmp` look).
    #[serde(default)]
    pub profile: Option<ProfileInput>,
    /// Optional Exposure override (`-8.0..=8.0`). Cannot be combined with `auto`.
    #[serde(default)]
    pub exposure: Option<f32>,
    /// Apply Auto White Balance before `auto`.
    #[serde(default)]
    pub auto_wb: bool,
    /// Apply Auto Tone. Cannot be combined with `exposure`.
    #[serde(default)]
    pub auto: bool,
    /// Optional long-edge resize limit in pixels (never enlarges).
    #[serde(default)]
    pub max_edge: Option<u32>,
    /// SDR output color space: `"srgb"`, `"adobe-rgb"`, or `"prophoto"`.
    #[serde(default)]
    pub color_space: Option<String>,
    /// Optional HDR export transfer (`"pq"`, `"hlg"`, `"linear"`, `"gain-map"`).
    #[serde(default)]
    pub hdr_export: Option<HdrTransferSpec>,
    /// Optional HDR gamut (`"rec2020"`, `"display-p3"`, `"rec709"`).
    #[serde(default)]
    pub hdr_gamut: Option<HdrGamutSpec>,
    /// JPEG quality (`1..=100`, default 92).
    #[serde(default)]
    pub quality: Option<u8>,
    /// Lossy JPEG XL quality (`1..=100`; lossless when omitted).
    #[serde(default)]
    pub jxl_quality: Option<u8>,
    /// JPEG file size cap in K (1000 bytes).
    #[serde(default)]
    pub size_limit: Option<u32>,
    /// Whether to overwrite an existing destination file/object. Defaults to
    /// `false` (no-clobber).
    #[serde(default)]
    pub overwrite: bool,
}

/// Captured source identity carried by a [`CapturedJob`].
#[derive(Clone, Debug)]
pub enum CapturedSource {
    /// Local input opened under allow-listed roots with symlinks refused.
    Local {
        opened: Arc<OpenedLocalFile>,
        /// A private copy of the opened file's bytes, made at capture and
        /// checked against `opened.identity`: execution renders this copy, so
        /// a file rewritten after capture cannot change what the job renders.
        staged: Arc<tempfile::TempPath>,
        /// Content identity of `staged` on disk (used for `ExportPhoto.file`
        /// so AI Denoise / AI Upscale identity checks compare against `staged`).
        staged_identity: storage::Identity,
        /// SHA-256 of `staged`: the source's identity in the digests.
        sha256: String,
        /// Photo dimensions probed before queueing (`width`, `height`, `is_raw`).
        width: u32,
        height: u32,
        is_raw: bool,
    },
    /// S3 source captured with its ETag via `HEAD` before queueing.
    S3 {
        profile: String,
        endpoint: String,
        bucket: String,
        key: String,
        etag: String,
        content_length: Option<u64>,
        extension: String,
        is_raw: bool,
    },
}

/// Captured XMP preset bytes and parsed value.
#[derive(Clone, Debug)]
pub struct CapturedXmp {
    pub preset: XmpPreset,
    pub sha256: String,
}

/// Captured explicit camera profile file bytes.
#[derive(Clone, Debug)]
pub struct CapturedProfileBytes {
    pub ext: String,
    pub bytes: Arc<[u8]>,
    pub sha256: String,
}

/// Captured edit intent carried by a [`CapturedJob`].
#[derive(Clone, Debug)]
pub struct CapturedEdit {
    /// Explicit base recipe parsed and validated before queueing, or `None` to
    /// start from `assets.raw_defaults`.
    pub base_recipe: Option<Box<Recipe>>,
    /// Canonical JSON digest of `base_recipe`, when present.
    pub base_recipe_sha256: Option<String>,
    /// Optional XMP photo sidecar captured by content (always parsed with
    /// `photo_settings = true`, applied over Adobe Default).
    pub sidecar: Option<CapturedXmp>,
    /// Optional XMP preset captured by content.
    pub xmp: Option<CapturedXmp>,
    /// Optional explicit camera profile captured by content.
    pub explicit_profile: Option<CapturedProfileBytes>,
    pub exposure: Option<f32>,
    pub auto_wb: bool,
    pub auto: bool,
}

/// Captured destination carried by a [`CapturedJob`].
#[derive(Clone, Debug)]
pub enum CapturedDestination {
    Local(ValidatedOutputPath),
    S3 {
        profile: String,
        endpoint: String,
        bucket: String,
        key: String,
    },
}

/// Captured output specification carried by a [`CapturedJob`].
#[derive(Clone, Debug)]
pub struct CapturedOutput {
    pub format: Format,
    pub settings: ExportSettings,
    pub write_policy: WritePolicy,
    pub destination: CapturedDestination,
}

/// Immutable job captured once before queueing.
///
/// Execution reads ONLY from this struct (plus the execution backend / S3
/// client matching the captured profile name) and never re-reads mutable
/// desktop/global state or re-opens user-supplied local paths.
#[derive(Clone, Debug)]
pub struct CapturedJob {
    /// Optional caller correlation id.
    pub request_id: Option<String>,
    /// Captured input source identity (open local handle or S3 bucket/key/ETag).
    pub source: CapturedSource,
    /// Captured edit recipe/preset/profile inputs.
    pub edit: CapturedEdit,
    /// Immutable snapshot of camera profiles, LCP, Lensfun, and raw defaults.
    pub assets: Arc<AssetSnapshot>,
    /// Captured AI Denoise model identity when AI Denoise is active.
    pub ai_denoise: Option<AiDenoiseIdentity>,
    /// Captured AI Upscale model identity when AI Upscale is active.
    pub ai_upscale: Option<AiUpscaleIdentity>,
    /// Captured build/engine version identity.
    pub build: BuildIdentity,
    /// Validated output specification and destination.
    pub output: CapturedOutput,
    /// Estimated peak memory in bytes used for hard-limit reservation.
    pub estimated_memory_bytes: u64,
    /// Deterministic SHA-256 digest of all inputs determining the rendered
    /// pixels (ideal for render deduplication / caching).
    pub render_digest: String,
    /// Deterministic SHA-256 digest of the entire job including destination
    /// and write policy.
    pub job_digest: String,
}

/// Typed capture-time refusal before a job is queued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureError {
    /// Request JSON or options are invalid.
    InvalidRequest(String),
    /// Local path violated allow-root, traversal, or symlink policy.
    UnsafePath(String),
    /// Recipe references raster mask bitmaps, generated retouch patches, or
    /// sparse film dust maps not carried by the job.
    UncarriedMaskAssets {
        bitmap_count: usize,
        patch_count: usize,
        dust_map_count: usize,
    },
    /// Recipe contains active extension filters not carried by headless server/worker jobs.
    UncarriedExtensionFilters { filter_count: usize },
    /// Destination already exists under no-clobber, or S3 profile lacks
    /// `If-None-Match: *` capability required for no-clobber.
    DestinationConflict(String),
    /// S3 profile lacks required capability (refused at configuration/capture).
    UnsupportedCapability(String),
    /// AI Denoise is required by the recipe but its model is not installed.
    MissingModel(String),
    /// Job's estimated memory exceeds the server's hard memory limit.
    MemoryLimitExceeded { required: u64, limit: u64 },
    /// S3 source ETag did not match or source object was missing.
    StaleOrMissingSource(String),
    /// Cancelled during capture.
    Cancelled,
    /// Other capture-time I/O or transport error.
    Failed(String),
}

impl CaptureError {
    /// HTTP status code matching this capture-time refusal.
    pub fn http_status(&self) -> u16 {
        match self {
            Self::InvalidRequest(_) | Self::UnsupportedCapability(_) => 400,
            Self::UnsafePath(_) => 403,
            Self::DestinationConflict(_) => 409,
            Self::StaleOrMissingSource(_) => 412,
            Self::UncarriedMaskAssets { .. }
            | Self::UncarriedExtensionFilters { .. }
            | Self::MissingModel(_) => 422,
            Self::Cancelled => 499,
            Self::MemoryLimitExceeded { .. } => 507,
            Self::Failed(_) => 500,
        }
    }

    /// Stable machine-readable error code for JSON responses.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::UnsafePath(_) => "unsafe_path",
            Self::UncarriedMaskAssets { .. } => "uncarried_mask_assets",
            Self::UncarriedExtensionFilters { .. } => "uncarried_extension_filters",
            Self::DestinationConflict(_) => "destination_conflict",
            Self::UnsupportedCapability(_) => "unsupported_capability",
            Self::MissingModel(_) => "missing_model",
            Self::MemoryLimitExceeded { .. } => "memory_limit_exceeded",
            Self::StaleOrMissingSource(_) => "stale_or_missing_source",
            Self::Cancelled => "cancelled",
            Self::Failed(_) => "capture_failed",
        }
    }
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(m) => write!(f, "invalid request: {m}"),
            Self::UnsafePath(m) => write!(f, "unsafe local path: {m}"),
            Self::UncarriedMaskAssets {
                bitmap_count,
                patch_count,
                dust_map_count,
            } => write!(
                f,
                "recipe requires uncarried raster assets ({bitmap_count} raster mask(s), {patch_count} generated retouch patch(es), {dust_map_count} film dust map(s)), which headless jobs do not carry"
            ),
            Self::UncarriedExtensionFilters { filter_count } => write!(
                f,
                "recipe uses {filter_count} active extension filter(s), which headless serve/worker jobs do not carry"
            ),
            Self::DestinationConflict(m) => write!(f, "destination conflict: {m}"),
            Self::UnsupportedCapability(m) => write!(f, "unsupported capability: {m}"),
            Self::MissingModel(m) => write!(f, "missing AI model: {m}"),
            Self::MemoryLimitExceeded { required, limit } => write!(
                f,
                "job requires {:.1} MiB, exceeding hard memory limit of {:.1} MiB",
                *required as f64 / (1024.0 * 1024.0),
                *limit as f64 / (1024.0 * 1024.0)
            ),
            Self::StaleOrMissingSource(m) => write!(f, "source unavailable or stale: {m}"),
            Self::Cancelled => f.write_str("job capture cancelled"),
            Self::Failed(m) => write!(f, "job capture failed: {m}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Static configuration needed to capture a [`RenderRequest`] into a
/// [`CapturedJob`].
pub struct CaptureContext<'a> {
    pub input_roots: &'a AllowedRoots,
    pub output_roots: &'a AllowedRoots,
    pub s3: &'a S3ProfileRegistry,
    pub assets: Arc<AssetSnapshot>,
    pub build: BuildIdentity,
    pub memory: &'a MemoryLimiter,
    pub ai_denoise_model_dir: Option<&'a Path>,
    pub ai_denoise_provider: Provider,
    pub ai_upscale_model_dir: Option<&'a Path>,
    pub ai_upscale_provider: Provider,
    pub staging_dir: &'a Path,
}

/// Predicts whether `base_recipe` layered with `sidecar` and `xmp` will render
/// AI Denoise.
///
/// Mirrors [`XmpPreset::apply`]: AI Denoise renders if and only if the final
/// `ai_denoise` setting is enabled with Amount > 0 and the Detail panel ends
/// up on (from `xmp`'s `EnableDetail` switch when set, else `sidecar`'s, else
/// `base_recipe`'s). An unreadable `EnableDetail` value is treated
/// conservatively as on (and `apply` will reject it).
fn predicts_ai_denoise(
    base_recipe: Option<&Recipe>,
    default_preset: Option<&XmpPreset>,
    sidecar: Option<&CapturedXmp>,
    xmp: Option<&CapturedXmp>,
) -> bool {
    use rawmakase_model::model::panels::{Panel, PanelState};
    let ai_on = if xmp.is_some_and(|x| x.preset.ai_upscale()) {
        false
    } else if let Some(amount) = xmp.and_then(|x| x.preset.ai_denoise_amount()) {
        amount > 0.0
    } else if sidecar.is_some_and(|s| s.preset.ai_upscale()) {
        false
    } else if let Some(amount) = sidecar.and_then(|s| s.preset.ai_denoise_amount()) {
        amount > 0.0
    } else if let Some(base) = base_recipe {
        base.ai_denoise.renders()
    } else if default_preset.is_some_and(|p| p.ai_upscale()) {
        false
    } else if let Some(amount) = default_preset.and_then(|p| p.ai_denoise_amount()) {
        amount > 0.0
    } else {
        false
    };
    if !ai_on {
        return false;
    }
    for layer in [
        xmp.map(|c| &c.preset),
        sidecar.map(|c| &c.preset),
        base_recipe.is_none().then_some(default_preset).flatten(),
    ]
    .into_iter()
    .flatten()
    {
        match layer.panel_state(Panel::Detail) {
            Ok(Some(state)) => return state == PanelState::On,
            Err(_) => return true,
            Ok(None) => {}
        }
    }
    base_recipe.is_none_or(|r| r.panels.state(Panel::Detail) == PanelState::On)
}

/// Predicts whether `base_recipe` (or a master raw-default preset when neither
/// `base_recipe` nor `sidecar` is present on a RAW) layered with `sidecar` and
/// `xmp` will render AI Upscale.
///
/// Mirrors [`XmpPreset::apply`]: AI Upscale renders if and only if the final
/// `ai_upscale` setting is enabled and the Detail panel ends up on.
fn predicts_ai_upscale(
    base_recipe: Option<&Recipe>,
    default_preset: Option<&XmpPreset>,
    sidecar: Option<&CapturedXmp>,
    xmp: Option<&CapturedXmp>,
) -> bool {
    use rawmakase_model::model::panels::{Panel, PanelState};
    let ai_on = if xmp.is_some_and(|x| x.preset.ai_upscale()) {
        true
    } else if xmp.and_then(|x| x.preset.ai_denoise_amount()).is_some() {
        false
    } else if sidecar.is_some_and(|s| s.preset.ai_upscale()) {
        true
    } else if sidecar.and_then(|s| s.preset.ai_denoise_amount()).is_some() {
        false
    } else if let Some(base) = base_recipe {
        base.ai_upscale.renders()
    } else {
        default_preset.is_some_and(|p| p.ai_upscale())
    };
    if !ai_on {
        return false;
    }
    for layer in [
        xmp.map(|c| &c.preset),
        sidecar.map(|c| &c.preset),
        base_recipe.is_none().then_some(default_preset).flatten(),
    ]
    .into_iter()
    .flatten()
    {
        match layer.panel_state(Panel::Detail) {
            Ok(Some(state)) => return state == PanelState::On,
            Err(_) => return true,
            Ok(None) => {}
        }
    }
    base_recipe.is_none_or(|r| r.panels.state(Panel::Detail) == PanelState::On)
}

/// The unconditional master raw-default XMP preset that applies to a RAW with no
/// explicit base recipe or sidecar, when no camera or picture-style overrides can
/// replace it.
fn master_raw_default_preset<'a>(
    assets: &'a AssetSnapshot,
    source: &CapturedSource,
    edit: &CapturedEdit,
) -> Option<&'a XmpPreset> {
    if edit.base_recipe.is_some() || edit.sidecar.is_some() {
        return None;
    }
    let is_raw = match source {
        CapturedSource::Local { is_raw, .. } => *is_raw,
        CapturedSource::S3 { .. } => false,
    };
    if !is_raw {
        return None;
    }
    let settings = assets.raw_defaults.settings();
    if settings.camera_overrides || !settings.styles.is_empty() {
        return None;
    }
    let rawmakase_interop::raw_defaults::DefaultChoice::Preset { id, .. } = &settings.master else {
        return None;
    };
    assets.raw_defaults.presets().iter().find(|p| p.id == *id)
}

/// Whether `base_recipe` heals a film scan's dust from its infrared plane. An XMP
/// never carries Infrared Dust Removal, and applying one keeps the base recipe's.
fn heals_infrared_dust(base_recipe: Option<&Recipe>) -> bool {
    base_recipe.is_some_and(|r| r.infrared_dust.enabled)
}

/// Checks that `recipe` references no raster mask bitmaps, generated retouch
/// patches, sparse film dust maps, or active extension filters (none of which a headless job carries).
pub fn validate_no_uncarried_mask_assets(recipe: &Recipe) -> Result<(), CaptureError> {
    let bitmap_count = bitmap_refs(&recipe.masks).count() + depth_refs(&recipe.masks).count();
    let patch_count = patch_ids(&recipe.retouch).count();
    let dust_map_count = usize::from(recipe.film_dust.asset.is_some());
    if bitmap_count > 0 || patch_count > 0 || dust_map_count > 0 {
        return Err(CaptureError::UncarriedMaskAssets {
            bitmap_count,
            patch_count,
            dust_map_count,
        });
    }
    if recipe.has_active_filters() {
        let rendered = recipe.as_rendered();
        let filter_count = rendered.filters.iter().filter(|f| f.enabled).count()
            + rendered
                .masks
                .iter()
                .filter(|m| !m.hidden && !m.components.is_empty() && m.amount > 0.)
                .map(|m| m.filters.iter().filter(|f| f.enabled).count())
                .sum::<usize>();
        return Err(CaptureError::UncarriedExtensionFilters {
            filter_count: filter_count.max(1),
        });
    }
    Ok(())
}

/// Captures `request` once before queueing into an immutable [`CapturedJob`].
pub fn capture_job(
    request: &RenderRequest,
    ctx: &CaptureContext<'_>,
    cancel: Cancel<'_>,
) -> Result<CapturedJob, CaptureError> {
    if cancel.is_cancelled() {
        return Err(CaptureError::Cancelled);
    }

    // 1. Validate mutually exclusive edit options.
    if request.auto && request.exposure.is_some() {
        return Err(CaptureError::InvalidRequest(
            "auto cannot be combined with exposure".into(),
        ));
    }
    if let Some(e) = request.exposure
        && (!e.is_finite() || !(-8.0..=8.0).contains(&e))
    {
        return Err(CaptureError::InvalidRequest(format!(
            "exposure {e} must be finite and within -8.0..=8.0"
        )));
    }
    if request.jxl_quality.is_some() && request.quality.is_some() {
        return Err(CaptureError::InvalidRequest(
            "quality and jxl_quality cannot both be set".into(),
        ));
    }
    if request.sidecar.is_some() && request.recipe.is_some() {
        return Err(CaptureError::InvalidRequest(
            "sidecar and recipe cannot both be set".into(),
        ));
    }
    if request.max_edge == Some(0) {
        return Err(CaptureError::InvalidRequest(
            "max_edge must be greater than 0 when set".into(),
        ));
    }

    // 2. Validate destination, format, color space, HDR, and no-clobber capability.
    let output = capture_output(request, ctx)?;

    // 3. Capture source identity first (local safe open + canonical path under
    //    allow-roots, or S3 HEAD + ETag) so edit capture never touches unvalidated paths.
    let source = capture_source(&request.source, ctx, cancel)?;
    let local_source_path = match &source {
        CapturedSource::Local { opened, .. } => Some(opened.path.as_path()),
        CapturedSource::S3 { .. } => None,
    };

    // 4. Parse and validate explicit recipe / XMP / profile inputs by content.
    let edit = capture_edit(request, local_source_path, ctx, cancel)?;

    // If we already have a base recipe, check HDR compatibility and AI Denoise before queueing.
    if let Some(recipe) = &edit.base_recipe
        && output.settings.hdr.is_some()
        && !recipe.hdr.is_active()
        && edit.xmp.is_none()
    {
        return Err(CaptureError::InvalidRequest(
            "HDR export requested, but the recipe has HDR off".into(),
        ));
    }

    let default_preset = master_raw_default_preset(&ctx.assets, &source, &edit);
    let recipe_uses_ai = predicts_ai_denoise(
        edit.base_recipe.as_deref(),
        default_preset,
        edit.sidecar.as_ref(),
        edit.xmp.as_ref(),
    );
    let ai_denoise = if recipe_uses_ai {
        let model_dir = ctx.ai_denoise_model_dir.ok_or_else(|| {
            CaptureError::MissingModel(
                "AI Denoise is on but no model directory is configured".into(),
            )
        })?;
        if !ai_denoise::pack::is_installed_in(model_dir) {
            return Err(CaptureError::MissingModel(
                "AI Denoise is on but its model is not installed".into(),
            ));
        }
        Some(AiDenoiseIdentity::current(ctx.ai_denoise_provider))
    } else {
        None
    };

    let recipe_uses_upscale = predicts_ai_upscale(
        edit.base_recipe.as_deref(),
        default_preset,
        edit.sidecar.as_ref(),
        edit.xmp.as_ref(),
    );
    let ai_upscale = if recipe_uses_upscale {
        let model_dir = ctx.ai_upscale_model_dir.ok_or_else(|| {
            CaptureError::MissingModel(
                "AI Upscale is on but no model directory is configured".into(),
            )
        })?;
        if !ai_upscale::pack::is_installed_in(model_dir) {
            return Err(CaptureError::MissingModel(
                "AI Upscale is on but its model is not installed".into(),
            ));
        }
        Some(AiUpscaleIdentity::current(ctx.ai_upscale_provider))
    } else {
        None
    };

    // 5. Estimate peak memory and verify it can fit within the hard memory limit.
    let estimated_memory_bytes = match &source {
        CapturedSource::Local {
            width,
            height,
            is_raw,
            ..
        } => estimate_job_bytes(&MemoryEstimateInput {
            width: *width,
            height: *height,
            is_raw: *is_raw,
            long_edge: request.max_edge,
            format: output.format,
            hdr: output.settings.hdr,
            ai_denoise: ai_denoise.is_some(),
            ai_upscale: ai_upscale.is_some(),
            infrared_dust: heals_infrared_dust(edit.base_recipe.as_deref()),
        }),
        CapturedSource::S3 {
            content_length,
            is_raw,
            ..
        } => estimate_provisional_s3_bytes(
            *content_length,
            *is_raw,
            request.max_edge,
            output.format,
            output.settings.hdr,
            ai_denoise.is_some(),
            ai_upscale.is_some(),
            heals_infrared_dust(edit.base_recipe.as_deref()),
        ),
    };
    ctx.memory
        .check_fits_limit(estimated_memory_bytes)
        .map_err(|e| match e {
            ReserveError::ExceedsHardLimit { required, limit } => {
                CaptureError::MemoryLimitExceeded { required, limit }
            }
            other => CaptureError::Failed(other.to_string()),
        })?;

    // 6. Compute deterministic content digests from the captured inputs.
    let (render_digest, job_digest) = compute_digests(
        &source,
        &edit,
        &ctx.assets,
        ai_denoise.as_ref(),
        ai_upscale.as_ref(),
        &ctx.build,
        &output,
    );

    Ok(CapturedJob {
        request_id: request.id.clone(),
        source,
        edit,
        assets: Arc::clone(&ctx.assets),
        ai_denoise,
        ai_upscale,
        build: ctx.build.clone(),
        output,
        estimated_memory_bytes,
        render_digest,
        job_digest,
    })
}

fn capture_output(
    request: &RenderRequest,
    ctx: &CaptureContext<'_>,
) -> Result<CapturedOutput, CaptureError> {
    let write_policy = if request.overwrite {
        WritePolicy::Overwrite
    } else {
        WritePolicy::NoClobber
    };
    let (destination, format_path) = match &request.destination {
        DestinationSpec::Local { path } => {
            let validated = ctx
                .output_roots
                .validate_output(path)
                .map_err(|e| CaptureError::UnsafePath(format!("{e:#}")))?;
            if write_policy == WritePolicy::NoClobber && validated.path().exists() {
                return Err(CaptureError::DestinationConflict(format!(
                    "destination {:?} already exists and overwrite is false",
                    validated.path().display()
                )));
            }
            let p = validated.path().to_path_buf();
            (CapturedDestination::Local(validated), p)
        }
        DestinationSpec::S3 { profile, key } => {
            let client = ctx.s3.get(profile).ok_or_else(|| {
                CaptureError::InvalidRequest(format!("unknown S3 profile {profile:?}"))
            })?;
            rawmakase_s3::validate_key(key)
                .map_err(|e| CaptureError::InvalidRequest(e.to_string()))?;
            client
                .validate_write_policy(write_policy)
                .map_err(|e| match e {
                    S3Error::UnsupportedCapability(msg) => CaptureError::UnsupportedCapability(msg),
                    other => CaptureError::InvalidRequest(other.to_string()),
                })?;
            let prof = client.profile();
            let dest = CapturedDestination::S3 {
                profile: prof.name.clone(),
                endpoint: prof.endpoint.clone(),
                bucket: prof.bucket.clone(),
                key: key.clone(),
            };
            (dest, PathBuf::from(key))
        }
    };

    let format = Format::from_path(&format_path).ok_or_else(|| {
        CaptureError::InvalidRequest(format!(
            "destination extension must be {}",
            Format::extensions_listed()
        ))
    })?;

    if request.jxl_quality.is_some() && format != Format::Jxl {
        return Err(CaptureError::InvalidRequest(
            "jxl_quality is only valid for .jxl outputs".into(),
        ));
    }
    if request.quality.is_some() && format != Format::Jpeg {
        return Err(CaptureError::InvalidRequest(
            "quality is only valid for .jpg/.jpeg outputs; use jxl_quality for .jxl".into(),
        ));
    }

    let color_space = match request.color_space.as_deref() {
        Some(name) => OutputSpace::from_name(name).ok_or_else(|| {
            CaptureError::InvalidRequest(format!(
                "unknown color_space {name:?}; use srgb, adobe-rgb or prophoto"
            ))
        })?,
        None => OutputSpace::Srgb,
    };

    let hdr = request.hdr_export.map(|transfer| HdrOutput {
        transfer: match transfer {
            HdrTransferSpec::Pq => HdrTransfer::Pq,
            HdrTransferSpec::Hlg => HdrTransfer::Hlg,
            HdrTransferSpec::Linear => HdrTransfer::Linear,
            HdrTransferSpec::GainMap => HdrTransfer::default(),
        },
        gamut: match request.hdr_gamut.unwrap_or_default() {
            HdrGamutSpec::Rec2020 => HdrGamut::Rec2020,
            HdrGamutSpec::DisplayP3 => HdrGamut::DisplayP3,
            HdrGamutSpec::Rec709 => HdrGamut::Rec709,
        },
        gain_map: matches!(transfer, HdrTransferSpec::GainMap),
    });

    if let Some(encoding) = hdr {
        Format::check_hdr(format, encoding)
            .map_err(|e| CaptureError::InvalidRequest(format!("{e:#}")))?;
    } else {
        format
            .supports(color_space)
            .map_err(|e| CaptureError::InvalidRequest(format!("{e:#}")))?;
    }

    let quality = request
        .jxl_quality
        .or(request.quality)
        .unwrap_or_else(|| ExportSettings::default().quality);
    if !(1..=100).contains(&quality) {
        return Err(CaptureError::InvalidRequest(
            "quality must be in 1..=100".into(),
        ));
    }

    let mut settings = ExportSettings {
        quality,
        jxl_lossy: request.jxl_quality.is_some(),
        limit_size: request.size_limit.is_some(),
        resize: request.max_edge.is_some(),
        include: Include::Custom,
        capture: true,
        location: true,
        develop: false,
        descriptive: false,
        ..Default::default()
    };
    if let Some(limit) = request.size_limit {
        let max = rawmakase_interop::export_settings::SIZE_LIMIT_MAX;
        if !(1..=max).contains(&limit) {
            return Err(CaptureError::InvalidRequest(format!(
                "size_limit must be in 1..={max}"
            )));
        }
        settings.size_limit = limit;
    }
    if let Some(edge) = request.max_edge {
        settings.fit = rawmakase_interop::export_settings::Fit::long_edge(edge);
    }
    settings.choose_format(format);
    settings.choose_color_space(color_space);
    settings.choose_hdr(hdr);
    settings
        .check_output()
        .and_then(|()| settings.options().validate())
        .map_err(|e| CaptureError::InvalidRequest(format!("{e:#}")))?;

    Ok(CapturedOutput {
        format,
        settings,
        write_policy,
        destination,
    })
}

fn read_text_input(
    input: &TextInput,
    roots: &AllowedRoots,
    cancel: Cancel<'_>,
) -> Result<(String, PathBuf), CaptureError> {
    match input {
        TextInput::Inline { inline } => {
            if inline.len() as u64 > MAX_EDIT_BYTES {
                return Err(CaptureError::InvalidRequest(
                    "inline recipe/XMP exceeds 8 MiB limit".into(),
                ));
            }
            Ok((inline.clone(), PathBuf::from("inline")))
        }
        TextInput::Path { path } => {
            let opened = roots
                .open_input(path)
                .map_err(|e| CaptureError::UnsafePath(format!("{e:#}")))?;
            let bytes = opened
                .read_all_bounded(MAX_EDIT_BYTES, cancel)
                .map_err(|e| CaptureError::Failed(format!("{e:#}")))?;
            let text = String::from_utf8(bytes).map_err(|e| {
                CaptureError::InvalidRequest(format!(
                    "file {:?} is not valid UTF-8: {e}",
                    path.display()
                ))
            })?;
            Ok((text, opened.path))
        }
    }
}

fn parse_recipe_text(text: &str) -> Result<Recipe, CaptureError> {
    // Support both raw saved_format Recipe JSON and native preset envelope JSON
    // (`{"schema": ..., "recipe": ..., "masks": [...]}`).
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| CaptureError::InvalidRequest(format!("invalid recipe JSON: {e}")))?;
    let recipe = if value.get("recipe").is_some() {
        let mut migrated = value;
        saved_format::migrate_recipe(&mut migrated)
            .map_err(|e| CaptureError::InvalidRequest(format!("invalid preset JSON: {e:#}")))?;
        #[derive(Deserialize)]
        struct Envelope {
            recipe: Recipe,
            #[serde(default)]
            masks: Vec<rawmakase_model::model::masks::MaskGroup>,
            #[serde(default)]
            retouch: Vec<rawmakase_model::model::retouch::RetouchOp>,
        }
        let env: Envelope = serde_json::from_value(migrated)
            .map_err(|e| CaptureError::InvalidRequest(format!("invalid preset JSON: {e}")))?;
        let mut r = env.recipe;
        if !env.masks.is_empty() {
            r.masks = env.masks;
        }
        if !env.retouch.is_empty() {
            r.retouch = env.retouch;
        }
        r
    } else {
        saved_format::from_text(text)
            .map_err(|e| CaptureError::InvalidRequest(format!("invalid recipe JSON: {e:#}")))?
    };

    // Refuse uncarried raster masks / generated retouch patches BEFORE queueing!
    validate_no_uncarried_mask_assets(&recipe)?;
    recipe
        .validate()
        .map_err(|e| CaptureError::InvalidRequest(format!("invalid recipe: {e:#}")))?;
    Ok(recipe)
}

fn capture_edit(
    request: &RenderRequest,
    local_source: Option<&Path>,
    ctx: &CaptureContext<'_>,
    cancel: Cancel<'_>,
) -> Result<CapturedEdit, CaptureError> {
    let (base_recipe, base_recipe_sha256) = match &request.recipe {
        Some(input) => {
            let (text, _) = read_text_input(input, ctx.input_roots, cancel)?;
            let recipe = parse_recipe_text(&text)?;
            let canonical = saved_format::to_text(&recipe);
            let sha = hex_digest(Sha256::digest(canonical.as_bytes()));
            (Some(Box::new(recipe)), Some(sha))
        }
        None => (None, None),
    };

    let sidecar = match &request.sidecar {
        Some(input) => {
            let (text, path) = read_text_input(input, ctx.input_roots, cancel)?;
            let preset = xmp::parse_photo_settings(&path, &text)
                .map_err(|e| CaptureError::InvalidRequest(format!("invalid XMP sidecar: {e:#}")))?;
            let sha256 = hex_digest(Sha256::digest(text.as_bytes()));
            Some(CapturedXmp { preset, sha256 })
        }
        None => None,
    };

    let xmp = match &request.xmp {
        Some(input) => {
            let (text, path) = read_text_input(input, ctx.input_roots, cancel)?;
            let is_sidecar = sidecar.is_none()
                && matches!(
                    (local_source, input),
                    (Some(photo), TextInput::Path { .. })
                        if xmp::is_sidecar_for_photo(&path, photo)
                );
            let preset = if is_sidecar {
                xmp::parse_photo_settings(&path, &text)
            } else {
                xmp::parse(&path, &text)
            }
            .map_err(|e| CaptureError::InvalidRequest(format!("invalid XMP preset: {e:#}")))?;
            let sha256 = hex_digest(Sha256::digest(text.as_bytes()));
            Some(CapturedXmp { preset, sha256 })
        }
        None => None,
    };

    let explicit_profile = match &request.profile {
        Some(ProfileInput::Path { path }) => {
            let opened = ctx
                .input_roots
                .open_input(path)
                .map_err(|e| CaptureError::UnsafePath(format!("{e:#}")))?;
            let ext = opened.extension.to_ascii_lowercase();
            if ext != "dcp" && ext != "xmp" {
                return Err(CaptureError::InvalidRequest(format!(
                    "profile {:?} must be .dcp or .xmp",
                    path.display()
                )));
            }
            let bytes = opened
                .read_all_bounded(MAX_PROFILE_BYTES, cancel)
                .map_err(|e| CaptureError::Failed(format!("{e:#}")))?;
            let sha256 = hex_digest(Sha256::digest(&bytes));
            Some(CapturedProfileBytes {
                ext,
                bytes: bytes.into(),
                sha256,
            })
        }
        Some(ProfileInput::Inline { ext, base64 }) => {
            use base64::Engine as _;
            let ext_lower = ext.to_ascii_lowercase();
            if ext_lower != "dcp" && ext_lower != "xmp" {
                return Err(CaptureError::InvalidRequest(format!(
                    "inline profile ext {ext:?} must be dcp or xmp"
                )));
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(base64.trim())
                .map_err(|e| {
                    CaptureError::InvalidRequest(format!("invalid base64 profile: {e}"))
                })?;
            if bytes.len() as u64 > MAX_PROFILE_BYTES {
                return Err(CaptureError::InvalidRequest(format!(
                    "inline profile exceeds {MAX_PROFILE_BYTES}-byte limit"
                )));
            }
            let sha256 = hex_digest(Sha256::digest(&bytes));
            Some(CapturedProfileBytes {
                ext: ext_lower,
                bytes: bytes.into(),
                sha256,
            })
        }
        None => None,
    };

    Ok(CapturedEdit {
        base_recipe,
        base_recipe_sha256,
        sidecar,
        xmp,
        explicit_profile,
        exposure: request.exposure,
        auto_wb: request.auto_wb,
        auto: request.auto,
    })
}

fn capture_source(
    spec: &SourceSpec,
    ctx: &CaptureContext<'_>,
    cancel: Cancel<'_>,
) -> Result<CapturedSource, CaptureError> {
    match spec {
        SourceSpec::Local { path } => {
            let opened = Arc::new(
                ctx.input_roots
                    .open_input(path)
                    .map_err(|e| CaptureError::UnsafePath(format!("{e:#}")))?,
            );
            // The job carries a private copy of the opened handle's bytes:
            // the user-supplied path is never opened again, and the header is
            // probed from the copy without decoding pixels before admission.
            let staged = opened.stage_into(ctx.staging_dir, cancel).map_err(|e| {
                if cancel.is_cancelled() || is_cancelled_err(&e) {
                    CaptureError::Cancelled
                } else {
                    CaptureError::Failed(format!("{e:#}"))
                }
            })?;
            let (width, height, is_raw) = probe_dimensions(&staged.file, &ctx.assets.lenses)
                .map_err(|e| {
                    CaptureError::InvalidRequest(format!("cannot read photo header: {e:#}"))
                })?;
            Ok(CapturedSource::Local {
                opened,
                staged: Arc::new(staged.file),
                staged_identity: staged.identity,
                sha256: staged.sha256,
                width,
                height,
                is_raw,
            })
        }
        SourceSpec::S3 { profile, key, etag } => {
            let client = ctx.s3.get(profile).ok_or_else(|| {
                CaptureError::InvalidRequest(format!("unknown S3 profile {profile:?}"))
            })?;
            rawmakase_s3::validate_key(key)
                .map_err(|e| CaptureError::InvalidRequest(e.to_string()))?;
            let meta = client.head_object(key, cancel).map_err(|e| match e {
                S3Error::Cancelled => CaptureError::Cancelled,
                S3Error::NotFound { .. } => {
                    CaptureError::StaleOrMissingSource(format!("S3 source {key:?} not found"))
                }
                other => CaptureError::Failed(other.to_string()),
            })?;
            if let Some(expected) = etag
                && expected.trim().trim_matches('"') != meta.etag.trim().trim_matches('"')
            {
                return Err(CaptureError::StaleOrMissingSource(format!(
                    "S3 source {key:?} ETag mismatch: expected {expected}, found {}",
                    meta.etag
                )));
            }
            let key_path = Path::new(key);
            let extension = key_path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_string();
            let is_raw = storage::is_raw(key_path);
            let prof = client.profile();
            Ok(CapturedSource::S3 {
                profile: prof.name.clone(),
                endpoint: prof.endpoint.clone(),
                bucket: prof.bucket.clone(),
                key: key.clone(),
                etag: meta.etag,
                content_length: meta.content_length,
                extension,
                is_raw,
            })
        }
    }
}

/// Probes `(width, height, is_raw)` without performing a full pixel decode of
/// rendered files or demosaicing RAW mosaics.
///
/// A RAW's header is read in pieces ([`photo::header_metadata`]); only a file
/// whose header can't be read that way is opened whole. That happens before
/// the job reserves memory, so it costs the file's size, once per capture.
fn probe_dimensions(path: &Path, lenses: &LensProfiles) -> Result<(u32, u32, bool)> {
    // The sensor's full size, as the batch export counts it.
    let raw_size = |path: &Path| -> Result<(u32, u32, bool)> {
        let m = match photo::header_metadata(path, lenses) {
            Ok(m) => m,
            Err(_) => photo::open(path, lenses)?.metadata,
        };
        Ok((m.width.max(m.raw_width), m.height.max(m.raw_height), true))
    };
    match photo::source(path) {
        Source::Raw => raw_size(path),
        Source::Rendered => match raster::dimensions(path) {
            Some((w, h)) => Ok((w, h, false)),
            // Unlisted TIFF RAW (ORI/STI) or raw-in-TIFF.
            None => raw_size(path),
        },
    }
}

fn compute_digests(
    source: &CapturedSource,
    edit: &CapturedEdit,
    assets: &AssetSnapshot,
    ai_denoise: Option<&AiDenoiseIdentity>,
    ai_upscale: Option<&AiUpscaleIdentity>,
    build: &BuildIdentity,
    output: &CapturedOutput,
) -> (String, String) {
    let mut h = Sha256::new();
    h.update(b"rawmakase-captured-job-render-v1\0");
    match source {
        // By content: the bytes the job renders, whatever the file's name,
        // place or time stamps. The extension stays in, as the decoder
        // chooses by it.
        CapturedSource::Local { opened, sha256, .. } => {
            hash_str(&mut h, "local");
            hash_str(&mut h, sha256);
            hash_str(&mut h, &opened.extension.to_ascii_lowercase());
        }
        CapturedSource::S3 {
            endpoint,
            bucket,
            key,
            etag,
            content_length,
            ..
        } => {
            hash_str(&mut h, "s3");
            hash_str(&mut h, endpoint);
            hash_str(&mut h, bucket);
            hash_str(&mut h, key);
            hash_str(&mut h, etag);
            h.update(content_length.unwrap_or(0).to_le_bytes());
        }
    }
    hash_opt_str(&mut h, edit.base_recipe_sha256.as_deref());
    hash_opt_str(&mut h, edit.sidecar.as_ref().map(|s| s.sha256.as_str()));
    hash_opt_str(&mut h, edit.xmp.as_ref().map(|x| x.sha256.as_str()));
    h.update([u8::from(
        edit.xmp.as_ref().is_some_and(|x| x.preset.photo_settings),
    )]);
    hash_opt_str(
        &mut h,
        edit.explicit_profile.as_ref().map(|p| p.sha256.as_str()),
    );
    h.update(edit.exposure.map_or(0u32, f32::to_bits).to_le_bytes());
    h.update([
        u8::from(edit.exposure.is_some()),
        u8::from(edit.auto_wb),
        u8::from(edit.auto),
    ]);

    hash_str(&mut h, assets.camera_profiles.content_digest());
    hash_str(&mut h, &assets.lcp_digest);
    hash_str(&mut h, &assets.lensfun_digest);
    hash_str(&mut h, &assets.raw_defaults_digest);

    match ai_denoise {
        Some(ai) => {
            h.update([1]);
            hash_str(&mut h, &ai.model_id);
            h.update(ai.model_version.to_le_bytes());
            hash_str(&mut h, &ai.model_sha256);
            hash_str(&mut h, &ai.provider);
        }
        None => h.update([0]),
    }

    match ai_upscale {
        Some(ai) => {
            h.update([1]);
            hash_str(&mut h, &ai.model_id);
            h.update(ai.model_version.to_le_bytes());
            hash_str(&mut h, &ai.model_sha256);
            hash_str(&mut h, &ai.provider);
        }
        None => h.update([0]),
    }

    hash_str(&mut h, &build.version);
    hash_str(&mut h, &build.build_id);
    h.update([u8::from(build.gpu)]);

    let settings_json = serde_json::to_string(&output.settings).unwrap_or_default();
    hash_str(&mut h, &format!("{:?}", output.format));
    hash_str(&mut h, &settings_json);

    let render_digest = hex_digest(h.clone().finalize());

    h.update(b"\0rawmakase-destination-v1\0");
    hash_str(&mut h, &format!("{:?}", output.write_policy));
    match &output.destination {
        CapturedDestination::Local(target) => {
            hash_str(&mut h, "local");
            hash_str(&mut h, &target.path().to_string_lossy());
        }
        CapturedDestination::S3 {
            profile,
            endpoint,
            bucket,
            key,
        } => {
            hash_str(&mut h, "s3");
            hash_str(&mut h, profile);
            hash_str(&mut h, endpoint);
            hash_str(&mut h, bucket);
            hash_str(&mut h, key);
        }
    }
    let job_digest = hex_digest(h.finalize());
    (render_digest, job_digest)
}

fn hash_str(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_le_bytes());
    h.update(s.as_bytes());
}

fn hash_opt_str(h: &mut Sha256, s: Option<&str>) {
    match s {
        Some(v) => {
            h.update([1]);
            hash_str(h, v);
        }
        None => h.update([0]),
    }
}

fn hex_digest(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// Overall status of a job execution report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Both rendering and publication/upload succeeded.
    Completed,
    /// Rejected before queueing (invalid input, unsafe path, uncarried masks,
    /// capability refusal, memory hard limit exceeded).
    Rejected,
    /// Rendering failed before publication.
    RenderFailed,
    /// Rendering succeeded, but uploading to S3 failed or is ambiguous.
    /// Never reported as [`Self::Completed`].
    UploadFailed,
    /// Cancelled before completion.
    Cancelled,
}

/// Phase-1 report: rendering outcome (distinct from upload).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RenderOutcome {
    /// True once the output file has been fully rendered and encoded.
    pub completed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hdr_peak: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

/// Phase-2 report: destination write / S3 upload outcome.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UploadOutcome {
    /// Rendering did not finish, so no upload was attempted.
    NotAttempted,
    /// Written atomically to a local destination path.
    LocalWritten { path: String },
    /// Confirmed published to S3 (directly or via `HEAD` resolution).
    Uploaded {
        profile: String,
        receipt: UploadReceipt,
    },
    /// S3 upload failed definitively (or refused by `If-None-Match: *`).
    Failed {
        profile: String,
        key: String,
        error: String,
    },
    /// S3 write response was lost and follow-up `HEAD` could not confirm
    /// publication; never reported as completed.
    Ambiguous {
        profile: String,
        key: String,
        error: String,
    },
    /// Cancelled before upload completed.
    Cancelled,
}

/// Structured JSON report returned for every job in HTTP and stdin worker mode.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub status: JobStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_digest: Option<String>,
    pub rendered: RenderOutcome,
    pub upload: UploadOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl JobReport {
    /// Builds a structured rejection report from a capture-time refusal.
    pub fn rejected(id: Option<String>, err: &CaptureError) -> Self {
        Self {
            id,
            status: JobStatus::Rejected,
            job_digest: None,
            render_digest: None,
            rendered: RenderOutcome::default(),
            upload: UploadOutcome::NotAttempted,
            error_code: Some(err.code().to_string()),
            error: Some(err.to_string()),
        }
    }

    /// HTTP status code appropriate for this report.
    pub fn http_status(&self) -> u16 {
        match self.status {
            JobStatus::Completed => 200,
            JobStatus::Rejected => match self.error_code.as_deref() {
                Some("unsafe_path") => 403,
                Some("destination_conflict") => 409,
                Some("stale_or_missing_source") => 412,
                Some("uncarried_mask_assets" | "uncarried_extension_filters" | "missing_model") => {
                    422
                }
                Some("memory_limit_exceeded") => 507,
                Some("draining" | "queue_full") => 503,
                Some("cancelled") => 499,
                _ => 400,
            },
            JobStatus::Cancelled => 499,
            JobStatus::RenderFailed => match self.error_code.as_deref() {
                Some("stale_source") => 412,
                Some("memory_limit_exceeded") => 507,
                Some("queue_full") => 503,
                _ => 500,
            },
            JobStatus::UploadFailed => match self.error_code.as_deref() {
                Some("precondition_failed" | "destination_conflict") => 409,
                _ => 502,
            },
        }
    }
}

/// Optional test hook called during execution right after memory reservation
/// and before rendering (used to deterministically test HTTP disconnect
/// cancellation and shutdown draining).
pub type ExecutionHook = Arc<dyn Fn(&CapturedJob, Cancel<'_>) -> Result<()> + Send + Sync>;

/// Runtime resources shared across job executions (never mutable desktop state).
#[derive(Clone)]
pub struct ExecutionEnv {
    pub memory: MemoryLimiter,
    pub backend: Arc<ExportBackend>,
    pub s3: Arc<S3ProfileRegistry>,
    pub staging_dir: PathBuf,
    pub decode_cache: Option<DecodeCache>,
    pub fit_cache: FitCache,
    pub ai_denoise: Option<ai_denoise::Service>,
    pub ai_upscale: Option<ai_upscale::Service>,
    pub max_s3_source_bytes: u64,
    /// Optional hook invoked after memory reservation for deterministic tests.
    pub before_render_hook: Option<ExecutionHook>,
}

/// Executes a [`CapturedJob`] using ONLY the inputs and snapshots it carries.
pub fn execute_job(job: &CapturedJob, env: &ExecutionEnv, cancel: Cancel<'_>) -> JobReport {
    let base_report =
        |status, rendered, upload, code: Option<&str>, error: Option<String>| JobReport {
            id: job.request_id.clone(),
            status,
            job_digest: Some(job.job_digest.clone()),
            render_digest: Some(job.render_digest.clone()),
            rendered,
            upload,
            error_code: code.map(str::to_string),
            error,
        };

    if cancel.is_cancelled() {
        return base_report(
            JobStatus::Cancelled,
            RenderOutcome::default(),
            UploadOutcome::Cancelled,
            Some("cancelled"),
            Some("Job cancelled before execution".into()),
        );
    }

    // 1. Reserve memory under the hard limit.
    let mut reservation = match env.memory.reserve(job.estimated_memory_bytes, cancel) {
        Ok(res) => res,
        Err(ReserveError::Cancelled) => {
            return base_report(
                JobStatus::Cancelled,
                RenderOutcome::default(),
                UploadOutcome::Cancelled,
                Some("cancelled"),
                Some("Job cancelled while waiting for memory".into()),
            );
        }
        Err(ReserveError::ExceedsHardLimit { required, limit }) => {
            return base_report(
                JobStatus::RenderFailed,
                RenderOutcome::default(),
                UploadOutcome::NotAttempted,
                Some("memory_limit_exceeded"),
                Some(ReserveError::ExceedsHardLimit { required, limit }.to_string()),
            );
        }
        Err(ReserveError::QueueFull { max_waiting }) => {
            return base_report(
                JobStatus::RenderFailed,
                RenderOutcome::default(),
                UploadOutcome::NotAttempted,
                Some("queue_full"),
                Some(ReserveError::QueueFull { max_waiting }.to_string()),
            );
        }
    };

    if let Some(hook) = &env.before_render_hook
        && let Err(e) = hook(job, cancel)
    {
        if cancel.is_cancelled() || is_cancelled_err(&e) {
            return base_report(
                JobStatus::Cancelled,
                RenderOutcome::default(),
                UploadOutcome::Cancelled,
                Some("cancelled"),
                Some(format!("{e:#}")),
            );
        }
        return base_report(
            JobStatus::RenderFailed,
            RenderOutcome::default(),
            UploadOutcome::NotAttempted,
            Some("render_failed"),
            Some(format!("{e:#}")),
        );
    }

    // 2. Stage source bytes from the captured handle (local) or S3 If-Match download.
    let (staged_source, source_identity) = match stage_source(job, env, cancel) {
        Ok(pair) => pair,
        Err(StageError::Cancelled) => {
            return base_report(
                JobStatus::Cancelled,
                RenderOutcome::default(),
                UploadOutcome::Cancelled,
                Some("cancelled"),
                Some("Cancelled while staging source".into()),
            );
        }
        Err(StageError::Stale(msg)) => {
            return base_report(
                JobStatus::RenderFailed,
                RenderOutcome::default(),
                UploadOutcome::NotAttempted,
                Some("stale_source"),
                Some(msg),
            );
        }
        Err(StageError::Failed(msg)) => {
            return base_report(
                JobStatus::RenderFailed,
                RenderOutcome::default(),
                UploadOutcome::NotAttempted,
                Some("source_failed"),
                Some(msg),
            );
        }
    };

    // 3. Render phase (strictly using job.assets snapshots, never ambient state).
    let render_res = render_to_staged_file(
        job,
        &staged_source,
        &source_identity,
        &mut reservation,
        env,
        cancel,
    );
    // Drop source staging file early once rendering finishes.
    drop(staged_source);

    let rendered_stage = match render_res {
        Ok(stage) => stage,
        Err(RenderPhaseError::Cancelled) => {
            return base_report(
                JobStatus::Cancelled,
                RenderOutcome::default(),
                UploadOutcome::Cancelled,
                Some("cancelled"),
                Some("Render cancelled".into()),
            );
        }
        Err(RenderPhaseError::MemoryLimit(msg)) => {
            return base_report(
                JobStatus::RenderFailed,
                RenderOutcome::default(),
                UploadOutcome::NotAttempted,
                Some("memory_limit_exceeded"),
                Some(msg),
            );
        }
        Err(RenderPhaseError::Failed(msg)) => {
            return base_report(
                JobStatus::RenderFailed,
                RenderOutcome::default(),
                UploadOutcome::NotAttempted,
                Some("render_failed"),
                Some(msg),
            );
        }
    };

    // Release heavy render memory reservation BEFORE S3 network upload!
    drop(reservation);

    let rendered_outcome = RenderOutcome {
        completed: true,
        width: Some(rendered_stage.width),
        height: Some(rendered_stage.height),
        bytes: Some(rendered_stage.bytes),
        sha256: Some(rendered_stage.sha256.clone()),
        hdr_peak: rendered_stage.hdr_peak,
        notices: rendered_stage.notices,
    };

    // 4. Publication / Upload phase (reported independently from render!).
    match &job.output.destination {
        CapturedDestination::Local(target) => {
            if cancel.is_cancelled() {
                return base_report(
                    JobStatus::Cancelled,
                    rendered_outcome,
                    UploadOutcome::Cancelled,
                    Some("cancelled"),
                    Some("Cancelled before writing local destination".into()),
                );
            }
            if let Err(e) = publish_local_file(rendered_stage.file, target, job.output.write_policy)
            {
                let code = if e.chain().any(|c| c.is::<rawmakase_model::error::Exists>()) {
                    "destination_conflict"
                } else {
                    "local_write_failed"
                };
                return base_report(
                    JobStatus::UploadFailed,
                    rendered_outcome,
                    UploadOutcome::Failed {
                        profile: "local".into(),
                        key: target.path().display().to_string(),
                        error: format!("{e:#}"),
                    },
                    Some(code),
                    Some(format!("{e:#}")),
                );
            }
            base_report(
                JobStatus::Completed,
                rendered_outcome,
                UploadOutcome::LocalWritten {
                    path: target.path().display().to_string(),
                },
                None,
                None,
            )
        }
        CapturedDestination::S3 { profile, key, .. } => {
            let Some(client) = env.s3.get(profile) else {
                return base_report(
                    JobStatus::UploadFailed,
                    rendered_outcome,
                    UploadOutcome::Failed {
                        profile: profile.clone(),
                        key: key.clone(),
                        error: format!("S3 profile {profile:?} is no longer configured"),
                    },
                    Some("s3_profile_missing"),
                    Some(format!("S3 profile {profile:?} is no longer configured")),
                );
            };
            let content_type = job.output.settings.mime_type();
            match client.upload_file(
                key,
                &rendered_stage.file,
                content_type,
                job.output.write_policy,
                &job.job_digest,
                cancel,
            ) {
                Ok(receipt) => base_report(
                    JobStatus::Completed,
                    rendered_outcome,
                    UploadOutcome::Uploaded {
                        profile: profile.clone(),
                        receipt,
                    },
                    None,
                    None,
                ),
                Err(S3Error::Cancelled) => base_report(
                    JobStatus::Cancelled,
                    rendered_outcome,
                    UploadOutcome::Cancelled,
                    Some("cancelled"),
                    Some("S3 upload cancelled".into()),
                ),
                Err(S3Error::AmbiguousWrite { reason, .. }) => base_report(
                    JobStatus::UploadFailed,
                    rendered_outcome,
                    UploadOutcome::Ambiguous {
                        profile: profile.clone(),
                        key: key.clone(),
                        error: reason.clone(),
                    },
                    Some("upload_ambiguous"),
                    Some(reason),
                ),
                Err(S3Error::PreconditionFailed { .. }) => {
                    let msg = format!("S3 object {key:?} already exists (If-None-Match: *)");
                    base_report(
                        JobStatus::UploadFailed,
                        rendered_outcome,
                        UploadOutcome::Failed {
                            profile: profile.clone(),
                            key: key.clone(),
                            error: msg.clone(),
                        },
                        Some("precondition_failed"),
                        Some(msg),
                    )
                }
                Err(err) => {
                    let msg = err.to_string();
                    base_report(
                        JobStatus::UploadFailed,
                        rendered_outcome,
                        UploadOutcome::Failed {
                            profile: profile.clone(),
                            key: key.clone(),
                            error: msg.clone(),
                        },
                        Some("upload_failed"),
                        Some(msg),
                    )
                }
            }
        }
    }
}

enum StageError {
    Cancelled,
    Stale(String),
    Failed(String),
}

fn stage_source(
    job: &CapturedJob,
    env: &ExecutionEnv,
    cancel: Cancel<'_>,
) -> Result<(Arc<tempfile::TempPath>, storage::Identity), StageError> {
    match &job.source {
        CapturedSource::Local {
            staged,
            staged_identity,
            ..
        } => {
            if cancel.is_cancelled() {
                return Err(StageError::Cancelled);
            }
            Ok((Arc::clone(staged), staged_identity.clone()))
        }
        CapturedSource::S3 {
            profile,
            key,
            etag,
            extension,
            ..
        } => {
            let client = env
                .s3
                .get(profile)
                .ok_or_else(|| StageError::Failed(format!("unknown S3 profile {profile:?}")))?;
            std::fs::create_dir_all(&env.staging_dir)
                .map_err(|e| StageError::Failed(format!("creating staging dir: {e}")))?;
            let suffix = if extension.is_empty() {
                String::new()
            } else {
                format!(".{extension}")
            };
            let mut tmp = tempfile::Builder::new()
                .prefix("rawmakase-s3src-")
                .suffix(&suffix)
                .tempfile_in(&env.staging_dir)
                .map_err(|e| StageError::Failed(format!("creating source staging file: {e}")))?;
            client
                .get_object_if_match(
                    key,
                    etag,
                    tmp.as_file_mut(),
                    env.max_s3_source_bytes,
                    cancel,
                )
                .map_err(|e| match e {
                    S3Error::Cancelled => StageError::Cancelled,
                    S3Error::StaleSource { .. } => StageError::Stale(e.to_string()),
                    other => StageError::Failed(other.to_string()),
                })?;
            tmp.as_file_mut()
                .flush()
                .map_err(|e| StageError::Failed(format!("flushing staged S3 source: {e}")))?;
            let identity = storage::Identity::from_file(tmp.as_file_mut())
                .map_err(|e| StageError::Failed(format!("identifying staged S3 source: {e:#}")))?;
            Ok((Arc::new(tmp.into_temp_path()), identity))
        }
    }
}

struct RenderedStage {
    file: tempfile::TempPath,
    width: u32,
    height: u32,
    bytes: u64,
    sha256: String,
    hdr_peak: Option<f32>,
    notices: Vec<String>,
}

enum RenderPhaseError {
    Cancelled,
    MemoryLimit(String),
    Failed(String),
}

fn render_to_staged_file(
    job: &CapturedJob,
    staged_source: &Path,
    source_identity: &storage::Identity,
    reservation: &mut crate::memory::MemoryReservation,
    env: &ExecutionEnv,
    cancel: Cancel<'_>,
) -> Result<RenderedStage, RenderPhaseError> {
    let map_err = |e: anyhow::Error| -> RenderPhaseError {
        if cancel.is_cancelled() || is_cancelled_err(&e) {
            RenderPhaseError::Cancelled
        } else {
            RenderPhaseError::Failed(format!("{e:#}"))
        }
    };

    if cancel.is_cancelled() {
        return Err(RenderPhaseError::Cancelled);
    }

    // For S3 sources, probe dimensions from the staged file and adjust the
    // memory reservation to exact dimensions BEFORE decoding pixels.
    if matches!(job.source, CapturedSource::S3 { .. }) {
        let (width, height, is_raw) =
            probe_dimensions(staged_source, &job.assets.lenses).map_err(map_err)?;
        let (eff_w, eff_h) = if job.ai_upscale.is_some() {
            (width.saturating_mul(2), height.saturating_mul(2))
        } else {
            (width, height)
        };
        let exact = estimate_job_bytes(&MemoryEstimateInput {
            width,
            height,
            is_raw,
            long_edge: Some(job.output.settings.max_edge_for(eff_w, eff_h)).filter(|&e| e > 0),
            format: job.output.format,
            hdr: job.output.settings.hdr,
            ai_denoise: job.ai_denoise.is_some(),
            ai_upscale: job.ai_upscale.is_some(),
            infrared_dust: heals_infrared_dust(job.edit.base_recipe.as_deref()),
        });
        reservation.adjust(exact, cancel).map_err(|e| match e {
            ReserveError::Cancelled => RenderPhaseError::Cancelled,
            ReserveError::ExceedsHardLimit { .. } => RenderPhaseError::MemoryLimit(e.to_string()),
            other => RenderPhaseError::Failed(other.to_string()),
        })?;
    }

    // Open photo strictly with the job's snapshotted LCP lens profiles.
    let opened =
        photo::open_by_content(staged_source, &job.assets.lenses, cancel).map_err(map_err)?;
    let metadata: Metadata = opened.metadata().clone();

    // Resolve camera profiles strictly from the job's snapshotted ProfileSnapshot.
    let installed_profiles = job.assets.camera_profiles.installed(&metadata).0;
    let profiles: Vec<Arc<CameraProfile>> = camera_look::with_default(
        staged_source,
        &job.assets.lenses,
        &env.fit_cache,
        &metadata,
        installed_profiles,
        cancel,
    );
    if cancel.is_cancelled() {
        return Err(RenderPhaseError::Cancelled);
    }

    // Resolve base recipe using ONLY captured edit & snapshotted raw defaults.
    let mut notices = Vec::new();
    let mut recipe = match (&job.edit.base_recipe, job.edit.sidecar.is_some()) {
        (Some(r), _) => (**r).clone(),
        // A photo's own Lightroom/Camera Raw sidecar starts from Adobe Default
        // (`Recipe::for_rendered` with HDR off for rendered files), ignoring
        // the server's configured raw defaults.
        (None, true) => Recipe::with_profiles(&metadata, &profiles),
        (None, false) => {
            let started = job.assets.raw_defaults.resolve(&metadata, &profiles);
            if let Some(note) = started.note {
                notices.push(note);
            }
            started.recipe
        }
    };

    let loaded_profile = job
        .edit
        .explicit_profile
        .as_ref()
        .map(|prof_bytes| {
            job.assets.camera_profiles.load_from_bytes(
                &prof_bytes.ext,
                &prof_bytes.bytes,
                &metadata,
            )
        })
        .transpose()
        .map_err(map_err)?;

    // Decide AI Denoise / AI Upscale and grow the memory reservation BEFORE
    // decoding full pixels (`Opened::Raw` has not demosaiced yet), so we never
    // drop a reservation while holding a decoded `CameraImage`.
    let mut ai_reserved = job.ai_denoise.is_some();
    let mut upscale_reserved = job.ai_upscale.is_some();
    let planned_ai = predicts_ai_denoise(
        Some(&recipe),
        None,
        job.edit.sidecar.as_ref(),
        job.edit.xmp.as_ref(),
    );
    let planned_upscale = predicts_ai_upscale(
        Some(&recipe),
        None,
        job.edit.sidecar.as_ref(),
        job.edit.xmp.as_ref(),
    );
    if (planned_ai && !ai_reserved) || (planned_upscale && !upscale_reserved) {
        if !matches!(&opened, Opened::Raw(_)) {
            return Err(RenderPhaseError::Failed(
                "AI feature cannot expand memory reservation after image decode".into(),
            ));
        }
        let w = metadata.width.max(metadata.raw_width);
        let h = metadata.height.max(metadata.raw_height);
        let (eff_w, eff_h) = if planned_upscale {
            (w.saturating_mul(2), h.saturating_mul(2))
        } else {
            (w, h)
        };
        let exact = estimate_job_bytes(&MemoryEstimateInput {
            width: w,
            height: h,
            is_raw: true,
            long_edge: Some(job.output.settings.max_edge_for(eff_w, eff_h)).filter(|&e| e > 0),
            format: job.output.format,
            hdr: job.output.settings.hdr,
            ai_denoise: planned_ai,
            ai_upscale: planned_upscale,
            infrared_dust: heals_infrared_dust(job.edit.base_recipe.as_deref()),
        });
        reservation.adjust(exact, cancel).map_err(|e| match e {
            ReserveError::Cancelled => RenderPhaseError::Cancelled,
            ReserveError::ExceedsHardLimit { .. } => RenderPhaseError::MemoryLimit(e.to_string()),
            other => RenderPhaseError::Failed(other.to_string()),
        })?;
        ai_reserved = planned_ai;
        upscale_reserved = planned_upscale;
    }

    // Decode full-size image with cancellation.
    let image: Arc<CameraImage> = match opened {
        Opened::Rendered(im) => Arc::new(im),
        Opened::Raw(raw) => {
            let decoded = match &env.decode_cache {
                Some(cache) => rawmakase_decode::decode::FullSize::of_version(
                    Some(source_identity),
                    Demosaic::default(),
                    cache.clone(),
                )
                .recovered(raw, false, cancel)
                .map_err(map_err)?,
                None => develop::quality::with_recovered(
                    raw.develop(RawDecode::Full(Demosaic::default()), cancel)
                        .map_err(map_err)?,
                    cancel,
                )
                .map_err(map_err)?,
            };
            Arc::new(decoded)
        }
    };
    if cancel.is_cancelled() {
        return Err(RenderPhaseError::Cancelled);
    }

    // Apply photo sidecar, overrides, and XMP preset using ONLY the job's
    // snapshotted Lensfun handle.
    if let Some(captured_sidecar) = &job.edit.sidecar {
        let measures = Measures(&image);
        let photo_measures = captured_sidecar
            .preset
            .measures_photo()
            .then_some(&measures as &dyn rawmakase_model::model::measures::PhotoMeasures);
        recipe = captured_sidecar
            .preset
            .apply(
                &recipe,
                &metadata,
                &profiles,
                photo_measures,
                &job.assets.lensfun,
            )
            .map_err(map_err)?;
        if let Some(note) = captured_sidecar.preset.ignored_white_balance(&metadata)
            && !notices.contains(&note)
        {
            notices.push(note);
        }
    }
    if let Some(e) = job.edit.exposure {
        recipe.exposure = e;
    }
    if let Some(loaded) = loaded_profile
        && recipe.profile.as_ref() != Some(&loaded)
    {
        let before = recipe.clone();
        let old = recipe.choose_profile(Some(loaded), Some(&metadata));
        recipe.follow_profile_treatment(old.as_deref(), None);
        rawmakase_model::model::edit::turn_on_edited_panel(&before, &mut recipe);
    }
    if let Some(captured_xmp) = &job.edit.xmp {
        let measures = Measures(&image);
        let photo_measures = captured_xmp
            .preset
            .measures_photo()
            .then_some(&measures as &dyn rawmakase_model::model::measures::PhotoMeasures);
        recipe = captured_xmp
            .preset
            .apply(
                &recipe,
                &metadata,
                &profiles,
                photo_measures,
                &job.assets.lensfun,
            )
            .map_err(map_err)?;
        if let Some(note) = captured_xmp.preset.ignored_white_balance(&metadata)
            && !notices.contains(&note)
        {
            notices.push(note);
        }
        if let Some(e) = job.edit.exposure {
            recipe.exposure = e;
        }
    }

    // Defense-in-depth: refuse uncarried raster masks or patches after any XMP merge.
    validate_no_uncarried_mask_assets(&recipe)
        .map_err(|e| RenderPhaseError::Failed(e.to_string()))?;

    if job.edit.auto_wb {
        recipe = develop::auto_white_balance(&image, &recipe, cancel).map_err(map_err)?;
    }
    if job.edit.auto {
        recipe = develop::auto_tone(&image, &recipe, cancel).map_err(map_err)?;
    }
    if let Some(issue) = develop::upright::complete(&mut recipe, &image)
        && recipe.upright.mode == rawmakase_model::model::transform::UprightMode::Guided
    {
        notices.push(issue.message().to_string());
    }

    recipe.validate().map_err(map_err)?;

    let ai_service = if recipe.as_rendered().ai_denoise.renders() {
        if !ai_reserved {
            return Err(RenderPhaseError::Failed(
                "AI Denoise was activated after memory reservation".into(),
            ));
        }
        let svc = env.ai_denoise.clone().ok_or_else(|| {
            RenderPhaseError::Failed(
                "AI Denoise is on but no AI Denoise service is configured".into(),
            )
        })?;
        AiService(Arc::new(svc))
    } else {
        AiService::refusing("AI Denoise is off")
    };

    let ai_upscale_service = if recipe.as_rendered().ai_upscale.renders() {
        if !upscale_reserved {
            return Err(RenderPhaseError::Failed(
                "AI Upscale was activated after memory reservation".into(),
            ));
        }
        let svc = env.ai_upscale.clone().ok_or_else(|| {
            RenderPhaseError::Failed(
                "AI Upscale is on but no AI Upscale service is configured".into(),
            )
        })?;
        UpscaleService(Arc::new(svc))
    } else {
        UpscaleService::refusing("AI Upscale is off")
    };

    let export_photo = export_job::Photo {
        image,
        source: staged_source.to_path_buf(),
        recipe,
        values: Default::default(),
        watermark: None,
        watermarks: Default::default(),
        demosaic: Demosaic::default(),
        cache: env.decode_cache.clone(),
        lenses: job.assets.lenses.clone(),
        ai: ai_service,
        ai_upscale: ai_upscale_service,
        file: Some(source_identity.clone()),
        filters: Arc::new(develop::filters::ResolvedFilters::none()),
    };

    std::fs::create_dir_all(&env.staging_dir)
        .map_err(|e| RenderPhaseError::Failed(format!("creating staging dir: {e}")))?;
    let ext = job.output.format.extension();
    // Close the staging file handle before `export_job::run_with_backend`
    // atomically replaces the path; Windows refuses to rename over an open handle.
    let out_path = tempfile::Builder::new()
        .prefix("rawmakase-out-")
        .suffix(&format!(".{ext}"))
        .tempfile_in(&env.staging_dir)
        .map_err(|e| RenderPhaseError::Failed(format!("creating output staging file: {e}")))?
        .into_temp_path();

    let noted = export_job::run_with_backend(
        export_photo,
        &job.output.settings,
        &out_path,
        Replace::Overwrite,
        None,
        &env.backend,
        cancel,
        |_| {},
    )
    .map_err(map_err)?;

    if let Some(over) = noted.over_limit {
        notices.push(over.to_string());
    }
    let (bytes, sha256) = hash_file(&out_path, cancel).map_err(map_err)?;
    Ok(RenderedStage {
        file: out_path,
        width: noted.size.0,
        height: noted.size.1,
        bytes,
        sha256,
        hdr_peak: noted.hdr_peak,
        notices,
    })
}

fn publish_local_file(
    staged: tempfile::TempPath,
    target: &ValidatedOutputPath,
    policy: WritePolicy,
) -> Result<()> {
    target.ensure_safe_parent()?;
    let replace = match policy {
        WritePolicy::Overwrite => Replace::Overwrite,
        WritePolicy::NoClobber => Replace::NoClobber,
    };
    // Copy into a sibling staging file in target's parent directory so final
    // atomic rename stays on the same filesystem even when staging_dir is on a
    // different mount (e.g. /tmp vs /srv/output).
    let parent = target
        .path()
        .parent()
        .ok_or_else(|| anyhow!("output path has no parent directory"))?;
    let mut sibling = tempfile::Builder::new()
        .prefix(".rawmakase-pub-")
        .tempfile_in(parent)?;
    {
        let mut src = std::fs::File::open(&staged)?;
        std::io::copy(&mut src, sibling.as_file_mut())?;
    }
    rawmakase_model::storage::sync_file(sibling.as_file())?;
    rawmakase_model::storage::persist(sibling, target.path(), replace)
        .with_context(|| format!("publishing output to {:?}", target.path().display()))?;
    Ok(())
}

fn hash_file(path: &Path, cancel: Cancel<'_>) -> Result<(u64, String)> {
    let mut file = std::fs::File::open(path)?;
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        cancel.check("Cancelled")?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, hex_digest(sha.finalize())))
}

fn is_cancelled_err(err: &anyhow::Error) -> bool {
    err.chain().any(|c| c.is::<rawmakase_cancel::Cancelled>())
}

#[cfg(test)]
mod tests;
