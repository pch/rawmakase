//! Desktop release metadata for `rawmakase-app`.
//!
//! Workspace crates carry `version = "0.1.0"`, whereas XMP sidecars,
//! extension manifest compatibility checks, diagnostics reports, crash logs,
//! update checks, map User-Agents and DNG merges must report the desktop
//! application release version from the root workspace `Cargo.toml`.

fn git_output(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Only release builds ask Git for HEAD so development and test builds stay
/// cache-friendly across linked worktrees.
fn reads_git() -> bool {
    std::env::var("PROFILE").as_deref() == Ok("release")
}

fn desktop_version(workspace_root: &std::path::Path) -> String {
    let manifest = workspace_root.join("Cargo.toml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let text = std::fs::read_to_string(&manifest).expect("the workspace's root Cargo.toml");
    text.split("\n[")
        .find(|section| section.starts_with("[package]") || section.starts_with("package]"))
        .and_then(|package| {
            package.lines().find_map(|line| {
                let value = line
                    .strip_prefix("version")?
                    .trim_start()
                    .strip_prefix('=')?;
                Some(value.trim().trim_matches('"').to_owned())
            })
        })
        .expect("a version in the root Cargo.toml's [package]")
}

fn build_identity(workspace_root: &std::path::Path) {
    println!(
        "cargo:rustc-env=RAWMAKASE_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
    if !reads_git() {
        println!("cargo:rustc-env=RAWMAKASE_COMMIT=unknown (development build)");
        return;
    }
    for name in [
        Some("HEAD".to_owned()),
        git_output(&["symbolic-ref", "-q", "HEAD"]),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(path) = git_output(&["rev-parse", "--git-path", &name]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let ours = git_output(&["rev-parse", "--show-toplevel"]).is_some_and(|top| {
        let canonical = |path: &std::path::Path| std::fs::canonicalize(path).ok();
        canonical(std::path::Path::new(&top))
            .is_some_and(|top| Some(top) == canonical(workspace_root))
    });
    let commit = ours
        .then(|| git_output(&["rev-parse", "HEAD"]))
        .flatten()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or_else(|| "unknown (not built from a Git checkout)".into());
    println!("cargo:rustc-env=RAWMAKASE_COMMIT={commit}");
}

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let workspace_root = std::path::Path::new(&manifest_dir).join("../..");
    let version = desktop_version(&workspace_root);
    println!("cargo:rustc-env=RAWMAKASE_VERSION={version}");
    build_identity(&workspace_root);
}
