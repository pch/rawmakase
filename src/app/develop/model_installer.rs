//! Installing and removing AI Denoise's model pack on its own thread, only on
//! the user's choice. What an install does is [`crate::model_install::install`]'s,
//! and which files the pack holds [`crate::ai_denoise::pack`]'s. The
//! [`Installer`] is kept on the editor beside the AI Denoise service. Subject's
//! and Sky's models are the AI masks extension's to install.
use crate::app::shell::host::Wake;
use crate::app::task::lifecycle::Stopping;
use crate::app::worker::Event;
use crate::model_install::{InstallError, Progress};
use std::path::PathBuf;
use std::sync::{Arc, mpsc::Sender};
use std::time::Duration;

/// The pack on disk and the install in progress, if any.
pub(crate) struct Installer {
    /// The pack's folder: [`crate::environment::ai_denoise_model`] in the app. A test passes
    /// one of its own, so it never sees or changes this computer's installed model.
    dir: PathBuf,
    /// What the folder held when last looked at, and when: the files on disk decide
    /// whether the models are installed (a copy made, or deleted, by hand counts), not
    /// a note of what this process did.
    seen: std::cell::Cell<Option<(std::time::Instant, bool)>>,
    progress: Option<Arc<Progress>>,
    thread: Option<std::thread::JoinHandle<()>>,
    removing: bool,
    /// Why the last install failed, until the next one starts.
    failed: Option<String>,
}

impl Installer {
    pub(in crate::app) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            seen: Default::default(),
            progress: None,
            thread: None,
            removing: false,
            failed: None,
        }
    }
    pub(in crate::app) fn installed(&self) -> bool {
        if self.removing {
            return false;
        }
        // Looked at again after a second, so the drawer does not stat on every frame.
        match self.seen.get() {
            Some((at, installed)) if at.elapsed() < Duration::from_secs(1) => installed,
            _ => {
                let installed = crate::ai_denoise::pack::is_installed_in(&self.dir);
                self.seen.set(Some((std::time::Instant::now(), installed)));
                installed
            }
        }
    }
    fn forget(&self) {
        self.seen.set(None);
    }
    /// The folder holding the model's files.
    pub(in crate::app) fn path(&self) -> Option<PathBuf> {
        self.installed().then(|| self.dir.clone())
    }
    pub(in crate::app) fn busy(&self) -> bool {
        self.progress.is_some() || self.removing
    }
    /// Bytes fetched so far and the total, while installing.
    pub(in crate::app) fn progress(&self) -> Option<(u64, u64)> {
        self.progress
            .as_ref()
            .map(|p| (p.fetched(), crate::ai_denoise::pack::bytes()))
    }
    pub(in crate::app) fn cancel(&mut self) {
        if let Some(p) = &self.progress {
            p.cancel();
        }
    }
    /// Why the last install failed, if it did and was not cancelled.
    pub(in crate::app) fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }
    /// Called when the install's event arrives.
    pub(in crate::app) fn finished(&mut self, result: &Result<(), InstallError>) {
        self.progress = None;
        self.thread = None;
        self.failed = match result {
            Ok(()) | Err(InstallError::Cancelled) => None,
            Err(e) => Some(e.to_string()),
        };
        self.forget();
    }
    /// Starts fetching the model, or copying `import`; one install at a time.
    pub(in crate::app) fn install(
        &mut self,
        import: Option<PathBuf>,
        tx: Sender<Event>,
        wake: Wake,
    ) {
        if self.busy() || self.installed() {
            return;
        }
        let progress = Arc::new(Progress::default());
        self.progress = Some(progress.clone());
        self.failed = None;
        let dir = self.dir.clone();
        let spawned = std::thread::Builder::new()
            .name("model-install".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    crate::model_install::install(
                        &dir,
                        &crate::ai_denoise::pack::files(),
                        import.as_deref(),
                        &progress,
                    )
                }))
                .unwrap_or_else(|_| {
                    Err(InstallError::Failed(
                        "the install stopped unexpectedly".into(),
                    ))
                });
                let _ = tx.send(Event::ModelInstalled(result));
                wake();
            });
        match spawned {
            Ok(handle) => self.thread = Some(handle),
            Err(e) => {
                self.progress = None;
                eprintln!("Could not start the model install: {e}");
            }
        }
    }
    /// Cancels an install and hands its thread to the shared shutdown deadline.
    pub(in crate::app) fn stop(&mut self) -> Vec<Stopping> {
        self.cancel();
        vec![Stopping::new(self.thread.take())]
    }
    /// Removes the model from disk: the worker lets go of it first, off the UI
    /// thread, and the files go once it has.
    ///
    /// This one-shot thread stays detached (not joined at exit): `unload()`
    /// waits at most 5 s for the AI Denoise worker to drop its ONNX session,
    /// `remove_dir_all` has no cancel signal, and quitting mid-removal leaves
    /// either a partial directory (treated as uninstalled on next start) or a
    /// removed directory. Running through [`crate::app::task::spawn`] guarantees
    /// `Event::ModelRemoved` is sent even on panic so `removing` cannot leak.
    pub(in crate::app) fn remove(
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
        crate::app::task::spawn(
            tx,
            wake,
            move |tx| {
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
                let _ = tx.send(Event::ModelRemoved(result));
            },
            |tx, message| {
                let _ = tx.send(Event::ModelRemoved(Err(message)));
            },
        );
    }
    pub(in crate::app) fn removed(&mut self) {
        self.removing = false;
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
}
