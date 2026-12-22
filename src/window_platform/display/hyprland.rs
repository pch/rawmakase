//! Hyprland's per-monitor SDR luminance settings, read from its IPC socket.
//!
//! Hyprland's `wp_color_manager_v1` output descriptions report the display's PQ
//! reference white (203 cd/m²) rather than the monitor's configured
//! `sdr_max_luminance` and `sdr_min_luminance`, which is where Hyprland places
//! ordinary sRGB windows on an HDR output. Reading them over the session's IPC
//! socket keeps a linear extended-sRGB window aligned with neighboring sRGB
//! windows and measures HDR headroom from the real SDR white.

use std::ffi::OsStr;
use std::io::{ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Bound each local IPC roundtrip so a stalled compositor never blocks a frame.
const IPC_TIMEOUT: Duration = Duration::from_millis(100);

/// Cap the IPC response buffer so malformed or runaway output cannot grow unboundedly.
const MAX_RESPONSE_BYTES: usize = 512 * 1024;

/// What Hyprland reports for one monitor's SDR-on-HDR mapping (`j/monitors`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MonitorSdr {
    pub(crate) id: i64,
    pub(crate) name: String,
    /// True when the monitor's color-management preset is HDR (`hdr` or `hdredid`),
    /// where Hyprland applies `sdrMinLuminance` and `sdrMaxLuminance` to sRGB windows.
    pub(crate) hdr_preset: bool,
    /// Configured `sdr_min_luminance` in cd/m², when finite and non-negative.
    pub(crate) sdr_min_nits: Option<f32>,
    /// Configured `sdr_max_luminance` in cd/m², when finite and positive.
    pub(crate) sdr_max_nits: Option<f32>,
    pub(crate) focused: bool,
}

/// The Hyprland monitor resolved for RAWmakase's window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WindowMonitor {
    pub(crate) monitor: Option<MonitorSdr>,
    /// True when `j/clients` directly matched this process's window on a monitor
    /// whose HDR state agrees with Wayland's surface description.
    pub(crate) pid_matched: bool,
}

/// Whether this process is running inside a Hyprland session.
pub(crate) fn active() -> bool {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some_and(|s| !s.is_empty())
}

/// All monitors Hyprland currently reports, or `None` if IPC is unavailable.
pub(crate) fn monitors() -> Option<Vec<MonitorSdr>> {
    let json = query("j/monitors")?;
    parse_monitors(&json)
}

/// Whether the running Hyprland scales `EXT_LINEAR` surfaces by `DST_REF / SRC_REF`
/// (introduced on Hyprland `main` after 0.57.2, targeting 0.58+). Returns `None`
/// when IPC or version parsing fails so callers can retry rather than latching `false`.
pub(crate) fn scales_ext_linear_ref() -> Option<bool> {
    let json = query("j/version")?;
    parse_scales_ext_linear_ref(&json)
}

/// Resolves the Hyprland monitor currently showing `pid`'s window.
///
/// Returns `None` on IPC or JSON parse failure (including `j/clients`), so the
/// caller preserves its last known calibration rather than replacing it with a
/// fallback monitor. Fallback selection is used only when `j/clients` succeeds
/// with a valid array that does not contain `pid`.
pub(crate) fn window_monitor(pid: u32, want_hdr: bool) -> Option<WindowMonitor> {
    let monitors = monitors()?;
    let clients_json = query("j/clients")?;
    let client_id = parse_client_monitor_id(&clients_json, pid)?;
    Some(select_window_monitor(&monitors, client_id, want_hdr))
}

fn socket_path() -> Option<PathBuf> {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE");
    socket_path_from(runtime_dir.as_deref(), signature.as_deref())
}

fn valid_signature(sig: &str) -> bool {
    !sig.is_empty()
        && sig != "."
        && sig != ".."
        && !sig.contains('/')
        && !sig.contains('\\')
        && !sig.contains('\0')
}

fn socket_path_from(runtime_dir: Option<&OsStr>, signature: Option<&OsStr>) -> Option<PathBuf> {
    let runtime_dir = runtime_dir.filter(|s| !s.is_empty())?;
    let runtime_path = Path::new(runtime_dir);
    if !runtime_path.is_absolute() {
        return None;
    }
    let sig = signature?.to_str()?;
    if !valid_signature(sig) {
        return None;
    }
    Some(runtime_path.join("hypr").join(sig).join(".socket.sock"))
}

fn query(command: &str) -> Option<String> {
    let path = socket_path()?;
    query_at(&path, command)
}

fn query_at(path: &Path, command: &str) -> Option<String> {
    let mut stream = UnixStream::connect(path).ok()?;
    let deadline = Instant::now() + IPC_TIMEOUT;
    let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
    stream.write_all(command.as_bytes()).ok()?;
    let _ = stream.shutdown(Shutdown::Write);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        if remaining.is_zero() {
            return None;
        }
        stream.set_read_timeout(Some(remaining)).ok()?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len().saturating_add(n) > MAX_RESPONSE_BYTES {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    String::from_utf8(buf).ok()
}

pub(crate) fn parse_monitors(json: &str) -> Option<Vec<MonitorSdr>> {
    let items = serde_json::from_str::<serde_json::Value>(json)
        .ok()?
        .as_array()?
        .clone();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = item.get("id").and_then(serde_json::Value::as_i64) else {
            continue;
        };
        let Some(name) = item.get("name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let preset = item
            .get("colorManagementPreset")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let hdr_preset = matches!(preset, "hdr" | "hdredid");
        let sdr_min_nits = item
            .get("sdrMinLuminance")
            .and_then(serde_json::Value::as_f64)
            .map(|v| v as f32)
            .filter(|v| v.is_finite() && *v >= 0.);
        let sdr_max_nits = item
            .get("sdrMaxLuminance")
            .and_then(serde_json::Value::as_f64)
            .map(|v| v as f32)
            .filter(|v| v.is_finite() && *v > 0.);
        let focused = item
            .get("focused")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        out.push(MonitorSdr {
            id,
            name: name.to_string(),
            hdr_preset,
            sdr_min_nits,
            sdr_max_nits,
            focused,
        });
    }
    Some(out)
}

/// Parses `j/clients` for `pid`'s monitor id.
///
/// Returns `None` when `json` is not a valid JSON array, `Some(None)` when it
/// is a valid array with no matching mapped window, and `Some(Some(id))` on a
/// match.
pub(crate) fn parse_client_monitor_id(json: &str, pid: u32) -> Option<Option<i64>> {
    let items = serde_json::from_str::<serde_json::Value>(json)
        .ok()?
        .as_array()?
        .clone();
    let target_pid = u64::from(pid);
    // Prefer the most recently focused visible mapped window for this PID.
    let mut best: Option<(bool, i64, i64)> = None;
    for item in items {
        if item.get("pid").and_then(serde_json::Value::as_u64) != Some(target_pid) {
            continue;
        }
        if !item
            .get("mapped")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
        {
            continue;
        }
        let Some(monitor) = item
            .get("monitor")
            .and_then(serde_json::Value::as_i64)
            .filter(|&id| id >= 0)
        else {
            continue;
        };
        let visible = item
            .get("visible")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let focus_rank = item
            .get("focusHistoryID")
            .and_then(serde_json::Value::as_i64)
            .filter(|&r| r >= 0)
            .unwrap_or(i64::MAX);
        let candidate = (!visible, focus_rank, monitor);
        if best.is_none_or(|b| (candidate.0, candidate.1) < (b.0, b.1)) {
            best = Some(candidate);
        }
    }
    Some(best.map(|(_, _, monitor)| monitor))
}

pub(crate) fn select_window_monitor(
    monitors: &[MonitorSdr],
    client_monitor_id: Option<i64>,
    want_hdr: bool,
) -> WindowMonitor {
    if let Some(id) = client_monitor_id
        && let Some(monitor) = monitors.iter().find(|m| m.id == id)
        && monitor.hdr_preset == want_hdr
    {
        return WindowMonitor {
            monitor: Some(monitor.clone()),
            pid_matched: true,
        };
    }
    if !want_hdr {
        return WindowMonitor {
            monitor: None,
            pid_matched: false,
        };
    }
    // Before `j/clients` maps the window (or briefly during a cross-monitor drag),
    // prefer the focused HDR monitor, else the sole HDR monitor.
    if let Some(focused) = monitors.iter().find(|m| m.focused && m.hdr_preset) {
        return WindowMonitor {
            monitor: Some(focused.clone()),
            pid_matched: false,
        };
    }
    let mut hdr_monitors = monitors.iter().filter(|m| m.hdr_preset);
    let sole_hdr = match (hdr_monitors.next(), hdr_monitors.next()) {
        (Some(only), None) => Some(only.clone()),
        _ => None,
    };
    WindowMonitor {
        monitor: sole_hdr,
        pid_matched: false,
    }
}

pub(crate) fn parse_scales_ext_linear_ref(json: &str) -> Option<bool> {
    let val = serde_json::from_str::<serde_json::Value>(json).ok()?;
    let raw = val
        .get("version")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| val.get("tag").and_then(serde_json::Value::as_str))?;
    let trimmed = raw.trim().trim_start_matches('v');
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.split('-').next()?.parse::<u32>().ok()?;
    Some((major, minor) >= (0, 58))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn socket_path_rejects_invalid_signatures_and_relative_runtime_dirs() {
        assert_eq!(
            socket_path_from(
                Some(OsStr::new("/run/user/1000")),
                Some(OsStr::new("abc_123"))
            ),
            Some(PathBuf::from("/run/user/1000/hypr/abc_123/.socket.sock"))
        );
        for bad in ["", ".", "..", "../escape", "a/b", r"a\b", "a\0b"] {
            assert_eq!(
                socket_path_from(Some(OsStr::new("/run/user/1000")), Some(OsStr::new(bad))),
                None,
                "signature {bad:?} must be rejected"
            );
        }
        assert_eq!(
            socket_path_from(Some(OsStr::new("relative/dir")), Some(OsStr::new("abc"))),
            None
        );
        assert_eq!(socket_path_from(None, Some(OsStr::new("abc"))), None);
    }

    #[test]
    fn parses_monitors_from_hyprland_057_json() {
        let json = r#"[
            {
                "id": 0,
                "name": "DP-3",
                "colorManagementPreset": "hdr",
                "sdrBrightness": 1,
                "sdrSaturation": 1,
                "sdrMinLuminance": 0,
                "sdrMaxLuminance": 450,
                "focused": true
            },
            {
                "id": 1,
                "name": "DP-2",
                "colorManagementPreset": "srgb",
                "sdrMinLuminance": 0.2,
                "sdrMaxLuminance": 80,
                "focused": false
            },
            {
                "id": 2,
                "name": "HDMI-A-1",
                "colorManagementPreset": "hdredid",
                "sdrMinLuminance": -1,
                "sdrMaxLuminance": 0,
                "focused": false
            }
        ]"#;
        let monitors = parse_monitors(json).unwrap();
        assert_eq!(monitors.len(), 3);
        assert_eq!(
            monitors[0],
            MonitorSdr {
                id: 0,
                name: "DP-3".to_string(),
                hdr_preset: true,
                sdr_min_nits: Some(0.),
                sdr_max_nits: Some(450.),
                focused: true,
            }
        );
        assert!(!monitors[1].hdr_preset);
        assert_eq!(monitors[1].sdr_min_nits, Some(0.2));
        assert_eq!(monitors[1].sdr_max_nits, Some(80.));
        assert!(monitors[2].hdr_preset);
        assert_eq!(monitors[2].sdr_min_nits, None);
        assert_eq!(monitors[2].sdr_max_nits, None);
    }

    #[test]
    fn parses_client_monitor_preferring_visible_most_recently_focused() {
        let json = r#"[
            {"pid": 100, "mapped": true, "visible": true, "monitor": 1, "focusHistoryID": 2},
            {"pid": 200, "mapped": false, "visible": true, "monitor": 0, "focusHistoryID": 0},
            {"pid": 200, "mapped": true, "visible": false, "monitor": 0, "focusHistoryID": 0},
            {"pid": 200, "mapped": true, "visible": true, "monitor": 3, "focusHistoryID": 4},
            {"pid": 200, "mapped": true, "visible": true, "monitor": 2, "focusHistoryID": 1}
        ]"#;
        assert_eq!(parse_client_monitor_id(json, 100), Some(Some(1)));
        assert_eq!(parse_client_monitor_id(json, 200), Some(Some(2)));
        assert_eq!(parse_client_monitor_id(json, 999), Some(None));
        assert_eq!(parse_client_monitor_id("not json", 100), None);
        assert_eq!(parse_client_monitor_id(r#"{"error":true}"#, 100), None);
    }

    #[test]
    fn selects_exact_pid_monitor_or_falls_back_cleanly() {
        let dp3 = MonitorSdr {
            id: 0,
            name: "DP-3".to_string(),
            hdr_preset: true,
            sdr_min_nits: Some(0.),
            sdr_max_nits: Some(450.),
            focused: false,
        };
        let dp2 = MonitorSdr {
            id: 1,
            name: "DP-2".to_string(),
            hdr_preset: false,
            sdr_min_nits: Some(0.2),
            sdr_max_nits: Some(80.),
            focused: true,
        };
        let monitors = [dp3.clone(), dp2.clone()];

        // Direct PID match on HDR monitor.
        assert_eq!(
            select_window_monitor(&monitors, Some(0), true),
            WindowMonitor {
                monitor: Some(dp3.clone()),
                pid_matched: true,
            }
        );
        // Before PID is mapped, sole HDR monitor is chosen with pid_matched = false.
        assert_eq!(
            select_window_monitor(&monitors, None, true),
            WindowMonitor {
                monitor: Some(dp3.clone()),
                pid_matched: false,
            }
        );
        // Transient mismatch (Wayland says HDR, j/clients still points to SDR): falls back to HDR monitor.
        assert_eq!(
            select_window_monitor(&monitors, Some(1), true),
            WindowMonitor {
                monitor: Some(dp3),
                pid_matched: false,
            }
        );
        // On SDR monitor: direct match.
        assert_eq!(
            select_window_monitor(&monitors, Some(1), false),
            WindowMonitor {
                monitor: Some(dp2),
                pid_matched: true,
            }
        );
        // Two HDR monitors with no PID match and neither focused: ambiguous, returns None.
        let hdr_a = MonitorSdr {
            id: 0,
            name: "DP-1".to_string(),
            hdr_preset: true,
            sdr_min_nits: Some(0.),
            sdr_max_nits: Some(300.),
            focused: false,
        };
        let hdr_b = MonitorSdr {
            id: 1,
            name: "DP-2".to_string(),
            hdr_preset: true,
            sdr_min_nits: Some(0.),
            sdr_max_nits: Some(450.),
            focused: false,
        };
        assert_eq!(
            select_window_monitor(&[hdr_a, hdr_b], None, true),
            WindowMonitor {
                monitor: None,
                pid_matched: false,
            }
        );
    }

    #[test]
    fn parses_hyprland_version_for_ext_linear_ref_scaling() {
        assert_eq!(
            parse_scales_ext_linear_ref(r#"{"version":"0.56.2"}"#),
            Some(false)
        );
        assert_eq!(
            parse_scales_ext_linear_ref(r#"{"version":"0.57.2"}"#),
            Some(false)
        );
        assert_eq!(
            parse_scales_ext_linear_ref(r#"{"tag":"v0.57.0"}"#),
            Some(false)
        );
        assert_eq!(
            parse_scales_ext_linear_ref(r#"{"version":"0.58.0"}"#),
            Some(true)
        );
        assert_eq!(
            parse_scales_ext_linear_ref(r#"{"tag":"v0.58.0-rc1"}"#),
            Some(true)
        );
        assert_eq!(
            parse_scales_ext_linear_ref(r#"{"version":"1.0.0"}"#),
            Some(true)
        );
        assert_eq!(parse_scales_ext_linear_ref("not json"), None);
        assert_eq!(parse_scales_ext_linear_ref(r#"{"version":""}"#), None);
    }

    #[test]
    fn unix_socket_query_roundtrips_and_rejects_oversized_response() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".socket.sock");
        let listener = UnixListener::bind(&path).unwrap();

        let server = std::thread::spawn(move || {
            for i in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = String::new();
                stream.read_to_string(&mut req).unwrap();
                if i == 0 {
                    assert_eq!(req, "j/monitors");
                    stream.write_all(br#"[{"id":0,"name":"DP-3"}]"#).unwrap();
                } else if i == 1 {
                    let huge = vec![b'x'; MAX_RESPONSE_BYTES + 16];
                    let _ = stream.write_all(&huge);
                } else {
                    // Trickle 1 byte every 40ms across > IPC_TIMEOUT so per-read
                    // timeouts would not fire, verifying the total read deadline.
                    for _ in 0..6 {
                        if stream.write_all(b"[").is_err() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(40));
                    }
                }
            }
        });

        let ok = query_at(&path, "j/monitors");
        assert_eq!(ok.as_deref(), Some(r#"[{"id":0,"name":"DP-3"}]"#));
        let too_large = query_at(&path, "j/monitors");
        assert_eq!(too_large, None);
        let trickled = query_at(&path, "j/monitors");
        assert_eq!(trickled, None);
        server.join().unwrap();
    }
}
