//! Title, caption, note, creator, copyright, location and keyword changes made in
//! the Metadata and Keywording panels: to every photo selected in the Grid,
//! else to the active one. Each is one transaction where it can be, and one
//! command for the shared undo log, which puts back each photo's rows as they
//! were, absent ones included.
use super::core::LibraryCore;
use super::place::Place;
use super::undo_commands::Metadata;
use crate::app::formatting::plural;
use crate::catalog::{EditRowSnapshot, MetadataSnapshot, PhotoId};
use crate::metadata::TextField;
use anyhow::{Result, ensure};

/// What one photo's files hold, as Read Metadata from Files reads them.
type FilesRead = (
    Option<crate::catalog::FileMetadata>,
    crate::catalog::SidecarReport,
);

/// Read Metadata from Files while its files are being read.
pub struct Reread {
    /// What each photo's files hold, with the location its camera's EXIF
    /// gives when its XMP has none.
    reader:
        crate::catalog_session::background::Reader<(FilesRead, Option<crate::metadata::Location>)>,
    paths: std::collections::HashMap<PhotoId, std::path::PathBuf>,
    read: Vec<(PhotoId, std::path::PathBuf, crate::catalog::FileMetadata)>,
    /// The locations cameras' EXIF gave, for the photos without one.
    locations: Vec<(PhotoId, crate::metadata::Location)>,
    report: crate::catalog::SidecarReport,
    place: Place,
    /// The session's structural generation it started under: what it read
    /// is dropped once the catalog was read again meanwhile, as a photo's
    /// id may name another by then.
    generation: u64,
    /// How many times all face data had been deleted when it started
    /// ([`crate::catalog::Catalog::face_data_deletions`]): deleted since, the files'
    /// face regions are left out.
    deletions: i64,
    /// All background file reads have arrived and are waiting to commit.
    done: bool,
}

pub use super::undo_commands::DescriptiveCommand;

pub use crate::catalog_session::DescriptiveEdit;

/// Keywords typed as Lightroom takes them, separated by commas: a child
/// before its parents, "Child < Parent"; or, when an entry has a ">", its
/// parents first, "Parent > Child"; and either way any name may itself be a
/// path, top first, "Parent|Child". Returns their paths, top first.
pub fn parse_keywords(text: &str) -> Result<Vec<Vec<String>>> {
    text.split(',')
        .filter(|entry| !entry.trim().is_empty())
        .map(parse_keyword)
        .collect()
}

/// One keyword typed, as [`parse_keywords`] takes each: its path, top first.
pub fn parse_keyword(entry: &str) -> Result<Vec<String>> {
    let levels: Vec<&str> = if entry.contains('>') {
        entry.split('>').collect()
    } else {
        entry.split('<').rev().collect()
    };
    let path: Vec<String> = levels
        .into_iter()
        .flat_map(|level| level.split('|'))
        .map(|name| name.trim().to_string())
        .collect();
    ensure!(
        path.iter().all(|name| !name.is_empty()),
        "A keyword needs a name: \"{}\"",
        entry.trim()
    );
    Ok(path)
}

impl LibraryCore {
    /// Makes `edit` to the photos given and hands it to the undo log.
    pub fn edit_descriptive(&mut self, ids: &[PhotoId], edit: DescriptiveEdit) -> Result<()> {
        self.edit_descriptive_at(ids, edit, None)
    }
    /// `edit_descriptive`, for an edit that belongs to `place`, where it was
    /// typed, rather than where the Library is now; undo returns there.
    pub fn edit_descriptive_at(
        &mut self,
        ids: &[PhotoId],
        edit: DescriptiveEdit,
        place: Option<Place>,
    ) -> Result<()> {
        let ids: Vec<PhotoId> = ids
            .iter()
            .copied()
            .filter(|id| self.photo(*id).is_some())
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let place_before = place.clone().unwrap_or_else(|| self.place());
        let text_name = |field| match field {
            TextField::Title => "Title",
            TextField::Caption => "Caption",
            TextField::Copyright => "Copyright",
        };
        let what = match &edit {
            DescriptiveEdit::Text(field, _) => text_name(*field).to_string(),
            DescriptiveEdit::Creators(_) => "Creator".into(),
            DescriptiveEdit::ClearLocation => "Location cleared".into(),
            DescriptiveEdit::AddKeywords(_) => "Keywords added".into(),
            DescriptiveEdit::AddKeyword(_) => "Keyword added".into(),
            DescriptiveEdit::RemoveKeyword(_) => "Keyword removed".into(),
            DescriptiveEdit::ShiftCapture(_) => "Capture time".into(),
            DescriptiveEdit::Note(_) => "Note".into(),
            DescriptiveEdit::Fields { texts, note } => texts
                .iter()
                .map(|(field, _)| text_name(*field))
                .chain(note.as_ref().map(|_| "Note"))
                .collect::<Vec<_>>()
                .join(", "),
        };
        let resort = matches!(edit, DescriptiveEdit::ShiftCapture(_));
        let crate::catalog_session::DescriptiveChange {
            before,
            after,
            listed,
        } = self.session.edit_descriptive(&ids, edit)?;
        if resort {
            self.resort_by_capture_time();
        }
        self.filter();
        if before == after {
            return listed;
        }
        let summary = match ids.len() {
            1 => what,
            n => format!("{n} photos · {what}"),
        };
        self.messages.note(summary.clone());
        self.changes.descriptive.push(DescriptiveCommand::new(
            crate::app::shell::undo_log::sequence(),
            before,
            after,
            place_before,
            place.unwrap_or_else(|| self.place()),
            summary,
        ));
        self.ui_signals.fields_reload = true;
        // Recorded first: a change saved is one undo can reverse, even if
        // what is shown can't be read again.
        listed
    }
    /// Puts photos' descriptive metadata back, with their rating, flag and
    /// label where the command set them, for undo and redo, without
    /// recording a change of its own; `other` is the command's other side
    /// ([`crate::catalog::Catalog::restore_metadata`]).
    pub fn restore_descriptive(
        &mut self,
        values: &[MetadataSnapshot],
        other: &[MetadataSnapshot],
        ratings: &[Metadata],
    ) -> Result<()> {
        self.restore_descriptive_with_edits(values, other, ratings, &[])
    }
    /// [`Self::restore_descriptive`], also restoring raw edit rows when Read
    /// Metadata from Files replaced photos' develop settings.
    pub(crate) fn restore_descriptive_with_edits(
        &mut self,
        values: &[MetadataSnapshot],
        other: &[MetadataSnapshot],
        ratings: &[Metadata],
        edits: &[EditRowSnapshot],
    ) -> Result<()> {
        // A photo removed since (a virtual copy) is left out.
        let values: Vec<MetadataSnapshot> = values
            .iter()
            .filter(|s| self.photo(s.photo).is_some())
            .cloned()
            .collect();
        // A photo removed since (a virtual copy) is left out of the ratings too.
        let ratings: Vec<Metadata> = ratings
            .iter()
            .filter(|(id, ..)| self.photo(*id).is_some())
            .cloned()
            .collect();
        let edits: Vec<EditRowSnapshot> = edits
            .iter()
            .filter(|e| self.photo(e.photo).is_some())
            .cloned()
            .collect();
        self.session
            .restore_descriptive_with_edits(&values, other, &ratings, &edits)?;
        if !edits.is_empty() {
            self.edits_changed(edits.iter().map(|e| e.photo));
        }
        self.resort_by_capture_time();
        self.filter();
        self.ui_signals.fields_reload = true;
        Ok(())
    }
    /// Lightroom's Read Metadata from Files, for the masters among `ids`:
    /// the files are read in the background, then what they have replaces
    /// the catalog's values, edits included (a location the camera's EXIF
    /// gives only where the catalog has none), as one command.
    pub fn read_metadata_from_files(&mut self, ids: &[PhotoId]) -> Result<()> {
        let wanted: std::collections::HashSet<PhotoId> = ids.iter().copied().collect();
        let photos: Vec<(PhotoId, std::path::PathBuf)> = self
            .session
            .photos()
            .iter()
            .filter(|p| wanted.contains(&p.id) && p.master.is_none())
            .map(|p| (p.id, p.path.clone()))
            .collect();
        if photos.is_empty() {
            self.messages
                .warn("Virtual copies are never read from files");
            return Ok(());
        }
        if self.reread.is_some() {
            self.messages
                .warn("Still reading metadata from files; try again when it's done");
            return Ok(());
        }
        let deletions = self.session.catalog().face_data_deletions()?;
        // Pause SidecarWriter immediately (non-blocking) and wait for at most
        // one in-flight sidecar write off the UI thread before reading files.
        self.sidecar_writer.set_paused(true);
        let pause_gate = self.sidecar_writer.pause_gate();
        let wait_result =
            std::sync::Arc::new(std::sync::OnceLock::<Result<(), &'static str>>::new());
        self.reread = Some(Reread {
            paths: photos.iter().cloned().collect(),
            reader: crate::catalog_session::background::Reader::start(
                photos,
                self.wake(),
                move |path| {
                    let waited = wait_result.get_or_init(|| {
                        pause_gate.wait_idle(super::sidecar_writer::PAUSE_WAIT_TIMEOUT)
                    });
                    if let Err(why) = waited {
                        let mut report = crate::catalog::SidecarReport::default();
                        report.unreadable.push((path.to_path_buf(), (*why).into()));
                        return ((None, report), None);
                    }
                    let read = crate::catalog_session::reread_file_metadata(path);
                    // The file is opened again only when the camera's counts.
                    let location =
                        crate::catalog_session::camera_location(read.0.as_ref(), &read.1, || {
                            crate::catalog_session::exif_location(path)
                        });
                    (read, location)
                },
            ),
            read: Vec::new(),
            locations: Vec::new(),
            report: Default::default(),
            place: self.place(),
            generation: self.session.generation(),
            deletions,
            done: false,
        });
        Ok(())
    }
    /// Stops Read Metadata from Files, dropping what it read, before a
    /// change that may give photos' ids to others.
    pub fn cancel_reread(&mut self) {
        if self.reread.take().is_some() {
            if !self.reads_suspended {
                self.sidecar_writer.set_paused(false);
                if self.session.sidecar_settings().auto_write {
                    self.sidecar_writer.nudge_auto();
                }
            }
            self.messages
                .note("Read Metadata from Files stopped; nothing was read");
            self.reread_finished = Some(Vec::new());
        }
    }
    /// [`Self::poll_reread`], for the app's tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn poll_reread_for_tests(&mut self) {
        self.poll_reread();
    }
    /// [`Self::reread_is_ready`], for the app's tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn reread_is_ready_for_tests(&self) -> bool {
        self.reread_is_ready()
    }
    /// Drains any completed file reads from the background worker without
    /// committing to the catalog yet. Returns whether all files have been read
    /// and are ready to commit.
    pub(crate) fn poll_reread_batch(&mut self) -> bool {
        let Some(reread) = &mut self.reread else {
            return false;
        };
        if !reread.done {
            let (batch, done) = reread.reader.poll();
            for (id, ((read, report), location)) in batch {
                if let Some(location) = location {
                    reread.locations.push((id, location));
                }
                reread.report.unreadable.extend(report.unreadable);
                reread.report.ignored.extend(report.ignored);
                if let Some(read) = read
                    && let Some(path) = reread.paths.get(&id)
                {
                    reread.read.push((id, path.clone(), read));
                }
            }
            if done {
                reread.done = true;
            }
        }
        reread.done
    }
    /// Whether all files for Read Metadata from Files have been read and are
    /// ready to commit.
    pub(crate) fn reread_is_ready(&self) -> bool {
        self.reread.as_ref().is_some_and(|r| r.done)
    }
    /// Takes a completed Read Metadata from Files batch out of the library so
    /// the caller can flush dirty Develop edits and settle waiting Auto Sync
    /// batches (while [`Self::rereading`] is `false`) before passing it to
    /// [`Self::finish_ready_reread`].
    pub fn take_ready_reread(&mut self) -> Option<Reread> {
        if self.reread_is_ready() {
            self.reread.take()
        } else {
            None
        }
    }
    /// Commits a ready Read Metadata from Files batch to the catalog (after
    /// any dirty Develop edit, in-flight autosave, and waiting Auto Sync have
    /// been flushed), or aborts it with `abort_reason`.
    pub fn finish_ready_reread(&mut self, reread: Reread, abort_reason: Option<&str>) {
        let edited = if let Some(reason) = abort_reason {
            self.messages.fail(reason);
            Vec::new()
        } else {
            match self.finish_reread(reread) {
                Ok(edited) => edited,
                Err(e) => {
                    self.messages.fail(format!("Metadata not read: {e:#}"));
                    Vec::new()
                }
            }
        };
        if !self.reads_suspended {
            self.sidecar_writer.set_paused(false);
            if self.session.sidecar_settings().auto_write {
                self.sidecar_writer.nudge_auto();
            }
        }
        self.reread_finished = Some(edited);
    }
    /// Takes in what the files read so far had, and once all are read,
    /// writes it as one command.
    pub fn poll_reread(&mut self) {
        if self.poll_reread_batch()
            && let Some(reread) = self.take_ready_reread()
        {
            self.finish_ready_reread(reread, None);
        }
    }
    fn finish_reread(&mut self, reread: Reread) -> Result<Vec<PhotoId>> {
        if reread.generation != self.session.generation() {
            self.messages
                .warn("The catalog changed while its files were read; nothing was read");
            return Ok(Vec::new());
        }
        // Photos removed, or made copies, while their files were read are
        // left out: copies are never read.
        let read: Vec<_> = reread
            .read
            .into_iter()
            .filter(|(id, ..)| self.photo(*id).is_some_and(|p| p.master.is_none()))
            .collect();
        let ids: Vec<PhotoId> = reread
            .paths
            .keys()
            .copied()
            .filter(|id| self.photo(*id).is_some())
            .collect();
        let wanted: std::collections::HashSet<PhotoId> = ids.iter().copied().collect();
        let before = self.session.catalog().metadata_snapshot(&ids)?;
        let ratings_before = self.ratings_by_id(&wanted);
        let all_edits_before = self.session.catalog().edit_row_snapshots(&ids)?;
        // A location the catalog has, or that was removed, stays.
        let locations: Vec<_> = reread
            .locations
            .into_iter()
            .filter(|(id, _)| self.photo(*id).is_some_and(|p| p.master.is_none()))
            .collect();
        let mut report = reread.report;
        let people = self.people_before();
        let written =
            self.session
                .apply_file_metadata(&ids, &read, &locations, reread.deletions)?;
        report.unreadable.extend(written.unreadable);
        // The files' face regions may have changed the names suggested for faces.
        self.people_names_changed(people);
        let all_edits_after = self.session.catalog().edit_row_snapshots(&ids)?;
        let mut edits_before = Vec::new();
        let mut edits_after = Vec::new();
        let mut edited_ids = Vec::new();
        for (b, a) in all_edits_before.into_iter().zip(all_edits_after) {
            if b != a {
                edited_ids.push(a.photo);
                edits_before.push(b);
                edits_after.push(a);
            }
        }
        if !edited_ids.is_empty() {
            self.edits_changed(edited_ids.iter().copied());
        }
        self.resort_by_capture_time();
        self.filter();
        let after = self.session.catalog().metadata_snapshot(&ids)?;
        let ratings_after = self.ratings_by_id(&wanted);
        let n = ids.len();
        let mut summary = format!("Read metadata from {}", plural(n, "file", "files"));
        if let Some(problems) = report.summary() {
            summary.push_str(" · ");
            summary.push_str(&problems);
        }
        if report.summary().is_some() {
            self.messages
                .warn_with_detail(summary.clone(), report.details());
        } else {
            self.messages
                .done_with_detail(summary.clone(), report.details());
        }
        self.ui_signals.fields_reload = true;
        if before != after || ratings_before != ratings_after || !edits_before.is_empty() {
            self.changes.descriptive.push(
                DescriptiveCommand::new(
                    crate::app::shell::undo_log::sequence(),
                    before,
                    after,
                    reread.place.clone(),
                    reread.place,
                    summary,
                )
                .with_ratings(ratings_before, ratings_after)
                .with_edits(edits_before, edits_after),
            );
        }
        Ok(edited_ids)
    }
    /// Rating, flag and label of the photos in `wanted`, by id.
    fn ratings_by_id(&self, wanted: &std::collections::HashSet<PhotoId>) -> Vec<Metadata> {
        let mut found = super::metadata::ratings_of(
            self.session
                .photos()
                .iter()
                .filter(|p| wanted.contains(&p.id)),
        );
        found.sort_by_key(|m| m.0);
        found
    }
    /// The descriptive changes made since the last call, for the undo log.
    pub fn take_descriptive_done(&mut self) -> Vec<DescriptiveCommand> {
        self.changes.take_descriptive()
    }
}
