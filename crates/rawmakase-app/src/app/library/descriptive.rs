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
use crate::catalog_session::Committed;
use crate::metadata::TextField;
use anyhow::{Result, ensure};

/// What one photo's files hold, as Read Metadata from Files reads them.
type FilesRead = (
    Option<crate::catalog::FileMetadata>,
    crate::catalog::SidecarReport,
);

/// What Read Metadata from Files works out a file's develop settings with, as
/// Develop opens a photo: the installed camera profiles and lens data, and the
/// raw defaults.
#[derive(Clone)]
struct Converting {
    libraries: crate::libraries::Libraries,
    defaults: std::sync::Arc<crate::raw_defaults::DevelopDefaults>,
    /// Where the catalog's Histories resolve their profiles.
    assets: crate::storage::recipe_assets::SharedSource,
}

/// A photo's edit and History with its file's develop settings as a "From
/// Metadata" step, prepared while its file was read.
struct Converted {
    /// The file's settings not rendered yet.
    warnings: Vec<String>,
    /// The photo's edit state ([`crate::catalog::Catalog::edit_state`]), read
    /// before its edit and History were: the read saves `ready` only while
    /// the photo's edit is still at this state.
    state: u64,
    /// The edit and History the read saves, or why there is none (a History
    /// this release can't read, say).
    ready: Result<crate::catalog::PreparedEdit, String>,
}

/// Outcome of converting a file's XMP develop packet during Read Metadata from
/// Files.
enum ConvertOutcome {
    /// The packet's develop settings should be applied as a new "From Metadata"
    /// step.
    Converted(Box<Converted>),
    /// The packet's `crs:*`/`rawmakase:*` properties and `tiff:Orientation`
    /// match RAWmakase's own sidecar serialization of the currently saved
    /// recipe; keep the full saved recipe untouched so non-XMP features (AI
    /// masks, AI Denoise, film dust, skipped mask groups) and full slider
    /// precision are not lost when re-reading descriptive metadata.
    UnchangedEcho,
}

/// What the read worker gives for one photo: what its files hold, the location
/// its camera's EXIF gives when its XMP has none, and its develop settings
/// worked out, when it has any.
type PhotoRead = (
    FilesRead,
    Option<crate::metadata::Location>,
    Option<Result<Converted, String>>,
);

/// A photo's files as one stat each tells of them, before and after they
/// are read: its own file (none: it is missing) and its sidecar (the first;
/// others are ignored). A file written to, or moved over another, while it
/// is read differs in one of them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileSeen {
    original: Option<Seen>,
    sidecar: Option<(std::path::PathBuf, Option<Seen>)>,
}

/// What one stat tells of a file: its size, its times and, on Unix, which
/// file it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    size: u64,
    modified: Option<std::time::SystemTime>,
    created: Option<std::time::SystemTime>,
    #[cfg(unix)]
    node: (u64, u64, i64, i64),
}

/// What one stat tells of the file at `path`, or none if it is missing.
fn seen(path: &std::path::Path) -> std::io::Result<Option<Seen>> {
    let m = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    #[cfg(unix)]
    let node = {
        use std::os::unix::fs::MetadataExt;
        (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
    };
    Ok(Some(Seen {
        size: m.len(),
        modified: m.modified().ok(),
        created: m.created().ok(),
        #[cfg(unix)]
        node,
    }))
}

/// What [`seen`] tells of the photo at `path`'s files.
fn files_seen(path: &std::path::Path) -> std::io::Result<FileSeen> {
    let original = seen(path)?;
    let sidecar = crate::catalog::sidecars(path)
        .into_iter()
        .next()
        .map(|sidecar| Ok::<_, std::io::Error>((sidecar.clone(), seen(&sidecar)?)))
        .transpose()?;
    Ok(FileSeen { original, sidecar })
}

/// The History step a read adds to each photo whose file has develop settings.
const FROM_METADATA: &str = "From Metadata";

/// Why a photo edited while its file was read is left as it was.
const EDITED_DURING_READ: &str = "edited while its file was read; read it again";

/// What a photo's edit was when the read started, to work out its settings from.
struct Started {
    record: crate::edits::EditRecord,
    state: u64,
    history: Option<Vec<u8>>,
}

/// `saved` (none: the History is the edit alone) with a "From Metadata" step
/// from `before` to `after` on top, as a read leaves it.
fn with_step(
    saved: Option<crate::catalog::SavedHistory>,
    before: &crate::model::recipe::Recipe,
    after: &crate::model::recipe::Recipe,
) -> crate::catalog::SavedHistory {
    let saved = saved.unwrap_or_else(|| crate::catalog::SavedHistory {
        origin: before.clone(),
        steps: Vec::new(),
        applied: 0,
    });
    let mut history = crate::edit_session::history::History::restored(saved, before);
    let mut current = before.clone();
    history.set_always(
        after,
        &mut current,
        crate::edit_session::history::Step::new(FROM_METADATA, ""),
    );
    history.saved(&current)
}

/// Works out the develop settings `packet` give the photo at `path`, and its
/// edit before, from `started`, as Develop opens a photo not open
/// ([`super::sync::starting_recipe`]): a RAW's header is all that is read,
/// unless it lacks what the settings need.
#[allow(clippy::too_many_arguments)]
fn convert(
    id: PhotoId,
    path: &std::path::Path,
    identity: &crate::storage::Identity,
    packet: &str,
    xmp_orientation: Option<crate::model::orientation::Orientation>,
    started: &Started,
    converting: &Converting,
    cancel: rawmakase_cancel::Cancel<'_>,
) -> Result<ConvertOutcome> {
    let lenses = &converting.libraries.lenses;
    let metadata = match crate::photo::source_metadata(path, lenses) {
        Ok(metadata) => metadata,
        Err(_) => crate::photo::open_source(path, lenses, cancel)?
            .metadata()
            .clone(),
    };
    let (profiles, _) = converting.libraries.profiles.installed(&metadata);
    let profiles = crate::camera_look::with_default(
        path,
        lenses,
        &converting.libraries.fits,
        &metadata,
        profiles,
        cancel,
    );
    let Started {
        record,
        state,
        history,
    } = started;
    let before = crate::edits::Start::capture(record, path, converting.defaults.clone())?
        .resolve(&metadata, &profiles)?;
    if matches!(
        before.origin,
        crate::edits::Origin::Saved | crate::edits::Origin::Lightroom
    ) {
        let raw_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let crop = before
            .recipe
            .constrain_crop
            .then(|| crate::develop::rendered_crop(&before.recipe, &metadata));
        let current_dev =
            crate::xmp::write::sidecar_develop(&before.recipe, &metadata, raw_name, crop);
        let orientation_matches =
            xmp_orientation.is_none_or(|o| o.exif() == current_dev.orientation());
        if orientation_matches && crate::xmp::sidecar::matches_develop(packet, &current_dev) {
            return Ok(ConvertOutcome::UnchangedEcho);
        }
    }
    let (mut after, warnings) = crate::edits::lightroom_edit(packet, &metadata, &profiles)?;
    if let Some(target) = xmp_orientation {
        crate::edits::orient(&mut after, &metadata, Some(target));
    } else if record.recipe.is_some() {
        // Rotate and Flip absent from XMP: carry the saved turn over to the new crop.
        use crate::model::orientation::{Mirror, Orientation, mirror};
        Orientation {
            turns: before.recipe.rotation,
            mirrored: before.recipe.flip_x,
        }
        .apply(&mut after);
        if before.recipe.flip_y {
            mirror(&mut after, Mirror::Vertical);
        }
    } else {
        crate::edits::orient(&mut after, &metadata, record.orientation);
    }
    // A History this release can't read is left as it is, and so the photo.
    let ready = (|| {
        let saved = match history {
            None => None,
            Some(data) => crate::catalog::decode_history(data, &converting.assets)
                .readable()
                .map_err(|e| e.to_string())?,
        };
        let history = with_step(saved, &before.recipe, &after);
        crate::catalog::PreparedEdit::new(&crate::catalog::EditToSave {
            id,
            original: path.into(),
            source: identity,
            recipe: &after,
            export: &before.export,
            history: crate::catalog::HistoryUpdate::Replace(&history),
        })
        .map_err(|e| format!("{e:#}"))
    })();
    Ok(ConvertOutcome::Converted(Box::new(Converted {
        warnings,
        state: *state,
        ready,
    })))
}

/// What the files of the photo at `path` hold, read with `read_file`, and the
/// develop settings `develop` works out from their packet, given the file's
/// identity. Nothing read from a file replaced while it was read is kept: the
/// photo is listed as not read. A missing file's sidecar is read, but not its
/// develop settings, which need the file: the photo is read in part.
fn read_photo(
    path: &std::path::Path,
    read_file: impl FnOnce(&std::path::Path) -> FilesRead,
    develop: impl FnOnce(
        &crate::storage::Identity,
        &str,
        Option<crate::model::orientation::Orientation>,
    ) -> Option<Result<ConvertOutcome, String>>,
) -> PhotoRead {
    let read = read_unchanged(path, |identity| {
        let mut read = read_file(path);
        if identity.is_none()
            && let Some(r) = read.0.as_mut()
        {
            r.sidecar_only = true;
            if r.develop.take().is_some() {
                read.1.unreadable.push((
                    path.to_path_buf(),
                    "its develop settings wait for the photo's file; read it again once the file is back"
                        .to_owned(),
                ));
                // Nothing else it could give: nothing of it is read. Faces
                // People can't keep, and the place it names (only ever used
                // to name files), don't count.
                let mut kept = r.descriptive.clone();
                kept.place = Default::default();
                if !crate::catalog::names_a_face(&kept) {
                    kept.faces = None;
                }
                if kept == Default::default() {
                    read.0 = None;
                }
            }
        }
        // A missing file with no sidecar to read is listed, as before.
        if identity.is_none() && read.0.is_none() && read.1.unreadable.is_empty() {
            read.1
                .unreadable
                .push((path.to_path_buf(), "the photo's file is missing".to_owned()));
        }
        // The file is opened again only when the camera's counts.
        let location = crate::catalog_session::camera_location(read.0.as_ref(), &read.1, || {
            crate::catalog_session::exif_location(path)
        });
        let converted = match read
            .0
            .as_ref()
            .and_then(|r| {
                r.develop
                    .as_deref()
                    .map(|packet| (packet, r.descriptive.orientation))
            })
            .zip(identity)
            .and_then(|((packet, orientation), identity)| develop(identity, packet, orientation))
        {
            Some(Ok(ConvertOutcome::Converted(converted))) => Some(Ok(*converted)),
            Some(Ok(ConvertOutcome::UnchangedEcho)) => {
                if let Some(r) = read.0.as_mut() {
                    r.develop = None;
                    r.descriptive.orientation = None;
                }
                None
            }
            Some(Err(err)) => Some(Err(err)),
            None => None,
        };
        (read, location, converted)
    });
    match read {
        Ok((read, location, converted)) => (read, location, converted),
        Err(e) => {
            let mut report = crate::catalog::SidecarReport::default();
            report
                .unreadable
                .push((path.to_path_buf(), format!("{e:#}")));
            ((None, report), None, None)
        }
    }
}

/// What `read` gives from the file at `path`, given its identity read first
/// (none: the file is missing), or an error if that identity can't be read or
/// the file or its sidecar changed meanwhile: what is read from one file is
/// never saved as another's, nor what a sidecar held half written.
fn read_unchanged<T>(
    path: &std::path::Path,
    read: impl FnOnce(Option<&crate::storage::Identity>) -> T,
) -> Result<T> {
    let missing = |e: &anyhow::Error| {
        e.root_cause()
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    };
    let before = files_seen(path)?;
    let identity = match crate::storage::Identity::read(path) {
        Ok(identity) => Some(identity),
        Err(e) if missing(&e) => None,
        Err(e) => return Err(e),
    };
    let value = read(identity.as_ref());
    let now = match crate::storage::Identity::read(path) {
        Ok(now) => Some(now),
        Err(e) if missing(&e) => None,
        Err(e) => return Err(e),
    };
    ensure!(
        now == identity && files_seen(path)? == before,
        "{CHANGED_WHILE_READ}"
    );
    Ok(value)
}

/// Why a photo whose file changed while it was read is left as it was.
const CHANGED_WHILE_READ: &str = "the file changed while it was read; read it again";

/// Read Metadata from Files while its files are being read.
pub struct Reread {
    /// What each photo's files hold, with the location its camera's EXIF
    /// gives when its XMP has none.
    reader: crate::catalog_session::background::Reader<PhotoRead>,
    paths: std::collections::HashMap<PhotoId, std::path::PathBuf>,
    read: Vec<(PhotoId, std::path::PathBuf, crate::catalog::FileMetadata)>,
    /// Each photo's develop settings, worked out, or why they couldn't be.
    converted: std::collections::HashMap<PhotoId, Result<Converted, String>>,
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
    /// The photos whose files' reads have arrived.
    arrived: std::collections::HashSet<PhotoId>,
    /// What couldn't be read for each photo: the file and why.
    problems: Vec<(PhotoId, std::path::PathBuf, String)>,
    /// All background file reads have arrived and are waiting to commit.
    done: bool,
    /// Frames drawn since `done`: the status line says the read is being
    /// written before the frame that writes it, which draws nothing until done.
    shown: u8,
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
        self.restore_descriptive_with_edits(values, other, ratings, &[], &[], &[])?
            .listed
    }
    /// [`Self::restore_descriptive`], also restoring raw edit rows when Read
    /// Metadata from Files replaced photos' develop settings, while they are
    /// still `expected`, the change's other side, and of the ratings only
    /// the fields `ratings_other`, their other side, differs in. Gives the
    /// photos whose edits were left, as edited since.
    pub(crate) fn restore_descriptive_with_edits(
        &mut self,
        values: &[MetadataSnapshot],
        other: &[MetadataSnapshot],
        ratings: &[Metadata],
        ratings_other: &[Metadata],
        edits: &[EditRowSnapshot],
        expected: &[EditRowSnapshot],
    ) -> Result<Committed<Vec<PhotoId>>> {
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
        let restored = self.session.restore_descriptive_with_edits(
            &values,
            other,
            &ratings,
            ratings_other,
            &edits,
            expected,
        )?;
        let put_back: Vec<PhotoId> = edits
            .iter()
            .map(|e| e.photo)
            .filter(|id| !restored.value.contains(id))
            .collect();
        if !put_back.is_empty() {
            self.edits_changed(put_back);
        }
        self.resort_by_capture_time();
        self.filter();
        self.ui_signals.fields_reload = true;
        Ok(restored)
    }
    /// Lightroom's Read Metadata from Files, for the masters among `ids`:
    /// the files are read in the background, then what they have replaces
    /// the catalog's values, edits included (a location the camera's EXIF
    /// gives only where the catalog has none), as one command.
    pub fn read_metadata_from_files(
        &mut self,
        ids: &[PhotoId],
        libraries: crate::libraries::Libraries,
        defaults: std::sync::Arc<crate::raw_defaults::DevelopDefaults>,
    ) -> Result<()> {
        let converting = Converting {
            libraries,
            defaults,
            assets: self.session.catalog().asset_source(),
        };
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
        // Each photo's edit now, for its History's step before the file's: one
        // that can't be read is left out of the read and listed.
        let catalog = self.session.catalog();
        let started: std::collections::HashMap<PhotoId, Started> = photos
            .iter()
            .filter_map(|(id, _)| {
                // One snapshot: a change made while the rest is read shows.
                let (state, record, history) = catalog.edit_start(*id).ok()?;
                Some((
                    *id,
                    Started {
                        record,
                        state,
                        history,
                    },
                ))
            })
            .collect();
        let started = std::sync::Mutex::new(started);
        let workers = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .clamp(1, 8);
        // Pause SidecarWriter immediately (non-blocking) and wait for at most
        // one in-flight sidecar write off the UI thread before reading files.
        self.sidecar_writer.set_paused(true);
        let pause_gate = self.sidecar_writer.pause_gate();
        let wait_result =
            std::sync::Arc::new(std::sync::OnceLock::<Result<(), &'static str>>::new());
        self.reread = Some(Reread {
            paths: photos.iter().cloned().collect(),
            reader: crate::catalog_session::background::Reader::start_parallel(
                photos,
                self.wake(),
                workers,
                move |id, path, cancel| {
                    // Each photo's start is let go once its file is read.
                    let start = started
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id);
                    let waited = wait_result.get_or_init(|| {
                        pause_gate.wait_idle(super::sidecar_writer::PAUSE_WAIT_TIMEOUT)
                    });
                    if let Err(why) = waited {
                        let mut report = crate::catalog::SidecarReport::default();
                        report.unreadable.push((path.to_path_buf(), (*why).into()));
                        return ((None, report), None, None);
                    }
                    read_photo(
                        path,
                        crate::catalog_session::reread_file_metadata,
                        |identity, packet, orientation| {
                            start.as_ref().map(|start| {
                                convert(
                                    id,
                                    path,
                                    identity,
                                    packet,
                                    orientation,
                                    start,
                                    &converting,
                                    cancel,
                                )
                                .map_err(|e| format!("{e:#}"))
                            })
                        },
                    )
                },
            ),
            read: Vec::new(),
            converted: Default::default(),
            locations: Vec::new(),
            report: Default::default(),
            place: self.place(),
            generation: self.session.generation(),
            deletions,
            arrived: Default::default(),
            problems: Vec::new(),
            done: false,
            shown: 0,
        });
        Ok(())
    }
    /// Stops Read Metadata from Files, dropping what it read, before a
    /// change that may give photos' ids to others.
    pub fn cancel_reread(&mut self) {
        if self.reread.take().is_some() {
            if !self.background_held {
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
            for (id, ((read, report), location, converted)) in batch {
                reread.arrived.insert(id);
                if let Some(location) = location {
                    reread.locations.push((id, location));
                }
                if let Some(converted) = converted {
                    reread.converted.insert(id, converted);
                }
                for (path, why) in &report.unreadable {
                    reread.problems.push((id, path.clone(), why.clone()));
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
                // A photo whose read stopped unexpectedly is left as it was.
                for (id, path) in &reread.paths {
                    if !reread.arrived.contains(id) {
                        let why = "Its read stopped unexpectedly".to_owned();
                        reread.problems.push((*id, path.clone(), why.clone()));
                        reread.report.unreadable.push((path.clone(), why));
                    }
                }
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
        if !self.reread_is_due() {
            return None;
        }
        self.reread.take()
    }
    /// Whether a read whose files are all read is to be saved this frame. The
    /// frame that sees the files read draws the status line before it knows,
    /// and the next draws it saying so: the one after saves, and only then is
    /// an unsaved edit saved first.
    pub(crate) fn reread_is_due(&mut self) -> bool {
        let Some(reread) = self.reread.as_mut().filter(|r| r.done) else {
            return false;
        };
        if reread.shown < 2 {
            reread.shown += 1;
            (self.wake)();
            return false;
        }
        true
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
        if !self.background_held {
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
        // The photos the read has values for, whatever else couldn't be read.
        let had_read: std::collections::HashSet<PhotoId> =
            read.iter().map(|(id, ..)| *id).collect();
        let ids: Vec<PhotoId> = reread
            .paths
            .keys()
            .copied()
            .filter(|id| self.photo(*id).is_some())
            .collect();
        // A location the catalog has, or that was removed, stays.
        let locations: Vec<_> = reread
            .locations
            .into_iter()
            .filter(|(id, _)| self.photo(*id).is_some_and(|p| p.master.is_none()))
            .collect();
        let report = reread.report;
        let people = self.people_before();
        // Each photo whose file has develop settings gets them as a step of its
        // History, "From Metadata", as Lightroom lists every read, changed or
        // not. A photo that can't get that step is left as it was, and listed.
        let mut converted = reread.converted;
        let mut ready = Vec::new();
        // Each file's settings not rendered yet, by file.
        let mut not_rendered = Vec::new();
        // What each photo's edit must still be when its edit is written.
        let mut states = std::collections::HashMap::new();
        let mut left = std::collections::HashSet::new();
        // Each file left as it was, and why.
        let mut skipped = Vec::new();
        for (id, path, _) in read.iter().filter(|(.., r)| r.develop.is_some()) {
            let why = match converted.remove(id) {
                Some(Ok(c)) => match c.ready {
                    Ok(edit) => {
                        ready.push(edit);
                        states.insert(*id, c.state);
                        if !c.warnings.is_empty() {
                            not_rendered.push((*id, path.clone(), c.warnings));
                        }
                        continue;
                    }
                    Err(why) => why,
                },
                Some(Err(why)) => format!("its develop settings can't be used ({why})"),
                None => "its edit couldn't be read".to_owned(),
            };
            skipped.push((path.clone(), why));
            left.insert(*id);
        }
        let read: Vec<_> = read
            .into_iter()
            .filter(|(id, ..)| !left.contains(id))
            .collect();
        let locations: Vec<_> = locations
            .into_iter()
            .filter(|(id, _)| !left.contains(id))
            .collect();
        let written = self.session.apply_file_metadata_with_edits(
            &ids,
            &read,
            &locations,
            reread.deletions,
            ready,
            &states,
        )?;
        let listed = written.listed;
        let crate::catalog::FilesWritten {
            report: written,
            changes,
            ratings,
            metadata,
            changed: changed_since,
            failed,
        } = written.value;
        // Photos the write left as they were, rolled back or edited meanwhile.
        let written_left: std::collections::HashSet<PhotoId> =
            changed_since.iter().chain(&failed).copied().collect();
        not_rendered.retain(|(id, ..)| !written_left.contains(id));
        // A photo the write rolled back is listed once, as left as it was.
        skipped.extend(written.unreadable);
        skipped.extend(
            changed_since
                .iter()
                .filter_map(|id| reread.paths.get(id))
                .map(|path| (path.clone(), EDITED_DURING_READ.to_owned())),
        );
        // The files' face regions may have changed the names suggested for faces.
        self.people_names_changed(people);
        // Undo puts back what the write found, no more: a photo it left alone
        // keeps what was saved there in between.
        let (edits_before, edits_after): (Vec<_>, Vec<_>) = changes.into_iter().unzip();
        let mut edited_ids: Vec<PhotoId> = edits_after.iter().map(|a| a.photo).collect();
        // A photo left as it was because it was edited meanwhile, in another
        // window say, is shown as saved there, in Develop too, though it is no
        // part of this read's Undo.
        edited_ids.extend(changed_since);
        if !edited_ids.is_empty() {
            self.edits_changed(edited_ids.iter().copied());
        }
        self.resort_by_capture_time();
        self.filter();
        let n = ids.len();
        let mut summary = format!("Read metadata from {}", plural(n, "file", "files"));
        let mut problems: Vec<String> = report.summary().into_iter().collect();
        if let Err(e) = &listed {
            problems.push(format!("the photos could not be listed again: {e:#}"));
        }
        let mut details = report.details();
        if !not_rendered.is_empty() {
            let k = not_rendered.len();
            // Saved as rendered now: a profile imported later shows only
            // once the file is read again.
            problems.push(format!(
                "{} settings not rendered yet; read again after importing a missing profile",
                plural(k, "file has", "files have")
            ));
            for (_, path, warnings) in &not_rendered {
                for w in warnings {
                    if !details.is_empty() {
                        details.push('\n');
                    }
                    details.push_str(&format!("{}: {w}", path.display()));
                }
            }
        }
        if !skipped.is_empty() {
            problems.push(format!(
                "{} left as they were",
                plural(skipped.len(), "photo", "photos")
            ));
            for (path, why) in &skipped {
                if !details.is_empty() {
                    details.push('\n');
                }
                details.push_str(&format!("{}: {why}", path.display()));
            }
        }
        // The photos the read left as they were, and those it read in part,
        // are listed until the user has seen them, one line each.
        let mut not_read: std::collections::BTreeMap<std::path::PathBuf, Vec<String>> =
            Default::default();
        for (path, why) in &skipped {
            not_read.entry(path.clone()).or_default().push(why.clone());
        }
        let mut in_part: std::collections::BTreeMap<std::path::PathBuf, Vec<String>> =
            Default::default();
        for (id, file, why) in &reread.problems {
            let Some(photo) = reread.paths.get(id) else {
                continue;
            };
            let why = if file == photo {
                why.clone()
            } else {
                format!("{}: {why}", file.display())
            };
            let partial = had_read.contains(id) && !left.contains(id) && !written_left.contains(id);
            if partial {
                in_part.entry(photo.clone()).or_default().push(why);
            } else {
                not_read.entry(photo.clone()).or_default().push(why);
            }
        }
        let lines = |m: std::collections::BTreeMap<std::path::PathBuf, Vec<String>>| {
            m.into_iter()
                .map(|(path, why)| format!("{}: {}", path.display(), why.join("; ")))
                .collect::<Vec<_>>()
        };
        self.reread_left_out = (lines(not_read), lines(in_part));
        if problems.is_empty() {
            self.messages.done_with_detail(summary.clone(), details);
        } else {
            summary.push_str(" · ");
            summary.push_str(&problems.join(" · "));
            self.messages.warn_with_detail(summary.clone(), details);
        }
        self.ui_signals.fields_reload = true;
        // Undo puts back only what the write changed, as it found and left
        // it: a photo it left, or a value changed elsewhere, stays.
        let (before, after): (Vec<_>, Vec<_>) = metadata.into_iter().unzip();
        let (ratings_before, ratings_after): (Vec<_>, Vec<_>) = ratings.into_iter().unzip();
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
    /// The descriptive changes made since the last call, for the undo log.
    pub fn take_descriptive_done(&mut self) -> Vec<DescriptiveCommand> {
        self.changes.take_descriptive()
    }
}

#[cfg(test)]
mod tests {
    /// What is read from a file replaced while it is read is dropped, even
    /// by one of the same size and time, and the photo listed as not read.
    #[test]
    fn a_file_replaced_while_read_is_not_read() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("a.ARW");
        let xmp = dir.path().join("a.xmp");
        std::fs::write(&path, b"first")?;
        std::fs::write(
            &xmp,
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="3"/>
                </rdf:RDF>
            </x:xmpmeta>"#,
        )?;
        let ((read, report), ..) = super::read_photo(
            &path,
            crate::catalog_session::reread_file_metadata,
            |_, _, _| None,
        );
        assert_eq!(
            read.and_then(|r| r.descriptive.rating),
            Some(3),
            "{report:?}"
        );
        let modified = std::fs::metadata(&path)?.modified()?;
        let ((read, report), location, converted) = super::read_photo(
            &path,
            |p| {
                let read = crate::catalog_session::reread_file_metadata(p);
                std::fs::write(p, b"other").unwrap();
                std::fs::File::options()
                    .write(true)
                    .open(p)
                    .unwrap()
                    .set_modified(modified)
                    .unwrap();
                read
            },
            |_, _, _| None,
        );
        assert!(read.is_none() && location.is_none() && converted.is_none());
        assert_eq!(report.unreadable.len(), 1, "{report:?}");
        assert!(report.unreadable[0].1.contains("changed while it was read"));
        // A file whose identity can't be read isn't read either.
        std::fs::write(&path, b"first")?;
        std::fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(std::time::UNIX_EPOCH - std::time::Duration::from_secs(1))?;
        assert!(crate::storage::Identity::read(&path).is_err());
        let ((read, report), ..) = super::read_photo(
            &path,
            crate::catalog_session::reread_file_metadata,
            |_, _, _| None,
        );
        assert!(read.is_none(), "{report:?}");
        assert_eq!(report.unreadable.len(), 1, "{report:?}");
        // A missing original's sidecar is read, but not its develop settings,
        // which need the original.
        std::fs::remove_file(&path)?;
        let ((read, report), _, converted) = super::read_photo(
            &path,
            crate::catalog_session::reread_file_metadata,
            |_, _, _| panic!("no develop settings without the original"),
        );
        assert_eq!(
            read.and_then(|r| r.descriptive.rating),
            Some(3),
            "{report:?}"
        );
        assert!(converted.is_none());
        // One that appears while its sidecar is read isn't.
        let ((read, report), ..) = super::read_photo(
            &path,
            |p| {
                let read = crate::catalog_session::reread_file_metadata(p);
                std::fs::write(p, b"other").unwrap();
                read
            },
            |_, _, _| None,
        );
        assert!(read.is_none(), "{report:?}");
        assert_eq!(report.unreadable.len(), 1, "{report:?}");
        // A sidecar written to while it is read isn't read: what was read may
        // be half the old file and half the new.
        std::fs::write(&path, b"first")?;
        let ((read, report), ..) = super::read_photo(
            &path,
            |p| {
                let read = crate::catalog_session::reread_file_metadata(p);
                let mut text = std::fs::read_to_string(&xmp).unwrap();
                text.push(' ');
                std::fs::write(&xmp, text).unwrap();
                read
            },
            |_, _, _| None,
        );
        assert!(read.is_none(), "{report:?}");
        assert!(report.unreadable[0].1.contains("changed while it was read"));
        Ok(())
    }
}
