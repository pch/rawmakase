use crate::app::shell::messages::Topic;
use crate::app::worker::{LoadJob, RenderJob};
use crate::app::{
    Editor,
    develop::state::{Orientation, Picture},
};
use crate::model::recipe::Recipe;
use crate::{
    app::Module,
    catalog::{CatalogLocation, PhotoId},
    develop::Geometry,
};
use eframe::egui::{self, Vec2};
use std::{path::PathBuf, sync::Arc, time::Instant};

pub(in crate::app) use crate::app::work_core::Flushed;

/// What a render is scheduled for, which decides whether the one running is
/// cancelled or let finish and show on the way.
#[derive(Clone, Copy)]
enum Change {
    /// Anything else: a new zoom level, photo or display setting.
    View,
    Edit,
    /// The 100% region panned to another part of the photo.
    Pan,
}

impl Editor {
    pub(in crate::app) fn open(&mut self, path: PathBuf) {
        let catalog = path
            .extension()
            .is_some_and(|e| e == "rawmakase" || e == "lrcat");
        if !catalog {
            // Photos are edited through the Library only.
            self.add_to_library(path);
            return;
        }
        if self.core.activity.is_busy() {
            return;
        }
        if path.extension().is_some_and(|e| e == "rawmakase") {
            self.load_catalog(path, &self.context.clone());
        } else if path.extension().is_some_and(|e| e == "lrcat") {
            self.core.messages.warn(
                "Use Library → Import Lightroom catalog to select a new RAWmakase catalog destination",
            );
            self.core.module = Module::Library;
        }
    }
    pub(in crate::app) fn open_raw(&mut self, path: PathBuf, photo: Option<PhotoId>) {
        if self.load_raw(path, photo) {
            self.core.module = Module::Develop;
            // The photo opened is Develop's now, not from its first frame
            // only: another opened before then leaves it as Develop does.
            self.core.stand_ins.in_develop();
        }
    }
    /// As [`Self::open_raw`], when the caller already verified
    /// [`Self::flush_for_navigation`].
    pub(in crate::app) fn open_raw_prepared(&mut self, path: PathBuf, photo: Option<PhotoId>) {
        if self.load_raw_inner(path, photo, false) {
            self.core.module = Module::Develop;
            self.core.stand_ins.in_develop();
        }
    }
    /// Starts loading a RAW as the document, staying in the module shown:
    /// the Library's Loupe shows it through the same pipeline as Develop.
    /// False when work in progress or an immediate save failure prevents it.
    pub(in crate::app) fn load_raw(&mut self, path: PathBuf, photo: Option<PhotoId>) -> bool {
        self.load_raw_inner(path, photo, true)
    }
    fn load_raw_inner(&mut self, path: PathBuf, photo: Option<PhotoId>, flush: bool) -> bool {
        if self.core.activity.is_busy() {
            return false;
        }
        if flush && !self.flush_for_navigation() {
            return false;
        }
        // Collect catalog editable-preview metadata from the local database
        // without blocking the UI thread on a synchronous `stat` of the
        // original file. The loader worker always checks the original first
        // (so a file restored in place still opens) and falls back to or
        // refuses the copy off the UI thread.
        let (available, fallback) = match (photo, self.core.library.as_ref()) {
            (Some(id), Some(l)) if l.photo(id).is_some_and(|p| p.path == path) => {
                (l.is_available(&path), l.load_fallback(id))
            }
            _ => (true, crate::app::worker::LoadFallback::default()),
        };
        // Develop moving on to another photo builds the one left's Standard
        // preview quietly; the Loupe moving on, or a photo opened again, only
        // has the previews asked for follow its edit. Neither the module
        // (`add_to_library` shows the Library before opening the photo
        // dropped) nor `open_raw` (which shows Develop after this) tells
        // which: the photo is Develop's until a check away from Develop
        // takes it, as this one does, so the next photo, opened outside
        // Develop, isn't taken for one Develop left too.
        if let Some(left) = self.core.document.catalog_photo {
            let develop = photo != Some(left) && self.core.stand_ins.check_away();
            self.left_photo(left, develop);
        }
        let neighbour = photo.and_then(|id| self.neighbour_of(id));
        // Moving on cancels the previous photo's prefetch; this photo's waits
        // for its first full-size render (`start_neighbour_prefetch`).
        let ahead = photo.and_then(|id| self.prefetch_neighbour(id));
        self.core
            .neighbour_prefetch
            .open(ahead, self.core.session.demosaic);
        // The photo being left is Paste from Previous's source; opening the same photo
        // again (as a new demosaic setting does) leaves Previous as it was.
        let another = self.core.document.catalog_photo != photo
            || self.core.document.path.as_ref() != Some(&path);
        if another && let Some(settings) = self.current_settings() {
            self.core.previous_settings = Some(settings);
        }
        // If Develop navigated away before a deferred Library thumbnail settled
        // (whether mid-gesture or immediately after release), `clear_document`
        // below will cancel any Develop render in flight; ask Library's preview
        // worker to refresh the departed photo's edited thumbnail instead.
        if another {
            self.handoff_deferred_library_thumbnail();
        }
        self.clear_gesture_holds();
        let (id, cancel) = self.core.document.open(photo);
        // The reference photo stays on screen from photo to photo, as
        // `clear_document` keeps its render; Before goes.
        self.preview.clear_document();
        self.core
            .renderer
            .clear_pane(crate::app::worker::Pane::Magnifier);
        self.core
            .renderer
            .clear_pane(crate::app::worker::Pane::BeforeMagnifier);
        self.core.presets.clear_document();
        self.core.looks.clear_document();
        self.view.next_document();
        self.selection.clear_document();
        self.ai_remove.clear_document();
        self.curves.clear_document();
        if let Some(photo) = photo {
            self.request_stand_ins(id, photo, neighbour);
        }
        self.open_rollback = None;
        self.pending_step = None;
        // What failed for the photo left says nothing of this one.
        self.core.settle_open_save_banners();
        self.core.messages.settle(Topic::Load);
        self.core.messages.settle(Topic::Render);
        let reading_copy = !available && fallback.has_editable_preview();
        let text: String = if reading_copy {
            "Reading editable preview…"
        } else if crate::storage::is_raw(&path) {
            "Reading RAW…"
        } else {
            "Reading photo…"
        }
        .into();
        self.core.messages.note(text);
        if let Some(library) = &mut self.core.library {
            library.sync_availability_pause(true);
        }
        self.core.loader.submit(LoadJob {
            id,
            preview_orientation: photo
                .and_then(|id| self.core.library.as_ref()?.photo(id)?.orientation),
            path,
            from: crate::app::worker::OpenedFrom::Original,
            fallback,
            copies: self.core.copies().clone(),
            cancel,
            defaults: self.core.raw_defaults().clone(),
            demosaic: self.core.session.demosaic,
        });
        // The photo left may be the reference, or its edit may have changed.
        self.load_reference();
        true
    }
    /// Starts developing the open photo's neighbour ahead of time, now that the
    /// photo's first full-size render is over (shown, or failed): that render's
    /// noise reduction and the neighbour's decode are the two largest bursts of
    /// memory of an open, and the second now follows the first. Later renders
    /// find nothing waiting. (Before's own first render, when Before is shown,
    /// may still run beside the prefetch.)
    pub(in crate::app) fn start_neighbour_prefetch(&mut self) {
        if let Some(job) = self.core.neighbour_prefetch.take() {
            self.core.loader.prefetch(job);
        }
    }
    /// The photo to decode ahead of time while `id` is shown: the next one in
    /// the filmstrip, or the previous one after stepping back. Uses cached
    /// availability rather than calling `stat` on the UI thread; the background
    /// prefetcher skips missing files on its own.
    pub(in crate::app) fn prefetch_neighbour(&self, id: PhotoId) -> Option<PathBuf> {
        let library = self.core.library.as_ref()?;
        let photo = library.photo(self.neighbour_of(id)?)?;
        library
            .is_available(&photo.path)
            .then(|| photo.path.clone())
    }
    /// The photo next to `id` in the direction of travel.
    fn neighbour_of(&self, id: PhotoId) -> Option<PhotoId> {
        let library = self.core.library.as_ref()?;
        let step = match self.core.document.catalog_photo {
            Some(previous) if previous != id && library.navigate(previous, -1) == Some(id) => -1,
            _ => 1,
        };
        library.navigate(id, step).filter(|n| *n != id)
    }
    /// Saves a Copy Name or metadata field still being typed in the Library;
    /// false, with the error on the top bar, if it could not be saved.
    pub(in crate::app) fn commit_library_drafts(&mut self) -> bool {
        if let Some(mut library) = self.library_host()
            && let Err(e) = library.commit_drafts()
        {
            self.core.messages.fail(format!("Not saved: {e}"));
            return false;
        }
        true
    }
    /// Queues any unsaved edit for the open photo on the background autosave
    /// worker before navigating to another photo or to the Library, without
    /// waiting on in-flight or new background saves. Returns `false` only when
    /// work that must finish synchronously cannot (catalog writes held, Library
    /// drafts, unidentified file, unable to start autosave, or Auto Sync).
    pub(in crate::app) fn flush_for_navigation(&mut self) -> bool {
        if self.core.activity.holds_catalog_writes() {
            return false;
        }
        if !self.commit_library_drafts() {
            return false;
        }
        self.commit_snapshot_rename();
        self.core.poll_autosave_core();
        self.drain_settled_autosaves();
        // A slider or histogram drag still held when the photo is left (Left or
        // Right with the button down) is a step of its own, saved with the rest;
        // Auto Sync takes it too.
        self.finish_gesture();
        if !self.core.enqueue_open_save() {
            return false;
        }
        self.settle_auto_sync()
    }
    /// Saves the edit now, after draining every queued or failed background
    /// save, and waits for Auto Sync to write every step to the other photos;
    /// false if any could not be done, when nothing that waits on it may go on.
    pub(in crate::app) fn flush(&mut self) -> bool {
        self.flush_inner(true, true)
    }
    /// As [`Self::flush`], without flushing a deferred Library thumbnail (used
    /// inside Undo/Redo before History restores the target recipe).
    pub(in crate::app) fn flush_without_thumbnail(&mut self) -> bool {
        self.flush_inner(false, true)
    }
    /// Drains in-flight autosaves and saves the open photo without failing on
    /// retained failures of other, departed photos: used by Folder Sync and
    /// Relink, which are the operations that repair moved or missing files.
    pub(in crate::app) fn flush_open_only(&mut self) -> bool {
        self.flush_inner(true, false)
    }
    fn flush_inner(&mut self, flush_thumbnail: bool, retry_departed: bool) -> bool {
        // A Sync may be writing the open photo: nothing is saved over it until it is
        // done (see `autosave`).
        if self.core.activity.holds_catalog_writes() {
            return false;
        }
        if !self.commit_library_drafts() {
            return false;
        }
        // A snapshot name still being typed, as leaving the photo any way commits it.
        self.commit_snapshot_rename();
        self.core.drain_autosave_blocking();
        self.drain_settled_autosaves();
        // A slider or histogram drag still held when the photo is left (Left or
        // Right with the button down) is a step of its own, saved with the rest;
        // Auto Sync takes it too.
        if flush_thumbnail {
            self.finish_gesture();
        } else {
            self.finish_gesture_core();
        }
        // Save the open photo before retrying departed failures so an unrelated
        // failed departed save never leaves the open photo unsaved.
        let open_saved = match self.start_save() {
            None => true,
            Some(Err(())) => false,
            Some(Ok(job)) => {
                let (to, edit) = (&job.to, &job.edit);
                let Some(l) = &mut self.core.library else {
                    unreachable!("a save target is a photo of the open catalog")
                };
                let saved = l
                    .session
                    .save_edit(
                        to.photo,
                        crate::edits::Original {
                            path: &to.raw,
                            recorded: to.recorded.as_ref(),
                        },
                        &to.source,
                        &edit.recipe,
                        &job.export,
                        edit.history_update(),
                    )
                    .map(|()| l.session.catalog().location().clone())
                    .map_err(|e| e.to_string());
                let result = saved.as_ref().map(|_| ()).map_err(Clone::clone);
                self.core.document.edit.finish_save(edit.ticket, result);
                match saved {
                    Ok(p) => {
                        if let Some(l) = &mut self.core.library {
                            l.note_edited(&[to.photo]);
                        }
                        self.saved_to(&p);
                        true
                    }
                    Err(e) => {
                        self.core
                            .messages
                            .fail_on(Topic::Save, format!("Edits not saved: {e}"));
                        false
                    }
                }
            }
        };
        let departed_saved = if retry_departed {
            let ok = self.core.retry_failed_autosaves_sync();
            self.drain_settled_autosaves();
            ok
        } else {
            true
        };
        if !open_saved || !departed_saved {
            return false;
        }
        self.settle_auto_sync()
    }
    /// Autosave: collects finished background saves and, once the edit
    /// has settled, starts the next.
    #[allow(dead_code)]
    pub(in crate::app) fn autosave(&mut self, _ctx: &egui::Context) {
        self.autosave_at(self.now());
    }
    /// [`Self::autosave`] evaluated at `now`.
    pub(in crate::app) fn autosave_at(&mut self, now: std::time::Instant) {
        let submit_failed = self.core.autosave_core_at(now);
        self.drain_settled_autosaves();
        // No saver thread: the save never started, and fails, so autosave
        // tries again if saving here can't either.
        if submit_failed {
            self.flush();
        }
    }
    /// Starts saving the edit to the catalog photo it belongs to, as
    /// [`EditSession::begin_save`](crate::edit_session::EditSession::begin_save)
    /// does. `None` when there is nothing to save, or nowhere: a photo that
    /// belongs to no catalog has nothing to save, which is no failure. A file
    /// that could not be identified when it opened fails the save at once: the
    /// edit can't be checked against it.
    fn start_save(&mut self) -> Option<Result<crate::app::develop::autosave::Job, ()>> {
        self.core.start_save_core()
    }
    /// Saves the edit as [`flush`](Self::flush) does, but on the autosave thread,
    /// giving up at `until`: a catalog on a stalled network share must not hold up
    /// closing. A save still running then goes on, and the edit stays unsaved.
    pub(in crate::app) fn flush_by(&mut self, until: Instant) -> Flushed {
        // Saved once a Sync, which may be writing the open photo, is done.
        if self.core.activity.holds_catalog_writes() {
            return Flushed::Late;
        }
        if !self.commit_library_drafts() {
            return Flushed::Failed;
        }
        self.commit_snapshot_rename();
        // A drag still held as the app closes is a step of its own.
        self.finish_gesture();
        let flushed = self.core.flush_dirty_edit_by(until);
        self.drain_settled_autosaves();
        match flushed {
            Flushed::Saved => {}
            other => return other,
        }
        // Steps Auto Sync still has to write: closing waits for them (see
        // `work::WORK`).
        if self.auto_sync_busy() {
            return Flushed::Late;
        }
        Flushed::Saved
    }
    /// Runs deferred departed-photo preview refreshes and Reference View
    /// reloads for every background autosave that has now settled on disk.
    pub(in crate::app) fn drain_settled_autosaves(&mut self) {
        let settled = self.core.take_settled_autosaves();
        if !settled.is_empty() {
            let open_catalog = self
                .core
                .library
                .as_ref()
                .map(|l| l.session.catalog().location().clone());
            for (catalog, photo) in settled {
                if open_catalog.as_ref() != Some(&catalog) {
                    continue;
                }
                if let Some(deferred) = self.deferred_left_photos.remove(&(catalog, photo))
                    && self.core.document.catalog_photo != Some(photo)
                {
                    self.finish_deferred_left_photo(photo, deferred);
                }
                if self.reference.photo == Some(photo)
                    && self.core.document.catalog_photo != Some(photo)
                {
                    self.load_reference();
                }
            }
        }
        if self.deferred_reference {
            let still_in_flight = self
                .reference
                .photo
                .is_some_and(|id| matches!(self.core.unsaved_autosave_for(id), Some((_, None))));
            if !still_in_flight {
                self.deferred_reference = false;
                self.load_reference();
            }
        }
    }
    fn saved_to(&mut self, location: &CatalogLocation) {
        self.core.saved_to_core(location);
    }
    pub(in crate::app) fn effective_recipe(&self) -> Recipe {
        let mut r = if self.view.compare.renders_before_alone() {
            self.before_settings()
        } else {
            self.settings_on_screen().clone()
        };
        if self.view.is(crate::app::develop::state::Tool::Crop) {
            // The whole photo, white areas included, around the crop being drawn.
            r.crop = [0., 0., 1., 1.];
            r.constrain_crop = false;
        }
        // Switched-off panels as rendered, so viewport geometry matches the photo shown.
        if !r.panels.all_on() {
            r = r.as_rendered().into_owned();
        }
        r
    }
    /// The crop a converted negative should still be measured inside while the Crop tool
    /// displays the full uncropped scan, so opening or closing Crop does not shift tone.
    pub(in crate::app) fn measure_crop(
        &self,
        rendered: &Recipe,
    ) -> Option<crate::develop::MeasureCrop> {
        if !self.view.is(crate::app::develop::state::Tool::Crop) || rendered.negative.is_none() {
            return None;
        }
        let r = if self.view.compare.renders_before_alone() {
            self.before_settings()
        } else {
            self.settings_on_screen().clone()
        };
        let r = r.as_rendered();
        (r.crop != [0., 0., 1., 1.] || r.constrain_crop).then_some(crate::develop::MeasureCrop {
            crop: r.crop,
            constrain_crop: r.constrain_crop,
        })
    }
    /// The swatch Point Color's Visualize Range shows, while its tab is open on a color
    /// photo in Develop.
    /// Not while an eyedropper is out, which samples the photo as it renders, nor in
    /// Before, which shows the photo's defaults, nor under a slider's Alt view, which
    /// replaces the photo.
    pub(in crate::app) fn visualized_swatch(&self) -> Option<usize> {
        let pc = &self.view.point_color;
        let shown = pc.visualize
            && self.point_color_tab_shown()
            && !self.view.picks_color()
            && !self.view.compare.before_only()
            && self.view.alt_view.is_none();
        pc.selected
            .filter(|i| shown && *i < self.core.document.edit.recipe().point_colors.len())
    }
    /// The selected mask and the swatch of its own Visualize Range shows, while its Point
    /// Color section is open. Not while [`Self::visualized_swatch`] wouldn't show the
    /// photo's, nor for a mask that renders nothing.
    pub(in crate::app) fn visualized_mask_swatch(&self) -> Option<(usize, usize)> {
        let pc = &self.view.masking.point_color_view;
        let shown = pc.visualize
            && self.view.masking.point_color_shown
            && self.view.is(crate::app::develop::state::Tool::Mask)
            && self.core.module == crate::app::Module::Develop
            && !self.view.picks_color()
            && !self.view.compare.before_only()
            && self.view.alt_view.is_none();
        let m = self.selected_mask().filter(|_| shown)?;
        let recipe = self.core.document.edit.recipe();
        let mask = &recipe.masks[m];
        let renders = !mask.hidden
            && mask.amount > 0.
            && !mask.components.is_empty()
            && recipe.treatment() == crate::model::recipe::Treatment::Color;
        pc.selected
            .filter(|i| renders && *i < mask.point_colors.len())
            .map(|i| (m, i))
    }
    /// What Visualize Range shows: the mask, or `None` for the photo's own list, and the
    /// swatch in it.
    pub(in crate::app) fn visualized_range(&self) -> Option<(Option<usize>, usize)> {
        self.visualized_mask_swatch()
            .map(|(m, i)| (Some(m), i))
            .or_else(|| self.visualized_swatch().map(|i| (None, i)))
    }
    /// What the active tool draws into the rendered preview.
    pub(in crate::app) fn overlay(&self) -> crate::app::worker::Overlay {
        use crate::app::{
            develop::state::{AltView, Tool},
            worker::Overlay,
        };
        match self.view.alt_view {
            Some(AltView::Sharpening(view)) => return Overlay::Sharpening(view),
            Some(AltView::Threshold(side)) => {
                return Overlay::Threshold(side, self.hdr_threshold(side));
            }
            None => {}
        }
        match self.view.tool() {
            Tool::Remove | Tool::AiRetouch if self.view.retouch.visualize => {
                Overlay::Spots(self.view.retouch.threshold)
            }
            // It would cover what a held slider label or active slider drag shows,
            // the photo when toggling a mask's visibility eye, the colors its
            // eyedroppers pick from, or the range its Point Color selects.
            Tool::Mask
                if self.preview.peek.is_peeking()
                    || self.view.masking.hovered_eye()
                    || self.view.masking.dragging_slider()
                    || self.mask_eyedropper_out()
                    || self.visualized_mask_swatch().is_some()
                    || self.view.slider_keys.moving_mask() =>
            {
                Overlay::None
            }
            Tool::Mask => match self.view.masking.hovered().or(self
                .selected_mask()
                .filter(|_| self.mask_overlay_on() && !self.view.masking.focused_eye()))
            {
                Some(index) if index < self.core.document.edit.recipe().masks.len() => {
                    let masking = &self.view.masking;
                    let parts = self.core.document.edit.recipe().masks[index]
                        .components
                        .len();
                    Overlay::Mask {
                        index,
                        component: masking.hovered_part().filter(|c| *c < parts),
                        color: [230, 40, 40],
                        opacity: 0.5,
                    }
                }
                _ => Overlay::None,
            },
            _ => Overlay::None,
        }
    }
    /// The 1:1 region to render when zoomed to 100% or more, with a margin
    /// around the view; below 100% the whole photo is rendered at the zoomed
    /// size instead. See
    /// [`Zoom::render_region`](crate::app::view::navigator::Zoom::render_region).
    pub(in crate::app) fn region(&self) -> Option<[u32; 4]> {
        let recipe = self.effective_recipe();
        let im = self.effective_image_for(&recipe)?;
        self.region_in(&Geometry::new(&im, &recipe, 0))
    }
    /// The zoom in pixels of the effective image rather than of the full-size photo
    /// ([`Self::zoom_geometry`]): a RAW's half-size draft is drawn at twice the
    /// level, so it fills the view as the full-size image will.
    pub(in crate::app) fn render_zoom(&self) -> crate::app::view::navigator::Zoom {
        let mut zoom = self.view.zoom;
        let recipe = self.effective_recipe();
        if let (Some(im), Some(full)) = (self.effective_image_for(&recipe), self.zoom_geometry()) {
            let decoded = Geometry::new(&im, &recipe, 0);
            zoom.level *= full.width as f32 / decoded.width as f32;
        }
        zoom
    }
    /// The 1:1 region of a photo with geometry `g` that the view shows, as `region`.
    pub(in crate::app) fn region_in(&self, g: &Geometry) -> Option<[u32; 4]> {
        self.render_zoom().render_region(
            [self.view.viewport.x, self.view.viewport.y],
            g.width,
            g.height,
            self.preview.last_region,
        )
    }
    pub(in crate::app) fn schedule(&mut self) {
        self.schedule_render(Change::View);
    }
    /// Renders an edit. While a slider moves, each change starts a render; one of
    /// the same view already running finishes and shows on the way instead of being
    /// cancelled, or a GPU slower than the changes would show nothing until the
    /// slider stops.
    pub(in crate::app) fn schedule_edit(&mut self) {
        self.schedule_render(Change::Edit);
    }
    /// Renders the 100% region the view was panned to. As for an edit, a region
    /// of the same edit already running finishes and shows where it was, or a
    /// drag (on the minimap, where the photo moves fast) on a GPU slower than the
    /// frames would show no sharp pixels until it stops.
    pub(in crate::app) fn schedule_pan(&mut self) {
        self.schedule_render(Change::Pan);
    }
    fn schedule_render(&mut self, change: Change) {
        self.view.last_scheduled_view = (self.render_modes(), self.overlay());
        let image = self.core.document.full().cloned();
        if let Some(image) = image {
            // Rendering at the current zoom now, so any deferred pinch render is satisfied.
            self.view.pinch_render = None;
            self.yield_sides();
            self.yield_magnifier();
            let effective_recipe = self.effective_recipe();
            let effective_image = self
                .effective_image_for(&effective_recipe)
                .unwrap_or_else(|| image.clone());
            let geometry = Geometry::new(&effective_image, &effective_recipe, 0);
            let region = self.region_in(&geometry);
            self.preview.last_region = region;
            let RenderEdges { fit, max_edge } = self.render_edges(&geometry);
            self.preview.last_fit_edge = fit;
            // Visualize Range renders the selected swatch's selection instead of its
            // adjustment; never as the photo's thumbnail.
            let mut recipe = effective_recipe;
            let visualize = self.visualized_range().and_then(|(mask, i)| {
                let list = match mask {
                    Some(m) => &recipe.masks.get(m)?.point_colors,
                    None => &recipe.point_colors,
                };
                Some((mask, crate::model::point_color::visualize_range(list, i)?))
            });
            let visualizing = visualize.is_some();
            let overlay = self.overlay();
            let mask_overrides_sdr = self.mask_overrides_sdr(overlay, &recipe);
            let wants_thumbnail = region.is_none()
                && self.shows_library_edit()
                && !visualizing
                && !mask_overrides_sdr;
            // Defer the 640 px library thumbnail readback, UI texture upload and SQLite
            // preview store while a continuous drag/gesture is active, or while a mask
            // overlay overrides the HDR SDR rendition so it refreshes once the overlay
            // clears or Develop leaves the photo (`flush_deferred_library_thumbnail` /
            // `handoff_deferred_library_thumbnail`).
            let thumbnail_deferred = (wants_thumbnail
                && self.core.document.edit.current_gesture().is_some())
                || (region.is_none()
                    && self.shows_library_edit()
                    && !visualizing
                    && mask_overrides_sdr
                    && self.preview.library_thumbnail.as_ref()
                        != Some(self.core.document.edit.recipe()));
            if thumbnail_deferred {
                self.preview.deferred_library_thumbnail = true;
            }
            match visualize {
                Some((Some(m), list)) => recipe.masks[m].point_colors = list,
                Some((None, list)) => recipe.point_colors = list,
                None => {}
            }
            // A mask's overlay is read from the rendered pixels, and range masks select
            // from the rendition without the SDR rendition's sliders: while it shows,
            // the view renders without them, so it shows what the mask selects.
            if matches!(overlay, crate::app::worker::Overlay::Mask { .. }) {
                recipe.hdr.sdr = Default::default();
            }
            let view = crate::app::develop::state::RenderView {
                image: Arc::downgrade(&image),
                path: self.core.document.path.clone(),
                photo: self.core.document.catalog_photo,
                region,
                max_edge,
            };
            let last = self.preview.last_view.as_ref();
            // A running render of a slider's Alt view is no picture of the photo,
            // nor the reverse: only one showing the same kind of view may finish,
            // or Alt let go in a frame that pans would show the view after it ended.
            let same_kind = self.preview.pending.alt_view == overlay.replaces_photo();
            let let_finish = same_kind
                && match change {
                    Change::View => false,
                    Change::Edit => last.is_some_and(|v| v.same(&view)),
                    Change::Pan => {
                        last.is_some_and(|v| v.panned(&view))
                            && self.preview.pending.recipe.as_ref() == Some(&recipe)
                    }
                };
            self.preview.last_view = Some(view);
            let ai = self.shown_ai_source_for(&image, &recipe);
            let rendered_ai = match &ai {
                None => crate::app::develop::state::RenderedAi::None,
                Some(src) if src.is_upscale() || self.core.document.ai.is_complete() => {
                    crate::app::develop::state::RenderedAi::Complete
                }
                Some(_) => crate::app::develop::state::RenderedAi::Partial,
            };
            // `refresh_library_thumbnail` ignores partial AI Denoise renders, so
            // skip requesting a thumbnail until AI completes or fails.
            let thumbnail = wants_thumbnail
                && !thumbnail_deferred
                && rendered_ai != crate::app::develop::state::RenderedAi::Partial;
            let (id, cancel) = self.preview.start(
                let_finish,
                crate::app::develop::state::Pending {
                    full_size: !image.fast,
                    recipe: Some(recipe.clone()),
                    mode: region.map_or(
                        crate::app::develop::state::TextureMode::Whole,
                        crate::app::develop::state::TextureMode::Region,
                    ),
                    frame: [geometry.width, geometry.height],
                    crop: geometry.crop(),
                    ai: rendered_ai,
                    alt_view: overlay.replaces_photo(),
                    measures: overlay.measures(),
                    threshold_hdr: overlay.hdr_threshold(),
                    clipping: self.sdr_clipping(),
                },
            );
            self.preview.thumbnail_requested =
                (thumbnail && !overlay.replaces_photo()).then_some(id);
            self.request_ai_denoise(&image, &geometry, region);
            self.request_ai_upscale(&image);
            // After the view's edge and region above: what the HDR preview is due
            // for reads them.
            let hdr = self.hdr_job();
            self.preview.last_hdr = hdr;
            let measure_crop = self.measure_crop(&recipe);
            self.core.filters_render_gen = self.core.extensions.filters.generation();
            let filters = if visualizing {
                Arc::new(crate::develop::filters::ResolvedFilters::none())
            } else {
                self.core.extensions.filters.resolve(&recipe)
            };
            self.preview.submitted_filters =
                Some((id, self.core.filters_render_gen, filters.clone()));
            // A mask's overlay is read from the rendered pixels, and range masks select
            // from the HDR-off rendition without the SDR rendition's sliders: while it
            // shows, render HDR-off so the overlay shows what the mask selects.
            let sdr_rendition = if matches!(overlay, crate::app::worker::Overlay::Mask { .. }) {
                crate::model::hdr::SdrRenditionMode::HdrOff
            } else {
                self.core.session.sdr_rendition
            };
            self.preview
                .note_sdr_rendition(id, sdr_rendition, ai.clone());
            let replaced = self.core.renderer.submit(RenderJob {
                pane: crate::app::worker::Pane::After,
                max_edge,
                cancel,
                id,
                image,
                recipe,
                region,
                monitor: self.view.display_profile(),
                clipping: self.sdr_clipping(),
                navigator: !self.view.zoom.on || self.preview.navigator.is_none(),
                thumbnail,
                samples: self.wants_samples(),
                scope: self.view.vectorscope.shown,
                overlay,
                ai,
                hdr,
                measure_crop,
                drafts: self.core.session.draft_previews,
                filters,
                sdr_rendition,
            });
            if let Some(replaced) = replaced {
                self.preview.replaced(replaced);
            }
        }
        self.schedule_sides();
    }
    /// Whether an active mask overlay forces Develop to render without the
    /// edit's SDR rendition (so the mask overlay shows what range masks select),
    /// meaning the rendered pixels must not be stored as the photo's Library
    /// thumbnail.
    fn mask_overrides_sdr(&self, overlay: crate::app::worker::Overlay, recipe: &Recipe) -> bool {
        matches!(overlay, crate::app::worker::Overlay::Mask { .. })
            && recipe.hdr.is_active()
            && (self.core.session.sdr_rendition == crate::model::hdr::SdrRenditionMode::CameraRaw
                || recipe.hdr.sdr != Default::default())
    }
    /// Schedules a Fit thumbnail refresh after a continuous editing gesture ends if an
    /// earlier whole-photo render deferred its Library thumbnail while dragging.
    pub(in crate::app) fn flush_deferred_library_thumbnail(&mut self) {
        if !self.preview.deferred_library_thumbnail
            || self.core.document.edit.current_gesture().is_some()
        {
            return;
        }
        if self.preview.library_thumbnail.as_ref() == Some(self.core.document.edit.recipe()) {
            self.preview.deferred_library_thumbnail = false;
            return;
        }
        if self.preview.task.is_running() {
            return;
        }
        let overlay = self.overlay();
        if self.visualized_range().is_some()
            || overlay.replaces_photo()
            || self.mask_overrides_sdr(overlay, self.core.document.edit.recipe())
        {
            return;
        }
        if self.shows_library_edit() {
            if let Some(image) = self.core.document.full() {
                let recipe = self.core.document.edit.recipe();
                let partial_ai = self
                    .shown_ai_source_for(image, recipe)
                    .is_some_and(|src| src.is_denoise() && !self.core.document.ai.is_complete());
                if !partial_ai {
                    self.schedule();
                }
            }
            return;
        }
        // If the user zoomed in while a deferred Fit thumbnail was outstanding,
        // Develop no longer renders whole-photo Fit thumbnails; hand the settled
        // edit to Library's background preview worker instead.
        if self.view.zoom.on
            && !self.view.is(crate::app::develop::state::Tool::Crop)
            && self.core.document.path.is_some()
            && !self.view.compare.shows_before()
            && self.core.presets.preview.is_none()
            && !self.preview.peek.is_peeking()
        {
            self.handoff_deferred_library_thumbnail();
        }
    }
    /// Hands a deferred Library thumbnail off to Library's background preview
    /// worker when Develop is leaving the photo/module or cannot produce a Fit
    /// thumbnail itself (zoomed in, Before/After -> Library grid, GPU cache hit
    /// omitting thumbnail, or failed release render).
    pub(in crate::app) fn handoff_deferred_library_thumbnail(&mut self) {
        if !self.preview.deferred_library_thumbnail {
            return;
        }
        if self.preview.library_thumbnail.as_ref() == Some(self.core.document.edit.recipe()) {
            self.preview.deferred_library_thumbnail = false;
            return;
        }
        // `Library::render_edited` reads the original file path, so skip the
        // handoff for offline editable previews and keep the deferred flag
        // armed for when Develop next renders Fit from its decoded copy.
        if self.core.document.from.editable_preview().is_some() {
            return;
        }
        if let (Some(library), Some(id)) =
            (&mut self.core.library, self.core.document.catalog_photo)
        {
            let recipe = self.core.document.edit.recipe();
            library.render_edited(id, recipe);
            self.preview.library_thumbnail = Some(recipe.clone());
            self.preview.deferred_library_thumbnail = false;
        }
    }
    /// The long edge a Fit render of a photo with geometry `g` needs in the view,
    /// and the one to render at the current zoom.
    pub(in crate::app) fn render_edges(&self, g: &Geometry) -> RenderEdges {
        render_edges(&self.render_zoom(), self.view.viewport, g)
    }
    /// A CPU render: the whole photo, or a 100% region drawn over it, rendered
    /// with `orientation`.
    pub(in crate::app) fn set_pixels(
        &mut self,
        ctx: &egui::Context,
        region: bool,
        [w, h]: [u32; 2],
        data: &[u8],
        navigator: Option<image::RgbImage>,
        orientation: Option<Orientation>,
    ) {
        let image = egui::ColorImage::from_rgb([w as usize, h as usize], data);
        if region {
            Picture::upload(&mut self.preview.region, ctx, "photo region", image);
            self.preview.region_alt_view = false;
            self.preview.region_clipping = crate::rendered::ClipOverlay::NONE;
            oriented(&mut self.preview.region, orientation);
            // Zoomed in before the photo was decoded: the region is the live render.
            self.preview.stand_in = None;
            return;
        }
        // Zoomed in, a whole render still fills a minimap that has none,
        // e.g. after moving on to the next photo at the same zoom.
        if let Some(small) = navigator.filter(|_| self.fills_navigator()) {
            let small = egui::ColorImage::from_rgb(
                [small.width() as usize, small.height() as usize],
                small.as_raw(),
            );
            Picture::upload(&mut self.preview.navigator, ctx, "navigator", small);
            oriented(&mut self.preview.navigator, orientation);
        }
        Picture::upload(&mut self.preview.texture, ctx, "photo", image);
        oriented(&mut self.preview.texture, orientation);
        self.preview.texture_alt_view = false;
        self.preview.texture_clipping = crate::rendered::ClipOverlay::NONE;
        self.preview.shown_threshold_hdr = None;
        // A live render replaces the stored preview; the embedded JPEG sets this
        // again once shown.
        self.preview.embedded = false;
        self.preview.stand_in = None;
    }
    /// An 8-bit RGBA readback render (from [`crate::app::worker::PreviewSurface::ReadbackRgba8`]).
    pub(in crate::app) fn set_rgba_pixels(
        &mut self,
        ctx: &egui::Context,
        region: bool,
        [w, h]: [u32; 2],
        rgba: &[u8],
        orientation: Option<Orientation>,
    ) {
        let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba);
        if region {
            Picture::upload(&mut self.preview.region, ctx, "photo region", image);
            self.preview.region_alt_view = false;
            self.preview.region_clipping = crate::rendered::ClipOverlay::NONE;
            oriented(&mut self.preview.region, orientation);
            self.preview.stand_in = None;
            return;
        }
        Picture::upload(&mut self.preview.texture, ctx, "photo", image);
        oriented(&mut self.preview.texture, orientation);
        self.preview.texture_alt_view = false;
        self.preview.texture_clipping = crate::rendered::ClipOverlay::NONE;
        self.preview.shown_threshold_hdr = None;
        self.preview.embedded = false;
        self.preview.stand_in = None;
    }
    /// A GPU render backed by ref-counted [`crate::develop::gpu::TextureLease`]s,
    /// registered through the `egui` presentation adapter so each displayed
    /// [`Picture`] keeps its pooled texture pinned.
    pub(in crate::app) fn set_presented_lease(
        &mut self,
        region: bool,
        sdr: crate::develop::gpu::TextureLease,
        navigator: Option<crate::develop::gpu::TextureLease>,
        hdr: Option<crate::app::worker::GpuHdrLease>,
        orientation: Option<Orientation>,
    ) {
        let Some(sdr) = self.presentation.present_lease(sdr) else {
            return;
        };
        let hdr = hdr.and_then(|h| {
            let lease = self.presentation.present_lease(h.texture)?;
            Some(crate::app::develop::state::PresentedHdr::from_lease(
                lease,
                h.job.headroom,
                h.job.marks,
            ))
        });
        let mut picture = Some(Picture::presented_lease(sdr, hdr));
        oriented(&mut picture, orientation);
        if region {
            self.preview.region = picture;
            self.preview.region_alt_view = false;
            self.preview.region_clipping = crate::rendered::ClipOverlay::NONE;
            self.preview.stand_in = None;
            return;
        }
        if let Some(nav) = navigator.filter(|_| self.fills_navigator())
            && let Some(nav) = self.presentation.present_lease(nav)
        {
            self.preview.navigator = Some(Picture::presented_lease(nav, None));
            oriented(&mut self.preview.navigator, orientation);
        }
        self.preview.texture = picture;
        self.preview.texture_alt_view = false;
        self.preview.texture_clipping = crate::rendered::ClipOverlay::NONE;
        self.preview.shown_threshold_hdr = None;
        self.preview.embedded = false;
        self.preview.stand_in = None;
    }
    /// Whether a whole render's navigator replaces the minimap's picture: always
    /// at Fit, and zoomed in only when there is none.
    fn fills_navigator(&self) -> bool {
        !self.view.zoom.on || self.preview.navigator.is_none()
    }
    /// Left or Right in Develop: with `extend` (Shift) the filmstrip's selection
    /// runs from its anchor to the photo opened, as Shift+click does.
    /// A step that opens nothing leaves the selection as it was.
    pub(in crate::app) fn navigate_selecting(&mut self, delta: isize, extend: bool) {
        let from = self.core.document.catalog_photo;
        let Some(before) = self
            .core
            .library
            .as_ref()
            .filter(|_| extend)
            .map(|l| l.selection.clone())
        else {
            return self.navigate(delta);
        };
        let Some(anchor) = before.anchor.or(before.active).or(from) else {
            return self.navigate(delta);
        };
        // A step pressed while the last one loads goes back as far as it does,
        // while the selection is still the one the last one made.
        let chained = self
            .pending_step
            .as_ref()
            .filter(|s| Some(s.current) == from && s.load_id == self.core.document.load_id())
            .and_then(|s| self.shift_kept(s.shift.clone()))
            .map(|s| s.before);
        self.navigate(delta);
        let Some(open) = self
            .core
            .document
            .catalog_photo
            .filter(|&id| Some(id) != from)
        else {
            // Reopening the photo at the end made it the anchor.
            if let Some(library) = &mut self.core.library {
                library.selection = before;
            }
            return;
        };
        let shift = self.shift_to(anchor, chained.unwrap_or(before), open);
        // A refused photo moves the step on or back; the range follows it there.
        if let Some(step) = &mut self.pending_step
            && step.current == open
        {
            step.shift = shift;
        }
    }
    /// Selects the shown photos from `anchor` to `id`: the Shift step that
    /// made it, from the selection `before` it.
    pub(in crate::app) fn shift_to(
        &mut self,
        anchor: PhotoId,
        before: rawmakase_app::app::library::selection_state::Selection,
        id: PhotoId,
    ) -> Option<crate::app::ShiftStep> {
        let library = self.core.library.as_mut()?;
        library.select_range(anchor, id);
        Some(crate::app::ShiftStep {
            anchor,
            before,
            after: library.selection.clone(),
        })
    }
    /// `shift` while the selection is still the one it made; None once
    /// something else chose the photos meanwhile (Cmd+A, a click, a key in the
    /// grid).
    pub(in crate::app) fn shift_kept(
        &self,
        shift: Option<crate::app::ShiftStep>,
    ) -> Option<crate::app::ShiftStep> {
        let library = self.core.library.as_ref()?;
        shift.filter(|s| library.selection == s.after)
    }
    /// Puts back the selection from before `shift`, the step going back.
    pub(in crate::app) fn shift_back(&mut self, shift: Option<crate::app::ShiftStep>) {
        if let Some(shift) = shift
            && let Some(library) = &mut self.core.library
        {
            library.selection = shift.before;
        }
    }
    pub(in crate::app) fn navigate(&mut self, delta: isize) {
        let step = delta as i32;
        if let Some(id) = self.core.document.catalog_photo
            && let Some(next) = self.develop_step(id, step)
        {
            // Preserve the rollback destination across rapid arrow-key presses
            // (or an arrow press right after a Library open or filmstrip click)
            // while an intermediate photo is still loading asynchronously.
            let origin = self
                .pending_step
                .as_ref()
                .filter(|s| s.current == id && s.load_id == self.core.document.load_id())
                .map(|s| s.origin)
                .or_else(|| {
                    self.open_rollback
                        .as_ref()
                        .filter(|rb| {
                            rb.load_id == self.core.document.load_id()
                                && self.core.document.loading()
                        })
                        .map(|rb| rb.target)
                })
                .unwrap_or(crate::app::RollbackTarget::DevelopPhoto(id));
            let before_load = self.core.document.load_id();
            self.develop_catalog_photo(next);
            if self.core.document.load_id() != before_load
                && self.core.document.catalog_photo == Some(next)
                && self.core.document.loading()
            {
                self.open_rollback = None;
                self.pending_step = Some(crate::app::PendingStep {
                    origin,
                    direction: step,
                    current: next,
                    load_id: self.core.document.load_id(),
                    first_refusal: None,
                    shift: None,
                });
            }
        }
    }
    /// The photo `step` photos from `id` in the filmstrip that Develop can
    /// open, passing over the ones already known to be uneditable (offline
    /// without a usable editable preview, or previously probed HDR/animated/CMYK)
    /// without blocking the UI thread on filesystem I/O. If an unprobed
    /// candidate is later refused by the loader worker, [`Self::navigate`]
    /// advances past it asynchronously. With none in that direction, returns
    /// the first one so opening it says why it can't be.
    pub(in crate::app) fn develop_step(&mut self, id: PhotoId, step: i32) -> Option<PhotoId> {
        let library = self.core.library.as_mut()?;
        let first = library.navigate(id, step)?;
        let mut at = first;
        loop {
            let photo = library.photo(at)?.clone();
            if at == id || library.cached_develop_refusal(&photo).is_none() {
                return Some(at);
            }
            match library.navigate(at, step) {
                Some(next) if next != at => at = next,
                _ => return Some(first),
            }
        }
    }
}

/// The long edges a render of a photo with geometry `g` needs in a view of
/// `viewport` pixels at `zoom`.
pub(in crate::app) fn render_edges(
    zoom: &crate::app::view::navigator::Zoom,
    viewport: Vec2,
    g: &Geometry,
) -> RenderEdges {
    let fit = crate::develop::quality::fit_edge(
        g.width,
        g.height,
        [viewport.x as u32, viewport.y as u32],
    );
    let max_edge = if zoom.on && zoom.level < 1. {
        ((g.width.max(g.height) as f32 * zoom.level).round() as u32).max(1)
    } else {
        fit
    };
    RenderEdges { fit, max_edge }
}
/// The long edges of a render, from `Editor::render_edges`.
pub(in crate::app) struct RenderEdges {
    /// The view's Fit size.
    pub(in crate::app) fit: u32,
    /// What to render at the current zoom: Fit, or smaller zoomed out.
    pub(in crate::app) max_edge: u32,
}

#[cfg(test)]
#[path = "workflow_editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
#[path = "editable_preview_editor_tests.rs"]
mod editable_preview_editor_tests;

/// Records the orientation the picture in `slot` was rendered with.
fn oriented(slot: &mut Option<Picture>, orientation: Option<Orientation>) {
    if let Some(picture) = slot {
        picture.orientation = orientation;
    }
}
