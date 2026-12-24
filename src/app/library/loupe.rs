//! Lightroom's Loupe in the Library: the active photo large, with the
//! filmstrip below. Online RAWs and edited photos without a current stored
//! preview (or zoomed/magnified without a current 1:1 preview, or HDR edits on
//! an HDR display) are loaded and drawn by Develop's own pipeline (see
//! `Editor::loupe_viewport`); this module shows the rest. Unedited JPEG, TIFF
//! and PNG files, offline photos, and online developed photos with a current
//! Standard (or 1:1) preview are prepared in the background no larger than the
//! view, with the next photo in the direction of travel prepared ahead and kept
//! within a budget until shown.
use super::{Action, thumbnails};
use crate::app::preferences::monitor::DisplayProfile;
use crate::app::ui::design::text;
use crate::app::ui::theme;
use crate::app::view::backdrop::Backdrop;
use crate::app::view::magnifier::StandInAt;
use crate::app::view::navigator::{Zoom, scroll_pan};
use crate::app::worker::Latest;
use crate::catalog::{Photo, PhotoId};
use crate::model::orientation::Orientation;
use eframe::egui::{self, Color32, Vec2};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, channel},
};

/// Prepared neighbours kept, in bytes; the oldest go first.
const PREFETCHED_BYTES: usize = 64 << 20;

/// A preview as asked for: photo, file (photo ids can be reused), the view's
/// size in pixels, the monitor profile it is converted to, catalog orientation,
/// and the stored preview identity when read from the preview cache.
type Key = (
    PhotoId,
    PathBuf,
    [u32; 2],
    DisplayProfile,
    Option<Orientation>,
    Option<String>,
);
/// What a request reads, whatever the view's size: the photo, its file, the
/// display profile and, for an offline RAW, its stored preview's identity.
type Source = (
    PhotoId,
    PathBuf,
    DisplayProfile,
    Option<String>,
    Option<Orientation>,
);

struct Job {
    ticket: u64,
    /// A neighbour prepared ahead, kept under this key.
    ahead: Option<Key>,
    path: PathBuf,
    /// The size in pixels of the view the image is fitted in. The preview is
    /// made at exactly the size it is drawn at, so it is drawn one texel to one
    /// screen pixel: shrunk by the GPU's linear filtering, it would look soft.
    view: [u32; 2],
    /// For an offline RAW: the identity of its stored Standard preview, read
    /// from the preview cache instead of the file.
    stored: Option<String>,
    orientation: Option<Orientation>,
    display: DisplayProfile,
    cancel: Arc<AtomicBool>,
}
struct Done {
    ticket: u64,
    ahead: Option<Key>,
    result: Result<Prepared, String>,
}
/// A preview for the view, and the size of the image it was made from.
struct Prepared {
    image: image::RgbImage,
    full: (u32, u32),
}
/// What the Loupe shows under the photo.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum State {
    Loading,
    Ready,
    Failed(String),
}

pub(super) struct Loupe {
    pub regions: super::zoom::Regions,
    worker: Latest<Job>,
    /// Prepares the neighbour, on its own so it never holds up the photo shown.
    ahead: Latest<Job>,
    ahead_cancel: Arc<AtomicBool>,
    /// The neighbour asked for last, and those ready, oldest first.
    ahead_requested: Option<Key>,
    prefetched: std::collections::VecDeque<(Key, Prepared)>,
    results: Receiver<Done>,
    ticket: u64,
    /// What the current ticket asked for.
    requested: Option<Key>,
    /// What the texture shown was asked for as: unlike `requested` while a
    /// resize of the photo shown is made, the old size staying on screen.
    shown: Option<Key>,
    cancel: Arc<AtomicBool>,
    texture: Option<egui::TextureHandle>,
    /// The size of the image shown, and of the view in pixels, for its Fit.
    full: Option<(u32, u32)>,
    pub(super) view: Vec2,
    /// The photo zoomed in when the view was last drawn, and the part of it in
    /// view (`Zoom::shown`), for the minimap; none when all of it shows.
    in_view: Option<(PhotoId, [f32; 4])>,
    /// The zoom before the last click toggled it, and when, for a
    /// double-click to undo.
    before_click: Option<(Zoom, f64, Option<PhotoId>)>,
    pub state: State,
    /// The photo's failure, until the Library says it in the top bar.
    unreported: Option<String>,
    /// What the current ticket reads.
    reading: Option<Source>,
    /// What failed to be read. A window resized over it does not read it
    /// again at each size; moving to another photo and back, a save of the
    /// file or a reset does.
    failed: Option<Source>,
    /// The monitor profile the preview and the zoomed region are converted to.
    display: DisplayProfile,
    /// The file shown was saved again: made again, the one shown staying.
    stale: bool,
    /// Counts what voids the neighbours prepared ahead (a save, a reset), so
    /// one prepared before is dropped when it comes.
    ahead_generation: u64,
    /// The latest foreground ticket whose result has been queued on `results`,
    /// whether or not [`Self::poll`] has taken it yet.
    #[cfg(test)]
    completed_ticket: Arc<std::sync::atomic::AtomicU64>,
}
impl Loupe {
    pub(super) fn new(wake: crate::app::shell::host::Wake) -> Self {
        Self::new_with_previews(wake, crate::catalog_environment::previews().clone())
    }
    #[cfg(test)]
    pub(super) fn with_previews(
        wake: crate::app::shell::host::Wake,
        previews: crate::catalog::preview_cache::Previews,
    ) -> Self {
        Self::new_with_previews(wake, previews)
    }
    fn new_with_previews(
        wake: crate::app::shell::host::Wake,
        previews: crate::catalog::preview_cache::Previews,
    ) -> Self {
        let (tx, results) = channel();
        #[cfg(test)]
        let completed_ticket = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker = |tx: std::sync::mpsc::Sender<Done>,
                      wake: crate::app::shell::host::Wake,
                      cache: crate::catalog::preview_cache::Previews| {
            #[cfg(test)]
            let completed_ticket = completed_ticket.clone();
            Latest::new(move |job: Job| {
                if job.cancel.load(Ordering::Relaxed) {
                    return;
                }
                let send = |result| {
                    let _ = tx.send(Done {
                        ticket: job.ticket,
                        ahead: job.ahead.clone(),
                        result,
                    });
                    #[cfg(test)]
                    if job.ahead.is_none() {
                        completed_ticket.store(job.ticket, Ordering::Release);
                    }
                    wake();
                };
                let prepared = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let image = match &job.stored {
                        Some(identity) => stored(&cache, &job.path, identity),
                        None => match job.orientation {
                            Some(target) => thumbnails::oriented(&job.path, target, u32::MAX),
                            None => crate::raster::decode(&job.path),
                        },
                    };
                    image.map(|image| {
                        let (width, height) = image.dimensions();
                        let edge = crate::develop::quality::fit_edge(width, height, job.view);
                        let mut shown = thumbnails::downscale(&image, edge);
                        job.display.convert(&mut shown);
                        Prepared {
                            full: image.dimensions(),
                            image: shown,
                        }
                    })
                }));
                match prepared {
                    _ if job.cancel.load(Ordering::Relaxed) => {}
                    Ok(Ok(image)) => send(Ok(image)),
                    Ok(Err(e)) => send(Err(format!("{e:#}"))),
                    Err(_) => send(Err("The preview could not be built".into())),
                }
            })
        };
        #[cfg(test)]
        let regions = super::zoom::Regions::with_previews(wake.clone(), previews.clone());
        #[cfg(not(test))]
        let regions = super::zoom::Regions::new(wake.clone());
        Self {
            regions,
            in_view: None,
            worker: worker(tx.clone(), wake.clone(), previews.clone()),
            ahead: worker(tx, wake, previews),
            ahead_cancel: Default::default(),
            ahead_requested: None,
            prefetched: Default::default(),
            results,
            ticket: 0,
            requested: None,
            shown: None,
            cancel: Default::default(),
            texture: None,
            full: None,
            view: Vec2::ZERO,
            before_click: None,
            state: State::Loading,
            unreported: None,
            reading: None,
            failed: None,
            display: DisplayProfile::default(),
            stale: false,
            ahead_generation: 0,
            #[cfg(test)]
            completed_ticket,
        }
    }
    /// A new request: the earlier one's result, and its failure, are dropped.
    fn next_ticket(&mut self) {
        self.ticket += 1;
        self.unreported = None;
        self.failed = None;
    }
    /// Asks for `photo` fitted in a view `view` pixels in size, unless that is
    /// already on its way; from its stored preview with that identity when
    /// `stored` says so.
    fn request(
        &mut self,
        ctx: &egui::Context,
        photo: &Photo,
        view: [u32; 2],
        stored: Option<String>,
    ) {
        let wanted = key(photo, view, &self.display, stored.clone());
        let asked = self.requested.as_ref() == Some(&wanted) && !std::mem::take(&mut self.stale);
        if asked && self.state == State::Ready {
            return;
        }
        // Prepared ahead, perhaps finishing after it was asked for again:
        // shown at once.
        if let Some(at) = self.prefetched.iter().position(|(k, _)| *k == wanted) {
            let (_, prepared) = self.prefetched.remove(at).unwrap();
            self.cancel.store(true, Ordering::Relaxed);
            self.next_ticket();
            self.requested = Some(wanted);
            self.show(ctx, prepared);
            return;
        }
        let source = (
            photo.id,
            photo.path.clone(),
            self.display.clone(),
            stored,
            photo.orientation,
        );
        if asked || self.failed.as_ref() == Some(&source) {
            return;
        }
        let same_photo = self.requested.as_ref().is_some_and(|r| r.0 == photo.id);
        self.requested = Some(wanted);
        // Moving on cancels the photo being prepared; its result is dropped.
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Default::default();
        self.next_ticket();
        if !same_photo {
            self.texture = None;
            self.shown = None;
            self.full = None;
            self.state = State::Loading;
        }
        self.worker.submit(Job {
            ticket: self.ticket,
            ahead: None,
            path: photo.path.clone(),
            view,
            stored: source.3.clone(),
            orientation: photo.orientation,
            display: self.display.clone(),
            cancel: self.cancel.clone(),
        });
        self.reading = Some(source);
    }
    /// Whether the photo shown is the one asked for last, at the size asked
    /// for: not while a resize of it is made, which a window dragged asks for
    /// frame after frame.
    fn shows_as_asked(&self) -> bool {
        self.state == State::Ready && self.shown == self.requested
    }
    /// Whether the texture held shows photo `id`. It stays on screen while a
    /// resize of the photo is made, and also if that resize fails.
    fn holds(&self, id: PhotoId) -> bool {
        self.texture.is_some() && self.shown.as_ref().is_some_and(|shown| shown.0 == id)
    }
    /// Prepares `photo`, the next one along, unless it is ready or on its way.
    fn prepare_ahead(&mut self, photo: &Photo, view: [u32; 2], stored: Option<String>) {
        let wanted = key(photo, view, &self.display, stored.clone());
        if self.ahead_requested.as_ref() == Some(&wanted)
            || self.prefetched.iter().any(|(k, _)| *k == wanted)
        {
            return;
        }
        self.ahead_cancel.store(true, Ordering::Relaxed);
        self.ahead_cancel = Default::default();
        self.ahead_requested = Some(wanted.clone());
        self.ahead.submit(Job {
            ticket: self.ahead_generation,
            ahead: Some(wanted),
            path: photo.path.clone(),
            view,
            stored,
            orientation: photo.orientation,
            display: self.display.clone(),
            cancel: self.ahead_cancel.clone(),
        });
    }
    fn show(&mut self, ctx: &egui::Context, Prepared { image, full }: Prepared) {
        self.shown = self.requested.clone();
        self.full = Some(full);
        let size = [image.width() as usize, image.height() as usize];
        self.texture = Some(ctx.load_texture(
            "library-loupe",
            egui::ColorImage::from_rgb(size, image.as_raw()),
            egui::TextureOptions::LINEAR,
        ));
        self.state = State::Ready;
    }
    /// The file at `path` was saved again: the preview of it shown is made
    /// again, the one shown staying until then; one prepared ahead and the
    /// zoomed region, decoded from the version before, go.
    pub(super) fn renew(&mut self, path: &std::path::Path) {
        self.prefetched.retain(|(key, _)| key.1 != path);
        // A neighbour on its way, or come and not taken yet, may be of the
        // version before: dropped, and prepared again.
        self.ahead_cancel.store(true, Ordering::Relaxed);
        self.ahead_requested = None;
        self.ahead_generation += 1;
        if self.requested.as_ref().is_some_and(|key| key.1 == path) {
            self.cancel.store(true, Ordering::Relaxed);
            self.next_ticket();
            self.stale = true;
            self.regions.release();
        }
    }
    /// Converts to `display` from now on: what was converted for another
    /// goes, and the photo shown is asked for again.
    pub(super) fn set_display(&mut self, display: DisplayProfile) {
        if self.display != display {
            self.display = display.clone();
            self.regions.set_display(display);
            self.reset();
        }
    }
    /// Drops prefetched and in-flight stored previews after previews are
    /// discarded, cleared, expired or invalidated by changed defaults.
    pub(super) fn forget_stored(&mut self) {
        self.prefetched.retain(|(key, _)| key.5.is_none());
        if self.ahead_requested.as_ref().is_some_and(|k| k.5.is_some()) {
            self.ahead_cancel.store(true, Ordering::Relaxed);
            self.ahead_requested = None;
            self.ahead_generation += 1;
        }
        if self.requested.as_ref().is_some_and(|k| k.5.is_some())
            || self.shown.as_ref().is_some_and(|k| k.5.is_some())
        {
            self.reset();
        } else if self.regions.holds() {
            self.regions.release();
        }
    }
    /// Lets go of what the Loupe's own preview holds, unless already idle.
    fn idle(&mut self) {
        if self.requested.is_some() || self.texture.is_some() || self.regions.region.is_some() {
            self.reset();
        }
    }
    /// Forgets the photo shown and lets go of what is held for it.
    pub(super) fn reset(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.ahead_cancel.store(true, Ordering::Relaxed);
        self.ahead_requested = None;
        self.ahead_generation += 1;
        self.prefetched.clear();
        self.regions.release();
        self.requested = None;
        self.shown = None;
        self.full = None;
        self.texture = None;
        self.state = State::Loading;
        // A result on its way is the forgotten photo's.
        self.next_ticket();
    }
    /// The photo's failure, once, for the top bar.
    pub(super) fn take_failure(&mut self) -> Option<String> {
        self.unreported.take()
    }
    /// How many requests have been made, each with a ticket.
    #[cfg(test)]
    pub(super) fn tickets(&self) -> u64 {
        self.ticket
    }
    /// Waits until the current ticket's result has been queued without polling
    /// it into the Loupe's state.
    #[cfg(test)]
    pub(super) fn wait_for_queued_result(&self) {
        let started = std::time::Instant::now();
        while self.completed_ticket.load(Ordering::Acquire) != self.ticket
            && started.elapsed() < std::time::Duration::from_secs(20)
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            self.completed_ticket.load(Ordering::Acquire),
            self.ticket,
            "Loupe worker did not queue ticket {} in time",
            self.ticket
        );
    }
    fn poll(&mut self, ctx: &egui::Context) {
        self.regions.poll();
        while let Ok(done) = self.results.try_recv() {
            if let Some(key) = done.ahead {
                if done.ticket != self.ahead_generation {
                    continue;
                }
                if let Ok(image) = done.result {
                    self.prefetched.push_back((key, image));
                    let bytes = |p: &std::collections::VecDeque<(Key, Prepared)>| {
                        p.iter().map(|(_, p)| p.image.as_raw().len()).sum::<usize>()
                    };
                    while bytes(&self.prefetched) > PREFETCHED_BYTES {
                        self.prefetched.pop_front();
                    }
                }
                continue;
            }
            if done.ticket != self.ticket {
                continue;
            }
            match done.result {
                Ok(prepared) => self.show(ctx, prepared),
                Err(e) => {
                    self.unreported = Some(e.clone());
                    self.failed = self.reading.clone();
                    self.state = State::Failed(e);
                }
            }
        }
    }
    /// Takes the results that have come in, as a frame does.
    #[cfg(test)]
    pub(super) fn poll_now(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
    }
    #[cfg(test)]
    pub(super) fn wait(&mut self, ctx: &egui::Context) {
        let started = std::time::Instant::now();
        while self.state == State::Loading && started.elapsed() < std::time::Duration::from_secs(20)
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll(ctx);
        }
    }
    #[cfg(test)]
    pub(super) fn wait_ahead(&mut self, ctx: &egui::Context) {
        let started = std::time::Instant::now();
        while self.prefetched.is_empty() && started.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll(ctx);
        }
    }
    #[cfg(test)]
    pub(super) fn texture(&self) -> Option<&egui::TextureHandle> {
        self.texture.as_ref()
    }
    #[cfg(test)]
    pub(super) fn texture_size(&self) -> Option<[usize; 2]> {
        self.texture.as_ref().map(|t| t.size())
    }
    /// The size of the view the next photo along was last asked for at.
    #[cfg(test)]
    pub(super) fn ahead_view(&self) -> Option<[u32; 2]> {
        self.ahead_requested.as_ref().map(|key| key.2)
    }
}

/// The stored Standard preview of a developed photo, else its 1:1 preview.
fn stored(
    previews: &crate::catalog::preview_cache::Previews,
    path: &std::path::Path,
    identity: &str,
) -> anyhow::Result<image::RgbImage> {
    use crate::catalog::preview_cache::PreviewKind;
    let cache = previews.open()?;
    match cache.load_sized_cached(path, identity, PreviewKind::Standard)? {
        Some(image) => Ok(image),
        None => cache
            .load_sized_cached(path, identity, PreviewKind::OneToOne)?
            .ok_or_else(|| anyhow::anyhow!("No stored preview")),
    }
}
/// The full size a zoomed photo is laid out at: its regions' once one is read,
/// else the size read with its preview, which places it zoomed at once. An
/// offline RAW's preview is its stored Standard one, smaller than the 1:1
/// preview its regions come from, so only the regions' size counts for it.
pub(super) fn zoomed_size(
    regions: Option<[u32; 2]>,
    preview: Option<(u32, u32)>,
    available: bool,
) -> Option<[u32; 2]> {
    regions.or_else(|| preview.filter(|_| available).map(|(w, h)| [w, h]))
}
/// Whether a view zoomed in waits for its region with none to draw yet, as when
/// the photo's full decode is first read. It is false while a pan or a zoom
/// waits for the next region, because the last one is still drawn.
pub(super) fn loading(regions: &super::zoom::Regions) -> bool {
    regions.pending() && regions.region.is_none()
}
/// Where a photo `full` pixels in size is drawn in `view` at `zoom`, once a
/// drag of `drag` points has panned it: `zoom.level` screen pixels per image
/// pixel, covering the view where it is larger and centred where it is
/// smaller. `zoom.pan` is kept within those bounds.
pub(super) fn zoomed_rect(
    view: egui::Rect,
    full: [u32; 2],
    ppp: f32,
    zoom: &mut Zoom,
    drag: Vec2,
) -> egui::Rect {
    let size = egui::vec2(full[0] as f32, full[1] as f32) * zoom.level / ppp;
    zoom.pan[0] -= drag.x / size.x;
    zoom.pan[1] -= drag.y / size.y;
    for i in 0..2 {
        let half = view.size()[i] / 2. / size[i];
        zoom.pan[i] = if half >= 0.5 {
            0.5
        } else {
            zoom.pan[i].clamp(half, 1. - half)
        };
    }
    egui::Rect::from_min_size(
        view.center() - egui::vec2(zoom.pan[0] * size.x, zoom.pan[1] * size.y),
        size,
    )
}
/// Paints a zoomed region's `texture` where it lies on the photo drawn at
/// `at`; `part` is its x, y, width and height as fractions of the photo.
pub(super) fn paint_region(
    painter: &egui::Painter,
    texture: &egui::TextureHandle,
    at: egui::Rect,
    [x, y, w, h]: [f32; 4],
) {
    let place = egui::Rect::from_min_size(
        at.min + egui::vec2(x * at.width(), y * at.height()),
        egui::vec2(w * at.width(), h * at.height()),
    );
    let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
    painter.image(texture.id(), place, uv, Color32::WHITE);
}
/// Whether a zoomed photo whose size [`zoomed_size`] doesn't know yet waits for
/// it, drawing nothing, rather than showing at Fit: while its preview is
/// `loading`, and for an offline RAW (not `available`) until its 1:1 preview
/// is read, unless reading it `failed`, as when it has none.
pub(super) fn awaits_size(loading: bool, available: bool, failed: bool) -> bool {
    loading || !available && !failed
}
fn key(photo: &Photo, view: [u32; 2], display: &DisplayProfile, stored: Option<String>) -> Key {
    (
        photo.id,
        photo.path.clone(),
        view,
        display.clone(),
        photo.orientation,
        stored,
    )
}

impl<
    C: std::ops::DerefMut<Target = super::LibraryCore>,
    U: std::ops::DerefMut<Target = super::LibraryUi>,
> super::LibraryHost<C, U>
{
    /// E, Return or a double-click: the active photo, large.
    pub(crate) fn open_loupe(&mut self) {
        self.close_people_view();
        if self.selection.active.is_none() {
            let first = self.visible.first().map(|i| self.session.photos()[*i].id);
            self.select(first);
        }
        if self.selection.active.is_some() {
            self.core.view = super::core::View::Loupe;
        } else if self.loupe_open() {
            self.core.view = super::core::View::Grid;
        }
        self.ui.loupe.before_click = None;
        self.scroll_to_active = true;
    }
    /// A click in the Loupe toggled the zoom away from `before`.
    pub(in crate::app) fn loupe_zoom_toggled(&mut self, before: Zoom, at: f64) {
        self.ui.loupe.before_click = Some((before, at, self.selection.active));
    }
    /// A double-click: back to the grid, as in Lightroom. Returns the zoom
    /// from before its first click, which is undone.
    pub(in crate::app) fn loupe_double_click(&mut self, now: f64) -> Option<Zoom> {
        // Only a toggle by this double-click's own first click counts.
        let before = self
            .ui
            .loupe
            .before_click
            .take()
            .filter(|(_, at, photo)| now - at < 1. && *photo == self.selection.active)
            .map(|(zoom, ..)| zoom);
        self.close_loupe();
        before
    }
    /// G or Esc: back to the grid, at the active photo.
    pub(crate) fn close_loupe(&mut self) {
        self.ui.loupe.before_click = None;
        if self.loupe_open() {
            self.core.view = super::core::View::Grid;
            self.ui.loupe.reset();
            self.scroll_to_active = true;
        }
    }
    /// The Loupe in place of the grid. Its toolbar, with the view buttons, zoom
    /// and the magnifier, is the editor's (`Editor::library_loupe_toolbar`), drawn
    /// below it first.
    /// With the `magnifier` on, its lens reads the file's full-resolution pixels
    /// (an offline RAW's 1:1 preview) around the pointer at any zoom, through
    /// the zoomed view's region reader in a lane of its own.
    pub(super) fn loupe(
        &mut self,
        ui: &mut egui::Ui,
        zoom: &mut Zoom,
        mut magnifier: Option<&mut crate::app::view::magnifier::Magnifier>,
        minimap: crate::app::view::minimap::Corner,
        backdrop: Backdrop,
    ) -> Action {
        let palette = theme::palette(ui.ctx());
        self.ui.loupe.poll(ui.ctx());
        let Some(id) = self.selection.active else {
            self.close_loupe();
            return Action::None;
        };
        let Some(photo) = self.photo(id).cloned() else {
            return Action::None;
        };
        // A photo developed is drawn by the editor, through Develop's viewport.
        if self.loupe_develops().is_some() {
            self.ui.loupe.idle();
            return Action::None;
        }
        let available = self.is_available(&photo.path);
        // A developed photo (offline, or online with a current stored preview)
        // reads its stored Standard / 1:1 preview instead of decoding the file.
        let stored_entry = self
            .loupe_stored
            .as_ref()
            .filter(|s| s.photo == photo.id && s.path == photo.path);
        let stored = stored_entry
            .filter(|s| !available || s.use_stored)
            .and_then(|s| s.identity())
            .map(str::to_owned);
        let has_one_to_one = stored_entry.is_some_and(|s| s.can_zoom_stored());
        let one_to_one_size = stored_entry.and_then(|s| s.one_to_one_size);
        // Check online stored-preview load failures BEFORE allocating the stage
        // rect so fallback hands the full CentralPanel rect straight to
        // Develop's `loupe_viewport` on this frame without surfacing a spurious
        // error toast.
        if available && let Some(identity) = stored.as_deref() {
            let fit_failed = matches!(self.ui.loupe.state, State::Failed(_))
                && self
                    .ui
                    .loupe
                    .reading
                    .as_ref()
                    .is_some_and(|r| r.0 == photo.id && r.3.as_deref() == Some(identity));
            if fit_failed {
                // `stored()` already tries Standard then falls back to 1:1, so
                // a Fit read failure means neither cached preview could be read.
                if let Some(entry) = self.loupe_stored_mut() {
                    entry.standard_failed = true;
                    entry.one_to_one_failed = true;
                    entry.use_stored = false;
                }
                self.ui.loupe.reset();
                ui.ctx().request_repaint();
                return Action::None;
            }
            let source = super::zoom::Source::Stored(identity.to_owned());
            let zoom_failed = (zoom.on || magnifier.is_some())
                && self.ui.loupe.regions.reads(photo.id, &photo.path, &source)
                && (self.ui.loupe.regions.error.is_some()
                    || self
                        .ui
                        .loupe
                        .regions
                        .lens_unreadable(photo.id, &photo.path, &source));
            if zoom_failed {
                if let Some(entry) = self.loupe_stored_mut() {
                    entry.one_to_one_failed = true;
                    entry.use_stored = false;
                }
                self.ui.loupe.regions.release();
                ui.ctx().request_repaint();
                return Action::None;
            }
        }
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        let fill = crate::app::view::backdrop::fill(backdrop, &palette);
        ui.painter().rect_filled(rect, 0., fill);
        if let Some(m) = magnifier.as_deref_mut() {
            m.note_backdrop(ui, rect, fill);
        }
        // A right click anywhere chooses the backdrop, on the photo too, as
        // nothing else takes it there.
        let action = crate::app::view::backdrop::menu(&response, backdrop)
            .map_or(Action::None, Action::Backdrop);
        let ppp = ui.ctx().pixels_per_point();
        // The photo fits within the margin, as drawn below.
        self.ui.loupe.view = rect
            .shrink(crate::app::shell::workspace::PHOTO_MARGIN)
            .size()
            * ppp;
        let from_file = available && stored.is_none();
        let view = self.ui.loupe.view;
        let view = [view.x as u32, view.y as u32];
        if self.reads_suspended {
            // Drop any other photo's preview and full-size geometry if
            // selection changed while reads are suspended, without starting a
            // new read.
            if self
                .ui
                .loupe
                .requested
                .as_ref()
                .is_some_and(|r| r.0 != photo.id)
                || self
                    .ui
                    .loupe
                    .shown
                    .as_ref()
                    .is_some_and(|s| s.0 != photo.id)
            {
                self.ui.loupe.reset();
            }
        } else if let Some(identity) = stored.clone() {
            self.ui
                .loupe
                .request(ui.ctx(), &photo, view, Some(identity));
        } else if available {
            self.ui.loupe.request(ui.ctx(), &photo, view, None);
        } else if self.ui.loupe.requested.is_some() {
            self.ui.loupe.reset();
        }
        // Once this photo is ready at this size, prepare the next one along
        // (either an unedited raster file or a developed photo with a current
        // stored preview), not at each size a window being resized passes.
        if !self.reads_suspended
            && self.ui.loupe.shows_as_asked()
            && let Some(next) = self
                .navigate(photo.id, self.loupe_direction)
                .filter(|n| *n != photo.id)
                .and_then(|n| self.photo(n).cloned())
        {
            if self.is_available(&next.path) && !self.develops(&next) {
                self.ui.loupe.prepare_ahead(&next, view, None);
            } else if let Some(next_identity) = self
                .loupe_stored
                .as_ref()
                .and_then(|s| s.next.as_ref())
                .filter(|(nid, npath, _)| *nid == next.id && *npath == next.path)
                .map(|(_, _, ident)| ident.clone())
            {
                self.ui
                    .loupe
                    .prepare_ahead(&next, view, Some(next_identity));
            }
        }
        // Said once the photo shown is the one asked for: a failure of the
        // photo stepped away from was dropped by the request above.
        if let Some(e) = self.ui.loupe.take_failure() {
            self.messages.warn(format!("Preview unavailable: {e}"));
        }
        self.begin_preview_slot(super::PreviewSlot::Loupe);
        self.request_previews_in(super::PreviewSlot::Loupe, &photo);
        self.commit_preview_slot(super::PreviewSlot::Loupe, 0);
        self.sync_textures(ui.ctx());
        let inset = rect.shrink(crate::app::shell::workspace::PHOTO_MARGIN);
        // Until its own preview is in, the grid's stands in, enlarged. Check
        // `holds(photo.id)` for available photos too so stepping between photos
        // while `reads_suspended` skips `request()` never paints the previous
        // photo's texture under the new selection.
        let own = (available || stored.is_some()) && self.ui.loupe.holds(photo.id);
        let texture = self
            .ui
            .loupe
            .texture
            .clone()
            .filter(|_| own)
            .or_else(|| self.texture(&photo).cloned());
        let fit = texture
            .as_ref()
            .map(|t| super::stage::fitted_rect(inset, t.size_vec2(), ppp));
        // A click zooms in at the point clicked, and back; a drag or a
        // two-finger scroll pans. The second click of a double-click is not
        // another toggle, and zooming in starts on the photo, not in the
        // margin around it.
        let on_photo = response
            .interact_pointer_pos()
            .zip(fit)
            .is_some_and(|(pos, fit)| fit.contains(pos));
        let double = response.double_clicked() || response.triple_clicked();
        // An offline RAW zooms into its stored 1:1 preview.
        let zoomable = available || stored.is_some();
        let context = crate::app::ui::widgets::context_clicked(&response);
        let now = ui.ctx().input(|i| i.time);
        if response.clicked() && !double && !context && zoomable && (zoom.on || on_photo) {
            self.loupe_zoom_toggled(*zoom, now);
            if zoom.on {
                zoom.fit();
            } else {
                if let Some((pos, fit)) = response.interact_pointer_pos().zip(fit) {
                    zoom.pan = [
                        ((pos.x - fit.left()) / fit.width()).clamp(0., 1.),
                        ((pos.y - fit.top()) / fit.height()).clamp(0., 1.),
                    ];
                }
                zoom.on = true;
            }
        }
        // As in Lightroom, a double-click goes back to the grid; its first
        // click's zoom is undone.
        if double {
            if let Some(before) = self.loupe_double_click(now) {
                *zoom = before;
            }
            return Action::None;
        }
        // At Fit the full decode goes, unless the magnifier reads this photo's:
        // moving on lets the last one's go, wherever the pointer is.
        let lens_reads = magnifier.is_some() && self.ui.loupe.regions.photo == Some(photo.id);
        if !zoom.on && !lens_reads && self.ui.loupe.regions.holds() {
            let lib_ui = &mut *self.ui;
            lib_ui.loupe.regions.release();
            lib_ui.gpu.prune_zoom(&lib_ui.loupe.regions);
        }
        // Whether the texture drawn right now matches the active stored edit's
        // geometry: when `own` is drawn, the Loupe's own preview must be for
        // this exact photo, path and stored identity; otherwise the grid
        // fallback must be a current (non-renewing) edited thumbnail.
        let own_matches_stored = own
            && self.ui.loupe.shown.as_ref().is_some_and(|s| {
                s.0 == photo.id && s.1 == photo.path && s.5.as_deref() == stored.as_deref()
            });
        let stored_preview_ready = if own {
            own_matches_stored
        } else {
            texture.is_some() && self.has_edited_thumbnail(photo.id) && !self.edit_pending(photo.id)
        };
        // What Track Eyes shows, looked up before the Loupe's state is held.
        // An online developed photo shown from its stored preview places faces
        // through `Placing` (`Shows::Rendered`), waiting until a preview of
        // that exact edit is drawn so eyes are never placed on an uncropped
        // camera fallback or a stale edit's render. An offline one lacks its
        // original file.
        let eyes = match &magnifier {
            Some(m) if !m.follows() => {
                if !self.finds_people() {
                    crate::app::view::magnifier::Eyes::Off
                } else if !m.tracks_eyes() {
                    crate::app::view::magnifier::Eyes::Unread
                } else if let Some(identity) = stored.as_deref().filter(|_| available) {
                    if !stored_preview_ready {
                        let wanted = super::people::placing::Wanted {
                            photo: photo.id,
                            path: photo.path.clone(),
                            identity: identity.to_owned(),
                        };
                        let _ = self.placing_get(&wanted);
                        crate::app::view::magnifier::Eyes::Placing
                    } else if let Some(fit) = fit {
                        self.library_magnifier_eyes(
                            true,
                            photo.id,
                            fit,
                            super::people::Shows::Rendered(identity),
                        )
                    } else {
                        crate::app::view::magnifier::Eyes::Placing
                    }
                } else if !self.loupe_places_faces(photo.id) {
                    self.library_magnifier_eyes(
                        true,
                        photo.id,
                        fit.unwrap_or(rect),
                        super::people::Shows::Unplaced("Eyes need the original frame"),
                    )
                } else if let Some(fit) = fit {
                    self.library_magnifier_eyes(true, photo.id, fit, super::people::Shows::AsFound)
                } else {
                    crate::app::view::magnifier::Eyes::Placing
                }
            }
            _ => Default::default(),
        };
        // The filmstrip feeds the parked loupe: another photo there shows in
        // it, drawn once this one is, and this one shows the point the
        // pointer is on.
        let parked = magnifier.as_ref().is_some_and(|m| !m.follows());
        let strip_other = parked && self.hover_lens_parks_another(ui, photo.id);
        let strip_point = parked
            .then(|| self.hover_lens_point_on(ui, photo.id))
            .flatten();
        let people = self.finds_people();
        // Until the photo's size is known, the parked loupe takes it to be as
        // large as the catalog records, or as the last photo it showed.
        let guess = match magnifier.as_deref_mut() {
            Some(m) if !m.follows() && self.ui.loupe.full.is_none() => {
                let catalog = self.session.catalog();
                m.guess_long(photo.id, &photo.path, || {
                    let info = catalog.photo_info(photo.id).ok().flatten()?;
                    info.dimensions.map(|(w, h)| w.max(h))
                })
            }
            _ => None,
        };
        let reads_suspended = self.core.reads_suspended;
        let lib_ui = &mut *self.ui;
        let read_failed = matches!(lib_ui.loupe.state, State::Failed(_));
        let regions = &mut lib_ui.loupe.regions;
        let gpu = &mut lib_ui.gpu;
        let own_region = regions.photo == Some(photo.id);
        // Online developed photos without a 1:1 preview hand off to Develop's
        // viewport on the next frame once zoom is turned on rather than asking
        // `Regions` for a missing 1:1 preview.
        let can_zoom_here = from_file
            || (!available && stored.is_some())
            || (available && stored.is_some() && has_one_to_one);
        let full = zoomed_size(
            regions.full.filter(|_| own_region),
            lib_ui.loupe.full.filter(|_| own),
            from_file,
        )
        .or(one_to_one_size.filter(|_| {
            stored.is_some()
                && has_one_to_one
                && stored_preview_ready
                && !(own_region && regions.error.is_some())
        }))
        .filter(|_| zoom.on && can_zoom_here);
        let source = super::zoom::Source::stored_or_file(stored.as_deref(), photo.orientation);
        let lens_unreadable = regions.lens_unreadable(photo.id, &photo.path, &source);
        // The lens waits while a stored render hasn't replaced an unedited
        // fallback yet.
        let lens_waits =
            stored.is_some() && !stored_preview_ready && !read_failed && !lens_unreadable;
        let shown = match full {
            Some(full) => {
                let drag = if response.dragged() {
                    response.drag_delta()
                } else {
                    // The lens that follows the pointer shows anywhere over the
                    // view once the photo's size is known, as it is here, unless
                    // it waits or can't be read.
                    let under_lens = !lens_waits
                        && !lens_unreadable
                        && magnifier.as_ref().is_some_and(|m| m.follows());
                    scroll_pan(ui, &response, under_lens)
                };
                Some(zoomed_rect(rect, full, ppp, zoom, drag))
            }
            // Zoomed in, nothing rather than the photo at Fit until its size is
            // known.
            None if zoom.on
                && can_zoom_here
                && awaits_size(
                    lib_ui.loupe.state == State::Loading,
                    from_file,
                    own_region && regions.error.is_some(),
                ) =>
            {
                None
            }
            None => fit,
        };
        lib_ui.loupe.in_view = full.and_then(|[w, h]| {
            let view = [rect.width() * ppp, rect.height() * ppp];
            Some((photo.id, zoom.shown(view, [w as f32, h as f32])?))
        });
        if zoom.on && zoomable && !reads_suspended {
            if can_zoom_here {
                // The image pixels that fill the view at this level.
                let size = [rect.width(), rect.height()]
                    .map(|side| (side * ppp / zoom.level).ceil() as u32);
                regions.request(photo.id, &photo.path, &source, zoom.pan, size, zoom.level);
            } else {
                ui.ctx().request_repaint();
            }
        }
        if magnifier.is_none() {
            regions.release_lens();
        }
        gpu.prune_zoom(regions);
        let painter = ui.painter().with_clip_rect(rect);
        let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
        if let (Some(texture), Some(at)) = (&texture, shown) {
            painter.image(texture.id(), at, uv, Color32::WHITE);
            crate::app::shell::lights::light(ui.ctx(), at.intersect(rect));
        } else {
            // No preview yet to size the photo by: the view stays lit.
            crate::app::shell::lights::light(ui.ctx(), inset);
        }
        // The zoomed region over the enlarged Fit preview.
        if let (Some(at), true) = (shown, full.is_some() && own_region)
            && let Some((region, part)) = &mut regions.region
            && let Some(region) = gpu.zoom_texture(ui.ctx(), region)
        {
            paint_region(&painter, region, at, *part);
        }
        // Before the magnifier, which hides the pointer under its lens.
        let pannable = shown
            .is_some_and(|at| at.width() > rect.width() + 0.5 || at.height() > rect.height() + 0.5);
        if zoom.on && zoomable && pannable {
            ui.ctx().set_cursor_icon(if response.dragged() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        // The magnifier over the photo, at any zoom. One that follows the
        // pointer hides while a drag pans, when the cue beside the pointer
        // stays away too; a parked one stays.
        if magnifier.is_some() && response.dragged() {
            crate::app::view::magnifier::hide_cue(ui.ctx());
        }
        if magnifier.is_some() && !can_zoom_here && available {
            ui.ctx().request_repaint();
        }
        if let Some(magnifier) = magnifier
            .as_deref_mut()
            .filter(|m| can_zoom_here && !strip_other && !(m.follows() && response.dragged()))
        {
            let size = regions
                .full
                .filter(|_| regions.reads(photo.id, &photo.path, &source) && !lens_unreadable)
                .or(one_to_one_size.filter(|_| {
                    stored.is_some()
                        && has_one_to_one
                        && stored_preview_ready
                        && !lens_unreadable
                        && !(own_region && regions.error.is_some())
                }))
                .or(lib_ui
                    .loupe
                    .full
                    .filter(|_| own && from_file)
                    .map(|(w, h)| [w, h]));
            // The wheel over the lens sets its level, at any zoom; only a
            // sideways scroll pans under it. Until the photo shows and its size
            // is known (or while Track Eyes is still computing edited geometry,
            // or a stored render hasn't replaced an unedited fallback yet), the
            // parked loupe stays where it was and only its glass waits.
            if eyes == crate::app::view::magnifier::Eyes::Placing || lens_waits {
                magnifier.wait(ui, rect, minimap, people);
            } else {
                match shown.zip(size) {
                    Some((photo_at, size)) => {
                        magnifier.note_size(size);
                        let scale = crate::app::view::magnifier::view_scale(photo_at, size, ppp);
                        let hover = response.hover_pos();
                        let placed = match strip_point {
                            Some(at) => Some(magnifier.place_showing(
                                ui,
                                photo_at.lerp_inside(at),
                                photo_at,
                                rect,
                                scale,
                                minimap,
                                &eyes,
                            )),
                            // The lens that follows the pointer shows over the
                            // backdrop around the photo too, as over a table.
                            None => magnifier
                                .place_on_canvas(ui, hover, photo_at, rect, scale, minimap, &eyes),
                        };
                        let level = placed.as_ref().map(|p| magnifier.level_of(p, scale));
                        if let Some((placed, level)) = placed.zip(level)
                            && let Some(lens) = placed.lens_on_table(photo_at, size, level, ppp)
                        {
                            let [x, y, w, h] = lens.region(size);
                            let centre = [
                                (x as f32 + w as f32 / 2.) / size[0] as f32,
                                (y as f32 + h as f32 / 2.) / size[1] as f32,
                            ];
                            let largest = ui.ctx().input(|i| i.max_texture_side);
                            if !reads_suspended {
                                regions.request_lens(
                                    photo.id,
                                    &photo.path,
                                    &source,
                                    centre,
                                    [w, h],
                                    largest,
                                );
                            }
                            gpu.prune_zoom(regions);
                            let [fw, fh] = size.map(|v| v as f32);
                            let reads = regions.reads(photo.id, &photo.path, &source);
                            let sharp = regions.lens.as_mut().filter(|_| reads).and_then(
                                |(buf, [rx, ry, rw, rh])| {
                                    let t = gpu.lens_texture(ui.ctx(), buf)?;
                                    Some((t.id(), [*rx * fw, *ry * fh, *rw * fw, *rh * fh]))
                                },
                            );
                            let preview = texture.as_ref().map(|t| t.id());
                            crate::app::view::magnifier::paint_lens(
                                ui, &lens, sharp, preview, size,
                            );
                        }
                    }
                    // A photo that couldn't be read has nothing to wait for, unless
                    // a zoomed region still to come brings its size.
                    None if (read_failed && !regions.pending()) || lens_unreadable => {
                        magnifier.empty(ui, rect, minimap, people);
                    }
                    // The preview shown stands in, enlarged, while the photo's
                    // own pixels load.
                    None => {
                        if stored.is_some() && !reads_suspended && !lens_unreadable {
                            regions.request_lens(
                                photo.id,
                                &photo.path,
                                &source,
                                [0.5, 0.5],
                                [1, 1],
                                usize::MAX,
                            );
                        }
                        if !magnifier.follows()
                            && let Some(((at, texture), size)) =
                                shown.zip(texture.as_ref()).zip(guess.and_then(|long| {
                                    let shape = texture.as_ref()?.size_vec2();
                                    crate::app::view::magnifier::stand_in_size(long, shape)
                                }))
                        {
                            let drawn = StandInAt::whole(at, at.intersect(rect));
                            magnifier.stand_in(ui, texture.id(), drawn, size, rect, minimap, &eyes);
                        } else {
                            magnifier.wait(ui, rect, minimap, people);
                        }
                    }
                }
            }
        }
        if strip_other && let Some(magnifier) = magnifier {
            self.hover_lens_parked(ui, magnifier, Some(photo.id), rect, minimap);
        }
        let note = match (&self.ui.loupe.state, available, texture.is_some()) {
            _ if zoom.on && !available && stored.is_some() => match &self.ui.loupe.regions.error {
                Some(e) => format!("Zoom unavailable offline: {e}"),
                None if loading(&self.ui.loupe.regions) || full.is_none() => "Loading…".into(),
                None => "Offline: showing the 1:1 preview".into(),
            },
            (_, false, true) => {
                "Offline: showing the cached preview. Full detail needs the original.".into()
            }
            (_, false, false) => "Offline, and there is no cached preview".into(),
            _ if zoom.on && can_zoom_here && self.ui.loupe.regions.error.is_some() => format!(
                "Zoom unavailable: {}",
                self.ui.loupe.regions.error.clone().unwrap_or_default()
            ),
            _ if zoom.on
                && can_zoom_here
                && (loading(&self.ui.loupe.regions) || full.is_none()) =>
            {
                "Loading…".into()
            }
            // Its pixels can come in before the preview under them.
            _ if full.is_some() && own_region && self.ui.loupe.regions.region.is_some() => {
                String::new()
            }
            (State::Loading, ..) => "Loading…".into(),
            // A failure is said in the top bar.
            (State::Ready | State::Failed(_), ..) => String::new(),
        };
        if !note.is_empty() {
            ui.painter().text(
                rect.left_bottom() + Vec2::new(12., -10.),
                egui::Align2::LEFT_BOTTOM,
                note,
                egui::FontId::proportional(text::SMALL),
                crate::app::view::backdrop::text(
                    backdrop,
                    &palette,
                    crate::app::ui::design::Tone::LABEL,
                ),
            );
        }
        // The faces found, over the photo at Fit.
        if let Some(at) = shown.filter(|_| !zoom.on) {
            if let Some(identity) = stored.as_deref().filter(|_| available) {
                if stored_preview_ready && self.wants_loupe_face_boxes(ui, photo.id, rect) {
                    let wanted = super::people::placing::Wanted {
                        photo: photo.id,
                        path: photo.path.clone(),
                        identity: identity.to_owned(),
                    };
                    if let Some(super::people::placing::Placed::Ready(geometry)) =
                        self.placing_get(&wanted)
                    {
                        let map = geometry.mapping();
                        let aspect = map.frame().aspect();
                        self.face_boxes(ui, photo.id, rect, at, aspect, |p| {
                            let [u, v] = map.to_view_in_front(p)?;
                            Some(at.min + Vec2::new(u * at.width(), v * at.height()))
                        });
                    }
                }
            } else if self.loupe_places_faces(photo.id) {
                self.face_boxes(
                    ui,
                    photo.id,
                    rect,
                    at,
                    at.width() / at.height(),
                    |[u, v]| Some(at.min + Vec2::new(u * at.width(), v * at.height())),
                );
            }
        }
        self.loupe_overlay(ui.painter(), rect);
        action
    }
}

impl<C: std::ops::Deref<Target = super::LibraryCore>, U: std::ops::Deref<Target = super::LibraryUi>>
    super::LibraryHost<C, U>
{
    /// Number of Loupe preview jobs requested so far, for tests.
    #[cfg(test)]
    pub(in crate::app) fn loupe_tickets_for_tests(&self) -> u64 {
        self.ui.loupe.tickets()
    }
    /// The size of the Loupe's own preview, for a test.
    #[cfg(test)]
    pub(in crate::app) fn loupe_texture_size_for_tests(&self) -> Option<[usize; 2]> {
        self.ui.loupe.texture_size()
    }
    /// The zoom level at which the photo in the Loupe's own view fits, for
    /// stepping through the levels from it.
    pub(in crate::app) fn loupe_fit(&self) -> Option<f32> {
        let active = self.selection.active?;
        if !self.ui.loupe.holds(active) {
            return None;
        }
        let stored_shown = self.ui.loupe.shown.as_ref().is_some_and(|k| k.5.is_some());
        let (w, h) = self
            .ui
            .loupe
            .regions
            .full
            .filter(|_| self.ui.loupe.regions.photo == Some(active))
            .map(|[w, h]| (w, h))
            .or_else(|| {
                if !stored_shown {
                    return self.ui.loupe.full;
                }
                // A Standard preview is smaller than the full photo: prefer the
                // cached 1:1 preview's exact dimensions, else scale the preview
                // shape up to the catalog's recorded full long edge.
                if let Some([w, h]) = self
                    .loupe_stored
                    .as_ref()
                    .filter(|s| s.photo == active)
                    .and_then(|s| s.one_to_one_size)
                {
                    return Some((w, h));
                }
                let shape = self.ui.loupe.full?;
                let catalog_long = self
                    .session
                    .catalog()
                    .photo_info(active)
                    .ok()
                    .flatten()
                    .and_then(|info| info.dimensions)
                    .map(|(w, h)| w.max(h))
                    .filter(|&long| long > shape.0.max(shape.1));
                catalog_long
                    .and_then(|long| {
                        crate::app::view::magnifier::stand_in_size(
                            long,
                            egui::vec2(shape.0 as f32, shape.1 as f32),
                        )
                    })
                    .map(|[w, h]| (w, h))
                    .or(Some(shape))
            })?;
        let view = self.ui.loupe.view;
        Some((view.x / w as f32).min(view.y / h as f32))
    }
    /// Whether the Loupe's own view has full-resolution pixels for the active
    /// photo: its file, or a developed photo's stored 1:1 preview.
    pub(in crate::app) fn loupe_zoomable(&self) -> bool {
        let Some(photo) = self.selection.active.and_then(|id| self.photo(id)) else {
            return false;
        };
        self.is_available(&photo.path)
            || self.loupe_stored.as_ref().is_some_and(|s| {
                s.photo == photo.id && s.path == photo.path && s.identity().is_some()
            })
    }
    /// What the minimap shows for a photo in the Loupe's own view: its
    /// preview, and the part in view when zoomed and not all of it shows.
    pub(in crate::app) fn loupe_minimap(
        &self,
    ) -> Option<(crate::app::view::navigator::Photo, Option<[f32; 4]>)> {
        let photo = self.selection.active.and_then(|id| self.photo(id))?;
        // The Loupe's own preview once it is this photo's; until then the
        // grid's.
        let texture = self
            .ui
            .loupe
            .texture
            .as_ref()
            .filter(|_| self.ui.loupe.holds(photo.id))
            .or_else(|| self.texture(photo))?;
        let shown = self
            .ui
            .loupe
            .in_view
            .filter(|(id, _)| *id == photo.id)
            .map(|(_, part)| part);
        let photo =
            crate::app::view::navigator::Photo::turned(texture.id(), texture.size_vec2(), 0);
        Some((photo, shown))
    }
}

impl<C: std::ops::Deref<Target = super::LibraryCore>, U: std::ops::Deref<Target = super::LibraryUi>>
    super::LibraryHost<C, U>
{
    /// The size, in pixels, of the area the Loupe's own view fits its photo in.
    #[cfg(test)]
    pub(in crate::app) fn loupe_view(&self) -> egui::Vec2 {
        self.ui.loupe.view
    }
}
