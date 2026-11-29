//! Which ONNX Runtime the models run on: the one the app bundles, found as the
//! app finds it, so AI masks and AI Denoise share one copy. This program
//! looks for it, as each of RAWmakase's programs does for itself
//! ([`rawmakase_inference::runtime::runtime_candidates`]). In order:
//!
//! 1. a library in `<local data>/runtime`, the app's own place for one it
//!    didn't come with;
//! 2. the file `RAWMAKASE_ORT_LIB` names, inherited from the user's
//!    environment untouched;
//! 3. the folders the app searches beside its executable, which it passes in
//!    [`HOST_RUNTIME_DIRS`] when it starts this program;
//! 4. the folders beside this program.
use rawmakase_inference::LoadOptions;
use rawmakase_inference::runtime::{HOST_RUNTIME_DIRS, dirs_beside, runtime_candidates};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The options every model loads with: the runtime above, and this
/// computer's CPU. The accelerators ONNX Runtime registers are the remote
/// worker's concern; Sky's own model for Apple Silicon's GPU is run by Core ML
/// beside them (`rawmakase_selection::Sky::load_on_gpu`).
pub(crate) fn load_options() -> LoadOptions {
    let ours = std::env::current_exe()
        .map(|exe| dirs_beside(&exe))
        .unwrap_or_default();
    options_from(
        &rawmakase_protocol::paths::local_data_dir()
            .join(rawmakase_inference::runtime::LOCAL_RUNTIME),
        std::env::var_os(rawmakase_inference::RUNTIME_ENV),
        std::env::var_os(HOST_RUNTIME_DIRS),
        &ours,
    )
}

/// [`load_options`] with `local` for `<local data>/runtime`, `user` for the
/// value of `RAWMAKASE_ORT_LIB`, `host` for the value of
/// [`HOST_RUNTIME_DIRS`] and `ours` for the folders beside this program.
fn options_from(
    local: &Path,
    user: Option<OsString>,
    host: Option<OsString>,
    ours: &[PathBuf],
) -> LoadOptions {
    let mut dirs: Vec<PathBuf> = host
        .map(|dirs| std::env::split_paths(&dirs).collect())
        .unwrap_or_default();
    dirs.extend_from_slice(ours);
    // Every one, in order: one that doesn't load gives way to the next.
    let mut runtime = runtime_candidates(None, None, &[local.to_path_buf()]);
    runtime.extend(runtime_candidates(None, user, &dirs));
    LoadOptions {
        runtime,
        threads: None,
        provider: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_inference::runtime::runtime_file_names;

    /// The local runtime, then the user's variable, then the app's folders,
    /// then this program's own: every one kept in that order, so one that
    /// doesn't load gives way to the next rather than stopping the search.
    #[test]
    fn every_runtime_is_kept_local_first_then_the_users_then_the_apps_then_ours() {
        let root = tempfile::tempdir().unwrap();
        let name = runtime_file_names()[0];
        let folder = |path: &str| {
            let dir = root.path().join(path);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), b"").unwrap();
            dir
        };
        let (local, app, app_lib, ours) = (
            folder("local/runtime"),
            folder("app"),
            folder("app/lib"),
            folder("ours"),
        );
        let empty = root.path().join("nothing");
        let host = || Some(std::env::join_paths([&app, &app_lib]).unwrap());
        let user = root.path().join("user's libonnxruntime");
        std::fs::write(&user, b"").unwrap();
        let ours = std::slice::from_ref(&ours);
        let found = |local: &Path, user: Option<&Path>, host: Option<OsString>| {
            options_from(local, user.map(Into::into), host, ours).runtime
        };
        assert_eq!(
            found(&local, Some(&user), host()),
            [
                local.join(name),
                user.clone(),
                app.join(name),
                app_lib.join(name),
                ours[0].join(name),
            ]
        );
        assert_eq!(found(&empty, None, None), [ours[0].join(name)]);
        let options = options_from(&empty, None, None, &[]);
        assert!(options.runtime.is_empty());
        assert_eq!(options.provider, None, "on the CPU");
    }
}
