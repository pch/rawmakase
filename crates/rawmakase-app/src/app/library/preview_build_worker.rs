//! Build Standard-Sized Previews (issue #213): previews of the selected photos at
//! the Standard Preview Size, rendered in the background the way export renders
//! them and kept in the preview cache, for Develop to show while a photo opens.
//!
//! A request captures each photo's edit once. The build renders that edit and
//! stores its row under the edit's identity, so an edit made meanwhile only makes
//! the row obsolete. A result reaches the Library's grid only while the photo's
//! texture ticket and edit identity are still the ones captured.
//!
//! Builds render through the export queue's [`ExportBackend`], on the GPU when it
//! takes the edit and on the CPU reference otherwise, so the app keeps one headless
//! GPU device and one budget of its memory. The backend renders one photo at a
//! time: a build waits for an export's render and an export for a build's.
//!
//! A Standard preview is also built, unasked, for a photo with an edit that
//! Develop leaves, when none is stored at that edit ([`Op::Refresh`]'s
//! `left`), for the magnifier and Develop's stand-in: it is queued as any
//! build is, but shows no progress, lists no failure and records no request
//! ([`Item::asked`]).
//!
//! The build never makes the editor busy, so navigation is never blocked. It stops
//! between photos and inside the decode and the render when cancelled, and is
//! joined at exit within the shutdown deadline (docs/shutdown.md).
use crate::app::shell::host::Wake;
use crate::camera_data::{Decode, Demosaic, Metadata};
use crate::catalog::preview_cache::{PreviewCache, PreviewKind, Previews, Stamp};
use crate::catalog::{CatalogLocation, PhotoId};
use crate::develop::ExportBackend;
use crate::edits::EditRecord;
use crate::model::recipe::Recipe;
use crate::photo::Opened;
use crate::raw_defaults::DevelopDefaults;
use anyhow::{Context, ensure};
use rawmakase_cancel::Cancel;
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

/// Preferences > Standard Preview Size and 1:1 preview discard choices, owned
/// by [`crate::session`] so `session.json` reading does not depend on `app`.
#[cfg(any(test, feature = "test-support"))]
use crate::session::DEFAULT_DISCARD_DAYS;
pub use crate::session::{DISCARD_CHOICES, STANDARD_SIZES, StandardPreviewSize};
/// The longest side a JPEG can hold.
#[cfg(any(test, feature = "test-support"))]
pub const JPEG_LIMIT: u32 = 65_535;
#[cfg(not(any(test, feature = "test-support")))]
const JPEG_LIMIT: u32 = 65_535;
/// The long edge of the Library thumbnail a build also gives the grid.
const THUMBNAIL_EDGE: u32 = 640;

/// What a stored preview's pixels depend on that is known without opening the
/// photo: its saved edit, else its Lightroom edit, else the raw defaults and the
/// release that resolves them; the demosaic and the RAW decoder
/// (`raw::developed`); and for a converted negative, how its conversion renders
/// ([`crate::develop::negatives_rendered`]). The build and Develop's lookup both name rows by it.
/// Whether the file changed is the row's `Stamp`'s to say.
pub fn identity(
    record: &EditRecord,
    defaults: &DevelopDefaults,
    library: &str,
    demosaic: Demosaic,
) -> String {
    identity_with_filter_tag(record, defaults, library, demosaic, None)
}
/// Like [`identity`], mixing in an optional resolved extension-filter tag when
/// the edit uses filters (`None` leaves filterless identities bit-identical).
pub fn identity_with_filter_tag(
    record: &EditRecord,
    defaults: &DevelopDefaults,
    library: &str,
    demosaic: Demosaic,
    filter_tag: Option<[u8; 32]>,
) -> String {
    identity_with_options(
        record,
        defaults,
        library,
        demosaic,
        filter_tag,
        crate::model::hdr::SdrRenditionMode::HdrOff,
    )
}
/// Like [`identity_with_filter_tag`], mixing in `sdr_rendition` for HDR edits when
/// non-default (`HdrOff` and ordinary SDR edits keep bit-identical identities).
pub fn identity_with_options(
    record: &EditRecord,
    defaults: &DevelopDefaults,
    library: &str,
    demosaic: Demosaic,
    filter_tag: Option<[u8; 32]>,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
) -> String {
    let mut h = DefaultHasher::new();
    "preview-identity-1".hash(&mut h);
    record.recipe.hash(&mut h);
    record.local.hash(&mut h);
    record.lightroom().hash(&mut h);
    if record.recipe.is_none() && record.lightroom().is_none() {
        format!("{defaults:?}").hash(&mut h);
        // Which profile a default picks, and a photo without color data's fitted
        // look, depend on the profile library.
        library.hash(&mut h);
        rawmakase_export::build_info::SOFTWARE.hash(&mut h);
    }
    format!("{:?}", demosaic).hash(&mut h);
    crate::raw::developed().hash(&mut h);
    // A converted negative's previews follow how its conversion renders; the rest
    // keep their identities, so their previews aren't built again.
    if record.recipe.as_deref().is_some_and(converts_a_negative) {
        crate::develop::negatives_rendered().hash(&mut h);
    }
    // Likewise an edit with Infrared Dust Removal or AI Film Dust Removal on follows
    // how each renders.
    if record.recipe.as_deref().is_some_and(removes_infrared_dust) {
        crate::develop::retouch::infrared::rendered().hash(&mut h);
    }
    if record.recipe.as_deref().is_some_and(removes_film_dust) {
        crate::develop::retouch::film_dust::rendered().hash(&mut h);
    }
    if let Some(tag) = filter_tag {
        ("extension filters", tag).hash(&mut h);
    }
    if sdr_rendition != crate::model::hdr::SdrRenditionMode::HdrOff {
        let is_hdr = record.recipe.as_deref().is_some_and(recipe_has_hdr)
            || (record.recipe.is_none()
                && record
                    .lightroom()
                    .is_some_and(crate::app::library::previews::source::lightroom_has_hdr))
            || (record.recipe.is_none()
                && record.lightroom().is_none()
                && crate::app::library::previews::source::defaults_may_enable_hdr(defaults));
        if is_hdr {
            (crate::develop::hdr_rendered(), sdr_rendition).hash(&mut h);
        }
    }
    if let Some(target) = record.orientation.filter(|_| record.recipe.is_none()) {
        target.hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

/// Whether the stored recipe `text` has High Dynamic Range enabled, read from its
/// `hdr` field without deserializing the full recipe.
fn recipe_has_hdr(text: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Fields {
        #[serde(default)]
        hdr: Option<crate::model::hdr::HdrSettings>,
    }
    serde_json::from_str::<Fields>(text).is_ok_and(|f| f.hdr.is_some_and(|h| h.is_active()))
}

/// Whether the stored recipe `text` holds a film negative conversion, read from its
/// one field. Only a saved edit can: a Lightroom edit, an XMP preset and the raw
/// defaults have no conversion.
pub fn converts_a_negative(text: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Fields {
        #[serde(default)]
        negative: Option<serde::de::IgnoredAny>,
    }
    serde_json::from_str::<Fields>(text).is_ok_and(|f| f.negative.is_some())
}

/// Whether the stored recipe `text` has Infrared Dust Removal on, read from its one
/// field.
fn removes_infrared_dust(text: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Fields {
        #[serde(default)]
        infrared_dust: Option<crate::model::infrared_dust::InfraredDust>,
    }
    serde_json::from_str::<Fields>(text).is_ok_and(|f| f.infrared_dust.is_some_and(|d| d.enabled))
}

/// Whether the stored recipe `text` has AI Film Dust Removal on with a saved asset.
pub fn removes_film_dust(text: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Fields {
        #[serde(default)]
        film_dust: Option<crate::model::film_dust::FilmDust>,
    }
    serde_json::from_str::<Fields>(text)
        .is_ok_and(|f| f.film_dust.is_some_and(|d| d.enabled && d.asset.is_some()))
}

/// Whether a photo has an edit of its own, saved or from Lightroom; the grid
/// shows the embedded preview of a photo without one.
pub fn has_edit(record: &EditRecord) -> bool {
    record.recipe.is_some() || record.lightroom().is_some()
}

/// One photo to build, with everything the build reads captured when it was asked for.
#[derive(Clone, Debug)]
pub struct Item {
    pub catalog: CatalogLocation,
    pub photo: PhotoId,
    /// As the progress report names it.
    pub name: String,
    pub path: PathBuf,
    pub record: EditRecord,
    pub defaults: Arc<DevelopDefaults>,
    pub demosaic: Demosaic,
    /// Where a full-size decode is looked up first.
    pub decode_cache: crate::decode_cache::DecodeCache,
    /// What the photo is opened with and its edit resolved among.
    pub libraries: crate::libraries::Libraries,
    pub identity: String,
    pub kind: PreviewKind,
    /// The long edge asked for; 0 for full size.
    pub edge: u32,
    /// The Library's texture ticket for the photo when it was asked for, for a
    /// photo the grid shows with its edit; the grid takes the result only while it
    /// is unchanged.
    pub ticket: Option<u64>,
    /// Asked for, by a command or by a refresh of a preview that was. A build
    /// nobody asked for (a Standard preview of an edited photo Develop left,
    /// for the magnifier and Develop's stand-in) shows no progress, lists no
    /// failure and records no request, so later edits don't rebuild it.
    pub asked: bool,
    /// Captured resolved extension filters for the photo's edit, when present.
    pub filters: Option<Arc<crate::develop::filters::ResolvedFilters>>,
    /// How HDR edits render SDR previews.
    pub sdr_rendition: crate::model::hdr::SdrRenditionMode,
}

/// How building one photo ended.
#[derive(Debug)]
pub enum Outcome {
    /// Stored, with a thumbnail for the grid when the item has a ticket.
    Built(Option<image::RgbImage>),
    /// A row for this edit and size was there already.
    Fresh,
    Failed(String),
    Cancelled,
}

pub struct Finished {
    pub item: Item,
    pub outcome: Outcome,
}

/// Renders `item` at its edge through the backend, giving up once the flag is set.
pub type Render = fn(&Item, &ExportBackend, Cancel<'_>) -> anyhow::Result<image::RgbImage>;

/// Builds and stores one photo's preview, unless a fresh one is there.
pub fn build_one(
    item: &Item,
    cache: Option<&mut PreviewCache>,
    render: Render,
    backend: &ExportBackend,
    cancel: Cancel<'_>,
) -> Outcome {
    let Some(cache) = cache else {
        return Outcome::Failed("the preview cache can't be opened".into());
    };
    if cache
        .sized_fresh(&item.path, &item.identity, item.kind, item.edge)
        .unwrap_or(false)
    {
        // Asked for again: as good as built now, for the automatic discard.
        let _ = cache.touch_sized(&item.path, &item.identity, item.kind);
        return Outcome::Fresh;
    }
    let stamp = match Stamp::read(&item.path) {
        Ok(stamp) => stamp,
        Err(e) => return Outcome::Failed(format!("{e:#}")),
    };
    let image = match render(item, backend, cancel) {
        Ok(image) => image,
        Err(_) if cancel.is_cancelled() => return Outcome::Cancelled,
        Err(e) => return Outcome::Failed(format!("{e:#}")),
    };
    // The last moment to stop: nothing is stored.
    if cancel.is_cancelled() {
        return Outcome::Cancelled;
    }
    if image.width().max(image.height()) > JPEG_LIMIT {
        return Outcome::Failed(format!(
            "it is larger than a preview can be ({JPEG_LIMIT} pixels a side)"
        ));
    }
    if let Err(e) = cache.store_sized(
        &item.path,
        &item.identity,
        item.kind,
        &stamp,
        item.edge,
        &image,
    ) {
        return Outcome::Failed(format!("it could not be kept: {e:#}"));
    }
    // Recorded again with the row: an automatic discard that ran while this
    // waited may have forgotten the request.
    if item.asked {
        let _ = cache.record_intent(&item.catalog, item.photo, &item.path, item.kind);
    }
    Outcome::Built(item.ticket.map(|_| thumbnail(&image)))
}

fn thumbnail(image: &image::RgbImage) -> image::RgbImage {
    let (w, h) = image.dimensions();
    let scale = THUMBNAIL_EDGE as f32 / w.max(h) as f32;
    if scale >= 1. {
        return image.clone();
    }
    let size = |n: u32| ((n as f32 * scale).round() as u32).max(1);
    image::imageops::resize(
        image,
        size(w),
        size(h),
        image::imageops::FilterType::Triangle,
    )
}

/// Renders a catalog photo as batch export does: its edit resolved through the
/// identity-checked record (a protected or unreadable edit fails, never falling
/// back to the defaults), Upright completed, then a cancellable render through
/// `backend`.
pub fn render(
    item: &Item,
    backend: &ExportBackend,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    let opened = crate::photo::open_source(&item.path, &item.libraries.lenses, cancel)
        .with_context(|| format!("{} can't be read", item.path.display()))?;
    let mut recipe = match item.record.saved(&item.path)? {
        Some(saved) => saved.recipe,
        None => {
            let (profiles, _) = item.libraries.profiles.installed(opened.metadata());
            let profiles = crate::camera_look::with_default(
                &item.path,
                &item.libraries.lenses,
                &item.libraries.fits,
                opened.metadata(),
                profiles,
                cancel,
            );
            item_recipe(item, opened.metadata(), &profiles)?
        }
    };
    let image = match opened {
        Opened::Raw(raw) if needs_full(&recipe, &raw.metadata, item.edge) => {
            crate::export::job::decode_full(
                raw,
                &item.path,
                item.demosaic,
                &item.decode_cache,
                cancel,
            )?
        }
        Opened::Raw(raw) => raw.develop(Decode::Half, cancel)?,
        // A JPEG, PNG or TIFF opens at full size: there is no smaller decode.
        Opened::Rendered(image) => image,
    };
    ensure!(!cancel.is_cancelled(), "Cancelled");
    develop_with_options(
        &mut recipe,
        &image,
        item.edge,
        item.filters.as_deref(),
        item.sdr_rendition,
        backend,
        cancel,
    )
}

/// The edit `item` captured, worked out for the photo as export does.
pub fn item_recipe(
    item: &Item,
    m: &Metadata,
    profiles: &[Arc<crate::camera_profiles::CameraProfile>],
) -> anyhow::Result<Recipe> {
    Ok(crate::edits::resolve(&item.record, &item.path, m, profiles, &item.defaults)?.recipe)
}

/// `recipe` rendered on the decoded photo at `edge` in sRGB, as an export renders
/// it, its Upright and Straighten Auto completed first. Like an export, it renders
/// Point Color's edit even while Visualize Range is on, which a saved edit never is.
/// The build has no AI Denoise source, as a preview before its result is ready.
pub fn develop(
    recipe: &mut Recipe,
    image: &crate::camera_data::CameraImage,
    edge: u32,
    backend: &ExportBackend,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    develop_with_filters(recipe, image, edge, None, backend, cancel)
}
/// Like [`develop`], applying captured resolved extension filters when present.
pub(crate) fn develop_with_filters(
    recipe: &mut Recipe,
    image: &crate::camera_data::CameraImage,
    edge: u32,
    filters: Option<&crate::develop::filters::ResolvedFilters>,
    backend: &ExportBackend,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    develop_with_options(
        recipe,
        image,
        edge,
        filters,
        crate::model::hdr::SdrRenditionMode::HdrOff,
        backend,
        cancel,
    )
}

/// Like [`develop_with_filters`], honoring `sdr_rendition` for HDR edits.
fn develop_with_options(
    recipe: &mut Recipe,
    image: &crate::camera_data::CameraImage,
    edge: u32,
    filters: Option<&crate::develop::filters::ResolvedFilters>,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
    backend: &ExportBackend,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    crate::develop::upright::complete(recipe, image);
    let empty = crate::develop::filters::ResolvedFilters::none();
    let filters = filters.unwrap_or(&empty);
    let checked = recipe.checked()?;
    let out = if sdr_rendition == crate::model::hdr::SdrRenditionMode::CameraRaw
        && recipe.as_rendered().hdr.is_active()
    {
        crate::develop::render_camera_raw_sdr_with_filters(
            image,
            &checked,
            None,
            edge,
            crate::color::OutputSpace::Srgb,
            filters,
            cancel,
        )?
        .image
    } else {
        backend
            .render_export_with_filters(
                image,
                &checked,
                None,
                edge,
                crate::color::OutputSpace::Srgb,
                crate::develop::ExportFormat::Rgb8,
                filters,
                cancel,
            )?
            .0
    };
    let (width, height) = (out.width(), out.height());
    image::RgbImage::from_raw(width, height, out.into_rgb8()).context("Invalid preview size")
}

/// Whether the photo needs its full-size decode for `edge`: the half-size one,
/// cropped and transformed as `recipe` says, falls short of it. Upright or a
/// Straighten Auto still to be worked out always takes the full decode, which
/// Develop measures on, and completing it can shrink the photo (Constrain Crop).
pub fn needs_full(recipe: &Recipe, m: &Metadata, edge: u32) -> bool {
    if edge == 0
        || recipe.upright.needs_analysis()
        || recipe.straighten_pending()
        || (recipe.film_dust.enabled && recipe.film_dust.asset.is_some())
    {
        return true;
    }
    let g = crate::develop::Geometry::for_metadata(m, recipe);
    g.width.max(g.height) / 2 < edge
}

/// How far the builds asked for have got.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    /// Photos that could not be built: their names and why.
    pub failed: Vec<(String, String)>,
}
impl Progress {
    pub fn running(&self) -> bool {
        self.done < self.total
    }
}

/// Cache upkeep the worker does between photos, so the interface never waits
/// for the preview database.
pub enum Op {
    RecordIntent(CatalogLocation, Vec<(PhotoId, PathBuf)>, PreviewKind),
    ForgetIntent(CatalogLocation, Vec<PhotoId>),
    /// Photos whose file was found moved, with its new path.
    MoveIntent(CatalogLocation, Vec<(PhotoId, PathBuf)>),
    /// Discard Previews: the rows of these files and the requests of these
    /// photos, of these kinds.
    Discard(
        CatalogLocation,
        Vec<PhotoId>,
        Vec<PathBuf>,
        Vec<PreviewKind>,
    ),
    Clear(PreviewKind),
    /// Automatically Discard 1:1 Previews: those unused for this long.
    Expire(PreviewKind, std::time::Duration),
    /// Edits saved: each photo with previews asked for (built, waiting or being
    /// built) is built again, unless its preview is still fresh. With `left`,
    /// they are edited photos Develop left: a stale Standard preview nobody
    /// asked for is built too, unasked.
    Refresh {
        items: Vec<Item>,
        left: bool,
    },
}
impl Op {
    /// Whether it removes stored previews of `kind`.
    fn drops(&self, kind: PreviewKind) -> bool {
        match self {
            Op::Discard(.., kinds) => kinds.contains(&kind),
            Op::Clear(cleared) | Op::Expire(cleared, _) => *cleared == kind,
            _ => false,
        }
    }
}

#[derive(Default)]
struct State {
    /// One entry per photo and kind, holding the latest request.
    waiting: VecDeque<Item>,
    /// The photo and kind being built, and whether it was asked for.
    running: Option<(PhotoId, PreviewKind, bool)>,
    /// The flag the running build stops on; replaced when it is set.
    cancel: Arc<AtomicBool>,
    ops: VecDeque<Op>,
    closed: bool,
    progress: Progress,
    /// Bumped by Cancel and Discard: a refresh taken before then queues nothing.
    generation: u64,
    /// A Discard, Clear or expiry of 1:1 previews has run since last taken.
    one_to_one_dropped: bool,
    /// The same, of Standard previews.
    standard_dropped: bool,
    /// The worker took an op or a build and hasn't asked for the next yet.
    working: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

/// The build queue and the thread that works through it.
pub struct Builder {
    shared: Arc<Shared>,
    results: Receiver<Finished>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Builder {
    /// Starts the worker on the cache at `previews`, rendering through `backend`;
    /// `changed` is called after each photo, and when a refresh queues photos:
    /// what the interface paces by and shows changes then too.
    pub fn start(
        previews: Previews,
        render: Render,
        backend: Arc<ExportBackend>,
        changed: impl Fn() + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
        });
        let (tx, results) = mpsc::channel();
        let worker = shared.clone();
        let thread = crate::raw::spawn_background(move || {
            let pool = crate::raw::background_pool(2, "preview-build").ok();
            let mut cache = previews.open_writer().ok();
            // Discarded previews leave space in the file, given back while
            // nothing else is waiting, a short write at a time.
            let mut release = false;
            while let Some(next) = worker.next(release) {
                let (item, cancel) = match next {
                    Next::Op(Op::Refresh { items, left }, generation) => {
                        if let Some(cache) = &cache
                            && worker.refresh(cache, items, left, generation)
                        {
                            changed();
                        }
                        continue;
                    }
                    Next::Op(op, _) => {
                        release |= matches!(op, Op::Discard(..) | Op::Clear(_) | Op::Expire(..));
                        let drops_one_to_one = op.drops(PreviewKind::OneToOne);
                        let drops_standard = op.drops(PreviewKind::Standard);
                        if let Some(cache) = &mut cache {
                            // Best effort, and never worth ending the worker for.
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                maintain(cache, op)
                            }));
                        }
                        if drops_one_to_one || drops_standard {
                            let mut state = worker.state.lock().expect("preview builds");
                            state.one_to_one_dropped |= drops_one_to_one;
                            state.standard_dropped |= drops_standard;
                            drop(state);
                            changed();
                        }
                        continue;
                    }
                    Next::Release => {
                        let step = cache.as_mut().and_then(|cache| {
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                cache.release_step()
                            }))
                            .ok()?
                            .ok()?
                        });
                        // A failed step leaves the rest for the next Discard,
                        // Clear or expiry (run at launch), and a step after
                        // each prune.
                        match step {
                            Some(pause) => std::thread::sleep(pause),
                            None => release = false,
                        }
                        continue;
                    }
                    Next::Build(item, cancel) => (*item, cancel),
                };
                let held = cache.as_mut();
                let build = || build_one(&item, held, render, &backend, Cancel::new(&cancel));
                let caught =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &pool {
                        Some(pool) => pool.install(build),
                        None => build(),
                    }));
                let outcome = caught.unwrap_or_else(|panic| {
                    // The cache may have been left mid-write.
                    cache = previews.open_writer().ok();
                    let message = crate::app::worker::panic_message(&*panic);
                    Outcome::Failed(format!("stopped unexpectedly: {message}"))
                });
                let finished = Finished { item, outcome };
                let idle = worker.finish(&finished);
                if tx.send(finished).is_err() {
                    break;
                }
                changed();
                if idle {
                    // As the export queue does when it drains: the device and its
                    // pipelines stay, the photo's and the bands' memory goes.
                    backend.release_buffers();
                }
            }
            // Quitting waits for this thread: see [`PreviewCache::close_at_exit`].
            if let Some(cache) = cache {
                cache.close_at_exit();
            }
        });
        Self {
            shared,
            results,
            thread: Some(thread),
        }
    }

    /// Queues `items`; a photo already waiting takes the newer request in its
    /// place, and one being built queues behind itself. Returns how many were
    /// added.
    pub fn submit(&self, items: Vec<Item>) -> usize {
        let added = self
            .shared
            .state
            .lock()
            .expect("preview builds")
            .enqueue(items);
        self.shared.wake.notify_one();
        added
    }

    /// Stops the build under way if it is of `kind` (and of one of `photos`,
    /// when given); the others carry on.
    pub fn cancel_running(&self, photos: Option<&[PhotoId]>, kind: PreviewKind) {
        let mut state = self.shared.state.lock().expect("preview builds");
        if state.running.is_some_and(|(photo, running, _)| {
            running == kind && photos.is_none_or(|p| p.contains(&photo))
        }) {
            state.cancel.store(true, Ordering::Relaxed);
            state.cancel = Arc::default();
        }
    }

    /// Queues `expire` in place of any expiry not run yet, which an earlier
    /// setting asked for; `None` (Never) only removes those.
    pub fn replace_expiry(&self, expire: Option<Op>) {
        let mut state = self.shared.state.lock().expect("preview builds");
        state.ops.retain(|op| !matches!(op, Op::Expire(..)));
        state.ops.extend(expire);
        drop(state);
        self.shared.wake.notify_one();
    }

    pub fn maintain(&self, op: Op) {
        self.shared
            .state
            .lock()
            .expect("preview builds")
            .ops
            .push_back(op);
        self.shared.wake.notify_one();
    }

    /// Cancel: nothing waiting starts, and the photo being built stops without
    /// storing anything.
    pub fn cancel(&self) {
        let mut state = self.shared.state.lock().expect("preview builds");
        let dropped = state.waiting.iter().filter(|item| item.asked).count();
        state.waiting.clear();
        // A refresh not yet looked at, or being looked at, would queue builds again.
        state.ops.retain(|op| !matches!(op, Op::Refresh { .. }));
        state.generation += 1;
        state.progress.total -= dropped;
        state.cancel.store(true, Ordering::Relaxed);
        state.cancel = Arc::default();
    }

    /// Drops the builds not started of `photos` (all of them when `None`), of
    /// `kinds`.
    pub fn drop_waiting(&self, photos: Option<&[PhotoId]>, kinds: &[PreviewKind]) {
        let mut state = self.shared.state.lock().expect("preview builds");
        let asked = |state: &State| state.waiting.iter().filter(|item| item.asked).count();
        let before = asked(&state);
        state.waiting.retain(|item| {
            !(kinds.contains(&item.kind) && photos.is_none_or(|p| p.contains(&item.photo)))
        });
        let dropped = before - asked(&state);
        state.progress.total -= dropped;
        state.generation += 1;
        for op in &mut state.ops {
            if let Op::Refresh { items, .. } = op {
                items.retain(|item| {
                    !(kinds.contains(&item.kind) && photos.is_none_or(|p| p.contains(&item.photo)))
                });
            }
        }
    }

    /// Whether 1:1 previews were discarded, cleared or expired since last
    /// asked: those found stored may be gone.
    pub fn take_one_to_one_dropped(&self) -> bool {
        std::mem::take(
            &mut self
                .shared
                .state
                .lock()
                .expect("preview builds")
                .one_to_one_dropped,
        )
    }
    /// Whether 1:1 previews were dropped and not taken yet, leaving it to
    /// `take_one_to_one_dropped`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn one_to_one_dropped(&self) -> bool {
        self.shared.state.lock().unwrap().one_to_one_dropped
    }
    /// Whether Standard previews were discarded, cleared or expired since
    /// last asked: those the magnifier found stored may be gone.
    pub fn take_standard_dropped(&self) -> bool {
        std::mem::take(
            &mut self
                .shared
                .state
                .lock()
                .expect("preview builds")
                .standard_dropped,
        )
    }
    /// Whether the worker has nothing left to do: no upkeep, refresh or
    /// build waiting or under way, asked for or not. Builds nobody asked for
    /// show no progress, so tests wait on this to see that none were queued.
    #[cfg(any(test, feature = "test-support"))]
    pub fn idle(&self) -> bool {
        let state = self.shared.state.lock().unwrap();
        !state.working && state.ops.is_empty() && state.waiting.is_empty()
    }
    /// Whether Standard previews were dropped and not taken yet, leaving it
    /// to `take_standard_dropped`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn standard_dropped(&self) -> bool {
        self.shared.state.lock().unwrap().standard_dropped
    }
    pub fn progress(&self) -> Progress {
        self.shared
            .state
            .lock()
            .expect("preview builds")
            .progress
            .clone()
    }
    /// Whether a build is waiting or under way, without copying the report.
    fn running(&self) -> bool {
        self.shared
            .state
            .lock()
            .expect("preview builds")
            .progress
            .running()
    }

    /// A finished report is put away; a running one stays.
    pub fn dismiss(&self) {
        let mut state = self.shared.state.lock().expect("preview builds");
        if !state.progress.running() {
            state.progress = Progress::default();
        }
    }

    /// The next finished photo, or `Err` once the worker is gone.
    #[cfg(any(test, feature = "test-support"))]
    pub fn expiry_count(&self) -> usize {
        self.shared
            .state
            .lock()
            .unwrap()
            .ops
            .iter()
            .filter(|op| matches!(op, Op::Expire(..)))
            .count()
    }
    pub fn try_recv(&self) -> Result<Finished, TryRecvError> {
        self.results.try_recv()
    }

    /// Stops the worker at exit: the photo being built is cancelled and nothing
    /// else starts. Returns the thread, to wait for.
    pub fn close(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.shared.close();
        self.thread.take()
    }
}

impl Drop for Builder {
    /// Signals the worker; joining is the exit hook's to decide.
    fn drop(&mut self) {
        self.shared.close();
    }
}

enum Next {
    /// Upkeep, with the generation it was taken in.
    Op(Op, u64),
    Build(Box<Item>, Arc<AtomicBool>),
    /// A step of giving back the space discarded previews left.
    Release,
}

impl State {
    /// Queues `items`, each in the place of a waiting request for its photo and
    /// kind; returns how many asked for were added to the progress. An
    /// unasked build leaves a waiting one that was asked for as it is, with
    /// its ticket, edit and size: a quiet refresh that looked before the
    /// request came in must not take its place. Nothing asked for starts no
    /// progress, so the last one's failures stay listed until they are
    /// dismissed.
    fn enqueue(&mut self, items: Vec<Item>) -> usize {
        if items.is_empty() {
            return 0;
        }
        if items.iter().any(|item| item.asked) && !self.progress.running() {
            self.progress = Progress::default();
        }
        let mut added = 0;
        for item in items {
            // A quiet build under way of a photo now asked for stops: it
            // gives the grid no thumbnail, and once it stored the preview the
            // request would find it fresh and give none either.
            if item.asked && self.running == Some((item.photo, item.kind, false)) {
                self.cancel.store(true, Ordering::Relaxed);
                self.cancel = Arc::default();
            }
            let waiting = self
                .waiting
                .iter_mut()
                .find(|w| w.photo == item.photo && w.kind == item.kind);
            let counted = match waiting {
                Some(waiting) if waiting.asked && !item.asked => false,
                Some(waiting) => {
                    let counted = !waiting.asked && item.asked;
                    *waiting = item;
                    counted
                }
                None => {
                    let asked = item.asked;
                    self.waiting.push_back(item);
                    asked
                }
            };
            added += usize::from(counted);
        }
        self.progress.total += added;
        added
    }
    /// Whether a build of the photo asked for is waiting or running.
    fn pending(&self, photo: PhotoId, kind: PreviewKind) -> bool {
        self.running == Some((photo, kind, true))
            || self
                .waiting
                .iter()
                .any(|item| item.photo == photo && item.kind == kind && item.asked)
    }
}

impl Shared {
    /// Queues the items of a refresh that are to be built again; returns
    /// whether it queued any asked for. With `left`, a stale Standard preview
    /// nobody asked for is queued too, unasked. The cache and file checks run
    /// without the lock the interface queues through, as a file on a stalled
    /// share can hold them up.
    fn refresh(&self, cache: &PreviewCache, items: Vec<Item>, left: bool, generation: u64) -> bool {
        let pending: Vec<bool> = match self.state.lock() {
            Ok(state) => items
                .iter()
                .map(|item| state.pending(item.photo, item.kind))
                .collect(),
            Err(_) => return false,
        };
        let stale: Vec<Item> = items
            .into_iter()
            .zip(pending)
            .filter_map(|(mut item, pending)| {
                item.asked = pending
                    || cache
                        .has_intent(&item.catalog, item.photo, &item.path, item.kind)
                        .unwrap_or(false);
                let wanted = item.asked || (left && item.kind == PreviewKind::Standard);
                if !wanted
                    || cache
                        .sized_fresh(&item.path, &item.identity, item.kind, item.edge)
                        .unwrap_or(false)
                {
                    return None;
                }
                // Develop already showed its own render of the edit in the grid.
                if !item.asked {
                    item.ticket = None;
                }
                Some(item)
            })
            .collect();
        match self.state.lock() {
            Ok(mut state) if state.generation == generation => state.enqueue(stale) > 0,
            _ => false,
        }
    }
    /// Upkeep first, then the next photo, then, when `release`, a step of
    /// giving space back; `None` once closed.
    fn next(&self, release: bool) -> Option<Next> {
        let mut state = self.state.lock().ok()?;
        state.working = false;
        loop {
            // Upkeep asked for goes through even at exit: a Discard already
            // reported must not come back on the next launch.
            if let Some(op) = state.ops.pop_front() {
                state.working = true;
                return Some(Next::Op(op, state.generation));
            }
            if state.closed {
                return None;
            }
            if let Some(item) = state.waiting.pop_front() {
                state.working = true;
                state.running = Some((item.photo, item.kind, item.asked));
                let cancel = state.cancel.clone();
                return Some(Next::Build(Box::new(item), cancel));
            }
            if release {
                return Some(Next::Release);
            }
            state = self.wake.wait(state).ok()?;
        }
    }
    /// Records how a build ended; whether the queue is open and idle.
    fn finish(&self, finished: &Finished) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        state.running = None;
        // A build nobody asked for isn't counted, and its failure only leaves
        // the camera's preview to stand in.
        if !finished.item.asked {
            return !state.closed && state.waiting.is_empty();
        }
        state.progress.done += 1;
        if let Outcome::Failed(why) = &finished.outcome {
            state
                .progress
                .failed
                .push((finished.item.name.clone(), why.clone()));
        }
        !state.closed && state.waiting.is_empty()
    }
    fn close(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
            state.waiting.clear();
            state.cancel.store(true, Ordering::Relaxed);
        }
        self.wake.notify_all();
    }
}

/// Upkeep is best effort: a failure leaves rows for the budget to evict, or a
/// request that only costs a rebuild.
fn maintain(cache: &mut PreviewCache, op: Op) {
    let _ = match op {
        Op::RecordIntent(catalog, photos, kind) => photos
            .iter()
            .try_for_each(|(photo, path)| cache.record_intent(&catalog, *photo, path, kind)),
        Op::ForgetIntent(catalog, photos) => cache.forget_intent(&catalog, &photos, None),
        Op::MoveIntent(catalog, photos) => photos
            .iter()
            .try_for_each(|(photo, path)| cache.move_intent(&catalog, *photo, path)),
        Op::Discard(catalog, photos, paths, kinds) => kinds.iter().try_for_each(|kind| {
            cache.forget_intent(&catalog, &photos, Some(*kind))?;
            cache.discard(&paths, *kind)
        }),
        Op::Clear(kind) => cache.clear(kind),
        Op::Expire(kind, unused) => cache.expire(kind, unused).map(|_| ()),
        Op::Refresh { .. } => Ok(()),
    };
}

/// The editor's preview builds.
pub struct PreviewBuilds {
    pub builder: Option<Builder>,
    /// The catalog the queued builds are for; another one cancels them.
    pub catalog: Option<CatalogLocation>,
    /// Preferences > Standard Preview Size.
    pub standard_size: StandardPreviewSize,
    /// Physical long edge of the window's current monitor, when known, used to
    /// resolve [`StandardPreviewSize::Auto`].
    display_long_edge: Option<u32>,
    /// Preferences > Automatically Discard 1:1 Previews, after this many days
    /// unused; `None` keeps them.
    pub discard_one_to_one_after: Option<u32>,
    render: Render,
    /// The export queue's backend, which builds render through.
    backend: Arc<ExportBackend>,
    pub previews: Previews,
}

impl PreviewBuilds {
    pub fn new(
        standard_size: StandardPreviewSize,
        discard_one_to_one_after: Option<u32>,
        backend: Arc<ExportBackend>,
    ) -> Self {
        Self {
            builder: None,
            catalog: None,
            standard_size,
            display_long_edge: None,
            discard_one_to_one_after,
            render,
            backend,
            previews: crate::catalog_environment::previews().clone(),
        }
    }
    /// Updates the current monitor's physical long edge used when
    /// [`Self::standard_size`] is [`StandardPreviewSize::Auto`].
    pub fn set_display_long_edge(&mut self, edge: Option<u32>) {
        if let Some(edge) = edge.filter(|&edge| edge > 0) {
            self.display_long_edge = Some(edge);
        }
    }
    /// The last known physical long edge of the window's monitor, if any.
    pub fn display_long_edge(&self) -> Option<u32> {
        self.display_long_edge
    }
    /// Target long edge in pixels for Standard previews right now.
    pub fn resolved_standard_size(&self) -> u32 {
        self.standard_size.resolve(self.display_long_edge)
    }
    /// Builds in the cache at `previews`, rendered by `render` through a CPU-only
    /// backend.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_tests(previews: Previews, render: Render) -> Self {
        Self {
            render,
            previews,
            ..Self::new(
                StandardPreviewSize::Auto,
                DEFAULT_DISCARD_DAYS,
                Arc::new(ExportBackend::cpu_only()),
            )
        }
    }
    pub fn builder(&mut self, wake: &Wake) -> &Builder {
        let (path, render, wake) = (self.previews.clone(), self.render, wake.clone());
        let backend = self.backend.clone();
        self.builder
            .get_or_insert_with(|| Builder::start(path, render, backend, move || wake()))
    }
    pub fn progress(&self) -> Option<Progress> {
        self.builder
            .as_ref()
            .map(Builder::progress)
            .filter(|p| p.total > 0 || !p.failed.is_empty())
    }
    /// Whether a build is waiting or under way: read for the pace every pass,
    /// so the failures a report lists aren't copied.
    pub fn running(&self) -> bool {
        self.builder.as_ref().is_some_and(Builder::running)
    }
    /// Stops the worker at exit; its thread, to wait for.
    pub fn close(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.builder.as_mut().and_then(Builder::close)
    }
    /// Where previews go, and how large, for `kind`.
    pub fn edge(&self, kind: PreviewKind) -> u32 {
        match kind {
            PreviewKind::Standard => self.resolved_standard_size(),
            PreviewKind::OneToOne => 0,
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn backend(&self) -> &Arc<ExportBackend> {
        &self.backend
    }
}

/// What a build request did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queued {
    pub queued: usize,
    /// Offline photos, files Develop can't open, and JPEG, PNG, TIFF, WebP,
    /// AVIF, HEIF or JPEG XL files without an edit, which are their own
    /// previews.
    pub skipped: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refresh that finds every photo's preview already current and queues none
    /// starts no build, so a finished build's failures stay listed until
    /// dismissed; a refresh that queues photos starts a new count.
    #[test]
    fn a_refresh_with_nothing_to_build_keeps_the_last_failures() {
        let mut state = State {
            progress: Progress {
                done: 2,
                total: 2,
                failed: vec![("a.ARW".into(), "unreadable".into())],
            },
            ..Default::default()
        };
        assert_eq!(state.enqueue(Vec::new()), 0);
        assert_eq!(state.progress.failed.len(), 1, "{:?}", state.progress);
        assert_eq!((state.progress.done, state.progress.total), (2, 2));
    }

    fn item(asked: bool, ticket: Option<u64>, identity: &str) -> Item {
        Item {
            catalog: CatalogLocation::File("c.rawmakase".into()),
            photo: PhotoId(1),
            name: "photo.ARW".into(),
            path: "photo.ARW".into(),
            record: EditRecord::default(),
            defaults: Default::default(),
            libraries: crate::libraries::Libraries {
                profiles: crate::camera_profiles::ProfileLibrary::none(),
                ..Default::default()
            },
            demosaic: Demosaic::default(),
            decode_cache: crate::decode_cache::DecodeCache::none(),
            identity: identity.into(),
            kind: PreviewKind::Standard,
            edge: 2048,
            ticket,
            asked,
            filters: None,
            sdr_rendition: crate::model::hdr::SdrRenditionMode::HdrOff,
        }
    }

    #[test]
    fn lightroom_frames_the_same_sensor_crop_and_local_edits_in_every_orientation()
    -> anyhow::Result<()> {
        use crate::develop::Geometry;
        use crate::model::{image_frame::ImageFrame, masks::MaskShape, retouch::RetouchShape};
        let mut job = item(true, None, "test");
        job.record.lightroom = Some(r#"s = {
            CropLeft = 0.12, CropTop = 0.15, CropRight = 0.78, CropBottom = 0.70, CropAngle = 5,
            RetouchInfo = { { centerX = 0.3, centerY = 0.4, sourceX = 0.55, sourceY = 0.45, radius = 0.01 } },
            RedEyeInfo = { { pupil = { ellipse = { centerX = 0.3, centerY = 0.4, sizeX = 0.01, sizeY = 0.02 } } } },
            GradientBasedCorrections = { { LocalExposure2012 = 0.5, CorrectionMasks = {
                { What = "Mask/Gradient", FullX = 0.3, FullY = 0.4, ZeroX = 0.55, ZeroY = 0.45 } } } }
        }"#.into());
        let mut m = Metadata {
            width: 1200,
            height: 800,
            ..Default::default()
        };
        let base = Geometry::for_metadata(&m, &item_recipe(&job, &m, &[])?);
        let view = |g: &Geometry, [x, y]: [f32; 2]| g.view(x * 1200. - 0.5, y * 800. - 0.5);
        let close = |a: [f32; 2], b: [f32; 2]| {
            assert!(
                a.into_iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5),
                "{a:?} vs {b:?}"
            );
        };
        close(view(&base, [0.12, 0.15]), [0., 0.]);
        close(view(&base, [0.78, 0.70]), [1., 1.]);
        use crate::lr_develop::orientation;
        assert_eq!(orientation("?"), None);
        for (source, flip) in (1..=8).zip([0, 1, 3, 2, 4, 6, 7, 5]) {
            m.flip = flip;
            let frame = ImageFrame::for_metadata(&m);
            job.record.orientation = None;
            let original = item_recipe(&job, &m, &[])?;
            for (exif, code) in (1..=8).zip(["AB", "BA", "CD", "DC", "CB", "BC", "AD", "DA"]) {
                let target = orientation(code).unwrap();
                assert_eq!(target.exif(), exif);
                job.record.orientation = Some(target);
                let r = item_recipe(&job, &m, &[])?;
                r.validate()?;
                if source == exif {
                    assert_eq!(r, original);
                }
                // A rendered file is decoded upright. Lightroom still writes sensor
                // coordinates, so it must produce the same image-space edits.
                let [width, height] = frame.size();
                let rendered = Metadata {
                    source: crate::camera_data::Source::Rendered,
                    rendered_orientation: source,
                    width: width as u32,
                    height: height as u32,
                    ..Default::default()
                };
                let baked = item_recipe(&job, &rendered, &[])?;
                assert_eq!(
                    (r.rotation, r.flip_x, r.flip_y),
                    (baked.rotation, baked.flip_x, baked.flip_y)
                );
                assert_eq!((r.crop, r.straighten), (baked.crop, baked.straighten));
                assert_eq!(r.masks, baked.masks);
                assert_eq!(r.retouch, baked.retouch);
                assert_eq!(r.red_eye, baked.red_eye);
                assert_eq!(r.straighten, if target.mirrored { 5. } else { -5. });
                let g = Geometry::for_metadata(&m, &r);
                // Independent EXIF oracle in displayed coordinates (y down).
                let expected = |p| {
                    let [x, y] = view(&base, p);
                    match exif {
                        1 => [x, y],
                        2 => [1. - x, y],
                        3 => [1. - x, 1. - y],
                        4 => [x, 1. - y],
                        5 => [y, x],
                        6 => [1. - y, x],
                        7 => [1. - y, 1. - x],
                        8 => [y, 1. - x],
                        _ => unreachable!(),
                    }
                };
                for p in [[0.12, 0.15], [0.78, 0.70], [0.3, 0.4]] {
                    close(view(&g, p), expected(p));
                }
                let MaskShape::Linear { from, to } = r.masks[0].components[0].shape else {
                    panic!()
                };
                let RetouchShape::Spot { center, .. } = r.retouch[0].shape else {
                    panic!()
                };
                let [dx, dy] = r.retouch[0].offset;
                let project = |p| {
                    let [x, y] = frame.to_source(p);
                    g.view(x, y)
                };
                for p in [from, center, r.red_eye[0].center] {
                    close(project(p), expected([0.3, 0.4]));
                }
                for p in [to, [center[0] + dx, center[1] + dy]] {
                    close(project(p), expected([0.55, 0.45]));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn built_previews_render_the_catalog_turn_once() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut job = item(true, None, "test");
        job.path = dir.path().join("photo.png");
        image::RgbImage::from_fn(96, 64, |x, _| {
            image::Rgb([if x < 48 { 20 } else { 210 }; 3])
        })
        .save(&job.path)?;
        job.record.lightroom = Some("s = { Exposure2012 = 0.2 }".into());
        let backend = ExportBackend::cpu_only();
        let mut cache = PreviewCache::open(&dir.path().join("cache.db"))?;
        for (kind, edge, size) in [
            (PreviewKind::Standard, 48, (32, 48)),
            (PreviewKind::OneToOne, 0, (64, 96)),
        ] {
            job.kind = kind;
            job.edge = edge;
            job.record.orientation = crate::lr_develop::orientation("BC");
            job.identity = identity(&job.record, &job.defaults, "", job.demosaic);
            assert!(matches!(
                build_one(&job, Some(&mut cache), render, &backend, Cancel::NEVER),
                Outcome::Built(_)
            ));
            let image = cache.load_sized(&job.path, &job.identity, kind)?.unwrap();
            assert_eq!(image.dimensions(), size);
            assert!(image.get_pixel(8, 8)[0] < image.get_pixel(8, size.1 - 8)[0]);
            assert!(matches!(
                build_one(&job, Some(&mut cache), render, &backend, Cancel::NEVER),
                Outcome::Fresh
            ));
        }
        Ok(())
    }

    #[test]
    fn only_unsaved_preview_identities_follow_catalog_orientation() {
        let defaults = DevelopDefaults::default();
        let key = |r: &EditRecord| identity(r, &defaults, "", Demosaic::default());
        let mut a = EditRecord::default();
        let mut b = EditRecord {
            orientation: crate::lr_develop::orientation("CD"),
            ..a.clone()
        };
        assert_ne!(key(&a), key(&b));
        a.lightroom = Some("s = { Exposure2012 = 1 }".into());
        b.lightroom.clone_from(&a.lightroom);
        assert_ne!(key(&a), key(&b));
        a.recipe = Some("{}".into());
        b.recipe.clone_from(&a.recipe);
        assert_eq!(key(&a), key(&b));
    }

    /// A quiet refresh that looked at a photo before it was asked for, and
    /// queues after, leaves the request waiting as it was: its ticket gives
    /// the grid the thumbnail, and it is counted once.
    #[test]
    fn an_unasked_build_leaves_a_waiting_request_as_it_is() {
        let mut state = State::default();
        assert_eq!(state.enqueue(vec![item(true, Some(7), "asked")]), 1);
        assert_eq!(state.enqueue(vec![item(false, None, "quiet")]), 0);
        let [waiting] = Vec::from(state.waiting.clone()).try_into().unwrap();
        assert!(waiting.asked);
        assert_eq!(waiting.ticket, Some(7));
        assert_eq!(waiting.identity, "asked");
        assert_eq!(state.progress.total, 1);
        // Asked for after it waited unasked, it takes its place and counts.
        let mut state = State::default();
        assert_eq!(state.enqueue(vec![item(false, None, "quiet")]), 0);
        assert_eq!(state.enqueue(vec![item(true, Some(7), "asked")]), 1);
        assert_eq!(state.waiting[0].ticket, Some(7));
        assert_eq!(state.progress.total, 1);
    }

    /// A quiet build under way of a photo then asked for is cancelled, so the
    /// request builds it with its ticket rather than finding it fresh; one
    /// asked for already, or of another kind, carries on.
    #[test]
    fn asking_for_a_photo_being_built_quietly_cancels_that_build() {
        let mut state = State {
            running: Some((PhotoId(1), PreviewKind::OneToOne, false)),
            ..Default::default()
        };
        let cancel = state.cancel.clone();
        state.enqueue(vec![item(true, Some(7), "asked")]);
        assert!(!cancel.load(Ordering::Relaxed));
        state.running = Some((PhotoId(1), PreviewKind::Standard, true));
        state.enqueue(vec![item(true, Some(7), "asked")]);
        assert!(!cancel.load(Ordering::Relaxed));
        state.running = Some((PhotoId(1), PreviewKind::Standard, false));
        state.enqueue(vec![item(false, None, "quiet")]);
        assert!(!cancel.load(Ordering::Relaxed));
        state.enqueue(vec![item(true, Some(7), "asked")]);
        assert!(cancel.load(Ordering::Relaxed));
        assert!(
            !state.cancel.load(Ordering::Relaxed),
            "the next build carries on"
        );
    }
}
