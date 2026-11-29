//! What the desktop app and the command line take from the environment: the
//! folders each platform keeps RAWmakase's files in (`RAWMAKASE_DATA_DIR`,
//! the older Linux data folder searched too), `RAWMAKASE_CACHE_DIR` and the
//! build the caches are keyed by, read here and made into the handles the
//! app's jobs pass down ([`libraries`]); and the desktop's other policies:
//! keyword sets, watermarks and their fonts, the user's folders, what
//! catalogs are opened with on this computer ([`catalogs`]) and the GPU's
//! options. The crates under the app read none of it themselves
//! (`docs/embedding-plan.md`).
//!
//! It has no window in it, so the command line reads its libraries here too.

/// The desktop's data folder: `RAWMAKASE_DATA_DIR`, else the platform's
/// (`~/Library/Application Support/RAWmakase` on macOS, `%APPDATA%\RAWmakase`
/// on Windows, `$XDG_DATA_HOME/rawmakase` elsewhere). Its libraries are searched
/// first, and the desktop's own files and the user's stores are kept in it.
pub fn data_dir() -> std::path::PathBuf {
    rawmakase_protocol::paths::data_dir()
}

/// This computer's own data folder, never synced, which `RAWMAKASE_DATA_DIR`
/// does not move (`%LOCALAPPDATA%\RAWmakase` on Windows): models, the ONNX
/// Runtime, the crash log.
pub fn local_data_dir() -> std::path::PathBuf {
    rawmakase_protocol::paths::local_data_dir()
}

/// The data folders the libraries are searched in, in order: [`data_dir`],
/// then the older Linux one (`$XDG_DATA_HOME/rawmakase`) when it is another.
pub fn asset_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = vec![data_dir()];
    let standard = rawmakase_protocol::paths::xdg_data_home().join("rawmakase");
    if !dirs.contains(&standard) {
        dirs.push(standard);
    }
    dirs
}

/// What the app and the command line open photos with: the libraries in the
/// data folder and the older Linux one, and the caches in the platform's
/// cache folder, with the desktop's default limits (Preferences change them
/// once the session is read), keyed by this executable's build. Made once,
/// at startup: its clones share what it read.
pub fn libraries() -> crate::libraries::Libraries {
    let cache = cache_dir();
    crate::libraries::Libraries::new(
        &crate::environment::asset_dirs(),
        Some((
            &cache,
            crate::libraries::CacheLimits::default(),
            &build_id(),
        )),
    )
}

/// Where AI Denoise's model pack is kept, installed or not: in this
/// computer's own data folder, where the app installs it and its command line
/// looks for it.
pub fn ai_denoise_model() -> std::path::PathBuf {
    crate::ai_denoise::pack::dir(&crate::environment::local_data_dir())
}
/// Where the face models finding people runs are kept on this computer: in
/// the same `models` folder as AI Denoise's.
pub fn face_models() -> std::path::PathBuf {
    rawmakase_faces::pack::dir(&crate::environment::local_data_dir())
}

/// The ONNX Runtime libraries AI Denoise runs on, found once as the desktop
/// has always looked for them, and tried in this order until one loads
/// ([`runtime_search`]). Empty when there is none: AI Denoise's jobs then fail
/// saying so.
pub fn onnx_runtime() -> Vec<std::path::PathBuf> {
    static RUNTIME: std::sync::OnceLock<Vec<std::path::PathBuf>> = std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            runtime_search(
                &crate::environment::local_data_dir()
                    .join(rawmakase_inference::runtime::LOCAL_RUNTIME),
                std::env::var_os(rawmakase_inference::RUNTIME_ENV),
                &onnx_runtime_dirs(),
            )
        })
        .clone()
}

/// The desktop's search for ONNX Runtime: one downloaded into `local` (this
/// computer's own data folder's `runtime`), then the file `variable`
/// (`RAWMAKASE_ORT_LIB`) names, then the ones the package put in `beside`,
/// the folders beside the executable. Every one is kept, so one that doesn't
/// load (an old or foreign copy in `runtime`, a variable left naming another)
/// gives way to the next.
fn runtime_search(
    local: &std::path::Path,
    variable: Option<std::ffi::OsString>,
    beside: &[std::path::PathBuf],
) -> Vec<std::path::PathBuf> {
    use rawmakase_inference::runtime::runtime_candidates;
    let mut candidates = runtime_candidates(None, &[local.to_path_buf()]);
    candidates.extend(runtime_candidates(variable, beside));
    candidates
}

/// The folders beside this executable a package puts ONNX Runtime in, which
/// the app also tells the bundled AI masks extension, so both run on one copy.
pub fn onnx_runtime_dirs() -> Vec<std::path::PathBuf> {
    std::env::current_exe()
        .map(|exe| rawmakase_inference::runtime::dirs_beside(&exe))
        .unwrap_or_default()
}

/// The keyword sets the Library offers: the data folder's `Keyword Sets`
/// and Lightroom's.
pub fn keyword_sets() -> crate::keyword_sets::KeywordSets {
    crate::keyword_sets::KeywordSets {
        dir: Some(crate::environment::data_dir().join("Keyword Sets")),
        lightroom: lightroom_keyword_sets(),
    }
}

/// Where Lightroom Classic keeps its keyword sets on this computer. Finding
/// it asks the shell on Windows.
fn lightroom_keyword_sets() -> Option<std::path::PathBuf> {
    if !cfg!(any(target_os = "macos", windows)) {
        return None;
    }
    let base = directories::BaseDirs::new()?;
    if cfg!(target_os = "macos") {
        Some(
            base.home_dir()
                .join("Library/Application Support/Adobe/Lightroom/Keyword Sets"),
        )
    } else {
        // Roaming application data: %APPDATA%.
        Some(base.config_dir().join("Adobe/Lightroom/Keyword Sets"))
    }
}

/// The saved watermarks, the data folder's `watermarks`, drawing text with
/// this computer's [`fonts`]. Made once: its clones share the fonts listed.
pub fn watermarks() -> crate::watermark::Watermarks {
    crate::watermark::Watermarks::in_data_dir(&data_dir()).with_fonts(fonts())
}

/// The fonts text watermarks draw with on this computer: the platform's
/// system font, looked up when a face is first drawn, and installed fonts
/// in the folders the interface finds them in.
pub fn fonts() -> crate::watermark::fonts::Fonts {
    use crate::watermark::fonts::{Fonts, SystemFont};
    Fonts::new(
        SystemFont::Lookup(system_face),
        fastframe_fonts::system::font_directories(),
    )
}

/// The file and collection index of the platform's interface font at
/// `weight`: San Francisco on macOS, Segoe UI on Windows, and what
/// fontconfig gives for `system-ui` elsewhere.
fn system_face(weight: f32) -> anyhow::Result<(std::path::PathBuf, u32)> {
    #[cfg(target_os = "macos")]
    {
        use std::path::PathBuf;
        let _ = weight;
        Ok((PathBuf::from("/System/Library/Fonts/SFNS.ttf"), 0))
    }
    #[cfg(target_os = "windows")]
    {
        use anyhow::Context as _;
        use std::path::PathBuf;
        let root = std::env::var_os("SystemRoot").context("SystemRoot unavailable")?;
        let fonts = PathBuf::from(root).join("Fonts");
        Ok((
            if fonts.join("SegUIVar.ttf").is_file() {
                fonts.join("SegUIVar.ttf")
            } else {
                fonts.join(if weight >= 650. {
                    "segoeuib.ttf"
                } else if weight >= 500. {
                    "seguisb.ttf"
                } else {
                    "segoeui.ttf"
                })
            },
            0,
        ))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        use anyhow::Context as _;
        use std::process::{Command, Stdio};
        let output = tempfile::tempfile()?;
        let mut child = Command::new("fc-match")
            .args(["-f", "%{file}\n%{index}", &fontconfig_pattern(weight)])
            .stdout(output.try_clone()?)
            .stderr(Stdio::null())
            .spawn()
            .context("Cannot resolve system watermark font")?;
        let start = std::time::Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                anyhow::ensure!(status.success(), "System font lookup failed");
                break;
            }
            if start.elapsed() > std::time::Duration::from_secs(1) {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("System font lookup timed out");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        use std::io::{Read, Seek};
        let mut output = output;
        output.rewind()?;
        let mut text = String::new();
        output.read_to_string(&mut text)?;
        parse_fontconfig(&text)
    }
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
fn fontconfig_pattern(weight: f32) -> String {
    format!(
        r"system\-ui:weight={}:slant=0",
        if weight >= 650. {
            200
        } else if weight >= 550. {
            180
        } else if weight >= 450. {
            100
        } else {
            80
        }
    )
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
fn parse_fontconfig(text: &str) -> anyhow::Result<(std::path::PathBuf, u32)> {
    use anyhow::Context as _;
    let mut lines = text.lines();
    let path = lines
        .next()
        .filter(|s| !s.is_empty())
        .context("No system font available")?;
    // Fontconfig stores a variable font's named instance in the upper bits.
    Ok((
        std::path::PathBuf::from(path),
        lines.next().unwrap_or("0").parse::<u32>()? & 0xFFFF,
    ))
}

/// The desktop's own Desktop and Pictures folders, which those export
/// destinations go to: on Linux those named in user-dirs.dirs (in the
/// desktop's language, or moved by the user), on Windows those the shell
/// reports (OneDrive backup moves them), and on macOS those in the home
/// folder. Without one, the folder of that name at home.
pub fn user_folders() -> crate::export_settings::UserFolders {
    use std::path::Path;
    let dirs = directories::UserDirs::new();
    let folder = |of: fn(&directories::UserDirs) -> Option<&Path>, name: &str| {
        Some(match &dirs {
            Some(dirs) => of(dirs).map_or_else(|| dirs.home_dir().join(name), Path::to_path_buf),
            // UserDirs needs the profile folder from the shell on Windows; the
            // environment may still name it.
            None => std::env::home_dir()?.join(name),
        })
    };
    crate::export_settings::UserFolders {
        desktop: folder(directories::UserDirs::desktop_dir, "Desktop"),
        pictures: folder(directories::UserDirs::picture_dir, "Pictures"),
    }
}

/// The Library's preview cache, `previews.sqlite3` in the data folder, made
/// once: every connection the app opens comes from it, so the thumbnail
/// budget Preferences set holds for them all.
pub fn previews() -> &'static crate::catalog::preview_cache::Previews {
    static PREVIEWS: std::sync::OnceLock<crate::catalog::preview_cache::Previews> =
        std::sync::OnceLock::new();
    PREVIEWS.get_or_init(|| {
        crate::catalog::preview_cache::Previews::new(
            crate::environment::data_dir().join("previews.sqlite3"),
        )
    })
}

/// What the app and the command line open catalogs with, made once: this
/// computer, by the id kept in its own data folder and the name its system
/// shows; the folders file operations never touch (the data folders and the
/// freedesktop Trash); the data folder, where older releases kept the edits
/// they couldn't save beside a photo; and the RAW decoders' readers of a
/// photo's camera EXIF and a RAW's own XMP, which every photo added gets. A
/// test build opens every catalog on a computer named for tests, as the
/// catalog's tests do, with the same readers.
pub fn catalogs() -> &'static crate::catalog::Opener {
    static OPENER: std::sync::OnceLock<crate::catalog::Opener> = std::sync::OnceLock::new();
    OPENER.get_or_init(opener)
}

#[cfg(test)]
fn opener() -> crate::catalog::Opener {
    crate::catalog::Opener {
        readers: Some(readers()),
        ..crate::catalog::Opener::for_tests()
    }
}

/// The RAW decoders' readers of what a catalog can't read from every photo.
fn readers() -> crate::catalog::FileReaders {
    crate::catalog::FileReaders {
        camera_exif: crate::photo::camera_exif,
        raw_xmp: crate::photo::raw_xmp,
    }
}

#[cfg(not(test))]
fn opener() -> crate::catalog::Opener {
    use crate::catalog::Opener;
    use crate::catalog::locations::Computer;
    use std::path::PathBuf;
    let name = computer_name();
    let local = crate::environment::local_data_dir();
    let computer = Computer::load_from(&local, name.clone()).unwrap_or_else(|_| {
        // Without a writable data folder, the name is the most stable id left.
        Computer {
            id: format!("host:{name}"),
            name,
        }
    });
    let data = crate::environment::data_dir();
    let trash = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|d| d.join("Trash"));
    Opener {
        computer,
        own: vec![data.clone(), local],
        trash: trash.into_iter().collect(),
        legacy_edits: Some(data),
        readers: Some(readers()),
    }
}

/// The computer's name as its system shows it, for labels only.
#[cfg(not(test))]
fn computer_name() -> String {
    let run = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| {
            cfg!(target_os = "macos")
                .then(|| run("scutil", &["--get", "ComputerName"]))
                .flatten()
        })
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
        })
        .or_else(|| run("hostname", &[]))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "This computer".into())
}

/// The value of `RAWMAKASE_EXPORT_GPU`, the switch that turns the GPU off
/// for exports (`0`), read in one place for the desktop's export backend and
/// the command line's context.
pub fn export_gpu_switch() -> Option<String> {
    std::env::var(crate::develop::EXPORT_GPU_ENV).ok()
}

/// Whether [`export_gpu_switch`] turns exports' GPU off, as the export
/// backend reads it.
pub fn export_gpu_off() -> bool {
    export_gpu_switch().is_some_and(|v| v.trim() == "0")
}

/// The export backend the app and the command line render exports with: the
/// GPU when there is one, opened as [`gpu_options`] say, unless
/// [`export_gpu_switch`] turns it off.
pub fn export_backend() -> crate::develop::ExportBackend {
    use crate::develop::{ExportBackend, ExportBackendPolicy};
    let switch = export_gpu_switch();
    ExportBackend::with_switch(ExportBackendPolicy::Auto, switch.as_deref(), false)
        .with_gpu(|| gpu_options().clone())
}

/// How the desktop opens its GPUs (the window's, previews' and exports'), read
/// once: wgpu's variables (`WGPU_BACKEND`, `WGPU_DX12_COMPILER`,
/// `WGPU_POWER_PREF`, the instance flags' and the backends' own) over the
/// desktop's choice. Elsewhere than Windows that is wgpu's primary backends and
/// OpenGL for the window; on Windows, the backends and DirectX 12 compiler a
/// device starts with ([`crate::develop::gpu::windows_choice`]), the compiler
/// being the `dxcompiler.dll` beside the executable, which the app ships, or
/// FXC (#1254).
pub fn gpu_options() -> &'static crate::develop::gpu::Options {
    static OPTIONS: std::sync::OnceLock<crate::develop::gpu::Options> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| {
        use crate::develop::gpu::{Options, dx12_compiler_in, windows_choice};
        use wgpu::{BackendOptions, Backends, Dx12Compiler, InstanceFlags, PowerPreference};
        let env_backends = Backends::from_env();
        let env_compiler = Dx12Compiler::from_env();
        let mut options = Options {
            backends: Backends::PRIMARY | Backends::GL,
            flags: InstanceFlags::from_build_config().with_env(),
            power_preference: PowerPreference::from_env()
                .unwrap_or(PowerPreference::HighPerformance),
            backend_options: BackendOptions::from_env_or_default(),
        };
        if cfg!(windows) && env_compiler.is_none() {
            let exe = std::env::current_exe().ok();
            let preferred = dx12_compiler_in(exe.as_deref().and_then(std::path::Path::parent));
            options.backend_options.dx12.shader_compiler = preferred.clone();
            // Tried only when it decides something: the backends unless the
            // variable names them, and the compiler unless they leave DirectX 12 out.
            let choice = std::cell::OnceCell::new();
            let choice = || {
                choice
                    .get_or_init(|| windows_choice(&options, true))
                    .clone()
            };
            let backends = env_backends.unwrap_or_else(|| choice().0);
            let compiler = match env_backends {
                Some(backends) if !backends.contains(Backends::DX12) => preferred,
                _ => choice().1,
            };
            options.backends = backends;
            options.backend_options.dx12.shader_compiler = compiler;
        } else if cfg!(windows) {
            // A compiler the variable names is used as it is, and only DirectX 12's
            // device is tried with it.
            let choice = env_backends.unwrap_or_else(|| windows_choice(&options, false).0);
            options.backends = choice;
        } else if let Some(backends) = env_backends {
            options.backends = backends;
        }
        options
    })
}

/// The per-user cache folder: ~/Library/Caches/RAWmakase on macOS,
/// %LOCALAPPDATA%\RAWmakase\Cache on Windows and $XDG_CACHE_HOME/rawmakase
/// (by default ~/.cache/rawmakase) elsewhere. RAWMAKASE_CACHE_DIR overrides
/// all of them. A folder chosen in Preferences overrides it for decoded
/// images and AI Denoise's results.
pub fn cache_dir() -> std::path::PathBuf {
    use std::path::PathBuf;
    if let Some(dir) = std::env::var_os("RAWMAKASE_CACHE_DIR") {
        return PathBuf::from(dir);
    }
    if cfg!(windows)
        && let Some(local) = std::env::var_os("LOCALAPPDATA")
    {
        return PathBuf::from(local).join("RAWmakase").join("Cache");
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") {
        return home.join("Library/Caches/RAWmakase");
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(|p| PathBuf::from(p).join("rawmakase"))
        .unwrap_or_else(|| home.join(".cache/rawmakase"))
}

/// What the caches' entries made by this build are keyed by: the running
/// executable's size and modification time, as the decode cache has always
/// keyed them, so entries made before survive and another build never reads
/// them. When the executable can't be read, its version.
pub fn build_id() -> String {
    let identity = std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|m| {
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::SystemTime::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{}-{modified}", m.len())
        })
        .unwrap_or_default();
    match identity {
        id if id.is_empty() => format!("rawmakase {}", env!("CARGO_PKG_VERSION")),
        id => id,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    /// A runtime downloaded into the local data folder comes first, then the
    /// variable's, then the package's beside the executable, and every one
    /// is kept: an old copy left in `runtime`, or a variable naming one that
    /// won't load, must give way to the package's rather than stop AI
    /// Denoise.
    #[test]
    fn every_runtime_is_kept_the_local_one_first_then_the_variables_then_the_packages() {
        let root = tempfile::tempdir().unwrap();
        let name = rawmakase_inference::runtime::runtime_file_names()[0];
        let folder = |path: &str| {
            let dir = root.path().join(path);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), b"").unwrap();
            dir
        };
        let (local, beside) = (folder("local/runtime"), folder("beside"));
        let variable = root.path().join("variable's libonnxruntime");
        assert_eq!(
            super::runtime_search(
                &local,
                Some(variable.clone().into()),
                std::slice::from_ref(&beside)
            ),
            [local.join(name), variable, beside.join(name)]
        );
        let empty = root.path().join("nothing");
        assert_eq!(
            super::runtime_search(&empty, Some("".into()), std::slice::from_ref(&beside)),
            [beside.join(name)],
            "an empty variable names nothing"
        );
        assert!(super::runtime_search(&empty, None, &[]).is_empty());
    }

    /// The Desktop and Pictures folders, printed for
    /// [`desktop_and_pictures_are_the_xdg_user_folders`], which runs this
    /// test in its own process with its own home and configuration.
    #[test]
    #[ignore = "run by desktop_and_pictures_are_the_xdg_user_folders"]
    fn print_desktop_and_pictures() {
        let places = super::user_folders();
        let shown = |p: Option<PathBuf>| p.unwrap_or_default().display().to_string();
        println!("desktop={}", shown(places.desktop));
        println!("pictures={}", shown(places.pictures));
    }

    /// A desktop in another language, or one the user moved, names its
    /// folders in user-dirs.dirs; without that file they are under home.
    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_and_pictures_are_the_xdg_user_folders() -> anyhow::Result<()> {
        use std::path::Path;
        let home = tempfile::tempdir()?;
        let config = home.path().join("config");
        let folders = |config: &Path| -> anyhow::Result<(String, String)> {
            let out = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", "environment::tests::print_desktop_and_pictures"])
                .args(["--ignored", "--nocapture", "--test-threads=1"])
                .env("HOME", home.path())
                .env("XDG_CONFIG_HOME", config)
                .output()?;
            let out = String::from_utf8(out.stdout)?;
            let value = |key: &str| {
                out.lines()
                    .find_map(|line| line.split_once(key).map(|(_, value)| value))
                    .map(str::to_owned)
                    .unwrap_or_default()
            };
            Ok((value("desktop="), value("pictures=")))
        };
        let under_home = |name: &str| home.path().join(name).display().to_string();
        assert_eq!(
            folders(&config)?,
            (under_home("Desktop"), under_home("Pictures"))
        );
        std::fs::create_dir_all(&config)?;
        std::fs::write(
            config.join("user-dirs.dirs"),
            "XDG_DESKTOP_DIR=\"$HOME/Pulpit\"\nXDG_PICTURES_DIR=\"/srv/photos\"\n",
        )?;
        assert_eq!(
            folders(&config)?,
            (under_home("Pulpit"), "/srv/photos".into())
        );
        Ok(())
    }

    /// The Desktop folder an export to it goes to, as the editor asks for it
    /// (`Editor::user_folders`, which every export destination calls), before
    /// and after user-dirs.dirs moves it, in one process, printed for
    /// [`a_desktop_moved_while_the_app_runs_is_followed`].
    #[test]
    #[ignore = "run by a_desktop_moved_while_the_app_runs_is_followed"]
    fn print_desktop_before_and_after_a_move() {
        use crate::export_settings::Destination;
        let config = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap());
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
                "environment::tests::print_desktop_before_and_after_a_move",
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

    #[test]
    fn fontconfig_system_family_is_escaped() {
        use super::fontconfig_pattern;
        assert_eq!(fontconfig_pattern(400.), r"system\-ui:weight=80:slant=0");
        assert_eq!(fontconfig_pattern(500.), r"system\-ui:weight=100:slant=0");
        assert_eq!(fontconfig_pattern(600.), r"system\-ui:weight=180:slant=0");
        assert_eq!(fontconfig_pattern(700.), r"system\-ui:weight=200:slant=0");
    }

    #[test]
    fn fontconfig_variable_instances_keep_the_collection_index() {
        use super::parse_fontconfig;
        assert_eq!(
            parse_fontconfig("/fonts/variable.ttf\n589824").unwrap(),
            (PathBuf::from("/fonts/variable.ttf"), 0)
        );
        assert_eq!(
            parse_fontconfig("/fonts/collection.ttc\n720899").unwrap().1,
            3
        );
        assert!(parse_fontconfig("").is_err());
    }

    #[test]
    #[ignore = "requires installed system fonts"]
    fn system_fonts_render_at_every_weight() {
        let fonts = super::fonts();
        for style in ["Regular", "Medium", "SemiBold", "Bold"] {
            fonts.load(crate::watermark::fonts::SYSTEM, style).unwrap();
        }
    }

    #[test]
    fn the_libraries_have_the_platform_s_cache_and_this_build() {
        let libraries = super::libraries();
        let cache = super::cache_dir();
        assert_eq!(libraries.cache_dir.as_deref(), Some(cache.as_path()));
        // In the folders the desktop has always kept them in.
        assert_eq!(libraries.decoded.dir(), cache.join("decoded"));
        assert_eq!(libraries.ai_denoise.dir(), cache.join("ai-denoise"));
        // The desktop keys its caches as it always has, by this executable's
        // size and time, so the entries it made before are still read.
        let build = super::build_id();
        let exe = std::fs::metadata(std::env::current_exe().unwrap()).unwrap();
        assert!(build.starts_with(&format!("{}-", exe.len())), "{build}");
        assert_eq!(libraries.decoded.build(), build);
        assert_eq!(libraries.ai_denoise.build(), build);
        // Lens profiles are found in both data folders, as before.
        let dirs: Vec<_> = crate::environment::asset_dirs()
            .into_iter()
            .map(|d| d.join("lens-profiles"))
            .collect();
        assert_eq!(libraries.lenses.dirs(), dirs.as_slice());
    }
}
