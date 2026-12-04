//! Window-bound platform integration: display color management, macOS native
//! menu transport, quit/close-guard wiring, title bar handling and the Windows
//! taskbar icon. Kept separate from [`crate::platform`] so window-free modules
//! (`catalog_session`, `thumbnail`, etc.) never depend on `winit`, `egui`, or
//! window-bound OS adapters.
pub(crate) mod display;
pub(crate) mod menu;
pub(crate) mod quit;
pub(crate) mod titlebar;

/// Whether winit opens windows through Wayland rather than X11 on Linux, for
/// the system report, reading the environment through `var`: it does whenever
/// the session offers Wayland, by either variable.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn wayland_in(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    let set = |name| var(name).is_some_and(|value| !value.is_empty());
    set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET")
}

/// The Linux display server winit opens windows through, read from `var`.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn display_server_in(
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> crate::diagnostics::Field {
    let set = |name| var(name).is_some_and(|value| !value.is_empty());
    if wayland_in(&var) {
        crate::diagnostics::Field::Value("Wayland".into())
    } else if set("DISPLAY") {
        crate::diagnostics::Field::Value("X11".into())
    } else {
        crate::diagnostics::Field::Unavailable("no display found")
    }
}

/// The current Linux display server for [`crate::diagnostics::System::probe_with_display`],
/// or `None` on non-Linux platforms.
pub(crate) fn linux_display_server() -> Option<crate::diagnostics::Field> {
    #[cfg(target_os = "linux")]
    {
        Some(display_server_in(|name| std::env::var_os(name)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The Windows taskbar uses the window class icon. eframe sets the title-bar
/// icon with `WM_SETICON` and leaves the class on the generic application icon.
#[cfg(windows)]
pub(crate) fn taskbar_icon(window: &impl winit::raw_window_handle::HasWindowHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GCLP_HICON, GCLP_HICONSM, GWLP_HINSTANCE, GetSystemMetrics, GetWindowLongPtrW, ICON_BIG,
        ICON_SMALL, IMAGE_ICON, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
        SendMessageW, SetClassLongPtrW, WM_SETICON,
    };
    use winit::raw_window_handle::RawWindowHandle;
    static SET: AtomicBool = AtomicBool::new(false);
    if SET.load(Ordering::Relaxed) {
        return;
    }
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: eframe supplies the live window, and the icon is the one build.rs
    // embedded in this executable.
    let applied = unsafe {
        let hwnd = handle.hwnd.get() as HWND;
        let instance = GetWindowLongPtrW(hwnd, GWLP_HINSTANCE) as HINSTANCE;
        let load = |cx, cy| LoadImageW(instance, 1 as _, IMAGE_ICON, cx, cy, 0);
        let big = load(GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON));
        let small = load(GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        if big.is_null() || small.is_null() {
            false
        } else {
            SetClassLongPtrW(hwnd, GCLP_HICON, big as _);
            SetClassLongPtrW(hwnd, GCLP_HICONSM, small as _);
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as _, big as _);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as _, small as _);
            true
        }
    };
    if applied {
        SET.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod wayland_tests {
    use super::{display_server_in, wayland_in};
    use crate::diagnostics::Field;
    use std::ffi::OsString;

    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: Vec<(String, OsString)> = vars
            .iter()
            .map(|(name, value)| (name.to_string(), OsString::from(value)))
            .collect();
        move |name| {
            vars.iter()
                .find(|(set, _)| set == name)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn either_variable_means_wayland() {
        assert!(wayland_in(env(&[("WAYLAND_DISPLAY", "wayland-1")])));
        assert!(wayland_in(env(&[("WAYLAND_SOCKET", "3")])));
    }

    #[test]
    fn without_them_it_is_x11() {
        assert!(!wayland_in(env(&[("DISPLAY", ":0")])));
        assert!(!wayland_in(env(&[
            ("WAYLAND_DISPLAY", ""),
            ("DISPLAY", ":0")
        ])));
    }

    #[test]
    fn reports_wayland_x11_or_none() {
        assert_eq!(
            display_server_in(env(&[("WAYLAND_DISPLAY", "wayland-1"), ("DISPLAY", ":0")])),
            Field::Value("Wayland".into())
        );
        assert_eq!(
            display_server_in(env(&[("DISPLAY", ":0")])),
            Field::Value("X11".into())
        );
        assert_eq!(
            display_server_in(env(&[])),
            Field::Unavailable("no display found")
        );
    }
}
