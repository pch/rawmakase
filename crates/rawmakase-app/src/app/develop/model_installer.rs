//! Installing and removing the app's model packs on their own thread, only on
//! the user's choice: AI Denoise's ([`DENOISE`], whose files are
//! [`crate::ai_denoise::pack`]'s), finding people's ([`FACES`],
//! `rawmakase_faces::pack`'s) and AI Film Dust Removal's ([`FILM_DUST`],
//! `rawmakase_dust::pack`'s). What an install does is
//! [`crate::model_install::install`]'s. Each [`Installer`] is kept on the editor
//! beside the service that runs its models. Subject's and Sky's models are the AI
//! masks extension's to install.
use crate::app::shell::host::Wake;
use crate::app::task::lifecycle::Stopping;
use crate::app::worker::Event;
use crate::model_install::{InstallError, Progress};
use std::path::PathBuf;
use std::sync::{Arc, mpsc::Sender};
use std::time::Duration;

/// A model pack the app installs: its files, its size, whether a folder holds it,
/// and the events that say an install and a removal ended.
#[derive(Clone, Copy)]
pub(crate) struct Pack {
    files: fn() -> Vec<rawmakase_pack::PinnedFile>,
    bytes: fn() -> u64,
    is_installed_in: fn(&std::path::Path) -> bool,
    finished: fn(Result<(), InstallError>) -> Event,
    removed: fn(Result<(), String>) -> Event,
}

/// AI Denoise's model.
pub(crate) const DENOISE: Pack = Pack {
    files: crate::ai_denoise::pack::files,
    bytes: crate::ai_denoise::pack::bytes,
    is_installed_in: crate::ai_denoise::pack::is_installed_in,
    finished: Event::ModelInstalled,
    removed: Event::ModelRemoved,
};

/// AI Upscale's model.
pub(crate) const UPSCALE: Pack = Pack {
    files: crate::ai_upscale::pack::files,
    bytes: crate::ai_upscale::pack::bytes,
    is_installed_in: crate::ai_upscale::pack::is_installed_in,
    finished: Event::UpscaleModelInstalled,
    removed: Event::UpscaleModelRemoved,
};

/// The face models finding people runs.
pub(crate) const FACES: Pack = Pack {
    files: rawmakase_faces::pack::files,
    bytes: rawmakase_faces::pack::bytes,
    is_installed_in: rawmakase_faces::pack::is_installed_in,
    finished: Event::FaceModelInstalled,
    removed: Event::ModelRemoved,
};

/// AI Film Dust Removal's model.
pub(crate) const FILM_DUST: Pack = Pack {
    files: rawmakase_dust::pack::files,
    bytes: rawmakase_dust::pack::bytes,
    is_installed_in: rawmakase_dust::pack::is_installed_in,
    finished: Event::FilmDustModelInstalled,
    removed: Event::FilmDustModelRemoved,
};

/// Depth Range masks' monocular depth model.
pub(crate) const DEPTH: Pack = Pack {
    files: rawmakase_depth::pack::files,
    bytes: rawmakase_depth::pack::bytes,
    is_installed_in: rawmakase_depth::pack::is_installed_in,
    finished: Event::DepthModelInstalled,
    removed: Event::DepthModelRemoved,
};

/// The pack on disk and the install in progress, if any.
pub struct Installer {
    pack: Pack,
    /// The pack's folder: [`crate::environment::ai_denoise_model`] in the app for AI
    /// Denoise, [`crate::app::library::people::models_dir`] for finding people. A
    /// test passes one of its own, so it never sees or changes this computer's
    /// installed model.
    dir: PathBuf,
    /// What the folder held when last looked at, and when: the files on disk decide
    /// whether the models are installed (a copy made, or deleted, by hand counts), not
    /// a note of what this process did.
    seen: std::cell::Cell<Option<(std::time::Instant, bool)>>,
    progress: Option<Arc<Progress>>,
    /// The install's thread, or a removal's that waits for `running`: one or the
    /// other, never both ([`Installer::busy`]). The exit sequence waits for it.
    thread: Option<std::thread::JoinHandle<()>>,
    /// Threads running the model that the app starts itself ([`Installer::track`]):
    /// AI Film Dust Removal's detections, also once cancelled. A removal and the
    /// exit sequence wait for them, so the model's files and ONNX Runtime are
    /// never taken from under a running call.
    running: Vec<std::thread::JoinHandle<()>>,
    removing: bool,
    /// Why the last install failed, until the next one starts.
    failed: Option<String>,
}

impl Installer {
    /// AI Denoise's pack in `dir`.
    pub fn new(dir: PathBuf) -> Self {
        Self::of(DENOISE, dir)
    }
    /// AI Upscale's pack in `dir`.
    pub fn upscale(dir: PathBuf) -> Self {
        Self::of(UPSCALE, dir)
    }
    /// The face models' pack in `dir`.
    pub fn faces(dir: PathBuf) -> Self {
        Self::of(FACES, dir)
    }
    /// AI Film Dust Removal's pack in `dir`
    /// ([`crate::app::develop::film_dust::model_dir`] in the app).
    pub fn film_dust(dir: PathBuf) -> Self {
        Self::of(FILM_DUST, dir)
    }
    /// Depth Range masks' pack in `dir`
    /// ([`crate::app::develop::depth_mask::model_dir`] in the app).
    pub fn depth(dir: PathBuf) -> Self {
        Self::of(DEPTH, dir)
    }
    /// Keeps the thread of a run of the model, for a removal and the exit sequence
    /// to wait for.
    pub fn track(&mut self, run: std::thread::JoinHandle<()>) {
        self.running.retain(|h| !h.is_finished());
        self.running.push(run);
    }
    fn of(pack: Pack, dir: PathBuf) -> Self {
        Self {
            pack,
            dir,
            seen: Default::default(),
            progress: None,
            thread: None,
            running: Vec::new(),
            removing: false,
            failed: None,
        }
    }
    pub fn installed(&self) -> bool {
        if self.removing {
            return false;
        }
        // Looked at again after a second, so the drawer does not stat on every frame.
        match self.seen.get() {
            Some((at, installed)) if at.elapsed() < Duration::from_secs(1) => installed,
            _ => {
                let installed = (self.pack.is_installed_in)(&self.dir);
                self.seen.set(Some((std::time::Instant::now(), installed)));
                installed
            }
        }
    }
    fn forget(&self) {
        self.seen.set(None);
    }
    /// The folder holding the model's files.
    pub fn path(&self) -> Option<PathBuf> {
        self.installed().then(|| self.dir.clone())
    }
    pub fn busy(&self) -> bool {
        self.progress.is_some() || self.removing
    }
    /// Bytes fetched so far and the total, while installing.
    pub fn progress(&self) -> Option<(u64, u64)> {
        self.progress
            .as_ref()
            .map(|p| (p.fetched(), (self.pack.bytes)()))
    }
    pub fn cancel(&mut self) {
        if let Some(p) = &self.progress {
            p.cancel();
        }
    }
    /// Why the last install failed, if it did and was not cancelled.
    pub fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }
    /// Called when the install's event arrives.
    pub fn finished(&mut self, result: &Result<(), InstallError>) {
        self.progress = None;
        self.thread = None;
        self.failed = match result {
            Ok(()) | Err(InstallError::Cancelled) => None,
            Err(e) => Some(e.to_string()),
        };
        self.forget();
    }
    /// Starts fetching the model, or copying `import`; one install at a time.
    pub fn install(&mut self, import: Option<PathBuf>, tx: Sender<Event>, wake: Wake) {
        if self.busy() || self.installed() {
            return;
        }
        let progress = Arc::new(Progress::default());
        self.progress = Some(progress.clone());
        self.failed = None;
        let dir = self.dir.clone();
        let pack = self.pack;
        let spawned = std::thread::Builder::new()
            .name("model-install".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    crate::model_install::install(
                        &dir,
                        &(pack.files)(),
                        import.as_deref(),
                        &progress,
                    )
                }))
                .unwrap_or_else(|_| {
                    Err(InstallError::Failed(
                        "the install stopped unexpectedly".into(),
                    ))
                });
                let _ = tx.send((pack.finished)(result));
                wake();
            });
        match spawned {
            Ok(handle) => self.thread = Some(handle),
            Err(e) => {
                // Without progress the drawer offers the install again, beside why.
                self.progress = None;
                self.failed = Some(format!("could not start the install: {e}"));
            }
        }
    }
    /// Cancels an install and hands its thread, and those of runs of the model,
    /// to the shared shutdown deadline.
    pub fn stop(&mut self) -> Vec<Stopping> {
        self.cancel();
        let mut stopping = vec![Stopping::new(self.thread.take())];
        stopping.extend(self.running.drain(..).map(|h| Stopping::new(Some(h))));
        stopping
    }
    /// Removes the model from disk: the worker lets go of it first, off the UI
    /// thread, and the files go once it has.
    ///
    /// This one-shot thread stays detached (not joined at exit): `unload()`
    /// waits at most 5 s for the AI Denoise worker to drop its ONNX session,
    /// `remove_dir_all` has no cancel signal, and quitting mid-removal leaves
    /// either a partial directory (treated as uninstalled on next start) or a
    /// removed directory. Running through [`crate::app::task::spawn_joinable`]
    /// guarantees the pack's removed event is sent even on panic so `removing`
    /// cannot leak.
    ///
    /// With runs of the model tracked ([`Installer::track`]) it waits for them
    /// first, cancelled by the caller, and is kept for the exit sequence to wait
    /// for in their place.
    pub fn remove(
        &mut self,
        unload: impl FnOnce() + Send + 'static,
        tx: Sender<Event>,
        wake: crate::app::shell::host::Wake,
    ) {
        if self.busy() || !self.installed() {
            return;
        }
        self.removing = true;
        let dir = self.dir.clone();
        let removed = self.pack.removed;
        let running = std::mem::take(&mut self.running);
        let waits = !running.is_empty();
        let removal = crate::app::task::spawn_joinable(
            tx,
            wake,
            move |tx| {
                for run in running {
                    let _ = run.join();
                }
                unload();
                let result = std::fs::remove_dir_all(&dir)
                    .or_else(|e| {
                        if e.kind() == std::io::ErrorKind::NotFound {
                            Ok(())
                        } else {
                            Err(e)
                        }
                    })
                    .map_err(|e| e.to_string());
                let _ = tx.send(removed(result));
            },
            move |tx, message| {
                let _ = tx.send(removed(Err(message)));
            },
        );
        if waits {
            self.thread = Some(removal);
        }
    }
    pub fn removed(&mut self) {
        self.removing = false;
        self.thread = None;
        self.forget();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_install_says_why_until_the_next_one() {
        let mut installer = Installer::new(PathBuf::new());
        installer.finished(&Err(InstallError::Failed(
            "could not download the model: timed out".into(),
        )));
        assert_eq!(
            installer.failure(),
            Some("could not download the model: timed out")
        );
        installer.finished(&Err(InstallError::Cancelled));
        assert_eq!(installer.failure(), None);
    }

    /// The installer looks only in the folder it was given: a model installed
    /// elsewhere on this computer is not its, and one placed in its folder is.
    #[test]
    fn the_installer_looks_only_in_its_own_folder() {
        use rawmakase_pack::{RECEIPT, receipt};
        let dir = tempfile::tempdir().unwrap();
        let installer = Installer::new(dir.path().to_path_buf());
        assert!(!installer.installed());
        assert_eq!(installer.path(), None);
        let files = crate::ai_denoise::pack::files();
        for file in &files {
            std::fs::File::create(dir.path().join(file.name))
                .unwrap()
                .set_len(file.size_bytes)
                .unwrap();
        }
        std::fs::write(dir.path().join(RECEIPT), receipt(&files)).unwrap();
        installer.forget();
        assert!(installer.installed());
        assert_eq!(installer.path().as_deref(), Some(dir.path()));
    }

    #[test]
    fn a_panicking_unload_during_removal_reports_error_and_clears_busy() {
        use rawmakase_pack::{RECEIPT, receipt};
        let dir = tempfile::tempdir().unwrap();
        let files = crate::ai_denoise::pack::files();
        for file in &files {
            std::fs::File::create(dir.path().join(file.name))
                .unwrap()
                .set_len(file.size_bytes)
                .unwrap();
        }
        std::fs::write(dir.path().join(RECEIPT), receipt(&files)).unwrap();

        let mut installer = Installer::new(dir.path().to_path_buf());
        assert!(installer.installed());
        let (tx, rx) = std::sync::mpsc::channel();
        installer.remove(
            || panic!("unload exploded"),
            tx,
            crate::app::shell::host::noop_wake(),
        );
        assert!(installer.busy());

        let event = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("panic during remove must still send Event::ModelRemoved");
        match event {
            Event::ModelRemoved(Err(msg)) => {
                assert!(msg.contains("unload exploded"), "unexpected error: {msg}");
            }
            _ => panic!("expected Event::ModelRemoved(Err(..))"),
        }
        installer.removed();
        assert!(!installer.busy());
    }

    /// A removal waits for the runs of the model it was given, and is itself
    /// waited for at exit in their place: the pack stays while one runs.
    #[test]
    fn a_removal_waiting_for_a_run_is_waited_for_at_exit() {
        use crate::app::task::wait_for;
        use rawmakase_pack::{RECEIPT, receipt};
        let dir = tempfile::tempdir().unwrap();
        let files = rawmakase_dust::pack::files();
        for file in &files {
            std::fs::File::create(dir.path().join(file.name))
                .unwrap()
                .set_len(file.size_bytes)
                .unwrap();
        }
        std::fs::write(dir.path().join(RECEIPT), receipt(&files)).unwrap();
        let mut installer = Installer::film_dust(dir.path().to_path_buf());
        assert!(installer.installed());
        let (release, held) = std::sync::mpsc::channel::<()>();
        installer.track(std::thread::spawn(move || {
            let _ = held.recv();
        }));
        let (tx, rx) = std::sync::mpsc::channel();
        installer.remove(|| {}, tx, crate::app::shell::host::noop_wake());
        assert!(installer.busy());

        let waited = wait_for(installer.stop(), Duration::from_millis(100));
        assert_eq!(waited.detached, 1, "the removal is still joining the run");
        assert!(dir.path().exists(), "the pack stays while the model runs");

        release.send(()).unwrap();
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::FilmDustModelRemoved(Ok(()))) => {}
            _ => panic!("the removal did not report"),
        }
        installer.removed();
        assert!(!installer.busy() && !installer.installed());
    }
}
