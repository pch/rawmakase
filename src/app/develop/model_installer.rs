//! Installing and removing the app's model packs on their own thread, only on
//! the user's choice: AI Denoise's ([`DENOISE`], whose files are
//! [`crate::ai_denoise::pack`]'s) and finding people's ([`FACES`],
//! `rawmakase_faces::pack`'s). What an install does is
//! [`crate::model_install::install`]'s. Each [`Installer`] is kept on the editor
//! beside the service that runs its models. Subject's and Sky's models are the AI
//! masks extension's to install.
use crate::app::task::Stopping;
use crate::app::worker::Event;
use crate::model_install::{InstallError, Progress};
use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, mpsc::Sender};
use std::time::Duration;

/// A model pack the app installs: its files, its size, whether a folder holds it,
/// and the event that says an install ended.
#[derive(Clone, Copy)]
pub(crate) struct Pack {
    files: fn() -> Vec<rawmakase_pack::PinnedFile>,
    bytes: fn() -> u64,
    is_installed_in: fn(&std::path::Path) -> bool,
    finished: fn(Result<(), InstallError>) -> Event,
}

/// AI Denoise's model.
pub(crate) const DENOISE: Pack = Pack {
    files: crate::ai_denoise::pack::files,
    bytes: crate::ai_denoise::pack::bytes,
    is_installed_in: crate::ai_denoise::pack::is_installed_in,
    finished: Event::ModelInstalled,
};

/// The face models finding people runs.
pub(crate) const FACES: Pack = Pack {
    files: rawmakase_faces::pack::files,
    bytes: rawmakase_faces::pack::bytes,
    is_installed_in: rawmakase_faces::pack::is_installed_in,
    finished: Event::FaceModelInstalled,
};

/// The pack on disk and the install in progress, if any.
pub(crate) struct Installer {
    pack: Pack,
    /// The pack's folder: [`crate::environment::ai_denoise_model`] in the app for AI
    /// Denoise, [`crate::environment::face_models`] for finding people. A test passes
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
    pub(in crate::app) fn new(pack: Pack, dir: PathBuf) -> Self {
        Self {
            pack,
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
            .map(|p| (p.fetched(), (self.pack.bytes)()))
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
        ctx: egui::Context,
    ) {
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
                ctx.request_repaint();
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
    pub(in crate::app) fn remove(
        &mut self,
        unload: impl FnOnce() + Send + 'static,
        tx: Sender<Event>,
        ctx: egui::Context,
    ) {
        if self.busy() || !self.installed() {
            return;
        }
        self.removing = true;
        let dir = self.dir.clone();
        std::thread::spawn(move || {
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
            ctx.request_repaint();
        });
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
        let mut installer = Installer::new(DENOISE, PathBuf::new());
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
        let installer = Installer::new(DENOISE, dir.path().to_path_buf());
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
}
