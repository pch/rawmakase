//! Screen previews: a photo rendered with its edit at the size a view shows
//! it, for the views that show more than one photo large (Compare and
//! Survey). The grid's 640 px previews stand in until they are ready.
//!
//! Renders run on two threads, newest request first, so both photos of a
//! comparison come in together; a request no longer shown is skipped. The
//! results are kept as textures, a few at a time, oldest dropped first.
use super::previews::render::{Within, develop_for_preview_with_ai, develop_quickly};
use super::previews::source::EditSource;
use super::thumbnails;
use crate::app::image_buffer::RgbBuffer;
use crate::app::preferences::display_profile::DisplayProfile;
use crate::catalog::{Photo, PhotoId};
use rawmakase_cancel::Cancel;
use rawmakase_decode::ai::cache::AiCache;
use rawmakase_decode::ai::upscale_cache::UpscaleCache;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
};

/// Textures kept besides the ones shown: two comparisons' worth.
const KEPT: usize = 4;
const THREADS: usize = 2;

/// A preview as asked for: photo, file (photo ids can be reused), the size in
/// pixels of the place it is fitted in, and the edit's stamp, so an edit saved
/// anywhere renders it again.
///
/// The preview is made at exactly the size it is drawn at, so it is drawn one
/// texel to one screen pixel: shrunk by the GPU's linear filtering, it would
/// look soft.
pub type Key = (PhotoId, PathBuf, [u32; 2], u64);
/// A [`Key`] without the view's size.
type Failure = (PhotoId, PathBuf, u64);
fn failure(key: &Key) -> Failure {
    (key.0, key.1.clone(), key.3)
}
/// Renders a preview fitted in a view of the size given, giving up once the
/// flag is set.
type Render = fn(
    &Path,
    &crate::libraries::Libraries,
    [u32; 2],
    Option<&EditSource>,
    Cancel<'_>,
) -> anyhow::Result<image::RgbImage>;

struct Job {
    key: Key,
    /// Matches the result to this request, not to an earlier one for the
    /// same key, such as one made before a retry.
    ticket: u64,
    edit: Option<EditSource>,
    /// The monitor profile the preview is converted to.
    display: DisplayProfile,
}
struct Done {
    key: Key,
    ticket: u64,
    outcome: Outcome,
}
enum Outcome {
    Ready(image::RgbImage),
    Failed(String),
    /// No longer shown when its turn came; asked for again if shown.
    Skipped,
}
#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    closed: bool,
}
/// The workers' queue, and the flag that cancels the renders under way once it closes.
#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    cancel: AtomicBool,
    /// Where AI Denoise's finished results are; none until the app sets it.
    ai: Mutex<Option<AiCache>>,
    /// Where AI Upscale's finished results are; none until the app sets it.
    ai_upscale: Mutex<Option<UpscaleCache>>,
    /// What photos are opened with: the editor's libraries, given as the
    /// Library is made.
    libraries: Mutex<crate::libraries::Libraries>,
}

/// Independent screen-preview consumer whose active demand is unioned with
/// every other active consumer by [`ScreenPreviews`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenSlot {
    Compare,
    Survey,
}

impl ScreenSlot {
    pub const COUNT: usize = 2;
    pub const ALL: [Self; Self::COUNT] = [Self::Compare, Self::Survey];
    pub const fn index(self) -> usize {
        match self {
            Self::Compare => 0,
            Self::Survey => 1,
        }
    }
}

/// What a view can draw for a photo.
pub enum Shown<'a> {
    Ready(Key, &'a mut RgbBuffer),
    Loading,
    /// Failed; why is said in the top bar (`take_failures`).
    Failed,
}

pub struct ScreenPreviews {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    results: Receiver<Done>,
    /// Union of previews demanded across all active consumer slots; workers
    /// skip anything outside it.
    wanted: Arc<Mutex<HashSet<Key>>>,
    /// Committed demand per consumer slot.
    slots: [HashSet<Key>; ScreenSlot::COUNT],
    /// In-flight pass accumulators between [`Self::begin_slot`] and
    /// [`Self::commit_slot`].
    staging: [Option<HashSet<Key>>; ScreenSlot::COUNT],
    /// Requests on their way, by the ticket of the latest.
    pending: HashMap<Key, u64>,
    next_ticket: u64,
    /// Failed previews, each with why until it is shown and that is said.
    /// Kept by photo, file and edit stamp, whatever the view's size: a
    /// window resized over a photo that can't be rendered neither renders it
    /// again at each size nor keeps a failure for each.
    failed: HashMap<Failure, Option<String>>,
    /// Why previews shown since the Library last asked failed, for the top
    /// bar.
    to_say: Vec<String>,
    images: HashMap<Key, RgbBuffer>,
    order: VecDeque<Key>,
    revision: u64,
    display: DisplayProfile,
}
impl ScreenPreviews {
    pub fn new(wake: crate::app::shell::host::Wake) -> Self {
        Self::with(wake, render)
    }
    /// Previews of edits with AI Denoise render from the finished results in `cache`.
    pub fn set_ai_cache(&self, cache: &AiCache) {
        *self.shared.ai.lock().unwrap() = Some(cache.clone());
    }
    /// Previews of edits with AI Upscale render from the finished results in `cache`.
    pub fn set_ai_upscale_cache(&self, cache: &UpscaleCache) {
        *self.shared.ai_upscale.lock().unwrap() = Some(cache.clone());
    }
    /// Photos are opened with `libraries` from now on.
    pub fn set_libraries(&self, libraries: &crate::libraries::Libraries) {
        *self.shared.libraries.lock().unwrap() = libraries.clone();
    }
    fn with(wake: crate::app::shell::host::Wake, render: Render) -> Self {
        let shared: Arc<Shared> = Default::default();
        let wanted: Arc<Mutex<HashSet<Key>>> = Default::default();
        let (tx, results) = channel();
        let threads = (0..THREADS)
            .map(|_| {
                let (shared, wanted, tx, wake) =
                    (shared.clone(), wanted.clone(), tx.clone(), wake.clone());
                std::thread::spawn(move || work(&shared, &wanted, &tx, &wake, render))
            })
            .collect();
        Self {
            shared,
            threads,
            results,
            wanted,
            slots: std::array::from_fn(|_| HashSet::new()),
            staging: std::array::from_fn(|_| None),
            pending: HashMap::new(),
            next_ticket: 0,
            failed: HashMap::new(),
            to_say: Vec::new(),
            images: HashMap::new(),
            order: VecDeque::new(),
            revision: 0,
            display: DisplayProfile::default(),
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn has_image_gen(&self, key: &Key, generation: u64) -> bool {
        self.images
            .get(key)
            .is_some_and(|b| b.generation() == generation)
    }
    /// `photo` fitted in a view `view` pixels in size, with the edit `stamp`
    /// identifies (see `Catalog::edit_stamp`), asked for under consumer `slot`
    /// unless it is ready, failed or on its way; `edit` is looked up only when
    /// it is asked for. Until it is ready, one of the same edit made for a view
    /// of another size, as before the window was resized, stands in.
    pub fn get_in(
        &mut self,
        slot: ScreenSlot,
        photo: &Photo,
        view: [u32; 2],
        stamp: u64,
        edit: impl FnOnce() -> Option<EditSource>,
    ) -> Shown<'_> {
        let key = (photo.id, photo.path.clone(), view, stamp);
        let idx = slot.index();
        if let Some(staging) = &mut self.staging[idx] {
            staging.insert(key.clone());
        } else {
            self.slots[idx].insert(key.clone());
        }
        // Preserve one-frame-lag compensation: keep the key live in `wanted`
        // immediately so a worker picking it up before `commit_slot` never
        // skips it.
        self.wanted.lock().unwrap().insert(key.clone());
        if !self.images.contains_key(&key)
            && !self.failed.contains_key(&failure(&key))
            && !self.pending.contains_key(&key)
        {
            self.next_ticket += 1;
            self.pending.insert(key.clone(), self.next_ticket);
            self.shared.queue.lock().unwrap().jobs.push(Job {
                key: key.clone(),
                ticket: self.next_ticket,
                edit: edit(),
                display: self.display.clone(),
            });
            self.shared.ready.notify_one();
        }
        let failed = if self.images.contains_key(&key) {
            // Kept longest: the previews in use.
            self.order.retain(|k| *k != key);
            self.order.push_back(key.clone());
            false
        } else if let Some(why) = self.failed.get_mut(&failure(&key)) {
            // Said when shown, so a photo no longer in view says nothing.
            self.to_say.extend(why.take());
            true
        } else {
            false
        };
        // The newest of this edit made for another size stands in, also for
        // one that failed: the failure is said, and the photo still shows.
        let shown = if self.images.contains_key(&key) {
            Some(key)
        } else {
            self.order
                .iter()
                .rev()
                .find(|k| k.0 == key.0 && k.1 == key.1 && k.3 == key.3)
                .cloned()
                .inspect(|stand_in| {
                    // Kept while it is shown, as the preview asked for is.
                    match &mut self.staging[idx] {
                        Some(staging) => staging.insert(stand_in.clone()),
                        None => self.slots[idx].insert(stand_in.clone()),
                    };
                })
        };
        match shown.and_then(|k| self.images.get_mut(&k).map(|image| (k, image))) {
            Some((k, image)) => Shown::Ready(k, image),
            None if failed => Shown::Failed,
            None => Shown::Loading,
        }
    }
    /// Why the previews shown since last asked failed, each once, for the
    /// top bar.
    pub fn take_failures(&mut self) -> Vec<String> {
        std::mem::take(&mut self.to_say)
    }
    pub fn poll(&mut self) {
        loop {
            let Done {
                key,
                ticket,
                outcome,
            } = match self.results.try_recv() {
                Ok(done) => done,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.pending.clear();
                    break;
                }
            };
            // Asked for before its edit changed: a newer request is coming.
            if self.pending.get(&key) != Some(&ticket) {
                continue;
            }
            self.pending.remove(&key);
            match outcome {
                Outcome::Ready(image) => {
                    // The oldest go first, but never one still shown, so a
                    // survey of many photos is not rendered over and over.
                    let shown = self.wanted.lock().unwrap().clone();
                    while self.images.len() >= KEPT + shown.len() {
                        let Some(at) = self
                            .order
                            .iter()
                            .position(|k| !shown.contains(k) && !self.is_demanded(k))
                        else {
                            break;
                        };
                        let old = self.order.remove(at).unwrap();
                        self.images.remove(&old);
                    }
                    let buf = RgbBuffer::from_owned_rgb_image(image);
                    self.order.push_back(key.clone());
                    self.images.insert(key, buf);
                    self.revision += 1;
                }
                Outcome::Failed(error) => {
                    // Another size of it may have failed first and been said.
                    self.failed.entry(failure(&key)).or_insert(Some(error));
                }
                Outcome::Skipped => {}
            }
        }
    }
    /// Whether any currently demanded Compare/Survey screen preview render is
    /// in flight.
    pub(crate) fn has_pending_visible(&self) -> bool {
        self.pending.keys().any(|key| self.is_demanded(key))
    }
    fn is_demanded(&self, key: &Key) -> bool {
        self.slots.iter().any(|s| s.contains(key))
            || self.staging.iter().flatten().any(|s| s.contains(key))
    }
    /// Begins collecting a fresh pass of screen-preview demand for `slot`.
    pub fn begin_slot(&mut self, slot: ScreenSlot) {
        self.staging[slot.index()] = Some(HashSet::new());
    }
    /// Commits `slot`'s staged demand and republishes the union across slots.
    pub fn commit_slot(&mut self, slot: ScreenSlot) {
        self.slots[slot.index()] = self.staging[slot.index()].take().unwrap_or_default();
        self.recompute_wanted();
    }
    /// Clears `slot`'s active and staged demand without disturbing other slots.
    pub fn clear_slot(&mut self, slot: ScreenSlot) {
        let idx = slot.index();
        if self.slots[idx].is_empty() && self.staging[idx].is_none() {
            return;
        }
        self.slots[idx].clear();
        self.staging[idx] = None;
        self.recompute_wanted();
    }
    /// Republishes the union of every slot's demand, and drops the queued
    /// jobs outside it, so a window resized frame by frame does not leave a
    /// backlog of sizes no longer shown ahead of the ones that are. A job
    /// dropped is no longer on its way: asked for again, it is queued afresh.
    fn recompute_wanted(&mut self) {
        let mut union = HashSet::new();
        for slot in &self.slots {
            union.extend(slot.iter().cloned());
        }
        for staging in self.staging.iter().flatten() {
            union.extend(staging.iter().cloned());
        }
        let mut queue = self.shared.queue.lock().unwrap();
        queue.jobs.retain(|job| {
            let keep = union.contains(&job.key);
            if !keep && self.pending.get(&job.key) == Some(&job.ticket) {
                self.pending.remove(&job.key);
            }
            keep
        });
        drop(queue);
        *self.wanted.lock().unwrap() = union;
    }
    /// Lets previews that failed be asked for again, e.g. once their
    /// originals are back online.
    pub fn retry_failed(&mut self) {
        self.failed.clear();
        // Renders on their way may fail as these did: asked for afresh.
        self.pending.clear();
    }
    /// Forgets every preview, e.g. as the raw defaults changed; renders on
    /// their way are dropped when they arrive.
    pub fn clear(&mut self) {
        if !self.images.is_empty() {
            self.images.clear();
            self.revision += 1;
        }
        self.order.clear();
        self.failed.clear();
        self.pending.clear();
    }
    /// Converts to `display` from now on: every preview is made again, and
    /// the ones on their way, converted for the old one, are dropped.
    pub fn set_display(&mut self, display: DisplayProfile) {
        if self.display != display {
            self.display = display;
            self.clear();
        }
    }
    /// Forgets `id`'s previews, as it was removed.
    pub fn forget(&mut self, id: PhotoId) {
        let before = self.images.len();
        self.images.retain(|key, _| key.0 != id);
        if self.images.len() != before {
            self.revision += 1;
        }
        self.order.retain(|key| key.0 != id);
        self.failed.retain(|key, _| key.0 != id);
        self.pending.retain(|key, _| key.0 != id);
        let mut removed = false;
        for slot in &mut self.slots {
            let n = slot.len();
            slot.retain(|key| key.0 != id);
            removed |= slot.len() != n;
        }
        for staging in self.staging.iter_mut().flatten() {
            let n = staging.len();
            staging.retain(|key| key.0 != id);
            removed |= staging.len() != n;
        }
        if removed {
            self.recompute_wanted();
        }
    }
    /// Every photo currently held, pending, or failed in screen previews.
    pub(crate) fn tracked_ids(&self) -> Vec<PhotoId> {
        let mut ids: HashSet<PhotoId> = HashSet::new();
        ids.extend(self.images.keys().map(|k| k.0));
        ids.extend(self.pending.keys().map(|k| k.0));
        ids.extend(self.failed.keys().map(|k| k.0));
        ids.into_iter().collect()
    }
    #[cfg(test)]
    fn get(
        &mut self,
        photo: &Photo,
        view: [u32; 2],
        stamp: u64,
        edit: impl FnOnce() -> Option<EditSource>,
    ) -> Shown<'_> {
        self.get_in(ScreenSlot::Compare, photo, view, stamp, edit)
    }
    /// Whether any preview asked for is still on its way.
    #[cfg(any(test, feature = "test-support"))]
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn wait(&mut self) {
        let started = std::time::Instant::now();
        while !self.pending.is_empty() && started.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll();
        }
    }
}
impl ScreenPreviews {
    /// Ends the workers, cancelling the renders under way, and drops their results;
    /// the workers are then waited for at exit.
    pub fn close(&mut self) -> Vec<crate::app::task::lifecycle::Stopping> {
        self.shut();
        self.results = channel().1;
        self.threads
            .drain(..)
            .map(|thread| crate::app::task::lifecycle::Stopping::new(Some(thread)))
            .collect()
    }
    fn shut(&self) {
        self.shared.queue.lock().unwrap().closed = true;
        self.shared.cancel.store(true, Ordering::Relaxed);
        self.shared.ready.notify_all();
    }
}
impl Drop for ScreenPreviews {
    fn drop(&mut self) {
        self.shut();
    }
}

/// A worker thread: renders the newest job still wanted, until closed.
fn work(
    shared: &Shared,
    wanted: &Mutex<HashSet<Key>>,
    results: &Sender<Done>,
    wake: &crate::app::shell::host::Wake,
    render: Render,
) {
    loop {
        let job = {
            let mut queue = shared.queue.lock().unwrap();
            while queue.jobs.is_empty() && !queue.closed {
                queue = shared.ready.wait(queue).unwrap();
            }
            if queue.closed {
                return;
            }
            queue.jobs.pop().unwrap()
        };
        let Job {
            key,
            ticket,
            edit,
            display,
        } = job;
        let outcome = if !wanted.lock().unwrap().contains(&key) {
            Outcome::Skipped
        } else {
            let ai = shared.ai.lock().unwrap().clone();
            let ai_upscale = shared.ai_upscale.lock().unwrap().clone();
            let libraries = shared.libraries.lock().unwrap().clone();
            let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match (&edit, ai.is_some() || ai_upscale.is_some()) {
                    // As the Library's edited previews: from a finished result, else plain.
                    (Some(source), true) if source.renders_ai() => develop_for_preview_with_ai(
                        &key.1,
                        &libraries,
                        source,
                        Within::View(key.2),
                        ai.as_ref(),
                        ai_upscale.as_ref(),
                        Cancel::new(&shared.cancel),
                    )
                    .map(|(image, _)| image),
                    _ => render(
                        &key.1,
                        &libraries,
                        key.2,
                        edit.as_ref(),
                        Cancel::new(&shared.cancel),
                    ),
                }
            }));
            match rendered {
                Ok(Ok(mut image)) => {
                    display.convert(&mut image);
                    Outcome::Ready(image)
                }
                Ok(Err(e)) => Outcome::Failed(format!("{e:#}")),
                Err(_) => Outcome::Failed("The preview could not be rendered".into()),
            }
        };
        let done = Done {
            key,
            ticket,
            outcome,
        };
        if results.send(done).is_err() {
            return;
        }
        wake();
    }
}

/// `image` shrunk, where it is larger, to fit a view `view` pixels in size, as
/// a Fit render is sized ([`crate::develop::quality::fit_edge`]).
fn fitted(image: image::RgbImage, view: [u32; 2]) -> image::RgbImage {
    let (width, height) = image.dimensions();
    let edge = crate::develop::quality::fit_edge(width, height, view);
    if width.max(height) <= edge {
        return image;
    }
    thumbnails::downscale(&image, edge)
}

/// `path` fitted in a view `view` pixels in size: developed with its edit (or,
/// for a RAW, the defaults Develop opens it with) by [`develop_quickly`], at the
/// size its crop fits the view at; a JPEG, TIFF or PNG without an edit as it is, which its defaults reproduce,
/// decoded small where its format allows, as its thumbnail is
/// ([`crate::raster::decode_reaching`]). An edit with AI Denoise renders from a
/// finished result instead (see `work`).
fn render(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    view: [u32; 2],
    edit: Option<&EditSource>,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    let edited = matches!(
        edit,
        Some(EditSource::Recipe(_) | EditSource::Unreadable(_) | EditSource::Lightroom(..))
    );
    if !edited && !crate::storage::is_raw(path) {
        let edge = view[0].max(view[1]);
        let image = if let Some(EditSource::Defaults(_, Some(target))) = edit {
            thumbnails::oriented(path, *target, edge)?
        } else {
            crate::raster::decode_reaching(path, edge)?
        };
        return Ok(fitted(image, view));
    }
    develop_quickly(path, libraries, edit, Within::View(view), cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited_jpeg(path: &Path) -> anyhow::Result<EditSource> {
        image::RgbImage::from_pixel(64, 48, image::Rgb([60, 60, 60])).save(path)?;
        let m = crate::camera_data::Metadata {
            source: crate::camera_data::Source::Rendered,
            ..Default::default()
        };
        let recipe = crate::model::recipe::Recipe {
            exposure: 1.,
            ..crate::model::recipe::Recipe::for_rendered(&m)
        };
        Ok(EditSource::saved(recipe))
    }

    #[test]
    fn a_jpeg_shows_with_its_edit_and_as_it_is_without() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("photo.jpg");
        let edit = edited_jpeg(&path)?;
        let cancel = AtomicBool::new(false);
        let edited = render(
            &path,
            &crate::libraries::Libraries::default(),
            [64, 64],
            Some(&edit),
            Cancel::new(&cancel),
        )?;
        assert!(
            edited.pixels().all(|p| p.0[1] > 75),
            "{:?}",
            edited.get_pixel(0, 0)
        );
        let unedited = render(
            &path,
            &crate::libraries::Libraries::default(),
            [64, 64],
            None,
            Cancel::new(&cancel),
        )?;
        assert!(unedited.pixels().all(|p| p.0[1].abs_diff(60) <= 2));
        Ok(())
    }

    #[test]
    fn screen_uses_catalog_orientation_with_and_without_lightroom_settings() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("photo.png");
        image::RgbImage::from_fn(64, 48, |x, _| {
            image::Rgb([if x < 32 { 20 } else { 210 }; 3])
        })
        .save(&path)?;
        let libraries = crate::libraries::Libraries::default();
        let target = crate::lr_develop::orientation("DA");
        for source in [
            EditSource::Defaults(Default::default(), target),
            EditSource::Lightroom(
                "s = { Exposure2012 = 0.1 }".into(),
                target,
                crate::model::hdr::SdrRenditionMode::HdrOff,
            ),
        ] {
            let image = render(&path, &libraries, [64, 64], Some(&source), Cancel::NEVER)?;
            assert_eq!(image.dimensions(), (48, 64));
            assert!(image.get_pixel(24, 8)[0] > image.get_pixel(24, 56)[0]);
        }
        Ok(())
    }

    /// An unedited JPEG shows as its thumbnail does, decoded small: the same
    /// pixels as `thumbnail::within` at the size shown.
    #[test]
    fn an_unedited_jpeg_shows_as_its_thumbnail() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("photo.jpg");
        image::RgbImage::from_fn(1200, 800, |x, y| {
            image::Rgb([(x / 5) as u8, (y / 4) as u8, ((x + y) / 8) as u8])
        })
        .save(&path)?;
        let cancel = AtomicBool::new(false);
        let shown = render(
            &path,
            &crate::libraries::Libraries::default(),
            [240, 240],
            None,
            Cancel::new(&cancel),
        )?;
        assert_eq!(shown, crate::thumbnail::within(&path, 240)?);
        Ok(())
    }

    fn photo(id: PhotoId, path: &Path) -> Photo {
        Photo {
            id,
            path: path.into(),
            ..Default::default()
        }
    }

    #[test]
    fn previews_render_at_the_size_shown_and_are_kept() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("a.png");
        image::RgbImage::new(3000, 2000).save(&path)?;
        let mut screen = ScreenPreviews::new(crate::app::shell::host::noop_wake());
        let a = photo(PhotoId(1), &path);
        assert!(matches!(
            screen.get(&a, [900, 500], 0, || None),
            Shown::Loading
        ));
        screen.wait();
        // Fitted in the view exactly, as a Fit render is: its height fills it.
        match screen.get(&a, [900, 500], 0, || None) {
            Shown::Ready(_, buffer) => assert_eq!(buffer.usize_size(), [750, 500]),
            _ => panic!("not rendered"),
        }
        // Forgetting the photo renders it again.
        screen.forget(PhotoId(1));
        assert!(matches!(
            screen.get(&a, [900, 500], 0, || None),
            Shown::Loading
        ));
        Ok(())
    }

    /// A RAW or an edited photo is fitted by its crop, which may be of
    /// another shape than the photo: a square crop of a 3:2 photo fills a
    /// wide view's height.
    #[test]
    fn an_edited_photo_is_fitted_by_its_crop() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("photo.jpg");
        image::RgbImage::from_pixel(1200, 800, image::Rgb([60, 60, 60])).save(&path)?;
        let m = crate::camera_data::Metadata {
            source: crate::camera_data::Source::Rendered,
            ..Default::default()
        };
        let mut recipe = crate::model::recipe::Recipe::for_rendered(&m);
        // The middle 800 × 800 pixels.
        recipe.crop = [1. / 6., 0., 5. / 6., 1.];
        let cancel = AtomicBool::new(false);
        let shown = render(
            &path,
            &crate::libraries::Libraries::default(),
            [700, 300],
            Some(&EditSource::saved(recipe)),
            Cancel::new(&cancel),
        )?;
        assert_eq!(shown.dimensions(), (300, 300));
        Ok(())
    }

    /// A view resized asks for a preview of its new size; the one made for
    /// the old size stands in until it is ready, rather than the grid's.
    #[test]
    fn a_preview_for_another_size_stands_in_until_its_own_is_ready() {
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, view, _, _| {
                Ok(image::RgbImage::new(view[0], view[1]))
            });
        let a = photo(PhotoId(1), Path::new("a"));
        let _ = screen.get(&a, [100, 100], 0, || None);
        screen.wait();
        let Shown::Ready(key, _) = screen.get(&a, [120, 100], 0, || None) else {
            panic!("the old size stands in");
        };
        assert_eq!(key.2, [100, 100]);
        screen.wait();
        let Shown::Ready(key, _) = screen.get(&a, [120, 100], 0, || None) else {
            panic!("ready");
        };
        assert_eq!(key.2, [120, 100]);
        // Another edit has nothing to stand in for it.
        assert!(matches!(
            screen.get(&a, [120, 100], 1, || None),
            Shown::Loading
        ));
    }

    /// A preview standing in for one being made for a new size is kept while
    /// it is shown, however many others come in meanwhile: a survey of many
    /// photos resized keeps showing each photo's screen preview, not the grid's.
    #[test]
    fn a_preview_standing_in_is_kept_while_it_is_shown() {
        static RELEASE: AtomicBool = AtomicBool::new(false);
        fn render(
            path: &Path,
            _: &crate::libraries::Libraries,
            view: [u32; 2],
            _: Option<&EditSource>,
            _: Cancel<'_>,
        ) -> anyhow::Result<image::RgbImage> {
            // The first photo's new size is slow to come.
            while path == Path::new("slow") && view[0] == 120 && !RELEASE.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Ok(image::RgbImage::new(view[0], view[1]))
        }
        let mut screen = ScreenPreviews::with(crate::app::shell::host::noop_wake(), render);
        let photos: Vec<Photo> = (1..=KEPT as i64 + 3)
            .map(|id| photo(PhotoId(id), Path::new(if id == 1 { "slow" } else { "a" })))
            .collect();
        let survey = |screen: &mut ScreenPreviews, view: [u32; 2]| {
            screen.begin_slot(ScreenSlot::Survey);
            let shown: Vec<[u32; 2]> = photos
                .iter()
                .map(
                    |p| match screen.get_in(ScreenSlot::Survey, p, view, 0, || None) {
                        Shown::Ready(key, _) => key.2,
                        _ => [0, 0],
                    },
                )
                .collect();
            screen.commit_slot(ScreenSlot::Survey);
            shown
        };
        survey(&mut screen, [100, 100]);
        screen.wait();
        assert!(
            survey(&mut screen, [100, 100])
                .iter()
                .all(|v| *v == [100, 100])
        );
        // Resized: every photo but the first comes in at its new size.
        survey(&mut screen, [120, 100]);
        let started = std::time::Instant::now();
        while screen.pending.len() > 1 {
            assert!(started.elapsed() < std::time::Duration::from_secs(20));
            std::thread::sleep(std::time::Duration::from_millis(5));
            screen.poll();
        }
        let shown = survey(&mut screen, [120, 100]);
        RELEASE.store(true, Ordering::Relaxed);
        assert_eq!(
            shown[0],
            [100, 100],
            "the first photo's old preview stands in"
        );
        assert!(shown[1..].iter().all(|v| *v == [120, 100]), "{shown:?}");
        screen.wait();
        assert!(
            survey(&mut screen, [120, 100])
                .iter()
                .all(|v| *v == [120, 100])
        );
    }

    /// A resize whose own preview fails keeps showing the one made for the
    /// old size, and says why once: the photo does not drop back to the
    /// grid's preview, or to nothing.
    #[test]
    fn a_preview_for_another_size_stands_in_for_one_that_failed() {
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, view, _, _| {
                anyhow::ensure!(view[0] == 100, "offline");
                Ok(image::RgbImage::new(view[0], view[1]))
            });
        let a = photo(PhotoId(1), Path::new("a"));
        let _ = screen.get(&a, [100, 100], 0, || None);
        screen.wait();
        let _ = screen.get(&a, [120, 100], 0, || None);
        screen.wait();
        for _ in 0..2 {
            let Shown::Ready(key, _) = screen.get(&a, [120, 100], 0, || None) else {
                panic!("the old size stands in");
            };
            assert_eq!(key.2, [100, 100]);
        }
        assert_eq!(screen.take_failures(), ["offline"]);
        // With nothing to stand in, the failure shows.
        let b = photo(PhotoId(2), Path::new("b"));
        let _ = screen.get(&b, [120, 100], 0, || None);
        screen.wait();
        assert!(matches!(
            screen.get(&b, [120, 100], 0, || None),
            Shown::Failed
        ));
    }

    /// A window resized frame by frame while the workers are busy leaves one
    /// job queued, for the size shown, not one for every size it passed.
    #[test]
    fn sizes_passed_while_resizing_are_not_left_queued() {
        static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        static RELEASE: AtomicBool = AtomicBool::new(false);
        fn render(
            path: &Path,
            _: &crate::libraries::Libraries,
            view: [u32; 2],
            _: Option<&EditSource>,
            _: Cancel<'_>,
        ) -> anyhow::Result<image::RgbImage> {
            if path != Path::new("a") {
                STARTED.fetch_add(1, Ordering::Relaxed);
                while !RELEASE.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            Ok(image::RgbImage::new(view[0], view[1]))
        }
        let mut screen = ScreenPreviews::with(crate::app::shell::host::noop_wake(), render);
        // Both workers busy with Survey's photos.
        screen.begin_slot(ScreenSlot::Survey);
        for id in [2, 3] {
            let busy = photo(PhotoId(id), Path::new("busy"));
            let _ = screen.get_in(ScreenSlot::Survey, &busy, [100, 100], 0, || None);
        }
        screen.commit_slot(ScreenSlot::Survey);
        let started = std::time::Instant::now();
        while STARTED.load(Ordering::Relaxed) < THREADS {
            assert!(started.elapsed() < std::time::Duration::from_secs(20));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let a = photo(PhotoId(1), Path::new("a"));
        for width in 101..=110 {
            screen.begin_slot(ScreenSlot::Compare);
            let _ = screen.get_in(ScreenSlot::Compare, &a, [width, 100], 0, || None);
            screen.commit_slot(ScreenSlot::Compare);
        }
        let queued: Vec<[u32; 2]> = (screen.shared.queue.lock().unwrap().jobs.iter())
            .map(|job| job.key.2)
            .collect();
        assert_eq!(queued, [[110, 100]]);
        assert_eq!(screen.pending.keys().filter(|k| k.0 == a.id).count(), 1);
        RELEASE.store(true, Ordering::Relaxed);
        screen.wait();
        let Shown::Ready(key, _) = screen.get_in(ScreenSlot::Compare, &a, [110, 100], 0, || None)
        else {
            panic!("ready");
        };
        assert_eq!(key.2, [110, 100]);
    }

    /// An edit with AI Denoise and no finished result yet renders at the size
    /// it is shown at, as other edits do: not at the view's long edge and then
    /// shrunk, which costs a larger render and softens it again.
    #[test]
    fn an_ai_denoise_preview_renders_at_the_size_shown() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("photo.dng");
        std::fs::copy(
            Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/corpus/charts/synthetic-a.dng"),
            &path,
        )?;
        let mut recipe = crate::model::recipe::Recipe::default();
        recipe.switch_ai_denoise(true);
        recipe.ai_denoise.amount = 1.;
        let source = EditSource::saved(recipe);
        let libraries = crate::libraries::Libraries::default();
        let (image, opened) = super::super::previews::render::open_quickly(
            &path,
            &libraries,
            Some(&source),
            Cancel::NEVER,
        )?;
        let (width, height) = crate::develop::quality::rendered_size(&image, &opened, 0)?;
        // A wide view, which the photo's height fills at half its size.
        let view = [width, height / 2];
        let mut expected = develop_quickly(
            &path,
            &libraries,
            Some(&source),
            Within::View(view),
            Cancel::NEVER,
        )?;
        DisplayProfile::default().convert(&mut expected);
        let (w, h) = crate::develop::quality::fit_size(width, height, view);
        assert_eq!(expected.dimensions(), (w, h));
        let mut screen = ScreenPreviews::new(crate::app::shell::host::noop_wake());
        screen.set_ai_cache(&AiCache::new(directory.path().join("ai"), u64::MAX, "test"));
        let a = photo(PhotoId(1), &path);
        let _ = screen.get(&a, view, 0, || Some(source));
        screen.wait();
        let Shown::Ready(_, buffer) = screen.get(&a, view, 0, || None) else {
            panic!("not rendered");
        };
        assert_eq!(buffer.usize_size(), [w as usize, h as usize]);
        assert!(buffer.pixels() == expected.as_raw().as_slice());
        Ok(())
    }

    #[test]
    fn a_failed_or_panicking_render_is_reported_and_the_rest_go_on() {
        fn render(
            path: &Path,
            _: &crate::libraries::Libraries,
            _: [u32; 2],
            _: Option<&EditSource>,
            _: Cancel<'_>,
        ) -> anyhow::Result<image::RgbImage> {
            match path.to_str() {
                Some("panics") => panic!("render panics"),
                Some("fails") => anyhow::bail!("no such photo"),
                _ => Ok(image::RgbImage::new(4, 4)),
            }
        }
        let mut screen = ScreenPreviews::with(crate::app::shell::host::noop_wake(), render);
        let photos = [
            (PhotoId(1), "panics"),
            (PhotoId(2), "fails"),
            (PhotoId(3), "works"),
        ]
        .map(|(id, path)| photo(id, Path::new(path)));
        for p in &photos {
            let _ = screen.get(p, [100, 100], 0, || None);
        }
        screen.wait();
        assert!(matches!(
            screen.get(&photos[0], [100, 100], 0, || None),
            Shown::Failed
        ));
        assert!(matches!(
            screen.get(&photos[1], [100, 100], 0, || None),
            Shown::Failed
        ));
        let mut failures = screen.take_failures();
        failures.sort();
        assert_eq!(
            failures,
            ["The preview could not be rendered", "no such photo"]
        );
        assert!(matches!(
            screen.get(&photos[2], [100, 100], 0, || None),
            Shown::Ready(_, _)
        ));
    }

    #[test]
    fn a_preview_no_longer_shown_is_skipped_and_asked_for_again() {
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, _, _, _| {
                Ok(image::RgbImage::new(4, 4))
            });
        let a = photo(PhotoId(1), Path::new("a"));
        // Queued, then not shown for a frame before a worker takes it.
        let key = (PhotoId(1), PathBuf::from("a"), [100, 100], 0);
        screen.pending.insert(key.clone(), 0);
        screen.shared.queue.lock().unwrap().jobs.push(Job {
            key,
            ticket: 0,
            edit: None,
            display: DisplayProfile::default(),
        });
        screen.shared.ready.notify_one();
        screen.wait();
        assert!(screen.images.is_empty());
        assert!(matches!(
            screen.get(&a, [100, 100], 0, || None),
            Shown::Loading
        ));
        screen.wait();
        assert!(matches!(
            screen.get(&a, [100, 100], 0, || None),
            Shown::Ready(_, _)
        ));
    }

    #[test]
    fn a_render_asked_for_before_an_edit_changed_is_dropped() {
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, _, _, _| {
                Ok(image::RgbImage::new(4, 4))
            });
        let key = (PhotoId(1), PathBuf::from("a"), [100, 100], 0);
        // The photo was asked for again (ticket 2) after the edit changed,
        // and the render asked for before it (ticket 1) comes in first.
        screen.pending.insert(key.clone(), 2);
        screen.wanted.lock().unwrap().insert(key.clone());
        screen.shared.queue.lock().unwrap().jobs.push(Job {
            key: key.clone(),
            ticket: 1,
            edit: None,
            display: DisplayProfile::default(),
        });
        screen.shared.ready.notify_one();
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_millis(300) {
            std::thread::sleep(std::time::Duration::from_millis(5));
            screen.poll();
        }
        assert!(screen.images.is_empty());
        assert_eq!(screen.pending.get(&key), Some(&2));
    }

    #[test]
    fn a_failed_preview_is_asked_for_again_once_retried() {
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, _, _, _| {
                anyhow::bail!("offline")
            });
        let a = photo(PhotoId(1), Path::new("a"));
        let _ = screen.get(&a, [100, 100], 0, || None);
        screen.wait();
        assert!(matches!(
            screen.get(&a, [100, 100], 0, || None),
            Shown::Failed
        ));
        // Its failure is for the top bar once, however often it is shown.
        assert_eq!(screen.take_failures(), ["offline"]);
        let _ = screen.get(&a, [100, 100], 0, || None);
        screen.poll();
        assert!(screen.take_failures().is_empty());
        screen.retry_failed();
        assert!(matches!(
            screen.get(&a, [100, 100], 0, || None),
            Shown::Loading
        ));
    }

    /// A photo that can't be rendered, shown in a window being resized, is
    /// not rendered again at each size, nor its failure said again: it is
    /// tried again once retried, or once its edit changes.
    #[test]
    fn a_failed_preview_is_not_rendered_again_at_another_size() {
        static RENDERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        fn render(
            _: &Path,
            _: &crate::libraries::Libraries,
            _: [u32; 2],
            _: Option<&EditSource>,
            _: Cancel<'_>,
        ) -> anyhow::Result<image::RgbImage> {
            RENDERS.fetch_add(1, Ordering::Relaxed);
            anyhow::bail!("damaged")
        }
        let mut screen = ScreenPreviews::with(crate::app::shell::host::noop_wake(), render);
        let a = photo(PhotoId(1), Path::new("a"));
        let _ = screen.get(&a, [100, 100], 0, || None);
        screen.wait();
        for width in 100..110 {
            assert!(matches!(
                screen.get(&a, [width, 100], 0, || None),
                Shown::Failed
            ));
        }
        assert_eq!(RENDERS.load(Ordering::Relaxed), 1);
        assert_eq!(screen.failed.len(), 1);
        assert_eq!(screen.take_failures(), ["damaged"]);
        // Edited, it is tried again.
        let _ = screen.get(&a, [110, 100], 1, || None);
        screen.wait();
        assert_eq!(RENDERS.load(Ordering::Relaxed), 2);
    }

    /// Two sizes of a photo rendered at once, during a resize, both fail: the
    /// failure said for the first is not said again when the second comes.
    #[test]
    fn a_failure_said_is_not_said_again_by_another_size_failing_later() {
        static RELEASE: AtomicBool = AtomicBool::new(false);
        fn render(
            _: &Path,
            _: &crate::libraries::Libraries,
            view: [u32; 2],
            _: Option<&EditSource>,
            _: Cancel<'_>,
        ) -> anyhow::Result<image::RgbImage> {
            while view[0] == 120 && !RELEASE.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            anyhow::bail!("damaged")
        }
        let mut screen = ScreenPreviews::with(crate::app::shell::host::noop_wake(), render);
        let a = photo(PhotoId(1), Path::new("a"));
        screen.begin_slot(ScreenSlot::Compare);
        let _ = screen.get_in(ScreenSlot::Compare, &a, [100, 100], 0, || None);
        let _ = screen.get_in(ScreenSlot::Compare, &a, [120, 100], 0, || None);
        screen.commit_slot(ScreenSlot::Compare);
        let started = std::time::Instant::now();
        while screen.failed.is_empty() {
            assert!(started.elapsed() < std::time::Duration::from_secs(20));
            std::thread::sleep(std::time::Duration::from_millis(1));
            screen.poll();
        }
        assert!(matches!(
            screen.get(&a, [120, 100], 0, || None),
            Shown::Failed
        ));
        assert_eq!(screen.take_failures(), ["damaged"]);
        RELEASE.store(true, Ordering::Relaxed);
        screen.wait();
        assert!(matches!(
            screen.get(&a, [120, 100], 0, || None),
            Shown::Failed
        ));
        assert!(screen.take_failures().is_empty());
    }

    /// A preview that fails once its photo is out of view says nothing:
    /// its failure is said when it is shown again.
    #[test]
    fn a_preview_failing_out_of_view_is_said_only_when_shown() {
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, _, _, _| {
                anyhow::bail!("offline")
            });
        let a = photo(PhotoId(1), Path::new("a"));
        let _ = screen.get(&a, [100, 100], 0, || None);
        screen.wait();
        assert!(screen.take_failures().is_empty());
        assert!(matches!(
            screen.get(&a, [100, 100], 0, || None),
            Shown::Failed
        ));
        assert_eq!(screen.take_failures(), ["offline"]);
    }

    #[test]
    fn previews_shown_together_are_all_kept() {
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, _, _, _| {
                Ok(image::RgbImage::new(4, 4))
            });
        let photos: Vec<Photo> = (1..=KEPT as i64 + 3)
            .map(|id| photo(PhotoId(id), Path::new("a")))
            .collect();
        // One frame shows them all, as a survey of seven does.
        for p in &photos {
            let _ = screen.get(p, [100, 100], 0, || None);
        }
        screen.wait();
        assert!(
            photos
                .iter()
                .all(|p| matches!(screen.get(p, [100, 100], 0, || None), Shown::Ready(_, _)))
        );
    }

    #[test]
    fn closing_cancels_the_render_under_way_and_ends_the_workers() {
        static STARTED: AtomicBool = AtomicBool::new(false);
        fn render(
            _: &Path,
            _: &crate::libraries::Libraries,
            _: [u32; 2],
            _: Option<&EditSource>,
            cancel: Cancel<'_>,
        ) -> anyhow::Result<image::RgbImage> {
            STARTED.store(true, Ordering::Relaxed);
            // A render that only a cancel ends.
            while !cancel.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            anyhow::bail!("Cancelled")
        }
        let mut screen = ScreenPreviews::with(crate::app::shell::host::noop_wake(), render);
        let _ = screen.get(&photo(PhotoId(1), Path::new("a")), [100, 100], 0, || None);
        let started = std::time::Instant::now();
        while !STARTED.load(Ordering::Relaxed) {
            assert!(started.elapsed() < std::time::Duration::from_secs(20));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let stopping = screen.close();
        let waited =
            crate::app::task::lifecycle::wait_for(stopping, std::time::Duration::from_secs(20));
        assert_eq!(waited.detached, 0);
    }

    /// Compare's and Survey's previews are converted to the monitor profile
    /// each request captured; a switch makes them again, and a render asked
    /// for before it is dropped.
    #[test]
    fn screen_previews_are_converted_and_follow_a_profile_switch() {
        const RED: [u8; 3] = [200, 40, 30];
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, _, _, _| {
                Ok(image::RgbImage::from_pixel(8, 8, image::Rgb(RED)))
            });
        let p3 = DisplayProfile::new(Some(
            Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("crates/rawmakase-decode/tests/data/monitor/display-p3-v4.icc"),
        ));
        let mut expected = image::RgbImage::from_pixel(1, 1, image::Rgb(RED));
        p3.convert(&mut expected);
        let a = photo(PhotoId(1), Path::new("a"));
        let key = (PhotoId(1), PathBuf::from("a"), [100, 100], 0);
        screen.wanted.lock().unwrap().insert(key);
        let first_pixel = |screen: &mut ScreenPreviews| {
            assert!(!matches!(
                screen.get(&a, [100, 100], 0, || None),
                Shown::Failed
            ));
            screen.wait();
            let Shown::Ready(_, buffer) = screen.get(&a, [100, 100], 0, || None) else {
                panic!("ready");
            };
            let px = buffer.pixels();
            [px[0], px[1], px[2]]
        };
        screen.set_display(p3.clone());
        assert_eq!(first_pixel(&mut screen), expected.get_pixel(0, 0).0);
        // Asked for with the profile, then switched before it is taken.
        screen.set_display(DisplayProfile::default());
        assert!(screen.images.is_empty());
        screen.set_display(p3);
        let _ = screen.get(&a, [100, 100], 0, || None);
        screen.set_display(DisplayProfile::default());
        assert_eq!(first_pixel(&mut screen), RED);
    }

    #[test]
    fn screen_slots_union_and_clear_independently() {
        let mut screen =
            ScreenPreviews::with(crate::app::shell::host::noop_wake(), |_, _, _, _, _| {
                Ok(image::RgbImage::new(4, 4))
            });
        let a = photo(PhotoId(1), Path::new("a.png"));
        let b = photo(PhotoId(2), Path::new("b.png"));
        let key_a = (PhotoId(1), PathBuf::from("a.png"), [100, 100], 0);
        let key_b = (PhotoId(2), PathBuf::from("b.png"), [100, 100], 0);

        screen.begin_slot(ScreenSlot::Compare);
        let _ = screen.get_in(ScreenSlot::Compare, &a, [100, 100], 0, || None);
        screen.commit_slot(ScreenSlot::Compare);

        screen.begin_slot(ScreenSlot::Survey);
        let _ = screen.get_in(ScreenSlot::Survey, &b, [100, 100], 0, || None);
        // Even before Survey commits, one-frame-lag compensation keeps both live.
        {
            let wanted = screen.wanted.lock().unwrap();
            assert!(wanted.contains(&key_a));
            assert!(wanted.contains(&key_b));
        }
        screen.commit_slot(ScreenSlot::Survey);

        // Clearing Compare leaves Survey's demand intact.
        screen.clear_slot(ScreenSlot::Compare);
        {
            let wanted = screen.wanted.lock().unwrap();
            assert!(!wanted.contains(&key_a));
            assert!(wanted.contains(&key_b));
        }
        screen.clear_slot(ScreenSlot::Survey);
        assert!(screen.wanted.lock().unwrap().is_empty());
    }
}
