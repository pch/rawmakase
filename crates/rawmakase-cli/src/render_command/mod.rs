//! `rawmakase render` and `rawmakase render-batch` without the desktop app,
//! written over the library (`rawmakase-core`) as an app outside the
//! repository would write them: the photo opened, edited, decoded and exported
//! through a [`Context`] the binary makes from the desktop's folders, on the
//! CPU by default (or on the GPU with `--gpu`, falling back to the CPU on
//! unsupported edits or errors), with no window, editor or session. Their tests
//! are the library's acceptance tests. The binary parses the command line and
//! passes in the context, the raw defaults chosen in Preferences and where to
//! print; nothing here reads the session or reaches `app`
//! (`scripts/deps-closures.txt`).
//!
//! What the library doesn't do is done here on the crates under it, and handed
//! across in RAWmakase's saved form of a recipe: reading a catalog's or a
//! legacy sidecar's edit, and the developer's outputs (`--tap`, `--hdr`,
//! `--fast`).
//!
//! The two commands start from different edits and stay distinct. [`render`] layers
//! its edit sources: `--recipe`, else `--sidecar` (an XMP photo sidecar read under
//! photo-settings rules over Adobe Default), else a legacy sidecar (not with
//! `--catalog`), else the catalog's edit, else the raw defaults (printing the
//! warnings of a Lightroom edit or the note of raw defaults that could not be
//! used); then `--exposure`, `--profile`, the decoded photo's `--xmp` preset (with
//! `--exposure` again over it), `--negative`, `--auto-levels`, Auto white balance
//! and Auto. [`render_batch`]
//! develops one photo once and renders each job with its own `sidecar` and/or
//! `xmp` over the photo's Adobe Default, skipping jobs whose output exists.
use anyhow::{Context as _, Result, anyhow, ensure};
use rawmakase_cancel::Cancel;
use rawmakase_core::{
    self as library, AiDenoise, AiUpscale, Context, Decode, Existing, ExportRequest,
    ExportSettings, Film, GuidedUpright, Parameter, RawDefaults, SdrRenditionMode,
};
use rawmakase_decode::{camera_look, decode, libraries, photo};
use rawmakase_denoise as ai_denoise;
use rawmakase_engine::develop;
use rawmakase_export::export;
use rawmakase_interop::export_settings::{ExportOptions, Format};
use rawmakase_interop::{edits, raw_defaults};
use rawmakase_model::camera_data;
use rawmakase_model::color::OutputSpace;
use rawmakase_model::color::hdr_output::HdrOutput;
use rawmakase_model::{model, rendered, storage};
use rawmakase_upscale as ai_upscale;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where a command prints: its results to `out`, warnings, Auto's choices and the
/// failures of single jobs to `err` (the process's standard output and error).
pub struct Console<'a> {
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

/// A stage of the pipeline `render --tap` writes instead of the export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Tap {
    SceneInput,
    SceneOutput,
}

/// `render --hdr-export`'s transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum HdrTransferArg {
    Pq,
    Hlg,
    Linear,
    /// A gain-map JPEG over the SDR rendition (with --hdr-gamut rec709).
    GainMap,
}

/// `render --hdr-gamut`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum HdrGamutArg {
    #[default]
    Rec2020,
    DisplayP3,
    Rec709,
}

/// `render --sdr-rendition` / `render-batch --sdr-rendition`: how an HDR edit renders
/// SDR outputs (plain SDR exports and gain-map bases).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum SdrRenditionArg {
    /// Render as the edit with HDR off plus any measured `crs:SDR*` curves (default).
    #[default]
    HdrOff,
    /// Tone-map from the pre-limit HDR master using Camera Raw–style SDR tone mapping
    /// (falling back to HDR-off if the HDR master is refused).
    CameraRaw,
}

impl From<SdrRenditionArg> for SdrRenditionMode {
    fn from(arg: SdrRenditionArg) -> Self {
        match arg {
            SdrRenditionArg::HdrOff => Self::HdrOff,
            SdrRenditionArg::CameraRaw => Self::CameraRaw,
        }
    }
}

/// `render --negative`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum NegativeArg {
    /// B&W for a monochrome DNG or a grayscale TIFF, color for any other file.
    Auto,
    Color,
    Bw,
}

// `rawmakase render`'s options, parsed by clap: a field's doc comment is its
// `--help` text, so the ones the help leaves out are plain comments.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct Render {
    pub input: PathBuf,
    /// Save the resolved rendering recipe for reproducible comparisons.
    #[arg(long)]
    pub save_recipe: Option<PathBuf>,
    // A camera profile to render with, at 100%.
    #[arg(long)]
    pub profile: Option<PathBuf>,
    /// An XMP sidecar holding the photo's own Lightroom/Camera Raw develop
    /// settings, read under photo-settings rules over Adobe Default wherever
    /// the file is kept (ignoring Preferences raw defaults). Unsupported spots,
    /// masks or settings are skipped with warnings, as `--catalog` import does,
    /// unless `--strict` is set.
    #[arg(long, conflicts_with = "recipe")]
    pub sidecar: Option<PathBuf>,
    /// Refuse a `--sidecar` containing unsupported settings, spots or masks
    /// instead of skipping them with warnings.
    #[arg(long, requires = "sidecar")]
    pub strict: bool,
    // An XMP preset applied over the edit, once the photo is decoded.
    #[arg(long)]
    pub xmp: Option<PathBuf>,
    pub output: PathBuf,
    #[arg(long)]
    pub exposure: Option<f32>,
    #[arg(long, default_value_t = 0)]
    pub max_edge: u32,
    /// The output's color space: srgb, adobe-rgb or prophoto (16-bit TIFF only).
    /// An output whose format can't hold it is refused before anything renders.
    #[arg(long, value_parser = parse_color_space, default_value = "srgb", conflicts_with = "tap")]
    pub color_space: OutputSpace,
    // Decode at half size.
    #[arg(long)]
    pub fast: bool,
    #[arg(long)]
    pub overwrite: bool,
    // A native preset to start from, before every other source.
    #[arg(long)]
    pub recipe: Option<PathBuf>,
    // Catalog lookup (`--catalog`), populated only by the desktop `rawmakase`
    // binary; skipped in clap here so `rawmakase-cli render` is strictly
    // file-only.
    #[arg(skip)]
    pub catalog: Option<PathBuf>,
    /// Apply Auto tone, as the Basic panel's Auto button does; white balance is kept.
    /// Auto sets Exposure itself, so it cannot be combined with --exposure.
    #[arg(long, conflicts_with = "exposure")]
    pub auto: bool,
    /// Apply Auto white balance, as the WB menu's Auto does (before --auto).
    #[arg(long)]
    pub auto_wb: bool,
    /// Convert a film negative, as the Negative panel's Film choice does: color,
    /// bw, or auto, which keeps a conversion the edit already has and else takes
    /// bw for a file of one grey sample a pixel (a monochrome DNG, a grayscale
    /// TIFF) and color for any other. A profile given with --profile is kept. The
    /// levels are measured only with --auto-levels.
    #[arg(long, value_enum)]
    pub negative: Option<NegativeArg>,
    /// Measure the negative conversion's levels on this frame, as the Negative
    /// panel's Auto does (after --negative, before --auto-wb and --auto). Not
    /// --auto, the Basic panel's. The edit needs a conversion: its own or
    /// --negative's.
    #[arg(long)]
    pub auto_levels: bool,
    /// Write the photo at a stage of the pipeline instead, as a 32-bit float TIFF
    /// of linear ProPhoto RGB at full size (docs/scene-tone-stage.md).
    #[arg(long, value_enum)]
    pub tap: Option<Tap>,
    /// With --tap, also write the global tone rule's diagnostics under this
    /// path: its curves, the map they read, and the scene tone stage's white
    /// curve and measures (scripts/corpus/scene-tone-rule.py reads them).
    #[arg(long, requires = "tap")]
    pub rule_dump: Option<PathBuf>,
    /// Write the edit's HDR master (the edit needs HDR on) as a 32-bit float TIFF
    /// of linear ProPhoto RGB, 1 = graphics white, for comparisons with Camera Raw.
    #[arg(long, conflicts_with_all = ["tap", "color_space"])]
    pub hdr: bool,
    /// Export the edit's HDR master in this encoding (pq, hlg or linear: TIFF or
    /// JPEG XL; gain-map: JPEG), as the Export dialog's HDR export writes it (the
    /// edit needs HDR on).
    #[arg(long, value_enum, conflicts_with_all = ["tap", "color_space", "hdr"])]
    pub hdr_export: Option<HdrTransferArg>,
    /// The HDR export's gamut: rec2020, display-p3 or rec709.
    #[arg(long, value_enum, default_value = "rec2020", requires = "hdr_export")]
    pub hdr_gamut: HdrGamutArg,
    /// How an HDR edit renders SDR outputs (plain SDR exports and gain-map bases):
    /// hdr-off (default) or camera-raw (tone-mapped from the pre-limit HDR master,
    /// falling back to hdr-off when the HDR master is refused).
    #[arg(
        long,
        value_enum,
        default_value_t = SdrRenditionArg::HdrOff,
        conflicts_with_all = ["tap", "hdr"]
    )]
    pub sdr_rendition: SdrRenditionArg,
    /// Write a .jxl output lossy at this quality (1–100, as the Export dialog's;
    /// 90 is libjxl's distance 1) instead of lossless.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100), conflicts_with_all = ["tap", "hdr"])]
    pub jxl_quality: Option<u8>,
    /// A .jpg output's quality (1–100, as the Export dialog's), a gain-map
    /// --hdr-export's included; 92 by default. A .jxl output takes --jxl-quality.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100), conflicts_with_all = ["tap", "hdr", "jxl_quality"])]
    pub quality: Option<u8>,
    /// Use the headless GPU compute backend when available, falling back to the CPU
    /// reference on unsupported edits or GPU errors. Off by default for deterministic
    /// CPU reference output.
    #[arg(long, conflicts_with = "tap")]
    pub gpu: bool,
}

impl Render {
    /// The HDR export `--hdr-export` and `--hdr-gamut` ask for.
    fn hdr_output(&self) -> Option<HdrOutput> {
        use rawmakase_model::color::hdr_output::{HdrGamut, HdrTransfer};
        self.hdr_export.map(|transfer| HdrOutput {
            transfer: match transfer {
                HdrTransferArg::Pq => HdrTransfer::Pq,
                HdrTransferArg::Hlg => HdrTransfer::Hlg,
                HdrTransferArg::Linear => HdrTransfer::Linear,
                HdrTransferArg::GainMap => HdrTransfer::default(),
            },
            gamut: match self.hdr_gamut {
                HdrGamutArg::Rec2020 => HdrGamut::Rec2020,
                HdrGamutArg::DisplayP3 => HdrGamut::DisplayP3,
                HdrGamutArg::Rec709 => HdrGamut::Rec709,
            },
            gain_map: matches!(transfer, HdrTransferArg::GainMap),
        })
    }
}

// `rawmakase render-batch`'s options, parsed by clap.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct RenderBatch {
    pub input: PathBuf,
    // A JSON list of [`Job`]s.
    pub jobs: PathBuf,
    /// The color space of every job without its own: srgb, adobe-rgb or prophoto
    /// (16-bit TIFF only).
    #[arg(long, value_parser = parse_color_space, default_value = "srgb")]
    pub color_space: OutputSpace,
    /// The quality (1–100, as the Export dialog's) of the jobs written as JPEG;
    /// 92 by default. TIFF, PNG and JPEG XL outputs are lossless.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
    pub quality: Option<u8>,
    /// Use the headless GPU compute backend when available, falling back to the CPU
    /// reference on unsupported edits or GPU errors. Off by default for deterministic
    /// CPU reference output.
    #[arg(long)]
    pub gpu: bool,
    /// Reduce the decoded photo once to this long edge (pixels) before running batch
    /// exports, preserving `photo_scale()` for scale-aware stages. Jobs requiring
    /// full-resolution data (AI Denoise, AI Film Dust Removal, or Infrared Dust
    /// Removal) still export from the full-resolution decode. Tone measurements
    /// for reduced jobs read the reduced preview rather than full-resolution signed
    /// shadow samples. `0` (default) renders every job at full sensor resolution.
    #[arg(long, default_value_t = 0)]
    pub preview_edge: u32,
    /// Refuse a `sidecar` job containing unsupported settings, spots or masks
    /// instead of skipping them with warnings.
    #[arg(long)]
    pub strict: bool,
    /// How an HDR edit renders SDR outputs for jobs without their own `sdr_rendition`:
    /// hdr-off (default) or camera-raw (tone-mapped from the pre-limit HDR master,
    /// falling back to hdr-off when the HDR master is refused).
    #[arg(long, value_enum, default_value_t = SdrRenditionArg::HdrOff)]
    pub sdr_rendition: SdrRenditionArg,
}

/// One job of a `render-batch` list. Each job specifies `xmp`, `sidecar`, or
/// both (`sidecar` is read under photo-settings rules first, then `xmp` is
/// layered on top).
#[derive(serde::Deserialize)]
struct Job {
    #[serde(default)]
    sidecar: Option<PathBuf>,
    #[serde(default)]
    xmp: Option<PathBuf>,
    output: PathBuf,
    #[serde(default)]
    max_edge: u32,
    #[serde(default)]
    color_space: Option<String>,
    #[serde(default)]
    sdr_rendition: Option<String>,
}

/// A color space by the names `--color-space` and the automation socket use.
pub fn parse_color_space(name: &str) -> Result<OutputSpace, String> {
    OutputSpace::from_name(name)
        .ok_or_else(|| format!("unknown color space {name:?}; use srgb, adobe-rgb or prophoto"))
}

/// Refuses an `output` whose format can't hold `space`, before anything renders.
pub fn check_output(output: &Path, space: OutputSpace) -> Result<()> {
    Format::from_path(output)
        .ok_or_else(|| anyhow!("Export extension must be {}", Format::extensions_listed()))?
        .supports(space)
}

/// Looks up a photo's stored edit in a catalog (`--catalog`).
pub type CatalogEditFn<'a> = &'a dyn Fn(&Path, &Path, &mut dyn Write) -> Result<edits::EditRecord>;

/// Loads a legacy `*.rawmakase.json` sidecar when `--catalog` is not given.
pub type LegacySidecarFn<'a> = &'a dyn Fn(&Path) -> Result<Option<model::recipe::Recipe>>;

/// Resolves extension filters attached to a recipe into engine-ready kernels.
pub type FilterResolverFn<'a> =
    &'a dyn Fn(&model::recipe::Recipe) -> develop::filters::ResolvedFilters;

/// What the commands run in: the library's context, made from the desktop's
/// folders, caches and GPU, and what else the desktop keeps that they use.
pub struct Desktop<'a> {
    /// Makes the context every photo is opened, edited, rendered and exported
    /// in, with the GPU (opened, and its exports on it) when the command's
    /// `--gpu` asks: the one input that decides where a command renders.
    pub context: &'a dyn Fn(bool) -> Result<Context>,
    /// The same folders and caches as the crates' handles, for what the
    /// library doesn't do: reading a catalog's or a legacy sidecar's edit,
    /// and the developer's outputs (`--tap`, `--hdr`, `--fast`), which are
    /// written on the engine.
    pub libraries: &'a libraries::Libraries,
    /// The raw defaults chosen in Preferences, read only when a photo without
    /// an edit starts from them: reading them can read presets, and a preset
    /// on a stalled share must not hold up a render that doesn't use it.
    pub raw_defaults: &'a dyn Fn() -> RawDefaults,
    /// Looks up a photo's stored edit in a catalog (`--catalog`), supplied by
    /// the desktop binary so `render_command` stays free of `rawmakase-catalog`.
    pub catalog_edit: Option<CatalogEditFn<'a>>,
    /// Loads a legacy `*.rawmakase.json` sidecar when `--catalog` is not given,
    /// supplied by the desktop binary so `render_command` stays free of
    /// `rawmakase-catalog`.
    pub legacy_sidecar: Option<LegacySidecarFn<'a>>,
    /// Resolves extension filters attached to a recipe, supplied by the desktop
    /// binary so `render_command` stays free of extension runtime crates.
    pub filter_resolver: Option<FilterResolverFn<'a>>,
}

/// The library's context for the command line's `render` and `render-batch`:
/// the folders and caches [`crate::environment::libraries`]
/// has, read with no decode added ([`with_desktops_cache`]); AI Denoise's model in this computer's own data
/// folder and every runtime the environment finds, tried in order, and, with `gpu`, the GPU the
/// desktop opens unless `RAWMAKASE_EXPORT_GPU=0` turns it off.
pub fn context(
    folder: Option<&std::path::Path>,
    limits: library::CacheLimits,
    gpu: bool,
) -> anyhow::Result<library::Context> {
    use library::{Context, Gpu};
    let off = crate::environment::export_gpu_off();
    let builder = with_desktops_cache(
        Context::builder().data_dirs(crate::environment::asset_dirs()),
        crate::environment::cache_dir(),
        &crate::environment::cache_build_id(),
        folder,
        limits,
    );
    let builder = builder
        .local_data_dir(crate::environment::local_data_dir())
        .gpu(if gpu && !off {
            Gpu::Open(library_gpu())
        } else {
            Gpu::Off
        })
        .gpu_exports(gpu && !off);
    // Every runtime the desktop finds, tried in order until one loads.
    Ok(builder
        .onnx_runtimes(crate::environment::onnx_runtime())
        .build()?)
}

/// `builder` with the desktop's cache at `cache`, keyed by `build`, its
/// entries in `folder` when Preferences chose one, and its `limits` (which
/// AI Denoise's results and Camera Look's fits are kept to): read, with no
/// decode added. A command renders a photo once, and a full decode is
/// hundreds of megabytes the desktop's own entries would be evicted for.
fn with_desktops_cache(
    builder: library::ContextBuilder,
    cache: std::path::PathBuf,
    build: &str,
    folder: Option<&std::path::Path>,
    limits: library::CacheLimits,
) -> library::ContextBuilder {
    let builder = builder.cache(cache, limits, build).keep_decodes(false);
    match folder {
        Some(folder) => builder.cache_folder(folder),
        None => builder,
    }
}

/// The desktop's GPU options as the library takes them: the backends the desktop
/// opens, in the library's order, and DirectX 12's compiler's folder.
fn library_gpu() -> library::GpuOptions {
    use library::{GpuBackend, GpuOptions, wgpu};
    let options = crate::environment::gpu_options();
    // A backend the library gains later is one the desktop doesn't open.
    let backend = |b: GpuBackend| match b {
        GpuBackend::Metal => Some(wgpu::Backends::METAL),
        GpuBackend::Vulkan => Some(wgpu::Backends::VULKAN),
        GpuBackend::Dx12 => Some(wgpu::Backends::DX12),
        _ => None,
    };
    let dxc_dir = match &options.backend_options.dx12.shader_compiler {
        wgpu::Dx12Compiler::DynamicDxc { dxc_path, .. } => std::path::Path::new(dxc_path)
            .parent()
            .map(std::path::Path::to_path_buf),
        _ => None,
    };
    GpuOptions {
        backends: GpuBackend::ALL
            .iter()
            .copied()
            .filter(|&b| backend(b).is_some_and(|b| options.backends.contains(b)))
            .collect(),
        flags: options.flags,
        power_preference: options.power_preference,
        dxc_dir,
    }
}

/// The desktop's raw defaults, `desktop`, as the library's choices.
pub fn library_raw_defaults(desktop: &raw_defaults::RawDefaults) -> RawDefaults {
    use library::DefaultChoice;
    use raw_defaults::DefaultChoice as Desktop;
    let choice = |c: &Desktop| match c {
        Desktop::Adobe => DefaultChoice::Adobe,
        Desktop::Rawmakase => DefaultChoice::Rawmakase,
        Desktop::CameraSettings => DefaultChoice::CameraSettings,
        Desktop::Preset { id, name } => DefaultChoice::Preset {
            id: id.clone(),
            name: name.clone(),
        },
        Desktop::Profile { name, uuid } => DefaultChoice::Profile {
            name: name.clone(),
            uuid: uuid.clone(),
        },
    };
    RawDefaults {
        master: choice(&desktop.master),
        camera_overrides: desktop.camera_overrides,
        cameras: desktop
            .cameras
            .iter()
            .map(|c| library::CameraDefault {
                camera: c.camera.clone(),
                choice: choice(&c.choice),
            })
            .collect(),
        styles: desktop
            .styles
            .iter()
            .map(|s| library::StyleDefault {
                camera: s.camera.clone(),
                style: s.style.clone(),
                choice: choice(&s.choice),
            })
            .collect(),
        lens_profile_corrections: desktop.lens_profile_corrections,
        remove_chromatic_aberration: desktop.remove_chromatic_aberration,
        apply_aspect_marker: desktop.apply_aspect_marker,
    }
}

/// `converted`, which `edit` became, with the profile `edit` has where that is
/// still `chosen`'s, the edit as `--profile` left it: `--xmp` may have set
/// another since. Converting a colour negative takes RAWmakase Color, the default
/// look, for RAWmakase Standard; one the command line chose is no default, and
/// stays. The library can't tell the two apart.
fn keeping_profile(
    converted: library::Recipe,
    edit: &library::Recipe,
    chosen: &library::Recipe,
) -> Result<library::Recipe> {
    let saved = |r: &library::Recipe| model::saved_format::from_text(&r.to_json());
    let profile = saved(edit)?.profile;
    if profile != saved(chosen)?.profile {
        return Ok(converted);
    }
    let mut recipe = saved(&converted)?;
    recipe.profile = profile;
    Ok(library::Recipe::from_json(&model::saved_format::to_text(
        &recipe,
    ))?)
}

/// Refuses AI Denoise without its model in the command's words, before the
/// library's checks of what the context was given: a missing model is what a
/// user of the command line can do something about.
fn ensure_ai_denoise_installed(ai: Option<&AiDenoise>) -> Result<()> {
    ensure!(
        ai.is_none_or(AiDenoise::is_installed),
        "AI Denoise is on but its model is not installed"
    );
    Ok(())
}

/// Refuses AI Upscale without its model in the command's words.
fn ensure_ai_upscale_installed(ai: Option<&AiUpscale>) -> Result<()> {
    ensure!(
        ai.is_none_or(AiUpscale::is_installed),
        "AI Upscale is on but its model is not installed"
    );
    Ok(())
}

/// How long a command waits for AI Denoise's worker to end once its renders
/// are done: a run stalled on a network share must not hold up the exit.
const AI_DENOISE_DEADLINE: Duration = Duration::from_secs(3);

/// `rawmakase render`: develops `o.input` with the edit its options choose and writes
/// it to `o.output`, or the stage or HDR master they ask for. An existing output is
/// refused without `o.overwrite`.
///
/// Every output is the library's export of the photo it opened, but the
/// developer's: a stage tap, an HDR master (`--hdr`) and a half-size render
/// (`--fast`), which the library doesn't make, are written on the engine from
/// the same edit ([`developer_output`]).
pub fn render(
    o: &Render,
    desktop: &Desktop<'_>,
    cancel: Cancel<'_>,
    console: &mut Console<'_>,
) -> Result<()> {
    let ctx = &(desktop.context)(o.gpu)?;
    let input = &o.input;
    let output = &o.output;
    ensure!(
        o.jxl_quality.is_none() || Format::from_path(output) == Some(Format::Jxl),
        "--jxl-quality is for a .jxl output"
    );
    ensure!(
        o.quality.is_none() || Format::from_path(output) == Some(Format::Jpeg),
        "--quality is for a .jpg or .jpeg output; a .jxl output takes --jxl-quality"
    );
    if let Some(encoding) = o.hdr_output() {
        let format = Format::from_path(output).ok_or_else(|| {
            anyhow!(
                "An HDR export is a TIFF, JPEG XL or gain-map JPEG: name the output .tif, .tiff, .jxl or .jpg"
            )
        })?;
        Format::check_hdr(format, encoding)?;
    }
    ensure!(
        o.sdr_rendition == SdrRenditionArg::HdrOff
            || o.hdr_export.is_none_or(|t| t == HdrTransferArg::GainMap),
        "--sdr-rendition camera-raw applies only to SDR exports and --hdr-export gain-map"
    );
    if o.tap.is_none() && !o.hdr && o.hdr_export.is_none() {
        check_output(output, o.color_space)?;
    }
    ensure!(
        o.sidecar.is_none() || (o.recipe.is_none() && o.catalog.is_none()),
        "--sidecar cannot be combined with --recipe or --catalog"
    );
    ensure!(
        !o.strict || o.sidecar.is_some(),
        "--strict requires --sidecar"
    );
    let sidecar = o
        .sidecar
        .as_deref()
        .map(|path| ctx.load_photo_settings(path))
        .transpose()?;
    let t = Instant::now();
    let opened_identity = storage::Identity::read(input);
    let photo = ctx.open(input, cancel)?;
    let opened_identity = opened_identity.with_context(|| input.display().to_string())?;
    let explicit_profile = o
        .profile
        .as_deref()
        .map(|path| photo.load_profile(path))
        .transpose()?;
    let mut edit = match (&o.recipe, sidecar.is_some()) {
        (Some(path), _) => ctx.recipe_from_preset(path)?,
        // A photo's own Lightroom/Camera Raw sidecar is stored relative to
        // Adobe Default (and rendered defaults with HDR off for rendered
        // files), so Preferences raw defaults and legacy sidecars do not apply
        // beneath it.
        (None, true) => photo.adobe_default()?,
        (None, false) => starting_edit(o, desktop, ctx, &photo, cancel, console.err)?,
    };
    let decode = if o.fast { Decode::Half } else { Decode::Full };
    // Decoded once it is needed: by a sidecar, XMP or Auto, which measure it,
    // and by the export, which uses it. A developer's output decodes on the
    // engine, or reads the desktop's full decode from the cache when it has one.
    let decoded = std::cell::OnceCell::new();
    let image = || -> Result<&library::Image> {
        if decoded.get().is_none() {
            let _ = decoded.set(photo.decode(decode, cancel)?);
        }
        Ok(decoded.get().expect("decoded"))
    };
    let mut printed_skipped = Vec::new();
    if let Some(preset) = sidecar {
        let measured = if preset.measures_photo() {
            Some(image()?)
        } else {
            None
        };
        let applied = if o.strict {
            photo.apply_settings(&edit, &preset, measured)?
        } else {
            photo.apply_settings_lenient(&edit, &preset, measured)?
        };
        for warning in applied.skipped {
            if !printed_skipped.contains(&warning) {
                writeln!(console.err, "{}: {warning}", output.display())?;
                printed_skipped.push(warning);
            }
        }
        if let Some(why @ GuidedUpright::Partial(_)) = applied.upright {
            writeln!(console.err, "{}: {why}", output.display())?;
        }
        edit = applied.recipe;
    }
    if let Some(e) = o.exposure {
        photo.set(&mut edit, Parameter::Exposure, e)?;
    }
    // The edit as `--profile` left it, for `--negative` to keep that profile.
    let mut chosen = None;
    if let Some(profile) = &explicit_profile {
        // A chosen profile starts at 100%, as in the app.
        photo.set_profile(&mut edit, profile)?;
        chosen = Some(edit.clone());
    }
    edit.validate()?;
    if let Some(path) = &o.xmp {
        let preset = if o.sidecar.is_none()
            && rawmakase_interop::xmp::is_sidecar_for_photo(path, &o.input)
        {
            ctx.load_photo_settings(path)?
        } else {
            ctx.load_preset(path)?
        };
        // Whole, with what the XMP records (Upright's corrections), or
        // refused; decoded first only when it measures the photo.
        let measured = if preset.measures_photo() {
            Some(image()?)
        } else {
            None
        };
        let applied = photo.apply_settings(&edit, &preset, measured)?;
        for warning in applied.skipped {
            if !printed_skipped.contains(&warning) {
                writeln!(console.err, "{}: {warning}", output.display())?;
                printed_skipped.push(warning);
            }
        }
        // Guides corrected only as nearly as they allow say why here, once;
        // the export measures guides that corrected nothing and notes them.
        if let Some(why @ GuidedUpright::Partial(_)) = applied.upright {
            writeln!(console.err, "{}: {why}", output.display())?;
        }
        edit = applied.recipe;
        if let Some(e) = o.exposure {
            photo.set(&mut edit, Parameter::Exposure, e)?;
        }
    }
    if let Some(asked) = o.negative {
        let film = match asked {
            NegativeArg::Color => Some(Film::Color),
            NegativeArg::Bw => Some(Film::BlackWhite),
            // The edit's own conversion, a recipe's or a catalog's, is someone's
            // choice and stays; only a photo without one is given the file's.
            NegativeArg::Auto if edit.negative().is_some() => None,
            NegativeArg::Auto => Some(photo.film_of()),
        };
        if let Some(film) = film {
            let converted = photo.convert_negative(&edit, film);
            edit = match &chosen {
                Some(chosen) => keeping_profile(converted, &edit, chosen)?,
                None => converted,
            };
        }
        let film = match edit.negative() {
            Some(Film::Color) => "color",
            Some(Film::BlackWhite) => "bw",
            None => "none",
        };
        writeln!(console.err, "Negative: {film}")?;
    }
    if o.auto_levels {
        ensure!(
            edit.negative().is_some(),
            "--auto-levels measures a negative conversion: add --negative, or start from an edit that has one"
        );
        let t = Instant::now();
        edit = photo.auto_negative_levels(&edit, image()?, cancel)?;
        writeln!(console.err, "Auto negative levels ({:?})", t.elapsed())?;
    }
    if o.auto_wb {
        let t = Instant::now();
        edit = photo.auto_white_balance(&edit, image()?, cancel)?;
        writeln!(
            console.err,
            "Auto white balance ({:?}): temperature {:.0} tint {:+.0}",
            t.elapsed(),
            photo.value(&edit, Parameter::Temperature),
            photo.value(&edit, Parameter::Tint)
        )?;
    }
    if o.auto {
        let t = Instant::now();
        edit = photo.auto_tone(&edit, image()?, cancel)?;
        let value = |parameter| photo.value(&edit, parameter);
        writeln!(
            console.err,
            "Auto ({:?}): exposure {:+.2} contrast {:+.0} highlights {:+.0} shadows {:+.0} whites {:+.0} blacks {:+.0} vibrance {:+.0} saturation {:+.0}",
            t.elapsed(),
            value(Parameter::Exposure),
            value(Parameter::Contrast) * 100.,
            value(Parameter::Highlights) * 100.,
            value(Parameter::Shadows) * 100.,
            value(Parameter::Whites) * 100.,
            value(Parameter::Blacks) * 100.,
            value(Parameter::Vibrance) * 100.,
            value(Parameter::Saturation) * 100.
        )?;
    }
    if let Some(path) = &o.save_recipe {
        ensure!(!path.exists(), "Recipe output already exists");
        photo.save_as_preset(&edit, path)?;
    }
    let raw_edit = model::saved_format::from_text(&edit.to_json())?;
    let has_filters = raw_edit.has_active_filters();
    if o.tap.is_some() || o.hdr || o.fast || (has_filters && desktop.filter_resolver.is_some()) {
        // Let go of the library's decode first, to hold one image at a time:
        // the engine decodes its own, unless the desktop's cache has it.
        drop(decoded);
        return developer_output(o, desktop, &edit, &opened_identity, t, cancel, console);
    }
    let edit = if has_filters {
        warn_omitted_filters(&raw_edit, console.err)?;
        let mut stripped = raw_edit;
        stripped.filters.clear();
        for m in &mut stripped.masks {
            m.filters.clear();
        }
        library::Recipe::from_json(&model::saved_format::to_text(&stripped))?
    } else {
        edit
    };
    // Held while the photo exports, which uses it rather than decode again.
    let image = image()?;
    let developed = t.elapsed();
    // Refused in the engine's words, which the command has always printed.
    ensure!(
        o.hdr_export.is_none() || edit.hdr(),
        "This edit has HDR off"
    );
    let ai = edit.uses_ai_denoise().then(|| ctx.ai_denoise());
    ensure_ai_denoise_installed(ai.as_ref())?;
    let upscale = edit.uses_ai_upscale().then(|| ctx.ai_upscale());
    ensure_ai_upscale_installed(upscale.as_ref())?;
    let mut request = ExportRequest::new(output);
    request.settings = ExportSettings {
        color_space: o.color_space,
        hdr: o.hdr_output(),
        sdr_rendition: o.sdr_rendition.into(),
        quality: o
            .jxl_quality
            .or(o.quality)
            .unwrap_or(ExportSettings::default().quality),
        jxl_lossy: o.jxl_quality.is_some(),
        long_edge: (o.max_edge > 0).then_some(o.max_edge),
        ..command_line_settings()
    };
    request.existing = if o.overwrite {
        Existing::Replace
    } else {
        Existing::Refuse
    };
    request.set_ai_denoise(ai.clone());
    request.set_ai_upscale(upscale.clone());
    let exported = photo.export(&edit, &request, cancel, |_| {});
    if let Some(ai) = ai {
        ai.stop(AI_DENOISE_DEADLINE);
    }
    if let Some(upscale) = upscale {
        upscale.stop(AI_DENOISE_DEADLINE);
    }
    let exported = exported?;
    // What the export had to say of the file, as the desktop's says it.
    for notice in &exported.notices {
        writeln!(console.err, "{}: {notice}", output.display())?;
    }
    if exported.hdr_peak.is_some() || o.hdr_export.is_some() {
        writeln!(
            console.out,
            "{}x{} HDR export, peak {} | total {:?}",
            exported.width,
            exported.height,
            exported.hdr_peak.unwrap_or_default(),
            t.elapsed()
        )?;
        return Ok(());
    }
    let rendered = t.elapsed() - developed;
    let stats = image.stats();
    writeln!(
        console.out,
        "{}x{} | develop {:?} | render {:?} | total {:?} | camera max {:.4} | scale {:.6} | integer clipped {}",
        exported.width,
        exported.height,
        developed,
        rendered,
        t.elapsed(),
        stats.highest_level,
        stats.scale,
        stats.clipped_samples
    )?;
    Ok(())
}

/// Emits stderr warnings when standalone `rawmakase-cli` renders a recipe with
/// active extension filters (which require the desktop binary's filter runtime).
fn warn_omitted_filters(recipe: &model::recipe::Recipe, err: &mut dyn Write) -> Result<()> {
    let shown = recipe.as_rendered();
    for f in shown.filters.iter().filter(|f| f.enabled) {
        writeln!(
            err,
            "warning: omitting extension filter {}/{} (extension filters require the desktop rawmakase binary)",
            f.extension_id, f.filter_id
        )?;
    }
    for m in shown
        .masks
        .iter()
        .filter(|m| !m.hidden && !m.components.is_empty() && m.amount > 0.)
    {
        for f in m.filters.iter().filter(|f| f.enabled) {
            writeln!(
                err,
                "warning: omitting masked extension filter {}/{} (extension filters require the desktop rawmakase binary)",
                f.extension_id, f.filter_id
            )?;
        }
    }
    Ok(())
}

/// What the command line writes besides the pixels: the camera's EXIF, as
/// `render` always has, and none of the develop settings or descriptive
/// metadata the desktop's dialog adds.
fn command_line_settings() -> ExportSettings {
    ExportSettings {
        develop: false,
        // A JPEG XL is lossless unless `render --jxl-quality` asks.
        jxl_lossy: false,
        ..ExportSettings::default()
    }
}

/// A saved, Lightroom or legacy sidecar edit wins over the raw defaults.
/// An orientation alone turns the defaults without replacing them.
fn starting_edit(
    o: &Render,
    desktop: &Desktop<'_>,
    ctx: &Context,
    photo: &library::Photo,
    cancel: Cancel<'_>,
    err: &mut dyn Write,
) -> Result<library::Recipe> {
    let library_recipe = |r: &model::recipe::Recipe| -> Result<library::Recipe> {
        Ok(library::Recipe::from_json(&model::saved_format::to_text(
            r,
        ))?)
    };
    let defaults = |err: &mut dyn Write| -> Result<library::Recipe> {
        let started = photo.starting_recipe(&ctx.raw_defaults(&(desktop.raw_defaults)()))?;
        if let Some(note) = &started.note {
            writeln!(err, "{note}")?;
        }
        Ok(started.recipe)
    };
    let input = &o.input;
    let libraries = desktop.libraries;
    let recipe = match &o.catalog {
        None => match desktop.legacy_sidecar {
            Some(load) => load(input)?,
            None => None,
        },
        Some(catalog) => {
            let lookup = desktop
                .catalog_edit
                .ok_or_else(|| anyhow!("--catalog is not supported without catalog support"))?;
            let record = lookup(catalog, input, err)?;
            if let Some(saved) = record.saved(input.as_path())? {
                return library_recipe(&saved.recipe);
            }
            if record.lightroom().is_none() && record.orientation.is_none() {
                return defaults(err);
            }
            // Follow the library's content-based decision, even for a RAW named .tif or .jpg.
            // Read only the raster header, not its pixels a second time.
            let metadata = if photo.metadata().rendered {
                rawmakase_decode::raster::edit_metadata(input)?
            } else {
                photo::open(input, &libraries.lenses)?.metadata
            };
            if record.lightroom().is_none() {
                let edit = defaults(err)?;
                if record.orientation == Some(model::orientation::Orientation::source(&metadata)) {
                    return Ok(edit);
                }
                let mut recipe = model::saved_format::from_text(&edit.to_json())?;
                edits::orient(&mut recipe, &metadata, record.orientation);
                return library_recipe(&recipe);
            }
            let profiles = camera_look::with_default(
                input,
                &libraries.lenses,
                &libraries.fits,
                &metadata,
                libraries.profiles.installed(&metadata).0,
                cancel,
            );
            // The record has an edit, so the raw defaults are never read.
            let resolved = edits::resolve(
                &record,
                input,
                &metadata,
                &profiles,
                &raw_defaults::DevelopDefaults::default(),
            )?;
            for warning in &resolved.warnings {
                writeln!(err, "{warning}")?;
            }
            Some(resolved.recipe)
        }
    };
    match recipe {
        Some(r) => library_recipe(&r),
        None => defaults(err),
    }
}

/// `render --tap`, `--hdr` and `--fast`, the developer's outputs: `edit`
/// rendered on the engine from the photo's full decode in the desktop's
/// cache, else decoded again (always, at half size, with `--fast`), and
/// written as the option asks. Not the library's: a stage of the
/// pipeline, an HDR master in linear ProPhoto RGB and a half-size export are
/// RAWmakase's own tools.
#[allow(clippy::too_many_arguments)]
fn developer_output(
    o: &Render,
    desktop: &Desktop<'_>,
    edit: &library::Recipe,
    opened_identity: &storage::Identity,
    started: Instant,
    cancel: Cancel<'_>,
    console: &mut Console<'_>,
) -> Result<()> {
    let (input, output) = (&o.input, &o.output);
    let edit = model::saved_format::from_text(&edit.to_json())?;
    let libraries = desktop.libraries;
    // Read before decoding: AI Denoise's result and filtered exports must be of the
    // exact same file that `ctx.open` opened.
    let file = storage::Identity::read(input)?;
    ensure!(
        file == *opened_identity,
        "{}: file changed on disk while rendering",
        input.display()
    );
    let decode = if o.fast {
        camera_data::Decode::Half
    } else {
        camera_data::Decode::full(Default::default())
    };
    let (im, half) = match photo::open_by_content(input, &libraries.lenses, cancel)? {
        photo::Opened::Raw(raw) => {
            // The desktop's full decode, when its cache has one: read from there
            // rather than decoded again.
            let cached = (!o.fast)
                .then(|| {
                    decode::FullSize::of_version(
                        Some(&file),
                        Default::default(),
                        libraries.decoded.clone(),
                    )
                    .cached(&raw.metadata)
                })
                .flatten();
            let im = match cached {
                Some(im) => im,
                None => raw.develop(decode, cancel)?,
            };
            (im, o.fast)
        }
        photo::Opened::Rendered(im) => {
            if o.fast {
                writeln!(
                    console.err,
                    "{}: --fast only applies to RAW files; rendering full image",
                    input.display()
                )?;
            }
            (im, false)
        }
    };
    let after_open = storage::Identity::read(input)?;
    ensure!(
        after_open == *opened_identity,
        "{}: file changed on disk while rendering",
        input.display()
    );
    // What the edit has yet to measure is measured on the full decode, as the
    // library's export measures it; `--fast`'s half-size image would give
    // other corrections, so it renders without them.
    let mut edit = edit;
    if !half
        && let Some(issue) = develop::upright::complete(&mut edit, &im)
        && edit.upright.mode == model::transform::UprightMode::Guided
    {
        writeln!(console.err, "{}: {}", output.display(), issue.message())?;
    }
    if let Some(tap) = o.tap {
        // A stage tap renders without AI Denoise or AI Upscale: refused rather
        // than written as if the recipe had none.
        ensure!(
            !edit.as_rendered().ai_denoise.renders(),
            "--tap does not render AI Denoise; switch it off in the recipe"
        );
        ensure!(
            !edit.as_rendered().ai_upscale.renders(),
            "--tap does not render AI Upscale; switch it off in the recipe"
        );
        let stage = match tap {
            Tap::SceneInput => develop::quality::Stage::SceneInput,
            Tap::SceneOutput => develop::quality::Stage::SceneOutput,
        };
        let out = match &o.rule_dump {
            Some(dump) => {
                develop::quality::render_stage_dumping_rule(&im, &edit, stage, dump, cancel)?
            }
            None => develop::quality::render_stage(&im, &edit, stage, cancel)?,
        };
        return save_stage(output, input, out, o.overwrite);
    }
    let developed = started.elapsed();
    let im = Arc::new(im);
    let ai = ai_source(desktop, input, &file, &im, &edit, cancel)?;
    let backend = if o.gpu {
        crate::environment::export_backend()
    } else {
        develop::ExportBackend::cpu_only()
    };
    let resolved_filters = if edit.has_active_filters() {
        match desktop.filter_resolver {
            Some(resolve) => {
                let resolved = resolve(&edit);
                for notice in &resolved.notices {
                    writeln!(console.err, "{}: {}", output.display(), notice.message)?;
                }
                resolved
            }
            None => {
                warn_omitted_filters(&edit, console.err)?;
                develop::filters::ResolvedFilters::none()
            }
        }
    } else {
        develop::filters::ResolvedFilters::none()
    };
    if o.hdr {
        let (out, notices) = backend.render_hdr_with_filters(
            &im,
            &edit.checked()?,
            ai.as_ref(),
            o.max_edge,
            &resolved_filters,
            cancel,
        )?;
        for notice in &notices {
            writeln!(console.err, "{}: {}", output.display(), notice.message)?;
        }
        let peak = out.brightest();
        let rendered = rendered::Rendered {
            width: out.width,
            height: out.height,
            pixels: out.pixels,
        };
        save_stage(output, input, rendered, o.overwrite)?;
        writeln!(
            console.out,
            "{}x{} HDR master, peak {} | total {:?}",
            out.width,
            out.height,
            peak,
            started.elapsed()
        )?;
        return Ok(());
    }
    let export_options = ExportOptions {
        max_edge: o.max_edge,
        quality: o
            .jxl_quality
            .or(o.quality)
            .unwrap_or(ExportOptions::default().quality),
        jxl_lossy: o.jxl_quality.is_some(),
        ..Default::default()
    };
    let replace = if o.overwrite {
        export::Replace::Overwrite
    } else {
        export::Replace::NoClobber
    };
    if let Some(encoding) = o.hdr_output() {
        // `--fast --hdr-export` or filtered HDR export.
        let checked = edit.checked()?;
        let (width, height, peak, pixels, notices) = if encoding.gain_map {
            let (master, base, notices) = if o.sdr_rendition == SdrRenditionArg::CameraRaw {
                develop::render_hdr_and_camera_raw_sdr_with_filters(
                    &im,
                    &checked,
                    ai.as_ref(),
                    o.max_edge,
                    &resolved_filters,
                    cancel,
                )?
            } else {
                backend.render_hdr_and_sdr_with_filters(
                    &im,
                    &checked,
                    ai.as_ref(),
                    o.max_edge,
                    &resolved_filters,
                    cancel,
                )?
            };
            let pair = export::GainMapPixels::new(base, &master)?;
            let (w, h, peak) = (master.width, master.height, pair.metadata.peak());
            let pixels = export::Pixels::GainMap(pair);
            (w, h, peak, pixels, notices)
        } else {
            let (master, notices) = backend.render_hdr_with_filters(
                &im,
                &checked,
                ai.as_ref(),
                o.max_edge,
                &resolved_filters,
                cancel,
            )?;
            let (w, h) = (master.width, master.height);
            let pixels = export::HdrPixels::encode(&master, encoding);
            let peak = pixels.brightest();
            let pixels = export::Pixels::Hdr(pixels);
            (w, h, peak, pixels, notices)
        };
        for notice in &notices {
            writeln!(console.err, "{}: {}", output.display(), notice.message)?;
        }
        if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        export::export_pixels(
            output,
            input,
            &pixels,
            &im.metadata,
            &export_options,
            &export::Embed {
                camera: Some(
                    photo::camera_exif(input)
                        .unwrap_or_else(|| export::job::stand_in(input, &im.metadata)),
                ),
                ..Default::default()
            },
            replace,
            None,
        )?;
        writeln!(
            console.out,
            "{width}x{height} HDR export, peak {peak} | total {:?}",
            started.elapsed()
        )?;
        return Ok(());
    }
    let (out, notices) = if o.sdr_rendition == SdrRenditionArg::CameraRaw && edit.hdr.is_active() {
        let rendered = develop::render_camera_raw_sdr_with_filters(
            &im,
            &edit.checked()?,
            ai.as_ref(),
            o.max_edge,
            o.color_space,
            &resolved_filters,
            cancel,
        )?;
        if let Some(why) = rendered.fallback_reason {
            writeln!(
                console.err,
                "{}: {}",
                output.display(),
                export::job::sdr_fallback_note(&why)
            )?;
        }
        (rendered.image, rendered.notices)
    } else {
        let target_format = Format::from_path(output).unwrap_or(Format::Jpeg);
        let pixel_format = export::job::pixel_format_for(target_format, false);
        backend.render_export_with_filters(
            &im,
            &edit.checked()?,
            ai.as_ref(),
            o.max_edge,
            o.color_space,
            pixel_format,
            &resolved_filters,
            cancel,
        )?
    };
    for notice in &notices {
        writeln!(console.err, "{}: {}", output.display(), notice.message)?;
    }
    let rendered = started.elapsed() - developed;
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    export::export_image(
        output,
        input,
        &out,
        &im.metadata,
        &export_options,
        &export::Embed {
            camera: Some(
                photo::camera_exif(input)
                    .unwrap_or_else(|| export::job::stand_in(input, &im.metadata)),
            ),
            ..Default::default()
        },
        replace,
    )?;
    let max = im.pixels.iter().flatten().copied().fold(0f32, f32::max);
    writeln!(
        console.out,
        "{}x{} | develop {:?} | render {:?} | total {:?} | camera max {:.4} | scale {:.6} | integer clipped {}",
        out.width(),
        out.height(),
        developed,
        rendered,
        started.elapsed(),
        max,
        im.scale_factor,
        im.scale_clipped
    )?;
    Ok(())
}

/// The AI source (AI Denoise or AI Upscale) of a developer's output of `path`
/// (its full-size plain `image`, decoded from the file as `file` identifies it)
/// when `edit` renders one: from the model installed where the app keeps it,
/// run on a service of the command's own, which is stopped with a deadline once
/// the source is made, so its worker and model are gone before the render.
/// Never the plain image in its place: without one, the error says why.
fn ai_source(
    desktop: &Desktop<'_>,
    path: &Path,
    file: &storage::Identity,
    image: &Arc<camera_data::CameraImage>,
    edit: &model::recipe::Recipe,
    cancel: Cancel<'_>,
) -> Result<Option<develop::AiSource>> {
    use rawmakase_decode::ai::denoise::AiBase;
    use rawmakase_decode::ai::upscale::UpscaleBase;
    let rendered = edit.as_rendered();
    if rendered.ai_upscale.renders() {
        ensure!(
            !image.fast,
            "AI Upscale needs the full-size image; render without --fast"
        );
        let model = crate::environment::ai_upscale_model();
        ensure!(
            ai_upscale::pack::is_installed_in(&model),
            "AI Upscale is on but its model is not installed"
        );
        let service = ai_upscale::Service::new(
            desktop.libraries.ai_upscale.clone(),
            crate::environment::onnx_runtime(),
        );
        service.set_model(Some(model));
        let source = service
            .get(path, file, image, cancel)
            .map(develop::AiSource::upscale)
            .map_err(rawmakase_decode::ai::upscale::failed);
        service.stop_within(AI_DENOISE_DEADLINE);
        return source.map(Some);
    }
    if !rendered.ai_denoise.renders() {
        return Ok(None);
    }
    ensure!(
        !image.fast,
        "AI Denoise needs the full-size image; render without --fast"
    );
    let model = crate::environment::ai_denoise_model();
    ensure!(
        ai_denoise::pack::is_installed_in(&model),
        "AI Denoise is on but its model is not installed"
    );
    let service = ai_denoise::Service::new(
        desktop.libraries.ai_denoise.clone(),
        crate::environment::onnx_runtime(),
    );
    service.set_model(Some(model));
    let source = service
        .get(path, file, image, cancel)
        .and_then(|ai| develop::AiSource::recover(Arc::unwrap_or_clone(ai), cancel))
        .map_err(rawmakase_decode::ai::failed);
    service.stop_within(AI_DENOISE_DEADLINE);
    source.map(Some)
}

/// `rawmakase render-batch`: develops `o.input` once and renders each job of
/// `o.jobs` with its own XMP over the photo's Adobe Default, at its own size and
/// color space. A job whose output exists is skipped; one that fails is reported on
/// `console.err` and the others still render, so only a list that can't be read, or a
/// photo that can't be developed, fails the command. AI Denoise's service is made
/// for the first job that needs it and serves the rest, so its model loads once.
pub fn render_batch(
    o: &RenderBatch,
    desktop: &Desktop<'_>,
    cancel: Cancel<'_>,
    console: &mut Console<'_>,
) -> Result<()> {
    let ctx = &(desktop.context)(o.gpu)?;
    let input = &o.input;
    let jobs: Vec<Job> = serde_json::from_str(&std::fs::read_to_string(&o.jobs)?)?;
    for job in &jobs {
        ensure!(
            job.sidecar.is_some() || job.xmp.is_some(),
            "Each render-batch job must specify `xmp` or `sidecar`"
        );
    }
    let photo = ctx.open(input, cancel)?;
    // Held while the jobs render: each export uses this decode.
    let image = photo.decode(Decode::Full, cancel)?;
    let preview = (o.preview_edge > 0)
        .then(|| image.preview(o.preview_edge, cancel))
        .transpose()?;
    let default_base = photo
        .starting_recipe(&ctx.raw_defaults(&RawDefaults::default()))?
        .recipe;
    let adobe_base = photo.adobe_default()?;
    let mut ai: Option<AiDenoise> = None;
    let mut upscale: Option<AiUpscale> = None;
    for job in jobs.iter().filter(|j| !j.output.exists()) {
        // What the job had to say, in the desktop's words.
        let rendered = (|| -> Result<Vec<String>> {
            let space = match &job.color_space {
                Some(name) => parse_color_space(name).map_err(anyhow::Error::msg)?,
                None => o.color_space,
            };
            check_output(&job.output, space)?;
            let mut edit = if job.sidecar.is_some() {
                adobe_base.clone()
            } else {
                default_base.clone()
            };
            let mut warnings: Vec<String> = Vec::new();
            if let Some(sidecar) = &job.sidecar {
                let preset = ctx.load_photo_settings(sidecar)?;
                let applied = if o.strict {
                    photo.apply_settings(&edit, &preset, Some(&image))?
                } else {
                    photo.apply_settings_lenient(&edit, &preset, Some(&image))?
                };
                warnings.extend(applied.skipped);
                if let Some(why @ GuidedUpright::Partial(_)) = applied.upright {
                    warnings.push(why.to_string());
                }
                edit = applied.recipe;
            }
            if let Some(xmp) = &job.xmp {
                let preset = if job.sidecar.is_none()
                    && rawmakase_interop::xmp::is_sidecar_for_photo(xmp, &o.input)
                {
                    ctx.load_photo_settings(xmp)?
                } else {
                    ctx.load_preset(xmp)?
                };
                let applied = photo.apply_settings(&edit, &preset, Some(&image))?;
                for warning in applied.skipped {
                    if !warnings.contains(&warning) {
                        warnings.push(warning);
                    }
                }
                // As `render` says it: guides that corrected nothing are noted by
                // the export, which measures them again.
                if let Some(why @ GuidedUpright::Partial(_)) = applied.upright {
                    warnings.push(why.to_string());
                }
                edit = applied.recipe;
            }
            if edit.uses_ai_denoise() && ai.is_none() {
                ai = Some(ctx.ai_denoise());
            }
            if edit.uses_ai_denoise() {
                ensure_ai_denoise_installed(ai.as_ref())?;
            }
            if edit.uses_ai_upscale() && upscale.is_none() {
                upscale = Some(ctx.ai_upscale());
            }
            if edit.uses_ai_upscale() {
                ensure_ai_upscale_installed(upscale.as_ref())?;
            }
            let sdr_rendition = match &job.sdr_rendition {
                Some(name) => SdrRenditionMode::from_key(name).ok_or_else(|| {
                    anyhow!("unknown sdr_rendition {name:?}; use hdr-off or camera-raw")
                })?,
                None => o.sdr_rendition.into(),
            };
            let mut request = ExportRequest::new(&job.output);
            request.settings = ExportSettings {
                color_space: space,
                sdr_rendition,
                quality: o.quality.unwrap_or(ExportSettings::default().quality),
                long_edge: (job.max_edge > 0).then_some(job.max_edge),
                ..command_line_settings()
            };
            request.set_ai_denoise(ai.clone());
            request.set_ai_upscale(upscale.clone());
            let notices = match preview.as_ref().filter(|reduced| reduced.can_export(&edit)) {
                Some(reduced) => {
                    photo
                        .export_image(reduced, &edit, &request, cancel, |_| {})?
                        .notices
                }
                None => photo.export(&edit, &request, cancel, |_| {})?.notices,
            };
            Ok(warnings
                .into_iter()
                .chain(notices.iter().map(ToString::to_string))
                .collect())
        })();
        match rendered {
            Ok(notices) => {
                for notice in notices {
                    writeln!(console.err, "{}: {notice}", job.output.display())?;
                }
            }
            Err(e) => writeln!(console.err, "{}: {e:#}", job.output.display())?,
        }
    }
    if let Some(ai) = ai {
        ai.stop(AI_DENOISE_DEADLINE);
    }
    if let Some(upscale) = upscale {
        upscale.stop(AI_DENOISE_DEADLINE);
    }
    Ok(())
}

/// Writes a stage tap as a 32-bit float TIFF at `output`, with an export's
/// protections: never over a RAW file or the `input` it was rendered from, never over
/// an existing file unless `overwrite`, and encoded beside it before being put in
/// place, so a failed write leaves the destination as it was.
fn save_stage(output: &Path, input: &Path, out: rendered::Rendered, overwrite: bool) -> Result<()> {
    use storage::{RasterFormat, Replace, is_raw, write_atomic};
    ensure!(!is_raw(output), "A stage tap cannot overwrite a RAW file");
    ensure!(
        RasterFormat::of(output) == Some(RasterFormat::Tiff),
        "A stage tap is a TIFF: name the output .tif or .tiff"
    );
    if output.exists() {
        ensure!(
            std::fs::canonicalize(output)? != std::fs::canonicalize(input)?,
            "Cannot overwrite the source"
        );
        ensure!(overwrite, "Output already exists");
    }
    let image = image::Rgb32FImage::from_raw(
        out.width,
        out.height,
        out.pixels.into_iter().flatten().collect(),
    )
    .ok_or_else(|| anyhow!("Stage image has the wrong size"))?;
    let replace = if overwrite {
        Replace::Overwrite
    } else {
        Replace::NoClobber
    };
    write_atomic(output, replace, |file| {
        // Flushed here, so a failed last write fails the tap instead of being lost when
        // the writer is dropped.
        let mut writer = std::io::BufWriter::new(file);
        image.write_to(&mut writer, image::ImageFormat::Tiff)?;
        std::io::Write::flush(&mut writer)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests;
