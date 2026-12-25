//! The edited-preview scheduler: the queue, its pace, the photos asked ahead and the
//! worker rendering them.
use super::render::{
    FinishedAi, finished_entry, plain_of, preview_tags, render_edited, render_edited_with_ai,
    render_edited_with_upscale,
};
use super::source::{EditSource, PreviewAi};
use super::thumbnails::Worker;
use crate::app::preferences::display_profile::DisplayProfile;
use crate::app::shell::host::Wake;
use crate::catalog::PhotoId;
use crate::catalog::preview_cache::{PreviewCache, Previews, Stamp, StoreOutcome};
use rawmakase_cancel::Cancel;
use rawmakase_decode::ai::cache::AiCache;
use rawmakase_decode::ai::upscale_cache::UpscaleCache;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

pub enum EditJob {
    /// Render (or load from cache) catalog photo `id` with its edit. Virtual
    /// copies share a file but not an edit, so results go by photo.
    Render {
        id: PhotoId,
        /// Matches the result to this request, not to a later photo that
        /// reused a removed copy's id.
        ticket: u64,
        path: PathBuf,
        /// For an offline photo with an up-to-date editable preview, the
        /// copy's file: Develop's renders of the photo opened from it are kept
        /// under it, and looked up there after the original's path. Never
        /// rendered from.
        copy: Option<PathBuf>,
        source: EditSource,
        /// Asked for before the photo is shown, to be kept in the cache: only
        /// at [`Pace::Full`], after every photo shown, and answered
        /// [`EditResult::Kept`] unless the photo is shown by then.
        ahead: bool,
        /// Develop's edit, which its own renders can't show (the Crop tool
        /// open): rendered whether or not the photo is shown, as the edit it
        /// shows may not be in the catalog yet when the photo is next shown.
        develop: bool,
        /// What the preview shown is converted to; the cache keeps sRGB.
        display: DisplayProfile,
    },
    /// Show a preview already rendered, e.g. Develop's, converted to
    /// `display`: answered [`EditResult::Ready`] with `id` and `ticket`.
    Convert {
        id: PhotoId,
        ticket: u64,
        image: image::RgbImage,
        display: DisplayProfile,
    },
    /// Keep an already rendered preview, e.g. from Develop, of the file as
    /// `stamp` gives it when it was rendered: not kept once the file differs.
    Store {
        path: PathBuf,
        /// The edit the preview was rendered with (`EditSource::tag`), of
        /// which `tag` is a variant.
        family: String,
        tag: String,
        stamp: Stamp,
        image: image::RgbImage,
    },
}
/// Photos shown in the grid or filmstrip in the last frame. Edited previews
/// are rendered only for these and the ones asked for ahead, so scrolling
/// past photos leaves no backlog.
pub type Wanted = Arc<Mutex<HashSet<PhotoId>>>;
/// What an edited preview job came to, by photo and the ticket it was asked with.
pub enum EditResult {
    Ready(PhotoId, u64, image::RgbImage),
    /// Asked ahead and not shown yet: rendered and kept in the cache, or not
    /// rendered, there being no cache to keep it in. Asked again when shown.
    Kept(PhotoId, u64),
    /// The photo scrolled out of view first, or its render gave way to
    /// Develop; request it again when shown.
    Skipped(PhotoId, u64),
    Failed(PhotoId, u64),
    /// A preview could not be kept in the cache; it comes besides any result.
    CacheError(String),
}
/// How much of the computer edited previews take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pace {
    /// One render at a time on two background threads, leaving the rest to
    /// Develop and whatever else is rendering.
    #[default]
    Background,
    /// The Library in front with nothing else rendering: a few renders side by
    /// side on every core but one, and photos rendered ahead of being shown.
    Full,
}
/// Renders a 640 px edited preview, giving up once the flag is set.
type RenderEdited = fn(
    &Path,
    &crate::libraries::Libraries,
    &EditSource,
    Cancel<'_>,
) -> anyhow::Result<image::RgbImage>;
/// Renders a preview of an edit with AI Denoise from a finished result: the file's
/// version the result was made for, and the result.
type RenderWithAi = fn(
    &Path,
    &crate::libraries::Libraries,
    &crate::storage::Identity,
    &EditSource,
    &rawmakase_decode::ai::cache::AiEntry,
    Cancel<'_>,
) -> anyhow::Result<image::RgbImage>;
/// Reads a profile library's fingerprint as it is now
/// ([`ProfileLibrary::fingerprint`](crate::camera_profiles::ProfileLibrary::fingerprint)).
type Fingerprint = fn(&crate::camera_profiles::ProfileLibrary) -> String;
/// Where edited preview jobs go, and how fast they are rendered. Dropping it
/// closes the worker, as [`EditQueue::close`] does.
pub struct EditQueue(Arc<Shared>);
/// The queue's state, which the UI, the worker and its renders share.
///
/// Lock order: always acquire `state` before `wanted`.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    wanted: Wanted,
}
/// How many times a failed or panicked cache invalidation is attempted before
/// giving up and reporting a cache error.
const MAX_INVALIDATE_ATTEMPTS: u8 = 3;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notify {
    /// Notify the UI only when stale rows were actually purged from SQLite.
    OnPurge,
    /// Always notify the UI once the purge step finishes so readers on other
    /// connections refresh strictly after stale rows are gone.
    Always,
}
struct Invalidation {
    path: PathBuf,
    keep_stamp: Option<Stamp>,
    notify: Notify,
    /// Whether the UI refresh should also re-mark the file's thumbnail for
    /// renewal (false when the caller already marked it).
    renew_thumb: bool,
    attempts: u8,
}
#[derive(Default)]
struct State {
    /// Jobs not started, oldest first.
    jobs: Vec<Queued>,
    /// Cache invalidations queued from `file_rewritten` or Develop opening an
    /// original with a live `Stamp`, drained ahead of cache lookups and before
    /// exiting.
    invalidations: VecDeque<Invalidation>,
    /// Paths whose cached rows were purged (paired with whether the thumbnail
    /// still needs renewal), drained on the UI thread so in-memory previews
    /// and separate-connection readers refresh after the purge commits.
    invalidated: Vec<(PathBuf, bool)>,
    /// Whether `self.cache` has buffered `last_used` touches to flush when
    /// going idle.
    dirty_touches: bool,
    pace: Pace,
    /// Embedded thumbnails are still queued on the thumbnail workers: hold off
    /// starting Library edited-preview renders (still serving cache hits) so
    /// the grid fills with embedded previews first.
    thumbs_pending: bool,
    /// When visible embedded thumbnails last showed progress (or started
    /// pending); if no thumbnail finishes for [`THUMB_STALL_TIMEOUT`] (e.g.
    /// every thumbnail worker is blocked on a stalled share), visible edited
    /// renders resume instead of waiting indefinitely.
    thumbs_pending_since: Option<std::time::Instant>,
    closed: bool,
    /// Renders under way.
    running: Vec<Running>,
    next_slot: u64,
    /// Epoch incremented whenever mount hints are refreshed so stale per-job
    /// locality and in-flight probes from an earlier epoch are ignored.
    locality_gen: u64,
    /// Mount/prefix locality results cached for `locality_gen`, populated by
    /// detached `edit-locality` probe threads.
    locality_known: HashMap<PathBuf, bool>,
    /// Active probe generations per mount/prefix key on detached
    /// `edit-locality` threads (bounded per key by [`MAX_PROBES_PER_KEY`]).
    probing_locality: HashMap<PathBuf, Vec<u64>>,
    /// Total detached `edit-locality` probe threads currently outstanding
    /// across all generations, bounded by [`MAX_LOCALITY_PROBES`].
    active_probes: usize,
    /// Where AI Denoise's results are, which an edit with it renders from once
    /// finished; none until the app sets it.
    ai: Option<AiCache>,
    /// Where AI Upscale's results are, which an edit with it renders from once
    /// finished; none until the app sets it.
    ai_upscale: Option<UpscaleCache>,
    /// What photos are opened with: the editor's libraries, given as the
    /// Library is made.
    libraries: crate::libraries::Libraries,
}
struct Queued {
    job: EditJob,
    /// The cache had no preview for it when asked; it waits for a render.
    missed: bool,
    /// Asked ahead for a list no longer shown: answered without a render
    /// unless its photo is shown.
    dropped: bool,
    /// Per-job mount locality tagged with the `locality_gen` it was recorded
    /// under (`None` until classified or once `locality_gen` advances).
    local: Option<(u64, bool)>,
}
struct Running {
    slot: u64,
    id: PhotoId,
    /// On the full pace's threads, so given up when the pace drops.
    full: bool,
    /// Requested as an `ahead` job; cancelled when visible embedded thumbnails
    /// are pending and `id` is currently off-screen.
    ahead: bool,
    /// Rendering from a non-local (network/FUSE) volume, counted against
    /// [`REMOTE_RENDERS`].
    remote: bool,
    cancel: Arc<AtomicBool>,
    /// The file rendered: another render of it waits for this one.
    path: PathBuf,
}
impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.invalidated.clear();
        for running in &state.running {
            running.cancel.store(true, Ordering::Relaxed);
        }
        self.changed.notify_all();
    }
}
#[derive(Debug)]
pub struct Closed;
impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The edited preview worker is closed")
    }
}
impl std::error::Error for Closed {}
impl EditQueue {
    pub fn send(&self, job: EditJob) -> Result<(), Closed> {
        let mut state = self.0.lock();
        if state.closed {
            return Err(Closed);
        }
        state.jobs.push(Queued {
            job,
            missed: false,
            dropped: false,
            local: None,
        });
        self.0.changed.notify_all();
        Ok(())
    }
    fn push_invalidation(state: &mut State, mut inv: Invalidation) {
        // Supersede any older queued invalidation for the same path so a newer
        // stamp or unconditional purge is never overwritten or followed by an
        // older one, while preserving stronger notification/renewal flags.
        let mut i = 0;
        while i < state.invalidations.len() {
            if state.invalidations[i].path == inv.path {
                let old = state.invalidations.remove(i).unwrap();
                if old.keep_stamp.is_none() {
                    inv.keep_stamp = None;
                }
                if old.notify == Notify::Always {
                    inv.notify = Notify::Always;
                }
                inv.renew_thumb |= old.renew_thumb;
            } else {
                i += 1;
            }
        }
        state.invalidations.push_back(inv);
    }
    /// Drops cached previews for `path` off the UI thread (e.g. after
    /// `file_rewritten`), notifying [`Self::take_invalidated`] if stale rows
    /// were purged so separate-connection readers refresh after the purge.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn invalidate_file(&self, path: PathBuf) {
        let mut state = self.0.lock();
        if state.closed {
            return;
        }
        Self::push_invalidation(
            &mut state,
            Invalidation {
                path,
                keep_stamp: None,
                notify: Notify::OnPurge,
                renew_thumb: false,
                attempts: 0,
            },
        );
        self.0.changed.notify_all();
    }
    /// Drops cached previews for a rewritten `path` (sparing rows already
    /// written at `keep_stamp` when provided) and always notifies
    /// [`Self::take_invalidated`] once the purge finishes so readers on other
    /// connections refresh strictly after stale rows are gone.
    pub(crate) fn invalidate_rewritten(&self, path: PathBuf, keep_stamp: Option<Stamp>) {
        let mut state = self.0.lock();
        if state.closed {
            return;
        }
        Self::push_invalidation(
            &mut state,
            Invalidation {
                path,
                keep_stamp,
                notify: Notify::Always,
                renew_thumb: false,
                attempts: 0,
            },
        );
        self.0.changed.notify_all();
    }
    /// Drops cached previews for `path` whose recorded stamp differs from
    /// `live`, recording `path` for [`Self::take_invalidated`] if any stale
    /// rows were purged.
    pub(crate) fn validate_stamp(&self, path: PathBuf, live: Stamp) {
        let mut state = self.0.lock();
        if state.closed {
            return;
        }
        Self::push_invalidation(
            &mut state,
            Invalidation {
                path,
                keep_stamp: Some(live),
                notify: Notify::OnPurge,
                renew_thumb: true,
                attempts: 0,
            },
        );
        self.0.changed.notify_all();
    }
    /// Drains `(path, renew_thumb)` entries whose disk cache invalidation
    /// finished.
    pub(crate) fn take_invalidated(&self) -> Vec<(PathBuf, bool)> {
        let mut state = self.0.lock();
        std::mem::take(&mut state.invalidated)
    }
    fn cancel_offscreen_ahead_locked(state: &State, wanted: &Wanted) {
        let wanted = wanted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for running in state
            .running
            .iter()
            .filter(|r| r.ahead && !wanted.contains(&r.id))
        {
            running.cancel.store(true, Ordering::Relaxed);
        }
    }
    /// Tells the worker whether embedded thumbnails are pending for visible
    /// photos. While `pending` (and making progress within
    /// [`THUMB_STALL_TIMEOUT`]), new Library edited-preview renders wait while
    /// cache hits and Develop's own edits still run. Ahead-render cancellation
    /// is triggered separately via [`Self::cancel_offscreen_ahead`] once a
    /// viewport pass commits complete visibility.
    pub(crate) fn set_thumbnails_pending(&self, pending: bool) {
        let mut state = self.0.lock();
        if state.thumbs_pending == pending {
            return;
        }
        state.thumbs_pending = pending;
        state.thumbs_pending_since = pending.then(std::time::Instant::now);
        self.0.changed.notify_all();
    }
    /// Records that a thumbnail worker delivered a result so the stall timer
    /// resets while embedded thumbnails are actively draining.
    pub(crate) fn note_thumbnail_progress(&self) {
        let mut state = self.0.lock();
        if state.thumbs_pending {
            state.thumbs_pending_since = Some(std::time::Instant::now());
        }
    }
    /// Rechecks in-flight `ahead` renders after committed visibility changes so
    /// an ahead render that scrolled off-screen while thumbnail pressure is
    /// active is cancelled promptly.
    pub(crate) fn cancel_offscreen_ahead(&self) {
        let state = self.0.lock();
        if state.thumbs_pending {
            Self::cancel_offscreen_ahead_locked(&state, &self.0.wanted);
        }
    }
    /// From now on renders at `pace`; dropping to [`Pace::Background`] gives up
    /// the renders under way at full pace (answered `Skipped`) and the photos
    /// asked for ahead.
    pub fn set_pace(&self, pace: Pace) {
        let mut state = self.0.lock();
        if state.pace == pace {
            return;
        }
        state.pace = pace;
        if pace == Pace::Background {
            for running in state.running.iter().filter(|r| r.full) {
                running.cancel.store(true, Ordering::Relaxed);
            }
        }
        self.0.changed.notify_all();
    }
    /// Finished AI Denoise results come from `cache` from now on.
    pub fn set_ai_cache(&self, cache: AiCache) {
        self.0.lock().ai = Some(cache);
    }
    /// Finished AI Upscale results come from `cache` from now on.
    pub fn set_ai_upscale_cache(&self, cache: UpscaleCache) {
        self.0.lock().ai_upscale = Some(cache);
    }
    /// Photos are opened with `libraries` from now on.
    pub fn set_libraries(&self, libraries: crate::libraries::Libraries) {
        self.0.lock().libraries = libraries;
    }
    /// Drops the photos asked ahead and not started, for a list shown no
    /// longer: each is answered `Skipped` unless it is shown by then. Renders
    /// already under way finish.
    pub fn drop_ahead(&self) {
        let mut state = self.0.lock();
        for queued in &mut state.jobs {
            if matches!(queued.job, EditJob::Render { ahead: true, .. }) {
                queued.dropped = true;
            }
        }
        self.0.changed.notify_all();
    }
    /// Cancels the renders under way and ends the worker once they stop;
    /// jobs not started are dropped.
    pub fn close(&self) {
        self.0.close();
    }
    /// A queue no worker takes from, and what is sent to it, for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn detached() -> (Self, Sent) {
        let shared = Arc::<Shared>::default();
        (Self(shared.clone()), Sent(shared))
    }
}
impl Drop for EditQueue {
    fn drop(&mut self) {
        self.0.close();
    }
}
/// The jobs sent to a detached queue, oldest first.
#[cfg(any(test, feature = "test-support"))]
pub struct Sent(Arc<Shared>);
#[cfg(any(test, feature = "test-support"))]
impl Sent {
    pub fn try_recv(&self) -> Option<EditJob> {
        let mut state = self.0.lock();
        (!state.jobs.is_empty()).then(|| state.jobs.remove(0).job)
    }
    /// How many jobs sent and not taken are dropped.
    pub fn dropped(&self) -> usize {
        self.0.lock().jobs.iter().filter(|q| q.dropped).count()
    }
    /// The photos and edit tags of the renders sent and not taken, oldest first.
    pub fn render_tags(&self) -> Vec<(PhotoId, String)> {
        let state = self.0.lock();
        state
            .jobs
            .iter()
            .filter_map(|q| match &q.job {
                EditJob::Render { id, source, .. } => Some((*id, source.tag())),
                EditJob::Store { .. } | EditJob::Convert { .. } => None,
            })
            .collect()
    }
    /// The tags of the previews sent to be kept and not taken, oldest first.
    pub fn stored_tags(&self) -> Vec<String> {
        let state = self.0.lock();
        state
            .jobs
            .iter()
            .filter_map(|q| match &q.job {
                EditJob::Store { tag, .. } => Some(tag.clone()),
                EditJob::Render { .. } | EditJob::Convert { .. } => None,
            })
            .collect()
    }
}
/// Threads the full pace renders and builds editable previews on: every core
/// but one.
pub fn full_threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1).max(2))
}
/// The most renders side by side at full pace. Each holds its file, its sensor
/// data and a half-size image, so a computer with many cores spends the rest
/// on each render's parallel stages rather than on more renders at once.
const FULL_RENDERS: usize = 4;
/// The most edited-preview renders running at once for files on a non-local
/// (network/FUSE) mount. Running one at a time on the two-thread background
/// pool avoids saturating CPU and SMB connections while visible thumbnails and
/// directory scans run alongside.
const REMOTE_RENDERS: usize = 1;
/// Maximum detached `edit-locality` probe threads allowed in flight across all
/// generations so stalled mounts cannot accumulate unbounded OS threads.
const MAX_LOCALITY_PROBES: usize = 16;
/// Maximum concurrent detached probes for the same mount key across refreshes:
/// allows one retry in a new epoch (e.g. if a stalled share was replaced at the
/// same path) without letting a single hung mount exhaust [`MAX_LOCALITY_PROBES`].
const MAX_PROBES_PER_KEY: usize = 2;
/// Maximum time visible Library edited-preview renders wait while embedded
/// thumbnails make zero progress (e.g. every thumbnail worker is blocked on a
/// stalled share from an earlier folder). Active thumbnail deliveries reset
/// this window so draining thumbnails keep full priority.
const THUMB_STALL_TIMEOUT: Duration = Duration::from_secs(3);
/// How often the long-lived edited-preview worker refreshes its mount-locality
/// cache so shares mounted or unmounted mid-session are picked up without
/// probing on every photo.
const LOCALITY_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
/// Memory per render side by side at full pace. With 46-102 MP RAWs, four at
/// once peaked at 4.7-5.25 GB, against 2.9 GB for the largest alone and 3.2-3.7
/// GB for one at a time: an 8 GB computer renders two at once, 16 GB or more
/// four.
const MEMORY_PER_RENDER: u64 = 4 << 30;
/// Renders side by side at full pace on a computer with `memory` bytes (to the
/// nearest [`MEMORY_PER_RENDER`], as systems keep some back) and
/// `full_threads`; two when its memory isn't known.
fn full_renders(memory: Option<u64>, full_threads: usize) -> usize {
    let by_memory = memory.map_or(2, |bytes| {
        (bytes.saturating_add(MEMORY_PER_RENDER / 2) / MEMORY_PER_RENDER) as usize
    });
    by_memory.clamp(1, FULL_RENDERS).min(full_threads)
}
/// Renders side by side at `pace`, at most `full_renders` at full pace.
fn renders_at(pace: Pace, full_renders: usize) -> usize {
    match pace {
        Pace::Background => 1,
        Pace::Full => full_renders,
    }
}
/// What the worker does next.
enum Step {
    /// Drop stale cached previews for a file before any subsequent lookup.
    Invalidate(Invalidation),
    /// Flush buffered `last_used` timestamps before waiting idle.
    FlushTouches,
    /// Keep a preview: of the file, under the edit family and tag.
    Store(PathBuf, String, String, Stamp, image::RgbImage),
    /// Convert a preview to show to the monitor.
    Convert(PhotoId, u64, image::RgbImage, DisplayProfile),
    /// Answer without rendering: the photo is out of view, or was asked for
    /// ahead and the pace dropped.
    Skip(PhotoId, u64),
    /// Off-screen ahead job on a non-local mount: skipped without touching the
    /// network, to be rendered once shown.
    Kept(PhotoId, u64),
    /// Reload mount hints outside the queue lock once
    /// [`LOCALITY_REFRESH_INTERVAL`] has elapsed, bumping `locality_gen` so
    /// cached mount and per-job locality expire.
    RefreshLocality,
    /// Probe the mount locality of `dir` off the edit scheduler thread on a
    /// detached `edit-locality` thread, so a stalled share never blocks cache
    /// lookups, conversions, stores, or local renders.
    ProbeLocality {
        dir: PathBuf,
        target: crate::platform::volume::LocalityTarget,
        generation: u64,
    },
    /// Ask the cache, then render on a miss when `render` (a free slot).
    Look(usize, bool),
    Render(usize),
    Exit,
}
/// Edited previews on their own worker, so slow renders never delay the
/// embedded previews that fill the grid first. Photos shown go first, the
/// latest request first, then the photos asked for ahead in the order asked.
/// At [`Pace::Background`] one render runs at a time on two background
/// threads; at [`Pace::Full`] up to [`FULL_RENDERS`] side by side on every
/// core but one. The cache is read and written by the worker and its renders
/// under one lock.
/// Closing the queue cancels the renders under way; the worker ends once
/// they have stopped.
pub fn spawn_edited(
    previews: Previews,
    wanted: Wanted,
    wake: Wake,
) -> Worker<EditQueue, EditResult> {
    spawn_edited_with(previews, wanted, wake, render_edited)
}
pub fn spawn_edited_with(
    previews: Previews,
    wanted: Wanted,
    wake: Wake,
    render: RenderEdited,
) -> Worker<EditQueue, EditResult> {
    spawn_edited_with_ai(previews, wanted, wake, render, render_edited_with_ai)
}
pub fn spawn_edited_with_ai(
    previews: Previews,
    wanted: Wanted,
    wake: Wake,
    render: RenderEdited,
    render_ai: RenderWithAi,
) -> Worker<EditQueue, EditResult> {
    spawn_edited_with_profiles(
        previews,
        wanted,
        wake,
        render,
        render_ai,
        crate::camera_profiles::ProfileLibrary::fingerprint,
    )
}
pub fn spawn_edited_with_profiles(
    previews: Previews,
    wanted: Wanted,
    wake: Wake,
    render: RenderEdited,
    render_ai: RenderWithAi,
    profiles: Fingerprint,
) -> Worker<EditQueue, EditResult> {
    spawn_edited_with_locality(
        previews,
        wanted,
        wake,
        render,
        render_ai,
        profiles,
        |locality, dir| locality.target(dir),
        |target, dir| target.probe(dir),
        LOCALITY_REFRESH_INTERVAL,
    )
}
#[allow(clippy::too_many_arguments)]
fn spawn_edited_with_locality<T, P>(
    previews: Previews,
    wanted: Wanted,
    wake: Wake,
    render: RenderEdited,
    render_ai: RenderWithAi,
    profiles: Fingerprint,
    target_of: T,
    probe: P,
    refresh_interval: Duration,
) -> Worker<EditQueue, EditResult>
where
    T: Fn(
            &crate::platform::volume::LocalityCache,
            &Path,
        ) -> crate::platform::volume::LocalityTarget
        + Send
        + 'static,
    P: Fn(&crate::platform::volume::LocalityTarget, &Path) -> (bool, bool)
        + Send
        + Sync
        + Clone
        + 'static,
{
    let shared = Arc::new(Shared {
        state: Mutex::default(),
        changed: Condvar::new(),
        wanted: wanted.clone(),
    });
    let (tx, result_rx) = mpsc::channel();
    let results = Results {
        tx,
        shared: shared.clone(),
        wake,
    };
    let thread = crate::raw::spawn_background(move || {
        let full_threads = full_threads();
        let full_renders = full_renders(crate::platform::memory::total(), full_threads);
        let renders = Renders {
            background: crate::raw::background_pool(2, "edited-preview").ok(),
            full: crate::raw::background_pool(full_threads, "edited-preview-full").ok(),
            cache: Arc::new(Mutex::new(previews.open_writer().ok())),
            previews,
            wanted,
            results,
            render,
            render_ai,
            profiles,
            thumb_stall_timeout: THUMB_STALL_TIMEOUT,
        };
        let mut locality = crate::platform::volume::LocalityCache::load();
        loop {
            match next_step(
                &renders.results.shared,
                &renders.wanted,
                full_renders,
                || locality.remaining_until_stale(refresh_interval),
                |dir| target_of(&locality, dir),
                |state, key| state.locality_known.get(key).copied(),
                renders.thumb_stall_timeout,
            ) {
                Step::Exit => break,
                Step::Invalidate(inv) => renders.invalidate(inv),
                Step::FlushTouches => renders.flush_touches(),
                Step::Skip(id, ticket) => renders.results.send(EditResult::Skipped(id, ticket)),
                Step::Kept(id, ticket) => renders.results.send(EditResult::Kept(id, ticket)),
                Step::RefreshLocality => renders.refresh_locality(&mut locality),
                Step::ProbeLocality {
                    dir,
                    target,
                    generation,
                } => renders.probe_locality(dir, target, generation, probe.clone()),
                Step::Store(path, family, tag, stamp, image) => {
                    renders.store(&path, &family, &tag, &stamp, &image)
                }
                Step::Convert(id, ticket, mut image, display) => {
                    display.convert(&mut image);
                    renders.results.send(EditResult::Ready(id, ticket, image));
                }
                Step::Look(index, render) => renders.look(index, render),
                Step::Render(index) => renders.start(index),
            }
        }
        // The pools' threads end as they are dropped, their renders done.
    });
    (EditQueue(shared), result_rx, thread)
}
/// Where results go; a closed receiver closes the queue.
#[derive(Clone)]
struct Results {
    tx: mpsc::Sender<EditResult>,
    shared: Arc<Shared>,
    wake: Wake,
}
impl Results {
    fn send(&self, result: EditResult) {
        if self.tx.send(result).is_err() {
            self.shared.close();
        }
        (self.wake)();
    }
}
/// What the worker renders with.
struct Renders {
    background: Option<rayon::ThreadPool>,
    full: Option<rayon::ThreadPool>,
    cache: Arc<Mutex<Option<PreviewCache>>>,
    previews: Previews,
    wanted: Wanted,
    results: Results,
    render: RenderEdited,
    render_ai: RenderWithAi,
    profiles: Fingerprint,
    thumb_stall_timeout: Duration,
}
/// The preview cache, held while it is read or written.
fn cache(cache: &Mutex<Option<PreviewCache>>) -> std::sync::MutexGuard<'_, Option<PreviewCache>> {
    cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
/// After a panic the cache, which it may have left mid-write, is opened again.
fn reopen(at: &Mutex<Option<PreviewCache>>, previews: &Previews) {
    *cache(at) = previews.open_writer().ok();
}
impl Renders {
    /// Flushes buffered `last_used` timestamps before going idle so other
    /// connections' prunes see recent hits.
    fn flush_touches(&self) {
        let flushed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let cache = cache(&self.cache);
            if let Some(cache) = cache.as_ref() {
                cache.flush_touches();
            }
        }));
        if flushed.is_err() {
            reopen(&self.cache, &self.previews);
        }
    }
    /// Drops cached rows for a rewritten file or a file whose live `Stamp`
    /// differs from the cache. Runs ahead of subsequent cache lookups and
    /// before shutdown so re-queued previews never see stale rows.
    fn invalidate(&self, mut inv: Invalidation) {
        let purged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut cache = cache(&self.cache);
            if cache.is_none() {
                *cache = self.previews.open_writer().ok();
            }
            let Some(cache) = cache.as_mut() else {
                return Err(anyhow::anyhow!(
                    "Preview cache unavailable for invalidation"
                ));
            };
            match inv.keep_stamp {
                Some(live) => cache.invalidate_if_stamp_differs(&inv.path, &live),
                None => cache.invalidate_file(&inv.path).map(|()| true),
            }
        }));
        let notify_ui = |path: PathBuf, renew_thumb: bool| {
            let mut state = self.results.shared.lock();
            if !state.closed {
                if let Some(existing) = state.invalidated.iter_mut().find(|(p, _)| *p == path) {
                    existing.1 |= renew_thumb;
                } else {
                    state.invalidated.push((path, renew_thumb));
                }
            }
            drop(state);
            (self.results.wake)();
        };
        let requeue_retry = |inv: Invalidation| {
            let mut state = self.results.shared.lock();
            // If a newer invalidation for the same path is already queued, let
            // it supersede this retry (preserving stronger notification/renewal
            // flags) so an older stamp never runs after a newer validation.
            if let Some(newer) = state.invalidations.iter_mut().find(|q| q.path == inv.path) {
                if inv.keep_stamp.is_none() {
                    newer.keep_stamp = None;
                }
                if inv.notify == Notify::Always {
                    newer.notify = Notify::Always;
                }
                newer.renew_thumb |= inv.renew_thumb;
            } else {
                state.invalidations.push_front(inv);
            }
        };
        match purged {
            Ok(Ok(did_purge)) => {
                if did_purge || inv.notify == Notify::Always {
                    notify_ui(inv.path, inv.renew_thumb);
                }
            }
            Ok(Err(error)) => {
                inv.attempts += 1;
                if inv.attempts < MAX_INVALIDATE_ATTEMPTS {
                    requeue_retry(inv);
                } else {
                    self.results.send(EditResult::CacheError(error.to_string()));
                    if inv.notify == Notify::Always {
                        notify_ui(inv.path, inv.renew_thumb);
                    }
                }
            }
            Err(_) => {
                reopen(&self.cache, &self.previews);
                inv.attempts += 1;
                if inv.attempts < MAX_INVALIDATE_ATTEMPTS {
                    requeue_retry(inv);
                } else if inv.notify == Notify::Always {
                    notify_ui(inv.path, inv.renew_thumb);
                }
            }
        }
    }
    /// Keeps `image`, rendered from the file at `path` as `stamp` gives it,
    /// as its preview under `tag`, a variant of the edit `family`. A file
    /// changed, removed or unreachable since gets none of it
    /// ([`StoreOutcome::Stale`]), and that is not a cache failure.
    fn store(&self, path: &Path, family: &str, tag: &str, stamp: &Stamp, image: &image::RgbImage) {
        let stored = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut cache = cache(&self.cache);
            store_error(
                cache
                    .as_mut()?
                    .store_tagged(path, family, tag, stamp, image),
            )
        }));
        match stored {
            Ok(Some(error)) => self.results.send(EditResult::CacheError(error)),
            Ok(None) => {}
            Err(_) => reopen(&self.cache, &self.previews),
        }
    }
    /// Reloads mount hints outside `Shared::state` and advances `locality_gen`,
    /// expiring cached mount locality and per-job locality without discarding
    /// completed preview-cache misses.
    fn refresh_locality(&self, locality: &mut crate::platform::volume::LocalityCache) {
        *locality = crate::platform::volume::LocalityCache::load();
        let mut state = self.results.shared.lock();
        state.locality_gen = state.locality_gen.wrapping_add(1);
        state.locality_known.clear();
    }
    /// Probes mount locality for `dir` on a detached `edit-locality` thread so
    /// a stalled network `statfs` never stalls the edit scheduler or exit
    /// shutdown. Holds only a `Weak<Shared>` across the filesystem call so a
    /// stalled probe never retains a closed catalog's queue.
    fn probe_locality<P>(
        &self,
        dir: PathBuf,
        target: crate::platform::volume::LocalityTarget,
        generation: u64,
        probe: P,
    ) where
        P: Fn(&crate::platform::volume::LocalityTarget, &Path) -> (bool, bool) + Send + 'static,
    {
        let shared = Arc::downgrade(&self.results.shared);
        let key_on_err = target.key.clone();
        let dir_on_err = dir.clone();
        // Detached: a stalled network mount can hang `statfs` indefinitely, so
        // shutdown never joins this thread; it upgrades `Weak<Shared>` only
        // after probing and ignores results if closed or superseded.
        let spawned = std::thread::Builder::new()
            .name("edit-locality".into())
            .spawn(move || {
                struct ProbeFinished {
                    shared: std::sync::Weak<Shared>,
                    key: PathBuf,
                    generation: u64,
                }
                impl Drop for ProbeFinished {
                    fn drop(&mut self) {
                        if let Some(shared) = self.shared.upgrade() {
                            let mut state = shared.lock();
                            state.active_probes = state.active_probes.saturating_sub(1);
                            if let Some(gens) = state.probing_locality.get_mut(&self.key) {
                                if let Some(pos) = gens.iter().position(|&g| g == self.generation) {
                                    gens.remove(pos);
                                }
                                if gens.is_empty() {
                                    state.probing_locality.remove(&self.key);
                                }
                            }
                            shared.changed.notify_all();
                        }
                    }
                }
                let _done = ProbeFinished {
                    shared: shared.clone(),
                    key: target.key.clone(),
                    generation,
                };
                let (local, cacheable) =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| probe(&target, &dir)))
                        .unwrap_or((true, false));
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                let mut state = shared.lock();
                if state.closed || state.locality_gen != generation {
                    return;
                }
                if cacheable {
                    state.locality_known.insert(target.key, local);
                } else {
                    for q in &mut state.jobs {
                        if let EditJob::Render { path, .. } = &q.job
                            && path.parent().unwrap_or(path) == dir
                        {
                            q.local = Some((generation, local));
                        }
                    }
                }
            });
        if spawned.is_err() {
            let mut state = self.results.shared.lock();
            state.active_probes = state.active_probes.saturating_sub(1);
            if let Some(gens) = state.probing_locality.get_mut(&key_on_err) {
                if let Some(pos) = gens.iter().position(|&g| g == generation) {
                    gens.remove(pos);
                }
                if gens.is_empty() {
                    state.probing_locality.remove(&key_on_err);
                }
            }
            if state.locality_gen == generation {
                for q in &mut state.jobs {
                    if let EditJob::Render { path, .. } = &q.job
                        && path.parent().unwrap_or(path) == dir_on_err
                    {
                        q.local = Some((generation, true));
                    }
                }
            }
            self.results.shared.changed.notify_all();
        }
    }
    /// Answers the job at `index` from the cache, else renders it when
    /// `render`, else marks it to wait for a render.
    fn look(&self, index: usize, render: bool) {
        let (id, ticket, path, copy, source, ahead, display, ai, ai_upscale) = {
            let state = self.results.shared.lock();
            match &state.jobs[index].job {
                EditJob::Render {
                    id,
                    ticket,
                    path,
                    copy,
                    source,
                    ahead,
                    display,
                    develop: _,
                } => (
                    *id,
                    *ticket,
                    path.clone(),
                    copy.clone(),
                    source.clone(),
                    *ahead,
                    display.clone(),
                    state.ai.clone(),
                    state.ai_upscale.clone(),
                ),
                EditJob::Store { .. } | EditJob::Convert { .. } => {
                    unreachable!("stores and conversions are not looked up")
                }
            }
        };
        let tags: Vec<(&Path, String)> = std::iter::once(&path)
            .chain(&copy)
            .flat_map(|at| {
                preview_tags(at, &source, ai.as_ref(), ai_upscale.as_ref())
                    .into_iter()
                    .map(move |tag| (at.as_path(), tag))
            })
            .collect();
        let hit = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let cache = cache(&self.cache);
            let cache = cache.as_ref()?;
            tags.iter()
                .find_map(|(at, tag)| cache.load_tagged_cached(at, tag).ok().flatten())
        }))
        .unwrap_or_else(|_| {
            reopen(&self.cache, &self.previews);
            None
        });
        let mut state = self.results.shared.lock();
        match hit {
            Some(image) => {
                state.dirty_touches = true;
                state.jobs.remove(index);
                drop(state);
                self.results
                    .send(answer(&self.wanted, id, ticket, ahead, &display, image));
            }
            None if render => {
                drop(state);
                self.start(index);
            }
            None => state.jobs[index].missed = true,
        }
    }
    /// Renders the job at `index` on the pool of the pace it starts at. A
    /// photo asked ahead and not shown is not rendered once the pace has
    /// dropped or its list has gone since it was looked up, nor with no cache
    /// to keep it in (rendered when shown).
    fn start(&self, index: usize) {
        let shared = &self.results.shared;
        let no_cache = cache(&self.cache).is_none();
        let mut state = shared.lock();
        // Closed since it was looked up: nothing is rendered, nor answered.
        if state.closed {
            return;
        }
        // Embedded thumbnails became pending while this job was looked up: keep
        // it queued as a miss until thumbnails drain (or stall past
        // `thumb_stall_timeout`). Develop's own renders never wait on Library
        // thumbnails.
        let thumbs_blocking = state.thumbs_pending
            && state
                .thumbs_pending_since
                .is_none_or(|since| since.elapsed() < self.thumb_stall_timeout);
        if matches!(
            state.jobs[index].job,
            EditJob::Render { develop: false, .. }
        ) && thumbs_blocking
        {
            state.jobs[index].missed = true;
            return;
        }
        let local = state.jobs[index]
            .local
            .filter(|(job_gen, _)| *job_gen == state.locality_gen)
            .is_none_or(|(_, local)| local);
        let queued = state.jobs.remove(index);
        let EditJob::Render {
            id,
            ticket,
            path,
            source,
            ahead,
            display,
            ..
        } = queued.job
        else {
            unreachable!("stores and conversions are not rendered")
        };
        let ahead_only = ahead && !shown(&self.wanted, id);
        if ahead_only {
            let answer = if queued.dropped || state.pace == Pace::Background {
                Some(EditResult::Skipped(id, ticket))
            } else if !local || no_cache {
                Some(EditResult::Kept(id, ticket))
            } else {
                None
            };
            if let Some(answer) = answer {
                drop(state);
                self.results.send(answer);
                return;
            }
        }
        let remote = !local;
        let full = state.pace == Pace::Full && !remote;
        let ai = state.ai.clone();
        let ai_upscale = state.ai_upscale.clone();
        let libraries = state.libraries.clone();
        let slot = state.next_slot;
        state.next_slot += 1;
        let cancel = Arc::<AtomicBool>::default();
        state.running.push(Running {
            slot,
            id,
            full,
            ahead,
            remote,
            cancel: cancel.clone(),
            path: path.clone(),
        });
        drop(state);
        let (cache_at, previews, wanted, results, render, render_ai, profiles) = (
            self.cache.clone(),
            self.previews.clone(),
            self.wanted.clone(),
            self.results.clone(),
            self.render,
            self.render_ai,
            self.profiles,
        );
        let task = move || {
            let _finished = Finished(results.shared.clone(), slot);
            let mut cache_error = None;
            let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // Given up before it began: not even the file is read.
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let stamp = Stamp::read(&path).ok()?;
                // The defaults resolve against the profile library as it is when
                // the render reads it, which their request named as it was then.
                // A render made while the library differs, before or after
                // profiles were imported or removed, is shown but not kept, so
                // the request's identity never finds pixels of another library.
                let as_named = || {
                    source
                        .profile_library()
                        .is_none_or(|named| profiles(&libraries.profiles) == named)
                };
                let named_before = as_named();
                let (image, shows) =
                    match finished_entry(&path, &source, ai.as_ref(), ai_upscale.as_ref()) {
                        Some((file, FinishedAi::Denoise(entry))) => (
                            render_ai(
                                &path,
                                &libraries,
                                &file,
                                &source,
                                &entry,
                                Cancel::new(&cancel),
                            )
                            .ok()?,
                            PreviewAi::Finished,
                        ),
                        Some((file, FinishedAi::Upscale { cache, key })) => {
                            match render_edited_with_upscale(
                                &path,
                                &libraries,
                                &file,
                                &source,
                                &cache,
                                &key,
                                Cancel::new(&cancel),
                            )
                            .ok()?
                            {
                                Some(image) => (image, PreviewAi::Finished),
                                None => (
                                    render(&path, &libraries, &source, Cancel::new(&cancel))
                                        .ok()?,
                                    plain_of(&source),
                                ),
                            }
                        }
                        None => (
                            render(&path, &libraries, &source, Cancel::new(&cancel)).ok()?,
                            plain_of(&source),
                        ),
                    };
                // A file changed while it rendered is shown but not kept, and
                // that is not a cache failure.
                if named_before
                    && as_named()
                    && let Some(cache) = &mut *cache(&cache_at)
                {
                    cache_error = store_error(cache.store_tagged(
                        &path,
                        &source.tag(),
                        &source.preview_tag(shows),
                        &stamp,
                        &image,
                    ));
                }
                Some(image)
            }));
            let image = rendered.unwrap_or_else(|_| {
                reopen(&cache_at, &previews);
                None
            });
            if let Some(error) = cache_error {
                results.send(EditResult::CacheError(error));
            }
            results.send(if cancel.load(Ordering::Relaxed) {
                EditResult::Skipped(id, ticket)
            } else {
                match image {
                    Some(image) => answer(&wanted, id, ticket, ahead, &display, image),
                    None => EditResult::Failed(id, ticket),
                }
            });
        };
        match if full { &self.full } else { &self.background } {
            Some(pool) => pool.spawn(task),
            None => drop(std::thread::spawn(task)),
        }
    }
}
/// The cache failure a store came to, if any: a stale source is none.
fn store_error(stored: anyhow::Result<StoreOutcome>) -> Option<String> {
    stored.err().map(|error| error.to_string())
}
/// A preview for photo `id`: shown, converted to `display`, unless it was
/// asked ahead and the photo is not shown yet.
fn answer(
    wanted: &Wanted,
    id: PhotoId,
    ticket: u64,
    ahead: bool,
    display: &DisplayProfile,
    mut image: image::RgbImage,
) -> EditResult {
    if ahead && !shown(wanted, id) {
        EditResult::Kept(id, ticket)
    } else {
        display.convert(&mut image);
        EditResult::Ready(id, ticket, image)
    }
}
/// Whether photo `id` was shown last frame.
fn shown(wanted: &Wanted, id: PhotoId) -> bool {
    wanted
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&id)
}
/// Ends a render's slot however the render ends, panics included.
struct Finished(Arc<Shared>, u64);
impl Drop for Finished {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.running.retain(|r| r.slot != self.1);
        self.0.changed.notify_all();
    }
}
/// The worker's next step, waiting while there is none. A job leaves the
/// queue only by the step that does it, and only the worker removes jobs
/// (the UI appends), so an index stays valid until its step.
/// Whether `jobs[index]` is a render (not one asked ahead) that a later request
/// for the same photo replaced.
fn replaced(jobs: &[Queued], index: usize) -> bool {
    let EditJob::Render {
        id, ahead: false, ..
    } = &jobs[index].job
    else {
        return false;
    };
    jobs[index + 1..].iter().any(|later| {
        matches!(&later.job, EditJob::Render { id: other, ahead: false, .. } if other == id)
    })
}
fn next_step(
    shared: &Shared,
    wanted: &Wanted,
    full_renders: usize,
    locality_refresh_in: impl Fn() -> Duration,
    target_of: impl Fn(&Path) -> crate::platform::volume::LocalityTarget,
    cached_local: impl Fn(&State, &Path) -> Option<bool>,
    thumb_stall_timeout: Duration,
) -> Step {
    let mut state = shared.lock();
    loop {
        // Cache invalidations first — including before exiting — so re-queued
        // lookups or the next session never hit stale rows.
        if let Some(inv) = state.invalidations.pop_front() {
            return Step::Invalidate(inv);
        }
        if state.closed {
            // Once the renders under way have stopped, as their cancel asks.
            if state.running.is_empty() {
                return Step::Exit;
            }
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
            continue;
        }
        // Stores and conversions first: they are cheap and keep and show
        // Develop's renders.
        if let Some(index) = state
            .jobs
            .iter()
            .position(|q| matches!(q.job, EditJob::Convert { .. }))
        {
            let EditJob::Convert {
                id,
                ticket,
                image,
                display,
            } = state.jobs.remove(index).job
            else {
                unreachable!()
            };
            return Step::Convert(id, ticket, image, display);
        }
        if let Some(index) = state
            .jobs
            .iter()
            .position(|q| matches!(q.job, EditJob::Store { .. }))
        {
            let EditJob::Store {
                path,
                family,
                tag,
                stamp,
                image,
            } = state.jobs.remove(index).job
            else {
                unreachable!()
            };
            return Step::Store(path, family, tag, stamp, image);
        }
        // A request a later one for the same photo replaced, as Develop asks
        // again while its edit changes, is answered without a render: only the
        // latest one's result is shown.
        if let Some(index) = (0..state.jobs.len()).find(|&i| replaced(&state.jobs, i)) {
            let EditJob::Render { id, ticket, .. } = state.jobs.remove(index).job else {
                unreachable!()
            };
            return Step::Skip(id, ticket);
        }
        let shown = wanted.lock().unwrap().clone();
        let full = state.pace == Pace::Full;
        // Out of view, or asked ahead at a pace that renders none ahead, or for
        // a list no longer shown.
        if let Some(index) = state.jobs.iter().position(|q| match &q.job {
            EditJob::Render {
                id, ahead, develop, ..
            } => !develop && !shown.contains(id) && (!ahead || !full || q.dropped),
            EditJob::Store { .. } | EditJob::Convert { .. } => false,
        }) {
            let EditJob::Render { id, ticket, .. } = state.jobs.remove(index).job else {
                unreachable!()
            };
            return Step::Skip(id, ticket);
        }
        if state.jobs.is_empty() {
            if state.dirty_touches {
                state.dirty_touches = false;
                return Step::FlushTouches;
            }
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
            continue;
        }
        // Refresh expired mount hints after waking from idle and before any
        // locality-dependent admission decision (runs outside `Shared::state`).
        let refresh_in = locality_refresh_in();
        if refresh_in.is_zero() {
            return Step::RefreshLocality;
        }
        // Every job left is a render: of a photo shown, a Develop edit, or
        // asked ahead.
        let generation = state.locality_gen;
        let is_develop = |q: &Queued| matches!(&q.job, EditJob::Render { develop: true, .. });
        let urgent = |q: &Queued| matches!(&q.job, EditJob::Render { id, develop, .. } if *develop || shown.contains(id));
        fn dir_of(q: &Queued) -> Option<&Path> {
            match &q.job {
                EditJob::Render { path, .. } => Some(path.parent().unwrap_or(path)),
                EditJob::Store { .. } | EditJob::Convert { .. } => None,
            }
        }
        let locality_of = |state: &State, q: &Queued| -> Option<bool> {
            if let Some((job_gen, local)) = q.local
                && job_gen == generation
            {
                return Some(local);
            }
            let dir = dir_of(q)?;
            let target = target_of(dir);
            if let Some(local) = cached_local(state, &target.key) {
                return Some(local);
            }
            // If every probe slot is already occupied by stalled mounts, fall
            // back conservatively to remote (`false`) for unprobed keys (not
            // already hung in `probing_locality`) so visible renders and
            // Develop edits still make progress without granting unconfirmed
            // mounts full-pace or speculative ahead privileges.
            (state.active_probes >= MAX_LOCALITY_PROBES
                && !state.probing_locality.contains_key(&target.key))
            .then_some(false)
        };
        let free = state.running.len() < renders_at(state.pace, full_renders);
        let remote_free = state.running.iter().filter(|r| r.remote).count() < REMOTE_RENDERS;
        // One render of a file at a time, so its virtual copies share one Camera
        // Look fit (`camera_look::default_profile`): renders on the pool don't
        // wait for each other's fits, as that could deadlock, but fit a file
        // themselves. A second waits here instead, outside the pool.
        let rendering = |state: &State, q: &Queued| match &q.job {
            EditJob::Render { path, .. } => state.running.iter().any(|r| &r.path == path),
            EditJob::Store { .. } | EditJob::Convert { .. } => false,
        };
        let thumbs_blocking = state.thumbs_pending
            && state
                .thumbs_pending_since
                .is_none_or(|since| since.elapsed() < thumb_stall_timeout);
        let pace_allows = |q: &Queued| is_develop(q) || !thumbs_blocking;
        // Photos shown (and Develop's own edits), the latest first: always
        // check the local preview cache before waiting on any mount-locality
        // probe. On a miss, render immediately only when locality is already
        // known and allows starting a render now.
        if let Some(index) = state.jobs.iter().rposition(|q| urgent(q) && !q.missed) {
            let can_render_now = {
                let q = &state.jobs[index];
                if free && pace_allows(q) && !rendering(&state, q) {
                    locality_of(&state, q)
                } else {
                    None
                }
            };
            if let Some(local) = can_render_now {
                state.jobs[index].local = Some((generation, local));
                return Step::Look(index, local || remote_free);
            }
            return Step::Look(index, false);
        }
        if free {
            // Start any urgent miss whose locality is already known and
            // permitted so a pending probe on another mount never blocks it.
            if let Some((index, local)) =
                state.jobs.iter().enumerate().rev().find_map(|(index, q)| {
                    if !(urgent(q) && pace_allows(q) && !rendering(&state, q)) {
                        return None;
                    }
                    let local = locality_of(&state, q)?;
                    (local || remote_free).then_some((index, local))
                })
            {
                state.jobs[index].local = Some((generation, local));
                return Step::Render(index);
            }
            // Start an off-thread locality probe for an urgent miss on an
            // unclassified mount (at most one active probe per mount key per
            // epoch, capped per key by `MAX_PROBES_PER_KEY` and globally by
            // `MAX_LOCALITY_PROBES`).
            let can_probe = |state: &State, key: &Path| {
                state.active_probes < MAX_LOCALITY_PROBES
                    && state.probing_locality.get(key).is_none_or(|gens| {
                        gens.len() < MAX_PROBES_PER_KEY && !gens.contains(&generation)
                    })
            };
            let reserve_probe = |state: &mut State, key: PathBuf| {
                state
                    .probing_locality
                    .entry(key)
                    .or_default()
                    .push(generation);
                state.active_probes += 1;
            };
            if let Some((dir, target)) = state.jobs.iter().rev().find_map(|q| {
                if !(urgent(q) && pace_allows(q) && !rendering(&state, q)) {
                    return None;
                }
                if locality_of(&state, q).is_some() {
                    return None;
                }
                let dir = dir_of(q)?;
                let target = target_of(dir);
                can_probe(&state, &target.key).then(|| (dir.to_path_buf(), target))
            }) {
                reserve_probe(&mut state, target.key.clone());
                return Step::ProbeLocality {
                    dir,
                    target,
                    generation,
                };
            }
            // Then the ones asked ahead, in the order asked, once embedded
            // thumbnails have drained. Off-screen ahead jobs on non-local
            // mounts answer `Kept` without touching the network. Keep the last
            // render slot free while an eligible visible miss is being
            // classified so speculative work does not block it.
            if !state.thumbs_pending {
                let urgent_probing = state.jobs.iter().any(|q| {
                    urgent(q)
                        && pace_allows(q)
                        && !rendering(&state, q)
                        && locality_of(&state, q).is_none()
                });
                let spare_for_ahead =
                    state.running.len() + 1 < renders_at(state.pace, full_renders);
                if let Some((index, local)) =
                    state.jobs.iter().enumerate().find_map(|(index, q)| {
                        if urgent(q) || rendering(&state, q) {
                            return None;
                        }
                        let local = locality_of(&state, q)?;
                        if local && urgent_probing && !spare_for_ahead {
                            return None;
                        }
                        Some((index, local))
                    })
                {
                    state.jobs[index].local = Some((generation, local));
                    if !local {
                        let EditJob::Render { id, ticket, .. } = state.jobs.remove(index).job
                        else {
                            unreachable!()
                        };
                        return Step::Kept(id, ticket);
                    }
                    return if state.jobs[index].missed {
                        Step::Render(index)
                    } else {
                        Step::Look(index, true)
                    };
                }
                if let Some((dir, target)) = state.jobs.iter().find_map(|q| {
                    if urgent(q) || rendering(&state, q) || locality_of(&state, q).is_some() {
                        return None;
                    }
                    let dir = dir_of(q)?;
                    let target = target_of(dir);
                    can_probe(&state, &target.key).then(|| (dir.to_path_buf(), target))
                }) {
                    reserve_probe(&mut state, target.key.clone());
                    return Step::ProbeLocality {
                        dir,
                        target,
                        generation,
                    };
                }
            }
        }
        if state.dirty_touches {
            state.dirty_touches = false;
            return Step::FlushTouches;
        }
        let mut timeout: Option<Duration> = None;
        if thumbs_blocking && let Some(since) = state.thumbs_pending_since {
            let rem = thumb_stall_timeout.saturating_sub(since.elapsed());
            timeout = Some(timeout.map_or(rem, |cur| cur.min(rem)));
        }
        if !state.probing_locality.is_empty() {
            timeout = Some(timeout.map_or(refresh_in, |cur| cur.min(refresh_in)));
        }
        state = match timeout {
            Some(wait_for) => {
                shared
                    .changed
                    .wait_timeout(state, wait_for.max(Duration::from_millis(1)))
                    .unwrap_or_else(|e| e.into_inner())
                    .0
            }
            None => shared
                .changed
                .wait(state)
                .unwrap_or_else(|e| e.into_inner()),
        };
    }
}

#[cfg(test)]
#[path = "edits_tests.rs"]
mod tests;
