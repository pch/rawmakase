// A console subsystem puts the generic console icon on the Windows taskbar.
// Command output still attaches to the parent console when there is one.
#![cfg_attr(windows, windows_subsystem = "windows")]
use anyhow::Result;
use rawmakase_desktop_cli::DispatchOutcome;

/// Started from the Start menu there is no console to print a failure to, so
/// the app would vanish without a word. The failure may come at startup or, as a
/// panic, later on.
#[cfg(all(windows, feature = "egui"))]
fn show_error(error: &anyhow::Error) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let text = wide(&format!(
        "RAWmakase stopped because of an error.\n\n{error:#}"
    ));
    let title = wide("RAWmakase");
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

fn main() -> Result<()> {
    match rawmakase_desktop_cli::try_run(rawmakase::linux_display_server())? {
        DispatchOutcome::Handled => Ok(()),
        DispatchOutcome::Exited(code) => std::process::exit(code),
        DispatchOutcome::LaunchGui(gui) => {
            #[cfg(feature = "egui")]
            {
                let run = rawmakase::app::run(gui.path, gui.launch, gui.libraries);
                #[cfg(windows)]
                if let Err(e) = &run {
                    show_error(e);
                }
                run?;
                Ok(())
            }
            #[cfg(not(feature = "egui"))]
            {
                let _ = gui;
                anyhow::bail!(
                    "This binary was built without the `egui` desktop UI feature; \
                     pass a CLI subcommand or rebuild with `--features egui`."
                );
            }
        }
    }
}
