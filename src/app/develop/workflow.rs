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

/// How saving the edit before closing ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Flushed {
    Saved,
    /// Not saved: the error is on the top bar.
    Failed,
    /// Still being saved when time ran out.
    Late,
}

/// Why the open photo's edit can't be saved: with no identity read when it
/// opened, there is nothing to check its file against.
const UNIDENTIFIED: &str = "the photo's file could not be read when it was opened";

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
        if self.activity.is_busy() {
            return;
        }
        if path.extension().is_some_and(|e| e == "rawmakase") {
            self.load_catalog(path, &self.context.clone());
        } else if path.extension().is_some_and(|e| e == "lrcat") {
            self.messages.warn(
                "Use Library → Import Lightroom catalog to select a new RAWmakase catalog destination",
            );
            self.module = Module::Library;
        }
    }
    pub(in crate::app) fn open_raw(&mut self, path: PathBuf, photo: Option<PhotoId>) {
        if self.load_raw(path, photo) {
            self.module = Module::Develop;
        }
    }
    /// Starts loading a RAW as the document, staying in the module shown:
    /// the Library's Loupe shows it through the same pipeline as Develop.
    /// False when work in progress or an unsaved edit prevents it.
    pub(in crate::app) fn load_raw(&mut self, path: PathBuf, photo: Option<PhotoId>) -> bool {
        if self.activity.is_busy() {
            return false;
        }
        if !self.flush() {
            return false;
        }
        // An offline catalog photo opens from its editable preview when the
        // Library says it can; one without a copy opens from its file, whose
        // load says it can't be read, and one whose copy can't stand in says why.
        let from = match photo {
            Some(id) if !path.is_file() => {
                let chosen = self
                    .library
                    .as_ref()
                    .and_then(|l| l.photo(id).map(|p| (l, p)))
                    .filter(|(_, p)| p.path == path)
                    .map(|(l, p)| l.develop_from(p, false));
                match chosen {
                    Some(Ok(from)) => from,
                    Some(Err(refusal @ crate::app::library::Refusal::Copy(_))) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        self.messages
                            .warn(format!("{name} can't be opened: {}", refusal.detail()));
                        return false;
                    }
                    _ => crate::app::worker::OpenedFrom::Original,
                }
            }
            _ => crate::app::worker::OpenedFrom::Original,
        };
        // The photo left, saved with another edit: its built previews follow it.
        if let Some(left) = self.document.catalog_photo
            && self.left_edited(left)
        {
            self.refresh_previews(&[left]);
        }
        let neighbour = photo.and_then(|id| self.neighbour_of(id));
        // Moving on cancels the previous photo's prefetch; this photo's waits
        // for its first full-size render (`start_neighbour_prefetch`).
        let ahead = photo.and_then(|id| self.prefetch_neighbour(id));
        self.neighbour_prefetch.open(ahead, self.session.demosaic);
        // The photo being left is Paste from Previous's source; opening the same photo
        // again (as a new demosaic setting does) leaves Previous as it was.
        let another =
            self.document.catalog_photo != photo || self.document.path.as_ref() != Some(&path);
        if another && let Some(settings) = self.current_settings() {
            self.previous_settings = Some(settings);
        }
        let (id, cancel) = self.document.open(photo);
        // The reference photo stays on screen from photo to photo, as
        // `clear_document` keeps its render; Before goes.
        self.preview.clear_document();
        self.presets.clear_document();
        self.looks.clear_document();
        self.view.next_document();
        self.selection.clear_document();
        self.ai_remove.clear_document();
        if let Some(photo) = photo {
            self.request_stand_ins(id, photo, neighbour);
        }
        // What failed for the photo left says nothing of this one.
        self.messages.settle(Topic::Load);
        self.messages.settle(Topic::Render);
        let text: String = if from.editable_preview().is_some() {
            "Reading editable preview…"
        } else if crate::storage::is_raw(&path) {
            "Reading RAW…"
        } else {
            "Reading photo…"
        }
        .into();
        self.messages.note(text);
        self.loader.submit(LoadJob {
            id,
            path,
            from,
            copies: self.core.copies.clone(),
            cancel,
            defaults: self.core.raw_defaults().clone(),
            demosaic: self.session.demosaic,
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
        if let Some(job) = self.neighbour_prefetch.take() {
            self.loader.prefetch(job);
        }
    }
    /// The photo to decode ahead of time while `id` is shown: the next one in
    /// the filmstrip, or the previous one after stepping back.
    pub(in crate::app) fn prefetch_neighbour(&self, id: PhotoId) -> Option<PathBuf> {
        let photo = self.library.as_ref()?.photo(self.neighbour_of(id)?)?;
        photo.path.is_file().then(|| photo.path.clone())
    }
    /// The photo next to `id` in the direction of travel.
    fn neighbour_of(&self, id: PhotoId) -> Option<PhotoId> {
        let library = self.library.as_ref()?;
        let step = match self.document.catalog_photo {
            Some(previous) if previous != id && library.navigate(previous, -1) == Some(id) => -1,
            _ => 1,
        };
        library.navigate(id, step).filter(|n| *n != id)
    }
    /// Saves a Copy Name or metadata field still being typed in the Library;
    /// false, with the error on the top bar, if it could not be saved.
    pub(in crate::app) fn commit_library_drafts(&mut self) -> bool {
        if let Some(library) = &mut self.library
            && let Err(e) = library.commit_drafts()
        {
            self.messages.fail(format!("Not saved: {e}"));
            return false;
        }
        true
    }
    /// Saves the edit now, after any background save in flight, and waits for Auto
    /// Sync to write every step to the other photos; false if either could not be
    /// done, when nothing that waits on it may go on.
    pub(in crate::app) fn flush(&mut self) -> bool {
        // A Sync may be writing the open photo: nothing is saved over it until it is
        // done (see `autosave`).
        if self.activity.holds_catalog_writes() {
            return false;
        }
        if !self.commit_library_drafts() {
            return false;
        }
        // A snapshot name still being typed, as leaving the photo any way commits it.
        self.commit_snapshot_rename();
        if let Some(completion) = self.core.autosave.wait() {
            self.background_saved(completion);
        }
        // A slider or histogram drag still held when the photo is left (Left or
        // Right with the button down) is a step of its own, saved with the rest;
        // Auto Sync takes it too.
        self.finish_gesture();
        let job = match self.start_save() {
            None => return self.settle_auto_sync(),
            Some(Err(())) => return false,
            Some(Ok(job)) => job,
        };
        let (to, edit) = (&job.to, &job.edit);
        let Some(l) = &mut self.library else {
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
        self.document.edit.finish_save(edit.ticket, result);
        match saved {
            Ok(p) => self.saved_to(&p),
            Err(e) => {
                self.messages
                    .fail_on(Topic::Save, format!("Edits not saved: {e}"));
                return false;
            }
        }
        self.settle_auto_sync()
    }
    /// Autosave: collects a finished background save and, once the edit
    /// has settled, starts the next.
    #[allow(dead_code)]
    pub(in crate::app) fn autosave(&mut self, _ctx: &egui::Context) {
        self.autosave_at(self.now());
    }
    /// [`Self::autosave`] evaluated at `now`.
    pub(in crate::app) fn autosave_at(&mut self, now: std::time::Instant) {
        if let Some(completion) = self.core.autosave.poll() {
            self.background_saved(completion);
        }
        // A Sync may be writing the open photo (a target, from the Library): what an
        // analysis landing meanwhile changed is not saved over it. The photo opens
        // again once the Sync is done, or saves then if it was not a target.
        if !self.document.edit.autosave_due_at(now)
            || self.core.autosave.busy()
            || self.activity.holds_catalog_writes()
        {
            return;
        }
        let Some(Ok(job)) = self.start_save() else {
            return;
        };
        let ticket = job.edit.ticket;
        // No saver thread: the save never started, and fails, so autosave
        // tries again if saving here can't either.
        if self.core.autosave.submit(job, &self.core.wake).is_err() {
            self.document
                .edit
                .finish_save(ticket, Err("the autosave thread could not start".into()));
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
        let to = match self.save_target()? {
            Ok(to) => to,
            Err(error) => {
                if !self.document.edit.fail_save(error.into()) {
                    return None;
                }
                self.messages
                    .fail_on(Topic::Save, format!("Edits not saved: {error}"));
                return Some(Err(()));
            }
        };
        let edit = self.document.edit.begin_save()?;
        Some(Ok(crate::app::develop::autosave::Job {
            to,
            edit,
            export: self.document.export.clone(),
        }))
    }
    /// Finishes save `ticket` as failed, for `error`, and says so.
    fn save_failed(&mut self, ticket: crate::edit_session::save_state::SaveTicket, error: String) {
        self.messages
            .fail_on(Topic::Save, format!("Edits not saved: {error}"));
        self.document.edit.finish_save(ticket, Err(error));
    }
    /// The catalog photo the edit belongs to, to save it to; `None` when it
    /// belongs to none. A file that could not be identified when it opened
    /// gets none: the edit can't be checked against it.
    fn save_target(&self) -> Option<Result<crate::app::develop::autosave::Target, &'static str>> {
        let raw = self.document.path.clone()?;
        let (Some(l), Some(photo)) = (&self.library, self.document.catalog_photo) else {
            return None;
        };
        let Some(source) = self.document.file.clone() else {
            return Some(Err(UNIDENTIFIED));
        };
        Some(Ok(crate::app::develop::autosave::Target {
            catalog: l.session.catalog().location().clone(),
            photo,
            raw,
            source,
            recorded: self
                .document
                .from
                .editable_preview()
                .map(|copy| copy.original.clone()),
        }))
    }
    /// Saves the edit as [`flush`](Self::flush) does, but on the autosave thread,
    /// giving up at `until`: a catalog on a stalled network share must not hold up
    /// closing. A save still running then goes on, and the edit stays unsaved.
    pub(in crate::app) fn flush_by(&mut self, until: Instant) -> Flushed {
        // Saved once a Sync, which may be writing the open photo, is done.
        if self.activity.holds_catalog_writes() {
            return Flushed::Late;
        }
        if !self.commit_library_drafts() {
            return Flushed::Failed;
        }
        self.commit_snapshot_rename();
        // A drag still held as the app closes is a step of its own.
        self.finish_gesture();
        // An edit closed without saving leaves the save in flight to finish alone.
        if self.document.edit.save_state().needs_save() {
            if let Some(completion) = self.core.autosave.wait_until(until) {
                self.background_saved(completion);
            }
            if self.core.autosave.busy() {
                return Flushed::Late;
            }
        }
        match self.start_save() {
            None => {}
            Some(Err(())) => return Flushed::Failed,
            Some(Ok(job)) => {
                let ticket = job.edit.ticket;
                // A saver lost since the last save is started again by a second
                // submit; saving here instead could stall as long as the catalog does.
                let submitted = self
                    .core
                    .autosave
                    .submit(job, &self.core.wake)
                    .or_else(|job| self.core.autosave.submit(*job, &self.core.wake));
                if submitted.is_err() {
                    self.save_failed(ticket, "the autosave thread could not start".into());
                    return Flushed::Failed;
                }
                if let Some(completion) = self.core.autosave.wait_until(until) {
                    self.background_saved(completion);
                }
                if self.core.autosave.busy() {
                    return Flushed::Late;
                }
                if self.document.edit.save_state().needs_save() {
                    return Flushed::Failed;
                }
            }
        }
        // Steps Auto Sync still has to write: closing waits for them (see
        // `work::WORK`).
        if self.auto_sync_busy() {
            return Flushed::Late;
        }
        Flushed::Saved
    }
    fn background_saved(&mut self, completion: crate::app::develop::autosave::Completion) {
        // Whether or not the document still takes the result, the catalog may
        // have the edit.
        if let Some((catalog, photo)) = self.core.autosave.take_written()
            && let Some(library) = &mut self.library
            && library.session.catalog().location() == &catalog
        {
            library.edits_written(&[photo]);
        }
        let saved = completion.into_result();
        let result = saved.as_ref().map(|_| ()).map_err(Clone::clone);
        let Some(ticket) = self.core.autosave.take_ticket() else {
            return;
        };
        if !self.document.edit.finish_save(ticket, result) {
            return;
        }
        match saved {
            Ok(p) => self.saved_to(&p),
            Err(e) => self
                .messages
                .fail_on(Topic::Save, format!("Edits not saved: {e}")),
        }
    }
    fn saved_to(&mut self, location: &CatalogLocation) {
        self.messages.settle(Topic::Save);
        let CatalogLocation::File(path) = location;
        self.messages.note(format!(
            "Saved {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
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
            .filter(|i| shown && *i < self.document.edit.recipe().point_colors.len())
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
                return Overlay::Threshold(side, self.hdr_threshold());
            }
            None => {}
        }
        match self.view.tool() {
            Tool::Remove | Tool::AiRetouch if self.view.retouch.visualize => {
                Overlay::Spots(self.view.retouch.threshold)
            }
            // It would cover what a held slider label shows.
            Tool::Mask if self.preview.peek.is_peeking() => Overlay::None,
            Tool::Mask => match self
                .view
                .masking
                .hovered()
                .or(self.selected_mask().filter(|_| self.view.masking.overlay))
            {
                Some(index) if index < self.document.edit.recipe().masks.len() => Overlay::Mask {
                    index,
                    color: [230, 40, 40],
                    opacity: 0.5,
                },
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
        let im = self.document.full()?;
        self.region_in(&Geometry::new(im, &self.effective_recipe(), 0))
    }
    /// The zoom in pixels of the decoded image rather than of the full-size photo
    /// ([`Self::zoom_geometry`]): a RAW's half-size draft is drawn at twice the
    /// level, so it fills the view as the full-size image will.
    pub(in crate::app) fn render_zoom(&self) -> crate::app::view::navigator::Zoom {
        let mut zoom = self.view.zoom;
        if let (Some(im), Some(full)) = (self.document.full(), self.zoom_geometry()) {
            let decoded = Geometry::new(im, &self.effective_recipe(), 0);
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
        let image = self.document.full().cloned();
        if let Some(image) = image {
            self.yield_sides();
            self.yield_magnifier();
            let region = self.region();
            self.preview.last_region = region;
            let geometry = Geometry::new(&image, &self.effective_recipe(), 0);
            let RenderEdges { fit, max_edge } = self.render_edges(&geometry);
            self.preview.last_fit_edge = fit;
            // Visualize Range renders the selected swatch's selection instead of its
            // adjustment; never as the photo's thumbnail.
            let mut recipe = self.effective_recipe();
            let visualize = self
                .visualized_swatch()
                .and_then(|i| crate::model::point_color::visualize_range(&recipe.point_colors, i));
            let thumbnail = region.is_none() && self.shows_library_edit() && visualize.is_none();
            if let Some(list) = visualize {
                recipe.point_colors = list;
            }
            // A mask's overlay is read from the rendered pixels, and range masks select
            // from the rendition without the SDR rendition's sliders: while it shows,
            // the view renders without them, so it shows what the mask selects.
            if matches!(self.overlay(), crate::app::worker::Overlay::Mask { .. }) {
                recipe.hdr.sdr = Default::default();
            }
            let view = crate::app::develop::state::RenderView {
                image: Arc::downgrade(&image),
                path: self.document.path.clone(),
                photo: self.document.catalog_photo,
                region,
                max_edge,
            };
            let last = self.preview.last_view.as_ref();
            let overlay = self.overlay();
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
            let ai = self.shown_ai_source(&image, &recipe.ai_denoise);
            let rendered_ai = match &ai {
                None => crate::app::develop::state::RenderedAi::None,
                Some(_) if self.document.ai.is_complete() => {
                    crate::app::develop::state::RenderedAi::Complete
                }
                Some(_) => crate::app::develop::state::RenderedAi::Partial,
            };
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
                    threshold_hdr: threshold_hdr(overlay),
                    clipping: self.sdr_clipping(),
                },
            );
            self.request_ai_denoise(&image, &geometry, region);
            // After the view's edge and region above: what the HDR preview is due
            // for reads them.
            let hdr = self.hdr_job();
            self.preview.last_hdr = hdr;
            let measure_crop = self.measure_crop(&recipe);
            let replaced = self.renderer.submit(RenderJob {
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
            });
            if let Some(replaced) = replaced {
                self.preview.replaced(replaced);
            }
        }
        self.schedule_sides();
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
            oriented(&mut self.preview.region, orientation);
            self.preview.stand_in = None;
            return;
        }
        Picture::upload(&mut self.preview.texture, ctx, "photo", image);
        oriented(&mut self.preview.texture, orientation);
        self.preview.texture_alt_view = false;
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
        let Some((id, size)) = self.presentation.present_lease(&sdr) else {
            return;
        };
        let hdr = hdr.and_then(|h| {
            let (id, size) = self.presentation.present_lease(&h.texture)?;
            Some(crate::app::develop::state::PresentedHdr::from_lease(
                id, size, h.headroom, h.marks, h.texture,
            ))
        });
        let mut picture = Some(Picture::presented_lease(id, size, sdr, hdr));
        oriented(&mut picture, orientation);
        if region {
            self.preview.region = picture;
            self.preview.region_alt_view = false;
            self.preview.stand_in = None;
            return;
        }
        if let Some(nav) = navigator.filter(|_| self.fills_navigator())
            && let Some((nav_id, nav_size)) = self.presentation.present_lease(&nav)
        {
            self.preview.navigator = Some(Picture::presented_lease(nav_id, nav_size, nav, None));
            oriented(&mut self.preview.navigator, orientation);
        }
        self.preview.texture = picture;
        self.preview.texture_alt_view = false;
        self.preview.embedded = false;
        self.preview.stand_in = None;
    }
    /// Whether a whole render's navigator replaces the minimap's picture: always
    /// at Fit, and zoomed in only when there is none.
    fn fills_navigator(&self) -> bool {
        !self.view.zoom.on || self.preview.navigator.is_none()
    }
    pub(in crate::app) fn navigate(&mut self, delta: isize) {
        if let Some(id) = self.document.catalog_photo
            && let Some(next) = self.develop_step(id, delta as i32)
        {
            self.develop_catalog_photo(next);
        }
    }
    /// The photo `step` photos from `id` in the filmstrip that Develop can
    /// open, passing over the ones it can't (offline without a usable editable
    /// preview, HDR, animated, CMYK):
    /// stopping on them would leave every photo beyond out of reach of the
    /// arrow keys. With none in that direction, the first one, so opening it
    /// says why it can't be.
    pub(in crate::app) fn develop_step(&self, id: PhotoId, step: i32) -> Option<PhotoId> {
        let library = self.library.as_ref()?;
        let first = library.navigate(id, step)?;
        let mut at = first;
        loop {
            let photo = library.photo(at)?;
            // An offline photo without a copy recorded is passed over by its file
            // alone, as before; only the others ask the catalog.
            let online = photo.path.is_file();
            if at == id
                || ((online || library.editable_preview(at).is_some())
                    && library.develop_from(photo, online).is_ok())
            {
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

/// The end and judgment of `overlay`, if it is a slider's threshold view of the HDR
/// master.
pub(in crate::app) fn threshold_hdr(
    overlay: crate::app::worker::Overlay,
) -> Option<(crate::rendered::ClipSide, crate::develop::HdrThreshold)> {
    match overlay {
        crate::app::worker::Overlay::Threshold(side, Some(hdr)) => Some((side, hdr)),
        _ => None,
    }
}
