//! File-only command-line operations shared by `rawmakase-cli` and the desktop
//! `rawmakase` binary: `import-profiles`, `import-lens-profiles`, `lensfun`,
//! `inspect`, and `install-model`.
use crate::render_command::Console;
use anyhow::{Context, Result, anyhow, ensure};
use rawmakase_cancel::Cancel;
use rawmakase_decode::libraries::Libraries;
use rawmakase_pack::PinnedFile;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// An `import-profiles --lut-space`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum LutSpace {
    Srgb,
    AdobeRgb,
    DisplayP3,
    #[value(name = "prophoto-rgb")]
    ProPhotoRgb,
    Rec2020,
}

impl From<LutSpace> for rawmakase_model::camera_profiles::LutSpace {
    fn from(space: LutSpace) -> Self {
        match space {
            LutSpace::Srgb => Self::Srgb,
            LutSpace::AdobeRgb => Self::AdobeRgb,
            LutSpace::DisplayP3 => Self::DisplayP3,
            LutSpace::ProPhotoRgb => Self::ProPhotoRgb,
            LutSpace::Rec2020 => Self::Rec2020,
        }
    }
}

/// `lensfun` subcommands.
#[derive(Clone, Debug, clap::Subcommand)]
pub enum LensfunCommand {
    /// The version installed, and where it came from.
    Status,
    /// Download and install Lensfun's database, or install an archive already
    /// downloaded (Lensfun's version_2.tar.bz2).
    Install {
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Install Lensfun's newest database if it is newer than the one installed.
    Update,
    /// Remove the installed database; edits keep the corrections they use.
    Remove,
}

/// `inspect` options: opens a photo without developing it and prints its
/// decoder metadata, EXIF capture time/location, camera burst sequence mark,
/// and matched profiles.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct Inspect {
    pub input: PathBuf,
    /// Print a single JSON object on stdout (with capture time, GPS location,
    /// burst sequence mark, and matched profiles) and nothing on stderr.
    #[arg(long)]
    pub json: bool,
}

#[derive(serde::Serialize)]
struct InspectLocation {
    lat: f64,
    lon: f64,
    alt: Option<f64>,
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum InspectSequenceMark {
    Burst { id: String },
    Frame { frame: u32 },
    Continuous,
    Single,
}

#[derive(serde::Serialize)]
struct InspectSequenceCamera {
    make: Option<String>,
    model: Option<String>,
    serial: Option<String>,
}

#[derive(serde::Serialize)]
struct InspectSequence {
    camera: InspectSequenceCamera,
    mark: InspectSequenceMark,
}

#[derive(serde::Serialize)]
struct InspectJson<'a> {
    decoder_version: String,
    metadata: &'a rawmakase_model::camera_data::Metadata,
    capture_time: Option<String>,
    location: Option<InspectLocation>,
    sequence: Option<InspectSequence>,
    profile_dirs: Vec<String>,
    available_profiles: Vec<&'a str>,
    profile_errors: Vec<String>,
}

fn inspect_location(
    location: Option<rawmakase_model::metadata::Location>,
) -> Option<InspectLocation> {
    match location {
        Some(rawmakase_model::metadata::Location::At { lat, lon, alt }) => {
            Some(InspectLocation { lat, lon, alt })
        }
        Some(rawmakase_model::metadata::Location::Cleared) | None => None,
    }
}

fn inspect_sequence(
    sequence: Option<rawmakase_interop::exif::Sequence>,
) -> Option<InspectSequence> {
    use rawmakase_interop::exif::Mark;
    sequence.map(|seq| {
        let (make, model, serial) = seq.camera_parts();
        InspectSequence {
            camera: InspectSequenceCamera {
                make: make.map(str::to_owned),
                model: model.map(str::to_owned),
                serial: serial.map(str::to_owned),
            },
            mark: match seq.mark {
                Mark::Burst(id) => InspectSequenceMark::Burst { id },
                Mark::Frame(frame) => InspectSequenceMark::Frame { frame },
                Mark::Continuous => InspectSequenceMark::Continuous,
                Mark::Single => InspectSequenceMark::Single,
            },
        }
    })
}

/// Which AI model pack `install-model` manages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum ModelPack {
    /// AI Denoise (RawNIND UtNet2).
    #[default]
    #[value(name = "ai-denoise")]
    AiDenoise,
    /// AI Upscale (SPAN 2x).
    #[value(name = "ai-upscale")]
    AiUpscale,
}

impl ModelPack {
    /// Human-readable model name used in status and progress messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::AiDenoise => "AI Denoise",
            Self::AiUpscale => "AI Upscale",
        }
    }

    /// The default directory in this computer's local data folder where this
    /// pack is kept.
    pub fn default_dir(self) -> PathBuf {
        match self {
            Self::AiDenoise => crate::environment::ai_denoise_model(),
            Self::AiUpscale => crate::environment::ai_upscale_model(),
        }
    }
}

/// `install-model` options: installs an AI model pack (`ai-denoise` or
/// `ai-upscale`) through `rawmakase-install`, verifying each file's size,
/// SHA-256 and receipt.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct InstallModel {
    /// Which model pack to install or inspect (`ai-denoise` or `ai-upscale`).
    #[arg(value_enum, default_value_t = ModelPack::AiDenoise)]
    pub model: ModelPack,
    /// Install from a local folder already holding the pack's files instead of
    /// downloading them. Each file is still checked against its pinned size
    /// and SHA-256.
    #[arg(long)]
    pub from: Option<PathBuf>,
    /// Print whether the model pack is installed and its folder without
    /// downloading or changing anything.
    #[arg(long, conflicts_with = "from")]
    pub status: bool,
}

/// `import-profiles`: imports Lightroom DCP and look XMP profiles and `.cube`
/// and HaldCLUT `.png` LUTs (or folders holding them) into `libraries`.
pub fn import_profiles(
    files: &[PathBuf],
    lut_space: LutSpace,
    libraries: &Libraries,
    console: &mut Console<'_>,
) -> Result<()> {
    // Files and folders, imported as the app's Import does: a file that can't
    // be imported is reported and leaves the rest importing.
    let to = rawmakase_interop::import::Destinations::of(
        &libraries.profiles,
        &libraries.lenses,
        &libraries.presets,
    )
    .context("There is no data folder to import into")?;
    let summary = rawmakase_interop::import::import_profiles(files, lut_space.into(), &to.profiles);
    for line in summary.lines() {
        writeln!(console.out, "{line}")?;
    }
    writeln!(console.out, "{}", summary.message())?;
    ensure!(
        summary.failures() == 0 && summary.done() > 0,
        "{}",
        summary.message()
    );
    Ok(())
}

/// `import-lens-profiles`: imports Adobe `.lcp` lens profiles into `libraries`.
pub fn import_lens_profiles(
    files: &[PathBuf],
    libraries: &Libraries,
    console: &mut Console<'_>,
) -> Result<()> {
    // One unusable file (Adobe ships a few) leaves the rest importing.
    let to = rawmakase_interop::import::Destinations::of(
        &libraries.profiles,
        &libraries.lenses,
        &libraries.presets,
    )
    .context("There is no data folder to import into")?;
    let done = rawmakase_model::lens::lcp::import_each(files, &to.lens_profiles);
    for p in &done.imported {
        writeln!(console.out, "Imported {}", p.display())?;
    }
    for (p, why) in &done.refused {
        writeln!(console.err, "Skipped {}: {why}", p.display())?;
    }
    ensure!(!done.imported.is_empty(), "No lens profiles imported");
    Ok(())
}

/// `lensfun`: reports, installs, updates or removes Lensfun's community lens
/// database. `program` is the invoking command name used in hints
/// (`rawmakase` or `rawmakase-cli`).
pub fn lensfun(
    command: LensfunCommand,
    installed: &rawmakase_model::lens::lensfun::installed::Handle,
    program: &str,
    console: &mut Console<'_>,
) -> Result<()> {
    use rawmakase_install::lensfun::{self as install, Installed, Progress, Source};
    use rawmakase_model::lens::lensfun::choice;
    let dir = installed
        .dir()
        .context("There is no data folder to install Lensfun's profiles in")?
        .to_path_buf();
    let print_terms = |out: &mut dyn std::io::Write| -> std::io::Result<()> {
        writeln!(
            out,
            "Lensfun lens database by {}, {} ({}), from {}",
            choice::ATTRIBUTION,
            choice::LICENSE,
            choice::LICENSE_URI,
            install::ARCHIVE_URL
        )
    };
    let progress = Progress::default();
    match command {
        LensfunCommand::Status => {
            match install::current(&dir) {
                Some(m) => writeln!(
                    console.out,
                    "Installed: version {} ({}), {} lenses, {} cameras, downloaded {} from {}, SHA-256 {}",
                    m.version,
                    m.date(),
                    m.lenses,
                    m.cameras,
                    m.downloaded,
                    m.url,
                    m.sha256
                )?,
                None => writeln!(console.out, "Not installed")?,
            }
            writeln!(console.out, "Folder: {}", dir.display())?;
            print_terms(console.out)?;
        }
        LensfunCommand::Install { from } => {
            if from.is_none()
                && let Some(m) = install::current(&dir)
            {
                writeln!(
                    console.out,
                    "Version {} ({}) is installed; `{program} lensfun update` installs a newer one",
                    m.version,
                    m.date()
                )?;
                return Ok(());
            }
            print_terms(console.out)?;
            let source = from.map_or(Source::Lensfun, Source::File);
            match install::install(&dir, &source, &progress)? {
                Installed::New(m) => writeln!(
                    console.out,
                    "Installed version {} ({}): {} lenses, {} cameras",
                    m.version,
                    m.date(),
                    m.lenses,
                    m.cameras
                )?,
                Installed::Current(m) => {
                    writeln!(
                        console.out,
                        "Version {} ({}) is already installed",
                        m.version,
                        m.date()
                    )?;
                }
            }
        }
        LensfunCommand::Update => match install::install(&dir, &Source::Lensfun, &progress)? {
            Installed::New(m) => writeln!(
                console.out,
                "Updated to version {} ({})",
                m.version,
                m.date()
            )?,
            Installed::Current(m) => writeln!(
                console.out,
                "Up to date: version {} ({})",
                m.version,
                m.date()
            )?,
        },
        LensfunCommand::Remove => {
            if install::remove(&dir, &progress)? {
                writeln!(
                    console.out,
                    "Removed; edits keep the Lensfun corrections they use"
                )?;
            } else {
                writeln!(console.out, "Not installed")?;
            }
        }
    }
    Ok(())
}

/// `inspect`: opens a photo without developing it and prints the decoder
/// version, parsed metadata, and matched camera profiles. With `--json`,
/// writes a single JSON object on stdout (including capture time, GPS
/// location, camera burst sequence mark, and matched profiles) and nothing on
/// stderr.
pub fn inspect(options: &Inspect, libraries: &Libraries, console: &mut Console<'_>) -> Result<()> {
    let r = rawmakase_decode::photo::open(&options.input, &libraries.lenses)?;
    let (profiles, errors) = libraries.profiles.installed(&r.metadata);
    if options.json {
        let (capture_time, location) =
            rawmakase_decode::file_info::capture_time_and_location(&options.input);
        let sequence = rawmakase_interop::exif::sequence(&options.input);
        let payload = InspectJson {
            decoder_version: rawmakase_decode::raw::version(),
            metadata: &r.metadata,
            capture_time,
            location: inspect_location(location),
            sequence: inspect_sequence(sequence),
            profile_dirs: libraries
                .profiles
                .dirs()
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            available_profiles: profiles.iter().map(|p| p.name.as_str()).collect(),
            profile_errors: errors,
        };
        writeln!(console.out, "{}", serde_json::to_string_pretty(&payload)?)?;
        return Ok(());
    }
    writeln!(
        console.err,
        "Profile folders: {:?}\nAvailable profiles: {:?}\nProfile errors: {:?}",
        libraries.profiles.dirs().to_vec(),
        profiles.iter().map(|p| &p.name).collect::<Vec<_>>(),
        errors
    )?;
    writeln!(
        console.out,
        "{}\n{}",
        rawmakase_decode::raw::version(),
        serde_json::to_string_pretty(&r.metadata)?
    )?;
    Ok(())
}

/// `install-model`: downloads or imports the chosen AI model pack into `dir`
/// through `rawmakase-install`, checking every file's size, SHA-256 and
/// verified receipt.
pub fn install_model(
    options: &InstallModel,
    dir: &Path,
    cancel: Cancel<'_>,
    console: &mut Console<'_>,
) -> Result<()> {
    match options.model {
        ModelPack::AiDenoise => install_model_pack(
            options,
            dir,
            options.model.label(),
            &rawmakase_denoise::pack::files(),
            rawmakase_inference::RAWNIND.attribution,
            cancel,
            console,
        ),
        ModelPack::AiUpscale => install_model_pack(
            options,
            dir,
            options.model.label(),
            &rawmakase_upscale::pack::files(),
            rawmakase_inference::SPAN_X2.attribution,
            cancel,
            console,
        ),
    }
}

/// Installs or reports status of a pinned `files` pack into `dir`.
fn install_model_pack(
    options: &InstallModel,
    dir: &Path,
    label: &str,
    files: &[PinnedFile],
    attribution: &str,
    cancel: Cancel<'_>,
    console: &mut Console<'_>,
) -> Result<()> {
    if options.status {
        if rawmakase_pack::is_installed(dir, files) {
            writeln!(console.out, "Installed")?;
        } else {
            writeln!(console.out, "Not installed")?;
        }
        writeln!(console.out, "Folder: {}", dir.display())?;
        writeln!(console.out, "{attribution}")?;
        return Ok(());
    }
    if options.from.is_none() && rawmakase_pack::is_installed(dir, files) {
        writeln!(
            console.out,
            "{label} model is already installed in {}",
            dir.display()
        )?;
        return Ok(());
    }
    if cancel.is_cancelled() {
        return Err(anyhow!(rawmakase_install::models::InstallError::Cancelled));
    }
    let total_mb = files
        .iter()
        .map(|f| f.size_bytes)
        .sum::<u64>()
        .div_ceil(1_000_000);
    writeln!(console.err, "{attribution}")?;
    match &options.from {
        Some(from) => writeln!(
            console.err,
            "Installing {label} model ({total_mb} MB) from {} into {}...",
            from.display(),
            dir.display()
        )?,
        None => writeln!(
            console.err,
            "Downloading {label} model ({total_mb} MB) into {}...",
            dir.display()
        )?,
    }
    let progress = rawmakase_install::models::Progress::default();
    let done = AtomicBool::new(false);
    struct SignalDone<'a>(&'a AtomicBool);
    impl Drop for SignalDone<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let result = std::thread::scope(|scope| {
        let progress_ref = &progress;
        let done_ref = &done;
        let watcher = scope.spawn(move || {
            while !done_ref.load(Ordering::Acquire) {
                if cancel.is_cancelled() {
                    progress_ref.cancel();
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        // Drop guard guarantees the watcher exits even if `install` unwinds,
        // preventing `thread::scope` from hanging on join.
        let _signal_done = SignalDone(&done);
        let result =
            rawmakase_install::models::install(dir, files, options.from.as_deref(), &progress);
        drop(_signal_done);
        let _ = watcher.join();
        result
    });
    result.map_err(|e| anyhow!("{e}"))?;
    ensure!(
        rawmakase_pack::is_installed(dir, files),
        "{label} model receipt verification failed in {}",
        dir.display()
    );
    writeln!(console.out, "Installed {label} model in {}", dir.display())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn sha256_hex(bytes: &[u8]) -> &'static str {
        let digest = Sha256::digest(bytes);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Box::leak(hex.into_boxed_str())
    }

    fn run(f: impl FnOnce(&mut Console<'_>) -> Result<()>) -> (Result<()>, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let res = f(&mut Console {
            out: &mut out,
            err: &mut err,
        });
        (
            res,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    /// Installing from a local folder verifies every file's size and SHA-256,
    /// writes the verified receipt, reports Installed on `--status`, and is
    /// idempotent on a subsequent run without `--from`.
    #[test]
    fn install_model_imports_verifies_receipt_and_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("source");
        let dst = temp.path().join("installed");
        std::fs::create_dir_all(&src).unwrap();
        let model_bytes = b"synthetic-model-payload";
        let license_bytes = b"MIT License";
        std::fs::write(src.join("model.onnx"), model_bytes).unwrap();
        std::fs::write(src.join("LICENSE"), license_bytes).unwrap();
        let files = [
            PinnedFile {
                name: "model.onnx",
                size_bytes: model_bytes.len() as u64,
                sha256: sha256_hex(model_bytes),
                url: "https://example.invalid/model.onnx",
                fallback: None,
            },
            PinnedFile {
                name: "LICENSE",
                size_bytes: license_bytes.len() as u64,
                sha256: sha256_hex(license_bytes),
                url: "https://example.invalid/LICENSE",
                fallback: None,
            },
        ];

        // Before install: status says Not installed.
        let (res, out, _) = run(|c| {
            install_model_pack(
                &InstallModel {
                    model: ModelPack::AiDenoise,
                    from: None,
                    status: true,
                },
                &dst,
                "AI Denoise",
                &files,
                "Test attribution",
                Cancel::NEVER,
                c,
            )
        });
        assert!(res.is_ok(), "{res:?}");
        assert!(out.contains("Not installed"), "{out}");

        // Install from local folder.
        let (res, out, err) = run(|c| {
            install_model_pack(
                &InstallModel {
                    model: ModelPack::AiDenoise,
                    from: Some(src.clone()),
                    status: false,
                },
                &dst,
                "AI Denoise",
                &files,
                "Test attribution",
                Cancel::NEVER,
                c,
            )
        });
        assert!(res.is_ok(), "{res:?}: {err}");
        assert!(out.contains("Installed AI Denoise model"), "{out}");
        assert!(rawmakase_pack::is_installed(&dst, &files));
        assert!(dst.join(rawmakase_pack::RECEIPT).is_file());

        // Status now says Installed.
        let (res, out, _) = run(|c| {
            install_model_pack(
                &InstallModel {
                    model: ModelPack::AiDenoise,
                    from: None,
                    status: true,
                },
                &dst,
                "AI Denoise",
                &files,
                "Test attribution",
                Cancel::NEVER,
                c,
            )
        });
        assert!(res.is_ok(), "{res:?}");
        assert!(out.contains("Installed"), "{out}");
        assert!(!out.contains("Not installed"), "{out}");

        // Running without `--from` when already installed succeeds without hitting the network.
        let (res, out, _) = run(|c| {
            install_model_pack(
                &InstallModel {
                    model: ModelPack::AiDenoise,
                    from: None,
                    status: false,
                },
                &dst,
                "AI Denoise",
                &files,
                "Test attribution",
                Cancel::NEVER,
                c,
            )
        });
        assert!(res.is_ok(), "{res:?}");
        assert!(out.contains("already installed"), "{out}");
    }

    /// Corrupt files are refused and leave no verified receipt behind.
    #[test]
    fn install_model_refuses_corrupt_source_and_writes_no_receipt() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("bad-source");
        let dst = temp.path().join("installed");
        std::fs::create_dir_all(&src).unwrap();
        let expected = b"expected-bytes";
        std::fs::write(src.join("model.onnx"), b"tampered-bytes").unwrap();
        let files = [PinnedFile {
            name: "model.onnx",
            size_bytes: expected.len() as u64,
            sha256: sha256_hex(expected),
            url: "https://example.invalid/model.onnx",
            fallback: None,
        }];

        let (res, _, _) = run(|c| {
            install_model_pack(
                &InstallModel {
                    model: ModelPack::AiDenoise,
                    from: Some(src),
                    status: false,
                },
                &dst,
                "AI Denoise",
                &files,
                "Test attribution",
                Cancel::NEVER,
                c,
            )
        });
        let err = res.expect_err("corrupt file must be rejected").to_string();
        assert!(err.contains("not the file this release uses"), "{err}");
        assert!(!rawmakase_pack::is_installed(&dst, &files));
        assert!(!dst.join(rawmakase_pack::RECEIPT).exists());
    }

    /// A cancelled install fails cleanly as Cancelled and leaves no receipt.
    #[test]
    fn install_model_honors_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let dst = temp.path().join("installed");
        let flag = AtomicBool::new(true);
        let (res, _, _) = run(|c| {
            install_model(
                &InstallModel {
                    model: ModelPack::AiDenoise,
                    from: Some(temp.path().to_path_buf()),
                    status: false,
                },
                &dst,
                Cancel::new(&flag),
                c,
            )
        });
        let err = res.expect_err("cancelled install must fail").to_string();
        assert!(err.contains("Cancelled"), "{err}");
        assert!(!dst.join(rawmakase_pack::RECEIPT).exists());
    }

    #[test]
    fn install_model_status_reports_ai_upscale_attribution() {
        let temp = tempfile::tempdir().unwrap();
        let dst = temp.path().join("upscale");
        let (res, out, _) = run(|c| {
            install_model(
                &InstallModel {
                    model: ModelPack::AiUpscale,
                    from: None,
                    status: true,
                },
                &dst,
                Cancel::NEVER,
                c,
            )
        });
        assert!(res.is_ok(), "{res:?}");
        assert!(out.contains("Not installed"), "{out}");
        assert!(out.contains("SPAN"), "{out}");
    }

    #[test]
    fn inspect_location_and_sequence_serialize_expected_shapes() {
        use rawmakase_interop::exif::{Mark, Sequence};
        use rawmakase_model::metadata::Location;

        let loc = inspect_location(Some(Location::At {
            lat: 37.7749,
            lon: -122.4194,
            alt: Some(15.5),
        }));
        let loc_json = serde_json::to_value(loc).unwrap();
        assert_eq!(
            loc_json,
            serde_json::json!({"lat": 37.7749, "lon": -122.4194, "alt": 15.5})
        );
        assert!(inspect_location(Some(Location::Cleared)).is_none());
        assert!(inspect_location(None).is_none());

        for (camera, expected_camera, mark, expected_mark) in [
            (
                "Apple\niPhone 15 Pro\n",
                serde_json::json!({"make": "Apple", "model": "iPhone 15 Pro", "serial": null}),
                Mark::Burst("abc-123".into()),
                serde_json::json!({"kind": "burst", "id": "abc-123"}),
            ),
            (
                "SONY\nILCE-7M4\n1234567",
                serde_json::json!({"make": "SONY", "model": "ILCE-7M4", "serial": "1234567"}),
                Mark::Frame(4),
                serde_json::json!({"kind": "frame", "frame": 4}),
            ),
            (
                "Canon\nEOS R5\n",
                serde_json::json!({"make": "Canon", "model": "EOS R5", "serial": null}),
                Mark::Continuous,
                serde_json::json!({"kind": "continuous"}),
            ),
            (
                "SONY\nILCE-7M4\n",
                serde_json::json!({"make": "SONY", "model": "ILCE-7M4", "serial": null}),
                Mark::Single,
                serde_json::json!({"kind": "single"}),
            ),
        ] {
            let seq = inspect_sequence(Some(Sequence {
                camera: camera.into(),
                mark,
            }));
            assert_eq!(
                serde_json::to_value(seq).unwrap(),
                serde_json::json!({"camera": expected_camera, "mark": expected_mark})
            );
        }
        assert!(inspect_sequence(None).is_none());
    }
}
