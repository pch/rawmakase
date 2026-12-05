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

/// `export-lut` options: bake a Lightroom `.xmp` preset into a standard Adobe
/// `.cube` 3D LUT over encoded sRGB `[0, 1]`.
#[derive(Clone, Debug, PartialEq, Eq, clap::Args)]
pub struct ExportLut {
    /// Path to the Lightroom `.xmp` preset file, or `-` to read XMP from stdin.
    pub input: PathBuf,
    /// Output `.cube` path, or `-` (or omitted) to write the `.cube` to stdout.
    pub output: Option<PathBuf>,
    /// 3D LUT grid divisions per axis (default 33).
    #[arg(
        long,
        default_value_t = rawmakase_engine::develop::lut::DEFAULT_LUT_SIZE,
        value_parser = clap::value_parser!(usize)
    )]
    pub size: usize,
    /// Optional `TITLE` header written into the `.cube` file (defaults to the
    /// preset's name or input filename).
    #[arg(long)]
    pub title: Option<String>,
}

/// `install-model` options: installs AI Denoise's pinned model pack through
/// `rawmakase-install`, verifying each file's size, SHA-256 and receipt.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct InstallModel {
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
/// version, parsed metadata as JSON, and matched camera profiles on stderr.
pub fn inspect(input: &Path, libraries: &Libraries, console: &mut Console<'_>) -> Result<()> {
    let r = rawmakase_decode::photo::open(input, &libraries.lenses)?;
    let (profiles, errors) = libraries.profiles.installed(&r.metadata);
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

/// `install-model`: downloads or imports AI Denoise's pinned model pack into
/// `dir` through `rawmakase-install`, checking every file's size, SHA-256 and
/// verified receipt.
pub fn install_model(
    options: &InstallModel,
    dir: &Path,
    cancel: Cancel<'_>,
    console: &mut Console<'_>,
) -> Result<()> {
    install_model_pack(
        options,
        dir,
        &rawmakase_denoise::pack::files(),
        rawmakase_inference::RAWNIND.attribution,
        cancel,
        console,
    )
}

/// Installs or reports status of a pinned `files` pack into `dir`.
fn install_model_pack(
    options: &InstallModel,
    dir: &Path,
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
            "AI Denoise model is already installed in {}",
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
            "Installing AI Denoise model ({total_mb} MB) from {} into {}...",
            from.display(),
            dir.display()
        )?,
        None => writeln!(
            console.err,
            "Downloading AI Denoise model ({total_mb} MB) into {}...",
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
        "AI Denoise model receipt verification failed in {}",
        dir.display()
    );
    writeln!(
        console.out,
        "Installed AI Denoise model in {}",
        dir.display()
    )?;
    Ok(())
}

/// `export-lut`: parses a Lightroom `.xmp` preset (from a file path or stdin when
/// `input` is `-`) and writes a standard Adobe `.cube` 3D LUT (to `output`, or to
/// `stdout` when `output` is omitted or `-`). Any unexpected lenient-apply warnings
/// are written to `stderr`.
pub fn export_lut(
    options: &ExportLut,
    stdin: &mut dyn std::io::Read,
    stdout: &mut dyn std::io::Write,
    stderr: &mut dyn std::io::Write,
) -> Result<()> {
    let xmp_text = if options.input.as_os_str() == "-" {
        let mut buf = String::new();
        stdin
            .read_to_string(&mut buf)
            .context("Failed to read XMP preset from stdin")?;
        buf
    } else {
        std::fs::read_to_string(&options.input)
            .with_context(|| format!("Failed to read XMP preset {}", options.input.display()))?
    };

    let exported = rawmakase_export::export::lut::export_xmp_lut(
        &options.input,
        &xmp_text,
        &rawmakase_export::export::lut::LutExportOptions {
            size: options.size,
            title: options.title.clone(),
        },
    )?;

    for warning in &exported.warnings {
        writeln!(stderr, "Warning: {warning}")?;
    }

    match options.output.as_deref() {
        None => {
            stdout
                .write_all(exported.cube.as_bytes())
                .context("Failed to write .cube LUT to stdout")?;
        }
        Some(path) if path.as_os_str() == "-" => {
            stdout
                .write_all(exported.cube.as_bytes())
                .context("Failed to write .cube LUT to stdout")?;
        }
        Some(path) => {
            rawmakase_model::storage::write_atomic(
                path,
                rawmakase_model::storage::Replace::Overwrite,
                |tmp| {
                    std::io::Write::write_all(tmp, exported.cube.as_bytes()).with_context(
                        || format!("Failed to write .cube LUT to {}", path.display()),
                    )?;
                    Ok(())
                },
            )
            .with_context(|| format!("Failed to save .cube LUT to {}", path.display()))?;
        }
    }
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
                    from: None,
                    status: true,
                },
                &dst,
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
                    from: Some(src.clone()),
                    status: false,
                },
                &dst,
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
                    from: None,
                    status: true,
                },
                &dst,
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
                    from: None,
                    status: false,
                },
                &dst,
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
                    from: Some(src),
                    status: false,
                },
                &dst,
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
    fn export_lut_reads_stdin_and_writes_stdout() {
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
   xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:ProcessVersion="6.7"
   crs:Contrast2012="20"
   crs:Clarity2012="15"
   crs:HasSettings="True">
   <crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Stdin Preset</rdf:li></rdf:Alt></crs:Name>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
        let options = ExportLut {
            input: PathBuf::from("-"),
            output: None,
            size: 9,
            title: None,
        };
        let mut cursor = std::io::Cursor::new(xmp.as_bytes());
        let mut out = Vec::new();
        let mut err = Vec::new();
        export_lut(&options, &mut cursor, &mut out, &mut err).unwrap();
        assert!(err.is_empty());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("TITLE \"Stdin Preset\"\n"));
        assert!(text.contains("LUT_3D_SIZE 9\n"));
        assert!(text.contains("DOMAIN_MIN 0.0 0.0 0.0\n"));
        assert!(text.contains("DOMAIN_MAX 1.0 1.0 1.0\n"));
        assert!(text.contains("Clarity2012"));
    }

    #[test]
    fn export_lut_reads_file_and_writes_file_atomically() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("look.xmp");
        let output = temp.path().join("look.cube");
        std::fs::write(
            &input,
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
   xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:ProcessVersion="6.7"
   crs:HasSettings="True"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();
        let options = ExportLut {
            input,
            output: Some(output.clone()),
            size: 5,
            title: Some("Custom Title".into()),
        };
        let mut empty = std::io::empty();
        let mut out = Vec::new();
        let mut err = Vec::new();
        export_lut(&options, &mut empty, &mut out, &mut err).unwrap();
        assert!(out.is_empty());
        assert!(err.is_empty());
        let written = std::fs::read_to_string(&output).unwrap();
        assert!(written.contains("TITLE \"Custom Title\"\n"));
        assert!(written.contains("LUT_3D_SIZE 5\n"));
    }
}
