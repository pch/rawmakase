//! Develop's Reference View photo: another catalog photo, developed with its own
//! edit beside the one being edited. Its own worker, so loading it never holds up
//! the photo on screen; like opening a photo, a half-size decode of a RAW comes
//! first for Fit and the full one follows for 100%. A JPEG, PNG or TIFF is ready
//! at full size at once.
use super::{Event, Latest, send};
use crate::{
    app::library::{
        previews::source::EditSource,
        refusal::{DevelopSource, Refusal},
    },
    camera_data,
    decode::{DecodePolicy, FullSize},
    decode_cache::DecodeCache,
    model::recipe::Recipe,
    photo::Opened,
    storage::Stamp,
};
use rawmakase_cancel::Cancel;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
};

/// A reference photo to develop.
pub struct ReferenceJob {
    /// Matches the results to this request.
    ticket: u64,
    source: DevelopSource,
    /// When the reference is already loaded in full for the same catalog edit
    /// and demosaic, the file stamp it was loaded from (`Some(stamp)`, where
    /// the inner `None` represents a file whose stamp could not be read): if
    /// the file is still online with the same stamp, the worker reports
    /// [`ReferenceOutcome::Unchanged`] without re-decoding.
    unchanged_stamp: Option<Option<Stamp>>,
    cancel: Arc<AtomicBool>,
    /// The demosaic of the full-size decode and of its decode-cache key.
    demosaic: camera_data::Demosaic,
}
impl ReferenceJob {
    /// Creates a reference load job from catalog inputs captured on the UI
    /// thread without file I/O.
    pub fn new(
        ticket: u64,
        source: DevelopSource,
        unchanged_stamp: Option<Option<Stamp>>,
        cancel: Arc<AtomicBool>,
        demosaic: camera_data::Demosaic,
    ) -> Self {
        Self {
            ticket,
            source,
            unchanged_stamp,
            cancel,
            demosaic,
        }
    }
}
/// The reference photo, developed: the half-size decode first, then the full one.
pub struct ReferenceImage {
    pub image: Arc<camera_data::CameraImage>,
    pub recipe: Recipe,
    pub resolution: Resolution,
    /// The file's stamp as read before opening, carried so subsequent
    /// reloads can skip re-decoding when the file is unchanged.
    pub stamp: Option<Stamp>,
}
/// The outcome of a [`ReferenceJob`].
pub enum ReferenceOutcome {
    /// A decoded stage of the reference photo (half-size, then full).
    Image(Box<ReferenceImage>),
    /// The already-loaded reference photo's file is still online with the same
    /// stamp; no re-decode was needed.
    Unchanged,
    /// Develop cannot open the reference photo (offline or an unsupported
    /// raster format such as CMYK).
    Refused(Refusal),
    /// Opening or developing the reference photo failed.
    Failed(String),
}
/// How much of the photo's resolution an image has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// The half-size decode: enough for Fit.
    Half,
    /// Every pixel, for 100%.
    Full,
}

pub fn reference_loader(
    tx: Sender<Event>,
    wake: crate::app::shell::host::Wake,
    cache: DecodeCache,
    libraries: crate::libraries::Libraries,
) -> Latest<ReferenceJob> {
    Latest::new(move |job: ReferenceJob| {
        let ticket = job.ticket;
        let cancel = job.cancel.clone();
        let reply = |outcome: ReferenceOutcome| {
            if !cancel.load(Ordering::Relaxed) {
                send(&tx, &wake, Event::Reference { ticket, outcome });
            }
        };
        let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            develop(&job, &cache, &libraries, reply)
        }));
        match loaded {
            Ok(Ok(())) => {}
            Ok(Err(e)) => reply(ReferenceOutcome::Failed(format!("{e:#}"))),
            Err(panic) => reply(ReferenceOutcome::Failed(format!(
                "Loading failed: {}",
                super::panic_message(&*panic)
            ))),
        }
    })
}

/// Resolves the catalog edit record against `job.source.path` on this worker
/// thread, falling back to Lightroom settings or raw defaults when there is no
/// saved edit or the saved edit is protected.
fn resolve_edit(job: &ReferenceJob) -> EditSource {
    if let Some(record) = &job.source.record {
        match record.saved(&job.source.path) {
            Ok(Some(saved)) => return EditSource::saved(saved.recipe),
            Ok(None) => {
                if let Some(text) = record.lightroom() {
                    return EditSource::Lightroom(
                        text.to_owned(),
                        record.orientation,
                        crate::model::hdr::SdrRenditionMode::HdrOff,
                    );
                }
                return EditSource::Defaults(job.source.defaults.clone(), record.orientation);
            }
            // A protected or unreadable edit: Develop shows the defaults too.
            Err(_) => {}
        }
    }
    EditSource::Defaults(job.source.defaults.clone(), None)
}

/// Checks and develops the job's photo off the UI thread, handing each outcome
/// to `emit`.
fn develop(
    job: &ReferenceJob,
    cache: &DecodeCache,
    libraries: &crate::libraries::Libraries,
    mut emit: impl FnMut(ReferenceOutcome),
) -> anyhow::Result<()> {
    let path = &job.source.path;
    if job.cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    if !path.is_file() {
        emit(ReferenceOutcome::Refused(Refusal::Offline));
        return Ok(());
    }
    let stamp = Stamp::read(path).ok();
    if job.unchanged_stamp == Some(stamp) {
        emit(ReferenceOutcome::Unchanged);
        return Ok(());
    }
    let opened = match crate::photo::open_source(path, &libraries.lenses, Cancel::new(&job.cancel))
    {
        Ok(opened) => opened,
        Err(e) => {
            if job.cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            if let Some(refusal) = Refusal::opening(path, &e) {
                emit(ReferenceOutcome::Refused(refusal));
                return Ok(());
            }
            if !path.is_file() {
                emit(ReferenceOutcome::Refused(Refusal::Offline));
                return Ok(());
            }
            return Err(e);
        }
    };
    if job.cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let edit = resolve_edit(job);
    let raw = match opened {
        Opened::Raw(raw) => raw,
        // A JPEG, PNG or TIFF opens at full size: nothing to cache or refine.
        Opened::Rendered(image) => {
            let recipe = EditSource::recipe(
                Some(&edit),
                &image.metadata,
                path,
                libraries,
                Cancel::new(&job.cancel),
            )?;
            if !job.cancel.load(Ordering::Relaxed) {
                emit(ReferenceOutcome::Image(Box::new(ReferenceImage {
                    image: Arc::new(image),
                    recipe,
                    resolution: Resolution::Full,
                    stamp,
                })));
            }
            return Ok(());
        }
    };
    let recipe = EditSource::recipe(
        Some(&edit),
        &raw.metadata,
        path,
        libraries,
        Cancel::new(&job.cancel),
    )?;
    let full_size = FullSize::with_cache(path, job.demosaic, cache.clone());
    if let Some(image) = full_size.cached(&raw.metadata) {
        // Closed before the reference is ready: Windows refuses to rename or
        // replace a file that is still open.
        drop(raw);
        emit(ReferenceOutcome::Image(Box::new(ReferenceImage {
            image: Arc::new(image),
            recipe,
            resolution: Resolution::Full,
            stamp,
        })));
        return Ok(());
    }
    let half = raw.develop(camera_data::Decode::Half, Cancel::new(&job.cancel))?;
    if job.cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    emit(ReferenceOutcome::Image(Box::new(ReferenceImage {
        image: Arc::new(half),
        recipe: recipe.clone(),
        resolution: Resolution::Half,
        stamp,
    })));
    let opened = crate::photo::open(path, &libraries.lenses)?;
    let full = Arc::new(full_size.decode(opened, DecodePolicy::Show, Cancel::new(&job.cancel))?);
    if job.cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    full_size.store(&full, Cancel::new(&job.cancel));
    emit(ReferenceOutcome::Image(Box::new(ReferenceImage {
        image: full,
        recipe,
        resolution: Resolution::Full,
        stamp,
    })));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::Demosaic;

    fn test_source(path: std::path::PathBuf) -> DevelopSource {
        DevelopSource {
            path,
            record: None,
            defaults: Default::default(),
            tag: String::new(),
        }
    }

    /// The job's demosaic is decoded, and the cache entry is keyed with it.
    #[test]
    fn the_full_decode_is_cached_under_the_jobs_demosaic() -> anyhow::Result<()> {
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("tests/corpus/charts/synthetic-d65.dng");
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let key = |demosaic| cache.key(&chart, demosaic);
        let job = |demosaic| {
            ReferenceJob::new(
                1,
                test_source(chart.clone()),
                None,
                Default::default(),
                demosaic,
            )
        };
        let develop_stages = |job: &ReferenceJob| -> anyhow::Result<Vec<Resolution>> {
            let mut stages = Vec::new();
            develop(
                job,
                &cache,
                &crate::libraries::Libraries::default(),
                |outcome| {
                    if let ReferenceOutcome::Image(image) = outcome {
                        stages.push(image.resolution);
                    }
                },
            )?;
            Ok(stages)
        };

        let demosaic = Demosaic::Rawmakase;
        assert!(!cache.contains(&key(demosaic)?));
        assert_eq!(
            develop_stages(&job(demosaic))?,
            [Resolution::Half, Resolution::Full]
        );
        assert!(cache.contains(&key(demosaic)?));

        // The next job with that demosaic opens from the cache.
        assert_eq!(develop_stages(&job(demosaic))?, [Resolution::Full]);
        Ok(())
    }

    /// Once the reference is ready its file can be renamed: Windows refuses
    /// while it is still open.
    #[test]
    fn the_file_is_closed_when_the_reference_is_ready() -> anyhow::Result<()> {
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("tests/corpus/charts/synthetic-d65.dng");
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.dng");
        std::fs::copy(chart, &path)?;
        let cache = DecodeCache::new(dir.path().join("cache"), u64::MAX, "test");
        let job = ReferenceJob::new(
            1,
            test_source(path.clone()),
            None,
            Default::default(),
            Demosaic::default(),
        );
        let away = path.with_extension("away");
        // Developed, then opened from the cache.
        for _ in 0..2 {
            let mut renamed = Vec::new();
            develop(
                &job,
                &cache,
                &crate::libraries::Libraries::default(),
                |outcome| {
                    if let ReferenceOutcome::Image(image) = outcome
                        && image.resolution == Resolution::Full
                    {
                        renamed.push(
                            std::fs::rename(&path, &away)
                                .and_then(|()| std::fs::rename(&away, &path)),
                        );
                    }
                },
            )?;
            assert_eq!(renamed.len(), 1);
            renamed.pop().unwrap()?;
        }
        Ok(())
    }

    /// A JPEG is its full-size image: one stage, with its edit's Embedded
    /// profile, and nothing kept in the decode cache.
    #[test]
    fn a_jpeg_reference_is_ready_at_full_size_at_once() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.jpg");
        image::RgbImage::from_pixel(12, 8, image::Rgb([90, 120, 150])).save(&path)?;
        let cache = DecodeCache::new(dir.path().join("cache"), u64::MAX, "test");
        let job = ReferenceJob::new(
            1,
            test_source(path.clone()),
            None,
            Default::default(),
            Demosaic::default(),
        );
        let mut images = Vec::new();
        develop(
            &job,
            &cache,
            &crate::libraries::Libraries::default(),
            |outcome| {
                if let ReferenceOutcome::Image(image) = outcome {
                    images.push(*image);
                }
            },
        )?;
        let [image] = &images[..] else {
            panic!("{} stages", images.len());
        };
        assert_eq!(image.resolution, Resolution::Full);
        assert!(!image.image.fast);
        assert_eq!(image.stamp, Stamp::read(&path).ok());
        assert!(
            image
                .recipe
                .profile
                .as_ref()
                .is_some_and(|p| p.is_embedded())
        );
        assert!(!dir.path().join("cache").exists());
        Ok(())
    }

    /// Missing files and unsupported rasters are refused on the worker, and a
    /// matching stamp short-circuits without re-decoding.
    #[test]
    fn worker_refuses_offline_and_cmyk_and_skips_unchanged_stamp() -> anyhow::Result<()> {
        use image::ImageEncoder;
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().join("cache"), u64::MAX, "test");
        let libs = crate::libraries::Libraries::default();

        // Missing file -> Refusal::Offline.
        let missing = dir.path().join("missing.jpg");
        let mut outcomes = Vec::new();
        develop(
            &ReferenceJob::new(
                1,
                test_source(missing),
                None,
                Default::default(),
                Demosaic::default(),
            ),
            &cache,
            &libs,
            |outcome| outcomes.push(outcome),
        )?;
        assert!(matches!(
            outcomes.as_slice(),
            [ReferenceOutcome::Refused(Refusal::Offline)]
        ));

        // CMYK JPEG -> Refusal::Unsupported.
        let cmyk = dir.path().join("cmyk.jpg");
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&cmyk)?);
        encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
        encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
        outcomes.clear();
        develop(
            &ReferenceJob::new(
                2,
                test_source(cmyk),
                None,
                Default::default(),
                Demosaic::default(),
            ),
            &cache,
            &libs,
            |outcome| outcomes.push(outcome),
        )?;
        assert!(matches!(
            outcomes.as_slice(),
            [ReferenceOutcome::Refused(Refusal::Unsupported { reason, .. })]
                if reason == "CMYK"
        ));

        // Matching stamp -> ReferenceOutcome::Unchanged without decoding.
        let ok = dir.path().join("ok.jpg");
        image::RgbImage::from_pixel(8, 8, image::Rgb([10, 20, 30])).save(&ok)?;
        let stamp = Stamp::read(&ok)?;
        outcomes.clear();
        develop(
            &ReferenceJob::new(
                3,
                test_source(ok),
                Some(Some(stamp)),
                Default::default(),
                Demosaic::default(),
            ),
            &cache,
            &libs,
            |outcome| outcomes.push(outcome),
        )?;
        assert!(matches!(outcomes.as_slice(), [ReferenceOutcome::Unchanged]));
        Ok(())
    }
}
