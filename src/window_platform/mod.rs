//! Window-bound platform integration: display color management, macOS native
//! menu transport, quit/close-guard wiring, title bar handling, the Windows
//! taskbar icon and Wayland tablet input. Kept separate from [`crate::platform`]
//! so window-free modules (`catalog_session`, `thumbnail`, etc.) never depend
//! on `winit`, `egui`, or window-bound OS adapters.
pub(crate) mod display;
pub(crate) mod menu;
pub(crate) mod quit;
#[cfg(target_os = "linux")]
pub(crate) mod tablet;
pub(crate) mod titlebar;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod touchbar;
#[cfg(target_os = "linux")]
mod wayland;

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
