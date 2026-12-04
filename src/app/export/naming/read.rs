//! Reading what file names need from the photos' files, in the
//! background: every photo's camera make and model (the catalog keeps a
//! combined camera label, which is not Lightroom's Make or Model), the
//! title, caption, copyright and creator of a photo the catalog has none of
//! its own for, and for a photo opened without a catalog also its capture
//! time and photo info.
//!
//! A read belongs to the scope it was started for (Export's). It is started only
//! when the template needs what it reads, and cancelled when the scope is
//! replaced or the dialog closes; a completion of any other read is dropped.
//! Failure, a panic or a lost worker end it as Failed, never busy. The worker
//! only reads files, so at exit it is left to end with the process: nothing
//! waits for it.
use crate::app::worker::Event;
use crate::export_settings::{CameraNames, FileFacts, NameFields, Needs};
use crate::metadata::PhotoInfo;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    mpsc::Sender,
};

/// What one photo's file gave.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FileFields {
    pub camera: CameraNames,
    /// For a photo without a catalog: its capture time and photo info.
    pub captured: Option<String>,
    pub info: Option<PhotoInfo>,
    /// Its own title, caption, copyright and creator, when asked for.
    pub descriptive: FileText,
    /// What names take from the file alone.
    pub facts: FileFacts,
}

/// What a file says of a photo's title, caption, copyright and creator:
/// its sidecar's, else its own XMP's, else its EXIF's (Image Description,
/// Copyright, Artist); `None` where none says anything.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FileText {
    pub title: Option<String>,
    pub caption: Option<String>,
    pub copyright: Option<String>,
    /// ", " between them, as Lightroom names them.
    pub creator: Option<String>,
    /// The first of them.
    pub artist: Option<String>,
}

/// One photo to read: its file, and whether it has no catalog (so its
/// capture time and photo info come from the file too).
#[derive(Clone, Debug)]
pub(in crate::app) struct ToRead {
    pub path: PathBuf,
    pub standalone: bool,
    /// The catalog lacks some of its title, caption, copyright and creator,
    /// which the file then gives.
    pub descriptive: bool,
    /// The imported lens profiles a standalone photo's info is read with.
    pub lenses: crate::photo::LensProfiles,
}

/// Reads one photo's file: what it gave, or why it can't be read (a file
/// with no names gives none; one that can't be opened is an error).
pub(in crate::app) type Reader = Arc<dyn Fn(&ToRead) -> Result<FileFields, String> + Send + Sync>;

/// Each photo's read, in order: what its file gave, or why it couldn't be
/// read.
pub(crate) type Reads = Vec<Result<FileFields, String>>;

/// Where a read stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) enum Status {
    /// None started for the scope.
    #[default]
    Idle,
    /// `done` of `total` photos read.
    Reading { done: usize, total: usize },
    /// Read, and in the scope's fields.
    Ready,
    /// Not all could be read: why. What was read is in the scope's fields.
    Failed(String),
}

enum State {
    Idle,
    Reading {
        request: u64,
        cancel: Arc<AtomicBool>,
        done: Arc<AtomicUsize>,
        total: usize,
    },
    Ready,
    Failed(String),
}

/// Tells each read from every other, of any host's reader: a completion
/// is taken only by the reader whose read it is, never by a reader made
/// later for another dialog.
static READS: AtomicU64 = AtomicU64::new(1);

/// The scope's read.
pub(in crate::app) struct NameRead {
    state: State,
    reader: Reader,
}
impl Default for NameRead {
    fn default() -> Self {
        Self {
            state: State::Idle,
            reader: Arc::new(read_file),
        }
    }
}

impl NameRead {
    pub(crate) fn status(&self) -> Status {
        match &self.state {
            State::Idle => Status::Idle,
            State::Reading { done, total, .. } => Status::Reading {
                done: done.load(Ordering::Relaxed).min(*total),
                total: *total,
            },
            State::Ready => Status::Ready,
            State::Failed(why) => Status::Failed(why.clone()),
        }
    }
    #[cfg(test)]
    pub(crate) fn set_reader(&mut self, reader: Reader) {
        self.reader = reader;
    }

    /// Reads `photos` on a worker, which sends [`Event::NamesRead`] with this
    /// read's request id; any read under way is cancelled.
    pub(crate) fn start(
        &mut self,
        photos: Vec<ToRead>,
        events: Sender<Event>,
        wake: crate::app::shell::host::Wake,
    ) {
        self.cancel();
        let request = READS.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        self.state = State::Reading {
            request,
            cancel: cancel.clone(),
            done: done.clone(),
            total: photos.len(),
        };
        let reader = self.reader.clone();
        let repaint = wake.clone();
        crate::app::task::spawn(
            events,
            wake,
            move |events| {
                let mut read = Vec::with_capacity(photos.len());
                for photo in &photos {
                    // Nobody waits for it any more.
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    read.push(reader(photo));
                    done.fetch_add(1, Ordering::Relaxed);
                    repaint();
                }
                let _ = events.send(Event::NamesRead {
                    request,
                    read: Ok(read),
                });
            },
            move |events, message| {
                let _ = events.send(Event::NamesRead {
                    request,
                    read: Err(message),
                });
            },
        );
    }

    /// Stops the read under way, or forgets the one done: the scope is
    /// replaced, or the dialog closed.
    pub(crate) fn cancel(&mut self) {
        if let State::Reading { cancel, .. } = &self.state {
            cancel.store(true, Ordering::Relaxed);
        }
        self.state = State::Idle;
    }

    /// A read finished: for the read under way, each photo's fields (`None`
    /// for one that couldn't be read) and why some couldn't, after which the
    /// read is Ready or Failed; `None` for any other read (cancelled,
    /// replaced).
    pub(crate) fn finished(
        &mut self,
        request: u64,
        read: Result<Reads, String>,
    ) -> Option<(Vec<Option<FileFields>>, Option<String>)> {
        let total = match &self.state {
            State::Reading {
                request: current,
                total,
                ..
            } if *current == request => *total,
            _ => return None,
        };
        let (fields, failed) = match read {
            Ok(reads) if reads.len() == total => {
                let failures: Vec<String> = reads
                    .iter()
                    .filter_map(|r| r.as_ref().err().cloned())
                    .collect();
                let failed = match failures.as_slice() {
                    [] => None,
                    [one] => Some(one.clone()),
                    [first, ..] => Some(format!(
                        "{} of {total} files could not be read ({first})",
                        failures.len()
                    )),
                };
                (reads.into_iter().map(Result::ok).collect(), failed)
            }
            Ok(_) => (
                vec![None; total],
                Some("the photos changed while they were read".into()),
            ),
            Err(why) => (vec![None; total], Some(why)),
        };
        self.state = match &failed {
            None => State::Ready,
            Some(why) => State::Failed(why.clone()),
        };
        Some((fields, failed))
    }
}

impl Drop for NameRead {
    /// A read nobody can take any more stops (its dialog is gone).
    fn drop(&mut self) {
        self.cancel();
    }
}

/// What the files of a scope give, `standalone` when its photo has no
/// catalog, `descriptive` when the catalog lacks some photo's title,
/// caption, copyright or creator: the catalog has the rest.
pub(in crate::app) fn file_sourced(standalone: bool, descriptive: bool) -> Needs {
    Needs {
        captured: standalone,
        info: standalone,
        camera: true,
        descriptive,
        facts: true,
    }
}

/// Puts what `photo`'s file gave in its fields: a title, caption, copyright
/// or creator only where the catalog has none of its own.
pub(in crate::app) fn fill(fields: &mut NameFields, read: FileFields, standalone: bool) {
    fields.camera = read.camera;
    fields.facts = read.facts;
    if standalone {
        fields.captured = read.captured;
        fields.info = read.info.unwrap_or_default();
    }
    let text = read.descriptive;
    for (field, file) in [
        (&mut fields.title, text.title),
        (&mut fields.caption, text.caption),
        (&mut fields.copyright, text.copyright),
        (&mut fields.creator, text.creator),
        (&mut fields.artist, text.artist),
    ] {
        if field.is_none() {
            *field = file;
        }
    }
}

/// What `path`'s sidecar (else its own XMP) and EXIF say that names use:
/// its own title, caption, copyright and creator (see [`FileText`]), and
/// the facts only the file has. A CR3's, MRW's or X3F's EXIF is what
/// RAWmakase's RAW decoders find, which has no Software.
fn file_names(path: &std::path::Path) -> (FileText, FileFacts) {
    use crate::metadata::Value;
    let xmp = crate::catalog_session::read_file_metadata(path)
        .0
        .unwrap_or_default();
    let lang = |value: Option<Value<crate::metadata::LangAlt>>| match value? {
        Value::Set(langs) => Some(langs.default_text().unwrap_or_default().to_string()),
        Value::Cleared => Some(String::new()),
    };
    let exif = crate::exif::read_for_names(path).or_else(|| crate::photo::camera_exif(path));
    let tag = |tag: u16| {
        exif.as_ref()
            .and_then(|e| e.get(tag))
            .and_then(crate::exif::Field::text)
            // A copyright's editor part follows a NUL: the photographer's.
            .map(|t| t.split('\0').next().unwrap_or_default().trim().to_string())
            .filter(|t| !t.is_empty())
    };
    use crate::exif::tag::{ARTIST, COPYRIGHT, FOCAL_LENGTH_IN_35MM, IMAGE_DESCRIPTION, SOFTWARE};
    let creators: Option<Vec<String>> = match xmp.creator {
        Some(Value::Set(names)) => Some(names),
        Some(Value::Cleared) => Some(Vec::new()),
        // EXIF's Artist names several people with "; " between them.
        None => tag(ARTIST).map(|artist| {
            artist
                .split(';')
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .map(String::from)
                .collect()
        }),
    };
    let text = FileText {
        title: lang(xmp.title),
        caption: lang(xmp.caption).or_else(|| tag(IMAGE_DESCRIPTION)),
        copyright: lang(xmp.copyright).or_else(|| tag(COPYRIGHT)),
        creator: creators.as_ref().map(|c| c.join(", ")),
        artist: creators.map(|c| c.into_iter().next().unwrap_or_default()),
    };
    let place = xmp.place;
    let facts = FileFacts {
        software: tag(SOFTWARE),
        focal_35mm: exif
            .as_ref()
            .and_then(|e| e.get(FOCAL_LENGTH_IN_35MM))
            .and_then(crate::exif::Field::number)
            .filter(|mm| mm.is_finite() && *mm > 0. && *mm < 100_000.)
            .map(|mm| mm.round() as u32),
        headline: place.headline,
        city: place.city,
        state: place.state,
        country: place.country,
        sublocation: place.sublocation,
    };
    (text, facts)
}

/// The real reader: the camera's make and model from the file's EXIF, else
/// (a CR3 and other RAWs whose EXIF isn't read) from its RAW header, as the
/// file writes them; the maker spelled as RAWmakase spells it, as Lightroom
/// does ("SONY" is "Sony"). A photo without a catalog gets its capture time
/// and photo info (dimensions included) as the catalog reads them for
/// photos added from folders. A file that can't be opened now is an error,
/// never a photo without names.
fn read_file(photo: &ToRead) -> Result<FileFields, String> {
    let path = &photo.path;
    let unreadable = || {
        format!(
            "{} can't be read",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    };
    // A photo whose folder isn't on this computer has only the catalog's
    // path for it, which names no file here.
    if !path.is_absolute() || !crate::file_info::can_read(path) {
        return Err(unreadable());
    }
    let (captured, info) = if photo.standalone {
        let info = crate::file_info::read_info(
            path,
            &photo.lenses,
            crate::environment::preview_reads::in_pieces(),
        )
        .ok_or_else(unreadable)?;
        (crate::file_info::capture_time(path), info)
    } else {
        (None, None)
    };
    let (make, model) = match crate::exif::camera_names(path) {
        Some((make, model)) if !(make.is_empty() && model.is_empty()) => (make, model),
        _ => crate::raw::file_camera_names(path)
            .map(|n| (n.make, n.model))
            .unwrap_or_default(),
    };
    let known = |text: String| Some(text.trim().to_string()).filter(|t| !t.is_empty());
    let (text, facts) = file_names(path);
    Ok(FileFields {
        camera: CameraNames::Read {
            make: known(make).map(|make| crate::raw::maker_name(&make)),
            model: known(model),
        },
        captured,
        info,
        descriptive: if photo.descriptive {
            text
        } else {
            FileText::default()
        },
        facts,
    })
}

/// What names take from the photo at `path` that no catalog has yet (Import
/// Photos' scan of a card): everything [`read_file`] reads, with its own
/// title, caption, copyright and creator, its capture time as the catalog's
/// backfill reads it (EXIF, else the RAW container) and its photo info. A
/// file that can't be opened now is an error; one whose info can't be made
/// out still gives the rest, as Add Folder still adds it.
pub(in crate::app) fn read_new_photo(
    path: &std::path::Path,
    lenses: &crate::photo::LensProfiles,
) -> Result<NameFields, String> {
    let read = read_file(&ToRead {
        path: path.to_path_buf(),
        standalone: false,
        descriptive: true,
        lenses: lenses.clone(),
    })?;
    let mut fields = NameFields::default();
    fill(&mut fields, read, false);
    // What the catalog will have of it once added, as Add Folder reads it:
    // its rating, label and keywords from its sidecar or its own XMP.
    if let Some(xmp) = crate::catalog_session::read_file_metadata(path).0 {
        fields.rating = xmp.rating.unwrap_or(0);
        fields.label = xmp.label.unwrap_or_default();
        let mut keywords: Vec<String> = xmp
            .keywords
            .unwrap_or_default()
            .into_iter()
            .filter_map(|path| path.last().cloned())
            .collect();
        // By name, as Lightroom lists them, each once.
        keywords.sort_by_cached_key(|k| (k.to_lowercase(), k.clone()));
        keywords.dedup();
        fields.keywords = keywords.join(", ");
    }
    fields.captured = crate::file_info::capture_time(path);
    fields.info =
        crate::file_info::read_info(path, lenses, crate::environment::preview_reads::in_pieces())
            .flatten()
            .unwrap_or_default();
    Ok(fields)
}

#[cfg(test)]
mod new_photo_tests {
    #[test]
    fn a_new_photo_names_by_the_rating_label_and_keywords_its_files_give() -> anyhow::Result<()> {
        let d = tempfile::tempdir()?;
        let photo = d.path().join("A.jpg");
        image::RgbImage::new(4, 4).save(&photo)?;
        std::fs::write(
            d.path().join("A.jpg.xmp"),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmp:Rating="5" xmp:Label="Red">
<dc:subject><rdf:Bag><rdf:li>Zebra</rdf:li><rdf:li>apple</rdf:li></rdf:Bag></dc:subject>
</rdf:Description></rdf:RDF></x:xmpmeta>"#,
        )?;
        let fields = super::read_new_photo(&photo, &crate::photo::LensProfiles::none())
            .map_err(anyhow::Error::msg)?;
        assert_eq!(fields.rating, 5);
        assert_eq!(fields.label, "Red");
        assert_eq!(fields.keywords, "apple, Zebra");
        Ok(())
    }
}

/// For tests: the real reader.
#[cfg(test)]
pub(in crate::app) fn read_path(
    path: &std::path::Path,
    standalone: bool,
) -> Result<FileFields, String> {
    read_file(&ToRead {
        path: path.to_path_buf(),
        standalone,
        descriptive: true,
        lenses: crate::photo::LensProfiles::none(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// The completion a read sends, waited for.
    fn completion(events: &mpsc::Receiver<Event>) -> (u64, Result<Reads, String>) {
        loop {
            match events.recv_timeout(std::time::Duration::from_secs(10)) {
                Ok(Event::NamesRead { request, read }) => return (request, read),
                Ok(_) => {}
                Err(e) => panic!("no completion: {e}"),
            }
        }
    }

    /// A reader made for another dialog never takes an earlier reader's
    /// completion, though both started their first read.
    #[test]
    fn a_completion_is_only_its_own_readers() {
        let (tx, events) = mpsc::channel();
        let wake = crate::app::shell::host::noop_wake();
        let photo = || ToRead {
            path: PathBuf::from("a.ARW"),
            standalone: false,
            descriptive: false,
            lenses: crate::photo::LensProfiles::none(),
        };
        let mut first = NameRead::default();
        first.set_reader(Arc::new(|_: &ToRead| Ok(FileFields::default())));
        first.start(vec![photo()], tx.clone(), wake.clone());
        let (request, read) = completion(&events);
        first.cancel();
        let mut second = NameRead::default();
        second.set_reader(Arc::new(|_: &ToRead| Ok(FileFields::default())));
        second.start(vec![photo()], tx, wake);
        assert_eq!(second.finished(request, read), None);
        assert!(matches!(second.status(), Status::Reading { .. }));
        let (request, read) = completion(&events);
        assert!(second.finished(request, read).is_some());
        assert_eq!(second.status(), Status::Ready);
    }
}
