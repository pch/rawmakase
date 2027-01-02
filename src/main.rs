// A console subsystem puts the generic console icon on the Windows taskbar.
// Command output still attaches to the parent console when there is one.
#![cfg_attr(windows, windows_subsystem = "windows")]
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use rawmakase::commands::{Inspect, InstallModel, LensfunCommand, LutSpace};
use rawmakase::model::recipe::Recipe;
use rawmakase::{camera_data, develop};
use rawmakase_cancel::Cancel;
use std::{path::Path, path::PathBuf, time::Instant};

/// Desktop `rawmakase render` options: all file-only options of
/// [`rawmakase::render_command::Render`] plus `--catalog`.
#[derive(Clone, Debug, clap::Args)]
struct DesktopRender {
    #[command(flatten)]
    render: rawmakase::render_command::Render,
    /// Start from the photo's edit in this RAWmakase catalog (a virtual copy's is
    /// the master's): its saved edit, else its Lightroom edit, else the raw
    /// defaults. Without it, `--sidecar` or a legacy sidecar, else the raw
    /// defaults chosen in Preferences. `--recipe` comes before `--catalog` and
    /// conflicts with `--sidecar`.
    #[arg(long, conflicts_with = "sidecar")]
    catalog: Option<PathBuf>,
}
#[derive(Parser)]
#[command(version, about = "A personal RAW photo editor")]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
    /// A RAWmakase catalog to open, or photo(s) or folder(s) to open with the last catalog
    paths: Vec<PathBuf>,
}
#[derive(Subcommand)]
enum Command {
    /// Control the running desktop app (enable external control in Preferences first).
    // The client crate has its own version; this command is part of the app.
    #[command(version = env!("CARGO_PKG_VERSION"))]
    Control(rawmakase_ctl::Cli),
    /// Serve editing tools over MCP stdio, connected to the running desktop app
    /// (the bundled MCP extension, unless it is disabled in Preferences > Extensions).
    Mcp {
        /// Data folder of the running app; defaults to RAWMAKASE_DATA_DIR or the platform default.
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Import Lightroom DCP and look XMP profiles and .cube and HaldCLUT .png LUTs
    /// (as looks), or the folders holding them, into RAWmakase's profile library.
    ImportProfiles {
        /// The color space the LUTs expect, as Camera Raw's Create Profile
        /// asks; keep sRGB unless the LUT's maker says otherwise.
        #[arg(long, value_enum, default_value_t = LutSpace::Srgb)]
        lut_space: LutSpace,
        #[arg(required = true, num_args = 1..)]
        files: Vec<PathBuf>,
    },
    /// Import Adobe lens profiles (.lcp) for Enable Profile Corrections.
    ImportLensProfiles {
        #[arg(required = true, num_args = 1..)]
        files: Vec<PathBuf>,
    },
    /// Download and install AI Denoise's model pack (RawNIND UtNet2), verifying
    /// each file's size, SHA-256 and receipt, or install from a local folder.
    InstallModel(InstallModel),
    /// Lensfun's community lens profiles (CC BY-SA 3.0, from lensfun.github.io):
    /// what is installed, installing, updating and removing them.
    #[command(subcommand)]
    Lensfun(LensfunCommand),
    /// Extensions: what is installed, installing from a package file or a
    /// GitHub repository, removing, enabling and disabling them, and checking
    /// for updates.
    #[command(subcommand)]
    Extensions(ExtensionsCommand),
    ImportCatalog {
        source: PathBuf,
        output: PathBuf,
    },
    CatalogInfo {
        catalog: PathBuf,
    },
    RelinkCatalog {
        catalog: PathBuf,
        root: i64,
        folder: PathBuf,
    },
    /// Find photos added, deleted, moved or renamed outside RAWmakase in a
    /// catalog folder (by its path on this computer), or in every folder.
    /// Prints what Synchronize Folder would do; --apply does it, accepting
    /// what the review ticks by default. Nothing on disk is changed.
    SyncFolder {
        catalog: PathBuf,
        folder: Option<PathBuf>,
        #[arg(long)]
        apply: bool,
    },
    /// Find on Disk for an offline photo: checks that FILE is photo
    /// PHOTO_ID (a virtual copy stands for its master) and looks beside it
    /// for the other offline photos of its folder. Prints the plan; --apply
    /// relinks what the review ticks by default. Nothing on disk is changed.
    FindPhoto {
        catalog: PathBuf,
        photo_id: i64,
        file: PathBuf,
        #[arg(long)]
        apply: bool,
    },
    Compare {
        input: PathBuf,
        reference: PathBuf,
        output: PathBuf,
        #[arg(long)]
        recipe: Option<PathBuf>,
        #[arg(long, num_args = 2)]
        origin: Option<Vec<u32>>,
    },
    Inspect(Inspect),
    /// Print the system report the Report an Issue dialog shows, for a bug
    /// report. Opens no window, catalog, photo or GPU, so the window's lines
    /// say so.
    SystemInfo,
    /// Render one RAW with several XMP sidecars or presets, developing it once:
    /// for comparisons with Camera Raw. `jobs` is a JSON list of {"xmp",
    /// "sidecar", "output", "max_edge", "color_space", "sdr_rendition"} (each
    /// job sets `xmp`, `sidecar`, or both); existing outputs are skipped. A
    /// job's `color_space` (srgb, adobe-rgb or prophoto) replaces
    /// --color-space, and `sdr_rendition` (hdr-off or camera-raw) replaces
    /// --sdr-rendition.
    RenderBatch(rawmakase::render_command::RenderBatch),
    /// Write a photo's thumbnail, made from what the file holds (a RAW's
    /// embedded preview, a JPEG, PNG, TIFF or HEIC decoded), upright, without
    /// developing it or reading lens profiles: a freedesktop thumbnailer's
    /// `rawmakase thumbnail --size %s %i %o`. OUTPUT is encoded as its
    /// extension says (png, jpg, jpeg, webp; PNG for any other) and replaced
    /// if it exists.
    Thumbnail {
        input: PathBuf,
        output: PathBuf,
        /// The long edge in pixels; never enlarged. Without it, the preview's
        /// own size.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        size: Option<u32>,
    },
    Render(DesktopRender),
    /// Merge a bracket of RAWs into one HDR DNG (linear raw, half-precision
    /// floats), as Lightroom's Photo Merge > HDR does. Ctrl-C stops it without
    /// writing anything.
    MergeHdr(rawmakase::merge_command::MergeHdr),
    /// Stitch overlapping RAWs into one panorama DNG (linear raw,
    /// half-precision floats), as Lightroom's Photo Merge > Panorama does, or
    /// only print its geometry (--solve-only). Ctrl-C stops it without
    /// writing anything.
    MergePano(rawmakase::pano_command::MergePano),
    /// Print each file's decode fingerprint as a line of JSON: what opening and
    /// unpacking it yields, for decode regression checks.
    Fingerprint {
        #[arg(required = true, num_args = 1..)]
        files: Vec<PathBuf>,
    },
    /// Development command: run AI Denoise (RawNIND UtNet2) on one RAW and print the
    /// times and the fitted gain as JSON; optionally render it and the plain image.
    Denoise {
        input: PathBuf,
        /// The model's folder (the installed model by default).
        #[arg(long)]
        model: Option<PathBuf>,
        /// cpu, coreml or, on Apple Silicon, neural-engine (its model made from the ONNX
        /// one the first time; the job falls back to coreml when that fails), or webgpu
        /// (needs ONNX Runtime's WebGPU plugin; the job falls back to cpu).
        #[arg(long, default_value = "cpu")]
        provider: String,
        #[arg(long, default_value_t = 1.0)]
        amount: f32,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        plain_output: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        max_edge: u32,
        #[arg(long)]
        dump: Option<PathBuf>,
        /// Read and write the user's AI Denoise cache.
        #[arg(long)]
        cache: bool,
        /// Time Develop's renders while Amount moves (Fit view of this long edge, and a
        /// 100% region).
        #[arg(long)]
        bench_fit: Option<u32>,
        /// With --bench-fit: the baseline without AI Denoise.
        #[arg(long)]
        bench_plain: bool,
        /// Write centre crops of the camera image (plain, AI, manual noise reduction)
        /// to this folder, for phase 0's quality measures.
        #[arg(long)]
        camera_dump: Option<PathBuf>,
        #[arg(long, default_value_t = 2048)]
        camera_crop: u32,
        /// Luminance noise reduction amounts (0–1) for --camera-dump.
        #[arg(long, value_delimiter = ',')]
        nr_luma: Vec<f32>,
    },
    /// Print each file's develop fingerprint as a line of JSON: the image each
    /// decode mode (full, half) makes, hashed, for decoder regression checks.
    DecodeDump {
        #[arg(required = true, num_args = 1..)]
        files: Vec<PathBuf>,
        /// Also write each full decode that is not a mosaic here, as raw floats.
        #[arg(long)]
        floats: Option<PathBuf>,
    },
    /// Print each file's half-size check as a line of JSON: RAWmakase's
    /// half-size decode against its full decode reduced (color, detail) and
    /// its time over the full develop's.
    HalfCheck {
        #[arg(required = true, num_args = 1..)]
        files: Vec<PathBuf>,
        /// The files' reference as JSON (`{"ratio":…,"de_mean":…,"de_p95":…,
        /// "detail":…}`): LibRaw's half-size decode, recorded, which
        /// scripts/corpus/dataset-half.py passes. Without one, absolute limits.
        #[arg(long, value_parser = parse_reference)]
        reference: Option<rawmakase::half_check::Reference>,
    },
    /// Fit Camera Look (fitted) to each RAW's embedded JPEG, the camera's own
    /// rendering, and say whether the look was used or why not, with its held-out
    /// error against the JPEG (docs/lightroom-profiles.md#camera-look-fitted).
    /// Nothing is saved.
    FitLook {
        #[arg(required = true, num_args = 1..)]
        files: Vec<PathBuf>,
        /// Print each file's full measurements as a line of JSON.
        #[arg(long)]
        report: bool,
        /// Fit a matrix even for a camera that has one, as for a camera without, and
        /// compare it with the camera's own (the no-matrix trial).
        #[arg(long)]
        drop_matrix: bool,
        /// For a regression check: write each accepted fit's comparison with its JPEG
        /// to <DIR>/<file name>/ (16-bit PNGs of the fitted render, the render it
        /// replaces, the JPEG lined up on them and the look table's input, and the
        /// table as floats).
        #[arg(long, value_name = "DIR")]
        dump: Option<PathBuf>,
    },
    Benchmark {
        input: PathBuf,
        #[arg(long, default_value_t = 20)]
        iterations: usize,
    },
}
/// A half-size check's `--reference`.
fn parse_reference(json: &str) -> Result<rawmakase::half_check::Reference, String> {
    serde_json::from_str(json).map_err(|e| e.to_string())
}
/// `rawmakase extensions`.
#[derive(Subcommand)]
enum ExtensionsCommand {
    /// The extensions installed, with their version, source and state.
    List,
    /// Browse or search official and unofficial (community registry) extensions.
    #[command(visible_alias = "browse")]
    Search {
        /// Optional search terms (matches id, name, summary, author or type).
        query: Vec<String>,
    },
    /// Install an extension by its id (from the official list or community
    /// registry), from a package file (.rmext), or from a GitHub repository's
    /// releases (https://github.com/owner/repository). Asks first, unless
    /// --yes: an extension runs with your permissions, and unofficial ones
    /// have not been reviewed.
    Install {
        /// An extension id, a package file (.rmext) or a GitHub repository URL.
        from: String,
        /// Install without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Uninstall an extension; its private data folder stays.
    Remove { id: String },
    /// Turn an extension on; a running RAWmakase notices on its next start.
    Enable { id: String },
    /// Turn an extension off; a running RAWmakase notices on its next start.
    Disable { id: String },
    /// Look for newer versions of the extensions installed from GitHub.
    Check,
    /// Validate and test every `[[filter]]` declared in an extension folder
    /// (manifest, WASM sandbox ABI, WGSL AST/loop hardening, CPU contracts, and
    /// GPU-vs-CPU parity).
    TestFilter {
        /// Folder containing `rawmakase-extension.toml`.
        dir: PathBuf,
        /// Only parse and validate manifest, WASM ABI, and WGSL AST/loop hardening.
        #[arg(long)]
        validate_only: bool,
        /// Run CPU WASM contract tests only (skip GPU WGSL parity).
        #[arg(long)]
        cpu_only: bool,
    },
}

/// A windows-subsystem program starts without a console, so commands run from
/// a terminal would print nothing. Writes to that terminal instead, unless the
/// output is already redirected to a file or pipe.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE},
    };
    // SAFETY: plain Win32 calls with no pointers; failure (no parent console,
    // as when started from Explorer) leaves the process as it was.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.is_null() || out == INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
/// Ctrl-C for commands that stop cleanly when asked: the first sets a flag
/// they watch, the second ends the process as Ctrl-C otherwise does.
mod interrupt {
    use std::sync::atomic::{AtomicBool, Ordering};

    static INTERRUPTED: AtomicBool = AtomicBool::new(false);

    /// The flag Ctrl-C sets from now on.
    pub(super) fn flag() -> &'static AtomicBool {
        install();
        &INTERRUPTED
    }

    #[cfg(unix)]
    fn install() {
        extern "C" fn on_interrupt(_: libc::c_int) {
            if INTERRUPTED.swap(true, Ordering::Relaxed) {
                // SAFETY: `_exit` is async-signal-safe.
                unsafe { libc::_exit(130) };
            }
        }
        let handler: extern "C" fn(libc::c_int) = on_interrupt;
        // SAFETY: the handler only touches an atomic and calls `_exit`, both
        // async-signal-safe.
        unsafe {
            libc::signal(libc::SIGINT, handler as libc::sighandler_t);
        }
    }

    #[cfg(windows)]
    fn install() {
        use windows_sys::Win32::Foundation::{FALSE, TRUE};
        use windows_sys::Win32::System::Console::{CTRL_C_EVENT, SetConsoleCtrlHandler};
        unsafe extern "system" fn on_control(kind: u32) -> windows_sys::core::BOOL {
            if kind == CTRL_C_EVENT && !INTERRUPTED.swap(true, Ordering::Relaxed) {
                TRUE
            } else {
                FALSE
            }
        }
        // SAFETY: the handler only touches an atomic.
        unsafe {
            SetConsoleCtrlHandler(Some(on_control), TRUE);
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn install() {}
}
/// Started from the Start menu there is no console to print a failure to, so
/// the app would vanish without a word. The failure may come at startup or, as a
/// panic, later on.
#[cfg(all(windows, feature = "egui"))]
fn show_error(error: &anyhow::Error) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let text = wide(&format!(
        "RAWmakase stopped because of an error.\n\n{error:#}"
    ));
    let title = wide("RAWmakase");
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}
/// `fit-look --dump`: what the regression check compares, at a size that shows a
/// face's contours; the comparison's pixels NaN outside the JPEG become transparent.
fn dump_fit(
    path: &std::path::Path,
    lenses: &rawmakase::photo::LensProfiles,
    fitted: &rawmakase::camera_look::Fitted,
    dir: &std::path::Path,
) -> anyhow::Result<()> {
    let c = rawmakase::camera_look::compare(path, lenses, fitted, 1280)?;
    std::fs::create_dir_all(dir)?;
    let write = |name: &str, pixels: &[[f32; 3]]| -> anyhow::Result<()> {
        let bytes: Vec<u16> = pixels
            .iter()
            .flat_map(|p| {
                let alpha = if p[0].is_nan() { 0 } else { u16::MAX };
                let [r, g, b] = p.map(|v| (v.clamp(0., 1.) * 65535. + 0.5) as u16);
                [r, g, b, alpha]
            })
            .collect();
        image::ImageBuffer::<image::Rgba<u16>, _>::from_raw(c.width, c.height, bytes)
            .context("A dumped image's size")?
            .save(dir.join(name))?;
        Ok(())
    };
    write("fitted.png", &c.fitted)?;
    write("baseline.png", &c.baseline)?;
    write("jpeg.png", &c.jpeg)?;
    write("scene.png", &c.scene)?;
    if let Some(table) = rawmakase::camera_profiles::fitted::look_table(&fitted.profile) {
        let floats: Vec<u8> = table
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        std::fs::write(dir.join("table.f32"), floats)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    // ONNX Runtime's plugins (WebGPU) and newer releases report usage to Microsoft
    // unless this is set before they load. `ort`'s switch doesn't reach a plugin.
    // SAFETY: the process has no other thread yet.
    unsafe {
        std::env::set_var("ORT_DISABLE_TELEMETRY", "1");
    }
    #[cfg(windows)]
    attach_console();
    // Before anything else: this process may be the update helper.
    let launch = rawmakase::updates::intercept();
    let a = Args::parse_from(&launch.arguments);
    // A file manager runs this once per file it shows: before the thread
    // pool and the libraries, which a thumbnail uses neither of.
    if let Some(Command::Thumbnail {
        input,
        output,
        size,
    }) = &a.command
    {
        return rawmakase::thumbnail::command(input, output, *size);
    }
    // Pixel work gets every logical CPU, so an export or a render uses the
    // whole machine (#1229). Peak memory grows little with the thread count:
    // a 24 MP Bayer export peaked at 1.4 GB on both 8 and 16 threads, and a
    // 24 MP X-Trans one, whose demosaic bands each hold their own scratch,
    // at 1.6 GB on 8 threads and 1.8 GB on 16 or 32.
    rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(4, std::num::NonZero::get))
        .build_global()
        .ok();
    // What the commands and the desktop open photos with, as the environment
    // configures it, made once for the process. Making it reads nothing.
    let libraries = &rawmakase::environment::libraries();
    let lenses = &libraries.lenses;
    match a.command {
        Some(Command::Mcp { data_dir }) => mcp(data_dir)?,
        Some(Command::Control(cli)) => rawmakase_ctl::run(cli).map_err(anyhow::Error::msg)?,
        Some(Command::ImportLensProfiles { files }) => {
            rawmakase::commands::import_lens_profiles(
                &files,
                libraries,
                &mut rawmakase::render_command::Console {
                    out: &mut std::io::stdout(),
                    err: &mut std::io::stderr(),
                },
            )?;
        }
        Some(Command::InstallModel(options)) => {
            let dir = options.model.default_dir();
            rawmakase::commands::install_model(
                &options,
                &dir,
                Cancel::new(interrupt::flag()),
                &mut rawmakase::render_command::Console {
                    out: &mut std::io::stdout(),
                    err: &mut std::io::stderr(),
                },
            )?;
        }
        Some(Command::Lensfun(command)) => {
            rawmakase::commands::lensfun(
                command,
                &libraries.lensfun,
                "rawmakase",
                &mut rawmakase::render_command::Console {
                    out: &mut std::io::stdout(),
                    err: &mut std::io::stderr(),
                },
            )?;
        }
        Some(Command::Extensions(command)) => extensions(command)?,
        Some(Command::ImportProfiles { lut_space, files }) => {
            rawmakase::commands::import_profiles(
                &files,
                lut_space,
                libraries,
                &mut rawmakase::render_command::Console {
                    out: &mut std::io::stdout(),
                    err: &mut std::io::stderr(),
                },
            )?;
        }
        Some(Command::ImportCatalog { source, output }) => {
            let path = rawmakase::catalog::lightroom::import_lightroom(
                rawmakase::catalog_environment::catalogs(),
                &source,
                &output,
            )?;
            let c = open_catalog(&path)?;
            println!(
                "Imported {} photographs into {}",
                c.photos()?.len(),
                path.display()
            );
            let unsupported = c
                .smart_rules()?
                .values()
                .filter(|r| r.rules().map_or(true, |g| g.unsupported().is_some()))
                .count();
            if unsupported > 0 {
                println!(
                    "{unsupported} smart collection(s) have rules RAWmakase can't evaluate; \
                     they list no photos until those rules are removed"
                );
            }
        }
        Some(Command::CatalogInfo { catalog }) => {
            let c = open_catalog(&catalog)?;
            let photos = c.photos()?;
            println!(
                "{} photographs · {} folders · {} collections · {} offline",
                photos.len(),
                c.folders()?.len(),
                c.collections()?.len(),
                photos.iter().filter(|p| !p.path.is_file()).count()
            );
            for (id, source, mapped) in c.roots()? {
                println!(
                    "Root {id}: {source} → {}",
                    mapped.unwrap_or_else(|| "where it was added".into())
                );
            }
        }
        Some(Command::RelinkCatalog {
            catalog,
            root,
            folder,
        }) => {
            open_catalog(&catalog)?.relink_root(rawmakase::catalog::RootId(root), &folder)?;
            println!("Root folder relinked");
        }

        Some(Command::SyncFolder {
            catalog,
            folder,
            apply,
        }) => sync_folder(&catalog, folder.as_deref(), apply)?,
        Some(Command::FindPhoto {
            catalog,
            photo_id,
            file,
            apply,
        }) => find_photo(
            &catalog,
            rawmakase::catalog::PhotoId(photo_id),
            &file,
            apply,
        )?,
        Some(Command::Compare {
            input,
            reference,
            output,
            recipe,
            origin,
        }) => {
            rawmakase::comparison::compare(
                &input,
                libraries,
                &reference,
                &output,
                recipe.as_deref(),
                origin.map(|p| [p[0], p[1]]),
            )?;
        }
        Some(Command::SystemInfo) => {
            use rawmakase::diagnostics;
            print!(
                "{}",
                diagnostics::report(
                    &diagnostics::Build::current(),
                    &diagnostics::System::probe_with_display(rawmakase::linux_display_server()),
                    None
                )
            );
        }
        Some(Command::Inspect(options)) => {
            rawmakase::commands::inspect(
                &options,
                libraries,
                &mut rawmakase::render_command::Console {
                    out: &mut std::io::stdout(),
                    err: &mut std::io::stderr(),
                },
            )?;
        }
        Some(Command::RenderBatch(options)) => {
            let context = |gpu| command_line_context(libraries, gpu);
            let filter_host = rawmakase_app::app::extensions::filters::load_host_from_data_dir(
                &rawmakase_protocol::paths::data_dir(),
            );
            let filter_resolver =
                |recipe: &rawmakase::model::recipe::Recipe| (*filter_host.resolve(recipe)).clone();
            rawmakase::render_command::render_batch(
                &options,
                &rawmakase::render_command::Desktop {
                    context: &context,
                    libraries,
                    raw_defaults: &command_line_raw_defaults,
                    catalog_edit: Some(&rawmakase::catalog_command::catalog_edit),
                    legacy_sidecar: Some(&rawmakase::catalog_command::legacy_sidecar),
                    filter_resolver: Some(&filter_resolver),
                },
                Cancel::NEVER,
                &mut rawmakase::render_command::Console {
                    out: &mut std::io::stdout(),
                    err: &mut std::io::stderr(),
                },
            )?;
        }
        Some(Command::Thumbnail { .. }) => unreachable!("run before the libraries are made"),
        Some(Command::Render(mut options)) => {
            options.render.catalog = options.catalog;
            let context = |gpu| command_line_context(libraries, gpu);
            let filter_host = rawmakase_app::app::extensions::filters::load_host_from_data_dir(
                &rawmakase_protocol::paths::data_dir(),
            );
            let filter_resolver =
                |recipe: &rawmakase::model::recipe::Recipe| (*filter_host.resolve(recipe)).clone();
            rawmakase::render_command::render(
                &options.render,
                &rawmakase::render_command::Desktop {
                    context: &context,
                    libraries,
                    raw_defaults: &command_line_raw_defaults,
                    catalog_edit: Some(&rawmakase::catalog_command::catalog_edit),
                    legacy_sidecar: Some(&rawmakase::catalog_command::legacy_sidecar),
                    filter_resolver: Some(&filter_resolver),
                },
                Cancel::NEVER,
                &mut rawmakase::render_command::Console {
                    out: &mut std::io::stdout(),
                    err: &mut std::io::stderr(),
                },
            )?;
        }
        Some(Command::MergeHdr(options)) => {
            let flag = interrupt::flag();
            let path = rawmakase::merge_command::merge_hdr(
                &options,
                libraries,
                &|| rawmakase::session::user_raw_defaults(libraries),
                Cancel::new(flag),
                &mut std::io::stderr(),
            )?;
            println!("{}", path.display());
        }
        Some(Command::MergePano(options)) => {
            let _ = rawmakase::pano_command::merge_pano(
                &options,
                libraries,
                &|| rawmakase::session::user_raw_defaults(libraries),
                Cancel::new(interrupt::flag()),
                &mut std::io::stdout(),
                &mut std::io::stderr(),
            )?;
        }
        Some(Command::Fingerprint { files }) => {
            for path in &files {
                let line =
                    serde_json::to_string(&rawmakase::fingerprint::fingerprint(path, lenses))?;
                println!("{line}");
            }
        }
        Some(Command::DecodeDump { files, floats }) => {
            for path in &files {
                let dump = rawmakase::decode_dump::dump(path, lenses, floats.as_deref());
                println!("{}", serde_json::to_string(&dump)?);
            }
        }
        Some(Command::HalfCheck { files, reference }) => {
            for path in &files {
                let check = rawmakase::half_check::check(path, reference);
                println!("{}", serde_json::to_string(&check)?);
            }
        }
        Some(Command::FitLook {
            files,
            report,
            drop_matrix,
            dump,
        }) => {
            use rawmakase::camera_look::{FitInputs, fit};
            let inputs = FitInputs { drop_matrix };
            if dump.is_some() {
                let names: std::collections::HashSet<_> =
                    files.iter().map(|f| f.file_name()).collect();
                anyhow::ensure!(
                    names.len() == files.len(),
                    "Dumped files need distinct names"
                );
            }
            for path in &files {
                let result = fit(path, lenses, &inputs, Cancel::NEVER);
                if let (Some(dir), Ok(fitted)) = (&dump, &result) {
                    let name = path.file_name().context("A file without a name")?;
                    dump_fit(path, lenses, fitted, &dir.join(name))?;
                }
                let (measured, outcome) = match &result {
                    Ok(f) => (Some(&f.report), format!("{:?} look", f.report.kind)),
                    Err(e) => (e.report.as_deref(), format!("refused: {}", e.reason)),
                };
                if report {
                    // A file that could not even be opened still gets its line.
                    let mut line = match measured {
                        Some(r) => serde_json::to_value(r)?,
                        None => serde_json::json!({
                            "refusal": result.as_ref().err().map(|e| e.reason.clone()),
                        }),
                    };
                    if let Some(o) = line.as_object_mut() {
                        o.insert("file".into(), path.display().to_string().into());
                    }
                    println!("{line}");
                } else {
                    let scores = measured.map_or(String::new(), |r| {
                        // The look used, else the first tried.
                        let shown = r
                            .candidates
                            .iter()
                            .find(|c| Some(c.kind) == r.kind)
                            .or(r.candidates.first());
                        let fitted = shown.map_or(f32::NAN, |c| c.scores.de00);
                        format!(" (held-out ΔE00 {:.2} → {fitted:.2})", r.baseline.de00)
                    });
                    println!("{}: {outcome}{scores}", path.display());
                }
            }
        }
        Some(Command::Denoise {
            input,
            model,
            provider,
            amount,
            output,
            plain_output,
            max_edge,
            dump,
            cache,
            bench_fit,
            bench_plain,
            camera_dump,
            camera_crop,
            nr_luma,
        }) => {
            let provider = match provider.as_str() {
                "cpu" => rawmakase_inference::Provider::Cpu,
                "coreml" => rawmakase_inference::Provider::CoreML,
                "webgpu" if !cfg!(target_vendor = "apple") => rawmakase_inference::Provider::WebGpu,
                "webgpu" => anyhow::bail!("WebGPU is not used on Apple's systems; try coreml"),
                "neural-engine" if cfg!(target_vendor = "apple") => {
                    rawmakase_inference::Provider::NeuralEngine
                }
                "neural-engine" => anyhow::bail!("The Neural Engine is on Apple Silicon only"),
                other => anyhow::bail!("Unknown provider {other}"),
            };
            rawmakase::denoise_command::run(rawmakase::denoise_command::Command {
                input,
                model: model.unwrap_or_else(rawmakase::environment::ai_denoise_model),
                runtime: rawmakase::environment::onnx_runtime(),
                provider,
                amount,
                output,
                plain_output,
                max_edge,
                dump,
                cache: cache.then(|| rawmakase::session::user_ai_denoise_cache(libraries)),
                bench_fit,
                gpu: (bench_fit.is_some() || bench_plain)
                    .then(|| rawmakase::environment::gpu_options().clone()),
                bench_plain,
                camera_dump,
                camera_crop,
                nr_luma,
            })?;
        }
        Some(Command::Benchmark { input, iterations }) => {
            anyhow::ensure!(
                (1..=1000).contains(&iterations),
                "Iterations must be 1–1000"
            );
            let t = Instant::now();
            // Without the imported lens profiles: its edit leaves profile
            // corrections off, so they would only add their reading to the
            // time measured.
            let im = rawmakase::photo::open(&input, &rawmakase::photo::LensProfiles::none())?
                .develop(camera_data::Decode::full(Default::default()), Cancel::NEVER)?;
            let decode = t.elapsed();
            let small = develop::preview(&im, 1600);
            let mut r = Recipe::for_metadata(&im.metadata);
            let mut times = Vec::new();
            for i in 0..iterations {
                r.exposure = (i % 8) as f32 / 8.;
                let t = Instant::now();
                std::hint::black_box(develop::render(&small, &r.checked()?, 1600, Cancel::NEVER)?);
                times.push(t.elapsed().as_secs_f64() * 1000.);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "development: {decode:?}; preview median {:.1}ms p95 {:.1}ms",
                times[times.len() / 2],
                times[((times.len() - 1) as f64 * 0.95).ceil() as usize]
            );
        }
        None => {
            #[cfg(feature = "egui")]
            {
                let run = rawmakase::app::run(a.paths, launch, libraries.clone());
                #[cfg(windows)]
                if let Err(e) = &run {
                    show_error(e);
                }
                run?;
            }
            #[cfg(not(feature = "egui"))]
            {
                let _ = a.paths;
                anyhow::bail!(
                    "This binary was built without the `egui` desktop UI feature; \
                     pass a CLI subcommand or rebuild with `--features egui`."
                );
            }
        }
    }
    Ok(())
}

/// The library's context `render` and `render-batch` run in, as the app
/// keeps its files: the desktop's folders, its caches in the folder
/// Preferences chose, AI Denoise's model and runtime, and the GPU with `gpu`.
/// `libraries`' caches are moved to the chosen folder too, for the
/// developer's outputs, which read the library's decode and run AI Denoise on
/// the crates.
fn command_line_context(
    libraries: &rawmakase::libraries::Libraries,
    gpu: bool,
) -> Result<rawmakase::library::Context> {
    let (folder, limits) = rawmakase::session::user_caches();
    libraries.decoded.set_folder(folder.as_deref());
    libraries.ai_denoise.set_folder(folder.as_deref());
    libraries.ai_upscale.set_folder(folder.as_deref());
    rawmakase::render_command::context(folder.as_deref(), limits, gpu)
}

/// The raw defaults chosen in Preferences, as the library's choices.
fn command_line_raw_defaults() -> rawmakase::library::RawDefaults {
    rawmakase::render_command::library_raw_defaults(&rawmakase::session::user_raw_default_choices())
}

/// `rawmakase sync-folder`: scans, prints the plan, and applies it with
/// `apply`.
fn sync_folder(
    catalog: &std::path::Path,
    folder: Option<&std::path::Path>,
    apply: bool,
) -> Result<()> {
    use rawmakase::catalog::folder_sync::{SyncScope, scan};
    let mut c = open_catalog(catalog)?;
    let scope = match folder {
        None => SyncScope::All,
        Some(path) => {
            let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            let found = c
                .folders()?
                .into_iter()
                .find(|f| f.path == path)
                .ok_or_else(|| {
                    anyhow::anyhow!("{} is not a catalog folder here", path.display())
                })?;
            SyncScope::Folder(found.id)
        }
    };
    let options = rawmakase::catalog::ImportOptions::load_in(&rawmakase::environment::data_dir());
    let inputs = c.sync_inputs_with(scope, options.treat_jpeg_next_to_raw_as_separate)?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let online = |path: &std::path::Path| rawmakase::volume_mounted(path);
    let plan = scan(&inputs, &online, Cancel::new(&cancel), &|_| {})?;
    let shown = |p: &std::path::Path| p.display().to_string();
    for m in &plan.moves {
        let how = if m.verified {
            "moved"
        } else {
            "probably moved"
        };
        println!("{how}: {} → {}", shown(&m.from), shown(&m.to));
    }
    for choice in &plan.choices {
        println!("needs a choice:");
        for m in &choice.options {
            println!("  {} → {}", shown(&m.from), shown(&m.to));
        }
    }
    for a in &plan.additions {
        if a.split_from.is_some() {
            println!("split from paired RAW: {}", shown(&a.file));
        } else if a.copy_of.is_empty() {
            println!("new: {}", shown(&a.file));
        } else {
            println!("copy of a photo in the catalog: {}", shown(&a.file));
        }
    }
    for u in &plan.sidecar_updates {
        let mut parts = Vec::new();
        if !u.added.is_empty() {
            parts.push(format!("+{}", u.added.join(",")));
        }
        if !u.removed.is_empty() {
            parts.push(format!("-{}", u.removed.join(",")));
        }
        println!("sidecars: {} ({})", shown(&u.master_path), parts.join(" "));
    }
    for m in &plan.missing {
        println!("missing: {}", shown(&m.path));
    }
    for n in &plan.not_checked {
        println!("not checked: {} ({})", shown(&n.path), n.reason);
    }
    for c in &plan.conflicts {
        println!("not added: {}", c.message());
    }
    for d in &plan.ambiguous {
        println!(
            "not added, more than one catalog folder could be it: {}",
            shown(d)
        );
    }
    if !apply {
        println!("Dry run: nothing changed. Run again with --apply to apply.");
        return Ok(());
    }
    let applied = c.apply_folder_sync(
        &plan,
        &plan.default_accepted(),
        &online,
        None,
        &rawmakase::catalog::NewPhotoDefaults::new(rawmakase::catalog::MetadataDefaults::load_in(
            &rawmakase::environment::data_dir(),
        ))
        .with_options(rawmakase::catalog::ImportOptions::load_in(
            &rawmakase::environment::data_dir(),
        )),
    )?;
    for s in &applied.skipped {
        println!("skipped: {} ({})", shown(&s.path), s.reason);
    }
    if applied.sidecars_updated > 0 {
        println!(
            "Synchronized · {} updated · {} added · {} sidecars updated · {} still missing",
            applied.moved.len(),
            applied.added,
            applied.sidecars_updated,
            plan.missing.len()
        );
    } else {
        println!(
            "Synchronized · {} updated · {} added · {} still missing",
            applied.moved.len(),
            applied.added,
            plan.missing.len()
        );
    }
    if let Some(e) = applied.add_error {
        anyhow::bail!("Adding the new files failed: {e:#}");
    }
    Ok(())
}

/// `rawmakase find-photo`: finds `photo` at `file` and the other offline
/// photos of its folder beside it, prints the plan, and relinks with `apply`.
fn find_photo(
    catalog: &std::path::Path,
    photo: rawmakase::catalog::PhotoId,
    file: &std::path::Path,
    apply: bool,
) -> Result<()> {
    use rawmakase::catalog::folder_sync::find_on_disk;
    let mut c = open_catalog(catalog)?;
    let options = rawmakase::catalog::ImportOptions::load_in(&rawmakase::environment::data_dir());
    let inputs = c.find_inputs_with(photo, file, options.treat_jpeg_next_to_raw_as_separate)?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let online = |path: &std::path::Path| rawmakase::volume_mounted(path);
    let plan = find_on_disk(&inputs, &online, Cancel::new(&cancel), &|_| {})?;
    let shown = |p: &std::path::Path| p.display().to_string();
    let ticked = plan.default_accepted();
    for m in &plan.moves {
        let how = match (m.verified, m.by_name) {
            (true, _) => "verified",
            (false, true) => "same name, not verified",
            (false, false) => "probably, not verified",
        };
        let tick = if ticked.moves.contains(&(m.photo, m.to.clone())) {
            "[x]"
        } else {
            "[ ]"
        };
        let offline = if m.offline {
            " (its old drive isn't connected)"
        } else {
            ""
        };
        println!(
            "{tick} {how}: {} → {}{offline}",
            shown(&m.from),
            shown(&m.to)
        );
    }
    for choice in &plan.choices {
        println!("needs a choice:");
        for m in &choice.options {
            println!("  {} → {}", shown(&m.from), shown(&m.to));
        }
    }
    if let Some(root) = plan.picked().and_then(|m| m.new_root()) {
        println!("{} becomes a new root folder", shown(root));
    }
    if !apply {
        println!("Dry run: nothing changed. Run again with --apply to relink.");
        return Ok(());
    }
    let applied = c.apply_folder_sync(&plan, &ticked, &online, None, &Default::default())?;
    for s in &applied.skipped {
        println!("skipped: {} ({})", shown(&s.path), s.reason);
    }
    println!("Relinked {} photos", applied.moved.len());
    Ok(())
}

/// The ids of the extensions that ship with the app, which `enable` and
/// `disable` accept without an install.
const BUNDLED_EXTENSIONS: &[&str] = &["rawmakase.mcp", "rawmakase.midi", "rawmakase.s3"];

/// `rawmakase mcp`, the command MCP clients are configured with: runs the
/// bundled MCP extension's program beside this executable, with this
/// process's standard streams and the same arguments, or fails when the
/// extension is disabled. The program serves MCP itself; this binary carries
/// no MCP server.
fn mcp(data_dir: Option<PathBuf>) -> Result<()> {
    let dirs = rawmakase_extensions::bundled::program_search_dirs();
    let state_dir = data_dir
        .clone()
        .unwrap_or_else(rawmakase_protocol::paths::data_dir);
    let program = rawmakase_extensions::external::program(
        include_str!("../extensions/mcp/rawmakase-extension.toml"),
        &state_dir,
        &dirs,
    )?;
    let mut args = Vec::new();
    if let Some(dir) = data_dir {
        args.push("--data-dir".into());
        args.push(dir.into_os_string());
    }
    let code = rawmakase_extensions::external::run(&program, &args)
        .map_err(|e| anyhow::anyhow!("{}: {e}", program.display()))?;
    std::process::exit(code)
}

/// `rawmakase extensions`.
fn extensions(command: ExtensionsCommand) -> Result<()> {
    use rawmakase_extensions::state::{Source, State};
    use rawmakase_extensions::{github, registry, store::Store};
    let app = rawmakase_extensions::semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
    let data_dir = rawmakase_protocol::paths::data_dir();
    let store = Store::new(&data_dir);
    let next_start = "a running RAWmakase notices on its next start";
    match command {
        ExtensionsCommand::List => {
            let listed = store.list()?;
            let developer = State::read(&data_dir).map(|s| s.developer)?;
            if listed.is_empty() && developer.is_empty() {
                println!("No extensions installed");
            }
            for item in listed {
                let state = if item.entry.enabled {
                    "enabled"
                } else {
                    "disabled"
                };
                let source = item.entry.source().map_or("?", |s| s.label());
                let version = item.entry.active.as_deref().unwrap_or("bundled");
                let mut line = format!("{}  {version}  {source}  {state}", item.id);
                match item.manifest {
                    Some(Ok(m)) => {
                        line = format!("{} ({line})", m.extension.name);
                        if let Err(e) = rawmakase_extensions::check_compatible(&m, &app) {
                            line += &format!("  incompatible: {e}");
                        }
                    }
                    Some(Err(e)) => line += &format!("  damaged: {e}"),
                    None => {}
                }
                println!("{line}");
            }
            for (id, entry) in developer {
                let state = if entry.enabled { "enabled" } else { "disabled" };
                println!("{id}  developer  {}  {state}", entry.path.display());
            }
        }
        ExtensionsCommand::Search { query } => {
            let query = query.join(" ");
            let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
            let official_matches: Vec<_> = github::OFFICIAL
                .iter()
                .filter(|(id, repo)| {
                    let hay = format!("{id} {repo}").to_lowercase();
                    terms.iter().all(|t| hay.contains(t))
                })
                .collect();
            println!("Official:");
            if official_matches.is_empty() {
                println!("  (none matching)");
            } else {
                for (id, repo) in official_matches {
                    println!("  {id}  {repo}");
                }
            }
            println!();
            println!("Unofficial (community registry, not reviewed):");
            let url = registry::url()?;
            let loaded = registry::load(&data_dir, &github::Https, &url)?;
            if let Some(reason) = &loaded.offline_reason {
                eprintln!(
                    "Note: couldn't reach the community registry ({reason}); showing cached list"
                );
            }
            let target = rawmakase_extensions::current_target();
            let matches: Vec<_> = loaded
                .registry
                .extensions
                .iter()
                .filter(|e| e.matches_query(&query))
                .collect();
            if matches.is_empty() {
                println!("  (none matching)");
            } else {
                for entry in matches {
                    let compat = match entry.compatibility(&app, &target) {
                        registry::Compatibility::Compatible { version } => version,
                        registry::Compatibility::Unknown => "latest".to_string(),
                        other => format!("incompatible: {}", other.reason().unwrap_or_default()),
                    };
                    println!("  {} ({})  {compat}", entry.name, entry.id);
                    if !entry.summary.is_empty() {
                        println!("    {}", entry.summary);
                    }
                    println!("    {}", entry.repository);
                }
            }
        }
        ExtensionsCommand::Install { from, yes } => {
            let is_file = std::path::Path::new(&from).is_file()
                || from.ends_with(".rmext")
                || from.contains('/')
                || from.contains('\\');
            if from.starts_with("https://") {
                let offer = github::inspect(&store, &github::Https, &from, &app)?;
                install_github_offer(&store, offer, &app, yes)?;
            } else if !is_file && rawmakase_extensions::protocol::manifest::is_extension_id(&from) {
                if from.starts_with(rawmakase_extensions::store::OFFICIAL) {
                    if BUNDLED_EXTENSIONS.contains(&from.as_str()) {
                        anyhow::bail!(
                            "{from} is a bundled extension that ships with RAWmakase; enable it \
                             with `rawmakase extensions enable {from}`"
                        );
                    }
                    anyhow::bail!(
                        "{from} is a reserved official extension id and isn't installed from the \
                         community registry"
                    );
                }
                let offer = if let Some(repo) = github::official_repository(&from) {
                    registry::check_publisher_binding(&data_dir, &from, repo)?;
                    github::inspect_expected(&store, &github::Https, repo, &from, &app)?
                } else {
                    let url = registry::url()?;
                    let loaded = registry::load(&data_dir, &github::Https, &url)?;
                    if let Some(reason) = &loaded.offline_reason {
                        eprintln!(
                            "Note: couldn't reach the community registry ({reason}); using cached list"
                        );
                    }
                    let entry = loaded.registry.get(&from).ok_or_else(|| {
                        anyhow::anyhow!(
                            "{from} isn't in the official list or community registry; run \
                             `rawmakase extensions search` or pass a GitHub repository URL"
                        )
                    })?;
                    registry::check_publisher_binding(&data_dir, &from, &entry.repository)?;
                    registry::inspect(&store, &github::Https, entry, &app)?
                };
                install_github_offer(&store, offer, &app, yes)?;
            } else {
                let path =
                    std::fs::canonicalize(&from).map_err(|e| anyhow::anyhow!("{from}: {e}"))?;
                let inspected = store.inspect(&path, &app)?;
                // A file is never official, whatever id it claims.
                describe(&inspected.manifest, false);
                if !confirm(yes)? {
                    return Ok(());
                }
                let installed = store.install(&path, &Source::File { path: path.clone() }, &app)?;
                println!(
                    "Installed {} {}",
                    installed.manifest.extension.id, installed.manifest.extension.version
                );
            }
        }
        ExtensionsCommand::Remove { id } => {
            store.remove(&id)?;
            println!(
                "Removed {id}; its data in {} stays",
                store.extension_data_dir(&id).display()
            );
            // Its keys, recorded with the removal: one the store keeps is
            // deleted at RAWmakase's next start.
            if let Err(e) = rawmakase::delete_forgotten_keys(store.data_dir(), &id) {
                eprintln!(
                    "Its saved keys couldn't be removed from the system's credential store \
                     ({e}); RAWmakase tries again when it starts"
                );
            }
        }
        ExtensionsCommand::Enable { id } => {
            store.set_enabled(&id, true, BUNDLED_EXTENSIONS)?;
            println!("Enabled {id}; {next_start}");
        }
        ExtensionsCommand::Disable { id } => {
            store.set_enabled(&id, false, BUNDLED_EXTENSIONS)?;
            println!("Disabled {id}; {next_start}");
        }
        ExtensionsCommand::Check => {
            let checked = github::check_updates(&store, &github::Https, &app)?;
            for update in &checked.updates {
                let m = &update.offer.manifest;
                let mut line = format!(
                    "{}: {} → {}",
                    update.id, update.installed, m.extension.version
                );
                if !update.more_access.is_empty() {
                    line += &format!(" (asks for more access: {})", update.more_access.join(", "));
                }
                println!(
                    "{line}; install it with `rawmakase extensions install {}`",
                    update.offer.repository
                );
            }
            for (id, error) in &checked.failed {
                eprintln!("{id}: {error}");
            }
            if checked.updates.is_empty() && checked.failed.is_empty() {
                println!("Every extension installed from GitHub is up to date");
            }
        }
        ExtensionsCommand::TestFilter {
            dir,
            validate_only,
            cpu_only,
        } => {
            rawmakase::filter_test_command::run(
                &dir,
                &rawmakase::filter_test_command::Options {
                    validate_only,
                    cpu_only,
                },
                &app,
            )?;
        }
    }
    Ok(())
}

/// Shows a downloaded GitHub package's manifest and trust notice, asks the
/// user unless `--yes`, and installs it.
fn install_github_offer(
    store: &rawmakase_extensions::store::Store,
    offer: rawmakase_extensions::github::Offer,
    app: &rawmakase_extensions::semver::Version,
    yes: bool,
) -> Result<()> {
    describe(
        &offer.manifest,
        rawmakase_extensions::github::official(&offer.manifest.extension.id, &offer.repository),
    );
    println!(
        "From {} release {} ({})",
        offer.repository, offer.release, offer.asset
    );
    if !confirm(yes)? {
        return Ok(());
    }
    let installed = store.install_offer(offer, app)?;
    println!(
        "Installed {} {}",
        installed.manifest.extension.id, installed.manifest.extension.version
    );
    Ok(())
}

/// What an extension is and what it reaches, before it is installed.
fn describe(manifest: &rawmakase_extensions::Manifest, official: bool) {
    let e = &manifest.extension;
    println!("{} ({}) {}", e.name, e.id, e.version);
    if let Some(description) = &e.description {
        println!("  {description}");
    }
    if !e.authors.is_empty() {
        println!("  By {}", e.authors.join(", "));
    }
    if let Some(repository) = &e.repository {
        println!("  Source: {repository}");
    }
    if manifest.program.is_some() {
        let a = &manifest.access;
        let mut access = vec![match a.files {
            rawmakase_extensions::protocol::manifest::Files::Photos => {
                "the photos RAWmakase hands it".to_string()
            }
            rawmakase_extensions::protocol::manifest::Files::Any => "any file".to_string(),
        }];
        if a.network {
            access.push("the network".into());
        }
        access.extend(a.devices.iter().map(|d| format!("{d} devices")));
        println!("  Declares access to: {}", access.join(", "));
    } else {
        println!("  Declares access to: sandboxed filters only (no external program)");
    }
    let contributions = manifest.display_contributions();
    if !contributions.is_empty() {
        println!("  Adds: {}", contributions.join(", "));
    }
    println!("{}", trust(official, manifest.program.is_some()));
}

/// What `extensions install` says of the package's trust: an official one
/// ([`rawmakase_extensions::github::official`]) comes from the repository
/// RAWmakase lists for it; anything else is not reviewed.
fn trust(official: bool, has_program: bool) -> &'static str {
    match (official, has_program) {
        (true, true) => {
            "Official: RAWmakase lists this extension, and this copy comes from the repository listed \
             for it. It runs with your permissions."
        }
        (false, true) => {
            "Not reviewed: an extension runs with your permissions and can do anything you can."
        }
        (true, false) => {
            "Official: RAWmakase lists this extension, and this copy comes from the repository listed \
             for it. Its filters run in RAWmakase's sandbox with no external program."
        }
        (false, false) => {
            "Not reviewed: its filters run in RAWmakase's sandbox with no external program."
        }
    }
}

/// Whether to go on: `--yes`, or the user's answer when there is a terminal.
fn confirm(yes: bool) -> Result<bool> {
    use std::io::{BufRead, IsTerminal, Write};
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        anyhow::bail!("Nothing installed: pass --yes to install without a terminal to ask in");
    }
    print!("Install it? [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    let yes = matches!(answer.trim(), "y" | "Y" | "yes");
    if !yes {
        println!("Nothing installed");
    }
    Ok(yes)
}

/// [`rawmakase::catalog_command::open_catalog`], reporting on standard error.
fn open_catalog(path: impl AsRef<Path>) -> Result<rawmakase::catalog::Catalog> {
    rawmakase::catalog_command::open_catalog(path.as_ref(), &mut std::io::stderr())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase::render_command::{Render, RenderBatch};

    /// `--color-space` takes the socket's names.
    #[test]
    fn render_takes_a_color_space() {
        use rawmakase::color::OutputSpace;
        let parse = |args: &[&str]| {
            Args::try_parse_from(
                ["rawmakase", "render", "in.dng", "out.tif"]
                    .iter()
                    .chain(args),
            )
        };
        for (name, space) in [
            ("srgb", OutputSpace::Srgb),
            ("adobe-rgb", OutputSpace::AdobeRgb),
            ("prophoto", OutputSpace::ProPhoto),
        ] {
            let cli = parse(&["--color-space", name]).unwrap();
            assert!(
                matches!(cli.command, Some(Command::Render(DesktopRender { render: Render { color_space, .. }, .. })) if color_space == space),
                "{name}"
            );
        }
        assert!(matches!(
            parse(&[]).unwrap().command,
            Some(Command::Render(DesktopRender {
                render: Render {
                    color_space: OutputSpace::Srgb,
                    ..
                },
                ..
            }))
        ));
        assert!(parse(&["--color-space", "display-p3"]).is_err());
        assert!(parse(&["--color-space", "prophoto", "--tap", "scene-input"]).is_err());
    }

    /// Desktop `rawmakase render` accepts `--catalog`.
    #[test]
    fn desktop_render_accepts_catalog_flag() {
        let cli = Args::try_parse_from([
            "rawmakase",
            "render",
            "in.dng",
            "out.tif",
            "--catalog",
            "photos.rawmakase",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Render(DesktopRender {
                catalog: Some(ref path),
                ..
            })) if path == Path::new("photos.rawmakase")
        ));
    }

    /// Desktop `rawmakase render` accepts `--sidecar`, lets it compose with
    /// `--xmp`, and rejects `--sidecar` combined with `--recipe` or `--catalog`.
    #[test]
    fn desktop_render_sidecar_flag_and_conflicts() {
        let parse = |args: &[&str]| {
            Args::try_parse_from(
                ["rawmakase", "render", "in.dng", "out.tif"]
                    .iter()
                    .chain(args),
            )
        };
        let ok = parse(&["--sidecar", "other/in.xmp", "--xmp", "look.xmp"]).unwrap();
        assert!(matches!(
            ok.command,
            Some(Command::Render(DesktopRender {
                render: Render {
                    sidecar: Some(ref s),
                    xmp: Some(ref x),
                    strict: false,
                    ..
                },
                catalog: None,
            })) if s == Path::new("other/in.xmp") && x == Path::new("look.xmp")
        ));
        let strict = parse(&["--sidecar", "other/in.xmp", "--strict"]).unwrap();
        assert!(matches!(
            strict.command,
            Some(Command::Render(DesktopRender {
                render: Render { strict: true, .. },
                ..
            }))
        ));
        assert!(parse(&["--strict"]).is_err());
        assert!(matches!(
            Args::try_parse_from([
                "rawmakase",
                "render-batch",
                "in.dng",
                "jobs.json",
                "--strict",
            ])
            .unwrap()
            .command,
            Some(Command::RenderBatch(RenderBatch { strict: true, .. }))
        ));
        assert!(parse(&["--sidecar", "other/in.xmp", "--recipe", "r.json"]).is_err());
        assert!(parse(&["--sidecar", "other/in.xmp", "--catalog", "c.rawmakase"]).is_err());
    }

    /// `--quality` takes the Export dialog's range, for `render` and `render-batch`,
    /// and leaves the default (92) to the export when it isn't given.
    #[test]
    fn render_and_render_batch_take_a_quality() {
        let render = |args: &[&str]| {
            Args::try_parse_from(
                ["rawmakase", "render", "in.dng", "out.jpg"]
                    .iter()
                    .chain(args),
            )
        };
        let batch = |args: &[&str]| {
            Args::try_parse_from(
                ["rawmakase", "render-batch", "in.dng", "jobs.json"]
                    .iter()
                    .chain(args),
            )
        };
        for q in ["1", "80", "100"] {
            let expected = q.parse::<u8>().ok();
            assert!(
                matches!(render(&["--quality", q]).unwrap().command,
                    Some(Command::Render(DesktopRender { render: Render { quality, .. }, .. })) if quality == expected),
                "{q}"
            );
            assert!(
                matches!(batch(&["--quality", q]).unwrap().command,
                    Some(Command::RenderBatch(RenderBatch { quality, .. })) if quality == expected),
                "{q}"
            );
        }
        assert!(matches!(
            render(&[]).unwrap().command,
            Some(Command::Render(DesktopRender {
                render: Render { quality: None, .. },
                ..
            }))
        ));
        assert!(matches!(
            batch(&[]).unwrap().command,
            Some(Command::RenderBatch(RenderBatch { quality: None, .. }))
        ));
        for q in ["0", "101", "high"] {
            assert!(render(&["--quality", q]).is_err(), "{q}");
            assert!(batch(&["--quality", q]).is_err(), "{q}");
        }
        // One quality flag per format: JPEG XL keeps its own, which also makes it lossy.
        assert!(render(&["--quality", "80", "--jxl-quality", "80"]).is_err());
        assert!(render(&["--quality", "80", "--tap", "scene-input"]).is_err());
        assert!(render(&["--quality", "80", "--hdr"]).is_err());
    }

    /// CLI `render` and `render-batch` default to CPU for deterministic output and
    /// opt into the headless GPU backend with `--gpu` (which conflicts with `--tap`).
    #[test]
    fn render_and_render_batch_default_to_cpu_and_accept_gpu_flag() {
        let render = |args: &[&str]| {
            Args::try_parse_from(
                ["rawmakase", "render", "in.dng", "out.jpg"]
                    .iter()
                    .chain(args),
            )
        };
        let batch = |args: &[&str]| {
            Args::try_parse_from(
                ["rawmakase", "render-batch", "in.dng", "jobs.json"]
                    .iter()
                    .chain(args),
            )
        };
        assert!(matches!(
            render(&[]).unwrap().command,
            Some(Command::Render(DesktopRender {
                render: Render { gpu: false, .. },
                ..
            }))
        ));
        assert!(matches!(
            render(&["--gpu"]).unwrap().command,
            Some(Command::Render(DesktopRender {
                render: Render { gpu: true, .. },
                ..
            }))
        ));
        assert!(render(&["--gpu", "--tap", "scene-input"]).is_err());
        assert!(matches!(
            batch(&[]).unwrap().command,
            Some(Command::RenderBatch(RenderBatch { gpu: false, .. }))
        ));
        assert!(matches!(
            batch(&["--gpu"]).unwrap().command,
            Some(Command::RenderBatch(RenderBatch { gpu: true, .. }))
        ));
    }

    /// `rawmakase control` accepts negative numbers on `set`, `turn`, and `dial`
    /// without `--`.
    #[test]
    fn desktop_control_accepts_negative_values() {
        for args in [
            vec!["rawmakase", "control", "set", "exposure", "-0.5"],
            vec!["rawmakase", "control", "set", "exposure", "-0.5", "-s"],
            vec!["rawmakase", "control", "turn", "exposure", "-3"],
            vec!["rawmakase", "control", "dial", "Exposure", "-2"],
        ] {
            let cli = Args::try_parse_from(&args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
            assert!(matches!(cli.command, Some(Command::Control(_))), "{args:?}");
        }
    }

    #[test]
    fn desktop_control_accepts_curve_subcommand() {
        let cli = Args::try_parse_from([
            "rawmakase",
            "control",
            "curve",
            "rgb",
            "0,0",
            "0.25,0.2",
            "0.75,0.8",
            "1,1",
        ])
        .unwrap();
        assert!(matches!(cli.command, Some(Command::Control(_))));
    }

    /// Launching the desktop binary accepts zero, one, or multiple positional
    /// paths (e.g. from `%F` in the desktop entry) without breaking subcommands.
    #[test]
    fn desktop_cli_accepts_multiple_positional_paths() {
        let empty = Args::try_parse_from(["rawmakase"]).unwrap();
        assert!(empty.command.is_none());
        assert!(empty.paths.is_empty());

        let one = Args::try_parse_from(["rawmakase", "a.ARW"]).unwrap();
        assert!(one.command.is_none());
        assert_eq!(one.paths, vec![PathBuf::from("a.ARW")]);

        let many = Args::try_parse_from(["rawmakase", "a.ARW", "b.ARW", "c.ARW"]).unwrap();
        assert!(many.command.is_none());
        assert_eq!(
            many.paths,
            vec![
                PathBuf::from("a.ARW"),
                PathBuf::from("b.ARW"),
                PathBuf::from("c.ARW"),
            ]
        );
    }
}
