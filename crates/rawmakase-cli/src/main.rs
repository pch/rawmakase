//! Standalone headless CLI binary (`rawmakase-cli`): develops and inspects
//! photo files without the desktop GUI or SQLite catalogs.
use anyhow::Result;
use clap::{Parser, Subcommand};
use rawmakase_cancel::Cancel;
use rawmakase_cli::commands::{Inspect, InstallModel, LensfunCommand, LutSpace};
use rawmakase_cli::render_command::{Console, Desktop, Render, RenderBatch};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "rawmakase-cli",
    version = rawmakase_export::build_info::VERSION,
    about = "Headless RAW photo developer (files only, no catalogs or GUI)"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Develop one photo file with an edit (`--recipe`, `--sidecar`, `--xmp`,
    /// or raw defaults) and write the rendered output. Files only; no catalogs.
    Render(Box<Render>),
    /// Render one RAW with several XMP sidecars or presets, developing it once.
    /// `jobs` is a JSON list of {"xmp", "sidecar", "output", "max_edge",
    /// "color_space", "sdr_rendition"} (each job sets `xmp`, `sidecar`, or
    /// both); existing outputs are skipped. A job's `color_space` (srgb,
    /// adobe-rgb or prophoto) replaces --color-space, and `sdr_rendition`
    /// (hdr-off or camera-raw) replaces --sdr-rendition.
    RenderBatch(RenderBatch),
    /// Import Lightroom DCP and look XMP profiles and .cube and HaldCLUT .png
    /// LUTs (as looks), or the folders holding them, into RAWmakase's profile
    /// library.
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
    /// Lensfun's community lens profiles (CC BY-SA 3.0, from lensfun.github.io):
    /// what is installed, installing, updating and removing them.
    #[command(subcommand)]
    Lensfun(LensfunCommand),
    /// Open a photo without developing it and print its decoder metadata and
    /// matching profiles.
    Inspect(Inspect),
    /// Download and install an AI model pack (`ai-denoise` or `ai-upscale`),
    /// verifying each file's size, SHA-256 and receipt, or install from a local
    /// folder.
    InstallModel(InstallModel),
    /// Write a photo's thumbnail from what the file holds (a RAW's embedded
    /// preview or a rendered photo decoded), upright, without developing it or
    /// reading lens profiles.
    Thumbnail {
        input: PathBuf,
        output: PathBuf,
        /// The long edge in pixels; never enlarged. Without it, the preview's
        /// own size.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        size: Option<u32>,
    },
    /// Render jobs sent as JSON over HTTP (`POST /v1/jobs`), one job per
    /// request, until SIGTERM or Ctrl-C drains the server.
    Serve(Box<rawmakase_cli::server::command::Serve>),
    /// Render jobs read as JSON lines from stdin, one report per line on
    /// stdout, until input ends or SIGTERM or Ctrl-C drains the worker.
    Worker(Box<rawmakase_cli::server::command::ServerOptions>),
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

/// SIGTERM and Ctrl-C for `serve` and `worker`: the first sets a flag that
/// starts the drain, a second ends the process at once.
mod terminate {
    use std::sync::atomic::{AtomicBool, Ordering};

    static TERMINATING: AtomicBool = AtomicBool::new(false);

    /// The flag SIGTERM and Ctrl-C set from now on.
    pub(super) fn flag() -> &'static AtomicBool {
        install();
        &TERMINATING
    }

    #[cfg(unix)]
    fn install() {
        extern "C" fn on_signal(_: libc::c_int) {
            if TERMINATING.swap(true, Ordering::Relaxed) {
                // SAFETY: `_exit` is async-signal-safe.
                unsafe { libc::_exit(130) };
            }
        }
        let handler: extern "C" fn(libc::c_int) = on_signal;
        // SAFETY: the handler only touches an atomic and calls `_exit`, both
        // async-signal-safe.
        unsafe {
            libc::signal(libc::SIGINT, handler as libc::sighandler_t);
            libc::signal(libc::SIGTERM, handler as libc::sighandler_t);
        }
    }

    #[cfg(windows)]
    fn install() {
        use windows_sys::Win32::Foundation::{FALSE, TRUE};
        use windows_sys::Win32::System::Console::{
            CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_SHUTDOWN_EVENT,
            SetConsoleCtrlHandler,
        };
        unsafe extern "system" fn on_control(kind: u32) -> windows_sys::core::BOOL {
            let ours = matches!(
                kind,
                CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_SHUTDOWN_EVENT
            );
            if ours && !TERMINATING.swap(true, Ordering::Relaxed) {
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

/// Builds the `rawmakase-core` context for `render` and `render-batch`, honoring
/// the data/cache folders and any `session.json` cache preferences.
fn command_line_context(
    libraries: &rawmakase_decode::libraries::Libraries,
    gpu: bool,
) -> Result<rawmakase_core::Context> {
    let (folder, limits) = rawmakase_cli::preferences::user_caches();
    libraries.decoded.set_folder(folder.as_deref());
    libraries.ai_denoise.set_folder(folder.as_deref());
    libraries.ai_upscale.set_folder(folder.as_deref());
    rawmakase_cli::render_command::context(folder.as_deref(), limits, gpu)
}

/// The raw defaults chosen in `session.json` (or fresh-install defaults when
/// absent), as the library's choices.
fn command_line_raw_defaults() -> rawmakase_core::RawDefaults {
    rawmakase_cli::render_command::library_raw_defaults(
        &rawmakase_cli::preferences::user_raw_default_choices(),
    )
}

fn main() -> Result<()> {
    // As the desktop's `main` does: ONNX Runtime's plugins report usage to Microsoft
    // unless this is set before they load.
    // SAFETY: the process has no other thread yet.
    unsafe {
        std::env::set_var("ORT_DISABLE_TELEMETRY", "1");
    }
    let args = Args::parse();
    // Thumbnail runs before rayon and library setup, as file managers invoke it
    // once per file.
    if let Command::Thumbnail {
        input,
        output,
        size,
    } = &args.command
    {
        return rawmakase_cli::thumbnail::command(input, output, *size);
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(4, std::num::NonZero::get))
        .build_global()
        .ok();
    let libraries = &rawmakase_cli::environment::libraries();
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    let mut console = Console {
        out: &mut out,
        err: &mut err,
    };
    match args.command {
        Command::Render(options) => {
            let context = |gpu| command_line_context(libraries, gpu);
            rawmakase_cli::render_command::render(
                &options,
                &Desktop {
                    context: &context,
                    libraries,
                    raw_defaults: &command_line_raw_defaults,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::new(interrupt::flag()),
                &mut console,
            )?;
        }
        Command::RenderBatch(options) => {
            let context = |gpu| command_line_context(libraries, gpu);
            rawmakase_cli::render_command::render_batch(
                &options,
                &Desktop {
                    context: &context,
                    libraries,
                    raw_defaults: &command_line_raw_defaults,
                    catalog_edit: None,
                    legacy_sidecar: None,
                    filter_resolver: None,
                },
                Cancel::new(interrupt::flag()),
                &mut console,
            )?;
        }
        Command::ImportProfiles { lut_space, files } => {
            rawmakase_cli::commands::import_profiles(&files, lut_space, libraries, &mut console)?;
        }
        Command::ImportLensProfiles { files } => {
            rawmakase_cli::commands::import_lens_profiles(&files, libraries, &mut console)?;
        }
        Command::Lensfun(command) => {
            rawmakase_cli::commands::lensfun(
                command,
                &libraries.lensfun,
                "rawmakase-cli",
                &mut console,
            )?;
        }
        Command::Inspect(options) => {
            rawmakase_cli::commands::inspect(&options, libraries, &mut console)?;
        }
        Command::InstallModel(options) => {
            let dir = options.model.default_dir();
            rawmakase_cli::commands::install_model(
                &options,
                &dir,
                Cancel::new(interrupt::flag()),
                &mut console,
            )?;
        }
        Command::Serve(options) => {
            rawmakase_cli::server::command::serve(&options, terminate::flag())?;
        }
        Command::Worker(options) => {
            rawmakase_cli::server::command::worker(&options, terminate::flag())?;
        }
        Command::Thumbnail { .. } => unreachable!("handled before thread pool and library setup"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_model::color::OutputSpace;

    #[test]
    fn render_rejects_catalog_flag() {
        let parsed = Args::try_parse_from([
            "rawmakase-cli",
            "render",
            "in.dng",
            "out.jpg",
            "--catalog",
            "photos.rawmakase",
        ]);
        assert!(parsed.is_err(), "rawmakase-cli must not accept --catalog");
    }

    /// `--negative` takes auto, color or bw and nothing else; `--auto-levels` is
    /// a switch of its own beside `--auto`, and both are off unless given.
    #[test]
    fn render_parses_the_negative_options() {
        use rawmakase_cli::render_command::NegativeArg;
        let render = |args: &[&str]| {
            let all = ["rawmakase-cli", "render", "scan.dng", "positive.jpg"]
                .into_iter()
                .chain(args.iter().copied());
            Args::try_parse_from(all).map(|parsed| match parsed.command {
                Command::Render(render) => render,
                _ => panic!("expected Render command"),
            })
        };
        let plain = render(&[]).unwrap();
        assert_eq!((plain.negative, plain.auto_levels), (None, false));
        let asked = render(&["--negative", "auto", "--auto-levels"]).unwrap();
        assert_eq!(asked.negative, Some(NegativeArg::Auto));
        assert!(asked.auto_levels && !asked.auto);
        for (word, film) in [("color", NegativeArg::Color), ("bw", NegativeArg::Bw)] {
            assert_eq!(render(&["--negative", word]).unwrap().negative, Some(film));
        }
        assert!(render(&["--negative", "slide"]).is_err());
        assert!(render(&["--negative"]).is_err());
    }

    #[test]
    fn render_parses_file_options() {
        let parsed = Args::try_parse_from([
            "rawmakase-cli",
            "render",
            "in.dng",
            "out.tif",
            "--color-space",
            "prophoto",
            "--overwrite",
            "--gpu",
        ])
        .unwrap();
        let Command::Render(render) = parsed.command else {
            panic!("expected Render command");
        };
        assert_eq!(render.color_space, OutputSpace::ProPhoto);
        assert!(render.overwrite);
        assert!(render.gpu);
        assert_eq!(render.catalog, None);
        assert_eq!(render.sidecar, None);

        let with_sidecar = Args::try_parse_from([
            "rawmakase-cli",
            "render",
            "in.dng",
            "out.tif",
            "--sidecar",
            "other/in.xmp",
            "--xmp",
            "look.xmp",
        ])
        .unwrap();
        let Command::Render(with_sidecar) = with_sidecar.command else {
            panic!("expected Render command");
        };
        assert_eq!(
            with_sidecar.sidecar.as_deref(),
            Some(std::path::Path::new("other/in.xmp"))
        );
        assert_eq!(
            with_sidecar.xmp.as_deref(),
            Some(std::path::Path::new("look.xmp"))
        );
        assert!(!with_sidecar.strict);
        let strict_sidecar = Args::try_parse_from([
            "rawmakase-cli",
            "render",
            "in.dng",
            "out.tif",
            "--sidecar",
            "other/in.xmp",
            "--strict",
        ])
        .unwrap();
        let Command::Render(strict_sidecar) = strict_sidecar.command else {
            panic!("expected Render command");
        };
        assert!(strict_sidecar.strict);
        assert!(
            Args::try_parse_from(["rawmakase-cli", "render", "in.dng", "out.tif", "--strict"])
                .is_err()
        );
        assert!(matches!(
            Args::try_parse_from([
                "rawmakase-cli",
                "render-batch",
                "in.dng",
                "jobs.json",
                "--strict",
            ])
            .unwrap()
            .command,
            Command::RenderBatch(RenderBatch { strict: true, .. })
        ));
        assert!(
            Args::try_parse_from([
                "rawmakase-cli",
                "render",
                "in.dng",
                "out.tif",
                "--sidecar",
                "other/in.xmp",
                "--recipe",
                "base.json",
            ])
            .is_err()
        );
    }

    #[test]
    fn inspect_parses_default_and_json_flag() {
        let plain = Args::try_parse_from(["rawmakase-cli", "inspect", "photo.dng"]).unwrap();
        assert!(matches!(
            plain.command,
            Command::Inspect(Inspect { json: false, .. })
        ));
        let json =
            Args::try_parse_from(["rawmakase-cli", "inspect", "--json", "photo.dng"]).unwrap();
        assert!(matches!(
            json.command,
            Command::Inspect(Inspect { json: true, .. })
        ));
    }

    #[test]
    fn install_model_parses_default_from_and_status() {
        use rawmakase_cli::commands::ModelPack;
        assert!(matches!(
            Args::try_parse_from(["rawmakase-cli", "install-model"])
                .unwrap()
                .command,
            Command::InstallModel(InstallModel {
                model: ModelPack::AiDenoise,
                from: None,
                status: false,
            })
        ));
        assert!(matches!(
            Args::try_parse_from(["rawmakase-cli", "install-model", "--status"])
                .unwrap()
                .command,
            Command::InstallModel(InstallModel {
                model: ModelPack::AiDenoise,
                from: None,
                status: true,
            })
        ));
        assert!(matches!(
            Args::try_parse_from(["rawmakase-cli", "install-model", "--from", "/tmp/pack"])
                .unwrap()
                .command,
            Command::InstallModel(InstallModel {
                model: ModelPack::AiDenoise,
                from: Some(_),
                status: false,
            })
        ));
        assert!(matches!(
            Args::try_parse_from(["rawmakase-cli", "install-model", "ai-upscale"])
                .unwrap()
                .command,
            Command::InstallModel(InstallModel {
                model: ModelPack::AiUpscale,
                from: None,
                status: false,
            })
        ));
        assert!(matches!(
            Args::try_parse_from([
                "rawmakase-cli",
                "install-model",
                "ai-upscale",
                "--from",
                "/tmp/pack",
            ])
            .unwrap()
            .command,
            Command::InstallModel(InstallModel {
                model: ModelPack::AiUpscale,
                from: Some(_),
                status: false,
            })
        ));
        assert!(
            Args::try_parse_from([
                "rawmakase-cli",
                "install-model",
                "--status",
                "--from",
                "/tmp/pack",
            ])
            .is_err()
        );
    }

    #[test]
    fn rejects_catalog_only_subcommands() {
        for sub in [
            "catalog-info",
            "import-catalog",
            "relink-catalog",
            "sync-folder",
            "find-photo",
            "merge-hdr",
            "merge-pano",
            "extensions",
            "control",
            "mcp",
        ] {
            assert!(
                Args::try_parse_from(["rawmakase-cli", sub]).is_err(),
                "rawmakase-cli must not expose {sub}"
            );
        }
    }
}
