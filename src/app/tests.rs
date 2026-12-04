use crate::app::*;

#[cfg(windows)]
#[test]
fn windows_icon_file_contains_the_256_png() {
    let png =
        crate::app::largest_png_in_ico(include_bytes!("../../packaging/windows/rawmakase.ico"))
            .expect("icon");
    let image = image::load_from_memory(png).expect("png").into_rgba8();
    assert_eq!([image.width(), image.height()], [256, 256]);
}

#[test]
fn only_size_changes_hold_previews_gpu_work() {
    use winit::{dpi::PhysicalSize, event::WindowEvent};
    assert!(reconfigures_surface(&WindowEvent::Resized(
        PhysicalSize::new(1512, 491)
    )));
    assert!(!reconfigures_surface(&WindowEvent::RedrawRequested));
    assert!(!reconfigures_surface(&WindowEvent::Focused(true)));
}

#[cfg(target_os = "linux")]
#[test]
fn the_window_draws_on_the_gpu_the_system_lists_first() {
    use wgpu::{DeviceType::*, PowerPreference};
    // An Optimus laptop (#375): Mesa's device-select layer lists the Intel GPU,
    // which drives the display, before the render-offload-only NVIDIA GPU.
    let optimus = [
        ("Intel(R) Iris(R) Xe Graphics", IntegratedGpu),
        ("NVIDIA GeForce MX450", DiscreteGpu),
        ("llvmpipe (LLVM 20.1.8, 256 bits)", Cpu),
    ];
    assert_eq!(display_adapter(&optimus, None, None), Some(0));
    // prime-run lists the NVIDIA GPU first.
    let offloaded = [optimus[1], optimus[0], optimus[2]];
    assert_eq!(display_adapter(&offloaded, None, None), Some(0));
    // Software rendering only when no GPU can draw the window.
    assert_eq!(
        display_adapter(&[optimus[2], optimus[0]], None, None),
        Some(1)
    );
    assert_eq!(display_adapter(&[optimus[2]], None, None), Some(0));
    assert_eq!(display_adapter(&[], None, None), None);
    // WGPU_POWER_PREF and WGPU_ADAPTER_NAME still choose.
    let high = Some(PowerPreference::HighPerformance);
    assert_eq!(display_adapter(&optimus, high, None), Some(1));
    let low = Some(PowerPreference::LowPower);
    assert_eq!(display_adapter(&offloaded, low, None), Some(1));
    let none = Some(PowerPreference::None);
    assert_eq!(display_adapter(&offloaded, none, None), Some(0));
    assert_eq!(display_adapter(&optimus, None, Some("NVIDIA")), Some(1));
    assert_eq!(display_adapter(&optimus, None, Some("radeon")), Some(0));
}

#[test]
fn eframes_reason_for_giving_up_is_kept() {
    use log::Log;
    let record = |target: &str, level, message: &str| {
        EframeErrors.log(
            &log::Record::builder()
                .target(target)
                .level(level)
                .args(format_args!("{message}"))
                .build(),
        );
    };
    record(
        "wgpu_core",
        log::Level::Error,
        "Exiting because of error: other",
    );
    record(
        "eframe::native::run",
        log::Level::Warn,
        "Exiting because of error: warn",
    );
    assert_eq!(EframeErrors::take(), None);
    record(
        "eframe::native::run",
        log::Level::Error,
        "Exiting because of error: No suitable GPU adapter",
    );
    assert_eq!(
        EframeErrors::take().as_deref(),
        Some("No suitable GPU adapter")
    );
    assert_eq!(EframeErrors::take(), None);

    // wgpu only logs the driver call behind "Parent device is lost" (#768).
    record(
        "wgpu_hal::dx12",
        log::Level::Error,
        "Queue creation failed: E_INVALIDARG",
    );
    record(
        "eframe::native::run",
        log::Level::Error,
        "Exiting because of error: WGPU error: Parent device is lost",
    );
    assert_eq!(
        EframeErrors::take().as_deref(),
        Some("WGPU error: Parent device is lost\n\nQueue creation failed: E_INVALIDARG")
    );
}

/// Linux draws with the bundled Inter, not fontconfig's `system-ui`, which
/// stock Omarchy answers with Liberation Sans; macOS and Windows use their own.
#[test]
fn the_interface_face_is_inter_on_linux_and_the_systems_elsewhere() {
    #[cfg(all(unix, not(target_os = "macos")))]
    assert_eq!(INTERFACE_FACE, fastframe_fonts::Primary::Inter);
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    assert_eq!(INTERFACE_FACE, fastframe_fonts::Primary::System);
}

/// Watermarks probe the same installed-font folders as fastframe-fonts without
/// linking GUI font crates into [`crate::environment`].
#[test]
fn environment_font_directories_match_fastframe_fonts() {
    assert_eq!(
        crate::environment::font_directories(),
        fastframe_fonts::system::font_directories()
    );
}

/// `session` keeps the default thumbnail budget constant without linking `rawmakase-catalog`.
#[test]
fn session_default_thumbnail_cache_size_matches_catalog() {
    assert_eq!(
        crate::session::DEFAULT_THUMBNAIL_CACHE_SIZE_MIB,
        (crate::catalog::preview_cache::DEFAULT_THUMBNAIL_BUDGET >> 20) as u32
    );
}

/// The Desktop folder an export to it goes to, as the editor asks for it
/// (`Editor::user_folders`, which every export destination calls), before
/// and after user-dirs.dirs moves it, in one process, printed for
/// [`a_desktop_moved_while_the_app_runs_is_followed`].
#[test]
#[ignore = "run by a_desktop_moved_while_the_app_runs_is_followed"]
fn print_desktop_before_and_after_a_move() {
    use crate::export_settings::Destination;
    let config = std::path::PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap());
    let desktop = || {
        crate::app::Editor::user_folders(Destination::Desktop)
            .desktop
            .unwrap_or_default()
    };
    let before = desktop();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("user-dirs.dirs"),
        "XDG_DESKTOP_DIR=\"/srv/moved\"\n",
    )
    .unwrap();
    println!("before={}", before.display());
    println!("after={}", desktop().display());
}

/// The Desktop and Pictures destinations are asked for at each use, as
/// they were before stage 1, so a folder the user moves while the app
/// runs is where the next export goes: it fails if `Editor::user_folders`
/// answers from a copy, as the editor did after stage 1.
#[cfg(target_os = "linux")]
#[test]
fn a_desktop_moved_while_the_app_runs_is_followed() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let out = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "app::tests::print_desktop_before_and_after_a_move",
        ])
        .args(["--ignored", "--nocapture", "--test-threads=1"])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .output()?;
    let out = String::from_utf8(out.stdout)?;
    let value = |key: &str| {
        out.lines()
            .find_map(|line| line.split_once(key).map(|(_, value)| value.to_owned()))
    };
    let desktop = home.path().join("Desktop").display().to_string();
    assert_eq!(value("before=").as_deref(), Some(desktop.as_str()), "{out}");
    assert_eq!(value("after=").as_deref(), Some("/srv/moved"), "{out}");
    Ok(())
}

/// Windows threads default to a 1 MiB stack; keeping `Editor` and `AppCore`
/// compact prevents by-value construction chains from overflowing it in debug
/// builds.
#[test]
fn editor_and_app_core_stay_small_enough_for_windows_stacks() {
    assert!(
        std::mem::size_of::<Editor>() <= 24 * 1024,
        "Editor grew to {} bytes",
        std::mem::size_of::<Editor>()
    );
    assert!(
        std::mem::size_of::<core::AppCore>() <= 40 * 1024,
        "AppCore grew to {} bytes",
        std::mem::size_of::<core::AppCore>()
    );
}
