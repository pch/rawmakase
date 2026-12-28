//! The previews the grid and filmstrip draw, as plain CPU RGB buffers: each
//! file's embedded preview, and each photo's edited preview once rendered. Both
//! are bounded; requests go to the workers in `previews`, and results are
//! matched to the latest request so a late or stale render never shows. The
//! `egui` texture adapter in `texture_cache` uploads these buffers on demand.
use super::previews::{
    edits::{EditJob, EditQueue, EditResult, Pace, Wanted, spawn_edited},
    progress::Progress,
    source::{EditSource, PreviewAi},
    thumbnails::{PreviewResult, ShownFiles, ThumbEpochs, ThumbJob, spawn_with_default_thumbnail},
};
use super::zoom::Turn;
use crate::app::image_buffer::RgbBuffer;
use crate::app::preferences::display_profile::DisplayProfile;
use crate::app::shell::host::Wake;
use crate::catalog::{Photo, PhotoId};
use crate::model::orientation::Orientation;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    thread::JoinHandle,
};

/// Which preview buffer is currently available for a photo.
pub enum PreviewBuffer<'a> {
    Edited(PhotoId, &'a RgbBuffer),
    Thumb(&'a Path, &'a RgbBuffer),
}

/// Independent thumbnail/edited-preview consumer whose active demand is
/// unioned with every other active consumer by [`PreviewTextures`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewSlot {
    Grid,
    Filmstrip,
    Loupe,
    Survey,
    Compare,
}

impl PreviewSlot {
    pub const COUNT: usize = 5;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Grid,
        Self::Filmstrip,
        Self::Loupe,
        Self::Survey,
        Self::Compare,
    ];
    pub const fn index(self) -> usize {
        match self {
            Self::Grid => 0,
            Self::Filmstrip => 1,
            Self::Loupe => 2,
            Self::Survey => 3,
            Self::Compare => 4,
        }
    }
}

/// Active thumbnail and edited-preview demand owned by one [`PreviewSlot`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotDemand {
    pub files: HashSet<PathBuf>,
    pub photos: HashSet<PhotoId>,
    /// Minimum cache capacity required while this consumer is visible (e.g.
    /// Survey showing more than `KEPT` photos at once).
    pub shown_at_once: usize,
}

impl SlotDemand {
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.photos.is_empty() && self.shown_at_once == 0
    }
    fn clear(&mut self) {
        self.files.clear();
        self.photos.clear();
        self.shown_at_once = 0;
    }
}

/// Textures kept per cache; older ones not shown are dropped first.
const KEPT: usize = 192;
/// Photos asked for ahead at once; looked at for it in a frame; whose edit
/// is read from the catalog for it in a frame, on the UI thread; and asked
/// for ahead from one view, a small part of what the preview cache keeps, so
/// none pushes out another or the embedded previews.
const AHEAD: usize = 32;
const AHEAD_SCAN: usize = 256;
const AHEAD_LOOKUPS: usize = 16;
const AHEAD_WINDOW: usize = 500;

type Variant = (Option<Orientation>, RgbBuffer, Turn);

pub struct PreviewTextures {
    /// Copies share the file's thumbnail unless Lightroom turned them differently.
    thumbs: HashMap<PathBuf, Vec<Variant>>,
    pub thumb_order: VecDeque<PathBuf>,
    pub pending: HashSet<PathBuf>,
    /// Visible thumbnail paths whose `try_send` hit a full `thumb_tx` channel
    /// and will be retried on the next frame; keeps edited previews yielding
    /// even if `pending` drains before the next draw pass queues them.
    deferred_thumbs: HashMap<PathBuf, Option<Orientation>>,
    pub failed: HashSet<PathBuf>,
    /// Files saved again since their thumbnail was made: it stays shown and
    /// is made again the next time it is shown.
    /// Each with whether a request made before the save is still out: what
    /// it brings back may be of the version before, so it is dropped.
    pub renew: HashMap<PathBuf, bool>,
    pub thumb_tx: SyncSender<ThumbJob>,
    pub thumb_rx: Receiver<PreviewResult>,
    /// Edited previews: rendered from each photo's edit on a second worker.
    pub edit_tx: EditQueue,
    pub edit_rx: Receiver<EditResult>,
    /// Photos with an edited preview requested, by the ticket of the latest
    /// request; results of earlier requests are dropped.
    pub edited_requested: HashMap<PhotoId, u64>,
    /// Photos whose latest request found no edit, so nothing was rendered.
    /// Should the file's embedded preview fail, the photo is asked about
    /// again and developed with the defaults instead.
    unedited: HashSet<PhotoId>,
    /// Photos whose edit was written elsewhere (Sync, its Undo) since their
    /// edited preview was rendered: the old one stays shown until the new one
    /// comes, and the grid and filmstrip mark them meanwhile.
    renewing: HashSet<PhotoId>,
    /// Requests for previews developed with the defaults in place of the
    /// embedded preview their file can't give, by ticket, with the file,
    /// until their results come back.
    pub stand_ins: HashMap<u64, PathBuf>,
    /// Photos whose latest developed stand-in failed, its file offline say, by
    /// the ticket of that request; tried again by [`Self::retry_failed`].
    stand_ins_failed: HashMap<PhotoId, u64>,
    /// Offline photos' up-to-date editable previews, by photo: where Develop's
    /// renders of a photo opened from its copy are looked up too.
    copies: HashMap<PhotoId, PathBuf>,
    next_ticket: u64,
    /// Active demand per consumer slot, unioned into `shown_files`,
    /// `shown_photos` and `shown_at_once`.
    slots: [SlotDemand; PreviewSlot::COUNT],
    /// In-flight pass accumulators for immediate-mode consumers between
    /// [`Self::begin_slot`] and [`Self::commit_slot`].
    staging: [Option<SlotDemand>; PreviewSlot::COUNT],
    /// Whether any consumer has published or cleared demand yet; until then,
    /// `thumb_shown` stays `None` so early requests are not skipped.
    published: bool,
    edit_wanted: Wanted,
    /// Current union of demanded files as the thumbnail workers see them:
    /// a request for a file no longer shown in any slot is skipped.
    pub thumb_shown: ShownFiles,
    /// Per-path invalidation generations shared with thumbnail workers so an
    /// in-flight decode of a pre-rewrite file does not write stale pixels back
    /// after a purge.
    thumb_epochs: ThumbEpochs,
    /// Edited previews of photos shown queued and not yet back.
    pub edits_pending: usize,
    /// In-flight foreground edited-preview render jobs (`request_edited_in`
    /// and `render_edited`), keyed by ticket -> `(photo, develop)`. Excludes
    /// off-screen `ahead` renders and CPU-only `Convert` jobs so background
    /// catalog readers pause only for visible or Develop-requested file reads.
    pending_edits: HashMap<u64, (PhotoId, bool)>,
    /// Number of in-flight CPU-only `EditJob::Convert` jobs per ticket (from
    /// [`Self::show_built`]), which reuse the latest request's ticket and
    /// always answer with [`EditResult::Ready`]. Tracked separately so a
    /// conversion finishing does not clear an in-flight `Render` sharing the
    /// same ticket from `pending_edits`, `ahead`, or `stand_ins`.
    pending_converts: HashMap<u64, usize>,
    /// Whether `edit_tx` has been told that embedded thumbnails are pending.
    thumbs_pending: bool,
    /// How fast edited previews are rendered, as last told the worker.
    pace: Pace,
    /// Tickets of the edited previews asked for ahead and not yet back.
    pub ahead: HashSet<u64>,
    /// Photos asked for ahead and answered (kept in the cache, or failed),
    /// asked again only when shown, until forgotten.
    pub kept: HashSet<PhotoId>,
    /// Where asking ahead got to: the list (by its version), start position,
    /// and mount-filter version, plus how far past `start` photos have been
    /// asked about.
    ahead_scan: ((u64, usize, u64), usize),
    /// Previews showing each photo's edit, by photo.
    edited: HashMap<PhotoId, RgbBuffer>,
    pub edited_order: VecDeque<PhotoId>,
    /// Bumped whenever `thumbs` or `edited` changes, so UI texture adapters
    /// sync or prune in O(1) when unchanged.
    revision: u64,
    /// Host wake callback invoked when queuing work or finishing frames.
    wake: Wake,
    pub progress: Progress,
    /// Combined minimum cache capacity across active consumer slots (e.g. a
    /// large survey); never fewer textures are kept.
    shown_at_once: usize,
    /// Union of files and photos currently demanded across all consumer slots.
    /// Never fewer textures are kept, and these are never the ones dropped, so
    /// a grid of more cells than [`KEPT`] doesn't drop thumbnails it shows.
    shown_files: HashSet<PathBuf>,
    shown_photos: HashSet<PhotoId>,
    /// The two workers, to wait for at exit.
    threads: [Option<JoinHandle<()>>; 2],
    /// The monitor profile every texture here is converted to, which each
    /// request captures; a result converted for another is dropped.
    pub display: DisplayProfile,
}
impl PreviewTextures {
    /// Starts both preview workers on the shared disk cache.
    pub fn new(wake: Wake) -> Self {
        Self::with_cache(wake, crate::catalog_environment::previews().clone())
    }
    /// Starts both preview workers on the disk cache at `cache`.
    pub fn with_cache(wake: Wake, cache: crate::catalog::preview_cache::Previews) -> Self {
        let thumb_shown = ShownFiles::default();
        let thumb_epochs = ThumbEpochs::default();
        let (thumb_tx, thumb_rx, thumbs) = spawn_with_default_thumbnail(
            cache.clone(),
            wake.clone(),
            thumb_shown.clone(),
            thumb_epochs.clone(),
        );
        let edit_wanted = Wanted::default();
        // A library replaced by another catalog closes its queue as it is
        // dropped, which cancels its edited previews; the thumbnail workers
        // end once their channels are dropped with it.
        let (edit_tx, edit_rx, edits) = spawn_edited(cache, edit_wanted.clone(), wake.clone());
        Self {
            thumbs: HashMap::new(),
            thumb_order: VecDeque::new(),
            pending: HashSet::new(),
            deferred_thumbs: HashMap::new(),
            failed: HashSet::new(),
            renew: HashMap::new(),
            thumb_tx,
            thumb_rx,
            edit_tx,
            edit_rx,
            edited_requested: HashMap::new(),
            unedited: HashSet::new(),
            renewing: HashSet::new(),
            stand_ins: HashMap::new(),
            stand_ins_failed: HashMap::new(),
            copies: HashMap::new(),
            next_ticket: 0,
            slots: std::array::from_fn(|_| SlotDemand::default()),
            staging: std::array::from_fn(|_| None),
            published: false,
            edit_wanted,
            thumb_shown,
            thumb_epochs,
            edits_pending: 0,
            pending_edits: HashMap::new(),
            pending_converts: HashMap::new(),
            thumbs_pending: false,
            pace: Pace::Background,
            ahead: HashSet::new(),
            kept: HashSet::new(),
            ahead_scan: ((0, 0, 0), 0),
            edited: HashMap::new(),
            edited_order: VecDeque::new(),
            revision: 0,
            wake,
            progress: Progress::default(),
            shown_at_once: 0,
            shown_files: HashSet::new(),
            shown_photos: HashSet::new(),
            threads: [Some(thumbs), Some(edits)],
            display: DisplayProfile::default(),
        }
    }
    /// Closes the edited previews' queue, which cancels the renders under way,
    /// and drops the thumbnail workers' channels, so neither waits for the grid;
    /// the workers are then waited for at exit.
    pub fn close(&mut self) -> [crate::app::task::lifecycle::Stopping; 2] {
        self.pending.clear();
        self.deferred_thumbs.clear();
        self.pending_edits.clear();
        self.pending_converts.clear();
        self.edits_pending = 0;
        self.ahead.clear();
        self.stand_ins.clear();
        self.progress.clear_pending();
        self.sync_thumbnails_pending();
        self.edit_tx.close();
        self.thumb_tx = mpsc::sync_channel(0).0;
        self.thumb_rx = mpsc::sync_channel(0).1;
        self.edit_rx = mpsc::channel().1;
        self.threads
            .each_mut()
            .map(|thread| crate::app::task::lifecycle::Stopping::new(thread.take()))
    }
    /// Monotonic revision incremented whenever cached preview buffers change.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Iterates embedded thumbnail entries for the UI texture adapter to upload
    /// and consume CPU pixel payloads without allowing structural map edits
    /// that would bypass `revision`.
    pub fn iter_thumbs_mut(&mut self) -> impl Iterator<Item = (&PathBuf, &mut RgbBuffer)> {
        self.thumbs
            .iter_mut()
            .flat_map(|(path, variants)| variants.iter_mut().map(move |(_, buf, _)| (path, buf)))
    }
    /// Iterates edited preview entries for the UI texture adapter to upload
    /// and consume CPU pixel payloads without allowing structural map edits
    /// that would bypass `revision`.
    pub fn iter_edited_mut(&mut self) -> impl Iterator<Item = (PhotoId, &mut RgbBuffer)> {
        self.edited.iter_mut().map(|(&id, buf)| (id, buf))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn thumbs(&self) -> &HashMap<PathBuf, Vec<Variant>> {
        &self.thumbs
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn edited(&self) -> &HashMap<PhotoId, RgbBuffer> {
        &self.edited
    }
    pub fn has_thumb_gen(&self, path: &Path, generation: u64) -> bool {
        self.thumbs.get(path).is_some_and(|variants| {
            variants
                .iter()
                .any(|(_, b, _)| b.generation() == generation)
        })
    }
    pub fn has_edited_gen(&self, id: PhotoId, generation: u64) -> bool {
        self.edited
            .get(&id)
            .is_some_and(|b| b.generation() == generation)
    }
    /// Converts to `display` from now on: the buffers converted for another
    /// go, and are asked for again when shown. Results on their way were
    /// converted for the old one and are dropped: thumbnails by the profile
    /// they carry, edited previews by their tickets, no longer the latest.
    pub fn set_display(&mut self, display: DisplayProfile) {
        if self.display == display {
            return;
        }
        self.display = display;
        if !self.thumbs.is_empty() || !self.edited.is_empty() {
            self.thumbs.clear();
            self.thumb_order.clear();
            self.edited.clear();
            self.edited_order.clear();
            self.revision += 1;
        }
        self.edited_requested.clear();
        self.unedited.clear();
        self.ahead_scan.1 = 0;
    }
    /// Takes every finished preview. Drain in every workspace so the bounded
    /// worker never waits for the grid.
    pub fn poll(&mut self) {
        let mut got_thumb = false;
        loop {
            let result = match self.thumb_rx.try_recv() {
                Ok(result) => {
                    got_thumb = true;
                    result
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Thumbnail workers have exited: clear pending/deferred
                    // tracking and in-flight progress counts so busy state and
                    // edited-preview gating never stay stuck on a dead worker.
                    self.pending.clear();
                    self.deferred_thumbs.clear();
                    self.progress.clear_pending();
                    break;
                }
            };
            self.progress.finish(&result);
            let PreviewResult {
                target,
                turn,
                path,
                image: im,
                display,
                skipped,
                ..
            } = result;
            self.pending.remove(&path);
            if let Some(before) = self.renew.get_mut(&path) {
                if std::mem::take(before) {
                    // Asked for before the save: asked for again once shown.
                    continue;
                }
                if !skipped {
                    self.renew.remove(&path);
                    if im.is_some()
                        && display == self.display
                        && self.thumbs.remove(&path).is_some()
                    {
                        self.thumb_order.retain(|p| p != &path);
                        self.revision += 1;
                    }
                }
            }
            // Converted for a monitor profile no longer used: asked for
            // again once shown, as one skipped is.
            let stale = display != self.display;
            match im.filter(|_| !stale) {
                Some(im) => {
                    // An unmarked offline thumbnail is still the file's, not the requested
                    // orientation. Try the oriented variant again when the drive returns.
                    if target.is_some() && turn.is_none() {
                        self.failed.insert(path.clone());
                    }
                    let verified = target.filter(|_| turn.is_some());
                    self.insert_variant(path, verified, &im, turn.unwrap_or_default());
                }
                // Asked for again once it is shown again.
                None if skipped || stale => {}
                None => {
                    self.deferred_thumbs.remove(&path);
                    self.failed.insert(path);
                }
            }
        }
        if got_thumb {
            self.edit_tx.note_thumbnail_progress();
        }
        self.sync_thumbnails_pending();
        loop {
            let result = match self.edit_rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Edited-preview worker exited: clear pending tracking so
                    // foreground busy state never stays stuck on a dead worker.
                    self.pending_edits.clear();
                    self.pending_converts.clear();
                    self.edits_pending = 0;
                    self.ahead.clear();
                    self.stand_ins.clear();
                    break;
                }
            };
            let (id, ticket) = match &result {
                EditResult::CacheError(error) => {
                    self.progress.cache_failed(error.clone());
                    continue;
                }
                EditResult::Ready(id, ticket, _)
                | EditResult::Kept(id, ticket)
                | EditResult::Skipped(id, ticket)
                | EditResult::Failed(id, ticket) => (*id, *ticket),
            };
            // `EditJob::Convert` reuses the photo's latest ticket and always
            // returns `EditResult::Ready`. Account for it separately so a
            // conversion finishing does not clear an in-flight `Render` with
            // the same ticket from `pending_edits`, `ahead`, or `stand_ins`.
            let from_convert = matches!(result, EditResult::Ready(..))
                && match self.pending_converts.get_mut(&ticket) {
                    Some(count) => {
                        *count -= 1;
                        if *count == 0 {
                            self.pending_converts.remove(&ticket);
                        }
                        true
                    }
                    None => false,
                };
            let ahead = if from_convert {
                self.edits_pending = self.edits_pending.saturating_sub(1);
                false
            } else {
                self.pending_edits.remove(&ticket);
                let ahead = self.ahead.remove(&ticket);
                let stand_in = self.stand_ins.remove(&ticket);
                if !ahead && stand_in.is_none() {
                    self.edits_pending = self.edits_pending.saturating_sub(1);
                }
                // A file developed in place of its embedded preview is
                // unavailable only when that fails too.
                if let (EditResult::Failed(..), Some(path), true) = (
                    &result,
                    &stand_in,
                    self.edited_requested.get(&id) == Some(&ticket),
                ) {
                    self.progress.not_developed(path);
                    self.stand_ins_failed.insert(id, ticket);
                }
                ahead
            };
            let latest = self.edited_requested.get(&id) == Some(&ticket);
            match result {
                EditResult::Ready(_, _, im) if latest => self.insert_edited(id, &im),
                // Asked again when shown, from the cache; one that failed ahead
                // (its file offline, say) is tried again then, not before.
                EditResult::Kept(..) if latest => {
                    self.edited_requested.remove(&id);
                    self.kept.insert(id);
                }
                EditResult::Failed(..) if latest && ahead => {
                    self.edited_requested.remove(&id);
                    self.kept.insert(id);
                }
                // Nothing new is coming. An edit written over since it was
                // rendered goes, so the file's own preview shows rather than
                // an edit the photo no longer has.
                EditResult::Failed(..) if latest => {
                    if self.renewing.remove(&id) && self.edited.remove(&id).is_some() {
                        self.edited_order.retain(|other| *other != id);
                        self.revision += 1;
                    }
                }
                EditResult::Skipped(..) if latest => {
                    self.edited_requested.remove(&id);
                    // Given up for Develop, or out of view: ask ahead again later.
                    self.ahead_scan.1 = 0;
                }
                _ => {}
            }
        }
    }
    /// Begins collecting a fresh pass of demand for `slot` without disturbing
    /// any other consumer slot (or `slot`'s previously committed demand until
    /// [`Self::commit_slot`]).
    pub fn begin_slot(&mut self, slot: PreviewSlot) {
        self.staging[slot.index()] = Some(SlotDemand::default());
    }
    /// Commits the demand collected for `slot` since [`Self::begin_slot`],
    /// recording its `shown_at_once` floor and recomputing the cross-consumer
    /// union published to workers.
    pub fn commit_slot(&mut self, slot: PreviewSlot, shown_at_once: usize) {
        let mut demand = self.staging[slot.index()].take().unwrap_or_default();
        demand.shown_at_once = shown_at_once;
        self.slots[slot.index()] = demand;
        self.recompute_demand();
    }
    /// Replaces `slot`'s active demand directly (for retained-mode frontends
    /// and deterministic tests) and republishes the union across all slots.
    pub fn set_slot_demand(&mut self, slot: PreviewSlot, demand: SlotDemand) {
        self.staging[slot.index()] = None;
        self.slots[slot.index()] = demand;
        self.recompute_demand();
    }
    /// Clears `slot`'s active and staged demand (when that view is hidden or
    /// closed) without clobbering any other consumer slot.
    pub fn clear_slot(&mut self, slot: PreviewSlot) {
        let idx = slot.index();
        if self.slots[idx].is_empty() && self.staging[idx].is_none() && self.published {
            return;
        }
        self.slots[idx].clear();
        self.staging[idx] = None;
        self.recompute_demand();
    }
    /// Recomputes `shown_files`, `shown_photos` and `shown_at_once` as the
    /// union across every active (and any currently staging) consumer slot,
    /// then publishes that union to both preview workers.
    fn recompute_demand(&mut self) {
        self.published = true;
        self.shown_files.clear();
        self.shown_photos.clear();
        self.shown_at_once = 0;
        for slot in &self.slots {
            self.shown_files.extend(slot.files.iter().cloned());
            self.shown_photos.extend(slot.photos.iter().copied());
            self.shown_at_once = self.shown_at_once.saturating_add(slot.shown_at_once);
        }
        for staging in self.staging.iter().flatten() {
            self.shown_files.extend(staging.files.iter().cloned());
            self.shown_photos.extend(staging.photos.iter().copied());
            self.shown_at_once = self.shown_at_once.saturating_add(staging.shown_at_once);
        }
        *self
            .thumb_shown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(self.shown_files.clone());
        *self.edit_wanted.lock().unwrap() = self.shown_photos.clone();
        self.deferred_thumbs
            .retain(|path, _| self.shown_files.contains(path));
        self.sync_thumbnails_pending();
        if self.thumbs_pending {
            self.edit_tx.cancel_offscreen_ahead();
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn slot_contains_photo(&self, id: PhotoId) -> bool {
        self.slots.iter().any(|s| s.photos.contains(&id))
            || self
                .staging
                .iter()
                .flatten()
                .any(|s| s.photos.contains(&id))
            || self.shown_photos.contains(&id)
    }
    /// How many textures of each kind are kept: [`KEPT`], or as many as are
    /// shown at once across all active consumer slots.
    fn kept(&self) -> usize {
        KEPT.max(self.shown_at_once).max(self.shown_photos.len())
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn insert_thumb(&mut self, path: PathBuf, im: &image::RgbImage) {
        self.insert_variant(path, None, im, Turn::default());
    }
    fn insert_variant(
        &mut self,
        path: PathBuf,
        target: Option<Orientation>,
        im: &image::RgbImage,
        turn: Turn,
    ) {
        self.deferred_thumbs.remove(&path);
        if !self.thumbs.contains_key(&path) {
            while self.thumbs.len() >= self.kept() {
                match oldest_not_shown(&mut self.thumb_order, &self.shown_files) {
                    Some(old) => {
                        self.thumbs.remove(&old);
                    }
                    // Every one kept is shown and this one isn't: it is the
                    // one not kept, asked for again once shown.
                    None if !self.shown_files.contains(&path) => return,
                    None => match self.thumb_order.pop_front() {
                        Some(old) => {
                            self.thumbs.remove(&old);
                        }
                        None => break,
                    },
                }
            }
            self.thumb_order.push_back(path.clone());
        }
        let buffer = RgbBuffer::from_rgb_image(im);
        let variants = self.thumbs.entry(path).or_default();
        variants.retain(|(o, ..)| *o != target);
        variants.push((target, buffer, turn));
        self.revision += 1;
    }
    pub fn insert_edited(&mut self, id: PhotoId, im: &image::RgbImage) {
        if !self.edited.contains_key(&id) {
            while self.edited.len() >= self.kept() {
                let old = match oldest_not_shown(&mut self.edited_order, &self.shown_photos) {
                    Some(old) => old,
                    // As for thumbnails: not kept, so asked for again.
                    None if !self.shown_photos.contains(&id) => {
                        self.edited_requested.remove(&id);
                        return;
                    }
                    None => match self.edited_order.pop_front() {
                        Some(old) => old,
                        None => break,
                    },
                };
                self.edited.remove(&old);
                self.edited_requested.remove(&old);
            }
            self.edited_order.push_back(id);
        }
        let buffer = RgbBuffer::from_rgb_image(im);
        self.edited.insert(id, buffer);
        self.renewing.remove(&id);
        self.revision += 1;
    }
    /// Shows `image`, an sRGB preview of photo `id`'s edit answering its
    /// request `ticket`: at once without a monitor profile, else once the
    /// worker has converted it, the one shown until then staying.
    fn show_edited(&mut self, id: PhotoId, ticket: u64, image: &image::RgbImage) {
        if !self.display.converts() {
            self.insert_edited(id, image);
        } else if self
            .edit_tx
            .send(EditJob::Convert {
                id,
                ticket,
                image: image.clone(),
                display: self.display.clone(),
            })
            .is_ok()
        {
            self.edits_pending += 1;
            *self.pending_converts.entry(ticket).or_insert(0) += 1;
        }
    }
    /// Shows a preview built for photo `id` (Build Standard-Sized Previews)
    /// as its edited thumbnail, answering its latest request.
    pub fn show_built(&mut self, id: PhotoId, image: &image::RgbImage) {
        match self.edited_requested.get(&id).copied() {
            Some(ticket) => self.show_edited(id, ticket, image),
            None if !self.display.converts() => self.insert_edited(id, image),
            None => {}
        }
    }
    /// The ticket of the photo's latest edited preview request, if any.
    pub fn edited_ticket(&self, id: PhotoId) -> Option<u64> {
        self.edited_requested.get(&id).copied()
    }
    fn ticket(&mut self) -> u64 {
        self.next_ticket += 1;
        self.next_ticket
    }
    /// Asks for the photo's edited preview again the next time it is shown,
    /// keeping the one shown until then.
    pub fn ask_again(&mut self, id: PhotoId) {
        self.edited_requested.remove(&id);
        self.unedited.remove(&id);
    }
    /// The photo's edit was written elsewhere (Sync, its Undo): its edited
    /// preview is asked for again the next time it is shown, the one shown
    /// staying, marked as [`Self::renewing`], until the new one comes. Should
    /// the photo be found without an edit then, the file's own preview shows.
    pub(crate) fn renew_edited(&mut self, id: PhotoId) {
        self.ask_again(id);
        self.kept.remove(&id);
        self.renewing.insert(id);
    }
    /// Every photo that currently has a cached, requested, kept or failed
    /// stand-in edit preview entry (and optionally confirmed-unedited photos
    /// when raw defaults may enable HDR).
    pub(crate) fn tracked_edit_ids(&self, include_unedited: bool) -> Vec<PhotoId> {
        let mut ids: HashSet<PhotoId> = HashSet::new();
        ids.extend(self.edited.keys().copied());
        ids.extend(
            self.edited_requested
                .keys()
                .copied()
                .filter(|id| include_unedited || !self.unedited.contains(id)),
        );
        ids.extend(self.kept.iter().copied());
        if include_unedited {
            ids.extend(self.unedited.iter().copied());
        }
        ids.extend(self.stand_ins_failed.keys().copied());
        ids.into_iter().collect()
    }
    /// Invalidates `id`'s edit preview when a display-level preference changes:
    /// photos currently showing an edited preview keep it while renewing; photos
    /// without a rendered preview simply clear their request/cache flags without
    /// setting `renewing`.
    pub(crate) fn invalidate_edited(&mut self, id: PhotoId) {
        self.stand_ins_failed.remove(&id);
        if self.edited.contains_key(&id) {
            self.renew_edited(id);
        } else {
            self.ask_again(id);
            self.kept.remove(&id);
        }
    }
    /// The photo was looked up, shown or ahead, and has no edit. Should its
    /// edit have been taken away (a Sync undone), the file's own preview
    /// shows, not the edit it no longer has, and nothing is renewing.
    fn found_unedited(&mut self, id: PhotoId) {
        self.unedited.insert(id);
        if self.renewing.remove(&id) && self.edited.remove(&id).is_some() {
            self.edited_order.retain(|other| *other != id);
            self.revision += 1;
        }
    }
    /// Whether the photo shows an edit that has since been written over, with
    /// the new one on its way ([`Self::renew_edited`]).
    pub(crate) fn renewing(&self, id: PhotoId) -> bool {
        self.renewing.contains(&id)
    }
    /// The file at `path` was saved again: its thumbnail is made again the
    /// next time it is shown, the one shown staying until the new one comes.
    pub fn renew_file(&mut self, path: &std::path::Path) {
        self.thumb_epochs.bump(path);
        self.failed.remove(path);
        self.renew
            .insert(path.to_path_buf(), self.pending.contains(path));
    }
    /// Drops disk-cached previews for `path` off the UI thread.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn invalidate_file(&self, path: PathBuf) {
        self.thumb_epochs.bump(&path);
        self.edit_tx.invalidate_file(path);
    }
    /// Drops disk-cached previews for a rewritten `path` (sparing rows already
    /// at `keep_stamp` when known) and notifies [`Self::take_invalidated_files`]
    /// once the purge completes.
    pub(crate) fn invalidate_rewritten(
        &self,
        path: PathBuf,
        keep_stamp: Option<crate::catalog::preview_cache::Stamp>,
    ) {
        self.thumb_epochs.bump(&path);
        self.edit_tx.invalidate_rewritten(path, keep_stamp);
    }
    /// Drops disk-cached previews for `path` whose recorded stamp differs from
    /// `live`, reporting `path` via [`Self::take_invalidated_files`] if stale
    /// rows were removed.
    pub(crate) fn validate_stamp(&self, path: PathBuf, live: crate::catalog::preview_cache::Stamp) {
        self.edit_tx.validate_stamp(path, live);
    }
    /// Drains `(path, renew_thumb)` entries whose disk invalidation finished.
    pub(crate) fn take_invalidated_files(&self) -> Vec<(PathBuf, bool)> {
        self.edit_tx.take_invalidated()
    }
    /// Forgets a removed photo's previews, so a later photo given its id
    /// starts afresh.
    pub fn forget(&mut self, id: PhotoId) {
        if self.edited.remove(&id).is_some() {
            self.revision += 1;
        }
        self.edited_order.retain(|other| *other != id);
        self.edited_requested.remove(&id);
        self.unedited.remove(&id);
        self.renewing.remove(&id);
        self.stand_ins_failed.remove(&id);
        for slot in &mut self.slots {
            slot.photos.remove(&id);
        }
        for staging in self.staging.iter_mut().flatten() {
            staging.photos.remove(&id);
        }
        if self.shown_photos.remove(&id) {
            self.edit_wanted.lock().unwrap().remove(&id);
        }
        self.kept.remove(&id);
        self.ahead_scan.1 = 0;
    }
    fn thumb(&self, path: &Path, target: Option<Orientation>) -> Option<&Variant> {
        self.thumbs.get(path)?.iter().find(|(o, ..)| *o == target)
    }
    /// How the file thumbnail was turned from camera upright. Unknown until it arrives.
    pub fn thumbnail_turn(&self, photo: &Photo) -> Option<Turn> {
        match photo.orientation {
            None => Some(Turn::default()),
            target => self.thumb(&photo.path, target).map(|v| v.2),
        }
    }
    /// The photo's preview buffer: its edit once rendered, else the embedded one.
    pub fn preview<'a>(&'a self, photo: &'a Photo) -> Option<PreviewBuffer<'a>> {
        if let Some(buf) = self.edited.get(&photo.id) {
            Some(PreviewBuffer::Edited(photo.id, buf))
        } else {
            self.thumb(&photo.path, photo.orientation)
                .or_else(|| {
                    self.thumb(&photo.path, None)
                        .filter(|_| self.failed.contains(&photo.path))
                })
                .map(|(_, buf, _)| PreviewBuffer::Thumb(&photo.path, buf))
        }
    }
    /// Photos whose thumbnail shows an edit.
    pub fn edited_ids(&self) -> impl Iterator<Item = PhotoId> + '_ {
        self.edited.keys().copied()
    }
    /// Whether the photo's thumbnail already shows its edit (crop included).
    pub fn has_edited(&self, id: PhotoId) -> bool {
        self.edited.contains_key(&id)
    }
    /// Queues the previews a shown photo needs: the embedded one until its
    /// edited one is in, and the edited one for a saved or Lightroom edit,
    /// which `edit` looks up when it is first asked for. A photo without an
    /// edit whose file has no embedded preview to show, such as a film
    /// scanner's DNG, whose previews are not JPEG, is developed with
    /// `defaults` instead, as Develop would open it.
    pub fn request_in(
        &mut self,
        slot: PreviewSlot,
        photo: &Photo,
        edit: impl FnOnce() -> Option<EditSource>,
        defaults: impl FnOnce() -> EditSource,
    ) {
        // Publish photo visibility before `request_thumbnail_in` can raise
        // thumbnail pressure, so an in-flight `ahead` render for this now-shown
        // photo is not cancelled by its own thumbnail request.
        self.mark_photo_shown(slot, photo.id);
        if self.edited.contains_key(&photo.id) {
            // Shown, if not from its embedded thumbnail: not unavailable.
            self.progress.shown(&photo.path);
        } else {
            self.request_variant(slot, &photo.path, photo.orientation);
        }
        self.request_edited_in(slot, photo, edit);
        // Found without an edit, now or before its thumbnail failed. Only a
        // RAW: a raster file's thumbnail was decoded from the whole file.
        if crate::storage::is_raw(&photo.path)
            && self.failed.contains(&photo.path)
            && self.preview(photo).is_none()
            && self.unedited.remove(&photo.id)
        {
            self.request_stand_in(photo, defaults());
        }
    }
    /// Queues the photo's preview developed with `defaults`, in place of the
    /// embedded preview its file can't give.
    fn request_stand_in(&mut self, photo: &Photo, defaults: EditSource) {
        let ticket = self.ticket();
        self.edited_requested.insert(photo.id, ticket);
        if self
            .edit_tx
            .send(EditJob::Render {
                id: photo.id,
                ticket,
                path: photo.path.clone(),
                copy: self.copies.get(&photo.id).cloned(),
                source: defaults,
                ahead: false,
                develop: false,
                display: self.display.clone(),
            })
            .is_ok()
        {
            self.progress.developing(&photo.path);
            self.stand_ins.insert(ticket, photo.path.clone());
        }
    }
    /// The defaults changed: previews developed with the old ones in place of
    /// an embedded preview, still on their way or failed, are no longer the
    /// latest, so what they bring is dropped, and their photos are developed
    /// again with the new ones the next time they are shown.
    pub fn defaults_changed(&mut self) {
        self.ask_stand_ins_again();
    }
    /// Takes the previews developed in place of an embedded one that are still
    /// on their way, or whose latest failed, off the latest requests: what they
    /// bring is dropped, and their photos are asked about again the next time
    /// they are shown. A failed one asked for again since is left alone.
    fn ask_stand_ins_again(&mut self) {
        let stand_ins = &self.stand_ins;
        self.edited_requested
            .retain(|_, ticket| !stand_ins.contains_key(ticket));
        for (id, ticket) in self.stand_ins_failed.drain() {
            if self.edited_requested.get(&id) == Some(&ticket) {
                self.edited_requested.remove(&id);
            }
        }
    }
    /// Lets the previews that failed be asked for again, e.g. once their
    /// files are back online: embedded thumbnails, and the photos developed
    /// in their place. Those still being developed may fail as these did, so
    /// they are asked for afresh.
    pub fn retry_failed(&mut self) {
        self.failed.clear();
        self.ask_stand_ins_again();
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn request_thumbnail_in(&mut self, slot: PreviewSlot, path: &Path) {
        self.request_variant(slot, path, None);
    }
    fn request_variant(&mut self, slot: PreviewSlot, path: &Path, target: Option<Orientation>) {
        let idx = slot.index();
        if let Some(staging) = &mut self.staging[idx] {
            staging.files.insert(path.to_path_buf());
        } else {
            self.slots[idx].files.insert(path.to_path_buf());
        }
        self.shown_files.insert(path.to_path_buf());
        // Preserve one-frame-lag compensation: a worker taking this file
        // before the slot commits (whether queued now or earlier) sees it in
        // `thumb_shown` immediately and never skips it.
        if let Some(shown) = self
            .thumb_shown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            shown.insert(path.to_path_buf());
        }
        if (self.thumb(path, target).is_some() && !self.renew.contains_key(path))
            || self.failed.contains(path)
        {
            self.deferred_thumbs.remove(path);
            self.sync_thumbnails_pending();
            return;
        }
        let job = ThumbJob {
            target,
            path: path.to_path_buf(),
            display: self.display.clone(),
            renew: self.renew.contains_key(path),
        };
        if !self.pending.contains(path) {
            match self.thumb_tx.try_send(job) {
                Ok(()) => {
                    self.deferred_thumbs.remove(path);
                    self.pending.insert(path.to_path_buf());
                    self.progress.queued();
                    self.sync_thumbnails_pending();
                    (self.wake)();
                }
                Err(mpsc::TrySendError::Full(_)) => {
                    self.deferred_thumbs.insert(path.to_path_buf(), target);
                    self.sync_thumbnails_pending();
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.deferred_thumbs.remove(path);
                    self.sync_thumbnails_pending();
                }
            }
        } else {
            // An off-screen pending read scrolled back into view: re-evaluate
            // render pressure right away.
            self.sync_thumbnails_pending();
        }
    }
    /// Retries embedded thumbnails that overflowed `thumb_tx` on an earlier
    /// visible frame so an occluded/minimized grid drains to idle instead of
    /// leaving `deferred_thumbs` (and thus foreground thumbnail pressure)
    /// latched until the next visible draw pass.
    pub(crate) fn retry_deferred_thumbnails(&mut self) {
        if self.deferred_thumbs.is_empty() {
            return;
        }
        let deferred = self.deferred_thumbs.clone();
        let mut sent_any = false;
        for (path, target) in deferred {
            let still_shown = !self.published || self.shown_files.contains(&path);
            let already_done = (self.thumb(&path, target).is_some()
                && !self.renew.contains_key(&path))
                || self.failed.contains(&path);
            if !still_shown || already_done || self.pending.contains(&path) {
                self.deferred_thumbs.remove(&path);
                continue;
            }
            let job = ThumbJob {
                target,
                path: path.clone(),
                display: self.display.clone(),
                renew: self.renew.contains_key(&path),
            };
            match self.thumb_tx.try_send(job) {
                Ok(()) => {
                    self.deferred_thumbs.remove(&path);
                    self.pending.insert(path);
                    self.progress.queued();
                    sent_any = true;
                }
                Err(mpsc::TrySendError::Full(_)) => break,
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.deferred_thumbs.clear();
                    break;
                }
            }
        }
        self.sync_thumbnails_pending();
        if sent_any {
            (self.wake)();
        }
    }
    #[cfg(test)]
    pub(crate) fn defer_thumbnail_for_tests(&mut self, slot: PreviewSlot, path: PathBuf) {
        let idx = slot.index();
        if let Some(staging) = &mut self.staging[idx] {
            staging.files.insert(path.clone());
        } else {
            self.slots[idx].files.insert(path.clone());
        }
        self.shown_files.insert(path.clone());
        if let Some(shown) = self
            .thumb_shown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            shown.insert(path.clone());
        }
        self.deferred_thumbs.insert(path, None);
        self.sync_thumbnails_pending();
    }
    /// Whether any embedded thumbnail for currently demanded photos is in
    /// flight or deferred by a full channel. Off-screen pending reads (such as
    /// a stalled network read after switching to a local folder) do not block
    /// visible edited renders or ahead pre-rendering.
    fn has_pending_shown_thumbs(&self) -> bool {
        !self.deferred_thumbs.is_empty()
            || self
                .pending
                .iter()
                .any(|path| !self.published || self.shown_files.contains(path))
    }
    /// Keeps the edited-preview worker informed about whether visible embedded
    /// thumbnails are pending (in flight or deferred by a full channel), so
    /// full edited renders yield until the grid's embedded thumbnails drain.
    fn sync_thumbnails_pending(&mut self) {
        let pending = self.has_pending_shown_thumbs();
        if self.thumbs_pending != pending {
            self.thumbs_pending = pending;
            self.edit_tx.set_thumbnails_pending(pending);
            // Defer cancelling in-flight `ahead` renders until a staging pass
            // commits complete viewport visibility in `recompute_demand`, so
            // cell A's thumbnail request does not cancel cell B's ahead render
            // before B is drawn in the same pass.
            if pending && self.staging.iter().all(Option::is_none) {
                self.edit_tx.cancel_offscreen_ahead();
            }
        }
    }
    fn mark_photo_shown(&mut self, slot: PreviewSlot, id: PhotoId) {
        let idx = slot.index();
        if let Some(staging) = &mut self.staging[idx] {
            staging.photos.insert(id);
        } else {
            self.slots[idx].photos.insert(id);
        }
        self.shown_photos.insert(id);
        // Preserve one-frame-lag compensation: a worker taking a newly queued
        // edited preview before `commit_slot` never skips it, and a thumbnail
        // request for this photo does not cancel its in-flight ahead render.
        self.edit_wanted.lock().unwrap().insert(id);
    }
    /// Queues an edited preview for a photo with a saved or Lightroom edit.
    /// A photo without one is asked about once, until it is forgotten or (see
    /// [`Self::request_in`]) its file's embedded preview fails.
    pub fn request_edited_in(
        &mut self,
        slot: PreviewSlot,
        photo: &Photo,
        edit: impl FnOnce() -> Option<EditSource>,
    ) {
        self.mark_photo_shown(slot, photo.id);
        if let Some(&ticket) = self.edited_requested.get(&photo.id) {
            // An off-screen `ahead` render just scrolled into view: promote it
            // into `pending_edits` so background catalog readers yield to it.
            if self.ahead.contains(&ticket) {
                self.pending_edits
                    .entry(ticket)
                    .or_insert((photo.id, false));
            }
            return;
        }
        let ticket = self.ticket();
        self.edited_requested.insert(photo.id, ticket);
        let Some(source) = edit() else {
            self.found_unedited(photo.id);
            return;
        };
        if self
            .edit_tx
            .send(EditJob::Render {
                id: photo.id,
                ticket,
                path: photo.path.clone(),
                copy: self.copies.get(&photo.id).cloned(),
                source,
                ahead: false,
                develop: false,
                display: self.display.clone(),
            })
            .is_ok()
        {
            self.edits_pending += 1;
            self.pending_edits.insert(ticket, (photo.id, false));
        }
    }
    /// Queues the photo's edited preview rendered with Develop's edit `source`,
    /// as the latest request for it, keeping the one shown until it comes;
    /// rendered whether or not the photo is shown.
    pub fn render_edited(&mut self, photo: &Photo, source: EditSource) {
        let ticket = self.ticket();
        self.edited_requested.insert(photo.id, ticket);
        self.unedited.remove(&photo.id);
        if self
            .edit_tx
            .send(EditJob::Render {
                id: photo.id,
                ticket,
                path: photo.path.clone(),
                copy: self.copies.get(&photo.id).cloned(),
                source,
                ahead: false,
                develop: true,
                display: self.display.clone(),
            })
            .is_ok()
        {
            self.edits_pending += 1;
            self.pending_edits.insert(ticket, (photo.id, true));
        }
    }
    /// Where offline photos' renders from their editable previews are looked
    /// up, from now on. A photo whose source changes (its original back
    /// online, or offline again with a copy) is asked for again the next time
    /// it is shown, and a request made before is no longer the latest, so its
    /// result is dropped: a render from the copy never stays as the
    /// original's.
    pub fn set_copies(&mut self, copies: HashMap<PhotoId, PathBuf>) {
        let changed: Vec<PhotoId> = self
            .copies
            .iter()
            .filter(|(id, path)| copies.get(id) != Some(*path))
            .map(|(id, _)| *id)
            .chain(
                copies
                    .keys()
                    .filter(|id| !self.copies.contains_key(id))
                    .copied(),
            )
            .collect();
        for id in changed {
            self.ask_again(id);
            self.kept.remove(&id);
        }
        self.copies = copies;
    }
    /// Renders edited previews at `pace` from now on.
    pub fn set_pace(&mut self, pace: Pace) {
        if self.pace != pace {
            self.pace = pace;
            self.edit_tx.set_pace(pace);
            self.ahead_scan.1 = 0;
        }
    }
    /// Whether any visible embedded thumbnail requests are currently in flight
    /// or waiting to be queued. Off-screen pending reads (such as a stalled
    /// network read after switching to a local folder) return `false`.
    pub(crate) fn has_pending_thumbnails(&self) -> bool {
        self.has_pending_shown_thumbs()
    }
    /// Whether any visible edited preview, Develop-requested edited preview,
    /// or visible stand-in preview render is currently in flight. Off-screen
    /// `ahead` renders and scrolled-away requests return `false`.
    pub(crate) fn has_pending_visible_edits(&self) -> bool {
        self.pending_edits
            .values()
            .any(|(id, develop)| *develop || !self.published || self.shown_photos.contains(id))
            || self
                .stand_ins
                .values()
                .any(|path| !self.published || self.shown_files.contains(path))
    }
    /// At [`Pace::Full`], once the embedded previews asked for are in, asks
    /// for the edited previews of the `photos` at `order` not shown yet, a few
    /// at a time from position `start` on (and then from the first), up to
    /// [`AHEAD_WINDOW`] of them, so they come from the cache once shown;
    /// `version` changes with `order`, which starts it over and drops the
    /// ones asked for the last list and not started. `edit`
    /// looks up each photo's edit when it is first asked about, as for a
    /// photo shown.
    pub fn request_ahead(
        &mut self,
        photos: &[Photo],
        order: (u64, &[usize]),
        start: usize,
        edit: impl FnMut(PhotoId) -> Option<EditSource>,
    ) {
        self.request_ahead_with_filter(photos, order, start, 0, |_| true, edit);
    }
    /// Like [`Self::request_ahead`], skipping photos for which `allow` returns
    /// `false` (e.g. photos on a network share) without querying their catalog
    /// edit or marking them unedited. Changing `filter_version` restarts the
    /// scan cursor so previously filtered photos are revisited once mount
    /// locality changes.
    pub(crate) fn request_ahead_with_filter(
        &mut self,
        photos: &[Photo],
        (version, order): (u64, &[usize]),
        start: usize,
        filter_version: u64,
        mut allow: impl FnMut(&Path) -> bool,
        mut edit: impl FnMut(PhotoId) -> Option<EditSource>,
    ) {
        self.sync_thumbnails_pending();
        // Another list: what was asked ahead for the last one and not started
        // goes, so this one's come next.
        if self.ahead_scan.0.0 != version {
            if !self.ahead.is_empty() {
                self.edit_tx.drop_ahead();
            }
            self.ahead_scan = ((version, start, filter_version), 0);
        }
        if self.pace != Pace::Full || order.is_empty() || self.has_pending_shown_thumbs() {
            return;
        }
        // A view not drawn yet, or past the end of a list grown shorter,
        // starts from the first.
        let start = if start < order.len() { start } else { 0 };
        if self.ahead_scan.0 != (version, start, filter_version) {
            self.ahead_scan = ((version, start, filter_version), 0);
        }
        let (mut scanned, mut looked_up) = (0, 0);
        while self.ahead.len() < AHEAD
            && scanned < AHEAD_SCAN
            && looked_up < AHEAD_LOOKUPS
            && self.ahead_scan.1 < order.len().min(AHEAD_WINDOW)
        {
            let Some(photo) = photos.get(order[(start + self.ahead_scan.1) % order.len()]) else {
                break;
            };
            self.ahead_scan.1 += 1;
            scanned += 1;
            if self.edited.contains_key(&photo.id)
                || self.edited_requested.contains_key(&photo.id)
                || self.kept.contains(&photo.id)
                || !allow(&photo.path)
            {
                continue;
            }
            // A photo without an edit is asked about once, as when shown.
            looked_up += 1;
            let ticket = self.ticket();
            self.edited_requested.insert(photo.id, ticket);
            let Some(source) = edit(photo.id) else {
                self.found_unedited(photo.id);
                continue;
            };
            if self
                .edit_tx
                .send(EditJob::Render {
                    id: photo.id,
                    ticket,
                    path: photo.path.clone(),
                    copy: self.copies.get(&photo.id).cloned(),
                    source,
                    ahead: true,
                    develop: false,
                    display: self.display.clone(),
                })
                .is_ok()
            {
                self.ahead.insert(ticket);
            }
        }
    }
    /// Shows Develop's latest render as the photo's thumbnail and caches it
    /// under the edit `source` it was rendered with and what it shows of AI
    /// Denoise (`ai`), for the file as `stamp` gives it when it was rendered
    /// (none: it is shown, not cached). Renders still in flight are older.
    pub fn store_edited(
        &mut self,
        id: PhotoId,
        path: PathBuf,
        stamp: Option<crate::catalog::preview_cache::Stamp>,
        source: &EditSource,
        ai: PreviewAi,
        image: image::RgbImage,
    ) {
        let ticket = self.ticket();
        self.edited_requested.insert(id, ticket);
        self.unedited.remove(&id);
        self.show_edited(id, ticket, &image);
        if let Some(stamp) = stamp {
            let _ = self.edit_tx.send(EditJob::Store {
                path,
                family: source.tag(),
                tag: source.preview_tag(ai),
                stamp,
                image,
            });
        }
    }
    /// Worth a status line: still working, or something could not be prepared.
    pub fn progress_active(&self) -> bool {
        self.progress.active()
            || self.edits_pending > 0
            || !self.ahead.is_empty()
            || !self.stand_ins.is_empty()
    }
}
/// Takes the oldest of `order` not shown in the last frame; `None` when all
/// are. Dropping one shown would have it asked for again at once.
fn oldest_not_shown<K: Eq + std::hash::Hash>(
    order: &mut VecDeque<K>,
    shown: &HashSet<K>,
) -> Option<K> {
    let at = order.iter().position(|k| !shown.contains(k))?;
    order.remove(at)
}

#[cfg(test)]
mod demand_slot_tests {
    use super::*;
    use crate::app::shell::host::noop_wake;

    fn test_textures() -> (tempfile::TempDir, PreviewTextures) {
        let dir = tempfile::tempdir().unwrap();
        let cache =
            crate::catalog::preview_cache::Previews::new(dir.path().join("previews.sqlite3"));
        let mut textures = PreviewTextures::with_cache(noop_wake(), cache);
        // Replace thumbnail channel with an unconsumed buffer so workers never race tests.
        let (tx, _rx) = mpsc::sync_channel(64);
        textures.thumb_tx = tx;
        (dir, textures)
    }

    fn photo(id: i64, name: &str) -> Photo {
        Photo {
            id: PhotoId(id),
            filename: name.into(),
            path: PathBuf::from(name),
            ..Default::default()
        }
    }

    #[test]
    fn an_offline_unmarked_thumbnail_does_not_satisfy_the_next_oriented_request() {
        let (_dir, mut cache) = test_textures();
        let mut p = photo(1, "photo.RAF");
        p.orientation = crate::lr_develop::orientation("BC");
        let (tx, rx) = mpsc::channel();
        cache.thumb_rx = rx;
        let mut result = PreviewResult::new(p.path.clone(), Some(image::RgbImage::new(4, 2)));
        result.target = p.orientation;
        tx.send(result).unwrap();
        cache.poll();
        assert!(cache.preview(&p).is_some());
        assert!(cache.thumbnail_turn(&p).is_none());
        cache.retry_failed();
        assert!(cache.preview(&p).is_none());
    }

    #[test]
    fn independent_consumer_slots_union_and_clear_without_clobbering_peers() {
        let (_dir, mut cache) = test_textures();
        let p_grid = photo(1, "grid.RAF");
        let p_strip = photo(2, "strip.RAF");
        let p_cmp = photo(3, "compare.RAF");

        cache.begin_slot(PreviewSlot::Grid);
        cache.request_in(
            PreviewSlot::Grid,
            &p_grid,
            || None,
            || EditSource::Defaults(Default::default(), None),
        );
        cache.commit_slot(PreviewSlot::Grid, 0);

        cache.begin_slot(PreviewSlot::Filmstrip);
        cache.request_in(
            PreviewSlot::Filmstrip,
            &p_strip,
            || None,
            || EditSource::Defaults(Default::default(), None),
        );
        cache.commit_slot(PreviewSlot::Filmstrip, 0);

        cache.begin_slot(PreviewSlot::Compare);
        cache.request_in(
            PreviewSlot::Compare,
            &p_cmp,
            || None,
            || EditSource::Defaults(Default::default(), None),
        );
        cache.commit_slot(PreviewSlot::Compare, 0);

        // Union contains all three consumers.
        let shown_files = cache.thumb_shown.lock().unwrap().clone().unwrap();
        assert!(shown_files.contains(&p_grid.path));
        assert!(shown_files.contains(&p_strip.path));
        assert!(shown_files.contains(&p_cmp.path));
        let wanted = cache.edit_wanted.lock().unwrap().clone();
        assert!(wanted.contains(&p_grid.id));
        assert!(wanted.contains(&p_strip.id));
        assert!(wanted.contains(&p_cmp.id));

        // Clearing Grid leaves Filmstrip and Compare intact.
        cache.clear_slot(PreviewSlot::Grid);
        let shown_files = cache.thumb_shown.lock().unwrap().clone().unwrap();
        assert!(!shown_files.contains(&p_grid.path));
        assert!(shown_files.contains(&p_strip.path));
        assert!(shown_files.contains(&p_cmp.path));
        let wanted = cache.edit_wanted.lock().unwrap().clone();
        assert!(!wanted.contains(&p_grid.id));
        assert!(wanted.contains(&p_strip.id));
        assert!(wanted.contains(&p_cmp.id));

        // Updating Filmstrip to empty via commit leaves Compare intact.
        cache.begin_slot(PreviewSlot::Filmstrip);
        cache.commit_slot(PreviewSlot::Filmstrip, 0);
        let shown_files = cache.thumb_shown.lock().unwrap().clone().unwrap();
        assert!(!shown_files.contains(&p_strip.path));
        assert!(shown_files.contains(&p_cmp.path));
    }

    #[test]
    fn survey_slot_preserves_shown_at_once_floor_and_contracts_when_cleared() {
        let (_dir, mut cache) = test_textures();
        let image = image::RgbImage::new(2, 2);
        let mut survey = SlotDemand {
            shown_at_once: 250,
            ..Default::default()
        };
        for n in 0..250 {
            survey.files.insert(PathBuf::from(format!("{n}.RAF")));
            survey.photos.insert(PhotoId(n));
        }
        cache.set_slot_demand(PreviewSlot::Survey, survey);
        for n in 0..250 {
            cache.insert_thumb(PathBuf::from(format!("{n}.RAF")), &image);
            cache.edited_requested.insert(PhotoId(n), 1);
            cache.insert_edited(PhotoId(n), &image);
        }
        assert_eq!(cache.thumbs().len(), 250);
        assert_eq!(cache.edited().len(), 250);

        // Clearing Survey restores the normal KEPT (192) cap on the next insert.
        cache.clear_slot(PreviewSlot::Survey);
        cache.insert_thumb(PathBuf::from("300.RAF"), &image);
        assert_eq!(cache.thumbs().len(), KEPT);
    }

    #[test]
    fn request_in_compensates_one_frame_lag_before_commit_without_dropping_peers() {
        let (_dir, mut cache) = test_textures();
        let peer = photo(1, "peer.RAF");
        let fresh = photo(2, "fresh.RAF");

        cache.set_slot_demand(
            PreviewSlot::Filmstrip,
            SlotDemand {
                files: HashSet::from([peer.path.clone()]),
                photos: HashSet::from([peer.id]),
                shown_at_once: 0,
            },
        );
        // Start a Grid pass and request `fresh` without committing yet.
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_in(
            PreviewSlot::Grid,
            &fresh,
            || None,
            || EditSource::Defaults(Default::default(), None),
        );
        // Workers immediately see BOTH the committed Filmstrip peer and the
        // newly requested Grid photo before `commit_slot` runs.
        let shown = cache.thumb_shown.lock().unwrap().clone().unwrap();
        assert!(shown.contains(&peer.path));
        assert!(shown.contains(&fresh.path));
        let wanted = cache.edit_wanted.lock().unwrap().clone();
        assert!(wanted.contains(&peer.id));
        assert!(wanted.contains(&fresh.id));
    }

    #[test]
    fn edited_previews_wait_for_pending_embedded_thumbnails() {
        use std::sync::Mutex;
        use std::time::{Duration, Instant};

        static RENDERED: std::sync::LazyLock<Mutex<Vec<PathBuf>>> =
            std::sync::LazyLock::new(|| Mutex::new(Vec::new()));
        fn record_render(
            path: &Path,
            _: &crate::libraries::Libraries,
            _: &EditSource,
            _: rawmakase_cancel::Cancel<'_>,
        ) -> anyhow::Result<image::RgbImage> {
            RENDERED.lock().unwrap().push(path.to_path_buf());
            Ok(image::RgbImage::new(4, 4))
        }

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("edited.png");
        let develop_file = dir.path().join("develop.png");
        image::RgbImage::new(8, 8).save(&file).unwrap();
        image::RgbImage::new(8, 8).save(&develop_file).unwrap();
        let previews =
            crate::catalog::preview_cache::Previews::new(dir.path().join("previews.sqlite3"));
        let mut cache = PreviewTextures::with_cache(noop_wake(), previews.clone());
        let (thumb_tx, _thumb_rx) = mpsc::sync_channel(16);
        let (thumb_res_tx, thumb_res_rx) = mpsc::sync_channel(16);
        cache.thumb_tx = thumb_tx;
        cache.thumb_rx = thumb_res_rx;
        let (edit_tx, edit_rx, edit_thread) = super::super::previews::edits::spawn_edited_with(
            previews,
            cache.edit_wanted.clone(),
            noop_wake(),
            record_render,
        );
        cache.edit_tx = edit_tx;
        cache.edit_rx = edit_rx;
        cache.threads[1] = Some(edit_thread);
        cache.set_pace(Pace::Full);

        let p = Photo {
            id: PhotoId(1),
            filename: "edited.png".into(),
            path: file.clone(),
            ..Default::default()
        };
        let dev = Photo {
            id: PhotoId(2),
            filename: "develop.png".into(),
            path: develop_file,
            ..Default::default()
        };
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_in(
            PreviewSlot::Grid,
            &p,
            || Some(EditSource::saved(Default::default())),
            || EditSource::Defaults(Default::default(), None),
        );
        cache.commit_slot(PreviewSlot::Grid, 0);
        assert!(cache.thumbs_pending);

        // Queue a Develop render as a deterministic barrier on the edit worker:
        // once `dev` finishes, the scheduler has observed `thumbs_pending` and
        // processed the queue without rendering `p`.
        cache.render_edited(&dev, EditSource::saved(Default::default()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !cache.has_edited(dev.id) {
            assert!(Instant::now() < deadline, "develop render did not finish");
            cache.poll();
            std::thread::yield_now();
        }
        assert!(
            !RENDERED.lock().unwrap().contains(&file),
            "edited preview must wait while embedded thumbnails are pending"
        );
        assert!(!cache.has_edited(p.id));

        // Once the pending embedded thumbnail arrives, the edited preview starts.
        thumb_res_tx
            .send(PreviewResult::new(
                file.clone(),
                Some(image::RgbImage::new(4, 4)),
            ))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !cache.has_edited(p.id) {
            assert!(Instant::now() < deadline, "edited preview did not render");
            cache.poll();
            std::thread::yield_now();
        }
        assert!(RENDERED.lock().unwrap().contains(&file));
        let _ = cache.close();
    }

    #[test]
    fn offscreen_stalled_thumbnail_does_not_block_visible_edited_previews() {
        let (_dir, mut cache) = test_textures();
        let (thumb_tx, _thumb_rx) = mpsc::sync_channel(16);
        let (thumb_res_tx, thumb_res_rx) = mpsc::sync_channel(16);
        cache.thumb_tx = thumb_tx;
        cache.thumb_rx = thumb_res_rx;
        let (edit_tx, sent) = super::super::previews::edits::EditQueue::detached();
        cache.edit_tx = edit_tx;
        cache.set_pace(Pace::Full);

        let stalled_smb = photo(1, "/Volumes/NAS/stalled.ARW");
        let local = photo(2, "/local/visible.ARW");
        let local_ahead = photo(3, "/local/ahead.ARW");

        // User views SMB folder; its thumbnail read stalls and stays in `pending`.
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_thumbnail_in(PreviewSlot::Grid, &stalled_smb.path);
        cache.commit_slot(PreviewSlot::Grid, 0);
        assert!(cache.pending.contains(&stalled_smb.path));
        assert!(cache.thumbs_pending);

        // User switches to a local folder while the SMB read is still stalled.
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_thumbnail_in(PreviewSlot::Grid, &local.path);
        cache.commit_slot(PreviewSlot::Grid, 0);
        assert!(cache.thumbs_pending);

        // Local thumbnail finishes; the off-screen stalled SMB path stays in
        // `pending` for deduplication, but render pressure must drop to false.
        thumb_res_tx
            .send(PreviewResult::new(
                local.path.clone(),
                Some(image::RgbImage::new(4, 4)),
            ))
            .unwrap();
        cache.poll();
        assert!(cache.pending.contains(&stalled_smb.path));
        assert!(
            !cache.thumbs_pending,
            "off-screen stalled thumbnail must not block visible edited renders"
        );

        // Ahead pre-rendering for the local folder is also unblocked.
        let photos = vec![local.clone(), local_ahead.clone()];
        let order = [0, 1];
        cache.request_ahead_with_filter(
            &photos,
            (1, &order),
            1,
            1,
            |_| true,
            |_| Some(EditSource::saved(Default::default())),
        );
        assert!(cache.edited_requested.contains_key(&local_ahead.id));
        assert!(sent.try_recv().is_some());

        // Returning to the stalled SMB photo while it is still pending raises
        // render pressure immediately again.
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_thumbnail_in(PreviewSlot::Grid, &stalled_smb.path);
        assert!(cache.thumbs_pending);
    }

    #[test]
    fn request_ahead_with_filter_skips_remote_without_marking_unedited() {
        let (_dir, mut cache) = test_textures();
        let (queue, sent) = super::super::previews::edits::EditQueue::detached();
        cache.edit_tx = queue;
        cache.set_pace(Pace::Full);

        let local = photo(1, "/local/a.ARW");
        let remote = photo(2, "/Volumes/NAS/b.ARW");
        let photos = vec![local.clone(), remote.clone()];
        let order = [0, 1];
        let mut lookups = Vec::new();
        cache.request_ahead_with_filter(
            &photos,
            (1, &order),
            0,
            1,
            |path| !path.starts_with("/Volumes/NAS"),
            |id| {
                lookups.push(id);
                Some(EditSource::saved(Default::default()))
            },
        );
        assert_eq!(lookups, vec![local.id]);
        assert!(cache.edited_requested.contains_key(&local.id));
        assert!(!cache.edited_requested.contains_key(&remote.id));
        assert!(!cache.unedited.contains(&remote.id));

        // When scrolled into view later, the remote photo is still requested.
        cache.request_edited_in(PreviewSlot::Grid, &remote, || {
            Some(EditSource::saved(Default::default()))
        });
        let queued: Vec<(PhotoId, bool)> = std::iter::from_fn(|| sent.try_recv())
            .filter_map(|job| match job {
                EditJob::Render { id, ahead, .. } => Some((id, ahead)),
                _ => None,
            })
            .collect();
        assert_eq!(queued, vec![(local.id, true), (remote.id, false)]);
    }

    #[test]
    fn request_ahead_revisits_filtered_photos_when_filter_version_changes() {
        let (_dir, mut cache) = test_textures();
        let (queue, _sent) = super::super::previews::edits::EditQueue::detached();
        cache.edit_tx = queue;
        cache.set_pace(Pace::Full);

        let local = photo(1, "/local/a.ARW");
        let reclassified = photo(2, "/mnt/mount/b.ARW");
        let photos = vec![local.clone(), reclassified.clone()];
        let order = [0, 1];

        let mut lookups = Vec::new();
        cache.request_ahead_with_filter(
            &photos,
            (1, &order),
            0,
            1,
            |path| !path.starts_with("/mnt/mount"),
            |id| {
                lookups.push(id);
                Some(EditSource::saved(Default::default()))
            },
        );
        assert_eq!(lookups, vec![local.id]);
        assert!(!cache.edited_requested.contains_key(&reclassified.id));

        // Mount locality changes without changing the list or viewport: the
        // bumped filter version revisits the skipped photo without re-querying
        // the already-requested local photo.
        cache.request_ahead_with_filter(
            &photos,
            (1, &order),
            0,
            2,
            |_| true,
            |id| {
                lookups.push(id);
                Some(EditSource::saved(Default::default()))
            },
        );
        assert_eq!(lookups, vec![local.id, reclassified.id]);
        assert!(cache.edited_requested.contains_key(&reclassified.id));
    }

    #[test]
    fn deferred_visible_thumbnails_keep_edited_previews_waiting_until_queued_or_hidden() {
        let (_dir, mut cache) = test_textures();
        // Capacity 1 so a second visible thumbnail overflows into `deferred_thumbs`.
        let (thumb_tx, thumb_rx) = mpsc::sync_channel(1);
        let (thumb_res_tx, thumb_res_rx) = mpsc::sync_channel(4);
        cache.thumb_tx = thumb_tx;
        cache.thumb_rx = thumb_res_rx;
        let (edit_tx, _sent) = super::super::previews::edits::EditQueue::detached();
        cache.edit_tx = edit_tx;
        cache.set_pace(Pace::Full);

        let p1 = photo(1, "1.ARW");
        let p2 = photo(2, "2.ARW");
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_thumbnail_in(PreviewSlot::Grid, &p1.path);
        cache.request_thumbnail_in(PreviewSlot::Grid, &p2.path);
        cache.commit_slot(PreviewSlot::Grid, 0);
        assert!(cache.pending.contains(&p1.path));
        assert!(cache.deferred_thumbs.contains_key(&p2.path));
        assert!(cache.thumbs_pending);

        // Draining p1's thumbnail before the next draw pass must NOT flip
        // `thumbs_pending` to false while p2 is still visible and deferred.
        let _ = thumb_rx.try_recv().unwrap();
        thumb_res_tx
            .send(PreviewResult::new(
                p1.path.clone(),
                Some(image::RgbImage::new(4, 4)),
            ))
            .unwrap();
        cache.poll();
        assert!(cache.pending.is_empty());
        assert!(
            cache.thumbs_pending,
            "deferred visible thumbnail must keep edited previews yielding"
        );

        // If the grid leaves p2 (scroll/hide), `recompute_demand` drops it from
        // `deferred_thumbs` and clears `thumbs_pending`.
        cache.clear_slot(PreviewSlot::Grid);
        assert!(cache.deferred_thumbs.is_empty());
        assert!(!cache.thumbs_pending);
    }

    #[test]
    fn disconnected_thumbnail_worker_clears_pending_and_releases_edit_gate() {
        let (_dir, mut cache) = test_textures();
        let (thumb_tx, _thumb_rx) = mpsc::sync_channel(1);
        let (thumb_res_tx, thumb_res_rx) = mpsc::sync_channel(4);
        cache.thumb_tx = thumb_tx;
        cache.thumb_rx = thumb_res_rx;
        let (edit_tx, _sent) = super::super::previews::edits::EditQueue::detached();
        cache.edit_tx = edit_tx;
        cache.set_pace(Pace::Full);

        let p1 = photo(1, "1.ARW");
        let p2 = photo(2, "2.ARW");
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_thumbnail_in(PreviewSlot::Grid, &p1.path);
        cache.request_thumbnail_in(PreviewSlot::Grid, &p2.path);
        cache.commit_slot(PreviewSlot::Grid, 0);
        assert!(cache.pending.contains(&p1.path));
        assert!(cache.deferred_thumbs.contains_key(&p2.path));
        assert!(cache.thumbs_pending);

        // Simulate all thumbnail workers exiting and disconnecting `thumb_rx`.
        drop(thumb_res_tx);
        cache.poll();
        assert!(cache.pending.is_empty());
        assert!(cache.deferred_thumbs.is_empty());
        assert!(
            !cache.thumbs_pending,
            "disconnected thumbnail worker must clear render pressure"
        );
        assert!(
            !cache.progress_active(),
            "disconnected thumbnail worker must clear in-flight progress busy state"
        );
    }

    #[test]
    fn request_in_publishes_visibility_before_thumbnail_request() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let (_dir, mut cache) = test_textures();
        let (thumb_tx, _thumb_rx) = mpsc::sync_channel(16);
        cache.thumb_tx = thumb_tx;
        let p = photo(42, "ahead_now_visible.ARW");
        let wanted = cache.edit_wanted.clone();
        let seen_during_thumb_wake = Arc::new(AtomicBool::new(false));
        let seen_flag = seen_during_thumb_wake.clone();
        let id = p.id;
        // `request_thumbnail_in` invokes `self.wake` right after queuing the
        // thumbnail and calling `sync_thumbnails_pending`: verify `p.id` is
        // already published in `edit_wanted` at that point.
        cache.wake = Arc::new(move || {
            if wanted.lock().unwrap().contains(&id) {
                seen_flag.store(true, Ordering::SeqCst);
            }
        });

        cache.begin_slot(PreviewSlot::Grid);
        cache.request_in(
            PreviewSlot::Grid,
            &p,
            || None,
            || EditSource::Defaults(Default::default(), None),
        );
        assert!(
            seen_during_thumb_wake.load(Ordering::SeqCst),
            "photo visibility must be published before thumbnail request can raise pressure"
        );
        assert!(cache.shown_photos.contains(&p.id));
        assert!(cache.thumbs_pending);
    }

    #[test]
    fn has_pending_thumbnails_ignores_offscreen_pending_reads() {
        let (_dir, mut cache) = test_textures();
        let (thumb_tx, _thumb_rx) = mpsc::sync_channel(16);
        cache.thumb_tx = thumb_tx;
        let stalled = photo(1, "stalled_smb.ARW");
        let local = photo(2, "local.ARW");

        cache.begin_slot(PreviewSlot::Grid);
        cache.request_in(
            PreviewSlot::Grid,
            &stalled,
            || None,
            || EditSource::Defaults(Default::default(), None),
        );
        cache.commit_slot(PreviewSlot::Grid, 0);
        assert!(cache.has_pending_thumbnails());

        // Switching the grid to another photo leaves `stalled` in `pending`,
        // but it is no longer shown so `has_pending_thumbnails` must clear.
        cache.insert_thumb(local.path.clone(), &image::RgbImage::new(1, 1));
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_in(
            PreviewSlot::Grid,
            &local,
            || None,
            || EditSource::Defaults(Default::default(), None),
        );
        cache.commit_slot(PreviewSlot::Grid, 0);
        assert!(cache.pending.contains(&stalled.path));
        assert!(
            !cache.has_pending_thumbnails(),
            "off-screen stalled thumbnail reads must not keep remote availability scans paused"
        );
    }

    /// A Sync undone back to no edit: the thumbnail shows the file's own
    /// preview again, not the edit kept while the new preview was awaited.
    #[test]
    fn a_renewed_photo_found_without_an_edit_drops_its_old_edit() {
        let (_dir, mut cache) = test_textures();
        let p = photo(1, "a.RAF");
        let image = image::RgbImage::new(2, 2);
        cache.insert_edited(p.id, &image);
        cache.renew_edited(p.id);
        assert!(cache.has_edited(p.id) && cache.renewing(p.id));
        cache.request_edited_in(PreviewSlot::Grid, &p, || None);
        assert!(!cache.has_edited(p.id));
        assert!(!cache.renewing(p.id));
    }

    /// A renewed photo whose new render fails drops the edit written over,
    /// so the file's own preview shows, not an edit it no longer has.
    #[test]
    fn a_renewed_photo_whose_render_fails_drops_its_old_edit() {
        let (_dir, mut cache) = test_textures();
        let p = photo(1, "a.RAF");
        cache.insert_edited(p.id, &image::RgbImage::new(2, 2));
        cache.renew_edited(p.id);
        let ticket = cache.ticket();
        cache.edited_requested.insert(p.id, ticket);
        let (results, rendered) = std::sync::mpsc::channel();
        cache.edit_rx = rendered;
        results
            .send(EditResult::Failed(p.id, ticket))
            .expect("open channel");
        cache.poll();
        assert!(!cache.has_edited(p.id));
        assert!(!cache.renewing(p.id));
    }

    /// The same, for a photo out of view whose edited preview had gone: found
    /// without an edit by the look ahead, it is no longer renewing, so its
    /// thumbnail shows no Updating line once it comes into view.
    #[test]
    fn a_renewed_photo_looked_up_ahead_without_an_edit_stops_renewing() {
        let (_dir, mut cache) = test_textures();
        let p = photo(1, "a.RAF");
        cache.renew_edited(p.id);
        assert!(cache.renewing(p.id));
        cache.set_pace(Pace::Full);
        cache.request_ahead(std::slice::from_ref(&p), (0, &[0]), 0, |_| None);
        assert!(!cache.renewing(p.id));
    }

    #[test]
    fn show_built_convert_does_not_clear_in_flight_render_foreground_tracking() {
        let (_dir, mut cache) = test_textures();
        let (queue, _sent) = EditQueue::detached();
        cache.edit_tx = queue;
        let (results, rendered) = std::sync::mpsc::channel();
        cache.edit_rx = rendered;
        cache.display = DisplayProfile::new(Some(
            Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("crates/rawmakase-decode/tests/data/monitor/display-p3-v4.icc"),
        ));

        let p = photo(1, "a.RAF");
        let recipe = crate::model::recipe::Recipe::default();
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_edited_in(PreviewSlot::Grid, &p, || {
            Some(EditSource::saved(recipe.clone()))
        });
        cache.commit_slot(PreviewSlot::Grid, 1);
        let ticket = cache.edited_ticket(p.id).expect("render ticket");
        assert!(cache.has_pending_visible_edits());
        assert_eq!(cache.edits_pending, 1);

        // `show_built` reuses `ticket` to submit a monitor-profile `Convert`.
        cache.show_built(p.id, &image::RgbImage::new(2, 2));
        assert_eq!(cache.edits_pending, 2);

        // When the conversion answers first, the in-flight `Render` must still
        // hold foreground preview pressure until its own result arrives.
        results
            .send(EditResult::Ready(p.id, ticket, image::RgbImage::new(2, 2)))
            .expect("open channel");
        cache.poll();
        assert!(
            cache.has_pending_visible_edits(),
            "Convert finishing must not clear in-flight Render from pending_edits"
        );
        assert_eq!(cache.edits_pending, 1);

        results
            .send(EditResult::Ready(p.id, ticket, image::RgbImage::new(2, 2)))
            .expect("open channel");
        cache.poll();
        assert!(!cache.has_pending_visible_edits());
        assert_eq!(cache.edits_pending, 0);
    }

    #[test]
    fn tracked_edit_ids_excludes_confirmed_unedited_unless_requested() {
        let (_dir, mut cache) = test_textures();
        let unedited = photo(1, "unedited.RAF");
        let edited = photo(2, "edited.RAF");
        cache.begin_slot(PreviewSlot::Grid);
        cache.request_edited_in(PreviewSlot::Grid, &unedited, || None);
        cache.request_edited_in(PreviewSlot::Grid, &edited, || {
            Some(EditSource::saved(crate::model::recipe::Recipe::default()))
        });
        cache.commit_slot(PreviewSlot::Grid, 2);

        let without_unedited = cache.tracked_edit_ids(false);
        assert!(
            !without_unedited.contains(&unedited.id),
            "confirmed-unedited photo must be skipped when include_unedited is false"
        );
        assert!(without_unedited.contains(&edited.id));

        let with_unedited = cache.tracked_edit_ids(true);
        assert!(
            with_unedited.contains(&unedited.id),
            "confirmed-unedited photo must be included when raw defaults may enable HDR"
        );
        assert!(with_unedited.contains(&edited.id));
    }
}
