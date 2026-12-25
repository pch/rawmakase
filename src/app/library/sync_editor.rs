//! Editor-side wiring for batch Sync Settings, Auto Settings, Auto Negative
//! Levels and Develop presets.
use super::sync::{
    BatchChange, BatchMaskHost, BatchProgress, Decoding, SyncCommand, SyncResult, SyncSource,
    SyncTarget, capture_stops, finished, sync_target, synchronize_with,
};
use crate::app::{Editor, worker::Event};
use crate::catalog::PhotoId;
use anyhow::Result;
use std::sync::Arc;

impl Editor {
    /// The photo Sync takes its settings from: in Develop the open photo, in the
    /// Library the active one of the selection.
    pub(in crate::app) fn sync_source_id(&self) -> Option<PhotoId> {
        match self.core.module {
            crate::app::Module::Develop => self.core.document.catalog_photo,
            crate::app::Module::Library => self.core.library.as_ref()?.selected(),
        }
    }
    /// The source photo, when its settings can be synchronized now.
    fn sync_ready_source(&self) -> Option<PhotoId> {
        let (library, source) = (self.core.library.as_ref()?, self.sync_source_id()?);
        // The open photo may be hidden by the filters and still selected.
        if !self.batch_ready() || !library.is_selected(source) {
            return None;
        }
        // A protected edit (its file changed) shows camera defaults, not its settings.
        // Another photo's edit is read with the targets', and refused there.
        if self.core.document.catalog_photo == Some(source)
            && (self.core.document.metadata.is_none()
                || self.core.document.edit.save_state().is_protected())
        {
            return None;
        }
        Some(source)
    }
    /// The other photos selected with the source photo, which Sync applies to.
    pub(in crate::app) fn sync_targets(&self) -> Vec<SyncTarget> {
        match self.sync_ready_source() {
            Some(source) => self.selected_besides(source),
            None => Vec::new(),
        }
    }
    /// The photos selected besides `source`, in the selection's order.
    pub(in crate::app) fn selected_besides(&self, source: PhotoId) -> Vec<SyncTarget> {
        let Some(library) = &self.core.library else {
            return Vec::new();
        };
        let selected = library.selected_photos();
        // Looked up once: a selection can hold the whole catalog.
        let wanted: std::collections::HashSet<PhotoId> = selected.iter().copied().collect();
        let photos: std::collections::HashMap<PhotoId, &crate::catalog::Photo> = library
            .session
            .photos()
            .iter()
            .filter(|p| wanted.contains(&p.id))
            .map(|p| (p.id, p))
            .collect();
        selected
            .into_iter()
            .filter(|id| *id != source)
            .filter_map(|id| photos.get(&id).copied())
            .map(sync_target)
            .collect()
    }
    /// How many photos Sync would apply to, for a control drawn every frame.
    pub(in crate::app) fn sync_target_count(&self) -> usize {
        let (Some(library), Some(source)) = (&self.core.library, self.sync_ready_source()) else {
            return 0;
        };
        let selected = library.selected_photos();
        selected.len() - usize::from(selected.contains(&source))
    }
    /// The source's settings: the open photo's as Develop has them, or another photo
    /// to read with the targets.
    fn sync_source(&self) -> Option<SyncSource> {
        let id = self.sync_source_id()?;
        if self.core.document.catalog_photo == Some(id) {
            return self
                .current_settings()
                .map(|s| SyncSource::Open(Box::new(s)));
        }
        let photo = self.core.library.as_ref()?.photo(id)?;
        Some(SyncSource::Photo(sync_target(photo)))
    }
    /// Synchronizes the source photo's `groups` to the other selected photos, in the
    /// background; the result arrives as [`Event::Synced`].
    pub(in crate::app) fn start_sync(&mut self, change: BatchChange) {
        debug_assert!(change.has_source());
        // Matching to a photo without aperture, shutter speed and ISO means nothing.
        if change == BatchChange::MatchTotalExposures
            && self.sync_source_id() == self.core.document.catalog_photo
            && self
                .core
                .document
                .metadata
                .as_ref()
                .and_then(capture_stops)
                .is_none()
        {
            self.core
                .messages
                .warn("Match Total Exposures needs this photo's aperture, shutter speed and ISO");
            return;
        }
        let targets = self.sync_targets();
        if targets.is_empty() || self.core.activity.is_busy() || !self.flush() {
            return;
        }
        let Some(source) = self.sync_source() else {
            return;
        };
        let _ = self.run_batch(change, Some(source), targets);
    }
    /// Whether an async job is still going to land on the photo open in
    /// Develop, which a batch that reloads the open photo would discard.
    fn open_document_busy(&self) -> bool {
        self.core.document.pending_lightroom.is_some()
            || self.core.document.auto.is_running()
            || self.core.document.straighten.is_running()
            || self.selection.running().is_some()
            || self.ai_remove.running().is_some()
            || self.core.document.camera_look.is_running()
            || self.core.document.color_checker.is_running()
            || self.core.document.film_dust_detect.is_running()
    }
    /// Whether a batch can change the selected photos now. The open photo's settings
    /// are not final until its Lightroom edit is in, or while an Auto estimate,
    /// Auto Straighten, interactive AI selection, AI Remove, Camera Look fit, ColorChecker or
    /// AI Film Dust detection is still to land on them: the photo opens again after the
    /// batch, so what landed meanwhile would be lost, or saved over what it wrote. Profiles still being imported would resolve
    /// differently photo to photo, and while Read Metadata from Files runs, which
    /// photos have a Lightroom edit can still change.
    pub(in crate::app) fn batch_ready(&self) -> bool {
        let Some(library) = &self.core.library else {
            return false;
        };
        let open_selected = self
            .core
            .document
            .catalog_photo
            .is_some_and(|id| library.is_selected(id));
        !(open_selected && self.open_document_busy())
            && self.core.importing.is_none()
            && !library.rereading()
    }
    /// Every selected photo, the active and the open one included, which Auto
    /// Settings and a preset from the Library apply to.
    pub(in crate::app) fn batch_targets(&self) -> Vec<SyncTarget> {
        let Some(library) = self.core.library.as_ref().filter(|_| self.batch_ready()) else {
            return Vec::new();
        };
        let selected = library.selected_photos();
        // Looked up once: a selection can hold the whole catalog.
        let wanted: std::collections::HashSet<PhotoId> = selected.iter().copied().collect();
        let photos: std::collections::HashMap<PhotoId, &crate::catalog::Photo> = library
            .session
            .photos()
            .iter()
            .filter(|p| wanted.contains(&p.id))
            .map(|p| (p.id, p))
            .collect();
        selected
            .into_iter()
            .filter_map(|id| photos.get(&id).copied())
            .map(sync_target)
            .collect()
    }
    /// How many photos a batch would apply to, for a control drawn every frame.
    pub(in crate::app) fn batch_target_count(&self) -> usize {
        match &self.core.library {
            Some(library) if self.batch_ready() => library.selected_photos().len(),
            _ => 0,
        }
    }
    /// Applies `change`, which has no source photo (Auto Settings, a preset), to
    /// every selected photo, in the background; the result arrives as
    /// [`Event::Synced`]. The open photo, when selected, is saved first.
    pub(in crate::app) fn start_batch(&mut self, change: BatchChange) {
        debug_assert!(!change.has_source());
        let targets = self.batch_targets();
        if targets.is_empty() || self.core.activity.is_busy() || !self.flush() {
            return;
        }
        let _ = self.run_batch(change, None, targets);
    }
    /// Auto Negative Levels on the selected photos that have a negative conversion,
    /// as [`Editor::start_batch`] starts a batch. Only a saved edit holds a
    /// conversion (see [`super::preview_build::converts_a_negative`]), so the
    /// catalog says which photos have one without opening them; the open photo is
    /// saved first. With none among them, the status line says so and nothing runs.
    pub(in crate::app) fn start_negative_levels(&mut self) {
        let targets = self.batch_targets();
        if targets.is_empty() || self.core.activity.is_busy() || !self.flush() {
            return;
        }
        let Some(library) = &self.core.library else {
            return;
        };
        let catalog = library.session.catalog();
        let converted: Result<Vec<SyncTarget>> = targets
            .into_iter()
            .filter_map(|t| match catalog.edit_record(t.id) {
                Ok(record) => record
                    .recipe
                    .as_deref()
                    .is_some_and(super::preview_build::converts_a_negative)
                    .then_some(Ok(t)),
                Err(e) => Some(Err(e)),
            })
            .collect();
        let name = BatchChange::NegativeLevels.name();
        match converted {
            Err(e) => self
                .core
                .messages
                .fail(format!("{name}: the catalog could not be read: {e:#}")),
            Ok(converted) if converted.is_empty() => self.core.messages.warn_with_detail(
                format!("{name}: none of the selected photos has a negative conversion"),
                "Convert a frame in Develop's Negative panel, then sync its conversion to \
                 the others"
                    .into(),
            ),
            Ok(converted) => {
                let _ = self.run_batch(BatchChange::NegativeLevels, None, converted);
            }
        }
    }
    /// Converts `photos`, which a photo source just added, as negatives of `film`
    /// (`None` for each file's own; [`BatchChange::ConvertNegative`]), as
    /// [`Editor::start_batch`] starts a batch: one command for Undo, the open photo
    /// saved first. How many photos the batch began with: 0 when there are none,
    /// while other work holds the catalog, while a batch can't run
    /// (profiles being imported, the Library reading metadata) or when the open
    /// edit can't be saved.
    pub(in crate::app) fn convert_new_negatives(
        &mut self,
        film: Option<crate::model::negative::FilmType>,
        photos: &[PhotoId],
    ) -> usize {
        let Some(library) = &self.core.library else {
            return 0;
        };
        // As `batch_ready`, without its rule about the selection: these photos
        // are new, and none of them is the open one being measured.
        if self.core.importing.is_some() || library.rereading() {
            return 0;
        }
        let wanted: std::collections::HashSet<PhotoId> = photos.iter().copied().collect();
        let targets: Vec<SyncTarget> = library
            .session
            .photos()
            .iter()
            .filter(|p| wanted.contains(&p.id))
            .map(sync_target)
            .collect();
        let began = targets.len();
        if targets.is_empty() || self.core.activity.is_busy() || !self.flush() {
            return 0;
        }
        match self.run_batch(BatchChange::ConvertNegative(film), None, targets) {
            true => began,
            false => 0,
        }
    }
    /// The photos selected besides the one open in Develop, which Paste writes
    /// as a batch.
    pub(in crate::app) fn paste_others(&self) -> Vec<SyncTarget> {
        match self.core.document.catalog_photo {
            Some(open) => self.selected_besides(open),
            None => Vec::new(),
        }
    }
    /// How many photos Paste would write, for a control drawn every frame: in
    /// Develop the open photo and the others selected with it, in the Library
    /// the selection.
    pub(in crate::app) fn paste_target_count(&self) -> usize {
        let Some(library) = &self.core.library else {
            return usize::from(self.core.document.catalog_photo.is_some());
        };
        let selected = library.selected_photos();
        match (self.core.module, self.core.document.catalog_photo) {
            (crate::app::Module::Library, _) => selected.len(),
            (crate::app::Module::Develop, Some(open)) => {
                selected.len() - usize::from(selected.contains(&open)) + 1
            }
            (crate::app::Module::Develop, None) => 0,
        }
    }
    /// Pastes `settings` in `groups` to the selected photos as one batch, the
    /// open photo first as a History step when `with_open`, which the batch
    /// joins in one Undo. Refused, with a note, while a batch runs or the
    /// selection can't be written yet, rather than pasting to some of it.
    pub(in crate::app) fn start_paste(
        &mut self,
        settings: crate::app::develop::settings_transfer::Settings,
        groups: crate::model::settings_groups::GroupSelection,
        with_open: bool,
    ) {
        let targets = if with_open {
            self.paste_others()
        } else {
            self.batch_targets()
        };
        if targets.is_empty() {
            if !with_open {
                self.core.messages.note("Select the photos to paste to");
            }
            return;
        }
        if self.core.activity.is_busy() || !self.batch_ready() {
            self.core
                .messages
                .note("Paste waits for the current work to finish: try again in a moment");
            return;
        }
        if !self.flush() {
            return;
        }
        if with_open {
            // Steps made before go to Auto Sync as usual; the Paste's own step
            // goes to the others with the batch.
            self.sync_undo();
            self.apply_settings(&settings, &groups, "Paste Settings");
            self.batch_joins = self.record_unsynced_steps();
        }
        let change = BatchChange::Paste(groups);
        self.run_batch(change, Some(SyncSource::Open(Box::new(settings))), targets);
        if !self.core.activity.is_syncing() {
            self.batch_joins.clear();
        }
    }
    /// Pastes `settings` in `groups` to the photo open in Develop and any other
    /// selected photos in one batch, when the open photo itself needs an
    /// automatic AI mask generated off the UI thread.
    pub(in crate::app) fn start_paste_with_open_in_batch(
        &mut self,
        settings: crate::app::develop::settings_transfer::Settings,
        groups: crate::model::settings_groups::GroupSelection,
    ) {
        let Some(open) = self.core.document.catalog_photo else {
            return;
        };
        let Some(open_target) = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.photo(open))
            .map(sync_target)
        else {
            return;
        };
        let mut targets = vec![open_target];
        targets.extend(self.paste_others());
        if self.core.activity.is_busy() || !self.batch_ready() || self.open_document_busy() {
            self.core
                .messages
                .note("Paste waits for the current work to finish: try again in a moment");
            return;
        }
        if !self.flush() {
            return;
        }
        let change = BatchChange::Paste(groups);
        self.run_batch(change, Some(SyncSource::Open(Box::new(settings))), targets);
    }
    /// Starts `change` on `targets` on a worker, with everything it reads captured
    /// now: a later change to the raw defaults, demosaic or presets does not reach it.
    /// False when it didn't start: no catalog is open, or other work holds it.
    fn run_batch(
        &mut self,
        change: BatchChange,
        source: Option<SyncSource>,
        targets: Vec<SyncTarget>,
    ) -> bool {
        let Some(library) = &self.core.library else {
            return false;
        };
        let catalog = library.session.catalog().location().clone();
        let (tx, wake) = (self.core.tx.clone(), self.core.wake.clone());
        let defaults = self.core.raw_defaults().clone();
        let decoding = Decoding {
            demosaic: self.core.session.demosaic,
            cache: Some(self.core.libraries.decoded.clone()),
            libraries: self.core.libraries.clone(),
        };
        let progress = Arc::new(
            BatchProgress::new(change.name(), targets.len())
                .with_photos(targets.iter().map(|t| t.id).collect()),
        );
        // Moving to another photo or catalog waits, so neither can see an edit change
        // underneath it.
        if !self.core.activity.begin_sync(progress.clone()) {
            return false;
        }
        let masks = match &change {
            BatchChange::Settings(groups) | BatchChange::Paste(groups)
                if groups.contains(crate::model::settings_groups::SettingGroup::Masking) =>
            {
                let (mask_host, mask_client) =
                    BatchMaskHost::new(&self.core.extensions, wake.clone(), progress.clone());
                self.batch_masks = Some(mask_host);
                Some(mask_client)
            }
            _ => {
                if let Some(mut old) = self.batch_masks.take() {
                    old.cancel(&mut self.core.extensions);
                }
                None
            }
        };
        self.core.messages.note(format!(
            "{} on {}…",
            change.name(),
            crate::app::formatting::plural(targets.len(), "photo", "photos")
        ));
        std::thread::spawn(move || {
            // A panic (in Upright's analysis, say) still finishes the batch.
            let result = finished(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    crate::catalog_environment::catalogs()
                        .open(&catalog)
                        .map(|mut c| {
                            synchronize_with(
                                &mut c,
                                source.as_ref(),
                                &change,
                                &targets,
                                &defaults,
                                &decoding,
                                &progress,
                                masks.as_ref(),
                            )
                        })
                })),
                &change,
                &catalog,
            );
            let _ = tx.send(Event::Synced(Box::new(result)));
            wake();
        });
        true
    }
    /// Gives the Library the photos about to be written, for the grid and
    /// filmstrip to mark: those of the batch running (a Sync, a preset or
    /// Auto Settings on the selection, an extension's proposal) and those
    /// Auto Sync is still to write. Called every frame; a batch's marks go
    /// when it ends, however it ends, and those it wrote stay marked until
    /// their new thumbnails are in (`LibraryCore::edit_pending`). Also the
    /// photos linked to the open one, which Auto Sync, on in Develop, would
    /// write its next edit to.
    pub(in crate::app) fn mark_edits_coming(&mut self) {
        let mut coming: std::collections::HashSet<PhotoId> = self.auto_sync_coming().collect();
        if let Some(batch) = self.core.activity.batch() {
            coming.extend(batch.photos());
        }
        let linked = self.auto_sync_linked();
        if let Some(library) = &mut self.core.library {
            library.set_edits_coming(coming);
            library.set_edits_linked(linked);
        }
    }
    /// The open photo, when a Sync or its Undo wrote `ids`' edits, opens again with
    /// what was written, so nothing stale is saved over it.
    pub(in crate::app) fn reopen_synced(&mut self, ids: &[PhotoId]) {
        if let Some(open) = self.core.document.catalog_photo
            && ids.contains(&open)
            && let Some(path) = self.core.document.path.clone()
        {
            self.core.document.edit.forget_unsaved_changes();
            self.load_raw(path, Some(open));
        }
    }
    /// A finished Sync: one command for Undo, and the top bar naming what failed.
    pub(in crate::app) fn synced(&mut self, result: SyncResult) {
        self.core.activity.finish_sync();
        if let Some(mut masks) = self.batch_masks.take() {
            masks.cancel(&mut self.core.extensions);
        }
        let joins = std::mem::take(&mut self.batch_joins);
        // A result for a catalog no longer open must not reach this one's undo log.
        if self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location())
            != Some(&result.catalog)
        {
            return;
        }
        if result.cancelled {
            // A Paste's own step on the open photo stays, as an Undo of its own.
            let changed = if joins.is_empty() {
                "no photo changed"
            } else {
                "only the open photo changed"
            };
            self.core
                .messages
                .note(format!("{} cancelled: {changed}", result.change.name()));
            return;
        }
        let done = result.synced.len();
        if let Some(library) = &mut self.core.library {
            library.edits_changed(result.synced.iter().map(|e| e.id));
        }
        let synced: Vec<_> = result.synced.iter().map(|e| e.id).collect();
        self.refresh_previews(&synced);
        // From the Library, the photo open in Develop can be among them.
        self.reopen_synced(&synced);
        // The reference photo may be among them.
        self.load_reference();
        if done > 0 {
            let command = Box::new(SyncCommand {
                sequence: crate::app::shell::undo::sequence(),
                change: result.change.clone(),
                edits: result.synced,
            });
            // A Paste's step on the open photo and what the batch wrote are
            // one Undo.
            let command = match joins.is_empty() {
                true => Err(command),
                false => self.core.undo_log.attach_synced(&joins, command),
            };
            if let Err(command) = command {
                self.core
                    .undo_log
                    .push(crate::app::shell::undo::Command::Sync(command));
            }
        }
        let mut status = format!(
            "{}: {} changed",
            result.change.name(),
            crate::app::formatting::plural(done, "photo", "photos")
        );
        for failure in &result.failed {
            status.push_str(&format!(
                " · {} not changed: {}",
                failure.name, failure.reason
            ));
        }
        for sentence in result.masks.sentences(true) {
            status.push_str(&format!(" · {sentence}"));
        }
        for note in &result.notes {
            status.push_str(&format!(" · {}: {}", note.name, note.note));
        }
        if !result.failed.is_empty() && done == 0 {
            self.core.messages.fail(status);
        } else if !result.failed.is_empty()
            || !result.notes.is_empty()
            || result.masks.any_left_off()
        {
            self.core.messages.warn(status);
        } else {
            self.core.messages.done(status);
        }
    }
}

#[cfg(test)]
#[path = "sync_editor_tests.rs"]
mod editor_tests;
