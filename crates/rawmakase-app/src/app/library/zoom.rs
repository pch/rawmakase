//! The Loupe's zoomed view of JPEG, TIFF and PNG files (a RAW zooms in
//! Develop's viewport), at the shared `navigator::Zoom`. Only the part of
//! the image in view is uploaded; the Fit preview, enlarged, fills in around
//! it.
//!
//! A photo's pixels are read from one [`Source`] at a time: its file, its
//! stored 1:1 preview, or, while a RAW's 1:1 preview is still being built
//! for Compare's magnifier, or isn't stored for the magnifier over Survey,
//! the grid and the filmstrip, the camera's largest embedded preview, turned
//! as the edit turns the photo. Positions and sizes are in the pixels of the
//! image that source holds, so a camera preview smaller than the photo is
//! measured in its own pixels. Asking for another source starts again, and
//! whatever was on its way from the last one is dropped.
//!
//! Memory is budgeted in three parts. Active: the photo's full decode, or
//! its camera preview, held by the worker while 1:1 is on or the magnifier
//! reads it, and dropped when the photo or its source changes or neither
//! needs it. Compare has a reader for each of its two photos; Survey, the
//! grid and the filmstrip share one for the photo under the magnifier. In flight: at most one region per lane, the latest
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

/// Where a photo's pixels are read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The file itself: a JPEG, TIFF or PNG.
    File,
    /// File pixels, turned from the decoder's orientation to the catalog's.
    Oriented(crate::model::orientation::Orientation),
    /// The photo's 1:1 preview stored under this identity
    /// (`preview_build::identity`), for a RAW or an edited photo.
    Stored(String),
    /// The photo's Standard preview stored under this identity: its edit,
    /// rendered smaller than the photo. The magnifier over the Library's
    /// small photos reads it when no 1:1 preview is stored, so a photo
    /// edited far from the camera's picture still shows its edit.
    Standard(String),
    /// A RAW's largest embedded preview, or a JPEG, TIFF or PNG's own
    /// pixels ([`crate::thumbnail::whole`]), turned as its edit turns the
    /// photo: the file's picture, standing in while no preview of the edit
    /// is stored or the 1:1 preview is built. It is upright, but has none of
    /// the edit's crop, straightening or transforms, and a RAW's is often
    /// smaller than the photo.
    Embedded(Turn),
}

/// The quarter turns clockwise and the flips an edit makes of the upright
/// photo (`Recipe::rotation`, `flip_x` and `flip_y`), in that order, as the
/// renderer's `Geometry` makes them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub quarters: u8,
    pub flip_x: bool,
    pub flip_y: bool,
}
impl Turn {
    pub(crate) fn between(source: u8, target: crate::model::orientation::Orientation) -> Self {
        let delta = target.relative_to(crate::model::orientation::Orientation::from_exif(source));
        Self {
            quarters: delta.turns,
            flip_x: delta.mirrored,
            flip_y: false,
        }
    }
    /// `image` turned and flipped.
    pub(crate) fn apply(self, image: image::RgbImage) -> image::RgbImage {
        use image::imageops;
        let mut image = match self.quarters % 4 {
            1 => imageops::rotate90(&image),
            2 => imageops::rotate180(&image),
            3 => imageops::rotate270(&image),
            _ => image,
        };
        if self.flip_x {
            imageops::flip_horizontal_in_place(&mut image);
        }
        if self.flip_y {
            imageops::flip_vertical_in_place(&mut image);
        }
        image
    }
    /// Where point `p` of the upright photo (fractions of its width and
    /// height) is once turned and flipped, as [`Self::apply`] moves its pixels.
    pub fn point(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [x, y] = match self.quarters % 4 {
            1 => [1. - y, x],
            2 => [1. - x, 1. - y],
            3 => [y, 1. - x],
            _ => [x, y],
        };
        [
            if self.flip_x { 1. - x } else { x },
            if self.flip_y { 1. - y } else { y },
        ]
    }
}
impl Source {
    /// The 1:1 preview stored under `identity`, else the file.
    pub fn stored_or_file(
        identity: Option<&str>,
        target: Option<crate::model::orientation::Orientation>,
    ) -> Self {
        identity.map_or_else(
            || target.map_or(Self::File, Self::Oriented),
            |identity| Self::Stored(identity.into()),
        )
    }
}

struct RegionJob {
    ticket: u64,
    lane: Lane,
    path: PathBuf,
    source: Source,
    /// The view's centre, as a fraction of the photo's width and height.
    center: [f32; 2],
    /// The view, in pixels.
    size: [u32; 2],
    /// Below 1 (zoomed out past 100%), the region is shrunk by it before it
    /// is uploaded, so the texture stays the size of the view.
    scale: f32,
    /// The monitor profile the region is converted to.
    display: DisplayProfile,
    /// The release it was asked for after ([`Regions::release`]).
    release: u64,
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
    source: Source,
    /// The release it was decoded after: the file may have been saved again
    /// since an earlier one.
    release: u64,
    image: image::RgbImage,
}

/// What one lane has asked for: the identity and ticket of its latest request,
/// and whether that one's result is still to come. The results of earlier ones
/// are shown as they come, so a pan sharpens on its way, until they are
/// forgotten: the jobs asked for since share the flag that cancels them.
#[derive(Default)]
struct Asked {
    ticket: u64,
    /// The latest ticket whose result is shown, or that was forgotten: no
    /// result up to it is taken.
    settled: u64,
    requested: Option<(PhotoId, [i32; 2], [u32; 2], u32)>,
    cancel: Arc<AtomicBool>,
    pending: bool,
}
impl Asked {
    /// Forgets what was asked; a result already on its way is dropped.
    fn forget(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Default::default();
        self.settled = self.ticket;
        self.requested = None;
        self.pending = false;
    }
}

/// The image pixels in view, and under the magnifier, read from the full
/// decode in the background.
pub struct Regions {
    /// The photo the regions and size below belong to.
    pub photo: Option<PhotoId>,
    /// Where they are read from.
    source: Source,
    /// The photo's file: a photo removed from the catalog can leave its id
    /// to another.
    path: PathBuf,
    pub full: Option<[u32; 2]>,
    /// The view's region.
    pub region: Option<(RgbBuffer, [f32; 4])>,
    /// The magnifier's region at 1:1.
    pub lens: Option<(RgbBuffer, [f32; 4])>,
    worker: Latest<Option<RegionJob>>,
    results: Receiver<Done>,
    /// Indexed by [`Lane`].
    asked: [Asked; 2],
    /// Why the view's latest region could not be read. The view's status is
    /// not the lens's to set or clear.
    pub error: Option<String>,
    /// Why the lens's latest region could not be read. With the photo's size
    /// known the lens falls back to the Fit preview; without it, there is
    /// nothing to wait for ([`Self::lens_unreadable`]). It is read again once
    /// released, or for another photo or source.
    lens_error: Option<String>,
    display: DisplayProfile,
    /// How many times the full decode was let go.
    releases: u64,
}
impl Regions {
    pub fn new(wake: Wake) -> Self {
        Self::new_with_previews(wake, crate::catalog_environment::previews().clone())
    }
    /// Reading stored 1:1 previews from `cache`, rather than the data
    /// folder's.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_previews(wake: Wake, cache: crate::catalog::preview_cache::Previews) -> Self {
        Self::new_with_previews(wake, cache)
    }
    fn new_with_previews(wake: Wake, cache: crate::catalog::preview_cache::Previews) -> Self {
        let (tx, results) = channel();
        let mut held: Option<Held> = None;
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
            source: Source::File,
            path: PathBuf::new(),
            full: None,
            region: None,
            lens: None,
            worker,
            results,
            asked: Default::default(),
            error: None,
            lens_error: None,
            display: DisplayProfile::default(),
            releases: 0,
        }
    }
    /// Whether the view's region is asked for and not in yet.
    pub fn pending(&self) -> bool {
        self.asked[Lane::View as usize].pending
    }
    /// Whether the view waits for a region with none to draw yet, as when the
    /// photo's full decode is first read. It is false while a pan or a zoom
    /// waits for its next region, because the last one is still drawn.
    pub fn loading(&self) -> bool {
        self.pending() && self.region.is_none()
    }
    /// Where the regions held, or asked for, are read from.
    #[cfg(any(test, feature = "test-support"))]
    pub fn source(&self) -> &Source {
        &self.source
    }
    /// Whether what is held is `photo`'s, its file at `path`, read from
    /// `source`. The path counts: a photo removed from the catalog can leave
    /// its id to another file.
    pub fn reads(&self, photo: PhotoId, path: &std::path::Path, source: &Source) -> bool {
        self.photo == Some(photo) && self.path == path && self.source == *source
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
            self.lens_error = None;
        }
    }
    /// Drops the region and lets the worker free the full decode; the size
    /// and any error are read again with the next region.
    pub fn release(&mut self) {
        // A region already sent belongs to a forgotten ticket and is dropped.
        self.asked.iter_mut().for_each(Asked::forget);
        // A request in the same frame can take the place of the release below
        // before the worker sees it: its job says to decode again.
        self.releases += 1;
        self.full = None;
        self.error = None;
        self.lens_error = None;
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
            self.lens_error = None;
        }
    }
    /// Whether the lens, reading `photo`'s file at `path` from `source`,
    /// could not read even its size: the photo can't be magnified, and is not
    /// to be waited for.
    pub fn lens_unreadable(&self, photo: PhotoId, path: &std::path::Path, source: &Source) -> bool {
        self.reads(photo, path, source) && self.full.is_none() && self.lens_error.is_some()
    }
    /// Asks for the `size` image pixels of `photo` around `center` (fractions
    /// of the image `source` holds) to fill the view, shrunk by `scale` below 1, unless they
    /// are already on their way; read from `source`.
    pub fn request(
        &mut self,
        photo: PhotoId,
        path: &std::path::Path,
        source: &Source,
        center: [f32; 2],
        size: [u32; 2],
        scale: f32,
    ) {
        self.request_for(Lane::View, photo, path, source, center, size, scale);
    }
    /// As [`Self::request`], the `size` pixels around `center` under the
    /// magnifier's lens, at 1:1, or shrunk in the background so that neither
    /// side is longer than `largest` pixels, the GPU's largest texture: a
    /// large glass below 1:1 covers more pixels than one texture holds.
    #[allow(clippy::too_many_arguments)]
    pub fn request_lens(
        &mut self,
        photo: PhotoId,
        path: &std::path::Path,
        source: &Source,
        center: [f32; 2],
        size: [u32; 2],
        largest: usize,
    ) {
        let long = size[0].max(size[1]).max(1) as f32;
        let scale = (largest.max(1) as f32 / long).min(1.);
        self.request_for(Lane::Lens, photo, path, source, center, size, scale);
    }
    #[allow(clippy::too_many_arguments)]
    fn request_for(
        &mut self,
        lane: Lane,
        photo: PhotoId,
        path: &std::path::Path,
        source: &Source,
        center: [f32; 2],
        size: [u32; 2],
        scale: f32,
    ) {
        // Another photo, or the same one read from elsewhere (its file, or a
        // 1:1 preview of another edit), starts again.
        if self.photo != Some(photo) || self.source != *source || self.path != path {
            self.photo = Some(photo);
            self.source = source.clone();
            self.path = path.to_path_buf();
            self.full = None;
            self.region = None;
            self.lens = None;
            self.error = None;
            self.lens_error = None;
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
        asked.ticket += 1;
        asked.pending = true;
        self.worker.submit_to(
            lane as usize,
            Some(RegionJob {
                ticket: asked.ticket,
                lane,
                path: path.into(),
                source: source.clone(),
                center,
                size,
                scale: scale.min(1.),
                display: self.display.clone(),
                release: self.releases,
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
        let latest = done.ticket == asked.ticket;
        // An error counts for the latest request alone: until its result is
        // in, the region shown stays.
        if done.ticket <= asked.settled || (done.result.is_err() && !latest) {
            return;
        }
        asked.settled = done.ticket;
        if latest {
            asked.pending = false;
        }
        match (done.lane, done.result) {
            (lane, Ok(region)) => {
                let buffer = Some((RgbBuffer::from_owned_rgb_image(region.image), region.rect));
                self.full = Some(region.full);
                match lane {
                    Lane::View => {
                        self.region = buffer;
                        self.error = None;
                    }
                    Lane::Lens => {
                        self.lens = buffer;
                        self.lens_error = None;
                    }
                }
            }
            (Lane::View, Err(e)) => self.error = Some(e),
            (Lane::Lens, Err(e)) => self.lens_error = Some(e),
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
        .is_some_and(|h| h.path == job.path && h.source == job.source && h.release == job.release)
    {
        // The previous photo's decode goes before the next is made.
        *held = None;
        let image = match &job.source {
            Source::Stored(identity) => {
                use crate::catalog::preview_cache::PreviewKind;
                cache
                    .open()?
                    .load_sized_cached(&job.path, identity, PreviewKind::OneToOne)?
                    .ok_or_else(|| {
                        anyhow::anyhow!("no 1:1 preview; build one while the photo is online")
                    })?
            }
            Source::Standard(identity) => {
                use crate::catalog::preview_cache::PreviewKind;
                cache
                    .open()?
                    .load_sized_cached(&job.path, identity, PreviewKind::Standard)?
                    .ok_or_else(|| anyhow::anyhow!("no Standard preview"))?
            }
            Source::File => crate::raster::decode(&job.path)?,
            Source::Oriented(target) => {
                crate::app::library::thumbnails::oriented(&job.path, *target, u32::MAX)?
            }
            Source::Embedded(turn) => turn.apply(crate::thumbnail::whole(&job.path)?),
        };
        *held = Some(Held {
            path: job.path.clone(),
            source: job.source.clone(),
            release: job.release,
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
    /// A point moves as the pixel it is on does: each turn and flip of a photo
    /// with one bright pixel finds it where [`super::Turn::point`] says.
    #[test]
    fn a_turned_point_follows_its_pixel() {
        let (w, h) = (5, 3);
        let mut image = image::RgbImage::new(w, h);
        let (px, py) = (1, 0);
        image.put_pixel(px, py, image::Rgb([255; 3]));
        let centre = [(px as f32 + 0.5) / w as f32, (py as f32 + 0.5) / h as f32];
        for quarters in 0..4 {
            for (flip_x, flip_y) in [(false, false), (true, false), (false, true), (true, true)] {
                let turn = super::Turn {
                    quarters,
                    flip_x,
                    flip_y,
                };
                let turned = turn.apply(image.clone());
                let (x, y) = turned
                    .enumerate_pixels()
                    .find(|(_, _, p)| p.0[0] == 255)
                    .map(|(x, y, _)| (x, y))
                    .unwrap();
                let [u, v] = turn.point(centre);
                let at = [
                    (x as f32 + 0.5) / turned.width() as f32,
                    (y as f32 + 0.5) / turned.height() as f32,
                ];
                assert!(
                    (u - at[0]).abs() < 1e-6 && (v - at[1]).abs() < 1e-6,
                    "{turn:?}: {:?} {at:?}",
                    [u, v]
                );
            }
        }
    }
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
            source: Source::Stored(stored.into()),
            center: [0.5, 0.5],
            size: [100, 50],
            scale: 1.,
            display: DisplayProfile::default(),
            release: 0,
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
        regions.request(photo, &path, &Source::File, [0.5, 0.5], [400, 200], 0.25);
        regions.request_lens(
            photo,
            &path,
            &Source::File,
            [0.25, 0.5],
            [60, 60],
            usize::MAX,
        );
        regions.wait();
        let size = |r: &Option<(RgbBuffer, [f32; 4])>| r.as_ref().map(|(b, _)| b.size());
        assert_eq!(size(&regions.region), Some([100, 50]));
        assert_eq!(size(&regions.lens), Some([60, 60]));
        // The lens moves: the view's region stays.
        regions.request_lens(
            photo,
            &path,
            &Source::File,
            [0.75, 0.5],
            [60, 60],
            usize::MAX,
        );
        assert!(!regions.pending());
        regions.wait();
        assert_eq!(size(&regions.region), Some([100, 50]));
        let (_, rect) = regions.lens.as_ref().unwrap();
        assert!((rect[0] + rect[2] / 2. - 0.75).abs() < 0.01);
        regions.release_lens();
        assert!(regions.lens.is_none() && regions.region.is_some());
        regions.request_lens(
            photo,
            &path,
            &Source::File,
            [0.5, 0.5],
            [60, 60],
            usize::MAX,
        );
        regions.release();
        assert!(!regions.holds());
    }

    /// A photo is loading until its first region is in. A pan waits for the
    /// next one with the last still drawn, and is not loading again; another
    /// photo is.
    #[test]
    fn a_pan_waits_for_its_pixels_without_loading_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        image::RgbImage::new(400, 200).save(&path).unwrap();
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let request = |regions: &mut Regions, photo, x| {
            regions.request(PhotoId(photo), &path, &Source::File, [x, 0.5], [60, 60], 1.);
        };
        request(&mut regions, 1, 0.25);
        assert!(regions.loading());
        regions.wait();
        assert!(!regions.loading());
        request(&mut regions, 1, 0.75);
        assert!(regions.pending() && !regions.loading());
        request(&mut regions, 2, 0.75);
        assert!(regions.loading());
    }

    /// A file saved again is decoded again once its regions are released,
    /// though the release itself never reached the worker: a request in the
    /// same frame can take its place.
    #[test]
    fn a_file_saved_again_is_decoded_again_after_a_release() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        let cache = crate::catalog::preview_cache::Previews::new(dir.path().join("p.sqlite3"));
        let save = |red| {
            image::RgbImage::from_pixel(16, 16, image::Rgb([red, 0, 0]))
                .save(&path)
                .unwrap();
        };
        let mut held = None;
        let mut red = |release| {
            let job = RegionJob {
                ticket: 1,
                lane: Lane::View,
                path: path.clone(),
                source: Source::File,
                center: [0.5, 0.5],
                size: [4, 4],
                scale: 1.,
                display: DisplayProfile::default(),
                release,
                cancel: Default::default(),
            };
            region(&job, &mut held, &cache)
                .unwrap()
                .image
                .get_pixel(0, 0)[0]
        };
        save(200);
        assert_eq!(red(0), 200);
        save(50);
        assert_eq!(red(0), 200, "kept decoded while it is panned");
        assert_eq!(red(1), 50);
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let before = regions.releases;
        regions.release();
        assert_ne!(regions.releases, before);
    }

    /// While a pan asks for one region after another, each that is cut is
    /// shown, so the view sharpens as it goes. It waits for the latest, and
    /// neither one older than what is shown nor one asked for before a
    /// release or a change of display is taken.
    #[test]
    fn a_pan_shows_the_regions_cut_on_its_way() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("never-read.png");
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let ask = |regions: &mut Regions, x| {
            let photo = PhotoId(1);
            regions.request(photo, &path, &Source::File, [x, 0.5], [8, 8], 1.);
            regions.asked[Lane::View as usize].ticket
        };
        let done = |ticket, x| Done {
            ticket,
            lane: Lane::View,
            result: Ok(Region {
                image: image::RgbImage::new(8, 8),
                rect: [x, 0., 0.5, 0.5],
                full: [160, 160],
            }),
        };
        let at = |regions: &Regions| regions.region.as_ref().map(|(_, rect)| rect[0]);
        let [first, second, third] = [0.2, 0.4, 0.6].map(|x| ask(&mut regions, x));
        regions.receive(done(first, 0.2));
        assert_eq!((at(&regions), regions.pending()), (Some(0.2), true));
        // One that fails on the way is not the view's error.
        regions.receive(Done {
            result: Err("too late".to_owned()),
            ..done(second, 0.4)
        });
        assert_eq!((at(&regions), regions.error.is_none()), (Some(0.2), true));
        regions.receive(done(third, 0.6));
        assert_eq!((at(&regions), regions.pending()), (Some(0.6), false));
        regions.receive(done(second, 0.4));
        assert_eq!(at(&regions), Some(0.6));
        let late = ask(&mut regions, 0.8);
        regions.release();
        regions.receive(done(late, 0.8));
        assert_eq!(at(&regions), None);
        let late = ask(&mut regions, 0.2);
        ask(&mut regions, 0.4);
        regions.asked.iter_mut().for_each(Asked::forget);
        regions.receive(done(late, 0.2));
        assert_eq!(at(&regions), None);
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
        regions.request(photo, &path, &Source::File, [0.5, 0.5], [16, 16], 1.);
        regions.wait();
        assert_eq!(regions.full, Some([64, 32]));
        regions.request(
            photo,
            &path,
            &Source::Stored("edit".into()),
            [0.5, 0.5],
            [16, 16],
            1.,
        );
        assert!(regions.pending());
        assert_eq!((regions.full, regions.region.is_some()), (None, false));
    }

    /// A RAW's camera preview stands in, at its own size and turned as its
    /// edit turns the photo; the same photo's 1:1 preview, once stored,
    /// replaces it, and the camera preview's size is not taken for the 1:1
    /// preview's.
    #[test]
    fn a_raw_s_camera_preview_stands_in_until_its_one_to_one_preview_is_stored() {
        use crate::environment::preview_reads::fixture;
        let dir = tempfile::tempdir().unwrap();
        // Red along the top, so the turn can be seen.
        let preview = image::RgbImage::from_fn(720, 480, |_, y| {
            image::Rgb(if y < 100 {
                [230, 20, 20]
            } else {
                [20, 20, 230]
            })
        });
        let path = fixture::with_previews(dir.path(), &[preview], None);
        let cache = dir.path().join("previews.sqlite3");
        let previews = crate::catalog::preview_cache::Previews::new(&cache);
        let mut regions = Regions::with_previews(crate::app::shell::host::noop_wake(), previews);
        let photo = PhotoId(1);
        let turned = Source::Embedded(Turn {
            quarters: 1,
            ..Turn::default()
        });
        regions.request_lens(photo, &path, &turned, [0.5, 0.5], [40, 40], usize::MAX);
        regions.wait();
        assert!(regions.reads(photo, &path, &turned));
        assert_eq!(regions.full, Some([480, 720]));
        // Turned a quarter clockwise, the red top is on the right.
        let left = regions
            .lens
            .as_ref()
            .expect("the camera preview's pixels")
            .0
            .pixels()[0];
        regions.request_lens(photo, &path, &turned, [0.95, 0.5], [40, 40], usize::MAX);
        regions.wait();
        let (right, _) = regions.lens.as_ref().unwrap();
        assert!(
            right.pixels()[0] > 150 && left < 100,
            "{left} then {}",
            right.pixels()[0]
        );

        let full = image::RgbImage::from_fn(3000, 2000, |_, _| image::Rgb([90, 90, 90]));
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
        let stored = Source::Stored("edit".into());
        regions.request_lens(photo, &path, &stored, [0.5, 0.5], [40, 40], usize::MAX);
        assert_eq!((regions.full, regions.lens.is_some()), (None, false));
        regions.wait();
        assert!(regions.reads(photo, &path, &stored));
        assert_eq!(regions.full, Some([3000, 2000]));
    }

    /// A camera preview's pixels that come in after the photo, or its edit's
    /// turn, changed are dropped: they were read for what is no longer shown.
    #[test]
    fn a_stale_camera_preview_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("never-read.dng");
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let upright = Source::Embedded(Turn::default());
        let read = || {
            Ok(Region {
                image: image::RgbImage::new(8, 8),
                rect: [0., 0., 0.5, 0.5],
                full: [16, 16],
            })
        };
        let stale = |regions: &mut Regions| {
            let ticket = regions.asked[Lane::Lens as usize].ticket;
            move || Done {
                ticket,
                lane: Lane::Lens,
                result: read(),
            }
        };
        // The edit turned the photo meanwhile.
        regions.request_lens(PhotoId(1), &path, &upright, [0.5, 0.5], [8, 8], usize::MAX);
        let late = stale(&mut regions);
        let turned = Source::Embedded(Turn {
            quarters: 3,
            ..Turn::default()
        });
        regions.request_lens(PhotoId(1), &path, &turned, [0.5, 0.5], [8, 8], usize::MAX);
        regions.receive(late());
        assert_eq!((regions.full, regions.lens.is_some()), (None, false));
        // Another photo took its place.
        let late = stale(&mut regions);
        regions.request_lens(PhotoId(2), &path, &turned, [0.5, 0.5], [8, 8], usize::MAX);
        regions.receive(late());
        assert_eq!((regions.full, regions.lens.is_some()), (None, false));
        // Its 1:1 preview was stored meanwhile.
        let late = stale(&mut regions);
        regions.request_lens(
            PhotoId(2),
            &path,
            &Source::Stored("edit".into()),
            [0.5, 0.5],
            [8, 8],
            usize::MAX,
        );
        regions.receive(late());
        assert_eq!((regions.full, regions.lens.is_some()), (None, false));
    }

    /// Released, a photo forgets the size and error read for it, which a
    /// file saved again in place may no longer have.
    #[test]
    fn released_regions_forget_the_size_and_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        image::RgbImage::new(64, 32).save(&path).unwrap();
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        regions.request(PhotoId(1), &path, &Source::File, [0.5, 0.5], [16, 16], 1.);
        regions.wait();
        regions.release();
        assert_eq!(regions.full, None);
        regions.request(
            PhotoId(2),
            &dir.path().join("gone.png"),
            &Source::File,
            [0.5, 0.5],
            [16, 16],
            1.,
        );
        regions.wait();
        assert!(regions.error.is_some());
        regions.release();
        assert_eq!(regions.error, None);
    }

    /// A lens region larger than the GPU's largest texture is shrunk in the
    /// background to fit it, still covering the pixels asked for, so the UI
    /// thread only uploads it.
    #[test]
    fn a_lens_region_past_the_largest_texture_is_shrunk_by_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        image::RgbImage::from_pixel(200, 100, image::Rgb([0, 200, 0]))
            .save(&path)
            .unwrap();
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let photo = PhotoId(1);
        regions.request_lens(photo, &path, &Source::File, [0.5, 0.5], [160, 80], 40);
        regions.wait();
        let (buffer, rect) = regions.lens.as_ref().expect("the lens's pixels");
        assert_eq!(buffer.size(), [40, 20]);
        assert_eq!(*rect, [0.1, 0.1, 0.8, 0.8]);
        // Within the limit, it is read at 1:1.
        regions.request_lens(photo, &path, &Source::File, [0.5, 0.5], [30, 20], 40);
        regions.wait();
        let (buffer, _) = regions.lens.as_ref().expect("the lens's pixels");
        assert_eq!(buffer.size(), [30, 20]);
    }

    /// A photo id given to another file, as after the photo that had it was
    /// removed, reads the new file, not what was read of the old one.
    #[test]
    fn an_id_given_to_another_file_reads_that_file() {
        let dir = tempfile::tempdir().unwrap();
        let (red, blue) = (dir.path().join("red.png"), dir.path().join("blue.png"));
        image::RgbImage::from_pixel(64, 32, image::Rgb([255, 0, 0]))
            .save(&red)
            .unwrap();
        image::RgbImage::from_pixel(128, 96, image::Rgb([0, 0, 255]))
            .save(&blue)
            .unwrap();
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let photo = PhotoId(1);
        regions.request_lens(photo, &red, &Source::File, [0.5, 0.5], [8, 8], usize::MAX);
        regions.wait();
        assert_eq!(regions.full, Some([64, 32]));
        regions.request_lens(photo, &blue, &Source::File, [0.5, 0.5], [8, 8], usize::MAX);
        assert_eq!(regions.full, None);
        regions.wait();
        assert_eq!(regions.full, Some([128, 96]));
        let (buffer, _) = regions.lens.as_ref().expect("the lens's pixels");
        let [r, _, b] = [0, 1, 2].map(|c| buffer.pixels()[c]);
        assert!(b > 200 && r < 50, "{r} {b}");
    }

    /// A lens that can't read even the photo's size says so, rather than
    /// waiting for a size that won't come; it reads again once released, or
    /// for another photo.
    #[test]
    fn a_lens_that_cannot_read_the_size_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("damaged.jpg");
        std::fs::write(&path, b"not a jpeg").unwrap();
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let photo = PhotoId(1);
        regions.request_lens(photo, &path, &Source::File, [0.5, 0.5], [1, 1], usize::MAX);
        regions.wait();
        assert!(regions.lens_unreadable(photo, &path, &Source::File));
        assert!(!regions.lens_unreadable(PhotoId(2), &path, &Source::File));
        // Mended and released, it reads again.
        image::RgbImage::new(64, 32)
            .save_with_format(&path, image::ImageFormat::Jpeg)
            .unwrap();
        regions.request_lens(photo, &path, &Source::File, [0.5, 0.5], [1, 1], usize::MAX);
        assert!(
            regions.lens_unreadable(photo, &path, &Source::File),
            "not asked again"
        );
        regions.release();
        assert!(!regions.lens_unreadable(photo, &path, &Source::File));
        regions.request_lens(photo, &path, &Source::File, [0.5, 0.5], [1, 1], usize::MAX);
        regions.wait();
        assert_eq!(regions.full, Some([64, 32]));
        assert!(!regions.lens_unreadable(photo, &path, &Source::File));
    }

    /// The view's error is the view's own: the lens reading its pixels does
    /// not clear it, and the lens failing does not set it.
    #[test]
    fn the_lens_neither_clears_nor_sets_the_views_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("never-read.png");
        let mut regions = Regions::new(crate::app::shell::host::noop_wake());
        let photo = PhotoId(1);
        regions.request(photo, &path, &Source::File, [0.5, 0.5], [16, 16], 1.);
        regions.request_lens(photo, &path, &Source::File, [0.5, 0.5], [8, 8], usize::MAX);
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

        regions.request(photo, &path, &Source::File, [0.25, 0.25], [16, 16], 1.);
        regions.request_lens(
            photo,
            &path,
            &Source::File,
            [0.25, 0.25],
            [8, 8],
            usize::MAX,
        );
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
        regions.request_lens(photo, &path, &Source::File, [0.5, 0.5], [8, 8], usize::MAX);
        regions.release();
        regions.request(photo, &path, &Source::File, [0.5, 0.5], [16, 16], 1.);
        let queued = regions.worker.submit_to(Lane::Lens as usize, None);
        assert!(
            matches!(queued, Some(Some(ref job)) if job.cancel.load(Ordering::Relaxed)),
            "the lens's lane holds only its cancelled job, not a release"
        );
        drop(go_tx);
    }
}
