//! Capture times for photos added from folders. Adding a folder records only
//! file names, so the dates are read from the files afterwards, in the
//! background, a batch at a time. Photos imported from Lightroom already have
//! theirs.
use super::availability::FinishedKind;
use super::core::LibraryCore;
use crate::catalog::FolderId;
use std::collections::HashMap;

impl LibraryCore {
    /// Once it is known which photos are online, filters again and reads the
    /// capture times still missing, including ones that were offline before.
    pub fn availability_known(&mut self) {
        if let Some(FinishedKind::Incremental { restored }) = self.availability.take_finished_kind()
        {
            self.filter();
            self.screen.retry_failed();
            if restored {
                self.cache.retry_failed();
                self.session.retry_capture_times();
                self.retry_people();
                self.start_capture_times();
                self.start_photo_info();
                self.start_import_stacks();
                self.start_checksums();
            }
            self.ensure_visible_checked();
            return;
        }
        // The first volume survey answered while the initial scan was running:
        // if the scan failed or any photo ended up offline, recheck once before
        // reporting or starting reads (catches a volume mounted mid-scan
        // without duplicating scans when everything is already verified online).
        if std::mem::take(&mut self.recheck_on_availability)
            && (self.availability.last_check_failed()
                || self
                    .session
                    .photos()
                    .iter()
                    .any(|p| !self.is_available(&p.path)))
        {
            let waker = self.wake();
            let priority = self.priority_directories();
            if self.report_missing_check || self.report_relink_availability {
                self.availability.start_full(
                    self.session.photos(),
                    &priority,
                    !self.report_missing_check,
                    &waker,
                );
            } else {
                self.availability
                    .start_prioritized(self.session.photos(), &priority, &waker);
            }
            return;
        }
        self.filter();
        if std::mem::take(&mut self.report_relink_availability) {
            self.report_relink_result();
        }
        if std::mem::take(&mut self.report_missing_check) {
            self.report_missing_check_result();
        }
        self.note_missing_folders();
        // An original back online renders where it failed before.
        self.cache.retry_failed();
        self.screen.retry_failed();
        self.session.retry_capture_times();
        self.retry_people();
        self.start_capture_times();
        self.start_photo_info();
        self.start_import_stacks();
        self.start_checksums();
    }
    /// Reports the result of an explicit Find Missing Photos full-catalog scan,
    /// switching the Library to Offline Photographs when any photos are missing.
    fn report_missing_check_result(&mut self) {
        if self.availability.last_check_failed() {
            self.messages.warn("Checking for missing photos failed.");
            return;
        }
        let total = self.session.photos().len();
        let available = self.availability.count(self.session.photos());
        let missing = total.saturating_sub(available);
        if missing == 0 {
            if self.filters.only_missing {
                self.filters.only_missing = false;
                self.filter();
            }
            self.messages.done("No missing photos found.");
        } else {
            self.filters.folder_scope = None;
            self.selected_folders.clear();
            self.filters.collection = None;
            self.filters.previous_import = false;
            self.filters.only_missing = true;
            self.filter();
            self.show_grid_view();
            self.messages.warn(format!(
                "{} found. Locate their folders in Preferences › Catalog › \
                 Folder locations, or right-click a folder.",
                crate::app::formatting::plural(missing, "missing photo", "missing photos")
            ));
        }
    }
    /// Reports how many photos became available after relinking or clearing a
    /// folder location, once the asynchronous availability check finishes.
    fn report_relink_result(&mut self) {
        if self.availability.last_check_failed() {
            self.messages
                .warn("Folder location changed, but checking which photos are available failed.");
            return;
        }
        let total = self.session.photos().len();
        let available = self.availability.count(self.session.photos());
        let said = format!("Folder location changed. {available} of {total} photos are available.");
        if available == 0 {
            self.messages.warn(format!(
                "{said} No files matched this location; check that the selected \
                 folder contains the expected subfolders."
            ));
        } else {
            self.messages.done(said);
        }
    }
    /// Says once, after the catalog opens, how many folders with photos have
    /// none of them on this computer, unless something else is being said.
    fn note_missing_folders(&mut self) {
        if std::mem::replace(&mut self.missing_noted, true) || !self.messages.line().is_empty() {
            return;
        }
        // One pass over the photos: whether each folder has one online.
        let mut online: HashMap<FolderId, bool> = HashMap::new();
        for p in self.session.photos() {
            *online.entry(p.folder).or_default() |= self.is_available(&p.path);
        }
        let missing = self
            .session
            .folders()
            .iter()
            .filter(|f| online.get(&f.id) == Some(&false))
            .count();
        if missing > 0 {
            self.messages.warn(format!(
                "{} found on this computer. Locate them in Preferences › Catalog › \
                 Folder locations, or right-click a folder.",
                crate::app::formatting::plural(missing, "folder isn't", "folders aren't")
            ));
        }
    }
    pub fn start_capture_times(&mut self) {
        if self.background_held {
            return;
        }
        let availability = &self.availability;
        self.session
            .start_capture_times(|path| availability.is_available(path));
    }
    /// Saves the capture times read so far and sorts the photos again; the
    /// locations the same reads found show in the Metadata panel and on the
    /// map.
    pub fn poll_capture_times(&mut self) {
        let polled = self.session.poll_capture_times();
        if let Some(e) = polled.error {
            // Read again after the next online check, which clears the
            // photos tried.
            self.messages
                .fail(format!("Capture times could not be saved: {e}"));
        }
        if !polled.saved.times.is_empty() {
            self.resort_by_capture_time();
        }
        if !polled.saved.located.is_empty() {
            self.ui_signals.fields_reload = true;
        }
        if polled.start_again {
            // Photos added while it ran.
            self.start_capture_times();
        }
    }
    /// Re-sorts after capture times were filled in or read again, as the
    /// catalog orders photos, keeping the selected photo selected and where it
    /// was on screen.
    pub fn resort_by_capture_time(&mut self) {
        self.sort_keys = None;
        self.resort_in_place(|library| library.session.sort_photos_by_capture_time());
    }
}
