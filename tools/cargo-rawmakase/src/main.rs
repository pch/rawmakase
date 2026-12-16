//! `cargo rawmakase`: make, build, package and try RAWmakase extensions.
//!
//! ```text
//! cargo rawmakase new my-extension --id dev.me.my-extension
//! cargo rawmakase build
//! cargo rawmakase package
//! cargo rawmakase release
//! cargo rawmakase dev
//! ```
//!
//! Every command but `new` runs in the extension's folder, the one holding
//! `rawmakase-extension.toml` and `Cargo.toml`.
#![forbid(unsafe_code)]
mod templates;

use clap::{Parser, Subcommand, ValueEnum};
use rawmakase_extension_protocol::manifest::{self, Manifest};
use rawmakase_extensions::package;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Cargo runs `cargo-rawmakase rawmakase <command>`: the first argument is
/// the subcommand's own name.
#[derive(Parser)]
#[command(name = "cargo", bin_name = "cargo")]
enum Cargo {
    /// Make, build and package RAWmakase extensions.
    #[command(subcommand)]
    Rawmakase(Command),
}

#[derive(Subcommand)]
enum Command {
    /// Make a new extension in a new folder.
    New {
        /// The folder to make; its name is the crate's.
        path: PathBuf,
        /// What the extension contributes to start with.
        #[arg(long, value_enum, default_value_t = Template::Command)]
        template: Template,
        /// Its id, reverse-DNS (dev.you.name).
        #[arg(long)]
        id: String,
        /// The RAWmakase versions it supports.
        #[arg(long, default_value = templates::DEFAULT_RANGE)]
        rawmakase: String,
    },
    /// Build the program and/or `[[filter]]` WASM kernels, validating filter
    /// manifests and kernels.
    Build {
        /// Fail if `rawmakase` is not on PATH for WGSL validation.
        #[arg(long)]
        strict: bool,
        /// Arguments for cargo build.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run CPU WASM contract tests and (when `rawmakase` is available) GPU WGSL
    /// validation + parity tests for every `[[filter]]` in the extension.
    Test {
        /// Run CPU WASM contract tests only (skip `rawmakase extensions test-filter`).
        #[arg(long)]
        cpu_only: bool,
    },
    /// Write `target/rmext/<id>-<version>-<target>.rmext` from the built program.
    Package {
        /// The target the program was built for; this computer's by default.
        #[arg(long)]
        target: Option<String>,
        /// The built program; `target/release/<name>` by default.
        #[arg(long)]
        program: Option<PathBuf>,
        /// More files to include, at the same path in the package.
        #[arg(long)]
        include: Vec<PathBuf>,
    },
    /// Package for this computer and write a GitHub Actions workflow that
    /// packages every target and attaches them to a release.
    Release,
    /// Build, then load the extension into RAWmakase in developer mode.
    Dev {
        /// RAWmakase's data folder; the one the app uses by default.
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

/// What `new` starts from.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Template {
    /// A command the user runs from a menu or a key.
    Command,
    /// A control adapter: a device translated into editing operations.
    ControlAdapter,
    /// A pixel-processing filter (`[[filter]]`, GPU WGSL + CPU WASM, `api = 5`).
    Filter,
}

fn main() -> ExitCode {
    let Cargo::Rawmakase(command) = Cargo::parse();
    let cwd = PathBuf::from(".");
    let result = match command {
        Command::New {
            path,
            template,
            id,
            rawmakase,
        } => new(&path, template, &id, &rawmakase),
        Command::Build { strict, args } => build(&cwd, strict, &args),
        Command::Test { cpu_only } => test_filters(&cwd, cpu_only),
        Command::Package {
            target,
            program,
            include,
        } => package(&cwd, target.as_deref(), program.as_deref(), &include).map(|path| {
            println!("Wrote {}", path.display());
        }),
        Command::Release => release(&cwd),
        Command::Dev { data_dir } => dev(&cwd, data_dir),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type Result<T> = std::result::Result<T, String>;

fn new(path: &Path, template: Template, id: &str, rawmakase: &str) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| manifest::is_local_id(n))
        .ok_or("the folder's name must be lowercase letters, digits and hyphens")?;
    if path.exists() {
        return Err(format!("{} exists already", path.display()));
    }
    let kind = match template {
        Template::Command => templates::Kind::Command,
        Template::ControlAdapter => templates::Kind::ControlAdapter,
        Template::Filter => templates::Kind::Filter,
    };
    let files = templates::files(kind, name, id, rawmakase);
    // The manifest is checked before anything is written.
    let text = &files
        .iter()
        .find(|(p, _)| *p == manifest::FILE)
        .expect("templates have a manifest")
        .1;
    Manifest::parse(text).map_err(|e| format!("the manifest would be invalid: {e}"))?;
    for (file, contents) in &files {
        let target = path.join(file);
        std::fs::create_dir_all(target.parent().expect("files are in the folder"))
            .map_err(|e| e.to_string())?;
        std::fs::write(&target, contents).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    println!(
        "Made {}. Build it with `cargo rawmakase build`, try it with `cargo rawmakase dev`.",
        path.display()
    );
    Ok(())
}

fn manifest(dir: &Path) -> Result<Manifest> {
    rawmakase_extensions::read_manifest(dir).map_err(|e| e.to_string())
}

fn cargo(dir: &Path, args: &[&str]) -> Result<()> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = std::process::Command::new(cargo)
        .args(args)
        .current_dir(dir)
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("cargo {} failed", args.join(" ")))
}

fn build(dir: &Path, strict: bool, extra: &[String]) -> Result<()> {
    let m = manifest(dir)?;
    if m.program.is_some() {
        let mut args = vec!["build", "--release", "--bins"];
        args.extend(extra.iter().map(String::as_str));
        cargo(dir, &args)?;
    }
    if !m.filters.is_empty() {
        // Forward extra Cargo flags to the WASM build only for filter-only extensions;
        // on combined `[program]` + `[[filter]]` extensions, extra flags like `--target`,
        // `--bin`, or native `--features` belong to the host `[program]` build.
        let wasm_extra = if m.program.is_some() { &[][..] } else { extra };
        build_filter_wasm(dir, &m, wasm_extra)?;
        validate_filters_cpu(dir, &m)?;
        validate_filters_wgsl(dir, strict)?;
    }
    Ok(())
}

/// Returns `true` when `cargo_toml` defines a package (`[package]`) with a
/// `cdylib` library target under `[lib]` (ignoring `#` comments and virtual
/// workspace roots).
fn has_cdylib_target(cargo_toml: &str) -> bool {
    let mut has_package = false;
    let mut in_lib = false;
    let mut has_cdylib = false;
    for raw_line in cargo_toml.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') && line.ends_with(']') {
            has_package |= line == "[package]";
            in_lib = line == "[lib]";
            continue;
        }
        if in_lib && (line.contains("\"cdylib\"") || line.contains("'cdylib'")) {
            has_cdylib = true;
        }
    }
    has_package && has_cdylib
}

/// Extracts quoted member paths from `[workspace] members = [...]` in `Cargo.toml`.
fn parse_workspace_members(cargo_toml: &str) -> Vec<String> {
    let mut in_workspace = false;
    let mut collecting = false;
    let mut buf = String::new();
    for raw_line in cargo_toml.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') && line.ends_with(']') {
            if collecting && buf.contains('[') {
                break;
            }
            if !collecting {
                in_workspace = line == "[workspace]";
                continue;
            }
        }
        if !in_workspace {
            continue;
        }
        if !collecting {
            if let Some(rest) = line.strip_prefix("members")
                && let Some(after_eq) = rest.trim_start().strip_prefix('=')
            {
                collecting = true;
                buf.push_str(after_eq);
                if after_eq.contains(']') {
                    break;
                }
            }
        } else {
            buf.push_str(line);
            if line.contains(']') {
                break;
            }
        }
    }
    let Some(open) = buf.find('[') else {
        return Vec::new();
    };
    let mut chars = buf[open + 1..].chars();
    let mut out = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            ']' => break,
            '"' | '\'' => {
                let quote = c;
                let mut s = String::new();
                for ch in chars.by_ref() {
                    if ch == quote {
                        break;
                    }
                    s.push(ch);
                }
                if !s.is_empty() {
                    out.push(s);
                }
            }
            _ => {}
        }
    }
    out
}

/// Matches a single path segment against a Cargo workspace glob pattern (`*` and `?`).
fn glob_match_segment(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Expands a Cargo workspace member path (which may contain `*` / `?` globs in any
/// path segment, such as `filters/skin-*` or `crates/*/filter`) into matching directories.
fn expand_member_glob(base: &Path, segments: &[&str], out: &mut Vec<PathBuf>) {
    let Some((&seg, rest)) = segments.split_first() else {
        if base.is_dir() {
            out.push(base.to_path_buf());
        }
        return;
    };
    if seg.contains('*') || seg.contains('?') {
        if let Ok(entries) = std::fs::read_dir(base) {
            let mut subdirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|name| glob_match_segment(seg, name))
                })
                .collect();
            subdirs.sort();
            for sub in subdirs {
                expand_member_glob(&sub, rest, out);
            }
        }
    } else {
        expand_member_glob(&base.join(seg), rest, out);
    }
}

/// Discovers Cargo crate directories under `dir` that declare a `cdylib` library target
/// (either the root `Cargo.toml` or workspace member directories, including glob patterns).
fn find_cdylib_crates(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut crates = Vec::new();
    let root_toml = dir.join("Cargo.toml");
    if root_toml.is_file() {
        let text = std::fs::read_to_string(&root_toml).map_err(|e| e.to_string())?;
        if has_cdylib_target(&text) {
            crates.push(dir.to_path_buf());
        }
        // Check workspace members (e.g. `filter/`, `filters/*`, `filters/skin-*`) when root is a workspace.
        let mut candidate_dirs = Vec::new();
        for member in parse_workspace_members(&text) {
            let segments: Vec<&str> = member
                .split(['/', '\\'])
                .filter(|s| !s.is_empty() && *s != ".")
                .collect();
            expand_member_glob(dir, &segments, &mut candidate_dirs);
        }
        for member_dir in candidate_dirs {
            let member_toml = member_dir.join("Cargo.toml");
            if member_dir != dir && member_toml.is_file() {
                let mtext = std::fs::read_to_string(&member_toml).map_err(|e| e.to_string())?;
                if has_cdylib_target(&mtext) && !crates.contains(&member_dir) {
                    crates.push(member_dir);
                }
            }
        }
    }
    Ok(crates)
}

fn build_filter_wasm(dir: &Path, m: &Manifest, extra: &[String]) -> Result<()> {
    let cdylib_crates = find_cdylib_crates(dir)?;
    if cdylib_crates.is_empty() {
        return Ok(());
    }
    let cargo_bin = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut emitted_wasms: Vec<PathBuf> = Vec::new();
    for crate_dir in &cdylib_crates {
        let mut cmd = std::process::Command::new(&cargo_bin);
        cmd.args([
            "build",
            "--lib",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--message-format=json-render-diagnostics",
        ])
        .args(extra)
        .current_dir(crate_dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit());
        if std::env::var_os("RUSTFLAGS").is_none() {
            cmd.env("RUSTFLAGS", "-C target-feature=+simd128");
        }
        let output = cmd.output().map_err(|e| format!("cargo: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "cargo build --lib --release --target wasm32-unknown-unknown failed in {}",
                crate_dir.display()
            ));
        }
        let mut built: Option<PathBuf> = None;
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if !line.contains("\"compiler-artifact\"") {
                continue;
            }
            for path in extract_json_string_array(line, "\"filenames\"") {
                if path.ends_with(".wasm") {
                    built = Some(PathBuf::from(path));
                }
            }
        }
        let built = built.ok_or_else(|| {
            format!(
                "cargo build did not emit a .wasm cdylib artifact in {}",
                crate_dir.display()
            )
        })?;
        emitted_wasms.push(built);
    }

    let unique_dests: std::collections::BTreeSet<&str> =
        m.filters.iter().map(|f| f.cpu.as_str()).collect();
    if unique_dests.len() == 1 && emitted_wasms.len() == 1 {
        let dest = dir.join(&m.filters[0].cpu);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&emitted_wasms[0], &dest).map_err(|e| {
            format!(
                "copying {} to {}: {e}",
                emitted_wasms[0].display(),
                dest.display()
            )
        })?;
    } else {
        // Match each emitted `.wasm` by file stem against each filter's `cpu` stem or
        // snake_case filter id (supporting multi-filter workspace extensions). Refuse
        // unmatched filters instead of silently leaving a stale `.wasm` on disk.
        for filter in &m.filters {
            let dest = dir.join(&filter.cpu);
            let dest_stem = dest
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .replace('-', "_");
            let id_stem = filter.id.replace('-', "_");
            let matches: Vec<&PathBuf> = emitted_wasms
                .iter()
                .filter(|p| {
                    let s = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .replace('-', "_");
                    s == dest_stem || s == id_stem
                })
                .collect();
            let src = match matches.as_slice() {
                [only] => *only,
                [] => {
                    let emitted: Vec<String> = emitted_wasms
                        .iter()
                        .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(String::from))
                        .collect();
                    return Err(format!(
                        "filter '{}' (cpu = '{}') did not match any built .wasm artifact (expected stem '{}' or '{}', built: {:?})",
                        filter.id, filter.cpu, dest_stem, id_stem, emitted
                    ));
                }
                many => {
                    let names: Vec<String> = many.iter().map(|p| p.display().to_string()).collect();
                    return Err(format!(
                        "filter '{}' (cpu = '{}') matched multiple built .wasm artifacts ({}); give each filter a unique artifact stem",
                        filter.id,
                        filter.cpu,
                        names.join(", ")
                    ));
                }
            };
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::copy(src, &dest)
                .map_err(|e| format!("copying {} to {}: {e}", src.display(), dest.display()))?;
        }
    }
    Ok(())
}

/// Extracts string entries from a flat JSON string array field (e.g. Cargo's `"filenames":[...]`),
/// unescaping JSON string escapes so Windows backslashes and spaces are preserved.
fn extract_json_string_array(json_line: &str, key: &str) -> Vec<String> {
    let Some(pos) = json_line.find(key) else {
        return Vec::new();
    };
    let rest = &json_line[pos + key.len()..];
    let Some(open) = rest.find('[') else {
        return Vec::new();
    };
    let mut chars = rest[open + 1..].chars();
    let mut out = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            ']' => break,
            '"' => {
                let mut s = String::new();
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('"') => s.push('"'),
                            Some('\\') => s.push('\\'),
                            Some('/') => s.push('/'),
                            Some('n') => s.push('\n'),
                            Some('r') => s.push('\r'),
                            Some('t') => s.push('\t'),
                            Some(other) => s.push(other),
                            None => break,
                        },
                        other => s.push(other),
                    }
                }
                out.push(s);
            }
            _ => {}
        }
    }
    out
}

fn validate_filters_cpu(dir: &Path, m: &Manifest) -> Result<()> {
    for f in &m.filters {
        let wgsl_path = dir.join(&f.gpu);
        let wasm_path = dir.join(&f.cpu);
        let wgsl_bytes =
            std::fs::read(&wgsl_path).map_err(|e| format!("{}: {e}", wgsl_path.display()))?;
        let wasm_bytes =
            std::fs::read(&wasm_path).map_err(|e| format!("{}: {e}", wasm_path.display()))?;
        rawmakase_filter_kernel::WasmFilterKernel::compile(&wasm_bytes)
            .map_err(|e| format!("filter '{}' WASM validation failed: {e:#}", f.id))?;
        let digest = rawmakase_filter_kernel::compute_content_digest(
            &m.extension.id,
            f,
            &wasm_bytes,
            &wgsl_bytes,
        );
        let _ = rawmakase_filter_kernel::pack_params(f, &std::collections::BTreeMap::new())
            .map_err(|e| format!("filter '{}' default params failed: {e:#}", f.id))?;
        println!(
            "ok  wasm     {}/{} ({} bytes, digest {:02x}{:02x}{:02x}{:02x}…)",
            m.extension.id,
            f.id,
            wasm_bytes.len(),
            digest[0],
            digest[1],
            digest[2],
            digest[3]
        );
    }
    Ok(())
}

fn validate_filters_wgsl(dir: &Path, strict: bool) -> Result<()> {
    let rawmakase_bin = std::env::var_os("RAWMAKASE_BIN").unwrap_or_else(|| "rawmakase".into());
    match std::process::Command::new(&rawmakase_bin)
        .args(["extensions", "test-filter", "--validate-only"])
        .arg(dir)
        .status()
    {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!(
            "`rawmakase extensions test-filter --validate-only` exited with {status}"
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if strict {
                Err(
                    "`rawmakase` was not found on PATH (required by --strict for WGSL validation)"
                        .into(),
                )
            } else {
                eprintln!(
                    "warning: `rawmakase` not found on PATH; skipping WGSL AST validation \
                     (install RAWmakase or set RAWMAKASE_BIN, or pass --strict to fail)"
                );
                Ok(())
            }
        }
        Err(e) => Err(format!("running rawmakase extensions test-filter: {e}")),
    }
}

fn test_filters(dir: &Path, cpu_only: bool) -> Result<()> {
    use std::sync::{Arc, atomic::AtomicBool};
    let m = manifest(dir)?;
    if m.program.is_some() && dir.join("Cargo.toml").is_file() {
        let cargo_bin = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let status = std::process::Command::new(&cargo_bin)
            .arg("test")
            .current_dir(dir)
            .status()
            .map_err(|e| format!("running cargo test: {e}"))?;
        if !status.success() {
            return Err(format!("cargo test exited with {status}"));
        }
    }
    if m.filters.is_empty() {
        if m.program.is_some() {
            return Ok(());
        }
        return Err("manifest declares no [program] or [[filter]] entries".into());
    }
    for f in &m.filters {
        let wasm_bytes = std::fs::read(dir.join(&f.cpu)).map_err(|e| format!("{}: {e}", f.cpu))?;
        let kernel = rawmakase_filter_kernel::WasmFilterKernel::compile(&wasm_bytes)
            .map_err(|e| format!("filter '{}': {e:#}", f.id))?;
        let packed = rawmakase_filter_kernel::pack_params(f, &std::collections::BTreeMap::new())
            .map_err(|e| format!("filter '{}': {e:#}", f.id))?;
        let (w, h) = (67usize, 43usize);
        let mut src = vec![0.0f32; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                src[i] = 0.1 + 0.6 * (x as f32 / w as f32);
                src[i + 1] = 0.15 + 0.5 * (y as f32 / h as f32);
                src[i + 2] = 0.2 + 0.4 * (1.0 - x as f32 / w as f32);
                src[i + 3] = 1.0;
            }
        }
        let mask = vec![0.5f32; w * h];
        let mask_opt = if f.scope == manifest::FilterScope::Global {
            None
        } else {
            Some(mask.as_slice())
        };
        let passes: Vec<rawmakase_filter_kernel::KernelPass> = f
            .effective_passes()
            .into_iter()
            .map(|p| {
                let buf_idx = |name: &str| -> usize {
                    if name == "src" {
                        0
                    } else if name == "dst" {
                        usize::MAX
                    } else {
                        f.buffers
                            .iter()
                            .position(|b| b == name)
                            .map_or(0, |idx| idx + 1)
                    }
                };
                rawmakase_filter_kernel::KernelPass {
                    kind: p.kind,
                    reach: p.reach,
                    scale_div: p.scale_div,
                    inputs: p.inputs.iter().map(|s| buf_idx(s)).collect(),
                    output: buf_idx(&p.output),
                }
            })
            .collect();
        let make_args = || rawmakase_filter_kernel::TiledApplyArgs {
            passes: &passes,
            num_buffers: f.buffers.len(),
            params_bytes: &packed.bytes,
            src: &src,
            mask: mask_opt,
            width: w,
            height: h,
            origin: [0, 0],
            full_size: [w as u32, h as u32],
            photo_size: [w as u32, h as u32],
            render_scale: 1.0,
            seed: 42,
            is_hdr: false,
            mask_amount: 1.0,
            mask_blend: f.effective_mask_blend(),
            filter_index: 0,
            tile_size: rawmakase_filter_kernel::DEFAULT_TILE_SIZE,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let out_a = kernel
            .apply_tiled(make_args())
            .map_err(|e| format!("filter '{}' CPU run A failed: {e:?}", f.id))?;
        let out_b = kernel
            .apply_tiled(make_args())
            .map_err(|e| format!("filter '{}' CPU run B failed: {e:?}", f.id))?;
        if out_a != out_b {
            return Err(format!("filter '{}' is not deterministic on CPU", f.id));
        }
        println!(
            "ok  cpu-wasm {}/{} (deterministic, finite)",
            m.extension.id, f.id
        );
    }
    if !cpu_only {
        let rawmakase_bin = std::env::var_os("RAWMAKASE_BIN").unwrap_or_else(|| "rawmakase".into());
        let status = std::process::Command::new(&rawmakase_bin)
            .args(["extensions", "test-filter"])
            .arg(dir)
            .status()
            .map_err(|e| {
                format!(
                    "running `rawmakase extensions test-filter` failed ({e}); \
                     install RAWmakase, set RAWMAKASE_BIN, or pass --cpu-only"
                )
            })?;
        if !status.success() {
            return Err(format!(
                "`rawmakase extensions test-filter` exited with {status}"
            ));
        }
    }
    Ok(())
}

/// The program's file name for `target`: the manifest path's last part, with
/// `.exe` for Windows.
fn program_name(program: &manifest::Program, target: &str) -> String {
    let name = program.path.rsplit('/').next().unwrap_or(&program.path);
    if target.starts_with("windows-") && !name.contains('.') {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn package(
    dir: &Path,
    target: Option<&str>,
    program: Option<&Path>,
    include: &[PathBuf],
) -> Result<PathBuf> {
    let manifest = manifest(dir)?;
    // An icon the app can't draw would show as failed once installed.
    rawmakase_extensions::check_icons(&manifest, dir).map_err(|e| e.to_string())?;
    let manifest_bytes = std::fs::read(dir.join(manifest::FILE)).map_err(|e| e.to_string())?;
    let mut files = vec![(manifest::FILE.to_string(), manifest_bytes)];
    let target = match (&manifest.program, target) {
        (None, _) => rawmakase_extensions::ANY_TARGET.to_string(),
        (Some(_), Some(target)) => target.to_string(),
        (Some(_), None) => rawmakase_extensions::current_target(),
    };
    let mut program_in_package = None;
    if let Some(declared) = &manifest.program {
        let built = match program {
            Some(path) => path.to_path_buf(),
            None => dir
                .join("target/release")
                .join(program_name(declared, &target)),
        };
        let bytes = std::fs::read(&built).map_err(|e| {
            format!(
                "{}: {e}; build it first, or name it with --program",
                built.display()
            )
        })?;
        let path = package::program_path(declared, &target);
        program_in_package = Some(path.clone());
        files.push((path, bytes));
    }
    let mut extra: Vec<String> = manifest.extension.icon.iter().cloned().collect();
    extra.extend(manifest.retouch_generators.iter().map(|g| g.icon.clone()));
    for f in &manifest.filters {
        extra.push(f.gpu.clone());
        extra.push(f.cpu.clone());
    }
    if !manifest.filters.is_empty() {
        validate_filters_cpu(dir, &manifest)?;
    }
    for path in include {
        let name = path
            .to_str()
            .map(|p| p.replace('\\', "/"))
            .filter(|p| manifest::is_package_path(p))
            .ok_or_else(|| {
                format!(
                    "{} is not a relative path inside the extension",
                    path.display()
                )
            })?;
        extra.push(name);
    }
    for name in extra {
        if files.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let bytes = std::fs::read(dir.join(&name)).map_err(|e| format!("{name}: {e}"))?;
        files.push((name, bytes));
    }
    let out = dir.join("target/rmext");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let path = out.join(package::file_name(&manifest, &target));
    package::write(&path, &files, program_in_package.as_deref()).map_err(|e| e.to_string())?;
    // What the host will check, checked now. Unpacking checks the program by
    // the name the package's target gives it, so a package for another
    // platform is checked in full too.
    let inspected = package::inspect(&path).map_err(|e| e.to_string())?;
    let check = out.join(format!(".check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&check);
    std::fs::create_dir_all(&check).map_err(|e| e.to_string())?;
    let unpacked = package::unpack(&path, &check);
    let _ = std::fs::remove_dir_all(&check);
    match unpacked {
        Ok(_) if inspected.target == target => Ok(path),
        Ok(_) => Err("the package's name doesn't state its target".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn release(dir: &Path) -> Result<()> {
    build(dir, false, &[])?;
    let path = package(dir, None, None, &[])?;
    println!("Wrote {}", path.display());
    let workflow = dir.join(".github/workflows/rawmakase-release.yml");
    if workflow.exists() {
        println!("{} exists; left as it is", workflow.display());
    } else {
        std::fs::create_dir_all(workflow.parent().expect("a folder")).map_err(|e| e.to_string())?;
        std::fs::write(&workflow, templates::RELEASE_WORKFLOW).map_err(|e| e.to_string())?;
        println!(
            "Wrote {}: push a tag v<version> and it attaches every target's package to the release",
            workflow.display()
        );
    }
    Ok(())
}

fn dev(dir: &Path, data_dir: Option<PathBuf>) -> Result<()> {
    let manifest = manifest(dir)?;
    // A debug build, laid out as the package would unpack, in target/.
    let staged = dir.join("target/rawmakase-dev");
    let _ = std::fs::remove_dir_all(&staged);
    std::fs::create_dir_all(&staged).map_err(|e| e.to_string())?;
    std::fs::copy(dir.join(manifest::FILE), staged.join(manifest::FILE))
        .map_err(|e| e.to_string())?;
    if let Some(program) = &manifest.program {
        cargo(dir, &["build", "--bins"])?;
        let target = rawmakase_extensions::current_target();
        let built = dir
            .join("target/debug")
            .join(program_name(program, &target));
        let into = rawmakase_extensions::program_file(&staged, program);
        std::fs::create_dir_all(into.parent().expect("a folder")).map_err(|e| e.to_string())?;
        std::fs::copy(&built, &into).map_err(|e| format!("{}: {e}", built.display()))?;
    }
    if !manifest.filters.is_empty() {
        build_filter_wasm(dir, &manifest, &[])?;
        validate_filters_cpu(dir, &manifest)?;
        for f in &manifest.filters {
            for rel in [&f.gpu, &f.cpu] {
                let src = dir.join(rel);
                let dst = staged.join(rel);
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::copy(&src, &dst).map_err(|e| format!("{}: {e}", src.display()))?;
            }
        }
    }
    let data_dir = data_dir.unwrap_or_else(rawmakase_protocol::paths::data_dir);
    let store = rawmakase_extensions::store::Store::new(&data_dir);
    store.add_developer(&staged).map_err(|e| e.to_string())?;
    println!(
        "Loaded {} from {} into {}; RAWmakase picks it up in developer mode",
        manifest.extension.id,
        staged.display(),
        data_dir.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_templates_make_valid_extensions() {
        for kind in [
            templates::Kind::Command,
            templates::Kind::ControlAdapter,
            templates::Kind::Filter,
        ] {
            let files =
                templates::files(kind, "my-tool", "dev.me.my-tool", templates::DEFAULT_RANGE);
            let text = &files.iter().find(|(p, _)| *p == manifest::FILE).unwrap().1;
            let manifest = Manifest::parse(text).unwrap();
            assert_eq!(manifest.extension.id, "dev.me.my-tool");
            assert_eq!(
                manifest.control_adapters.len(),
                usize::from(kind == templates::Kind::ControlAdapter)
            );
            assert_eq!(
                manifest.commands.len(),
                usize::from(kind == templates::Kind::Command)
            );
            assert_eq!(
                manifest.filters.len(),
                usize::from(kind == templates::Kind::Filter)
            );
            assert!(files.iter().any(|(p, _)| *p == "Cargo.toml"));
            if kind == templates::Kind::Filter {
                assert!(manifest.program.is_none());
                assert!(files.iter().any(|(p, _)| *p == "src/lib.rs"));
                assert!(files.iter().any(|(p, _)| *p == "filters/my-tool.wgsl"));
            } else {
                assert!(files.iter().any(|(p, _)| *p == "src/main.rs"));
            }
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(
            new(
                &dir.path().join("Bad_Name"),
                Template::Command,
                "dev.me.x",
                ">=0.4"
            )
            .is_err()
        );
        assert!(new(&dir.path().join("ok"), Template::Command, "nodots", ">=0.4").is_err());
        assert!(!dir.path().join("ok").exists());
        new(
            &dir.path().join("ok"),
            Template::Command,
            "dev.me.ok",
            ">=0.4",
        )
        .unwrap();
        assert!(dir.path().join("ok").join(manifest::FILE).is_file());
    }

    #[test]
    fn a_package_holds_what_the_host_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("tool");
        new(&ext, Template::Command, "dev.me.tool", ">=0.1").unwrap();
        let target = rawmakase_extensions::current_target();
        let built = dir.path().join("built");
        std::fs::write(&built, b"a program").unwrap();
        std::fs::write(ext.join("notes.txt"), b"notes").unwrap();
        let path = package(&ext, None, Some(&built), &[PathBuf::from("notes.txt")]).unwrap();
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            format!("dev.me.tool-0.1.0-{target}.rmext")
        );
        let store = rawmakase_extensions::store::Store::new(dir.path().join("data"));
        let source = rawmakase_extensions::state::Source::File { path: path.clone() };
        let installed = store
            .install(&path, &source, &semver::Version::new(0, 4, 0))
            .unwrap();
        assert_eq!(
            std::fs::read(installed.dir.join("notes.txt")).unwrap(),
            b"notes"
        );
        // A package for another platform names its program as that platform
        // does.
        let windows = package(&ext, Some("windows-x86_64"), Some(&built), &[]).unwrap();
        assert!(windows.ends_with("dev.me.tool-0.1.0-windows-x86_64.rmext"));
        assert!(package(&ext, None, Some(&dir.path().join("missing")), &[]).is_err());
        assert!(package(&ext, None, Some(&built), &[PathBuf::from("../escape")]).is_err());
    }

    /// A retouch generator's icon goes in the package, and only one the app
    /// can draw: a broken one would show as failed once installed.
    #[test]
    fn a_package_holds_its_generators_icon_once_it_is_drawable() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("tool");
        new(&ext, Template::Command, "dev.me.tool", ">=0.1").unwrap();
        let text = std::fs::read_to_string(ext.join(manifest::FILE)).unwrap();
        let text = text
            .replace("api = 1", "api = 3")
            .replace("api = 2", "api = 3")
            + "\n[[retouch-generator]]\nid = \"fill\"\nname = \"Fill\"\nicon = \"icons/fill.svg\"\n";
        std::fs::write(ext.join(manifest::FILE), text).unwrap();
        let built = dir.path().join("built");
        std::fs::write(&built, b"a program").unwrap();
        std::fs::create_dir(ext.join("icons")).unwrap();
        std::fs::write(ext.join("icons/fill.svg"), "<svg").unwrap();
        let error = package(&ext, None, Some(&built), &[]).unwrap_err();
        assert!(error.contains("can't be drawn"), "{error}");
        std::fs::write(
            ext.join("icons/fill.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M4 4h16\" stroke=\"#ffffff\"/></svg>",
        )
        .unwrap();
        let path = package(&ext, None, Some(&built), &[]).unwrap();
        let store = rawmakase_extensions::store::Store::new(dir.path().join("data"));
        let source = rawmakase_extensions::state::Source::File { path: path.clone() };
        let installed = store
            .install(&path, &source, &semver::Version::new(0, 4, 0))
            .unwrap();
        assert!(installed.dir.join("icons/fill.svg").is_file());
    }

    #[test]
    fn workspace_cdylib_discovery_handles_comments_next_line_arrays_and_globs() {
        let dir = tempfile::tempdir().unwrap();
        // Virtual workspace mentioning "cdylib" in a comment, with `members =` on one line
        // and the array starting on the next line, plus a `filters/*` glob.
        let root_toml = r#"# Note: child filter crates build as cdylib
[workspace]
members =
["program", "filters/*"]
"#;
        std::fs::write(dir.path().join("Cargo.toml"), root_toml).unwrap();
        assert!(!has_cdylib_target(root_toml));
        assert_eq!(
            parse_workspace_members(root_toml),
            vec!["program".to_string(), "filters/*".to_string()]
        );

        let prog = dir.path().join("program");
        std::fs::create_dir_all(&prog).unwrap();
        std::fs::write(
            prog.join("Cargo.toml"),
            "[package]\nname = \"prog\"\nversion = \"0.1.0\"\n# not a cdylib\n",
        )
        .unwrap();

        let filt = dir.path().join("filters/skin");
        std::fs::create_dir_all(&filt).unwrap();
        std::fs::write(
            filt.join("Cargo.toml"),
            "[package]\nname = \"skin\"\nversion = \"0.1.0\"\n[lib]\ncrate-type = [\"cdylib\"]\n",
        )
        .unwrap();

        let found = find_cdylib_crates(dir.path()).unwrap();
        assert_eq!(found, vec![filt]);
    }

    #[test]
    fn workspace_cdylib_discovery_expands_prefix_globs_and_filter_template_avoids_duplicate_apply_pass()
     {
        let dir = tempfile::tempdir().unwrap();
        let root_toml = r#"[workspace]
members = ["filters/skin-*"]
"#;
        std::fs::write(dir.path().join("Cargo.toml"), root_toml).unwrap();
        let skin_smooth = dir.path().join("filters/skin-smooth");
        let grain = dir.path().join("filters/grain");
        std::fs::create_dir_all(&skin_smooth).unwrap();
        std::fs::create_dir_all(&grain).unwrap();
        let cdylib_toml =
            "[package]\nname = \"filt\"\nversion = \"0.1.0\"\n[lib]\ncrate-type = [\"cdylib\"]\n";
        std::fs::write(skin_smooth.join("Cargo.toml"), cdylib_toml).unwrap();
        std::fs::write(grain.join("Cargo.toml"), cdylib_toml).unwrap();
        assert_eq!(find_cdylib_crates(dir.path()).unwrap(), vec![skin_smooth]);

        // Filter template must not define `fn apply_pass` alongside `export_filter!`,
        // which emits `pub extern "C" fn apply_pass` in the same module.
        let ext = dir.path().join("sample-filter");
        new(&ext, Template::Filter, "dev.me.sample-filter", ">=0.1").unwrap();
        let lib_rs = std::fs::read_to_string(ext.join("src/lib.rs")).unwrap();
        assert!(
            !lib_rs.contains("fn apply_pass("),
            "template must not collide with export_filter!'s apply_pass export"
        );
        assert!(lib_rs.contains("export_filter!(Params, run_pass)"));
    }
}
