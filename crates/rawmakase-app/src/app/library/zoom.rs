//! The Loupe's zoomed view of JPEG, TIFF and PNG files (a RAW zooms in
//! Develop's viewport), at the shared `navigator::Zoom`. Only the part of
//! the image in view is uploaded; the Fit preview, enlarged, fills in around
//! it.
//!
//! Memory is budgeted in three parts. Active: the photo's full decode, held
//! by the worker while 1:1 is on and dropped when the photo changes or the
//! Loupe goes back to Fit. In flight: at most one region per lane, the latest
//! asked for. Retained: one region texture, no larger than the view, and with
//! the magnifier on, one the size of its lens.
//!
//! The worker has two lanes over the one decode: the view's, the pixels that
//! fill the view, and the lens's, the pixels under the magnifier at 1:1. They are kept apart so that each stays the size it is drawn at: the
//! view's shrunk below 100%, the lens's never, and neither replaces the other.
use crate::app::image_buffer::RgbBuffer;
use crate::app::preferences::display_profile::DisplayProfile;
use crate::app::shell::host::Wake;
use crate::app::worker::latest::Latest;
use crate::catalog::PhotoId;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, channel},
};

/// What a region is read for; each has its own lane on the worker.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lane {
    /// The pixels that fill the zoomed view.
    View = 0,
    /// The pixels under the magnifier's lens, at 1:1.
    Lens = 1,
}

struct RegionJob {
    ticket: u64,
    lane: Lane,
    path: PathBuf,
    /// For an offline RAW: the identity of its stored 1:1 preview, read in
    /// place of the file.
    stored: Option<String>,
    /// The view's centre, as a fraction of the photo's width and height.
    center: [f32; 2],
    /// The view, in pixels.
    size: [u32; 2],
    /// Below 1 (zoomed out past 100%), the region is shrunk by it before it
    /// is uploaded, so the texture stays the size of the view.
    scale: f32,
    /// The monitor profile the region is converted to.
    display: DisplayProfile,
    cancel: Arc<AtomicBool>,
}
/// A rendered part of the photo at 1:1.
struct Region {
    image: image::RgbImage,
    /// Where it lies, as fractions of the whole photo: x, y, width, height.
    rect: [f32; 4],
    /// The whole photo's size at 1:1, in pixels.
    full: [u32; 2],
}
struct Done {
    ticket: u64,
    lane: Lane,
    result: Result<Region, String>,
}
/// The photo the worker keeps decoded at full resolution.
struct Held {
    path: PathBuf,
    stored: Option<String>,
    image: image::RgbImage,
}

/// What one lane has asked for: the identity of its latest request, the
/// ticket and cancel flag that tell its result from a stale one, and whether
/// that result is still to come.
#[derive(Default)]
struct Asked {
    ticket: u64,
    requested: Option<(PhotoId, [i32; 2], [u32; 2], u32)>,
    cancel: Arc<AtomicBool>,
    pending: bool,
}
impl Asked {
    /// Forgets what was asked; a result already on its way is dropped.
    fn forget(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.ticket += 1;
        self.requested = None;
        self.pending = false;
    }
}

/// The image pixels in view, and under the magnifier, read from the full
/// decode in the background.
pub struct Regions {
    /// The photo the regions and size below belong to.
    pub photo: Option<PhotoId>,
    /// The identity of the 1:1 preview they are read from; None for the file.
    source: Option<String>,
    pub full: Option<[u32; 2]>,
    /// The view's region.
    pub region: Option<(RgbBuffer, [f32; 4])>,
    /// The magnifier's region at 1:1.
    pub lens: Option<(RgbBuffer, [f32; 4])>,
    worker: Latest<Option<RegionJob>>,
    results: Receiver<Done>,
    /// Indexed by [`Lane`].
    asked: [Asked; 2],
    /// Why the view's latest region could not be read. The lens's failures
    /// are not kept: it falls back to the Fit preview, and the view's status
    /// is not the lens's to set or clear.
    pub error: Option<String>,
    display: DisplayProfile,
}
impl Regions {
    pub fn new(wake: Wake) -> Self {
        let (tx, results) = channel();
        let mut held: Option<Held> = None;
        let cache = crate::catalog_environment::previews().clone();
        let worker = Latest::with_lanes(2, move |job: Option<RegionJob>| {
            // None lets the full decode go.
            let Some(job) = job else {
                held = None;
                return;
            };
            if job.cancel.load(Ordering::Relaxed) {
                return;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                region(&job, &mut held, &cache)
            }))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("The zoomed view could not be built")));
            if job.cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = tx.send(Done {
                ticket: job.ticket,
                lane: job.lane,
                result: result.map_err(|e| format!("{e:#}")),
            });
            wake();
        });
        Self {
            photo: None,
            source: None,
            full: None,
            region: None,
            lens: None,
            worker,
            results,
            asked: Default::default(),
            error: None,
            display: DisplayProfile::default(),
        }
    }
    /// Whether the view's region is asked for and not in yet.
    pub fn pending(&self) -> bool {
        self.asked[Lane::View as usize].pending
    }
    /// Whether what is held is `photo`'s, read from its 1:1 preview `stored`
    /// (its file when None).
    pub fn reads(&self, photo: PhotoId, stored: Option<&str>) -> bool {
        self.photo == Some(photo) && self.source.as_deref() == stored
    }
    /// Whether a region is held or asked for, with the full decode behind it.
    pub fn holds(&self) -> bool {
        self.region.is_some()
            || self.lens.is_some()
            || self.asked.iter().any(|a| a.requested.is_some())
    }
    /// Converts to `display` from now on; a region converted for another
    /// goes, and one on its way is dropped.
    pub fn set_display(&mut self, display: DisplayProfile) {
        if self.display != display {
            self.display = display;
            self.asked.iter_mut().for_each(Asked::forget);
            self.region = None;
            self.lens = None;
        }
    }
    /// Drops the region and lets the worker free the full decode; the size
    /// and any error are read again with the next region.
    pub fn release(&mut self) {
        // A region already sent belongs to the old ticket and is dropped.
        self.asked.iter_mut().for_each(Asked::forget);
        self.full = None;
        self.error = None;
        self.region = None;
        self.lens = None;
        // Only the view's lane is told to let the decode go. A lens job left
        // queued was cancelled above, so it never decodes again; a second
        // release on the lens's lane could outlive a new view request, which
        // runs first, and drop the decode that request just made.
        self.worker.submit_to(Lane::View as usize, None);
    }
    /// Lets the lens's region go, and the one on its way: the magnifier is off
    /// or not over the photo. The full decode stays for the view.
    pub fn release_lens(&mut self) {
        if self.lens.is_some() || self.asked[Lane::Lens as usize].requested.is_some() {
            self.asked[Lane::Lens as usize].forget();
            self.lens = None;
        }
    }
    /// Asks for the `size` image pixels of `photo` around `center` (fractions
    /// of the photo) to fill the view, shrunk by `scale` below 1, unless they
    /// are already on their way; from its stored 1:1 preview with identity
    /// `stored`, for an offline RAW.
    pub fn request(
        &mut self,
        photo: PhotoId,
        path: &std::path::Path,
        stored: Option<&str>,
        center: [f32; 2],
        size: [u32; 2],
        scale: f32,
    ) {
        self.request_for(Lane::View, photo, path, stored, center, size, scale);
    }
    /// As [`Self::request`], the `size` pixels around `center` under the
    /// magnifier's lens, at 1:1.
    pub fn request_lens(
        &mut self,
        photo: PhotoId,
        path: &std::path::Path,
        stored: Option<&str>,
        center: [f32; 2],
        size: [u32; 2],
    ) {
        self.request_for(Lane::Lens, photo, path, stored, center, size, 1.);
    }
    #[allow(clippy::too_many_arguments)]
    fn request_for(
        &mut self,
        lane: Lane,
        photo: PhotoId,
        path: &std::path::Path,
        stored: Option<&str>,
        center: [f32; 2],
        size: [u32; 2],
        scale: f32,
    ) {
        // Another photo, or the same one read from elsewhere (its file, or a
        // 1:1 preview of another edit), starts again.
        if self.photo != Some(photo) || self.source.as_deref() != stored {
            self.photo = Some(photo);
            self.source = stored.map(Into::into);
            self.full = None;
            self.region = None;
            self.lens = None;
            self.error = None;
            self.asked.iter_mut().for_each(Asked::forget);
        }
        // Positions in steps of 8 pixels, so a slow drag asks less often.
        let full = self.full.unwrap_or([4096, 4096]);
        let at = [0, 1].map(|i| (center[i] * full[i] as f32 / 8.).round() as i32);
        // The scale counts too: the same pixels shrunk or not are another texture.
        let wanted = (photo, at, size, (scale.min(1.) * 1000.) as u32);
        let asked = &mut self.asked[lane as usize];
        if asked.requested == Some(wanted) {
            return;
        }
        asked.requested = Some(wanted);
        asked.cancel.store(true, Ordering::Relaxed);
        asked.cancel = Default::default();
        asked.ticket += 1;
        asked.pending = true;
        self.worker.submit_to(
            lane as usize,
            Some(RegionJob {
                ticket: asked.ticket,
                lane,
                path: path.into(),
                stored: stored.map(Into::into),
                center,
                size,
                scale: scale.min(1.),
                display: self.display.clone(),
                cancel: asked.cancel.clone(),
            }),
        );
    }
    pub fn poll(&mut self) {
        while let Ok(done) = self.results.try_recv() {
            self.receive(done);
        }
    }
    fn receive(&mut self, done: Done) {
        let asked = &mut self.asked[done.lane as usize];
        if done.ticket != asked.ticket {
            return;
        }
        asked.pending = false;
        match (done.lane, done.result) {
            (lane, Ok(region)) => {
                let buffer = Some((RgbBuffer::from_owned_rgb_image(region.image), region.rect));
                self.full = Some(region.full);
                match lane {
                    Lane::View => {
                        self.region = buffer;
                        self.error = None;
                    }
                    Lane::Lens => self.lens = buffer,
                }
            }
            (Lane::View, Err(e)) => self.error = Some(e),
            (Lane::Lens, Err(_)) => {}
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn wait(&mut self) {
        let started = std::time::Instant::now();
        while self.asked.iter().any(|a| a.pending)
            && started.elapsed() < std::time::Duration::from_secs(20)
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll();
        }
    }
}

/// Renders the part of the photo `job` asks for, decoding it at full
/// resolution first (or reading its 1:1 preview from the cache at `cache`)
/// unless `held` already has it.
fn region(
    job: &RegionJob,
    held: &mut Option<Held>,
    cache: &crate::catalog::preview_cache::Previews,
) -> anyhow::Result<Region> {
    if !held
        .as_ref()
        .is_some_and(|h| h.path == job.path && h.stored == job.stored)
    {
        // The previous photo's decode goes before the next is made.
        *held = None;
        let image = match &job.stored {
            Some(identity) => {
                use crate::catalog::preview_cache::PreviewKind;
                cache
                    .open()?
                    .load_sized(&job.path, identity, PreviewKind::OneToOne)?
                    .ok_or_else(|| {
                        anyhow::anyhow!("no 1:1 preview; build one while the photo is online")
                    })?
            }
            None => crate::raster::decode(&job.path)?,
        };
        *held = Some(Held {
            path: job.path.clone(),
            stored: job.stored.clone(),
            image,
        });
    }
    let image = &held.as_ref().unwrap().image;
    let (width, height) = image.dimensions();
    let w = job.size[0].clamp(1, width);
    let h = job.size[1].clamp(1, height);
    let x = (job.center[0] * width as f32 - w as f32 / 2.)
        .round()
        .clamp(0., (width - w) as f32) as u32;
    let y = (job.center[1] * height as f32 - h as f32 / 2.)
        .round()
        .clamp(0., (height - h) as f32) as u32;
    let crop = image::imageops::crop_imm(image, x, y, w, h).to_image();
    let mut image = if job.scale < 1. {
        let shrink = |side: u32| ((side as f32 * job.scale).round() as u32).max(1);
        image::imageops::thumbnail(&crop, shrink(w), shrink(h))
    } else {
        crop
    };
    job.display.convert(&mut image);
    Ok(Region {
        image,
        rect: [
            x as f32 / width as f32,
            y as f32 / height as f32,
            w as f32 / width as f32,
            h as f32 / height as f32,
        ],
        full: [width, height],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::preview_cache::{PreviewCache, PreviewKind, Stamp};

    #[test]
    fn an_offline_raw_zooms_into_its_stored_one_to_one_preview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.ARW");
        std::fs::write(&path, b"raw").unwrap();
        let cache = dir.path().join("previews.sqlite3");
        let full = image::RgbImage::from_fn(400, 300, |x, _| image::Rgb([(x % 256) as u8, 0, 0]));
        PreviewCache::open(&cache)
            .unwrap()
            .store_sized(
                &path,
                "edit",
                PreviewKind::OneToOne,
                &Stamp::read(&path).unwrap(),
                0,
                &full,
            )
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let job = |stored: &str| RegionJob {
            ticket: 1,
            lane: Lane::View,
            path: path.clone(),
            stored: Some(stored.into()),
            center: [0.5, 0.5],
            size: [100, 50],
            scale: 1.,
            display: DisplayProfile::default(),
            cancel: Default::default(),
        };
        let mut held = None;
        let region = region(
            &job("edit"),
            &mut held,
            &crate::catalog::preview_cache::Previews::new(&cache),
        )
        .unwrap();
        assert_eq!(region.full, [400, 300]);
        assert_eq!(region.image.dimensions(), (100, 50));
        // Another edit has no 1:1 preview, and says so.
        let error = super::region(
            &job("other"),
            &mut held,
            &crate::catalog::preview_cache::Previews::new(&cache),
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains("1:1"));
    }

    /// The view's region and the lens's are kept apart: the view's shrunk to
    /// the view below 100%, the lens's at 1:1, and asking for one leaves the
    /// other. Released, both go.
    #[test]
    fn the_view_and_the_lens_each_keep_their_own_region() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        image::RgbImage::new(400, 200).save(&path).unwrap();
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let photo = PhotoId(1);
        regions.request(photo, &path, None, [0.5, 0.5], [400, 200], 0.25);
        regions.request_lens(photo, &path, None, [0.25, 0.5], [60, 60]);
        regions.wait();
        let size = |r: &Option<(RgbBuffer, [f32; 4])>| r.as_ref().map(|(b, _)| b.size());
        assert_eq!(size(&regions.region), Some([100, 50]));
        assert_eq!(size(&regions.lens), Some([60, 60]));
        // The lens moves: the view's region stays.
        regions.request_lens(photo, &path, None, [0.75, 0.5], [60, 60]);
        assert!(!regions.pending());
        regions.wait();
        assert_eq!(size(&regions.region), Some([100, 50]));
        let (_, rect) = regions.lens.as_ref().unwrap();
        assert!((rect[0] + rect[2] / 2. - 0.75).abs() < 0.01);
        regions.release_lens();
        assert!(regions.lens.is_none() && regions.region.is_some());
        regions.request_lens(photo, &path, None, [0.5, 0.5], [60, 60]);
        regions.release();
        assert!(!regions.holds());
    }

    /// The same photo read from elsewhere at the same place (its file, then its
    /// 1:1 preview) is asked for again, not taken for the region already held.
    #[test]
    fn the_same_photo_from_another_source_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        image::RgbImage::new(64, 32).save(&path).unwrap();
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let photo = PhotoId(1);
        regions.request(photo, &path, None, [0.5, 0.5], [16, 16], 1.);
        regions.wait();
        assert_eq!(regions.full, Some([64, 32]));
        regions.request(photo, &path, Some("edit"), [0.5, 0.5], [16, 16], 1.);
        assert!(regions.pending());
        assert_eq!((regions.full, regions.region.is_some()), (None, false));
    }

    /// Released, a photo forgets the size and error read for it, which a
    /// file saved again in place may no longer have.
    #[test]
    fn released_regions_forget_the_size_and_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        image::RgbImage::new(64, 32).save(&path).unwrap();
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        regions.request(PhotoId(1), &path, None, [0.5, 0.5], [16, 16], 1.);
        regions.wait();
        regions.release();
        assert_eq!(regions.full, None);
        regions.request(
            PhotoId(2),
            &dir.path().join("gone.png"),
            None,
            [0.5, 0.5],
            [16, 16],
            1.,
        );
        regions.wait();
        assert!(regions.error.is_some());
        regions.release();
        assert_eq!(regions.error, None);
    }

    /// The view's error is the view's own: the lens reading its pixels does
    /// not clear it, and the lens failing does not set it.
    #[test]
    fn the_lens_neither_clears_nor_sets_the_views_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("never-read.png");
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let photo = PhotoId(1);
        regions.request(photo, &path, None, [0.5, 0.5], [16, 16], 1.);
        regions.request_lens(photo, &path, None, [0.5, 0.5], [8, 8]);
        let done = |lane: Lane, regions: &Regions, result| Done {
            ticket: regions.asked[lane as usize].ticket,
            lane,
            result,
        };
        let read = || {
            Ok(Region {
                image: image::RgbImage::new(8, 8),
                rect: [0., 0., 0.5, 0.5],
                full: [16, 16],
            })
        };
        regions.receive(done(Lane::View, &regions, Err("unreadable".into())));
        regions.receive(done(Lane::Lens, &regions, read()));
        assert_eq!(regions.error.as_deref(), Some("unreadable"));
        assert!(regions.lens.is_some() && regions.region.is_none());

        regions.request(photo, &path, None, [0.25, 0.25], [16, 16], 1.);
        regions.request_lens(photo, &path, None, [0.25, 0.25], [8, 8]);
        regions.receive(done(Lane::View, &regions, read()));
        regions.receive(done(Lane::Lens, &regions, Err("unreadable".into())));
        assert_eq!(regions.error, None);
        assert!(regions.region.is_some());
    }

    /// Released and zoomed into again before the worker gets to it, the view's
    /// new request is not followed by a release that drops the decode it made.
    #[test]
    fn a_release_leaves_no_second_release_behind_a_new_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        // A worker kept busy on its first job, so what is queued can be read.
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        regions.worker = Latest::with_lanes(2, move |_: Option<RegionJob>| {
            let _ = started_tx.send(());
            let _ = go_rx.recv();
        });
        regions.worker.submit_to(Lane::View as usize, None);
        started_rx.recv().unwrap();
        let photo = PhotoId(1);
        regions.request_lens(photo, &path, None, [0.5, 0.5], [8, 8]);
        regions.release();
        regions.request(photo, &path, None, [0.5, 0.5], [16, 16], 1.);
        let queued = regions.worker.submit_to(Lane::Lens as usize, None);
        assert!(
            matches!(queued, Some(Some(ref job)) if job.cancel.load(Ordering::Relaxed)),
            "the lens's lane holds only its cancelled job, not a release"
        );
        drop(go_tx);
    }
}
