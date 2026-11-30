//! `rawmakase half-check` reads no imported lens profiles: nothing it prints
//! depends on them, and with Adobe's 3,024 imported, reading them took ~2 s
//! of each run.
#![cfg(unix)]
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// With a lens profile that hangs whoever reads it (a FIFO no one writes
/// to), the check of a chart DNG still finishes and prints its line.
#[test]
fn checks_without_reading_lens_profiles() {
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
    let chart = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/charts/synthetic-d65.dng");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rawmakase"))
        .arg("half-check")
        .arg(&chart)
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
            panic!("half-check still running after 120 s: it read the lens profiles");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let line = String::from_utf8(output.stdout).unwrap();
    let check: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    assert!(check.get("half").is_some(), "{line}");
}
