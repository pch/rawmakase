//! Build Editable Previews orchestration and progress bar UI (worker and queue
//! state live in [`super::editable_previews_worker`]).
pub(in crate::app) use super::editable_previews_worker::Queued;
use super::editable_previews_worker::{Item, Outcome};
use super::preview_build::{Clicked, ProgressText, progress_bar};
#[cfg(test)]
use super::previews::Pace;
use crate::app::Editor;
use crate::app::ui::widgets::plural;
#[cfg(test)]
use crate::app::worker::editable_preview::Copies;
#[cfg(test)]
use crate::catalog::EditablePreview;
use crate::catalog::PhotoId;
use crate::storage::Identity;
use eframe::egui;
#[cfg(test)]
use rawmakase_cancel::Cancel;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;
#[cfg(test)]
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};

impl Editor {
    /// Build Editable Previews for `ids`: each online RAW's master, once.
    /// Offline photos and other files are skipped and counted; a copy already
    /// of the original as it is costs only reading its identity.
    pub(in crate::app) fn build_editable_previews(
        &mut self,
        ids: &[PhotoId],
    ) -> Result<Queued, String> {
        // Results already in are recorded first, so none is taken for a file
        // no row names below.
        self.poll_editable_builds();
        let Some(library) = &self.core.library else {
            return Err("No catalog is open".into());
        };
        let catalog = library.session.catalog();
        let location = catalog.location().clone();
        let folder = catalog.editable_previews_folder();
        let mut items: Vec<Item> = Vec::new();
        let mut skipped = 0;
        for &id in ids {
            let Some(photo) = library.photo(id) else {
                continue;
            };
            let master = photo.master.unwrap_or(photo.id);
            if items.iter().any(|item| item.photo == master) {
                continue;
            }
            if library.export_refusal(id).is_some() || !crate::storage::is_raw(&photo.path) {
                skipped += 1;
                continue;
            }
            let recorded = catalog
                .editable_preview(master)
                .map_err(|e| format!("The catalog could not be read: {e:#}"))?;
            items.push(Item {
                catalog: location.clone(),
                photo: master,
                name: photo.filename.clone(),
                path: photo.path.clone(),
                demosaic: self.core.session.demosaic,
                decode_cache: self.core.libraries.decoded.clone(),
                folder: folder.clone(),
                recorded,
                discards: self.core.editable_builds.discards,
            });
        }
        // Files no row names, left by a removal or a build or discard whose
        // deletion failed, go while nothing is being built that could still
        // record one.
        if self.core.editable_builds.settled() {
            delete_orphans(library);
        }
        let wake = self.core.wake.clone();
        let copies = self.core.copies().clone();
        let builds = &mut self.core.editable_builds;
        if builds.catalog.as_ref() != Some(&location) {
            if let Some(builder) = &builds.builder {
                builder.cancel();
            }
            builds.catalog = Some(location);
        }
        let queued = builds.builder(&copies, &wake).submit(items);
        Ok(Queued { queued, skipped })
    }

    /// The thumbnail menu's Build Editable Previews.
    pub(in crate::app) fn build_editable_previews_from_menu(&mut self, ids: &[PhotoId]) {
        match self.build_editable_previews(ids) {
            Ok(queued) => self.core.messages.note(queued_message(queued)),
            Err(e) => self
                .core
                .messages
                .fail(format!("Editable previews not built: {e}")),
        }
    }

    /// Discard Editable Previews for `ids`: their masters' builds not started
    /// are dropped and the one under way stopped, the catalog forgets their
    /// copies in one transaction, and the files go once it has committed. A
    /// catalog that refuses leaves everything as it was; a file that can't be
    /// deleted is reported, and is deleted by the next sweep, Build or Discard.
    pub(in crate::app) fn discard_editable_previews(&mut self, ids: &[PhotoId]) {
        self.poll_editable_builds();
        let Some(library) = &mut self.core.library else {
            return;
        };
        let masters: Vec<PhotoId> = ids
            .iter()
            .filter_map(|id| library.photo(*id))
            .map(|photo| photo.master.unwrap_or(photo.id))
            .collect();
        let builds = &mut self.core.editable_builds;
        builds.discards += 1;
        for master in &masters {
            builds.discarded.insert(*master, builds.discards);
        }
        if let Some(builder) = &builds.builder {
            builder.drop_builds(Some(&masters));
        }
        let files = match library.session.discard_editable_previews(ids) {
            Ok(files) => files,
            Err(e) => {
                self.core
                    .messages
                    .fail(format!("Editable previews not discarded: {e:#}"));
                return;
            }
        };
        let folder = library.session.catalog().editable_previews_folder();
        let mut failed: Vec<String> = files
            .iter()
            .filter_map(|file| delete(&folder, file).err())
            .collect();
        if builds.settled() {
            failed.extend(delete_orphans(library));
        }
        library.editable_previews_changed();
        match failed.first() {
            None => self.core.messages.note(format!(
                "Discarded the editable previews of {}",
                plural(files.len(), "photo", "photos")
            )),
            Some(first) => self.core.messages.fail(format!(
                "Discarded the editable previews of {}, but {} could not be deleted ({first}); \
                 the next Build or Discard deletes them",
                plural(files.len(), "photo", "photos"),
                plural(failed.len(), "file", "files")
            )),
        }
    }

    /// Every frame: takes finished builds and records those that still apply,
    /// then deletes the files of photos removed since.
    pub(in crate::app) fn poll_editable_builds(&mut self) {
        self.take_editable_builds();
        self.sweep_editable_previews();
    }

    /// Deletes the files no row names once a change that may have removed
    /// photos has committed: the catalog session starts a new generation for
    /// each such change, whichever workflow made it. While a build is under way
    /// or its file not yet recorded, it waits until nothing could still record
    /// one. A file that can't be deleted stays for the next change, Build or
    /// Discard.
    fn sweep_editable_previews(&mut self) {
        let Some(library) = &self.core.library else {
            return;
        };
        let generation = library.session.generation();
        let builds = &mut self.core.editable_builds;
        if builds.swept == Some(generation) || !builds.settled() {
            return;
        }
        builds.swept = Some(generation);
        delete_orphans(library);
    }

    /// Takes finished builds and records those that still apply. Another
    /// catalog cancels the builds of the last one, whose late results are
    /// dropped.
    fn take_editable_builds(&mut self) {
        let current = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone());
        let builds = &mut self.core.editable_builds;
        if builds.catalog.is_some() && builds.catalog != current {
            if let Some(builder) = &builds.builder {
                builder.cancel();
            }
            builds.catalog = None;
        }
        let Some(builder) = &builds.builder else {
            return;
        };
        let mut finished = Vec::new();
        loop {
            match builder.try_recv() {
                Ok(done) => finished.push(done),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The worker is gone: nothing more will finish.
                    builds.builder = None;
                    builds.catalog = None;
                    self.core
                        .messages
                        .fail("Editable previews stopped being built");
                    break;
                }
            }
        }
        let built = finished
            .iter()
            .filter(|done| matches!(done.outcome, Outcome::Built { .. }))
            .count();
        let mut changed = false;
        for done in finished {
            if let Outcome::Built { file, original } = done.outcome {
                changed |= self.record_build(&done.item, &file, &original);
            }
        }
        // Recorded (or deleted as no longer wanted) on this thread, before any
        // cleanup can run: their files are not orphans until now.
        if built > 0
            && let Some(builder) = &self.core.editable_builds.builder
        {
            builder.mark_recorded(built);
        }
        if changed && let Some(library) = &mut self.core.library {
            library.editable_previews_changed();
        }
    }

    /// Records the copy `file` built of `item`'s original as `original` names
    /// it, if it still applies; else deletes the file, unless a row names it.
    /// Returns whether the catalog changed.
    fn record_build(&mut self, item: &Item, file: &str, original: &Identity) -> bool {
        let discarded = self.core.editable_builds.discarded_since(item);
        let Some(library) = self
            .core
            .library
            .as_mut()
            .filter(|l| *l.session.catalog().location() == item.catalog)
        else {
            // Another catalog: its rows can't be read here, so only the copy
            // recorded when asked is known to name a file.
            if item.recorded.as_ref().is_none_or(|r| r.file != file) {
                let _ = delete(&item.folder, file);
            }
            return false;
        };
        let now = library.session.catalog().editable_preview(item.photo);
        // Still the master, of the same file, with the same copy recorded: a
        // photo Set Copy as Master made a virtual copy since has its master's
        // copy, which another build makes.
        let applies = !discarded
            && library
                .photo(item.photo)
                .is_some_and(|p| p.master.is_none() && p.path == item.path)
            && now.as_ref().ok() == Some(&item.recorded);
        // Recorded under the name the catalog makes from the identity, which is
        // the name the copy was written under (`build_one`).
        let recorded = applies
            .then(|| {
                library
                    .session
                    .record_editable_preview(item.photo, original)
            })
            .transpose();
        match recorded {
            Ok(Some(replaced)) => {
                if let Some(replaced) = replaced {
                    let _ = delete(&item.folder, &replaced);
                }
                true
            }
            other => {
                if let Err(e) = other {
                    self.core.messages.fail(format!(
                        "The editable preview of {} could not be recorded: {e:#}",
                        item.name
                    ));
                }
                // Any row naming the file keeps it, not only this photo's: Set
                // Copy as Master moves a row to another photo with its file's
                // name. A catalog that can't be read keeps it too; a file no
                // row names goes with the next cleanup.
                let named = library
                    .session
                    .catalog()
                    .editable_previews()
                    .map_or(true, |rows| rows.iter().any(|r| r.file == file));
                if !named {
                    let _ = delete(&item.folder, file);
                }
                false
            }
        }
    }

    /// "Building editable previews 3 / 12" with its Cancel in the top bar, then
    /// what could not be built until it is dismissed.
    pub(in crate::app) fn editable_build_progress(&mut self, ui: &mut egui::Ui) {
        let Some(progress) = self.core.editable_builds.progress() else {
            return;
        };
        let clicked = progress_bar(
            ui,
            &progress,
            ProgressText {
                running: "Building editable previews",
                failed: ("editable preview", "editable previews"),
                cancel: "Stop building editable previews",
                id: "cancel-editable-build",
            },
        );
        if let Some(builder) = &self.core.editable_builds.builder {
            match clicked {
                Some(Clicked::Cancel) => builder.cancel(),
                Some(Clicked::Dismiss) => builder.dismiss(),
                None => {}
            }
        }
    }
}

/// Deletes `file` from the copies `folder`; a file already gone is deleted.
fn delete(folder: &Path, file: &str) -> Result<(), String> {
    match std::fs::remove_file(folder.join(file)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{file}: {e}")),
    }
}

/// Deletes the files in `library`'s copies folder no row names; returns what
/// could not be deleted.
fn delete_orphans(library: &crate::app::library::LibraryCore) -> Vec<String> {
    match library.session.catalog().editable_preview_orphans() {
        Ok(orphans) => orphans
            .iter()
            .filter_map(|path| {
                std::fs::remove_file(path)
                    .err()
                    .filter(|e| e.kind() != std::io::ErrorKind::NotFound)
                    .map(|e| format!("{}: {e}", path.display()))
            })
            .collect(),
        Err(e) => vec![format!("{e:#}")],
    }
}

/// "Building 12 editable previews · 3 skipped (offline, or not a RAW)".
pub(in crate::app) fn queued_message(queued: Queued) -> String {
    let mut line = match queued.queued {
        0 => "No editable previews to build".to_string(),
        n => format!(
            "Building {}",
            plural(n, "editable preview", "editable previews")
        ),
    };
    if queued.skipped > 0 {
        line.push_str(&format!(
            " · {} skipped (offline, or not a RAW)",
            queued.skipped
        ));
    }
    line
}

#[cfg(test)]
mod tests;
