//! Headless worker-event intake, autosave completion, and safe document/catalog
//! transitions on [`AppCore`].
use crate::app::catalog::types::ReadyCatalog;
use crate::app::core::AppCore;
use crate::app::develop::autosave::{Finished, Job, Target};
use crate::app::library::core::LibraryCore;
use crate::app::shell::messages_state::Topic;
use crate::app::worker::Event;
use crate::catalog::{CatalogLocation, PhotoId};
use crate::edit_session::save_state::{SaveState, SaveTicket};
use crate::session::Module;
use std::sync::Arc;
use std::time::{Duration, Instant};

const UNIDENTIFIED: &str = "the photo's file could not be read when it was opened";

impl AppCore {
    /// Builds a headless [`LibraryCore`] from a catalog opened on a worker.
    pub fn install_ready_catalog(&self, ready: ReadyCatalog) -> Box<LibraryCore> {
        let mut library = LibraryCore::from_ready(ready, self.wake.clone(), &self.libraries);
        library.set_extension_filters(self.extensions.filters.clone());
        library.set_sdr_rendition(self.session.sdr_rendition);
        library.sync_background_pause(
            self.core_work_pauses_checksums(),
            self.session.checksums_paused,
        );
        Box::new(library)
    }

    /// Like [`Self::install_ready_catalog`], deferring the initial availability
    /// scan until [`LibraryCore::start_initial_availability`] runs after
    /// restoring the session source or selecting newly added folders.
    pub fn install_ready_catalog_deferred(&self, ready: ReadyCatalog) -> Box<LibraryCore> {
        let mut library =
            LibraryCore::from_ready_deferred(ready, self.wake.clone(), &self.libraries);
        library.set_extension_filters(self.extensions.filters.clone());
        library.set_sdr_rendition(self.session.sdr_rendition);
        library.sync_background_pause(
            self.core_work_pauses_checksums(),
            self.session.checksums_paused,
        );
        Box::new(library)
    }

    /// Closes the open Develop document's core state (messages, gestures,
    /// edit session, load generation, preset/look document caches).
    pub fn close_document_core(&mut self) {
        self.settle_open_save_banners();
        self.messages.settle(Topic::Load);
        self.messages.settle(Topic::Render);
        self.clear_gesture_holds();
        self.document.close();
        self.sync_unsaved_edits();
        self.filter_notices.clear();
        self.presets.clear_document();
        self.looks.clear_document();
    }

    /// Safely replaces the open catalog headlessly: closes any open Develop
    /// document (so a stale `document.catalog_photo` can never be paired with
    /// the new catalog), clears cross-catalog undo history when switching
    /// catalogs, absorbs catalog messages, and switches to Library.
    ///
    /// Callers switching away from a dirty Develop document must flush it first
    /// (for example via [`Self::flush_dirty_edit_by`]) before invoking this.
    pub fn replace_library_core(&mut self, mut library: Box<LibraryCore>) {
        self.close_document_core();
        self.messages.absorb(&mut library.messages);
        if self
            .library
            .as_ref()
            .is_some_and(|old| old.sidecar_manual_running())
        {
            self.messages.warn("Save Metadata to Files was interrupted");
        }
        let reloaded = self.library.as_ref().is_some_and(|old| {
            old.session.catalog().location() == library.session.catalog().location()
        });
        if !reloaded {
            let until = Instant::now() + crate::app::work_core::DEADLINE;
            while self.autosave.busy() && self.wait_autosave_until(until) {}
            self.undo_log.clear();
        }
        self.library = Some(library);
        self.module = Module::Library;
        self.reconcile_autosave_with_catalog(reloaded);
    }

    /// Starts saving the open edit to its catalog photo, or returns `None` when
    /// there is nothing to save or no catalog photo is open.
    pub fn start_save_core(&mut self) -> Option<Result<Job, ()>> {
        let to = match self.save_target_core()? {
            Ok(to) => to,
            Err(error) => {
                if !self.document.edit.fail_save(error.into()) {
                    return None;
                }
                self.messages
                    .fail_on(Topic::Save, format!("Edits not saved: {error}"));
                return Some(Err(()));
            }
        };
        let edit = self.document.edit.begin_save()?;
        Some(Ok(Job {
            to,
            edit,
            export: self.document.export.clone(),
        }))
    }

    /// Finishes save `ticket` as failed with `error` and reports it.
    pub(crate) fn save_failed_core(&mut self, ticket: SaveTicket, error: String) {
        self.messages
            .fail_on(Topic::Save, format!("Edits not saved: {error}"));
        self.document.edit.finish_save(ticket, Err(error));
    }

    /// Resolves the catalog target for the currently open Develop photo.
    pub(crate) fn save_target_core(&self) -> Option<Result<Target, &'static str>> {
        let raw = self.document.path.clone()?;
        let (Some(library), Some(photo)) = (&self.library, self.document.catalog_photo) else {
            return None;
        };
        let Some(source) = self.document.file.clone() else {
            return Some(Err(UNIDENTIFIED));
        };
        Some(Ok(Target {
            catalog: library.session.catalog().location().clone(),
            photo,
            raw,
            source,
            recorded: self
                .document
                .from
                .editable_preview()
                .map(|copy| copy.original.clone()),
        }))
    }

    /// Enqueues the open document's edit on the background autosave worker
    /// without blocking on any save already in flight.
    ///
    /// Returns `true` when nothing needs saving, when the exact current edit is
    /// already in flight on the autosave worker, or when a new save was queued.
    /// Returns `false` only on an immediate failure (unidentified file or
    /// unable to start the autosave thread).
    pub fn enqueue_open_save(&mut self) -> bool {
        if let SaveState::Saving {
            ticket,
            changed: None,
        } = *self.document.edit.save_state()
            && self.autosave.has_in_flight_ticket(ticket)
        {
            return true;
        }
        let job = match self.start_save_core() {
            None => {
                self.sync_unsaved_edits();
                return true;
            }
            Some(Err(())) => return false,
            Some(Ok(job)) => job,
        };
        let ticket = job.edit.ticket;
        // A saver lost since the last save is drained and started again by a
        // second submit.
        let submitted = self.autosave.submit(job, &self.wake).or_else(|job| {
            self.poll_autosave_core();
            self.autosave.submit(*job, &self.wake)
        });
        if submitted.is_err() {
            self.save_failed_core(ticket, "the autosave thread could not start".into());
            return false;
        }
        self.sync_unsaved_edits();
        true
    }

    /// Whether `photo` in the open catalog has an in-flight, queued or
    /// failed-retained background autosave.
    pub fn has_unsaved_autosave_for(&self, photo: PhotoId) -> bool {
        let Some(library) = &self.library else {
            return false;
        };
        self.autosave
            .has_unsaved_for(library.session.catalog().location(), photo)
    }

    /// The newest in-flight, queued or failed-retained background save for
    /// `photo` in the open catalog, with its error when retained as failed.
    pub fn unsaved_autosave_for(&self, photo: PhotoId) -> Option<(Arc<Job>, Option<String>)> {
        let library = self.library.as_ref()?;
        self.autosave
            .pending_for(library.session.catalog().location(), photo)
            .map(|(job, error)| (Arc::clone(job), error.map(str::to_owned)))
    }

    /// Keeps `LibraryCore::unsaved_edits` equal to the exact set of photos in
    /// the open catalog with unsaved edits (either queued/retained on
    /// `self.autosave` or dirty on the open Develop document).
    pub(crate) fn sync_unsaved_edits(&mut self) {
        let Some(library) = &mut self.library else {
            return;
        };
        let location = library.session.catalog().location();
        let mut unsaved = self.autosave.unsaved_photos_for(location);
        if self.document.edit.save_state().needs_save()
            && let Some(photo) = self.document.catalog_photo
        {
            unsaved.insert(photo);
        }
        library.unsaved_edits = unsaved;
    }

    fn retire_save_banner(&mut self, banner: Option<String>) {
        if let Some(banner) = banner
            && !self.autosave.has_failed_banner(&banner)
        {
            self.messages
                .settle_matching(Topic::Save, |text| text == banner);
        }
    }

    /// Abandons any in-flight autosaves and removes any failed-retained autosave
    /// for `photo` in the open catalog (when reopening adopts a retained failure,
    /// when the file on disk was replaced, or when the photo was removed),
    /// retiring that photo's save-failure banner without hiding other photos'
    /// unresolved failures.
    pub fn discard_autosave_for(&mut self, photo: PhotoId) {
        if let Some(catalog) = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        {
            let banner = self.autosave.discard_for(&catalog, photo);
            self.sync_unsaved_edits();
            self.retire_save_banner(banner);
            if !self.document.edit.save_state().needs_save() {
                self.settle_open_save_banners();
            }
        }
    }

    /// Drains photos whose background autosaves succeeded with no newer save
    /// still in flight, so the frontend can refresh deferred previews and
    /// Reference View.
    pub fn take_settled_autosaves(&mut self) -> Vec<(CatalogLocation, PhotoId)> {
        std::mem::take(&mut self.settled_autosaves)
    }

    /// Drains every already-finished autosave completion without blocking.
    pub fn poll_autosave_core(&mut self) {
        while let Some(finished) = self.autosave.poll() {
            self.background_saved_core(finished);
        }
    }

    /// Waits for every live (non-abandoned) in-flight or queued autosave to
    /// finish and applies each completion in order. Abandoned-only tails do
    /// not block strict barriers.
    pub fn drain_autosave_blocking(&mut self) {
        self.poll_autosave_core();
        while self.autosave.busy() {
            let Some(finished) = self.autosave.wait() else {
                break;
            };
            self.background_saved_core(finished);
        }
    }

    /// Waits up to `until` for the next in-flight autosave completion and
    /// applies it. Returns `true` if a completion arrived before `until`.
    pub fn wait_autosave_until(&mut self, until: Instant) -> bool {
        let Some(finished) = self.autosave.wait_until(until) else {
            return false;
        };
        self.background_saved_core(finished);
        true
    }

    /// Reconciles retained autosave state with the currently installed catalog:
    /// on a reload (Relink / Folder Sync), re-points moved photos and drops
    /// removed ones; on a catalog switch, drops any leftover failed/stalled
    /// saves from the previous catalog so they cannot wedge the new one.
    pub fn reconcile_autosave_with_catalog(&mut self, reloaded: bool) {
        let Some(location) = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            return;
        };
        if reloaded {
            let now = self.now();
            let library = self.library.as_ref().expect("checked above");
            let removed_banners = self.autosave.reconcile_catalog(
                &location,
                |id| library.photo(id).map(|p| p.path.clone()),
                now,
            );
            self.sync_unsaved_edits();
            for banner in removed_banners {
                self.retire_save_banner(Some(banner));
            }
            if !self.document.edit.save_state().needs_save() {
                self.settle_open_save_banners();
            }
            if let Some(due) = self.autosave.next_failed_due_in(&location, now) {
                self.schedule_after(due + Duration::from_millis(10));
            } else if self.autosave.has_failed() {
                self.schedule_after(Duration::from_millis(10));
            }
        } else {
            let dropped = self.autosave.drop_other_catalogs(&location);
            self.sync_unsaved_edits();
            self.settle_open_save_banners();
            if dropped > 0 {
                self.messages.warn(format!(
                    "{dropped} unsaved background {} from the previous catalog could not be saved before switching",
                    if dropped == 1 { "edit" } else { "edits" }
                ));
            }
        }
    }

    /// Retries any failed background saves retained for departed photos in the
    /// open catalog synchronously on the catalog session. Returns `true` only
    /// when no failed saves remain anywhere in [`Self::autosave`].
    pub fn retry_failed_autosaves_sync(&mut self) -> bool {
        if !self.autosave.has_failed() {
            return true;
        }
        let Some(location) = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            return false;
        };
        let failed = self.autosave.take_all_failed(&location);
        let now = self.now();
        let mut all_ok = true;
        let mut retired_banners = Vec::new();
        for entry in failed {
            let (to, edit) = (&entry.job.to, &entry.job.edit);
            let library = self.library.as_mut().expect("checked above");
            let saved = library.session.save_edit(
                to.photo,
                crate::edits::Original {
                    path: &to.raw,
                    recorded: to.recorded.as_ref(),
                },
                &to.source,
                &edit.recipe,
                &entry.job.export,
                edit.history_update(),
            );
            match saved {
                Ok(()) => {
                    library.note_edited(&[to.photo]);
                    retired_banners.push(entry.banner);
                    self.settled_autosaves.push((location.clone(), to.photo));
                }
                Err(error) => {
                    let error = error.to_string();
                    let name = file_label(&to.raw);
                    let banner = format!("Edits not saved for {name}: {error}");
                    if entry.banner != banner {
                        retired_banners.push(entry.banner);
                    }
                    self.messages.fail_on(Topic::Save, banner.clone());
                    self.autosave.record_failed(
                        entry.job,
                        error,
                        banner,
                        entry.attempts.saturating_add(1),
                        now,
                    );
                    all_ok = false;
                }
            }
        }
        // Retire banners only after every still-failing entry has been
        // re-inserted into `autosave.failed`, preserving shared banner
        // dismissals when another failing photo still owns the same text.
        for banner in retired_banners {
            self.retire_save_banner(Some(banner));
        }
        self.sync_unsaved_edits();
        if all_ok && !self.autosave.has_failed() {
            if !self.document.edit.save_state().needs_save() {
                self.saved_to_core(&location);
            }
            true
        } else {
            false
        }
    }

    /// Re-submits failed saves retained for departed photos in the open
    /// catalog onto the background autosave worker while time remains before
    /// `until`, skipping photos already in `already_retried` and recording each
    /// newly submitted photo there (used by bounded close/exit flushes).
    /// Returns `(all_submitted_ok, submitted_any, timed_out)`.
    pub(crate) fn submit_failed_autosaves_except(
        &mut self,
        already_retried: &mut std::collections::HashSet<(CatalogLocation, PhotoId)>,
        until: Instant,
    ) -> (bool, bool, bool) {
        if !self.autosave.has_failed() {
            return (true, false, false);
        }
        let Some(location) = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            return (false, false, false);
        };
        let now = self.now();
        let mut all_submitted = true;
        let mut submitted_any = false;
        let mut took_any = false;
        let mut timed_out = false;
        loop {
            if !self.autosave.has_failed_matching(&location, |id| {
                !already_retried.contains(&(location.clone(), id))
            }) {
                break;
            }
            if Instant::now() >= until {
                timed_out = true;
                break;
            }
            let Some(entry) = self.autosave.take_next_failed_matching(&location, |id| {
                !already_retried.contains(&(location.clone(), id))
            }) else {
                break;
            };
            took_any = true;
            let key = (location.clone(), entry.job.to.photo);
            let attempts = entry.attempts;
            let error = entry.error;
            let banner = entry.banner;
            let submitted = self
                .autosave
                .submit_retry(entry.job, attempts, banner.clone(), &self.wake)
                .or_else(|job| {
                    self.poll_autosave_core();
                    self.autosave
                        .submit_retry(job, attempts, banner.clone(), &self.wake)
                });
            match submitted {
                Ok(()) => {
                    already_retried.insert(key);
                    submitted_any = true;
                }
                Err(job) => {
                    self.autosave
                        .record_failed(job, error, banner, attempts, now);
                    all_submitted = false;
                    // Stop submitting on worker-unavailable failure rather than
                    // re-popping the same failed entry until `until` expires.
                    break;
                }
            }
        }
        if took_any {
            self.sync_unsaved_edits();
        }
        (all_submitted, submitted_any, timed_out)
    }

    /// Accepts a completed background autosave and updates catalog/edit state.
    pub(crate) fn background_saved_core(&mut self, finished: Finished) {
        let Finished {
            job,
            completion,
            attempts,
            abandoned,
            banner: prior_banner,
        } = finished;
        // Whether or not the document still takes the result, the catalog may
        // have the edit.
        if let Some(library) = &mut self.library
            && library.session.catalog().location() == &job.to.catalog
        {
            library.edits_written(&[job.to.photo]);
        }
        if abandoned {
            self.sync_unsaved_edits();
            return;
        }
        let saved = completion.into_result();
        let succeeded = saved.is_ok();
        let result = saved.as_ref().map(|_| ()).map_err(Clone::clone);
        let ticket = job.edit.ticket;
        let accepted_by_open_doc = self.document.edit.finish_save(ticket, result);
        let still_pending = self
            .autosave
            .has_in_flight_for(&job.to.catalog, job.to.photo);
        if accepted_by_open_doc {
            match saved {
                Ok(location) => {
                    self.autosave.clear_failed(&job.to.catalog, job.to.photo);
                    self.saved_to_core(&location);
                }
                Err(error) => {
                    self.retire_save_banner(prior_banner);
                    self.messages
                        .fail_on(Topic::Save, format!("Edits not saved: {error}"));
                }
            }
        } else {
            // Only treat the open document as owning this photo once its edit
            // and file identity have actually been installed (`path` and `file`
            // both `Some`) and it is not `Protected` (a protected document
            // cannot retry or save, so any unaccepted failure must remain
            // retained in `autosave.failed`).
            let is_open_photo = self.document.catalog_photo == Some(job.to.photo)
                && self.document.path.is_some()
                && self.document.file.is_some()
                && !self.document.edit.save_state().is_protected()
                && self
                    .library
                    .as_ref()
                    .is_some_and(|l| l.session.catalog().location() == &job.to.catalog);
            if !still_pending {
                match saved {
                    Ok(location) => {
                        let cleared = self.autosave.clear_failed(&job.to.catalog, job.to.photo);
                        self.retire_save_banner(prior_banner.or(cleared));
                        if !self.autosave.has_failed()
                            && !self.document.edit.save_state().needs_save()
                        {
                            self.saved_to_core(&location);
                        }
                    }
                    Err(error) if !is_open_photo => {
                        let name = file_label(&job.to.raw);
                        let banner = format!("Edits not saved for {name}: {error}");
                        if prior_banner.as_deref() != Some(banner.as_str()) {
                            self.retire_save_banner(prior_banner);
                        }
                        self.messages.fail_on(Topic::Save, banner.clone());
                        self.autosave.record_failed(
                            Arc::clone(&job),
                            error,
                            banner,
                            attempts.saturating_add(1),
                            self.now(),
                        );
                    }
                    Err(error) => {
                        self.retire_save_banner(prior_banner);
                        if !self.document.edit.save_state().needs_save() {
                            let name = file_label(&job.to.raw);
                            self.messages
                                .warn(format!("Edits not saved for {name}: {error}"));
                        }
                    }
                }
            }
        }
        self.sync_unsaved_edits();
        if succeeded && !still_pending {
            self.settled_autosaves
                .push((job.to.catalog.clone(), job.to.photo));
        }
    }

    /// Retires any Save failure banners not owned by a retained departed-photo
    /// failure or live retry (such as the open photo's own `"Edits not saved: …"`
    /// banner).
    pub fn settle_open_save_banners(&mut self) {
        let autosave = &self.autosave;
        self.messages
            .settle_matching(Topic::Save, |text| !autosave.has_failed_banner(text));
    }

    /// Retires any Save failure banners no longer owned by a retained failure
    /// or live retry, and posts the confirmation note when no departed photo
    /// still has a retained failed save.
    pub fn saved_to_core(&mut self, location: &CatalogLocation) {
        self.sync_unsaved_edits();
        self.settle_open_save_banners();
        if !self.autosave.has_failed() {
            let CatalogLocation::File(path) = location;
            self.messages.note(format!(
                "Saved {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
    }

    fn open_photo_autosave_in_flight(&self) -> bool {
        let (Some(library), Some(photo)) = (&self.library, self.document.catalog_photo) else {
            return false;
        };
        self.autosave
            .has_in_flight_for(library.session.catalog().location(), photo)
    }

    /// Polls completed autosaves, retries due failed saves for departed photos,
    /// and submits a new autosave for the open photo when due at `now`.
    /// Schedules the next autosave wake deadline when an edit is still pending.
    ///
    /// Returns `true` when submitting the open photo's save to the autosave
    /// worker failed (so a caller with synchronous flush support can fall back
    /// to saving directly).
    pub fn autosave_core_at(&mut self, now: Instant) -> bool {
        self.poll_autosave_core();
        let mut submit_failed = false;
        let can_write = !self.activity.holds_catalog_writes()
            && !self.activity.is_changing_folder()
            && !self.library.as_ref().is_some_and(|l| l.rereading());
        if can_write {
            if let Some(catalog) = self
                .library
                .as_ref()
                .map(|l| l.session.catalog().location().clone())
            {
                let due = self.autosave.take_due_failed(&catalog, now);
                let had_due = !due.is_empty();
                for failed in due {
                    let attempts = failed.attempts;
                    let error = failed.error;
                    let banner = failed.banner;
                    let submitted = self
                        .autosave
                        .submit_retry(failed.job, attempts, banner.clone(), &self.wake)
                        .or_else(|job| {
                            self.poll_autosave_core();
                            self.autosave
                                .submit_retry(job, attempts, banner.clone(), &self.wake)
                        });
                    if let Err(job) = submitted {
                        self.autosave
                            .record_failed(job, error, banner, attempts, now);
                    }
                }
                if had_due {
                    self.sync_unsaved_edits();
                }
            }
            if self.document.edit.autosave_due_at(now)
                && !self.open_photo_autosave_in_flight()
                && let Some(Ok(job)) = self.start_save_core()
            {
                let ticket = job.edit.ticket;
                if self.autosave.submit(job, &self.wake).is_err() {
                    self.save_failed_core(ticket, "the autosave thread could not start".into());
                    submit_failed = true;
                } else {
                    self.sync_unsaved_edits();
                }
            }
        }
        if let Some(due) = self.document.edit.save_state().due_in_at(now) {
            // Just after it is due, so the next tick finds it ready.
            self.schedule_after(due + Duration::from_millis(10));
        }
        if let Some(catalog) = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location())
            && let Some(due) = self.autosave.next_failed_due_in(catalog, now)
        {
            self.schedule_after(due + Duration::from_millis(10));
        }
        submit_failed
    }

    /// Handles a single worker [`Event`] that belongs strictly to headless
    /// [`AppCore`]. Returns `None` if fully consumed, or `Some(event)` when a
    /// frontend adapter (`Editor` or native UI) should handle it.
    pub fn handle_core_event(&mut self, event: Event) -> Option<Event> {
        match event {
            Event::CatalogWorking(message) => {
                self.set_catalog_work(Some(message));
                None
            }
            Event::DialogClosed => {
                self.set_catalog_work(None);
                self.activity.finish_dialog();
                None
            }
            other => Some(other),
        }
    }

    /// Drains all pending events from `self.rx`, handling core events directly
    /// and returning any remaining frontend-bound events in arrival order.
    pub fn drain_core_events(&mut self) -> Vec<Event> {
        let mut remaining = Vec::new();
        while let Ok(event) = self.rx.try_recv() {
            if let Some(unhandled) = self.handle_core_event(event) {
                remaining.push(unhandled);
            }
        }
        remaining
    }
}

fn file_label(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
