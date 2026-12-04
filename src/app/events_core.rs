//! Headless worker-event intake and autosave completion on [`AppCore`].
use crate::app::catalog::types::ReadyCatalog;
use crate::app::core::AppCore;
use crate::app::develop::autosave::{Completion, Job, Target};
use crate::app::library::core::LibraryCore;
use crate::app::shell::messages_state::Topic;
use crate::app::worker::Event;
use crate::catalog::CatalogLocation;
use crate::edit_session::save_state::SaveTicket;
use crate::session::Module;
use std::time::{Duration, Instant};

const UNIDENTIFIED: &str = "the file could not be identified when it was opened";

impl AppCore {
    /// Builds a headless [`LibraryCore`] from a catalog opened on a worker.
    pub(in crate::app) fn install_ready_catalog(&self, ready: ReadyCatalog) -> Box<LibraryCore> {
        Box::new(LibraryCore::from_ready(
            ready,
            self.wake.clone(),
            &self.libraries,
        ))
    }

    /// Starts saving the open edit to its catalog photo, or returns `None` when
    /// there is nothing to save or no catalog photo is open.
    pub(in crate::app) fn start_save_core(&mut self) -> Option<Result<Job, ()>> {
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
    pub(in crate::app) fn save_failed_core(&mut self, ticket: SaveTicket, error: String) {
        self.messages
            .fail_on(Topic::Save, format!("Edits not saved: {error}"));
        self.document.edit.finish_save(ticket, Err(error));
    }

    /// Resolves the catalog target for the currently open Develop photo.
    pub(in crate::app) fn save_target_core(&self) -> Option<Result<Target, &'static str>> {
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

    /// Accepts a completed background autosave and updates catalog/edit state.
    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    pub(in crate::app) fn background_saved_core(&mut self, completion: Completion) {
        if let Some((catalog, photo)) = self.autosave.take_written()
            && let Some(library) = &mut self.library
            && library.session.catalog().location() == &catalog
        {
            library.edits_written(&[photo]);
        }
        let saved = completion.into_result();
        let result = saved.as_ref().map(|_| ()).map_err(Clone::clone);
        let Some(ticket) = self.autosave.take_ticket() else {
            return;
        };
        if !self.document.edit.finish_save(ticket, result) {
            return;
        }
        match saved {
            Ok(location) => self.saved_to_core(&location),
            Err(error) => self
                .messages
                .fail_on(Topic::Save, format!("Edits not saved: {error}")),
        }
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    pub(in crate::app) fn saved_to_core(&mut self, location: &CatalogLocation) {
        self.messages.settle(Topic::Save);
        let CatalogLocation::File(path) = location;
        self.messages.note(format!(
            "Saved in {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
    }

    /// Polls completed autosaves and submits a new autosave when due at `now`.
    /// Schedules the next autosave wake deadline when an edit is still pending.
    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    pub(in crate::app) fn autosave_core_at(&mut self, now: Instant) {
        if let Some(completion) = self.autosave.poll() {
            self.background_saved_core(completion);
        }
        if self.document.edit.autosave_due_at(now)
            && !self.autosave.busy()
            && !self.activity.holds_catalog_writes()
            && let Some(Ok(job)) = self.start_save_core()
        {
            let ticket = job.edit.ticket;
            if self.autosave.submit(job, &self.wake).is_err() {
                self.save_failed_core(ticket, "the autosave thread could not start".into());
            }
        }
        if let Some(due) = self.document.edit.save_state().due_in_at(now) {
            self.schedule_after(due + Duration::from_millis(50));
        }
    }

    /// Handles a single worker [`Event`] that belongs strictly to headless
    /// [`AppCore`]. Returns `None` if fully consumed, or `Some(event)` when a
    /// frontend adapter (`Editor` or native UI) should handle it.
    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    pub(in crate::app) fn handle_core_event(&mut self, event: Event) -> Option<Event> {
        match event {
            Event::CatalogWorking(message) => {
                self.set_catalog_work(Some(message));
                None
            }
            Event::DialogClosed => {
                self.activity.finish_dialog();
                None
            }
            Event::CatalogReady(result) => {
                self.set_catalog_work(None);
                self.activity.finish_dialog();
                match result {
                    Ok(ready) => {
                        let mut library = self.install_ready_catalog(*ready);
                        self.messages.absorb(&mut library.messages);
                        let reloaded = self.library.as_ref().is_some_and(|old| {
                            old.session.catalog().location() == library.session.catalog().location()
                        });
                        if !reloaded {
                            self.undo_log.clear();
                        }
                        self.library = Some(library);
                        self.module = Module::Library;
                    }
                    Err(error) => {
                        self.messages
                            .fail(format!("Catalog could not be opened: {error}"));
                    }
                }
                None
            }
            Event::FoldersAdded { result, source } => {
                self.set_catalog_work(None);
                self.activity.finish_dialog();
                match result {
                    Ok(ready) => {
                        let mut library = self.install_ready_catalog(*ready);
                        self.messages.absorb(&mut library.messages);
                        library.show_added_folders(&source);
                        self.library = Some(library);
                        self.module = Module::Library;
                    }
                    Err(error) => {
                        self.messages
                            .fail(format!("Folders could not be added: {error}"));
                    }
                }
                None
            }
            other => Some(other),
        }
    }

    /// Drains all pending events from `self.rx`, handling core events directly
    /// and returning any frontend-bound events in arrival order.
    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    pub(in crate::app) fn drain_core_events(&mut self) -> Vec<Event> {
        let mut remaining = Vec::new();
        while let Ok(event) = self.rx.try_recv() {
            if let Some(unhandled) = self.handle_core_event(event) {
                remaining.push(unhandled);
            }
        }
        remaining
    }
}
