use crate::app::Editor;
use crate::app::Module;
use crate::app::develop::before_after::{self, Side};
use crate::app::develop::sample_points::Shown;
use crate::app::develop::state::{Orientation, TextureMode, Tool};
use crate::app::develop::tools::crop_drag::{
    ClickLimits, CropDrag, CropTurn, Grip, Handle, grip_at, grip_cursor,
};
use crate::app::develop::tools::crop_tool::{Attention, Guide, MIN_RULER, Ruler};
use crate::app::develop::tools::overlay;
use crate::app::ui::design::{Tone, radius, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::view::navigator;
use crate::develop::{self, Geometry};
use crate::edit_session::{crop, straighten};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// The crop of the photo the camera's embedded JPEG of `size` shows: the whole
/// frame, or the camera's aspect-ratio crop when the JPEG is nearer that ratio, as
/// a Sony shot at 16:9 embeds a 16:9 JPEG of its 3:2 sensor (#1256). Read from
/// the photo's metadata `m`, so the JPEG is placed before anything is decoded.
fn embedded_frame(
    m: &crate::camera_data::Metadata,
    size: Vec2,
    target: Option<crate::model::orientation::Orientation>,
) -> [f32; 4] {
    let whole = [0., 0., 1., 1.];
    let Some(camera) = m.camera_crop else {
        return whole;
    };
    let mut frame = crate::model::image_frame::ImageFrame::for_metadata(m);
    if let Some(target) = target {
        frame.turns = target.turns;
        frame.mirrored = target.mirrored;
    }
    let camera = frame.rect_from_unrotated(camera);
    let off = |[l, t, r, b]: [f32; 4]| {
        (frame.aspect() * (r - l) / (b - t) / (size.x / size.y))
            .ln()
            .abs()
    };
    if off(camera) < off(whole) {
        camera
    } else {
        whole
    }
}

/// How long, in seconds, a pinch rests before the level it reached renders.
const PINCH_REST: f64 = 0.12;

/// Insets `area` by `pad` on each side without ever collapsing it.
fn inset_stage(area: Rect, pad: f32) -> Rect {
    let pad = pad.clamp(0., (area.width().min(area.height()) - 1.).max(0.) / 2.);
    area.shrink(pad)
}

/// A preview Develop draws while the open photo loads, before its first
/// render ([`Editor::loading_placeholder`]) or before its full-size decode,
/// for the parked loupe to enlarge in its place.
#[derive(Clone, Copy)]
pub(in crate::app) struct Placeholder {
    pub(in crate::app) texture: egui::TextureId,
    /// The preview's size, in its own pixels.
    pub(in crate::app) shape: Vec2,
    /// Where it is drawn.
    pub(in crate::app) at: Rect,
    /// The part of `at` the viewport shows: a camera preview of the whole
    /// frame is cut to the edit's crop, and the view to its pane.
    pub(in crate::app) seen: Rect,
    /// Where the photo is drawn once its pixels come: `at` cut to the
    /// edit's crop.
    pub(in crate::app) photo: Rect,
    /// Whether it is the stored render of the photo's edit
    /// ([`crate::app::develop::state::PreviewState::stand_in`]) rather than the
    /// Library's preview.
    pub(in crate::app) stored: bool,
}
impl Editor {
    /// Constrains the crop to [`Self::crop_constraint`]; a Free crop is left as it is.
    pub(in crate::app) fn fit_aspect(&mut self) {
        if let Some(crop) = self.fitted_crop() {
            self.change_edit(None, |r| r.crop = crop);
        }
    }
    /// The crop [`Self::fit_aspect`] makes, when it changes it.
    fn fitted_crop(&self) -> Option<[f32; 4]> {
        let ratio = self.crop_constraint()?;
        crop::fit(self.core.document.edit.recipe().crop, ratio)
    }
    /// The remembered crop [`Self::read_aspect`] will apply before the next
    /// committed edit, without mutating the recipe or view state.
    pub(in crate::app) fn pending_remembered_crop(&self) -> Option<[f32; 4]> {
        if !self.view.is(Tool::Crop) || self.view.aspect_read {
            return None;
        }
        let photo = self.crop_frame()?;
        let c = self.core.document.edit.recipe().crop;
        let free = self.view.chosen_aspect == crop::FREE;
        if c == [0., 0., 1., 1.] && self.view.remember_aspect && !self.view.aspect_carried && !free
        {
            let ratio = crop::constraint(self.view.chosen_aspect, photo.into())?;
            let fitted = crop::fit(c, ratio)?;
            return (fitted != c).then_some(fitted);
        }
        None
    }
    /// Opening the Crop tool shows the photo's own aspect, as Lightroom does,
    /// rather than the last photo's: Original at the photo's ratio, a preset it
    /// matches, or else its exact ratio as Custom. With [`ViewState::remember_aspect`]
    /// on, opening the tool on an uncropped photo instead crops it to the aspect last
    /// chosen from the menu, as an edit of its own recorded before any frame or
    /// command that follows. A photo the tool stayed open onto, moving through photos
    /// or loaded again, is only read, never cropped: browsing edits nothing. With Free
    /// chosen the aspect stays unlocked, whatever the crop.
    ///
    /// [`ViewState::remember_aspect`]: crate::app::develop::state::ViewState::remember_aspect
    pub(in crate::app) fn read_aspect(&mut self) -> bool {
        if !self.view.is(Tool::Crop) || self.view.aspect_read {
            return false;
        }
        let Some(photo) = self.crop_frame() else {
            return false;
        };
        self.view.aspect_read = true;
        let c = self.core.document.edit.recipe().crop;
        // Free is the padlock open: reading a photo names its ratio in the menu but
        // never locks it, as Lightroom's open padlock stays open when Crop opens again
        // on its Custom crop.
        let free = self.view.chosen_aspect == crop::FREE;
        if c == [0., 0., 1., 1.] && self.view.remember_aspect && !self.view.aspect_carried && !free
        {
            self.view.aspect = self.view.chosen_aspect;
            if let Some(crop) = self.fitted_crop()
                && crop != c
            {
                // A drag still held (R pressed mid-drag) is a step of its own first.
                self.finish_gesture();
                self.core.document.edit.change(None, |r| r.crop = crop);
                return true;
            }
            return false;
        }
        self.view.aspect = if free {
            crop::FREE
        } else {
            crop::aspect_shown(c, photo.into())
        };
        false
    }
    /// What Develop's minimap shows: the photo, and the part in view, at any
    /// zoom (the 100% region the renderer draws exists only from 100% up).
    pub(in crate::app) fn navigator_view(&self) -> (Option<navigator::Photo>, Option<[f32; 4]>) {
        let shown = self.zoom_geometry().and_then(|g| {
            let size = [g.width as f32, g.height as f32];
            self.view
                .zoom
                .shown([self.view.viewport.x, self.view.viewport.y], size)
        });
        // Until a whole render makes one (none while zoomed in), the
        // Library's preview stands in. One from before a turn is drawn turned,
        // as the photo is.
        let now = Orientation::of(&self.effective_recipe());
        let turns = |then: Option<Orientation>| then.and_then(|t| t.turns_to(now)).unwrap_or(0);
        let photo = match &self.preview.navigator {
            Some(p) => Some(navigator::Photo::turned(
                p.id(),
                p.size_vec2(),
                turns(p.orientation),
            )),
            None => self.library_host_ref().and_then(|l| {
                let id = self.core.document.catalog_photo?;
                let t = l.thumbnail(id)?;
                let then = if l.has_edited_thumbnail(id) {
                    self.preview.opened_orientation
                } else {
                    let photo = l.photo(id)?;
                    match photo
                        .orientation
                        .filter(|_| l.cache.thumbnail_turn(photo).is_some())
                    {
                        Some(target) => self.core.document.metadata.as_ref().map(|m| {
                            let mut r = Default::default();
                            crate::edits::orient(&mut r, m, Some(target));
                            Orientation::of(&r)
                        }),
                        None => Some(Orientation::of(&Default::default())),
                    }
                };
                Some(navigator::Photo::turned(t.id(), t.size_vec2(), turns(then)))
            }),
        };
        (photo, shown)
    }
    /// A point of the edit chosen on the minimap: zoomed in there.
    pub(in crate::app) fn inspect(&mut self, at: [f32; 2]) {
        self.view.glide_to(at, self.core.document.catalog_photo);
        if self.view.is(Tool::Crop) {
            self.view.set_tool(Tool::None);
        }
    }
    /// Why the placeholder shows no photo when nothing is still coming: the photo
    /// couldn't be opened, or its render failed with nothing left to show, while no
    /// other render runs and no full-size decode is still to replace a half-size
    /// one. `None` while it is opening.
    pub(in crate::app) fn placeholder_failure(&self) -> Option<&'static str> {
        if self.core.document.failed.is_some() {
            Some("Couldn't open this photo")
        } else if self.preview.failed
            && !self.preview.task.is_running()
            // An original's half-size draft has its full-size decode still to come;
            // a photo opened from its editable preview has nothing larger.
            && (self.core.document.full().is_none() || self.core.document.largest().is_some())
        {
            Some("Couldn't show this photo")
        } else {
            None
        }
    }
    /// Before the first image arrives: the Library preview of the photo being
    /// opened with a spinner, or without one if it could not be opened, or a
    /// hint when nothing is open. The preview drawn, which the parked loupe
    /// shows enlarged meanwhile.
    fn loading_placeholder(&self, ui: &mut egui::Ui, area: Rect) -> Option<Placeholder> {
        let palette = theme::palette(ui.ctx());
        // A photo counts as opening until its first render arrives, even after
        // the decode has finished; only an empty document shows the hint.
        let opening = self.core.document.loading()
            || self.core.document.catalog_photo.is_some()
            || self.core.document.path.is_some();
        if !opening {
            crate::app::shell::lights::light(ui.ctx(), area);
            let empty = self
                .core
                .library
                .as_ref()
                .is_none_or(|l| l.session.photos().is_empty());
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                if empty {
                    "Add photos in the Library to start editing"
                } else {
                    "Pick a photo in the Library to edit it"
                },
                egui::FontId::proportional(text::TITLE),
                crate::app::view::backdrop::text(self.view.backdrop, &palette, Tone::FAINT),
            );
            return None;
        }
        // The stored Standard preview, else the Library's.
        let thumb = self
            .preview
            .stand_in
            .as_ref()
            .map(|p| (p.id(), p.size_vec2()))
            .or_else(|| {
                let host = self.library_host_ref()?;
                let t = self
                    .core
                    .document
                    .catalog_photo
                    .and_then(|id| host.thumbnail(id))?;
                Some((t.id(), t.size_vec2()))
            });
        // Zoomed in, the preview is enlarged to the zoom level, as the photo will
        // show; while the photo's size is still unknown, nothing is drawn rather
        // than the preview at Fit. A photo that couldn't be opened, with no size
        // to come, shows it at Fit.
        let opening = self.core.document.failed.is_none();
        let at = match (self.view.zoom.on, self.zoom_geometry()) {
            (true, Some(g)) => Some(self.photo_rect(area, &g, ui.ctx().pixels_per_point())),
            (true, None) if opening => None,
            _ => thumb.map(|(_, size)| {
                let k = (area.width() / size.x).min(area.height() / size.y);
                Rect::from_center_size(area.center(), size * k)
            }),
        };
        // Lights Out keeps lit where the photo will show: the preview's
        // place, or the whole view until there is a preview to size it.
        let lit = match (thumb, at) {
            (Some(_), Some(at)) => at.intersect(area),
            _ => area,
        };
        let drawn = thumb.zip(at).map(|((texture, shape), at)| Placeholder {
            texture,
            shape,
            at,
            seen: at.intersect(area).intersect(ui.clip_rect()),
            photo: at,
            stored: self.preview.stand_in.is_some(),
        });
        if let (Some((texture, _)), Some(at)) = (thumb, at) {
            ui.painter().with_clip_rect(area).image(
                texture,
                at,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                Color32::WHITE,
            );
        }
        crate::app::shell::lights::light(ui.ctx(), lit);
        const STAND_IN_LOADING_BADGE_DELAY: std::time::Duration =
            std::time::Duration::from_millis(500);
        let failure = self.placeholder_failure();
        if failure.is_none()
            && drawn.is_some_and(|p| p.stored)
            && let Some(elapsed) = self.core.document.load_elapsed()
            && elapsed < STAND_IN_LOADING_BADGE_DELAY
        {
            ui.ctx()
                .request_repaint_after(STAND_IN_LOADING_BADGE_DELAY - elapsed);
            return drawn;
        }
        let badge = Rect::from_center_size(
            Pos2::new(area.center().x, area.bottom() - 36.),
            Vec2::new(170., 30.),
        );
        ui.painter()
            .rect_filled(badge, 15., Color32::from_black_alpha(170));
        if let Some(failure) = failure {
            ui.painter().text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                failure,
                egui::FontId::proportional(text::LABEL),
                palette.tone(Tone::TEXT),
            );
            return drawn;
        }
        let spinner =
            Rect::from_center_size(badge.left_center() + Vec2::new(20., 0.), Vec2::splat(14.));
        crate::app::ui::widgets::paint_spinner(ui, spinner, None);
        ui.painter().text(
            badge.left_center() + Vec2::new(36., 0.),
            egui::Align2::LEFT_CENTER,
            "Loading photo…",
            egui::FontId::proportional(text::LABEL),
            palette.tone(Tone::TEXT),
        );
        drawn
    }
    /// Sets an explicit zoom level (menu pick, `Cmd+0`, `Cmd+1`); 0 means Fit.
    pub(in crate::app) fn set_zoom(&mut self, level: f32) {
        self.view.zoom.set(level);
        self.after_zoom_change();
    }
    /// Sets a zoom level chosen by stepping (`Cmd+-`/`Cmd+=`) or dragging the
    /// slider; levels below `fit` preserve the prior click-to-zoom level.
    pub(in crate::app) fn set_zoom_transient(&mut self, level: f32, fit: Option<f32>) {
        match fit {
            Some(fit) => self.view.zoom.set_transient(level, fit),
            None => self.view.zoom.set(level),
        }
        self.after_zoom_change();
    }
    /// Toggles between Fit and the click-to-zoom level (`Z`, `Space`).
    pub(in crate::app) fn toggle_zoom(&mut self) {
        if self.view.zoom.on {
            self.set_zoom(0.);
        } else {
            self.set_zoom(self.view.zoom.level);
        }
    }
    fn after_zoom_change(&mut self) {
        // Rendered now, so not again when a pinch before it rests.
        self.view.pinch_render = None;
        self.sync_loupe_stored_mode();
        // A photo shown by the Loupe's own viewer zooms on its own; the
        // document behind it is not rendered again.
        if self.core.module == Module::Library
            && let Some(library) = self.core.library.as_ref()
            && library.loupe_open()
        {
            match library.loupe_develops() {
                None => return,
                Some(id) if self.core.document.catalog_photo != Some(id) => return,
                Some(_) => {}
            }
        }
        if self.view.zoom.on
            && self.view.is(Tool::Crop)
            && !self
                .fit_level()
                .is_some_and(|fit| self.view.zoom.level <= fit * (1. + 1e-3))
        {
            self.view.set_tool(Tool::None);
        }
        self.schedule();
    }
    /// The geometry of the open photo at its full size, which zoom levels count
    /// pixels of: a RAW's half-size draft, shown while the full-size decode runs,
    /// and the camera's preview before either are placed at the size the
    /// full-size image has, so a zoomed view keeps its level from photo to photo.
    /// From the metadata until the full-size image is decoded; None until the
    /// metadata is read. An editable preview, with nothing larger to come, counts
    /// its own pixels.
    pub(in crate::app) fn zoom_geometry(&self) -> Option<Geometry> {
        let recipe = self.effective_recipe();
        match (
            self.effective_image_for(&recipe),
            &self.core.document.metadata,
        ) {
            (Some(im), Some(m)) if im.fast && !self.core.document.opened_from_copy() => {
                Some(Geometry::for_metadata(m, &recipe))
            }
            (Some(im), _) => Some(Geometry::new(&im, &recipe, 0)),
            (None, Some(m)) => Some(Geometry::for_metadata(m, &recipe)),
            (None, None) => None,
        }
    }
    /// The level the photo shown fits the view at: Develop's photo, or a JPEG,
    /// TIFF or PNG in the Library's Loupe. None until its size is known.
    pub(in crate::app) fn fit_level(&self) -> Option<f32> {
        let raster = self.core.module == Module::Library
            && self
                .core
                .library
                .as_ref()
                .is_some_and(|l| l.loupe_open() && l.loupe_develops().is_none());
        if raster {
            return self.library_host_ref()?.loupe_fit();
        }
        let g = self.zoom_geometry()?;
        Some((self.view.viewport.x / g.width as f32).min(self.view.viewport.y / g.height as f32))
    }
    /// Cmd/Ctrl = and −: zoom in or out by a constant factor, stopping at 100% and
    /// Fit (see `navigator::stepped`).
    pub(in crate::app) fn step_zoom(&mut self, direction: i32) {
        // Not known until the image is decoded: no step until then.
        let Some(fit) = self.fit_level() else {
            return;
        };
        let current = if self.view.zoom.on {
            self.view.zoom.level
        } else {
            fit
        };
        let next = navigator::stepped(current, fit, direction > 0);
        self.set_zoom_transient(next, Some(fit));
    }
    /// Screen rectangle of the whole photo for the current zoom: see `Zoom::photo_rect`.
    fn photo_rect(&self, area: Rect, g: &Geometry, ppp: f32) -> Rect {
        let size = [g.width as f32, g.height as f32];
        navigator::rect_from_plain(self.view.zoom.photo_rect(
            navigator::rect_to_plain(area),
            size,
            ppp,
        ))
    }
    pub(in crate::app) fn viewport_ui(&mut self, ui: &mut egui::Ui) -> egui::Response {
        self.viewport_ui_in(ui, 0.)
    }
    /// Draws Develop's photo viewport over the full available area, inset by
    /// `margin` points around the photo stage while keeping the outer margin
    /// (inside the panels' edge-resize rim) interactive for the backdrop menu
    /// and Crop's turn drags.
    pub(in crate::app) fn viewport_ui_in(
        &mut self,
        ui: &mut egui::Ui,
        margin: f32,
    ) -> egui::Response {
        let (outer, rim) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let backdrop =
            crate::app::view::backdrop::fill(self.view.backdrop, &theme::palette(ui.ctx()));
        ui.painter().rect_filled(outer, 0., backdrop);
        self.view.magnifier.note_backdrop(ui, outer, backdrop);
        let whole = if margin > 0. {
            inset_stage(outer, margin)
        } else {
            outer
        };
        // Keep the outer margin click-only for the backdrop menu so neighboring
        // side panels keep their edge-resize drags and non-Crop tools never
        // receive outer-margin clicks, drags, or hovers. While Crop is open,
        // expand the interactive stage into that margin (strictly inside the
        // side panels' horizontal resize-grab strip) so turn drags work around
        // uncropped photos too.
        if margin > 0. {
            let rim_click = ui.interact(outer, rim.id.with("rim"), Sense::click());
            self.backdrop_menu(&rim_click);
        }
        let interactive = if margin > 0. && self.view.is(Tool::Crop) {
            let grab = ui.style().interaction.resize_grab_radius_side;
            let px = 1. / ui.ctx().pixels_per_point().max(1.);
            let pad = (grab + px)
                .min(margin)
                .clamp(0., (outer.width() - 1.).max(0.) / 2.);
            outer.shrink2(Vec2::new(pad, 0.))
        } else {
            whole
        };
        let response = ui.interact(interactive, rim.id.with("stage"), Sense::click_and_drag());
        // As in Lightroom, a right click around the photo chooses the backdrop.
        // On the photo too while no tool is open: nothing else takes it there,
        // and the margin alone is a small target.
        let on_photo = response
            .interact_pointer_pos()
            .zip(self.view.shown_rect)
            .is_some_and(|(pos, photo)| photo.contains(pos));
        self.backdrop_menu_if(&response, self.view.is(Tool::None) || !on_photo);
        if self.core.module == Module::Develop
            && self.view.compare == before_after::Compare::CameraThumbnail
        {
            self.view.viewport_rect = Some(whole);
            // The edit isn't drawn, so nothing else would end its zoom's ease.
            self.view.zoom_anim = None;
            self.camera_thumbnail_ui(ui, whole);
            // No lens over the camera's thumbnail, and no cue in its place.
            if self.view.magnifier.on && (response.hovered() || response.dragged()) {
                crate::app::view::magnifier::hide_cue(ui.ctx());
            }
            if self.view.magnifier.on && self.view.is(Tool::None) {
                self.magnifier_ui(ui, whole, None);
            }
            self.reference_sample_points(ui);
            // The reference's panel beside it renders as beside the edit.
            if self.two_up() {
                self.schedule_sides();
            }
            self.render_progress_ui(ui, whole);
            return response;
        }
        // The edit's side of the viewport; all of it unless Before shows beside it.
        let panes = before_after::panes(self.view.compare, whole);
        self.view.viewport_rect = Some(panes.after.clip);
        let area = panes.after.area;
        let available = area.size();
        let ppp = ui.ctx().pixels_per_point();
        self.view.viewport = available * ppp;
        if let Some(fit) = self.fit_level() {
            self.view.last_fit = Some(fit);
            // If Crop is open and the photo became larger than the view
            // (opening Crop on a cropped photo, showing panels, shrinking the
            // window, rotating, or stepping to a larger photo), return to Fit
            // so the crop frame stays visible and editable.
            if self.view.is(Tool::Crop)
                && self.view.zoom.on
                && self.view.zoom.level > fit * (1. + 1e-3)
            {
                self.view.zoom.fit();
            }
        }
        if let Some(at) = self.view.pinch_render {
            let left = at - ui.input(|i| i.time);
            if !left.is_finite() || left <= 0. {
                self.after_zoom_change();
            } else {
                // egui may draw a delayed repaint a little early: ask again.
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
        }
        if !self.view.zoom.on {
            let recipe = self.effective_recipe();
            if let Some(im) = self.effective_image_for(&recipe) {
                let g = Geometry::new(&im, &recipe, 0);
                let edge = crate::develop::quality::fit_edge(
                    g.width,
                    g.height,
                    [self.view.viewport.x as u32, self.view.viewport.y as u32],
                );
                if edge != self.preview.last_fit_edge {
                    self.schedule();
                }
            }
        }
        // Before's own size can need a new render when the edit's does not, e.g. a
        // Transform of its own; each side renders only when its job changes. Not
        // while a pinch goes on, as for the edit.
        if self.two_up() && self.view.pinch_render.is_none() {
            self.schedule_sides();
        }
        let region_texture = match self.preview.mode {
            TextureMode::Region(_) => self.preview.region.clone(),
            TextureMode::Whole => None,
        };
        // The stored preview outranks the embedded JPEG until the first render.
        // Zoomed in, the camera's JPEG, which a photo on a network volume can
        // bring before its size is read, waits for that rather than show at Fit.
        let sized = !self.view.zoom.on || self.zoom_geometry().is_some();
        let shown = (!self.preview.standing_in() && sized)
            .then(|| self.preview.texture.clone().or(region_texture.clone()))
            .flatten();
        let Some(texture) = shown else {
            let stand_in = self.loading_placeholder(ui, whole);
            // The reference's points still work while the photo loads.
            self.reference_sample_points(ui);
            // The parked loupe stays where it was, as the photo it shows loads,
            // and its glass stays empty, with no spinner, where the photo
            // couldn't be opened or shown.
            if self.view.magnifier.on && self.view.is(Tool::None) {
                let failed = self.placeholder_failure().is_some();
                self.magnifier_waiting_ui(ui, whole, failed, stand_in);
            }
            // What shows beside the photo can render before it has a picture.
            self.render_progress_ui(ui, panes.after.clip);
            return response;
        };
        // The edit as shown this frame, read once: it copies the whole recipe.
        let recipe = self.effective_recipe();
        let geometry = self
            .effective_image_for(&recipe)
            .map(|im| Geometry::new(&im, &recipe, 0));
        let zoomed = self.zoom_geometry();
        self.view
            .glide_pan(ui.ctx(), self.core.document.catalog_photo);
        // `rect` is where the whole (cropped) photo sits on screen. The last whole-photo
        // render always fills it, and a 100% region is drawn over its part of it, so
        // zooming and panning scale images that are already there instead of showing
        // a stale region alone until the next render lands.
        let now = ui.input(|i| i.time);
        let target = match (&zoomed, &geometry) {
            // At Fit, the photo is laid out from the image its render is sized
            // from, so it is drawn at the render's size: a half-size decode,
            // cropped, can round to another shape than the photo's own size does.
            (Some(_), Some(g)) if !self.view.zoom.on => self.photo_rect(area, g, ppp),
            (Some(g), _) => self.photo_rect(area, g, ppp),
            (None, _) => {
                let size = texture.size_vec2();
                let k = (available.x / size.x).min(available.y / size.y);
                Rect::from_center_size(area.center(), size * k)
            }
        };
        let key = (self.view.zoom.on, self.view.zoom.level);
        if key != self.view.zoom_key {
            self.view.zoom_key = key;
            self.schedule();
            if let Some(from) = self.view.shown_rect {
                self.view.zoom_anim = Some((now, from));
            }
        }
        let rect = match self.view.zoom_anim {
            Some((_, from)) => {
                let t = self.view.zoom_eased(now);
                let ease = 1. - (1. - t).powi(3);
                if t >= 1. {
                    self.view.zoom_anim = None;
                } else {
                    ui.ctx().request_repaint();
                }
                Rect::from_min_max(
                    from.min.lerp(target.min, ease),
                    from.max.lerp(target.max, ease),
                )
            }
            // At rest the photo sits on whole screen pixels. Drawn between pixels,
            // linear filtering averages each pair of neighbours: a Fit centred in a
            // view with an odd number of pixels to spare would look soft, and at
            // 1.5x scaling, where a pointer step is a pixel and a half, a slow drag
            // would soften every other frame.
            None => {
                let snap = |v: f32| (v * ppp).round() / ppp;
                target.translate(Pos2::new(snap(target.min.x), snap(target.min.y)) - target.min)
            }
        };
        self.view.shown_rect = Some(rect);
        crate::app::shell::lights::light(ui.ctx(), rect.intersect(panes.after.clip));
        let region_rect = match self.preview.mode {
            TextureMode::Region(region) => Some(before_after::region_on(
                rect,
                self.preview.region_frame,
                region,
            )),
            TextureMode::Whole => None,
        };
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        let painter = ui.painter().with_clip_rect(panes.after.clip);
        // The GPU's HDR master presented with a picture shows over it while the master
        // is due at that headroom; the CPU's renders where there is none.
        let due = self.hdr_preview_due();
        let gpu_hdr = |picture: &crate::app::develop::state::Picture| {
            gpu_hdr_for(Some(picture), due.as_ref().ok()).map(|h| h.id)
        };
        let gpu_job = |picture: &crate::app::develop::state::Picture| {
            gpu_hdr_for(Some(picture), due.as_ref().ok()).map(|h| h.job())
        };
        // A turn changes the shown aspect before the render for it lands: the old
        // render is drawn turned with it, its crop turned as `turn` turns it, and
        // a 100% region rendered before the turn waits for one rendered after it.
        let shown = Orientation::of(&recipe);
        let turns = (!self.preview.embedded)
            .then(|| texture.orientation?.turns_to(shown))
            .flatten()
            .unwrap_or(0);
        // A turn holds back a region rendered before it, a turn and a flip
        // together included; a change of flips alone is drawn as before.
        let region_then = region_texture.as_ref().and_then(|r| r.orientation);
        let region_turned = region_then.is_some_and(|then| then.turns % 4 != shown.turns % 4);
        let region_turns = region_then
            .and_then(|then| then.turns_to(shown))
            .unwrap_or(0);
        let mut gpu_whole = None;
        // The preview drawn upright and where, for the parked loupe to
        // enlarge until the full-size image is decoded.
        let mut shown_preview = None;
        // Whether the whole render can stand in for the current Crop frame, upright or
        // turned to the current angle.
        let mut whole_crop_ready = false;
        if self.preview.texture.is_some() {
            let hdr = gpu_hdr(&texture);
            gpu_whole = gpu_job(&texture);
            // Opening or leaving the Crop tool changes the crop before the render for
            // it lands: the old render goes where its crop sits, clipped to the new one.
            let now = zoomed.as_ref().map_or(recipe.crop, |g| g.crop());
            let metadata = (self.core.document.metadata.as_ref())
                .or_else(|| self.core.document.full().map(|im| &im.metadata));
            let then = match (self.preview.embedded, metadata) {
                (true, Some(m)) => {
                    let target = self
                        .core
                        .document
                        .catalog_photo
                        .and_then(|id| self.core.library.as_ref()?.photo(id)?.orientation);
                    Some(embedded_frame(m, texture.size_vec2(), target))
                }
                _ => self
                    .preview
                    .crop
                    .map(|c| crate::model::orientation::turned_crop(c, turns)),
            };
            let (at, clipped) = match then {
                Some(then) if then != now && zoomed.is_some() => {
                    let size = rect.size() / Vec2::new(now[2] - now[0], now[3] - now[1]);
                    let whole = rect.min - Vec2::new(now[0], now[1]) * size;
                    let at = Rect::from_min_max(
                        whole + Vec2::new(then[0], then[1]) * size,
                        whole + Vec2::new(then[2], then[3]) * size,
                    );
                    (at, painter.with_clip_rect(panes.after.clip.intersect(rect)))
                }
                _ => (rect, painter.clone()),
            };
            // In the Crop tool, the whole frame rendered at another Straighten angle is
            // drawn turned to this one until the render for it lands, so a turn follows
            // the pointer rather than jumping from render to render. Only a render of the
            // photo turned and flipped as shown: a flip turns Straighten the other way.
            let whole = [0., 0., 1., 1.];
            let whole_angle = self.preview.straighten.filter(|_| {
                self.view.is(Tool::Crop)
                    && texture.orientation == Some(shown)
                    && !self.preview.embedded
                    && self.preview.crop == Some(whole)
                    && now == whole
            });
            whole_crop_ready = whole_angle.is_some();
            match whole_angle.filter(|then| *then != recipe.straighten) {
                Some(from) => {
                    let clipped = painter.with_clip_rect(panes.after.clip.intersect(rect));
                    for id in std::iter::once(texture.id()).chain(hdr) {
                        clipped.add(straightened_image(id, rect, from, recipe.straighten));
                    }
                }
                None => {
                    for id in std::iter::once(texture.id()).chain(hdr) {
                        clipped.add(turned_image(id, at, turns));
                    }
                    if turns == 0 {
                        shown_preview = Some(Placeholder {
                            texture: texture.id(),
                            shape: texture.size_vec2(),
                            at,
                            seen: at.intersect(clipped.clip_rect()),
                            photo: rect,
                            stored: false,
                        });
                    }
                }
            }
        }
        // Whether a region was drawn, turned or not, the GPU's master over it or not:
        // what lies under the HDR overlay there (`Editor::cpu_overlay_needed`).
        let mut region_drawn = false;
        // A region rendered before a turn (and no flip), with no whole render to
        // show instead, is drawn turned where it now sits until the one for the
        // turn lands.
        if let (Some(region), Some(at), true, None) = (
            &region_texture,
            region_rect,
            region_turns != 0,
            self.preview.texture.as_ref(),
        ) {
            let n = [
                (at.left() - rect.left()) / rect.width(),
                (at.top() - rect.top()) / rect.height(),
                (at.right() - rect.left()) / rect.width(),
                (at.bottom() - rect.top()) / rect.height(),
            ];
            let n = crate::model::orientation::turned_crop(n, region_turns);
            let turned = Rect::from_min_max(
                rect.min + Vec2::new(n[0], n[1]) * rect.size(),
                rect.min + Vec2::new(n[2], n[3]) * rect.size(),
            );
            painter.add(turned_image(region.id(), turned, region_turns));
            region_drawn = true;
        }
        let mut gpu_region = None;
        // Nor over the whole render shown in Crop, while the region was rendered at
        // another angle: it would hide the turn (including when turning back to the whole
        // render's own angle). Below Fit, Crop renders only regions, so one at the angle
        // shown is what ends the hold.
        let region_held = region_turned
            || (whole_crop_ready && self.preview.region_straighten != Some(recipe.straighten));
        if let (Some(region), Some(at), false) = (&region_texture, region_rect, region_held) {
            let hdr = gpu_hdr(region);
            gpu_region = gpu_job(region);
            region_drawn = true;
            for id in std::iter::once(region.id()).chain(hdr) {
                painter.image(id, at, uv, Color32::WHITE);
            }
        }
        if let Some(g) = &geometry {
            let gpu = GpuHdr {
                whole: gpu_whole,
                region: gpu_region,
                region_drawn,
                cpu_master: false,
            };
            let cpu_master = self.hdr_preview_ui(&painter, rect, g, due, None, gpu);
            self.hdr_overlay_ui(&painter, rect, g, GpuHdr { cpu_master, ..gpu });
        }
        if self.view.compare.renders_before_alone() {
            before_after::caption(ui, self.view.backdrop, rect, panes.after, "Before");
        }
        self.develop_info_overlay(ui, panes.after.clip);
        // A click or drag on Before acts where the same point is on the edit.
        let before_rect = self.before_pane_ui(ui, &panes, rect);
        if let (Some(before), Some(pane)) = (before_rect, panes.before) {
            crate::app::shell::lights::light(ui.ctx(), before.intersect(pane.clip));
        }
        let on_after = |pos: Pos2| match (before_rect, panes.before) {
            (Some(before), Some(pane))
                if pane.clip.contains(pos) && !panes.after.clip.contains(pos) =>
            {
                before_after::to_after(pos, before, rect)
            }
            _ => pos,
        };
        // A tool that owns the pointer (spots, brushes, gradients) takes drags and
        // clicks; the hand tool pans only when no tool claims them.
        // The wheel over the photo sizes the brush, spot or red eye circle, before the
        // tool draws it; not over Before, which can't be edited.
        // Not while Space holds the Hand tool, which hides the brush.
        let hand_held = ui.input(|i| i.key_down(egui::Key::Space));
        if !self.view.compare.shows_before()
            && !hand_held
            && response.hovered()
            && ui.rect_contains_pointer(rect)
            && self.tool_has_size()
        {
            let scrolls = ui.input(crate::app::develop::tools::brush_scroll::Scroll::read);
            for scroll in &scrolls {
                self.scroll_tool_size(*scroll);
            }
            // The panel's Size and Feather were drawn before this; show the new ones.
            if !scrolls.is_empty() {
                ui.ctx().request_repaint();
            }
        }
        // Zoomed in, the minimap shows where, as Lightroom's Navigator does.
        let on_minimap = self.view.zoom.on && self.develop_minimap(ui, panes.after.clip);
        // Tools draw on the edit's side only.
        let clip = ui.clip_rect();
        ui.set_clip_rect(clip.intersect(panes.after.clip));
        let tool_overlay = self.tool_overlay(ui, &response, rect, area);
        ui.set_clip_rect(clip);
        let tool_owns_pointer = if tool_overlay {
            self.sample_points_let_go(ui);
            true
        } else {
            let edit = Shown {
                photo: rect,
                clip: panes.after.clip,
            };
            let reference = self.reference.drawn.clone();
            self.sample_points_ui(
                ui,
                Some((&response, edit)),
                reference.as_ref().map(|d| (&d.response, d.shown)),
            )
        };
        let zoomed_in = self.view.zoom.on
            && (rect.width() > area.width() + 0.5 || rect.height() > area.height() + 0.5);
        // Holding Space pans while an eyedropper is open, as in Lightroom.
        let space = ui.input(|i| i.key_down(egui::Key::Space));
        // Nor while the tool keeps the pointer (a spent press).
        let picking =
            self.view.picks_color() && !space && !self.view.compare.shows_before() && !tool_overlay;
        let hand = !tool_owns_pointer && (!self.view.picks_color() || space);
        // Pan by the photo under the pointer (`under`), clamping to the edit's
        // destination rect (`target`) so panning mid-ease or over a smaller
        // Before pane never recenters the edit, while over a larger Before pane
        // Before can still reach its own edges.
        let pan_over = |zoom: &mut navigator::Zoom, delta: Vec2, under: Rect, on_before: bool| {
            let under_size = under.size();
            let target_size = target.size();
            if under_size.x > 0. && under_size.y > 0. {
                let clamp_size = if on_before {
                    target_size.max(under_size)
                } else {
                    target_size
                };
                let scaled = [
                    delta.x * clamp_size.x / under_size.x,
                    delta.y * clamp_size.y / under_size.y,
                ];
                zoom.pan_by(scaled, clamp_size.into(), area.size().into());
            }
        };
        if zoomed_in && hand && response.dragged() && !on_minimap && !self.view.is(Tool::Crop) {
            let delta = ui.input(|i| i.pointer.delta());
            // Moved by the photo under the hand: Before's when the drag is on it.
            let on_before = response
                .interact_pointer_pos()
                .is_some_and(|p| on_after(p) != p);
            let dragged = before_rect.filter(|_| on_before).unwrap_or(rect);
            self.view.glide = None;
            pan_over(&mut self.view.zoom, delta, dragged, on_before);
        }
        // The magnifier over the edit, Before/After and Reference View at any
        // zoom, in Develop or the Library's Loupe, when no tool owns the
        // pointer. A lens that follows the pointer also stays off the minimap
        // and away while a drag pans; a parked one stays where it is.
        let lens_free = self.view.zoom_anim.is_none() && self.view.is(Tool::None);
        let follows = self.view.magnifier.follows();
        let lens =
            self.view.magnifier.on && lens_free && !(follows && (response.dragged() || on_minimap));
        // Two fingers on a trackpad (or a mouse wheel) pan a zoomed-in photo,
        // unless the wheel sizes the open brush, spot or red eye circle, or the
        // magnifier's level under the lens; with Space held for the Hand tool
        // they pan then too.
        let pointer_down = ui.input(|i| i.pointer.any_down());
        let over_lens = lens
            && follows
            && self.core.document.largest().is_some()
            && response.hover_pos().is_some_and(|p| {
                // The lens shows over the canvas around the photos too, and
                // the gap between Before and After.
                panes
                    .before
                    .map_or(panes.after.clip, |b| panes.after.clip.union(b.clip))
                    .contains(p)
            });
        let sizes_tool = !self.view.compare.shows_before()
            && !hand_held
            && (self.view.retouching()
                || self.view.is(Tool::RedEye)
                || (self.view.is(Tool::Mask) && self.mask_brush_shown()));
        let scrolled = navigator::scroll_pan(ui, &response, over_lens);
        if zoomed_in
            && scrolled != Vec2::ZERO
            && !on_minimap
            && !sizes_tool
            && !self.view.is(Tool::Crop)
        {
            let on_before = response.hover_pos().is_some_and(|p| on_after(p) != p);
            let under = before_rect.filter(|_| on_before).unwrap_or(rect);
            self.view.glide = None;
            pan_over(&mut self.view.zoom, scrolled, under, on_before);
        }
        // A pinch, or Ctrl+wheel (Cmd+wheel on a Mac) as in Lightroom's Loupe,
        // zooms about the pointer. egui folds both into `zoom_delta`, and Windows
        // precision touchpads send their pinches as Ctrl+wheel. Not in Crop,
        // which needs the whole photo in view and would close.
        let pinched = ui.input(egui::InputState::zoom_delta);
        if pinched != 1.
            && response.hovered()
            && !on_minimap
            && !pointer_down
            && !self.view.is(Tool::Crop)
            && let (Some(fit), Some(g)) = (self.fit_level(), zoomed.as_ref())
        {
            let at = response.hover_pos().map_or(area.center(), on_after);
            let size = [g.width as f32, g.height as f32];
            if self.view.zoom.pinch(
                pinched,
                at.into(),
                navigator::rect_to_plain(rect),
                navigator::rect_to_plain(area),
                size,
                ppp,
                fit,
            ) {
                // Followed as it goes, as the slider is: no glide from level to level.
                self.view.zoom_key = (self.view.zoom.on, self.view.zoom.level);
                self.view.zoom_anim = None;
                self.view.glide = None;
                let now = ui.input(|i| i.time);
                self.view.pinch_render = Some(now + PINCH_REST);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(PINCH_REST));
            }
        }
        if response.hovered() && hand && !self.view.is(Tool::Crop) {
            ui.ctx().set_cursor_icon(if zoomed_in {
                if response.dragged() {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                }
            } else if !self.view.zoom.on
                && self
                    .fit_level()
                    .is_some_and(|fit| self.view.zoom.level < fit * (1. - 1e-3))
            {
                egui::CursorIcon::ZoomOut
            } else {
                egui::CursorIcon::ZoomIn
            });
        }
        // Where the view keeps the pointer for something else, the cue beside
        // the pointer stays away too.
        if lens {
            self.magnifier_ui(
                ui,
                whole,
                Some(crate::app::view::magnifier::DevelopViewport {
                    panes,
                    rect,
                    before_rect,
                    hover: response.hover_pos(),
                    hovered: response.hovered(),
                    dragged: response.dragged(),
                    on_minimap,
                    shown: shown_preview,
                }),
            );
        } else if self.view.magnifier.on
            && (!lens_free || response.dragged())
            && (response.hovered() || response.dragged())
        {
            crate::app::view::magnifier::hide_cue(ui.ctx());
        }
        // Lightroom: a click zooms in keeping the clicked point under the
        // pointer; the next click returns to Fit.
        // The second click of a double-click is not another toggle; a spent
        // press's release, which egui counts, is no first click.
        if response.clicked()
            && !self.view.masking.spent.repeated_click(&response)
            && !crate::app::ui::widgets::context_clicked(&response)
            && hand
            && !on_minimap
            && !self.view.is(Tool::Crop)
            && let Some(pos) = response.interact_pointer_pos().map(on_after)
            && rect.contains(pos)
        {
            match &zoomed {
                Some(g) => {
                    let size = [g.width as f32, g.height as f32];
                    self.view.zoom.toggle_at(
                        [pos.x, pos.y],
                        navigator::rect_to_plain(rect),
                        navigator::rect_to_plain(area),
                        size,
                        ppp,
                    );
                }
                None if self.view.zoom.on => self.view.zoom.fit(),
                None => self.view.zoom.on = true,
            }
            self.after_zoom_change();
        }
        // The RGB readout follows the pointer over the photo being edited, not over
        // Before (alone or beside it) or the reference, nor in the Library's Loupe.
        let edit_shown = self.core.module == Module::Develop && !self.view.compare.before_only();
        let hover = response
            .hover_pos()
            .filter(|p| edit_shown && panes.after.clip.contains(*p));
        // Not over pixels rendered for another crop, which sit elsewhere until the
        // render for this one lands.
        let fit = self.samples_fit(&recipe);
        let hover = hover.filter(|_| fit);
        self.update_readout(hover, rect, region_rect);
        if self.wants_samples() {
            // The loupe and the readout read the shown pixels, which renders keep only
            // while they are wanted. While a pinch is waiting to render, the deferred
            // render will bring the samples with it.
            if self.preview.ask_for_samples() && self.view.pinch_render.is_none() {
                self.schedule();
            }
        } else {
            self.preview.stop_asking_for_samples();
        }
        if self.view.picks_color()
            && let Some(pos) = response.hover_pos()
            && rect.contains(pos)
        {
            self.white_balance_loupe(ui, pos, rect, region_rect, area, fit);
        }
        if self.view.is(Tool::WhiteBalance)
            && picking
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && rect.contains(pos)
            && let Some(im) = self.core.document.full().cloned()
        {
            let u = (pos.x - rect.left()) / rect.width();
            let v = (pos.y - rect.top()) / rect.height();
            let gains = develop::neutral_pick(&im, self.core.document.edit.recipe(), u, v);
            self.change_edit(None, |recipe| {
                recipe.pick_white_balance(gains, &im.metadata);
                recipe.auto_white_balance = None;
            });
            self.view.set_tool(Tool::None);
        }
        // A mask's own White Balance selector leaves Masking open.
        if self.light_pick_mask().is_some()
            && picking
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && rect.contains(pos)
        {
            let u = (pos.x - rect.left()) / rect.width();
            let v = (pos.y - rect.top()) / rect.height();
            self.pick_mask_light(u, v);
        }
        // The film base picker reads the decoded scan, which every photo shown has.
        if self.view.is(Tool::FilmBase)
            && picking
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && rect.contains(pos)
        {
            let u = (pos.x - rect.left()) / rect.width();
            let v = (pos.y - rect.top()) / rect.height();
            self.pick_film_base(u, v);
        }
        // Point Color's dropper, the photo's or a mask's, adds a swatch of the color under
        // the pointer and selects it; the top bar says why when it can't. The preview must show the
        // settings the sample is taken with, or the clicked color isn't the one sampled.
        if (self.view.is(Tool::PointColor) || self.point_color_pick_mask().is_some())
            && picking
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && rect.contains(pos)
        {
            // And the final render, not a reduced draft of it.
            if self.preview.samples_recipe.as_ref() == Some(&self.effective_recipe())
                && !self.preview.task.is_running()
            {
                let u = (pos.x - rect.left()) / rect.width();
                let v = (pos.y - rect.top()) / rect.height();
                self.start_point_color_sample(u, v);
            } else {
                self.core
                    .messages
                    .warn("Wait for the preview to update, then pick again");
            }
        }
        // Before shows the unedited photo, so picking there would edit what is not shown.
        if self.view.is(Tool::Defringe)
            && picking
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && rect.contains(pos)
        {
            // The samples must come from the settings the pick is mapped through.
            let current = self.preview.samples_recipe.as_ref() == Some(&self.effective_recipe())
                && self.core.document.full().is_some();
            match self
                .shown_color(pos, rect, region_rect, fit)
                .filter(|_| current)
            {
                Some(rgb) => {
                    let picked = self.change_edit(None, |r| develop::pick_fringe(r, rgb));
                    match picked {
                        Some(_) => self.view.set_tool(Tool::None),
                        None => {
                            self.core.messages.warn(
                                "Cannot set the fringe color: click a purple or green fringe",
                            );
                        }
                    }
                }
                None => self
                    .core
                    .messages
                    .warn("Wait for the preview to update, then pick again"),
            }
        }
        if self.view.is(Tool::Crop) && !zoomed_in && self.core.document.full().is_some() {
            let c = self.core.document.edit.recipe().crop;
            let cr = Rect::from_min_max(
                Pos2::new(
                    rect.left() + c[0] * rect.width(),
                    rect.top() + c[1] * rect.height(),
                ),
                Pos2::new(
                    rect.left() + c[2] * rect.width(),
                    rect.top() + c[3] * rect.height(),
                ),
            );
            let mut crop_scene = crate::app::develop::tools::overlay_scene::OverlayScene::new();
            crop_scene.push_crop_frame(
                crate::app::develop::tools::overlay_scene::Rect2::from_min_max(
                    [rect.min.x, rect.min.y],
                    [rect.max.x, rect.max.y],
                ),
                crate::app::develop::tools::overlay_scene::Rect2::from_min_max(
                    [cr.min.x, cr.min.y],
                    [cr.max.x, cr.max.y],
                ),
            );
            overlay::paint_scene(ui.painter(), &crop_scene);
            self.crop_guides_ui(ui, cr, rect);
            let on_screen = [cr.left(), cr.top(), cr.right(), cr.bottom()];
            // What a press takes, or what the drag holds: before the drag starts, what is
            // under the press, which it will take. While the Straighten ruler is armed
            // or Cmd is held (with no drag already under way), no crop grip is offered.
            let ruler_ready = self.view.ruler == Ruler::Armed || ui.input(|i| i.modifiers.command);
            let held = response.is_pointer_button_down_on();
            let grip = if held && self.view.crop_turn.is_some() {
                Some(Grip::Turn)
            } else if let Some(drag) = self.view.crop_drag.filter(|_| held) {
                Some(drag.handle().map_or(Grip::Move, Grip::Handle))
            } else if ruler_ready || matches!(self.view.ruler, Ruler::Drawing { .. }) {
                None
            } else if held {
                ui.input(|i| i.pointer.press_origin())
                    .filter(|p| interactive.contains(*p))
                    .map(|p| grip_at(on_screen, p))
            } else {
                response
                    .hover_pos()
                    .filter(|p| interactive.contains(*p))
                    .map(|p| grip_at(on_screen, p))
            };
            let active = grip.and_then(Grip::handle);
            for h in Handle::ALL {
                overlay::handle(ui.painter(), h.on(on_screen).into(), Some(h) == active);
            }
            if let Some(grip) = grip {
                ui.ctx().set_cursor_icon(grip_cursor(grip, held));
            }
            // The ruler's crosshair, set after the grip's pointer, wins.
            let ruling = self.straighten_ruler(ui, &response, rect);
            let ratio = self.crop_constraint();
            // Shift keeps a free crop's ratio; a locked crop already keeps its own.
            let (alt, shift) =
                ui.input(|i| (i.modifiers.alt, i.modifiers.shift && ratio.is_none()));
            if !ruling
                && !ruler_ready
                && response.drag_started()
                && let Some(p) = ui
                    .input(|i| i.pointer.press_origin())
                    .or_else(|| response.interact_pointer_pos())
                    .filter(|p| interactive.contains(*p))
            {
                // What is under the press, not under the pointer once it has moved far
                // enough to start a drag: a quick flick would otherwise miss a handle.
                match grip_at(on_screen, p) {
                    Grip::Turn => {
                        let angle = self.core.document.edit.recipe().straighten;
                        let turn = CropTurn::new(c, angle, rect.center().into(), p.into());
                        self.view.crop_turn = Some(turn);
                        self.view.crop_drag = None;
                    }
                    grip => {
                        self.view.crop_drag = Some(CropDrag::new(c, grip.handle(), alt, shift));
                        self.view.crop_turn = None;
                    }
                }
            }
            let pointer = response.interact_pointer_pos();
            if !ruling && response.dragged() {
                if let Some(turn) = self.view.crop_turn.as_mut()
                    && let Some(p) = pointer
                {
                    let (angle, crop) = turn.follow(p.into(), rect.size().into());
                    let cur = self.core.document.edit.recipe();
                    if angle != cur.straighten || crop != cur.crop {
                        let step = straighten::ruler_step(angle);
                        self.edit_gesture(
                            crate::app::develop::gestures::id::CROP_DRAG,
                            crate::app::develop::gestures::HoldKind::Pointer,
                            Some(step),
                            |r| {
                                crate::model::edit::change_setting(
                                    r,
                                    crate::model::params::ParameterId::Straighten,
                                    None,
                                    |r| {
                                        r.straighten = angle;
                                        r.crop = crop;
                                    },
                                );
                            },
                        );
                    }
                } else if let Some(drag) = self.view.crop_drag.as_mut() {
                    let moved = response.total_drag_delta().unwrap_or_default();
                    drag.follow_modifiers(alt, shift, c, moved.into());
                    let drag = *drag;
                    let next_crop = drag.crop(moved.into(), rect.size().into(), ratio);
                    self.edit_gesture(
                        crate::app::develop::gestures::id::CROP_DRAG,
                        crate::app::develop::gestures::HoldKind::Pointer,
                        None,
                        |r| r.crop = next_crop,
                    );
                }
            }
            if held
                && self.view.crop_turn.is_some()
                && let Some(p) = pointer
            {
                let angle = self.core.document.edit.recipe().straighten;
                overlay::readout(ui.painter(), p, outer, &format!("{angle:+.2}°"));
            }
            if response.drag_stopped() {
                self.view.crop_drag = None;
                self.view.crop_turn = None;
                self.release_gesture(crate::app::develop::gestures::id::CROP_DRAG);
            }
            // As in Lightroom, a double-click inside the crop applies it, as Enter
            // does. Not on a handle or a side, nor outside the crop where a drag turns
            // the photo, nor while the Straighten ruler is ready. The clicks are counted
            // here (`CropClicks`): a frame clicks when egui says the photo was clicked
            // with the primary button, by the frame's only release, with no spent press
            // (`tool_overlay`), let go where nothing is drawn over the photo: egui gives
            // a click to what is under the pointer as the frame ends, which a move after
            // the release changes. Another button's release parts two clicks. A busy
            // frame that brings several releases clicks nothing: which of them was the
            // photo's, egui does not say.
            let buttons: Vec<(bool, Pos2)> = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::PointerButton { pos, pressed, .. } => Some((*pressed, *pos)),
                        _ => None,
                    })
                    .collect()
            });
            let mut applies = false;
            // A press alone is counted at its release.
            if buttons.iter().any(|(pressed, _)| !pressed) {
                let mut releases = buttons.iter().filter(|(pressed, _)| !pressed);
                let release = releases.next().filter(|_| releases.next().is_none());
                let click = release
                    .filter(|_| {
                        !tool_overlay
                            && !ruling
                            && !ruler_ready
                            && response.clicked_by(egui::PointerButton::Primary)
                    })
                    .map(|&(_, pos)| pos)
                    .filter(|&pos| {
                        grip_at(on_screen, pos) == Grip::Move
                            && ui
                                .ctx()
                                .layer_id_at(pos)
                                .is_none_or(|layer| layer == response.layer_id)
                    })
                    .map(|pos| (pos, ui.input(|i| i.time)));
                applies = self
                    .view
                    .crop_clicks
                    .follow(click, ClickLimits::of(ui.ctx()));
            }
            // The system has no pointer for turning: it is drawn on an unclipped overlay
            // layer so it stays visible near viewport edges and when a drag sweeps across
            // adjacent panels, unless the ruler's crosshair took its place.
            if grip == Some(Grip::Turn)
                && ui.ctx().output(|o| o.cursor_icon) == egui::CursorIcon::None
                && let Some(p) = response.hover_pos().or(pointer)
            {
                let painter = ui.ctx().layer_painter(egui::LayerId::new(
                    egui::Order::Tooltip,
                    egui::Id::new("crop-turn-cursor"),
                ));
                overlay::turn_cursor(&painter, p, rect.center());
            }
            if applies {
                self.view.set_tool(Tool::None);
            }
        }
        if self.view.zoom.on
            && self.view.pinch_render.is_none()
            && self.region() != self.preview.last_region
        {
            self.schedule_pan();
        }
        self.render_progress_ui(ui, panes.after.clip);
        response
    }
    /// A thin moving bar along the top of the photo's view while a render runs, of the
    /// edit or of what shows with it (Before, the reference photo, the magnifier), with
    /// reduced previews off: the last full render stays until the next is ready, and
    /// nothing else says that one is coming.
    fn render_progress_ui(&mut self, ui: &egui::Ui, view: Rect) {
        if self.core.session.draft_previews || !self.preview.rendering() {
            self.preview.busy_since = None;
            return;
        }
        let now = ui.input(|i| i.time);
        let waited = now - *self.preview.busy_since.get_or_insert(now);
        if waited < BUSY_DELAY {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(BUSY_DELAY - waited));
            return;
        }
        let track = Rect::from_min_size(view.min, Vec2::new(view.width(), 3.));
        let length = track.width() * 0.2;
        let at = ((waited - BUSY_DELAY) / 1.2).fract() as f32;
        let left = track.left() - length + at * (track.width() + length);
        let painter = ui.painter().with_clip_rect(track);
        painter.rect_filled(track, 0., Color32::from_black_alpha(120));
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(left, track.top()),
                Vec2::new(length, track.height()),
            ),
            0.,
            theme::palette(ui.ctx()).edited_dot(),
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
    /// The crop guide overlay over the crop at `crop` on screen, when it shows: always;
    /// with the pointer over the photo (`photo`), while something is dragged or just after the
    /// overlay, its orientation or when it shows changes; or never. The Straighten ruler and a
    /// turn of the photo show a grid.
    fn crop_guides_ui(&self, ui: &egui::Ui, crop: Rect, photo: Rect) {
        let drawing = matches!(self.view.ruler, Ruler::Drawing { .. });
        let since_change = self.view.crop_guides_changed.map(|at| at.elapsed());
        let attention = Attention::of(
            drawing || self.view.crop_drag.is_some() || self.view.crop_turn.is_some(),
            ui.rect_contains_pointer(photo),
            since_change,
        );
        if attention == Attention::JustChanged
            && let Some(left) = since_change.and_then(Attention::hides_in)
        {
            // Drawn again as the overlay stops showing.
            ui.ctx().request_repaint_after(left);
        }
        if !self.view.crop_guides.visible(attention) {
            return;
        }
        let painter = ui.painter().with_clip_rect(crop);
        let lines = self.crop_guide_lines(crop.size().into());
        let mut scene = crate::app::develop::tools::overlay_scene::OverlayScene::new();
        scene.push_guide_grid([crop.min.x, crop.min.y], &lines, 110);
        overlay::paint_scene(&painter, &scene);
    }
    /// The lines the crop guides draw over a crop `size` across, from its top-left corner:
    /// a grid while the Straighten ruler is drawn or the photo is turned, as in
    /// Lightroom, else the overlay chosen.
    fn crop_guide_lines(&self, size: [f32; 2]) -> Vec<Vec<[f32; 2]>> {
        if matches!(self.view.ruler, Ruler::Drawing { .. }) || self.view.crop_turn.is_some() {
            Guide::Grid.lines(0, size)
        } else {
            self.view.crop_guides.lines(size)
        }
    }
    /// The Straighten ruler on the Crop tool: picked in the panel, or a Cmd-drag as in
    /// Lightroom. Releasing it sets the angle that makes the line level or plumb, as one
    /// History step. Returns whether it has the drag, which then moves no crop.
    fn straighten_ruler(&mut self, ui: &egui::Ui, response: &egui::Response, photo: Rect) -> bool {
        let cmd = ui.input(|i| i.modifiers.command);
        let ready = self.view.ruler == Ruler::Armed || cmd;
        let drawing = matches!(self.view.ruler, Ruler::Drawing { .. });
        let over_photo = response.hover_pos().is_some_and(|p| photo.contains(p));
        if (over_photo && ready || drawing)
            && self.view.crop_drag.is_none()
            && self.view.crop_turn.is_none()
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        // Started on the photo, not the backdrop around it; it may then run off it.
        if response.drag_started()
            && ready
            && let Some(p) = response.interact_pointer_pos()
            && photo.contains(p)
        {
            self.view.ruler = Ruler::Drawing { from: p, to: p };
        }
        let Ruler::Drawing { from, to } = &mut self.view.ruler else {
            return false;
        };
        if let Some(p) = response.interact_pointer_pos() {
            *to = p;
        }
        let (from, to) = (*from, *to);
        let painter = ui.painter();
        painter.line_segment([from, to], Stroke::new(3., Color32::from_black_alpha(140)));
        painter.line_segment([from, to], Stroke::new(1., Color32::WHITE));
        for end in [from, to] {
            painter.circle_filled(end, 3., Color32::WHITE);
        }
        if response.drag_stopped() || !response.dragged() {
            self.view.ruler = Ruler::Off;
            let current = self.core.document.edit.recipe().straighten;
            if let Some(angle) = straighten::ruler_angle(from.into(), to.into(), current, MIN_RULER)
                && angle != current
            {
                let step = straighten::ruler_step(angle);
                self.change_edit(Some(step), |r| {
                    crate::model::edit::change_setting(
                        r,
                        crate::model::params::ParameterId::Straighten,
                        None,
                        |r| r.straighten = angle,
                    );
                });
            }
        }
        true
    }
    /// The Loupe's Info overlay (I) over the photo being edited, below the Before,
    /// After or Active label when there is one. The Library's Loupe draws its own.
    fn develop_info_overlay(&mut self, ui: &egui::Ui, pane: Rect) {
        if self.core.module == Module::Library {
            return;
        }
        let labelled = self.view.compare != before_after::Compare::Off;
        let top = if labelled { 37. } else { 0. };
        let at = Rect::from_min_max(pane.min + Vec2::new(0., top), pane.max);
        if let Some(mut library) = self.library_host() {
            library.loupe_overlay(&ui.painter().with_clip_rect(pane), at);
        }
    }
    /// The shown color (encoded sRGB, 0–1) at `pos`, from the samples renders keep while
    /// an eyedropper is active.
    /// `fit` says the kept samples were rendered for the crop and orientation shown.
    fn shown_color(
        &self,
        pos: Pos2,
        rect: Rect,
        region: Option<Rect>,
        fit: bool,
    ) -> Option<[f32; 3]> {
        if !fit {
            return None;
        }
        let (samples, shown) = match (&self.preview.region_samples, region) {
            (Some(samples), Some(region)) if region.contains(pos) => (samples, region),
            _ => (self.preview.samples.as_ref()?, rect),
        };
        let (w, h) = samples.dimensions();
        let cx = ((pos.x - shown.left()) / shown.width() * w as f32).floor() as i32;
        let cy = ((pos.y - shown.top()) / shown.height() * h as f32).floor() as i32;
        // The most colorful of the 3 × 3 pixels: a fringe can be a single pixel wide
        // beside neutral ones, which an average would wash out.
        (cy - 1..=cy + 1)
            .flat_map(|y| (cx - 1..=cx + 1).map(move |x| (x, y)))
            .filter(|&(x, y)| x >= 0 && y >= 0 && x < w as i32 && y < h as i32)
            .map(|(x, y)| {
                samples
                    .get_pixel(x as u32, y as u32)
                    .0
                    .map(|v| f32::from(v) / 255.)
            })
            .max_by(|a, b| {
                let spread = |p: &[f32; 3]| {
                    p.iter().fold(0f32, |m, v| m.max(*v)) - p.iter().fold(1f32, |m, v| m.min(*v))
                };
                spread(a).total_cmp(&spread(b))
            })
    }
    /// Whether the pixels kept for the readout and the loupe were rendered for
    /// the crop and orientation of `now`, the edit shown: until the render for
    /// a new crop or a turn lands, they sit elsewhere.
    pub(in crate::app) fn samples_fit(&self, now: &crate::model::recipe::Recipe) -> bool {
        self.preview
            .samples_recipe
            .as_ref()
            .is_none_or(|r| r.crop == now.crop && Orientation::of(r) == Orientation::of(now))
    }
    /// Lightroom's white balance selector over the photo: an eyedropper cursor
    /// whose tip is the picked point, and a loupe of the pixels around it with the
    /// values of the one under the tip, while `fit` (see [`Self::samples_fit`]).
    fn white_balance_loupe(
        &self,
        ui: &egui::Ui,
        pos: Pos2,
        rect: Rect,
        region: Option<Rect>,
        area: Rect,
        fit: bool,
    ) {
        let palette = theme::palette(ui.ctx());
        const CELLS: i32 = 5;
        const CELL: f32 = 30.;
        let painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::new("white-balance-loupe"),
            ))
            .with_clip_rect(area);
        // Lucide's pipette has its tip at (2, 22) of 24.
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        let icon = 22.;
        let tip = Vec2::new(icon / 2. - icon * 2. / 24., icon / 2. - icon * 22. / 24.);
        for d in [
            Vec2::new(1., 0.),
            Vec2::new(-1., 0.),
            Vec2::new(0., 1.),
            Vec2::new(0., -1.),
        ] {
            icons::paint_at(
                &painter,
                Icon::Eyedropper,
                pos + tip + d,
                icon,
                Color32::BLACK,
            );
        }
        icons::paint_at(&painter, Icon::Eyedropper, pos + tip, icon, Color32::WHITE);
        if !fit {
            return;
        }
        let (samples, shown) = match (&self.preview.region_samples, region) {
            (Some(samples), Some(region)) if region.contains(pos) => (samples, region),
            _ => match &self.preview.samples {
                Some(samples) => (samples, rect),
                None => return,
            },
        };
        let (w, h) = samples.dimensions();
        let at = |p: f32, lo: f32, len: f32, n: u32| ((p - lo) / len * n as f32).floor() as i32;
        let cx = at(pos.x, shown.left(), shown.width(), w);
        let cy = at(pos.y, shown.top(), shown.height(), h);
        let pixel = |x: i32, y: i32| {
            (x >= 0 && y >= 0 && x < w as i32 && y < h as i32)
                .then(|| samples.get_pixel(x as u32, y as u32).0)
        };
        // In the readout's Melissa RGB, as Lightroom's loupe.
        let text = pixel(cx, cy).map_or_else(String::new, |p| {
            crate::app::develop::readout::text(crate::app::develop::readout::melissa_percent(
                p.map(|v| f32::from(v) / 255.),
            ))
        });
        let values = painter.layout_no_wrap(
            text,
            egui::FontId::proportional(text::BODY),
            palette.tone(Tone::TEXT),
        );
        let grid = CELLS as f32 * CELL;
        let pad = 8.;
        let line = 24.;
        // Wide enough for the values, with the grid centred.
        let size = Vec2::new(
            (grid + 2. * pad).max(values.size().x + 2. * pad + 8.),
            grid + 2. * line,
        );
        // Just below and right of the tip, as in Lightroom, sliding along the photo
        // area's edges. Only at the bottom does it move, to above-left, clear of the
        // eyedropper.
        let gap = Vec2::new(10., 14.);
        let mut min = pos + gap;
        if min.y + size.y > area.bottom() {
            min = pos - gap - size;
        }
        min.x = min.x.min(area.right() - size.x).max(area.left());
        min.y = min.y.max(area.top());
        let frame = Rect::from_min_size(min, size);
        painter.add(
            egui::Shadow {
                offset: [0, 4],
                blur: 16,
                spread: 0,
                color: Color32::from_black_alpha(120),
            }
            .as_shape(frame, 8.),
        );
        painter.rect_filled(frame, radius::CARD, palette.tone(Tone::WINDOW));
        painter.text(
            Pos2::new(frame.center().x, frame.top() + line / 2.),
            egui::Align2::CENTER_CENTER,
            self.view.loupe_prompt(),
            egui::FontId::proportional(text::LABEL),
            palette.tone(Tone::TEXT),
        );
        let origin = Pos2::new(frame.center().x - grid / 2., frame.top() + line);
        let cells = Rect::from_min_size(origin, Vec2::splat(grid));
        painter.rect_filled(cells, 0., palette.tone(Tone::HOVER));
        let half = CELLS / 2;
        for j in 0..CELLS {
            for i in 0..CELLS {
                let cell = Rect::from_min_size(
                    origin + Vec2::new(i as f32, j as f32) * CELL,
                    Vec2::splat(CELL),
                )
                .shrink(0.5);
                let color = pixel(cx + i - half, cy + j - half)
                    .map_or(palette.photo_backdrop(), |[r, g, b]| {
                        Color32::from_rgb(r, g, b)
                    });
                painter.rect_filled(cell, 0., color);
            }
        }
        // A small cross marks the picked pixel, dark or light to stay visible on it.
        let center = cells.center();
        let mark = pixel(cx, cy).map_or(Color32::WHITE, |[r, g, b]| {
            let luma = 0.3 * f32::from(r) + 0.59 * f32::from(g) + 0.11 * f32::from(b);
            if luma > 110. {
                Color32::from_black_alpha(150)
            } else {
                Color32::from_white_alpha(170)
            }
        });
        for d in [Vec2::new(4., 0.), Vec2::new(0., 4.)] {
            painter.line_segment([center - d, center + d], Stroke::new(1., mark));
        }
        painter.galley(
            Pos2::new(frame.center().x, frame.bottom() - line / 2.) - values.size() / 2.,
            values,
            palette.tone(Tone::TEXT),
        );
    }
}

/// `texture` drawn in `rect` turned `turns` quarter turns clockwise.
pub(in crate::app) fn turned_image(texture: egui::TextureId, rect: Rect, turns: u8) -> egui::Shape {
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    let uvs = [
        Pos2::new(0., 0.),
        Pos2::new(1., 0.),
        Pos2::new(1., 1.),
        Pos2::new(0., 1.),
    ];
    let mut mesh = egui::Mesh::with_texture(texture);
    for (i, pos) in corners.into_iter().enumerate() {
        // A clockwise turn shows the texture's bottom-left corner at the top left.
        let uv = uvs[(i + 4 - usize::from(turns % 4)) % 4];
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    egui::Shape::mesh(mesh)
}

/// `texture`, a render of the whole straightened frame at Straighten `from` degrees, drawn
/// over `rect` as the frame shows with Straighten at `to` instead: turned and scaled
/// about the frame's centre as [`crop::turned_point`] moves each point. Near its corners
/// the frame can be left uncovered until the render for `to` lands.
pub(in crate::app) fn straightened_image(
    texture: egui::TextureId,
    rect: Rect,
    from: f32,
    to: f32,
) -> egui::Shape {
    let size = rect.size().into();
    let mut mesh = egui::Mesh::with_texture(texture);
    for corner in [[0., 0.], [1., 0.], [1., 1.], [0., 1.]] {
        let [x, y] = crop::turned_point(corner, from, to, size);
        mesh.vertices.push(egui::epaint::Vertex {
            pos: rect.min + Vec2::new(x, y) * rect.size(),
            uv: Pos2::new(corner[0], corner[1]),
            color: Color32::WHITE,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    egui::Shape::mesh(mesh)
}

/// The GPU's HDR master preview presented with `picture`, when it is the master `due`
/// shows at the same headroom, with the marks due drawn into it or none: one with
/// other marks, stale ones, isn't. One without marks is drawn while those due render,
/// and the CPU's overlay over it.
pub(in crate::app) fn gpu_hdr_for<'a>(
    picture: Option<&'a crate::app::develop::state::Picture>,
    due: Option<&HdrDue>,
) -> Option<&'a crate::app::develop::state::PresentedHdr> {
    let due = due?;
    picture?
        .hdr()
        .filter(|h| h.headroom == due.key.headroom() && (h.marks.is_none() || h.marks == due.marks))
}

/// Which parts of a side the GPU's HDR master preview was drawn over: there the CPU's
/// isn't asked for.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app) struct GpuHdr {
    pub(in crate::app) whole: Option<crate::app::worker::HdrJob>,
    pub(in crate::app) region: Option<crate::app::worker::HdrJob>,
    /// Whether the 100% region was drawn at all, the GPU's master over it or not.
    pub(in crate::app) region_drawn: bool,
    /// Whether the CPU's master of the part due was drawn over it
    /// ([`Editor::hdr_preview_ui`]): then nothing under it shows.
    pub(in crate::app) cpu_master: bool,
}

/// How long a render runs before the bar that says so shows, in seconds: quicker ones
/// would only make it flicker.
const BUSY_DELAY: f64 = 0.15;

/// Why a side shows its SDR rendition when its settings have HDR off.
pub(in crate::app) const HDR_OFF: &str = "HDR is off";
/// Why Develop shows SDR renditions while Preview for SDR display is on.
pub(in crate::app) const SDR_PREVIEW: &str = "Preview for SDR display is on";

/// An HDR preview due on one side of the viewport.
pub(in crate::app) struct HdrDue {
    pub(in crate::app) image: std::sync::Arc<crate::camera_data::CameraImage>,
    /// What the side shows at its zoom: the whole photo, or a 100% region.
    pub(in crate::app) key: crate::app::develop::hdr_preview::Key,
    /// Under a region, the whole photo the SDR rendition draws there too; shown when
    /// a preview of it is there (from Fit), never asked for while zoomed in.
    pub(in crate::app) under: Option<crate::app::develop::hdr_preview::Key>,
    /// The clipping warning's and Visualize HDR's marks the GPU's master is to carry
    /// ([`Editor::hdr_job`]); a master with others isn't this one.
    pub(in crate::app) marks: Option<crate::develop::HdrMarks>,
}
impl std::fmt::Debug for HdrDue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HdrDue")
            .field("key", &self.key)
            .field("under", &self.under)
            .finish_non_exhaustive()
    }
}
impl HdrDue {
    /// The slots of `key` and `under`, for the edit's side (`None`) or the
    /// `side` beside it.
    pub(in crate::app) fn slots(
        &self,
        side: Option<Side>,
    ) -> (
        crate::app::develop::hdr_preview::Slot,
        crate::app::develop::hdr_preview::Slot,
    ) {
        use crate::app::develop::hdr_preview::Slot;
        let (region, whole) = match side {
            None => (Slot::Region, Slot::Whole),
            Some(Side::Before) => (Slot::BeforeRegion, Slot::BeforeWhole),
            Some(Side::Reference) => (Slot::ReferenceRegion, Slot::ReferenceWhole),
        };
        match self.key.part() {
            crate::app::develop::hdr_preview::Part::Region(_) => (region, whole),
            crate::app::develop::hdr_preview::Part::Whole(_) => (whole, region),
        }
    }
}

/// Where an HDR preview of `part` draws over the photo drawn at `rect` with geometry
/// `g`: a region where its own key places it, which can differ from where the SDR
/// rendition's last region sits until that region's render lands.
pub(in crate::app) fn hdr_drawn_at(
    rect: Rect,
    g: &Geometry,
    part: crate::app::develop::hdr_preview::Part,
) -> Rect {
    match part {
        crate::app::develop::hdr_preview::Part::Whole(_) => rect,
        crate::app::develop::hdr_preview::Part::Region(region) => {
            before_after::region_on(rect, [g.width, g.height], region)
        }
    }
}

/// Why Develop shows no master of `recipe` of `image`, wherever it is shown: HDR is
/// off, or the master is refused.
pub(in crate::app) fn hdr_master_refused(
    recipe: &crate::model::recipe::Recipe,
    image: &crate::camera_data::CameraImage,
) -> Result<(), &'static str> {
    let refuse = |no: bool, why| if no { Err(why) } else { Ok(()) };
    refuse(!recipe.hdr.is_active(), HDR_OFF)?;
    refuse(
        crate::model::hdr::check_for(recipe, &image.metadata).is_err(),
        "this edit doesn't render in HDR yet",
    )
}

impl crate::app::Editor {
    /// Whether Develop shows an HDR edit as its SDR rendition only because of the
    /// display, which may come to show HDR without anything waking the window.
    pub(in crate::app) fn hdr_awaits_display(&self) -> bool {
        self.core.module == Module::Develop
            && !self.view.sdr_preview
            && self.effective_recipe().hdr.is_active()
            && self.view.hdr_display.unavailable().is_some()
    }
    /// Why no HDR preview shows anywhere in Develop's viewport, if none can.
    pub(in crate::app) fn hdr_refused(&self) -> Result<(), &'static str> {
        let refuse = |no: bool, why| if no { Err(why) } else { Ok(()) };
        refuse(self.view.sdr_preview, SDR_PREVIEW)?;
        if let Some(why) = self.view.hdr_display.unavailable() {
            return Err(why);
        }
        // A chosen monitor profile converts the SDR rendition alone; the surface
        // then holds device RGB, which has no extended range.
        refuse(
            self.view.monitor.device_rgb(),
            "HDR shows only with the system's display profile",
        )?;
        refuse(self.core.module != Module::Develop, "HDR shows in Develop")?;
        refuse(
            self.view.compare == before_after::Compare::CameraThumbnail,
            "the camera's thumbnail is shown",
        )?;
        // Visualizations render into the SDR rendition: the clipping warning where
        // the master doesn't judge it, Remove's spots, a mask's overlay and Point
        // Color's range.
        refuse(
            self.sdr_clipping().any()
                || self.overlay() != crate::app::worker::Overlay::None
                || self.visualized_range().is_some(),
            "a visualization is shown",
        )
    }
    /// As [`Self::hdr_refused`], for a side beside the edit: the master's clipping
    /// warning is drawn over the photo Develop renders alone, as Visualize HDR is, so
    /// a side with the warning on shows its SDR rendition's.
    pub(in crate::app) fn hdr_side_refused(&self) -> Result<(), &'static str> {
        self.hdr_refused()?;
        match self.view.clipping.overlay().any() {
            true => Err("a visualization is shown"),
            false => Ok(()),
        }
    }
    /// Whether the photo Develop renders has an active HDR master that judges the
    /// clipping warning (J) and threshold views: HDR on, Preview for SDR display off,
    /// and [`crate::develop::check_hdr_master`] passes.
    pub(in crate::app) fn hdr_master_judges(&self) -> bool {
        if self.view.sdr_preview || self.core.module != Module::Develop {
            return false;
        }
        let Some(image) = self.core.document.full() else {
            return false;
        };
        let recipe = self.effective_recipe();
        // Before validating the whole recipe, its profile's tables included: the
        // histogram's triangles ask every frame.
        if !recipe.hdr.is_active() {
            return false;
        }
        recipe
            .checked()
            .ok()
            .is_some_and(|checked| crate::develop::check_hdr_master(image, &checked).is_ok())
    }
    /// Whether the clipping warning (J) judges the master of the photo Develop
    /// renders, as Lightroom Classic 15.6's does while its SDR preview is off and as
    /// a slider's threshold view does ([`Self::hdr_threshold`]): drawn over it by the
    /// HDR preview's overlay slots ([`Self::hdr_overlay_due`]), not into the SDR
    /// rendition.
    pub(in crate::app) fn clipping_judges_master(&self) -> bool {
        self.view.clipping.overlay().any() && self.hdr_master_judges()
    }
    /// The clipping warnings the SDR rendition of the photo Develop renders draws:
    /// none where the master judges them ([`Self::clipping_judges_master`]).
    pub(in crate::app) fn sdr_clipping(&self) -> crate::rendered::ClipOverlay {
        match self.clipping_judges_master() {
            true => crate::rendered::ClipOverlay::NONE,
            false => self.view.clipping.overlay(),
        }
    }
    /// How a slider's threshold view of `side` judges the edit, as Lightroom's does: an
    /// edit with HDR on whose master renders, unless Preview for SDR display is on, by
    /// its master's light above white and the display's headroom now, which the
    /// histogram and readout mark too (1 where no HDR shows), to a tenth of a stop;
    /// `None` judges its SDR rendition. Shadows depend on neither headroom nor
    /// Visualize HDR, so those stay fixed to avoid needless re-renders when they move.
    pub(in crate::app) fn hdr_threshold(
        &self,
        side: crate::rendered::ClipSide,
    ) -> Option<crate::develop::HdrThreshold> {
        if !self.hdr_master_judges() {
            return None;
        }
        if side == crate::rendered::ClipSide::Shadows {
            return Some(crate::develop::HdrThreshold {
                headroom: 1.,
                visualize: false,
            });
        }
        let stops = (self.view.hdr_display.shown_headroom().log2() * 10.).round() / 10.;
        Some(crate::develop::HdrThreshold {
            headroom: stops.exp2(),
            visualize: self.view.visualize_hdr,
        })
    }
    /// The HDR preview due for `recipe` of `image`, shown as `part` with `under` it
    /// (see [`HdrDue`]), or why its SDR rendition shows.
    pub(in crate::app) fn hdr_due_for(
        &self,
        image: &std::sync::Arc<crate::camera_data::CameraImage>,
        recipe: &crate::model::recipe::Recipe,
        region: Option<[u32; 4]>,
        max_edge: u32,
    ) -> Result<HdrDue, &'static str> {
        hdr_master_refused(recipe, image)?;
        self.hdr_due_at(
            image,
            recipe,
            region,
            max_edge,
            self.view.hdr_display.headroom,
        )
    }
    /// As [`Self::hdr_due_for`], for a master shown at `headroom`, once it isn't
    /// refused.
    fn hdr_due_at(
        &self,
        image: &std::sync::Arc<crate::camera_data::CameraImage>,
        recipe: &crate::model::recipe::Recipe,
        region: Option<[u32; 4]>,
        max_edge: u32,
        headroom: f32,
    ) -> Result<HdrDue, &'static str> {
        use crate::app::develop::hdr_preview::{Key, Part};
        if max_edge == 0 {
            return Err("the photo is still opening");
        }
        // The AI Denoise or AI Upscale result the SDR rendition's render of the same side shows.
        let ai = self.shown_ai_source_for(image, recipe);
        let ai = ai.as_ref();
        let filters = self.core.extensions.filters.resolve(recipe);
        let whole = Key::new(image, recipe, ai, Part::Whole(max_edge), headroom)
            .with_filters(filters.clone());
        Ok(match region {
            Some(region) => HdrDue {
                image: image.clone(),
                key: Key::new(image, recipe, ai, Part::Region(region), headroom)
                    .with_filters(filters),
                under: Some(whole),
                marks: None,
            },
            None => HdrDue {
                image: image.clone(),
                key: whole,
                under: None,
                marks: None,
            },
        })
    }
    /// The HDR preview Develop's viewport is due to show of the photo it renders
    /// (the edit, or Before alone): where the display has headroom and the photo is
    /// an edit with HDR on whose master renders, with nothing drawn into its SDR
    /// rendition; the whole photo at its zoom, or the 100% region it renders.
    /// Otherwise why the SDR rendition shows, for the Basic panel's note.
    pub(in crate::app) fn hdr_preview_due(&self) -> Result<HdrDue, &'static str> {
        self.hdr_refused()?;
        let image = self
            .core
            .document
            .full()
            .ok_or("the photo is still opening")?;
        if self.preview.last_fit_edge == 0 {
            return Err("the photo is still opening");
        }
        let recipe = self.effective_recipe();
        let geom_image = self
            .effective_image_for(&recipe)
            .unwrap_or_else(|| image.clone());
        let g = Geometry::new(&geom_image, &recipe, 0);
        let max_edge = self.render_edges(&g).max_edge;
        let due = self.hdr_due_for(image, &recipe, self.region_in(&g), max_edge)?;
        Ok(HdrDue {
            marks: self.overlay_marks(),
            ..due
        })
    }
    /// The overlay marks due for the photo Develop renders and the headroom (to a
    /// tenth of a stop) they judge light by, without constructing an [`HdrDue`].
    fn overlay_marks(&self) -> Option<crate::develop::HdrMarks> {
        let warning = self.view.clipping.overlay();
        let judge = warning
            .any()
            .then(|| self.hdr_threshold(crate::rendered::ClipSide::Highlights))
            .flatten();
        // A hovered triangle shows its warning alone: Lightroom never shows the
        // warning and Visualize HDR together.
        let visualize = self.view.visualize_hdr && !warning.any();
        let clipping = match judge {
            Some(_) => warning,
            None => crate::rendered::ClipOverlay::NONE,
        };
        if !visualize && !clipping.any() {
            return None;
        }
        let headroom = match judge {
            Some(judge) if clipping.highlights && !visualize => judge.headroom,
            _ => 1.,
        };
        Some(crate::develop::HdrMarks {
            highlights: clipping.highlights,
            shadows: clipping.shadows,
            visualize,
            headroom,
        })
    }
    /// The overlay due over the photo Develop's viewport renders (the edit, or Before
    /// alone), at its zoom: Visualize HDR's, and the clipping warning's where the
    /// master judges it ([`Self::clipping_judges_master`]). Wherever its master
    /// renders, whatever the display shows, as the histogram describes the edit, not
    /// the display. Its key is the master's at no headroom, so a display change
    /// renders nothing, but for the warning's light above white without Visualize
    /// HDR, which is judged by the display's headroom as the threshold view judges it.
    pub(in crate::app) fn hdr_overlay_due(&self) -> Result<HdrDue, &'static str> {
        let refuse = |no: bool, why| if no { Err(why) } else { Ok(()) };
        let marks = self.overlay_marks().ok_or("Visualize HDR is off")?;
        refuse(self.core.module != Module::Develop, "HDR shows in Develop")?;
        refuse(
            self.view.compare == before_after::Compare::CameraThumbnail,
            "the camera's thumbnail is shown",
        )?;
        // Its colors would cover the view a slider held with Alt shows.
        refuse(self.view.alt_view.is_some(), "a slider's Alt view is shown")?;
        let image = self
            .core
            .document
            .full()
            .ok_or("the photo is still opening")?;
        if self.preview.last_fit_edge == 0 {
            return Err("the photo is still opening");
        }
        let recipe = self.effective_recipe();
        hdr_master_refused(&recipe, image)?;
        let geom_image = self
            .effective_image_for(&recipe)
            .unwrap_or_else(|| image.clone());
        let g = Geometry::new(&geom_image, &recipe, 0);
        let max_edge = self.render_edges(&g).max_edge;
        let due = self.hdr_due_at(image, &recipe, self.region_in(&g), max_edge, marks.headroom)?;
        Ok(HdrDue {
            key: due.key.with_marks(marks),
            under: due.under.map(|under| under.with_marks(marks)),
            ..due
        })
    }
    /// Draws the HDR overlay ([`Self::hdr_overlay_due`]: Visualize HDR and the
    /// master's clipping warning) over the photo drawn at `rect` with geometry `g`
    /// when it is due: the whole photo's, and over it the 100% region's once there.
    /// A view that is gone releases its slot when the frame ends.
    pub(in crate::app) fn hdr_overlay_ui(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        g: &Geometry,
        gpu: GpuHdr,
    ) {
        use crate::app::develop::hdr_preview::{Part, Slot};
        let (Ok(due), true) = (self.hdr_overlay_due(), self.presentation.has_render_state()) else {
            return;
        };
        // The GPU draws the marks into the master it presents: nothing to draw over it.
        if !self.cpu_overlay_needed(&due, gpu) {
            return;
        }
        let (slot, other) = match due.key.part() {
            Part::Region(_) => (Slot::OverlayRegion, Slot::OverlayWhole),
            Part::Whole(_) => (Slot::OverlayWhole, Slot::OverlayRegion),
        };
        self.egui_views.hdr_slots[slot.index()] = true;
        // Not while a pinch goes on: as for the photo, its level renders once
        // the fingers rest.
        if self.view.pinch_render.is_none() {
            self.core
                .hdr_preview
                .request(slot, due.key.clone(), due.image.clone());
        }
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        let draw = |id, at: Rect| painter.image(id, at, uv, Color32::WHITE);
        let shown = self
            .core
            .hdr_preview
            .frame(slot, &due.key)
            .and_then(|frame| self.presentation.hdr_texture(slot, &frame));
        // While a region renders, the whole photo's overlay of the same edit shows,
        // coarser, rather than none. Not under the region's own: its clear pixels
        // would show the coarser colors through.
        if let Some(under) = &due.under {
            self.egui_views.hdr_slots[other.index()] = true;
            if shown.is_none()
                && let Some(id) = self
                    .core
                    .hdr_preview
                    .frame(other, under)
                    .and_then(|frame| self.presentation.hdr_texture(other, &frame))
            {
                draw(id, hdr_drawn_at(rect, g, under.part()));
            }
        }
        if let Some(id) = shown {
            draw(id, hdr_drawn_at(rect, g, due.key.part()));
        }
    }
    /// The HDR preview due of `side`, Before or the reference photo, as its SDR
    /// rendition last asked for it. A side whose settings have HDR off says so
    /// before what the display refuses, so the Basic panel's note doesn't name
    /// a side in SDR for the display.
    pub(in crate::app) fn hdr_side_due(&self, side: Side) -> Result<HdrDue, &'static str> {
        let shown = self
            .side_submitted(side)
            .ok_or("nothing is beside the edit")?;
        hdr_master_refused(shown.recipe, shown.image)?;
        self.hdr_side_refused()?;
        self.hdr_due_for(shown.image, shown.recipe, shown.region, shown.max_edge)
    }
    /// What the edit's GPU render is to present of the HDR master (`RenderJob::hdr`):
    /// held to the display's headroom where its preview is due
    /// ([`Self::hdr_preview_due`]), with the overlay due over it drawn into it
    /// ([`Self::hdr_overlay_due`]: the clipping warning's and Visualize HDR's marks).
    pub(in crate::app) fn hdr_job(&self) -> Option<crate::app::worker::HdrJob> {
        let due = self.hdr_preview_due().ok()?;
        Some(crate::app::worker::HdrJob {
            headroom: due.key.headroom(),
            marks: due.marks,
        })
    }
    /// Whether the GPU's HDR master preview drawn (`gpu`, as [`Self::viewport_ui`]
    /// drew it) covers all of the part of the edit the overlay `due` names, with its
    /// marks drawn in: then the CPU's overlay isn't needed. A region rendered before a
    /// pan covers only part of the one due, and one held back by a turn none.
    pub(in crate::app) fn gpu_marks_shown(&self, due: &HdrDue, gpu: GpuHdr) -> bool {
        // `gpu_hdr_for` let through only these marks or none.
        self.gpu_master_over(due, gpu)
            .is_some_and(|h| h.marks.is_some())
    }
    /// Whether the CPU's overlay `due` is to be drawn over the edit: not where the
    /// GPU's master drawn carries its marks ([`Self::gpu_marks_shown`]); nor while the
    /// edit's render asking for them runs where the GPU presents the master, which
    /// brings them within a frame or two; nor over a photo drawn with marks of its own
    /// (a kept whole frame under a region not drawn yet, or a region a failed pan left
    /// where it was) that the CPU's master doesn't cover, whose stale marks would show
    /// through the overlay's clear pixels: those stand, with the photo they mark,
    /// until the render for the part due lands.
    pub(in crate::app) fn cpu_overlay_needed(&self, due: &HdrDue, gpu: GpuHdr) -> bool {
        use crate::app::develop::hdr_preview::Part;
        let coming = self.hdr_render_pending() && self.gpu_presents_master();
        let gpu_marked =
            |h: Option<crate::app::worker::HdrJob>| h.is_some_and(|h| h.marks.is_some());
        // Neither GPU marks nor SDR clipping warnings (as Preview for SDR display
        // draws J into the SDR frame) may show through the overlay's clear pixels.
        let whole_marked = gpu_marked(gpu.whole)
            || (gpu.whole.is_none()
                && self.preview.texture.is_some()
                && self.preview.texture_clipping.any());
        let region_marked = gpu_marked(gpu.region)
            || (gpu.region_drawn && gpu.region.is_none() && self.preview.region_clipping.any());
        let marked_under = !gpu.cpu_master
            && match (due.key.part(), self.preview.mode) {
                (Part::Region(due), TextureMode::Region(drawn))
                    if due == drawn && gpu.region_drawn =>
                {
                    region_marked
                }
                // A kept whole frame, or a region a failed pan left where it was.
                _ => whole_marked || region_marked,
            };
        !coming && !marked_under && !self.gpu_marks_shown(due, gpu)
    }
    /// Whether the edit's render of what the GPU is to present of the master
    /// ([`Self::hdr_job`]) is still to come: asked for at the end of this frame, as a
    /// toggle of J ([`Self::follow_hdr_display`]) or a pan at 100% (`schedule_pan`)
    /// draws first, or running.
    fn hdr_render_pending(&self) -> bool {
        self.preview.last_hdr != self.hdr_job()
            || (self.view.zoom.on && self.region() != self.preview.last_region)
            || self.preview.task.is_running()
    }
    /// Whether the GPU presented the master of the view that last landed (the whole
    /// photo or the 100% region, as `mode` says), whatever its headroom and marks,
    /// while one is due: the GPU renders the master, and its render for what is due
    /// brings it. A kept frame of the other zoom says nothing of a view the CPU
    /// renders; landing a view the GPU didn't present ends the wait.
    fn gpu_presents_master(&self) -> bool {
        if self.hdr_preview_due().is_err() {
            return false;
        }
        let picture = match self.preview.mode {
            TextureMode::Whole => self.preview.texture.as_ref(),
            TextureMode::Region(_) => self.preview.region.as_ref(),
        };
        picture
            .and_then(crate::app::develop::state::Picture::hdr)
            .is_some()
    }
    /// Whether the CPU's master `due` of `side` (the edit's, `None`) is to be asked
    /// for: not where the GPU drew it (`gpu`), nor, for the edit, while the GPU's
    /// render bringing it comes, as when J is let go and the master shown carries
    /// marks no longer due.
    pub(in crate::app) fn cpu_master_needed(
        &self,
        due: &HdrDue,
        side: Option<Side>,
        gpu: GpuHdr,
    ) -> bool {
        use crate::app::develop::hdr_preview::Part;
        let drawn = match due.key.part() {
            Part::Region(_) => gpu.region.is_some(),
            Part::Whole(_) => gpu.whole.is_some(),
        };
        let coming = side.is_none() && self.hdr_render_pending() && self.gpu_presents_master();
        !drawn && !coming
    }
    /// The GPU's master drawn over all of the part the overlay `due` names.
    fn gpu_master_over(&self, due: &HdrDue, gpu: GpuHdr) -> Option<crate::app::worker::HdrJob> {
        use crate::app::develop::hdr_preview::Part;
        match (due.key.part(), self.preview.mode) {
            (Part::Region(due), TextureMode::Region(drawn)) if due == drawn => gpu.region,
            (Part::Whole(_), TextureMode::Whole) => gpu.whole,
            _ => None,
        }
    }
    /// Renders the edit again when what its GPU render is to present of the HDR
    /// master changed since it was asked for ([`Self::hdr_job`]): the display's
    /// headroom moved by a tenth of a stop (its brightness, or another monitor), the
    /// marks drawn into it changed, or the master became due or stopped being due. The sides beside the edit
    /// compare their own ([`Editor::schedule_sides`]). A view change, never an
    /// edit.
    pub(in crate::app) fn follow_hdr_display(&mut self) {
        if self.core.module == Module::Develop
            && self.core.document.full().is_some()
            && (self.hdr_job() != self.preview.last_hdr
                || self.overlay().hdr_threshold() != self.preview.pending.threshold_hdr)
        {
            self.schedule();
        }
    }
    /// What Develop shows of the open edit, for the Basic panel's note.
    pub(in crate::app) fn hdr_presentation(
        &self,
    ) -> crate::app::develop::hdr_preview::Presentation {
        // The view shown, not the slider's: a slider sets its Alt view again only as
        // it is drawn, after the panels read this.
        if let Some((side, hdr)) = self.preview.shown_threshold_hdr {
            return crate::app::develop::hdr_preview::Presentation::Threshold {
                side,
                visualize: hdr.visualize,
            };
        }
        let due = self.hdr_preview_due();
        let gpu = self.gpu_hdr_shown(due.as_ref().ok(), None);
        self.presentation_of(due, None, gpu)
    }
    /// What Develop shows of each side beside the edit, named, the reference
    /// photo's first: those shown and asked to render.
    pub(in crate::app) fn hdr_side_presentations(
        &self,
    ) -> Vec<(&'static str, crate::app::develop::hdr_preview::Presentation)> {
        [Side::Reference, Side::Before]
            .into_iter()
            .filter(|&side| self.side_shown(side) && self.side_submitted(side).is_some())
            .map(|side| {
                let due = self.hdr_side_due(side);
                let gpu = self.gpu_hdr_shown(due.as_ref().ok(), Some(side));
                (side.name(), self.presentation_of(due, Some(side), gpu))
            })
            .collect()
    }
    /// Whether the GPU's HDR master preview shows the part of a side `due` names
    /// (the edit's, `None`): presented with the picture drawn there, at the
    /// headroom due.
    fn gpu_hdr_shown(&self, due: Option<&HdrDue>, side: Option<Side>) -> bool {
        use crate::app::develop::hdr_preview::Part;
        let Some(due) = due else {
            return false;
        };
        let (whole, region, mode) = if let Some(side) = side {
            let b = self.preview.side(side);
            (&b.texture, &b.region, b.mode)
        } else {
            (
                &self.preview.texture,
                &self.preview.region,
                self.preview.mode,
            )
        };
        let picture = match (due.key.part(), mode) {
            (Part::Region(_), TextureMode::Region(_)) => region.as_ref(),
            (Part::Region(_), TextureMode::Whole) => None,
            (Part::Whole(_), _) => whole.as_ref().or(region.as_ref()),
        };
        gpu_hdr_for(picture, Some(due)).is_some()
    }
    fn presentation_of(
        &self,
        due: Result<HdrDue, &'static str>,
        side: Option<Side>,
        gpu: bool,
    ) -> crate::app::develop::hdr_preview::Presentation {
        use crate::app::develop::hdr_preview::Presentation;
        match due {
            Err(why) => Presentation::Sdr(why),
            Ok(_) if gpu => Presentation::Hdr {
                stops: self.view.hdr_display.headroom.log2(),
            },
            Ok(due) => {
                let (slot, _) = due.slots(side);
                match self.core.hdr_preview.failure(slot, &due.key) {
                    Some(e) => Presentation::Failed(e.to_owned()),
                    None if self.core.hdr_preview.shows(slot, &due.key) => Presentation::Hdr {
                        stops: self.view.hdr_display.headroom.log2(),
                    },
                    None => Presentation::Rendering,
                }
            }
        }
    }
    /// Draws the HDR master of one side of the viewport over its SDR rendition when
    /// it is `due`: the photo drawn at `rect` with geometry `g`, and, over it, its
    /// 100% region. Each draws once its preview for exactly this edit, part and
    /// headroom is there; the SDR rendition shows until then. Unused slots are
    /// released via [`crate::app::develop::hdr_preview::HdrPreview::sync_slots`]. Asks for EDR (`ViewState::hdr_shown`) whenever a master is due and
    /// hasn't failed. Returns whether the CPU's master of the part due was drawn.
    pub(in crate::app) fn hdr_preview_ui(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        g: &Geometry,
        due: Result<HdrDue, &'static str>,
        side: Option<Side>,
        gpu: GpuHdr,
    ) -> bool {
        // A slider's threshold view of the master marks the light the display shows
        // by its headroom, which macOS reports only while EDR is asked for, and the
        // master shows again when the slider is let go. Only ask when this display
        // can show HDR.
        if side.is_none()
            && self.view.hdr_display.available()
            && self.overlay().hdr_threshold().is_some()
        {
            self.view.hdr_shown = true;
        }
        let Ok(due) = due else {
            return false;
        };
        // Where the GPU drew the master, or brings it, no CPU master is asked for.
        if !self.cpu_master_needed(&due, side, gpu) {
            self.view.hdr_shown = true;
            return false;
        }
        if !self.presentation.has_render_state() {
            return false;
        }
        let (slot, other) = due.slots(side);
        self.egui_views.hdr_slots[slot.index()] = true;
        // Not while a pinch goes on: as for the photo, its level renders once
        // the fingers rest.
        if self.view.pinch_render.is_none() {
            self.core
                .hdr_preview
                .request(slot, due.key.clone(), due.image.clone());
        }
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        // The SDR rendition's own region is drawn over its whole photo; an HDR one
        // under it would hide it. So the whole photo's preview shows under a region
        // only with the region's.
        let shown = self
            .core
            .hdr_preview
            .frame(slot, &due.key)
            .and_then(|frame| self.presentation.hdr_texture(slot, &frame));
        // Under a region the GPU's whole photo may already show; then not the CPU's.
        if let Some(under) = due.under.as_ref().filter(|_| gpu.whole.is_none()) {
            self.egui_views.hdr_slots[other.index()] = true;
            if shown.is_some()
                && let Some(id) = self
                    .core
                    .hdr_preview
                    .frame(other, under)
                    .and_then(|frame| self.presentation.hdr_texture(other, &frame))
            {
                painter.image(id, hdr_drawn_at(rect, g, under.part()), uv, Color32::WHITE);
            }
        }
        if let Some(id) = shown {
            painter.image(
                id,
                hdr_drawn_at(rect, g, due.key.part()),
                uv,
                Color32::WHITE,
            );
        }
        // EDR stays on while an edit's preview is re-rendered: macOS ramps the
        // display's headroom when it is switched, and the next preview needs it.
        if self.core.hdr_preview.failure(slot, &due.key).is_none() {
            self.view.hdr_shown = true;
        }
        shown.is_some()
    }
}

#[cfg(test)]
#[path = "viewport_editor_tests.rs"]
mod editor_tests;

/// "Editable Preview" in the top-left corner of `area`, the photo's view, with
/// what it means on hover: Develop and the Loupe say when a photo is edited from
/// its editable preview rather than its original.
pub(in crate::app) fn editable_preview_badge(ui: &mut egui::Ui, area: Rect) {
    use crate::app::worker::OpenedFrom;
    let palette = theme::palette(ui.ctx());
    let galley = ui.painter().layout_no_wrap(
        OpenedFrom::EDITABLE_PREVIEW.to_string(),
        egui::FontId::proportional(text::SMALL),
        palette.tone(Tone::TEXT),
    );
    let pad = Vec2::new(6., 3.);
    let rect = Rect::from_min_size(area.min + Vec2::splat(8.), galley.size() + pad * 2.);
    ui.painter().rect_filled(
        rect,
        radius::CONTROL,
        palette.tone(Tone::WINDOW).gamma_multiply(0.85),
    );
    ui.painter()
        .galley(rect.min + pad, galley, palette.tone(Tone::TEXT));
    ui.interact(rect, ui.id().with("editable-preview-badge"), Sense::hover())
        .on_hover_text(OpenedFrom::EDITABLE_PREVIEW_DETAIL);
}
