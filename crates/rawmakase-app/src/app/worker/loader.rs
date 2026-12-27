use super::latest::Mailbox;
use super::{Event, Latest, LoadJob, LoadedHeader, Prefetch, TaskKind, send};
use crate::app::shell::host::Wake;
use crate::{
    camera_data::{CameraImage, Decode},
    decode::{DecodePolicy, FullSize},
    decode_cache::DecodeCache,
    export_settings::ExportOptions,
    photo::Opened,
    raw::{smaller_thumbnail_within, thumbnail_within_upright},
};
use rawmakase_cancel::Cancel;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering, mpsc::Sender},
    time::Instant,
};
/// The slow second stage of opening a photo, run on its own worker so the
/// next photo's quick stage never waits behind it.
struct FullJob {
    id: u64,
    path: std::path::PathBuf,
    /// The file as read before its first decode, carried with every image of it.
    file: Option<crate::storage::Identity>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    started: Instant,
    full: FullSize,
}
/// Errs when the file at `path` is no longer `file`, the version read before it
/// was opened: what was read or decoded since may be of another file. Without
/// one there is nothing to check (and nothing is decode-cached).
fn unchanged(path: &Path, file: Option<&crate::storage::Identity>) -> anyhow::Result<()> {
    if let Some(file) = file {
        anyhow::ensure!(
            crate::storage::Identity::read(path).ok().as_ref() == Some(file),
            "The file changed while it was opening; open it again"
        );
    }
    Ok(())
}
/// Runs `load`, turning a panic into an error, so the photo does not stay loading.
fn caught(load: impl FnOnce() -> anyhow::Result<()>) -> anyhow::Result<()> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(load)).unwrap_or_else(|panic| {
        Err(anyhow::anyhow!(
            "Loading failed: {}",
            super::panic_message(&*panic)
        ))
    })
}
/// A JPEG, PNG or TIFF neighbour opened ahead of time. Rendered files are never
/// decode-cached (opening one is its whole decode), so the one prefetched is held
/// here until the next load takes it, whichever photo that load is for.
#[derive(Clone, Default)]
pub(super) struct Ahead(Arc<Mutex<Option<Held>>>);
struct Held {
    path: PathBuf,
    /// The file as it was opened (size, time and content); a file replaced since
    /// opens afresh.
    identity: crate::storage::Identity,
    image: CameraImage,
}
impl Ahead {
    fn held(&self) -> std::sync::MutexGuard<'_, Option<Held>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Opens `path` and holds it, dropping what was held first. A cancelled
    /// prefetch keeps nothing: the photo it was for has been moved past or opened.
    fn prefetch(&self, path: &Path, lenses: &crate::photo::LensProfiles, cancel: Cancel<'_>) {
        *self.held() = None;
        let Ok(identity) = crate::storage::Identity::read(path) else {
            return;
        };
        let Ok(Opened::Rendered(image)) = crate::photo::open_source(path, lenses, cancel) else {
            return;
        };
        if !cancel.is_cancelled() {
            *self.held() = Some(Held {
                path: path.into(),
                identity,
                image,
            });
        }
    }
    /// What was prefetched, if it is `path` as `file` (read by the load) names
    /// it and as the file is now. Empties the slot either way, so a prefetch is
    /// never held past the next load.
    fn take(&self, path: &Path, file: Option<&crate::storage::Identity>) -> Option<CameraImage> {
        let held = self.held().take()?;
        (held.path == path
            && file == Some(&held.identity)
            && crate::storage::Identity::read(path).ok() == Some(held.identity))
        .then_some(held.image)
    }
}

/// Gives back the large blocks macOS's allocator keeps of what the loader's
/// stages freed ([`crate::platform::memory::release_freed`]), where the next
/// stage is about to allocate planes of other sizes: a kept block is handed out
/// again only for a request near its own size, so those planes would come on
/// top of it (measurements in `docs/records/preview-performance-measurements.md`).
///
/// It does nothing elsewhere. On Linux, glibc reuses an arena's free space, and
/// its `malloc_trim` takes 1 to 100 ms, which would hold up the image this
/// loader is about to send.
fn release_kept_blocks() {
    #[cfg(target_os = "macos")]
    crate::platform::memory::release_freed();
}

/// Develops a neighbour on two threads, leaving the other cores to rendering the
/// photo on screen: a RAW into the decode cache, a JPEG, PNG or TIFF into `ahead`.
fn prefetcher(
    cache: DecodeCache,
    lenses: crate::photo::LensProfiles,
    ahead: Ahead,
) -> Latest<Prefetch> {
    Latest::new(move |job: Prefetch| {
        static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
        let Some(pool) = POOL.get_or_init(|| crate::raw::background_pool(2, "prefetch").ok())
        else {
            return;
        };
        if job.cancel.load(Ordering::Relaxed) {
            return;
        }
        if !crate::photo::source(&job.path).is_raw() {
            // What the open photo's first render freed goes before the neighbour
            // is opened, as before a RAW's decode below.
            release_kept_blocks();
            pool.install(|| ahead.prefetch(&job.path, &lenses, Cancel::new(&job.cancel)));
            return;
        }
        let full = FullSize::with_cache(&job.path, job.demosaic, cache.clone());
        if full.is_cached() {
            return;
        }
        // The open photo's first full-size render has just ended (the app starts
        // the prefetch after it), and the allocator still holds the planes its
        // noise reduction freed: they go before this decode allocates its own.
        release_kept_blocks();
        let open = || crate::photo::open(&job.path, &lenses);
        let _ = pool.install(|| full.get(open, DecodePolicy::Prefetch, Cancel::new(&job.cancel)));
    })
}
/// Runs as a photo's full-size stage starts and once it has opened the file;
/// tests stand in a file replaced there. Nothing in the app sets one.
#[derive(Clone, Default)]
struct Between(Option<Hook>);
type Hook = Arc<dyn Fn(&Path, FullStage) + Send + Sync>;
/// Where in the full-size stage [`Between`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullStage {
    Start,
    Opened,
}
impl Between {
    fn run(&self, path: &Path, stage: FullStage) {
        if let Some(hook) = &self.0 {
            hook(path, stage);
        }
    }
}
fn full_loader(
    tx: Sender<Event>,
    wake: Wake,
    lenses: crate::photo::LensProfiles,
    between: Between,
) -> Latest<FullJob> {
    Latest::new(move |job: FullJob| {
        let result = caught(|| -> anyhow::Result<()> {
            if job.cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            between.run(&job.path, FullStage::Start);
            {
                // Checked before and after: the decoder keeps what it read, so a file
                // put back between the two would pass the second check alone.
                unchanged(&job.path, job.file.as_ref())?;
                let raw = crate::photo::open(&job.path, &lenses)?;
                between.run(&job.path, FullStage::Opened);
                let image = Arc::new(job.full.decode(
                    raw,
                    DecodePolicy::Show,
                    Cancel::new(&job.cancel),
                )?);
                if job.cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                // Opened again: shown and stored only if it is still the version the
                // first stage read.
                unchanged(&job.path, job.file.as_ref())?;
                // The half-size stage and this decode are done with their planes,
                // which the allocator still holds: they go before the first
                // full-size render allocates its own.
                release_kept_blocks();
                send(
                    &tx,
                    &wake,
                    Event::Ready {
                        id: job.id,
                        full: image.clone(),
                        file: job.file.clone(),
                        status: format!("Developed in {:.2}s", job.started.elapsed().as_secs_f32()),
                    },
                );
                job.full.store(&image, Cancel::new(&job.cancel));
            }
            Ok(())
        });
        if let Err(e) = result
            && !job.cancel.load(Ordering::Relaxed)
        {
            let event = match crate::app::library::refusal::Refusal::opening(&job.path, &e) {
                Some(refusal) => Event::LoadRefused {
                    id: job.id,
                    refusal,
                },
                None => Event::Failed {
                    id: job.id,
                    task: TaskKind::Load,
                    error: format!("{e:#}"),
                },
            };
            send(&tx, &wake, event);
        }
    })
}
/// Opens photos for Develop: the quick first stage and the full-size decode, each
/// on a worker of its own, and on a third the neighbour's prefetch, which the
/// app starts ([`Loader::prefetch`]).
pub struct Loader {
    open: Latest<LoadJob>,
    full: Latest<FullJob>,
    prefetch: Latest<Prefetch>,
}
impl Loader {
    /// A loader opening photos with `lenses`, keeping full-size decodes in
    /// `cache`.
    pub fn new(
        tx: Sender<Event>,
        wake: Wake,
        cache: DecodeCache,
        libraries: crate::libraries::Libraries,
    ) -> Self {
        let (ahead, between) = (Ahead::default(), Between::default());
        Self::with_parts(tx, wake, cache, libraries, ahead, between)
    }
    /// A loader whose full-size decodes are kept in `cache`, whose prefetched
    /// rendered files in `ahead`, running `between` before each full-size stage.
    fn with_parts(
        tx: Sender<Event>,
        wake: Wake,
        cache: DecodeCache,
        libraries: crate::libraries::Libraries,
        ahead: Ahead,
        between: Between,
    ) -> Self {
        let lenses = libraries.lenses.clone();
        let prefetch = prefetcher(cache.clone(), lenses.clone(), ahead.clone());
        let full = full_loader(tx.clone(), wake.clone(), lenses, between);
        let open = opener(tx, wake, cache, libraries, ahead, full.mailbox());
        Self {
            open,
            full,
            prefetch,
        }
    }
    pub fn submit(&self, job: LoadJob) {
        self.open.submit(job);
    }
    /// Develops a neighbour ahead of time, in place of any prefetch not started
    /// yet. The app asks once the open photo's first full-size render is done
    /// ([`super::NeighbourPrefetch`]): started as the photo's full-size image
    /// arrived, as it used to be, the neighbour's decode ran beside that
    /// render's noise reduction, the two largest bursts of an open at once.
    pub fn prefetch(&self, job: Prefetch) {
        self.prefetch.submit(job);
    }
    /// Stops all three workers once their current jobs are done.
    pub fn stop(&mut self) -> [crate::app::task::Stopping; 3] {
        [self.open.stop(), self.full.stop(), self.prefetch.stop()]
    }
}
/// The long edge of the camera's embedded preview as Develop's placeholder
/// shows it: some cameras embed a full-size JPEG (60 MP on a Sony A7CR), and a
/// screen-sized copy is all the placeholder needs.
const PLACEHOLDER_EDGE: u32 = 2560;
/// The least a smaller preview shown before the placeholder's must reach on
/// its long side (Canon's 1620 × 1080, Sony's 1616 × 1080), so that it is
/// stretched at most twice where the placeholder is not.
const FIRST_PLACEHOLDER_EDGE: u32 = PLACEHOLDER_EDGE / 2;
fn opener(
    tx: Sender<Event>,
    wake: Wake,
    cache: DecodeCache,
    libraries: crate::libraries::Libraries,
    ahead: Ahead,
    full: Mailbox<FullJob>,
) -> Latest<LoadJob> {
    Latest::new(move |job: LoadJob| {
        if job.cancel.load(Ordering::Relaxed) {
            return;
        }
        if let Some(source) = job.from.editable_preview().cloned() {
            if !crate::edits::Original::is_absent(&job.path) {
                if !job.cancel.load(Ordering::Relaxed) {
                    send(
                        &tx,
                        &wake,
                        Event::LoadRefused {
                            id: job.id,
                            refusal: crate::app::library::refusal::Refusal::Copy(
                                crate::app::library::refusal::Unusable::NotAbsent,
                            ),
                        },
                    );
                }
                return;
            }
            if !source.file.is_file() {
                if !job.cancel.load(Ordering::Relaxed) {
                    send(
                        &tx,
                        &wake,
                        Event::LoadRefused {
                            id: job.id,
                            refusal: crate::app::library::refusal::Refusal::Copy(
                                crate::app::library::refusal::Unusable::OutOfDate,
                            ),
                        },
                    );
                }
                return;
            }
            // Final as it is: no embedded preview or full-size stage follows it.
            let result =
                caught(|| open_editable_preview(&job, &source, &libraries.profiles, &tx, &wake));
            if let Err(e) = result
                && !job.cancel.load(Ordering::Relaxed)
            {
                send(
                    &tx,
                    &wake,
                    Event::Failed {
                        id: job.id,
                        task: TaskKind::Load,
                        error: format!("{e:#}"),
                    },
                );
            }
            return;
        }
        let result = caught(|| -> anyhow::Result<()> {
            let path = job.path.clone();
            let started = Instant::now();
            // Read before anything is decoded: every image sent below is of this file or,
            // if it is replaced meanwhile, of one that no longer matches (AI Denoise then
            // refuses rather than mixing the two).
            let file = crate::storage::Identity::read(&path).ok();
            if file.is_none() {
                use crate::app::library::refusal::{Refusal, Unusable};
                match &job.fallback.0 {
                    super::LoadFallbackKind::EditablePreview(source) => {
                        if !crate::edits::Original::is_absent(&path) {
                            if !job.cancel.load(Ordering::Relaxed) {
                                send(
                                    &tx,
                                    &wake,
                                    Event::LoadRefused {
                                        id: job.id,
                                        refusal: Refusal::Copy(Unusable::NotAbsent),
                                    },
                                );
                            }
                            return Ok(());
                        }
                        if !source.file.is_file() {
                            if !job.cancel.load(Ordering::Relaxed) {
                                send(
                                    &tx,
                                    &wake,
                                    Event::LoadRefused {
                                        id: job.id,
                                        refusal: Refusal::Copy(Unusable::OutOfDate),
                                    },
                                );
                            }
                            return Ok(());
                        }
                        open_editable_preview(&job, source, &libraries.profiles, &tx, &wake)?;
                        return Ok(());
                    }
                    super::LoadFallbackKind::UnusableCopy(unusable) => {
                        let refusal = if crate::edits::Original::is_absent(&path) {
                            Refusal::Copy(unusable.clone())
                        } else {
                            Refusal::Copy(Unusable::NotAbsent)
                        };
                        if !job.cancel.load(Ordering::Relaxed) {
                            send(
                                &tx,
                                &wake,
                                Event::LoadRefused {
                                    id: job.id,
                                    refusal,
                                },
                            );
                        }
                        return Ok(());
                    }
                    super::LoadFallbackKind::OfflineRefusal => {
                        if crate::edits::Original::is_absent(&path) {
                            if !job.cancel.load(Ordering::Relaxed) {
                                send(
                                    &tx,
                                    &wake,
                                    Event::LoadRefused {
                                        id: job.id,
                                        refusal: Refusal::Offline,
                                    },
                                );
                            }
                            return Ok(());
                        }
                    }
                    super::LoadFallbackKind::None => {}
                }
            }
            let prefetched = ahead.take(&path, file.as_ref());
            let was_ahead = prefetched.is_some();
            if job.cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let full_size = FullSize::of_version(file.as_ref(), job.demosaic, cache.clone());
            // Check the decode cache before reading the RAW file: on a cache hit
            // the entry carries the file's immutable metadata beside the pixels,
            // avoiding the whole-file RAW read and its allocation.
            let cache_started = Instant::now();
            let cached_image = if prefetched.is_none() && crate::photo::opens_as_raw(&path) {
                full_size.load_cached(&libraries.lenses)
            } else {
                None
            };
            if job.cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            // On a network volume the camera's preview is read alone and shown
            // first, rather than once the whole file has arrived.
            let embedded = |(image, source)| Event::Embedded {
                id: job.id,
                image: match job.preview_orientation {
                    Some(target) => {
                        crate::app::library::zoom::Turn::between(source, target).apply(image)
                    }
                    None => image,
                },
            };
            let (mut smaller_sent, mut embedded_sent) = (false, false);
            if prefetched.is_none()
                && cached_image.is_none()
                && crate::storage::is_raw(&path)
                && crate::environment::preview_reads::previews_only(&path)
                && let Ok(mut previews) = crate::raw::PlaceholderPreviews::open(&path)
            {
                // A smaller preview first, as for a file read whole below.
                if let Some(Ok(im)) =
                    previews.smaller_within(FIRST_PLACEHOLDER_EDGE, PLACEHOLDER_EDGE)
                    // As every image sent: of this file, not one replaced meanwhile.
                    && unchanged(&path, file.as_ref()).is_ok()
                {
                    send(&tx, &wake, embedded(im));
                    smaller_sent = true;
                }
                if !job.cancel.load(Ordering::Relaxed)
                    && let Ok(im) = previews.largest_within(PLACEHOLDER_EDGE)
                    && unchanged(&path, file.as_ref()).is_ok()
                {
                    send(&tx, &wake, embedded(im));
                    embedded_sent = true;
                }
            }
            if job.cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            enum Source {
                Cached(CameraImage),
                Opened(Opened),
            }
            let source = match (prefetched, cached_image) {
                (Some(image), _) => Source::Opened(Opened::Rendered(image)),
                (None, Some(image)) => Source::Cached(image),
                (None, None) => Source::Opened(crate::photo::open_source(
                    &path,
                    &libraries.lenses,
                    Cancel::new(&job.cancel),
                )?),
            };
            unchanged(&path, file.as_ref())?;
            let metadata = match &source {
                Source::Cached(image) => image.metadata.clone(),
                Source::Opened(opened) => opened.metadata().clone(),
            };
            let crate::camera_profiles::Listed {
                profiles,
                errors,
                groups,
            } = libraries.profiles.listed(&metadata);
            // A photo without color data starts from its fitted camera look, fitted
            // (or read from the fit cache) before its defaults are installed.
            let profiles = crate::camera_look::with_default(
                &path,
                &libraries.lenses,
                &libraries.fits,
                &metadata,
                profiles,
                Cancel::new(&job.cancel),
            );
            // The raw defaults; the catalog's edit replaces them once the header
            // is installed.
            let recipe = crate::edits::Start::Defaults(job.defaults.clone(), None)
                .resolve(&metadata, &profiles)?
                .recipe;
            send(
                &tx,
                &wake,
                Event::Header(Box::new(LoadedHeader {
                    id: job.id,
                    path: path.clone(),
                    from: super::OpenedFrom::Original,
                    file: file.clone(),
                    metadata,
                    recipe,
                    export: ExportOptions::default(),
                    status: "Original".into(),
                })),
            );
            send(
                &tx,
                &wake,
                Event::Profiles {
                    id: job.id,
                    profiles,
                    errors,
                    groups,
                    imported: false,
                },
            );
            let mut raw = match source {
                Source::Cached(image) => {
                    if job.cancel.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    send(
                        &tx,
                        &wake,
                        Event::Ready {
                            id: job.id,
                            full: Arc::new(image),
                            file,
                            status: format!(
                                "Opened from cache in {:.2}s",
                                cache_started.elapsed().as_secs_f32()
                            ),
                        },
                    );
                    return Ok(());
                }
                Source::Opened(Opened::Raw(raw)) => raw,
                // A JPEG, PNG or TIFF opens at full size at once: no embedded
                // preview, half-size stage or decode cache to go through.
                Source::Opened(Opened::Rendered(image)) => {
                    if job.cancel.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    send(
                        &tx,
                        &wake,
                        Event::Ready {
                            id: job.id,
                            full: Arc::new(image),
                            file,
                            status: if was_ahead {
                                "Opened ahead of time".into()
                            } else {
                                format!("Opened in {:.2}s", started.elapsed().as_secs_f32())
                            },
                        },
                    );
                    return Ok(());
                }
            };
            // A smaller preview first where the largest takes a while to decode
            // and shrink: an EOS R5's 1620 × 1080 one is ready in a few
            // milliseconds, its 8192 × 5464 JPEG some 200 later.
            if !smaller_sent
                && !embedded_sent
                && let Some(Ok(im)) =
                    smaller_thumbnail_within(&mut raw, FIRST_PLACEHOLDER_EDGE, PLACEHOLDER_EDGE)
            {
                send(&tx, &wake, embedded(im));
            }
            if !embedded_sent
                && !job.cancel.load(Ordering::Relaxed)
                && let Ok(im) = thumbnail_within_upright(&mut raw, PLACEHOLDER_EDGE)
            {
                send(&tx, &wake, embedded(im));
            }
            if job.cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let t = Instant::now();
            if let Some(image) = full_size.cached(&raw.metadata) {
                // Closed before the photo is ready: Windows refuses to rename or
                // replace a file that is still open.
                drop(raw);
                send(
                    &tx,
                    &wake,
                    Event::Ready {
                        id: job.id,
                        full: Arc::new(image),
                        file,
                        status: format!("Opened from cache in {:.2}s", t.elapsed().as_secs_f32()),
                    },
                );
                return Ok(());
            }
            // Lightroom-style two stages: a half-size decode (about 0.2 s) makes
            // the photo editable at once; the full-resolution decode, which can
            // take seconds, then replaces it for 100% views and export.
            let quick = Arc::new(raw.develop(Decode::Half, Cancel::new(&job.cancel))?);
            unchanged(&path, file.as_ref())?;
            send(
                &tx,
                &wake,
                Event::Ready {
                    id: job.id,
                    full: quick,
                    file: file.clone(),
                    status: "Loading full resolution…".into(),
                },
            );
            full.submit(FullJob {
                id: job.id,
                path,
                file,
                cancel: job.cancel.clone(),
                started: t,
                full: full_size,
            });
            Ok(())
        });
        if let Err(e) = result
            && !job.cancel.load(Ordering::Relaxed)
        {
            let event = match crate::app::library::refusal::Refusal::opening(&job.path, &e) {
                Some(refusal) => Event::LoadRefused {
                    id: job.id,
                    refusal,
                },
                None => Event::Failed {
                    id: job.id,
                    task: TaskKind::Load,
                    error: format!("{e:#}"),
                },
            };
            send(&tx, &wake, event);
        }
    })
}

/// Opens `job`'s photo from its editable preview `source`, through `job.copies`:
/// the reduced image with the original's facts, and the default Camera Look the
/// copy keeps. Every image, and the edit, are the photo's as `source.original`
/// names it: the catalog's row says which original the copy is of, and the
/// copy's file is named after that original's identity
/// ([`editable_preview_file_name`](crate::catalog::editable_preview_file_name)),
/// so whatever file is at `source.file` is a copy of it. A copy discarded or
/// rebuilt for another file since the Library chose it is no longer there, and
/// fails to open.
fn open_editable_preview(
    job: &LoadJob,
    source: &super::EditablePreviewSource,
    installed: &crate::camera_profiles::ProfileLibrary,
    tx: &Sender<Event>,
    wake: &Wake,
) -> anyhow::Result<()> {
    let started = Instant::now();
    // The copy's own file, read before it is opened, as for an original: what
    // the image is of, under which Develop's thumbnail of it is kept.
    let copy_file = crate::storage::Identity::read(&source.file).ok();
    let opened = job
        .copies
        .open(&source.file, Cancel::new(&job.cancel))
        .map_err(|e| {
            anyhow::anyhow!(
                "Its editable preview can't be read ({e:#}); build it again while the original is online"
            )
        })?;
    if job.cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let metadata = opened.image.metadata.clone();
    let crate::camera_profiles::Listed {
        mut profiles,
        errors,
        groups,
    } = installed.listed(&metadata);
    profiles.extend(opened.default_look.map(Arc::new));
    let recipe = crate::edits::Start::Defaults(job.defaults.clone(), None)
        .resolve(&metadata, &profiles)?
        .recipe;
    send(
        tx,
        wake,
        Event::Header(Box::new(LoadedHeader {
            id: job.id,
            path: job.path.clone(),
            from: super::OpenedFrom::EditablePreview(source.clone()),
            file: Some(source.original.clone()),
            metadata,
            recipe,
            export: ExportOptions::default(),
            status: super::OpenedFrom::EDITABLE_PREVIEW.into(),
        })),
    );
    send(
        tx,
        wake,
        Event::Profiles {
            id: job.id,
            profiles,
            errors,
            groups,
            imported: false,
        },
    );
    if job.cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    send(
        tx,
        wake,
        Event::Ready {
            id: job.id,
            full: Arc::new(opened.image),
            file: copy_file,
            status: format!(
                "Opened its editable preview in {:.2}s",
                started.elapsed().as_secs_f32()
            ),
        },
    );
    Ok(())
}

/// A minimal ICC profile that says its pixels are CMYK.
#[cfg(any(test, feature = "test-support"))]
pub fn cmyk_profile() -> Vec<u8> {
    let mut icc = vec![0u8; 132];
    icc[0..4].copy_from_slice(&132u32.to_be_bytes());
    icc[8..12].copy_from_slice(&0x0240_0000u32.to_be_bytes());
    icc[12..16].copy_from_slice(b"prtr");
    icc[16..20].copy_from_slice(b"CMYK");
    icc[20..24].copy_from_slice(b"Lab ");
    icc[36..40].copy_from_slice(b"acsp");
    // D50, the PCS illuminant.
    for (i, v) in [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D]
        .iter()
        .enumerate()
    {
        icc[68 + 4 * i..72 + 4 * i].copy_from_slice(&v.to_be_bytes());
    }
    icc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_cache::DecodeCache;
    use std::{sync::mpsc, time::Duration};

    /// Loads `path` on a loader whose decode cache is `cache`, returning every
    /// event it sent once its workers have stopped.
    fn load(path: &std::path::Path, cache: &std::path::Path) -> Vec<Event> {
        load_with(path, cache, Ahead::default())
    }
    /// As [`load`], with `ahead` holding what was prefetched.
    fn load_with(path: &std::path::Path, cache: &std::path::Path, ahead: Ahead) -> Vec<Event> {
        load_between(path, cache, ahead, Between::default())
    }
    /// As [`load_with`], running `between` before the full-size stage.
    fn load_between(
        path: &std::path::Path,
        cache: &std::path::Path,
        ahead: Ahead,
        between: Between,
    ) -> Vec<Event> {
        let (tx, rx) = mpsc::channel();
        let mut loader = Loader::with_parts(
            tx,
            crate::app::shell::host::noop_wake(),
            DecodeCache::new(cache.into(), u64::MAX, "test"),
            crate::libraries::Libraries {
                profiles: crate::camera_profiles::ProfileLibrary::none(),
                ..Default::default()
            },
            ahead,
            between,
        );
        loader.submit(LoadJob {
            id: 7,
            preview_orientation: None,
            path: path.into(),
            from: Default::default(),
            fallback: Default::default(),
            copies: crate::app::worker::editable_preview::decoder(Default::default()),
            cancel: Default::default(),
            defaults: Arc::new(crate::raw_defaults::DevelopDefaults::with_presets(
                Default::default(),
                |_| None,
            )),
            demosaic: Default::default(),
        });
        let mut events = Vec::new();
        while let Ok(event) = rx.recv_timeout(Duration::from_secs(30)) {
            let done = matches!(&event, Event::Ready { full, .. } if !full.fast)
                || matches!(event, Event::Failed { .. } | Event::LoadRefused { .. });
            events.push(event);
            if done {
                break;
            }
        }
        let waited = crate::app::task::wait_for(loader.stop().into(), Duration::from_secs(30));
        assert_eq!(waited.detached, 0);
        events.extend(rx.try_iter());
        events
    }

    fn name(event: &Event) -> &'static str {
        match event {
            Event::Header(_) => "Header",
            Event::Profiles { .. } => "Profiles",
            Event::Embedded { .. } => "Embedded",
            Event::Ready { .. } => "Ready",
            Event::Failed { .. } => "Failed",
            Event::LoadRefused { .. } => "LoadRefused",
            _ => "other",
        }
    }

    #[test]
    fn a_jpeg_loads_straight_to_full_size() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.jpg");
        image::RgbImage::from_fn(40, 30, |x, y| {
            image::Rgb([(x * 6) as u8, (y * 8) as u8, 90])
        })
        .save(&path)?;
        let cache = dir.path().join("decoded");

        let events = load(&path, &cache);

        assert_eq!(
            events.iter().map(name).collect::<Vec<_>>(),
            ["Header", "Profiles", "Ready"]
        );
        let Event::Header(header) = &events[0] else {
            unreachable!()
        };
        assert!(header.metadata.is_rendered());
        assert!(
            header
                .recipe
                .profile
                .as_ref()
                .is_some_and(|p| p.is_embedded())
        );
        let Event::Profiles { profiles, .. } = &events[1] else {
            unreachable!()
        };
        assert_eq!(profiles.len(), 1);
        assert!(profiles[0].is_embedded());
        let Event::Ready { full, .. } = &events[2] else {
            unreachable!()
        };
        assert!(!full.fast);
        assert_eq!((full.width, full.height), (40, 30));
        let cached = std::fs::read_dir(&cache).map_or(0, |entries| entries.count());
        assert_eq!(cached, 0, "a rendered file is never decode-cached");
        Ok(())
    }

    /// The previews a test RAW's placeholder is made from: red on the left and
    /// blue on the right.
    fn halves(width: u32, height: u32) -> image::RgbImage {
        image::RgbImage::from_fn(width, height, |x, _| {
            image::Rgb(if x < width / 2 {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            })
        })
    }

    /// The embedded previews a load sent, in order.
    fn placeholders(events: &[Event]) -> Vec<&image::RgbImage> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Embedded { image, .. } => Some(image),
                _ => None,
            })
            .collect()
    }

    /// Whether `im` is upright for a RAW turned a quarter clockwise: its
    /// previews' left half on top.
    fn red_on_top(im: &image::RgbImage) -> bool {
        let near = |p: &image::Rgb<u8>, want: [u8; 3]| {
            p.0.iter().zip(want).all(|(&a, b)| a.abs_diff(b) <= 24)
        };
        let (w, h) = im.dimensions();
        near(im.get_pixel(w / 2, h / 8), [255, 0, 0])
            && near(im.get_pixel(w / 2, h - h / 8), [0, 0, 255])
    }

    /// Where a RAW's largest preview takes a while to decode, Develop's
    /// placeholder shows a smaller one first, then the largest within its
    /// edge, both upright: an EOS R5's 8192 × 5464 JPEG took some 200 ms to
    /// show, its 1620 × 1080 preview a few. Here a 1350 × 900 preview and a
    /// 2700 × 1800 one, of a RAW turned a quarter clockwise.
    #[test]
    fn a_smaller_preview_shows_before_the_largest() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = crate::environment::preview_reads::fixture::with_previews(
            dir.path(),
            &[halves(1350, 900), halves(2700, 1800)],
            Some(6),
        );

        let events = load(&path, &dir.path().join("decoded"));

        let shown = placeholders(&events);
        let sizes: Vec<_> = shown.iter().map(|im| im.dimensions()).collect();
        assert_eq!(sizes, [(900, 1350), (1707, 2560)]);
        assert!(shown.iter().all(|im| red_on_top(im)));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Ready { full, .. } if !full.fast)),
            "{:?}",
            events.iter().map(name).collect::<Vec<_>>()
        );
        Ok(())
    }

    /// A RAW whose largest preview is the only one that reaches half the
    /// placeholder's edge shows it once: a 640 × 427 thumbnail isn't shown
    /// before it, nor the largest twice.
    #[test]
    fn a_raw_s_only_large_preview_shows_once() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = crate::environment::preview_reads::fixture::with_previews(
            dir.path(),
            &[halves(640, 427), halves(1600, 1066)],
            Some(6),
        );

        let events = load(&path, &dir.path().join("decoded"));

        let shown = placeholders(&events);
        let sizes: Vec<_> = shown.iter().map(|im| im.dimensions()).collect();
        assert_eq!(sizes, [(1066, 1600)]);
        assert!(red_on_top(shown[0]));
        Ok(())
    }

    /// On a network volume the placeholder's previews are read in pieces, and
    /// are the ones the whole file gives.
    #[test]
    fn the_placeholder_s_previews_read_in_pieces_are_the_whole_file_s() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = crate::environment::preview_reads::fixture::with_previews(
            dir.path(),
            &[halves(1350, 900), halves(2700, 1800)],
            Some(6),
        );
        let mut raw = crate::raw::Raw::open_file(&path)?;

        let mut previews = crate::raw::PlaceholderPreviews::open(&path)?;
        let smaller = previews
            .smaller_within(1280, 2560)
            .expect("a smaller preview")?;
        let largest = previews.largest_within(2560)?;

        let whole = crate::raw::smaller_thumbnail_within(&mut raw, 1280, 2560)
            .expect("a smaller preview")?;
        assert_eq!(smaller, whole);
        assert_eq!(largest, thumbnail_within_upright(&mut raw, 2560)?);
        assert_eq!(smaller.0.dimensions(), (900, 1350));
        assert_eq!(smaller.1, 6);
        // None where the largest is the only one that reaches the edge.
        assert!(
            crate::raw::PlaceholderPreviews::open(&path)?
                .smaller_within(2000, 2560)
                .is_none()
        );
        assert!(crate::raw::smaller_thumbnail_within(&mut raw, 2000, 2560).is_none());
        Ok(())
    }

    /// A HEIC opens as a JPEG does: at full size at once, with its own
    /// profile, and never decode-cached; where this system decodes HEIC
    /// (macOS, and Linux with libheif).
    #[cfg(not(windows))]
    #[test]
    fn a_heic_loads_straight_to_full_size() -> anyhow::Result<()> {
        if let Err(why) = crate::raster::heif_decoder() {
            // CI's Arch job requires one (see raster's tests).
            assert!(
                std::env::var_os("RAWMAKASE_REQUIRE_HEIF").is_none(),
                "{why}"
            );
            eprintln!("HEIC pixels not tested: {why}");
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("IMG_0001.HEIC");
        std::fs::copy(
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("tests/data/formats/grid.heic"),
            &path,
        )?;
        let cache = dir.path().join("decoded");

        let events = load(&path, &cache);

        assert_eq!(
            events.iter().map(name).collect::<Vec<_>>(),
            ["Header", "Profiles", "Ready"]
        );
        let Event::Header(header) = &events[0] else {
            unreachable!()
        };
        assert!(header.metadata.is_rendered());
        let Event::Ready { full, .. } = &events[2] else {
            unreachable!()
        };
        assert_eq!((full.width, full.height), (120, 100));
        let cached = std::fs::read_dir(&cache).map_or(0, |entries| entries.count());
        assert_eq!(cached, 0, "a rendered file is never decode-cached");
        Ok(())
    }

    fn ready(events: &[Event]) -> (&CameraImage, &str) {
        match events.last() {
            Some(Event::Ready { full, status, .. }) => (full, status),
            _ => panic!("{:?}", events.iter().map(name).collect::<Vec<_>>()),
        }
    }

    /// A RAW replaced between its half-size and full-size stages: the full-size
    /// decode, of the file now there, is neither shown nor stored as the photo
    /// opened, and the load says why.
    #[test]
    fn a_raw_replaced_before_its_full_size_stage_is_not_shown_or_cached() -> anyhow::Result<()> {
        let charts =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("tests/corpus/charts");
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.dng");
        std::fs::copy(charts.join("synthetic-a.dng"), &path)?;
        let opened = crate::storage::Identity::read(&path)?;
        let cache = dir.path().join("decoded");
        let replacement = charts.join("canon-eos-r7-d65.dng");
        let between = Between(Some(Arc::new(move |path: &Path, stage| {
            if stage == FullStage::Start {
                std::fs::copy(&replacement, path).unwrap();
            }
        })));

        let events = load_between(&path, &cache, Ahead::default(), between);

        let Event::Header(header) = &events[0] else {
            panic!("{:?}", events.iter().map(name).collect::<Vec<_>>())
        };
        assert_eq!(header.file.as_ref(), Some(&opened));
        let model = header.metadata.model.clone();
        for event in &events {
            if let Event::Ready { full, file, .. } = event {
                assert!(
                    full.fast,
                    "the full-size image of the file now there was shown"
                );
                assert_eq!(full.metadata.model, model);
                assert_eq!(file.as_ref(), Some(&opened));
            }
        }
        match events.last() {
            Some(Event::Failed {
                task: TaskKind::Load,
                error,
                ..
            }) => assert!(error.contains("changed"), "{error}"),
            _ => panic!("{:?}", events.iter().map(name).collect::<Vec<_>>()),
        }
        let cached = std::fs::read_dir(&cache).map_or(0, |entries| entries.count());
        assert_eq!(cached, 0, "nothing stored for the photo opened");
        Ok(())
    }

    /// Replaced before its full-size stage and put back once that stage has read
    /// the replacement: the file then matches again, but what was read is not it.
    #[test]
    fn a_raw_put_back_while_its_full_size_stage_reads_is_not_shown() -> anyhow::Result<()> {
        let charts =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("tests/corpus/charts");
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.dng");
        let original = charts.join("synthetic-a.dng");
        std::fs::copy(&original, &path)?;
        let modified = std::fs::metadata(&path)?.modified()?;
        let cache = dir.path().join("decoded");
        let replacement = charts.join("canon-eos-r7-d65.dng");
        let between = Between(Some(Arc::new(move |path: &Path, stage| {
            match stage {
                FullStage::Start => std::fs::copy(&replacement, path),
                FullStage::Opened => std::fs::copy(&original, path),
            }
            .unwrap();
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        })));

        let events = load_between(&path, &cache, Ahead::default(), between);

        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Ready { full, .. } if !full.fast)),
            "{:?}",
            events.iter().map(name).collect::<Vec<_>>()
        );
        assert!(matches!(
            events.last(),
            Some(Event::Failed {
                task: TaskKind::Load,
                ..
            })
        ));
        let cached = std::fs::read_dir(&cache).map_or(0, |entries| entries.count());
        assert_eq!(cached, 0, "nothing stored for the photo opened");
        Ok(())
    }

    #[test]
    fn a_prefetched_jpeg_opens_without_decoding_again() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("next.jpg");
        image::RgbImage::from_pixel(40, 30, image::Rgb([120, 90, 60])).save(&path)?;
        let ahead = Ahead::default();
        ahead.prefetch(&path, &crate::photo::LensProfiles::none(), Cancel::NEVER);

        let events = load_with(&path, &dir.path().join("decoded"), ahead.clone());

        let (full, status) = ready(&events);
        assert_eq!((full.width, full.height), (40, 30));
        assert!(status.starts_with("Opened ahead of time"), "{status}");
        // The file it was opened from, as for any other load: what its saves, and
        // its thumbnail in the Library, are kept for.
        let Some(Event::Ready { file, .. }) = events.last() else {
            unreachable!()
        };
        assert_eq!(file.as_ref(), Some(&crate::storage::Identity::read(&path)?));
        assert!(
            ahead
                .take(&path, crate::storage::Identity::read(&path).ok().as_ref())
                .is_none(),
            "taken, not held twice"
        );
        Ok(())
    }

    #[test]
    fn a_rendered_file_replaced_after_its_prefetch_opens_as_it_is_now() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("next.jpg");
        image::RgbImage::from_pixel(40, 30, image::Rgb([120, 90, 60])).save(&path)?;
        let ahead = Ahead::default();
        ahead.prefetch(&path, &crate::photo::LensProfiles::none(), Cancel::NEVER);
        image::RgbImage::from_pixel(20, 10, image::Rgb([20, 30, 40])).save(&path)?;

        let events = load_with(&path, &dir.path().join("decoded"), ahead);

        let (full, status) = ready(&events);
        assert_eq!((full.width, full.height), (20, 10));
        assert!(status.starts_with("Opened in"), "{status}");
        Ok(())
    }

    /// Replaced by a file of the same size, its modification time kept (a restore or
    /// sync can do that): the content tells them apart.
    #[test]
    fn a_rendered_file_replaced_with_its_size_and_time_opens_as_it_is_now() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("next.tif");
        image::RgbImage::from_pixel(40, 30, image::Rgb([200, 0, 0])).save(&path)?;
        let (len, modified) = {
            let m = std::fs::metadata(&path)?;
            (m.len(), m.modified()?)
        };
        let ahead = Ahead::default();
        ahead.prefetch(&path, &crate::photo::LensProfiles::none(), Cancel::NEVER);
        image::RgbImage::from_pixel(40, 30, image::Rgb([0, 0, 200])).save(&path)?;
        std::fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(modified)?;
        let m = std::fs::metadata(&path)?;
        assert_eq!(
            (m.len(), m.modified()?),
            (len, modified),
            "same size and time"
        );

        assert!(
            ahead
                .take(&path, crate::storage::Identity::read(&path).ok().as_ref())
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn a_cancelled_prefetch_keeps_nothing() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("next.jpg");
        image::RgbImage::new(4, 4).save(&path)?;
        let ahead = Ahead::default();

        ahead.prefetch(
            &path,
            &crate::photo::LensProfiles::none(),
            Cancel::new(&std::sync::atomic::AtomicBool::new(true)),
        );

        assert!(
            ahead
                .take(&path, crate::storage::Identity::read(&path).ok().as_ref())
                .is_none()
        );
        Ok(())
    }

    fn chart() -> PathBuf {
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests/corpus/charts/synthetic-d65.dng")
    }
    /// A loader caching in `cache`, and what tells whether the chart is there.
    fn prefetching_loader(cache: &Path) -> (Loader, FullSize) {
        let cache = DecodeCache::new(cache.into(), u64::MAX, "test");
        let (tx, _rx) = mpsc::channel();
        let loader = Loader::new(
            tx,
            crate::app::shell::host::noop_wake(),
            cache.clone(),
            crate::libraries::Libraries {
                profiles: crate::camera_profiles::ProfileLibrary::none(),
                ..Default::default()
            },
        );
        (
            loader,
            FullSize::with_cache(&chart(), Default::default(), cache),
        )
    }

    #[test]
    fn a_prefetched_raw_is_in_the_decode_cache() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut loader, cached) = prefetching_loader(dir.path());

        loader.prefetch(Prefetch {
            path: chart(),
            cancel: Default::default(),
            demosaic: Default::default(),
        });

        let started = Instant::now();
        while !cached.is_cached() && started.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(cached.is_cached());
        let waited = crate::app::task::wait_for(loader.stop().into(), Duration::from_secs(30));
        assert_eq!(waited.detached, 0);
        Ok(())
    }

    /// A photo moved past before its neighbour's prefetch began decodes nothing.
    #[test]
    fn a_raw_prefetch_cancelled_before_it_starts_stores_nothing() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut loader, cached) = prefetching_loader(dir.path());

        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(true));
        loader.prefetch(Prefetch {
            path: chart(),
            cancel: cancelled.clone(),
            demosaic: Default::default(),
        });
        // Until the worker has taken the job and is done with it, which drops
        // the job's hold on its flag: a decode would have stored the chart by then.
        let started = Instant::now();
        while Arc::strong_count(&cancelled) > 1 && started.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(Arc::strong_count(&cancelled), 1);
        assert!(!cached.is_cached());
        let waited = crate::app::task::wait_for(loader.stop().into(), Duration::from_secs(30));
        assert_eq!(waited.detached, 0);
        Ok(())
    }

    #[test]
    fn a_rendered_file_develop_cannot_handle_fails_the_load() -> anyhow::Result<()> {
        use image::ImageEncoder;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("cmyk.png");
        let mut encoder = image::codecs::png::PngEncoder::new(std::fs::File::create(&path)?);
        encoder.set_icc_profile(cmyk_profile())?;
        encoder.write_image(&[10; 4 * 3], 2, 2, image::ExtendedColorType::Rgb8)?;

        let events = load(&path, &dir.path().join("decoded"));

        match &events[..] {
            [Event::LoadRefused { id: 7, refusal }] => {
                assert_eq!(refusal.detail(), "RAWmakase can't edit CMYK images")
            }
            other => panic!("{:?}", other.iter().map(name).collect::<Vec<_>>()),
        }
        Ok(())
    }

    #[test]
    fn load_fallback_resolves_offline_and_unusable_copies_off_thread() -> anyhow::Result<()> {
        use crate::app::library::refusal::{Refusal, Unusable};
        use crate::app::worker::{EditablePreviewSource, LoadFallback, LoadFallbackKind};
        let dir = tempfile::tempdir()?;
        let cache = dir.path().join("decoded");
        let run = |path: PathBuf, fallback: LoadFallbackKind| -> Vec<Event> {
            let (tx, rx) = mpsc::channel();
            let mut loader = Loader::new(
                tx,
                crate::app::shell::host::noop_wake(),
                DecodeCache::new(cache.clone(), u64::MAX, "test"),
                crate::libraries::Libraries {
                    profiles: crate::camera_profiles::ProfileLibrary::none(),
                    ..Default::default()
                },
            );
            loader.submit(LoadJob {
                id: 9,
                preview_orientation: None,
                path,
                from: Default::default(),
                fallback: LoadFallback(fallback),
                copies: crate::app::worker::editable_preview::decoder(Default::default()),
                cancel: Default::default(),
                defaults: Arc::new(crate::raw_defaults::DevelopDefaults::with_presets(
                    Default::default(),
                    |_| None,
                )),
                demosaic: Default::default(),
            });
            let mut events = Vec::new();
            while let Ok(event) = rx.recv_timeout(Duration::from_secs(10)) {
                let done = matches!(event, Event::Failed { .. } | Event::LoadRefused { .. });
                events.push(event);
                if done {
                    break;
                }
            }
            let waited = crate::app::task::wait_for(loader.stop().into(), Duration::from_secs(10));
            assert_eq!(waited.detached, 0);
            events
        };

        // 1. Absent original with no copy -> Offline refusal.
        let missing = dir.path().join("absent.ARW");
        let events = run(missing.clone(), LoadFallbackKind::OfflineRefusal);
        assert!(matches!(
            &events[..],
            [Event::LoadRefused {
                id: 9,
                refusal: Refusal::Offline
            }]
        ));

        // 2. Non-file directory at original path with a copy candidate -> NotAbsent.
        let blocker = dir.path().join("dir.ARW");
        std::fs::create_dir(&blocker)?;
        let copy = EditablePreviewSource {
            file: dir.path().join("missing_copy.dng"),
            original: crate::storage::Identity {
                size: 1,
                modified_ns: 0,
                prefix_hash: "0".into(),
            },
        };
        let events = run(blocker, LoadFallbackKind::EditablePreview(copy.clone()));
        assert!(matches!(
            &events[..],
            [Event::LoadRefused {
                id: 9,
                refusal: Refusal::Copy(Unusable::NotAbsent)
            }]
        ));

        // 3. Absent original with missing copy file -> OutOfDate.
        let events = run(missing.clone(), LoadFallbackKind::EditablePreview(copy));
        assert!(matches!(
            &events[..],
            [Event::LoadRefused {
                id: 9,
                refusal: Refusal::Copy(Unusable::OutOfDate)
            }]
        ));

        // 4. Absent original with catalog-marked OutOfDate -> OutOfDate.
        let events = run(missing, LoadFallbackKind::UnusableCopy(Unusable::OutOfDate));
        assert!(matches!(
            &events[..],
            [Event::LoadRefused {
                id: 9,
                refusal: Refusal::Copy(Unusable::OutOfDate)
            }]
        ));
        Ok(())
    }

    /// A cached RAW opens directly from its decode cache entry (including metadata)
    /// without reading the RAW whole or falling through to a half-size draft, and a
    /// damaged cache entry falls back cleanly to opening and decoding the RAW.
    #[test]
    fn a_cached_raw_opens_directly_from_cache_and_corrupt_entry_falls_back() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.dng");
        std::fs::copy(chart(), &path)?;
        let cache = dir.path().join("decoded");

        // First open: cold miss, decodes and populates the cache.
        let cold = load(&path, &cache);
        let Event::Header(cold_header) = &cold[0] else {
            panic!("{:?}", cold.iter().map(name).collect::<Vec<_>>());
        };
        let (cold_full, _) = ready(&cold);
        assert!(!cold_full.fast);

        // Second open: cache hit — emits Header, Profiles, Ready straight from cache
        // with matching metadata and pixels (no Embedded or half-size draft).
        let warm = load(&path, &cache);
        assert_eq!(
            warm.iter().map(name).collect::<Vec<_>>(),
            ["Header", "Profiles", "Ready"]
        );
        let Event::Header(warm_header) = &warm[0] else {
            unreachable!()
        };
        assert_eq!(warm_header.metadata.make, cold_header.metadata.make);
        assert_eq!(warm_header.metadata.model, cold_header.metadata.model);
        assert_eq!(warm_header.metadata.wb, cold_header.metadata.wb);
        assert_eq!(warm_header.metadata.cam_xyz, cold_header.metadata.cam_xyz);
        assert_eq!(warm_header.metadata.levels, cold_header.metadata.levels);
        let (warm_full, warm_status) = ready(&warm);
        assert!(
            warm_status.starts_with("Opened from cache in "),
            "unexpected status: {warm_status}"
        );
        assert_eq!(warm_full.pixels, cold_full.pixels);

        // Corrupt the cache entry: the loader falls back cleanly to decoding the RAW.
        let mut entries: Vec<_> = std::fs::read_dir(&cache)?
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(entries.len(), 1);
        std::fs::write(entries.pop().unwrap(), b"corrupt")?;
        let recovered = load(&path, &cache);
        let (rec_full, rec_status) = ready(&recovered);
        assert!(!rec_full.fast);
        assert!(!rec_status.starts_with("Opened from cache"));
        assert_eq!(rec_full.pixels, cold_full.pixels);
        Ok(())
    }

    /// A `.tif` copy of a cached `.dng` with the exact same file identity follows
    /// desktop `photo::open_source` (rendered path), never hitting the RAW decode
    /// cache entry.
    #[test]
    fn a_tif_copy_with_a_cached_dngs_identity_never_hits_the_raw_cache() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let dng = dir.path().join("photo.dng");
        let tif = dir.path().join("photo.tif");
        std::fs::copy(chart(), &dng)?;
        // Hardlink so `dng` and `tif` share identical size, mtime, and prefix hash.
        std::fs::hard_link(&dng, &tif)?;
        assert_eq!(
            crate::storage::Identity::read(&dng)?,
            crate::storage::Identity::read(&tif)?
        );
        assert!(crate::photo::opens_as_raw(&dng));
        assert!(!crate::photo::opens_as_raw(&tif));
        let cache = dir.path().join("decoded");

        // Record what a cold open of `.tif` does before `.dng` warms the cache.
        let cold_tif: Vec<_> = load(&tif, &cache).iter().map(name).collect();

        // Warm the decode cache via the `.dng`.
        let _ = load(&dng, &cache);

        // Opening `.tif` after `.dng` is cached must match cold `.tif` behavior and
        // never emit a cached RAW `Ready` event.
        let warm_tif = load(&tif, &cache);
        let warm_names: Vec<_> = warm_tif.iter().map(name).collect();
        assert_eq!(warm_names, cold_tif);
        assert!(
            !warm_tif
                .iter()
                .any(|e| matches!(e, Event::Header(h) if !h.metadata.is_rendered())),
            "desktop .tif must never open as a cached RAW: {warm_names:?}"
        );
        Ok(())
    }
}
