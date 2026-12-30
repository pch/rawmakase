//! Lightroom's Reference View in Develop (Shift+R): another catalog photo shown
//! beside the one being edited, left/right or top/bottom, to match its look.
//!
//! The reference is set from the filmstrip (drag a photo onto the Reference panel, or
//! right-click › Set as Reference Photo) and stays while moving between photos.
//! It is a panel docked beside the photo's view, left of it or above it
//! ([`Editor::reference_panel`]), not one of Develop's views: the photo's view
//! still shows the edit or Before alone, and the toolbar runs under both. The
//! panel's header names the reference and holds its flip and Close
//! ([`Editor::reference_header`]); its edge sizes it
//! ([`Editor::reference_divider`]).
//! The reference stays for the session, with its pane open or closed as it was
//! when leaving Develop; Lightroom's Lock, which keeps it only when set, isn't
//! needed. It shows with its
//! own saved edit, framed by its own crop, and is never edited: panels, keys and tools
//! act on the Active photo. Unlike Before beside the edit, it keeps tools open, so
//! the edit can be matched to the reference with the masks, Crop or a dropper; a
//! press in the panel is the reference's, as the panel is a view of its own.
//! It has its own zoom, Fit or 100%, as Lightroom's has. It is
//! decoded on its own worker (half size first, for Fit, then in full for 100%) and
//! rendered in a lane of the renderer of its own, so it never holds up the edit
//! and shows while Before does.
use crate::app::Editor;
use crate::app::develop::before_after::{Axis, Compare, FitKey, Pane, Side, best_axis};
use crate::app::develop::sample_points::Shown;
use crate::app::develop::state::Tool;
use crate::app::ui::design::{Tone, text};
use crate::app::view::navigator::{Zoom, scroll_pan};
use crate::app::worker::{ReferenceJob, ReferenceOutcome, Resolution};
use crate::model::recipe::Recipe;
use crate::{
    app::{library::DraggedPhoto, ui::theme},
    camera_data::CameraImage,
    catalog::PhotoId,
    develop::Geometry,
};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use std::sync::Arc;

/// Reference View's state: the reference photo, its layout and zoom, and the
/// photo as last developed.
pub(in crate::app) struct ReferenceView {
    /// The reference's panel is open beside the photo. Changed only through
    /// [`Editor::open_reference_view`] and [`Editor::close_reference_view`],
    /// which ask for its photo and free its render.
    open: bool,
    /// The catalog photo shown as the reference.
    pub(in crate::app) photo: Option<PhotoId>,
    /// Left open in Develop for another module: its photo is developed
    /// again, in case its edit changed there, when Develop shows it next.
    away: bool,
    /// Where the reference sits, left or on top: the way that fits the
    /// viewport and the two photos, or the other way, chosen by hand until
    /// another reference is.
    pub(in crate::app) layout: crate::app::develop::before_after::Fitted,
    /// The share of the room the two photos split that the reference's
    /// panel takes, across its layout: half at first, and as its edge was last
    /// dragged. Stacked, its header comes on top of its share.
    pub(in crate::app) share: f32,
    /// The reference's own Fit or 100%, and where.
    pub(in crate::app) zoom: Zoom,
    /// The reference as developed, once it is.
    loaded: Option<Loaded>,
    /// The photo, path and edit being developed.
    pending: Option<(PhotoId, std::path::PathBuf, String)>,
    /// Prior reference state captured by [`Editor::set_reference`] so an
    /// off-UI-thread refusal restores the previous state cleanly.
    rollback: Option<SetRollback>,
    load: crate::app::task::Task,
    /// Why the reference could not be shown.
    pub(in crate::app) error: Option<String>,
    /// The room the reference is drawn in, in pixels, as its panel last laid it
    /// out: what its renders are sized for.
    pub(in crate::app) viewport: Vec2,
    /// What the panel drew this frame, for the sample points, which the
    /// viewport handles after it.
    pub(in crate::app) drawn: Option<Drawn>,
    /// The reference panel's well rectangle this frame (even while its photo is
    /// decoding or empty), so a parked magnifier keeps its room across loads.
    pub(in crate::app) area: Option<Rect>,
}
/// The reference's view in its panel this frame: its response, and where its
/// photo is drawn.
#[derive(Clone)]
pub(in crate::app) struct Drawn {
    pub(in crate::app) response: egui::Response,
    pub(in crate::app) shown: Shown,
}
impl Default for ReferenceView {
    fn default() -> Self {
        Self {
            open: false,
            photo: None,
            away: false,
            layout: Default::default(),
            share: 0.5,
            zoom: Zoom::default(),
            loaded: None,
            pending: None,
            rollback: None,
            load: Default::default(),
            error: None,
            viewport: Vec2::ZERO,
            drawn: None,
            area: None,
        }
    }
}
/// The reference photo as developed.
struct Loaded {
    photo: PhotoId,
    /// Its catalog edit's tag then: another edit, or other defaults, develop
    /// it again.
    tag: String,
    /// The file's stamp when this full-size decode was opened (`None` for a
    /// half-size decode or after [`Editor::reload_reference`]).
    stamp: Option<crate::storage::Stamp>,
    image: Arc<CameraImage>,
    recipe: Recipe,
    /// Whether `image` is a full-resolution decode (false for the interim
    /// half-size decode shown while the full decode runs).
    full: bool,
}
/// Snapshot kept while a photo chosen by [`Editor::set_reference`] has not yet
/// been verified off the UI thread, so a refusal (even after closing and
/// reopening Reference View, leaving and returning to Develop, or reloading)
/// restores the last confirmed reference state instead of leaving an unchecked
/// photo selected. Holds only lightweight view state (never the previous
/// decoded image) so peak decode memory is unchanged while the candidate loads.
struct SetRollback {
    /// The unverified photo chosen by [`Editor::set_reference`].
    candidate: PhotoId,
    open: bool,
    photo: Option<PhotoId>,
    error: Option<String>,
    zoom: Zoom,
    layout: crate::app::develop::before_after::Fitted,
}
/// What the Reference panel renders: the photo and its edit.
pub(in crate::app) struct ReferenceSide {
    pub(in crate::app) image: Arc<CameraImage>,
    pub(in crate::app) recipe: Recipe,
    /// Whether `image` is at full native resolution (not an interim half-size decode).
    pub(in crate::app) full: bool,
}

impl ReferenceView {
    /// Stops loading the reference photo. What is being developed and the
    /// load's ticket go together: a ticket left live with nothing pending
    /// would keep [`Self::loading`] true for good.
    pub(in crate::app) fn cancel_load(&mut self) {
        self.pending = None;
        self.load.invalidate();
    }
    /// Frees the developed reference, a full-size decode, and stops
    /// developing it, while it isn't shown. The photo stays the reference, and
    /// is developed again when it shows.
    fn release(&mut self) {
        self.loaded = None;
        self.cancel_load();
    }
    /// No reference: the side shows how to set one.
    fn clear(&mut self) {
        self.photo = None;
        self.release();
        self.rollback = None;
        self.error = None;
        self.zoom = Zoom::default();
    }
    /// Whether the reference is still being developed.
    pub(in crate::app) fn loading(&self) -> bool {
        self.load.is_running()
    }
    #[cfg(test)]
    pub(in crate::app) fn start_load_for_tests(&mut self) {
        let _ = self.load.start();
    }
}

impl Editor {
    /// Reference View is shown: its panel is open beside the photo, in Develop.
    pub(in crate::app) fn reference_view(&self) -> bool {
        self.reference.open && self.core.module == crate::app::Module::Develop
    }
    /// Shift+R: opens Reference View in its last layout, or closes it.
    pub(in crate::app) fn toggle_reference_view(&mut self) {
        if self.reference.open {
            self.close_reference_view();
        } else {
            self.open_reference_view();
        }
    }
    /// Opens the reference's panel beside the photo's view, which shows what it
    /// did.
    pub(in crate::app) fn open_reference_view(&mut self) {
        if self.reference.open {
            return;
        }
        // If the user explicitly reopens Reference View while an earlier
        // `set_reference` candidate is still unverified, keep the panel open if
        // that candidate is later refused.
        if let Some(rb) = &mut self.reference.rollback {
            rb.open = true;
        }
        self.reference.open = true;
        self.load_reference();
    }
    /// Closes the reference's panel; the photo's view shows as it did.
    pub(in crate::app) fn close_reference_view(&mut self) {
        if !self.reference.open {
            return;
        }
        // Keep a pending rollback's `open` state aligned with the user's
        // explicit close so a later refused [`Self::set_reference`] does not
        // reopen the panel (symmetric with [`Self::open_reference_view`]).
        if let Some(rb) = &mut self.reference.rollback {
            rb.open = false;
        }
        self.reference.open = false;
        self.reference.area = None;
        self.reference.release();
        self.preview.reference.clear();
        self.core
            .renderer
            .clear_pane(crate::app::worker::Pane::Reference);
        self.clear_reference_magnifier(false);
    }
    /// The reference the other way from how it is laid out: the other way
    /// from the one that fits best, or back to it.
    pub(in crate::app) fn flip_reference_layout(&mut self) {
        let flipped = self.reference.layout.chosen.is_none();
        self.reference.layout.choose(flipped);
        self.open_reference_view();
    }
    /// The reference's size as framed, and as decoded: its stand-in's until it
    /// is developed, and a landscape photo's with nothing to go by.
    pub(in crate::app) fn reference_size(&self) -> (Vec2, [u32; 2]) {
        if let Some(side) = self.reference_side() {
            let recipe = side.recipe.as_rendered();
            let geom_image = self.reference_effective_image(&side.image, &recipe);
            let g = Geometry::new(&geom_image, &recipe, 0);
            return (
                Vec2::new(g.width as f32, g.height as f32),
                [side.image.width, side.image.height],
            );
        }
        let stand_in = self.reference.photo.and_then(|id| {
            self.library_host_ref()?
                .thumbnail(id)
                .map(|t| t.size_vec2())
        });
        match stand_in {
            Some(size) => (size, [0, 0]),
            None => (Vec2::new(3., 2.), [0, 0]),
        }
    }
    /// Makes catalog photo `id` the reference and shows Reference View, as dropping
    /// it on the Reference panel or Set as Reference Photo does. Refusal checks
    /// run off the UI thread on the reference worker; if `id` is refused, the
    /// prior reference state is restored.
    pub(in crate::app) fn set_reference(&mut self, id: PhotoId) {
        let exists = self
            .core
            .library
            .as_ref()
            .is_some_and(|l| l.photo(id).is_some());
        if !exists {
            return;
        }
        let replacing = self.reference.photo != Some(id);
        // Preserve an earlier rollback target when switching again before the
        // previous candidate was confirmed, so chained refusals restore the
        // last confirmed reference rather than an unverified candidate.
        let prior = self
            .reference
            .rollback
            .take()
            .unwrap_or_else(|| SetRollback {
                candidate: id,
                open: self.reference.open,
                photo: self.reference.photo,
                error: self.reference.error.clone(),
                zoom: self.reference.zoom,
                layout: self.reference.layout,
            });
        if replacing {
            self.reference.clear();
            self.reference.photo = Some(id);
            self.preview.reference.clear();
            self.core
                .renderer
                .clear_pane(crate::app::worker::Pane::Reference);
            self.clear_reference_magnifier(true);
        }
        self.reference.rollback = Some(SetRollback {
            candidate: id,
            ..prior
        });
        self.reference.open = true;
        self.load_reference();
    }
    /// Develops the reference photo when it is not, or its edit or file changed
    /// since; the photo being edited needs nothing, as it is already open. All
    /// file I/O (availability, raster refusal probing, identity verification
    /// and stamp checking) runs off the UI thread on the reference worker.
    pub(in crate::app) fn load_reference(&mut self) {
        let Some(id) = self.reference.photo else {
            return;
        };
        if self.core.document.catalog_photo == Some(id) {
            let unverified = self
                .reference
                .rollback
                .as_ref()
                .is_some_and(|rb| rb.candidate == id);
            let live_original = !self.core.document.opened_from_copy()
                && (self.core.document.full().is_some()
                    || (!self.core.document.loading() && self.core.document.failed.is_none()));
            if !unverified || live_original {
                // Shown live from its original: open, so whatever kept it from
                // loading is past, and a load still running for it can only
                // bring back a stale error.
                self.reference.error = None;
                self.reference.rollback = None;
                self.reference.cancel_load();
                return;
            }
            // Unverified candidate whose original is not live in Develop (still
            // loading, failed, or opened from an offline editable preview):
            // fall through so the reference worker checks the original.
        }
        let Some(source) = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.develop_source(id, self.core.session.demosaic))
        else {
            // No longer in the catalog, e.g. a virtual copy removed.
            return self.clear_reference();
        };
        // Checked above even while hidden, so a reference removed from the
        // catalog still goes; developed only while Develop shows it.
        if !self.reference_view() {
            return;
        }
        // Defer the catalog-backed read while the reference photo's own
        // background autosave is in flight so Reference View does not decode
        // and render a stale pre-save edit; `drain_settled_autosaves` restarts
        // the load once the save finishes.
        if matches!(self.core.unsaved_autosave_for(id), Some((_, None))) {
            self.deferred_reference = true;
            return;
        }
        self.deferred_reference = false;
        if self
            .reference
            .pending
            .as_ref()
            .is_some_and(|(p, _, tag)| *p == id && *tag == source.tag)
        {
            return;
        }
        let unchanged_stamp = self
            .reference
            .loaded
            .as_ref()
            .filter(|l| l.photo == id && l.tag == source.tag && l.full)
            .map(|l| l.stamp);
        let path = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.photo(id))
            .map(|p| p.path.clone())
            .unwrap_or_default();
        let wanted = (id, path, source.tag.clone());
        let (ticket, cancel) = self.reference.load.start();
        self.reference.pending = Some(wanted);
        self.core.reference_loader.submit(ReferenceJob::new(
            ticket,
            source,
            unchanged_stamp,
            cancel,
            self.core.session.demosaic,
        ));
    }
    /// Develops the reference photo again even when its edit and file are as they
    /// were: what they resolve to changed, e.g. camera profiles were imported. It keeps
    /// showing until the new one arrives.
    pub(in crate::app) fn reload_reference(&mut self) {
        if let Some(loaded) = &mut self.reference.loaded {
            loaded.tag.clear();
            loaded.stamp = None;
        }
        self.reference.cancel_load();
        self.load_reference();
    }
    /// The reference photo developed, unchanged, refused, or failed.
    pub(in crate::app) fn reference_ready(&mut self, ticket: u64, outcome: ReferenceOutcome) {
        if ticket != self.reference.load.id() {
            return;
        }
        let Some((photo, pending_path, tag)) = self.reference.pending.clone() else {
            return;
        };
        match outcome {
            ReferenceOutcome::Image(developed) => {
                // Only the full decode counts as developed: after a half-size one
                // alone (the full one failed), it is developed again when asked.
                let full = developed.resolution == Resolution::Full;
                if full {
                    self.reference.load.finish(ticket);
                    self.reference.pending = None;
                }
                self.reference.rollback = None;
                self.reference.error = None;
                if let Some(library) = &mut self.core.library
                    && let Some(entry) = library.photo(photo).cloned()
                    && entry.path == pending_path
                {
                    if !library.is_available(&entry.path) {
                        library.found(&entry.path);
                    }
                    library.record_refusal(&entry, true, None);
                }
                self.reference.loaded = Some(Loaded {
                    photo,
                    tag: if full { tag } else { String::new() },
                    stamp: if full { developed.stamp } else { None },
                    image: developed.image,
                    recipe: developed.recipe,
                    full,
                });
                self.schedule_sides();
            }
            ReferenceOutcome::Unchanged => {
                self.reference.load.finish(ticket);
                self.reference.pending = None;
                self.reference.rollback = None;
                self.reference.error = None;
                if let Some(library) = &mut self.core.library
                    && let Some(entry) = library.photo(photo).cloned()
                    && entry.path == pending_path
                {
                    if !library.is_available(&entry.path) {
                        library.found(&entry.path);
                    }
                    library.record_refusal(&entry, true, None);
                }
            }
            ReferenceOutcome::Refused(refusal) => {
                self.reference.load.finish(ticket);
                self.reference.pending = None;
                if let Some(library) = &mut self.core.library
                    && let Some(entry) = library.photo(photo).cloned()
                    && entry.path == pending_path
                    && matches!(refusal, crate::app::library::Refusal::Unsupported { .. })
                {
                    library.record_refusal(&entry, true, Some(refusal.clone()));
                }
                let rollback = self
                    .reference
                    .rollback
                    .take()
                    .filter(|rb| rb.candidate == photo);
                if let Some(rb) = rollback {
                    self.restore_reference_rollback(rb, photo, &refusal);
                    self.core.messages.warn(format!(
                        "Can't be the reference photo: {}",
                        refusal.detail()
                    ));
                } else {
                    self.reference.error = Some(refusal.detail());
                }
            }
            ReferenceOutcome::Failed(error) => {
                self.reference.load.finish(ticket);
                self.reference.pending = None;
                self.reference.rollback = None;
                self.core.messages.fail(format!("Reference photo: {error}"));
                self.reference.error = Some(error);
                self.schedule_sides();
            }
        }
    }
    /// Restores the prior reference state captured by [`Self::set_reference`]
    /// when the newly chosen reference is refused off the UI thread.
    fn restore_reference_rollback(
        &mut self,
        rb: SetRollback,
        refused_photo: PhotoId,
        refusal: &crate::app::library::Refusal,
    ) {
        let still_in_catalog = rb.photo.is_none_or(|prev| {
            self.core
                .library
                .as_ref()
                .is_some_and(|l| l.photo(prev).is_some())
        });
        if !still_in_catalog {
            self.clear_reference();
            if !rb.open {
                self.close_reference_view();
            }
            return;
        }
        let same_photo = rb.photo == Some(refused_photo);
        self.reference.photo = rb.photo;
        if !same_photo {
            self.reference.loaded = None;
        }
        self.reference.error = if same_photo && rb.open {
            Some(refusal.detail())
        } else {
            rb.error
        };
        self.reference.zoom = rb.zoom;
        self.reference.layout = rb.layout;
        if !rb.open {
            self.close_reference_view();
            return;
        }
        self.reference.open = true;
        if !same_photo
            && self.reference.photo.is_some()
            && self.core.document.catalog_photo != self.reference.photo
        {
            self.load_reference();
        } else {
            self.schedule_sides();
        }
    }
    /// What the Reference panel shows: the reference as developed, or the photo being
    /// edited, live, when it is the reference.
    pub(in crate::app) fn reference_side(&self) -> Option<ReferenceSide> {
        let id = self.reference.photo?;
        // The photo being edited, live, once it is decoded; until then, as it was
        // last developed as the reference.
        if self.core.document.catalog_photo == Some(id)
            && let Some(image) = self.core.document.full()
        {
            return Some(ReferenceSide {
                image: image.clone(),
                recipe: self.core.document.edit.recipe().clone(),
                full: !image.fast || self.core.document.opened_from_copy(),
            });
        }
        let loaded = self.reference.loaded.as_ref().filter(|l| l.photo == id)?;
        Some(ReferenceSide {
            image: loaded.image.clone(),
            recipe: loaded.recipe.clone(),
            full: loaded.full,
        })
    }
    /// Shows `image` with `recipe` as the reference `photo`, in Reference View, as
    /// if it had been developed: for tests and shots of what draws beside it.
    #[cfg(test)]
    pub(in crate::app) fn show_reference(
        &mut self,
        photo: PhotoId,
        image: Arc<CameraImage>,
        recipe: Recipe,
    ) {
        self.reference.photo = Some(photo);
        self.reference.loaded = Some(Loaded {
            photo,
            tag: String::new(),
            stamp: None,
            image,
            recipe,
            full: true,
        });
        self.reference.open = true;
    }
    /// Whether the reference photo is still waiting for its full-resolution
    /// decode (either on the reference loader or, when showing the active photo
    /// live, while the active loader refines a half-size decode).
    pub(in crate::app) fn reference_loading(&self) -> bool {
        self.reference.loading()
            || (self.reference.photo.is_some()
                && self.core.document.catalog_photo == self.reference.photo
                && self.preview.refining_full)
    }
    /// No reference photo any more; Reference View, if shown, waits for another.
    pub(in crate::app) fn clear_reference(&mut self) {
        self.reference.clear();
        self.preview.reference.clear();
        self.core
            .renderer
            .clear_pane(crate::app::worker::Pane::Reference);
        self.clear_reference_magnifier(false);
    }
    /// Drops any reference state naming a photo in `removed` (either the
    /// current reference or a pending [`Self::set_reference`] rollback target),
    /// whose catalog id a newly added photo or virtual copy may reuse.
    pub(in crate::app) fn forget_reference_photos(&mut self, removed: &[PhotoId]) {
        if self.reference.photo.is_some_and(|id| removed.contains(&id)) {
            self.clear_reference();
        } else if let Some(rb) = &mut self.reference.rollback
            && rb.photo.is_some_and(|id| removed.contains(&id))
        {
            rb.photo = None;
            rb.error = None;
            rb.zoom = Zoom::default();
        }
    }
    /// Out of Develop, on each frame another module is shown: the RGB readout
    /// stops, and a slider's Alt view ends with the photo rendered again, as the
    /// Library's Loupe draws through the same viewport. The reference stays, and its
    /// pane open or closed as it was: it isn't shown outside Develop
    /// ([`Self::reference_view`]), and its render is freed until Develop shows it
    /// again.
    pub(in crate::app) fn left_develop(&mut self) {
        self.view.readout = Default::default();
        self.view.develop_magnifier.scale = None;
        if self.view.alt_view.take().is_some() {
            self.schedule();
        }
        if self.preview.deferred_library_thumbnail
            && self.core.document.edit.current_gesture().is_none()
            && !self.preview.task.is_running()
        {
            self.handoff_deferred_library_thumbnail();
        }
        // The photo stays open, but the other modules show it as the Library
        // does: once saved, it is left as when another photo opens.
        if !self.core.document.edit.save_state().needs_save()
            && self.core.stand_ins.check_away()
            && let Some(photo) = self.core.document.catalog_photo
        {
            self.left_photo(photo, true);
        }
        if !self.reference.open {
            return;
        }
        self.reference.away = true;
        self.reference.area = None;
        if self.reference.loaded.is_some() || self.reference.loading() {
            self.reference.release();
        }
        if self.preview.reference.holds_anything() {
            self.preview.reference.clear();
        }
        self.core
            .renderer
            .clear_pane(crate::app::worker::Pane::Reference);
        self.clear_reference_magnifier(false);
    }
}

/// The height of the Reference panel's header: the photo's margin above a
/// row of toolbar buttons. Beside the photo's view, the view leaves the same
/// height empty over the edit, so the two photos line up.
const HEADER: f32 = crate::app::shell::workspace::PHOTO_MARGIN + PANE_ROW;
/// The header's row: a toolbar button's height.
const PANE_ROW: f32 = crate::app::ui::design::size::TOOL;

/// What of `room` the two photos split along `axis`: how far in from its
/// edge that starts, and how long it is. Side by side, the whole width, as
/// each side leaves the header's height; stacked, the height under the
/// reference's header.
fn split(axis: Axis, room: Rect) -> (f32, f32) {
    match axis {
        Axis::LeftRight => (0., room.width()),
        Axis::TopBottom => (HEADER, (room.height() - HEADER).max(0.)),
    }
}
/// The reference's share for its panel's edge dragged to `at` in `room`,
/// laid out along `axis`; none while there is no room to split.
pub(super) fn share_at(axis: Axis, room: Rect, at: Pos2) -> Option<f32> {
    let (header, length) = split(axis, room);
    let offset = match axis {
        Axis::LeftRight => at.x - room.left(),
        Axis::TopBottom => at.y - room.top(),
    } - header;
    (length > 0.)
        .then(|| crate::app::develop::view_controls::pane_share(axis, offset / length, length))
}

impl Editor {
    /// Reference View's panel, docked inside the photo's room beside its
    /// view: left of it or above it, whichever fits the room the two share
    /// (`ui`'s, after the toolbar takes its row and before the viewport takes
    /// the rest) and the two photos, unless flipped by hand. Drawn after the
    /// toolbar, so the toolbar runs under both photos. Nothing while
    /// Reference View is closed.
    pub(in crate::app) fn reference_panel(&mut self, ui: &mut egui::Ui) {
        self.reference.drawn = None;
        if !self.reference_view() {
            return;
        }
        let room = ui.available_rect_before_wrap();
        self.fit_reference_layout(room);
        let axis = self.reference.layout.axis();
        let size = self.reference_panel_size(axis, room);
        let fill = theme::palette(ui.ctx()).photo_backdrop();
        let panel = match axis {
            Axis::LeftRight => egui::Panel::left("develop-reference-left"),
            Axis::TopBottom => egui::Panel::top("develop-reference-top"),
        };
        let panel = panel
            .resizable(false)
            .exact_size(size)
            .frame(egui::Frame::new().fill(fill))
            .show(ui, |ui| self.reference_panel_ui(ui))
            .response
            .rect;
        if axis == Axis::LeftRight {
            // The edit's side leaves the header's height empty, so the two
            // photos share their top edge.
            let backdrop =
                crate::app::view::backdrop::fill(self.view.backdrop, &theme::palette(ui.ctx()));
            egui::Panel::top("develop-reference-beside-header")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(HEADER)
                .frame(egui::Frame::new().fill(backdrop))
                .show(ui, |_| {});
        }
        self.reference_divider(ui.ctx(), room, panel);
    }
    /// Fits the reference's layout to `room`, the panel's and the photo's
    /// view's together, and the two photos (see
    /// [`Fitted`](crate::app::develop::before_after::Fitted)). It is fitted
    /// once for each reference and room, with the photo open then, and not
    /// again for each photo opened after it: matching a series of landscape
    /// and portrait photos to one reference leaves the reference in place.
    /// While either photo is decoded, a layout fitted for the reference and the
    /// room stays as it was; fitted against a stand-in (first, for another
    /// reference or for a resized window), it is fitted again once both are
    /// decoded, keeping a flip chosen meanwhile.
    fn fit_reference_layout(&mut self, room: Rect) {
        let (edit, edit_pixels) = self.edit_size();
        let decoded = edit_pixels != [0, 0];
        let (reference, reference_pixels) = self.reference_size();
        let reference_waiting = self.reference.photo.is_some() && reference_pixels == [0, 0];
        let key = FitKey {
            keeps: self.reference.photo,
            beside: None,
            // Whether the edit was decoded, not its size.
            sizes: [reference_pixels, [u32::from(decoded); 2]],
            viewport: [room.width() as u32, room.height() as u32],
        };
        if (!decoded || reference_waiting) && self.reference.layout.fitted_for_view(&key) {
            return;
        }
        // Replacing a Reference with an uncached photo that has no thumbnail yet:
        // keep the previous layout for this viewport while it decodes rather than
        // flipping against the 3:2 fallback, while recording the replacement as
        // the layout owner so a flip made during loading is kept and any flip
        // from the previous photo is cleared.
        if reference_waiting
            && self.reference.loading()
            && self.reference.layout.fitted_for_viewport(key.viewport)
            && self.reference.photo.is_none_or(|id| {
                self.library_host_ref()
                    .is_none_or(|l| l.thumbnail(id).is_none())
            })
        {
            let previous = self.reference.layout.axis();
            self.reference.layout.fit(key, || previous);
            return;
        }
        let share = self.reference.share;
        // Both photos sit under the header's height: beside each other each
        // loses it, and stacked it comes out before the two are split.
        let photos = room.size() - Vec2::new(0., HEADER);
        self.reference
            .layout
            .fit(key, || best_axis(photos, reference, edit, share));
    }
    /// The panel's size along `axis` in `room`: its share of the room the two
    /// photos split. Stacked, that is the room less the panel's header, which
    /// the panel adds to its share, so at an even share the two photos' views
    /// are the same size.
    fn reference_panel_size(&self, axis: Axis, room: Rect) -> f32 {
        let (header, length) = split(axis, room);
        let share =
            crate::app::develop::view_controls::pane_share(axis, self.reference.share, length);
        (header + length * share).round()
    }
    /// The panel's contents: a header along its top, with the reference's
    /// name, flip and Close at its right end ([`Editor::reference_header`]),
    /// and under it the reference photo at its own zoom on the photo's
    /// backdrop, a stand-in while it is developed, or how to set one.
    fn reference_panel_ui(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let whole = ui.max_rect();
        let backdrop = crate::app::view::backdrop::fill(self.view.backdrop, &palette);
        ui.painter().rect_filled(whole, 0., backdrop);
        self.view.magnifier.note_backdrop(ui, whole, backdrop);
        let margin = crate::app::shell::workspace::PHOTO_MARGIN;
        let header = Rect::from_min_max(
            Pos2::new(whole.left() + margin, whole.top() + margin),
            Pos2::new(whole.right() - margin, whole.top() + HEADER),
        );
        self.reference_header(ui, header);
        let well = Rect::from_min_max(Pos2::new(whole.left(), header.bottom()), whole.max);
        let response = ui.allocate_rect(well, egui::Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Reference photo")
        });
        let inner = well.shrink(crate::app::shell::workspace::PHOTO_MARGIN);
        let pane = Pane {
            area: inner,
            clip: inner,
        };
        self.reference.viewport = inner.size() * ui.ctx().pixels_per_point();
        let rect = self.reference_rect(ui, pane);
        match (rect, self.reference.photo) {
            (Some((rect, g)), _) => self.paint_side(Side::Reference, ui, pane, rect, &g),
            (None, Some(id)) => self.reference_stand_in(ui, pane, id),
            (None, None) => {
                let text = "Drag a photo from the filmstrip here,\nor right-click one and choose\nSet as Reference Photo";
                ui.painter().with_clip_rect(well).text(
                    well.center(),
                    egui::Align2::CENTER_CENTER,
                    text,
                    egui::FontId::proportional(text::BODY),
                    crate::app::view::backdrop::text(self.view.backdrop, &palette, Tone::SECONDARY),
                );
            }
        }
        if let Some(error) = &self.reference.error {
            ui.painter().with_clip_rect(well).text(
                well.center_bottom() - Vec2::new(0., 24.),
                egui::Align2::CENTER_CENTER,
                error,
                egui::FontId::proportional(text::LABEL),
                crate::app::view::backdrop::text(self.view.backdrop, &palette, Tone::LABEL),
            );
        }
        if std::mem::take(&mut self.reference.away) {
            // Its edit may have changed while Develop was away.
            self.load_reference();
        }
        let photo = rect.map(|(rect, _)| rect);
        if let Some(photo) = photo {
            crate::app::shell::lights::light(ui.ctx(), photo.intersect(inner));
        }
        self.reference_pointer(ui, &response, pane, photo);
        self.reference.area = Some(inner);
        self.reference.drawn = photo.map(|photo| Drawn {
            response,
            shown: Shown { photo, clip: inner },
        });
    }
    /// Where the reference photo is drawn in `pane` at its own zoom, and its
    /// geometry, once it is developed.
    fn reference_rect(&self, ui: &egui::Ui, pane: Pane) -> Option<(Rect, Geometry)> {
        let side = self.reference_side()?;
        let recipe = side.recipe.as_rendered();
        let geom_image = self.reference_effective_image(&side.image, &recipe);
        let g = Geometry::new(&geom_image, &recipe, 0);
        let size = [g.width as f32, g.height as f32];
        let ppp = ui.ctx().pixels_per_point();
        Some((
            crate::app::view::navigator::rect_from_plain(self.reference.zoom.photo_rect(
                crate::app::view::navigator::rect_to_plain(pane.area),
                size,
                ppp,
            )),
            g,
        ))
    }
    /// The reference's Library preview, fitted, while it is developed.
    fn reference_stand_in(&self, ui: &egui::Ui, pane: Pane, id: PhotoId) {
        let host = self.library_host_ref();
        let texture = host.as_ref().and_then(|l| l.thumbnail(id));
        if let Some(texture) = texture {
            let size = texture.size_vec2();
            let k = (pane.area.width() / size.x).min(pane.area.height() / size.y);
            let rect = Rect::from_center_size(pane.area.center(), size * k);
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
            ui.painter()
                .with_clip_rect(pane.clip)
                .image(texture.id(), rect, uv, Color32::WHITE);
        }
        if self.reference.loading() {
            let at = Rect::from_center_size(pane.clip.center(), Vec2::splat(18.));
            crate::app::ui::widgets::paint_spinner(ui, at, None);
        }
    }
    /// Clicks, drags and drops on the reference's view (`response`): a click
    /// zooms the reference between Fit and 100%, a drag or a two-finger scroll
    /// pans it, and a photo dragged from the filmstrip becomes the reference.
    /// While a click places the sample points, the press is theirs instead
    /// ([`Editor::sample_points_ui`]).
    fn reference_pointer(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        pane: Pane,
        photo: Option<Rect>,
    ) {
        if response.dnd_hover_payload::<DraggedPhoto>().is_some() {
            ui.painter().rect_stroke(
                response.rect.shrink(1.),
                0.,
                egui::Stroke::new(2., theme::palette(ui.ctx()).accent()),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(dropped) = response.dnd_release_payload::<DraggedPhoto>() {
            self.set_reference(dropped.0);
            return;
        }
        let (Some(rect), Some(side)) = (photo, self.reference_side()) else {
            return;
        };
        let recipe = side.recipe.as_rendered();
        let geom_image = self.reference_effective_image(&side.image, &recipe);
        let g = Geometry::new(&geom_image, &recipe, 0);
        let zoomed_in = self.reference.zoom.on
            && (rect.width() > pane.area.width() + 0.5 || rect.height() > pane.area.height() + 0.5);
        // Where the magnifier's lens shows here (`Editor::magnifier_ui`): not
        // over a half-size decode (`Editor::reference_pane_info`), nor while the
        // edit's zoom eases. The viewport ends that ease only after this, when
        // its time is up or the camera's thumbnail is shown in the edit's place.
        let at_rest = self.view.compare == Compare::CameraThumbnail
            || self.view.zoom_eased(ui.input(|i| i.time)) >= 1.;
        let under_lens = side.full
            && self.view.magnifier.on
            && self.view.magnifier.follows()
            && at_rest
            && self.view.is(Tool::None)
            && response.hover_pos().is_some_and(|p| pane.clip.contains(p));
        let scrolled = scroll_pan(ui, response, under_lens);
        if zoomed_in && scrolled != Vec2::ZERO {
            self.reference.zoom.pan_by(
                scrolled.into(),
                rect.size().into(),
                pane.area.size().into(),
            );
            self.schedule_sides();
        }
        // The sample points take the press instead (`Editor::sample_points_ui`).
        if self.places_sample_points() && !ui.input(|i| i.key_down(egui::Key::Space)) {
            return;
        }
        let zoom = &mut self.reference.zoom;
        if response.hovered() {
            ui.ctx()
                .set_cursor_icon(match (zoomed_in, response.dragged()) {
                    (true, true) => egui::CursorIcon::Grabbing,
                    (true, false) => egui::CursorIcon::Grab,
                    (false, _) if zoom.on => egui::CursorIcon::ZoomOut,
                    (false, _) => egui::CursorIcon::ZoomIn,
                });
        }
        if zoom.on && response.dragged() {
            let delta = ui.input(|i| i.pointer.delta());
            zoom.pan_by(delta.into(), rect.size().into(), pane.area.size().into());
            self.schedule_sides();
        } else if response.clicked()
            && !response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && rect.contains(pos)
        {
            let size = [g.width as f32, g.height as f32];
            let ppp = ui.ctx().pixels_per_point();
            zoom.toggle_at(
                [pos.x, pos.y],
                crate::app::view::navigator::rect_to_plain(rect),
                crate::app::view::navigator::rect_to_plain(pane.area),
                size,
                ppp,
            );
            self.schedule_sides();
        }
    }
    /// The sample points on the reference alone, where the viewport draws no
    /// edit to place them on: while it loads, or shows the camera's JPEG.
    pub(in crate::app) fn reference_sample_points(&mut self, ui: &egui::Ui) {
        let reference = self.reference.drawn.clone();
        self.sample_points_ui(ui, None, reference.as_ref().map(|d| (&d.response, d.shown)));
    }
}

#[cfg(test)]
impl Editor {
    /// The reference's panel, then the photo's view in the room it leaves, as
    /// Develop lays them out in `ui`.
    pub(in crate::app) fn reference_and_viewport_ui(&mut self, ui: &mut egui::Ui) {
        self.reference_panel(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                self.viewport_ui(ui);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::worker::Event;
    use eframe::egui;
    use std::path::Path;

    /// A catalog of two copies of the synthetic chart, the second edited, opened
    /// in an editor with the first photo open.
    struct Fixture {
        _dir: tempfile::TempDir,
        editor: Editor,
        open: PhotoId,
        other: PhotoId,
    }
    fn fixture() -> anyhow::Result<Fixture> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
        for name in ["a.dng", "b.dng"] {
            std::fs::copy(&chart, photos.join(name))?;
        }
        let catalog = dir.path().join("test.rawmakase");
        let mut c = crate::catalog::Catalog::create(&catalog)?;
        c.add_folder(&photos)?;
        drop(c);
        let ctx = egui::Context::default();
        let mut library = crate::app::library::Library::load(&catalog, ctx.clone())?;
        let id = |name: &str| {
            library
                .session
                .photos()
                .iter()
                .find(|p| p.filename == name)
                .unwrap()
                .id
        };
        let (open, other) = (id("a.dng"), id("b.dng"));
        let edit = Recipe {
            exposure: 1.5,
            ..Default::default()
        };
        library.session.save_edit(
            other,
            &photos.join("b.dng"),
            &crate::storage::Identity::read(&photos.join("b.dng"))?,
            &edit,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.set_library(library);
        editor.core.document.catalog_photo = Some(open);
        editor.core.document.opened_at(photos.join("a.dng"));
        editor.view.viewport = eframe::egui::Vec2::new(200., 150.);
        Ok(Fixture {
            _dir: dir,
            editor,
            open,
            other,
        })
    }
    /// Takes the editor's events until the reference is developed in full.
    fn wait_for_reference(editor: &mut Editor) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while editor.reference.loading() {
            assert!(
                std::time::Instant::now() < deadline,
                "reference not developed"
            );
            match editor
                .core
                .rx
                .recv_timeout(std::time::Duration::from_secs(60))
            {
                Ok(Event::Reference { ticket, outcome }) => editor.reference_ready(ticket, outcome),
                Ok(_) => {}
                Err(e) => panic!("{e}"),
            }
        }
    }

    #[test]
    fn the_reference_shows_its_own_edit_and_edits_reach_the_active_photo_only() -> anyhow::Result<()>
    {
        // The fixture keeps its folder for as long as it lives.
        let mut fixture = fixture()?;
        let (open, other) = (fixture.open, fixture.other);
        let editor = &mut fixture.editor;
        editor.view.set_tool(crate::app::develop::state::Tool::Mask);
        editor.set_reference(other);
        // Setting a reference shows Reference View, which keeps the open tool.
        assert!(editor.reference_view());
        assert_eq!(editor.view.tool(), crate::app::develop::state::Tool::Mask);
        assert!(editor.reference.loading());
        wait_for_reference(editor);
        // Developed in full, for 100%.
        let side = editor.reference_side().unwrap();
        assert_eq!(side.recipe.exposure, 1.5);
        // Editing changes the Active photo, never the reference.
        editor.core.document.edit.setup_mut().exposure = -0.5;
        assert_eq!(editor.reference_side().unwrap().recipe.exposure, 1.5);
        // The reference renders in its own lane, from its own photo.
        editor.schedule_sides();
        assert!(editor.preview.reference.task.is_running());
        // Opening the reference photo itself keeps it, shown live as it is edited.
        let image = editor.reference_side().unwrap().image;
        editor.core.document.reset(Some(other));
        editor.core.document.set_image(image);
        editor.load_reference();
        assert!(!editor.reference.loading());
        editor.core.document.edit.setup_mut().exposure = 0.25;
        assert_eq!(editor.reference_side().unwrap().recipe.exposure, 0.25);
        editor.core.document.reset(Some(open));
        assert_eq!(editor.reference_side().unwrap().recipe.exposure, 1.5);
        // An edit saved to it since develops it again.
        let library = editor.core.library.as_mut().unwrap();
        let path = library.photo(other).unwrap().path.clone();
        let edit = Recipe {
            exposure: -1.,
            ..Default::default()
        };
        library.session.save_edit(
            other,
            &path,
            &crate::storage::Identity::read(&path)?,
            &edit,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
        editor.load_reference();
        wait_for_reference(editor);
        assert_eq!(editor.reference_side().unwrap().recipe.exposure, -1.);
        Ok(())
    }

    /// Developing the reference again (camera profiles imported) while its
    /// load runs, once the reference is the open photo, stops that load: the
    /// side shows it live, not a spinner that never ends.
    #[test]
    fn reloading_a_reference_now_open_ends_its_load() -> anyhow::Result<()> {
        let mut fixture = fixture()?;
        let other = fixture.other;
        let editor = &mut fixture.editor;
        editor.set_reference(other);
        assert!(editor.reference.loading());
        editor.core.document.reset(Some(other));
        editor.reload_reference();
        assert!(!editor.reference.loading(), "still loading");
        Ok(())
    }

    #[test]
    fn moving_between_photos_keeps_the_reference_on_screen() -> anyhow::Result<()> {
        let mut fixture = fixture()?;
        let (open, other) = (fixture.open, fixture.other);
        let editor = &mut fixture.editor;
        editor.set_reference(other);
        wait_for_reference(editor);
        let shown =
            crate::app::develop::state::Picture::presented(egui::TextureId::Managed(1), [1, 1]);
        editor.preview.reference.texture = Some(shown);
        // Left/Right moves the Active photo; the reference stays where it was.
        editor.reference.error = Some("was offline".into());
        // A load still running for it is dropped once it opens.
        editor.reload_reference();
        let stale = editor.reference.load.id();
        editor.develop_catalog_photo(other);
        assert!(!editor.reference.loading());
        editor.reference_ready(stale, ReferenceOutcome::Failed("stale".into()));
        assert_eq!(editor.core.document.catalog_photo, Some(other));
        assert!(editor.preview.reference.texture.is_some());
        // Open now, it can't be offline; until it decodes, it shows as developed.
        assert_eq!(editor.reference.error, None);
        assert_eq!(editor.reference_side().unwrap().recipe.exposure, 1.5);
        assert!(editor.reference_view());
        // Before beside the edit belongs to the photo, and goes with it.
        editor.set_compare(Compare::SideBySide(Axis::LeftRight));
        let shown =
            crate::app::develop::state::Picture::presented(egui::TextureId::Managed(1), [1, 1]);
        editor.preview.before.texture = Some(shown);
        editor.develop_catalog_photo(open);
        assert!(editor.preview.before.texture.is_none());
        Ok(())
    }

    #[test]
    fn the_reference_follows_its_edit_the_defaults_and_its_copy() -> anyhow::Result<()> {
        let mut fixture = fixture()?;
        let (open, other) = (fixture.open, fixture.other);
        let editor = &mut fixture.editor;
        // An unedited reference follows the raw defaults, as Develop does.
        editor.core.document.reset(Some(other));
        editor.set_reference(open);
        wait_for_reference(editor);
        editor.set_raw_defaults(crate::raw_defaults::RawDefaults {
            master: crate::raw_defaults::DefaultChoice::Rawmakase,
            ..Default::default()
        })?;
        assert!(editor.reference.loading());
        wait_for_reference(editor);
        // A saved edit is checked as Develop checks it: once the file is replaced,
        // the edit is protected and the reference shows the defaults.
        editor.core.document.reset(Some(open));
        editor.set_reference(other);
        wait_for_reference(editor);
        assert_eq!(editor.reference_side().unwrap().recipe.exposure, 1.5);
        let path = editor
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(other)
            .unwrap()
            .path
            .clone();
        // Gone for a while, it says why and keeps its picture; back, it says nothing.
        let before_away = editor.reference_side().unwrap().image;
        let away = path.with_extension("away");
        std::fs::rename(&path, &away)?;
        editor.load_reference();
        assert!(
            editor.reference.loading(),
            "load_reference checks availability off the UI thread"
        );
        wait_for_reference(editor);
        assert!(editor.reference.error.is_some());
        assert!(editor.reference_side().is_some());
        std::fs::rename(&away, &path)?;
        editor.load_reference();
        wait_for_reference(editor);
        assert_eq!(editor.reference.error, None);
        assert!(!editor.reference.loading());
        assert!(
            Arc::ptr_eq(&before_away, &editor.reference_side().unwrap().image),
            "unchanged file back online reuses its loaded image without re-decoding"
        );
        // What its edit resolves to changed (profiles imported): developed again.
        editor.reload_reference();
        assert!(editor.reference.loading());
        wait_for_reference(editor);
        let replacement =
            Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("tests/corpus/charts/synthetic-a.dng");
        std::fs::copy(replacement, &path)?;
        editor.load_reference();
        wait_for_reference(editor);
        assert_eq!(editor.reference_side().unwrap().recipe.exposure, 0.);
        // A virtual copy as the reference goes when the copy is removed.
        let copy = editor
            .core
            .library
            .as_mut()
            .unwrap()
            .create_virtual_copy(other)?
            .value;
        editor.set_reference(copy);
        wait_for_reference(editor);
        editor.remove_virtual_copy(copy);
        assert_eq!(editor.reference.photo, None);
        assert!(editor.reference_side().is_none());
        Ok(())
    }

    #[test]
    fn a_reference_whose_full_decode_failed_is_developed_again() -> anyhow::Result<()> {
        let mut fixture = fixture()?;
        let other = fixture.other;
        let editor = &mut fixture.editor;
        editor.set_reference(other);
        wait_for_reference(editor);
        let image = editor.reference_side().unwrap().image;
        editor.reload_reference();
        let ticket = editor.reference.load.id();
        let half = crate::app::worker::ReferenceImage {
            image,
            recipe: Recipe::default(),
            resolution: Resolution::Half,
            stamp: None,
        };
        editor.reference_ready(ticket, ReferenceOutcome::Image(Box::new(half)));
        editor.reference_ready(
            ticket,
            ReferenceOutcome::Failed("full decode failed".into()),
        );
        assert!(!editor.reference.loading());
        editor.load_reference();
        assert!(editor.reference.loading());
        wait_for_reference(editor);
        Ok(())
    }

    /// The reference's decoded photo is held only while it is shown: closing
    /// its panel or leaving Develop frees it, nothing develops it while it is
    /// hidden, and Develop develops it again when it shows it next.
    #[test]
    fn the_reference_is_freed_while_it_is_not_shown() -> anyhow::Result<()> {
        let mut fixture = fixture()?;
        let other = fixture.other;
        let editor = &mut fixture.editor;
        let frame = |editor: &mut Editor| {
            let ctx = editor.context.clone();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| editor.reference_panel(ui));
            output.textures_delta.clear();
        };
        editor.set_reference(other);
        wait_for_reference(editor);
        assert!(editor.reference_side().is_some());

        editor.close_reference_view();
        assert!(editor.reference_side().is_none(), "closed, it is freed");
        assert!(!editor.reference.loading());
        editor.load_reference();
        assert!(!editor.reference.loading(), "not developed while closed");
        assert_eq!(editor.reference.photo, Some(other), "but it stays");
        editor.open_reference_view();
        assert!(editor.reference.loading(), "opened, developed again");
        wait_for_reference(editor);

        editor.core.module = crate::app::Module::Library;
        editor.left_develop();
        assert!(editor.reference_side().is_none(), "out of Develop, freed");
        assert!(!editor.reference.loading());
        editor.load_reference();
        assert!(!editor.reference.loading(), "not developed out of Develop");
        editor.core.module = crate::app::Module::Develop;
        frame(editor);
        assert!(
            editor.reference.loading(),
            "back in Develop, developed again"
        );
        wait_for_reference(editor);
        assert!(editor.reference_side().is_some());
        Ok(())
    }

    /// The reference stays for the session, with its pane open as it was:
    /// it isn't shown outside Develop, and is there again on return. Closed,
    /// Shift+R opens it again with the same photo, in its last layout.
    #[test]
    fn the_reference_stays_through_leaving_develop() -> anyhow::Result<()> {
        // The fixture keeps its folder for as long as it lives.
        let mut fixture = fixture()?;
        let other = fixture.other;
        let editor = &mut fixture.editor;
        editor.set_reference(other);
        editor.core.module = crate::app::Module::Library;
        editor.left_develop();
        editor.left_develop();
        assert!(!editor.reference_view(), "not shown outside Develop");
        assert!(
            editor.preview.reference.texture.is_none(),
            "its render freed"
        );
        assert_eq!(editor.reference.photo, Some(other));
        editor.core.module = crate::app::Module::Develop;
        assert!(editor.reference_view(), "open again on return");
        assert_eq!(editor.reference.photo, Some(other));
        editor.close_reference_view();
        editor.toggle_reference_view();
        assert!(editor.reference_view());
        assert_eq!(editor.reference.photo, Some(other));
        // A layout flipped by hand is kept for Shift+R.
        editor.flip_reference_layout();
        let flipped = editor.reference.layout.axis();
        editor.toggle_reference_view();
        assert!(!editor.reference_view());
        assert_eq!(editor.view.compare, Compare::Off);
        editor.toggle_reference_view();
        assert!(editor.reference_view());
        assert_eq!(editor.reference.layout.axis(), flipped);
        Ok(())
    }

    #[test]
    fn a_photo_develop_cannot_open_is_not_a_reference() -> anyhow::Result<()> {
        // The fixture keeps its folder for as long as it lives.
        let mut fixture = fixture()?;
        let other = fixture.other;
        let editor = &mut fixture.editor;
        let path = editor
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(other)
            .unwrap()
            .path
            .clone();
        std::fs::remove_file(path)?;
        editor.set_reference(other);
        assert!(
            editor.reference.loading(),
            "set_reference checks file availability off the UI thread"
        );
        wait_for_reference(editor);
        assert_eq!(editor.reference.photo, None);
        assert!(!editor.reference_view());
        assert_eq!(editor.view.compare, Compare::Off);
        assert!(editor.core.messages.line().contains("reference"));
        Ok(())
    }

    #[test]
    fn setting_a_cmyk_jpeg_reference_probes_off_the_ui_thread_and_rolls_back() -> anyhow::Result<()>
    {
        use image::ImageEncoder;
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
        std::fs::copy(&chart, photos.join("a.dng"))?;
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(photos.join("cmyk.jpg"))?);
        encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
        encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
        let catalog = dir.path().join("test.rawmakase");
        let mut c = crate::catalog::Catalog::create(&catalog)?;
        c.add_folder(&photos)?;
        drop(c);
        let ctx = egui::Context::default();
        let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
        let id = |name: &str| {
            library
                .session
                .photos()
                .iter()
                .find(|p| p.filename == name)
                .unwrap()
                .id
        };
        let (open, cmyk) = (id("a.dng"), id("cmyk.jpg"));
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.set_library(library);
        editor.core.document.catalog_photo = Some(open);
        editor.core.document.opened_at(photos.join("a.dng"));
        editor.view.viewport = eframe::egui::Vec2::new(200., 150.);

        editor.set_reference(cmyk);
        assert!(
            editor.reference.loading(),
            "set_reference must not synchronously probe raster headers on the UI thread"
        );
        wait_for_reference(&mut editor);
        assert_eq!(editor.reference.photo, None);
        assert!(!editor.reference_view());
        assert!(editor.core.messages.line().contains("reference"));
        assert!(editor.core.messages.line().contains("CMYK"));
        let photo = editor
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(cmyk)
            .unwrap()
            .clone();
        assert!(
            matches!(
                editor
                    .core
                    .library
                    .as_mut()
                    .unwrap()
                    .cached_develop_refusal(&photo),
                Some(crate::app::library::Refusal::Unsupported { reason, .. })
                    if reason == "CMYK"
            ),
            "refusal discovered on the reference worker populates the refusal cache"
        );
        Ok(())
    }

    #[test]
    fn refused_set_reference_restores_previous_reference_and_supports_chained_rollback()
    -> anyhow::Result<()> {
        use image::ImageEncoder;
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
        for name in ["a.dng", "b.dng"] {
            std::fs::copy(&chart, photos.join(name))?;
        }
        for name in ["cmyk1.jpg", "cmyk2.jpg"] {
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(photos.join(name))?);
            encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
            encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
        }
        let catalog = dir.path().join("test.rawmakase");
        let mut c = crate::catalog::Catalog::create(&catalog)?;
        c.add_folder(&photos)?;
        drop(c);
        let ctx = egui::Context::default();
        let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
        let id = |name: &str| {
            library
                .session
                .photos()
                .iter()
                .find(|p| p.filename == name)
                .unwrap()
                .id
        };
        let (open, good, cmyk1, cmyk2) =
            (id("a.dng"), id("b.dng"), id("cmyk1.jpg"), id("cmyk2.jpg"));
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.set_library(library);
        editor.core.document.catalog_photo = Some(open);
        editor.core.document.opened_at(photos.join("a.dng"));
        editor.view.viewport = eframe::egui::Vec2::new(200., 150.);

        editor.set_reference(good);
        wait_for_reference(&mut editor);
        assert!(editor.reference_side().is_some());

        // Switching to a refused photo restores `good` and reloads it cleanly.
        editor.set_reference(cmyk1);
        assert!(editor.reference.loading());
        wait_for_reference(&mut editor);
        assert!(editor.reference_view());
        assert_eq!(editor.reference.photo, Some(good));
        assert!(editor.reference_side().is_some());
        assert!(editor.core.messages.line().contains("CMYK"));

        // Chained switch (cmyk1 -> cmyk2) before cmyk1 finishes still rolls back to `good`.
        editor.set_reference(cmyk1);
        editor.set_reference(cmyk2);
        wait_for_reference(&mut editor);
        assert!(editor.reference_view());
        assert_eq!(editor.reference.photo, Some(good));
        assert!(editor.reference_side().is_some());

        // Closing Reference View mid-check cancels the in-flight check (so a
        // stale refusal is ignored) while keeping the rollback armed: when the
        // panel reopens, the unchecked candidate is checked and rolled back to
        // `good` with a warning rather than showing as a broken reference.
        editor.set_reference(cmyk1);
        let stale_ticket = editor.reference.load.id();
        editor.close_reference_view();
        assert!(!editor.reference_view());
        assert!(!editor.reference.loading());
        editor.reference_ready(
            stale_ticket,
            ReferenceOutcome::Refused(crate::app::library::Refusal::Offline),
        );
        assert!(!editor.reference_view());
        editor.open_reference_view();
        wait_for_reference(&mut editor);
        assert!(editor.reference_view());
        assert_eq!(
            editor.reference.photo,
            Some(good),
            "reopening after closing mid-check must still roll back a refused candidate"
        );
        assert!(editor.reference_side().is_some());
        assert_eq!(editor.reference.error, None);
        assert!(editor.core.messages.line().contains("CMYK"));

        // Leaving Develop mid-check and returning to Develop also keeps the
        // rollback armed so the refused candidate rolls back to `good`.
        editor.set_reference(cmyk1);
        editor.core.module = crate::app::Module::Library;
        editor.left_develop();
        assert!(!editor.reference.loading());
        editor.core.module = crate::app::Module::Develop;
        editor.load_reference();
        wait_for_reference(&mut editor);
        assert!(editor.reference_view());
        assert_eq!(
            editor.reference.photo,
            Some(good),
            "returning to Develop after leaving mid-check must roll back a refused candidate"
        );
        assert!(editor.reference_side().is_some());
        assert_eq!(editor.reference.error, None);
        assert!(editor.core.messages.line().contains("CMYK"));

        // Closing Reference View mid-check, then calling `set_reference` on
        // another refused photo while closed, restores `good` and leaves
        // Reference View closed (matching the state just before the second call).
        editor.set_reference(cmyk1);
        editor.close_reference_view();
        assert!(!editor.reference_view());
        editor.set_reference(cmyk2);
        wait_for_reference(&mut editor);
        assert!(
            !editor.reference_view(),
            "refused set_reference from a closed panel must leave Reference View closed"
        );
        assert_eq!(editor.reference.photo, Some(good));
        assert!(editor.core.messages.line().contains("CMYK"));

        // Removing a virtual copy that is held as a pending rollback target
        // clears the rollback's photo so a new virtual copy reusing that id is
        // never restored as the reference.
        let copy = editor
            .core
            .library
            .as_mut()
            .unwrap()
            .create_virtual_copy(good)?
            .value;
        editor.set_reference(copy);
        wait_for_reference(&mut editor);
        assert_eq!(editor.reference.photo, Some(copy));
        editor.set_reference(cmyk1);
        editor.close_reference_view();
        editor.remove_virtual_copy(copy);
        assert_eq!(
            editor.reference.rollback.as_ref().and_then(|rb| rb.photo),
            None,
            "removing a rollback target must forget its id immediately"
        );
        editor.open_reference_view();
        wait_for_reference(&mut editor);
        assert_eq!(editor.reference.photo, None);

        // Clicking an unverified candidate in Develop while its reference check
        // is still running must not drop the rollback or commit the candidate.
        editor.set_reference(good);
        wait_for_reference(&mut editor);
        editor.set_reference(cmyk1);
        editor.develop_catalog_photo(cmyk1);
        assert!(
            editor.reference.loading(),
            "reference check stays active until the candidate is verified"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while (editor.reference.loading() || editor.core.document.loading())
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
            editor.events(&ctx);
        }
        assert_eq!(editor.reference.photo, Some(good));
        assert!(editor.reference_side().is_some());
        assert_eq!(editor.core.document.catalog_photo, Some(open));

        // Reverse order: starting a Develop load for `cmyk1` FIRST and then
        // calling `set_reference(cmyk1)` while Develop is loading must still
        // submit a reference check and roll back to `good`.
        editor.develop_catalog_photo(cmyk1);
        editor.set_reference(cmyk1);
        assert!(
            editor.reference.loading(),
            "set_reference on an actively loading candidate must submit a reference check"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while (editor.reference.loading() || editor.core.document.loading())
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
            editor.events(&ctx);
        }
        assert_eq!(editor.reference.photo, Some(good));
        assert!(editor.reference_side().is_some());

        // Calling `set_reference` on an active document whose load failed must
        // still verify the original and roll back to `good`.
        editor.core.document.reset(Some(cmyk1));
        editor.core.document.failed = Some("failed".into());
        editor.set_reference(cmyk1);
        assert!(editor.reference.loading());
        wait_for_reference(&mut editor);
        assert_eq!(editor.reference.photo, Some(good));
        assert!(editor.reference_side().is_some());

        // Calling `set_reference` on an active offline photo displayed from an
        // editable preview must verify its original and roll back to `good`.
        let copy_preview = editor.reference_side().unwrap().image;
        std::fs::remove_file(photos.join("cmyk2.jpg"))?;
        editor.core.document.reset(Some(cmyk2));
        editor.core.document.from = crate::app::worker::OpenedFrom::EditablePreview(
            crate::app::worker::EditablePreviewSource {
                file: photos.join("preview.dng"),
                original: crate::storage::Identity {
                    size: 1,
                    modified_ns: 1,
                    prefix_hash: "0".into(),
                },
            },
        );
        editor.core.document.set_image(copy_preview);
        editor.set_reference(cmyk2);
        assert!(editor.reference.loading());
        wait_for_reference(&mut editor);
        assert_eq!(editor.reference.photo, Some(good));
        assert!(editor.reference_side().is_some());

        // Replacing a loaded RGB JPEG reference temporarily with a CMYK JPEG
        // caches Unsupported; restoring the original RGB file (matching stamp ->
        // Unchanged) must clear both the panel error and the cached refusal.
        let rgb_path = photos.join("rgb.jpg");
        image::RgbImage::from_pixel(8, 8, image::Rgb([40, 80, 120])).save(&rgb_path)?;
        let saved_rgb = dir.path().join("saved_rgb.jpg");
        std::fs::rename(&rgb_path, &saved_rgb)?;
        std::fs::rename(&saved_rgb, &rgb_path)?;
        let cmyk_temp = dir.path().join("cmyk_temp.jpg");
        {
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&cmyk_temp)?);
            encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
            encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
        }
        let rgb_id = {
            let mut c = crate::catalog::Catalog::open(&catalog)?;
            c.add_folder(&photos)?;
            drop(c);
            let reloaded = crate::app::library::Library::load(&catalog, ctx.clone())?;
            let id = reloaded
                .session
                .photos()
                .iter()
                .find(|p| p.filename == "rgb.jpg")
                .unwrap()
                .id;
            editor.set_library(reloaded);
            id
        };
        editor.set_reference(rgb_id);
        wait_for_reference(&mut editor);
        let rgb_img = editor.reference_side().unwrap().image;
        // Swap RGB out for CMYK while keeping the original RGB file's stamp intact.
        std::fs::rename(&rgb_path, &saved_rgb)?;
        std::fs::rename(&cmyk_temp, &rgb_path)?;
        editor.load_reference();
        wait_for_reference(&mut editor);
        assert!(editor.reference.error.is_some());
        let rgb_entry = editor
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(rgb_id)
            .unwrap()
            .clone();
        assert!(
            editor
                .core
                .library
                .as_mut()
                .unwrap()
                .cached_develop_refusal(&rgb_entry)
                .is_some()
        );
        // Restore original RGB file -> Unchanged must clear both error and cached refusal.
        std::fs::remove_file(&rgb_path)?;
        std::fs::rename(&saved_rgb, &rgb_path)?;
        editor.load_reference();
        wait_for_reference(&mut editor);
        assert_eq!(editor.reference.error, None);
        assert!(Arc::ptr_eq(
            &rgb_img,
            &editor.reference_side().unwrap().image
        ));
        assert_eq!(
            editor
                .core
                .library
                .as_mut()
                .unwrap()
                .cached_develop_refusal(&rgb_entry),
            None,
            "Unchanged outcome must clear a stale cached refusal"
        );
        Ok(())
    }

    #[test]
    fn develop_source_reads_catalog_without_touching_photo_files() -> anyhow::Result<()> {
        let mut fixture = fixture()?;
        let other = fixture.other;
        let editor = &mut fixture.editor;
        let path = editor
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(other)
            .unwrap()
            .path
            .clone();
        // `other` has a saved edit in the fixture. Removing its file must not
        // prevent `develop_source` from returning the catalog inputs without I/O.
        std::fs::remove_file(&path)?;
        let source = editor
            .core
            .library
            .as_ref()
            .unwrap()
            .develop_source(other, editor.core.session.demosaic)
            .expect("photo is still in catalog");
        assert!(!source.tag.is_empty());
        Ok(())
    }

    #[test]
    fn the_reference_has_its_own_zoom() -> anyhow::Result<()> {
        // The fixture keeps its folder for as long as it lives.
        let mut fixture = fixture()?;
        let other = fixture.other;
        let editor = &mut fixture.editor;
        editor.set_reference(other);
        wait_for_reference(editor);
        editor
            .preview
            .before
            .task
            .finish(editor.preview.reference.task.id());
        let fit = editor.preview.reference.task.id();
        // The Active photo zoomed in, the reference still fitted.
        editor.view.zoom.on = true;
        editor.schedule_sides();
        assert_eq!(editor.preview.reference.task.id(), fit);
        // The reference at 100%: a 100% region of it, the Active photo unchanged.
        editor.view.zoom.on = false;
        editor.reference.zoom.on = true;
        editor.schedule_sides();
        assert!(editor.preview.reference.task.id() > fit);
        assert!(editor.preview.reference.zoomed());
        assert!(!editor.view.zoom.on);
        Ok(())
    }

    /// An editor in Develop with a flat 600 × 400 photo and a warmer reference
    /// beside it, and a radial mask on the edit.
    fn tool_shot_setup(e: &mut Editor, ctx: &egui::Context) {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
        e.core.module = crate::app::Module::Develop;
        e.onboarding.visible = false;
        let image = |rgb: [f32; 3]| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 600,
                height: 400,
                pixels: vec![rgb; 240_000].into(),
                metadata: crate::camera_data::Metadata {
                    width: 600,
                    height: 400,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let texture = |name: &str, color: Color32| {
            ctx.load_texture(
                name,
                egui::ColorImage::filled([300, 200], color),
                egui::TextureOptions::LINEAR,
            )
            .into()
        };
        e.core.document.opened_at("/photos/Harbour.ARW".into());
        e.core.document.set_image(image([0.25; 3]));
        e.preview.texture = Some(texture("photo", Color32::from_rgb(75, 92, 110)));
        e.core.document.edit.setup_mut().masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Radial {
                center: [0.5, 0.5],
                radii: [0.3, 0.25],
                angle: 0.,
                feather: 0.5,
            })],
            ..Default::default()
        });
        e.show_reference(PhotoId(9), image([0.3, 0.25, 0.2]), Recipe::default());
        e.preview.reference.texture = Some(texture("reference", Color32::from_rgb(140, 105, 80)));
    }
    /// Turns both of [`tool_shot_setup`]'s photos upright, as portraits
    /// whose height fills their views.
    fn portraits(e: &mut Editor, ctx: &egui::Context) {
        let upright = |rgb: [f32; 3]| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 400,
                height: 600,
                pixels: vec![rgb; 240_000].into(),
                metadata: crate::camera_data::Metadata {
                    width: 400,
                    height: 600,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let texture = |name: &str, color: Color32| {
            ctx.load_texture(
                name,
                egui::ColorImage::filled([200, 300], color),
                egui::TextureOptions::LINEAR,
            )
            .into()
        };
        e.core.document.set_image(upright([0.25; 3]));
        e.preview.texture = Some(texture("photo", Color32::from_rgb(75, 92, 110)));
        let id = e.reference.photo.expect("a reference");
        e.show_reference(id, upright([0.3, 0.25, 0.2]), Recipe::default());
        e.preview.reference.texture = Some(texture("reference", Color32::from_rgb(140, 105, 80)));
    }
    /// A catalog of one photo named `file` for `e`, kept for the test's
    /// run, and the photo's id.
    fn catalog_with(e: &mut Editor, ctx: &egui::Context, file: &str) -> PhotoId {
        let dir = Box::leak(Box::new(tempfile::tempdir().expect("a folder")));
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos).expect("photos");
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
        std::fs::copy(&chart, photos.join(file)).expect("the chart");
        let catalog = dir.path().join("test.rawmakase");
        let mut c = crate::catalog::Catalog::create(&catalog).expect("a catalog");
        c.add_folder(&photos).expect("its folder");
        drop(c);
        let library =
            crate::app::library::Library::load(&catalog, ctx.clone()).expect("the library");
        let id = library.session.photos()[0].id;
        e.set_library(library);
        id
    }
    /// As [`crate::app::ui::shots::shot`], drawing into the window's `Ui`, as the
    /// viewport and the whole window draw: `setup`, then six frames of `draw`.
    fn ui_shot(
        name: &str,
        size: Vec2,
        setup: impl FnOnce(&mut Editor, &egui::Context),
        draw: fn(&mut Editor, &mut egui::Ui),
    ) {
        let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        let mut setup = Some(setup);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(size)
            .with_pixels_per_point(2.)
            .wgpu()
            .build_ui_state(
                move |ui, editor: &mut Option<Editor>| {
                    let e = editor.get_or_insert_with(|| {
                        crate::app::install_fonts(ui.ctx(), &fastframe_text::detect());
                        crate::app::ui::icons::install(ui.ctx());
                        let mut e = Editor::with_context(ui.ctx(), None, Default::default(), None);
                        if let Some(setup) = setup.take() {
                            setup(&mut e, ui.ctx());
                        }
                        e
                    });
                    draw(e, ui);
                },
                None,
            );
        harness.run_steps(6);
        let image = harness.render().expect("wgpu could not draw the shot");
        std::fs::create_dir_all(&dir).expect("the shots folder");
        image
            .save(dir.join(format!("{name}.png")))
            .expect("the shot");
    }
    /// The reference's panel, the toolbar and the photo's view, with the
    /// margin the app leaves around the photo, as Develop draws them.
    fn viewport_shot(e: &mut Editor, ui: &mut egui::Ui) {
        e.toolbar(ui);
        e.reference_panel(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                let area = e.backdrop_stage(ui, ui.max_rect());
                ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                    e.viewport_ui(ui);
                });
            });
    }

    /// The viewport `size` drawn for one frame given `events`, `time`
    /// seconds in, and what it tells screen readers.
    fn viewport_frame(
        ctx: &egui::Context,
        e: &mut Editor,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        viewport_frame_sized(ctx, e, Vec2::new(900., 500.), time, events)
    }
    fn viewport_frame_sized(
        ctx: &egui::Context,
        e: &mut Editor,
        size: Vec2,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                e.reference_and_viewport_ui(ui);
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    }
    fn find(tree: &egui::accesskit::TreeUpdate, name: &str) -> Option<egui::accesskit::Node> {
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == egui::accesskit::Role::Button && n.label() == Some(name))
            .cloned()
    }

    /// With the reference's panel open, Before beside the edit shows in the
    /// photo's view, beside the panel: the reference and Before each render
    /// in their own lane, and neither clears the other.
    #[test]
    fn before_beside_the_edit_shows_with_the_reference() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.toggle_side_by_side(Axis::LeftRight);
        for time in [0.1, 0.2] {
            viewport_frame(&ctx, &mut e, time, vec![]);
        }
        assert!(e.reference_view());
        assert!(matches!(e.view.compare, Compare::SideBySide(_)));
        assert!(e.side_submitted(Side::Before).is_some(), "Before asked for");
        assert!(
            e.side_submitted(Side::Reference).is_some(),
            "the reference too"
        );
        assert!(e.preview.reference.texture.is_some(), "the reference kept");
        let panel = e.reference.drawn.as_ref().expect("the panel").response.rect;
        let edit = e.view.shown_rect.expect("the edit drawn");
        assert!(!panel.intersects(edit), "{panel:?} beside {edit:?}");
    }

    /// With the camera's JPEG in the photo's view, the reference's panel
    /// still renders: when it opens, and again when it is sized anew.
    #[test]
    fn the_reference_renders_beside_the_cameras_jpeg() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let shown = e.reference_side().expect("a reference");
        e.close_reference_view();
        e.set_compare(Compare::CameraThumbnail);
        // Opened again on the reference already developed.
        e.show_reference(PhotoId(9), shown.image, shown.recipe);
        viewport_frame(&ctx, &mut e, 0.1, vec![]);
        assert!(e.preview.reference.task.is_running(), "rendered on opening");
        let opened = e.preview.reference.task.id();
        e.preview.reference.task.finish(opened);
        e.reference.share = 0.75;
        viewport_frame(&ctx, &mut e, 0.2, vec![]);
        assert!(
            e.preview.reference.task.id() > opened,
            "rendered again for its new size"
        );
        assert_eq!(
            e.preview.busy_since,
            Some(0.2),
            "the bar follows it beside the camera's JPEG too"
        );
    }

    /// The panel, sized small in a large window, keeps the room its header
    /// needs when the window shrinks side by side.
    #[test]
    fn a_small_panel_keeps_its_least_size_in_a_smaller_window() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.reference.share = 0.2;
        viewport_frame_sized(&ctx, &mut e, Vec2::new(560., 360.), 0.1, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight);
        // The photo's well, under the header; the panel runs from the
        // window's edge to its far edge, less the divider's line.
        let well = e.reference.drawn.as_ref().expect("the panel").response.rect;
        assert!(well.right() >= 239., "{well:?}");
    }

    /// Reference View's way out is in its own panel's header: Close goes
    /// back to the edit alone, and the click is the button's, not a click that
    /// zooms the reference.
    #[test]
    fn reference_views_controls_sit_on_its_side() {
        use crate::app::testing::{centre, press_and_release};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.clear_reference();
        viewport_frame(&ctx, &mut e, 0.05, vec![]);
        let tree = viewport_frame(&ctx, &mut e, 0.1, vec![]);
        assert!(find(&tree, "Close Reference View").is_some());

        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        viewport_frame(&ctx, &mut e, 0.15, vec![]);
        let tree = viewport_frame(&ctx, &mut e, 0.2, vec![]);
        assert!(
            find(&tree, "Lock").is_none(),
            "the reference stays without one"
        );
        let close = find(&tree, "Close Reference View").expect("Close");
        let bounds = close.bounds().expect("placed");
        // The reference is on the left, the half up to x = 450: Close ends
        // in line with the right edge of its photo's view, in the header
        // above the photo.
        let margin = f64::from(crate::app::shell::workspace::PHOTO_MARGIN);
        let photo = e.reference.drawn.as_ref().expect("drawn").shown.clip;
        assert!(
            (bounds.x1 - f64::from(photo.right())).abs() < 0.5 && bounds.x1 < 450.,
            "at the right of the reference's panel: {bounds:?} {photo:?}"
        );
        assert!(
            (bounds.y0 - margin).abs() < 0.5 && bounds.y1 < f64::from(photo.top()),
            "in the header, above the photo: {bounds:?} {photo:?}"
        );
        let [down, up] = press_and_release(centre(&close));
        viewport_frame(&ctx, &mut e, 0.3, down);
        viewport_frame(&ctx, &mut e, 0.4, up);
        assert!(!e.reference_view(), "Close closed the reference's panel");
        assert_eq!(e.view.compare, Compare::Off);
        assert!(!e.reference.zoom.on, "the click didn't zoom the reference");
    }

    /// The toolbar runs under both photos, and the reference's panel sits
    /// inside the room above it. The edit's view leaves the header's height
    /// empty over it, so the two photos share a top and bottom.
    #[test]
    fn the_toolbar_runs_under_both_photos() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let mut toolbar = Rect::NOTHING;
        for time in [0.1, 0.2] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900., 500.))),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    e.toolbar(ui);
                    toolbar = Rect::from_min_max(
                        Pos2::new(0., ui.available_rect_before_wrap().bottom()),
                        Pos2::new(900., 500.),
                    );
                    e.reference_and_viewport_ui(ui);
                },
            );
            output.textures_delta.clear();
        }
        let clip = e.reference.drawn.as_ref().expect("drawn").shown.clip;
        let margin = crate::app::shell::workspace::PHOTO_MARGIN;
        assert!(toolbar.height() > 0., "{toolbar:?}");
        assert!(
            (clip.bottom() - (toolbar.top() - margin)).abs() < 0.5,
            "the reference stops above the toolbar: {clip:?} {toolbar:?}"
        );
        assert!(
            (e.reference.viewport.y + 2. * margin - e.view.viewport.y).abs() < 0.5,
            "as tall as the edit's view: {:?} {:?}",
            e.reference.viewport,
            e.view.viewport
        );
    }

    /// The reference's panel is docked beside the photo's view, not laid over
    /// it: zoomed in, the edit's view is only the room the panel leaves, and
    /// the panel's photo view, which the reference renders for, is its own.
    #[test]
    fn the_reference_panel_is_docked_beside_the_photos_view() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.view.zoom.set(3.);
        viewport_frame(&ctx, &mut e, 0.05, vec![]);
        let tree = viewport_frame(&ctx, &mut e, 0.1, vec![]);
        let panel = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some("Reference photo"))
            .and_then(|n| n.bounds())
            .expect("the reference's own view");
        assert!(panel.x1 <= 450., "in the left half: {panel:?}");
        let clip = e.reference.drawn.as_ref().expect("drawn").shown.clip;
        assert!(clip.right() <= 450., "{clip:?}");
        // The edit's view is the room the panel leaves, and the reference
        // renders for its own.
        assert_eq!(e.view.viewport.x, 450., "the edit's view is the other half");
        assert!(e.reference.viewport.x < 450., "{:?}", e.reference.viewport);
    }

    /// Zoomed in on the reference, a two-finger scroll over it pans it as a
    /// drag does, and leaves the photo edited where it is, with a tool open
    /// too. It stops at the reference's edge, and does nothing at Fit. Under
    /// the lens that follows the pointer, only a sideways scroll pans it: the
    /// rest steps the lens's level.
    #[test]
    fn a_two_finger_scroll_pans_the_zoomed_in_reference() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let mut time = 0.;
        let mut scroll = |e: &mut Editor, delta: Vec2| {
            let mut frame = |e: &mut Editor, events| {
                time += 1. / 60.;
                viewport_frame(&ctx, e, time, events);
            };
            frame(e, vec![]);
            let at = e.reference.drawn.as_ref().expect("drawn").shown.clip;
            frame(e, vec![egui::Event::PointerMoved(at.center())]);
            frame(
                e,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta,
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            for _ in 0..120 {
                frame(e, vec![]);
            }
        };
        scroll(&mut e, Vec2::new(-60., -40.));
        assert_eq!(e.reference.zoom.pan, [0.5, 0.5]);
        // At 200% the 600 x 400 reference is 1200 x 800 points across.
        e.reference.zoom.set(2.);
        e.view.zoom.set(2.);
        scroll(&mut e, Vec2::new(-60., -40.));
        let [x, y] = e.reference.zoom.pan;
        assert!((x - 0.55).abs() < 1e-3, "{x}");
        assert!((y - 0.55).abs() < 1e-3, "{y}");
        assert_eq!(e.view.zoom.pan, [0.5, 0.5]);
        // The wheel sizes a brush over the photo edited alone.
        e.view.set_tool(crate::app::develop::state::Tool::Remove);
        let brush = e.view.retouch.brush.size;
        scroll(&mut e, Vec2::new(60., 40.));
        let [x, y] = e.reference.zoom.pan;
        assert!((x - 0.5).abs() < 1e-3, "{x}");
        assert!((y - 0.5).abs() < 1e-3, "{y}");
        assert_eq!(e.view.retouch.brush.size, brush);
        // Past the edge it stops there, so it moves back at once.
        scroll(&mut e, Vec2::new(5000., 0.));
        let edge = e.reference.zoom.pan[0];
        scroll(&mut e, Vec2::new(-60., 0.));
        let back = e.reference.zoom.pan[0] - edge;
        assert!((back - 0.05).abs() < 1e-3, "{back}");
        e.view.set_tool(crate::app::develop::state::Tool::None);
        e.toggle_magnifier();
        let (pan, level) = (e.reference.zoom.pan, e.view.magnifier.level(2.));
        scroll(&mut e, Vec2::new(0., 200.));
        let stepped = e.view.magnifier.level(2.);
        assert_ne!(stepped, level);
        assert_eq!(e.reference.zoom.pan, pan);
        scroll(&mut e, Vec2::new(-60., 0.));
        assert_eq!(e.view.magnifier.level(2.), stepped);
        let [x, y] = e.reference.zoom.pan;
        assert!((x - pan[0] - 0.05).abs() < 1e-3, "{x}");
        assert_eq!(y, pan[1]);
        // A half-size decode gets no lens, so all of the scroll pans.
        e.reference.loaded.as_mut().expect("loaded").full = false;
        scroll(&mut e, Vec2::new(0., -40.));
        assert_eq!(e.view.magnifier.level(2.), stepped);
        let [_, y] = e.reference.zoom.pan;
        assert!((y - pan[1] - 0.05).abs() < 1e-3, "{y}");
        // Beside the camera's thumbnail, which came up as the edit's zoom
        // eased, the lens still shows, and still takes a vertical scroll.
        e.reference.loaded.as_mut().expect("loaded").full = true;
        e.view.zoom_anim = Some((1e9, Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.))));
        e.view.compare = crate::app::develop::before_after::Compare::CameraThumbnail;
        let pan = e.reference.zoom.pan;
        scroll(&mut e, Vec2::new(0., -200.));
        assert_ne!(e.view.magnifier.level(2.), stepped);
        assert_eq!(e.reference.zoom.pan, pan);
    }

    /// The lens is back in the very frame the edit's zoom has eased to its end,
    /// or the camera's thumbnail takes its place as it eases, which the
    /// reference is drawn before: the wheel then steps the lens's level and
    /// leaves the reference in place.
    #[test]
    fn the_wheel_as_the_zoom_s_ease_ends_leaves_the_reference_under_the_lens() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.reference.zoom.set(2.);
        e.view.zoom.set(2.);
        e.toggle_magnifier();
        let mut time = 0.;
        let mut frame = |e: &mut Editor, events| {
            time += 1. / 60.;
            viewport_frame(&ctx, e, time, events);
            time
        };
        frame(&mut e, vec![]);
        let at = e.reference.drawn.as_ref().expect("drawn").shown.clip;
        frame(&mut e, vec![egui::Event::PointerMoved(at.center())]);
        let mut now = 0.;
        for _ in 0..40 {
            now = frame(&mut e, vec![]);
        }
        assert!(e.view.zoom_anim.is_none());
        let shown = e.view.shown_rect.expect("shown");
        for thumbnail in [false, true] {
            if thumbnail {
                e.view.zoom_anim = Some((now, shown));
                e.set_compare(Compare::CameraThumbnail);
            } else {
                e.view.zoom_anim = Some((now - 1., shown));
            }
            let (pan, level) = (e.reference.zoom.pan, e.view.magnifier.level(2.));
            let notch = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: Vec2::new(0., if thumbnail { -1. } else { 1. }),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&mut e, vec![notch]);
            for _ in 0..60 {
                now = frame(&mut e, vec![]);
            }
            assert_ne!(e.view.magnifier.level(2.), level, "{thumbnail}");
            assert_eq!(e.reference.zoom.pan, pan, "{thumbnail}");
        }
    }

    /// A trackpad scroll begun with Shift held steps the lens's level to its
    /// end, as egui turns all of it sideways: it doesn't pan the photo once
    /// Shift is let go.
    #[test]
    fn letting_go_of_shift_mid_scroll_leaves_the_photo_under_the_lens() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.reference.zoom.set(2.);
        e.toggle_magnifier();
        let mut time = 0.;
        let mut frame = |e: &mut Editor, events| {
            time += 1. / 60.;
            viewport_frame(&ctx, e, time, events);
        };
        let wheel = |y, phase, modifiers| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0., y),
            phase,
            modifiers,
        };
        use egui::{Modifiers, TouchPhase};
        frame(&mut e, vec![]);
        let at = e.reference.drawn.as_ref().expect("drawn").shown.clip;
        frame(&mut e, vec![egui::Event::PointerMoved(at.center())]);
        frame(&mut e, vec![wheel(0., TouchPhase::Start, Modifiers::SHIFT)]);
        let level = e.view.magnifier.level(2.);
        for _ in 0..5 {
            frame(&mut e, vec![wheel(20., TouchPhase::Move, Modifiers::NONE)]);
        }
        frame(&mut e, vec![wheel(0., TouchPhase::End, Modifiers::NONE)]);
        assert_ne!(e.view.magnifier.level(2.), level);
        assert_eq!(e.reference.zoom.pan, [0.5, 0.5]);
    }

    /// A drag past the reference's edge stops there, so dragging back moves it
    /// at once.
    #[test]
    fn a_drag_past_the_reference_s_edge_comes_back_at_once() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.reference.zoom.set(2.);
        let mut time = 0.;
        let mut frame = |e: &mut Editor, events| {
            time += 1. / 60.;
            viewport_frame(&ctx, e, time, events);
        };
        frame(&mut e, vec![]);
        let at = e.reference.drawn.as_ref().expect("drawn").shown.clip;
        let at = at.center();
        let press = egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut e, vec![egui::Event::PointerMoved(at)]);
        frame(&mut e, vec![press]);
        let far = at + Vec2::new(3000., 0.);
        frame(&mut e, vec![egui::Event::PointerMoved(far)]);
        let edge = e.reference.zoom.pan[0];
        assert!(edge < 0.5);
        let back = far - Vec2::new(60., 0.);
        frame(&mut e, vec![egui::Event::PointerMoved(back)]);
        // At 200% the reference is 1200 points across.
        let moved = e.reference.zoom.pan[0] - edge;
        assert!((moved - 0.05).abs() < 1e-3, "{moved}");
        let half = e
            .reference
            .drawn
            .as_ref()
            .expect("drawn")
            .shown
            .clip
            .width()
            / 2400.;
        assert!((edge - half).abs() < 0.01, "{edge} {half}");
    }

    /// A long file name in a narrow panel never widens it, and Close stays
    /// inside it.
    #[test]
    fn a_long_file_name_never_widens_the_panel() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let file = "20240331_0443 reception, second shooter, final edit.dng";
        let id = catalog_with(&mut e, &ctx, file);
        let image = e.reference_side().expect("shown").image;
        e.show_reference(id, image, Recipe::default());
        e.reference.share = 0.3;
        viewport_frame(&ctx, &mut e, 0.05, vec![]);
        let tree = viewport_frame(&ctx, &mut e, 0.1, vec![]);
        let edge = 900. * 0.3;
        let close = find(&tree, "Close Reference View").expect("Close");
        let bounds = close.bounds().expect("placed");
        assert!(bounds.x1 <= edge as f64, "inside the panel: {bounds:?}");
        assert_eq!(e.view.viewport.x, 900. - edge, "the panel kept its size");
    }

    /// The reference is laid out to fit the window and the two photos: side by
    /// side in a wide window, stacked in a tall one. Flipped by hand, from its
    /// panel, it stays flipped as the window changes size, until another
    /// photo is the reference.
    #[test]
    fn the_reference_is_laid_out_to_fit_the_window() {
        use crate::app::testing::{centre, press_and_release};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        // A landscape edit and reference.
        tool_shot_setup(&mut e, &ctx);
        let (wide, tall) = (Vec2::new(900., 500.), Vec2::new(500., 900.));
        viewport_frame_sized(&ctx, &mut e, wide, 0.1, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight, "wide");
        viewport_frame_sized(&ctx, &mut e, tall, 0.2, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom, "tall");
        let tree = viewport_frame_sized(&ctx, &mut e, tall, 0.3, vec![]);
        let flip = find(&tree, "Put the reference on the left").expect("one button flips it");
        let [down, up] = press_and_release(centre(&flip));
        viewport_frame_sized(&ctx, &mut e, tall, 0.4, down);
        viewport_frame_sized(&ctx, &mut e, tall, 0.5, up);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight, "flipped");
        viewport_frame_sized(&ctx, &mut e, Vec2::new(520., 900.), 0.6, vec![]);
        assert_eq!(
            e.reference.layout.axis(),
            Axis::LeftRight,
            "kept through a resize"
        );
        // Another reference: fitted again.
        let image = e.reference_side().expect("shown").image;
        e.show_reference(PhotoId(10), image, Recipe::default());
        viewport_frame_sized(&ctx, &mut e, tall, 0.7, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom);
    }

    /// The layout is fitted for the reference and the window, not for each
    /// photo matched to it: moving from a landscape photo to a portrait one
    /// leaves the reference where it was.
    #[test]
    fn the_reference_stays_put_while_moving_between_photos() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let size = Vec2::new(900., 700.);
        e.core.document.catalog_photo = Some(PhotoId(11));
        viewport_frame_sized(&ctx, &mut e, size, 0.1, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom, "two landscapes");
        let reference = e.reference_side().expect("shown");
        // The next photo opens, and is decoded a few frames later.
        e.core.document.reset(Some(PhotoId(12)));
        viewport_frame_sized(&ctx, &mut e, size, 0.15, vec![]);
        assert_eq!(
            e.reference.layout.axis(),
            Axis::TopBottom,
            "while it decodes"
        );
        portraits(&mut e, &ctx);
        e.show_reference(PhotoId(9), reference.image, reference.recipe);
        viewport_frame_sized(&ctx, &mut e, size, 0.2, vec![]);
        assert_eq!(
            e.reference.layout.axis(),
            Axis::TopBottom,
            "kept for a portrait photo"
        );
    }

    /// A layout first fitted while the photo being edited is still decoded,
    /// against a 3:2 stand-in, is fitted again once it is decoded.
    #[test]
    fn the_reference_is_fitted_again_once_the_edit_is_decoded() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let size = Vec2::new(900., 700.);
        let reference = e.reference_side().expect("shown");
        portraits(&mut e, &ctx);
        let portrait = e.core.document.full().expect("decoded").clone();
        e.show_reference(PhotoId(9), reference.image, reference.recipe);
        e.core.document.reset(Some(PhotoId(11)));
        viewport_frame_sized(&ctx, &mut e, size, 0.1, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom, "a 3:2 stand-in");
        e.core.document.set_image(portrait);
        viewport_frame_sized(&ctx, &mut e, size, 0.2, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight, "a portrait");
    }

    /// A window resized while the edit is decoded is fitted at once, against
    /// the edit's stand-in, without waiting for it.
    #[test]
    fn a_resize_while_the_edit_decodes_is_fitted_at_once() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.core.document.reset(Some(PhotoId(11)));
        viewport_frame_sized(&ctx, &mut e, Vec2::new(900., 700.), 0.1, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom);
        viewport_frame_sized(&ctx, &mut e, Vec2::new(1400., 500.), 0.2, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight, "wide now");
    }

    /// Another reference set while the edit is decoded is fitted at once, so
    /// a flip chosen for it then lasts once the edit is decoded.
    #[test]
    fn a_flip_made_while_the_edit_decodes_lasts() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let size = Vec2::new(900., 700.);
        let landscape = e.core.document.full().expect("decoded").clone();
        let reference = e.reference_side().expect("shown");
        e.core.document.reset(Some(PhotoId(11)));
        viewport_frame_sized(&ctx, &mut e, size, 0.1, vec![]);
        e.show_reference(PhotoId(10), reference.image, reference.recipe);
        viewport_frame_sized(&ctx, &mut e, size, 0.2, vec![]);
        e.flip_reference_layout();
        viewport_frame_sized(&ctx, &mut e, size, 0.3, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight, "flipped");
        e.core.document.set_image(landscape);
        viewport_frame_sized(&ctx, &mut e, size, 0.4, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight, "still flipped");
    }

    /// Closing and reopening Reference View (or leaving Develop and coming
    /// back) frees the reference's decode; while it reloads, the fitted layout
    /// waits instead of refitting against the stand-in and erasing a manual flip.
    #[test]
    fn a_flip_lasts_when_the_reference_is_reloaded() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let portrait = Arc::new(CameraImage {
            recovered: Default::default(),
            width: 400,
            height: 600,
            pixels: vec![[0.3, 0.25, 0.2]; 400 * 600].into(),
            metadata: crate::camera_data::Metadata {
                width: 400,
                height: 600,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        // Landscape edit (600x400) and portrait reference (400x600) in 800x750:
        // LeftRight fits best, whereas a 3:2 stand-in would pick TopBottom.
        let id = catalog_with(&mut e, &ctx, "ref.dng");
        let size = Vec2::new(800., 750.);
        e.show_reference(id, portrait.clone(), Recipe::default());
        viewport_frame_sized(&ctx, &mut e, size, 0.1, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight);
        e.flip_reference_layout();
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom, "flipped");
        // Closing and reopening releases the reference's decode while keeping
        // the reference photo.
        e.close_reference_view();
        e.open_reference_view();
        assert_eq!(e.reference.photo, Some(id));
        assert!(e.reference_side().is_none(), "released while reloading");
        viewport_frame_sized(&ctx, &mut e, size, 0.2, vec![]);
        assert_eq!(
            e.reference.layout.axis(),
            Axis::TopBottom,
            "stays put while reloading"
        );
        // Once the reference finishes decoding again, the flip is still kept.
        e.show_reference(id, portrait, Recipe::default());
        viewport_frame_sized(&ctx, &mut e, size, 0.3, vec![]);
        assert_eq!(
            e.reference.layout.axis(),
            Axis::TopBottom,
            "flip survived reload"
        );
    }

    #[test]
    fn flipping_layout_while_replacement_reference_loads_is_kept() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        let portrait = Arc::new(CameraImage {
            recovered: Default::default(),
            width: 400,
            height: 600,
            pixels: vec![[0.2; 3]; 400 * 600].into(),
            metadata: crate::camera_data::Metadata {
                width: 400,
                height: 600,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        let size = Vec2::new(800., 750.);
        let id_a = PhotoId(10);
        let id_b = PhotoId(11);
        let id_c = PhotoId(12);
        e.show_reference(id_a, portrait.clone(), Recipe::default());
        viewport_frame_sized(&ctx, &mut e, size, 0.1, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight);

        // Replace Reference with an uncached photo (no thumbnail): keeps the
        // old layout while decoding, and records the new photo as layout owner.
        e.reference.photo = Some(id_b);
        e.reference.release();
        let _ = e.reference.load.start();
        viewport_frame_sized(&ctx, &mut e, size, 0.2, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight);

        // User flips the layout while the replacement photo is still decoding.
        e.flip_reference_layout();
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom);
        viewport_frame_sized(&ctx, &mut e, size, 0.3, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom);

        // When the replacement photo finishes decoding, the flip for it stays.
        e.show_reference(id_b, portrait.clone(), Recipe::default());
        viewport_frame_sized(&ctx, &mut e, size, 0.4, vec![]);
        assert_eq!(
            e.reference.layout.axis(),
            Axis::TopBottom,
            "flip made while replacement Reference loaded must survive first decode"
        );

        // Replacing Reference again with another uncached photo clears the
        // previous photo's flip so the new photo adopts its natural best axis
        // once decoded (while holding the previous axis during loading).
        e.reference.photo = Some(id_c);
        e.reference.release();
        let _ = e.reference.load.start();
        viewport_frame_sized(&ctx, &mut e, size, 0.5, vec![]);
        assert_eq!(
            e.reference.layout.axis(),
            Axis::TopBottom,
            "previous axis stays steady while replacement decodes"
        );
        e.show_reference(id_c, portrait, Recipe::default());
        viewport_frame_sized(&ctx, &mut e, size, 0.6, vec![]);
        assert_eq!(
            e.reference.layout.axis(),
            Axis::LeftRight,
            "previous photo's flip is cleared when replaced by another photo"
        );
    }

    /// Stacked, the reference's header comes out of the room the two share
    /// before it is split, so at an even share the two photos' views are
    /// the same height, as they are the same width side by side.
    #[test]
    fn stacked_the_two_photos_get_the_same_room() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        viewport_frame_sized(&ctx, &mut e, Vec2::new(500., 900.), 0.1, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom);
        // Less the panel's 1-point separator line, which it loses side by
        // side too.
        let margin = crate::app::shell::workspace::PHOTO_MARGIN;
        let edge = 1.;
        assert!(
            (e.reference.viewport.y + edge + 2. * margin - e.view.viewport.y).abs() < 0.5,
            "as tall as the edit's view: {:?} {:?}",
            e.reference.viewport,
            e.view.viewport
        );
    }

    /// Before side by side goes the way its key says, as in Lightroom: Y
    /// left and right, Alt+Y top and bottom, whatever the window's shape, and
    /// stays so as the window changes size.
    #[test]
    fn before_side_by_side_goes_the_way_its_key_says() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.close_reference_view();
        let (wide, tall) = (Vec2::new(900., 500.), Vec2::new(500., 900.));
        e.toggle_side_by_side(Axis::LeftRight);
        viewport_frame_sized(&ctx, &mut e, tall, 0.1, vec![]);
        assert_eq!(e.view.compare, Compare::SideBySide(Axis::LeftRight));
        assert_eq!(e.view.before_view, Compare::SideBySide(Axis::LeftRight));
        e.toggle_side_by_side(Axis::TopBottom);
        viewport_frame_sized(&ctx, &mut e, wide, 0.2, vec![]);
        assert_eq!(e.view.compare, Compare::SideBySide(Axis::TopBottom));
        // Again, the edit alone; then left and right in the wide window.
        e.toggle_side_by_side(Axis::TopBottom);
        assert_eq!(e.view.compare, Compare::Off);
        e.toggle_side_by_side(Axis::LeftRight);
        viewport_frame_sized(&ctx, &mut e, wide, 0.3, vec![]);
        assert_eq!(e.view.compare, Compare::SideBySide(Axis::LeftRight));
    }

    /// The edge between the reference's panel and the photo's view sizes the
    /// panel when dragged, within limits, and shares the room in half again
    /// when double-clicked. The drag is the edge's: it pans neither photo.
    #[test]
    fn the_reference_panel_is_sized_by_its_edge() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        e.view.zoom.set(3.);
        let pan = e.view.zoom.pan;
        viewport_frame(&ctx, &mut e, 0.05, vec![]);
        let tree = viewport_frame(&ctx, &mut e, 0.1, vec![]);
        let divider = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some("Reference size"))
            .expect("the divider")
            .clone();
        let from = crate::app::testing::centre(&divider);
        assert!((from.x - 450.).abs() < 8., "between the halves: {from:?}");
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut time = 0.1;
        let mut frame = |e: &mut Editor, events| {
            time += 0.1;
            viewport_frame(&ctx, e, time, events);
        };
        frame(
            &mut e,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        for x in [400., 300., 270.] {
            frame(
                &mut e,
                vec![egui::Event::PointerMoved(Pos2::new(x, from.y))],
            );
        }
        let to = Pos2::new(270., from.y);
        frame(&mut e, vec![button(to, false)]);
        assert!(
            (e.reference.share - 0.3).abs() < 0.01,
            "{}",
            e.reference.share
        );
        assert_eq!(e.view.zoom.pan, pan, "the edit didn't pan");
        assert!(!e.reference.zoom.on, "the reference didn't zoom");
        // Past its limit, it stops there: a fifth, or room for its header.
        frame(
            &mut e,
            vec![egui::Event::PointerMoved(to), button(to, true)],
        );
        let far = Pos2::new(20., from.y);
        frame(&mut e, vec![egui::Event::PointerMoved(far)]);
        frame(&mut e, vec![egui::Event::PointerMoved(far)]);
        frame(&mut e, vec![button(far, false)]);
        let least = 240. / 900.;
        assert!(
            (e.reference.share - least).abs() < 1e-4,
            "{}",
            e.reference.share
        );
        // Double-clicked, it is half again.
        let at = Pos2::new(240., from.y);
        for _ in 0..2 {
            frame(
                &mut e,
                vec![egui::Event::PointerMoved(at), button(at, true)],
            );
            frame(&mut e, vec![button(at, false)]);
        }
        assert_eq!(e.reference.share, 0.5);
    }

    /// Stacked top and bottom, the header runs across the full window width,
    /// so the vertical split can shrink to a fifth even when half the room is
    /// shorter than the horizontal header floor.
    #[test]
    fn stacked_the_reference_panel_shrinks_below_the_horizontal_header_width() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        tool_shot_setup(&mut e, &ctx);
        // Height 520 less HEADER (48) leaves 472 pt to split (< 2 * 240 pt).
        let size = Vec2::new(900., 520.);
        viewport_frame_sized(&ctx, &mut e, size, 0.05, vec![]);
        assert_eq!(e.reference.layout.axis(), Axis::LeftRight);
        e.flip_reference_layout();
        assert_eq!(e.reference.layout.axis(), Axis::TopBottom);
        viewport_frame_sized(&ctx, &mut e, size, 0.1, vec![]);
        let tree = viewport_frame_sized(&ctx, &mut e, size, 0.15, vec![]);
        let divider = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some("Reference size"))
            .expect("the divider")
            .clone();
        let from = crate::app::testing::centre(&divider);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut time = 0.2;
        let mut frame = |e: &mut Editor, events| {
            time += 0.1;
            viewport_frame_sized(&ctx, e, size, time, events);
        };
        frame(
            &mut e,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        let high = Pos2::new(from.x, HEADER + 10.);
        frame(&mut e, vec![egui::Event::PointerMoved(high)]);
        frame(&mut e, vec![egui::Event::PointerMoved(high)]);
        frame(&mut e, vec![button(high, false)]);
        assert!(
            (e.reference.share - 0.2).abs() < 1e-4,
            "stacked panel shrinks to 0.2, got {}",
            e.reference.share
        );
    }

    /// Reference View with a tool open, for `RAWMAKASE_UI_SHOTS`
    /// ([`crate::app::ui::shots`]): the Mask tool fitted and zoomed in, and
    /// Crop.
    #[test]
    fn shots_of_tools_in_reference_view() {
        use crate::app::develop::state::Tool;
        let size = Vec2::new(900., 500.);
        let mask = |e: &mut Editor| {
            e.view.set_tool(Tool::Mask);
            e.select_mask(Some(0), Some(0));
        };
        ui_shot(
            "reference-view-mask",
            size,
            move |e, ctx| {
                tool_shot_setup(e, ctx);
                mask(e);
            },
            viewport_shot,
        );
        ui_shot(
            "reference-view-mask-zoomed",
            size,
            move |e, ctx| {
                tool_shot_setup(e, ctx);
                mask(e);
                e.view.zoom.set(3.);
                e.view.zoom_key = (true, 3.);
                e.view.zoom.pan = [0.7, 0.5];
            },
            viewport_shot,
        );
        ui_shot(
            "reference-view-crop",
            size,
            |e, ctx| {
                tool_shot_setup(e, ctx);
                e.core.document.edit.setup_mut().crop = [0.1, 0.1, 0.9, 0.85];
                e.view.set_tool(Tool::Crop);
            },
            viewport_shot,
        );
        ui_shot(
            "reference-view-top-bottom",
            size,
            |e, ctx| {
                tool_shot_setup(e, ctx);
                e.flip_reference_layout();
            },
            viewport_shot,
        );
        ui_shot(
            "reference-view-before",
            size,
            |e, ctx| {
                tool_shot_setup(e, ctx);
                e.set_compare(Compare::BeforeOnly);
            },
            viewport_shot,
        );
        // Before beside the edit in the room the panel leaves: side by side
        // left and right, and split.
        ui_shot(
            "reference-view-before-side-by-side",
            size,
            |e, ctx| {
                tool_shot_setup(e, ctx);
                e.preview.before.texture = e.preview.texture.clone();
                e.toggle_side_by_side(Axis::LeftRight);
            },
            viewport_shot,
        );
        ui_shot(
            "reference-view-before-split",
            size,
            |e, ctx| {
                tool_shot_setup(e, ctx);
                e.preview.before.texture = e.preview.texture.clone();
                e.set_compare(Compare::Split(Axis::LeftRight));
            },
            viewport_shot,
        );
        ui_shot(
            "reference-view-narrow-pane",
            size,
            |e, ctx| {
                tool_shot_setup(e, ctx);
                e.reference.share = 0.3;
            },
            viewport_shot,
        );
        ui_shot(
            "reference-view-empty",
            size,
            |e, ctx| {
                tool_shot_setup(e, ctx);
                e.clear_reference();
            },
            viewport_shot,
        );
        // Before and After name their sides over the photos, off them, with
        // the reference's panel closed: beside each other, split, and Before
        // alone, on the default and a white backdrop.
        for (name, compare, backdrop) in [
            (
                "before-after-side-by-side",
                Compare::SideBySide(Axis::LeftRight),
                crate::app::view::backdrop::Backdrop::Default,
            ),
            (
                "before-after-split",
                Compare::Split(Axis::LeftRight),
                crate::app::view::backdrop::Backdrop::Default,
            ),
            (
                "before-after-split-top-bottom",
                Compare::Split(Axis::TopBottom),
                crate::app::view::backdrop::Backdrop::Default,
            ),
            (
                "before-alone",
                Compare::BeforeOnly,
                crate::app::view::backdrop::Backdrop::Default,
            ),
            (
                "before-after-white-backdrop",
                Compare::SideBySide(Axis::LeftRight),
                crate::app::view::backdrop::Backdrop::White,
            ),
        ] {
            ui_shot(
                name,
                size,
                move |e, ctx| {
                    tool_shot_setup(e, ctx);
                    e.close_reference_view();
                    e.view.backdrop = backdrop;
                    e.set_compare(compare);
                    e.preview.before.texture = e.preview.texture.clone();
                },
                viewport_shot,
            );
        }
        ui_shot(
            "before-after-top-bottom",
            size,
            |e, ctx| {
                tool_shot_setup(e, ctx);
                e.close_reference_view();
                e.set_compare(Compare::SideBySide(Axis::TopBottom));
                e.preview.before.texture = e.preview.texture.clone();
            },
            viewport_shot,
        );
        // Its file name in the header, as a catalog names it: one of a
        // usual length, and a long one in a narrow panel, cut short; a
        // portrait reference, whose photo runs the panel's height.
        for (name, file, share, size, upright) in [
            (
                "reference-view-file-name",
                "20240331_0443.dng",
                0.5,
                size,
                false,
            ),
            (
                "reference-view-long-name-narrow",
                "20240331_0443 reception, second shooter, final edit.dng",
                0.3,
                size,
                false,
            ),
            (
                "reference-view-portrait",
                "20240331_0494.RAF",
                0.5,
                Vec2::new(1100., 560.),
                true,
            ),
        ] {
            ui_shot(
                name,
                size,
                move |e, ctx| {
                    tool_shot_setup(e, ctx);
                    let id = catalog_with(e, ctx, file);
                    let image = e.reference_side().expect("shown").image;
                    e.show_reference(id, image, Recipe::default());
                    if upright {
                        portraits(e, ctx);
                    }
                    e.reference.share = share;
                },
                viewport_shot,
            );
        }
        ui_shot(
            "reference-view-tall-window",
            Vec2::new(500., 800.),
            tool_shot_setup,
            viewport_shot,
        );
        ui_shot(
            "reference-view-masks-panel",
            Vec2::new(1440., 900.),
            move |e, ctx| {
                tool_shot_setup(e, ctx);
                mask(e);
            },
            |e, ui| e.draw(ui),
        );
    }
}
