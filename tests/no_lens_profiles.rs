//! `rawmakase half-check` and `benchmark` read no imported lens profiles:
//! nothing they print depends on them (benchmark's edit leaves profile
//! corrections off), and with Adobe's 3,024 imported, reading them took ~2 s
//! of each run.
#![cfg(unix)]
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `rawmakase args…` with a lens profile that hangs whoever reads it (a
/// FIFO no one writes to) in its data folder: its output, or a panic when it
/// is still running after 120 s.
fn without_reading_lens_profiles(args: &[&std::ffi::OsStr]) -> String {
    let home = tempfile::tempdir().unwrap();
    let profiles = home.path().join("data/lens-profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(profiles.join("Hangs.lcp"))
            .status()
            .unwrap()
            .success()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_rawmakase"))
        .args(args)
        .env("RAWMAKASE_DATA_DIR", home.path().join("data"))
        .env("RAWMAKASE_CACHE_DIR", home.path().join("cache"))
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("XDG_CACHE_HOME", home.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(120) {
            child.kill().unwrap();
            panic!("{args:?} still running after 120 s: it read the lens profiles");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn chart() -> std::path::PathBuf {
    std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/charts/synthetic-d65.dng")
}

#[test]
fn half_check_reads_no_lens_profiles() {
    let line = without_reading_lens_profiles(&["half-check".as_ref(), chart().as_ref()]);
    let check: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    assert!(check.get("half").is_some(), "{line}");
}

#[test]
fn benchmark_reads_no_lens_profiles() {
    let out = without_reading_lens_profiles(&[
        "benchmark".as_ref(),
        chart().as_ref(),
        "--iterations".as_ref(),
        "1".as_ref(),
    ]);
    assert!(!out.is_empty());
}
