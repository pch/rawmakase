//! What adding a folder leaves out, read from the photos' files in the
//! background and kept in the catalog: capture times, so the photos sort as
//! they were taken, and photo info (camera, lens, exposure, size), with
//! where the photo falls in its camera's sequences, for Auto-Stack. Photos
//! imported from Lightroom already have the first two; Auto-Stack reads
//! their sequences when it needs them. Checksums are read beside them (see
//! `checksums`).
use super::CatalogSession;
use super::background::{BackfillControl, Reader};
use crate::catalog::{PhotoId, SavedSequence};
use crate::exif::Sequence;
use crate::file_info::{can_read, capture_time_and_location, has_capture_time, read_info};
use crate::metadata::PhotoInfo;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// The readers under way, and what they have tried.
#[derive(Default)]
pub(super) struct Backfill {
    capture: Option<Reader<FileDates>>,
    /// Photos the capture-time backfill tried since the last online check.
    capture_tried: HashSet<PhotoId>,
    info: Option<Reader<Option<InfoRead>>>,
    /// Photo info was asked for while it was being read.
    info_again: bool,
    pub(super) checksums: super::checksums::Checksums,
    /// Reading the files of batches whose bursts are to be stacked.
    pub(super) bursts: Option<super::import_stacks::Reading>,
    /// Asked to read them while reading: once done, read again.
    pub(super) bursts_again: bool,
    /// Shared foreground pause, user checksum pause, and remote-volume
    /// serialization gate for this generation's background readers.
    pub(super) control: Arc<BackfillControl>,
}

/// What one poll of the capture-time backfill saved.
#[derive(Debug, Default)]
pub struct CaptureSaved {
    /// The capture times photos took, in their order.
    pub times: Vec<(PhotoId, String)>,
    /// The photos given the location their camera's EXIF GPS gives.
    pub located: Vec<PhotoId>,
}

/// What one poll of a backfill saved.
#[derive(Debug, Default)]
pub struct Saved<T> {
    /// What was saved in the catalog and is now in the session's lists.
    pub saved: T,
    /// Saving failed; what was read is read again after the next online check.
    pub error: Option<anyhow::Error>,
    /// The reader finished, and photos it did not cover may want reading:
    /// start it again.
    pub start_again: bool,
}

impl CatalogSession {
    /// Reads the capture times still missing, of the photos `available` says
    /// are online and not tried since [`Self::retry_capture_times`]: those
    /// with no date, and those whose import facts still want the date their
    /// file's EXIF gives, whatever date the photo has
    /// ([`crate::catalog::Catalog::photos_to_read_exif_capture`]).
    pub fn start_capture_times(&mut self, available: impl Fn(&Path) -> bool) {
        if self.backfill.capture.is_some() {
            return;
        }
        // Without them, the photos with no date are still read.
        let unread: HashSet<PhotoId> = self
            .catalog
            .photos_to_read_exif_capture()
            .map(|ids| ids.into_iter().collect())
            .unwrap_or_default();
        let tried = &self.backfill.capture_tried;
        let todo: Vec<_> = self
            .photos
            .iter()
            .filter(|p| {
                (p.captured.is_empty() || unread.contains(&p.id))
                    && p.master.is_none()
                    && !tried.contains(&p.id)
                    && has_capture_time(&p.path)
                    && available(&p.path)
            })
            .map(|p| (p.id, p.path.clone()))
            .collect();
        if !todo.is_empty() {
            self.backfill
                .capture_tried
                .extend(todo.iter().map(|(id, _)| *id));
            self.backfill.capture = Some(Reader::start_paced(
                todo,
                self.wake.clone(),
                self.backfill.control.clone(),
                None,
                read_dates,
            ));
        }
    }
    /// Pauses automatic background catalog reads (`capture_times`,
    /// `photo_info`, `import_stacks`, and `checksums`) while foreground work
    /// (Develop/Reference loads, exports, preview builds, or visible Library
    /// previews) runs, or lets them go on.
    #[cfg(test)]
    pub(crate) fn pause_background_reads(&mut self, paused: bool) {
        self.backfill.control.set_foreground_paused(paused);
    }
    /// Atomically updates both the foreground pause (all automatic backfill
    /// readers) and the Preferences checksum pause (checksum reader only).
    pub(crate) fn set_background_pause_flags(&mut self, foreground: bool, checksums_user: bool) {
        self.backfill
            .control
            .set_pause_flags(foreground, checksums_user);
    }
    /// Stops the background reads before a change that may give removed
    /// photos' ids to new ones; the next starts read what is still missing.
    pub fn stop_background_reads(&mut self) {
        self.stop_backfill();
    }
    /// Drops the readers under way, whose results could otherwise land on
    /// photos given the ids of photos removed meanwhile. The next starts read
    /// what is still missing.
    pub(super) fn stop_backfill(&mut self) {
        let (foreground_paused, checksums_user_paused) = self.backfill.control.pause_flags();
        let checksums = std::mem::take(&mut self.backfill.checksums).stopped();
        // Replace `control` with a fresh instance preserving pause flags so a
        // detached reader stuck on a stalled mount cannot hold remote slots or
        // guards across generations.
        self.backfill = Backfill {
            checksums,
            control: Arc::new(BackfillControl::new(
                foreground_paused,
                checksums_user_paused,
            )),
            ..Backfill::default()
        };
    }
    /// Lets the next [`Self::start_capture_times`] try every photo again, as
    /// once more photos are online.
    pub fn retry_capture_times(&mut self) {
        self.backfill.capture_tried.clear();
    }
    /// Whether capture times are being read.
    #[cfg(any(test, feature = "test-support"))]
    pub fn reading_capture_times(&self) -> bool {
        self.backfill.capture.is_some()
    }
    /// Saves the capture times read so far, a virtual copy taking its
    /// master's, with what each read found for the photo's import facts, and
    /// the locations the same reads found in the cameras' EXIF GPS, for the
    /// photos the catalog has none for. Returns the times saved (the photos
    /// keep their order) and the photos located.
    pub fn poll_capture_times(&mut self) -> Saved<CaptureSaved> {
        let Some(reader) = &self.backfill.capture else {
            return Saved::default();
        };
        let (read, done) = reader.poll();
        if done {
            self.backfill.capture = None;
        }
        let locations: Vec<(PhotoId, crate::metadata::Location)> = read
            .iter()
            .filter_map(|(id, read)| Some((*id, read.location.clone()?)))
            .collect();
        let reads: Vec<(PhotoId, Option<String>)> = read
            .into_iter()
            .filter_map(|(id, read)| match read.capture {
                CaptureRead::Dated(time) => Some((id, Some(time))),
                CaptureRead::Undated => Some((id, None)),
                CaptureRead::Unreadable => None,
            })
            .collect();
        let dated: Vec<(PhotoId, String)> = reads
            .iter()
            .filter_map(|(id, time)| Some((*id, time.clone()?)))
            .collect();
        let mut out = Saved {
            start_again: done,
            ..Default::default()
        };
        if !reads.is_empty() || !locations.is_empty() {
            self.changed();
            match self.catalog.record_capture_reads(&reads, &locations) {
                // Only the photos given a date: one read only for its import
                // facts keeps its own, as the catalog does.
                Ok(located) => {
                    out.saved = CaptureSaved {
                        times: self.apply_capture_times(&dated),
                        located,
                    }
                }
                Err(e) => out.error = Some(e),
            }
        }
        out
    }
    /// Gives the session's photos without a date (a virtual copy, its
    /// master's) the times read, as [`crate::catalog::Catalog::fill_capture_times`]
    /// gives the catalog's. Returns the times read that some photo took, in
    /// their order.
    fn apply_capture_times(&mut self, times: &[(PhotoId, String)]) -> Vec<(PhotoId, String)> {
        let by_id: HashMap<PhotoId, &String> = times.iter().map(|(id, t)| (*id, t)).collect();
        let mut taken = HashSet::new();
        for photo in &mut self.photos {
            if !photo.captured.is_empty() {
                continue;
            }
            let read = [Some(photo.id), photo.master]
                .into_iter()
                .flatten()
                .find(|id| by_id.contains_key(id));
            if let Some(read) = read {
                photo.captured = by_id[&read].clone();
                taken.insert(read);
            }
        }
        times
            .iter()
            .filter(|(id, _)| taken.contains(id))
            .cloned()
            .collect()
    }
    /// Reads the info of the photos that have none or are to be read again
    /// (see [`crate::catalog::Catalog::photos_to_read_info`]), of those
    /// `available` says are online; asked while reading, it reads again once
    /// done.
    /// Photo info is read with `lenses` from now on.
    pub fn set_lens_profiles(&mut self, lenses: crate::photo::LensProfiles) {
        self.lenses = lenses;
    }
    /// The lens profiles photo info is read with.
    #[cfg(any(test, feature = "test-support"))]
    pub fn lens_profiles(&self) -> &crate::photo::LensProfiles {
        &self.lenses
    }
    pub fn start_photo_info(&mut self, available: impl Fn(&Path) -> bool) {
        if self.backfill.info.is_some() {
            self.backfill.info_again = true;
            return;
        }
        let Ok(missing) = self.catalog.photos_to_read_info() else {
            return;
        };
        let missing: HashSet<PhotoId> = missing.into_iter().collect();
        let todo: Vec<_> = self
            .photos
            .iter()
            .filter(|p| missing.contains(&p.id) && available(&p.path))
            .map(|p| (p.id, p.path.clone()))
            .collect();
        if !todo.is_empty() {
            let lenses = self.lenses.clone();
            self.backfill.info = Some(Reader::start_paced(
                todo,
                self.wake.clone(),
                self.backfill.control.clone(),
                None,
                move |path| read_info_and_sequence(path, &lenses),
            ));
        }
    }
    /// Whether photo info is being read.
    pub fn reading_photo_info(&self) -> bool {
        self.backfill.info.is_some()
    }
    /// Saves the photo info read so far. Returns how many photos' info was
    /// saved; a file that could not be read is left for the next online check.
    pub fn poll_photo_info(&mut self) -> Saved<usize> {
        let Some(reader) = &self.backfill.info else {
            return Saved::default();
        };
        let (read, done) = reader.poll();
        let mut out = Saved::default();
        if done {
            self.backfill.info = None;
            out.start_again = std::mem::take(&mut self.backfill.info_again);
        }
        let mut sequences = Vec::new();
        let infos: Vec<_> = read
            .into_iter()
            .filter_map(|(id, read)| {
                let InfoRead { info, sequence } = read?;
                sequences.extend(sequence.map(|sequence| (id, sequence)));
                Some((id, info))
            })
            .collect();
        if !infos.is_empty() {
            self.changed();
            let saved = self
                .catalog
                .fill_photo_info(&infos)
                .and_then(|()| self.catalog.save_sequences(&sequences));
            match saved {
                Ok(()) => out.saved = infos.len(),
                Err(e) => out.error = Some(e),
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
enum CaptureRead {
    Dated(String),
    /// The file has no date; it keeps sorting before dated photos.
    Undated,
    /// The file could not be opened, e.g. it is offline; tried again later.
    Unreadable,
}

/// What the capture-time backfill reads of a file: its date, and where its
/// camera's EXIF GPS says it was taken, when that counts
/// ([`super::camera_location`]).
struct FileDates {
    capture: CaptureRead,
    location: Option<crate::metadata::Location>,
}

/// The file's date and location, from one read of its EXIF. Only a file
/// whose EXIF has a location has its XMP read again, to tell whether that
/// gives one of its own (or can't be read); the catalog then gives the
/// camera's only to a photo with no location.
fn read_dates(path: &Path) -> FileDates {
    let location = std::cell::Cell::new(None);
    let capture = read_capture_with(path, |path| {
        let (time, found) = capture_time_and_location(path);
        location.set(found);
        time
    });
    let location = location.take().and_then(|camera| {
        let (xmp, found) = super::read_file_metadata(path);
        super::camera_location(xmp.as_ref(), &found, || Some(camera))
    });
    FileDates { capture, location }
}

/// The date [`read_dates`] reads, read with `read`, which can't tell a file
/// without a date from a read that failed. When `read` finds a date directly,
/// it returns without opening the file again. Otherwise, the file is taken for
/// one with no date only once all of it was read without an error (and it is
/// non-empty) and a second `read` still finds none, with the file's identity
/// unchanged across the full read: a read cut short, as on a card pulled or a
/// file still being written, is read again later rather than its import facts
/// recorded as having no date.
fn read_capture_with(path: &Path, read: impl Fn(&Path) -> Option<String>) -> CaptureRead {
    if let Some(time) = read(path) {
        return CaptureRead::Dated(time);
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return CaptureRead::Unreadable;
    };
    let Ok(before) = crate::storage::Identity::from_file(&mut file) else {
        return CaptureRead::Unreadable;
    };
    if before.size == 0 {
        return CaptureRead::Unreadable;
    }
    if std::io::copy(&mut file, &mut std::io::sink()).is_err() {
        return CaptureRead::Unreadable;
    }
    let again = read(path);
    let same = crate::storage::Identity::read(path).ok().as_ref() == Some(&before);
    match again {
        Some(time) if same => CaptureRead::Dated(time),
        None if same => CaptureRead::Undated,
        _ => CaptureRead::Unreadable,
    }
}

/// What the photo-info backfill reads of a file.
struct InfoRead {
    info: Option<PhotoInfo>,
    /// `None` when it could not be read now; read when Auto-Stack wants it.
    sequence: Option<SavedSequence>,
}

/// The file's info and sequence, read in one pass over new photos; `None`
/// when the file cannot be read now.
fn read_info_and_sequence(path: &Path, lenses: &crate::photo::LensProfiles) -> Option<InfoRead> {
    let info = read_info(path, lenses, crate::environment::preview_reads::in_pieces())?;
    Some(InfoRead {
        info,
        sequence: read_sequence(path, crate::exif::sequence),
    })
}

/// What the file at `path` says of its sequence, as `read` reads it, with
/// the file it was read from; `None` when the file can't be read now (its
/// contents included: a file without permission keeps its stamp once
/// allowed) or changed while it was read, so nothing is kept of it.
pub fn read_sequence(path: &Path, read: fn(&Path) -> Option<Sequence>) -> Option<SavedSequence> {
    let stamp = crate::storage::Stamp::read(path).ok()?;
    if !can_read(path) {
        return None;
    }
    let sequence = read(path);
    (crate::storage::Stamp::read(path).ok()? == stamp).then_some(SavedSequence { stamp, sequence })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A RAW's photo info comes from its header, read without the rest of the
    /// file on a local volume too. Read whole, a 100,000-photo catalog of
    /// 43 MB RAWs had 3.2 TB read in its first fifteen minutes, one core busy
    /// throughout.
    #[test]
    fn a_raw_s_info_is_read_from_its_header_alone() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = crate::environment::preview_reads::fixture::dng(dir.path());
        let before = crate::raw::whole_file_reads();
        let info = read_info(&path, &crate::photo::LensProfiles::none(), true)
            .flatten()
            .expect("the header's info");
        assert_eq!(crate::raw::whole_file_reads(), before, "read whole");
        assert_eq!(info.exposure_text().as_deref(), Some("1/250 sec at f/2.8"));
        assert_eq!(info.iso_text().as_deref(), Some("ISO 200"));
        Ok(())
    }

    /// An X3F, whose sensor data RAWmakase doesn't decode, has the info of
    /// its preview's EXIF, else of its property list (SD9, SD10), read
    /// without decoding; one that can't be read is tried again (#671).
    #[test]
    fn an_x3f_has_the_info_of_its_preview_exif_or_property_list() -> anyhow::Result<()> {
        use crate::exif::{CameraExif, Field, tag};
        use crate::export::exif::{Container, camera_raw, x3f_with_properties};
        let dir = tempfile::tempdir()?;
        let quattro = dir.path().join("SDIM4388.X3F");
        let camera = CameraExif {
            main: vec![
                Field::ascii(tag::MAKE, "SIGMA"),
                Field::ascii(tag::MODEL, "SIGMA dp2 Quattro"),
            ],
            exif: vec![
                Field::rational(tag::EXPOSURE_TIME, 1, 250),
                Field::rational(tag::F_NUMBER, 28, 10),
                Field::short(tag::ISO, 200),
                Field::rational(tag::FOCAL_LENGTH, 30, 1),
                Field::ascii(tag::LENS_MODEL, "30mm F2.8"),
            ],
            gps: Vec::new(),
        };
        std::fs::write(&quattro, camera_raw(Container::X3f, camera))?;
        let info = read_info(&quattro, &crate::photo::LensProfiles::none(), true)
            .flatten()
            .expect("the preview's info");
        assert_eq!(info.camera.as_deref(), Some("SIGMA dp2 Quattro"));
        assert_eq!(info.lens.as_deref(), Some("30mm F2.8"));
        assert_eq!(info.exposure_text().as_deref(), Some("1/250 sec at f/2.8"));
        assert_eq!(info.iso_text().as_deref(), Some("ISO 200"));
        assert_eq!(info.focal_text().as_deref(), Some("30 mm"));
        let sd9 = dir.path().join("RAW_SIGMA_SD9.X3F");
        std::fs::write(
            &sd9,
            x3f_with_properties(&[
                ("ISO", "100"),
                ("CAMMANUF", "SIGMA"),
                ("CAMMODEL", "SIGMA SD9"),
                ("EXPTIME", "41408"),
                ("LENSMODEL", "16"),
                ("APERTURE", "5.18736"),
                ("FLENGTH", "53"),
            ]),
        )?;
        let info = read_info(&sd9, &crate::photo::LensProfiles::none(), true)
            .flatten()
            .expect("the property list's info");
        assert_eq!(info.camera.as_deref(), Some("SIGMA SD9"));
        assert_eq!(info.lens, None);
        assert_eq!(info.exposure_text().as_deref(), Some("1/24 sec at f/5.2"));
        assert_eq!(info.iso_text().as_deref(), Some("ISO 100"));
        assert_eq!(info.focal_text().as_deref(), Some("53 mm"));
        // An X3F that says nothing (or whose preview couldn't be read) is
        // tried again later, not kept as a photo without info.
        let blank = dir.path().join("blank.X3F");
        std::fs::write(&blank, x3f_with_properties(&[]))?;
        assert_eq!(
            read_info(&blank, &crate::photo::LensProfiles::none(), true),
            None
        );
        // Gone, it is tried again later.
        std::fs::remove_file(&sd9)?;
        assert_eq!(
            read_info(&sd9, &crate::photo::LensProfiles::none(), true),
            None
        );
        Ok(())
    }
    #[test]
    fn a_file_that_changes_or_goes_while_read_is_read_again_later() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("a.jpg");
        std::fs::write(&file, b"no date in here")?;
        // Read whole and unchanged: it has no date.
        assert_eq!(read_capture_with(&file, |_| None), CaptureRead::Undated);
        // Still being written, or the card pulled: tried again, never
        // taken for a file without a date.
        let grows = read_capture_with(&file, |p| {
            use std::io::Write as _;
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(p) {
                let _ = f.write_all(b", and more");
            }
            None
        });
        assert_eq!(grows, CaptureRead::Unreadable);
        // Empty (0-byte) file stays unreadable rather than recorded undated.
        let empty = dir.path().join("empty.jpg");
        std::fs::write(&empty, b"")?;
        assert_eq!(read_capture_with(&empty, |_| None), CaptureRead::Unreadable);
        let gone = read_capture_with(&file, |p| {
            std::fs::remove_file(p).ok();
            None
        });
        assert_eq!(gone, CaptureRead::Unreadable);
        // A read that failed part way, the file unchanged: read again, from
        // the bytes just read whole, it finds the date.
        std::fs::write(&file, b"a date in here")?;
        let tries = std::cell::Cell::new(0);
        let flaky = read_capture_with(&file, |_| {
            tries.set(tries.get() + 1);
            (tries.get() > 1).then(|| "2024-03-02T10:00:01.000".to_string())
        });
        assert_eq!(flaky, CaptureRead::Dated("2024-03-02T10:00:01.000".into()));
        Ok(())
    }

    #[test]
    fn read_capture_with_skips_identity_read_when_date_is_found_directly() {
        // A non-existent path fails `can_read` and `Identity::read` if either
        // runs before `read`; when `read` finds a date directly, neither extra
        // open/stat/64 KiB read should occur.
        let missing = Path::new("/nonexistent/rawmakase/direct-date.dng");
        let got = read_capture_with(missing, |_| Some("2024-03-02T10:00:01.000".to_string()));
        assert_eq!(got, CaptureRead::Dated("2024-03-02T10:00:01.000".into()));
    }
}
